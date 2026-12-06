import { setColorTheme, openSettings } from "./workbench";
import { test, expect } from "./real-backend";

// API tab request builder against the real backend catalog: choose a tool and
// a setting, check the generated request, and Send it once.
for (const theme of ["dark", "light", "high-contrast"]) {
  test(`request builder can repin a deleted session in ${theme}`, async ({ page, backend }, testInfo) => {
    const original = await backend.call("sessions.get", { sessionId: "e2e-session" });
    await backend.call("sessions.create", {
      session: { ...original, id: "pinned-for-deletion", name: "Pinned for deletion", revision: 0 },
      idempotencyKey: "create-pinned-route",
    });
    await page.goto("/backend-harness.html");
    await expect(page.getByRole("heading", { name: "Offline qualification", exact: true })).toBeVisible();
    await setColorTheme(page, theme);
    await openSettings(page, "API");
    const builder = page.getByRole("region", { name: "Request builder" });
    await builder.getByRole("radio", { name: "Always this session" }).check();
    const picker = builder.getByLabel("Pinned session");
    await picker.selectOption("pinned-for-deletion");
    await backend.call("sessions.delete", { sessionId: "pinned-for-deletion", idempotencyKey: "delete-pinned-route" });
    // Another session's deletion is filtered out by this route's event
    // subscription. Commit on the displayed route to refresh the inventory.
    await backend.call("nodes.set", {
      sessionId: "e2e-session",
      node: "voice",
      parameters: { gainDb: 1 },
      idempotencyKey: "refresh-after-pin-deletion",
    });
    await expect(picker).toHaveValue("");
    await expect(builder.getByRole("button", { name: "Send now" })).toHaveCount(0);
    await builder.screenshot({ path: testInfo.outputPath(`request-builder-missing-pin-${theme}.png`) });
    await picker.selectOption("e2e-session");
    await builder.getByLabel("Request tool").selectOption({ label: "Voice gain" });
    await builder.getByLabel("Request setting").selectOption({ label: "gainDb (dB)" });
    await expect(builder.getByLabel("Generated request")).toHaveValue(/"sessionId": "e2e-session"/);
  });

  test(`request builder generates and sends nodes.set in ${theme}`, async ({ page, backend }, testInfo) => {
    await page.goto("/backend-harness.html");
    await expect(page.getByRole("heading", { name: "Offline qualification", exact: true })).toBeVisible();
    await setColorTheme(page, theme);
    await openSettings(page, "API");
    const builder = page.getByRole("region", { name: "Request builder" });
    await expect(builder).toBeVisible();

    await builder.getByLabel("Request tool").selectOption({ label: "Voice gain" });
    await builder.getByLabel("Request setting").selectOption({ label: "gainDb (dB)" });
    const value = builder.getByLabel("Request value");
    await value.fill("30");
    await expect(builder.getByRole("alert")).toHaveText("Enter a value from -60 to 24 dB.");
    await expect(builder.getByLabel("Generated request")).toHaveCount(0);
    await value.fill("3");
    const generated = builder.getByLabel("Generated request");
    await expect(generated).toHaveValue(/"node": "voice"/);
    await expect(generated).toHaveValue(/"gainDb": 3/);
    await expect(generated).not.toHaveValue(/sessionId/);
    await expect(builder.getByLabel("Request URL")).toHaveValue("POST http://127.0.0.1:17891/api/v1/nodes/set");

    await builder.getByText("Always this session").click();
    await expect(generated).toHaveValue(/"sessionId": "e2e-session"/);
    await builder.getByRole("button", { name: "curl" }).click();
    await expect(generated).toHaveValue(/Authorization: Bearer <your API token>/);
    // Choosing and generating never changes anything.
    expect(backend.methods.filter((method) => method === "nodes.set")).toHaveLength(0);

    await builder.scrollIntoViewIfNeeded();
    await builder.screenshot({ path: testInfo.outputPath(`request-builder-${theme}.png`) });

    await builder.getByRole("button", { name: "Send now" }).click();
    await expect(builder.getByRole("status")).toContainText("Sent. Saved as revision");
    expect(backend.methods.filter((method) => method === "nodes.set")).toHaveLength(1);
    const saved = await backend.call("sessions.get", { sessionId: "e2e-session" });
    expect(saved.nodes.find((node: { id: string }) => node.id === "voice").parameters.gainDb).toBe(3);
  });
}

// The catalog describes the Soundboard's numbered slot settings (spec AUTO-18):
// the builder offers one key per slot, accepts a caption and stays usable.
for (const theme of ["dark", "light", "high-contrast"]) {
  test(`request builder offers Soundboard slot settings in ${theme}`, async ({ page, backend }, testInfo) => {
    await page.goto("/backend-harness.html");
    await expect(page.getByRole("heading", { name: "Offline qualification", exact: true })).toBeVisible();
    await setColorTheme(page, theme);
    await page.getByRole("tab", { name: "Tools", exact: true }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText("Soundboard", { exact: true }) })
      .click();
    // The builder addresses saved nodes.
    await page.locator(".topbar").getByRole("button", { name: "Save", exact: true }).click();
    await openSettings(page, "API");
    const builder = page.getByRole("region", { name: "Request builder" });
    await expect(builder).toBeVisible();
    await expect(builder.getByLabel("Request tool").locator("option", { hasText: "Soundboard 1" })).toHaveCount(1);
    await builder.getByLabel("Request tool").selectOption({ label: "Soundboard 1" });
    const setting = builder.getByLabel("Request setting");
    for (const key of ["slot1MediaId", "slot9Mode", "slot5GainDb (dB)"])
      await expect(setting.locator("option", { hasText: key })).toHaveCount(1);
    const before = await builder.boundingBox();
    await setting.selectOption({ label: "slot2Caption" });
    await builder.getByLabel("Request value").fill("Applause");
    const generated = builder.getByLabel("Generated request");
    await expect(generated).toHaveValue(/"slot2Caption": "Applause"/);
    const after = await builder.boundingBox();
    // The builder keeps its width; choosing a key must not reflow the panel sideways.
    expect(after?.width).toBe(before?.width);
    expect(backend.methods.filter((method) => method === "nodes.set")).toHaveLength(0);
    await builder.scrollIntoViewIfNeeded();
    await builder.screenshot({ path: testInfo.outputPath(`request-builder-soundboard-${theme}.png`) });
  });
}

// The catalog now describes Duck's trigger settings for API clients; the
// inspector keeps them in the Duck editor and shows no raw duplicate fields.
test("Duck inspector shows no raw trigger fields from the catalog", async ({ page }) => {
  await page.goto("/backend-harness.html");
  await expect(page.getByRole("heading", { name: "Offline qualification", exact: true })).toBeVisible();
  await page.getByRole("tab", { name: "Tools", exact: true }).click();
  await page
    .locator(".tool-card")
    .filter({ has: page.getByText("Duck", { exact: true }) })
    .click();
  await page.getByTestId("rf__node-duck-1").locator(".flow-node-title").click();
  const inspector = page.locator(".main-content > .inspector");
  await expect(inspector.getByRole("slider", { name: "Duck amount" })).toBeVisible();
  // Without the filter the generic editor adds a second Trigger select and
  // "Duck menu/prep/between rounds" checkboxes under the Duck editor.
  for (const raw of ["Duck menu", "Duck prep", "Duck between rounds"])
    await expect(inspector.getByText(raw, { exact: true })).toHaveCount(0);
  await expect(inspector.locator("label", { hasText: /^Trigger\s*Level\s*Siege round$/ })).toHaveCount(0);
  await expect(inspector.getByRole("textbox", { name: /keyNodeId/i })).toHaveCount(0);
});

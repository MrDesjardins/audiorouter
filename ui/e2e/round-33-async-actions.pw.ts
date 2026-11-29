import { expect, test, type Page } from "./browser-test";
import { openPage, openSettings } from "./workbench";
import type { UiBackend } from "../src/backend";

const rejection = "Round 33 fixture rejected this action";

function hold(page: Page, method: keyof UiBackend, error = rejection) {
  return page.evaluate(
    ({ method, error }) => {
      Object.assign(window, { __routeFixtureHeldAction: { method, calls: 0, error } });
    },
    { method, error },
  );
}

function actionState(page: Page, release = false) {
  return page.evaluate((release) => {
    const held = (
      window as Window & {
        __routeFixtureHeldAction?: { calls: number; release?: () => void };
      }
    ).__routeFixtureHeldAction;
    if (release) held?.release?.();
    return held?.calls ?? 0;
  }, release);
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("audiorouter.ui.first-run-done", "1");
    Object.assign(window, {
      __routeFixtureMcpClients: [
        { clientId: "round33-local", role: "observer", revoked: false, allowRecording: false },
      ],
      __routeFixtureSavedVersions: {
        items: [
          { revision: 1, name: "Earlier route", toolCount: 3, connectionCount: 2, savedAtMs: null, savedBy: null },
        ],
      },
    });
  });
  await page.goto("/route-harness.html");
  await expect(page.getByTestId("canvas-readiness")).toHaveAttribute("data-ready", "true");
});

for (const { method, button, confirm } of [
  { method: "createSession", button: "New", confirm: "Create session" },
  { method: "duplicateSession", button: "Duplicate" },
  { method: "deleteSession", button: "Delete session", confirm: "Delete session" },
] as const) {
  test(`${button} disables competing session actions and preserves the route on rejection`, async ({ page }) => {
    await openPage(page, "Session");
    const grid = page.locator(".session-action-grid");
    const action = grid.getByRole("button", { name: button, exact: true });
    const session = page.getByLabel("Choose session");
    const before = await session.inputValue();
    const geometry = await grid.boundingBox();
    await hold(page, method);
    await action.click();
    if (confirm) await page.getByRole("dialog").getByRole("button", { name: confirm, exact: true }).click();
    await expect(grid).toHaveAttribute("aria-busy", "true");
    for (const control of await grid.getByRole("button").all()) await expect(control).toBeDisabled();
    await expect(session).toBeDisabled();
    await expect(page.getByText("Updating session...", { exact: true })).toBeVisible();
    await expect(session).toHaveValue(before);
    expect(await grid.boundingBox()).toEqual(geometry);
    expect(await actionState(page, true)).toBe(1);
    await expect(page.locator(".global-action-message")).toContainText(rejection);
    await expect(action).toBeEnabled();
    await expect(session).toHaveValue(before);
  });
}

test("Go back to a saved version retains the history and allows another attempt", async ({ page }) => {
  await openPage(page, "Session");
  const panel = page.locator(".change-history");
  const restore = panel.getByRole("button", { name: /Go back to the version/ });
  await expect(restore).toBeEnabled();
  await hold(page, "restoreVersionPlan");
  await restore.click();
  await expect(restore).toBeDisabled();
  await expect(restore).toHaveAttribute("aria-busy", "true");
  await expect(panel.getByRole("status")).toContainText("Updating session");
  await expect(panel).toContainText("Earlier route");
  expect(await actionState(page, true)).toBe(1);
  await expect(panel.getByRole("status")).toContainText(rejection);
  await expect(restore).toBeEnabled();
  await expect(panel).toContainText("Earlier route");
});

test("a delayed version check protects the last result and offers another check", async ({ page }) => {
  await openSettings(page, "New versions");
  const panel = page.locator(".updates-panel");
  const check = panel.getByRole("button", { name: "Check now", exact: true });
  await expect(check).toBeEnabled();
  const lastChecked = await panel.locator(".updates-last-checked").innerText();
  await page.evaluate(() => {
    const response = new Promise((_resolve, reject) =>
      Object.assign(window, { __failRound33Update: () => reject(new Error("Fixture offline")) }),
    );
    // Attach a handler before handing the promise to the update hook.
    void response.catch(() => {});
    Object.assign(window, { __updateCheckReleases: response });
  });
  await check.click();
  const pending = panel.getByRole("button", { name: "Checking…", exact: true });
  await expect(pending).toBeDisabled();
  await expect(pending).toHaveAttribute("aria-busy", "true");
  await expect(panel.locator(".updates-last-checked")).toHaveText(lastChecked);
  await page.evaluate(() => (window as Window & { __failRound33Update?: () => void }).__failRound33Update?.());
  await expect(panel).toContainText("Can't check for new versions right now.");
  await expect(check).toBeEnabled();
  await expect(panel.locator(".updates-last-checked")).toHaveText(lastChecked);
});

test("API token replacement shows progress and unlocks after a rejection", async ({ page }) => {
  await page.evaluate(() => {
    const status = { running: false, port: 17891, url: null, token: null };
    Object.assign(window, {
      __TAURI_INTERNALS__: {
        invoke: async (command: string, args?: { action?: string }) => {
          if (command === "http_api_addresses") return [];
          if (command !== "http_api_control") throw new Error("Outside the API panel fixture");
          if (args?.action !== "regenerate") return status;
          await new Promise<void>((resolve) => Object.assign(window, { __releaseRound33Token: resolve }));
          throw "Fixture could not replace the token";
        },
      },
    });
  });
  await openSettings(page, "API");
  const panel = page.getByRole("region", { name: "API", exact: true });
  await panel.getByRole("button", { name: "Generate new token", exact: true }).click();
  const replace = panel.getByRole("button", { name: "Replace API token", exact: true });
  await replace.click();
  await expect(replace).toBeDisabled();
  await expect(replace).toHaveAttribute("aria-busy", "true");
  await expect(panel.locator(".action-feedback-slot")).toContainText("Working");
  await page.evaluate(() => (window as Window & { __releaseRound33Token?: () => void }).__releaseRound33Token?.());
  await expect(panel).toContainText("Fixture could not replace the token");
  await expect(replace).toBeEnabled();
  await expect(panel).toContainText("API stopped");
});

for (const { method, button } of [
  { method: "createRecorder", button: "Create recorder" },
  { method: "startRecorder", button: "Start" },
  { method: "stopRecorder", button: "Stop" },
] as const) {
  test(`${button} keeps the recorder inputs and last status on rejection`, async ({ page }) => {
    await openPage(page, "Recording");
    const panel = page.locator(".recorder-actions");
    const state = panel.locator(".recorder-state");
    await expect(state).toHaveText("idle");
    const lastState = (await state.textContent())!;
    const action = panel.getByRole("button", { name: button, exact: true });
    await action.scrollIntoViewIfNeeded();
    const before = await action.boundingBox();
    await hold(page, method);
    await action.click();
    await expect(action).toBeDisabled();
    await expect(panel.locator(".action-feedback-slot")).toContainText(/Creating|Updating/);
    await expect(state).toHaveText(lastState);
    expect(await actionState(page, true)).toBe(1);
    await expect(panel).toContainText(rejection);
    await expect(action).toBeEnabled();
    await expect(state).toHaveText(lastState);
    expect(await action.boundingBox()).toEqual(before);
  });
}

for (const { method, panelSelector, button, progress } of [
  {
    method: "listDevices",
    panelSelector: ".this-pc-devices",
    button: "Refresh",
    progress: /Refreshing audio endpoints/,
  },
  { method: "checkSetup", panelSelector: ".setup-check", button: "Check again", progress: /Checking again/ },
] as const) {
  test(`${button} shows progress and retains the previous result after a failed read (${method})`, async ({ page }) => {
    await openPage(page, "Status");
    const panel = page.locator(panelSelector);
    const result = panel.locator(method === "listDevices" ? ".this-pc-device-group" : ".setup-check-summary").first();
    await expect(result).toContainText(method === "listDevices" ? "Preview Microphone" : /session/);
    const text = (await result.textContent())!;
    const action = panel.getByRole("button", { name: button, exact: true });
    await expect(action).toBeEnabled();
    await hold(page, method);
    await action.click();
    await expect(action).toBeDisabled();
    await expect(action).toHaveAttribute("aria-busy", "true");
    await expect(panel).toContainText(progress);
    await expect(result).toHaveText(text);
    expect(await actionState(page, true)).toBe(1);
    await expect(panel).toContainText(rejection);
    await expect(action).toBeEnabled();
    await expect(result).toHaveText(text);
  });
}

test("Inspect reports a path refusal beside the field without shifting the panel", async ({ page }, info) => {
  await openSettings(page, "Plug-ins");
  const panel = page.locator(".plugin-scan-panel");
  const path = panel.getByRole("textbox", { name: "Plugin file", exact: true });
  const inspect = panel.getByRole("button", { name: "Inspect path", exact: true });
  await path.fill("C:\\Plugins\\missing.vst3");
  await hold(page, "inspectPlugin", "missing: fixture");
  const before = await inspect.boundingBox();
  await inspect.click();
  await expect(inspect).toBeDisabled();
  await expect(panel).toContainText(/Inspecting/);
  expect(await actionState(page, true)).toBe(1);
  await expect(path).toHaveAttribute("aria-invalid", "true");
  await expect(path).toHaveAccessibleDescription(/file/i);
  await expect(path).toHaveValue("C:\\Plugins\\missing.vst3");
  await expect(inspect).toBeEnabled();
  expect(await inspect.boundingBox()).toEqual(before);
  await panel.screenshot({ path: info.outputPath("plugin-field-error.png") });
});

for (const { method, button } of [
  { method: "authorizeClient", button: "Authorize client" },
  { method: "revokeClient", button: "Revoke" },
] as const) {
  test(`${button} blocks repeat permissions changes and retains the prior client on rejection`, async ({ page }) => {
    await openSettings(page, "AI assistants (MCP)");
    const details = page.locator("[data-client-permissions]");
    if ((await details.getAttribute("open")) === null) await details.locator("summary").click();
    const panel = details.locator(".clients-panel");
    await expect(panel).toContainText("round33-local");
    const field = panel.getByRole("textbox").first();
    await field.fill("round33-new");
    const action = panel.getByRole("button", { name: button, exact: true }).first();
    await hold(page, method);
    await action.click();
    await expect(action).toBeDisabled();
    await expect(panel.locator(".action-feedback-slot")).toContainText("Working");
    expect(await actionState(page, true)).toBe(1);
    await expect(panel).toContainText(rejection);
    await expect(action).toBeEnabled();
    await expect(panel).toContainText("round33-local");
    await expect(field).toHaveValue("round33-new");
  });
}

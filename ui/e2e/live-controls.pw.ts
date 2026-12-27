import { test, expect, type Page } from "./browser-test";
import { openConnectionForm, stereoDemoSession, fitCanvas } from "./workbench";

async function playingRoute(page: Page, mode = "") {
  await page.addInitScript((session) => Object.assign(window, { __routeFixtureSession: session }), stereoDemoSession);
  await page.goto(`/route-harness.html?flags=${mode}`);
  await openConnectionForm(page);
  const editor = page.locator(".workbench-connection-editor");
  for (const [source, target] of [
    ["Microphone · out · 2ch", "Voice gain · in · 2ch"],
    ["Voice gain · out · 2ch", "Headphones · in · 2ch"],
  ]) {
    await editor.getByLabel("Source output port").selectOption({ label: source });
    await editor.getByLabel("Destination input port").selectOption({ label: target });
    await editor.getByRole("button", { name: "Add connection", exact: true }).click();
  }
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  // Choose the devices on the cards, as a user does, then save.
  await page.getByTestId("rf__node-mic").click();
  await page.getByLabel("Input device endpoint").selectOption("capture-preview");
  await page.getByTestId("rf__node-headphones").click();
  await page.getByLabel("Output device endpoint").selectOption("render-preview");
  await page.locator(".topbar").getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/saved.*revision/i);
  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
}

const calls = (page: Page) =>
  page.evaluate(() => (window as unknown as { __routeFixtureCalls(): string[] }).__routeFixtureCalls());

test("live Enabled and Bypass changes retain Play and never call Stop or Start again", async ({ page }) => {
  await playingRoute(page);
  const inspector = page.locator(".main-content > .inspector");
  for (const id of ["mic", "voice", "headphones"]) {
    await page.getByTestId(`rf__node-${id}`).locator(".flow-node-title").click();
    await expect(page.getByRole("tab", { name: "Properties", exact: true })).toHaveAttribute("aria-selected", "true");
    await inspector.getByLabel("Enabled", { exact: true }).uncheck();
    await expect(page.locator(".global-action-message")).toContainText("applied to the playing audio");
    await expect(page.locator(".audio-run-state")).toContainText("Audio running");
    await inspector.getByLabel("Enabled", { exact: true }).check();
    await expect(page.locator(".global-action-message")).toContainText("applied to the playing audio");
  }
  await page.getByTestId("rf__node-voice").locator(".flow-node-title").click();
  await inspector.getByLabel("Bypass", { exact: true }).check();
  await expect(page.locator(".global-action-message")).toContainText("applied to the playing audio");
  await inspector.getByLabel("Bypass", { exact: true }).uncheck();
  await expect(page.locator(".global-action-message")).toContainText("applied to the playing audio");
  const ledger = await calls(page);
  expect(ledger.filter((call) => call === "stop")).toHaveLength(0);
  expect(ledger.filter((call) => call === "start")).toHaveLength(1);
  expect(ledger.filter((call) => call === "commit")).toHaveLength(9);
});

for (const mode of ["reject", "restart"]) {
  test(`live flag ${mode} reports failure without stopping or claiming applied audio`, async ({ page }) => {
    await playingRoute(page, mode);
    await page.getByTestId("rf__node-voice").locator(".flow-node-title").click();
    await page.locator(".main-content > .inspector").getByLabel("Bypass", { exact: true }).click();
    await expect(page.locator(".global-action-message")).toContainText(
      mode === "reject" ? "Fixture commit rejected" : "could not take this change",
    );
    await expect(page.locator(".audio-run-state")).toContainText("Audio running");
    expect((await calls(page)).filter((call) => call === "stop")).toHaveLength(0);
    if (mode === "reject")
      await expect(page.locator(".main-content > .inspector").getByLabel("Bypass", { exact: true })).not.toBeChecked();
  });
}

// Since 0f32e9a7 a live flag commits only that flag against the saved route;
// unsaved topology stays in the draft until an explicit Save.
test("live flags apply only the flag and keep unsaved topology edits in the draft", async ({ page }) => {
  await playingRoute(page);
  const save = page.locator(".topbar").getByRole("button", { name: "Save", exact: true });
  await page.getByRole("tab", { name: "Tools", exact: true }).click();
  await page
    .locator(".tool-card")
    .filter({ has: page.getByText("Gain", { exact: true }) })
    .click();
  await expect(page.getByTestId("rf__node-gain-1")).toBeVisible();
  await expect(save).toBeEnabled();
  await fitCanvas(page);
  await page.getByTestId("rf__node-voice").locator(".flow-node-title").click();
  const bypass = page.locator(".main-content > .inspector").getByRole("checkbox", { name: "Bypass", exact: true });
  await bypass.click();
  await expect(page.locator(".global-action-message")).toContainText("applied to the playing audio");
  await expect(bypass).toBeChecked();
  expect((await calls(page)).filter((call) => call === "commit")).toHaveLength(2);
  // The added Gain was not saved with the flag: it is still on the canvas and Save is still needed.
  await expect(page.getByTestId("rf__node-gain-1")).toBeVisible();
  await expect(save).toBeEnabled();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
  await save.click();
  await expect(page.locator(".global-action-message")).toContainText(/saved.*revision/i);
  await expect(save).toBeDisabled();
  expect((await calls(page)).filter((call) => call === "commit")).toHaveLength(3);
});

import { expect, test } from "./browser-test";
import { fitCanvas, openConnectionForm, stereoDemoSession } from "./workbench";

// Play's answers as the backend gives them (configuration review, defect list):
// an unsaved route that cannot play before it is saved says so in plain words
// (items 12, 13), and a mark on a card goes away when its problem is fixed
// elsewhere or the next refusal is about something else (item 11).
const edge = (id: string, sourceNode: string, destinationNode: string) => ({
  id,
  sourceNode,
  sourcePort: "out",
  destinationNode,
  destinationPort: "in",
  enabled: true,
  matrix: [1, 0, 0, 1],
});
const connected = {
  ...stereoDemoSession,
  edges: [edge("mic-voice", "mic", "voice"), edge("voice-headphones", "voice", "headphones")],
};
const reason = (code: string, nodeIds: string[], message: string) => ({
  code,
  severity: "refusal",
  nodeIds,
  nodeNames: nodeIds,
  message,
  fix: "Fix it, then press Play.",
});
const refusal = (reasons: ReturnType<typeof reason>[]) => ({
  code: -32602,
  message: `${reasons[0]!.message} ${reasons[0]!.fix}`,
  data: {
    code: "invalidRequest",
    fieldPath: null,
    resourceIds: [],
    retryable: false,
    remediation: "Fix it, then press Play.",
    reasons,
  },
});

test("an unsaved Test Signal route is not played from the header, and says to save it", async ({ page }) => {
  await page.goto("/route-harness.html");
  for (const name of ["Test Signal", "Output device"]) {
    await page.getByRole("tab", { name: "Tools" }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText(name, { exact: true }) })
      .click();
  }
  await openConnectionForm(page);
  const sidebar = page.locator(".canvas-keyboard-panel");
  await sidebar.getByLabel("Source output port").selectOption({ label: "Test Signal 1 · out · 2ch" });
  await sidebar.getByLabel("Destination input port").selectOption({ label: "Output device 1 · in · 2ch" });
  await sidebar.getByRole("button", { name: "Add connection", exact: true }).click();
  await fitCanvas(page);
  await page.getByTestId("rf__node-physicalOutput-1").click();
  await page.getByLabel("Output device endpoint").selectOption("render-preview");
  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  const message = page.locator(".global-action-message");
  await expect(message).toContainText("This route can only play once it is saved.");
  await expect(message).toContainText("Save the route, then press Play.");
  await expect(message).not.toContainText("several paths");
  await expect(page.locator(".audio-run-state")).not.toContainText("Audio running");
});

test("a mark about the whole route goes away when another card fixes it", async ({ page }) => {
  const startError = refusal([
    reason("tooManyMixerInputs", ["voice"], "Voice gain has 9 inputs, but a Mixer takes 8."),
  ]);
  await page.addInitScript(
    ({ session, error }) => Object.assign(window, { __routeFixtureSession: session, __routeFixtureStartError: error }),
    { session: connected, error: startError },
  );
  await page.goto("/route-harness.html");
  await page.getByTestId("rf__node-mic").click();
  await page.getByLabel("Input device endpoint").selectOption("capture-preview");
  await page.getByTestId("rf__node-headphones").click();
  await page.getByLabel("Output device endpoint").selectOption("render-preview");
  const voice = page.getByTestId("rf__node-voice");
  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  await expect(voice.locator(".node-issue-tag")).toHaveText("! Cannot play");

  // The Voice card is untouched; a different card (the microphone) changes.
  await page.getByTestId("rf__node-mic").click();
  await page.getByLabel("Input device endpoint").selectOption("");
  await page.getByLabel("Input device endpoint").selectOption("capture-preview");
  await expect(voice.locator(".node-issue-tag")).toHaveCount(1);
  await page.getByRole("tab", { name: "Tools" }).click();
  await page
    .locator(".tool-card")
    .filter({ has: page.getByText("Test Signal", { exact: true }) })
    .click();
  await expect(voice.locator(".node-issue-tag")).toHaveCount(0);
});

test("a refusal that names no card clears the marks of the one before", async ({ page }) => {
  const first = refusal([reason("noOutput", ["voice"], "Voice gain has nowhere to play.")]);
  await page.addInitScript(
    ({ session, error }) => Object.assign(window, { __routeFixtureSession: session, __routeFixtureStartError: error }),
    { session: connected, error: first },
  );
  await page.goto("/route-harness.html");
  await page.getByTestId("rf__node-mic").click();
  await page.getByLabel("Input device endpoint").selectOption("capture-preview");
  await page.getByTestId("rf__node-headphones").click();
  await page.getByLabel("Output device endpoint").selectOption("render-preview");
  const play = page.locator(".topbar").getByRole("button", { name: "Play", exact: true });
  const voice = page.getByTestId("rf__node-voice");
  await play.click();
  await expect(voice.locator(".node-issue-tag")).toHaveText("! Cannot play");

  const second = refusal([reason("unsupportedRoute", [], "This route is wired in a way AudioRouter cannot play yet.")]);
  await page.evaluate((error) => Object.assign(window, { __routeFixtureStartError: error }), second);
  await page.waitForTimeout(500);
  await expect(voice.locator(".node-issue-tag")).toHaveCount(1);
  await play.click();
  await expect(page.locator(".global-action-message")).toContainText("wired in a way AudioRouter cannot play yet");
  await expect(page.locator(".node-issue-tag")).toHaveCount(0);
});

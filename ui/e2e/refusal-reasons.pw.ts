import { setColorTheme, stereoDemoSession } from "./workbench";
import { expect, test } from "./browser-test";

// A session that cannot play says which card is the problem, why and what to
// do (configuration review, WP5): the window writes the backend's reason in
// its own language, marks the card without resizing it, and never shows the
// raw code.
const refusal = {
  code: -32602,
  message: '"Voice gain" has nowhere to play: this session has no output or recorder. Add an Output.',
  data: {
    code: "invalidRequest",
    fieldPath: "nodes/voice",
    resourceIds: ["voice"],
    retryable: false,
    remediation: "Add an Output (or a Recorder) and connect it after this card, then press Play.",
    reasons: [
      {
        code: "noOutput",
        severity: "refusal",
        nodeIds: ["voice"],
        nodeNames: ["Voice gain"],
        message: '"Voice gain" has nowhere to play: this session has no output or recorder.',
        fix: "Add an Output (or a Recorder) and connect it after this card, then press Play.",
      },
    ],
  },
};

// The default route cards are connected, so Play needs a device on each.
const edge = (id: string, sourceNode: string, destinationNode: string) => ({
  id,
  sourceNode,
  sourcePort: "out",
  destinationNode,
  destinationPort: "in",
  enabled: true,
  matrix: [1, 0, 0, 1],
});
const connectedSession = {
  ...stereoDemoSession,
  edges: [edge("mic-voice", "mic", "voice"), edge("voice-headphones", "voice", "headphones")],
};

test("a refused Play writes the reason, marks the card, until Play works", async ({ page }, testInfo) => {
  await page.addInitScript(
    ({ session, startError }) => {
      Object.assign(window, { __routeFixtureSession: session, __routeFixtureStartError: startError });
    },
    { session: connectedSession, startError: refusal },
  );
  await page.goto("/route-harness.html");
  // Choose the devices on the cards, as a user does.
  await page.getByTestId("rf__node-mic").click();
  await page.getByLabel("Input device endpoint").selectOption("capture-preview");
  await page.getByTestId("rf__node-headphones").click();
  await page.getByLabel("Output device endpoint").selectOption("render-preview");
  const card = page.getByTestId("rf__node-voice");
  const before = (await card.boundingBox())!;
  const topbar = (await page.locator(".topbar").boundingBox())!;

  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  const message = page.locator(".global-action-message");
  await expect(message).toContainText("\u201cVoice gain\u201d has nowhere to play");
  await expect(message).toContainText("press Play.");
  await expect(message).not.toContainText("noOutput");
  await expect(message).not.toContainText("invalidRequest");
  const tag = card.locator(".node-issue-tag");
  await expect(tag).toHaveText("! Cannot play");
  await expect(tag).toHaveAttribute("title", /nowhere to play/);
  await expect(card).toHaveClass(/has-node-issue/);
  // The mark takes no room: the card and the top bar stay where they were.
  expect(await card.boundingBox()).toEqual(before);
  expect(await page.locator(".topbar").boundingBox()).toEqual(topbar);
  await expect(page.getByTestId("rf__node-headphones").locator(".node-issue-tag")).toHaveCount(0);

  for (const theme of ["dark", "light", "high-contrast"]) {
    await setColorTheme(page, theme);
    await page.screenshot({
      path: testInfo.outputPath(`refusal-reason-${theme}.png`),
      clip: { x: before.x - 16, y: before.y - 24, width: before.width + 32, height: before.height + 40 },
    });
    await expect(tag).toBeVisible();
  }

  // Once Play works, the mark goes away.
  await page.evaluate(() => Object.assign(window, { __routeFixtureStartError: undefined }));
  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
  await expect(tag).toHaveCount(0);
});

import { expect, test } from "./browser-test";
import { stereoDemoSession } from "./workbench";

// An older saved route: its cards have no device of their own, but the user had
// chosen devices in the old troubleshooting panel (a remembered hint). Play no
// longer reads that hint. It refuses, names the card, marks it and opens its
// Properties; one choice per card, then Play works (configuration review WP3).
const edge = (id: string, sourceNode: string, destinationNode: string) => ({
  id,
  sourceNode,
  sourcePort: "out",
  destinationNode,
  destinationPort: "in",
  enabled: true,
  matrix: [1, 0, 0, 1],
});
const session = {
  ...stereoDemoSession,
  edges: [edge("mic-voice", "mic", "voice"), edge("voice-headphones", "voice", "headphones")],
};

test("a saved route whose cards have no device names the card, and one choice per card plays it", async ({ page }) => {
  await page.addInitScript((saved) => {
    localStorage.setItem(
      `audiorouter.ui.endpoint-binding.${saved.id}`,
      JSON.stringify({ captureEndpointId: "capture-preview", renderEndpointId: "render-preview" }),
    );
    Object.assign(window, { __routeFixtureSession: saved });
  }, session);
  await page.goto("/route-harness.html");
  const play = page.locator(".topbar").getByRole("button", { name: "Play", exact: true });
  const message = page.locator(".global-action-message");
  const mic = page.getByTestId("rf__node-mic");
  const headphones = page.getByTestId("rf__node-headphones");

  // The remembered hint is not a choice: Play names the first card without a device.
  await play.click();
  await expect(message).toContainText("No device or application is chosen for \u201cMicrophone\u201d.");
  await expect(message).toContainText("Open its Properties and choose one, or turn the card off.");
  await expect(message).toContainText("1 more problem");
  await expect(message).not.toContainText("invalidRequest");
  await expect(mic.locator(".node-issue-tag")).toHaveText("! Cannot play");
  await expect(headphones.locator(".node-issue-tag")).toHaveText("! Cannot play");
  await expect(page.getByRole("tab", { name: "Properties", exact: true })).toHaveAttribute("aria-selected", "true");
  await expect(mic).toHaveClass(/selected/);

  // One choice on the Microphone card clears its mark; Play then names the output.
  await page.getByLabel("Input device endpoint").selectOption("capture-preview");
  await play.click();
  await expect(message).toContainText("No device or application is chosen for \u201cHeadphones\u201d.");
  await expect(mic.locator(".node-issue-tag")).toHaveCount(0);
  await expect(headphones).toHaveClass(/selected/);

  // The last choice plays the route, with no Save in between (one microphone,
  // one output and a straight chain are previewed from the unsaved edit).
  await page.getByLabel("Output device endpoint").selectOption("render-preview");
  await play.click();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
  await expect(headphones.locator(".node-issue-tag")).toHaveCount(0);
});

test("a card with no device that is connected to nothing does not stop the route", async ({ page }) => {
  const idle = {
    ...stereoDemoSession.nodes[0]!,
    id: "idle-mic",
    name: "Microphone 2",
    parameters: {},
  };
  const withIdleCard = {
    ...session,
    nodes: [
      ...session.nodes.map((node) =>
        node.kind === "physicalInput" || node.kind === "physicalOutput"
          ? {
              ...node,
              parameters: { endpointId: node.kind === "physicalInput" ? "capture-preview" : "render-preview" },
            }
          : node,
      ),
      idle,
    ],
  };
  await page.addInitScript((saved) => Object.assign(window, { __routeFixtureSession: saved }), withIdleCard);
  await page.goto("/route-harness.html");
  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
  await expect(page.getByTestId("rf__node-idle-mic").locator(".node-issue-tag")).toHaveCount(0);
});

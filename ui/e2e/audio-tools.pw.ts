import type { Page } from "@playwright/test";
import { expect, test } from "./browser-test";
import { fitCanvas } from "./workbench";
import { openConnectionForm, setColorTheme, openSettings, openPage } from "./workbench";

test("top-bar audio status stays visible without privacy mute or Route status in all themes", async ({
  page,
}, testInfo) => {
  await page.goto("/route-harness.html");
  await page.setViewportSize({ width: 1280, height: 720 });
  const status = page.locator(".audio-run-state");
  await expect(status).toBeVisible();
  await expect(page.getByRole("button", { name: "Microphone muted" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Mute microphone" })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Compact route status" })).toHaveCount(0);
  const topBarHeight = (await page.locator(".topbar").boundingBox())?.height;
  await page.getByRole("tab", { name: "Tools" }).click();
  await openSettings(page, "Logs and support");
  await expect(page.getByRole("heading", { name: "Client diagnostics" })).toBeVisible();
  await expect(page.locator(".compact-status-panel")).toHaveCount(0);
  expect(Math.abs((await page.locator(".topbar").boundingBox())!.height - topBarHeight!)).toBeLessThan(1);
  await expect(page.locator(".session-flow-canvas")).toBeInViewport();
  for (const theme of ["dark", "light", "high-contrast"]) {
    await setColorTheme(page, theme);
    await expect(status).toBeVisible();
    await expect(page.getByRole("region", { name: "Compact route status" })).toHaveCount(0);
    await page.locator(".topbar").screenshot({ path: testInfo.outputPath(`topbar-status-${theme}.png`) });
  }
});

test.beforeEach(async ({ page }) => {
  await page.goto("/harness.html");
  await expect(page.getByLabel("Signal-flow graph")).toBeVisible();
});

test("every supported source, processor, and destination can be added to the live graph UI", async ({ page }) => {
  const labels = [
    "Test Signal",
    "Audio file",
    "Input device",
    "Output device",
    "Gain",
    "Mixer",
    "Recorder",
    "Mute",
    "Meter",
    "Advanced EQ",
    "Compressor",
    "Gate",
    "Limiter",
    "Sync (delay)",
    "Graphic EQ",
    "Pitch shift",
  ];
  for (const label of labels)
    await page.locator(".canvas-library").getByRole("button", { name: label, exact: true }).click();
  for (const label of labels.map((item) =>
    item === "Input device"
      ? "Input device"
      : item === "Output device"
        ? "Output device"
        : item === "Sync (delay)"
          ? "Sync"
          : item,
  ))
    await expect(page.locator(".react-flow__node").filter({ hasText: label }).first(), `node ${label}`).toBeVisible();
});

test("a complex multi-source processing set preserves node types and supports modifier edits", async ({ page }) => {
  for (const label of [
    "Input device",
    "Input device",
    "Mixer",
    "Gain",
    "Advanced EQ",
    "Compressor",
    "Limiter",
    "Meter",
    "Mute",
    "Output device",
    "Recorder",
  ]) {
    await page.locator(".canvas-library").getByRole("button", { name: label, exact: true }).click();
  }
  await page.addStyleTag({ content: ".canvas-library { display: none !important; }" });
  await expect(page.locator(".react-flow__node")).toHaveCount(14);
  for (const existing of ["Microphone", "Voice gain", "Headphones"])
    await expect(page.locator(".react-flow__node").filter({ hasText: existing }).first()).toBeAttached();
  await expect(page.getByText(/visual check only/)).toBeVisible();
  const node = (name: string) =>
    page.getByText(name, { exact: true }).locator("xpath=ancestor::div[contains(@class,'react-flow__node')][1]");
  for (const label of [
    "Input device 1",
    "Input device 2",
    "Mixer 1",
    "Gain 1",
    "Advanced EQ 1",
    "Compressor 1",
    "Limiter 1",
    "Meter 1",
    "Output device 1",
    "Recorder 1",
  ]) {
    await expect(page.locator(".react-flow__node").filter({ hasText: label }).first()).toBeAttached();
  }
  const addedMute = node("Mute");
  const mute = addedMute.getByRole("button", { name: /live, click to mute/i });
  await mute.click();
  await expect(addedMute.getByRole("button", { name: /muted, click to unmute/i })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});

test("every sender has blue start handles and only orange receivers appear during a drag", async ({
  page,
}, testInfo) => {
  await page.locator(".canvas-library").getByRole("button", { name: "Output device", exact: true }).click();
  await page.addStyleTag({ content: ".canvas-library { display: none !important; }" });
  const sourceNode = page.locator(".react-flow__node.flow-node-input").filter({ hasText: "Microphone" }).first();
  const targetNode = page.locator(".react-flow__node").filter({ hasText: "Output device" }).last();
  const canvasElement = page.locator(".session-flow-canvas");
  const canvas = await canvasElement.boundingBox();
  if (!canvas) throw new Error("Signal-flow canvas is not visible");
  const moveNode = async (node: typeof sourceNode, x: number, y: number) => {
    const box = await node.locator(".flow-node-title").boundingBox();
    if (!box) throw new Error("Graph node is not visible");
    await page.mouse.move(box.x + Math.min(box.width / 2, 80), box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(x, y, { steps: 12 });
    await page.mouse.up();
  };
  await moveNode(
    page.locator(".react-flow__node").filter({ hasText: "Microphone" }).first(),
    canvas.x + 140,
    canvas.y + 130,
  );
  await moveNode(
    page.locator(".react-flow__node").filter({ hasText: "Voice gain" }).first(),
    canvas.x + canvas.width / 2,
    canvas.y + 130,
  );
  await moveNode(
    page.locator(".react-flow__node").filter({ hasText: "Headphones" }).first(),
    canvas.x + canvas.width - 140,
    canvas.y + 130,
  );
  await moveNode(sourceNode, canvas.x + 200, canvas.y + canvas.height * 0.72);
  await moveNode(targetNode, canvas.x + canvas.width - 200, canvas.y + canvas.height * 0.72);

  const input = targetNode.locator('.react-flow__handle.target[data-debug-direction="target"][data-debug-side="left"]');
  const output = sourceNode.locator(
    '.react-flow__handle.source[data-debug-direction="source"][data-debug-side="right"]',
  );
  const allInputs = page.locator('.session-flow-canvas .react-flow__handle[data-debug-direction="target"]');
  const allOutputs = page.locator('.session-flow-canvas .react-flow__handle[data-debug-direction="source"]');
  const inputBox = await input.boundingBox();
  const outputBox = await output.boundingBox();
  const sourceNodeId = await sourceNode.getAttribute("data-id");
  const targetNodeId = await targetNode.getAttribute("data-id");
  if (!inputBox || !outputBox) throw new Error("Input/output handles are not positioned");
  if (!sourceNodeId || !targetNodeId) throw new Error("Graph node identities are missing");
  await expect(canvasElement).toHaveAttribute("data-connection-mode", "idle");
  await expect(output).not.toHaveCSS("opacity", "0");
  await expect(input).toHaveCSS("opacity", "0");
  for (const theme of ["dark", "light", "high-contrast"]) {
    await page.evaluate((value) => {
      document.body.className = value === "dark" ? "" : `theme-${value}`;
    }, theme);
    for (let index = 0; index < (await allOutputs.count()); index += 1) {
      const handle = allOutputs.nth(index);
      await expect(handle).not.toHaveCSS("opacity", "0");
    }
    for (let index = 0; index < (await allInputs.count()); index += 1)
      await expect(allInputs.nth(index)).toHaveCSS("opacity", "0");
    await page.screenshot({ path: testInfo.outputPath(`connectors-${theme}-idle.png`) });
  }
  await page.evaluate(() => {
    document.body.className = "";
  });

  const beforeSourceStart = await page.locator(".react-flow__edges .react-flow__edge").count();
  const onSourceStartConnect = page.waitForEvent("console", {
    predicate: (message) => message.text().includes("[Harness] onConnect"),
  });
  await page.mouse.move(outputBox.x + outputBox.width / 2, outputBox.y + outputBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(outputBox.x + outputBox.width / 2 + 12, outputBox.y + outputBox.height / 2, { steps: 2 });
  await expect(canvasElement).toHaveAttribute("data-connection-mode", "from-output");
  await expect(output).toHaveCSS("opacity", "0");
  await expect(input).not.toHaveCSS("opacity", "0");
  for (const theme of ["dark", "light", "high-contrast"]) {
    await page.evaluate((value) => {
      document.body.className = value === "dark" ? "" : `theme-${value}`;
    }, theme);
    for (let index = 0; index < (await allOutputs.count()); index += 1)
      await expect(allOutputs.nth(index)).toHaveCSS("opacity", "0");
    for (let index = 0; index < (await allInputs.count()); index += 1)
      await expect(allInputs.nth(index)).not.toHaveCSS("opacity", "0");
    await page.screenshot({ path: testInfo.outputPath(`connectors-${theme}-sending.png`) });
  }
  await page.mouse.move(inputBox.x + inputBox.width / 2, inputBox.y + inputBox.height / 2, { steps: 12 });
  await page.mouse.up();
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(beforeSourceStart + 1, {
    timeout: 3000,
  });
  const sourceStartConnectionLog = await onSourceStartConnect;
  const sourceStartConnection = (await sourceStartConnectionLog.args()[1]?.jsonValue()) as
    { source?: string; target?: string } | undefined;
  expect(sourceStartConnection).toMatchObject({ source: sourceNodeId, target: targetNodeId });
  await expect(canvasElement).toHaveAttribute("data-connection-mode", "idle");
  await expect(output).not.toHaveCSS("opacity", "0");
  await expect(input).toHaveCSS("opacity", "0");
});

test("a second source to a physical output gets an undoable visible mixer", async ({ page }) => {
  await page.goto("/route-harness.html");
  await page.getByRole("tab", { name: "Tools" }).click();
  await page
    .locator(".tool-card")
    .filter({ has: page.getByText("Input device", { exact: true }) })
    .first()
    .click();
  await page.locator(".tool-card").filter({ hasText: "Test Signal" }).first().click();
  const editor = page.locator(".workbench-connection-editor");
  await openConnectionForm(page);
  await editor
    .getByRole("combobox", { name: "Source output port" })
    .selectOption({ label: "Input device 1 · out · 2ch" });
  await editor
    .getByRole("combobox", { name: "Destination input port" })
    .selectOption({ label: "Headphones · in · 2ch" });
  await editor.getByRole("button", { name: "Add connection" }).click();
  await editor
    .getByRole("combobox", { name: "Source output port" })
    .selectOption({ label: "Test Signal 1 · out · 2ch" });
  await editor.getByRole("button", { name: "Add connection" }).click();
  await expect(page.locator(".global-action-message")).toContainText(
    "Added a Mixer so Input device 1 and Test Signal 1 can share Headphones",
  );
  await expect(page.locator(".react-flow__node").filter({ hasText: "Mixer" })).toBeVisible();
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(3);
  await page.getByRole("tab", { name: "Session" }).click();
  await page.locator(".topbar").getByRole("button", { name: "Undo", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText("Undid the last change");
  await expect(page.locator(".react-flow__node").filter({ hasText: "Mixer" })).toHaveCount(0);
});

test("EQ can fan out through Mixer and that Mixer can take over the same physical output", async ({ page }) => {
  await page.goto("/route-harness.html");
  await page.getByRole("tab", { name: "Tools" }).click();
  for (const label of ["Input device", "Input device", "Advanced EQ", "Mixer", "Output device"]) {
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText(label, { exact: true }) })
      .first()
      .click();
  }
  await page.addStyleTag({ content: ".canvas-library { display: none !important; }" });
  await fitCanvas(page);
  const node = (name: string) => page.locator(".react-flow__node").filter({ hasText: name }).last();
  const canvas = page.locator(".session-flow-canvas");
  const canvasBox = await canvas.boundingBox();
  if (!canvasBox) throw new Error("Signal-flow canvas is not visible");
  const moveNode = async (target: ReturnType<typeof node>, x: number, y = 0.4) => {
    const title = await target.locator(".flow-node-title").boundingBox();
    if (!title) throw new Error("Graph node title is not positioned");
    await page.mouse.move(title.x + title.width / 2, title.y + title.height / 2);
    await page.mouse.down();
    await page.mouse.move(x, canvasBox.y + canvasBox.height * y, { steps: 10 });
    await page.mouse.up();
  };
  const connect = async (source: ReturnType<typeof node>, target: ReturnType<typeof node>, edgeDelta = 1) => {
    const output = source.locator('.react-flow__handle.source[data-debug-side="right"]');
    const input = target.locator('.react-flow__handle.target[data-debug-side="left"]');
    const before = await page.locator(".react-flow__edges .react-flow__edge").count();
    const inputBox = await input.boundingBox();
    const outputBox = await output.boundingBox();
    if (!inputBox || !outputBox) throw new Error("Connection handles are not positioned");
    const start = { x: outputBox.x + outputBox.width / 2, y: outputBox.y + outputBox.height / 2 };
    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(start.x + 12, start.y, { steps: 2 });
    await expect(canvas).toHaveAttribute("data-connection-mode", "from-output");
    await page.mouse.move(inputBox.x + inputBox.width / 2, inputBox.y + inputBox.height / 2, { steps: 12 });
    await page.mouse.up();
    await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(before + edgeDelta, {
      timeout: 2000,
    });
  };
  const source = node("Input device 1");
  const secondSource = node("Input device 2");
  const eq = node("Advanced EQ 1");
  const mixer = node("Mixer 1");
  const output = node("Output device 1");
  await moveNode(source, canvasBox.x + 80, 0.2);
  await moveNode(secondSource, canvasBox.x + 80, 0.75);
  await moveNode(eq, canvasBox.x + 330, 0.75);
  await moveNode(mixer, canvasBox.x + 580, 0.35);
  await moveNode(output, canvasBox.x + 750, 0.75);
  await connect(source, mixer);
  await connect(secondSource, eq);
  await connect(eq, output);
  await connect(eq, mixer);
  await connect(mixer, output, 0);

  await expect(page.locator(".global-action-message")).toContainText(
    "removed the direct Advanced EQ 1 branch so the same signal is not heard twice",
  );
  await expect(page.locator(".react-flow__node").filter({ hasText: "Mixer 2" })).toHaveCount(0);
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(4);
  await expect(mixer.getByLabel("Mixer sums 2 connected inputs")).toBeVisible();
});

test("a processing output can feed more than one destination", async ({ page }) => {
  await page.goto("/route-harness.html");
  await page.getByRole("tab", { name: "Tools" }).click();
  for (const label of ["Input device", "Gain", "Output device", "Output device"]) {
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText(label, { exact: true }) })
      .first()
      .click();
  }
  await page.addStyleTag({ content: ".canvas-library { display: none !important; }" });
  await fitCanvas(page);
  const node = (name: string) => page.locator(".react-flow__node").filter({ hasText: name }).last();
  const canvas = page.locator(".session-flow-canvas");
  const canvasBox = await canvas.boundingBox();
  if (!canvasBox) throw new Error("Signal-flow canvas is not visible");
  const moveNode = async (target: ReturnType<typeof node>, x: number, y: number) => {
    const title = await target.locator(".flow-node-title").boundingBox();
    if (!title) throw new Error("Graph node title is not positioned");
    await page.mouse.move(title.x + title.width / 2, title.y + title.height / 2);
    await page.mouse.down();
    await page.mouse.move(x, canvasBox.y + canvasBox.height * y, { steps: 10 });
    await page.mouse.up();
  };
  const connect = async (source: ReturnType<typeof node>, target: ReturnType<typeof node>) => {
    const output = source.locator('.react-flow__handle.source[data-debug-side="right"]');
    const input = target.locator('.react-flow__handle.target[data-debug-side="left"]');
    const before = await page.locator(".react-flow__edges .react-flow__edge").count();
    const inputBox = await input.boundingBox();
    const outputBox = await output.boundingBox();
    if (!inputBox || !outputBox) throw new Error("Connection handles are not positioned");
    const start = { x: outputBox.x + outputBox.width / 2, y: outputBox.y + outputBox.height / 2 };
    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(start.x + 12, start.y, { steps: 2 });
    await page.mouse.move(inputBox.x + inputBox.width / 2, inputBox.y + inputBox.height / 2, { steps: 12 });
    await page.mouse.up();
    await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(before + 1, { timeout: 2000 });
  };
  const input = node("Input device 1");
  const gain = node("Gain 1");
  const firstOutput = node("Output device 1");
  const secondOutput = node("Output device 2");
  // Wide spacing: a card can land a few pixels short of the pointer under load, and touching cards put
  // the output and input dots on the same spot, leaving nothing to drag between them.
  await moveNode(input, canvasBox.x + 80, 0.5);
  await moveNode(gain, canvasBox.x + 420, 0.5);
  await moveNode(firstOutput, canvasBox.x + 740, 0.25);
  await moveNode(secondOutput, canvasBox.x + 740, 0.75);
  await connect(input, gain);
  await connect(gain, firstOutput);
  await connect(gain, secondOutput);
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(3);
});

test("Properties keeps selected node controls in a full-height sidebar", async ({ page }) => {
  await page.goto("/route-harness.html");
  const canvasBefore = await page.locator("#signal-flow-panel").boundingBox();
  const sidebarBefore = await page.locator(".right-workbench").boundingBox();
  await page.getByRole("tab", { name: "Properties" }).click();
  await page.locator(".react-flow__node").filter({ hasText: "Headphones" }).click();
  const sidebar = page.locator(".right-workbench");
  const inspector = page.locator(".main-content > .inspector");
  await expect(inspector.getByRole("heading", { name: "Headphones" })).toBeVisible();
  const bounds = await Promise.all([sidebar.boundingBox(), inspector.boundingBox()]);
  if (!bounds[0] || !bounds[1]) throw new Error("Properties sidebar has no measurable layout");
  expect(bounds[1].height).toBeGreaterThan(bounds[0].height * 0.55);
  expect(Math.abs(bounds[0].height - sidebarBefore!.height)).toBeLessThan(3);
  expect(
    Math.abs((await page.locator("#signal-flow-panel").boundingBox())!.height - canvasBefore!.height),
  ).toBeLessThan(3);
});

test("a complex multi-source set can be added and its mute control responds", async ({ page }) => {
  const kinds = [
    "Input device",
    "Input device",
    "Mixer",
    "Gain",
    "Advanced EQ",
    "Compressor",
    "Limiter",
    "Meter",
    "Mute",
    "Output device",
    "Recorder",
  ];
  for (const label of kinds)
    await page.locator(".canvas-library").getByRole("button", { name: label, exact: true }).click();
  await page.addStyleTag({ content: ".canvas-library { display: none !important; }" });
  const muteNode = page.getByTestId("rf__node-mute-1");
  await expect(page.getByText("No inputs connected")).toBeVisible();
  const mute = muteNode.getByRole("button", { name: /live, click to mute/i });
  await mute.click();
  await expect(muteNode.getByRole("button", { name: /muted, click to unmute/i })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});

test("every built-in modifier exposes working enable and bypass draft controls", async ({ page }) => {
  await page.goto("/route-harness.html");
  const modifiers: [string, string][] = [
    ["Gain", "gain"],
    ["Mute", "mute"],
    ["Meter", "meter"],
    ["Advanced EQ", "parametricEq"],
    ["Compressor", "compressor"],
    ["Gate", "gate"],
    ["Limiter", "limiter"],
    ["Sync (delay)", "delay"],
    ["Graphic EQ", "graphicEq"],
    ["Pitch shift", "pitch"],
  ];
  for (const [label] of modifiers) {
    await page.getByRole("tab", { name: "Tools" }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText(label, { exact: true }) })
      .click();
  }
  await fitCanvas(page);
  await page.getByRole("button", { name: "Close the map" }).click();
  const inspector = page.locator(".main-content > .inspector");
  for (const [, kind] of modifiers) {
    const node = page.getByTestId(`rf__node-${kind}-1`);
    await node.click();
    await page.getByRole("tab", { name: "Properties" }).click();
    await expect(page.getByRole("tab", { name: "Properties" })).toHaveAttribute("aria-selected", "true");
    const enabled = inspector.getByRole("checkbox", { name: "Enabled", exact: true });
    await enabled.uncheck();
    await expect(enabled).not.toBeChecked();
    await enabled.check();
    await expect(enabled).toBeChecked();
    const bypass = inspector.getByRole("checkbox", { name: "Bypass", exact: true });
    await bypass.check();
    await expect(bypass).toBeChecked();
    await bypass.uncheck();
    await expect(bypass).not.toBeChecked();
  }
});

test("adding tools stays on Tools, and Delete can be undone before saving", async ({ page }) => {
  await page.goto("/route-harness.html");
  const tools = page.getByRole("tab", { name: "Tools" });
  await tools.click();
  await page.locator(".tool-card").filter({ hasText: "Gain" }).first().click();
  await expect(tools).toHaveAttribute("aria-selected", "true");
  await page.locator(".tool-card").filter({ hasText: "Mute" }).first().click();
  await expect(tools).toHaveAttribute("aria-selected", "true");
  const gain = page.getByTestId("rf__node-gain-1");
  // The view followed Mute, the newer card.
  await fitCanvas(page);
  await gain.click();
  await gain.press("Delete");
  await expect(gain).toHaveCount(0);
  await page.locator(".topbar").getByRole("button", { name: "Undo", exact: true }).click();
  await expect(page.getByTestId("rf__node-gain-1")).toBeVisible();
});

test("Audio File imports WAV media through the upload contract and exposes loop and transport state", async ({
  page,
}) => {
  await page.goto("/route-harness.html");
  await page.getByRole("tab", { name: "Tools" }).click();
  await page.locator(".tool-card").filter({ hasText: "Audio file" }).first().click();
  const node = page.getByTestId("rf__node-audioFile-1");
  await node.click();
  await page.getByRole("tab", { name: "Properties" }).click();
  const inspector = page.locator(".main-content > .inspector");
  const filePicker = inspector.getByLabel("Choose WAV or MP3");
  await filePicker.setInputFiles({
    name: "calibration.wav",
    mimeType: "audio/wav",
    buffer: Buffer.from([82, 73, 70, 70]),
  });
  await expect(inspector.getByText(/calibration\.wav · 1 sec · 1 channel/)).toBeVisible();
  await expect(inspector.getByRole("button", { name: "Play", exact: true })).toBeEnabled();
  await expect(inspector.getByRole("button", { name: "Stop", exact: true })).toBeDisabled();
  await inspector.getByLabel("Loop").check();
  await expect(inspector.getByLabel("Loop")).toBeChecked();
  await page.getByRole("tab", { name: "Tools" }).click();
  await page
    .locator(".tool-card")
    .filter({ has: page.getByText("Output device", { exact: true }) })
    .first()
    .click();
  await openConnectionForm(page);
  const setup = page.locator(".canvas-keyboard-panel");
  await setup.getByLabel("Source output port").selectOption({ label: "Audio file 1 · out · 2ch" });
  await setup.getByLabel("Destination input port").selectOption({ label: "Output device 1 · in · 2ch" });
  await setup.getByRole("button", { name: "Add connection", exact: true }).click();
  await page.getByRole("tab", { name: "Session" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Route saved \(revision 8\)/);
  // A filename-only update used to erase mediaId, leaving this disabled forever.
  await expect(node.getByRole("button", { name: /Play audio file/i })).toBeEnabled();
});

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`Sound Check guidance and reserved status area render in ${theme}`, async ({ page }, testInfo) => {
    await page.addInitScript((theme) => localStorage.setItem("audiorouter.ui.theme", theme), theme);
    await page.goto("/route-harness.html");
    await page.getByRole("tab", { name: "Tools" }).click();
    await page.locator(".tool-card").filter({ hasText: "Audio file" }).first().click();
    await page.getByTestId("rf__node-audioFile-1").click();
    await page.getByRole("tab", { name: "Properties" }).click();

    const inspector = page.locator(".main-content > .inspector");
    const soundCheck = inspector.getByRole("region", { name: "Sound Check" });
    await expect(soundCheck).toContainText("Recording stops after 10 seconds or when you stop it.");
    await expect(soundCheck.getByRole("button", { name: "Record Sound Check" })).toBeDisabled();
    const status = inspector.locator(".audio-file-editor-status");
    const statusHeight = await status.evaluate((element) => Number.parseFloat(getComputedStyle(element).height));
    expect(statusHeight).toBeGreaterThan(70);
    await inspector.screenshot({ path: testInfo.outputPath(`sound-check-${theme}.png`) });
  });
}

test("Advanced EQ edits filter points in properties", async ({ page }) => {
  await page.goto("/route-harness.html");
  await page.getByRole("tab", { name: "Tools" }).click();
  await page
    .locator(".tool-card")
    .filter({ has: page.locator("strong", { hasText: /^Advanced EQ$/ }) })
    .click();
  await page.getByRole("tab", { name: "Properties" }).click();
  const editor = page.getByRole("region", { name: "Advanced EQ editor" });
  await expect(editor.getByText("0 of 16 points active")).toBeVisible();
  await editor.getByRole("button", { name: "Add point" }).click();
  await expect(editor.getByText("1 of 16 points active")).toBeVisible();
  await editor.getByLabel("EQ filter type").selectOption("notch");
  await editor.getByLabel("EQ frequency Hz").fill("120");
  await expect(editor.getByLabel("EQ frequency Hz")).toHaveValue("120");
  await expect(editor.locator(".advanced-eq-curve")).toBeVisible();
  await page.screenshot({ path: `${process.env.TEMP}/audiorouter-designer-review/advanced-eq.png`, fullPage: false });
  const point = editor.locator(".advanced-eq-point circle").first();
  const bounds = await point.boundingBox();
  if (!bounds) throw new Error("EQ point is not visible for dragging");
  const centerX = bounds.x + bounds.width / 2;
  const centerY = bounds.y + bounds.height / 2;
  await page.mouse.move(centerX, centerY);
  await page.mouse.down();
  await page.mouse.move(centerX + 36, centerY, { steps: 5 });
  await page.mouse.up();
  await expect(editor.getByLabel("EQ frequency Hz")).not.toHaveValue("120");
  await editor.getByLabel("EQ filter type").selectOption("peaking");
  const graph = await editor.locator(".advanced-eq-graph").boundingBox();
  if (!graph) throw new Error("EQ graph is not visible for vertical drag qualification");
  const movedAnchor = await point.boundingBox();
  if (!movedAnchor) throw new Error("EQ point anchor is not visible after dragging");
  const anchorX = movedAnchor.x + movedAnchor.width / 2;
  const anchorY = movedAnchor.y + movedAnchor.height / 2;
  await page.mouse.move(anchorX, anchorY);
  await page.mouse.down();
  await page.mouse.move(anchorX, graph.y + graph.height * (190 / 248), { steps: 8 });
  await page.mouse.up();
  await expect(editor.getByLabel("EQ gain dB")).toHaveValue("-12");
  await editor.getByRole("button", { name: "Remove point" }).click();
  await expect(editor.getByText("0 of 16 points active")).toBeVisible();
});

test("the workspace plans and commits a connected multi-input processing route", async ({ page }) => {
  await page.goto("/route-harness.html");
  await expect(page.locator(".audio-run-state")).toContainText("Audio stopped");
  const addTool = async (name: string) => {
    await page.getByRole("tab", { name: "Tools" }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText(name, { exact: true }) })
      .click();
  };
  for (const name of [
    "Test Signal",
    "Input device",
    "Audio file",
    "Mixer",
    "Gain",
    "Advanced EQ",
    "Compressor",
    "Limiter",
    "Mute",
    "Meter",
    "Recorder",
    "Output device",
  ]) {
    await addTool(name);
  }
  await page.getByRole("tab", { name: "Tools" }).click();
  await page.locator(".tool-card").filter({ hasText: "Application source" }).click();
  await page.getByRole("button", { name: "Add running app" }).click();
  await expect(page.getByTestId("rf__node-application-capture-1")).toBeVisible();
  await page.getByRole("tab", { name: "Session" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Preview planner: connect an input to an output/);

  await openConnectionForm(page);
  const connect = async (sourcePort: string, destinationPort: string) => {
    const editor = page.locator(".workbench-connection-editor");
    await editor.getByLabel("Source output port").selectOption({ label: sourcePort });
    await editor.getByLabel("Destination input port").selectOption({ label: destinationPort });
    await editor.getByRole("button", { name: "Add connection", exact: true }).click();
    await expect(page.locator(".global-action-message")).toContainText(/Connection added/);
  };
  await connect("Test Signal 1 · out · 2ch", "Mixer 1 · in · 2ch");
  await connect("Input device 1 · out · 2ch", "Mixer 1 · in · 2ch");
  await connect("Audio file 1 · out · 2ch", "Mixer 1 · in · 2ch");
  await connect("Music.exe capture 1 · out · 2ch", "Mixer 1 · in · 2ch");
  await connect("Mixer 1 · out · 2ch", "Gain 1 · in · 2ch");
  await connect("Gain 1 · out · 2ch", "Advanced EQ 1 · in · 2ch");
  await connect("Advanced EQ 1 · out · 2ch", "Compressor 1 · in · 2ch");
  await connect("Compressor 1 · out · 2ch", "Limiter 1 · in · 2ch");
  await connect("Limiter 1 · out · 2ch", "Mute 1 · in · 2ch");
  await connect("Mute 1 · out · 2ch", "Meter 1 · in · 2ch");
  await connect("Mute 1 · out · 2ch", "Recorder 1 · in · 2ch");
  await connect("Mute 1 · out · 2ch", "Output device 1 · in · 2ch");
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(12);
  await page.screenshot({
    path: `${process.env.TEMP}/audiorouter-designer-review/workspace-complex-route.png`,
    fullPage: false,
  });
  await page.getByRole("tab", { name: "Session" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Route saved \(revision 8\)/);
});

test("a simple Test Signal to Output Device route can be planned and committed", async ({ page }) => {
  await page.goto("/route-harness.html");
  const addTool = async (name: string) => {
    await page.getByRole("tab", { name: "Tools" }).click();
    await page
      .locator(".tool-card")
      .filter({ has: page.getByText(name, { exact: true }) })
      .click();
  };
  await addTool("Test Signal");
  await addTool("Output device");
  await openConnectionForm(page);
  const setup = page.locator(".canvas-keyboard-panel");
  await setup.getByLabel("Source output port").selectOption({ label: "Test Signal 1 · out · 2ch" });
  await setup.getByLabel("Destination input port").selectOption({ label: "Output device 1 · in · 2ch" });
  await setup.getByRole("button", { name: "Add connection", exact: true }).click();
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(1);
  await page.getByRole("tab", { name: "Session" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Route saved \(revision 8\)/);
});

/** Choose a device in the Properties of the selected card, as a user does. */
async function chooseCardDevice(page: Page, label: string, endpointId: string) {
  await page.getByLabel(label).selectOption(endpointId);
}

/**
 * Play refused a connected card with no device: the message names the card,
 * the card is marked, and Properties opens on it.
 */
async function expectNoDeviceOnCard(page: Page, cardName: string) {
  await expect(page.locator(".global-action-message")).toContainText(
    `No device or application is chosen for \u201c${cardName}\u201d. Open its Properties and choose one, or turn the card off.`,
  );
  await expect(page.getByRole("tab", { name: "Properties", exact: true })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".node-issue-tag")).toHaveText("! Cannot play");
}

test("an unsaved Test Signal route asks to be saved, and plays its tone once it is", async ({ page }) => {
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
  // "Play tone" / "Stop tone" must stay on one line in the narrow card.
  for (const name of ["Play tone", "Stop tone"]) {
    const fits = await page
      .getByRole("button", { name, exact: true })
      .evaluate((button) => button.scrollWidth <= button.clientWidth && button.clientHeight < 48);
    expect(fits, name).toBe(true);
  }
  // The backend plays an unsaved Test Signal route only after it is saved,
  // and says so; Play tone does not start anything meanwhile.
  await page.getByRole("button", { name: "Play tone", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(
    "This route can only play once it is saved. Save the route, then press Play.",
  );
  await page.getByTestId("rf__node-physicalOutput-1").click();
  await chooseCardDevice(page, "Output device endpoint", "render-preview");
  await page.locator(".topbar").getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".topbar").getByRole("button", { name: "Save", exact: true })).toBeDisabled();
  await page.getByRole("button", { name: "Play tone", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Test Signal 1 playing/);
  await page.getByRole("button", { name: "Stop tone", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText("Test Signal 1 stopped.");
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
});

test("Test Signal lifecycle refreshes preserve the committed route and explain missing audio setup", async ({
  page,
}) => {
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
  await page.getByRole("tab", { name: "Session" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Route saved \(revision 8\)/);
  const ids = await page
    .locator(".react-flow__node")
    .evaluateAll((nodes) => nodes.map((node) => node.getAttribute("data-id")));
  expect(ids).toHaveLength(5);
  await fitCanvas(page);
  await page.getByRole("button", { name: "Play tone", exact: true }).click();
  await expectNoDeviceOnCard(page, "Output device 1");
  await page.screenshot({
    path: `${process.env.TEMP}/audiorouter-designer-review/playback-setup-guidance.png`,
    fullPage: false,
  });
  await chooseCardDevice(page, "Output device endpoint", "render-preview");
  // The device is part of the route: save it, so the run is the committed route.
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Route saved \(revision 9\)/);
  await page.getByRole("button", { name: "Play tone", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Test Signal 1 playing/);
  await expect(page.getByRole("button", { name: "Stop tone", exact: true })).toBeEnabled();
  // A light "comet" travels along the playing connection.
  const comet = page.locator(".react-flow .flow-comet-body").first();
  await expect(comet).toHaveCount(1);
  const initialPosition = await comet.evaluate((element) => {
    const box = element.getBoundingClientRect();
    return `${Math.round(box.x)},${Math.round(box.y)}`;
  });
  await expect
    .poll(() =>
      comet.evaluate((element) => {
        const box = element.getBoundingClientRect();
        return `${Math.round(box.x)},${Math.round(box.y)}`;
      }),
    )
    .not.toBe(initialPosition);
  const flowStroke = page.locator(".react-flow__edges .flow-edge-active .react-flow__edge-path").first();
  const initialWidth = await flowStroke.evaluate((edge) => getComputedStyle(edge).strokeWidth);
  await expect.poll(() => flowStroke.evaluate((edge) => getComputedStyle(edge).strokeWidth)).not.toBe(initialWidth);
  await page.screenshot({
    path: `${process.env.TEMP}/audiorouter-designer-review/playback-lifecycle-fixture.png`,
    fullPage: false,
  });
  // Cross multiple event polls. The fixture returns new JSON objects on each refresh.
  await page.waitForTimeout(2200);
  expect(
    await page.locator(".react-flow__node").evaluateAll((nodes) => nodes.map((node) => node.getAttribute("data-id"))),
  ).toEqual(ids);
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(1);
  for (const id of ids) await expect(page.getByTestId(`rf__node-${id}`)).toBeVisible();
  await expect(page.locator(".global-action-message")).toContainText(/Test Signal 1 playing/);
  await page.getByRole("button", { name: "Stop tone", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText("Test Signal 1 stopped.");
  await expect(page.getByRole("button", { name: "Play tone", exact: true })).toBeEnabled();
  await expect(page.locator(".react-flow__edges .flow-edge-active")).toHaveCount(0);
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
});

test("top Play runs the canvas route without starting the Test Signal tone", async ({ page }) => {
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
  await page.getByTestId("rf__node-physicalOutput-1").click();
  await chooseCardDevice(page, "Output device endpoint", "render-preview");
  // An unsaved Test Signal route plays from its saved copy.
  await page.locator(".topbar").getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".topbar").getByRole("button", { name: "Save", exact: true })).toBeDisabled();
  await page.locator(".topbar").getByRole("button", { name: "Play", exact: true }).click();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
  await expect(page.locator(".react-flow__edges .flow-edge-active")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Play tone", exact: true })).toBeEnabled();
  await fitCanvas(page);
  await page.getByRole("button", { name: "Play tone", exact: true }).click();
  await expect.poll(() => page.locator(".react-flow__edges .flow-edge-active").count()).toBeGreaterThan(0);
  await page.getByRole("button", { name: "Stop tone", exact: true }).click();
  await expect(page.locator(".audio-run-state")).toContainText("Audio running");
});

test("device tools accept installed virtual endpoints while managed-driver tools explain their limit", async ({
  page,
}) => {
  await page.goto("/route-harness.html");
  await page.getByRole("tab", { name: "Tools" }).click();
  const tools = page.locator(".right-workbench");
  const add = async (label: string) => {
    await page.getByRole("tab", { name: "Tools" }).click();
    await tools
      .locator(".tool-card")
      .filter({ has: page.getByText(label, { exact: true }) })
      .click();
  };
  await add("Input device");
  await expect(page.getByTestId("rf__node-physicalInput-1")).toBeVisible();
  await add("Gain");
  await expect(page.getByTestId("rf__node-gain-1")).toBeVisible();
  await add("Output device");
  await expect(page.getByTestId("rf__node-physicalOutput-1")).toBeVisible();
  await page.getByRole("tab", { name: "Tools" }).click();
  await expect(tools.getByRole("button", { name: /^Cable input/ })).toBeDisabled();
  await expect(tools.getByRole("button", { name: /^Cable output/ })).toBeDisabled();
  await expect(tools.getByRole("button", { name: /^Cable input/ })).toHaveAttribute("aria-description", /Input device/);
  const setup = async (source: string, destination: string) => {
    await openConnectionForm(page);
    const editor = page.locator(".workbench-connection-editor");
    await editor.getByLabel("Source output port").selectOption({ label: source });
    await editor.getByLabel("Destination input port").selectOption({ label: destination });
    await editor.getByRole("button", { name: "Add connection", exact: true }).click();
  };
  await setup("Input device 1 · out · 2ch", "Gain 1 · in · 2ch");
  await setup("Gain 1 · out · 2ch", "Output device 1 · in · 2ch");
  await expect(page.locator(".react-flow__edges .react-flow__edge")).toHaveCount(2);
  await page.getByRole("tab", { name: "Session" }).click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.locator(".global-action-message")).toContainText(/Route saved \(revision 8\)/);
});

test("the canvas remains usable at 1280 by 720", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 720 });
  const graph = page.getByLabel("Signal-flow graph");
  await expect(graph).toBeVisible();
  const bounds = await graph.boundingBox();
  expect(bounds).not.toBeNull();
  expect(bounds!.width).toBeGreaterThan(900);
  await expect(page.locator(".canvas-library")).toBeVisible();
});

test("workspace and recording tab fit desktop viewports without page scrolling", async ({ page }) => {
  await page.goto("/route-harness.html");
  const report: unknown[] = [];
  for (const viewport of [
    { width: 1280, height: 720 },
    { width: 1440, height: 900 },
    { width: 1920, height: 1080 },
  ]) {
    await page.setViewportSize(viewport);
    await page.waitForTimeout(80);
    const geometry = await page.evaluate(() => {
      const rect = (selector: string) => document.querySelector(selector)?.getBoundingClientRect().toJSON();
      return {
        viewport: [innerWidth, innerHeight],
        document: [document.documentElement.scrollWidth, document.documentElement.scrollHeight],
        app: rect(".app-shell"),
        topbar: rect(".topbar"),
        workspace: rect(".workspace-grid"),
        main: rect(".main-content"),
        canvasPanel: rect("#signal-flow-panel"),
        canvas: rect(".session-flow-canvas"),
        workbench: rect(".right-workbench"),
      };
    });
    report.push(geometry);
    expect(
      await page.evaluate(() => document.documentElement.scrollHeight),
      `page overflow at ${viewport.width}x${viewport.height}`,
    ).toBeLessThanOrEqual(viewport.height + 1);
    expect(
      await page.locator(".main-content").evaluate((element) => element.getBoundingClientRect().bottom),
      `workspace clipped at ${viewport.width}x${viewport.height}`,
    ).toBeLessThanOrEqual(viewport.height + 1);
    await expect(page.locator(".session-flow-canvas")).toBeInViewport();
    await expect(page.locator(".workbench-tabs")).toBeInViewport();
    if (viewport.width === 1280)
      await page.screenshot({ path: `${process.env.TEMP}/audiorouter-designer-review/workspace-1280x720.png` });
  }
  console.log("DESIGN_GEOMETRY", JSON.stringify(report));
  await page.getByRole("tab", { name: "Recording" }).click();
  await expect(page.getByRole("heading", { name: "Recording", exact: true })).toBeVisible();
  const recordingPanel = page.locator(".right-workbench");
  await expect(recordingPanel.getByLabel("Recorder name")).toHaveValue("voice-recording");
  await expect(recordingPanel.getByLabel("Recorder sample rate")).toHaveValue("48000");
  const recorderIdBox = await recordingPanel.getByLabel("Recorder name").boundingBox();
  const sampleRateBox = await recordingPanel.getByLabel("Recorder sample rate").boundingBox();
  expect(recorderIdBox && sampleRateBox && Math.abs(recorderIdBox.width - sampleRateBox.width)).toBeLessThan(1);
  await page.screenshot({ path: `${process.env.TEMP}/audiorouter-designer-review/recording-tab-current.png` });
});

test("desktop workspace keeps task-focused tabs, MCP setup, and diagnostics reachable", async ({ page }, testInfo) => {
  await page.addInitScript(() => {
    const state = window as typeof window & {
      __mcpTunnelFixture: {
        status: string;
        configured: boolean;
        tunnelId: string | null;
        runtimeAvailable: boolean;
      };
      __mcpCliAvailable: boolean;
    };
    state.__mcpCliAvailable = true;
    (
      window as typeof window & {
        __routeFixtureMcpClients: { clientId: string; role: string; revoked: boolean }[];
      }
    ).__routeFixtureMcpClients = [
      { clientId: "audiorouter-local", role: "observer", revoked: false },
      { clientId: "audiorouter-cowork-local", role: "editor", revoked: false },
      { clientId: "audiorouter-chatgpt", role: "operator", revoked: false },
    ];
    state.__mcpTunnelFixture = {
      status: "disconnected",
      configured: true,
      tunnelId: "tunnel_fixture",
      runtimeAvailable: true,
    };
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      value: {
        invoke: async (command: string) => {
          if (command === "mcp_setup_info")
            return {
              cliPath: "C:\\AudioRouter\\audiorouter.exe",
              cliAvailable: state.__mcpCliAvailable,
              coworkPluginAvailable: true,
              databasePath: "C:\\AudioRouter\\audiorouter.sqlite",
              pipeName: "\\\\.\\pipe\\audiorouter-control",
              transport: "stdio",
            };
          if (command === "mcp_tunnel_status") return { ...state.__mcpTunnelFixture };
          if (command === "mcp_export_cowork_plugin") return "C:\\Users\\Test\\Downloads\\AudioRouter-Cowork.zip";
          return [];
        },
      },
    });
  });
  await page.goto("/");
  await expect(page.locator(".topbar h1")).toBeVisible();
  await expect(page.getByLabel("Sessions")).toBeHidden();
  await expect(page.getByRole("tab", { name: "Tools" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("heading", { name: "Common tools" })).toBeVisible();
  await page.screenshot({
    path: `${process.env.TEMP}/audiorouter-designer-review/workspace-tools.png`,
    fullPage: false,
  });
  const tools = await page.locator(".right-workbench").boundingBox();
  const graph = await page.locator("#signal-flow-panel").boundingBox();
  expect(tools?.x).toBeGreaterThan(graph!.x);
  expect(graph!.width).toBeGreaterThan(800);
  await page.getByRole("tab", { name: "Session" }).click();
  await expect(page.locator(".right-workbench").getByLabel("Choose session")).toBeVisible();
  await expect(page.locator(".right-workbench").getByRole("button", { name: "Rename" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeVisible();
  const shotBase = `${process.env.TEMP}/audiorouter-designer-review`;
  await page.screenshot({ path: `${shotBase}/workspace-session.png`, fullPage: false });
  await expect(page.locator(".audio-run-state")).toBeVisible();
  await expect(page.locator(".compact-status-panel")).toHaveCount(0);
  await expect(page.getByRole("tab", { name: "Session" })).toHaveAttribute("aria-selected", "true");
  const legacyFullWorkspacePanels = page.locator(".main-content > .panel:not(.inspector):not(.canvas-panel)");
  const allLegacyPanelsHidden = await legacyFullWorkspacePanels.evaluateAll((panels) =>
    panels.every((panel) => getComputedStyle(panel).display === "none"),
  );
  expect(allLegacyPanelsHidden).toBe(true);
  await expect(page.locator(".right-workbench")).toBeVisible();
  await page.getByRole("tab", { name: "Tools" }).click();
  await page.locator(".react-flow__node").nth(1).click();
  await page.getByRole("tab", { name: "Properties" }).click();
  await expect(page.getByRole("tab", { name: "Properties" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".main-content > .inspector")).toBeVisible();
  await page.screenshot({ path: `${shotBase}/workspace-properties.png`, fullPage: false });
  await page.getByRole("tab", { name: "Session" }).click();
  for (const [tab, heading] of [
    ["Status", "Readiness"],
    ["Virtual Cables", "Virtual Cables"],
    ["Appearance", "Appearance"],
    ["Recording", "Recording"],
  ]) {
    await openPage(page, tab);
    await expect(page.getByRole("heading", { name: heading }).first()).toBeVisible();
    await page.screenshot({ path: `${shotBase}/workspace-${tab.toLowerCase()}.png`, fullPage: false });
  }
  await openSettings(page, "AI assistants (MCP)");
  await expect(page.getByRole("heading", { name: "MCP connections" })).toBeVisible();
  expect(await page.locator(".right-workbench").evaluate((element) => element.scrollTop)).toBe(0);
  await expect(page.getByText(/Use the local stdio command/)).toBeVisible();
  await expect(page.getByRole("heading", { name: "ChatGPT · OpenAI tunnel" })).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Cowork" })).toHaveCount(0);
  await page.getByRole("button", { name: "Local Cowork" }).click();
  await expect(page.getByRole("heading", { name: "Cowork" })).toBeVisible();
  await expect(page.getByText(/For local Cowork on this PC, export the plugin/)).toBeVisible();
  await expect(page.getByText("audiorouter-cowork-local: not authorized")).toBeVisible();
  await page.getByRole("button", { name: "Set client permissions" }).click();
  await expect(page.getByLabel("New client ID")).toHaveValue("audiorouter-cowork-local");
  await page.getByRole("button", { name: "ChatGPT" }).click();
  await expect(page.getByText("audiorouter-chatgpt: not authorized")).toBeVisible();
  await page.getByRole("button", { name: "Set client permissions" }).click();
  await expect(page.getByLabel("New client ID")).toHaveValue("audiorouter-chatgpt");
  await page.getByRole("button", { name: "Local Cowork" }).click();
  const cowork = page.locator(".mcp-remote-info");
  const coworkHeight = await cowork.evaluate((element) => element.getBoundingClientRect().height);
  await expect(page.getByRole("button", { name: "Export Cowork plugin" })).toBeDisabled();
  expect(await cowork.evaluate((element) => element.getBoundingClientRect().height)).toBe(coworkHeight);
  for (const theme of ["dark", "light", "high-contrast"]) {
    await setColorTheme(page, theme);
    await expect(cowork).toBeVisible();
    await cowork.screenshot({ path: testInfo.outputPath(`cowork-${theme}.png`) });
    expect(await cowork.evaluate((element) => element.getBoundingClientRect().height)).toBe(coworkHeight);
  }
  await page.getByRole("button", { name: "ChatGPT" }).click();
  await expect(page.locator(".mcp-chatgpt-card .mcp-status")).toHaveText("Disconnected");
  await expect(page.getByRole("button", { name: "Connect", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Open ChatGPT connector settings" })).toHaveCount(0);
  const card = page.locator(".mcp-chatgpt-card");
  const originalBounds = await card.evaluate((element) => {
    const { width, height } = element.getBoundingClientRect();
    return { width, height };
  });
  for (const theme of ["dark", "light", "high-contrast"]) {
    await setColorTheme(page, theme);
    await expect(card).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath(`mcp-${theme}.png`) });
    const bounds = await card.evaluate((element) => {
      const { width, height } = element.getBoundingClientRect();
      return { width, height };
    });
    expect(bounds).toEqual(originalBounds);
  }
  await page.getByRole("button", { name: "On this PC" }).click();
  await expect(page.getByLabel("Assistant client ID")).toBeVisible();
  await expect(page.locator(".mcp-command").first()).toContainText("mcp_servers.audiorouter");
  await page.getByRole("button", { name: "Copy Codex config" }).click();
  await expect(page.getByRole("status").filter({ hasText: /Copied|Clipboard unavailable/ })).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("workspace-mcp.png"), fullPage: false });
  await page.getByRole("button", { name: "ChatGPT" }).click();
  await expect(page.getByText("audiorouter-chatgpt: not authorized")).toBeVisible();
  expect(await card.evaluate((element) => element.getBoundingClientRect().height)).toBe(originalBounds.height);
  await page.evaluate(() => {
    const state = window as typeof window & { __mcpCliAvailable: boolean };
    state.__mcpCliAvailable = false;
  });
  await openSettings(page, "Logs and support");
  await openSettings(page, "AI assistants (MCP)");
  await page.getByRole("button", { name: "On this PC" }).click();
  await expect(page.getByLabel("Assistant client ID")).toBeVisible();
  await expect(
    page.getByText(
      "The local MCP command is missing. Repair or update your AudioRouter installation before continuing.",
    ),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy Codex config" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Export Cowork plugin" })).toHaveCount(0);
  await openSettings(page, "Logs and support");
  await expect(page.getByRole("heading", { name: "Client diagnostics" })).toBeVisible();
  await setColorTheme(page, "dark");
  await page.screenshot({ path: `${shotBase}/workspace-dark.png`, fullPage: false });
  await setColorTheme(page, "light");
  await page.screenshot({ path: `${shotBase}/workspace-light.png`, fullPage: false });
  await setColorTheme(page, "high-contrast");
  await page.screenshot({ path: `${shotBase}/workspace-high-contrast.png`, fullPage: false });
});

test("the MCP activity stream displays redacted incoming bridge events", async ({ page }) => {
  await page.addInitScript(() => {
    const activity = [
      {
        timeUnixMs: Date.now(),
        clientId: "codex-local",
        tool: "routes.inspect",
        argumentFields: ["sessionId", "destinationNode"],
        outcome: "ok",
        errorKind: null,
      },
    ];
    const backendRows = [
      {
        timeUnixMs: Date.now(),
        method: "graph.commit",
        outcome: "error",
        errorKind: "permissionDenied",
        summary: { revision: 7, nodeCount: 3 },
      },
    ];
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      configurable: true,
      value: {
        invoke: async (command: string) =>
          command === "mcp_activity_list" ? activity : command === "backend_diagnostics_list" ? backendRows : null,
      },
    });
  });
  await page.goto("/route-harness.html");
  await openSettings(page, "AI assistants (MCP)");
  await expect(page.getByLabel("MCP tool activity")).toContainText("routes.inspect");
  await expect(page.getByLabel("MCP tool activity")).toContainText("sessionId, destinationNode");
  await expect(page.getByLabel("MCP tool activity")).not.toContainText("argument values");
  await openSettings(page, "Logs and support");
  await expect(page.locator(".right-workbench")).toContainText("Graph checkpoint:");
  await expect(page.getByLabel("Backend RPC activity")).toContainText("graph.commit");
  await expect(page.getByLabel("Backend RPC activity")).toContainText("permissionDenied");
  await expect(page.getByLabel("Backend RPC activity")).toContainText('"nodeCount":3');
});

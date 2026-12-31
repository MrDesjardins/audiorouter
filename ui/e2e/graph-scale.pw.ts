import { spawnSync } from "node:child_process";
import { writeFileSync, appendFileSync, readFileSync } from "node:fs";
import { test, expect, type Page } from "./browser-test";
import { demoSession } from "../src/fixtures";
import { fitCanvas } from "./workbench";

// The editor at the route size limit (always), and how it copes as a route
// grows, on the production bundle (a measurement, not a gate):
//
//   AUDIOROUTER_SCALE=1 npm --prefix ui run e2e:production-canvas -- graph-scale --headed
//
// Set AUDIOROUTER_SCALE_OUT to also append JSON lines. See
// tools/quality/graph-scale.mjs for all three layers and the chart.
const MAX_NODES = Number(
  /MAX_NODES_PER_SESSION: usize = (\d+);/.exec(
    readFileSync(new URL("../../crates/domain/src/lib.rs", import.meta.url), "utf8"),
  )![1],
);
// Raise the domain constants for a moment to measure beyond the limits.
const SIZES = [32, 64, 128, 192, 256, 384, 512].filter((size) => size <= MAX_NODES);
const [input, gain, output] = demoSession.nodes;
const gainIn = gain.ports.find((port) => port.direction === "input")!.name;
const gainOut = gain.ports.find((port) => port.direction === "output")!.name;

/** Eight input -> gains -> output paths, the widest route the engine plays. */
function sessionOf(size: number) {
  const perPath = size / 8;
  const paths = Array.from({ length: 8 }, (_, path) =>
    Array.from({ length: perPath }, (_, step) => {
      const template = step === 0 ? input : step === perPath - 1 ? output : gain;
      return { ...template, id: `s${path}-${step}`, name: `Tool ${path + 1}.${step + 1}` };
    }),
  );
  return {
    ...demoSession,
    nodes: paths.flat(),
    edges: paths.flatMap((nodes) =>
      nodes.slice(1).map((node, step) => ({
        id: `e-${node.id}`,
        sourceNode: nodes[step].id,
        sourcePort: step === 0 ? input.ports[0].name : gainOut,
        destinationNode: node.id,
        destinationPort: step === nodes.length - 2 ? output.ports[0].name : gainIn,
        matrix: [1],
        enabled: true,
      })),
    ),
  };
}

/** About two connections per tool: stages of 7 Gains rejoining in a Mixer. */
function denseOf(size: number) {
  const nodes = [{ ...input, id: "d-in", name: "Input" }];
  const edges: typeof demoSession.edges = [];
  const connect = (from: (typeof nodes)[number], to: string, inPort: string) =>
    edges.push({
      id: `d-${from.id}-${to}`,
      sourceNode: from.id,
      sourcePort: from.id === "d-in" ? input.ports[0].name : gainOut,
      destinationNode: to,
      destinationPort: inPort,
      matrix: [1],
      enabled: true,
    });
  let last = nodes[0];
  for (let stage = 0; stage < (size - 2) / 8; stage += 1) {
    const mixer = { ...gain, id: `d-mix-${stage}`, name: `Mixer ${stage + 1}`, kind: "mixer" as const };
    for (let branch = 0; branch < 7; branch += 1) {
      const tool = { ...gain, id: `d-${stage}-${branch}`, name: `Tool ${stage + 1}.${branch + 1}` };
      nodes.push(tool);
      connect(last, tool.id, gainIn);
      connect(tool, mixer.id, gainIn);
    }
    nodes.push(mixer);
    last = mixer;
  }
  nodes.push({ ...output, id: "d-out", name: "Output" });
  connect(last, "d-out", output.ports[0].name);
  return { ...demoSession, nodes, edges };
}

/** Private bytes of the renderer and GPU processes, which NFR-06 budgets. */
async function privateMiB(ids: number[]) {
  const result = spawnSync(
    "powershell.exe",
    ["-NoProfile", "-Command", `(Get-Process -Id ${ids.join(",")} | Measure-Object PrivateMemorySize64 -Sum).Sum`],
    { encoding: "utf8" },
  );
  return Number(result.stdout.trim()) / 1048576;
}

async function open(page: Page, session: ReturnType<typeof sessionOf>) {
  await page.addInitScript(
    ({ session }) => {
      Object.assign(window, {
        __routeFixtureSession: session,
        __routeFixtureRunning: true,
        __routeFixturePrivacyMuted: false,
      });
      Object.defineProperty(window, "__routeFixtureTelemetry", {
        configurable: true,
        get: () =>
          session.nodes.map((node, index) => {
            const rmsDb = -30 + Math.sin(Date.now() / 200 + index) * 12;
            return {
              nodeId: node.id,
              kind: node.kind,
              meter: {
                peakDb: rmsDb + 3,
                rmsDb,
                clippedSamples: 0,
                channelPeakDb: [rmsDb + 3, rmsDb + 2],
                channelRmsDb: [rmsDb, rmsDb - 1],
                channelClippedSamples: [0, 0],
              },
              processor: null,
              plugin: null,
            };
          }),
      });
    },
    { session },
  );
  await page.goto("/route-harness.html");
}

/** Click a card and wait for the next painted frame, several cards in turn. */
async function inputToPaint(page: Page) {
  const times: number[] = [];
  // Gain cards only, so every click does the same kind of work, and only those
  // on screen: a large route does not fit the canvas even at its smallest zoom.
  const targets = await page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>(".react-flow__node")].flatMap((card) => {
      if (!/Tool \d/.test(card.textContent ?? "")) return [];
      const box = card.getBoundingClientRect();
      const point = { id: card.dataset.id!, x: box.x + box.width / 2, y: box.y + box.height * 0.12 };
      return document.elementFromPoint(point.x, point.y)?.closest(".react-flow__node") === card ? [point] : [];
    }),
  );
  expect(targets.length).toBeGreaterThan(4);
  for (let round = 0; round < 31; round += 1) {
    const target = targets[(round * 7 + 3) % targets.length];
    await page.evaluate(() => {
      const scope = window as unknown as { __paint?: Promise<number> };
      scope.__paint = new Promise((resolve) =>
        window.addEventListener(
          "pointerdown",
          (event) => requestAnimationFrame(() => setTimeout(() => resolve(performance.now() - event.timeStamp))),
          { once: true, capture: true },
        ),
      );
    });
    await page.mouse.click(target.x, target.y);
    times.push(await page.evaluate(() => (window as unknown as { __paint: Promise<number> }).__paint));
    await expect(page.locator(`.react-flow__node[data-id="${target.id}"]`)).toHaveClass(/selected/);
  }
  const first = times.shift()!;
  times.sort((left, right) => left - right);
  return {
    firstMs: first,
    medianMs: times[Math.floor(times.length / 2)],
    p95Ms: times[Math.floor((times.length - 1) * 0.95)],
  };
}

test("a route at the size limit shows every tool and stays selectable", async ({ page }) => {
  test.setTimeout(120_000);
  await page.addInitScript(() => Object.assign(window, { __audiorouterCardRenders: 0 }));
  await open(page, sessionOf(MAX_NODES));
  const cards = page.locator(".react-flow__node");
  await expect(cards).toHaveCount(MAX_NODES, { timeout: 60_000 });
  const renders = () =>
    page.evaluate(() => (window as unknown as { __audiorouterCardRenders: number }).__audiorouterCardRenders);
  await page.waitForTimeout(1000);
  const before = await renders();
  await page.waitForTimeout(2000);
  expect(await renders(), "meter updates must not rebuild cards").toBe(before);
  await fitCanvas(page);
  const card = cards.filter({ hasText: "Tool 4.2" }).first();
  await card.dispatchEvent("click");
  await expect(card).toHaveClass(/selected/, { timeout: 15_000 });
});

for (const [shape, throttle] of [
  ["paths", 1],
  ["dense", 1],
  ["paths", 2],
] as const) {
  for (const size of SIZES) {
    test(`${size} tools, ${shape}, ${throttle}x CPU`, async ({ page, browser }) => {
      test.skip(!process.env.AUDIOROUTER_SCALE, "Set AUDIOROUTER_SCALE=1 to measure the editor against route size");
      test.setTimeout(240_000);
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("Emulation.setCPUThrottlingRate", { rate: throttle });
      const started = Date.now();
      const session = shape === "paths" ? sessionOf(size) : denseOf(size);
      await open(page, session);
      await expect(page.locator(".react-flow__node")).toHaveCount(session.nodes.length, { timeout: 180_000 });
      await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
      const loadMs = Date.now() - started;
      await fitCanvas(page);
      await page.waitForTimeout(2000);
      const system = await browser.newBrowserCDPSession();
      const cpu = async () =>
        (await system.send("SystemInfo.getProcessInfo")).processInfo
          .filter((entry) => entry.type === "renderer" || entry.type === "GPU")
          .reduce((sum, entry) => sum + entry.cpuTime, 0);
      const before = await cpu();
      await page.waitForTimeout(5000);
      const cpuPercent = (((await cpu()) - before) / 5) * 100;
      const paint = await inputToPaint(page);
      const processes = (await system.send("SystemInfo.getProcessInfo")).processInfo
        .filter((entry) => entry.type === "renderer" || entry.type === "GPU")
        .map((entry) => entry.id);
      const workingMiB = await privateMiB(processes);
      await cdp.send("HeapProfiler.enable");
      await cdp.send("HeapProfiler.collectGarbage");
      await cdp.send("Performance.enable");
      const metrics = (await cdp.send("Performance.getMetrics")).metrics;
      const heapMiB = metrics.find((metric) => metric.name === "JSHeapUsedSize")!.value / 1048576;
      const domNodes = metrics.find((metric) => metric.name === "Nodes")!.value;
      const line = JSON.stringify({
        layer: "editor",
        shape,
        nodes: session.nodes.length,
        edges: session.edges.length,
        throttle,
        loadMs,
        cpuPercent: Math.round(cpuPercent),
        inputFirstMs: Math.round(paint.firstMs),
        inputMedianMs: Math.round(paint.medianMs),
        inputP95Ms: Math.round(paint.p95Ms),
        heapMiB: Math.round(heapMiB),
        privateMiB: Math.round(workingMiB),
        domNodes,
      });
      console.log(line);
      if (process.env.AUDIOROUTER_SCALE_OUT) appendFileSync(process.env.AUDIOROUTER_SCALE_OUT, `${line}\n`);
      else writeFileSync(test.info().outputPath("graph-scale.json"), `${line}\n`);
    });
  }
}

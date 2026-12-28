import { openSettings } from "./workbench";
import { test, expect, type Page } from "./browser-test";
import { demoSession } from "../src/fixtures";

// While audio plays, meters change 20 times a second. Those ticks must update
// the meters and moving connection lights without re-rendering the canvas:
// rebuilding every node card per tick made the WebView allocate ~47 MB/s.
// Four independent paths, like a game/voice/chat session: 12 nodes, 8 links.
// The #260 reporter's route (video, 0.0.38) had 40+ visible cards, and cost grows
// with the card count, so LARGE_PATHS scales the same fixture to 36 nodes.
const [input, gain, output] = demoSession.nodes;
function sessionOf(paths: number) {
  const indexes = Array.from({ length: paths }, (_, path) => path);
  return {
    ...demoSession,
    nodes: indexes.flatMap((path) =>
      [input, gain, output].map((node) => ({ ...node, id: `${node.id}-${path}`, name: `${node.name} ${path + 1}` })),
    ),
    edges: indexes.flatMap((path) => [
      {
        id: `in-gain-${path}`,
        sourceNode: `${input.id}-${path}`,
        sourcePort: input.ports[0].name,
        destinationNode: `${gain.id}-${path}`,
        destinationPort: gain.ports.find((port) => port.direction === "input")!.name,
        matrix: [1],
        enabled: true,
      },
      {
        id: `gain-out-${path}`,
        sourceNode: `${gain.id}-${path}`,
        sourcePort: gain.ports.find((port) => port.direction === "output")!.name,
        destinationNode: `${output.id}-${path}`,
        destinationPort: output.ports[0].name,
        matrix: [1, 1],
        enabled: true,
      },
    ]),
  };
}
const session = sessionOf(4);
const LARGE_PATHS = 12;

async function playWithChangingMeters(page: Page, routeSession: typeof session = session) {
  await page.addInitScript(
    ({ session }) => {
      Object.assign(window, {
        __routeFixtureSession: session,
        __routeFixtureRunning: true,
        __routeFixturePrivacyMuted: false,
        __audiorouterCardRenders: 0,
      });
      Object.defineProperty(window, "__routeFixtureTelemetry", {
        configurable: true,
        get: () => {
          const counter = window as unknown as { __telemetryReads?: number };
          counter.__telemetryReads = (counter.__telemetryReads ?? 0) + 1;
          return session.nodes.map((node, index) => {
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
          });
        },
      });
    },
    { session: routeSession },
  );
  await page.goto("/route-harness.html");
  await expect(page.locator(".react-flow__node").first()).toBeVisible();
}

async function allocatedMbIn(page: Page, ms: number) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("HeapProfiler.enable");
  await cdp.send("HeapProfiler.startSampling", {
    samplingInterval: 4096,
    includeObjectsCollectedByMajorGC: true,
    includeObjectsCollectedByMinorGC: true,
  });
  await page.waitForTimeout(ms);
  const { profile } = await cdp.send("HeapProfiler.stopSampling");
  let total = 0;
  const walk = (node: typeof profile.head) => {
    total += node.selfSize;
    node.children.forEach(walk);
  };
  walk(profile.head);
  return total / 1048576;
}

test("meter ticks update the canvas without rebuilding it", async ({ page, bundledAssets }) => {
  await playWithChangingMeters(page);
  await expect.poll(() => page.locator(".react-flow__edges .flow-edge-active").count()).toBeGreaterThan(0);
  const meter = page.locator(".react-flow__node .node-meter").first();
  const cardRenders = () =>
    page.evaluate(() => (window as unknown as { __audiorouterCardRenders: number }).__audiorouterCardRenders);
  await page.waitForTimeout(500);
  const rendersBefore = await cardRenders();
  const firstReading = await meter.getAttribute("aria-label");
  // About 40 meter ticks: the readings move, the cards are not re-rendered.
  await expect.poll(() => meter.getAttribute("aria-label")).not.toBe(firstReading);
  await page.waitForTimeout(2000);
  await expect(page.locator(".react-flow__edges .flow-edge-active").first()).toBeAttached();
  const rendersAfter = await cardRenders();
  console.log(`card renders over ~2.5 s of meter ticks: ${rendersAfter - rendersBefore}`);
  expect(rendersAfter - rendersBefore).toBe(0);
  const megabytes = await allocatedMbIn(page, 5000);
  console.log(`canvas allocation while playing: ${megabytes.toFixed(1)} MB in 5 s`);
  // #260: 87.8 MiB before, ~58 MiB after. Only compare optimized bundles;
  // the dev React runtime adds more than 150 MiB to this sample.
  if (bundledAssets) {
    expect(megabytes).toBeGreaterThan(0);
    expect(megabytes).toBeLessThan(75);
  }
});

test("hidden editor stops reading live meters and refreshes after restore", async ({ page, bundledAssets }) => {
  await playWithChangingMeters(page);
  const meter = page.locator(".node-meter").first();
  const hidden = (value: boolean) =>
    page.evaluate((hidden) => {
      Object.assign(window, { __audiorouterEditorHidden: hidden });
      window.dispatchEvent(new CustomEvent("audiorouter:editor-hidden", { detail: hidden }));
    }, value);
  await expect(meter).toHaveClass(/is-active/);
  await hidden(true);
  await page.waitForTimeout(300);
  const before = await meter.getAttribute("aria-label");
  const allocated = await allocatedMbIn(page, 2000);
  console.log(`hidden canvas allocation: ${allocated.toFixed(1)} MiB in 2 s`);
  if (bundledAssets) expect(allocated).toBeLessThan(8);
  expect(await meter.getAttribute("aria-label")).toBe(before);
  await expect(page.locator(".react-flow__edges .flow-edge-active")).toHaveCount(0);
  await hidden(false);
  await expect.poll(() => meter.getAttribute("aria-label")).not.toBe(before);
  await expect(page.locator(".react-flow__edges .flow-edge-active").first()).toBeAttached();
});

test("live meter, connection and cached button labels follow a language switch", async ({ page }) => {
  await playWithChangingMeters(page);
  const meter = page.locator(".node-meter").first();
  await expect(meter).toHaveAttribute("aria-label", /^Peak .* dB, RMS .* dB$/);
  await openSettings(page, "Appearance");
  await page.getByRole("combobox", { name: "Language", exact: true }).selectOption("fr");
  await expect(meter).toHaveAttribute("aria-label", /^Crête .* dB, RMS .* dB$/);
  await expect(page.locator('.sr-only[role="img"][aria-label^="Connexion in-gain-0"]').first()).toHaveAttribute(
    "aria-label",
    /^Connexion in-gain-0 : actif, -[\d.]+ dB RMS$/,
  );
  await expect(page.locator('[aria-label="Mettre la connexion in-gain-0 en pause"]')).toHaveCount(1);
});

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`playing canvas keeps its live visuals in ${theme}, and Stop clears them`, async ({ page }, testInfo) => {
    await page.addInitScript((theme) => localStorage.setItem("audiorouter.ui.theme", theme), theme);
    await playWithChangingMeters(page);
    await expect.poll(() => page.locator(".react-flow__edges .flow-edge-active").count()).toBeGreaterThan(0);
    await expect(page.locator(".react-flow__node .node-meter.is-active").first()).toBeVisible();
    await page.locator(".session-flow-canvas").screenshot({ path: testInfo.outputPath(`canvas-playing-${theme}.png`) });
    // Live values never outlive a state change: Stop clears the lights at once.
    await page.locator(".topbar").getByRole("button", { name: "Stop", exact: true }).click();
    await expect(page.locator(".react-flow__edges .flow-edge-active")).toHaveCount(0);
    await expect(page.locator(".react-flow__edges .flow-edge-stopped").first()).toBeAttached();
  });
}

for (const theme of ["dark", "light", "high-contrast"]) {
  test(`Animated connections: on, only while focused, and off in ${theme}`, async ({ page }, testInfo) => {
    await page.addInitScript((theme) => localStorage.setItem("audiorouter.ui.theme", theme), theme);
    await playWithChangingMeters(page);
    const active = page.locator(".react-flow__edges g.flow-line.flow-edge-active");
    // Comets are HTML in the label layer, moved by the compositor.
    const comets = page.locator(".react-flow .flow-comet");
    await expect.poll(() => active.count()).toBeGreaterThan(0);
    await expect.poll(() => comets.count()).toBeGreaterThan(0);
    await openSettings(page, "Appearance");
    const panel = page.locator(".flow-animation-panel");
    const choice = panel.getByLabel("Travelling lights on connections");
    // Default: only while AudioRouter is the active window.
    await expect(choice).toHaveValue("focus");
    // Off: no travelling lights; the level still colours the live connections.
    await choice.selectOption("off");
    await expect(comets).toHaveCount(0);
    await expect.poll(() => active.count()).toBeGreaterThan(0);
    await choice.selectOption("on");
    await expect.poll(() => comets.count()).toBeGreaterThan(0);
    // Only while focused: pause on blur, resume on focus.
    await choice.selectOption("focus");
    await expect.poll(() => comets.count()).toBeGreaterThan(0);
    await page.evaluate(() => {
      Object.defineProperty(document, "hasFocus", { configurable: true, value: () => false });
      window.dispatchEvent(new Event("blur"));
    });
    await expect(comets).toHaveCount(0);
    await page.evaluate(() => {
      Object.defineProperty(document, "hasFocus", { configurable: true, value: () => true });
      window.dispatchEvent(new Event("focus"));
    });
    await expect.poll(() => comets.count()).toBeGreaterThan(0);
    await panel.scrollIntoViewIfNeeded();
    await panel.screenshot({ path: testInfo.outputPath(`flow-animation-${theme}.png`) });
    // The choice is remembered (a non-default one, so the check means something).
    await choice.selectOption("off");
    await page.reload();
    await openSettings(page, "Appearance");
    await expect(page.locator(".flow-animation-panel").getByLabel("Travelling lights on connections")).toHaveValue(
      "off",
    );
  });
}

test("a 36-node route stays within its allocation budget while playing", async ({ page, bundledAssets }) => {
  // #260 video: the owner's visible route had 40+ cards. Allocation (and the
  // renderer's CPU) grows with the card count, and the 12-node test above did
  // not see it. Measured on the optimized bundle: ~53 MiB per 5 s with the
  // 10 Hz refresh and reduced lights, ~104 MiB with the first #260 fix, ~130 MiB before.
  await playWithChangingMeters(page, sessionOf(LARGE_PATHS));
  await expect.poll(() => page.locator(".react-flow__edges .flow-edge-active").count()).toBeGreaterThan(0);
  await page.waitForTimeout(1000);
  const megabytes = await allocatedMbIn(page, 5000);
  console.log(`36-node canvas allocation while playing: ${megabytes.toFixed(1)} MB in 5 s`);
  if (bundledAssets) {
    expect(megabytes).toBeGreaterThan(0);
    expect(megabytes).toBeLessThan(75);
  }
});

// Counts getter reads of the injected telemetry: each diagnostics refresh reads it.
const telemetryReads = (page: Page) =>
  page.evaluate(() => (window as unknown as { __telemetryReads?: number }).__telemetryReads ?? 0);

async function readsIn(page: Page, ms: number) {
  const before = await telemetryReads(page);
  await page.waitForTimeout(ms);
  return (await telemetryReads(page)) - before;
}

test("large routes refresh half as often, show fewer lights and keep every connection lit (#260 video)", async ({
  page,
  context,
}) => {
  // Three pages, one of 90 nodes: ~10 s locally, over 30 s on a shared runner.
  test.setTimeout(120_000);
  await playWithChangingMeters(page, sessionOf(4));
  await expect.poll(() => page.locator(".react-flow__edges .flow-edge-active").count()).toBeGreaterThan(0);
  await page.waitForTimeout(500);
  const smallReads = await readsIn(page, 2000);
  const smallLights = await page.locator(".flow-comets").count();
  expect(smallLights).toBe(8);
  expect(await page.locator(".flow-comet").count()).toBe(smallLights * 6);

  // 36 nodes: 10 Hz, two lights per connection.
  const large = await context.newPage();
  await playWithChangingMeters(large, sessionOf(LARGE_PATHS));
  await expect.poll(() => large.locator(".flow-comets").count()).toBe(LARGE_PATHS * 2);
  await large.waitForTimeout(500);
  const largeReads = await readsIn(large, 2000);
  expect(largeReads).toBeLessThan(smallReads * 0.65);
  expect(largeReads).toBeGreaterThan(smallReads * 0.35);
  expect(await large.locator(".flow-comet").count()).toBe(LARGE_PATHS * 2 * 2);
  // A slower refresh must not make connections blink stale between ticks.
  let lowest = Infinity;
  for (let sample = 0; sample < 40; sample += 1) {
    lowest = Math.min(lowest, await large.locator(".flow-comets").count());
    await large.waitForTimeout(50);
  }
  expect(lowest).toBe(LARGE_PATHS * 2);
  // Release the other two pages: on a shared runner three live canvases starve
  // the 90-node page of the time it needs to draw (the 10 s poll below failed).
  await large.close();
  await page.close();

  // 90 nodes: past the light budget, glow and colour stay, the lights go.
  const huge = await context.newPage();
  await playWithChangingMeters(huge, sessionOf(30));
  await expect.poll(() => huge.locator(".flow-glow").count(), { timeout: 60_000 }).toBeGreaterThanOrEqual(60);
  expect(await huge.locator(".flow-comet").count()).toBe(0);
  await expect(huge.locator(".flow-glow").first()).toBeAttached();
});

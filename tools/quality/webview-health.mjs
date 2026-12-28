import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const script = fileURLToPath(new URL("./webview-health.ps1", import.meta.url));

export async function boundedRendererCall(operation, ms = 5000) {
  let timer;
  try {
    return await Promise.race([
      operation,
      new Promise((_, reject) => {
        timer = setTimeout(
          () => reject(Error("Renderer heartbeat timed out")),
          ms,
        );
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export async function collectSamples(operation, report, phase) {
  const rows = [];
  report[phase] = { rows, pass: false };
  const parse = (stdout) => {
    for (const line of stdout.split(/\r?\n/))
      if (line.trim()) rows.push(JSON.parse(line));
  };
  try {
    parse(await operation);
  } catch (error) {
    // execFile includes completed stdout lines even when the process fails.
    if (error.stdout) {
      try {
        parse(error.stdout);
      } catch {
        /* last row may be truncated */
      }
    }
    throw error;
  }
  Object.assign(report[phase], gradeRenderer(rows));
  return rows;
}

// CDP-only fixture in the disposable editor. Keep native RPC traffic, change
// only read results. The backend remains stopped with no device grant.
export async function simulateMeters() {
  const { transport, sessionId } = window.__AUDIO_ROUTER_HOST__;
  const send = transport.send.bind(transport);
  const session = await send({
    jsonrpc: "2.0",
    id: "renderer-fixture",
    method: "sessions.get",
    params: { sessionId },
  });
  const nodes = session.result.nodes;
  let resync = true;
  let playing = true;
  let ticks = 0;
  transport.send = async (request) => {
    const response = await send(request);
    if (!response.result) return response;
    const result = response.result;
    if (request.method === "events.subscribe" && resync) {
      result.resyncRequired = true;
      resync = false;
    } else if (playing && request.method === "status.get") {
      result.activeSessionIds = [sessionId];
      result.activeSessionCount = 1;
    } else if (request.method === "system.diagnostics") {
      ticks++;
      if (!playing) return response;
      result.audio = {
        state: "available",
        reason: "Simulated WebView2 meter load",
      };
      result.privacyMute.muted = false;
      result.nodeTelemetry = nodes.map(({ id, kind }, index) => {
        const rmsDb = -30 + 10 * Math.sin(ticks / 4 + index);
        return {
          nodeId: id,
          kind,
          processor: null,
          plugin: null,
          meter: {
            rmsDb,
            peakDb: rmsDb + 3,
            clippedSamples: 0,
            channelPeakDb: [rmsDb + 3],
            channelRmsDb: [rmsDb],
            channelClippedSamples: [0],
          },
        };
      });
    }
    return response;
  };
  window.__rendererProbe = {
    ticks: () => ticks,
    stop: () => {
      playing = false;
      resync = true;
    },
  };
}

export function gradeRenderer(rows) {
  const previous = new Map();
  let peakCpu = 0,
    peakWorkingMiB = 0,
    peakPrivateMiB = 0;
  for (const row of rows) {
    const { pid, seconds, cpu, cores, workingMiB, privateMiB } = row;
    if (
      ![pid, seconds, cpu, cores, workingMiB, privateMiB].every(
        Number.isFinite,
      ) ||
      cores < 1 ||
      workingMiB <= 0 ||
      privateMiB <= 0
    )
      throw Error("Invalid renderer counters");
    const last = previous.get(pid);
    if (last) {
      if (seconds <= last.seconds || cpu < last.cpu)
        throw Error("Invalid renderer interval");
      peakCpu = Math.max(
        peakCpu,
        (100 * (cpu - last.cpu)) / (seconds - last.seconds) / cores,
      );
    }
    previous.set(pid, row);
    peakWorkingMiB = Math.max(peakWorkingMiB, workingMiB);
    peakPrivateMiB = Math.max(peakPrivateMiB, privateMiB);
  }
  if (!rows.length || rows.length <= previous.size)
    throw Error("Missing renderer interval");
  // NFR-06 working set; the CPU guard catches a single large idle spike.
  // Record private commit separately: it is not resident memory.
  return {
    peakCpu,
    peakWorkingMiB,
    peakPrivateMiB,
    pass: peakWorkingMiB <= 400 && peakCpu < 30,
  };
}

/**
 * Whether a phase read diagnostics at a rate the route size allows. A large
 * route refreshes at 10 Hz (ui/src/liveRefresh.ts); a small one at 20 Hz.
 */
export function readRateProblem(count, seconds, { minHz = 10, maxHz = Infinity } = {}) {
  if (count < seconds * minHz) return "Simulated live diagnostics did not run";
  if (count > seconds * maxHz)
    return `Live diagnostics ran ${(count / seconds).toFixed(1)}/s, above the ${maxHz}/s this route size allows`;
  return null;
}

export async function monitorEditor(page, child, signal, report, { minHz = 10, maxHz = Infinity } = {}) {
  const run = async (action, seconds = 30) => {
    signal.throwIfAborted();
    if (child.exitCode !== null || child.signalCode !== null)
      throw Error("Smoke shell exited");
    const { stdout } = await promisify(execFile)(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
        script,
        "-OwnerPid",
        String(child.pid),
        "-Action",
        action,
        "-Seconds",
        String(seconds),
        ...(action === "released" ? ["-RendererIds", rendererIds] : []),
      ],
      { windowsHide: true, signal, timeout: (seconds + 30) * 1000 },
    );
    return stdout;
  };
  let crashed = false;
  let rendererIds;
  const crash = () => {
    crashed = true;
  };
  page.on("crash", crash);
  const state = async (hidden) => {
    for (let attempt = 0; attempt < 50; attempt++) {
      signal.throwIfAborted();
      if (crashed || page.isClosed()) throw Error("WebView2 page lost");
      const actual = await boundedRendererCall(
        page.evaluate(() => window.__audiorouterEditorHidden),
      );
      if (actual === hidden) return;
      await delay(200, undefined, { signal });
    }
    throw Error(`Native hidden state did not become ${hidden}`);
  };
  const sample = async (phase, hidden, seconds) => {
    await state(hidden);
    const ticks = () =>
      boundedRendererCall(
        page.evaluate(() => window.__rendererProbe?.ticks() ?? 0),
      );
    const start = await ticks();
    const rows = await collectSamples(run("sample", seconds), report, phase);
    const ids = [...new Set(rows.map((row) => row.pid))].sort().join(",");
    rendererIds ??= ids;
    if (ids !== rendererIds) throw Error(`Renderer replaced during ${phase}`);
    await state(hidden);
    const count = (await ticks()) - start;
    report[phase].diagnostics = count;
    if (hidden && count > 1)
      throw Error(`Hidden diagnostics still running: ${phase}`);
    if (phase === "playing") {
      const problem = readRateProblem(count, seconds, { minHz, maxHz });
      if (problem) throw Error(problem);
    }
    if (!report[phase].pass) throw Error(`Renderer budget exceeded: ${phase}`);
  };
  try {
    await sample("visible", false, 30);
    await boundedRendererCall(page.evaluate(simulateMeters));
    await page
      .locator(".react-flow__edges .flow-edge-active")
      .first()
      .waitFor({ state: "attached", timeout: 15000 });
    await sample("playing", false, 60);
    await run("minimize");
    await sample("minimized", true, 60);
    await run("open");
    await state(false);
    await page
      .locator(".react-flow__edges .flow-edge-active")
      .first()
      .waitFor({ state: "attached", timeout: 15000 });
    await boundedRendererCall(
      page.evaluate(() => window.__rendererProbe.stop()),
    );
    // The next workspace subscription requests the real stopped snapshot.
    await page
      .locator(".topbar")
      .getByRole("button", { name: "Play", exact: true })
      .waitFor({ timeout: 15000 });
    await page.getByRole("tab", { name: "Session", exact: true }).click();
    await page.getByRole("button", { name: "Rename", exact: true }).click();
    const field = page.getByRole("textbox", {
      name: "Session name",
      exact: true,
    });
    const draft = "Unsaved renderer probe";
    await field.fill(draft);
    // Do not leave a writable field focused when Open foregrounds the test
    // window on an interactive desktop; a user's keystroke can edit it.
    await field.blur();
    await delay(1000, undefined, { signal });
    await run("close");
    await sample("unsavedTray", true, 60);
    await run("open");
    await state(false);
    if ((await page.locator(".header-session-name").textContent()) !== draft)
      throw Error("Hidden draft lost");
    await page
      .locator(".topbar")
      .getByRole("button", { name: "Save", exact: true })
      .click();
    await page
      .locator(".global-action-message")
      .filter({ hasText: /saved.*revision/i })
      .waitFor({ timeout: 15000 });
    await sample("restored", false, 10);
    const closed = page.waitForEvent("close", { timeout: 20000 });
    await Promise.all([closed, run("close")]);
    await run("released");
    if (crashed) throw Error("Renderer crashed instead of closing");
    report.released = true;
  } finally {
    page.off("crash", crash);
  }
  return () => run("open");
}

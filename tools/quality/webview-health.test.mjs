import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  boundedRendererCall,
  collectSamples,
  gradeRenderer,
  monitorEditor,
  readRateProblem,
  simulateMeters,
} from "./webview-health.mjs";

const row = (seconds, cpu, workingMiB = 150) => ({
  seconds,
  cpu,
  cores: 4,
  pid: 12,
  workingMiB,
  privateMiB: workingMiB + 30,
});

test(
  "sampler catches a renderer present only in the middle of a phase",
  { skip: process.platform !== "win32" },
  () => {
    const output = execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `
    $ErrorActionPreference = 'Stop'
    $global:tick = 0
    function Start-Sleep { $global:tick++ }
    function Get-CimInstance {
      [pscustomobject]@{ParentProcessId=10;ProcessId=20}
      [pscustomobject]@{ParentProcessId=20;ProcessId=30;CommandLine='--type=renderer'}
      if ($global:tick -eq 1) {
        [pscustomobject]@{ParentProcessId=20;ProcessId=40;CommandLine='--type=renderer'}
      }
    }
    function Get-Process($Id) {
      foreach ($n in $Id) {
        $p = [pscustomobject]@{ProcessName='audiorouter-shell';Id=$n;HasExited=$false;CPU=0;WorkingSet64=($n * 12MB);PrivateMemorySize64=100MB}
        $p | Add-Member ScriptMethod Refresh {}
        $p
      }
    }
    try { & ./tools/quality/webview-health.ps1 -OwnerPid 10 -Seconds 2 }
    catch { if ($_.Exception.Message -ne 'Renderer set changed during sampling') { throw }; 'changed' }
  `,
      ],
      { encoding: "utf8", timeout: 10000 },
    );
    assert.match(output, /"pid":40,.*"workingMiB":480/);
    assert.match(output, /changed/);
  },
);

test(
  "released action accepts a surviving tray HWND after all renderers exited",
  { skip: process.platform !== "win32" },
  () => {
    execFileSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `
    $ErrorActionPreference = 'Stop'
    function Get-Process($Id, $ErrorAction) {
      if ($Id -ne 1234) { return }
      $owner = [pscustomobject]@{ProcessName='audiorouter-shell'; MainWindowHandle=[IntPtr]31002746; HasExited=$false}
      $owner | Add-Member ScriptMethod Refresh {}
      $owner
    }
    function Get-CimInstance {}
    function Start-Sleep { throw 'Tray HWND was mistaken for a renderer' }
    & ./tools/quality/webview-health.ps1 -OwnerPid 1234 -Action released -RendererIds 4567
  `,
      ],
      { timeout: 10000 },
    );
  },
);

test("a stuck renderer times out and a failed sampler preserves completed rows", async () => {
  await assert.rejects(
    boundedRendererCall(new Promise(() => {}), 10),
    /heartbeat timed out/,
  );
  const report = {};
  const error = Object.assign(Error("Renderer exited"), {
    stdout: JSON.stringify(row(1, 2, 490)) + '\n{"pid":',
  });
  await assert.rejects(
    collectSamples(Promise.reject(error), report, "playing"),
    /Renderer exited/,
  );
  assert.deepEqual(report.playing, { rows: [row(1, 2, 490)], pass: false });
});

test("device-free playback fixture passes through real requests and generates changing meters", async (t) => {
  const methods = [];
  const transport = {
    send: async ({ method }) => {
      methods.push(method);
      return {
        result: {
          nodes: [{ id: "a", kind: "gain" }],
          privacyMute: { muted: true },
          activeSessionIds: [],
        },
      };
    },
  };
  globalThis.window = {
    __AUDIO_ROUTER_HOST__: { transport, sessionId: "desktop-session" },
  };
  t.after(() => {
    delete globalThis.window;
  });
  await simulateMeters();
  const read = async (method) => (await transport.send({ method })).result;
  assert.equal((await read("events.subscribe")).resyncRequired, true);
  assert.deepEqual((await read("status.get")).activeSessionIds, [
    "desktop-session",
  ]);
  const level = async () =>
    (await read("system.diagnostics")).nodeTelemetry[0].meter.rmsDb;
  assert.notEqual(await level(), await level());
  window.__rendererProbe.stop();
  assert.deepEqual((await read("status.get")).activeSessionIds, []);
  assert.deepEqual(methods, [
    "sessions.get",
    "events.subscribe",
    "status.get",
    "system.diagnostics",
    "system.diagnostics",
    "status.get",
  ]);
});

test("flat excessive working set and a reclaimed peak both fail", () => {
  assert.equal(gradeRenderer([row(0, 0, 520), row(1, 0, 520)]).pass, false);
  assert.equal(
    gradeRenderer([row(0, 0), row(1, 0, 510), row(2, 0)]).pass,
    false,
  );
});
test("CPU spikes use actual intervals, machine capacity and per-PID deltas", () => {
  const samples = [
    row(0, 4),
    { ...row(0, 100), pid: 14 },
    row(2, 6),
    { ...row(2, 100), pid: 14 },
  ];
  assert.equal(gradeRenderer(samples).peakCpu, 25);
  assert.equal(gradeRenderer(samples).pass, true);
  assert.equal(
    gradeRenderer([...samples, row(3, 7.5), row(4, 7.5)]).pass,
    false,
  );
});
test("missing counters and an already-lost renderer fail closed", async () => {
  assert.throws(() => gradeRenderer([]));
  assert.throws(() => gradeRenderer([row(1, 0), row(2, NaN)]));
  const page = { on() {}, off() {}, isClosed: () => true };
  await assert.rejects(
    monitorEditor(page, {}, new AbortController().signal, {}),
    /page lost/,
  );
});

test("a large route must refresh near 10 Hz, not 20 Hz and not stalled", () => {
  const large = { minHz: 7, maxHz: 12 };
  assert.equal(readRateProblem(600, 60, large), null);
  assert.match(readRateProblem(1200, 60, large), /above the 12\/s/);
  assert.match(readRateProblem(100, 60, large), /did not run/);
  // The 3-node starter route still needs at least 10 reads a second.
  assert.equal(readRateProblem(1147, 60), null);
  assert.match(readRateProblem(300, 60), /did not run/);
});

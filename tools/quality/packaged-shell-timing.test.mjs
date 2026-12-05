import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const source = readFileSync(
  new URL("./packaged-shell-smoke.mjs", import.meta.url),
  "utf8",
);

test("restart canvas timing stops before opening-view and persistence checks", () => {
  assert.match(
    source,
    /await waitForCanvas\(page, options\.timeout, abort\.signal, "restarted"\);\s*metrics\.warmCanvasReadyMs = Date\.now\(\) - relaunchedAt;\s*metrics\.restartedOpeningView = await verifyOpeningView\(/,
  );
  assert.doesNotMatch(source, /metrics\.warmUiReadyMs\s*=/);
});

test("restart verification timing includes saved state and native bridge checks", () => {
  const start = source.indexOf("metrics.warmCanvasReadyMs =");
  const stop = source.indexOf(
    "metrics.restartVerifiedMs = Date.now() - relaunchedAt;",
  );
  assert.ok(start >= 0 && stop > start);
  const verification = source.slice(start, stop);
  for (const check of [
    'rpc("sessions.get",',
    'rpc("system.describe")',
    'rpc("status.get")',
    'rpc("devices.getAccess")',
    "metrics.restartedBrowserKeys = requireDisabledBrowserKeys(",
    "Uncaught UI errors after restart:",
  ]) {
    assert.ok(verification.includes(check), `missing timed check: ${check}`);
  }
});

test("nightly report names the two distinct restart metrics", () => {
  const workflow = readFileSync(
    new URL("../../.github/workflows/quality.yml", import.meta.url),
    "utf8",
  );
  assert.ok(workflow.includes("$result.metrics.warmCanvasReadyMs"));
  assert.ok(workflow.includes("$result.metrics.restartVerifiedMs"));
  assert.ok(!workflow.includes("$result.metrics.warmUiReadyMs"));
});

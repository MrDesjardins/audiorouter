import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { keyboardSummary } from "./packaged-shell-accessibility.mjs";

test("automated CDP mode reports Escape and Tab as not qualified, never passed", () => {
  for (const evidence of [
    { escapeRestoredPickerValue: true, tabLeftPicker: true },
    { escapeRestoredPickerValue: false, tabLeftPicker: false },
  ]) {
    const summary = keyboardSummary({ manualKeyboard: false, ...evidence });
    assert.equal(summary.escape, "not qualified via CDP");
    assert.equal(summary.tab, "not qualified via CDP");
    assert.equal(summary.backendUnchangedAfterEscape, true);
    assert.equal(summary.explicitSave, "passed");
  }
});

test("manual keyboard mode stays strict", () => {
  const passed = keyboardSummary({
    manualKeyboard: true,
    escapeRestoredPickerValue: true,
    tabLeftPicker: true,
  });
  assert.equal(passed.escape, "passed");
  assert.equal(passed.tab, "passed");
  const failed = keyboardSummary({
    manualKeyboard: true,
    escapeRestoredPickerValue: false,
    tabLeftPicker: false,
  });
  assert.equal(failed.escape, "failed");
  assert.equal(failed.tab, "failed");
});

const entry = fileURLToPath(
  new URL("./packaged-shell-smoke.mjs", import.meta.url),
);
for (const [args, message] of [
  [
    ["--manual-keyboard", "true"],
    "--manual-keyboard requires --accessibility true",
  ],
  [["--accessibility", "false"], "--accessibility accepts only true"],
  [
    ["--accessibility", "true", "--manual-keyboard", "false"],
    "--manual-keyboard requires --accessibility true",
  ],
]) {
  test(`rejects invalid opt-in arguments before launching a shell: ${args.join(" ")}`, () => {
    const result = spawnSync(
      process.execPath,
      [entry, "--shell", "not-a-real-shell.exe", ...args],
      {
        encoding: "utf8",
        windowsHide: true,
        timeout: 15000,
      },
    );
    assert.equal(result.error, undefined);
    assert.equal(result.status, 1);
    assert.ok(result.stderr.includes(message), result.stderr);
    assert.ok(
      !result.stderr.includes("ENOENT"),
      "validation must precede executable access",
    );
  });
}

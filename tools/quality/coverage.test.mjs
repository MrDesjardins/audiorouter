import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { collectRust, unitOf } from "./coverage.mjs";

function withReport(files, totals, body) {
  const dir = mkdtempSync(join(tmpdir(), "quality-coverage-"));
  try {
    const path = join(dir, "rust.json");
    writeFileSync(path, JSON.stringify({ data: [{ totals, files }] }));
    body(path, dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const summary = (lines, count) => ({ lines: { covered: lines, count }, functions: { covered: 0, count: 0 }, regions: { covered: 0, count: 0 } });
const totals = { lines: { covered: 0, count: 0 }, functions: { covered: 0, count: 0 }, regions: { covered: 0, count: 0 } };

test("unitOf maps crates and normalizes Windows separators", () => {
  assert.equal(unitOf("C:\\repo\\crates\\dsp\\src\\lib.rs"), "dsp");
  assert.equal(unitOf("C:/repo/src-tauri/src/main.rs"), "src-tauri");
  assert.equal(unitOf("C:/repo/tools/thing.rs"), "other");
});

test("collectRust groups crate files and keeps the report totals separate", () => {
  withReport(
    [
      { filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(9, 10) },
      { filename: "C:\\repo\\crates\\dsp\\src\\b.rs", summary: summary(1, 10) },
      { filename: "C:\\repo\\src-tauri\\src\\main.rs", summary: summary(5, 10) },
    ],
    { lines: { covered: 15, count: 30 }, functions: { covered: 0, count: 0 }, regions: { covered: 0, count: 0 } },
    (path) => {
      const { units, portable, all } = collectRust(path);
      assert.deepEqual(units.get("dsp").lines, [10, 20]);
      assert.deepEqual(units.get("src-tauri").lines, [5, 10]);
      assert.deepEqual(portable.lines, [10, 20]);
      assert.deepEqual(all.lines, [15, 30]);
    },
  );
});

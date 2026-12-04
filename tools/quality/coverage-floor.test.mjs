import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const tool = fileURLToPath(new URL("./coverage-floor.mjs", import.meta.url));

const summary = (covered, count) => ({ lines: { covered, count }, functions: { covered: 0, count: 0 }, regions: { covered: 0, count: 0 } });

function rustReport(files, totals) {
  return { data: [{ totals, files }] };
}

function uiReport(lines, statements = 100, functions = 100, branches = 100) {
  const metric = (covered, total) => ({ covered, total });
  return { total: { lines: metric(lines[0], lines[1]), statements: metric(statements[0], statements[1]), functions: metric(functions[0], functions[1]), branches: metric(branches[0], branches[1]) } };
}

function withFixtures(body) {
  const dir = mkdtempSync(join(tmpdir(), "quality-floor-"));
  try {
    const write = (name, value) => {
      const path = join(dir, name);
      writeFileSync(path, JSON.stringify(value));
      return path;
    };
    body(write);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const run = (args) => spawnSync(process.execPath, [tool, ...args], { encoding: "utf8" });
const reportTotals = { lines: { covered: 0, count: 0 }, functions: { covered: 0, count: 0 }, regions: { covered: 0, count: 0 } };

test("a module at or above its floor passes", () => {
  withFixtures((write) => {
    const floors = write("floors.json", { modules: { dsp: 94, domain: 93 }, ui: { lines: 72 } });
    const workspace = write("rust.json", rustReport([{ filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(95, 100) }, { filename: "C:\\repo\\crates\\domain\\src\\a.rs", summary: summary(94, 100) }], reportTotals));
    const ui = write("ui.json", uiReport([73, 100]));
    const result = run(["--floors", floors, "--workspace", workspace, "--ui", ui]);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /\| dsp \| 95 \| 100 \| 95\.0 % \| 94 \| pass \|/);
    assert.match(result.stdout, /\| ui lines \| 73 \| 100 \| 73\.0 % \| 72 \| pass \|/);
  });
});

test("a module below its floor fails and names the value", () => {
  withFixtures((write) => {
    const floors = write("floors.json", { modules: { dsp: 94 } });
    const workspace = write("rust.json", rustReport([{ filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(90, 100) }], reportTotals));
    const result = run(["--floors", floors, "--workspace", workspace]);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /dsp: 90\.0 % < floor 94/);
    assert.match(result.stdout, /FAIL/);
  });
});

test("a configured floor without a measurement fails instead of passing silently", () => {
  withFixtures((write) => {
    const floors = write("floors.json", { modules: { engine: 93 } });
    const workspace = write("rust.json", rustReport([{ filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(95, 100) }], reportTotals));
    const result = run(["--floors", floors, "--workspace", workspace]);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /engine: no coverage measured/);
  });
});

test("a UI dimension below its floor fails", () => {
  withFixtures((write) => {
    const floors = write("floors.json", { ui: { branches: 67 } });
    const workspace = write("rust.json", rustReport([{ filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(95, 100) }], reportTotals));
    const ui = write("ui.json", uiReport([73, 100], [72, 100], [70, 100], [66, 100]));
    const result = run(["--floors", floors, "--workspace", workspace, "--ui", ui]);
    assert.equal(result.status, 1);
    assert.match(result.stderr, /ui branches: 66\.0 % < floor 67/);
  });
});

test("Tier B candidates are printed but not enforced", () => {
  withFixtures((write) => {
    const floors = write("floors.json", { modules: { dsp: 94 }, candidates: { control: 71 } });
    const workspace = write("rust.json", rustReport([{ filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(95, 100) }, { filename: "C:\\repo\\crates\\control\\src\\a.rs", summary: summary(10, 100) }], reportTotals));
    const result = run(["--floors", floors, "--workspace", workspace]);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /71 \(candidate\) \| no floor/);
  });
});

test("the shell report uses its totals and a candidate is not enforced", () => {
  withFixtures((write) => {
    const floors = write("floors.json", { modules: { dsp: 94 }, candidates: { shell: 64 } });
    const workspace = write("rust.json", rustReport([{ filename: "C:\\repo\\crates\\dsp\\src\\a.rs", summary: summary(95, 100) }], reportTotals));
    const shell = write("shell.json", rustReport([], { lines: { covered: 65, count: 100 }, functions: { covered: 0, count: 0 }, regions: { covered: 0, count: 0 } }));
    const result = run(["--floors", floors, "--workspace", workspace, "--shell", shell]);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /\| shell \| 65 \| 100 \| 65\.0 % \| 64 \(candidate\) \| no floor \|/);
  });
});

test("missing arguments are a usage error", () => {
  const result = run(["--workspace", "only.json"]);
  assert.equal(result.status, 2);
  assert.match(result.stderr, /usage:/);
});

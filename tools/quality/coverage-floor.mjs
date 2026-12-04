#!/usr/bin/env node
// Tier A per-module coverage floors (A10, owner-approved 2026-12-04).
// Fails the nightly quality run when a module drops below its ratchet. It is
// not a required pull-request check.
//
//   node tools/quality/coverage-floor.mjs --floors <json> --workspace <json>
//       [--shell <json>] [--ui <json>]
//
// The Markdown goes to stdout; the workflow appends it to the step summary
// before honouring the exit code.
import { readJson, collectRust, percent } from "./coverage.mjs";

const USAGE = "usage: coverage-floor.mjs --floors <json> --workspace <json> [--shell <json>] [--ui <json>]";

function parseArgs(argv) {
  const options = {};
  const allowed = new Set(["--floors", "--workspace", "--shell", "--ui"]);
  for (let index = 0; index < argv.length; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (!allowed.has(flag) || value === undefined || value.startsWith("--")) {
      throw new Error(USAGE);
    }
    options[flag.slice(2)] = value;
  }
  if (!options.floors || !options.workspace) throw new Error(USAGE);
  return options;
}

function validateFloorTable(table) {
  if (!table || typeof table !== "object") throw new Error("coverage-floors: table must be an object");
  for (const group of ["modules", "ui", "candidates"]) {
    if (table[group] === undefined) continue;
    if (typeof table[group] !== "object" || table[group] === null) {
      throw new Error(`coverage-floors: '${group}' must be an object`);
    }
    for (const [name, value] of Object.entries(table[group])) {
      if (typeof value !== "number" || !Number.isFinite(value) || value < 0 || value > 100) {
        throw new Error(`coverage-floors: '${group}.${name}' must be a number from 0 to 100`);
      }
    }
  }
  if (!table.modules && !table.ui) throw new Error("coverage-floors: no floors configured");
}

function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(2);
  }

  let floors;
  try {
    floors = readJson(options.floors);
    validateFloorTable(floors);
  } catch (error) {
    console.error(`${options.floors}: ${error.message}`);
    process.exit(2);
  }

  const enforced = new Map();
  for (const [name, floor] of Object.entries(floors.modules ?? {})) enforced.set(name, floor);
  for (const [name, floor] of Object.entries(floors.ui ?? {})) enforced.set(`ui ${name}`, floor);
  const candidates = new Map(Object.entries(floors.candidates ?? {}));
  const rows = [];
  const measured = new Set();

  let workspace;
  try {
    workspace = collectRust(options.workspace);
  } catch (error) {
    console.error(`${options.workspace}: ${error.message}`);
    process.exit(2);
  }
  for (const [unit, totals] of [...workspace.units].sort(([a], [b]) => a.localeCompare(b))) {
    measured.add(unit);
    rows.push({ name: unit, covered: totals.lines[0], count: totals.lines[1] });
  }

  if (options.shell) {
    try {
      const totals = readJson(options.shell).data[0].totals.lines;
      measured.add("shell");
      rows.push({ name: "shell", covered: totals.covered, count: totals.count });
    } catch (error) {
      console.error(`${options.shell}: ${error.message}`);
      process.exit(2);
    }
  }

  if (options.ui) {
    try {
      const { total } = readJson(options.ui);
      for (const key of ["lines", "statements", "functions", "branches"]) {
        measured.add(`ui ${key}`);
        rows.push({ name: `ui ${key}`, covered: total[key].covered, count: total[key].total });
      }
    } catch (error) {
      console.error(`${options.ui}: ${error.message}`);
      process.exit(2);
    }
  }

  for (const name of enforced.keys()) {
    if (!measured.has(name)) rows.push({ name, missing: true });
  }

  const failures = [];
  const lines = [
    "## Coverage floors (Tier A)",
    "",
    "Rule: whole percent of the eight-row window minimum − 1.0; lowered only by a reviewed change. Tier B candidates are recorded but not enforced.",
    "",
    "| Module | Covered | Lines | Coverage | Floor | Result |",
    "| --- | ---: | ---: | ---: | ---: | --- |",
  ];

  for (const row of rows) {
    const floor = enforced.get(row.name);
    const candidate = candidates.get(row.name);
    if (row.missing) {
      failures.push(`${row.name}: no coverage measured (floor ${floor})`);
      lines.push(`| ${row.name} | – | – | – | ${floor} | **FAIL (not measured)** |`);
      continue;
    }
    const coverage = row.count === 0 ? 0 : (100 * row.covered) / row.count;
    const display = percent(row.covered, row.count);
    if (floor === undefined) {
      const floorCell = candidate === undefined ? "–" : `${candidate} (candidate)`;
      lines.push(`| ${row.name} | ${row.covered} | ${row.count} | ${display} | ${floorCell} | no floor |`);
      continue;
    }
    const pass = row.count > 0 && coverage + 1e-9 >= floor;
    if (!pass) failures.push(`${row.name}: ${display} < floor ${floor}`);
    lines.push(`| ${row.name} | ${row.covered} | ${row.count} | ${display} | ${floor} | ${pass ? "pass" : "**FAIL**"} |`);
  }

  console.log(lines.join("\n") + "\n");
  if (failures.length) {
    console.error("Coverage floor check failed:");
    for (const failure of failures) console.error(`  ${failure}`);
    console.error("Add tests, or change the floor in a reviewed change with evidence.");
    process.exit(1);
  }
}

main();

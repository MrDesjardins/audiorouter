import { readFileSync } from "node:fs";

// Crates that build and test on any OS (no Windows API dependency).
export const PORTABLE = new Set(["domain", "dsp", "engine", "plugin-host", "protocol", "recording", "storage"]);

export const percent = (covered, count) => (count === 0 ? "–" : `${((100 * covered) / count).toFixed(1)} %`);

export function readJson(path) {
  return JSON.parse(readFileSync(path, "utf8"));
}

/** `crates/<name>/…` → name, `src-tauri/…` → src-tauri, anything else → other. */
export function unitOf(filename) {
  const path = filename.replaceAll("\\", "/");
  const crate = /\/crates\/([^/]+)\//.exec(path);
  if (crate) return crate[1];
  if (/\/src-tauri\//.test(path)) return "src-tauri";
  return "other";
}

export function emptyTotals() {
  return { lines: [0, 0], functions: [0, 0], regions: [0, 0] };
}

export function add(totals, summary) {
  for (const key of Object.keys(totals)) {
    totals[key][0] += summary[key].covered;
    totals[key][1] += summary[key].count;
  }
}

/** Group a `cargo llvm-cov report --json --summary-only` file by crate. */
export function collectRust(path) {
  const report = readJson(path).data[0];
  const units = new Map();
  const portable = emptyTotals();
  for (const file of report.files) {
    const unit = unitOf(file.filename);
    if (!units.has(unit)) units.set(unit, emptyTotals());
    add(units.get(unit), file.summary);
    if (PORTABLE.has(unit)) add(portable, file.summary);
  }
  const all = emptyTotals();
  add(all, report.totals);
  return { units, portable, all };
}

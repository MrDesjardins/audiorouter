// How far routes can grow: run the engine, control and editor sweeps and chart
// them. A measurement to repeat after changes to routing, the editor or the
// limits, on a quiet Windows machine with AudioRouter closed.
//
//   node tools/quality/graph-scale.mjs [output-folder]          run and chart
//   node tools/quality/graph-scale.mjs --chart <data-folder>    chart only
//
// The sweeps stop at the product limits. To see beyond them, raise the
// constants in crates/domain/src/lib.rs for the run and restore them after.
import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const args = process.argv.slice(2);
const chartOnly = args[0] === "--chart";
const folder = path.resolve(
  (chartOnly ? args[1] : args[0]) ?? path.join(root, "target/graph-scale"),
);

function sweep(name, command, commandArgs, cwd = root, env = {}) {
  console.log(`\n== ${name} sweep ==`);
  const result = spawnSync(command, commandArgs, {
    cwd,
    stdio: "inherit",
    shell: process.platform === "win32",
    env: { ...process.env, AUDIOROUTER_SCALE_OUT: path.join(folder, `${name}.jsonl`), ...env },
  });
  if (result.status !== 0) throw new Error(`${name} sweep failed (${result.status})`);
}

if (!chartOnly) {
  mkdirSync(folder, { recursive: true });
  for (const file of ["engine", "control", "editor"])
    writeFileSync(path.join(folder, `${file}.jsonl`), "");
  sweep("engine", "cargo", ["bench", "--locked", "-p", "audiorouter-engine", "--bench", "graph_scale"]);
  sweep("control", "cargo", [
    "test", "--release", "--locked", "-p", "audiorouter-control", "--lib", "graph_scale",
    "--", "--ignored", "--nocapture",
  ]);
  const ui = path.join(root, "ui");
  sweep("editor", "npx", ["vite", "build", "--config", "vite.canvas-production.config.ts", "--configLoader", "runner"], ui);
  sweep(
    "editor",
    "npx",
    ["playwright", "test", "--config=playwright.production.config.ts", "graph-scale", "--headed", "--workers=1"],
    ui,
    { AUDIOROUTER_SCALE: "1" },
  );
}

const rows = readdirSync(folder)
  .filter((file) => file.endsWith(".jsonl"))
  .flatMap((file) => readFileSync(path.join(folder, file), "utf8").split("\n"))
  .filter(Boolean)
  .map((line) => JSON.parse(line));
const SIZES = [32, 64, 128, 192, 256, 384, 512];
// Route shapes land a few tools either side of a size.
const sizeOf = (nodes) => SIZES.find((size) => Math.abs(size - nodes) <= size * 0.1);
const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted.length ? sorted[Math.floor((sorted.length - 1) / 2)] : null;
};
function series(label, filter, value) {
  return {
    label,
    values: SIZES.map((size) => {
      const found = median(
        rows.filter((row) => filter(row) && sizeOf(row.nodes) === size).map(value),
      );
      return found === null ? null : Math.round(found * 10) / 10;
    }),
  };
}
const audio = (mix, label) =>
  series(label, (row) => row.layer === "engine" && row.mix === mix, (row) => row.p999Us / 26.6667);
const editor = (shape, label) =>
  series(label, (row) => row.layer === "editor" && row.shape === shape && row.throttle === 1, (row) => row.inputMedianMs);
const control = (key, label) => series(label, (row) => row.layer === "control", (row) => row[key]);

const panels = [
  {
    title: "Audio: worst-case processing time (p99.9), % of one 2.67 ms block",
    unit: "%",
    max: 120,
    target: 50,
    targetLabel: "target 50 %",
    series: [audio("light", "Light tools"), audio("typical", "Typical tools"), audio("heavy", "Heavy tools (denoise, pitch)")],
  },
  {
    title: "Editor: click a card until the screen repaints (median, ms)",
    unit: " ms",
    max: 800,
    target: 50,
    targetLabel: "target 50 ms",
    series: [editor("paths", "About 1 connection per tool"), editor("dense", "About 2 connections per tool")],
  },
  {
    title: "Backend: saving an edit (p95, ms)",
    unit: " ms",
    max: 220,
    target: 200,
    targetLabel: "target 200 ms",
    series: [control("planP95Ms", "Check the change"), control("commitP95Ms", "Save it"), control("setP95Ms", "Change one setting")],
  },
];

const html = `<!doctype html>
<meta charset="utf-8">
<title>AudioRouter route size</title>
<style>
  :root { color-scheme: light; --surface:#ffffff; --text:#191919; --muted:#666666; --grid:#e6e6e6;
    --s1:#257de0; --s2:#f47230; --s3:#00b894; }
  @media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) { color-scheme: dark;
    --surface:#191919; --text:#efefef; --muted:#9c9c9c; --grid:#333333; --s1:#338ced; --s2:#e76624; --s3:#00a888; } }
  :root[data-theme="dark"] { color-scheme: dark; --surface:#191919; --text:#efefef; --muted:#9c9c9c;
    --grid:#333333; --s1:#338ced; --s2:#e76624; --s3:#00a888; }
  body { background:var(--surface); color:var(--text); font:14px system-ui,sans-serif; margin:0; padding:16px; max-width:760px; }
  h2 { font-size:14px; margin:20px 0 4px; }
  .legend { display:flex; flex-wrap:wrap; gap:14px; color:var(--muted); font-size:12px; }
  .legend i { display:inline-block; width:14px; height:3px; margin-right:5px; vertical-align:middle; }
  svg { width:100%; height:auto; display:block; }
  svg text { fill:var(--muted); font-size:11px; }
  .readout { min-height:18px; font-size:12px; }
  table { border-collapse:collapse; font-size:12px; margin:6px 0; }
  td,th { border-bottom:1px solid var(--grid); padding:3px 8px; text-align:right; }
  td:first-child,th:first-child { text-align:left; }
  summary { color:var(--muted); cursor:pointer; margin-top:16px; }
</style>
<div id="charts"></div>
<details><summary>All numbers</summary><div id="tables"></div></details>
<script>
const sizes = ${JSON.stringify(SIZES)}, panels = ${JSON.stringify(panels)};
const W = 720, H = 230, L = 40, R = 14, T = 14, B = 30;
const x = (n) => L + ((n - 0) / 512) * (W - L - R);
for (const panel of panels) {
  const y = (v) => T + (1 - Math.min(v, panel.max) / panel.max) * (H - T - B);
  let svg = "";
  for (let i = 0; i <= 4; i++) {
    const v = (panel.max / 4) * i;
    svg += '<line x1="' + L + '" x2="' + (W - R) + '" y1="' + y(v) + '" y2="' + y(v) + '" stroke="var(--grid)"/>' +
      '<text x="' + (L - 6) + '" y="' + (y(v) + 4) + '" text-anchor="end">' + v + '</text>';
  }
  for (const [n, label] of [[64, "old limit 64"], [256, "new limit 256"]])
    svg += '<line x1="' + x(n) + '" x2="' + x(n) + '" y1="' + T + '" y2="' + (H - B) + '" stroke="var(--muted)" stroke-dasharray="2 4"/>' +
      '<text x="' + (x(n) + 4) + '" y="' + (T + 8) + '">' + label + '</text>';
  svg += '<line x1="' + L + '" x2="' + (W - R) + '" y1="' + y(panel.target) + '" y2="' + y(panel.target) + '" stroke="var(--text)" stroke-dasharray="6 4"/>' +
    '<text x="' + (W - R) + '" y="' + (y(panel.target) - 4) + '" text-anchor="end">' + panel.targetLabel + '</text>';
  for (const n of [32, 128, 192, 256, 384, 512])
    svg += '<text x="' + x(n) + '" y="' + (H - 12) + '" text-anchor="middle">' + n + '</text>';
  svg += '<text x="' + x(64) + '" y="' + (H - 12) + '" text-anchor="middle">64</text>' +
    '<text x="' + (W - R) + '" y="' + (H - 1) + '" text-anchor="end">tools on the route</text>';
  panel.series.forEach((s, index) => {
    const color = "var(--s" + (index + 1) + ")";
    const points = [];
    for (let i = 0; i < sizes.length; i++) {
      if (s.values[i] === null) continue;
      points.push([x(sizes[i]), y(s.values[i]), s.values[i]]);
      if (s.values[i] > panel.max) break; // off the chart: stop the line at the top
    }
    svg += '<polyline fill="none" stroke="' + color + '" stroke-width="2" points="' + points.map((p) => p[0] + "," + p[1]).join(" ") + '"/>';
    for (const p of points)
      svg += '<circle cx="' + p[0] + '" cy="' + p[1] + '" r="4" fill="' + color + '" stroke="var(--surface)" stroke-width="2"/>';
  });
  svg += '<line class="cross" y1="' + T + '" y2="' + (H - B) + '" stroke="var(--muted)" visibility="hidden"/>';
  const section = document.createElement("section");
  section.innerHTML = "<h2>" + panel.title + "</h2><div class=legend>" +
    panel.series.map((s, i) => '<span><i style="background:var(--s' + (i + 1) + ')"></i>' + s.label + "</span>").join("") +
    '</div><svg viewBox="0 0 ' + W + " " + H + '" role="img" aria-label="' + panel.title + '">' + svg + "</svg><div class=readout></div>";
  document.getElementById("charts").append(section);
  const chart = section.querySelector("svg"), cross = section.querySelector(".cross");
  chart.addEventListener("pointermove", (event) => {
    const box = chart.getBoundingClientRect(), px = ((event.clientX - box.x) / box.width) * W;
    const i = sizes.reduce((best, n, at) => (Math.abs(x(n) - px) < Math.abs(x(sizes[best]) - px) ? at : best), 0);
    cross.setAttribute("x1", x(sizes[i])); cross.setAttribute("x2", x(sizes[i])); cross.setAttribute("visibility", "visible");
    section.querySelector(".readout").textContent = sizes[i] + " tools: " +
      panel.series.map((s) => s.label + " " + (s.values[i] === null ? "not measured" : s.values[i] + panel.unit)).join(" · ");
  });
  document.getElementById("tables").insertAdjacentHTML("beforeend", "<h2>" + panel.title + "</h2><table><tr><th>Tools</th>" +
    panel.series.map((s) => "<th>" + s.label + "</th>").join("") + "</tr>" +
    sizes.map((n, i) => "<tr><td>" + n + "</td>" + panel.series.map((s) => "<td>" + (s.values[i] ?? "–") + "</td>").join("") + "</tr>").join("") + "</table>");
}
</script>
`;
const chart = path.join(folder, "chart.html");
writeFileSync(chart, html);
console.log(`\nChart: ${chart}`);
for (const panel of panels) {
  console.log(`\n${panel.title}\ntools: ${SIZES.join(" ")}`);
  for (const s of panel.series) console.log(`${s.label}: ${s.values.join(" ")}`);
}

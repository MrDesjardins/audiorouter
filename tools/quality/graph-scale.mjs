// How far routes can grow: run the engine, control and editor sweeps and chart
// them. A measurement to repeat after changes to routing, the editor or the
// limits, on a quiet Windows machine with AudioRouter closed.
//
//   node tools/quality/graph-scale.mjs [output-folder]          run and chart
//   node tools/quality/graph-scale.mjs --chart <data-folder>    chart only
//
// The sweeps stop at the product limits. To see beyond them, raise the
// constants in crates/domain/src/lib.rs for the run and restore them after.
// The data folder's measurement.json records when and where it was measured.
import { spawnSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import os from "node:os";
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
  writeFileSync(
    path.join(folder, "measurement.json"),
    `${JSON.stringify({ date: new Date().toLocaleDateString("en-CA"), machine: `${os.cpus()[0].model.trim()}, ${os.version()}` }, null, 2)}\n`,
  );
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
  .flatMap((file) =>
    readFileSync(path.join(folder, file), "utf8")
      .split("\n")
      .filter(Boolean)
      .map((line) => ({ ...JSON.parse(line), file })),
  );
const measurement = JSON.parse(readFileSync(path.join(folder, "measurement.json"), "utf8"));
const runs = (layer) => {
  const count = new Set(rows.filter((row) => row.layer === layer).map((row) => row.file)).size;
  return count === 1 ? "one run" : `${count} runs`;
};
const SIZES = [32, 64, 128, 192, 256, 384, 512];
const SHAPES = ["chain", "paths", "mixers", "dense"];
// Route shapes land a few tools either side of a size.
const sizeOf = (nodes) => SIZES.find((size) => Math.abs(size - nodes) <= size * 0.1);
const median = (values) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted.length ? sorted[Math.floor((sorted.length - 1) / 2)] : null;
};
function measured(filter, value) {
  return SIZES.map((size) =>
    median(rows.filter((row) => filter(row) && sizeOf(row.nodes) === size).map(value)),
  ).map((found) => (found === null ? null : Math.round(found)));
}
// A route has one layout, so audio shows the worst layout rather than a blend:
// each layout's median across runs, then the highest (and lowest) of those.
function audio(mix, label) {
  const layouts = SHAPES.map((shape) =>
    measured(
      (row) => row.layer === "engine" && row.mix === mix && row.shape === shape,
      (row) => row.p999Us / 26.6667,
    ),
  );
  const found = SIZES.map((_, i) => layouts.map((v) => v[i]).filter((v) => v !== null));
  return {
    label,
    values: found.map((v) => (v.length ? Math.max(...v) : null)),
    low: found.map((v) => (v.length ? Math.min(...v) : null)),
  };
}
// The editor and control targets are p95 limits (NFR-07, NFR-08).
const editor = (shape, label, key = "inputP95Ms") => ({
  label,
  values: measured(
    (row) => row.layer === "editor" && row.shape === shape && row.throttle === 1,
    (row) => row[key],
  ),
});
const control = (key, label) => ({
  label,
  values: measured((row) => row.layer === "control", (row) => row[key]),
});

const panels = [
  {
    file: "audio",
    title: "Audio processing time, worst route layout",
    subtitle: "p99.9 as % of one 2.67 ms block. Above 100 % some blocks finish late, so dropouts are possible.",
    unit: " %",
    target: 50,
    series: [
      audio("light", "Light tools"),
      audio("typical", "Typical tools"),
      audio("heavy", "Heavy tools (denoise, pitch)"),
    ],
  },
  {
    file: "editor",
    title: "Editor: click a card until the screen repaints",
    subtitle: "95th percentile, milliseconds. Lower is better.",
    unit: " ms",
    target: 50,
    series: [
      editor("paths", "About 1 connection per tool"),
      editor("dense", "About 2 connections per tool"),
    ],
  },
  {
    file: "control",
    title: "Backend: saving an edit",
    subtitle: "95th percentile, milliseconds. Lower is better.",
    unit: " ms",
    target: 200,
    series: [
      control("planP95Ms", "Check the change"),
      control("commitP95Ms", "Save it"),
      control("setP95Ms", "Change one setting"),
    ],
  },
];
const memory = [
  editor("paths", "About 1 connection per tool", "privateMiB"),
  editor("dense", "About 2 connections per tool", "privateMiB"),
];

const COLORS = ["#257de0", "#f47230", "#00b894"];
const escapeXml = (text) =>
  text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
const text = (x, y, content, extra = "") =>
  `<text x="${x.toFixed(1)}" y="${y.toFixed(1)}" ${extra}>${escapeXml(String(content))}</text>`;
const line = (x1, y1, x2, y2, extra) =>
  `<line x1="${x1.toFixed(1)}" y1="${y1.toFixed(1)}" x2="${x2.toFixed(1)}" y2="${y2.toFixed(1)}" ${extra}/>`;

// Static SVG with its own white surface, so it reads on light and dark pages.
function draw(panel) {
  const W = 760, H = 390, L = 48, R = 60, T = 104, B = 44;
  const all = panel.series.flatMap((s) => s.values.filter((v) => v !== null));
  const max = Math.ceil(Math.max(panel.target * 1.1, ...all) / 100) * 100;
  const x = (n) => L + (n / 512) * (W - L - R);
  const y = (v) => T + (1 - v / max) * (H - T - B);
  const muted = 'fill="#666666" font-size="12"';
  const out = [
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${W} ${H}" width="${W}" height="${H}" font-family="system-ui, Segoe UI, sans-serif" role="img" aria-label="${escapeXml(panel.title)}">`,
    `<rect width="${W}" height="${H}" fill="#ffffff"/>`,
    text(12, 24, panel.title, 'fill="#191919" font-size="16" font-weight="600"'),
    text(12, 44, panel.subtitle, muted),
  ];
  let legendX = 12;
  panel.series.forEach((s, i) => {
    out.push(line(legendX, 66, legendX + 16, 66, `stroke="${COLORS[i]}" stroke-width="3"`));
    out.push(text(legendX + 22, 70, s.label, 'fill="#191919" font-size="12"'));
    legendX += 44 + s.label.length * 6.4;
  });
  for (let i = 0; i <= 4; i++) {
    const v = (max / 4) * i;
    out.push(line(L, y(v), W - R, y(v), 'stroke="#e6e6e6"'));
    out.push(text(L - 6, y(v) + 4, v, `${muted} text-anchor="end"`));
  }
  for (const n of SIZES) out.push(text(x(n), H - B + 16, n, `${muted} text-anchor="middle"`));
  out.push(text((L + W - R) / 2, H - 8, "tools on the route", `${muted} text-anchor="middle"`));
  for (const [n, label] of [[64, "released limit: 64"], [256, "proposed: 256"]]) {
    out.push(line(x(n), T - 4, x(n), H - B, 'stroke="#999999" stroke-dasharray="2 4"'));
    out.push(text(x(n), T - 10, label, `${muted} text-anchor="middle"`));
  }
  out.push(line(L, y(panel.target), W - R, y(panel.target), 'stroke="#191919" stroke-dasharray="6 4"'));
  out.push(text(x(330), y(panel.target) - 5, `target ${panel.target}${panel.unit}`, muted));
  if (panel.unit === " %" && max >= 100) {
    out.push(line(L, y(100), W - R, y(100), 'stroke="#ec4647" stroke-width="1.5"'));
    out.push(text(x(96), y(100) - 5, "100 %: late blocks, dropouts possible", muted));
  }
  const ends = [];
  panel.series.forEach((s, i) => {
    const points = s.values
      .map((v, at) => (v === null ? null : { n: SIZES[at], v }))
      .filter(Boolean);
    out.push(
      `<polyline fill="none" stroke="${COLORS[i]}" stroke-width="2" points="${points.map((p) => `${x(p.n).toFixed(1)},${y(p.v).toFixed(1)}`).join(" ")}"/>`,
    );
    for (const p of points)
      out.push(
        `<circle cx="${x(p.n).toFixed(1)}" cy="${y(p.v).toFixed(1)}" r="4" fill="${COLORS[i]}" stroke="#ffffff" stroke-width="2"><title>${escapeXml(`${s.label}, ${p.n} tools: ${p.v}${panel.unit}`)}</title></circle>`,
      );
    const last = points.at(-1);
    if (last) ends.push({ x: x(last.n) + 8, y: y(last.v) + 4, label: `${last.v}${panel.unit}` });
  });
  // Keep the end values apart when lines finish close together.
  ends.sort((a, b) => b.y - a.y);
  let floor = Infinity;
  for (const end of ends) {
    floor = Math.min(end.y, floor - 13);
    out.push(text(end.x, floor, end.label, 'fill="#191919" font-size="12"'));
  }
  out.push("</svg>");
  return out.join("\n");
}

// The largest measured size before a series first misses its target.
function within(values, target) {
  let best = null;
  for (const [i, v] of values.entries()) {
    if (v === null) continue;
    if (v > target) break;
    best = SIZES[i];
  }
  return best === null ? "none measured (smallest size: 32)" : `${best} tools`;
}
const cell = (s, i) =>
  s.values[i] === null
    ? "–"
    : s.low && s.low[i] !== s.values[i]
      ? `${s.low[i]}–${s.values[i]}`
      : `${s.values[i]}`;
const table = (series) =>
  `<table><tr><th>Tools</th>${series.map((s) => `<th>${escapeXml(s.label)}</th>`).join("")}</tr>` +
  SIZES.map(
    (n, i) => `<tr><td>${n}</td>${series.map((s) => `<td>${cell(s, i)}</td>`).join("")}</tr>`,
  ).join("") +
  "</table>";

const html = `<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>AudioRouter: route size and performance</title>
<style>
  body { background:#ffffff; color:#191919; font:15px/1.5 system-ui,sans-serif; margin:0 auto; padding:20px; max-width:760px; }
  h1 { font-size:21px; } h2 { font-size:16px; margin:28px 0 6px; }
  svg { width:100%; height:auto; display:block; margin:14px 0 4px; }
  table { border-collapse:collapse; font-size:13px; margin:6px 0; }
  td,th { border-bottom:1px solid #e6e6e6; padding:3px 10px; text-align:right; }
  td:first-child,th:first-child { text-align:left; }
  .note { border-left:3px solid #f2a600; padding:2px 12px; }
</style>
<h1>AudioRouter: route size and performance</h1>
<p class="note">Released versions, including 0.0.42, allow <strong>64 tools</strong> on a route. 256 is a proposal that has not been released.</p>
<h2>Largest measured route within each target</h2>
<table><tr><th>Measure</th><th>Within target up to</th></tr>${panels
  .flatMap((panel) =>
    panel.series.map(
      (s) =>
        `<tr><td>${escapeXml(`${panel.title}: ${s.label} (${panel.target}${panel.unit})`)}</td><td>${within(s.values, panel.target)}</td></tr>`,
    ),
  )
  .join("")}</table>
${panels.map((panel) => `${draw(panel)}\n${table(panel.series)}`).join("\n")}
<h2>Editor memory, MiB</h2>
<p>Private memory of the browser's renderer and GPU processes in the test harness. The app's target is 400 MiB of working set. This is a different measure (browser processes only, private memory), and it was above 400 MiB at every size.</p>
${table(memory)}
<h2>How this was measured</h2>
<ul>
<li>One PC: ${escapeXml(measurement.machine)}, release builds. Measured ${measurement.date}. A slower PC will do worse.</li>
<li>p99.9 means 999 of every 1,000 audio blocks were processed at least this fast.</li>
<li>Audio: ${runs("engine")}. Each point is the worst of four layouts (one long chain, 8 parallel paths, 8 inputs into Mixers, about 2 connections per tool); the tables give the best to worst layout. 4,000 blocks of 128 frames at 48 kHz per case, on one thread.</li>
<li>Light tools: Gain, Volume, Meter. Typical: Gain, Parametric EQ, Compressor, Meter, Gate, Delay, Limiter, Bass &amp; Treble. Heavy: Speech Denoise, Denoise, Spectral Gate, Pitch, Fun Voice Changer, Graphic EQ.</li>
<li>A series stops at the size where it misses the whole block, so larger sizes are empty and values above 100 % rest on fewer cases.</li>
<li>Editor: ${runs("editor")}, production UI build in a desktop browser with Gain and Mixer cards. Backend: ${runs("control")}.</li>
<li>Not measured: playback dropouts (only processing time was timed), the packaged app on a large route, a slower PC, editing while a large route plays.</li>
</ul>
`;
for (const panel of panels) writeFileSync(path.join(folder, `${panel.file}.svg`), `${draw(panel)}\n`);
const chart = path.join(folder, "chart.html");
writeFileSync(chart, html);
console.log(`\nChart: ${chart}`);
for (const panel of [...panels, { title: "Editor memory (MiB)", series: memory }]) {
  console.log(`\n${panel.title}\ntools: ${SIZES.join(" ")}`);
  for (const s of panel.series) console.log(`${s.label}: ${SIZES.map((_, i) => cell(s, i)).join(" | ")}`);
}

// Writes the tool guides: site/tools/ (English) and, for every language in
// guide-i18n.mjs with an overlay folder of translated tools, its <dir>/tools/.
//   node site/generate-guides.mjs                  every language, strict
//   node site/generate-guides.mjs --lang fr        only French (validated and written alone)
//   node site/generate-guides.mjs --lang en        only English
//   node site/generate-guides.mjs --count          how many strings a translator must provide
// The translation format and the missing-key rule are described in guide-i18n.mjs
// and in site/README.md.
import { readFile, writeFile, mkdir, readdir, unlink } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { loadGuideRecordings } from "./guide-recordings.mjs";
import {
  countTranslatable,
  languages,
  loadEnglish,
  loadOverlay,
  localizeCatalog,
  localizeKind,
  overlayKinds,
} from "./guide-i18n.mjs";
import { strings } from "./guide-strings.mjs";
const site = dirname(fileURLToPath(import.meta.url));
const esc = (value) =>
  String(value ?? "").replace(
    /[&<>"']/g,
    (c) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[
        c
      ],
  );
// Turkish İ and ı would not match a typed i; guides.js folds the query the same way.
const searchFold = (s) => s.toLowerCase().replace(/i\u0307/g, "i").replace(/ı/g, "i");
const slug = (kind) => kind.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
const argument = (name) => {
  const hit = process.argv.findIndex((a) => a === name || a.startsWith(name + "="));
  if (hit < 0) return undefined;
  return process.argv[hit].includes("=")
    ? process.argv[hit].split("=")[1]
    : process.argv[hit + 1];
};
const onlyLangs = argument("--lang")?.split(",");
const knownLangs = ["en", ...languages.map((l) => l.lang)];
for (const l of onlyLangs ?? [])
  if (!knownLangs.includes(l))
    throw Error("Unknown --lang " + l + " (use " + knownLangs.join(", ") + ")");
const wanted = (lang) => !onlyLangs || onlyLangs.includes(lang);

const english = loadEnglish(site);
const tools = english.tools;
if (new Set(tools.map((t) => t.kind)).size !== tools.length)
  throw Error("Duplicate guide kind");
const tutorials = english.tutorials;
const recordings = loadGuideRecordings();
const mediaVersion = (path) => esc(path) + "?v=" + createHash("sha256").update(readFileSync(resolve(site, path))).digest("hex").slice(0, 12);
// Same rule as tools/site/check-tool-guide-videos.mjs: property clips and the
// demo carry audio unless marked silent; configuration overviews never do.
const clipHasSound = (clip) =>
  clip.silent !== true &&
  (clip.video.endsWith("-demo.mp4") || clip.video.includes("--"));
const clipId = (clip) =>
  "clip-" + clip.video.replace(/^.*\//, "").replace(/\.mp4$/, "");
for (const tool of tools)
  if (!tutorials[tool.kind]) throw Error("Missing tutorial: " + tool.kind);
for (const tool of tools)
  if (!english.pageText[tool.kind]?.searchTitle)
    throw Error("No search title for " + tool.kind);
const visualTypes = {
  gain: "gain",
  volume: "volume",
  bassTreble: "bassTreble",
  graphicEq: "graphicEq",
  parametricEq: "parametricEq",
  compressor: "dynamics",
  gate: "gate",
  limiter: "limiter",
  delay: "delay",
  pitch: "pitch",
  funVoiceChanger: "pitch",
  dehum: "dehum",
  declick: "declick",
  denoise: "denoise",
  speechDenoise: "speechDenoise",
  spectralGate: "spectralGate",
  firFilter: "fir",
  mute: "mute",
  inputSwitch: "inputSwitch",
  outputSwitch: "outputSwitch",
  duck: "duck",
  timeShift: "buffer",
  mixer: "mixerTwoTrack",
  meter: "meter",
  recorder: "recording",
  plugin: "plugin",
  instrument: "plugin",
  testSignal: "tone",
  audioFile: "media",
  soundboard: "media",
  physicalInput: "channels",
  networkSend: "network",
  networkReceive: "network",
  group: "group",
};
// Slider ranges of the interactive example: [key, minimum, maximum, initial,
// step, unit]. The captions are per-tool text in guide-content/page-text.json.
const demos = {
  gain: [["gainDb", -18, 12, 0, 1, "dB"]],
  volume: [["percent", 0, 200, 100, 1, "%"]],
  bassTreble: [
    ["bassDb", -12, 12, 0, 1, "dB"],
    ["bassFrequencyHz", 80, 1000, 500, 10, "Hz"],
    ["trebleDb", -12, 12, 0, 1, "dB"],
    ["trebleFrequencyHz", 800, 12000, 1500, 50, "Hz"],
  ],
  compressor: [
    ["thresholdDb", -60, 0, -18, 1, "dB"],
    ["ratio", 1, 20, 3, 0.5, ":1"],
  ],
  gate: [
    ["thresholdDb", -80, 0, -45, 1, "dBFS"],
    ["rangeDb", 0, 80, 60, 1, "dB"],
  ],
  limiter: [["ceilingDb", -12, 0, -1, 0.5, "dB"]],
  parametricEq: [
    ["frequencyHz", 20, 20000, 100, 10, "Hz"],
    ["gainDb", -18, 18, 4, 0.5, "dB"],
    ["q", 0.1, 20, 0.7, 0.1, ""],
  ],
  firFilter: [
    ["wetPercent", 0, 100, 100, 1, "%"],
    ["gainDb", -24, 12, 0, 1, "dB"],
  ],
  networkReceive: [["bufferMs", 10, 500, 40, 5, "ms"]],
  dehum: [
    ["frequencyHz", 45, 65, 60, 1, "Hz"],
    ["harmonics", 1, 8, 4, 1, ""],
    ["amountPercent", 0, 100, 50, 1, "%"],
  ],
  declick: [["thresholdPercent", 0, 100, 50, 1, "%"]],
  denoise: [
    ["reductionPercent", 0, 100, 70, 1, "%"],
    ["floorPercent", 0, 100, 10, 1, "%"],
  ],
  speechDenoise: [["strengthPercent", 0, 100, 70, 1, "%"]],
  spectralGate: [
    ["thresholdDb", -20, 20, 3, 1, "dB"],
    ["reductionDb", 0, 80, 40, 1, "dB"],
  ],
  delay: [["delayMs", 0, 1000, 0, 10, "ms"]],
  pitch: [["semitones", -12, 12, 0, 1, "semitones"]],
  funVoiceChanger: [
    ["pitchSemitones", -12, 12, -5, 1, "st"],
    ["formantSemitones", -12, 12, -3, 1, "st"],
    ["ringDepthPercent", 0, 100, 0, 5, "%"],
  ],
  duck: [["amountDb", 0, 40, 6, 1, "dB"]],
  testSignal: [
    ["frequencyHz", 100, 3000, 440, 20, "Hz"],
    ["levelDb", -36, 0, -12, 1, "dBFS"],
  ],
  mixer: [
    ["track1Percent", 0, 100, 80, 1, "%"],
    ["track2Percent", 0, 100, 55, 1, "%"],
  ],
};
// Pictures with a time axis and a playhead, and pictures with no motion.
const timelineKinds = new Set([
  "gain",
  "volume",
  "compressor",
  "limiter",
  "gate",
  "duck",
  "delay",
  "audioFile",
  "soundboard",
]);
const stillKinds = new Set(["group", "physicalInput"]);
const audioKinds = new Set([
  "gain",
  "volume",
  "bassTreble",
  "graphicEq",
  "parametricEq",
  "compressor",
  "gate",
  "limiter",
  "delay",
  "pitch",
  "funVoiceChanger",
  "dehum",
  "declick",
  "denoise",
  "speechDenoise",
  "spectralGate",
  "firFilter",
  "mute",
  "inputSwitch",
  "outputSwitch",
  "duck",
  "timeShift",
  "mixer",
  "meter",
  "recorder",
  "testSignal",
  "audioFile",
  "networkSend",
  "networkReceive",
]);
// Selects of the interactive example. Their captions and option labels are in
// page-text.json (`selects`); this only says which tool has which select, and
// how English has always wrapped them.
const selectLayout = {
  physicalInput: { wrapper: "single", keys: ["channelMode"] },
  mute: { wrapper: "single", keys: ["muted"] },
  inputSwitch: { wrapper: "pair", keys: ["selected", "fade"] },
  outputSwitch: { wrapper: "single", keys: ["selected"] },
};

const outputDir = (dir) => (dir ? dir + "/tools" : "tools");

/** Every page of one language, as [relative path, html] pairs. */
function renderLanguage({ lang, dir, S, list }) {
  // English text that was always written without escaping stays that way (byte
  // for byte); other languages are escaped.
  const h = (s) => (lang === "en" ? s : esc(s));
  const up = dir ? "../../" : "../";
  const unit = (u) => S.units[u] ?? u;
  const media = (path) => up + mediaVersion(path);
  const clipsOf = (item) => item.clips;

  // One player and a list of clips instead of one <video> per clip: a page
  // downloads a single poster, and no video bytes until the reader presses
  // play. Each list entry links to its MP4, so the page works without script.
  const recordingSection = (clips) => {
    if (!clips.length) return "";
    const first = clips[0];
    return (
      '<section class="guide-section" id="in-the-app"><h2>' + h(S.inAppH) + "</h2><p>" +
      h(
        clips.some((clip) => clip.property && !clip.silent)
          ? S.clipsSound
          : S.clipsSilent,
      ) +
      (clips.length > 1 ? h(S.pickClip) : "") +
      "</p>" +
      (S.videoLanguage && lang !== "en"
        ? '<p class="guide-note">' + h(S.videoLanguage) + "</p>"
        : "") +
      '<div class="guide-player" data-guide-player><div class="guide-player-screen"><video controls preload="none" playsinline width="720" height="1280" poster="' +
      media(first.poster) +
      '" aria-label="' +
      esc(first.title) +
      '"><source src="' +
      media(first.video) +
      '" type="video/mp4"></video></div><div class="guide-player-side"><div class="guide-player-caption" aria-live="polite"><h3>' +
      esc(first.title) +
      "</h3><p>" +
      esc(first.description) +
      '</p></div><ol class="guide-clip-list" aria-label="' + h(S.recordingsLabel) + '">' +
      clips
        .map(
          (clip, index) =>
            '<li><a class="guide-clip" id="' +
            esc(clipId(clip)) +
            '" href="' +
            media(clip.video) +
            '" data-poster="' +
            media(clip.poster) +
            '" data-title="' +
            esc(clip.title) +
            '" data-description="' +
            esc(clip.description) +
            '"' +
            (index ? "" : ' aria-current="true"') +
            '><span class="guide-clip-index">' +
            String(index + 1).padStart(2, "0") +
            '</span><span class="guide-clip-title">' +
            esc(clip.title) +
            '</span><span class="guide-clip-badge">' +
            h(clipHasSound(clip) ? S.sound : S.silent) +
            "</span></a></li>",
        )
        .join("") +
      "</ol></div></div></section>"
    );
  };
  // Tabs are enhanced by guides.js. Without script, the <noscript> style in the
  // head shows every panel and hides the tab bar.
  const tabButton = (id, label, count) =>
    '<button type="button" role="tab" id="tab-' +
    id +
    '" aria-controls="panel-' +
    id +
    '" data-tab="' +
    id +
    '" aria-selected="' +
    (id === "overview") +
    '"' +
    (id === "overview" ? "" : ' tabindex="-1"') +
    ">" +
    esc(label) +
    (count ? '<span class="guide-tab-count">' + count + "</span>" : "") +
    "</button>";
  const panelOpen = (id) =>
    '<div class="guide-panel" role="tabpanel" id="panel-' +
    id +
    '" aria-labelledby="tab-' +
    id +
    '"' +
    (id === "overview" ? "" : " hidden") +
    ">";
  const noscriptTabs =
    "<noscript><style>.guide-tabs{display:none}.guide-panel[hidden]{display:block}</style></noscript>";
  const header =
    '<a class="guide-skip" href="#guide-main">' + h(S.skip) + '</a><div data-header></div>';
  const doc = (title, description, body, scripts = "") =>
    '<!doctype html><html lang="' + lang + '"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>' +
    esc(title) +
    '</title><meta name="description" content="' +
    esc(description) +
    '"><link rel="icon" href="' + up + 'assets/mark.svg"><link rel="stylesheet" href="' + up + 'assets/site.css"><link rel="stylesheet" href="' + up + 'assets/guides.css?v=tabs-1"><script defer src="' + up + 'assets/site.js"></script>' +
    scripts +
    '</head><body class="guide-body">' +
    header +
    body +
    '<footer class="guide-footer"><a href="index.html">' + h(S.exploreAll) + "</a><p>" + h(S.footerTag) + '</p><a href="../manual.html">' + h(S.manual) + '</a> · <a href="https://github.com/MrDesjardins/audiorouter">' + h(S.source) + "</a></footer></body></html>";
  const value = (v, u) =>
    esc(typeof v === "object" ? JSON.stringify(v) : v) +
    (u ? " " + esc(unit(u)) : "");
  const property = (p, i, clips = []) => {
    const bounded = Number.isFinite(p.minimum) && Number.isFinite(p.maximum);
    const clip = clips.find((c) => c.property === p.key);
    return (
      '<article class="guide-property" id="property-' +
      esc(slug(p.key).replace(/[^a-z0-9-]/g, "")) +
      '"><div class="property-heading"><span class="property-number">' +
      String(i + 1).padStart(2, "0") +
      "</span><div><h3>" +
      esc(p.label) +
      "</h3><code>" +
      esc(p.key) +
      '</code></div></div><p class="property-meaning">' +
      esc(p.meaning) +
      '</p><div class="property-facts"><span><small>' + h(S.rangeChoices) + "</small><strong>" +
      (bounded
        ? value(p.minimum, p.unit) + " → " + value(p.maximum, p.unit)
        : p.options
          ? esc(p.options.join(" · "))
          : p.type === "boolean"
            ? h(S.onOff)
            : p.type === "action"
              ? h(S.explicitAction)
              : h(S.dependsSel)) +
      "</strong></span><span><small>" + h(S.defaultLabel) + "</small><strong>" +
      (p.default === undefined || p.default === null
        ? h(S.chooseExplicitly)
        : value(p.default, p.unit)) +
      "</strong></span></div>" +
      (p.increase || p.decrease
        ? '<div class="property-direction">' +
          (p.decrease
            ? "<p><b>" + h(S.lower) + "</b>" + esc(p.decrease) + "</p>"
            : "") +
          (p.increase
            ? "<p><b>" + h(S.higher) + "</b>" + esc(p.increase) + "</p>"
            : "") +
          "</div>"
        : "") +
      (p.example
        ? '<p class="property-example"><b>' + h(S.tryThis) + "</b>" + esc(p.example) + "</p>"
        : "") +
      (p.caution
        ? '<p class="property-note"><b>' + h(S.keepInMind) + "</b> " +
          esc(p.caution) +
          "</p>"
        : "") +
      (clip
        ? '<a class="property-watch" href="#' +
          esc(clipId(clip)) +
          '"><span aria-hidden="true">▶</span>' +
          S.watch(esc(p.label)) +
          "</a>"
        : "") +
      "</article>"
    );
  };

  const pages = [];
  for (const item of list) {
    const { t, tutorial, number } = item;
    const clips = clipsOf(item);
    const clipCount = clips.length;
    const pageText = item.pageText;
    const controls =
      t.kind === "graphicEq"
        ? t.properties.map((p) => [p.key, p.label, -18, 18, p.default, 1, "dB"])
        : (demos[t.kind] || []).map(([key, min, max, initial, step, u]) => [
            key,
            pageText.demo?.[key] ?? key,
            min,
            max,
            initial,
            step,
            unit(u),
          ]);
    const notes =
      t.kind === "group" ? S.noteGroup : S.noteGeneric;
    let extras = "";
    if (t.filterTypes)
      extras +=
        '<section class="guide-section" id="filter-shapes"><div class="eyebrow">' + h(S.shapesEyebrow) + "</div><h2>" + h(S.shapesH) + '</h2><div class="guide-shape-grid">' +
        t.filterTypes
          .map(
            (v) =>
              "<article><h3>" +
              esc(v.key) +
              "</h3><p>" +
              esc(v.meaning) +
              "</p></article>",
          )
          .join("") +
        "</div></section>";
    if (t.actions)
      extras +=
        '<section class="guide-section" id="actions"><div class="eyebrow">' + h(S.actionsEyebrow) + "</div><h2>" + h(S.actionsH) + '</h2><div class="guide-actions">' +
        (Array.isArray(t.actions)
          ? t.actions
          : Object.entries(t.actions).map(([k, v]) => ({ label: k, meaning: v }))
        )
          .map((a) =>
            typeof a === "string"
              ? "<p>" + esc(a) + "</p>"
              : "<article><h3>" +
                esc(a.label || a.title || a.key || a.action || S.actionDefault) +
                "</h3><p>" +
                esc(a.meaning || a.description || a.effect || "") +
                "</p>" +
                (a.caution ? "<p>" + esc(a.caution) + "</p>" : "") +
                "</article>",
          )
          .join("") +
        "</div></section>";
    const illustrationBands =
      t.kind === "parametricEq"
        ? [
            { frequencyHz: 100, gainDb: 4, q: 0.7, filterType: "lowShelf" },
            { frequencyHz: 650, gainDb: 4, q: 1, filterType: "peaking" },
            { frequencyHz: 2800, gainDb: -6, q: 4, filterType: "notch" },
            { frequencyHz: 10000, gainDb: 3, q: 0.7, filterType: "highShelf" },
          ].map((band, j) => ({ label: pageText.bands[j], ...band }))
        : [];
    const graphicBands =
      t.kind === "graphicEq"
        ? t.properties.map((p, j) => ({
            key: p.key,
            label: p.label,
            frequencyHz: [31.5, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000][
              j
            ],
          }))
        : [];
    const data = {
      kind: t.kind,
      title: t.title,
      type: visualTypes[t.kind] || "routing",
      description: t.concept,
      routeLabels: pageText.route,
      tutorial,
      controls,
      filterTypes: t.filterTypes || [],
      illustrationBands,
      graphicBands,
      audioRelevant: audioKinds.has(t.kind),
    };
    const json = JSON.stringify(data).replace(/</g, "\\u003c");
    const parametricBandSelectors =
      t.kind === "parametricEq"
        ? '<div class="guide-band-selects" aria-label="' + h(S.bandPickerLabel) + '"><label>' + h(S.bandToEdit) + '<select data-demo-option="selectedBand" aria-label="' + h(S.bandSelectAria) + '">' +
          illustrationBands
            .map(
              (band, j) =>
                '<option value="' +
                j +
                '"' +
                (j === 0 ? " selected" : "") +
                ">" +
                esc(S.bandOption(j + 1, band.label, band.frequencyHz)) +
                "</option>",
            )
            .join("") +
          '</select></label><label>' + h(S.filterShape) + '<select data-demo-option="filterType" aria-label="' + h(S.filterShapeAria) + '">' +
          t.filterTypes
            .map(
              (v) =>
                '<option value="' +
                v.key +
                '"' +
                (v.key === illustrationBands[0].filterType ? " selected" : "") +
                ">" +
                esc(S.shapes[v.key] || v.key) +
                "</option>",
            )
            .join("") +
          "</select></label></div>"
        : "";
    const selectHtml = (key, wrapper) => {
      const sel = pageText.selects[key];
      return (
        (wrapper === "single" ? '<label class="guide-demo-select">' : "<label>") +
        h(sel.caption) +
        '<select data-demo-option="' + key + '" aria-label="' + h(sel.aria) + '">' +
        Object.entries(sel.options)
          .map(([value, label]) => '<option value="' + value + '">' + h(label) + "</option>")
          .join("") +
        "</select></label>"
      );
    };
    const layout = selectLayout[t.kind];
    const exampleSelects =
      t.kind === "parametricEq"
        ? parametricBandSelectors
        : layout
          ? layout.wrapper === "pair"
            ? '<div class="guide-band-selects">' + layout.keys.map((k) => selectHtml(k, "pair")).join("") + "</div>"
            : selectHtml(layout.keys[0], "single")
          : "";
    const adjacent = (offset) => list[(list.indexOf(item) + list.length + offset) % list.length].t;
    const guideNext =
      list.length > 1
        ? '<nav class="guide-next" aria-label="' + h(S.moreGuides) + '"><a href="' +
          slug(adjacent(-1).kind) +
          '.html">← ' +
          esc(adjacent(-1).title) +
          '</a><a href="' +
          slug(adjacent(1).kind) +
          '.html">' +
          esc(adjacent(1).title) +
          ' →</a></nav>'
        : "";
    const body =
      '<main id="guide-main"><div class="guide-hero"><div><a class="guide-back" href="index.html">' + h(S.back) + '</a><p class="eyebrow">' + h(S.eyebrow(number, tools.length)) + "</p><h1>" +
      esc(t.title) +
      '</h1><p class="guide-lede">' +
      esc(t.purpose) +
      '</p><div class="guide-tags"><span>' + h(S.tagVisual) + "</span><span>" +
      h(S.tagControls(t.properties.length)) +
      "</span>" +
      (audioKinds.has(t.kind)
        ? "<span>" + h(S.tagAudio) + "</span>"
        : "<span>" + h(S.tagAnimated) + "</span>") +
      '</div><a class="button primary" href="#see-it">' + h(S.seeHow) + '</a></div><div class="guide-hero-note"><span class="guide-orbit" aria-hidden="true">∿</span><p>' +
      esc(t.signalBehavior) +
      '</p></div></div><div class="guide-layout"><aside class="guide-toc"><span class="eyebrow">' + h(S.onThisPage) + '</span><a href="#understand">' + h(S.tocIdea) + '</a><a href="#see-it">' + h(S.tocSee) + '</a><a href="#configuration">' + h(S.tocControls) + "</a>" +
      t.properties
        .map(
          (p) =>
            '<a class="toc-property" href="#property-' +
            esc(slug(p.key).replace(/[^a-z0-9-]/g, "")) +
            '">' +
            esc(p.label) +
            "</a>",
        )
        .join("") +
      (clipCount ? '<a href="#in-the-app">' + h(S.tocApp) + "</a>" : "") +
      '<a href="#examples">' + h(S.tocExamples) + '</a><a href="#avoid">' + h(S.tocMistakes) + '</a></aside><div class="guide-article"><div class="guide-tabs" role="tablist" aria-label="' + h(S.tabsLabel) + '">' +
      tabButton("overview", S.tabOverview) +
      tabButton("settings", S.tabSettings, t.properties.length) +
      (clipCount ? tabButton("videos", S.tabVideos, clipCount) : "") +
      tabButton("examples", S.tabExamples) +
      "</div>" +
      panelOpen("overview") +
      '<section class="guide-section" id="understand"><div class="eyebrow">' + h(S.step1) + "</div><h2>" + h(S.howItWorks) + '</h2><p class="guide-concept">' +
      esc(t.concept) +
      '</p><div class="guide-route" aria-label="' + h(S.routeLabel) + '">' +
      tutorial.route
        .map(
          (label, index) =>
            (index ? '<b aria-hidden="true">→</b>' : "") +
            "<span>" +
            esc(label) +
            "</span>",
        )
        .join("") +
      "</div><h3>" + h(S.useIt) + '</h3><ol class="guide-walkthrough">' +
      tutorial.steps.map((step) => "<li>" + esc(step) + "</li>").join("") +
      '</ol><div class="guide-outcomes"><article><h3>' + h(S.success) + "</h3><p>" +
      esc(tutorial.success) +
      "</p></article><article><h3>" + h(S.fails) + "</h3><p>" +
      esc(tutorial.check) +
      '</p></article></div><p class="guide-note">' +
      esc(notes) +
      '</p></section><section class="guide-section" id="see-it"><div class="eyebrow">' + h(S.step2) + "</div><h2>" + h(S.tryExample) + "</h2><p>" +
      esc(tutorial.listen) +
      "</p><div data-guide-demo></div>" +
      exampleSelects +
      "" +
      (controls.length
        ? '<div class="guide-demo-controls" aria-label="' + h(S.illusControls) + '">' +
          controls
            .map(
              ([key, label, min, max, initial, step, u]) =>
                "<label>" +
                esc(label) +
                '<output id="demo-value-' +
                key +
                '">' +
                initial +
                " " +
                esc(u) +
                '</output><input type="range" data-demo-key="' +
                key +
                '" data-unit="' +
                esc(u) +
                '" min="' +
                min +
                '" max="' +
                max +
                '" step="' +
                step +
                '" value="' +
                initial +
                '" aria-label="' + esc(S.illusAria(label)) + '"></label>',
            )
            .join("") +
          "</div>"
        : "") +
      '<p class="guide-note">' +
      // Keep in step with guide-animation.js: which pictures have a time axis
      // (playhead), which only move, and which are still.
      h(
        t.kind === "recorder"
          ? S.noteRecorder
          : timelineKinds.has(t.kind)
            ? S.noteTimeline
            : audioKinds.has(t.kind)
              ? S.noteAudio
              : stillKinds.has(t.kind)
                ? S.noteStill
                : S.noteAnimated,
      ) +
      "</p></section></div>" +
      panelOpen("settings") +
      '<section class="guide-section" id="configuration"><div class="eyebrow">' + h(S.step3) + "</div><h2>" + h(S.settingsH) + "</h2>" +
      (t.propertyFamily
        ? "<p>" +
          esc(
            S.bandsIntro +
              (t.propertyFamily.recordingNote ? " " + t.propertyFamily.recordingNote : ""),
          ) +
          "</p>"
        : "") +
      (t.properties.length
        ? t.properties.map((p, j) => property(p, j, clips)).join("")
        : '<div class="guide-property"><h3>' + h(S.noNumericTitle) + "</h3><p>" +
          esc(t.kind === "meter" ? S.noNumericMeter : S.noNumericOther) +
          "</p></div>") +
      "</section>" +
      extras +
      "</div>" +
      (clipCount ? panelOpen("videos") + recordingSection(clips) + "</div>" : "") +
      panelOpen("examples") +
      '<section class="guide-section" id="examples"><div class="eyebrow">' + h(S.step4) + "</div><h2>" + h(S.examplesH) + '</h2><div class="guide-recipes">' +
      t.recipes
        .map(
          (r, j) =>
            '<article><span class="recipe-index">' + h(S.exampleN(j + 1)) + "</span><h3>" +
            esc(r.title) +
            "</h3><ol>" +
            r.steps.map((step) => "<li>" + esc(step) + "</li>").join("") +
            "</ol></article>",
        )
        .join("") +
      '</div><p class="guide-note">' + h(S.startingPoints) + '</p></section><section class="guide-section" id="avoid"><div class="eyebrow">' + h(S.step5) + "</div><h2>" + h(S.mistakesH) + '</h2><ul class="guide-mistakes">' +
      t.commonMistakes.map((m) => "<li>" + esc(m) + "</li>").join("") +
      "</ul></section></div>" +
      guideNext +
      '</div></div></main><script type="application/json" id="guide-data">' +
      json +
      "</script>";
    pages.push([
      slug(t.kind) + ".html",
      doc(
        pageText.searchTitle + S.titleSuffix,
        t.purpose,
        body,
        '<script defer src="' + up + 'assets/guide-i18n.js"></script><script defer src="' + up + 'assets/guide-animation.js"></script><script defer src="' + up + 'assets/guide-signal.js"></script><script defer src="' + up + 'assets/guide-audio.js"></script><script defer src="' + up + 'assets/guide-playback.js"></script><script defer src="' + up + 'assets/guides.js?v=i18n-1"></script>' +
          noscriptTabs,
      ),
    ]);
  }
  const cards = list
    .map(
      ({ t }) =>
        '<a class="guide-index-card" href="' +
        slug(t.kind) +
        '.html" data-guide-search="' +
        searchFold(
          esc(
            t.title +
              " " +
              t.purpose +
              " " +
              t.properties.map((p) => p.label).join(" "),
          ),
        ) +
        '"><span class="guide-card-symbol" aria-hidden="true">∿</span><h2>' +
        esc(t.title) +
        "</h2><p>" +
        esc(t.purpose) +
        "</p><small>" +
        h(S.controlsCount(t.properties.length)) +
        " · " +
        h(audioKinds.has(t.kind) ? S.cardAudio : S.cardAnim) +
        "</small><b>" + h(S.explore) + "</b></a>",
    )
    .join("");
  pages.push([
    "index.html",
    doc(
      S.indexTitle + S.titleSuffix,
      S.indexDesc,
      '<main id="guide-main"><section class="guide-index-hero"><p class="eyebrow">' + h(S.indexEyebrow) + "</p><h1>" + h(S.indexEyebrow) + "</h1><p>" + h(S.indexLead) + '</p><label class="guide-search">' + h(S.searchLabel) + '<input type="search" id="guide-search" placeholder="' + h(S.searchPlaceholder) + '" autocomplete="off"></label><p id="guide-count" role="status">' +
        h(S.count(list.length)) +
        '</p></section><section class="guide-index-grid" aria-label="' + h(S.gridLabel) + '">' +
        cards +
        '</section><p class="guide-no-results" hidden>' + h(S.noResults) + "</p>" +
        (lang !== "en" && list.length < tools.length
          ? '<p class="guide-more-english">' + h(S.moreInEnglish) + ' <a href="../../tools/index.html" hreflang="en">' + h(S.moreInEnglishLink) + "</a></p>"
          : "") +
        "</main>",
      '<script defer src="' + up + 'assets/guide-i18n.js"></script><script defer src="' + up + 'assets/guides.js?v=i18n-1"></script>',
    ),
  ]);
  return pages;
}

// ---- Which languages, which tools ------------------------------------------
const problems = [];
const plans = [
  {
    lang: "en",
    dir: "",
    S: strings.en,
    list: tools.map((t, i) => ({
      t,
      tutorial: tutorials[t.kind],
      clips: recordings[t.kind] ?? [],
      pageText: english.pageText[t.kind],
      number: i + 1,
    })),
  },
];
for (const l of languages) {
  const overlay = loadOverlay(l.dir, site);
  const kinds = overlay ? overlayKinds(overlay) : new Set();
  const list = [];
  const unknown = [...kinds].filter((k) => !tools.some((t) => t.kind === k));
  for (const k of unknown) problems.push(`${l.lang}: unknown tool kind "${k}" in guide-content/${l.dir}/`);
  tools.forEach((tool, i) => {
    if (!kinds.has(tool.kind)) return;
    const result = localizeKind(tool.kind, english, overlay, l.lang, recordings[tool.kind] ?? []);
    if (result.problems.length) {
      if (wanted(l.lang)) problems.push(...result.problems);
      return;
    }
    list.push({
      t: result.tool,
      tutorial: result.tutorial,
      clips: result.clips,
      pageText: result.pageText,
      number: i + 1,
    });
  });
  plans.push({ lang: l.lang, dir: l.dir, S: strings[l.lang], list, overlay });
}

const catalogPath = resolve(site, "assets/tool-catalog.json");
const catalog = JSON.parse(await readFile(catalogPath, "utf8"));
const alias = {
  "Input device": "physicalInput",
  "Application capture": "applicationCapture",
  "Endpoint loopback": "endpointLoopback",
  "Output device": "physicalOutput",
  "Parametric EQ": "parametricEq",
  "Gate / Expander": "gate",
  Delay: "delay",
};
for (const item of catalog.tools) {
  const t = tools.find(
    (t) =>
      t.kind === alias[item.name] ||
      t.title.toLowerCase() === item.name.toLowerCase(),
  );
  if (!t) throw Error("No guide for " + item.name);
  item.kind = t.kind;
  item.guide = "tools/" + slug(t.kind) + ".html";
}
for (const kind of ["virtualRenderSource", "virtualCaptureSink", "group"]) {
  const t = tools.find((t) => t.kind === kind);
  if (!catalog.tools.some((x) => x.kind === kind))
    catalog.tools.push({
      name: t.title,
      category: kind === "group" ? "Organization" : "Virtual cables",
      description: t.purpose,
      icon: kind === "group" ? "▢" : "⇄",
      kind,
      guide: "tools/" + slug(kind) + ".html",
    });
}
catalog.nodeKinds = tools.filter((t) => t.kind !== "group").length;
catalog.guideCount = tools.length;

if (process.argv.includes("--count")) {
  const counts = countTranslatable(english, catalog.tools);
  const total = Object.values(counts).reduce((a, b) => a + b, 0);
  console.log(
    "Translatable strings per language (guide pages; the page frame is in guide-strings.mjs):",
  );
  for (const [file, n] of Object.entries(counts)) console.log("  " + file + ".json: " + n);
  console.log("  total: " + total);
  process.exit(0);
}

// Language blocks in the catalog: category for every tool, name and description
// (and the guide link) for translated tools. Stale blocks are removed first.
for (const plan of plans.filter((p) => p.lang !== "en" && wanted(p.lang))) {
  for (const item of catalog.tools) {
    delete item[plan.lang];
    if (item.guideLangs)
      item.guideLangs = item.guideLangs.filter((l) => l !== plan.lang);
  }
  if (!plan.list.length) continue;
  for (const item of catalog.tools) {
    const category = plan.S.categories[item.category];
    if (!category)
      problems.push(`${plan.lang}: no translation for the tool category "${item.category}" (guide-strings.mjs)`);
    const translated = plan.list.find((x) => x.t.kind === item.kind);
    if (!translated) {
      item[plan.lang] = { category };
      continue;
    }
    const loc = localizeCatalog(
      item,
      tools.find((t) => t.kind === item.kind),
      translated.t,
      plan.overlay.catalog[item.kind],
      plan.lang,
    );
    problems.push(...loc.problems);
    (item.guideLangs ??= []).push(plan.lang);
    item[plan.lang] = { name: loc.name, category, description: loc.description };
  }
}
for (const item of catalog.tools) {
  if (item.guideLangs)
    item.guideLangs = languages.map((l) => l.lang).filter((l) => item.guideLangs.includes(l));
  if (item.guideLangs && !item.guideLangs.length) delete item.guideLangs;
}
for (const plan of plans)
  for (const kind of plan.overlay ? [...overlayKinds(plan.overlay)] : [])
    if (wanted(plan.lang) && !catalog.tools.some((x) => x.kind === kind) && tools.some((t) => t.kind === kind))
      problems.push(`${plan.lang}: tool "${kind}" is not in the tool catalog`);

if (problems.length) {
  console.error(
    "The guide translations are incomplete or do not match the English source:\n" +
      [...new Set(problems)].map((p) => "  - " + p).join("\n") +
      "\n\n" + problems.length + " problem(s). Nothing was written.",
  );
  process.exit(1);
}

for (const plan of plans.filter((p) => wanted(p.lang))) {
  const folder = resolve(site, outputDir(plan.dir));
  await mkdir(folder, { recursive: true });
  const pages = plan.lang === "en" || plan.list.length ? renderLanguage(plan) : [];
  for (const [name, html] of pages) await writeFile(resolve(folder, name), html);
  if (plan.lang !== "en") {
    // A tool whose translation was removed must not leave a page behind.
    const keep = new Set(pages.map(([name]) => name));
    for (const name of await readdir(folder))
      if (name.endsWith(".html") && !keep.has(name)) await unlink(resolve(folder, name));
  }
  if (plan.lang !== "en")
    console.log(
      plan.lang + ": " + plan.list.length + " of " + tools.length + " guides translated" +
        (plan.list.length ? " (" + plan.list.map((x) => slug(x.t.kind)).join(", ") + ")" : "") + ".",
    );
}

if (wanted("en")) {
  await writeFile(
    resolve(site, "assets/guide-manifest.json"),
    JSON.stringify(
      {
        version: 1,
        guides: tools.map((t) => ({
          kind: t.kind,
          title: t.title,
          path: "tools/" + slug(t.kind) + ".html",
          propertyCount: t.properties.length,
          audioRelevant: audioKinds.has(t.kind),
        })),
      },
      null,
      2,
    ) + "\n",
  );
  console.log(
    "Generated " +
      tools.length +
      " visual tool guides with " +
      tools.reduce((n, t) => n + t.properties.length, 0) +
      " configuration entries.",
  );
}
await writeFile(catalogPath, JSON.stringify(catalog, null, 2) + "\n");

// Translation overlays for the tool guides.
//
// English lives in guide-content/*.json. A translation is an overlay that mirrors
// only the translatable prose of those files, in guide-content/<lang>/ (same
// file names). Numbers, ids, keys, units, file paths and option values are never
// copied. Items are matched by identity, not by position, wherever English has an
// id: tools by `kind`, properties/actions/filter shapes by `key`, clips by the
// file name of their video. Lists that have no id (recipes, steps, mistakes,
// route labels) are matched by index and must have the same length.
//
// A tool is translated per page: a tool that has no entry in any overlay file is
// not generated in that language, but a tool that has some entries must have all
// of them. Missing and unknown paths are reported together so drift is caught.
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const siteDir = dirname(fileURLToPath(import.meta.url));
/** Languages with a translation folder. `dir` is the lowercase site folder. */
export const languages = [
  { lang: "fr", dir: "fr" },
  { lang: "zh-Hans", dir: "zh-hans" },
  { lang: "pl", dir: "pl" },
  { lang: "ru", dir: "ru" },
  { lang: "tr", dir: "tr" },
];
export const overlayFolder = (dir) => dir; // guide-content/<dir>/

/** French typography: no-break space before : ; ! ? » and after « (written as a code, so editors cannot lose it). */
const NBSP = String.fromCharCode(0xa0);
export const french = (s) =>
  s.replace(/(\S) ([:;!?»])/g, "$1" + NBSP + "$2").replace(/« /g, "«" + NBSP);
export const typography = (lang, s) => (lang === "fr" ? french(s) : s);

export const clipId = (clip) =>
  "clip-" + clip.video.replace(/^.*\//, "").replace(/\.mp4$/, "");
const clipKey = (clip) => clip.video.replace(/^.*\//, "").replace(/\.mp4$/, "");

const PROPERTY_FIELDS = ["label", "meaning", "increase", "decrease", "example", "caution"];
const ACTION_FIELDS = ["label", "meaning", "caution"];
const isText = (v) => typeof v === "string" && v.trim() !== "";

/** Translatable prose of one tool (processing.json / routing.json entry). */
function* toolFields(tool) {
  for (const f of ["title", "purpose", "concept", "signalBehavior"])
    yield [[f], tool[f], (v) => (tool[f] = v)];
  for (const p of tool.properties)
    for (const f of PROPERTY_FIELDS)
      if (isText(p[f])) yield [["properties", p.key, f], p[f], (v) => (p[f] = v)];
  for (const [i, r] of tool.recipes.entries()) {
    yield [["recipes", i, "title"], r.title, (v) => (r.title = v)];
    for (const [j, s] of r.steps.entries())
      yield [["recipes", i, "steps", j], s, (v) => (r.steps[j] = v)];
  }
  for (const [i, m] of tool.commonMistakes.entries())
    yield [["commonMistakes", i], m, (v) => (tool.commonMistakes[i] = v)];
  for (const v of tool.filterTypes ?? [])
    yield [["filterTypes", v.key, "meaning"], v.meaning, (x) => (v.meaning = x)];
  if (tool.actions !== undefined) {
    if (!Array.isArray(tool.actions) || tool.actions.some((a) => typeof a !== "object" || !a.key))
      throw Error(tool.kind + ": actions must be a list of objects with a key");
    for (const a of tool.actions)
      for (const f of ACTION_FIELDS)
        if (isText(a[f])) yield [["actions", a.key, f], a[f], (v) => (a[f] = v)];
  }
  if (isText(tool.propertyFamily?.recordingNote))
    yield [
      ["propertyFamily", "recordingNote"],
      tool.propertyFamily.recordingNote,
      (v) => (tool.propertyFamily.recordingNote = v),
    ];
}

function* tutorialFields(tut) {
  for (const [i, s] of tut.route.entries()) yield [["route", i], s, (v) => (tut.route[i] = v)];
  for (const [i, s] of tut.steps.entries()) yield [["steps", i], s, (v) => (tut.steps[i] = v)];
  for (const f of ["success", "check", "listen"]) yield [[f], tut[f], (v) => (tut[f] = v)];
}

function* clipFields(clips) {
  const seen = new Set();
  for (const clip of clips) {
    const id = clipKey(clip);
    if (seen.has(id)) throw Error("Two clips share the video name " + id);
    seen.add(id);
    for (const f of ["title", "description"])
      yield [[id, f], clip[f], (v) => (clip[f] = v)];
  }
}

function* pageTextFields(pt) {
  yield [["searchTitle"], pt.searchTitle, (v) => (pt.searchTitle = v)];
  for (const [k, label] of Object.entries(pt.demo ?? {}))
    yield [["demo", k], label, (v) => (pt.demo[k] = v)];
  for (const [i, s] of (pt.route ?? []).entries()) yield [["route", i], s, (v) => (pt.route[i] = v)];
  for (const [i, s] of (pt.bands ?? []).entries()) yield [["bands", i], s, (v) => (pt.bands[i] = v)];
  for (const [k, sel] of Object.entries(pt.selects ?? {})) {
    yield [["selects", k, "caption"], sel.caption, (v) => (sel.caption = v)];
    yield [["selects", k, "aria"], sel.aria, (v) => (sel.aria = v)];
    for (const [o, label] of Object.entries(sel.options))
      yield [["selects", k, "options", o], label, (v) => (sel.options[o] = v)];
  }
}

const join = (parts) => parts.join(".");
const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));

/** Everything English, read once. Objects are mutable copies owned by the caller. */
export function loadEnglish(site = siteDir) {
  const read = (name) => readJson(resolve(site, "guide-content", name));
  const processing = read("processing.json").tools;
  const routing = read("routing.json").tools;
  const recordings = read("recordings.json");
  const shared = read("shared-controls.json").recordings;
  return {
    sources: { processing, routing },
    tools: [...processing, ...routing],
    tutorials: read("tutorials.json"),
    recordings,
    shared,
    pageText: read("page-text.json"),
  };
}

/** Flatten an overlay (objects and arrays) to { "a.b.0": "text" }. */
export function flatten(value, prefix = [], out = {}) {
  if (typeof value === "string") out[join(prefix)] = value;
  else if (Array.isArray(value)) value.forEach((v, i) => flatten(v, [...prefix, i], out));
  else if (value && typeof value === "object")
    for (const [k, v] of Object.entries(value)) {
      if (k.includes(".")) throw Error('Overlay key "' + k + '" must not contain a dot');
      flatten(v, [...prefix, k], out);
    }
  else out[join(prefix)] = value; // numbers etc. are reported as unknown by the caller
  return out;
}

/** Overlay files of one language, or null when it has no folder. */
export function loadOverlay(dir, site = siteDir) {
  const folder = resolve(site, "guide-content", dir);
  if (!existsSync(folder)) return null;
  const files = {};
  for (const name of [
    "processing",
    "routing",
    "tutorials",
    "recordings",
    "shared-controls",
    "page-text",
    "catalog",
  ]) {
    const file = resolve(folder, name + ".json");
    files[name] = existsSync(file) ? readJson(file) : {};
  }
  return files;
}

/** Kinds that have any entry in any overlay file. */
export function overlayKinds(overlay) {
  const kinds = new Set();
  for (const name of ["processing", "routing"])
    for (const kind of Object.keys(overlay[name].tools ?? {})) kinds.add(kind);
  for (const name of ["tutorials", "recordings", "page-text", "catalog"])
    for (const kind of Object.keys(overlay[name])) kinds.add(kind);
  return kinds;
}

/** Compare required (English) paths with an overlay's; returns problems and the values. */
function compare(label, required, given) {
  const problems = [];
  for (const path of required.keys())
    if (!(path in given)) problems.push(`${label}: missing "${path}"`);
    else if (typeof given[path] !== "string" || given[path].trim() === "")
      problems.push(`${label}: "${path}" must be a non-empty string`);
  for (const path of Object.keys(given))
    if (!required.has(path)) problems.push(`${label}: unknown "${path}" (not in the English source)`);
  return problems;
}

/** Set values from a flat overlay into a mirrored English object. */
function applyFields(fields, flat, lang, prefix = []) {
  for (const [parts, , set] of fields) set(typography(lang, flat[join([...prefix, ...parts])]));
}

/**
 * Translate one kind. Returns { problems } or { tool, tutorial, clips, pageText }.
 * `english` is the result of loadEnglish; English objects are never modified.
 */
export function localizeKind(kind, english, overlay, lang, mergedClips) {
  const problems = [];
  const src = english.tools.find((t) => t.kind === kind);
  if (!src) return { problems: [`${lang}: unknown tool kind "${kind}" in the overlay`] };
  const file = english.sources.processing.includes(src) ? "processing" : "routing";
  const tool = structuredClone(src);
  const tutorial = structuredClone(english.tutorials[kind]);
  const clips = structuredClone(mergedClips);
  const pageText = structuredClone(english.pageText[kind]);

  const own = new Set((english.recordings[kind] ?? []).map(clipKey));
  const ownClips = clips.filter((c) => own.has(clipKey(c)));
  const sharedClips = clips.filter((c) => !own.has(clipKey(c)));

  const units = [
    [`${lang}/${file}.json tools.${kind}`, [...toolFields(tool)], overlay[file].tools?.[kind]],
    [`${lang}/tutorials.json ${kind}`, [...tutorialFields(tutorial)], overlay.tutorials[kind]],
    [`${lang}/recordings.json ${kind}`, [...clipFields(ownClips)], overlay.recordings[kind]],
    [`${lang}/shared-controls.json recordings`, [...clipFields(sharedClips)], overlay["shared-controls"].recordings, true],
    [`${lang}/page-text.json ${kind}`, [...pageTextFields(pageText)], overlay["page-text"][kind]],
  ];
  const applied = [];
  for (const [label, fields, given, optional] of units) {
    if (!fields.length && (given === undefined || optional)) continue;
    if (given === undefined) {
      for (const [parts] of fields) problems.push(`${label}: missing "${join(parts)}"`);
      continue;
    }
    const flat = flatten(given);
    const required = new Map(fields.map(([parts, text]) => [join(parts), text]));
    const found = compare(label, required, flat);
    problems.push(...found);
    if (!found.length) applied.push([fields, flat]);
  }
  if (problems.length) return { problems };
  for (const [fields, flat] of applied) applyFields(fields, flat, lang);
  return { problems, tool, tutorial, clips, pageText };
}

/** Catalog card text of a translated tool. English text that equals the guide's own title/purpose follows its translation. */
export function localizeCatalog(item, englishTool, localizedTool, given, lang) {
  const problems = [];
  const derived = { name: [item.name === englishTool.title, localizedTool.title], description: [item.description === englishTool.purpose, localizedTool.purpose] };
  const out = {};
  for (const field of ["name", "description"]) {
    const [follows, fallback] = derived[field];
    const text = given?.[field];
    if (text !== undefined && !isText(text)) problems.push(`${lang}/catalog.json ${item.kind}: "${field}" must be a non-empty string`);
    else if (text !== undefined) out[field] = typography(lang, text);
    else if (follows) out[field] = fallback;
    else problems.push(`${lang}/catalog.json ${item.kind}: missing "${field}"`);
  }
  for (const key of Object.keys(given ?? {}))
    if (!["name", "description"].includes(key)) problems.push(`${lang}/catalog.json ${item.kind}: unknown "${key}"`);
  return { problems, ...out };
}

/** All English strings that a translator must provide, grouped by source file (for planning and counts). */
export function countTranslatable(english, catalogItems = []) {
  const counts = { processing: 0, routing: 0, tutorials: 0, recordings: 0, "shared-controls": 0, "page-text": 0, catalog: 0 };
  for (const name of ["processing", "routing"])
    for (const tool of structuredClone(english.sources[name])) for (const _ of toolFields(tool)) counts[name]++;
  for (const tut of Object.values(structuredClone(english.tutorials))) for (const _ of tutorialFields(tut)) counts.tutorials++;
  for (const clips of Object.values(structuredClone(english.recordings))) for (const _ of clipFields(clips)) counts.recordings++;
  for (const _ of clipFields(structuredClone(english.shared))) counts["shared-controls"]++;
  for (const pt of Object.values(structuredClone(english.pageText))) for (const _ of pageTextFields(pt)) counts["page-text"]++;
  for (const item of catalogItems) {
    const tool = english.tools.find((t) => t.kind === item.kind);
    if (item.name !== tool.title) counts.catalog++;
    if (item.description !== tool.purpose) counts.catalog++;
  }
  return counts;
}

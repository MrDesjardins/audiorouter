import assert from "node:assert/strict";
import { readFile, access } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
const site = dirname(fileURLToPath(import.meta.url));
const manifest = JSON.parse(
  await readFile(resolve(site, "assets/guide-manifest.json"), "utf8"),
);
const data = [];
for (const name of ["processing", "routing"])
  data.push(
    ...JSON.parse(
      await readFile(resolve(site, "guide-content", name + ".json"), "utf8"),
    ).tools,
  );
assert.equal(manifest.guides.length, data.length);
const tutorials = JSON.parse(
  await readFile(resolve(site, "guide-content/tutorials.json"), "utf8"),
);
assert.deepEqual(Object.keys(tutorials).sort(), data.map((t) => t.kind).sort());
assert.equal(
  new Set(Object.values(tutorials).map((t) => t.listen)).size,
  data.length,
  "Each tool needs its own example explanation",
);
let links = 0,
  properties = 0;
for (const guide of manifest.guides) {
  const source = data.find((t) => t.kind === guide.kind);
  assert(source);
  const tutorial = tutorials[guide.kind];
  assert(tutorial.steps.length >= 3);
  for (const key of ["success", "check", "listen"])
    assert(tutorial[key].length > 50, guide.kind + " incomplete " + key);
  const file = resolve(site, guide.path),
    html = await readFile(file, "utf8");
  assert.equal(guide.propertyCount, source.properties.length);
  assert(
    html.includes("data-guide-demo"),
    guide.kind + " missing illustration",
  );
  assert(
    html.includes("Use it in AudioRouter") &&
      html.includes(
        tutorial.success
          .replace(/&/g, "&amp;")
          .replace(/</g, "&lt;")
          .replace(/>/g, "&gt;")
          .replace(/"/g, "&quot;")
          .replace(/'/g, "&#39;"),
      ),
    guide.kind + " missing tutorial",
  );
  if (guide.audioRelevant)
    assert(
      html.includes("guide-signal.js") && html.includes("guide-playback.js"),
    );
  assert(
    !html.includes("[object Object]"),
    guide.kind + " contains an unrendered object",
  );
  const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
  for (const property of source.properties) {
    const id =
      "property-" +
      property.key
        .replace(/[A-Z]/g, (c) => "-" + c.toLowerCase())
        .replace(/[^a-z0-9-]/g, "");
    assert(ids.has(id), guide.kind + " missing " + property.key);
    properties++;
  }
  for (const match of html.matchAll(/\b(?:href|src)="([^"]+)"/g)) {
    const url = match[1];
    if (/^(https?:|data:|mailto:)/.test(url)) continue;
    const [resource, fragment] = url.split("#");
    const path = resource.split("?")[0];
    const target = path
      ? resolve(dirname(file), decodeURIComponent(path))
      : file;
    await access(target);
    links++;
    if (fragment) {
      const text = target === file ? html : await readFile(target, "utf8");
      assert(
        text.includes('id="' + fragment + '"'),
        guide.kind + " missing anchor " + url,
      );
    }
  }
  const json = html.match(
    /<script type="application\/json" id="guide-data">([\s\S]*?)<\/script>/,
  )?.[1];
  assert(json);
  assert.equal(JSON.parse(json).kind, guide.kind);
}
const catalog = JSON.parse(
  await readFile(resolve(site, "assets/tool-catalog.json"), "utf8"),
);
for (const tool of catalog.tools)
  assert(
    manifest.guides.some((g) => g.path === tool.guide),
    "Catalog missing guide for " + tool.name,
  );
console.log(
  "PASS: " +
    manifest.guides.length +
    " tool pages, " +
    properties +
    " property anchors, " +
    links +
    " local links/assets, " +
    catalog.tools.length +
    " catalog guide links.",
);

const native = await readFile(
  resolve(site, "../src-tauri/src/tool_guides.rs"),
  "utf8",
);
const ui = await readFile(resolve(site, "../ui/src/ToolGuideLink.tsx"), "utf8");
for (const guide of manifest.guides) {
  const slug = guide.path.slice(6, -5);
  assert(
    native.includes('"' + guide.kind + '" => "' + slug + '"'),
    "Native guide link missing " + guide.kind,
  );
  assert(
    ui.includes(guide.kind + ': "' + slug + '"'),
    "UI guide link missing " + guide.kind,
  );
}
console.log(
  "PASS: all " + manifest.guides.length + " guides match UI and native destination allowlists.",
);

// ---- Translated guides (site/<dir>/tools for every language in guide-i18n.mjs) ----
import { readdir } from "node:fs/promises";
import { languages, loadEnglish, loadOverlay, localizeKind } from "./guide-i18n.mjs";
import { loadGuideRecordings } from "./guide-recordings.mjs";
import { strings } from "./guide-strings.mjs";
const english = loadEnglish(site);
const merged = loadGuideRecordings(site);
const slugOf = (kind) => kind.replace(/[A-Z]/g, (c) => "-" + c.toLowerCase());
const escapeHtml = (value) =>
  value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
const exists = (path) => access(path).then(() => true, () => false);
let translatedPages = 0,
  pendingLinks = 0;
for (const { lang, dir } of languages) {
  const folder = resolve(site, dir, "tools");
  const names = (await readdir(folder).catch(() => [])).filter((n) => n.endsWith(".html"));
  const pageNames = names.filter((n) => n !== "index.html").sort();
  const S = strings[lang];
  const overlay = loadOverlay(dir, site);
  const generated = [];
  for (const name of pageNames) {
    const guide = manifest.guides.find((g) => g.path === "tools/" + name);
    assert(guide, dir + "/tools/" + name + " has no English guide");
    const file = resolve(folder, name),
      html = await readFile(file, "utf8");
    const label = dir + "/tools/" + name;
    assert(overlay, label + " exists but guide-content/" + dir + "/ does not");
    assert(html.includes('<html lang="' + lang + '"'), label + " has the wrong lang");
    const result = localizeKind(guide.kind, english, overlay, lang, merged[guide.kind] ?? []);
    assert.deepEqual(result.problems, [], label + " is incomplete: " + result.problems.join("; "));
    assert(html.includes(escapeHtml(result.tutorial.success)), label + " missing its translated tutorial");
    assert(html.includes(S.useIt), label + " missing the translated page frame");
    assert(html.includes(S.videoLanguage), label + " is missing the note that recordings show the English app");
    assert(
      html.includes("guide-i18n.js") && html.includes('src="../../assets/'),
      label + " must load the shared scripts from ../../assets/",
    );
    assert(!html.includes("[object Object]"), label + " contains an unrendered object");
    const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
    for (const property of english.tools.find((t) => t.kind === guide.kind).properties)
      assert(ids.has("property-" + slugOf(property.key).replace(/[^a-z0-9-]/g, "")), label + " missing " + property.key);
    for (const match of html.matchAll(/\b(?:href|src)="([^"]+)"/g)) {
      const url = match[1];
      if (/^(https?:|data:|mailto:)/.test(url)) continue;
      const [resource, fragment] = url.split("#");
      const target = resource ? resolve(dirname(file), decodeURIComponent(resource.split("?")[0])) : file;
      if (!(await exists(target))) {
        // A top-level page of this language that is not translated yet: the
        // English page must exist (check-i18n --strict reports these).
        const rel = target.slice(site.length + 1).replaceAll("\\", "/");
        const topLevel = rel.startsWith(dir + "/") ? rel.slice(dir.length + 1) : null;
        assert(
          topLevel && !topLevel.includes("/") && (await exists(resolve(site, topLevel))),
          label + " has a broken link " + url,
        );
        pendingLinks++;
        continue;
      }
      links++;
      if (fragment) {
        const text = target === file ? html : await readFile(target, "utf8");
        assert(text.includes('id="' + fragment + '"'), label + " missing anchor " + url);
      }
    }
    const data = JSON.parse(
      html.match(/<script type="application\/json" id="guide-data">([\s\S]*?)<\/script>/)[1],
    );
    assert.equal(data.kind, guide.kind);
    assert.equal(data.title, result.tool.title, label + " guide-data is not translated");
    generated.push(guide.kind);
    translatedPages++;
  }
  if (!names.length) continue;
  const index = await readFile(resolve(folder, "index.html"), "utf8");
  const listed = [...index.matchAll(/class="guide-index-card" href="([^"]+)\.html"/g)].map((m) => m[1]).sort();
  assert.deepEqual(listed, generated.map(slugOf).sort(), dir + "/tools/index.html must list exactly the generated guides");
  for (const tool of catalog.tools) {
    const has = generated.includes(tool.kind);
    assert.equal(
      (tool.guideLangs ?? []).includes(lang),
      has,
      "Catalog guideLangs for " + tool.kind + " must match " + dir + "/tools",
    );
    assert(tool[lang]?.category, "Catalog has no " + lang + " category for " + tool.name);
    if (has) assert(tool[lang].name && tool[lang].description, "Catalog has no " + lang + " text for " + tool.name);
  }
}
console.log(
  "PASS: " + translatedPages + " translated guide pages (" +
    pendingLinks + " links to top-level pages that are not translated yet).",
);

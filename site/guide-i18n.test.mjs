import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { loadGuideRecordings } from "./guide-recordings.mjs";
import {
  countTranslatable,
  flatten,
  french,
  languages,
  loadEnglish,
  loadOverlay,
  localizeCatalog,
  localizeKind,
  overlayKinds,
} from "./guide-i18n.mjs";
import { strings } from "./guide-strings.mjs";

const site = dirname(fileURLToPath(import.meta.url));
const english = loadEnglish(site);
const merged = loadGuideRecordings(site);
const gate = (lang, overlay) => localizeKind("gate", english, overlay, lang, merged.gate);

test("flatten names arrays by index and objects by key", () => {
  assert.deepEqual(flatten({ a: { b: ["x", "y"] }, c: "z" }), { "a.b.0": "x", "a.b.1": "y", c: "z" });
  assert.throws(() => flatten({ "a.b": "x" }), /must not contain a dot/);
});

test("French typography puts a no-break space before : ; ! ? and around quotes", () => {
  assert.equal(french("Attention : « oui » ; non !"), "Attention : « oui » ; non !");
});

test("all tool overlays in every language are complete and merge into the English structure", () => {
  const expectedKinds = english.tools.map((t) => t.kind).sort();
  for (const { lang, dir } of languages) {
    const overlay = loadOverlay(dir, site);
    assert.deepEqual([...overlayKinds(overlay)].sort(), expectedKinds);
    for (const source of english.tools) {
      const clips = merged[source.kind] ?? [];
      const result = localizeKind(source.kind, english, overlay, lang, clips);
      assert.deepEqual(result.problems, [], `${lang} ${source.kind}`);
      // Translated: prose. Untouched: numbers, keys, units, option lists.
      assert.deepEqual(
        result.tool.properties.map((p) => [p.key, p.unit, p.minimum, p.maximum, p.default]),
        source.properties.map((p) => [p.key, p.unit, p.minimum, p.maximum, p.default]),
      );
      assert.equal(result.clips.length, clips.length);
      assert.deepEqual(
        result.clips.map((c) => [c.video, c.poster, c.property, c.silent]),
        clips.map((c) => [c.video, c.poster, c.property, c.silent]),
      );
    }
    const gateResult = gate(lang, overlay);
    const gateSource = english.tools.find((t) => t.kind === "gate");
    assert.notEqual(gateResult.tool.title, gateSource.title);
    assert.notEqual(gateResult.tool.properties[0].meaning, gateSource.properties[0].meaning);
    assert.notEqual(gateResult.clips.at(-1).description, merged.gate.at(-1).description);
    assert.equal(english.tools.find((t) => t.kind === "gate").title, "Gate / Expander", "English must not be modified");
  }
});

test("French overlay text is merged with its typography fixed", () => {
  const overlay = structuredClone(loadOverlay("fr", site));
  overlay.processing.tools.gate.properties.thresholdDb.example = "Astuce : placez-le entre les deux !";
  assert.equal(
    gate("fr", overlay).tool.properties[0].example,
    "Astuce : placez-le entre les deux !",
  );
});

test("a missing translation fails and lists the exact keys", () => {
  const overlay = structuredClone(loadOverlay("fr", site));
  delete overlay.processing.tools.gate.properties.rangeDb.caution;
  delete overlay.tutorials.gate.success;
  overlay.recordings.gate["gate--ratio"].title = "  ";
  delete overlay["page-text"].gate.demo.rangeDb;
  const { problems } = gate("fr", overlay);
  assert.deepEqual(problems.sort(), [
    'fr/page-text.json gate: missing "demo.rangeDb"',
    'fr/processing.json tools.gate: missing "properties.rangeDb.caution"',
    'fr/recordings.json gate: "gate--ratio.title" must be a non-empty string',
    'fr/tutorials.json gate: missing "success"',
  ]);
});

test("a kind with entries in only some files fails for the files it lacks", () => {
  const overlay = structuredClone(loadOverlay("zh-hans", site));
  overlay.tutorials = {};
  overlay["shared-controls"] = {};
  const { problems } = gate("zh-Hans", overlay);
  assert(problems.some((p) => p.includes('tutorials.json gate: missing "route.0"')), problems.join("\n"));
  assert(problems.some((p) => p.includes('shared-controls.json recordings: missing "shared-flags.title"')));
});

test("unknown keys, wrong list lengths and unknown tools are reported", () => {
  const overlay = structuredClone(loadOverlay("fr", site));
  overlay.processing.tools.gate.properties.nonsense = { label: "x" };
  overlay.processing.tools.gate.recipes.pop();
  overlay.processing.tools.gate.commonMistakes.push("one too many");
  const { problems } = gate("fr", overlay);
  assert(problems.some((p) => p.includes('unknown "properties.nonsense.label"')));
  assert(problems.some((p) => p.includes('missing "recipes.1.title"')));
  assert(problems.some((p) => p.includes('unknown "commonMistakes.3"')));
  assert.match(localizeKind("nope", english, overlay, "fr", []).problems[0], /unknown tool kind "nope"/);
});

test("catalog text follows the guide unless the English catalog differs from it", () => {
  const tool = english.tools.find((t) => t.kind === "gate");
  const translated = gate("fr", loadOverlay("fr", site)).tool;
  const item = { kind: "gate", name: tool.title, description: "Different catalog text." };
  assert.deepEqual(localizeCatalog(item, tool, translated, undefined, "fr").problems, [
    'fr/catalog.json gate: missing "description"',
  ]);
  const ok = localizeCatalog(item, tool, translated, { description: "Texte : un !" }, "fr");
  assert.equal(ok.name, translated.title);
  assert.equal(ok.description, "Texte : un !");
  assert.deepEqual(localizeCatalog({ ...item, description: tool.purpose }, tool, translated, undefined, "fr").problems, []);
});

test("the page frame tables have the same keys in every language", () => {
  const keys = (table) => Object.keys(table).sort();
  for (const lang of ["fr", "zh-Hans", "pl", "ru", "tr"]) {
    assert.deepEqual(keys(strings[lang]), keys(strings.en), lang);
    assert.deepEqual(keys(strings[lang].shapes), keys(strings.en.shapes), lang + " shapes");
  }
  for (const [key, value] of Object.entries(strings.fr))
    if (typeof value === "string")
      assert(!/\S [:;!?»]/.test(value), "French " + key + " needs a no-break space before the punctuation");
});

test("Polish count strings use the Polish plural categories", () => {
  assert.equal(strings.pl.count(1), "1 wizualny przewodnik");
  assert.equal(strings.pl.count(2), "2 wizualne przewodniki");
  assert.equal(strings.pl.count(5), "5 wizualnych przewodników");
  assert.equal(strings.pl.count(22), "22 wizualne przewodniki");
  assert.equal(strings.pl.count(12), "12 wizualnych przewodników");
  assert.equal(strings.pl.controlsCount(1), "1 element sterujący");
  assert.equal(strings.pl.controlsCount(3), "3 elementy sterujące");
  assert.equal(strings.pl.controlsCount(12), "12 elementów sterujących");
  assert.equal(strings.pl.tagControls(22), "22 elementy sterujące");
  assert.equal(strings.pl.tagControls(25), "25 elementów sterujących");
  assert.equal(strings.pl.exampleN(3), "Przykład 3");
});

test("Russian count strings use the Russian plural categories", () => {
  assert.equal(strings.ru.count(1), "1 наглядный гид");
  assert.equal(strings.ru.count(2), "2 наглядных гида");
  assert.equal(strings.ru.count(5), "5 наглядных гидов");
  assert.equal(strings.ru.count(11), "11 наглядных гидов");
  assert.equal(strings.ru.count(21), "21 наглядный гид");
  assert.equal(strings.ru.count(22), "22 наглядных гида");
  assert.equal(strings.ru.controlsCount(1), "1 настройка");
  assert.equal(strings.ru.controlsCount(3), "3 настройки");
  assert.equal(strings.ru.controlsCount(12), "12 настроек");
  assert.equal(strings.ru.controlsCount(21), "21 настройка");
  assert.equal(strings.ru.tagControls(24), "24 параметра настройки");
  assert.equal(strings.ru.tagControls(25), "25 параметров настройки");
  assert.equal(strings.ru.exampleN(3), "Пример 3");
});

// Turkish does not change the noun after a number.
test("Turkish count strings keep the noun singular", () => {
  assert.equal(strings.tr.count(1), "1 görsel rehber");
  assert.equal(strings.tr.count(3), "3 görsel rehber");
  assert.equal(strings.tr.controlsCount(1), "1 kontrol");
  assert.equal(strings.tr.exampleN(3), "Örnek 3");
});

test("every tool has English text for each translatable field and the total is counted", () => {
  const counts = countTranslatable(english);
  for (const file of ["processing", "routing", "tutorials", "recordings", "page-text"])
    assert(counts[file] > 0, file);
  assert(Object.values(counts).reduce((a, b) => a + b, 0) > 2000);
});

// guide-i18n.js: every literal passed to t()/tr() has an entry in every language.
test("script strings wrapped in t() are translated in every language", () => {
  const source = readFileSync(resolve(site, "assets/guide-i18n.js"), "utf8");
  const window = {};
  vm.runInNewContext(source, { window, document: { documentElement: { lang: "en" } } });
  const { tables } = window.AudioRouterGuideI18n;
  const used = new Set();
  for (const file of ["guides.js", "guide-animation.js", "guide-playback.js", "guide-signal.js"]) {
    const text = readFileSync(resolve(site, "assets", file), "utf8");
    for (const m of text.matchAll(/\b(?:tr|t)\(\s*("(?:[^"\\]|\\.)*")/g)) used.add(JSON.parse(m[1]));
  }
  assert(used.size > 60, "found " + used.size + " strings");
  for (const lang of ["fr", "zh-Hans", "pl", "ru", "tr"]) {
    const missing = [...used].filter((s) => !Object.hasOwn(tables[lang], s));
    assert.deepEqual(missing, [], lang + " lacks translations for wrapped strings");
    const stale = Object.keys(tables[lang]).filter((s) => !used.has(s));
    assert.deepEqual(stale, [], lang + " has entries nothing uses");
  }
  for (const lang of ["zh-Hans", "pl", "ru", "tr"])
    assert.deepEqual(Object.keys(tables.fr).sort(), Object.keys(tables[lang]).sort());
  // The placeholders must survive translation.
  for (const lang of ["fr", "zh-Hans", "pl", "ru", "tr"])
    for (const [key, value] of Object.entries(tables[lang]))
      assert.deepEqual(
        (value.match(/\{\w+\}/g) ?? []).sort(),
        (key.match(/\{\w+\}/g) ?? []).sort(),
        lang + ": " + key,
      );
});

test("t() fills placeholders, falls back to English and applies French spacing", () => {
  const source = readFileSync(resolve(site, "assets/guide-i18n.js"), "utf8");
  const load = (lang) => {
    const window = {};
    vm.runInNewContext(source, { window, document: { documentElement: { lang } } });
    return window.AudioRouterGuideI18n;
  };
  assert.equal(load("en").t("Ceiling {db} dB", { db: -3 }), "Ceiling -3 dB");
  assert.equal(load("fr").t("Ceiling {db} dB", { db: -3 }), "Plafond -3 dB");
  assert.equal(load("fr").t("Example: {db} dB changes amplitude; timing stays the same.", { db: 3 }).includes("Exemple :"), true);
  assert.equal(load("zh-Hans").t("Paused"), "已暂停");
  assert.equal(load("zh-CN").lang, "zh-Hans");
  assert.equal(load("pl").t("Paused"), "Wstrzymano");
  assert.equal(load("pl-PL").lang, "pl");
  assert.equal(load("pl").t("Copy link to {title}", { title: "Wzmocnienie" }), "Kopiuj link do „Wzmocnienie”");
  assert.equal(load("ru").t("Paused"), "Пауза");
  assert.equal(load("ru-RU").lang, "ru");
  assert.equal(load("ru").t("Copy link to {title}", { title: "Гейт" }), "Скопировать ссылку на раздел «Гейт»");
  assert.equal(load("tr").t("Paused"), "Duraklatıldı");
  assert.equal(load("tr-TR").lang, "tr");
  assert.equal(load("tr").t("Copy link to {title}", { title: "Kazanç" }), "Bağlantıyı kopyala: Kazanç");
  assert.equal(load("fr").t("A string nobody translated"), "A string nobody translated");
});

test("site searches fold every Turkish I form to the same letter", async () => {
  const { readFileSync } = await import("node:fs");
  const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");
  for (const [name, pattern] of [
    ["./assets/site.js", /const fold=(.+?);\r?\n/],
    ["./assets/guides.js", /const fold = (.+?);\r?\n/],
    ["./generate-guides.mjs", /const searchFold = (.+?);\r?\n/],
  ]) {
    const source = read(name).match(pattern);
    assert(source, name + " defines a search fold");
    const fold = new Function("return " + source[1])();
    for (const typed of ["İ", "I", "ı", "i"]) assert.equal(fold(typed), "i", name + " " + typed);
    assert.equal(fold("GİRİŞ Aygıtı"), fold("giriş aygiti"), name);
  }
});

test("no guide says a pairing key leaves network audio unencrypted", () => {
  // Protocol v3 encrypts paired audio; the guides once said the opposite.
  const stale = {
    "": /Pairing does not encrypt/,
    "fr/": /ne chiffre pas/,
    "zh-hans/": /配对不会加密/,
    "pl/": /nie szyfruje/,
    "ru/": /не шифрует/,
    "tr/": /sesi şifrelemez/,
  };
  for (const [folder, claim] of Object.entries(stale))
    assert.doesNotMatch(readFileSync(new URL("./guide-content/" + folder + "routing.json", import.meta.url), "utf8"), claim, folder || "en");
});

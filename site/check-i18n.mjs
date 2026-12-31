// Checks the French (fr/), Simplified Chinese (zh-hans/), Polish (pl/), Russian
// (ru/) and Turkish (tr/) pages against their English originals. Run from any directory:
//   node site/check-i18n.mjs            fail on any mismatch in translated pages
//   node site/check-i18n.mjs --strict   also fail on English pages with no translation
// For every English page (top level and tools/) that has a translated counterpart:
// same element ids in the same order, the right <html lang>, every local href/src
// resolves (with exact case: GitHub Pages is case-sensitive), lowercase language
// folders, the same data-notice markers (for example the unsigned-preview notice),
// no leftover English sentences, and no English thousands comma where the comma
// is the decimal mark (fr, pl, ru, tr), in the pages and the guide overlays.
import { readFile, readdir } from 'node:fs/promises';
import { dirname, posix, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const locales = [
  { dir: 'fr/', lang: 'fr' },
  { dir: 'zh-hans/', lang: 'zh-Hans' },
  { dir: 'pl/', lang: 'pl' },
  { dir: 'ru/', lang: 'ru' },
  { dir: 'tr/', lang: 'tr' },
];

// Product, format and protocol names stay English everywhere.
export const allowlist = [
  'AudioRouter', 'Discord', 'OBS', 'Stream Deck', 'VST3', 'VST2', 'VST', 'VB-Cable', 'Windows',
  'GitHub', 'MCP', 'API', 'WAV', 'FLAC',
];

// English-only function words and plain words. Words that are also French
// (a, on, as, an, or, plus, son, me, page, route, audio) are left out on purpose.
const commonWords = new Set(`the and of to in is are you your it its this that these those with for from by be been
  not can will may might should would could if when which what how all any each every only but has have had was
  were do does did no more most than then so there their they we our us my also into over after before about
  without within between because while where who whom whose here use used using make makes made get gets set
  click open install choose select start stop add new free one two three first next last other another some
  such own same both either neither just still even ever never always often again once very much many few
  need needs want wants let lets keep keeps give gives take takes see sees show shows works work running runs
  run turn turns send sends play plays lets whether until during since through under up down out off per via
  tool tools device devices app apps file files sound sounds mic microphone speakers headphones input output
  inputs outputs setting settings control controls level volume mute volume`.split(/\s+/).filter(Boolean));

// Per-language words that are also in `commonWords` but are ordinary words in
// that language. For that language only they neither count towards a run nor
// end one; fr and zh-Hans keep
// the full list. Polish: to, do, we, my, by, no, one. Turkish: can, it, in, is.
// Russian is written in Cyrillic, so no Latin word needed excluding.
const languageExclusions = {
  pl: new Set(['to', 'do', 'we', 'my', 'by', 'no', 'one']),
  ru: new Set(),
  tr: new Set(['can', 'it', 'in', 'is']),
};

// A single pass over the string: an entity is decoded once, so "&amp;lt;" ends
// as "&lt;" and never as "<". Unknown entities become a space, as before.
const entities = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ' };
const unescapeHtml = (s) =>
  s.replace(/&(#[0-9]+|#x[0-9a-f]+|[a-z][a-z0-9]*);/gi, (match, entity) => {
    if (entity[0] === '#') {
      const code = entity[1] === 'x' || entity[1] === 'X'
        ? Number.parseInt(entity.slice(2), 16)
        : Number.parseInt(entity.slice(1), 10);
      return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : ' ';
    }
    return entities[entity.toLowerCase()] ?? ' ';
  });

// These helpers read only the markup they need. They walk the string and skip
// comments / raw-text elements by position; they never rewrite markup, so a
// checker cannot be mistaken for an HTML sanitizer.
const tagBoundary = (lower, at) => at >= lower.length || /[\s/>]/.test(lower[at]);

/** Index of the '>' that closes a start tag, honouring quoted attribute values. */
function tagEnd(html, start) {
  let quote = '';
  for (let i = start + 1; i < html.length; i++) {
    const c = html[i];
    if (quote) {
      if (c === quote) quote = '';
    } else if (c === '"' || c === "'") quote = c;
    else if (c === '>') return i;
  }
  return -1;
}

/** Index just past the matching close tag of `name`, counting nested opens. */
function afterElement(lower, name, from) {
  let depth = 1;
  let i = from;
  while (i < lower.length) {
    const open = lower.indexOf('<' + name, i);
    const close = lower.indexOf('</' + name, i);
    if (close < 0) return lower.length;
    if (open >= 0 && open < close && tagBoundary(lower, open + name.length + 1)) {
      depth++;
      i = open + name.length + 1;
      continue;
    }
    if (!tagBoundary(lower, close + name.length + 2)) {
      i = close + name.length + 2;
      continue;
    }
    const gt = lower.indexOf('>', close);
    i = gt < 0 ? lower.length : gt + 1;
    if (--depth === 0) return i;
  }
  return lower.length;
}

/** Every start tag outside comments and outside `rawNames` elements. */
function forEachStartTag(html, rawNames, visit) {
  const raw = new Set(rawNames);
  const lower = html.toLowerCase();
  let i = 0;
  while (i < html.length) {
    const lt = html.indexOf('<', i);
    if (lt < 0) return;
    if (html.startsWith('<!--', lt)) {
      const end = html.indexOf('-->', lt + 4);
      i = end < 0 ? html.length : end + 3;
      continue;
    }
    if (html.startsWith('<!', lt) || html.startsWith('<?', lt) || html[lt + 1] === '/') {
      const end = html.indexOf('>', lt);
      i = end < 0 ? html.length : end + 1;
      continue;
    }
    const end = tagEnd(html, lt);
    if (end < 0) return;
    const source = html.slice(lt + 1, end);
    const name = (/^[a-zA-Z][a-zA-Z0-9:-]*/.exec(source) ?? [''])[0].toLowerCase();
    i = end + 1;
    if (!name) continue;
    visit({ name, source });
    if (raw.has(name)) i = afterElement(lower, name, i);
  }
}

/** Attribute value from a start tag's source, or null when absent. */
function attribute(source, name) {
  const pattern = new RegExp(`\\s${name}\\s*=\\s*(?:"([^"]*)"|'([^']*)'|([^\\s"'>]+))`, 'i');
  const match = pattern.exec(source);
  return match ? match[1] ?? match[2] ?? match[3] ?? '' : null;
}

/** Element ids in document order. */
export function elementIds(html) {
  const ids = [];
  forEachStartTag(html, ['script', 'style'], ({ source }) => {
    const id = attribute(source, 'id');
    if (id) ids.push(id);
  });
  return ids;
}

/** Value of <html lang="...">, or null. */
export function htmlLang(html) {
  return html.match(/<html\b[^>]*\slang\s*=\s*"([^"]*)"/i)?.[1] ?? null;
}

/** Sorted data-notice values: the notices a page must keep in every language. */
export function notices(html) {
  return [...html.matchAll(/\sdata-notice\s*=\s*"([^"]+)"/gi)].map((m) => m[1]).sort();
}

/** Local href/src values (no scheme, no pure fragment), without query and fragment. */
export function localRefs(html) {
  const out = [];
  forEachStartTag(html, [], ({ source }) => {
    for (const name of ['href', 'src']) {
      const value = attribute(source, name);
      if (value === null) continue;
      const raw = unescapeHtml(value).trim();
      if (!raw || raw.startsWith('#') || /^[a-z][a-z0-9+.-]*:/i.test(raw) || raw.startsWith('//')) continue;
      out.push(raw.split(/[?#]/)[0]);
    }
  });
  return out;
}

/** Site-relative path (posix, no leading slash) of a local reference found on `page`. */
export function resolveRef(page, ref) {
  const joined = ref.startsWith('/') ? ref : posix.join(posix.dirname(page), ref);
  const out = posix.normalize(joined).replace(/^\/+/, '');
  return out === '' || out.endsWith('/') ? out + 'index.html' : out;
}

/** True when a language-folder path has an uppercase letter anywhere. */
export const hasUppercase = (path) => /[A-Z]/.test(path);

/** Visible text and text-bearing attributes of a page, as fragments. */
export function textFragments(html) {
  const hidden = new Set(['script', 'style', 'pre', 'code', 'kbd', 'svg', 'noscript']);
  const lower = html.toLowerCase();
  const text = [];
  const attrs = [];
  const meta = [];
  let i = 0;
  while (i < html.length) {
    const lt = html.indexOf('<', i);
    if (lt < 0) {
      text.push(html.slice(i));
      break;
    }
    if (lt > i) text.push(html.slice(i, lt));
    if (html.startsWith('<!--', lt)) {
      const end = html.indexOf('-->', lt + 4);
      i = end < 0 ? html.length : end + 3;
      continue;
    }
    if (html.startsWith('<!', lt) || html.startsWith('<?', lt) || html[lt + 1] === '/') {
      const end = html.indexOf('>', lt);
      i = end < 0 ? html.length : end + 1;
      continue;
    }
    const end = tagEnd(html, lt);
    if (end < 0) {
      text.push(html.slice(lt));
      break;
    }
    const source = html.slice(lt + 1, end);
    const name = (/^[a-zA-Z][a-zA-Z0-9:-]*/.exec(source) ?? [''])[0].toLowerCase();
    i = end + 1;
    // Quoted English examples (`lang="en"`) are allowed on translated pages.
    const quoted = /^en(?:-[a-zA-Z]+)?$/.test(attribute(source, 'lang') ?? '');
    if (hidden.has(name) || quoted) {
      if (!/\/$/.test(source.trim())) i = afterElement(lower, name, i);
      continue;
    }
    for (const attr of ['alt', 'title', 'aria-label', 'placeholder']) {
      const value = attribute(source, attr);
      if (value !== null) attrs.push(value);
    }
    if (name === 'meta' && attribute(source, 'name') === 'description') {
      const value = attribute(source, 'content');
      if (value !== null) meta.push(value);
    }
  }
  return [...text, ...attrs, ...meta]
    .map((fragment) => unescapeHtml(fragment).replace(/\s+/g, ' ').trim())
    .filter(Boolean);
}

/** Runs of `minWords` or more consecutive common English words in one text fragment. */
export function englishRuns(fragment, minWords = 4, lang = 'en') {
  const excluded = languageExclusions[lang] ?? new Set();
  let text = fragment;
  for (const name of [...allowlist].sort((a, b) => b.length - a.length)) {
    text = text.split(name).join(' | ');
  }
  const runs = [];
  for (const piece of text.split(/[.,;:!?()«»"“”…·| —–/]|\s-\s/)) {
    let run = [];
    const flush = () => {
      if (run.length >= minWords) runs.push(run.join(' '));
      run = [];
    };
    for (const word of piece.toLowerCase().match(/[\p{L}][\p{L}'’-]*/gu) ?? []) {
      const normalized = word.replace(/[’]/g, "'");
      // An excluded word is skipped: untranslated English that contains "to"
      // or "is" must still add up to a run.
      if (excluded.has(normalized)) continue;
      if (commonWords.has(normalized)) run.push(word);
      else flush();
    }
    flush();
  }
  return runs;
}

/** Leftover-English findings for a whole translated page. */
export function leftoverEnglish(html, lang = 'en') {
  return textFragments(html).flatMap((f) => englishRuns(f, 4, lang).map((run) => ({ fragment: f, run })));
}

// Languages that read "1,500" as one and a half. They write four digits without
// a separator and group longer numbers with a space (tr: a dot).
export const decimalCommaLanguages = ['fr', 'pl', 'ru', 'tr'];

/** English-style grouped numbers ("1,500") in a text of a decimal-comma language. */
export function englishThousands(fragment, lang) {
  if (!decimalCommaLanguages.includes(lang)) return [];
  return fragment.match(/(?<![\d.,])[1-9]\d{0,2}(?:,\d{3})+(?!\d)/g) ?? [];
}

/** Every string value of parsed JSON. */
function stringValues(value) {
  if (typeof value === 'string') return [value];
  return value && typeof value === 'object' ? Object.values(value).flatMap(stringValues) : [];
}

async function htmlNames(dir) {
  return (await readdir(dir).catch(() => [])).filter((n) => n.endsWith('.html')).sort();
}

/** Exact-case existence: Windows would accept a wrong case, GitHub Pages would not. */
async function existsExact(site, rel, cache) {
  const parts = rel.split('/');
  let dir = site;
  for (let i = 0; i < parts.length; i++) {
    let names = cache.get(dir);
    if (!names) cache.set(dir, (names = await readdir(dir, { withFileTypes: true }).catch(() => [])));
    const hit = names.find((n) => n.name === parts[i]);
    if (!hit) return false;
    if (i < parts.length - 1 && !hit.isDirectory()) return false;
    dir = resolve(dir, parts[i]);
  }
  return true;
}

async function run(strict) {
  const site = dirname(fileURLToPath(import.meta.url));
  const failures = [];
  const info = [];
  const cache = new Map();

  const top = await readdir(site, { withFileTypes: true });
  for (const d of top.filter((e) => e.isDirectory())) {
    for (const l of locales) {
      if (d.name.toLowerCase() === l.dir.slice(0, -1) && d.name !== l.dir.slice(0, -1)) {
        failures.push(`folder ${d.name}/ must be spelled ${l.dir.slice(0, -1)}/ (lowercase)`);
      }
    }
  }

  const english = [
    ...(await htmlNames(site)),
    ...(await htmlNames(resolve(site, 'tools'))).map((n) => 'tools/' + n),
  ];
  const englishSet = new Set(english);
  const untranslated = new Map(locales.map((l) => [l.lang, []]));
  let checked = 0;

  for (const l of locales) {
    const own = [
      ...(await htmlNames(resolve(site, l.dir))),
      ...(await htmlNames(resolve(site, l.dir + 'tools'))).map((n) => 'tools/' + n),
    ];
    for (const name of own) {
      if (!englishSet.has(name)) failures.push(`${l.dir}${name}: no English page ${name} to match`);
    }
    for (const name of english) {
      const rel = l.dir + name;
      if (!own.includes(name)) {
        untranslated.get(l.lang).push(name);
        continue;
      }
      checked++;
      const [src, tr] = await Promise.all([readFile(resolve(site, name), 'utf8'), readFile(resolve(site, rel), 'utf8')]);
      const fail = (msg) => failures.push(`${rel}: ${msg}`);

      if (hasUppercase(rel)) fail('path must be lowercase');
      if (htmlLang(tr) !== l.lang) fail(`<html lang> is "${htmlLang(tr)}", expected "${l.lang}"`);

      const a = elementIds(src);
      const b = elementIds(tr);
      if (a.join('\n') !== b.join('\n')) {
        const i = a.findIndex((id, n) => id !== b[n]);
        fail(`element ids differ from ${name} (English has ${a.length}, this has ${b.length}); first difference at #${i}: "${a[i] ?? '(end)'}" vs "${b[i] ?? '(end)'}"`);
      }

      const wantNotices = notices(src).join(',');
      if (wantNotices !== notices(tr).join(',')) {
        fail(`data-notice markers [${notices(tr).join(', ')}] do not match English [${wantNotices}]`);
      }

      for (const ref of new Set(localRefs(tr))) {
        const target = resolveRef(rel, ref);
        if (locales.some((x) => target.toLowerCase().startsWith(x.dir)) && hasUppercase(target)) {
          fail(`link "${ref}" has uppercase in a language path`);
          continue;
        }
        if (await existsExact(site, target, cache)) continue;
        // A link into a language folder whose English page exists is a page still to translate.
        const into = locales.find((x) => target.startsWith(x.dir));
        if (into && englishSet.has(target.slice(into.dir.length))) {
          const msg = `${rel}: link "${ref}" points to a page not translated yet`;
          (strict ? failures : info).push(msg);
        } else fail(`link "${ref}" does not resolve to a file (case-sensitive)`);
      }

      for (const { fragment, run: words } of leftoverEnglish(tr, l.lang)) {
        fail(`leftover English "${words}" in "${fragment.slice(0, 80)}"`);
      }

      for (const fragment of textFragments(tr)) {
        for (const number of englishThousands(fragment, l.lang)) {
          fail(`"${number}" reads as a decimal in ${l.lang}; in "${fragment.slice(0, 80)}"`);
        }
      }
    }
  }

  // Guide overlays also feed text the pages keep in attributes and scripts
  // (clip captions), so read the source strings too.
  for (const l of locales) {
    const folder = resolve(site, 'guide-content', l.dir);
    for (const name of (await readdir(folder).catch(() => [])).filter((n) => n.endsWith('.json')).sort()) {
      for (const value of stringValues(JSON.parse(await readFile(resolve(folder, name), 'utf8')))) {
        for (const number of englishThousands(value, l.lang)) {
          failures.push(`guide-content/${l.dir}${name}: "${number}" reads as a decimal in ${l.lang}; in "${value.slice(0, 80)}"`);
        }
      }
    }
  }

  for (const [lang, names] of untranslated) {
    if (!names.length) continue;
    const msg = `${lang}: ${names.length} English page(s) not translated: ${names.join(', ')}`;
    (strict ? failures : info).push(msg);
  }

  for (const line of info) console.log('info: ' + line);
  if (failures.length) {
    console.error(failures.map((f) => 'FAIL: ' + f).join('\n'));
    console.error(`\n${failures.length} problem(s) in translated pages.`);
    process.exit(1);
  }
  console.log(`i18n check passed: ${checked} translated page(s) match their English originals.`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await run(process.argv.includes('--strict'));

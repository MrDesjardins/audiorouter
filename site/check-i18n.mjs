// Checks the French (fr/) and Simplified Chinese (zh-hans/) pages against their
// English originals. Run from any directory:
//   node site/check-i18n.mjs            fail on any mismatch in translated pages
//   node site/check-i18n.mjs --strict   also fail on English pages with no translation
// For every English page (top level and tools/) that has a translated counterpart:
// same element ids in the same order, the right <html lang>, every local href/src
// resolves (with exact case: GitHub Pages is case-sensitive), lowercase language
// folders, the same data-notice markers (for example the unsigned-preview notice),
// and no leftover English sentences.
import { readFile, readdir } from 'node:fs/promises';
import { dirname, posix, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const locales = [
  { dir: 'fr/', lang: 'fr' },
  { dir: 'zh-hans/', lang: 'zh-Hans' },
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

const unescapeHtml = (s) =>
  s.replace(/&nbsp;/g, ' ').replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>')
    .replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&#(\d+);/g, (_, n) => String.fromCodePoint(+n))
    .replace(/&[a-z]+;/gi, ' ');

/** Element ids in document order. */
export function elementIds(html) {
  const body = html.replace(/<(script|style)\b[\s\S]*?<\/\1>/gi, '').replace(/<!--[\s\S]*?-->/g, '');
  return [...body.matchAll(/<[a-z][^>]*?\sid\s*=\s*"([^"]+)"/gi)].map((m) => m[1]);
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
  const body = html.replace(/<!--[\s\S]*?-->/g, '');
  const out = [];
  for (const m of body.matchAll(/<[a-z][^>]*?\s(?:href|src)\s*=\s*"([^"]*)"/gi)) {
    const raw = unescapeHtml(m[1]).trim();
    if (!raw || raw.startsWith('#') || /^[a-z][a-z0-9+.-]*:/i.test(raw) || raw.startsWith('//')) continue;
    out.push(raw.split(/[?#]/)[0]);
  }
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
  let s = html
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<(script|style|pre|code|kbd|svg|noscript)\b[\s\S]*?<\/\1>/gi, ' ')
    .replace(/<([a-z0-9]+)\b[^>]*\slang\s*=\s*"en(?:-[A-Za-z]+)?"[^>]*>[\s\S]*?<\/\1>/gi, ' ');
  const attrs = [...s.matchAll(/\s(?:alt|title|aria-label|placeholder)\s*=\s*"([^"]*)"/gi)].map((m) => m[1]);
  const meta = [...s.matchAll(/<meta\b[^>]*name\s*=\s*"description"[^>]*content\s*=\s*"([^"]*)"/gi)].map((m) => m[1]);
  const text = s.replace(/<[^>]*>/g, '\n');
  return [...text.split('\n'), ...attrs, ...meta].map((t) => unescapeHtml(t).replace(/\s+/g, ' ').trim()).filter(Boolean);
}

/** Runs of `minWords` or more consecutive common English words in one text fragment. */
export function englishRuns(fragment, minWords = 4) {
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
      if (commonWords.has(word.replace(/[’]/g, "'"))) run.push(word);
      else flush();
    }
    flush();
  }
  return runs;
}

/** Leftover-English findings for a whole translated page. */
export function leftoverEnglish(html) {
  return textFragments(html).flatMap((f) => englishRuns(f).map((run) => ({ fragment: f, run })));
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

      for (const { fragment, run: words } of leftoverEnglish(tr)) {
        fail(`leftover English "${words}" in "${fragment.slice(0, 80)}"`);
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

// Add link-preview tags (Open Graph, Twitter card, canonical URL) to every
// page, and rebuild sitemap.xml and robots.txt from the pages that exist.
// Run from any directory after adding a page or regenerating the guides:
//   node site/generate-social.mjs          rewrite the files
//   node site/generate-social.mjs --check  fail if any file is out of date
import { readFile, readdir, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

const site = dirname(fileURLToPath(import.meta.url));
const origin = "https://audiorouter.org";
const image = { url: origin + "/assets/social-preview.png", width: 1280, height: 640 };
const fallbackDescription = "Free, open source visual audio router for Windows 11.";
const check = process.argv.includes("--check");
const encodedChangedPages = process.env.SITE_PAGES_B64;
const changedPages = encodedChangedPages === undefined
  ? null
  : new Set(Buffer.from(encodedChangedPages, "base64").toString("utf8").split("\n").filter(Boolean));
const checkChangedOnly = check && process.argv.includes("--check-changed") && changedPages !== null;

// Language folders are lowercase: GitHub Pages is case-sensitive, Windows is not.
// hreflang and <html lang> use the BCP 47 spelling (zh-Hans).
const locales = [
  { dir: "", hreflang: "en", og: "en_US" },
  { dir: "fr/", hreflang: "fr", og: "fr_FR" },
  { dir: "zh-hans/", hreflang: "zh-Hans", og: "zh_CN" },
  { dir: "pl/", hreflang: "pl", og: "pl_PL" },
  { dir: "ru/", hreflang: "ru", og: "ru_RU" },
  { dir: "tr/", hreflang: "tr", og: "tr_TR" },
];
const localeOf = (path) => locales.find((l) => l.dir && path.startsWith(l.dir)) ?? locales[0];
const baseOf = (path) => path.slice(localeOf(path).dir.length);

async function htmlIn(dir) {
  const names = await readdir(resolve(site, dir)).catch(() => []);
  // 404.html is served for missing addresses: no canonical URL, not in the sitemap.
  return names.filter((name) => name.endsWith(".html") && name !== "404.html").map((name) => dir + name);
}
const pages = (
  await Promise.all(locales.flatMap((l) => [htmlIn(l.dir), htmlIn(l.dir + "tools/")]))
).flat().sort();
const pageSet = new Set(pages);
// Every language version of a page that exists on disk, English first.
const versions = (path) =>
  locales.filter((l) => pageSet.has(l.dir + baseOf(path))).map((l) => ({ ...l, path: l.dir + baseOf(path) }));

// Escape a bare "&" but leave existing entities alone.
const attr = (text) =>
  text.replace(/&(?![a-z]+;|#\d+;)/gi, "&amp;").replaceAll('"', "&quot;");
const pageUrl = (path) =>
  origin + "/" + (path === "index.html" || path.endsWith("/index.html") && path.split("/").length === 2 && localeOf(path).dir ? path.slice(0, -"index.html".length) : path);

const stale = [];
async function update(path, text) {
  const file = resolve(site, path);
  const old = await readFile(file, "utf8").catch(() => null);
  if (old === text) return;
  if (check) stale.push(path);
  else await writeFile(file, text);
}

for (const path of pages) {
  if (checkChangedOnly && !changedPages.has(path)) continue;
  const html = await readFile(resolve(site, path), "utf8");
  const title = html.match(/<title>([^<]*)<\/title>/)?.[1]?.trim();
  if (!title) throw new Error(path + " has no <title>");
  const description =
    html.match(/<meta name="description" content="([^"]*)">/)?.[1] ?? fallbackDescription;
  const url = pageUrl(path);
  const own = localeOf(path);
  const all = versions(path);
  // hreflang only for language versions that exist; x-default is the English page.
  const alternates =
    all.length < 2
      ? ""
      : all.map((v) => `<link rel="alternate" hreflang="${v.hreflang}" href="${pageUrl(v.path)}">`).join("") +
        (all[0].dir === "" ? `<link rel="alternate" hreflang="x-default" href="${pageUrl(all[0].path)}">` : "");
  const ogLocales =
    `<meta property="og:locale" content="${own.og}">` +
    all.filter((v) => v.hreflang !== own.hreflang)
      .map((v) => `<meta property="og:locale:alternate" content="${v.og}">`).join("");
  const tags =
    "<!-- social -->" +
    `<link rel="canonical" href="${url}">` +
    alternates +
    `<meta property="og:type" content="website">` +
    ogLocales +
    `<meta property="og:site_name" content="AudioRouter">` +
    `<meta property="og:title" content="${attr(title)}">` +
    `<meta property="og:description" content="${description}">` +
    `<meta property="og:url" content="${url}">` +
    `<meta property="og:image" content="${image.url}">` +
    `<meta property="og:image:width" content="${image.width}">` +
    `<meta property="og:image:height" content="${image.height}">` +
    `<meta property="og:image:alt" content="AudioRouter: see your sound, shape it, send it anywhere">` +
    `<meta name="twitter:card" content="summary_large_image">` +
    "<!-- /social -->";
  const without = html.replace(/<!-- social -->[\s\S]*?<!-- \/social -->/, "");
  await update(path, without.replace("</head>", tags + "</head>"));
}

await update(
  "sitemap.xml",
  '<?xml version="1.0" encoding="UTF-8"?>\n' +
    '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n' +
    pages
      .map((path) => {
        const all = versions(path);
        const links =
          all.length < 2
            ? ""
            : all.map((v) => `<xhtml:link rel="alternate" hreflang="${v.hreflang}" href="${pageUrl(v.path)}"/>`).join("") +
              (all[0].dir === "" ? `<xhtml:link rel="alternate" hreflang="x-default" href="${pageUrl(all[0].path)}"/>` : "");
        return `  <url><loc>${pageUrl(path)}</loc>${links}</url>\n`;
      })
      .join("") +
    "</urlset>\n",
);
await update("robots.txt", `User-agent: *\nAllow: /\n\nSitemap: ${origin}/sitemap.xml\n`);

if (stale.length) {
  console.error("Out of date; run node site/generate-social.mjs:\n  " + stale.join("\n  "));
  process.exit(1);
}
console.log((check ? "Checked " : "Updated ") + pages.length + " pages, sitemap.xml and robots.txt");

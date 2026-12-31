# AudioRouter website

Static GitHub Pages site for [audiorouter.org](https://audiorouter.org).

## Properties recordings

All 38 tool pages include portrait recordings under **In the app**. There are
38 silent configuration overviews and 27 synthetic-audio examples. The source
metadata is `guide-content/recordings.json`; videos/posters are in
`assets/tool-guides/`. The exhaustive property inventory is tracked separately
in `tools/site/tool-guide-property-manifest.json` and is not yet complete.

Each tool page groups its sections into tabs (Overview, Settings, Videos,
Examples & fixes). The Videos tab has one player and a clip list, so a page
loads a single poster and no video until a reader picks a clip. `guides.js`
opens the right tab for any `#anchor`; without script every section shows.

Rebuild on Windows with Edge, ffmpeg and the pinned Rust toolchain installed:

1. From the repository root, run `node tools/site/render-tool-guide-fixtures.mjs`.
2. In another terminal start the UI harness with
   `npm.cmd --prefix ui run dev -- --host 127.0.0.1 --port 4186 --strictPort`.
3. Run `node tools/site/record-tool-guide-overviews.mjs`, then set the PowerShell
   environment variable `$env:GUIDE_DEMO='1'` and run the recorder again for the
   audio examples. Clear it afterward. `GUIDE_KIND` optionally selects a tool.
   Controls that repeat (Advanced EQ bands 2–16) share one clip, declared in
   `tools/site/tool-guide-families.json`. Render it with
   `node tools/site/render-tool-guide-families.mjs`, then record it with
   `GUIDE_PROPERTIES=1 GUIDE_KIND=<kind> GUIDE_PROPERTY=<clip property>`.
   Do not use `render-tool-guide-properties.mjs` for it.
4. Run `node tools/site/build-tool-guide-property-manifest.mjs`, then
   `node tools/site/build-tool-guide-review.mjs` (`GUIDE_REUSE_ENCODED=1`, also spelled `GUIDE_ENCODE_MISSING=1`,
   encodes only clips that are not published yet) and
   `node site/generate-guides.mjs`, followed by `node site/generate-social.mjs`,
   to export optimized clips and pages while preserving social metadata.
5. Run `node tools/site/check-tool-guide-videos.mjs` and
   `node site/check-guides.mjs`. For Firefox and the phone-layout checks, serve
   the repository at `http://127.0.0.1:4187`, then run
   `node tools/site/check-tool-guide-video-firefox.mjs` and
   `node tools/site/review-tool-guide-layout.mjs`.

The gallery and limitations are recorded in
`docs/plans/active/evidence/2026-10-30-all-tool-videos.md`. Keep device/network/
plugin configuration overviews silent, and qualify every audible change with
the production renderer. Site deployment remains the normal human merge step.

## App screenshots

`assets/screens/` holds eleven WebP screenshots of the real main window (1600 x 1000):
`app-{en,fr,zh-hans,pl,ru,tr}-dark` and English in `light`, `high-contrast`, `neon-cyber-punk`,
`hacker` and `golden-olive`. The homepage shows them in two galleries (`#theme-shots`
in `#themes`, `#language-shots` in `#languages`). In the markup each choice is a plain
link with `data-shot-alt`; `site.js` turns the links into toggle buttons and swaps one
image inside a fixed-ratio frame. Button text, alt text and the group label come from
the page, so translated pages only translate the markup.

Regenerate them from the repository root (the shell app does not need to be stopped;
the generator uses the Playwright harness and its own `e2e_backend` process, no pipe):

1. `cargo build -p audiorouter-control --example e2e_backend` (Playwright does not
   build it).
2. In PowerShell, `cd ui`, then
   `$env:AUDIOROUTER_SITE_SHOTS='1'; $env:AUDIOROUTER_SITE_SHOTS_DIR="$env:TEMP\shots"; npx playwright test e2e/site-screenshots.pw.ts; Remove-Item Env:AUDIOROUTER_SITE_SHOTS, Env:AUDIOROUTER_SITE_SHOTS_DIR`.
   Without the variable the spec is skipped. Without `AUDIOROUTER_SITE_SHOTS_DIR` it
   writes PNG files straight into `site/assets/screens/`.
3. Convert every PNG and keep only the WebP files in the repository:
   `ffmpeg -i app-en-dark.png -c:v libwebp -quality 82 site/assets/screens/app-en-dark.webp`
   (each should stay under about 250 KB).
4. Look at every image: no clipped pills, no English left in the translated
   shots, no error toasts. The scene is built in `ui/e2e/site-screenshots.pw.ts`
   (route names are given per language there; builders are shared with the README
   screenshots in `ui/e2e/shot-scenes.ts`).

## Publish

### Content Security Policy

GitHub Pages does not provide custom response-header configuration. Every HTML
page instead includes an early, enforced CSP meta tag. Run
`node site/generate-csp.mjs` after regenerating pages; `--check` detects drift.
Deployment applies it after the other generators, and website CI checks it.
The policy permits local scripts, styles and media, Google Fonts, the GitHub
release API, YouTube embeds and the GitHub sponsor button. Inline JavaScript, eval, object embeds, base
URLs and form submissions are blocked. Inline CSS remains allowed because the
guides use style attributes and dynamic styles; this is not a strict style CSP.

This does **not** add an HTTP `Content-Security-Policy` header or clear a scanner
that specifically checks response headers. Fully addressing that finding needs
a configurable host or an HTTPS reverse proxy in front of Pages. At that layer,
send the policy exported by `generate-csp.mjs` plus `frame-ancestors 'none'` as
the response header on all HTML responses (including error pages). That directive
cannot work in a meta tag. Hosting/DNS changes need an owner decision and access
to that service; adding `_headers` to Pages would have no effect. The
step-by-step plan for putting Cloudflare in front of GitHub Pages (DNS move,
headers, caching, purge on deploy, rollback) is
[Website behind Cloudflare](../docs/plans/future/website-cloudflare.md).
After deployment, verify `curl.exe -I https://audiorouter.org/` and nested guide
URLs, then exercise downloads, releases, fonts, YouTube and guide playback.

The `pages.yml` workflow deploys the contents of this folder to GitHub Pages
after changes reach `main`, and supports manual runs. In the repository, open
**Settings → Pages** and choose **GitHub Actions** as the build and deployment
source. Set the custom domain there to `audiorouter.org`. With a custom Actions
workflow, the GitHub Pages setting is authoritative; the `site/CNAME` file is
not required to configure the domain.

At your domain registrar, create these DNS records (remove conflicting apex
records that point elsewhere):

- Four `A` records for host `@`: `185.199.108.153`, `185.199.109.153`,
  `185.199.110.153`, and `185.199.111.153`.
- Optional `CNAME` record for `www` pointing to `MrDesjardins.github.io`, if you
  want `www.audiorouter.org` to work too.

GitHub recommends verifying ownership of the domain in account settings before
adding it to the repository. Once DNS resolves and Pages issues the certificate,
return to **Settings → Pages** and enable **Enforce HTTPS**. DNS changes can take
up to 24 hours to propagate.

## Latest installer link

The Download buttons query the public GitHub Releases API on page load and
select the newest published release asset named like
`AudioRouter_*_x64-setup.exe`. This includes prereleases. If GitHub's API is
unavailable or no matching asset exists, links fall back to the releases page.
Keep this asset naming convention for future Windows setup packages.

The API resolution means publishing a release does not require editing the
website to bump a versioned download URL.

`releases.html` loads the latest 20 published release notes from the public
GitHub Releases API when opened. The page falls back to the GitHub Releases
listing if that feed is unavailable. The dedicated Stream Deck page describes
the local controls and first-time connection.

## Link previews, sitemap and robots.txt

`site/generate-social.mjs` adds a canonical URL and Open Graph/Twitter card
tags (title, description, `assets/social-preview.png`) to every page, between
`<!-- social -->` markers, and rewrites `sitemap.xml` and `robots.txt` from
the pages that exist. The Pages workflow runs it before deployment. Run it
after adding a page or regenerating the guides; `--check` reports files that
are out of date:

```powershell
node site/generate-social.mjs
```

Give every new page a `<title>` and a `<meta name="description">`; the
generator copies both into the preview tags.

## Languages

Pages exist in English (site root), French (`fr/`), Simplified Chinese
(`zh-hans/`), Polish (`pl/`), Russian (`ru/`) and Turkish (`tr/`). Folder names
are lowercase because GitHub Pages is case-sensitive; `<html lang>` is `en`,
`fr`, `zh-Hans`, `pl`, `ru` or `tr`. A translated page keeps the English
file name, the same element ids and the same asset references (`../assets/...`).
`assets/site.js` reads `<html lang>` to build the header, footer, language
switcher (same page in the other languages), download and release status text,
and the catalog messages. `generate-social.mjs` adds `hreflang` alternates,
`og:locale` and sitemap alternates for the language versions that exist.
`node site/check-i18n.mjs` compares every translated page with its English
original (ids, `lang`, links, `data-notice` markers such as the unsigned-preview
notice, leftover English, and English-style thousands separators such as
"1,500" in French, Polish, Russian and Turkish); `--strict` also fails on pages with no translation.
Add `data-notice="..."` to an English element when its translation must not be
dropped.

The switcher fills two rows, so six languages take the width of three. The
language claims on the homepage (`#languages`) list the languages of the app,
which can be more than the website has.

Turkish has a dotted and a dotless I. Site search folds `İ`, `I`, `ı` and `i` to
one letter (`assets/site.js`, `assets/guides.js`, `generate-guides.mjs`), and
`site.css` switches off CSS upper-casing under `:lang(tr)`, which would otherwise
turn the `i` of a product name into `İ`.

### Adding a website language

1. `assets/site.js`: add the language to `langs` and a table to `T` with every
   key of `en`. `slavic("ru")` gives the one/few/many picker for Russian.
2. `assets/guide-i18n.js`: add the table and the `<html lang>` detection.
3. `guide-strings.mjs`: add the page-frame table and export it in `strings`.
4. `guide-i18n.mjs` (`languages`), `generate-social.mjs` (`locales`) and
   `check-i18n.mjs` (`locales`; add words to `languageExclusions` if ordinary
   words of the language are counted as English).
5. Write `guide-content/<folder>/` (seven files) and the pages in `<folder>/`.
6. Add the language to the lists in `guide-i18n.test.mjs` and
   `ui/e2e/site-header.pw.ts`, add its line to the language note in the root
   `404.html`, and update the list of website languages there.
7. Run the generators (catalogs, guides, social, CSP), the tests and the
   checks, and check the header at 1181 px and wider: long navigation labels
   push into the Download button. French and Polish use a narrower navigation
   gap (`html:lang(fr)` / `html:lang(pl) .topbar nav` in `assets/site.css`);
   add the new language there if its labels need it, or shorten them in
   `assets/site.js`.
8. Screenshots, once the app has the language: add it to
   `ui/e2e/site-screenshots.pw.ts` (the `Language` type, `names`, `shots` and
   the session loop), then add its choice to `#language-shots` on every
   language's `index.html`.

### Translating the tool guides

`generate-guides.mjs` writes `tools/` (English) and, for each language with
translated tools, `<folder>/tools/`. A translator only fills JSON files in
`guide-content/<folder>/`; the file names are
those of the English sources (`processing.json`, `routing.json`,
`tutorials.json`, `recordings.json`, `shared-controls.json`, `page-text.json`)
plus `catalog.json` (card name and description on `tools.html`). Each file is an
overlay with only the prose, never numbers, keys, units, file names or option
values. Tools are matched by `kind`, properties/actions/filter shapes by `key`,
clips by their video file name; recipes, steps, mistakes and route labels are
matched by position and need the same length:

```json
// guide-content/fr/processing.json  (a tool lives in the file of its English source)
{ "tools": { "gate": { "title": "...", "purpose": "...", "concept": "...", "signalBehavior": "...",
  "properties": { "thresholdDb": { "label": "...", "meaning": "...", "increase": "...", "decrease": "...", "example": "...", "caution": "..." } },
  "recipes": [ { "title": "...", "steps": ["..."] } ], "commonMistakes": ["..."] } } }
// tutorials.json: { "gate": { "route": [..], "steps": [..], "success": "..", "check": "..", "listen": ".." } }
// recordings.json: { "gate": { "gate--ratio": { "title": "..", "description": ".." } } }
// shared-controls.json: { "recordings": { "shared-flags": { "title": "..", "description": ".." } } }
// page-text.json: { "gate": { "searchTitle": "..", "demo": { "thresholdDb": "Seuil" } } }
// catalog.json: { "gate": { "description": ".." } }   (name follows the title when English does)
```

A tool with no entry in any file is simply not generated in that language
(its card on the translated `tools.html` links to the English guide). A tool
with some entries must have all of them: the generator lists every missing or
unknown key and writes nothing. `node site/generate-guides.mjs --lang fr`
validates and writes one language; `--count` prints how many strings the
English content has per file. French punctuation spacing is normalized on load.
The page frame (headings, tab names, notes) is in `guide-strings.mjs`, and the
texts shown by the scripts are in `assets/guide-i18n.js`; control names there
come from the app's own locale files. `check-guides.mjs` checks the translated
pages, and the Firefox sweep takes a translated folder
(`node tools/site/firefox-guide-audio.mjs file:///.../site/fr/tools/ gate`).
Wrap any new visible string in `guides.js`, `guide-animation.js`,
`guide-playback.js` or `guide-signal.js` in `tr("...")` / `t("...")` and add it
to both tables in `assets/guide-i18n.js` (`site/guide-i18n.test.mjs` checks it).

## Feature catalogs

`site/generate-catalogs.mjs` reads the current backend method contract and
rewrites the public static API operation and available node-tool catalogs,
including app-matching tool glyph identifiers.
The website includes HTTP aliases alongside public backend methods; desktop
consent controls are excluded. Run it from the repository root after changing
API methods or node kinds:

```powershell
node site/generate-catalogs.mjs
```

The Pages workflow runs this generator before deployment. The public API page
shows the endpoint catalog and explains that full request and response schemas
are available in the interactive Swagger view inside the desktop app. It does
not link to a localhost address that would point at each website visitor's
own computer.

The homepage embeds the requested AudioRouter video and includes a real Duck inspector screenshot from project UI evidence. `apps.html` explains the Discord and OBS checks in the Apps tab, with a real Apps tab screenshot. `stream-deck.html` explains the local Stream Deck actions and first-time API connection. `siege.html` documents Stats.cc round ducking, phase choices, and the labeled-take EQ/compressor experiments; its example omits device and session identifiers.

## Homepage setup video

The "This is what it looks like running" section on `index.html` shows a
poster image first, then fades in a muted, looping video once it is playing.
Add two files:

- `site/assets/setup.jpg`: the poster. Use the video's first frame so the swap
  is invisible.
- `site/assets/setup.mp4`: H.264, no audio track, `+faststart`, ideally under
  about 8 MB.

Both are drawn in the same 16:9 frame (`object-fit: cover`). For a different
shape, set `style="--media-ratio:4/3"` (for example) on the
`[data-setup-media]` figure and update the `<img>` `width`/`height`.

```powershell
ffmpeg -i my-recording.mp4 -an -vf "scale=1600:-2,fps=30" -c:v libx264 -pix_fmt yuv420p -crf 26 -preset slow -movflags +faststart site/assets/setup.mp4
ffmpeg -i site/assets/setup.mp4 -frames:v 1 -q:v 3 site/assets/setup.jpg
```

`site.js` starts the video download only after the page has loaded and the
frame is near the viewport. It pauses the video while it is off-screen. It
skips the video entirely for reduced-motion or data-saver visitors, so they see
only the poster. On `localhost`, a missing poster shows a "Setup preview"
placeholder. On the live site, the frame and its heading are hidden until the
files exist.

## Content boundary

Feature descriptions reflect the repository specs and current public release
notes. The site describes compatibility with existing virtual endpoints and
does not promise every VST plugin is compatible. Third-party plugins are not
bundled. Download messaging notes that current releases are unsigned.

## Visual tool guides

Open [the guide library](tools/index.html) locally, or use the static site preview. There are 35 pages: 34 audio node kinds plus visual Group. Every page includes a practical setup walkthrough, expected result, troubleshooting check, configuration references and worked examples. Relevant tools have locally generated synthetic audio sharing one Play/Stop and seek transport with their illustrations; the example repeats until Stop, a setting change is heard immediately (short crossfade), and time-axis pictures draw their traces from that audio so the playhead marks what is heard. Diagrams without a time axis have no playhead. The Edge suite (`ui/e2e/site-guides.pw.ts`) does not cover Firefox, where Web Audio is stricter; before publishing guide audio changes, also run `node tools/site/firefox-guide-audio.mjs file:///C:/code/audiorouter/site/tools/` with Firefox installed (every audible guide must play and keep playing through a control change). Device/application selection, arbitrary VST effects and Group remain visual-only.

Content lives in guide-content/processing.json, routing.json and tutorials.json. Source references identify the controls used to establish defaults and bounds. Update them when a control changes, then run:

    node site/generate-catalogs.mjs
    node site/check-guides.mjs

The catalog generator also generates individual HTML pages, the guide index and manifest. Keep generated pages committed so they can be reviewed as local files without a server. Animations use dependency-free native WAAPI. Controls are keyboard accessible. Reduced-motion visitors start with a static diagram; examples never autoplay. Playback pauses when the entire example leaves view, while its sliders and input references remain part of that example.

`guide-signal.js` produces deterministic PCM fixtures and bounded illustrative processing; `guide-audio.js` plays those samples and `guide-playback.js` shows their waveforms/readings. Mixer and Input Switch have distinct drums/bass and bell tracks; Duck has a separate control-only key. Input reference listening shares the same transport. Browser monitoring uses 50% gain with a peak-protection compressor. Recorder stores only its completed synthetic interval in page memory. No microphone, application capture, personal file, actual network stream or disk recording is used. Each guide explains its simulation limits; these examples are not engine or hardware qualification.

Preview with [uv](https://docs.astral.sh/uv/) from the repository root (uv
fetches a Python for the run if none is installed):

```powershell
uv run --no-project python -m http.server 8000 --bind 127.0.0.1 --directory site
```

Open `http://127.0.0.1:8000/`; stop with Ctrl+C. Opening the HTML files
directly (`file://`) breaks the catalogs, which `fetch` their JSON.

Without uv, preview from the repository root with Vite:

```powershell
node .\ui\node_modules\vite\bin\vite.js .\site --host 127.0.0.1 --port 8000
```

Open `http://127.0.0.1:8000/tools/`. Vite's site directory is a positional argument.

Tool cards have a compact question mark inside their visual boundary; Properties also links to the corresponding guide. Every desktop build, repository builds included, opens https://audiorouter.org/tools/<tool>.html; review unpublished guide edits by opening site/tools/<tool>.html directly. These edits do not change the published site until the existing Pages workflow runs through an authorized push/merge or manual deployment.

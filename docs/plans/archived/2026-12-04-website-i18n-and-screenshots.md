# Website refresh: real screenshots, appeal review, French and Simplified Chinese

> Archived 2026-12-04. Implementation merged in #213 and published with 0.0.34. The old PR/release wait is resolved. Human fluent review remains open; archiving is not language sign-off.
> See [current priorities](../active/current.md) and
> [remaining human gates](../active/human-gated-tasks.md). The original record
> below is historical; its old next actions do not authorize new work.

Status: locally complete and verified 2026-11-29 on `feat/site-i18n-screenshots`.
Waiting for owner PR approval and the 0.0.34 release before merging (AGENTS.md,
gate G2). Deployment happens only when a reviewed PR merges to `main` (`pages.yml`).

## Objective

1. Show the real app on audiorouter.org: screenshots of the main window in each
   supported language (English, French, Simplified Chinese) and each built-in
   look (dark, light, high contrast and the presets).
2. Review the site for what would convince a Windows user to try AudioRouter,
   and add the shipped features the site does not mention yet.
3. Publish the site in French (`/fr/`) and Simplified Chinese (`/zh-hans/`) as
   well as English.

Out of scope: app code changes, new features, hosting/DNS changes, marketing
posts to outside communities.

## Ground rules for this work

- **Advertise only what a user can download.** The newest published release is
  **0.0.33** (2026-11-28, prerelease). Before adding a feature claim, find it in a
  published release's notes (`gh release view v0.0.NN`) or in code that a
  published tag contains (`git tag --contains <commit>`). Do not advertise the
  Donate button, the updater, the virtual-cable driver (Stage A not passed) or
  signing. Exception (owner decision D2): the three theme presets (`146b56af5`,
  Neon Cyber Punk, Hacker, Golden Olive) are shown plainly. The owner will publish
  0.0.34 before this change merges, so merging waits for that release.
- Keep the unsigned/experimental, privacy, permission and SmartScreen wording
  accurate in every language. Write in a plain, human voice (AGENTS.md "Static
  website writing"): no slogans, no inflated claims.
- Paths are **lowercase** and must match exactly (`/zh-hans/`, not `/zh-Hans/`).
  Windows ignores case; GitHub Pages does not, so a mismatch passes locally and
  404s live. The HTML `lang` attribute stays `zh-Hans`.
- Stage files by name; never `git add -A`. Run the generators in the README order.
- Heavy builds (`cargo build`, Playwright with the real backend) starve live
  audio: ask before running them if the owner may be on a call.

## Decisions

- D1 (owner, 2026-11-29): **translate the whole site**: every top-level page
  (index, download, tools, compare, apps, stream-deck, siege, manual, api, mcp,
  releases, 404) and the 38 generated tool guides (`site/tools/`). What stays
  English, with a note in the reader's language: the guide videos (they show the
  English app), release notes fetched from GitHub, API method names and code.
- D2 (owner, 2026-11-29): show the presets plainly. Merge only after 0.0.34 is
  published (gate G2).
- D3: the branch is `feat/site-i18n-screenshots`, cut from `main`. The unmerged
  `feat/ui-round-33-and-donate` is excluded.
- D4: build model. Opus writes the plan and reviews. Sonnet subagents build each
  task sequentially (native `Agent`, `model: "sonnet"`). Task 1 runs alone
  because every later task depends on its shared files.
- D5: UI wording on the site (menu paths, control names) is taken from
  `ui/src/i18n/locales/fr.json` and `zh-Hans.json`, so the site names what a
  French or Chinese user actually sees in the app.

## Current site facts (for a cold start)

- Static pages in `site/*.html`, mostly one long line each. The header, nav (11
  links), footer, download status and release-status strings are built in
  English by `site/assets/site.js`.
- `site/generate-social.mjs` writes canonical URLs, Open Graph tags, sitemap.xml
  and robots.txt. `site/generate-csp.mjs` writes the CSP meta tag (`--check`
  detects drift). `site/check-guides.mjs` checks the guides. `site/generate-guides.mjs`
  generates `site/tools/*.html` from `guide-content/*.json`.
- The homepage already mentions the three app languages (`#languages`) and shows
  `assets/themes.svg`, a drawing, not a screenshot (`#themes`).
- App languages: `ui/src/i18n/locales/{en,fr,zh-Hans}.json`. The UI keeps the
  language in localStorage key `audiorouter.ui.language`. Themes are `ThemeMode`
  in `ui/src/preferences.ts`, and presets are `THEME_PRESETS` in `ui/src/customTheme.ts`.
- Screenshot generator: `ui/e2e/readme-screenshots.pw.ts`, opt-in with
  `AUDIOROUTER_README_SHOTS=1`. It builds realistic sessions (`Builder`), uses
  `setColorTheme`, needs the real backend example (rebuild it with
  `cargo build -p audiorouter-control --example e2e_backend` first) and writes to
  `docs/images/`.
- Known French layout defect: attended check F3 failed on status-pill overflow
  (`docs/plans/active/evidence/2026-11-28-attended-ui-gates.md`). Check every French
  and Chinese shot for clipping and leftover English.

## Ordered tasks

### Task 1: localization infrastructure (one agent, alone)

1. `site.js`: read `document.documentElement.lang` and pick a string table
   (en, fr, zh-Hans) for nav labels, footer, menu button labels, download/release
   status, release-page and catalog/endpoint messages. Build links relative to the
   language root. Dates on the releases page use the page's locale.
2. Language switcher in the header, keeping the reader on the same page
   (`/fr/download.html` ↔ `/download.html` ↔ `/zh-hans/download.html`). Each
   option is labelled in its own language. Check it at 360 px width with the
   menu open. No layout shift (UI-17 spirit): reserve its width.
3. Shared assets: translated pages reference `../assets/...`. Do not copy assets.
4. `generate-social.mjs`: scan `fr/` and `zh-hans/`, then write per-locale
   canonical URLs, `<link rel="alternate" hreflang>` for en/fr/zh-Hans plus
   `x-default`, `og:locale` and `og:locale:alternate`, and sitemap entries with
   alternates.
5. `generate-csp.mjs` and its `--check` cover the new folders. `404.html` gets a
   short trilingual line.
6. Add `site/check-i18n.mjs`. For every translated page it checks that each
   language has the page, the same section `id`s in the same order, the same
   local links (resolved), the right `lang`, and that each language's
   unsigned/privacy notices are present. It reports leftover English sentences
   with a simple heuristic plus an allowlist (product names, code, paths). Add
   the check to the website CI job beside the existing checks.
7. Fonts: make sure the CSS font stack has CJK fallbacks (`"Microsoft YaHei",
   "PingFang SC", "Noto Sans SC", sans-serif`) and that Chinese line breaking
   does not overflow buttons and cards.

### Task 2: real screenshots

1. Add an opt-in mode to `readme-screenshots.pw.ts` (or a sibling
   `site-screenshots.pw.ts` that reuses its builders). It runs only with
   `AUDIOROUTER_SITE_SHOTS=1` and writes to `site/assets/screens/`. This env-gated
   generator is the only allowed exception to "tests never write into the
   repository".
2. Set the language through `audiorouter.ui.language` before load. Set the
   theme through `setColorTheme` or the preset storage. Use one realistic route
   (the streamer voice chain: mic → gate → denoise → EQ → compressor → Discord /
   OBS / headphones) with the Properties panel open.
3. Set: 3 languages × dark theme, plus English × {dark, light, high contrast},
   plus the three presets (D2). About 1600×1000, exported as WebP (and a PNG
   fallback only if needed), each under about 250 KB. Use the same crop and size
   for all so swapping causes no layout shift.
4. Review every image: no clipped pills, no English left in fr/zh shots, no
   personal device names, no debug text. Record any app defect found in the plan
   (do not fix app code here).
5. Homepage: replace `themes.svg` in `#themes` with a theme picker gallery
   (buttons that swap the image, reserved aspect ratio, keyboard accessible,
   `alt` text per image). Put a language gallery (en / fr / zh) in `#languages`.
   Keep it working without JavaScript: show the first image and list the others
   as links.

### Task 2b: translatable tool guides

1. `generate-guides.mjs` emits `site/tools/`, `site/fr/tools/` and
   `site/zh-hans/tools/` from one template. Translations live beside the English
   source: `site/guide-content/fr/*.json` and `site/guide-content/zh-hans/*.json`
   (same keys, translated text). The generator fails if a key is missing in a
   translation, so drift is caught.
2. Localize the guide chrome in `assets/guides.js` (tabs, player labels, clip
   list) from `<html lang>` like `site.js`.
3. `assets/tool-catalog.json` gets `fr` and `zh-Hans` name/description fields, or
   sibling files, consumed by `site.js` on `tools.html`.
4. `check-guides.mjs`, `check-tool-guide-*` and the Firefox guide-audio sweep
   (`tools/site/firefox-guide-audio.mjs`) must pass for all three languages. The
   audio examples are language-neutral; the videos stay English and the Videos tab
   says so in the reader's language.
5. Guide copy is translated in Task 4 together with the pages.

### Task 3: appeal review and new features (English first)

Review checklist, applied page by page, with the findings recorded below:

- The hero shows a drawing, not the product. Use a real screenshot (or the
  existing `many-tools-poster.jpg`) above the fold.
- Answer the first doubts near the top: Is it free? (yes, GPL, no account). Is
  it safe? (unsigned preview, so explain SmartScreen and the open source build).
  Does it work with Discord/OBS? What does it replace (Voicemeeter, Sonar, Wave
  Link: link `compare.html`)?
- A short "What's new" strip linking `releases.html`, kept small so it does not
  go stale. Mention the release number only through the existing release API
  status, never hard-coded.
- A short FAQ on the homepage or download page: SmartScreen, VB-Cable need,
  Windows 11 only, privacy (no telemetry, no cloud), how to uninstall.
- Feature candidates, each verified against published notes or tags first:
  the app in French and Chinese; the live theme preview and contrast-aware color
  picker; global Windows keybindings for soundboard triggers; VST3 sidechain
  inputs; multichannel (2–32 channel float32) output devices (0.0.33); the
  Mic to Discord starting route (0.0.33); assistant recording permission (0.0.33);
  clearer errors for lost devices and out-of-range numbers. Add each verified
  feature where it belongs (homepage card, tools.html, compare table, manual).
- Check that `compare.html` rows are still accurate.

#### Appeal review findings (2026-11-29)

Read as a first-time visitor who uses Voicemeeter or Discord and is unsure.
UI names were checked against `git show v0.0.33:ui/src/i18n/locales/en.json`
(presets: `146b56af5`).

What blocks a first try:

1. The first screen never answers "is it free, is it safe, does it replace
   Voicemeeter, does it work with Discord?". The facts are scattered: a badge row
   in the hero, a one-word strip, the SmartScreen story only on `download.html`.
2. No FAQ anywhere. The common doubts (SmartScreen, whether a virtual cable is
   needed, Windows 11 only, what leaves the PC, how to uninstall) are spread over
   five pages or not written.
3. `download.html` puts the sponsorship block (two sections about a driver that
   is not shipped) before the install steps. Left as the owner wrote it, but it
   pushes "how do I install" below the fold. The steps stay; a FAQ link is added
   at the top of the page.
4. Nothing says plainly that a virtual cable is needed only to feed another
   app's microphone (Discord, OBS), not for headphones, recording or app capture.
5. `index.html` hero is a drawing (`hero-route.svg`); the real screenshot sits
   below the fold in `#setup`. Task 2 replaces the visuals, so no change here.

Missing (shipped but not on the site):

6. Global Windows keybindings (start/stop, privacy mute, push-to-talk,
   soundboard slots), the Soundboard keys in the manual, VST3 sidechain input,
   Instrument tool and 32-bit plugins on `tools.html`, the Mic to Discord
   starting route, stereo routes on 2-32 channel float32 devices, plainer lost-
   device and out-of-range-number errors, assistant recording permission details
   and `rename_session`, the three theme presets, and the live theme preview and
   contrast-aware picker.
7. No "recently added" pointer, so a returning visitor cannot see movement.

Stale or inaccurate:

8. `tools.html` says "all 36 visual guides"; the catalog has 39. The number is
   dropped.
9. `stream-deck.html` badge "Seven key actions"; the plugin manifest has eight
   (Sound was added).
10. "UI Options" tab (index `#themes`, manual `#themes`): the app's page is
    Settings -> Appearance. Index `#languages` still hedges "In a build with
    language support"; the language selector shipped in 0.0.31.
11. VST wording says x64 only (index band, `tools.html#vst`, compare cards/rows);
    0.0.30 added 32-bit plugins in their own workers. Recording formats read
    "WAV or FLAC" on index, tools and manual, while the Recorder also writes MP3
    (compare says so).
12. `compare.html` "Several setups ... each saved to its own file": sessions live
    in the app's database; file export is optional. `mcp.html` says "Open
    AudioRouter -> MCP"; the app says Settings -> AI assistants (MCP).
13. `apps.html` hero note "Needs AudioRouter 0.0.22 or later" is fine; the page
    lacks the Mic to Discord shortcut.

Filler / voice:

14. "Shape your sound", "Build the sound you want", "More ways to take control"
    headings and the duplicated "See AudioRouter in action" eyebrow and h2 say
    little. The `.trust` strip repeats the hero facts. Reworded where touched; the
    hero h1 and unrelated headings are left alone to avoid churn before translation.

Not changed on purpose: sponsorship text on `download.html`, the "virtual cable
is in development" lines on compare/download (they are honest and not a feature
claim), the MIDI controllers row (still "not yet"), `#themes` image and gallery
structure (Task 2).

### Task 4: French and Simplified Chinese pages

1. Translate every page (D1) into `site/fr/` and `site/zh-hans/`, and the guide
   content into `site/guide-content/{fr,zh-hans}/`, from the **final** English of
   Task 3. Split the work by page group so each agent translates a bounded set. Keep the same structure, ids, classes and asset
   references.
2. Use the app glossary (D5). Translate titles, meta descriptions and `alt` text
   too. Keep product, plugin and app names (Discord, OBS, Stream Deck, VST3,
   VB-Cable) in English.
3. Natural French (vous, typographic spacing before `: ; ! ?` with a
   non-breaking space, « » quotes) and natural Simplified Chinese (full-width
   punctuation, no spaces between Chinese characters, a space between Chinese and
   Latin words only where it reads naturally).
4. Say on translated pages, in the reader's language, what stays English (guide
   videos, GitHub release notes).
5. A human review by a native speaker is an open owner gate (G1). Machine
   quality is not claimed as reviewed.

### Task 5: verification and handoff

Run everything in the validation matrix. Inspect the full diff. Update this plan
with the results and evidence. Report the branch, commit and limitations, then
wait for PR approval.

## Validation matrix

| Check | Command / method | Required |
| --- | --- | --- |
| Generators clean | `node site/generate-social.mjs --check`, `node site/generate-csp.mjs --check` | yes |
| Guides intact | `node site/check-guides.mjs` | yes |
| i18n parity | `node site/check-i18n.mjs` | yes |
| CSP in browser | `node site/check-csp-browser.mjs` (no violations on new pages) | yes |
| Firefox render | Serve repo at `http://127.0.0.1:4187`; open en/fr/zh home and download pages in stock Firefox, desktop and 360 px | yes (owner's browser) |
| Edge render | Same pages in Edge, three widths; switcher round-trip on every page | yes |
| Links | Every internal link on the new pages resolves (check-i18n), lowercase paths | yes |
| Screenshots | Visual review of each image; size budget | yes |
| Native review | French and Chinese text read by a native speaker | owner gate G1 |
| Release gate G2 | 0.0.34 published before merge (presets shown plainly) | yes, owner |
| Guide audio in Firefox | `tools/site/firefox-guide-audio.mjs` for en/fr/zh guide pages | yes |
| Live site | After merge: `curl -I` the fr/zh URLs, switcher on audiorouter.org | after merge |

## Risks

- Translations drift from English as pages change. Mitigation: `check-i18n.mjs`
  in CI catches missing pages and ids. Content drift still needs a habit: change
  all three languages in the same PR.
- Screenshots go stale after UI changes. Mitigation: one opt-in command
  regenerates them all, and it is documented in `site/README.md`.
- French text overflow in app screenshots (F3). Mitigation: review each shot;
  leave a language out of the gallery rather than show a broken one.
- Advertising unreleased features. Mitigation: verify every claim against a
  published tag (ground rules).

## Rollback

Everything is static files under `site/` plus the opt-in screenshot test and
one CI step. Revert the merge commit; `pages.yml` redeploys the previous site.
Translated folders can be removed independently, together with their sitemap and
hreflang entries (rerun `generate-social.mjs`).

## Evidence

### Task 1 result (2026-11-29, commit 44612986e)

- Built: localized `site.js` (header, nav, footer, switcher, download/release/
  catalog/endpoint strings from `<html lang>`), CJK font fallbacks and
  switcher/wrapping CSS, `generate-social.mjs` hreflang/og:locale/sitemap
  alternates, `check-i18n.mjs` plus `check-i18n.test.mjs`, trilingual line on
  `404.html`, `fr/404.html` and `zh-hans/404.html`, `data-notice="unsigned"` on
  English `index.html` and `download.html`, CI step in `pages.yml`.
- Switcher URLs: `X.html` <-> `fr/X.html` <-> `zh-hans/X.html` (nested pages
  too, e.g. `tools/compressor.html`); keeps `?query` and `#hash`; the 404 pages
  switch to each language's `404.html`. Labels EN / FR / 中文 with full
  language names as `aria-label`/`title`, `lang`/`hreflang` per option,
  `aria-current` on the current one.
- Layout decision: the nav folds into the menu button below 1180 px (French
  labels did not fit beside Download and the switcher); French gets a tighter
  nav gap above that. This also changes the English layout between 621 and
  1180 px.
- Results: `generate-social.mjs --check`, `generate-csp.mjs --check`,
  `check-guides.mjs` pass; `node --test site/*.test.mjs` 13/13 (9 new);
  `check-i18n.mjs` passes for 2 pages and reports 51 untranslated English pages
  per language as info (`--strict` fails on them, by design);
  `check-csp-browser.mjs` passes for 54 pages (Edge). Alternates were checked
  with a temporary fr/zh copy of `api.html` (removed again).
- Visual: Edge at 1280/1200/800/360 px (menu open at 800 and 360) and stock
  Firefox 1200/1280/360 px (headless `--screenshot`) for index, download,
  fr/zh 404; no horizontal scroll, no script errors. Strings were also run in
  Edge with `lang` switched to fr and zh-Hans on download, releases, tools and
  api (GitHub API stubbed).
- Limits: translated 404 buttons and the English 404 trilingual line link to
  `/fr/` and `/zh-hans/` pages that exist only after Task 4 (`check-i18n.mjs`
  reports these as info). Playwright's Firefox is not installed; Firefox was
  checked with stock Firefox screenshots only, not interactively. French and
  Chinese chrome strings are unreviewed by a native speaker (gate G1).
  `site.js` reads `tool-catalog.json` entries `fr`/`zh-Hans` (`name`,
  `category`, `description`) when Task 2b adds them.

### Task 2b result (2026-11-29)

- Built: `site/guide-i18n.mjs` (overlay merge, strict missing/unknown-key check per
  tool), `site/guide-strings.mjs` (page frame text en/fr/zh-Hans),
  `guide-content/page-text.json` (English per-tool text that used to be hard coded:
  search titles, slider captions, route labels, select labels),
  `assets/guide-i18n.js` (script text; guides.js, guide-animation.js,
  guide-playback.js, guide-signal.js use it), per-language overlay folders, the
  rewritten `generate-guides.mjs`, `check-guides.mjs` for translated pages,
  `site/guide-i18n.test.mjs` (12 tests), `data-guide-action` hooks on the example
  buttons (the Firefox sweep no longer matches English labels).
- Decisions: strictness is per tool page; a tool with no overlay is not generated in
  that language. The translated `tools/index.html` lists only generated pages and
  links to the English index. Catalog cards of untranslated tools show the translated
  category and English name/description and link to the English guide
  (`guideLangs` in tool-catalog.json, read by site.js). Eyebrow numbers (07 / 39) use
  the English position. Prev/next links are omitted when a language has one guide.
  English output is unchanged except script tags (guide-i18n.js, guides.js
  version), og:locale/hreflang for the Gate and the tools index, and new catalog fields.
- Proof: complete fr and zh-Hans Gate translation (2303 translatable strings in total:
  processing 1019, routing 417, tutorials 365, recordings 332, shared-controls 2,
  page-text 125, catalog 43). All generators, `--check`s, check-guides, check-i18n,
  `node --test` (44), check-tool-guide-videos pass. Edge at 1280 and 360 px, all
  tabs, example and clip played, no overflow or script errors; stock Firefox
  guide-audio sweep passes for en, fr and zh-Hans Gate.
- Open: diagram labels in guide-animation.js for the other visual types are still English
  (wrap in `tr()`, add to both tables); French and Chinese text unreviewed by a native
  speaker (G1); the videos show the English app (noted on the Videos tab).

### Task 3 result (2026-11-29)

- Pages changed: index (new #first-questions, #recent; languages, themes, plugin and recording copy), download (new #faq with details/summary, Questions button), tools (#control cards, sidechain/32-bit/Instrument in #vst, MP3, no hard-coded guide count), manual (new #keybindings, Mic to Discord, Settings -> Appearance, presets, contrast picker, MP3), compare (plugin rows 32-bit, sessions row, Stream Deck and shortcuts row), apps (Mic to Discord shortcut), mcp (Settings path, recording permission, rename), stream-deck (Eight key actions), site.css (.faq only).
- Evidence per claim: keybindings in v0.0.31 notes (merge 8f42bf8de, tags v0.0.31+); 'Add sidechain input', 'Also allow recordings', hotkey strings, goalTitleMicDiscord present in v0.0.33 en.json; sidechain and 32-bit plugins in v0.0.30 notes (2dfa32c74, 9f8d6ed37 in v0.0.30); out-of-range numbers aca46c500 in v0.0.28+; live theme preview, contrast picker, languages in v0.0.30/v0.0.31 notes; 2-32 channel float32, Mic to Discord, assistant recording, rename_session, device recovery in v0.0.33 notes; presets from 146b56af5 per D2 (no version number on the site); 8 Stream Deck actions from the plugin manifest; 14 voice presets, MP3, 64 nodes from code.
- Dropped: Instrument 'MIDI keyboard' (hardware MIDI not qualified, only on-screen keyboard and assistant claimed), any VST2 sidechain claim (only VST3 stated), Donate, updater, driver, signing as features.
- Privacy FAQ discloses the once-a-day GitHub release check (Settings -> New versions) so 'no telemetry' stays accurate.
- Checks: generate-social, generate-csp (and --check), check-guides, check-i18n pass; node --test 44/44. Edge at 1280 and 360 px: no horizontal scroll, no script errors on index, download, tools, manual, compare, apps, mcp; new sections viewed. Stock Firefox headless screenshot of index at 1280 looks right. Server on 4187 stopped (curl: down).
- Open for the owner: download.html still says signing is planned and sponsors fund a certificate for the driver, which sits oddly with the 2026-11-25 note that no certificate is being bought; left unchanged. check-csp-browser.mjs was not run for Task 3.

### Task 2 result (2026-11-29)

- Built: `ui/e2e/site-screenshots.pw.ts` (opt-in with `AUDIOROUTER_SITE_SHOTS=1`, otherwise skipped; `AUDIOROUTER_SITE_SHOTS_DIR` redirects the PNG output), shared scene builders moved to `ui/e2e/shot-scenes.ts` (README generator imports them, its scenes are unchanged), eight WebP files in `site/assets/screens/`, two galleries on `index.html` (`#theme-shots` in `#themes`, `#language-shots` in `#languages`), gallery code in `site.js`, styles at the end of `site.css`, regeneration steps in `site/README.md`. `assets/themes.svg` is no longer referenced by the homepage; the file is kept.
- Commands: `cargo build -p audiorouter-control --example e2e_backend` (ok, no sccache problem), then `AUDIOROUTER_SITE_SHOTS=1 AUDIOROUTER_SITE_SHOTS_DIR=<scratch> npx playwright test e2e/site-screenshots.pw.ts` from `ui/` (one test, about 18 s), then `ffmpeg -i x.png -c:v libwebp -quality 82 x.webp`. The harness uses its own `e2e_backend` child process over stdin/stdout (no named pipe), so it cannot collide with a running desktop shell; no shell was started or stopped.
- Scene: "Streamer voice" route (mic -> gate -> denoise -> Voice EQ -> compressor -> Discord / OBS / Headphones), Compressor selected, Properties tab open, 1600x1000, deviceScaleFactor 1. Language and theme are set through localStorage (`audiorouter.ui.language`, `audiorouter.ui.theme`) and a reload. Route names are written per language in the spec (they are user text, so the app does not translate them). Card positions are saved as a layout (two rows) in localStorage, because the stock Arrange result is one long row of tiny cards after fit-view. Device cards get a fake `endpointId` so they read Ready instead of a red "No device" chip.
- Images (WebP, KB): app-en-dark 65, app-fr-dark 72, app-zh-hans-dark 60, app-en-light 90, app-en-high-contrast 82, app-en-neon-cyber-punk 72, app-en-hacker 71, app-en-golden-olive 89. All viewed one by one: no clipped pills (the French "PERIPHERIQUE D ENTREE" and "REDUCTION DU BRUIT" chips fit but are tight, so defect F3 does not show on this scene), no English in the fr/zh windows apart from Discord/OBS, RMS, dB units, no toasts, themes clearly different.
- Defects seen in the app (not fixed, no app code changed): (1) the little edge-toolbar chips sit on top of the Compressor/output cards where several wires leave one port, faintly visible in every shot; (2) the stock Arrange gives one row of eight cards, too small at fit-view for a marketing image; (3) the fixed 1000 px height cuts the Properties panel mid-list ("Last 8 seconds"), which is the real panel scrolling.
- Gallery: links in the markup (`a.shots-choice` with `data-shot-alt`), turned into `button` elements with `aria-pressed` by site.js, one `img` in a `figure` with `aspect-ratio:8/5` and width/height attributes. Without script the first image shows and the choices stay plain links to the WebP files. A new image is preloaded and swapped on load. Label, alt text and group `aria-label` come from markup, so Task 4 translates the markup only.
- Checks: generate-social, generate-csp (and `--check`), check-guides, check-i18n pass; `node --test` 44/44; `npm run lint`, `format:check`, `typecheck:all` clean; the normal Playwright run skips both screenshot specs. Edge at 1280 and 360 px: every button clicked, pressed state moves, alt text changes, section height identical before and after every click (themes 1319 / 1143 px, languages 1112 / 771 px), keyboard Tab+Enter works, no horizontal scroll, no script errors; JavaScript disabled shows the first image and six links. Stock Firefox headless screenshots of the themes section at 1280 and 360 px look right (not interactive). Server on 4187 stopped (down).
- Not verified: clicking through the gallery in Firefox; check-csp-browser.mjs.

### Task 4 result (2026-11-29)

- Translated all 11 remaining top-level pages (`index`, `download`, `tools`,
  `compare`, `apps`, `stream-deck`, `siege`, `manual`, `api`, `mcp`, `releases`)
  into `site/fr/` and `site/zh-hans/` from the final Task 2 + Task 3 English
  pages (including `#first-questions`, `#recent`, `#faq`, `#control`,
  `#keybindings` and both screenshot galleries' labels, `aria-label`s and
  `data-shot-alt` descriptions).
- Translated all 39 tool-guide overlays (`processing.json`, `routing.json`,
  `tutorials.json`, `recordings.json`, `shared-controls.json`, `page-text.json`,
  `catalog.json`) in `site/guide-content/fr/` and `site/guide-content/zh-hans/`,
  and generated all 39 French and 39 Simplified Chinese guide pages plus both
  localized `tools/index.html` pages.
- Fixed an existing English catalog gap in `site/generate-catalogs.mjs`:
  `Soundboard` and `Output switch` had guide pages (`tools/soundboard.html`,
  `tools/output-switch.html`) and links from `tools.html`, `compare.html` and
  `manual.html`, but were omitted from `site/assets/tool-catalog.json` (which
  also blocked `generate-guides.mjs` when their overlays were added). Both are
  now in the English, French and Simplified Chinese catalogs (39 catalog items).
- Wrapped the remaining SVG diagram labels and captions in
  `site/assets/guide-animation.js` in `tr(...)` and added all 156 strings to
  both `fr` and `zh-Hans` tables in `site/assets/guide-i18n.js` (checked by
  `site/guide-i18n.test.mjs`, and verified in Edge across all 78 translated
  guides for zero clipped or overlapping SVG `<text>` boxes).
- Enabled `node site/check-i18n.mjs --strict` and `site/guide-i18n.test.mjs` in
  `.github/workflows/pages.yml`, and added `.webp` MIME support to
  `site/check-csp-browser.mjs`.

### Task 5 verification result (2026-11-29)

- `node site/generate-catalogs.mjs`, `node site/generate-social.mjs --check`
  (153 pages, `sitemap.xml`, `robots.txt`), `node site/generate-csp.mjs --check`:
  pass.
- `node site/check-guides.mjs`: pass (39 English + 78 translated guide pages,
  151 property anchors, 0 pending links, UI and native allowlists matched).
- `node site/check-i18n.mjs --strict`: pass (104 translated pages match their
  English originals in ids, `lang`, `data-notice` markers, case-exact local
  links and leftover-English heuristic; 0 untranslated pages).
- `node --test site/*.test.mjs tools/site/*.test.mjs`: 44/44 pass (including
  all-39-guides overlay completeness and script-string coverage in both
  languages).
- `node tools/site/check-tool-guide-videos.mjs`: pass (39 tools, 204 videos).
- `node site/check-csp-browser.mjs`: pass across all 156 HTML pages in Edge
  (0 page errors, 0 CSP violations on normal pages; injected inline script and
  unapproved fetch blocked).
- `npx playwright test e2e/site-guides.pw.ts` (`ui/`): 10/10 pass in Edge, plus
  an Edge bounding-box sweep across all 78 `fr/tools/*.html` and
  `zh-hans/tools/*.html` diagrams (0 clipped or overlapping SVG labels, 0 page
  errors).
- Edge render & switcher check (`http://127.0.0.1:4187`, server stopped after):
  all 12 top-level pages + 5 guide pages checked in `en`, `fr` and `zh-hans` at
  1280, 800 and 360 px (plus open mobile menu at 800 and 360 px) with 0
  horizontal overflow and 0 page errors; `#themes` and `#languages` galleries
  clicked through in all 3 locales at 1280 and 360 px with 0.0 px height change;
  language switcher round-trip (`en` -> `fr` -> `zh-hans` -> `en`) verified on
  all 52 pages; `tools.html` renders all 39 catalog cards in each language.
- Stock Firefox render & gallery check (`http://127.0.0.1:4187` over WebDriver
  BiDi, 1280 and 360 px): `index`, `download`, `tools`, `manual`, `tools/index`,
  `tools/gate` and `tools/soundboard` in `en`, `fr` and `zh-hans` have 0
  horizontal overflow, interactive `#themes` gallery button click updates
  `aria-pressed` with 0.0 px height change.
- Stock Firefox guide-audio sweep (`tools/site/firefox-guide-audio.mjs`):
  sequential runs on `site/tools/`, `site/fr/tools/` and `site/zh-hans/tools/`
  passed for all 29 audible guides in each language (`spectralGate` hit a pause
  window once when three Firefox instances contended on port 9334, then passed
  cleanly in English, French and Simplified Chinese when run one instance at a
  time).
- `npm --prefix ui run format:check`, `lint`, `typecheck:all` and
  `tests/acceptance/docs.ps1` (346 Markdown files, 2027 local links): pass.
- Open gates / limitations: French and Simplified Chinese copy has not been
  reviewed by a native speaker (owner gate G1); guide videos show the English
  app (stated on translated Videos tabs) and GitHub release notes remain English
  (stated on translated Releases pages); merging waits for owner PR approval and
  publication of 0.0.34 (gate G2).

### Defect found in owner local testing (2026-11-29)

- **Symptom (owner):** on a wide screen the last top-menu entry, "Manual", slid
  under the Download button.
- **Reproduction:** header wrap is capped at 1160 px, but `nav` used
  `gap:clamp(12px,1.3vw,22px)`, which grew with the viewport. Measured overlap
  between the last link and Download: 1 px at 1440, 20 px at 1600, 31 px at 1920
  (English; French and Chinese had room). The earlier "no horizontal page
  scroll" check missed it because the spill stayed inside the page margin.
- **Fix:** cap the nav gap (`clamp(10px,1.3vw,12px)`), stop the flex row from
  compressing the nav (`flex:0 1 auto` on `nav`, `flex:0 0 auto` on links) in
  `site/assets/site.css`. Measured result at 1181–1920 px: nav ends 24–84 px
  left of Download, zero nav self-overflow, in all three languages.
- **Regression test:** `ui/e2e/site-header.pw.ts` asserts, for en/fr/zh-Hans at
  1181, 1200, 1280, 1366, 1440, 1600, 1920 and 2560 px, that the nav is inline,
  fits its box, ends left of Download, and adds no page scrollbar; and at 1180,
  1024, 800, 620 and 360 px that it folds into the menu button, opens stacked
  with all 11 entries, and closes. Verified it fails on the old CSS (nav
  self-overflow) and passes on the fix.
- **Checks after the fix:** `ui/e2e/site-header.pw.ts` pass; `ui/e2e/site-guides.pw.ts`
  unaffected; `node site/check-csp-browser.mjs` pass (156 pages);
  `npm --prefix ui run format:check`, `lint`, `typecheck:all` clean. I could not
  view the captured header screenshots myself (no image input), so the visual
  confirmation rests on the measured gaps, not a personal look.

### Security scan findings fixed (2026-11-30)

- CodeQL flagged four findings in the new `site/check-i18n.mjs`: double entity
  unescaping and three "incomplete multi-character sanitization" reports where
  comments and `script`/`style` contents were removed with `String.replace`.
  Fixed in `99f5c3a5f` by replacing that markup munging with a small structural
  scanner (walk start tags; skip comments and raw-text element contents by
  position; honour quoted attribute values) and a single-pass entity decoder.
  Behavior is unchanged: `check-i18n.test.mjs` 9/9, `check-i18n.mjs --strict`
  104/104, and a deliberately injected English sentence is still reported.

## Next action

All local tasks (1, 2, 2b, 3, 4 and 5) are complete on `feat/site-i18n-screenshots`.
Wait for owner approval before opening a PR, and merge only after 0.0.34 is
published (gate G2); keep native-speaker review of French and Simplified Chinese
copy open as gate G1.

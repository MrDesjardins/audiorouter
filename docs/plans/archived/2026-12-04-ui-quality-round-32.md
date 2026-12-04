# UI quality Round 32 — grading and plan to 9/10 (2026-11-28)

> Archived 2026-12-04. Browser repairs merged in #211; Round 33 supersedes this review as a software baseline. Independent human grading remains open.
> See [current priorities](../active/current.md) and
> [remaining human gates](../active/human-gated-tasks.md). The original record
> below is historical; its old next actions do not authorize new work.

## Objective and authority

Owner request (2026-11-28): "Do a full UI/UX grading with all the categories we had in
the past. Let's aim for 9/10. Do the planning first, then we will act with another model."

This file holds the grading (done) and the plan (not started). A different model carries
out the plan. Everything it needs is here. Authorized: the agent tasks in
[Ordered tasks](#ordered-tasks-agent). Not authorized: a PR, a merge, a release, a driver
change, F2 (the owner skipped it on 2026-11-27) or the keyboard connection dialog
(A16, leave as it is). Scores are this agent's grades. A 10 still needs I3, a reviewer who did
not build the UI ([human-gated tasks](../active/human-gated-tasks.md#i3-independent-ui-reviewer)).

Requirements: M05/M08; UI-02/03/04/05/08/09/11/12/17/19/28/36; L10N-04/07; WCAG 2.2 AA
1.4.3, 1.4.11, 2.4.7, 2.5.8. Rubric, scoring rules and category definitions are unchanged from
[the UI quality review](2026-11-24-ui-quality-review.md#scoring-criteria-defined-before-baseline-evaluation):
9 = professional, coherent and verified across the matrix (three themes, 1440×1000,
1280×720, narrow and 200 %). Unknown evidence is pending, never a pass. An average cannot
hide a category below 9.

## Evidence for this round

- Absolute paths, because neither may be in another worktree. This plan is uncommitted, and
  `target/` is gitignored:
  - `C:\code\audiorouter\docs\plans\active\ui-quality-round-32.md`
  - `C:\code\audiorouter\target\ui-quality-review\round-32-baseline\`
  - `C:\code\audiorouter\target\ui-quality-review\round-32-extra\`

  Copy the plan into the working branch.
- Head: `fix/recorder-recovery-and-comparison` at `f9fae8765` (UI 0.0.33). That commit is
  already on `origin/main` (`git branch -r --contains f9fae8765`), so the graded code is the
  code the plan starts from. The working tree
  also held another session's uncommitted light-canvas change (`ui/src/styles.css`,
  `ui/e2e/canvas-background.pw.ts`). The light screenshots include it.
- Windows 11, Edge through Playwright, the route harness (simulated backend). No shell, no
  real devices, no owner data. The owner's AudioRouter (PID 18028) was running and was not
  touched. Nothing was built.
- Audit run, 31 specs, three themes. Result: **340 passed, 1 skipped**. The skip is the opt-in
  Chinese screenshot collector (`chinese-ui-audit.pw.ts:57`). Log:
  `target/ui-quality-review/round-32-baseline/audit-run.log`. Command, from `ui/`:

  ```
  $env:UI_REVIEW_PHASE="round-32-baseline"; npx playwright test --config=playwright.config.ts --workers=2 ui-quality-review.pw.ts text-contrast.pw.ts contrast-states.pw.ts handle-contrast.pw.ts target-size.pw.ts control-targets.pw.ts clipped-text.pw.ts field-names.pw.ts reduced-motion-audit.pw.ts dialog-audits.pw.ts dialog-audits-more.pw.ts dialog-spacing.pw.ts panel-spacing.pw.ts panel-density.pw.ts scaled-layout-matrix.pw.ts narrow-200-percent.pw.ts ui-typography-inventory.pw.ts icon-set.pw.ts button-states.pw.ts svg-text-floor.pw.ts tab-structure.pw.ts keyboard-help.pw.ts navigation-shortcuts.pw.ts drag-cancel.pw.ts keyboard-placement.pw.ts device-loss-message.pw.ts text-field-feedback.pw.ts number-field-invalid.pw.ts ui-whole-interface.pw.ts ui-language-zoom.pw.ts chinese-ui-audit.pw.ts
  ```

- Screenshots: `target/ui-quality-review/round-32-baseline/` (review captures, every tab,
  1440 and 1280, three themes) and `target/ui-quality-review/round-32-extra/` (every Settings
  page, goal picker, keyboard shortcuts, canvas menus, Status views, after Play, 900×640;
  three themes). A temporary spec made the second set and was then deleted.
  - Don't use `*-command-search.png`, `*-node-menu.png` or `*-goal-picker.png`. The temporary
    spec clicked the middle of the canvas, which lands on the Voice gain slider. That set the
    gain to −25 dB and marked the route Unsaved.
  - The light "Paste tool" menu covers a card title only because the menu opens at the pointer.
    It is not a finding.
- The 13 low-contrast candidates in `*-contrast-candidates.json` are the Play and "0 dB"
  buttons. The rough checker can't composite their gradient backgrounds, so they are false
  alarms. `text-contrast.pw.ts`, which judges gradients at their worst stop, passed.
- Harness-only states are not findings: "In-memory storage" under Readiness, privacy mute
  being on, and the three-goal list (the harness does not serve "Mic to Discord").

## Scores

The starting point is Round 28's 117/140. A category rises only when new evidence closes the
gap recorded for it. A new defect lowers a category only when it breaks what that category's 9
was given for:
- Consistency's 9 rested on one coherent system (shared rules, one type scale, shared state
  treatments), and R32-07, R32-08 and R32-09 break exactly that.
- Typography's 9 rested on readable sizes at Windows scaling. R32-08's sizes (11–16 px) are
  readable, so it stays.
- Menus' 9 rested on keyboard behaviour of lists and the tray. R32-12 is thin content, not
  broken behaviour, so Menus also stays.

| # | Category | R28 | Now | Why | What still keeps it from 9 |
|---|----------|-----|-----|-----|---------------------------|
| 1 | Contrast | 8 | **9** | Round 29 closed the recorded gap in all three themes: text over translucent layers, field edges and icon glyphs at 3:1, focus rings reached by real Tab presses, hover states (`contrast-states.pw.ts`). All passed again today. | Keep it: R32-15, the browser's own focus ring on summaries and scrolling regions |
| 2 | Typography/size | 9 | 9 | Unchanged: Windows 150 %/200 % on the packaged 0.0.32 (Round 30); type inventory and scaled matrix passed today | Hold it: R32-08 sizes outside the scale; F3 on the current build |
| 3 | Clarity | 8 | 8 | "Mic to Discord" goal added (Round 30) | R32-05, developer words on everyday screens (Plug-ins under *Audio setup*, Recording tab); R32-12 thin canvas menus; no first-time user has tried it (I1) |
| 4 | Consistency | 9 | **8** | New evidence reopens it | R32-07 repeated headings, R32-08 five dialog/tour/palette rules with fixed px sizes, R32-09 On/Off words 145–975 px from their switch, `!important` up from 49 (Round 24) to 55 |
| 5 | Spacing/alignment | 8 | 8 | Round 29 audited the connection, plug-in and confirmation dialogs (its recorded gap); the panel/dialog spacing port is on main | R32-01 buttons overlapping in error messages, R32-06 cut-off select text, R32-16 a notification over Properties at 900×640, R32-11 Settings fields ~1000 px wide |
| 6 | Navigation | 9 | 9 | Narrator and Tab order on packaged 0.0.32 (Round 30) | Hold it: F4 on the current build |
| 7 | Errors/recovery | 8 | 8 | Lost-device message passed attended (2026-11-08) and in the browser (Round 31) | **R32-01: Copy error can't be clicked when the message also has an action**; R32-03 raw error text in three places; R32-04 plug-in path fields; F1 not repeated on the current build |
| 8 | Inputs | 8 | 8 | Round 29 inventory of text-field feedback; out-of-range bubble passed attended (2026-11-08) | R32-06 cut-off select text, R32-04 plug-in paths, theme hex fields and shortcut capture not in the inventory |
| 9 | Buttons | 8 | 8 | Round 29 checked pressed states and dialog targets | R32-01 one button covering another, R32-14 canvas card buttons 21 px at the fitted zoom |
| 10 | Loading/progress | 8 | 8 | slow-save/scan/lifecycle/import specs exist | R32-13: the slow-action matrix covers only those four actions |
| 11 | Menus/dropdowns | 9 | 9 | Unchanged (physical keys on 2026-11-07, tray) | Hold it: R32-12 one-item canvas menus; F2 skipped by the owner, so a native-popup Escape stays unconfirmed |
| 12 | Icons | 9 | 9 | Unchanged; `icon-set.pw.ts` passed | — |
| 13 | Drag/drop | 8 | **9** | Round 28's gap (no native try) closed by the owner on 2026-11-08: Enter, arrows, Escape fixed and confirmed on a rebuilt exe; `drag-cancel` and `keyboard-placement` passed today | Carried forward from an older exe that predates `@xyflow/react` 13. Confirm with G-DM below |
| 14 | Motion | 8 | **9** | Round 28's gap (no attended live-route check) closed on 2026-11-08: connection lights follow Windows Animation effects; `reduced-motion-audit` passed today | Same carry-forward caveat; G-DM |

**Total 119/140:** seven categories at 9 and seven at 8. Contrast, Drag/drop and Motion rose;
Consistency fell. For 9 in every category, seven categories must rise (3, 4, 5, 7, 8, 9, 10),
without losing any of the seven current 9s.

## Findings

Each finding names the categories it affects. "Agent" means a model can fix it here; owner
steps are under [Owner gates](#owner-gates).

- **R32-01 — Copy error is hidden under the action button (Errors, Buttons, Spacing). Agent.**
  - Reproduce: route harness, press Play with no output chosen. The red "No audio started…"
    message also offers "Go to Headphones".
  - Cause:
    - `CopyErrorButton` renders a `<span class="copy-error">`.
    - The grid rule `.global-action-message > button:not(.global-action-message-dismiss)`
      (`styles.css` ~6431) places only buttons, so the span auto-places into the 1.25 rem icon
      column (measured 20 px wide).
    - Its 96 px button then runs under "Go to Headphones". Hit test: the centre of Copy error
      lands on "Go to Headphones".
  - Copy error also inherits `pointer-events: none` from `.global-action-message.is-error`
    (`styles.css` ~4899). Only the action and dismiss buttons switch it back on, so Copy error
    may not respond to the mouse even when nothing covers it.
  - Fix: lay out the message's actions in their own row (column 2 / −1), including
    `.copy-error`. Give every interactive child `pointer-events: auto`. The message must still
    not block the canvas, and nothing may move when it appears (UI-17).
  - Regression, written first:
    - Play with no device in the route harness.
    - For each button in the message, the hit test at its centre returns that button.
    - Clicking Copy error writes the clipboard; clicking the action selects the card.
    - Run in three themes and at 640×690.
- **R32-02 — No audit catches one control covering another (Buttons, Spacing). Agent.**
  340 audits passed with R32-01 present. Add a generated audit to `ui-audits.ts`:
  - For every visible, enabled control on the `audit-pages.ts` pages and in each message
    state, the hit test at its centre returns the control or one of its descendants.
  - Message states: error with an action, warning, "older edits" with two actions, OBS
    problem card.
  - Include a negative control (an injected overlapping element must fail) and a minimum count
    of judged elements.
- **R32-03 — Raw error text reaches the screen (Errors). Agent.**
  - `AdvancedEqEditor.tsx:181` `setResponseError(String(error))`.
  - `ObsCard.tsx:27` `errorText()`; check every use.
  - `PluginPanels.tsx:346` builds `${folder}: ${text}` from `error.message`.
  - Route each through `formatUiError` / `uiError` (`backend.ts:135`), keeping the folder name
    as the affected object.
  - Unit tests: an RPC-shaped error and a raw `Error("invalidRoot …")` render a plain localized
    sentence, never the code.
- **R32-04 — Plug-in path fields give no feedback of their own (Errors, Inputs). Agent;
  needs a build.**
  - Round 29 finding: the directory and path fields on Settings → Plug-ins and in the plug-in
    picker have no `aria-invalid`/`aria-describedby`. Errors arrive in a separate area.
  - Apply the `text-field-feedback.pw.ts` pattern: reserved reason slot, field marked invalid,
    nothing moves.
  - The refusal needs a real backend (`e2e_backend` example), and the owner's app is running:
    **ask before `cargo build`** (see [Constraints](#constraints-for-the-executing-model)).
- **R32-05 — Developer words on everyday screens (Clarity; Round 24's N5, still open).
  Agent.**
  - Settings → Plug-ins sits under *Audio setup*, yet it reads:
    - "Absolute plugin directory" and "Absolute plugin path";
    - `g3Plug.scanNote`: "The explicit pluginScan permission is required by the backend…";
    - "Checking a VST2 shell opens only the selected file in an isolated worker";
    - a count badge "0" with no label (`PluginPanels.tsx:478`);
    - "Retry scan" next to "Scan directory" when no scan has failed.
  - Recording tab (`RecordingPanels.tsx` 178/227/240): "Recorder ID" (free text, default
    `voice-recording`), "TPDF dither", "Engine frame".
  - Rewrite in plain words, and move expert-only fields under a closed "Advanced" disclosure.
    Read the code to learn what each field does before naming it.
  - Each new key goes into `ui/src/i18n/locales/{en,fr,zh}.json`, then run
    `npm run i18n:generate` and `npm run i18n:check`. Add the new fr/zh rows to the
    [fluent-review queue](../active/evidence/2026-11-24-fluent-review-queue.md).
  - Extend the plain-words test (`plainWords.test.ts` / `settings-plain-words.pw.ts`) to these
    pages so the words cannot return.
- **R32-06 — Closed select text is cut off (Inputs, Spacing). Agent.**
  - Recording → Format shows "WAV 24-bit (bes" at 1440 in all themes; the select is half width.
  - Fix with the stacked, full-width field convention (AGENTS UI conventions), or shorter
    option labels with the detail in help text.
  - New audit: for each visible `<select>`, measure the selected option's text in the computed
    font (canvas `measureText`) and require it to fit the content box minus the arrow.
  - Run on all audit pages, in English, French and Chinese (French strings are longer), three
    themes, with a negative control. `clipped-text` cannot see inside a closed select.
- **R32-07 — The same heading twice (Consistency). Agent.**
  - Appearance shows a page heading "Appearance" and then a card heading "Appearance".
  - Status → Readiness shows the heading "Status" under the Status tab.
  - Remove or rename the repeat. Add an audit check that a page's first section heading does
    not repeat the page or tab name.
- **R32-08 — Font sizes outside the type scale (Consistency, Typography). Agent.**
  - `styles.css`: `.goal-card h3` 16px (~10317), `.command-palette-item small` 12px (~10562),
    `.command-palette-foot` 11px (~10578), `.tour-coach h2` 15px (~10610), `.tour-coach p`
    13px (~10614), plus three more 13px rules.
  - Map them to `--text-*` / `--type-*`.
  - The `.theme-preview-*` miniatures (~8707–8887) are a scaled picture of the app. Exempt them
    by name.
  - Add a unit test that scans `styles.css` and fails on a literal `font-size` outside that
    exemption list.
- **R32-09 — On/Off words far from their switch (Consistency, Clarity). Agent.**
  - `.setting-toggle-state` (`styles.css` ~8055) right-aligns a fixed 6 rem word. At 1440 the
    words end up far from their switches: in Properties, "On" and "Off" each sit about 145 px from
    the Enabled and Bypass switches; in Appearance → Live autosave, "On" is about 975 px from
    its switch.
  - Keep the reserved width (UI-17), but put the word directly after the switch.
  - This changes Enabled/Bypass in every tool's Properties. Check which guide clips show that
    row and refresh them, following the AGENTS website rule (portrait Properties-only
    recording, coverage manifest, Firefox playback check). If that is too large for this
    round, ask the owner before changing the Properties row.
- **R32-10 — `!important` count rose (Consistency). Agent, low priority.**
  It was 49 at Round 24 and is 55 now. Remove the new ones where a selector fix works, aiming
  for ≤ 49. Do not mix this with behaviour changes.
- **R32-11 — Settings fields stretch to ~1000 px (Spacing). Agent; owner may veto.**
  The language select and plug-in path fields span the whole page at 1440. Cap the Settings
  content column, for example `max-inline-size: 48rem`, keeping full-width fields inside it.
  Verify at 1440, 1280 and 640.
- **R32-12 — Canvas menus have one item (Menus, Clarity). Agent.**
  - Right-clicking a card shows only "Copy tool"; the empty canvas shows only "Paste tool",
    disabled until something has been copied. The code confirms this is the whole list
    (`SessionFlowCanvas.tsx` ~3977–4006, `CanvasContextMenu`).
  - Duplicate (Ctrl+D), Rename (F2), Delete, Select all, Fit (Ctrl+0) and Arrange exist only
    as shortcuts or toolbar buttons.
  - Add Enable/Bypass, Duplicate, Rename and Delete to the card menu, and Paste, Select all, Fit
    and Arrange to the canvas menu. Show each item's shortcut, using the existing actions (UI
    draft operations, no API change).
  - Keyboard: Shift+F10 and the menu key open it, arrows move, Escape returns focus. Extend
    `ui-whole-interface.pw.ts` "connection menus…" and `dialog-audits` to cover the new items.
- **R32-13 — Slow-action matrix is incomplete (Loading). Agent.**
  - Only save, scan, lifecycle and audio import have slow specs.
  - Write one table-driven spec over the route harness, delaying each backend method (the
    `slow-*` specs show how). Each of these actions must show a busy state within 100 ms, keep
    the last good content, refuse a second press, and on failure offer a retry, with nothing
    moving: session New, Duplicate, Rename, Delete, Revert; recorder Create, Start, Stop;
    device refresh; Setup check "Check again"; plug-in Inspect; update check; MCP
    enroll/revoke; API token.
  - Also replace the bare "Loading session file tools…" and "Loading change history…" lines on
    the Session tab with reserved placeholders.
- **R32-14 — Canvas card buttons are 21 px at the fitted zoom (Buttons). Agent.**
  - Delete, Pause, Remove and Add processor are 28 CSS px, but React Flow scales them to 21 px
    at the default fit.
  - Give each a hit area of at least 24 px at the minimum fit zoom (for example a transparent
    `::before` scaled by the inverse zoom) without changing how they look.
  - Extend `target-size.pw.ts` to a fitted three-card route.
- **R32-15 — Summaries and scrolling regions use the browser's focus ring (Contrast,
  Navigation). Agent.**
  - Give `summary:focus-visible` and focusable scrolling regions the app's `--focus-ring`, inset
    so that whole panels don't get ringed.
  - `contrast-states.pw.ts` must then require the app ring there; today it accepts
    `outline-style: auto`.
- **R32-16 — A notification covers Properties in a narrow window (Spacing). Agent.**
  - At 900×640, when Properties stacks under the canvas, the bottom-right message covers the
    top of Properties ("Gain").
  - `ui-whole-interface.pw.ts` "notifications never cover the Properties panel" only runs at
    the default size. Run it at 900×640 and 640×690 too, then fix the anchoring (keep the
    message inside the canvas region).
- **Owner question, not scheduled:** a single click on a canvas card's slider track jumps the
  value (a stray click set Voice gain from 0 to −25 dB). On a playing route, a stray click could
  jump the level by tens of dB. Should a track click step the value rather than jump to the
  pointer?

## Ordered tasks (agent)

Work on a new branch from `origin/main` (not `fix/recorder-recovery-and-comparison`). Commit
by named paths only. For each task, first write the regression and watch it fail, then fix,
then typecheck at once.

1. R32-01 regression, then fix; then R32-02, the generic hit-test audit. Run the audit over the
   whole app and fix anything else it finds. Expected gain: Errors, Buttons, Spacing.
2. R32-03 raw errors, then R32-06 select fit (fix and audit). Errors and Inputs.
3. R32-05 plain words, with i18n in three languages. Clarity.
4. R32-07, R32-08, R32-09 (check the guide-clip impact before changing Properties) and R32-10.
   Consistency back to 9.
5. R32-16, R32-11 and R32-14. Spacing and Buttons.
6. R32-15. Keeps Contrast and Navigation at 9.
7. R32-13, the slow-action matrix. Loading.
8. R32-12, the canvas menus. Menus and Clarity.
9. R32-04, plug-in path feedback. Needs the `e2e_backend` build: ask the owner first.
10. Re-grade:
    - Run the Round 32 command above, plus every new or changed spec, the full non-backend
      `e2e/*.pw.ts` set, and the real-backend set if the build was allowed.
    - Then `npm test`, `npm run typecheck:all`, `npm run lint`, `npm run format:check`,
      `npm run i18n:check`, and `node tools/docs/validate.mjs` from the repository root.
    - Retake the screenshots under `target/ui-quality-review/round-33/`, three themes, at 1440,
      1280, 900×640 and 640×360 (200 %), in English plus one French pass.
    - Add a Round 33 table to this file. Raise a score only where its gap closed.
11. Report the branch, the commit, the results and what was not run. Wait for PR approval.

## Owner gates

Each takes minutes on the locally qualified 0.0.33 candidate, or on a fresh build that
includes the tasks above. Use a disposable profile; the launch steps are in the
[attended gates preparation](../active/evidence/2026-11-27-attended-ui-gates-preparation.md).

| Gate | Needed for | What |
|------|------------|------|
| G-DM | Drag/drop 9, Motion 9 (carried forward) | Tools → Enter on Compressor → arrow keys → Escape returns to the tool; then Windows Animation effects off and on with a route playing |
| F1 | Errors/recovery 9 | Unplug and replug while playing on the current build ([F1](../active/human-gated-tasks.md#f1-device-unplugged-while-playing-and-sleep)) |
| F3, F4 | Keeping Typography 9 and Navigation 9 on the current build | Windows 150/200 % and narrow 200 %; Narrator on the main screens ([F3](../active/human-gated-tasks.md#f3-windows-scaling-150-200-and-a-narrow-200-window), [F4](../active/human-gated-tasks.md#f4-narrator)) |
| I1 | Clarity 9 (agent fixes alone make it a provisional 9) | Five first-time users, per [the study script](../active/evidence/2026-11-24-ui-quality-participant-study.md) |
| I3 | Any 10, and confirming the 9s | Independent reviewer scores this rubric |

F2 is not scheduled, by owner decision. The keyboard connection dialog stays as it is (A16).

## Validation matrix

| Check | Where | Proves |
|-------|-------|--------|
| New hit-test audit with its negative control | all audit pages and message states, three themes | R32-01/02, Buttons, Spacing |
| Select-fit audit, en/fr/zh | all audit pages | R32-06 |
| Plain-words test extension | Plug-ins, Recording | R32-05 |
| Type-scale CSS unit test | `styles.css` | R32-08 |
| Slow-action matrix spec | route harness | R32-13, Loading |
| Existing 31-spec run + full non-backend e2e | Edge, Windows | no regressions |
| Firefox guide playback (if R32-09 touches clips) | site | AGENTS website rule |
| Owner gates | real shell | categories marked above |

## Constraints for the executing model

- Read `AGENTS.md` (UI conventions, formatting, Validated lessons) and this file first.
- **Don't mix in another session's uncommitted work.**
  - The main checkout holds another session's uncommitted light-canvas change in
    `ui/src/styles.css`, plus `ui/e2e/canvas-background.pw.ts`.
  - R32-01, 08, 09, 11 and 15 edit `styles.css` too, and staging the file by name would take
    that hunk along.
  - Work in a separate worktree from `origin/main` (remove it later with the cleanup script,
    never with `git worktree remove`), or wait until that change is committed.
  - If you must work in the main checkout, stage with `git add -p` and never stage the canvas
    hunk or that spec.
  - Before fixing R32-01, 05 and 06, reproduce each on your actual base.
- **The owner's AudioRouter is running.**
  - Ask before any `cargo build`, including `e2e_backend`; compiles starve live audio.
  - Never start a second desktop shell.
  - Browser runs against the route harness are fine.
- UI-17: nothing may move when values or messages change. Reserve slots.
- Check every visual change in dark, light and high contrast, using screenshots, not only
  jsdom.
- Fields use the global field style; never restyle per panel. Captions sit above full-width
  fields.
- Every defect gets a regression test that fails without the fix, in the same commit.
- Wording goes into all three catalogs, then `i18n:check`, then the fluent-review queue.
- Run `npm --prefix ui run format` and `npm --prefix ui run lint` (`--max-warnings 0`).
  `exhaustive-deps` is an error.
- Browser tests write screenshots to `testInfo.outputPath` or `target/`, never to `docs/`.
- If a change alters a Properties control's look, refresh its guide clips by the AGENTS
  website rule.
- No API, MCP or `NodeKind` change is planned. If one becomes necessary, AUTO-18 applies in
  full.
- No PR without the owner's explicit approval.

## Risks and rollback

- Shared CSS (message grid, toggle row, type tokens) affects every panel. Prefer owning
  selectors and run the whole audit set after each step.
- Moving Recording fields under "Advanced" must not hide anything a current user needs. Keep
  the defaults and the saved behaviour.
- Rollback: revert this branch's commits. No data, schema, audio or device change is involved.

## Next action

Hand this plan to the executing model, starting with task 1 (R32-01 regression, then the fix).
Separately, the owner can run G-DM and F1 on the 0.0.33 candidate at any time; those confirm
three categories without waiting for the code work.

## Round 32 execution record (2026-11-29)

Branch `fix/ui-quality-round-32`, started from `origin/main` (`08dc5da3c`, 0.0.34) in a
separate worktree, so the main checkout's uncommitted `styles.css` change was not touched.

Done, each with a regression or audit:

- **R32-01/02**: message actions moved into their own grid row (`.global-action-message-actions`);
  every interactive child takes pointer events. New `controlsCovered` audit plus
  `round-32-fixes.pw.ts` (three themes) and a negative control. 4 tests pass.
- **R32-03**: `AdvancedEqEditor`, `ObsCard` and `PluginPanels` route errors through
  `formatUiError`; a bare `invalidRoot …` now becomes the localized sentence. Unit tests added.
- **R32-04**: not done. It needs the `e2e_backend` build; the plan says to ask the owner before
  any `cargo build`, and none was run.
- **R32-05**: plain English for Recording (`Recorder ID` → `Recorder name`, `TPDF dither` →
  `Dither`) and Plug-ins (`Plugin folder`/`Plugin file`, rewritten scan note and empty-field
  messages). **fr/zh values still carry the old wording**; they are queued for the fluent
  review (below). Expert fields were not moved under an "Advanced" disclosure.
- **R32-06**: recorder fields stack full width; `clippedSelectText` audit plus an English/French
  test in `round-32-fixes.pw.ts`.
- **R32-07**: the duplicate Appearance heading is now "Language and colors"; the "Status"
  heading under the Status tab is gone. No automated heading audit yet.
- **R32-08**: every literal px `font-size` in `styles.css` now uses a `--text-*`/`--type-*`
  token; `typeScale.test.ts` fails on a new literal.
- **R32-09**: the switch and its On/Off word are grouped (`.setting-toggle-control`), so the word
  sits beside the switch. `BooleanField` in Properties was already fixed on 0.0.34, so no
  Properties guide clip changes are needed for this branch.
- **R32-10**: not done. Removing `!important` needs per-rule visual qualification across three
  themes; it is left as a documented low-priority follow-up (still 55).
- **R32-11**: Settings content capped at `48rem`.
- **R32-12**: card menu now has Copy, Duplicate, Rename, Delete; canvas menu has Paste, Select
  all, Fit, Arrange, with shortcuts; arrows/Home/End/Escape are handled in `CanvasContextMenu`.
- **R32-13**: Session lazy-load fallbacks reserve 6 rem. The full slow-action matrix was not
  written.
- **R32-14**: card Delete keeps a 24 px screen target via a real `clamp()` size tied to
  `--node-zoom` (an overflowing pseudo inflated a card title's scroll width, so it was replaced).
- **R32-15**: `summary`, `a`, `[role=tabpanel]`, `[role=tablist]` and focusable non-control
  regions get an inset app focus ring; `focusRingContrast` no longer accepts `outline-style:
  auto`.
- **R32-16**: below 901 px the notification anchors to the top over the canvas; the
  whole-interface test now runs at 900×640 and 640×690 with a no-overlap check.

Checks run: `npm test` (1216), `npm run typecheck:all`, `npm run lint`,
`npm run format:check`, `npm run i18n:check`, `node tools/docs/validate.mjs`, and Playwright
`round-32-fixes`, `narrow-200-percent` (3/3), `contrast-states` focus-ring tests. The
`contrast-states` hover tests pass in isolation; light timed out once when run after the other
two themes (a flake). `properties-sections` and the goal tests that need `e2e_backend` were not
run because no Rust build was allowed.

Not installed/verified: the owner gates (G-DM, F1, F3, F4, I1, I3) still decide the final 9s.
The fr/zh wording follow-up is in `evidence/2026-11-24-fluent-review-queue.md`.

## PR #211 browser CI repair

The Windows Edge run at `5483fe397` failed eight tests in shards 1 and 3.
The quality gate reported the shard failures. Repair the Status smoke
locator (UI-19, R32-07), restore collision-aware notification placement
(UI-17, R32-16), and keep card measurements stable through Arrange and Undo
(UI-02/UI-11, R32-14). Re-run the failing tests and the related placement,
target-size and visual checks on Windows Edge. The browser fixtures do not
require live audio or a desktop shell. Roll back by reverting the CI repair
commit.

- The Readiness heading remains reachable from Status. The smoke test now
  follows that heading. Notifications retain the bottom corner when clear,
  and use the space below the measured top bar when they would cover the
  tabs or when there is room above Properties.
- Delete buttons use a constant 40 CSS px box, which preserves the fitted
  hit target at 60% zoom and removes zoom-dependent card heights. The
  three-theme regression measures the fitted target and icon alignment.
- Windows Edge, compiled fixtures (`playwright.ci.config.ts`): 28 passes
  across two runs of the 14 affected scenarios. The subsequent notification
  fixture revision passed all four cases three times, with retries disabled.
  Local results and screenshots are under `target/pr211-compiled-results`
  and `target/pr211-final-notification-results`. Vitest passed all 1,216
  tests. Typecheck, lint, format and docs checks passed.
- The bundled asset guards passed. The fixture build reported the existing
  locale chunk-size and dependency module-directive warnings. The browser
  logged React Flow's attribution notice and Node's competing color options
  notice. These have no bearing on the three failing checks. Their GitHub
  annotations reported only exit code 1.
- Next action: verify the hosted Edge shards and Quality gate on the repair
  commit. Local coverage used browser fixtures and did not run the full
  hosted matrix, a packaged app or attended hardware checks.

The hosted run for `73f5877bd` passed all four Edge shards and the required
Quality gate. PR #211 merged into `main` at `f13899355`. The saved local plan
matched the first 346 lines of this file, and the committed copy also includes
the execution and CI records. Continue with [Round 33](2026-12-04-ui-quality-round-33.md).

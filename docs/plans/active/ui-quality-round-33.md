# UI quality Round 33

## Objective and scope

Re-grade all fourteen categories from [Round 32](ui-quality-round-32.md#scores)
on AudioRouter 0.0.34, `main` at `f13899355`, and identify the work needed to
reach 9 in each category. Use the existing
[scoring criteria](../archived/2026-11-24-ui-quality-review.md#scoring-criteria-defined-before-baseline-evaluation).
This round records findings and acceptance checks. The running desktop app and
its routes are outside the browser fixture. The review changes only documentation.

Requirements: M05, UI-02/03/04/05/08/09/11/12/17/19/28/36, L10N-04/07.
Windows Edge exercises browser interactions with isolated route fixtures.
Windows DPI, Narrator, live recovery and a first-use study require the respective
[attended checks](human-gated-tasks.md).

## Reproduced findings

- **R33-01 — French Properties badge overflows.** Select the Microphone card
  with a missing device and open Properties in French. In dark, light and
  high contrast at 1440×1000 and 720×500, “Aucun périphérique” measured 141.9
  CSS px inside a 120 px badge and ran 30.9 px past the right border.
  This reproduces the earlier [attended F3 failure](evidence/2026-11-28-attended-ui-gates.md#f3-windows-scaling---fail)
  in a browser fixture. Keep the badge slot stable and verify every status
  label fits in English, French and Simplified Chinese, at normal and narrow
  sizes. Repeat F3 in the rebuilt native shell (UI-12, UI-17, L10N-07).
- **R33-02 — Delete targets shrink in a narrow fit.** On the three-card demo
  route at 640×690, the Delete targets measured 21.6 CSS px on open and
  23.1 px after Fit. Fit at 720, 900 and 1440 measured 26.3, 33.6 and 38.6 px.
  Cover initial fit and explicit Fit at 640 px in all three themes. Preserve
  stable card geometry during Arrange/Undo and verify the actual pointer
  target or an equivalent accessible control (UI-02/UI-11).
- **R33-03 — Plug-ins field errors are disconnected from the fields.** In
  Settings → Plug-ins at 900×640, submit the empty folder with Scan directory
  and the empty file with Inspect path. Both messages are visible and tell
  the user what to choose. Both inputs lack `aria-invalid` and
  `aria-describedby` after rejection. This confirms the client-side portion
  of R32-04. A backend-returned path refusal still needs its own regression
  (UI-11/UI-17).
- **R33-04 — The Plug-ins permission note describes the wrong prompt.**
  The English note says Windows asks before AudioRouter reads a folder.
  Scan directory calls the local `plugins.scan` method directly through
  the desktop client, which holds the AudioRouter `PluginScan` permission.
  The French and Simplified Chinese notes still expose that internal scope
  by name. Explain which user action reads the folder, and what loading
  the last scan does, in all three languages (UI-19/L10N-07).
- **R33-05 — Properties switches still separate the state word.** On Voice
  gain at 1440×1000, the On and Off words are 115.4 CSS px from the switches
  in dark, light and high contrast. Settings uses the grouped switch style
  added in Round 32. The shared Properties panel still uses its own
  two-column flag layout. Bring each word beside its switch, preserve the
  reserved state slot and check the guide coverage before changing the shared
  controls (UI-11/UI-17/UI-20).

The real route-harness Play failure at 900×640 exposed both Copy error and Go
to Headphones. In all three themes, a pointer click copied text to the
clipboard and a separate click selected Headphones. This exercises R32-01
through the real UI in addition to the injected overlap tests.

The rendered Recording format select fit the WAV 24-bit option in English,
French and Simplified Chinese in all three themes at 720×500. The longest
label measured 159.5 CSS px against a conservative 548 px content budget.
This closes the measured R32-06 case on the real control.

The card menu opened on Shift+F10 and the Menu key in Edge. Starting from a
pointer-opened menu, Down moved focus from Copy to Duplicate and Escape
returned it to the card. All three themes passed. I1 and Windows-native
interaction evidence remain separate.

## Evidence locations

- `target/round-33-edge.log` records the original 31-spec Round 32 matrix
  plus the Round 32 repairs, quit/notification checks and smart layout.
  It ran through `playwright.config.ts` with one worker on Windows Edge.
  `UI_REVIEW_PHASE=round-33-main` writes captures under
  `target/ui-quality-review/round-33-main/`. Result: **360 passed, 1 skipped**
  in 13.4 minutes. The skip was the opt-in Simplified Chinese screenshot
  collector. Narrow Simplified Chinese layout tests and the targeted
  Recording check still ran.
- `target/round-33-supplemental.log` records the compiled Edge fixture run
  for slow save, scan, lifecycle and audio import, Settings terminology,
  canvas Delete alignment and canvas clipboard behavior. Eighteen checks
  passed on that run. The clipboard fixture mismatch was resolved below.
- The first clipboard run used the older local `e2e_backend.exe` and stopped at
  the disabled New session button. A separate run used the browser fixture
  artifact from GitHub Actions run `46310299376`; the checked-in tree
  at the corresponding PR head and `main` both resolve to `dbd2120e`.
  All 12 real-backend checks passed, including clipboard across sessions,
  Properties for every tool, and synthetic WAV recording. See
  `target/round-33-real-backend.log` and
  `target/round-33-ci-fixtures/results/`.
- The targeted route-harness checks recorded
  `target/round-33-french-pill.json`, `target/round-33-fitted-targets.json`,
  `target/round-33-plugin-fields.json`, `target/round-33-recording-select.json`,
  `target/round-33-error-actions.json`, `target/round-33-menu-keyboard.json`
  and `target/round-33-switches.json`.
  French Properties screenshots are
  `target/round-33-french-<theme>-<width>.png`. The flag screenshots are
  `target/round-33-switches-<theme>.png`. The checks use a fresh browser
  profile per case and wait for canvas readiness.
- Eighteen focused Vitest checks passed for the type scale, notification
  placement, Workbench and Properties status.

## Scorecard

The review retains the Round 32 scale. A carried grade records earlier
attended evidence and still needs confirmation on this build.

1. **Contrast — 9/10.** Text, control edges, glyphs, hover and keyboard focus
   passed the three-theme Edge checks.
2. **Typography/size — 8/10 (was 9).** The type scale and page-level checks
   hold. R33-01 reproduces clipped localized text and keeps F3 open.
3. **Clarity — 8/10.** Recording and Plug-ins terminology improved in English.
   Resolve R33-04, finish the fluent review and run I1 with five first-time users.
4. **Consistency — 8/10.** Round 32 removed duplicate headings and corrected
   the off-scale font sizes. Properties and Settings still place switch
   state words differently (R33-05).
5. **Spacing/alignment — 8/10.** The fixed Recording field, contained messages
   and capped Settings column close the measured Round 32 cases. The
   localized Properties badge still overflows its slot (R33-01).
6. **Navigation — 9/10 carried.** Keyboard focus, shortcuts, tab order and narrow
   navigation passed in Edge. Repeat F4 on this build for native Narrator.
7. **Errors/recovery — 8/10.** Copy and navigation are independently usable in
   the Play error. Close the field-feedback gap (R33-03) and re-run live F1.
8. **Inputs — 8/10.** The rendered format label fits across the three
   catalogs. Plug-ins path validation needs field association, and theme hex
   and shortcut validation need the missing coverage.
9. **Buttons — 8/10.** Workbench controls and ordinary canvas fits passed.
   The narrow canvas still misses the 24 CSS px target (R33-02).
10. **Loading/progress — 8/10.** Slow save, scan, lifecycle and import passed.
    The remaining action matrix is still open.
11. **Menus/dropdowns — 9/10.** The tested route and tool menus fit, their
    keyboard controls restore focus, and clipboard use across sessions
    passed on the matching backend. The owner still excludes F2.
12. **Icons — 9/10.** The icon set and fitted Delete icon centering passed in all
    themes.
13. **Drag/drop — 9/10 carried.** Drag cancel and keyboard placement passed in
    Edge. Repeat G-DM on the current native build.
14. **Motion — 9/10 carried.** Reduced-motion and layout checks passed in Edge.
    Repeat G-DM with Windows Animation effects on and off while playing audio.

The scores add to **118/140**, with three current 9s, three carried 9s and
eight categories at 8. Confirm the carried grades alongside the eight gaps
before calling the all-9 target met.

## Acceptance plan

1. Fix R33-01 and R33-02 with focused regressions on the failing sizes.
   Exercise existing scaled-layout, clipped-text, Arrange/Undo and canvas
   target tests. Follow with F3 on the built shell.
2. Finish R32-04. Associate folder/file rejection with the relevant Plug-ins
   field, keep the entered value and reserve the error slot. Add coverage
   for theme hex and shortcut validation. Exercise the reported rejection
   through the normal entry point with the matching backend fixture.
3. Finish R32-13. Extend the delayed/rejected action matrix to session,
   recorder, device refresh, Setup check, Plug-ins Inspect, updater, MCP
   enrollment/revocation and API token. Assert stable geometry, retained
   content, an immediate busy state, duplicate prevention and a usable retry.
4. Finish the wording, menu and Properties switch follow-ups (R33-04 and
   R33-05). Exercise the shared toggle in all themes and refresh affected
   Properties-only guide clips and their manifest following the repository
   rule. Extend the rendered Recording select check to other options. Review
   the existing [fluent queue](evidence/2026-11-24-fluent-review-queue.md) and use the
   [first-use study](evidence/2026-11-24-ui-quality-participant-study.md)
   before signing off Clarity.
5. On a disposable profile of the repaired build, repeat F1, F3 and F4
   and the G-DM route actions from [Round 32](ui-quality-round-32.md#owner-gates).
   Preserve the owner decision on F2. Record each result against the exact
   build, then use I3 to independently confirm the grades.

Rollback: revert this review's documentation commit. Future fixes should be
reversible independently and require no data migration.

Next action: add the failing badge and narrow-fit regressions from step 1.
The badge repair must preserve the title row across status changes. The
canvas repair must preserve Arrange/Undo geometry even when zoom changes.

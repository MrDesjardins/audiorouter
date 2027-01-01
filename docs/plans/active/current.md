# Active plan — current priorities (2026-12-04)

## Where things stand

### Node placement in #260 (2026-12-29)

M05 UI-02/11/17. Center measured cards added from Tools, preserve the
camera and explicit drops, then clear the outline on card interaction.
Windows on fix/center-new-tools from 879689963 passed UI format, lint,
build and both Edge suites (node-placement and drag-place, 11 tests in
three themes). Vite loader, bundle size, compiler directive and development
attribution notices concern shared tooling and policy outside this change.
Next review the placement PR. Roll back by reverting its commit.

PR #276 follow-up. Nine Edge cases failed because centered cards covered
earlier tools. Use the closest clear position with a 32-unit gap and pan
only for clipping. Rebuilt e2e_backend on Windows and ran the nine failed
cases plus node-placement and drag-place (20/20 passed). The three themes
now check that consecutive additions have disjoint bounds. Next verify CI.

The latest published app-only release is **0.0.38** (prerelease, 2026-12-07,
unsigned and experimental), published at the owner's request.
[Publication and reporter confirmation](../archived/2026-12-09-vst-role-discovery-241.md#0038-release).
The previous release, 0.0.36, is the installed baseline for the in-app update
test. Its exact public MSI passed the signed-in standard-user 0.0.35 -> 0.0.36
upgrade, saved-route retention, visible launch/current-version check and
Defender scan/event checks. This is not full M08 qualification: the exclusion
list, browser/MOTW, second-PC and remaining hardware/human gates were not
closed by that run. [Exact artifact and limits](evidence/2026-12-03-msi-036-qualification.md).

The completed work in #199, #208, #211-213, #225-226 and #228-231 is history,
not a queue to implement again. The former chronological index is preserved
in [December 4 history](../archived/2026-12-04-active-plan-history.md);
[the archive index](../archived/README.md) identifies completed and superseded
execution records. Specifications and evidence stay at their stable paths.

## Current priorities

### 0.0.43 app-only preview — 2026-12-31

Owner asked for a version with the 256-tool limit. M08, NFR-04/06/07/08/12,
DIST-02/05/08. Contents: the route size limit raised to 256 tools and 512
connections ([decision and measurements](graph-limits-2026-12-31.md)). Same
release steps as 0.0.42, plus a large route opened in the built app. Rollback:
keep the 0.0.42 installer and a database backup; older versions refuse routes
above 64 tools. The built app played a 256-tool route. Next: owner approval to
open the pull request.

### 0.0.42 app-only preview — 2026-12-31

Owner asked for the fixes found after 0.0.41 and a new version. UI-37,
L10N-01–08, SEC-13, DIST-02/05/08. Contents: translated file pickers
(`FileField`), release cards that wrap long tokens on the website, and corrected
pairing-encryption text in the network guides and README. The node-limit work on
`feat/raise-graph-limits` is a feature and is not included. Checks on the branch
(Windows, 2026-12-31): UI unit tests 1503,
typecheck, lint, format, i18n check, site tests 33, guide-tool tests 19, site
checks, and the picker, style-audit and site Playwright specs that need no real
backend (one in-app update test timed out in the 4.5-minute audit run and passed
with its file alone, 19/19). `file-field.pw.ts` clicks the drawn button and
checks the fit in six languages. The picker was viewed in dark, light and high
contrast in English, in the narrow Properties panel in Russian and French, and
matches the native control there, so no guide video changes. Not run locally:
any Cargo build or test (the owner's app was running) and the real-backend
Playwright specs, which CI runs. Release steps and rollback as for 0.0.41,
keeping the 0.0.41 installer. Next: owner approval to open the PR.

### 0.0.41 app-only preview — 2026-12-31

Owner asked for a release after merging #277 and will arrange the fluent review
separately, so Russian, Turkish and Polish ship unreviewed. M08, UI-37,
L10N-01–08, DIST-02/05/08, SEC-11. Contents: #276, #277 and `ws` 8.23.4 in the
Stream Deck plugin (the 2026-12-31 scheduled audit failed on it). Bump every
`audiorouter-*` package by name, merge the version PR, tag the merge commit,
build `-AppOnly -PerUserMsi` in a fresh clone, compare digests and the update
feed, run `fresh_install_shell` on the built exe with nothing else running,
check the three new languages in that exe, then publish as a prerelease. No
driver or full M08 claim. Rollback: keep the 0.0.40 installer and the
pre-upgrade database backup; withdraw the feed if necessary. Next: validate the
version branch.

### 0.0.39 app-only preview — 2026-12-27

Owner requested a release after #262. M08, DIST-02/05/08, SEC-11, NFR-06.
Base `913aa369b`; align app versions, verify locked builds, contracts, UI,
release tooling and [notes](../../operations/release-notes.md). Obtain PR
approval, then require green checks and a merged version commit before tagging.
Prepare a clean `v0.0.39` app-only per-user MSI draft with signed update feed.
Compare asset digests, run fresh-profile smoke with no other shell running,
and record evidence before publication approval. No driver or full M08 claim.
Rollback: retain 0.0.38 and the pre-upgrade database backup; withdraw the
new feed if necessary. Next: validate the version branch.

### 0.0.40 app-only preview — 2026-12-28

Owner approved after #270 (10 Hz refresh and light budget on large routes, from the
reporter's video). M08, DIST-02/05/08, SEC-11, NFR-06/08. 0.0.39 was tagged
(`v0.0.39`) but never built or published; 0.0.40 carries its changes. Bump every
`audiorouter-*` package by name, merge the version PR, tag the merge commit, build
`-AppOnly -PerUserMsi` in a fresh clone, compare digests and the update feed, run
`fresh_install_shell` on the built exe with nothing else running, then publish as a
prerelease. No driver or full M08 claim. Rollback: keep the 0.0.38 installer and the
pre-upgrade database backup; withdraw the feed if necessary. Next: validate the
version branch.

### Issue #260 — WebView2 memory and CPU (2026-12-27)

M05/M08, NFR-06/08/11 and UI-10/12/15/17. [Measurements and regression checks](evidence/2026-12-27-webview-260.md).
Reduce meter and edge allocations, suspend hidden display polling, reconcile
state on restore and exercise the packaged renderer nightly. The short
Windows run passed, including clean release, draft restore and injected hangs.
Next: check hosted measurements and seek longer real-route confirmation;
the reported OOM was not reproduced. Rollback: revert the scoped UI, shell
and monitor changes together.

PR #262, CI run 52200071589: the older-draft recovery test timed out
switching back to Main. The picker changes before draft adoption, so wait
for the editor heading on both routes before continuing. Retain the picker,
recovery and no-deletion assertions. Windows: 20 session-selection tests,
all 1,347 UI tests, format check, lint and build passed. Hosted gate passed
on `d7593d054`. Resync with #263: retain both cached live labels and the
connection menu positioning. Merged `179ca4538`: 1,368 unit tests, lint,
format, typecheck and docs passed. Edge timed out on first card visibility
alongside Vitest; running separately with CI settings and retries disabled,
all 19 bundled canvas and renderer cases passed (60.7 MiB/5 s visible,
1.8 MiB/2 s hidden).

### Issue #258 — controllers and canvas (2026-12-27)

M05/M07: UI-02/03/11/12/15/16/17/36, AUTO-05/18, HTTP-01/03/04/06.
Starting at `e8f840d58` on Windows. First trace the plugin through the HTTP
dispatcher and regress stopped → playing → stopped. Add native signed dial
steps and a reusable local action for Macro Deck 3, Touch Portal and OpenDeck
with setup instructions. Use the existing grant and keep secrets out of macro
arguments. Then lay out each group as a measured unit, preserve member offsets
and undo, add a remembered presentation-only bend choice, and fix wheel
scrolling over the insertion picker. Keep controls aligned with visible paths.

Verify with plugin tests, typecheck and SDK validation, isolated local macro
requests, affected backend dispatch tests, UI unit tests, build, lint and
three-theme Edge interactions, docs checks and independent diff review.
Real hardware, installed macro hosts and live audio require separate evidence.
Rollback: remove macro bindings, restore the previous plugin and revert the
scoped editor/adapter edits.

Windows results: the old key repeated Stop on a stale summary. The new key
uses `sessions.togglePlay`; the new real HTTP regression then failed on
restart (400, native worker already attached). `simple_play` now releases
the target's stopped endpoint or multi-input worker and fanout before
preparing saved bindings. `cargo test --locked --manifest-path src-tauri/Cargo.toml
stream_deck_can_play_stop_and_restart_over_http` passed on the generated
tone/recorder fixture, as did `cargo test -p audiorouter-control --lib --locked`
(558 passed, 33 ignored), both fmt checks, control and shell Clippy with
`--all-targets --all-features -- -D warnings` and contracts `check:drift`.
`npm --prefix tools/streamdeck test` passed 38 tests, including dial bursts
and reconnect. `node --test tools/macros/macros.test.mjs` passed with
Windows PowerShell, isolated DPAPI storage and a loopback test listener.
[Macro instructions](../../operations/macro-buttons.md). All six shell HTTP
contract tests passed. `npm --prefix tools/streamdeck run pack` built and
validated 0.2.0.0. Rollup strips two Zod comment annotations and reports a
Zod internal cycle; retained because neither affects bundling or validation.
`cargo test --manifest-path src-tauri/Cargo.toml --locked windows_macro_buttons_reach_the_backend -- --ignored`
also passed. The Windows script connected to a disposable real API and backend,
changed privacy mute, a saved tone level and a node flag, and played, stopped
and restarted the fixture. Setup used an ephemeral token over stdin. Shell
Clippy and formatting rechecked.

First review: confirmed the endpoint detacher requires fan-out first. Reordered
it and extended the guarded lifecycle test (unrun: exact live endpoint IDs
required). A 403 on toggle now checks live state and permits only a Stop
fallback. The real consent-withdrawal test and all 559 non-ignored control
tests passed. Dial writes now wait for 250 ms of quiet, restrict the picker
to continuous settings with numeric defaults, and use revision-checked graph
plan/commit. A real HTTP interleaved desktop edit produced the expected 409
without overwrite. All 42 plugin tests and pack passed. The isolated macro
test now runs in Windows CI; `node --test tools/quality/policy.test.mjs`
passed 71 tests. Both formatting and affected Clippy checks passed again.

Initial UI checks: 1,357 unit tests, lint, format, both typechecks, i18n,
production build and 9 Edge cases (`ui/e2e/issue-258-canvas.pw.ts`) passed.
Screenshots in `%TEMP%\audiorouter-playwright-results` checked by geometry
and pixel comparisons only; direct image review unavailable. Vite runner
deprecation, large chunks and react-compiler-runtime directive advisory
retained pending separate build tooling work. The React Flow attribution
notice in the development harness concerns the existing app-wide display
policy; defer that policy decision to the owner.

Both reviews finished. First-round canvas fixes recenter oversized layouts
or retain original positions, preserve elbow tangents and track the menu
anchor. After round two, clamp the menu even when its trigger leaves view,
use measured dimensions for reverse elbow clearance, omit parameter families
from dials, and extend the 403 Stop fallback to macros. Superseding the
whole-session dial plan above, `nodes.set` now accepts optional `baseRevision`
in REST, TypeScript and MCP `change_settings`, so desktop-only paths on other
nodes are never sent back. Deploy plugin and backend together. The first
contract suite caught the missing stale-revision scenario; added it to the
shared cases. No further independent review after these repairs.

Final Windows evidence: `cargo test -q --locked -p audiorouter-control -p audiorouter-cli --lib`
559 + 75 passed (33 + 1 ignored); shell `http_api::contract_tests` 7 passed
and its ignored Windows macro test passed separately. Workspace/shell Clippy
with all targets/features and warnings denied passed. Plugin 42 tests and
pack, isolated macro tests (including denied toggle), contract drift and
`node site/generate-catalogs.mjs --api-only` passed. UI lint, build, 27
focused geometry/layout tests and `npx playwright test e2e/issue-258-canvas.pw.ts
--config=playwright.config.ts` from `ui/` passed (9/9, including moving the
trigger offscreen and inserting Pitch after scrolling). Next: attended
Stream Deck +, macro hosts, physical fan-out and visual checks. Concurrent
issue #260 edits were excluded in an isolated checkout based on `6135f075e`.

Owner requested website documentation, final review, a PR and a reply to #258.
The website manual and Stream Deck page now cover all five items in English,
French and Simplified Chinese. `node site/check-i18n.mjs --strict`, guide,
social and CSP checks passed. Edge checked navigation and page width at 390
and 1280 px. Final review reproduced a lost second dial adjustment, an elbow
crossing a staggered card and a menu reaching 496 px in a 360 px window.
Serialize dial edits, prefer paths clear of both endpoint cards, clamp the
menu to the visible canvas and correct the OpenDeck and quickstart instructions.
Isolated Windows results: UI 1,350, Edge 9, Stream Deck 43 plus pack,
control 559, CLI 75, shell HTTP 8 including real macro integration passed;
build, lint, formatting, Clippy, contract drift and docs checks passed.
`npm audit --omit=dev` is clean for UI and plugin; both dev trees report
the moderate semver advisory GHSA-rfgr-cjwv-66j6. Leave lockfile maintenance
to a dependency update. Next: hosted checks and the attended checks above.

PR #263, run 52200961907: Stream Deck's Windows macro test failed at Setup
(`CouldNotAutoloadMatchingModule` for `ConvertTo-SecureString`), failing the
aggregate gate. Reuse the verification runner's `childEnvironment` to remove
the inherited PowerShell 7 module search path for Windows PowerShell 5.1.
Local PS 5.1 has no `pwsh` installation; the hosted runner must confirm the fix.

### Four-day driver campaign - 2026-12-20

Owner authorizes unattended VirtualBox driver testing for at least four days.
The [vacation campaign](driver-vacation-2026-12-20.md) owns its phase order,
three-hour local continuation schedule, raw evidence and recovery policy.
Start with a continuous 24-hour tagged memory run, then extended Verifier,
lifecycle and quality testing. Only AR-DriverTest is in scope; host security,
other VMs, signing and release gates remain unchanged. Results on 0.2.9 are
rehearsal evidence and VM timing remains indicative.

**Closed 2026-12-26 06:40 PST.** The VM is off and the schedule is disabled.
The [campaign plan's](driver-vacation-2026-12-20.md) December 26 06:40 entry
has the full table. Results:

- VCAB-28: two clean 24 h pools (only Cable A streams).
- Lifecycle matrix: three full covers, with no changed outcome.
- 1-vCPU Verifier: 8 of 8 phases clean, 16 fuzz-hours.
- SEC-08 stays failed: the verifier-02 bugcheck is attributed to VirtualBox
  NEM event delivery, with no driver defect and no driver bytes changed. Planned
  restarts also hang under NEM (a lost reboot NMI).
- Not run: the quality and continuity phases.

Owner decisions: a VirtualBox upstream report, SEC-08 on native VT-x or bare
metal, and any further window.

### Dependabot #251 and #252 — 2026-12-15

Owner authorized repairing checks and merging both existing PRs into main.
Scope: ENG-04 dependency maintenance; preserve unrelated checkouts. #252's
18 checks passed with zero annotations, but GitHub required a fresh Quality
gate; its branch was updated through the GitHub update-branch API.
#251 reproduced six instrument test failures on Windows with jsdom 31.2:
synthetic pointer events have no active pointer, so the newly implemented
setPointerCapture throws before noteOn. Mock pointer capture in these two
unit suites, retaining their exact MIDI request assertions; production UI
and controls stay unchanged. Focused tests (23) and typecheck pass.
Validation: run UI format/lint/full tests/build and Stream Deck checks,
inspect complete diff and hosted annotations, push to #251, then require
fresh green hosted checks before each merge. Existing Edge suites exercise
real pointer behavior. No hardware, driver or release qualification claimed.
Rollback: revert the dependency PR and its test compatibility changes.
Vite's runner-loader deprecation is retained: it applies to the existing
Vite 8 invocation and changing all build hooks is outside these updates.
Local Windows results: UI format, lint, typecheck, all 1,323 tests and build
passed; Stream Deck typecheck, all 35 tests and build passed; both npm ci
audits found zero vulnerabilities. Documentation acceptance passed (377
files, 2,235 links), and git diff --check passed. Build warnings retained:
Zod's comment annotations are stripped safely by Rollup and its internal
circular import bundles successfully; the UI chunk-size advisory needs a
separate performance change; react-compiler-runtime's module directive warning
requires upstream bundler handling and does not fail the existing Edge tests.
These are recorded limitations, not suppressed diagnostics.
Next: push #251 and monitor both PRs to merge.

### PR #247 Windows bindings compatibility (2026-12-09)

Owner authorized repairing the existing dependency PR until its merge checks
pass. Requirements: ARCH-05/12, ENG-02/04/05. Existing failed CI shows mismatched
Windows core types and removed API signatures after the 0.101.0 upgrade.
Use an isolated checkout; preserve other worktrees and uncommitted work.
Ordered tasks: align direct core dependencies while preserving WebView2's pinned
ABI; compile each Windows consumer and adapt changed APIs; audit variant cleanup
and COM ownership changes; run Windows workspace/shell tests, Clippy, formatting,
probe check and documentation acceptance; inspect all PR annotations and the
complete diff, push to the existing PR, then verify hosted checks.
Existing compile/tests cover signature and ABI regressions; add focused tests
for changed error conversion or resource behavior. Local Windows/MSVC checks
do not replace hardware audio, driver, installer or attended UI qualification.
Rollback: revert the compatibility commit and the dependency upgrade together.

Done in the isolated `C:\code\ar-pr247-green` checkout: direct `windows-core`
dependencies now match the 0.101.0 `windows` crate in the backend, driver helper
and WASAPI probe while `src-tauri` keeps WebView2's pinned `=0.62.2`; the
driver-error test builds its HRESULT with `from_components(1, 7, code)`; and the
`m03_cable_format` example clears the property-store `PROPVARIANT` explicitly
(windows 0.101 no longer clears it on drop) with a regression test for expected
and unexpected variant tags. Local evidence: workspace and shell `cargo fmt
--check`, Clippy (`-D warnings`), tests, `probe-build`, `cli-parity`,
`contract-type`/`contract-drift`, `release-tests`, update-feed tests, browser
fixture prepare and `cargo-deny`/`npm-audit` all passed on Rust 1.96.0.
Next action: push the compatibility commit to the PR branch and confirm hosted
checks pass.

1. **A11 — metric split implemented and current-shell smoke passed.**
   The design separates backend first-response time from usable-UI time, shows
   that the former `warmUiReadyMs` stopped after post-restart checks (not at the
   canvas), and defines a bounded same-SHA protocol (10 within-runner, 15
   across-runner, 10 reference-PC) with runner/runtime identity. Timings stay
   report-only; NFR-14's 3 s/8 s remains a reference-PC budget. Requirement:
   NFR-14. [Calibration plan](evidence/2026-12-04-a11-timing-calibration-plan.md).
2. **Real in-app update — waiting for a newer release.**
   Preserve saved clone `AR-MSI-036-Earlier-20261203`
   (`865e0f81-0a2c-44ca-8f30-dc3ddd4668c4`) with installed 0.0.36.
   0.0.37 is now published, so this gate can run: verify download,
   signature acceptance, deliberate Restart to update, reopen and route
   retention against the real GitHub feed. Do not publish a release merely
   to close this gate. Requirements: UI-18, SEC-11, DIST-02/08.
   [Qualification and next run](evidence/2026-12-03-msi-036-qualification.md#successful-signed-in-qualification).
3. **Remaining app reliability measurements — need the owner/hardware.**
   CABLE-A continuity passed its recorded isolated signal repeat. The
   CABLE-B eight-channel decision/check (C2) and licensed latency-changing
   plugin run (G8) remain in [code-review fixes](code-review-fixes.md).
   Do not restart the passed C1 campaign or deferred eight-hour soak.
4. **Human review — needs eyes, ears or participants.**
   Plugin/editor listening checks,
   first-use studies (I1/I2), independent UI grading (I3), and fluent language
   review (I4) remain in [human-gated tasks](human-gated-tasks.md).
   F1/F3/F6 passed on the exact local 0.0.35 candidate; F4/F5 retain their
   dated 0.0.33 passes. F2 remains skipped by owner decision.
   [Native evidence](evidence/2026-12-02-native-ui-qualification.md).
5. **Small independent repairs left by #230 — no hardware needed.**
   - `forwards_a_request_through_the_authenticated_control_server` (shell)
     can lose a race on a loaded host: it connects as soon as its server
     thread spawns, and the pipe client waits only 100 ms
     (`PIPE_MISSING_WAIT`) for a missing pipe. Test timing defect.
   - `node site/generate-catalogs.mjs` rewrote 120 translated guide pages
     without their Content-Security-Policy and with broken accents (reverted,
     not committed). Generator defect; reproduce before changing it.
   - Not run: the desktop shell pressing Update in Setup with a route
     playing. Only the driver VM can carry the test driver.
     [Decision 6 record](../archived/2026-12-04-active-plan-history.md#cable-routes-around-a-driver-change-decision-6-2026-12-03).
6. **Driver track — owned by the driver agents.**
   Use [driver sign-once](driver-sign-once.md), its
   [inventory](driver-irreversibility-inventory.md), and the current
   [December 2 campaign](driver-night-2026-12-02.md); the latest run is the
   [December 4 night](driver-night-2026-12-04.md) (600-minute pool PASS).
   Those records own the live update/route/configuration, 24-hour pool and
   other driver gates. This documentation cleanup neither reorders their
   work nor authorizes starting, stopping, cloning or resetting their VMs.

Signing remains deferred until **2027-03-05** under the OSSign decision (B1);
no purchase or enrollment is authorized meanwhile. Newer releases, a second
Windows build/reference PC, real audio and missing credentials remain separate
prerequisites; a portable test cannot replace them.

### Card menu and Stats.cc check — 2026-12-14

Owner request. UI only (UI-17), branch `feat/card-menu-flags-and-siege-phase`:
the card × needs a second click, and the card menu has Bypass and Enabled,
sharing `changeNodeFlagOn` with Properties. Regressions:
`CardDeleteButton.test.tsx`, the card-menu case in `App.lifecycle.test.tsx`
and `e2e/card-menu-and-delete.pw.ts` (three themes).

Stats.cc 1.21.4 did not break the Siege Duck. A live match on its feed gave
`intro`, `planning`, `prep`, `action`, `results`, then `intro` again; the
mapping in `siege_round.rs` handles each, and the owner confirmed ducking
works. Known limit, unchanged: Stats.cc sends nothing on connect, so a route
started while Siege sits in the menu stays at full volume until the next
state change (92 s observed). The owner chose on 2026-12-15 to leave this as
it is. Rollback: revert the branch.

2026-12-15: the release shell built from `4d0ae822e` passed ×, Bypass and
Enabled on a disposable profile with no failed backend call. The owner then
asked for a more polished delete: the × is now a plain icon with a round hover,
and the question is one bar over the whole title row, part of the button, with
a countdown line. Checked in three themes, in English and French, and with a
two-line name; `card-menu-and-delete.pw.ts` requires the bar to fill the row.

### OSSign correspondence update — 2026-12-09

Documentation-only task (ENG-04, DIST-06/07, WP-13): record the owner's supplied
follow-up in the [signing plan](../future/M03-driver-signing.md#ossign-reply-2026-11-25-ticket-991393)
and reconcile B1, the signing runbook, distribution status and sign-once plan.
OSSign confirms no cost for either signing path, the repository-creation date
basis for March 5, no expected issue with the described licensing, and testing
its exact build before Microsoft submission. A new application process is hoped
for; acceptance, turnaround, build handoff and qualification remain pending.
No purchase, enrollment, application or driver/VM action is authorized by this
update. Validation on Windows: `tests/acceptance/docs.ps1` passed (377 Markdown
files, 2234 local links); `git diff --check` passed and the complete task diff
was reviewed. Unrelated VST plan edits and untracked files were preserved. Rollback:
revert only these correspondence edits. Next: recheck the website process and
rules on or after 2027-03-05, then apply when the driver gates permit.

## Recently completed

- VST role discovery (#241): fixed in #243 and published in 0.0.38.
  The reporter confirmed on 2026-12-07 that everything works correctly.
  [Completed record and evidence limits](../archived/2026-12-09-vst-role-discovery-241.md#reporter-confirmation-and-completion).
  Documentation reconciliation (ENG-04) preserves the release record and
  updates compatibility/release notes; verification is documentation acceptance,
  whitespace checks and diff review. Rollback: revert these documentation edits.
  Next for #241: no further work unless a new reproduction is reported.
- A10 Tier A coverage floors: approved and enabled 2026-12-04 in the nightly
  `Coverage summary` (nine module floors plus four UI dimensions; Tier B
  recorded but not enforced). The first scheduled nightly with the checker is
  the hosted evidence. [Proposal and decision](evidence/2026-12-04-a10-coverage-floor-proposal.md).
- Cable routes pause around driver changes (decision 6, VDEV-09): #230
  merged. The VM update under a playing route gave exit 0 and the route
  played again; 75- and 201-minute 16-cable pools passed.
  [Evidence](evidence/2026-12-03-cable-maintenance.md). The VM pool watcher's
  NEM-stall recovery (VirtualBox bug 1003) followed in #231.
- Native device-loss status/named alert and live DPI repair: #226 merged;
  F1/F3/F6 attended passes remain tied to their candidate hash.
- Wake inventory investigation: #228 merged. The existing 300 ms retry
  recovered; regressions pin the observed error and idempotent stopped
  restart offer. Underlying transient Windows cause remains unknown.
- Published MSI qualification and nightly audit/reporting correction:
  #229 merged. No runtime retry, timing or coverage policy changed.
- Dependency repair: #225 merged. Its old PR-approval wait is resolved.
- Recorder/comparison, app candidate, UI browser rounds and website work:
  archived with their remaining human/release limits, not represented as
  unfulfilled implementation tasks.

## Open owner gates

[Human-gated tasks](human-gated-tasks.md) holds the remaining decisions,
hardware, purchase, listening and participant gates. Dated failed attempts stay
in their evidence records. Archiving a plan is not a pass or a waiver.
The [future index](../future/README.md) remains deferred backlog rather than
implicitly authorized work.

## Active plan index

- [Audio configuration review](2026-12-26-configuration-review.md#integration-checkpoint-2026-12-27)
- [MCP discovery and guided setup](mcp-discovery-integration-2026-12-06.md)
- [Local MCP completion record](../archived/2026-12-05-local-mcp-completion.md)
  — local verification complete; remote stays deferred and conditional on no cost.

- [Frontend review fixes 2026-12-05](frontend-review-fixes-2026-12-05.md)
- [Human-gated tasks](human-gated-tasks.md)
- [Code-review measurement remainder](code-review-fixes.md)
- [Owner decisions](owner-decisions-2026-11-27.md)
- [Driver sign-once](driver-sign-once.md)
- [Driver inventory](driver-irreversibility-inventory.md)
- [December 1 driver campaign](driver-night-2026-12-01.md)
- [December 2 driver campaign](driver-night-2026-12-02.md)
- [December 4 driver night](driver-night-2026-12-04.md)
- [Completed/superseded execution records](../archived/README.md)

## Next action

### Future cleanup and MCP focus — 2026-12-05

Owner requested removal of delivered future work, followed by MCP focus.
Seven delivered/promoted proposals moved to the archive with Markdown links
updated. Deferred extensions remain in the future index; open human/hardware
gates are preserved. ENG-04 documentation verification and diff review are
required. Rollback: revert this documentation cleanup. The owner clarified:
[complete local MCP tools first](../archived/2026-12-05-local-mcp-completion.md). Remote MCP stays
deferred and may be considered only afterward with no cost for us.
Local verification found and repaired the missing `list_sessions` cursor
schema; real-process pagination, CLI/security tests, explicit VST2 fixture,
contract drift, formatting and both Clippy runs pass. The full Rust workspace,
200 shell tests, 1248 UI tests and 3 Cowork Edge tests passed. F7 owner visual
confirmation and H6 local owner-profile read passed in the continuation;
H7's local role/revocation scenario is exercised through real stdio/pipe.
The connected cloud plugin's tunnel remains separately offline and unverified.
[Evidence](evidence/2026-12-05-local-mcp.md). Owner explicitly approved opening
the local MCP/plan-cleanup PR on 2026-12-05. Unrelated inherited driver commits
were excluded by rebasing this task's commit onto `origin/main`.
Next for this task: review/land the local branch; remote evaluation remains
deferred, conditional on no cost for us, and is not started automatically.

### A11 execution — 2026-12-04

Owner continuation authorizes the metric split; unattended work may proceed
while the owner is away. Scope: NFR-14 measurement correctness only. First add
`warmCanvasReadyMs` immediately after restarted canvas readiness and retain the
later verification duration as `restartVerifiedMs`; remove the misleading
`warmUiReadyMs`. Update the nightly report and metric documentation together.
Add a regression that pins both stop points around the actual harness steps,
run Node syntax/unit checks and documentation acceptance, and inspect the diff.
No audio, driver, VM, release, threshold or calibration dispatch is included.
Native packaged execution requires a current built shell and standard-user
session; record separately if unavailable. Rollback: revert these harness,
report and documentation edits. The bounded same-SHA campaign follows landing
the split and pre-registration; reference-PC sampling needs a quiet owner window.

The A11 split now records `warmCanvasReadyMs` at restarted canvas readiness
and `restartVerifiedMs` after restart checks. Its three source-wiring regressions
pass and run in the shared policy profile. Windows local validation:
`node --check tools/quality/packaged-shell-smoke.mjs` passed;
`node --test tools/quality/*.test.mjs` passed all 140 tests;
documentation acceptance passed (362 files, 2163 local links). The new test
was formatted after its first formatter check reported a difference.
The shared policy profile passed all 136 tests; final Prettier and diff checks
passed. A real standard-user packaged smoke also passed against the available
November 30 shell: fresh-profile 748 ms, restarted canvas 649 ms, restart
verification 1228 ms. This exercises the changed harness but is not a
current-source calibration sample. [Exact binary and local evidence](evidence/2026-12-04-a11-metric-split.md).
The current-source release build and packaged smoke then passed as well:
fresh-profile 1123 ms, restarted canvas 632 ms, restart verification 1217 ms.
The executable is newer than the rebuilt embedded UI. No calibration was run.
Next: review/land `fix/a11-startup-metrics`, then
pre-registering the bounded same-SHA calibration. No PR is authorized.
A10's Tier A coverage floors are enabled; the first scheduled
nightly with the checker is their hosted evidence. The real updater run waits
for a separately authorized newer release.

Documentation maintenance (ENG-04): preserve historical evidence and stable
specifications, archive completed/superseded app records, repair links and
validate the current queue. Driver records and VM state are excluded.
Rollback is a revert of the documentation-only cleanup commit. No new PR or
release is authorized. [Reconciliation record](evidence/2026-12-04-task-document-reconciliation.md).

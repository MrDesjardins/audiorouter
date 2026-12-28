# Active plan — current priorities (2026-12-04)

## Where things stand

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
all 1,347 UI tests, format check, lint and build passed. Next: hosted UI gate.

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

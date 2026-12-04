# Frontend port, accessibility and app-only qualification

> Archived 2026-12-04. Implementation and bounded app qualification completed. F1/F3/F6 later passed on the recorded local candidate; F4/F5 retain their earlier dated passes. Human, second-PC, signing and full release gates remain separate.
> See [current priorities](../active/current.md) and
> [remaining human gates](../active/human-gated-tasks.md). The original record
> below is historical; its old next actions do not authorize new work.

## Resumed native qualification (2026-12-02)

Owner requested evidence reconciliation and completion, and confirmed availability
for attended unplug/replug and sleep/resume. Scope: F1, F3 and F6; requirements
UI-02/11/12/17/36, L10N-04/07, CAP-11 and STATE-11. F2 remains skipped.
Preserve the existing uncommitted DPI handler and release record in current.md.

Prerequisites: the running local 0.0.34 DPI candidate hashes to
`027257945422e3c253ad9d3c05e900881066851646e9084b80632e096fc7959d`;
Windows reports S3 sleep support. This is the candidate qualified in the
release record, not the published 0.0.35 shell. An owner session is playing.

Ordered tasks: audit prior evidence; record current native language playback;
use isolated state for disruptive checks; exercise 150/200% and narrow layouts
in three themes and languages; attend exact-device loss/recovery and real
sleep/resume; inspect logs and reconcile gate entries with exact-build evidence.
Record owner listening observations separately from UI and backend evidence.
Rollback: stop only the test route/process, restore starting display scale,
language/theme and original session; retain logs and never replace owner data.
No implementation, PR, driver or release change is implied by this test session.

F6 attended listening passed. F1 reproduced a qualification blocker: the simple
native endpoint worker stopped on PD200X removal but its session runtime and
header remained running; the generic alert did not name the affected microphone.
The owner reconnected it and reported no automatic sound return. Automatic
recovery is implemented only for multi-path routes, so manual recovery is valid
here; the contradictory state is not. End this attended pass at the defect.
To complete the requested qualification, first add a real native invalidation
regression and a field/event UI regression, retire the simple route through the
backend lifecycle and identify missing bound devices in the alert. Preserve
multi-path recovery. Compile/typecheck immediately, run focused tests and drift,
format/lint, then rebuild and repeat F1 before F3/sleep. Rollback: revert only
these recovery/message changes, preserving the existing DPI handler.

Continuation: backend and UI regressions reproduced both defects and pass with
the repairs. Rebuilt 0.0.35 candidate hash `e327991d...6a680` passed packaged
smoke. The repeated physical unplug now shows Audio stopped and names PD200X;
manual Play succeeded once Windows re-enumerated the original endpoint, and
the owner confirmed sound returned. Canonical route exports remain identical.
Owner passed the 150% and 200% normal/half-screen three-theme/three-language
matrices; actual 200% measured 192 DPI. Windows restored to 100%/96 DPI.
Evidence: [native continuation](../active/evidence/2026-12-02-native-ui-qualification.md).
Completed: Windows events confirm actual sleep/wake; the owner observed the
route stopped after wake and confirmed Play restored sound. Backend generation
3 and unchanged canonical route corroborate recovery. F1/F3/F6 pass on the
recorded candidate. The log's transient wake inventory.getDevicePeriod error
(0x88890008), followed by a successful resume notification, is retained as a
diagnostic limitation in the evidence. The test app remains open for owner
inspection in its isolated profile; original app preferences are untouched.
Next: review/integrate the local recovery and DPI changes, then proceed to the
remaining independent user/fluent-review gates or the separately authorized
driver plan. Do not reopen F1/F3/F6 as unrun; later builds require explicitly
scoped regression qualification. No PR or publication was performed here.

### PR 226 CI repair (2026-12-03)

Owner reported CI failing. Run 47144944688 on `41977b01b` failed the legacy
severity-parity test (named loss message not listed as a deliberate error)
and three theme cases in device-loss-message.pw.ts (old recovery sentence).
All five check annotations were read; they identify these assertions and
their job/aggregate exits. No runtime failure was reported by those checks.
Update the compatibility test's explicit severity decision and the browser
expectations to the approved same-device/manual-recovery wording; retain
persistent-error and stable-workspace assertions. Run the full UI unit suite,
the six compiled Edge cases, lint/format/typecheck and docs validation, then
commit and push to the existing PR. Rollback: revert this test-only repair.

Local result: all 1,248 UI unit tests passed (140 files), all six compiled
Windows Edge device-loss cases passed with one worker and retries disabled,
and typecheck, lint, formatting and documentation validation passed. The
persistent-error, assertive alert, unchanged workspace and narrow overlap
assertions remain intact. An initial fixture build from the repository root
could not resolve its HTML entries; rerunning from its documented ui working
directory passed. Existing bundle/config-loader advisories remain recorded
in the qualification evidence. No product code or candidate bytes changed.
Evidence: `target/pr226-ui-unit.log`, compiled fixture captures under the
Playwright output directory, and `target/pr226-ui-build.log`.

## Objective and authority

Owner requested priorities 2, 5 and 6 on 2026-11-27: port the unmerged
`improve/ui-spacing-errors` work, perform accessibility qualification, and
prepare and qualify a fresh app-only build including API-07. Driver work,
publication and opening a PR are outside this execution.

## Requirements and prerequisites

M05/M08: UI-02/04/05/08/10/11/12/17/19/36, L10N-01/02/03/05/07,
AUTO-06/13, API-07, DIST-02/03/06/07/08, NFR-04/05/06/14/15 and Q6.4.
Read M05, M08, the active plan, F1-F7 and C3/E1-E6 in human-gated tasks,
the interface and quality specifications and qualification/localization runbooks.

Initial environment: Windows PowerShell, main `2f24ad436`; new branch
`improve/ui-accessibility-app-qualification`. Preserve unrelated untracked
`target-preview/`, `target-preview2/`, `ui/tsconfig.tsbuildinfo`.
AudioRouter PID 13116 was running at inventory. Do not stop it or use its
devices/profile. A quiet window is requested for real-app/soak qualification.

Owner clarification: no eight-hour soak now. Owner can close AudioRouter for a
short test window; endurance remains deferred. No driver work.

## Decisions and ordered tasks

1. Inspect and port `ea4398e38` and `d61bfb7d4`. Retain current localization
   and newer behavior; do not restore the obsolete active-plan history file.
2. Immediately typecheck changes, then format/lint and run relevant component
   and Edge tests. Adapt old tests to current UI only where behavior warrants.
3. Check dialogs/panels in three themes, keyboard paths and translated scaled
   layouts. Browser viewport checks are not Windows scaling or Narrator evidence.
4. Verify API-07 through its real dispatcher regression and build shell plus
   all worker/CLI companions. Record hashes, timestamps and unsigned status.
5. Run available app-only packaging/recovery regressions. Launch the built shell
   with an isolated database and WebView profile only when the live app is closed.
   Run the eight-hour real-route soak only with free devices and owner availability.
6. Inspect the complete diff; update current priorities, results and exact next
   actions. No PR, tag, draft or publication without separate approval.

## Validation matrix and evidence

- Port: typecheck, UI lint/format, relevant unit tests and spacing browser tests.
- F2/F7: real browser keyboard/MCP states and three-theme screenshots where possible.
- F3: translated viewport/layout checks; actual Windows 150/200% remains distinct.
- F1/F4/F5/F6: attended device/sleep, Narrator, native tray/dialog and live-language
  checks require the fresh shell and appropriate device/desktop availability.
- Build: pinned toolchain, complete companions, embedded UI timestamp, SHA-256.
- API-07: dispatcher restart/idempotency regression, not a handler-only check.
- Release: app-only artifact/recovery/installer checks as available; no clean-machine
  or second-PC claim without those environments. Signing waits for OSSign.
- C3: eight hours of the real built app, thresholds from the existing soak runner;
  a short synthetic run cannot pass endurance.

Results: [2026-11-27 qualification record](../active/evidence/2026-11-27-ui-app-qualification.md).
The spacing/error port, automated browser checks, native app smoke, app-only
installer build and signed-in release-VM lifecycle passed. Fixed the Tauri
hook that printed its program instead of rebuilding the embedded UI; four
command-path regressions now run in release checks. No source/tool API changed.

The final VM lifecycle used the actual new installer and a production-engine
recording, preserving its hash through repair, rollback, upgrade, uninstall and
reinstall. The guest was shut down and restored to its preserved snapshot.
Attended F1-F6, clean-Defender/MOTW/second-PC checks, signing and reference-PC
rollback remain open. The eight-hour soak was not run, per the owner.

## Risks and rollback

Old error text can overwrite translations or describe outdated plugin support.
Port at the owning layer and test the current catalogs. Roll back only this
branch's changes; leave the source branch and user files intact. Disposable
profiles keep qualification away from saved sessions; never change live defaults.
Installer trust, second-PC, physical unplug, sleep and human listening/accessibility
gates cannot be replaced with simulated evidence.

## Next action

Continuation authorized by owner "Go": add an opt-in packaged-app accessibility
qualification over the existing isolated native smoke runner. Check F2 against
real endpoint inventory and backend saves without starting audio; check language
selection/persistence through the actual shell in all shipped languages and three
themes. Preserve the original candidate bytes and profile. Desktop-control pipe
is still unavailable, so retain the attended Narrator, tray, OS scaling, unplug
and sleep gates explicitly. Revert this test-only extension if it disrupts the
baseline runner; validate both the opt-in run and its ordinary behavior.

Continuation result: native language/settings/reload and explicit endpoint Save
checks passed with the route stopped and device consent denied. F2 CDP popup
probes failed (Escape retained an unsaved value; Tab retained focus), while the
backend route stayed unchanged. A physical-key check is required before a product
fix can be justified. The attended Escape checkpoint timed out without owner
confirmation and closed cleanly. No app behavior or candidate bytes changed.
Owner then explicitly skipped the physical-key test. Keep F2 pending and do not
repeat it without a new request; automated language qualification is retained.

Owner can test the local build on this branch. Next M05 task: attend F1-F6
(device/sleep, native keyboard, Windows scaling, Narrator, tray/dialog languages,
live language switching). Next M08 task: clean-Defender and MOTW/second-PC
qualification of the recorded artifact; publication and a PR need separate
approval. Do not start the deferred eight-hour soak.

## Attended gate preparation (2026-11-27)

The remaining gates were prepared and independently checked on a fresh shell
built from `c27f6cfd1` (UI 20:57:45, shell 20:59:17; SHA-256
`020389EC...D83CC3`). Build, 3,803-message catalog check, UI
typecheck/lint/format, 130 focused unit tests, 27 scaled viewport cases, the
packaged baseline smoke and focused Rust language/tray/OS-transition/instance/
device-loss suites passed. The opt-in packaged accessibility run again failed
only the known F2 CDP probes; explicit Save and three-language persistence with
an unchanged stopped route passed. No live audio, Narrator, actual OS scaling,
tray inspection or sleep was performed.

The exact 50-70 minute attended runbook, launch block with isolated database and
WebView profile, per-gate pass criteria, evidence capture and restore steps are
in the [preparation record](../active/evidence/2026-11-27-attended-ui-gates-preparation.md).
F4 and F5 passed on 2026-11-28; F3 failed on a French translation overflow; F1 and
F6 remain open. F2 stays skipped by owner decision. A5-A9 permits bounded
automatic recovery of the exact saved endpoint, so F1 records that outcome
rather than requiring Stop+Play after a brief reconnect.

Next: fix the F3 translation pill defect, rebuild, and finish the remaining
attended gates. The 0.0.32 installer artifact predates A5-A9 and is not the build
used for these gates; no fresh installer or release claim is made.

## Attended session (2026-11-28)

The owner granted a quiet window and the gates ran on the app-only candidate
shell, not a fresh rebuild: 0.0.33, 28,065,792 bytes, 2026-11-27T22:35:14-08:00,
SHA-256 `0F319C48...DBCF43E`, unsigned, matching the candidate record. The
isolated database, AppData and WebView profile kept the owner's data untouched;
Windows was restored to 100% scale, dark, Narrator off, `en-US`.

- **F4 Narrator: passed.** Goal picker, Status/Apps OBS card, tabs with
  arrows/Home/End and the invalid API port were announced correctly; the main
  screens were also correct in French and Simplified Chinese.
- **F5 tray and native dialogs: passed.** Tray and status lines followed English,
  French and Chinese; `zh-Hans` survived quit and relaunch with no English flash;
  force-close left one backend; Cancel kept the existing window.
- **F3 Windows scaling: failed at the first reproduced defect.** At 150%
  (DPI 144) and 200% (DPI 192) narrow, in light theme, the French
  "Aucun périphérique" status leaves the fixed-width Properties status pill next
  to the selected input tool. The owner also sees it at 100%; Chinese is fine.
  This is L10N-07/UI-12/UI-17, not a scaling-only problem. The runbook stopped
  the session at this defect, so no source or build was changed. The later
  post-#208 candidate (`2AC18C95...`) shares the unchanged `styles.css`, so it
  inherits the defect and is not an F3-passing build. That shell did pass the
  app-only thread's separate packaged qualification (`fresh_install_shell` 1/1,
  11/11 smoke on a clean tree), which is packaging evidence, not F3.
- **F1 and F6: not run** because they need the live route that was scheduled
  after the stopped step. No endpoint opened and no sleep/resume performed.
- F2 stays skipped by the owner and the eight-hour soak stays deferred.
- A CABLE-A continuity window (01:30:55-01:33:10Z) overlapped the idle first
  shell during F4/F5. No route, Play, recording or capture ran here; the
  continuity preflight saw 0 active sessions and records the result clean with
  the overlap as a deviation. Future windows will have no AudioRouter shell open.

Evidence, screenshots, log counts and the exact reproduction are in the
[session record](../active/evidence/2026-11-28-attended-ui-gates.md). Next: make the status
pill fit the longest shipped translation without moving the title row, add a
regression at 100/150/200% narrow, rebuild, re-run the failing F3 case, then
finish F1/F6 with sleep last in a new owner window.

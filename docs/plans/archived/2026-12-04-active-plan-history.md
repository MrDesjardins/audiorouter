# Active plan — current priorities (2026-11-24)

> Historical index snapshot archived 2026-12-04. Completed, failed and
> superseded entries below are preserved as dated evidence, not the current
> queue. See [current priorities](../active/current.md). No gate is passed
> merely by archiving this history.

## Task-document reconciliation (2026-12-04)

Owner requested current tasks and documentation cleanup after #229 merged.
Requirements: ENG-04 and milestone evidence lifecycle. Branch:
`docs/current-task-tidy`. Preserve this chronological index as dated history,
archive completed/superseded non-driver execution records, repair inbound
links and make current priorities a short actionable list. Reconcile human
gates against dated build-specific evidence; retain failed/deferred/unrun gates.
Read the latest scheduled quality result before repeating the old A10 count.
Driver plans, VM state, credentials and other agents' work are excluded.
Validate all local links/anchors and diff whitespace; inspect archival renames
and the final queue. Rollback: revert this documentation-only commit. No new
PR, release, feature implementation or gate change is authorized.

## Published 0.0.36 MSI guest qualification (2026-12-03)

**Completed the requested standard-user guest checks** after the owner signed
in. Exact public 0.0.35 -> 0.0.36 MSI upgrade returned 0, the five-node stopped
route retained its canonical hash, and the installed app visibly reported
0.0.36 current against GitHub. Both versions quit normally; Defender scans
and readable detection/remediation events were clean. Evidence and remaining
boundaries are in the [completed result](../active/evidence/2026-12-03-msi-036-qualification.md#successful-signed-in-qualification).
The clone's original password is restored, temporary secret inputs removed,
and only the owned clone was saved; no driver VM or shared credential changed.
Next: the real 0.0.36 -> 0.0.37 in-app update after 0.0.37 exists. The owner
approved PR #229 for this evidence; no release is authorized. Earlier progress
entries below preserve failed attempts and are superseded by this result.

Owner authorized doing this next open task now. Requirements: DIST-01/02/03/08,
RQ-04, UI-18 and SEC-11. Preserve the host app and audio; use a disposable
clone of a powered-off qualification VM. Record its initial snapshot/state.
Download the published 0.0.36 MSI, verify SHA-256 against the published record,
check Defender health/scan, install as the standard guest account, launch and
verify version/companions, saved route retention and the current-version
check. Retain installer/scan/runtime evidence and any failure. A 0.0.37 update
is outside this test and waits for that release. If Windows servicing blocks
the guest, preserve diagnostics and try an independently cloned earlier
qualification state; do not alter host security or the driver VM.
Rollback: stop only owned guest app/VM processes and retain or restore the
disposable guest; original guest and host profiles stay untouched. No new PR
is authorized. Initial next action was to provision the guest and verify boot.

Progress before owner sign-in: the published MSI hash matches `ae8dbd72...727da0b2` on host and
inside the guest. The first linked clone of the December 1 snapshot reached
the same Windows servicing screen and was saved, not discarded. A second
linked clone of the earlier powered-off `AR-PerUser-MSI` state booted to sign-in:
`AR-MSI-036-Earlier-20261203` (6 GiB RAM). Original VM state was preserved
under snapshot `before-036-independent-20261203` before cloning.
Recovered the existing provisioner's admin/standard credential files; they
were not reset or copied into source control. Standard `arqualfresh` token
confirmed non-administrator. Windows build 26300, Defender enabled; signature
update and custom scans of both exact public MSIs returned 0, no threats.
Current definitions `1.463.593.0`, engine `1.1.26110.6`.
The initial 0.0.35 baseline install through a guest-control process failed
1603/1401 while writing the unloaded user registry hive; no interactive user
is signed in. The retry with VBox's profile flag failed identically (its help
states this flag is not implemented). Do not label this an installer defect
or an install pass. No 0.0.36 install was attempted until owner sign-in.
Raw evidence: `target/msi-036-qualification-20261203/`; narrative:
[guest progress](../active/evidence/2026-12-03-msi-036-qualification.md).
The owner then signed into the prepared earlier clone as `arqualfresh`,
allowing baseline/upgrade, retained-route, first-launch and current-version
checks in that real user session. Computer Use disallows automating the
authentication dialog. No host app/audio changed.

Owner explicitly authorized a shorter temporary password for this disposable
clone's `arqualfresh` account, with a strict constraint not to disrupt agents
using driver VMs. Target VM UUID verified as
`865e0f81-0a2c-44ca-8f30-dc3ddd4668c4`; use this UUID for all credential
operations. Changed only this account's own password using its current
credential, kept the replacement outside source control, and left original
VMs and shared `C:/code/ar-release-vm/` credential files unchanged. The owner
signed in manually, qualification finished, and the original password was
restored and verified. Temporary credential inputs were removed.

## Nightly reliability evidence refresh (2026-12-03)

Owner requested the next task after opening the resume-regression PR (#228).
Scope: Q5.2/Q5.6, ENG-02/03/04 and NFR-14. Branch:
`docs/nightly-reliability-audit`, from current main. Inspect scheduled quality
runs and durable `quality-data` history; collect retained coverage/startup
artifacts and distinguish successful complete measurements from failed,
manual, partial or expired ones. Refresh A10/A11 evidence and next actions.
Keep floors/timing report-only; setting gates still needs the owner decision.
No audio, VM, driver, credentials, release or rerun is needed.
Verification: reconcile source SHAs, run conclusions and artifact completeness;
use the existing coverage summarizer, run quality-tool regressions and docs
acceptance, then inspect the diff. Rollback: revert this documentation/evidence
change; hosted history is not modified. The audit also found the backend
timing summary incorrectly comparing first-response time to the UI-ready
budget. Correct that report label with a focused workflow-policy regression;
do not change measurements, limits or gate behavior. Next: retain measurements
and verify this reporting correction.

Completed: retained eleven complete artifact rows and reconciled two older
documented rows, giving A10 13 rows over 11 commits (one more scheduled row
needed). All recent scheduled quality runs passed. Backend response and actual
packaged UI readiness were audited separately; corrected the misleading backend
table's UI-budget comparison, with a regression that failed before the repair.
All 95 relevant quality-tool tests pass. A10 floors and A11 timing remain
report-only. [Evidence and snapshot](../active/evidence/2026-12-03-nightly-reliability.md).
Next: collect the next complete scheduled row, then prepare A10's proposal;
A11 needs repeated-source runner calibration. The owner approved including
this audit/reporting work in PR #229 with the MSI qualification evidence.

PR #229 integration: merged current main `09159383e` after #228 merged.
The sole conflict was this index's independently added sections; preserved
both sets of evidence. No runtime behavior changed during resolution.
Verification: rerun the quality-tool, shell-transition and backend recovery
regressions, both Rust format checks, docs acceptance and diff whitespace.
Rollback: revert only this merge resolution; preserve both evidence records.
Result on Windows: 95 quality-tool, 10 shell-transition and 33 backend recovery
tests passed. Strict all-target/all-feature Clippy passed for control and
shell; both Rust format checks, docs acceptance (355 files/2081 links) and
diff whitespace passed. No VM or artifact qualification was repeated for
this documentation-only conflict resolution.

## Resume inventory investigation (2026-12-03)

Owner authorized independent work on the wake-time inventory error while away.
Requirements: STATE-11, CAP-11/12 and API-07. Branch:
`test/resume-inventory-retry`, based on `origin/main` after #226 merged.
No audio/device changes or attended sleep are needed for this investigation.

The saved discovery log identifies render endpoint index 3 (not its stable ID)
returning `0x88890008` from `inventory.getDevicePeriod` at 05:33:17.467Z.
The existing shell forwarding function retries every failed transition once
after 300 ms with the same idempotency key; the successful backend call at
05:33:17.775Z matches that retry. The route stayed stopped until owner Play.
There is no evidence of an exhausted retry or a permanent format mismatch.

Ordered tasks: pin the observed structured error (`retryable:false`) and
same-request replay in a regression through the production shell forwarding
entry point; run shell transition and backend recovery tests, strict shell
Clippy, both Rust format checks and documentation validation; record results.
Do not broaden retry budgets, suppress the inventory error, or skip endpoints.
Rollback: revert the regression/documentation commit; runtime behavior is
unchanged. Limitation: endpoint identity and the Windows driver's transient
cause remain unknown; tests do not replace another physical sleep cycle.
Completed: the shell regression passes with the observed non-retryable
inventory error; a real-dispatcher regression also preserves the stopped
restart offer after a lost success reply. Ten shell transition tests and
33 backend fault-interleaving tests pass, along with both packages' strict
Clippy, both Rust format checks and documentation validation. Production
behavior is unchanged. See the [follow-up evidence](../active/evidence/2026-12-02-native-ui-qualification.md#resume-inventory-follow-up-2026-12-03).
PR #228 merged as `09159383e`; these regressions are now on main.
The transient Windows cause remains unidentified; no additional
attended test or change to the recovery policy is justified by this one
successfully recovered occurrence.

## Latest native UI qualification (2026-12-02)

**F1, F3 and F6 passed** on the rebuilt local 0.0.35 candidate
`e327991d...6a680`: physical unplug/manual recovery, actual sleep/wake and
post-wake Play, native 150%/200% normal/narrow theme/language matrices, and
continuous audio through language changes. Windows restored to 100%.
The retest found and repaired the simple endpoint route's stale running state
and unnamed loss alert. A transient resume inventory error and exact build
limitations are retained in the [evidence](../active/evidence/2026-12-02-native-ui-qualification.md).
The owner authorized committing and opening a PR on 2026-12-03, on
`fix/native-ui-qualification`. Do not treat the
older F1/F3/F6 "unrun/open" entries below as current. Other hardware, driver,
signing, participant/fluent-review and independent grading gates stay separate.
Next: integrate the qualification fixes after review; follow the current
[driver plan](../active/driver-sign-once.md) for that separate track.

## Cable routes around a driver change (decision 6, 2026-12-03)

Objective (VDEV-09, spec 17 §7.2, AUTO-18): the owner accepted on
2026-12-03 that AudioRouter ends its cable route before a driver update and
starts it again afterwards. Night VM evidence (PR #227, merged as `c396abd`,
`evidence/2026-12-03-driver-update-attribution.md`) showed that any open
bridge handle turns an update into exit 5 (restart). Ending the route
first gives exit 0.

VM check first, 2026-12-03 08:32–08:39 PST (bundle `rc-0.2.9-p12-r8`,
`C:\VMs\ar-share\results-20261203-cfg\matrix`): with a bare bridge handle
open, `set-cables 4` and `configure MaxLeaseMs=59000` both returned exit 0.
OPEN on the old handle was then refused with 1167. With the product route
playing, `set-cables 2` and `configure MaxLeaseMs=60000` returned exit 0,
but the route lost its connection both times (the VM tool stops at the
first non-running state, so its reconnect was not observed). Controls with
no client: exit 0. So only update and repair need the window to avoid a
restart. Count and period changes still cut the route, and the period sets
its block size, so they pause and resume through the window too.

Decisions:
- A backend window, not shell-side stop/start. The backend must also stop
  its own reconnect and its status query (both open the bridge) during the
  helper, and only it can.
- `virtualCable.beginMaintenance` and `virtualCable.endMaintenance {resume}`
  are desktop-window only (`WINDOW_ONLY_METHODS`) and excluded from MCP. The
  window ends by itself after 15 minutes.
- Wrapped actions, by an exhaustive match in `virtual_cable_shell.rs`:
  - resume afterwards: update, repair, set-count, low latency;
  - stop afterwards: remove (resume instead if the removal failed);
  - not wrapped: install and names.
- Out of scope, and noted for the owner: AudioRouter's own WASAPI device
  paths on cable endpoints, and advanced `nativeBridges.prepare`
  bindings. Both can still make Windows ask for a restart (decision 4).

Tasks:
1. Backend window, route pause and resume, and the status guard. Done.
2. Shell wrapper with closing on every outcome. Done.
3. API and contracts: `API_METHODS`, schemas, authorization, contracts,
   MCP exclusion, the security test through the MCP pipe, and the API
   reference. Done; the API reference is regenerated after the build.
4. Tests through `ControlPlane::dispatch`:
   - pause, no reopen while due, Play and status refused;
   - resume, a second end, removal, Stop during the window, expiry.
5. VM: `m03_cable_session --maintenance-at-s` around `helper update` under
   a playing route: expect exit 0 and the route running again on 0.2.10.
   Also low latency (block size follows), set-count, and remove (route
   stops). **Done, 2026-12-03 10:22–10:36 PST, all PASS**:
   - update: exit 0 with no restart (it was exit 5 on December 2), and the
     route played again on 0.2.10;
   - low latency: the route reopened at block 128;
   - remove: exit 0, and the route stopped.

   See [evidence](../active/evidence/2026-12-03-cable-maintenance.md).

Local checks (Windows x64, pinned Rust 1.96.0, `edd19d97c` plus the
evidence):
- `cargo fmt` checks and Clippy `-D warnings` are clean on both
  workspaces;
- `cargo test --workspace --locked` passes, including
  `security_boundaries` through the real MCP pipe and the MCP/HTTP
  contract suites;
- shell tests: 199 passed, 4 ignored;
- `check:drift` passed (159 methods), the contracts typecheck passed, and
  `tests/acceptance/docs.ps1` passed.

The new tests fail without the fix: with the maintenance guards disabled,
`cable_maintenance_keeps_the_bridge_closed_until_it_ends` failed.

The site API catalog is unchanged, because both methods are desktop-only
in `http_access`. Running `node site/generate-catalogs.mjs` locally
rewrote 120 translated guide pages without their Content-Security-Policy
and with broken accents. I reverted them, not committed. That is a
separate defect for the owner.

VM (driver-sign-once.md, evidence section 3 and 4): the r10 rerun passed
every window phase with the backend serving and reading status throughout
(0 status reads reached the driver, the route never left its pause); the
update gave exit 0 and a tone then crossed A→B on 0.2.10; the 75- and
201-minute 16-cable pools passed with driver tags flat. No audio was fed
through the route during the window phases.

After merging main (2026-12-03 22:15, `1ec9d9c64`): formatting and Clippy
clean for both workspaces, `audiorouter-control` tests pass (549). The
shell suite had one failure, `forwards_a_request_through_the_authenticated_control_server`,
while a VM was booting on the host; it passed when run again alone. The
test (from main) connects as soon as it spawns its server thread, and the
pipe client waits only 100 ms (`PIPE_MISSING_WAIT`) for a missing pipe, so
a loaded host can lose that race. It is a test timing defect, not a
product one; left for its own change.

Not run: the desktop shell itself pressing Update in Setup with a route
playing (only the VM can carry the test driver). Next: owner review of
`fix/cable-maintenance-window` and approval before any PR.

Rollback: revert the branch; the shell then calls the helper directly as
before (update under a route asks for a restart).

## Nightly dependency repair (2026-12-02)

Objective (ENG-02/05): repair scheduled CI run 47025623943 on `d27a2cd72`.
The retained dependency-job log identifies shell `pin-project-lite 0.2.17`
as yanked; the other substantive jobs passed. Work is isolated on
`fix/nightly-yanked-pin-project-lite`, preserving the owner's dirty checkout.
Update only the affected dependency, rerun the real dependency-policy entry
point for both workspaces and npm, and check the shell on Windows. Inspect
the complete diff and document remaining duplicate-version warnings.
The policy itself supplies the regression gate (old lock fails, new lock
must pass); no hardware, driver or credentials are needed for this repair.
Rollback: revert the lockfile/policy cleanup, restoring the known CI failure.
Next: validate and commit the narrow repair; opening a PR needs owner approval.

Repair: the shell lock now selects `pin-project-lite 0.2.19`; no other
package changed. Removed five rust-unic exceptions because neither lock
contains those crates after the previously merged Tauri upgrade.
Windows x64, pinned Rust 1.96.0 and cargo-deny 0.20.2: the exact CI command
`node tools/quality/verify.mjs --checks cargo-deny,npm-audit` passes both
workspaces and all three npm production audits (zero vulnerabilities).
Shell `cargo check` and strict Clippy with `--locked --all-targets` pass;
both Rust format checks pass; documentation and 123 policy tests pass.
Raw logs are in `target/ci-47025623943/` in the repair worktree.
The remaining cargo-deny duplicate warnings concern base64, getrandom,
hashbrown, indexmap, miniz_oxide, syn and windows-sys: retained under the
explicit `multiple-versions = "warn"` policy because their parent dependencies
use different major versions; changing those parents exceeds this repair.
Both run annotations were read: each only reports exit code 1 for the
dependency failure or its aggregate gate. No app launch, audio, installer
qualification or new hosted run is claimed by these local checks.
Shell `cargo test --manifest-path src-tauri/Cargo.toml --locked` passed:
196 passed, 4 explicitly ignored, no failures (129.85 seconds).
Final next action: request owner approval to open the reviewed repair PR.

## Where things stand

On 2026-11-24 the owner asked to finish the active plans and archive them. Every
plan whose remaining work needs a person moved to `docs/plans/archived/`; those
gates, including **failed** checks, are in one file:
[human-gated tasks](../active/human-gated-tasks.md). Archiving passed none of them. The
previous version of this page is
[kept as history](2026-11-24-active-plan-history.md), and older logs
are in [the November 16 history](2026-11-16-active-plan-history.md).

No feature below is release-ready. The previous app-only candidate is 0.0.32,
unsigned, experimental and unpublished; the virtual-cable driver (RC 0.2.5) is a
separate track whose Stage A is **not passed**. A fresh 0.0.33 app-only candidate
is integrated and locally qualified (unsigned, unpublished) in
[next app-only candidate](2026-12-04-app-candidate-integration.md); it is not release-ready.
After #208 merged, a second 0.0.33 app-only build from `caf2f8b75` passed the
portable suites, artifact verification, first launch and all eleven packaged
shell cases. See [post-#208 evidence](../active/evidence/2026-11-28-app-candidate-208.md).

This change also fixed a defect: after AudioRouter restarts, repeating an old Play
or recording request with the same idempotency key no longer answers "running" for
audio that stopped. It is refused and starts nothing (API-07). The 0.0.32 bytes
predate the fix; the 0.0.33 candidate includes it.

## Current priorities

Owner-authorized driver continuation, night of 2026-11-28/29, ended with
the VM and owned workloads stopped. [Campaign record](2026-11-29-driver-night.md):
six-hour tagged pool and both fuzz controls passed; final short two-boot
rehearsal was interrupted by a VM stall. Host-load windows now survive
reboots with focused regressions and real guest evidence. Next: W1/D3
frame-clock and live-update/restart decisions; continuity and long-run
memory/signing gates remain open. Driver release remains gated.

The 0.3.0 development branch now passes host qualification for bridge
protocol 1.2 (W0 A3–A5). The next driver check is the three-pair VM
compatibility run after preserving any needed guest diagnostics.
See the [driver plan](../active/driver-sign-once.md#2026-11-30-protocol-12-host-qualification-w0-a3a5).

Owner requested the next non-driver work on 2026-11-27. Backend A5-A9 baseline
investigation is in [recovery-state consistency](2026-12-04-recovery-state-consistency.md);
the owner approved all five repairs, now implemented and locally verified
([evidence](../active/evidence/2026-11-27-recovery-state-consistency.md)) and merged in #199.
One attended PD200X capture unplug/recovery cycle passed; broader hardware gates
remain open.

Owner-selected work (2026-11-27): the frontend spacing/error port, accessibility
checks and fresh app-only build qualification are in
[frontend and app qualification](2026-12-04-ui-app-qualification.md); #201, #203, #205 and
#206 are merged. Driver work is excluded. The owner's answers to A1–A4 and
A12–A18 are in [owner decisions 2026-11-27](../active/owner-decisions-2026-11-27.md).

1. **Owner gates.** Take any task from [human-gated tasks](../active/human-gated-tasks.md).
   The first virtual-cable task is D1 (sign in to AR-DriverTest on a quiet PC).
2. **CABLE-A continuity (ARCH-08, CAP-04, NFR-03).** Passed on the measured
   signal 2026-11-28/29: 3 of 3 `gain` and 3 of 3 ten-tool runs, read-only
   preflight before each, 0 routed glitches and a clean reference; the
   2026-11-24 failures did not reproduce. A shell from the attended frontend
   qualification and Discord/Teams processes were present but held no session on
   the tested endpoints, so the isolation proof is the per-run preflight, not
   process absence. Record:
   [C1 isolated repeat](../active/evidence/2026-11-28-c1-cable-a-continuity.md).
   The CABLE-B 8-channel decision and the licensed latency-changing plugin run
   remain open in [code review fixes](../active/code-review-fixes.md).
3. **API-07 and the 0.0.33 candidate.** The fresh local app-only build includes
   the fix, recording opt-in, `sessions.rename`, the A3 bus-list tools, the
   frontend port and its aa95a6394 spacing fix, recovery repairs, site wording and
   A4 output widening. The 7.1 continuity evidence is merged in #206. It is
   updated to current `main`, qualified with isolated profiles and
   unsigned/unpublished; publication remains an owner decision (E1).
4. **Frontend port and qualification.** The port from `improve/ui-spacing-errors`
   (`d61bfb7d4`) is adapted to current localization and is on `main` through #200
   and #205; the 0.0.33 candidate branch also contains it, with
   browser/native/installer evidence in the [execution plan](2026-12-04-ui-app-qualification.md).
   Attended Narrator and tray/native localization passed on the earlier 0.0.33
   shell. F3 failed on French status-pill overflow; F1/F6 were unrun and F2
   remains skipped. See [attended evidence](../active/evidence/2026-11-28-attended-ui-gates.md).
5. **Nightly upkeep.** Read each failed nightly from its retained evidence; coverage
   rows collect for the A10 and A11 decisions.

6. **Signing: waiting for OSSign until 2027-03-05** (owner decision 2026-11-25, no
   purchase meanwhile): task B1 in [human-gated tasks](../active/human-gated-tasks.md).

## Open owner gates

All owner, hardware, purchase, listening and VM gates are in
[human-gated tasks](../active/human-gated-tasks.md). Mocks and portable tests must not stand
in for them.

## Active plan index

- [Human-gated tasks](../active/human-gated-tasks.md)
- [Frontend and app-only qualification](2026-12-04-ui-app-qualification.md)
- [UI quality Round 33](2026-12-04-ui-quality-round-33.md)
- [Next app-only candidate integration](2026-12-04-app-candidate-integration.md)
- [One driver, signed once](../active/driver-sign-once.md): cables, performance and stability before signing (accepted 2026-11-25, freeze 2027-01-24);
  its [W0 inventory](../active/driver-irreversibility-inventory.md) is approved (driver edits still wait for D2), hours are collected with the [driver soak](../../operations/virtual-cable-soak.md)
- [Code-review fixes](../active/code-review-fixes.md)
- [Website refresh: screenshots, appeal, French and Simplified Chinese](2026-12-04-website-i18n-and-screenshots.md) (merged in #213; `v0.0.34` published)
- [Release 0.0.34](2026-12-04-release-0.0.34.md) (published 2026-11-30UTC as unsigned experimental app-only prerelease)
- Evidence for active and archived plans stays in `evidence/`, because many records
  link to it.

The [future-plan index](../future/README.md) is deferred backlog, not an implicit
queue. Archived plans: [archive index](README.md).

## Next action

### PR 215 dependency repair (2026-11-30)

ENG-02/05: both Windows jobs fail at `webview_keys.rs` because Tauri's
updated controller uses WebView2 COM 0.39.1 while the shell pins 0.38.2.
Align the direct COM and windows-core pins with Tauri, regenerate the lock,
then run shell compilation/Clippy, formatting and documentation checks before
pushing to the existing PR and monitoring its complete CI run. The real
controller call is the compile-time regression gate for incompatible COM types.
Preserve unrelated untracked preview files. No hardware or driver changes.
Rollback: revert the dependency alignment; this restores the known build failure.
Windows local validation passed: `cargo check --manifest-path src-tauri/Cargo.toml
--all-targets --all-features`, shell Clippy with the same targets/features and
`--locked -- -D warnings`, both Rust formatting commands and their check modes,
documentation acceptance (346 files/2028 links), the packaged browser-key guard
test and `git diff --check`. The lock removes the incompatible old COM/Windows
packages without upgrading other packages. Both failing job annotations and the
aggregate annotation report only the recorded build failure. Live audio and
packaged UI were not run locally; release/build qualification remains with
[PR 215 CI](https://github.com/MrDesjardins/audiorouter/pull/215).

`v0.0.34` is published as an unsigned experimental app-only prerelease
([record](2026-12-04-release-0.0.34.md)). Next when the owner finishes playing: continue
the virtual-cable driver `0.3.0` track ([driver sign-once](../active/driver-sign-once.md)),
and optionally run the default-pipe smoke and attended UI/audio checks (F1/F3/F6)
on the `0.0.34` shell. Attended scaling, audio/device checks, clean Defender/MOTW,
a second PC, human language/UX studies and signing remain open. The eight-hour
soak remains deferred.

PR #215 has merged. Both default-pipe smoke checks later passed against
the published installer payload. Browser trust, first launch and default
uninstall were exercised in VirtualBox. The native 125% live scaling change
exposed new clipping that cleared on window resize, so F3 remains open.
The guest could not exercise F1/F6. See
[post-publication qualification](2026-12-04-release-0.0.34.md#post-publication-qualification-2026-11-30)
for the evidence, Defender limitations and remaining independent gates.

### Native DPI retest

UI-02/12/17/36 and L10N-07 (F3): refresh the editor WebView bounds from the
actual native client size after Windows processes a scale change. Rebuild
the embedded shell, run packaged smoke, and compare the published shell and
the candidate through the same VirtualBox live scale change without resizing
the native window. Repeat the display matrix and F1/F6 where the guest
hardware supports them. Roll back by reverting the shell event handler.

The local candidate passed the 100% ↔ 125% live regression in VirtualBox.
The published shell failed the 125% → 100% transition in the same guest.
The [native retest record](2026-12-04-release-0.0.34.md#native-dpi-retest) contains
the regression procedure and the remaining qualification gates.

The owner approved opening the PR after the requested qualification is
complete. Keep the PR unopened while the remaining gates are open.

The [clean Defender retest](2026-12-04-release-0.0.34.md#clean-defender-retest) failed
on the published installer with current definitions and no exclusions.
The [WiX MSI comparison](2026-12-04-release-0.0.34.md#wix-msi-comparison) passed scan,
browser download, install, launch and uninstall with the same app binaries
and Defender definitions. The owner requested a path independent of a new
Microsoft submission. App-only MSI distribution still needs installation
scope, NSIS migration and distribution-origin qualification.

### App-only per-user MSI qualification

DIST-01/02/03/07/08 and RQ-04: build a local per-user WiX candidate from
the verified 0.0.34 app payload. Keep binaries outside the data directory
and separate from the legacy NSIS install path. Verify Windows Installer
validation, standard-user installation, retained data, restore and clean
Defender in a disposable Windows guest. Compare public-origin results before
changing the download link. Rollback is MSI removal followed by restoration
of the previously qualified package and preserved user data.

The [per-user prototype](2026-12-04-release-0.0.34.md#per-user-msi-prototype) passed
the signed-in standard-user NSIS-to-MSI migration and database rollback
in VirtualBox. Next: qualify a reproducible release build with WiX
validation and the missing-WebView2 case, then test that exact artifact
from the intended download origin.

### 0.0.35 app-only MSI release

The owner approved an app-only MSI release and its pull request. Build the
package through the versioned release pipeline, verify its exact hash and
standard-user lifecycle on Windows, and check its browser-download Defender
result. Preserve the NSIS driver profile and keep the published link on its
existing path until the candidate passes. A missing WebView2 runtime should
produce an actionable prerequisite message. Roll back via MSI uninstall and
the previous installer with the preserved database backup.

The 0.0.35 app-only MSI from `fc2d033e439d1db861ba70b9c2dc87982ece9c19`
passed artifact verification. Its SHA-256 is
`91aa8e349584780dd9b51d3fb8060f976565b8b5f40803f55638a0109aa573e4`.
On VirtualBox guest `AR-MSI-035-Qualification` (Windows 11 build 26300,
unchanged), Edge downloaded the package from the host test server with
`ZoneId=3`. Edge displayed an uncommon-download warning. Defender engine
`1.1.26110.3` with definitions `1.463.549.0` logged no detection or
quarantine during download, standard-user installation, first launch, or
uninstall. AudioRouter opened to the first-run route picker and identified
itself as 0.0.35. Uninstall, reinstall, and repair returned exit code 0.
Uninstall removed the shell binary and all three operations preserved the
database hash. Screenshots and the runtime-absent MSI log are in
[2026-11-30-msi-0.0.35](../active/evidence/2026-11-30-msi-0.0.35).

On `AR-MSI-035-WebViewAbsent`, an offline clone of the known runtime-absent
snapshot on the same Windows build, the identical MSI exited 1603 from
`LaunchConditions`. The MSI log directed the user to the official Evergreen
Runtime page. No app shell was installed. This was a silent installer run.
The installed CLI returned exit code 0 from `status` on the runtime-present
guest after repair.

PR #218 tracks implementation and CI. Keep the exact tested artifact for
the draft after CI and merge. Do not rebuild and assume the resulting MSI
has the same Defender result. The default-branch ancestry of the reviewed
source revision, draft asset hash, and GitHub-origin Defender result are
recorded below. The prior migration
and rollback trial used the 0.0.34 MSI prototype. The same lifecycle now
passed with the exact 0.0.35 MSI and the retained 0.0.32 NSIS package. Both
versions displayed the saved Compressor node on the canvas. A raw copy of
the SQLite file let newer WAL state replay or missed the saved route. The
successful rollback used the 0.0.32 CLI to make a validated backup before
upgrading. After MSI uninstall, the test moved the newer database and its
matching WAL/SHM out of the way while the app was stopped, restored the
validated backup to an empty destination with the older CLI, and relaunched
0.0.32. Defender reported zero detection or quarantine events during these
steps. See `msi035-new-saved-route.png` and `msi035-rollback-route.png` in the same
evidence folder.

PR #218 passed CI and merged. The `v0.0.35` tag identifies the exact
reviewed source commit on `main`. A draft prerelease is staged on GitHub.
All 15 GitHub asset digests matched the local files, including the exact
MSI tested in VirtualBox. Edge fetched the MSI from
`release-assets.githubusercontent.com` through the draft asset URL. The
download matched the local SHA-256, kept `ZoneId=3`, and showed an
uncommon-download warning. The standard user installed it and launched
the saved route from the setup wizard. Defender logged zero 1116/1117
events from download through launch. Windows stayed on build 26300.
Screenshots: `msi035-github-downloads2.png`, `msi035-github-installed.png`,
and `msi035-github-launched.png`.

Published [v0.0.35](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.35)
as a public app-only prerelease at the owner's request. The unauthenticated
GitHub feed lists the release and its MSI. The unauthenticated public MSI
download matches the VirtualBox-tested hash. The 25 updater tests pass.
Running the tagged update selector against the public feed confirmed that
0.0.35 reports current and that its MSI-aware selector finds the release
when given an older version. Test entries for a future release verified both
MSI and EXE support. The 0.0.34 selector skips the MSI-only release because
it requires an EXE. The release notes document the one-time manual upgrade.

### In-app MSI update with background download (owner decision 2026-11-30)

**Decision.** The owner chose to keep the per-user MSI and make updates
restart-only: download and verify the newer MSI in the background, then
install when the user chooses "Restart to update". The owner then added
that users must be able to turn background downloads off. Off restores the
notice-only behavior: the release link only, with no download. The default
is on. This authorizes the relevant part of
[the auto-update plan](../future/auto-update-tauri.md). UI-18, PROD-06 and
SEC-11 are updated to match. Requirements: UI-18, UI-17 (reserved slots),
PROD-06, SEC-11.

**Design.** The decisions previously listed as open are settled as follows:
- **Signature:** the Tauri updater plugin (Rust side only, with no JavaScript
  updater capability) uses minisign.
- **Feed:** a `latest.json` asset per release, built by the shell from a
  validated `vX.Y.Z` tag, at
  `github.com/MrDesjardins/audiorouter/releases/download/<tag>/`. The UI-18
  list check still discovers releases, because GitHub's `latest` URL skips
  prereleases.
- **Feed contents:** the feed lists only `windows-x86_64-msi`. An NSIS install
  can never pull the MSI.
- **Updating copies:** only a shell bundled as MSI that has a configured key
  updates itself. Development builds and NSIS installs stay notice-only.
- **Staging:** the MSI is staged in `<database dir>/updates` and verified again
  before install.
- **Restart:** runs Quit's `system.quit` finalization. A refusal installs
  nothing. The restart is also refused while a foreign process runs from the
  install folder (to avoid msiexec's `/promptrestart` reboot). The run marker
  is removed and the tray icon cleared in `on_before_exit`.
- **Install:** `msiexec` runs in passive mode without elevation, and
  `AUTOLAUNCHAPP` reopens the new build.
- **API surface:** no REST/MCP method. Replacing the build is reserved to the
  person at the window, so AUTO-18 does not apply. `update_core.rs` is now
  superseded and left inert; deleting it is the owner's call.

**Code.** `src-tauri/src/app_update.rs` holds the feed, staging, phases,
cancel, install and blocking-process check. `main.rs` holds the
`update_install` command and the `finalize_for_exit` helper shared with Quit.
The UI side is `ui/src/appUpdate.ts`: the hook and the background preference
`audiorouter.ui.update-background-download`. `UpdateNotice.tsx` adds the
restart button, the reserved install line and the toggle. Strings exist in
en, fr and zh-Hans. Release tooling: `tools/release/update-feed.mjs` signs
and checks, `prepare-artifacts.ps1` signs the final MSI and writes
`latest.json`, and `verify-artifacts.ps1` checks the feed against the
configured key. Both workflows run the feed tests, and the manual release
passes `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.

**Defect found and fixed: the MSI shipped an unmarked exe.** Tauri patches
the `__TAURI_BUNDLE_TYPE_VAR_*` marker for its own MSI and then restores the
exe. Our relink in `build-per-user-msi.ps1` packaged that restored copy, so
the 0.0.35 MSI's exe reads `UNK`, and such an exe would never update itself.
The script now writes a copy marked `MSI` and packages it, which was
verified against the real 0.0.35 WiX source. `prepare-artifacts.ps1`
unpacks the built MSI (`msiexec /a`) and refuses one whose exe is not
marked `MSI`. Consequence: 0.0.35 itself cannot update in the app. The first
self-updating copy is the first release built with this fix and a key.

**Review fixes (2026-11-30).**
- The page passes a target with three states. An update means stage it.
  `null` means the check answered "nothing newer" (for example after
  switching to stable releases only), and the staged file is discarded.
  `undefined` means not known yet (startup, failed check), and nothing is
  discarded.
- Turning the daily check off also stops and discards downloads.
- The shell starts a new download when a different newer version is asked
  for (`prepare_decision`).
- On startup it deletes staged installers that are not newer than the
  running version, including `.partial` files.
- If msiexec fails to launch after the exit hook has already run,
  `exit_prepared` makes the app exit cleanly instead of running half shut
  down.

**Validation so far (2026-11-30, host):** shell Clippy (all features) is
clean. All 196 shell tests pass, with 4 ignored. Nine of them are in
`app_update` and include cancel against a late download report,
blocking-process selection, and pruning at startup. All 1,246 UI tests pass
(`npm test`), 25 of them in `appUpdate.test.tsx`. These cover background on
(downloads, restart), background off (cancel, notice only), switching the
setting both ways, the toggle disabled when unsupported, the daily check
being off, a switch to stable only, and a startup that keeps the staged
file. Mutations fail them: ignoring the background setting fails 3, and
keeping a staged file after "nothing newer" fails 2. UI
format and lint are clean, the i18n check passes, and docs validation
passes. `test-prepare-artifacts`, `test-app-only-release`, and the cargo-deny
licenses and bans checks pass. Node feed tests: 5 pass. They use real `tauri signer sign`
signatures from a throwaway test key, and cover a wrong key, tampered bytes,
a forged trusted comment, and a feed with a generic target.
`test-update-feed-artifacts.ps1` and `test-verify-artifacts.ps1` pass.
Project cargo-deny passes. The updater uses `native-tls` (schannel), because
the default rustls/ring stack carries ISC licenses outside `deny.toml`.

**Shell smoke test (2026-11-30, debug build with embedded UI).** The shell
ran from an isolated LOCALAPPDATA, database and WebView profile, and the page
was driven over CDP. It started with the plugin registered and logged no
errors. `update_status`, `update_prepare` and `update_cancel` answer
`unsupported/notMsiInstall`, as expected for a non-MSI build. A URL passed as
the tag is refused, and `update_install` refuses with nothing staged. The
page's own `plugin:updater|check` is denied ("not allowed"). Quit through the
shared `finalize_for_exit` logged `system.quit` as `stopped`, the process
exited, and the `.running` marker was removed.

Rerun after the review fixes (2026-11-30, debug build with `custom-protocol`
and the current `ui/dist`):
- A fresh database with no `updates` folder started silently, gave the same
  command answers, and logged no `outcome":"error"`.
- Quit exited and left no `.running` marker.
- A relaunch with `AudioRouter_0.0.1_x64.msi`, `AudioRouter_0.0.35_x64.msi`,
  `AudioRouter_0.0.20_x64.msi.partial`, `AudioRouter_99.0.0_x64.msi` and
  `notes.txt` staged kept only the 99.0.0 installer and the unrelated file.

**Header and panel layout (UI-17).** Finishing a background download swaps
"X available" for "Restart to update to X" with no user action, which moved
the donation button. Both labels now share one grid cell (`.update-slot`),
with the inactive label hidden but still taking space.

The install line reserves `3em`, because a fallback glyph made the
two-line failure text 39.2 px against 37.8 px for two plain lines.

`ui/e2e/in-app-update.pw.ts` checks this in dark, light and high-contrast,
in en, fr and zh-Hans. Its stand-in shell steps the phase from downloading
to ready and requires an identical header box. It requires one install-line
height and one panel height across ready, downloading, failed, idle and
unsupported. It also checks that background off shows the plain notice and
never prepares a download.

10 tests pass, and `update-notice` and `update-entry-policy` (7) still pass.
Collapsing the hidden label (`display: none`) fails the header assertion.
The screenshots were reviewed (fr failure text, light ready panel,
high-contrast header).

**Not yet run (blocks calling it done):**
1. (Done 2026-12-01.) The updater key was generated with `tauri signer
   generate --ci`. It lives in `%USERPROFILE%\.audiorouter-signing`
   (`audiorouter-updater.key`, `updater-key-password.txt`,
   `audiorouter-updater.key.pub`), which only the owner's account can read.
   The public key is in `plugins.updater.pubkey`. Both repository secrets are
   set. The owner must keep an offline backup of the key and its password:
   GitHub secrets cannot be read back.
2. (Mostly done 2026-12-01, VirtualBox `AR-MSI-035-Qualification`, standard
   user, evidence in
   [2026-12-01-msi-update-ab](../active/evidence/2026-12-01-msi-update-ab).)
   - **Builds.** B is the real 0.0.35 per-user MSI. It was signed from the key
     store with `--app-version`, and `verify-artifacts` passed (MSI sha256
     `e94041a9…0de51`). A is a 0.0.34 build from the unpushed, never-merge
     branch `test/update-a-0.0.34`. That branch turns on `update-test-feed` and
     `dangerousInsecureTransportProtocol` so A can read the host's http feed
     (item 6). The release config is unchanged.
   - **Download.** A's own daily check found v0.0.35 on the host feed,
     downloaded it, and accepted the version-bound signature with
     `requireSignedVersion` on (`feed-requests.log`).
   - **Install.** Pressing "Restart to update" in the header did the full
     update. 0.0.34 stopped its backend (`system.quit` logged "stopped") and
     closed. msiexec installed B and reopened 0.0.35 by itself, so
     `AUTOLAUNCHAPP` fires, and there was no reboot prompt. The "Clean up my
     mic" route survived and the staged MSI was pruned. This ran twice. The
     route also survived an MSI uninstall and reinstall.
   - **Clean start after an update.** After each clean update, 0.0.35 started
     with no `shell.previousProcessInterrupted` and its audio service running
     (`guest-shell.jsonl`: pid 6388 after the quit at …5494265, pid 10212
     after …5866288). The third update (pid 4072) started in safe mode. It
     inherited that from 0.0.34 pid 1604, which was in safe mode before the
     update.
   - **Why some 0.0.34 starts were interrupted.** Every 0.0.34 start logged
     as interrupted, and the safe-mode entries that followed, came from the
     harness forcing 0.0.34 back on. It killed the running app and
     reinstalled the old MSI. None of them followed an in-app update.
   - **Tampered feed.** With the MSI's last byte flipped, the update ended in
     `failed/download` and nothing was staged.
   - **Busy refusal.** A copy of `ping.exe` running from the install folder
     stood in for another AudioRouter program. The header showed "Update not
     installed: close these AudioRouter programs first…" naming it, and
     nothing was installed. The shell log shows `shell.updateInstall`
     `notInstalled` (…6639781) and no `system.quit`. Requests then failed
     with `transportError` for about 8 minutes, in the CPU-starved guest.
     After that the same backend answered `sessions.get` (…7117795), so the
     refusal did not stop it.
   - **Not qualified.**
     - A real AudioRouter program (MCP CLI, plugin worker) as the holder. In
       this harness each one exits at once when no client is attached.
     - How long the refusal takes on a responsive machine. The guest was
       CPU-starved, and the refusal took about 2 minutes. The UI's "Status
       unavailable" during that run came from stale polls (`staleSnapshot`),
       not from the update path. An `events.subscribe` `transportError` at
       …6464447 shows this. It came about 3 minutes before the update
       request.
     - A feed served over https.
3. (Done 2026-11-30, see "Header and panel layout" above.)
4. (Done in #221, published with 0.0.36.) The site download FAQ (en, fr, zh-Hans) now
   says what the updater does. It no longer says that the app never downloads
   anything.
5. (Done 2026-12-01.) A local `prepare-artifacts.ps1 -AppOnly -PerUserMsi`
   ran with no `TAURI_SIGNING_*` variables set. It loaded the key from the
   store and signed the final MSI. It wrote `latest.json`, and
   `update-feed.mjs check` and `verify-artifacts.ps1` passed on the output.
   The MSI's exe carries the `MSI` bundle marker. A wrong or missing password
   fails within about a second ("Wrong password for that key") and does not
   wait for input. The store's refusal of a mismatched `.pub` has not been
   exercised.
6. (Done 2026-12-01.) The VM's test build A turned on
   `dangerousInsecureTransportProtocol` in the test-only branch, never in the
   release config.

**Known limit: downloads need the window.** The daily check runs in the
page, so a download starts only while the editor window is open. Downloads
do not run while the app sits in the tray with the window closed.

**Version-bound signatures (2026-12-01).** Tauri CLI 2.12.4 writes the
version into the signed trusted comment when given `--app-version`.
`prepare-artifacts.ps1` passes it, and `plugins.updater.requireSignedVersion`
is on, so the updater refuses a signature that names no version or another
version. This stops a feed from pairing a new version number with an older
signed MSI. `update-feed.mjs check` enforces the same rule, and the fixtures
include unversioned and wrong-version signatures. Only the repository owner
can upload a release asset.

**Rollback.** Remove the `plugins.updater.pubkey` value, or delete a
release's `latest.json`. Copies fall back to the notice. Users can reinstall
the previous MSI from its release page.

**Next action.** The owner backs up the signing key and its password
offline. Then run `manual-release.yml` once with the repository secrets, to
qualify the CI signing path. Before the first updater-enabled release,
optionally repeat the busy refusal with a real AudioRouter program as the
holder.

### 0.0.36 release, the first that updates itself (owner request 2026-12-01)

The owner asked for every MSI change on `main` and for a release that uses
the in-app update. 0.0.35 shipped before #219, so 0.0.36 is the first build
with the updater. It publishes `latest.json`, which carries the MSI's
version-bound signature inline; no separate `.sig` asset is uploaded. Users
install it by hand once, and the first in-app update happens at 0.0.37.

- **Branch `release/v0.0.36`.**
  - The uncommitted 0.0.35 release records from the main checkout are
    ported, with their screenshots in
    [2026-11-30-msi-0.0.35](../active/evidence/2026-11-30-msi-0.0.35).
  - The release notes now have 0.0.35 and 0.0.36 entries.
  - The site FAQ wording is fixed.
  - The workspace version is bumped to 0.0.36, changing only `audiorouter-*`
    lock entries.
- **Release steps.** After the PR merges, tag the merge commit `v0.0.36`.
  Build the draft from a clean worktree at that tag with
  `create-draft-release.ps1 -AppOnly -PerUserMsi`. This is the local path
  tested on 2026-12-01. The CI workflow last failed on 2026-11-20, for a cause
  not yet found.
- **Draft checks.**
  - `verify-artifacts` passes.
  - `update-feed check` passes, with the signature bound to 0.0.36.
  - The MSI marker is present.
  - The embedded UI is newer than the last UI change.
  - The GitHub asset digests match the local files.
  - VirtualBox: a standard user installs from the GitHub download with
    Defender on.
- **Publishing** waits for the owner.
- **After publishing:**
  - fetch the public `latest.json` and `.sig` over https and check them
    against the configured key;
  - confirm that an installed 0.0.36 reports itself current.
- **Rollback.** Delete `latest.json` from the release. Installed copies then
  fall back to the notice. Unpublish the release if needed. 0.0.35 stays
  available.

**Results (2026-12-01/02).**
- **PR #221 merged** as `d5c750c94` with every CI check green and no
  annotations. While it was open, the dependency check found GHSA-37g9-w4hg-h9qr
  in the Stream Deck plugin's `ws` 8.22.0, which ships with each release. Only
  that lock entry moved, to 8.23.1, and the plugin's 35 tests pass.
- **Tag and draft.** `v0.0.36` was tagged on the merge commit, whose tree is
  identical to the reviewed head `c9b431f91`. The draft was built on the
  owner's PC with `create-draft-release.ps1 -AppOnly -PerUserMsi`, signing
  from the key store. `verify-artifacts` passed.
- **Draft checks.** The draft has 16 assets, and their GitHub digests all match
  the local files. MSI SHA-256:
  `ae8dbd72a8ce5d0b6c59524e35f0a7b45a8989c9e4746258ac047b59727da0b2`.
  `update-feed check` passed against the configured public key. The trusted
  comment is `file:AudioRouter_0.0.36_x64.msi version:0.0.36`. The packaged
  shell carries the MSI bundle marker, and its embedded UI includes the
  "Restart to update" strings.
- **VirtualBox check: not run.** `AR-MSI-035-Qualification` stopped at
  "Customizing features for you, 100%" during Windows servicing on two boots
  from `before-update-ab-20261201` (about 40 minutes in all). The VM was
  powered off and restored. No standard-user install or Defender result
  exists for this exact MSI.
- **Published 2026-12-02 01:37 UTC by the owner**, first as a full release.
  The owner then marked it a prerelease, like earlier versions. The default
  update channel counts prereleases. Stable-only users are not offered it.
- **Public https checks.**
  - The public MSI download matches the hash above.
  - The public `latest.json` passes `update-feed check` against the public key
    on `main`.
  - The unauthenticated GitHub release list puts v0.0.36 first with its MSI,
    which 0.0.35 copies will offer as a manual upgrade.
- **Status after the December 3 qualification:**
  - an installed 0.0.36 reporting itself current: passed in the earlier clone;
  - the first real in-app update, which comes with 0.0.37.

**Next action.** The 0.0.36 signed-in standard-user install/upgrade, retained
route and current-version checks now passed in the earlier disposable clone;
see [December 3 evidence](../active/evidence/2026-12-03-msi-036-qualification.md).
After the separately authorized 0.0.37 release exists, confirm that installed
0.0.36 downloads it, shows "Restart to update", and reopens as 0.0.37 with its
routes. That real-feed update is still open. This qualification does not
authorize publishing 0.0.37.

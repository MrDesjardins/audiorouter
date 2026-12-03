# Active plan — current priorities (2026-11-24)

## Latest native UI qualification (2026-12-02)

**F1, F3 and F6 passed** on the rebuilt local 0.0.35 candidate
`e327991d...6a680`: physical unplug/manual recovery, actual sleep/wake and
post-wake Play, native 150%/200% normal/narrow theme/language matrices, and
continuous audio through language changes. Windows restored to 100%.
The retest found and repaired the simple endpoint route's stale running state
and unnamed loss alert. A transient resume inventory error and exact build
limitations are retained in the [evidence](evidence/2026-12-02-native-ui-qualification.md).
The fixes remain local and unpublished; no PR was opened. Do not treat the
older F1/F3/F6 "unrun/open" entries below as current. Other hardware, driver,
signing, participant/fluent-review and independent grading gates stay separate.
Next: review/integrate these local changes; the next product track remains
the [driver compatibility run](driver-sign-once.md#2026-11-30-protocol-12-host-qualification-w0-a3a5).

## Where things stand

On 2026-11-24 the owner asked to finish the active plans and archive them. Every
plan whose remaining work needs a person moved to `docs/plans/archived/`; those
gates, including **failed** checks, are in one file:
[human-gated tasks](human-gated-tasks.md). Archiving passed none of them. The
previous version of this page is
[kept as history](../archived/2026-11-24-active-plan-history.md), and older logs
are in [the November 16 history](../archived/2026-11-16-active-plan-history.md).

No feature below is release-ready. The previous app-only candidate is 0.0.32,
unsigned, experimental and unpublished; the virtual-cable driver (RC 0.2.5) is a
separate track whose Stage A is **not passed**. A fresh 0.0.33 app-only candidate
is integrated and locally qualified (unsigned, unpublished) in
[next app-only candidate](app-candidate-integration.md); it is not release-ready.
After #208 merged, a second 0.0.33 app-only build from `caf2f8b75` passed the
portable suites, artifact verification, first launch and all eleven packaged
shell cases. See [post-#208 evidence](evidence/2026-11-28-app-candidate-208.md).

This change also fixed a defect: after AudioRouter restarts, repeating an old Play
or recording request with the same idempotency key no longer answers "running" for
audio that stopped. It is refused and starts nothing (API-07). The 0.0.32 bytes
predate the fix; the 0.0.33 candidate includes it.

## Current priorities

Owner-authorized driver continuation, night of 2026-11-28/29, ended with
the VM and owned workloads stopped. [Campaign record](../archived/2026-11-29-driver-night.md):
six-hour tagged pool and both fuzz controls passed; final short two-boot
rehearsal was interrupted by a VM stall. Host-load windows now survive
reboots with focused regressions and real guest evidence. Next: W1/D3
frame-clock and live-update/restart decisions; continuity and long-run
memory/signing gates remain open. Driver release remains gated.

The 0.3.0 development branch now passes host qualification for bridge
protocol 1.2 (W0 A3–A5). The next driver check is the three-pair VM
compatibility run after preserving any needed guest diagnostics.
See the [driver plan](driver-sign-once.md#2026-11-30-protocol-12-host-qualification-w0-a3a5).

Owner requested the next non-driver work on 2026-11-27. Backend A5-A9 baseline
investigation is in [recovery-state consistency](recovery-state-consistency.md);
the owner approved all five repairs, now implemented and locally verified
([evidence](evidence/2026-11-27-recovery-state-consistency.md)) and merged in #199.
One attended PD200X capture unplug/recovery cycle passed; broader hardware gates
remain open.

Owner-selected work (2026-11-27): the frontend spacing/error port, accessibility
checks and fresh app-only build qualification are in
[frontend and app qualification](ui-app-qualification.md); #201, #203, #205 and
#206 are merged. Driver work is excluded. The owner's answers to A1–A4 and
A12–A18 are in [owner decisions 2026-11-27](owner-decisions-2026-11-27.md).

1. **Owner gates.** Take any task from [human-gated tasks](human-gated-tasks.md).
   The first virtual-cable task is D1 (sign in to AR-DriverTest on a quiet PC).
2. **CABLE-A continuity (ARCH-08, CAP-04, NFR-03).** Passed on the measured
   signal 2026-11-28/29: 3 of 3 `gain` and 3 of 3 ten-tool runs, read-only
   preflight before each, 0 routed glitches and a clean reference; the
   2026-11-24 failures did not reproduce. A shell from the attended frontend
   qualification and Discord/Teams processes were present but held no session on
   the tested endpoints, so the isolation proof is the per-run preflight, not
   process absence. Record:
   [C1 isolated repeat](evidence/2026-11-28-c1-cable-a-continuity.md).
   The CABLE-B 8-channel decision and the licensed latency-changing plugin run
   remain open in [code review fixes](code-review-fixes.md).
3. **API-07 and the 0.0.33 candidate.** The fresh local app-only build includes
   the fix, recording opt-in, `sessions.rename`, the A3 bus-list tools, the
   frontend port and its aa95a6394 spacing fix, recovery repairs, site wording and
   A4 output widening. The 7.1 continuity evidence is merged in #206. It is
   updated to current `main`, qualified with isolated profiles and
   unsigned/unpublished; publication remains an owner decision (E1).
4. **Frontend port and qualification.** The port from `improve/ui-spacing-errors`
   (`d61bfb7d4`) is adapted to current localization and is on `main` through #200
   and #205; the 0.0.33 candidate branch also contains it, with
   browser/native/installer evidence in the [execution plan](ui-app-qualification.md).
   Attended Narrator and tray/native localization passed on the earlier 0.0.33
   shell. F3 failed on French status-pill overflow; F1/F6 were unrun and F2
   remains skipped. See [attended evidence](evidence/2026-11-28-attended-ui-gates.md).
5. **Nightly upkeep.** Read each failed nightly from its retained evidence; coverage
   rows collect for the A10 and A11 decisions.

6. **Signing: waiting for OSSign until 2027-03-05** (owner decision 2026-11-25, no
   purchase meanwhile): task B1 in [human-gated tasks](human-gated-tasks.md).

## Open owner gates

All owner, hardware, purchase, listening and VM gates are in
[human-gated tasks](human-gated-tasks.md). Mocks and portable tests must not stand
in for them.

## Active plan index

- [Human-gated tasks](human-gated-tasks.md)
- [Frontend and app-only qualification](ui-app-qualification.md)
- [UI quality Round 33](ui-quality-round-33.md)
- [Next app-only candidate integration](app-candidate-integration.md)
- [One driver, signed once](driver-sign-once.md): cables, performance and stability before signing (accepted 2026-11-25, freeze 2027-01-24);
  its [W0 inventory](driver-irreversibility-inventory.md) is approved (driver edits still wait for D2), hours are collected with the [driver soak](../../operations/virtual-cable-soak.md)
- [Code-review fixes](code-review-fixes.md)
- [Website refresh: screenshots, appeal, French and Simplified Chinese](website-i18n-and-screenshots.md) (merged in #213; `v0.0.34` published)
- [Release 0.0.34](release-0.0.34.md) (published 2026-11-30UTC as unsigned experimental app-only prerelease)
- Evidence for active and archived plans stays in `evidence/`, because many records
  link to it.

The [future-plan index](../future/README.md) is deferred backlog, not an implicit
queue. Archived plans: [archive index](../archived/README.md).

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
([record](release-0.0.34.md)). Next when the owner finishes playing: continue
the virtual-cable driver `0.3.0` track ([driver sign-once](driver-sign-once.md)),
and optionally run the default-pipe smoke and attended UI/audio checks (F1/F3/F6)
on the `0.0.34` shell. Attended scaling, audio/device checks, clean Defender/MOTW,
a second PC, human language/UX studies and signing remain open. The eight-hour
soak remains deferred.

PR #215 has merged. Both default-pipe smoke checks later passed against
the published installer payload. Browser trust, first launch and default
uninstall were exercised in VirtualBox. The native 125% live scaling change
exposed new clipping that cleared on window resize, so F3 remains open.
The guest could not exercise F1/F6. See
[post-publication qualification](release-0.0.34.md#post-publication-qualification-2026-11-30)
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
The [native retest record](release-0.0.34.md#native-dpi-retest) contains
the regression procedure and the remaining qualification gates.

The owner approved opening the PR after the requested qualification is
complete. Keep the PR unopened while the remaining gates are open.

The [clean Defender retest](release-0.0.34.md#clean-defender-retest) failed
on the published installer with current definitions and no exclusions.
The [WiX MSI comparison](release-0.0.34.md#wix-msi-comparison) passed scan,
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

The [per-user prototype](release-0.0.34.md#per-user-msi-prototype) passed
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
database hash. Screenshots are in `target/qualification-v0.0.34/msi035-*.png`.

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
steps. See `msi035-new-saved-route.png` and `msi035-rollback-route.png`.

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

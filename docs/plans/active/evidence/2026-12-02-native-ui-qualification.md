# Native UI qualification continuation (2026-12-02)

## Final result

F1 (physical unplug/recovery and actual sleep/resume), F3 (native scaling
matrix) and F6 (language changes during live audio) passed on the rebuilt
local 0.0.35 candidate `e327991d...6a680` identified below. This qualifies
these checks on that executable, not the published 0.0.35 installer bytes
or all M05/M08 requirements. The repairs remain local and unpublished.

## Scope and environment

Owner requested reconciliation and completion of F1/F3/F6, confirmed an
attended audio window, and listened during the language test. Windows 11
Home build 26300 supports S3 sleep (`powercfg /a`). Source checkout HEAD:
`fc2d033e4`; existing uncommitted DPI handler and release-plan edits preserved.
Tested executable is the previously qualified local DPI candidate, version
0.0.34, SHA-256
`027257945422e3c253ad9d3c05e900881066851646e9084b80632e096fc7959d`.
This is not the published 0.0.35 installer payload.

## F6 language during audio

Attended cycle English -> French -> Simplified Chinese -> English completed
through Settings > Appearance in the real packaged WebView. The header
remained Audio running / Audio en cours / 音频正在播放. The saved route remained
selected with Save disabled; no route, parameter or playback control was used.
The owner reported: "No change; audio stayed continuous".

Deviation from the disposable-route procedure: this bounded presentation-only
check used the owner's already playing session. English and Dark were restored.
No recording or audio payload was collected. The connected AudioRouter MCP
could not provide independent backend snapshots (tunnel client not seen for
300 seconds); the native UI remained available. Read-only log audit from
20:40 local through the completed cycle found 14 backend health records,
zero backend error outcomes, and zero new shell RPC records. Native UI
and owner listening evidence support a pass on this candidate. Summary
files: `target/native-ui-qualification-2026-12-02/backend-language-audit.json`
and `shell-language-audit.json`. No canonical before/after API export was
available, so graph preservation is supported by saved UI state and the
absence of graph-edit RPCs, not by a canonical document comparison.

The later source inspection explained the Quit observation: Quit arms a
second click for five seconds, and the observation intervals exceeded that
window. This does not establish a product defect.

## Qualification session

### F1 reproduction and repair

In isolated profile `target/native-ui-qualification-2026-12-02/isolated`, the
owner granted device access and heard PD200X -> neutral gain -> Focusrite.
Removing PD200X produced a persistent red generic loss alert while the header
still said Audio running. Reconnection did not restore sound automatically.
The simple native endpoint adapter has no automatic recovery offer; its worker
was stopped without retiring its session runtime. Multi-path recovery is a
separate path and is preserved. The saved route remains revision 1 with the
same explicit endpoint IDs (`route-unplugged.json`).

The guarded native-worker regression failed before the repair: status.get
returned activeSessionIds [session] after a Removed notification. With the
repair it passed, including status through ControlPlane::dispatch, unchanged
graph, runtime.stopped and bindingInvalidated events, and a dispatcher rebind
followed by explicit restart. Two intermediate attempts exposed test setup
errors (preparing an already-attached worker and an unsupported rebind
idempotencyKey); both were corrected to the actual adapter request.

The UI regression failed before the message repair because the French alert
omitted Microphone (PD200X). The event handler now reads inactive inventory,
names missing bound devices and retains a generic fallback when enumeration
fails. All three catalogs explain same-device reconnection and manual restart
when audio does not recover. The handler reads current bindings through
useEffectEvent; it does not restart its polling timer on telemetry renders.

Resumed after owner-stopped Computer Use and explicit "continue": Windows
control library suite 542 passed/32 ignored; focused UI 119 passed; typecheck,
lint, control Clippy across targets/features, Rust format checks, localization
(3,825 messages) and contract drift (157 methods/38 kinds/25 event categories)
passed. The separately invoked guarded live regression passed 1/1.

Production UI build passed with two warnings retained for review: the shared
application (606 kB) and message-catalog (967 kB) chunks exceed Vite's 500 kB
advisory, and the dependency react-compiler-runtime carries a module-level
"use no memo" directive Rolldown may omit. No React compiler configuration is
changed here; these are bundle/performance follow-ups, not evidence of a native
qualification pass. Packaged startup and native behavior were exercised below.
No source NodeKind, public method or API contract changed.

### Rebuilt native retest

Built a separate `cargo rustc --locked --release --manifest-path
src-tauri/Cargo.toml --features custom-protocol --bin audiorouter-shell --
-C extra-filename=-native-qualification` executable after the UI build.
The candidate at `target/native-ui-qualification-2026-12-02/candidate/`
is version 0.0.35, 27,910,656 bytes, SHA-256
`e327991dca4f76262e7c982d42f963011ff75b2560a3341b9b824dfbc8b6a680`.
Shell timestamp 21:20:59 follows embedded UI 21:19:15. Existing companions
were copied beside it; plugin behavior is unchanged and unexercised here.
Shell all-target/all-feature Clippy passed. Packaged smoke passed with
isolated state (`repaired-smoke/result.json`).

The owner heard the test mic and unplugged PD200X. The rebuilt shell changed
its header to Audio stopped and displayed a persistent red alert naming
Microphone (PD200X Podcast Microphone). Screenshot:
`shots/f1-repaired-unplug.png`. The canonical exports before unplug, after
unplug and after recovery have identical SHA-256
`bb7a849ccb469957c8b84205335a813381221bdb1cba80b23733053dcf45e94d`.
Only the original input/output IDs remain bound, revision 1.

Two early manual Play requests after reconnect were refused with "capture
endpoint is not active". A subsequent read-only Windows inventory showed the
same PD200X ID active; retry then succeeded (`nativeEndpoints.rebind`, followed
by session.start generation 2). The owner confirmed microphone sound returned.
These two refusals remain recorded, not counted as unexplained backend errors.
There was no automatic restart for this simple endpoint route and no device
substitution. The repaired unplug/manual-recovery portion of F1 passes;
physical sleep/resume was completed afterward as recorded below.

Windows Display Settings selected the primary monitor (label 2), changed its
scale from 100% to 150%, and kept the live shell open without manual resize.
The foreground native window filled correctly, with accessible top-bar and
workbench controls. `shots/f3-150-live-dark-en.png` records that transition.
An earlier capture was occluded by Settings and was replaced by the foreground
app capture; screenshots must show the app, not merely its window bounds.
Owner is checking the 150% theme/language matrix before the 200% transition.

Owner completed the 150% matrix and reported no layout problems. After the
live Windows 150% -> 200% transition, the foreground app again filled correctly
without a manual resize (`shots/f3-200-live.png`). GetDpiForWindow reported
192 on PID 41292 (`dpi-200.json`). Owner completed the normal-width and
half-screen 200% matrices across dark/light/high contrast and English/French/
Simplified Chinese, including French Properties, reporting no clipping,
sideways page scrolling or movement from live readings. This is attended
native evidence on the recorded candidate, separate from browser fixtures.
The later agent screenshot shows the restored normal-width Recorder panel,
not the owner's narrow layout (`shots/f3-200-recorder-normal.png`). Requested
a final narrow French Properties capture before restoring 100%.

Captured French input Properties at the owner-prepared narrow size in
`shots/f3-200-narrow-fr-properties.png` (logical capture 1247x822). Its Active
badge, title row, endpoint field and channel control fit. The owner's explicit
half-screen matrix report is the attended evidence for that size; this capture
records the resulting window and does not claim every matrix cell was captured.
Restored the primary display to 100%, verified GetDpiForWindow = 96
(`dpi-restored-100.json`), and closed Windows Settings. Native transitions
100% -> 150% -> 200% -> 100% needed no app restart or corrective window resize.
Real sleep/resume requested from the owner after the `pre-sleep.txt` marker.

### Sleep/resume and final owner confirmation

Windows System events 42, 107 and Power-Troubleshooter 1 confirm actual
sleep at 2026-12-03T05:33:01Z and wake at 05:33:17Z (`power-events.json`).
The owner stopped desktop automation to perform sleep and wake, observed
AudioRouter stopped after waking, pressed Play and confirmed it played.
Backend logs confirm the subsequent exact-endpoint rebind and successful
session.start generation 3 at 05:34:37Z. The post-wake canonical export
(`route-after-wake-play.json`) retains the same hash as the pre-unplug export,
including the original PD200X and Focusrite endpoint IDs and revision 1.
This simple endpoint route's manual restart is expected; no automatic
microphone substitution or recording restart occurred.

The owner also explicitly confirmed continuous audio through all language
changes on the rebuilt candidate during the theme/language matrix. This
closes F6 on the disposable profile as well as the earlier candidate test.

Final error audit (`post-wake-audit.json`): two early rebind refusals before
the reconnected device was active, plus one system.osTransition error at
05:33:17.468Z. Windows returned 0x88890008 (unsupportedFormat) from
inventory.getDevicePeriod; the particular endpoint is not identified.
The next resume notification succeeded at 05:33:17.775Z. The route remained
safely stopped, then manual Play succeeded with its unchanged format/bindings.
Retain this transient inventory-read limitation; this is not a zero-error
log claim or proof of automatic recovery for every route layout.

Default MCP reachability also passed (every_api_method_is_reached_by_a_default_
mcp_tool_or_excluded). Documentation links and git diff whitespace validated.
Windows scale was restored to 100%/96 DPI. The isolated candidate is left
open for the owner; its last observed language/theme were French/Dark.
The original profile's language/theme and saved routes were not changed by
the isolated checks. No further desktop takeover is needed to record the
owner's final confirmation. Prior F4/F5 passes are retained as dated evidence,
not claimed to be rerun; F2 stays skipped. Human language/first-use/independent
reviews and other release gates remain separate.

## PR preparation (2026-12-03)

Owner explicitly requested commit and PR. Created `fix/native-ui-qualification`,
committed the tested changes, and merged current main `e67131559`; the sole
conflict was the active index, resolved by retaining both qualification and
newer dependency/driver/release records. The final diff excludes the earlier
MSI release notes already present on main. No driver or updater behavior is
changed by this PR.

After the merge, installed UI/contracts dependencies from their lockfiles.
Current-main checks passed: 543 control library tests (32 ignored), 119 focused
UI tests, UI typecheck/lint/format/localization (3,848 messages), control and
shell strict all-target/all-feature Clippy, both Rust format checks and contract
drift. Attended and packaged evidence above remains tied to its original
0.0.35 executable hash; those runs were not relabeled as 0.0.36 qualification.
The complete shell suite passed 197 tests with four explicitly ignored
(129.79 seconds), including real HTTP/dispatcher input parity. Default MCP
method reachability passed again. Documentation validation passed 351 files
and 2,059 local links; final diff whitespace is clean. Local qualification
artifacts and unrelated untracked preview/dependency files are not committed.

Pinned Vite 8 now warns that the repository's `runner` config loader is
deprecated for Vite 9. Retained its current loader configuration because changing
all development/test/build entry points is a separate tooling migration; the
current loader completed these tests. This warning is recorded, not suppressed.

## Resume inventory follow-up (2026-12-03)

The owner authorized independent investigation while away. Started
`test/resume-inventory-retry` from `origin/main` at `c396abd63`, after #226
merged. Requirements: STATE-11, CAP-11/12 and API-07. No desktop control,
audio playback/capture, physical unplug, OS sleep or driver change was performed.

The retained `isolated/local/AudioRouter/logs/discovery.jsonl` identifies
the failing query as **render endpoint index 3**, process 41292, at
1796275997467 ms. It returned `0x88890008`, `unsupportedFormat`, from
`inventory.getDevicePeriod`, with `retryable:false`. The inventory does not
record that endpoint's stable ID; its identity and the Windows driver's
underlying cause remain unknown. An index from a later inventory cannot
establish which device failed at wake.

The shell's production `forward_os_transition_with_retry` already retries
every failed transition once after 300 ms, using the same request and
idempotency key, regardless of the generic audio error's retryable flag.
The backend resume failure at 1796275997468 ms and success at 1796275997775 ms
are 307 ms apart, consistent with that existing retry and inventory work.
The shell has no terminal transition failure entry. This was a recovered
inventory read, not evidence of a missing retry or permanent format mismatch.
The original discovery/backend error remains useful diagnostic evidence and
was not suppressed or reclassified. Existing manual restart remains intact.

Added two regressions without changing production behavior:

- The shell forwarding entry point receives the observed structured inventory
  error with `retryable:false`, then accepts the retry's refreshed inventory
  response. It sends exactly two identical requests and logs no terminal
  failure. The real 300 ms delay is replaced with zero in this fixture.
- Through `ControlPlane::dispatch`, a repeated resume with the same key
  returns the original restart offer even after the suspended list was
  consumed. The route remains stopped, its generation unchanged, and its
  running witness empty. This covers a lost success reply, separately from
  the transient-error fixture. It does not inject a COM failure.

Windows x64, pinned Rust 1.96.0 verification:

- `cargo test --manifest-path src-tauri/Cargo.toml --locked transition -- --nocapture`:
  10 passed, including the new inventory-response regression.
- `cargo test -p audiorouter-control --lib fault_interleaving_tests --locked`:
  33 passed, including the dispatcher replay regression.
- Strict `cargo clippy` with `--locked --all-targets --all-features -- -D warnings`
  passed for `-p audiorouter-control` and for `--manifest-path src-tauri/Cargo.toml`.
- Both `cargo fmt` commands and their `-- --check` modes passed. Documentation
  acceptance and `git diff --check` passed.

The mandated worktree-cleanup script's dry run found zero eligible worktrees;
none was removed. Unrelated untracked dependencies, preview folders and UI
build metadata were preserved. No new executable or hardware qualification
is claimed. Rollback consists of reverting these tests and documentation;
there is no runtime policy change to roll back. Investigation complete;
next action is review of this local test/documentation branch. Opening a new
PR needs the owner's approval. A recurrent exhausted resume retry would
warrant a separate reproduction with endpoint identity before changing policy.

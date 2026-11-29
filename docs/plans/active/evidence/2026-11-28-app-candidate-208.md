# Post-#208 app-only candidate build and checks, 2026-11-28

## Scope and environment

Owner authorized a fresh app-only candidate from current `origin/main` after
#208, with complete unsigned local bytes, isolated data/WebView profiles, #208
dispatcher/REST/MCP and recorder-recovery verification, and no driver, tag,
publication, PR or change to the owner's data. The prior 0.0.33 candidate bytes
were preserved untouched.

- Source: `caf2f8b750c132a695659692696e5c4a21c65be0` (merge of #208,
  `f9fae8765`), clean working tree at build time.
- Windows 11 build 26300, Node 22.22.3, npm 10.9.8, pinned Rust/Cargo 1.96.0.
- Worktree: `t3-app-candidate-post-2-582c31f286a7c264`; output directory
  `target/candidate-0.0.33-post-208/`.

## Preserved prior candidate

The earlier unsigned 0.0.33 candidate in the `t3-integrate-next-app-c` worktree
was not modified. Its recorded bytes and SHA-256 values were re-read:

- installer `405ae6bf6f941d5e1c92318b1afd44d4e1cc427e12b863976dab3ec2141a7583`
  (`AudioRouter_0.0.33_x64-setup.exe`, 24,562,846 bytes)
- shell `0F319C482028034D2A9C15C068DEDA8FCF7F1C251E0F766C8ACED55B7DBCF43E`
  (28,065,792 bytes)
- CLI `852A5377523D42318F80618DD2DB324BCAFE534812D9B240338A6C76C50ABBC8`,
  plugin x64 `3FE27439…BC38`, VST3 x64 `A713BE8A…AA4D`, plugin x86
  `813E44FC…05CC`, VST3 x86 `D602CC0A…1B81`.

The prior `candidate/0.0.33` remains available for byte comparison; nothing
overwrote it.

## Build and artifacts

The complete unsigned app-only package was built with the existing script and
an isolated, previously absent output directory:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\release\prepare-artifacts.ps1 -AppOnly -OutputDirectory <worktree>\target\candidate-0.0.33-post-208
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\release\verify-artifacts.ps1 -ManifestPath <worktree>\target\candidate-0.0.33-post-208\release-manifest.json
```

`prepare-artifacts.ps1` exited 0 and `verify-artifacts.ps1` verified the
unsigned artifacts. The manifest records `sourceRevision
caf2f8b750c132a695659692696e5c4a21c65be0`, `includesDriver: false`,
`signed: false`, `publicationReady: false`, and the pending install,
clean-machine and hardware blockers.

- Installer: `AudioRouter_0.0.33_x64-setup.exe`, 24,566,209 bytes, SHA-256
  `afe3b55dcfc1a0ca08f59685736ac3049373fda9869040dbd8b06a7373437f41`,
  Authenticode `NotSigned`.
- Shell: `audiorouter-shell.exe`, 28,027,392 bytes, file version 0.0.33,
  SHA-256 `2AC18C95B17D0A537C8EB6027DD2B0E3C09C954E2B11C042B1F7B62A90B0721B`.
- CLI `948E7B134C42B1E00AD4AA4327B799D28E4D3A4192718AA985D11279CB1FB777`;
  plugin worker x64 `AA0CC7703AD4EC895DA722B0539D81BC8F8528E1E44EA95517A13FEE04888C1A`;
  VST3 worker x64 `A0E2544C0F7982F00147E76979FCC1823BF2459B8DABA17358AD6DDEE09FF8DC`;
  plugin worker x86 `7D92AD2A103512D405DA08BD1D2465ACE27C7F103E334348A430CC74FD02CFEB`;
  VST3 worker x86 `5098DA33949D5D3926EBCBBDE8E766ECAB3FB712EF266862ABC3119642FE63C9`.
- Stream Deck package `cce2a426414e04207da81d5899849c7d39c1b2a99228979cfb10ec8eaf2bae34`
  (93,317 bytes). `SHA256SUMS.txt` (SHA-256
  `cd962694b79ea81010bce51faf6b874c44f7c6d32780174aa666938491ef1957`),
  Cargo/npm/shell/Stream Deck SBOMs, third-party notices and the pinned tunnel
  runtime notices accompany the installer.
- Embedded UI freshness: `ui/dist/index.html` at `01:38:51Z`, newer assets in
  the same bundle, shell at `01:39:37Z`, installer at `01:39:37Z`. The built
  bundle contains the #208 comparison-restore message text.

## Checks

Commands ran in this worktree; logs are under `target/`.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` and `src-tauri` fmt check | clean |
| workspace Clippy `--all-targets --all-features -D warnings` | clean |
| `src-tauri` Clippy, same flags (after building `ui/dist`) | clean |
| contract drift | 157 methods, 38 node kinds, 20 processors, 25 event categories |
| `cargo test -p audiorouter-storage -p audiorouter-control -p audiorouter-cli --lib` | storage 118 passed/1 ignored, control 542 passed/31 ignored, CLI 74 passed/1 ignored |
| `cargo test -p audiorouter-cli --test mcp_stdio` | 5 passed |
| `src-tauri` HTTP/REST tests (`-- http_`) | 29 passed, 1 ignored |
| UI build (`typecheck:all` + Vite) | passed; embedded bundle fresh |
| focused UI vitest (`RecorderControls`, `SessionFlowCanvas`, `actionMessage`, `actionMessageLegacyParity`, `useWorkspaceEvents`) | 58 passed in 5 files |
| UI `format:check` and `lint` (`--max-warnings 0`) | clean |

#208-specific regressions passed in the control and storage suites, including
`a_save_failure_restores_the_previous_graph_not_the_failed_save`,
`a_failed_manual_release_keeps_the_pending_restore`,
`an_expired_hold_stays_pending_until_its_restore_publishes`,
`a_compare_retry_replays_and_a_changed_request_conflicts`,
`a_compare_retry_after_restart_is_refused`,
`a_save_during_a_comparison_keeps_restore_state_when_the_live_update_is_refused`,
`a_duplicated_session_has_an_independent_recorder_inlet_and_worker`,
`a_drain_failure_is_reported_and_still_finalizes_the_prefix`,
`recording_recovery_dispatch_returns_validated_checkpoint_or_missing`,
`recording_recovery_without_id_lists_bounded_checkpoint_entries`,
`version_four_database_upgrades_to_node_checkpoint_namespace` and
`node_checkpoints_use_their_own_namespace_and_coexist_with_legacy_rows`.
The REST tests `http_publishes_the_same_method_schemas_as_the_backend`,
`http_refuses_invalid_input_exactly_as_the_backend_does` and
`openapi_covers_every_method_and_docs_are_offline` passed, and MCP stdio parity
passed through the real adapter.

## App qualification (fresh install and packaged shell)

`fresh_install_shell` and the packaged-shell qualifier first ran into a live
attended session. The first attempt stopped at its preflight (*"another
AudioRouter is running; close it first"*): PID 48608 was the attended frontend
run's shell from the `t3-integrate-next-app-c` worktree. The CABLE-A continuity
thread also reserved a quiet window, 01:30:55-01:33:10Z; no shell or audio
action was taken by this thread during it, and its result was clean (six 20 s
runs, 0 routed glitches, 0 silent runs, 0 late gaps, 0 active sessions on all
four endpoints), with PID 48608 recorded as a preflight-based deviation.

After the attended thread closed its copies and confirmed the default pipe free
at about 18:08 local, this thread ran both checks on a clean tree. The docs
edits for this record were stashed during the run and restored afterwards; the
baseline recorded `workingTreeDirty: false`, source `caf2f8b75` and the shell
SHA-256 below.

- `fresh_install_shell`: passed 1/1 with a disposable database and WebView
  profile, default pipe and no `AUDIOROUTER_*` variables. The embedded backend
  answered `status.get` 70 ms after launch; raw callers stayed denied
  (`permission denied: DeviceAdministration`).
- Packaged-shell qualifier: **11/11 cases passed** - baseline, missing binary,
  occupied pipe, shell exit, bridge, readiness, page error, cleanup fallback,
  and the three cancellation cases - using the runner's disposable database,
  AppData and WebView profile under its output directory. Evidence:
  `target/qualification-post-208-clean/qualification.json`.
- Clean baseline: cold UI ready 1,286 ms, warm restart 1,968 ms, WebView debug
  ready 324 ms, session save 67 ms, no uncaught UI errors, both owned shells
  exited 0 with graceful quit, and both bridge states reported 0 active
  sessions, no device access and protocol 1.0. These are single samples, not
  OS-cold or p95 measurements.

The installer was not installed. The attended thread reports an F3 French
status-pill defect (the "Aucun peripherique" fixed-width pill overflows at
100/150/200% narrow) that also applies to these bytes, so this candidate is
**not** an F3-passing artifact even though the packaged checks pass.

## Rollback and data safety

- The prior 0.0.33 installer, shell and companions stay in the earlier
  worktree with the hashes above; the new output directory does not overwrite
  them. Use the prior installer/shell to roll back an app-only experiment.
- Source rollback: revert the #208 merge (`f9fae8765`) or return the branch to
  `a48e76d28`; the frontend and recovery changes revert together.
- #208 raises the database schema to v5 (`MAX_SCHEMA_VERSION = 5`) with the node
  checkpoint namespace. A v5 database is refused by a v4-only build. To run an
  older build against real data, restore the automatic pre-migration backup
  (`audiorouter-pre-migration-0004-to-0005.sqlite`) to a new destination, or
  take a fresh backup before opening the v5 database. All fixtures here were
  disposable in-memory/temp databases.
- No driver was built or installed, no tag/publication/PR was created, and no
  owner data, profile or live audio was changed.

## Human and environment gates still open

Attended F1–F6 device/sleep/keyboard/scaling/Narrator/tray/live-language
checks, CABLE-A continuity, attended 7.1 Play, the application worker live
path, a hardware check that channels 3–8 stay silent, Defender/MOTW and
clean-machine checks, second-PC/reference-PC rollback, signing (OSSign gate),
the deferred eight-hour soak, and the installer VM install/upgrade/uninstall
lifecycle remain open. The 7.1 continuity result in #206 was produced by the
multichannel thread and was not rerun here.

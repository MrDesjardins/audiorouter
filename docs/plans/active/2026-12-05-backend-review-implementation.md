# Backend review implementation — 2026-12-05

## Objective

Implement the actionable findings in the
[December 5 backend code review](../future/2026-12-05-backend-code-review.md),
plus the owner-selected cross-cutting FE-002 change, one focused reviewable
batch at a time. Every batch carries a regression that fails before its fix,
is exercised through the production entry point, and records command,
platform, result and evidence. This plan is the resumable state for that work.

## Authority and constraints

- Owner request, 2026-12-05: implement the review findings with DeepSeek;
  start with BE-001 and isolated fixes, then advance through every actionable
  BE finding.
- No subagents, pushes, pull requests, live audio devices, driver changes or
  VM runs. Do not run heavy workspace or release builds while the app may be
  live; prefer focused `-p`/`--test` builds with `--offline --locked -j 1`.
- Do not guess owner-only decisions. BE-016 has an owner decision (below).
- Coordinate API/contract edits before crossing UI-owned scope. FE-002's Rust
  handler, dispatcher regression, declarations and generated outputs are in
  this plan; FE-015 owns `contracts/src/index.ts`; the frontend may build
  against a typed mock until the handoff.
- Security-relevant work is defensive: fixes and ordinary regression checks
  only, no exploit or bypass tooling.
- "Done" follows AGENTS.md: code, regression and focused verification in one
  commit; full fmt/clippy/suite gates recorded, not claimed when unrun.

## Requirement IDs

STATE-09 and REC-04 (BE-001); ARCH-04, GRAPH-08/09 and STATE-03 (live
publication); CAP-02/06/08/13 (capture lifecycle); SEC-01/02/03/06/07/11;
AUTO-01/03/05/18; REC-02/04/06/08/09; GRAPH-01/05/07/09; DSP-14; API-01/05;
UI-10/18; plus FE-002's recording Stop contract.

## Owner decisions

- **BE-016 (2026-12-05):** one backend-owned active hold; fail closed within
  500 ms of the last valid refresh. Manual mute remains durable and
  independent.
- **FE-002 (2026-12-05):** add an optional `expectedRecorderId` to the existing
  recording Stop operation rather than a new method. The backend validates the
  recorder identity, preserves existing Stop behavior when the parameter is
  absent, and reports a stable mismatch error when present and different.

## Baseline

- Branch `review/backend-code-review-2026-12-05`, review document committed
  at `af1d78e65`.
- Review counts at the reviewed base: P0 2, P1 18, P2 6, P3 0.
- Prior review records checked by the review; do not re-report fixed items.

## Batches

Status key: **todo**, **in-progress**, **done**, **blocked**.

### Batch 0 — FE-002 recording Stop identity (owner-selected cross-cutting)

| Item | Scope | Status |
| --- | --- | --- |
| FE-002 | Optional `expectedRecorderId` on recording Stop: Rust handler, dispatcher regression, `API_METHODS`/schema, authorization parameter, generated API reference; leave `contracts/src/index.ts` entry coordination to FE-015 unless the contract file is already owned here. | done (Rust) |

### Batch 1 — Quit finalization (BE-001)

| Item | Scope | Status |
| --- | --- | --- |
| BE-001 | Tray Quit uses the shared `finalize_for_exit` path with a fresh operation key; exit only on successful backend finalization. Shell regression covers reopen/replay and distinct keys. | done |

### Batch 2 — Recorder splitting (BE-015)

Strong-model batch. Keep tap admission open, serialize the split in the
encoder worker, cap writes at the actual boundary, rotate once. Regression in
recording and control. Status: todo.

### Batch 3 — Push-to-talk (BE-016)

Owner decision recorded above. Backend-owned expiring PTT permit, bounded
refresh, fail-closed expiry at 500 ms, clear on shutdown/sleep/lock/recovery.
Do not persist the press unmute. Status: todo.

### Batch 4 — Isolated file and CLI correctness (BE-005, BE-010, BE-011)

BE-005 fake driver repair state, BE-010 PCM24 final pad and BE-011 documented
CLI argv are done. Status: done.

### Batch 5 — Validation and portability (BE-006, BE-007, BE-012, BE-014)

Batch 5 is done: export limits (BE-006), durable plugin recheck (BE-007),
explicit-null JSON-RPC IDs (BE-012) and unique edge IDs (BE-014).

### Batch 6 — Engine routing and plugin messages (BE-002, BE-018, BE-019, BE-026)

Status snapshot without the DSP gate (BE-002), the one-live-input Input
Switch (BE-019), sidechain template suppression (BE-018) and multi-bus result
identity (BE-026) are done. Status: done.

### Batch 7 — Live worker publication and native bindings
(BE-003, BE-004, BE-017, BE-020, BE-022, BE-025)

Strong-model batch. Retire outside the slot, atomic network publication,
binding preservation, transport revision, stale packet discard, loopback
multi-path binding. Status: todo.

### Batch 8 — Shell lifecycle (BE-008, BE-021)

HTTP auto-start readiness retry and install claim ownership. Status: todo.

### Batch 9 — Native lifetime and transport
(BE-009, BE-013, BE-023, BE-024)

Strong-model batch. Overlapped I/O deadlines, process-loopback storage,
VST2 editor retirement, credential verification off the service pass.
Status: todo.

## Per-batch done checklist

- [ ] Regression test written first and observed failing for the stated reason.
- [ ] Fix exercised through the production entry point named by the finding.
- [ ] `cargo fmt --all -- --check` and
      `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` pass.
- [ ] Focused Clippy for touched crates/targets is clean; full workspace and
      shell Clippy recorded separately when run.
- [ ] Per-finding `Verify with` commands run and recorded.
- [ ] Async/messaging/audio-thread changes use a real asynchronous or audio
      entry point, not only a pure helper.
- [ ] AUTO-18 applies for API-flagged findings (`API_METHODS`, schemas,
      authorization, MCP reachability/exclusion, `node_parameter_schema`,
      recipes, generated reference, `npm --prefix contracts run check:drift`).
- [ ] Full diff inspected; unrelated workspace edits preserved; rollback is
      the batch commit revert.

## Validation matrix

| Check | When |
| --- | --- |
| `cargo test --offline --locked -j 1 -p <crate> <filter>` | every Rust batch |
| `cargo test --manifest-path src-tauri/Cargo.toml <filter>` | shell batches |
| `cargo test -p audiorouter-engine --test source_combinations` and `tool_combinations` | graph/routing/source/processor changes |
| `cargo fmt {--all,--manifest-path src-tauri/Cargo.toml} -- --check` | every Rust commit |
| `cargo clippy -p <crate> --all-targets --all-features -- -D warnings` | every touched crate; full workspace recorded separately |
| `npm --prefix contracts run check:drift` and `cargo test -p audiorouter-cli every_api_method_is_reached_by_a_default_mcp_tool_or_excluded` | API/contract changes |
| `powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\docs.ps1` | every docs change |
| Isolated sine-continuity / physical device / VM evidence | separately authorized only; record as not run |

## Risks and rollback

- Recorder, network publication, lock-free and unsafe batches can change audio
  behavior; they get focused tests plus a strong-model review note. Roll back
  by reverting the batch commit; no schema migration is introduced unless a
  batch explicitly says so.
- BE-016 changes privacy behavior; implement only the owner-decided 500 ms
  single-hold policy and fail closed.
- FE-002 must not change Stop semantics when `expectedRecorderId` is absent.
- No batch rewrites shared history or unrelated files.

## Progress

- 2026-12-05 validation and PR handoff: the completed fixes cover FE-002 and
  BE-001, BE-002, BE-005, BE-006, BE-007, BE-010, BE-011, BE-012, BE-014,
  BE-018, BE-019 and BE-026. `cargo test --workspace --offline --locked -j 1`
  passed every non-ignored suite (including deterministic audio, the source
  and tool combination suites, and storage/transport); workspace all-target
  all-feature Clippy with `-D warnings` passed. The earlier apparent "hang"
  was the owner's release shell holding a pipe, not cargo: no cargo process
  remained and the suite completed. Remaining batches (BE-015, BE-016,
  BE-003/004/017/020/022/025, BE-008/021, BE-009/013/023/024) are follow-up
  PRs; BE-016's owner decision is recorded here.

- 2026-12-05 FE-002/FE-015 contract handoff: this backend PR carries the FE-002
  contract changes so the frontend can base on it: `expectedRecorderId?:
  EntityId` on `recorders.stopRecording`, and the `mismatch` state plus
  `expectedRecorderId`/`recorderId` on `NodeRecordingResult`. FE-015's
  required `idempotencyKey` change is intentionally deferred to the frontend
  PR: applying it backend-only leaves `ui/src/backend.ts:1335-1374` sending
  optional keys and makes both CI build checks red; the frontend branch
  already has the required-key adapter changes. `npm --prefix contracts run
  check:drift` passed. The contracts TypeScript typecheck could not run because
  this worktree has no `contracts/node_modules`; the frontend thread owns the
  typed-mock/UI verification.

- 2026-12-05 BE-006: `PreparedBundleExport::write` now serializes the
  manifest once, enforces entry count, per-entry limits (media vs other
  assets), the expanded-size limit with checked sums, and a bounded
  plugin-state metadata read before creating the destination. It also checks
  the finished archive's compressed length and funnels every failure into the
  existing remove-on-error path. New
  `bundle_export_rejects_an_archive_its_importer_cannot_read` covers an
  oversized asset and too many entries and asserts no file remains. Storage
  suite passed 120 / 1 ignored; storage Clippy clean. AUTO-18: no method or
  schema shape changed.

- 2026-12-05 BE-014: domain `validate_session` now rejects a second edge that
  reuses an ID with `ValidationError::DuplicateId` at `edges[i].id`. Storage's
  legacy read path repairs only duplicate IDs deterministically (first ID
  kept, collision-checked suffix, endpoints/matrix/flags/revision preserved)
  before validation. `insert_on_edge` removes only the exact split connection
  rather than every edge sharing its ID. Tests:
  `duplicate_edge_ids_are_rejected_for_distinct_connections`,
  `legacy_duplicate_edge_ids_are_repaired_deterministically_on_read`, and
  `inserting_a_tool_keeps_the_other_fanout_connection`. Domain (87), storage
  (119 pass / 1 ignored), and control (553 pass / 32 ignored) suites passed;
  domain/storage/control Clippy clean. AUTO-18: no method/schema shape change;
  drift and default MCP reachability remain for the batch gate.

- 2026-12-05 BE-026: `WorkerProcess::process_buses` captures the submitted
  sequence, deadline tick and frame count, then rejects a `ProcessedBuses`
  reply whose identity differs even when the layout and per-frame shapes are
  internally consistent. A test-only `stale-identity` multi-bus fixture bumps
  the sequence; `multi_bus_result_requires_matching_quantum_identity` asserts
  the protocol refusal and that a well-formed asymmetric result still
  publishes. Existing `typed_multi_bus_worker_preserves_main_output_for_asymmetric_layout`
  and the BE-018 test pass; plugin-host Clippy clean.

- 2026-12-05 BE-018: `run_supervised_bus_worker` now remembers the last
  parameter template it sent to the current worker generation, sends the
  saved/changed template once, sends an empty event list while unchanged, and
  clears the history when recovery installs a replacement worker. A test-only
  `echo-parameters` multi-bus fixture encodes the received event count in the
  first output sample; new
  `sidechain_parameter_events_are_sent_once_per_change_and_after_restart`
  asserts 1, 0, 1, 0 across first, unchanged, changed and unchanged quanta.
  Passed with `--features test-fixtures`; the ordinary slider suppression
  regression still passes; plugin-host Clippy clean.

- 2026-12-05 BE-019: both the direct mixer compiler and connected-mixer
  compiler accept one or two Input Switch feeds, requiring only a/b port names
  and at most one edge per side; `InputSwitchState` already maps each incoming
  index by its own side bit, so a lone b stays b and a selected missing side is
  silent. New
  `input_switch_accepts_one_live_side_in_direct_and_connected_layouts` covers
  one a, one b, both wired with one disabled, selecting the missing side, and
  a downstream connected Mixer with an unrelated source. Full
  `source_combinations` (7) and `tool_combinations` (6) passed; engine Clippy
  clean.

- 2026-12-05 BE-002: `TimeShiftTransport::status` reads the published
  paused/delay/buffered atomics with immutable sample-rate and capacity
  inputs; `TimeShift::status` and engine `TimeShiftState::status` both use it,
  so the control read no longer touches the `RealtimeDsp` gate that the audio
  callback needs. The state's capacity seconds are clamped at creation. New
  `time_shift_status_reads_published_state_while_dsp_is_busy` holds the gate
  and asserts the published pause/buffer/capacity values. Passed dsp
  `timeshift` tests, the engine regression, and both
  `source_combinations`/`tool_combinations` suites; dsp/engine Clippy clean.

- 2026-12-05 BE-007: the durable `PlanNotFound` fallback in
  `commit_graph_scoped` now calls `validate_plugin_placeholders` on the loaded
  candidate after the TTL check and before `restore_plan_with_ttl`. New
  `durable_graph_commit_rechecks_current_plugin_scan` plans a plugin route
  with a seeded inventory, reopens the same database (losing the in-memory
  scan), and asserts the same capability refusal and unchanged session.
  Passed offline locked; control Clippy is clean.

- 2026-12-05 BE-005: `install` now shares `install_fresh_device(command,
  verified_package, old_state, ...)`. A repair with no device calls it
  directly instead of deleting the old state and re-running install, so the
  first atomic save of the replacement already carries the old cable labels;
  a failed create or save leaves the old durable state intact, and an endpoint
  timeout leaves the new state with labels. New
  `failed_repair_of_deleted_device_preserves_cable_names` covers failed
  recreate and endpoint timeout. Both it and
  `repair_recreates_a_deleted_device_and_keeps_names` passed offline locked;
  driver-helper Clippy is clean. Real SetupAPI qualification remains a
  Windows-hardware gate.

- 2026-12-05 FE-002: `recorders.stopRecording` accepts optional
  `expectedRecorderId` in `dispatch_one_click_recording`; the value joins the
  idempotency request hash and is checked against the take identity recorded
  when a node recorder is attached. A mismatch returns
  `{state:"mismatch", expectedRecorderId, recorderId}` without touching the
  worker, split state or file. Stop without the parameter is unchanged.
  `stop_recording_preserves_replacement_take` drives the real dispatcher:
  create/arm/start an explicit take, stop it, start a replacement, replay the
  old key (old result, replacement untouched), retry with a new key and the
  old identity (mismatch), then stop the replacement normally. Passed with
  `cargo test -p audiorouter-control stop_recording_preserves_replacement_take
  --offline --locked -j 1`; the full control lib suite passed 551 / 32
  ignored. `cargo test -p audiorouter-cli
  every_api_method_is_reached_by_a_default_mcp_tool_or_excluded` and
  `npm --prefix contracts run check:drift` passed (159 methods).
- 2026-12-05 FE-002 contract handoff (FE-015 owns the file): add
  `expectedRecorderId?: EntityId` to the `recorders.stopRecording` entry of
  `MethodParams` at `contracts/src/index.ts:1933`; extend
  `NodeRecordingResult` (`:265`) with `state: ... | "mismatch"`,
  `expectedRecorderId?: EntityId`, and `recorderId?: EntityId | null`. The
  frontend should treat `state === "mismatch"` as a definitive refusal (stop
  retrying that take and import the original completed row if present), not as
  a transport failure.
- 2026-12-05: review document committed at `af1d78e65`; this execution plan
  created.
- 2026-12-05 BE-010: `WavWriter::finish_with_metadata` now pads any odd data
  chunk, and `recover_wav_file` truncates to whole frames, writes one zero pad
  and sizes RIFF as `36 + data + pad`. `default_wav_segment_frames` reserves
  37 container bytes. `pcm24_writes_three_bytes_per_sample_and_sanitizes_nonfinite`
  now asserts 54 bytes, RIFF 46 and a zero final byte; new
  `recovered_mono_pcm24_pads_odd_data` covers three frames plus a partial tail
  and repeated recovery. Passed: `cargo test -p audiorouter-recording pcm24`,
  `recovered_mono_pcm24_pads_odd_data`,
  `wav_metadata_survives_an_odd_sized_data_chunk`,
  `default_wav_segment_frames` (offline locked, -j 1).
- 2026-12-05 BE-011: `api_subcommand` now treats `--database` after the method
  as the optional database pair, reads params only from `-` or an absolute
  path, and rejects trailing arguments before any read.
  `generic_api_call_uses_the_shared_dispatcher` now creates a temporary
  database with the fixture session and calls the documented
  `api call sessions.list --database <path> --json`; it also covers a missing
  database value and a trailing extra argument. Passed offline locked.
- 2026-12-05 BE-012: protocol request IDs use a present/missing-aware
  deserializer; an omitted ID is a notification and `id:null` is a request.
  `JsonRpcResponse.id` uses the same decoder so a null response ID survives a
  frame round trip. `explicit_null_id_is_distinct_from_notification` covers
  singles, mixed batches and serialization; `null_id_receives_a_response`
  covers framed `status.get` and the omitted-ID path. Both passed offline
  locked. No `API_METHODS` or contract shape changed; AUTO-18 reachability and
  drift checks remain for the batch gate.
- 2026-12-05 BE-001: tray Quit now calls `finalize_for_exit`, which formats a
  fresh `tray-quit-<nanos>` key per click through the testable
  `finalize_for_exit_with`; the old literal `tray-quit` key is gone. New
  `tray_quit_finalizes_again_after_reopening_same_database` opens a temporary
  database, quits, drops and reopens the same database, starts a second
  session, and runs the shared shell entry point again. It asserts two
  distinct keys and that the second backend result names the new session
  instead of replaying the first. Windows local, pinned Rust 1.96.0:
  `cargo test --manifest-path src-tauri/Cargo.toml
  tray_quit_finalizes_again_after_reopening_same_database --offline --locked
  -j 1` passed (1 test); `cargo test -p audiorouter-control system_quit
  --offline --locked -j 1` passed (3 tests). Both fmt checks passed. Shell
  all-targets/all-features Clippy was attempted and blocked before the crate
  by the generated `frontendDist` path (`ui/dist` missing in this worktree),
  not by this change; the focused test target compiled and ran. Full
  workspace Clippy and attended tray qualification remain unrun.

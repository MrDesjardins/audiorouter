# Rust backend code review — 2026-12-05

## Summary

Reviewed the Rust backend at `4b48ee921`. **P0: 2 · P1: 18 · P2: 6 · P3: 0.**
The findings below cite code traces unless a test result is stated. Released
versions were not independently checked. Severity describes the effect under
the listed conditions.

- Engine and DSP: reviewed processing and status ownership, graph publication,
  source/processor classification and combination-test entry points. Windows
  audio: traced multi-input publication, network send/receive, queue and device
  lifetime boundaries, and process-loopback activation. Plugin host: inspected
  bridge scheduling and retirement, worker control and selected editor and IPC
  paths. Individual DSP algorithms, SDK shims, all unsafe blocks and every
  WASAPI mode received only selective inspection.
- Control: traced graph planning/commit, stale live graphs, recorder and quit
  lifecycle, network changes, and relevant persistence and authorization
  boundaries. Domain: inspected graph/entity validation and registry usage.
  Storage and recording: checked bundle publication and validation, SQLite
  recovery/retention, WAV writing and recovery, and recorder queue ownership.
  Individual handlers, all migrations and all FLAC/MP3 paths received only
  selective inspection.
- CLI, protocol, transport and Tauri Rust: checked generic API invocation,
  framing, pipe deadlines and stop, discovery, forwarding, and shell
  startup/quit. Inspected grant plumbing and default MCP coverage at selected
  entry points. Driver helper: checked the command state machine, package
  checks, SetupAPI ownership and fake-platform fixtures. This is a risk-based
  review across all twelve crates and the shell, with partial line coverage.
  UI, kernel driver code, third-party code and generated files were outside
  scope. No real endpoint, driver, VM, full workspace build or release build
  was used.
- Prior records checked against this base include the October 7 and November 1
  reviews, November 15 repairs and the active review-fixes record. The December
  5 archive name exists in Git history at `e9b141e43`. On the reviewed base,
  the same follow-ups are in [the earlier location](../archived/2026-12-05-review-fixes-0.0.21.md).
- Local Windows, pinned Rust 1.96.0: `cargo test --offline --locked -j 1 -p audiorouter-recording pcm24_writes_three_bytes_per_sample_and_sanitizes_nonfinite`
  passed one test. Its existing assertion confirms the 53-byte output in
  BE-010. A scratch executable linked to that recording crate reproduced
  both encoder boundary failures in BE-015. The existing split test passed
  too. Its size cap happens to equal the requested split frame.

## Findings

### BE-001 — A second tray Quit can exit during an active recording

**P0 · Confirmed · Size S · Dependencies none · Flags none.** STATE-09, REC-04.

- **Location and trace.** `src-tauri/src/main.rs:3019`, tray menu Quit handler,
  sends the literal idempotency key `tray-quit`. In
  `crates/control/src/safety.rs:594`, `dispatch_system_quit` replays the
  prior response before stopping sessions and finalizing recorders. The
  journal is durable and retains results for 24 hours
  (`crates/storage/src/lib.rs:522`). Quit from the tray, reopen with the same
  settings/database, start a recording, then Quit from the tray again. The
  old `stopped` response makes the shell exit while the new recording is
  active. The second file misses normal finalization and may need recovery.
- **Fix instructions.** Route tray Quit through `finalize_for_exit` in
  `src-tauri/src/main.rs:1001` with origin `tray-quit`. Each deliberate
  click gets a fresh operation key. Exit only on successful backend
  finalization. Preserve the tray's localized refusal text and server-side
  replay for repeated delivery of a single invocation.
- **Regression test.** In `src-tauri/src/main.rs`, add
  `tray_quit_finalizes_again_after_reopening_same_database`. Extract the
  tray finalization call into a shared testable entry point, inject a
  forwarding closure to a temporary-DB `ControlPlane`, and capture both
  requests. Quit, reopen the plane, start a fake recorder with a counted
  finalizer, then Quit through the same entry point. Assert two different
  keys, a second live finalization, and one finalizer call on replay of the
  second request. Reuse the fake recorder fixtures from
  `crates/control/src/recording_tests.rs` where applicable.
- **Verify with.** `cargo test --manifest-path src-tauri/Cargo.toml tray_quit_finalizes_again_after_reopening_same_database`;
  `cargo test -p audiorouter-control system_quit`.

### BE-002 — Time Shift status can silence a quantum and skip history

**P1 · Confirmed · Size S · Dependencies none · Flags touches-audio-thread.**
ARCH-04, GRAPH-08.

- **Location and trace.** `crates/engine/src/lib.rs:3425`,
  `TimeShiftState::status`, acquires the `RealtimeDsp` gate that
  `RuntimeGraph::process_inner` needs at line 10506. Control calls it through
  `dispatch_time_shift_transport` at
  `crates/control/src/recording.rs:1298`. If the audio block reaches the
  stage during the status read, the gate miss clears the block and never
  writes those frames into Time Shift history. If the status read loses,
  an existing paused/delayed state is reported as empty and live.
- **Fix instructions.** Add a snapshot accessor on `TimeShiftTransport`
  in `crates/dsp/src/timeshift.rs` that reads its existing published
  atomics with immutable sample-rate/capacity inputs. Have
  `TimeShiftState::status` call that without touching `shift`, and have
  DSP `TimeShift::status` reuse the conversion. Preserve publication
  order, units, commands, buffer lifetime and the fail-silent path for
  actual competing DSP owners.
- **Regression test.** In `crates/engine/src/lib.rs` add
  `time_shift_status_reads_published_state_while_dsp_is_busy`. Publish a
  paused state with nonzero buffered frames, call status while inside
  `state.shift.try_with`, and assert pause, buffered time and capacity
  equal the published values. It currently returns the synthetic default.
- **Verify with.** `cargo test -p audiorouter-engine time_shift_status_reads_published_state_while_dsp_is_busy`;
  `cargo test -p audiorouter-dsp timeshift`;
  `cargo test -p audiorouter-engine --test tool_combinations`.

### BE-003 — Retiring a capture can stall every output on the worker

**P1 · Confirmed · Size M · Dependencies none · Flags touches-audio-thread,
needs-windows-hardware for final continuity evidence.** ARCH-04, CAP-13.

- **Location and trace.** A live Network Receive port change calls
  `NativeMultiInputHandle::replace_capture`
  (`crates/control/src/network.rs:378`,
  `crates/control/src/audio_thread.rs:712`). It holds the slot through
  `with_mut` (line 488). `NativeMultiInputWorker::replace_capture`
  (`crates/windows-audio/src/lib.rs:8073`) stops and drops the retired
  input inside the slot. `NetworkReceiver::drop`
  (`crates/windows-audio/src/network_audio.rs:962`) joins a thread that
  can still be waiting on the 100 ms receive timeout (line 810). Each
  `AudioThreadShared::pass` that encounters the held slot skips the entire
  pump (`audio_thread.rs:281`), so a quiet network input can disrupt an
  unrelated physical input and its output.
- **Fix instructions.** In the worker expose a capture exchange that returns
  ownership of the retired source. Prepare/start the replacement on the
  control apartment before publication where possible, then swap and reset
  only that feeder input under the slot. Return ownership on rejected swaps
  as well. In the handle, release the guard before stopping/dropping either
  source. Keep failed start leaving the old capture intact, the existing
  capture-apartment ownership, and exactly one feeding source per input.
  Apply the same retirement rule to the graph replacement path separately
  if its bridge-ownership test demonstrates destruction under this slot.
- **Regression test.** In `crates/control/src/audio_thread_tests.rs`, add
  `retired_network_receiver_does_not_hold_the_audio_pump_slot`. Use a
  device-free capture seam with a retired-source stop/drop barrier. Hold that
  barrier while trying to acquire the slot for a pump pass and assert the
  new source is installed and the slot is free. Release the barrier even
  on failure to join the fixture safely. Include failed replacement and
  unchanged other inputs.
- **Verify with.** `cargo test -p audiorouter-control retired_network_receiver_does_not_hold_the_audio_pump_slot`;
  `cargo test -p audiorouter-engine --test source_combinations`.
  During a separately authorized Windows continuity run, change a quiet
  network receiver's port with an independent tone route playing and verify
  per-output underrun deltas and continuity.

### BE-004 — A failed live network edit can partially apply and never reconcile

**P1 · Confirmed · Size L · Dependencies BE-003 · Flags touches-audio-thread.**
GRAPH-08, GRAPH-09, STATE-03.

- **Location and trace.** `commit_graph_scoped` in
  `crates/control/src/graph.rs:715` passes the prior saved graph to
  `reconfigure_running_network_nodes` before publishing the compiled graph
  (line 741). `crates/control/src/network.rs:298–393` applies settings
  progressively. An edit can change an earlier Network Send, then fail to
  bind a later Network Receive because the new port is in use. Commit says
  restart required and keeps the old compiled graph with a changed sender.
  On the next save, comparison against the already-committed graph can skip
  settings the runtime never applied.
- **Fix instructions.** Record normalized **applied** settings with the live
  worker and use these to compute deltas. Preflight all endpoint, pairing and
  buffer values, and prepare new receivers and graph off the pump guard.
  Integrate publication in `commit_graph_scoped` with the live worker's
  graph publication in one bounded exchange, with no fallible bind or worker
  destruction inside. Plan same-address in-place changes without mutating
  them until publication succeeds. Treat socket changes that cannot be
  staged concurrently as restart-required with the original runtime intact.
  Advance applied settings only on success. Preserve saved desired edits,
  existing restart semantics, and unrelated plugin/transport reuse.
- **Regression test.** In `crates/control/src/network_tests.rs`, add
  `failed_live_network_reconfiguration_keeps_all_previous_socket_settings`.
  Drive the live commit path with a fake worker or private loopback sockets.
  Edit an earlier sender and two later receivers, with the last bind made to
  fail. Assert all applied settings remain old while desired settings are
  saved. Release the bind and retry with an edit to only the last receiver.
  Assert all pending changes are applied and the generation advances once.
- **Verify with.** `cargo test -p audiorouter-control failed_live_network_reconfiguration_keeps_all_previous_socket_settings`;
  `cargo test -p audiorouter-control live_publication`;
  `cargo test -p audiorouter-engine --test source_combinations`;
  `cargo test -p audiorouter-engine --test tool_combinations`.

### BE-005 — Rebuilding a deleted cable device can lose its saved names

**P1 · Confirmed · Size S · Dependencies none · Flags needs-windows-hardware
for final SetupAPI qualification.** Spec 17 §6, repair and rollback.

- **Location and trace.** `repair` at
  `crates/driver-helper/src/lib.rs:1417` captures the labels, deletes
  `state.json`, calls `install`, then saves the labels. If the old device
  was removed and Windows refuses recreation, the `?` exits before
  restoring the labels. If endpoint arrival times out after a successful
  recreation, the installed state remains with empty names.
- **Fix instructions.** Split the fresh-device branch of `install` into a
  helper taking a verified `PackageInfo` and `Option<State>`. Call it
  directly from `repair` when no device exists. Carry old user labels into
  the first atomic state save for the replacement. Keep old state on failures
  before that save and new state with labels on endpoint wait timeout.
  Preserve rollback on failed create/save and the repair command name in
  structured output. Keep signature and downgrade checks on their existing
  paths.
- **Regression test.** In `crates/driver-helper/src/tests.rs`, extend
  `repair_recreates_a_deleted_device_and_keeps_names` or add
  `failed_repair_of_deleted_device_preserves_cable_names`. Install in the
  fake platform, set labels, remove the fake device, inject a create failure,
  and assert the old durable state still contains the labels. Retry with
  endpoint arrival disabled and assert the new durable state also has them.
- **Verify with.** `cargo test -p audiorouter-driver-helper failed_repair_of_deleted_device_preserves_cable_names`;
  `cargo test -p audiorouter-driver-helper repair_recreates_a_deleted_device_and_keeps_names`.
  Use the guarded driver qualification runbook only in a separately
  authorized test environment.

### BE-006 — Export can report success for a bundle the importer refuses

**P1 · Confirmed · Size M · Dependencies none · Flags touches-api
(existing export errors only).** STATE-05/06.

- **Location and trace.** `PreparedBundleExport::write` at
  `crates/storage/src/lib.rs:787` serializes and publishes all collected
  assets without enforcing import bounds. `Storage::stage_session_bundle`
  (lines 3808–3820) and `Storage::stage_bundle` (lines 4012–4041) enforce
  compressed, expanded, entry and per-file limits. A valid session can
  reference four 64 MiB sounds from the 512 MiB library. Even if the sound
  bytes compress down, the resulting export exceeds 250 MiB expanded.
  Replacing an earlier file via `dispatch_session_export_file`
  (`crates/control/src/sessions.rs:1416`) can leave only the unusable new file.
- **Fix instructions.** In `PreparedBundleExport::write`, serialize the
  manifest once, enforce the same entry/count/expanded limits with checked
  sums before creating the destination, and bound plugin state reads before
  allocating. Verify actual output length after ZIP finish and funnel any
  limit failure into the existing cleanup branch. Use the existing
  `StorageError::DocumentTooLarge` mapping for size. Preserve staging on
  replacement, intentional missing-asset reporting, ZIP schema, and the
  current import limits.
- **Regression test.** In `crates/storage/src/lib.rs`, add
  `bundle_export_rejects_an_archive_its_importer_cannot_read`. Use small
  injected shared limits for the fixture. Exercise compressed, expanded
  and entry bounds on `PreparedBundleExport::write`, check that rejected
  output leaves no file, and round-trip a within-budget export through
  `stage_session_bundle`. Cover the real export dispatcher with existing
  destination bytes and an approved replacement, asserting those bytes
  survive the rejected export.
- **Verify with.** `cargo test -p audiorouter-storage bundle_export_rejects_an_archive_its_importer_cannot_read`;
  `cargo test -p audiorouter-control export_file`; apply AUTO-18 below.

### BE-007 — Durable graph commits skip the plugin scan recheck

**P1 · Confirmed · Size S · Dependencies none · Flags touches-api
(existing graph commit validation only).** API-05, VST capability verification.

- **Location and trace.** `commit_graph_scoped` in
  `crates/control/src/graph.rs:523` calls `validate_plugin_placeholders`
  for an in-memory plan. Its `PlanNotFound` fallback at lines 567–602
  reloads and commits a durable candidate via `restore_plan_with_ttl`.
  Domain validation there cannot see the current plugin scan. Plan a graph
  with a scanned plugin, supersede the directory's inventory without that
  plugin, and commit a still-live plan after process restart or memory
  eviction. The durable path accepts a candidate the in-memory path refuses.
  Worker startup has its own checks, so this finding concerns the graph
  commit.
- **Fix instructions.** Call `validate_plugin_placeholders(&durable.candidate)`
  after the TTL check and before moving the candidate into the store. Preserve
  the existing journal replay, warning/permission checks, revision and
  stopped-session predicates. Make the two fresh-commit paths share validation
  only if that can be done without moving it ahead of replay or changing
  error precedence.
- **Regression test.** In `crates/control/src/persistence_tests.rs`, add
  `durable_graph_commit_rechecks_current_plugin_scan`. Seed a scan using
  the plugin test inventory fixture, dispatch a plan to temporary storage,
  supersede the inventory, and reopen before dispatching `graph.commit`.
  Assert the same capability error as the in-memory case, unchanged
  revision/history and absent commit journal result.
- **Verify with.** `cargo test -p audiorouter-control durable_graph_commit_rechecks_current_plugin_scan`;
  `cargo test -p audiorouter-control graph_commit`; apply AUTO-18 below.

### BE-008 — HTTP auto-start can miss a backend that is still opening SQLite

**P1 · Confirmed · Size M · Dependencies none · Flags none.** HTTP lifecycle,
AUTO-05, STATE-08.

- **Location and trace.** `src-tauri/src/main.rs:2790` launches the backend
  asynchronously. It opens via `Storage::open_checked` (line 2165) before
  serving. Setup at line 3097 tries `auto_start_http_api` once (line 727).
  `HttpApi::start_on` in `src-tauri/src/http_api.rs:38–90` requires
  `system.describe`, but `connect_client_waiting` in
  `crates/transport/src/lib.rs:1685–1727` uses the 100 ms missing-pipe
  window. If SQLite takes longer, the shell logs once and a saved auto-start
  setting leaves Stream Deck and REST offline for the entire session.
- **Fix instructions.** Move only automatic startup off the setup callback.
  Refactor discovery from listener construction so the background job
  retries a typed backend-unavailable result within a bounded readiness
  window and passes successful discovery to the one-time listener setup.
  Tie publication to a generation invalidated by manual Start/Stop and by
  disabling auto-start, so late success cannot override the user's action.
  Preserve saved port, fallback to loopback when the chosen LAN address
  disappeared, token handling, and immediate reporting of a bind error.
- **Regression test.** In `src-tauri/src/main.rs`, add
  `http_auto_start_waits_for_backend_readiness`. Inject readiness that
  misses several attempts, then succeeds. Assert one listener activation.
  In a second case perform manual Stop before opening the readiness gate
  and assert no late activation. Use controlled steps instead of timing
  assertions based on wall-clock sleeps.
- **Verify with.** `cargo test --manifest-path src-tauri/Cargo.toml http_auto_start_waits_for_backend_readiness`;
  `cargo test --manifest-path src-tauri/Cargo.toml http_api::tests`.

### BE-009 — Named pipe replies and stop can wait indefinitely for peer I/O

**P1 · Confirmed · Size L · Dependencies none · Flags none.** SEC-01,
AUTO-05. Residual of the earlier request deadline and pipe capacity work.

- **Location and trace.** `serve_once_with_client_optional` in
  `crates/transport/src/lib.rs:1604–1622` bounds the input read, then calls
  synchronous `write_all` and `FlushFileBuffers`. The Windows flush waits
  for the client to read the response. A stalled local client can retain a
  worker indefinitely. On shutdown, `stop_control_io` (line 2270) uses
  repeatedly connecting wakeups that can each wait two seconds for a busy
  pipe. The client `round_trip_with_timeout` (line 1783) similarly has a
  synchronous write outside deadline enforcement. [Microsoft named pipe
  operations](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-operations).
- **Fix instructions.** Replace the production accept and transport
  read/write waits with interruptible operations and an absolute deadline
  per I/O phase. After a complete response, wait with a deadline for the
  one-shot client to close, using the broken-pipe completion as evidence
  of peer shutdown. This retains the wire framing and avoids a synchronous
  flush. Stop must signal the I/O wait directly and join within one shared
  deadline. Keep OVERLAPPED storage, events and buffers alive through
  completion after cancellation. Preserve same-user ACL/identity checks,
  framing limits, ordered reply delivery and notification behavior. Keep
  immediate disconnect from discarding a valid final response. Preserve
  existing handler response budgets independently of transport I/O.
- **Regression test.** Add
  `control_pipe_io_deadlines_include_response_and_stop` in
  `crates/transport/src/lib.rs` using a fake I/O completion layer that
  can hold the response completion or peer close. Assert expiry and stop
  signal both release the slot, and canceled buffers retire only after
  completion. Use a private pipe, healthy client and ordinary requests
  to verify final response delivery and reconnect after the transport
  change. Add a fake pending client-write assertion for the whole budget.
- **Verify with.** `cargo test -p audiorouter-transport control_pipe_io_deadlines_include_response_and_stop`;
  `cargo test -p audiorouter-transport --test busy_pipe_wait`;
  `cargo test -p audiorouter-transport idle_accept_waits_in_the_kernel_instead_of_polling`.

### BE-010 — Odd-length mono PCM24 WAV omits its final pad byte

**P2 · Confirmed · Size S · Dependencies none · Flags none.** REC-02/06/09.

- **Location and trace.** `WavWriter::finish_with_metadata` in
  `crates/recording/src/lib.rs:2226–2255` pads odd data only when there is a
  following LIST. Three mono 24-bit frames and no metadata produce a
  53-byte file instead of 54. A strict RIFF reader can reject the last
  chunk. `recover_wav_file` (line 2376) writes the same unpadded layout.
  An existing assertion at line 3502 pins the wrong size.
  [Microsoft RIFF format](https://learn.microsoft.com/en-us/windows/win32/xaudio2/resource-interchange-file-format--riff-).
- **Fix instructions.** Derive pad from data size parity, include it in
  RIFF and physical file length, and keep `dataSize` equal to sample bytes.
  Apply the same rule in recovery after truncating to whole frames, write
  a zero pad, and keep the format-specific frame count. Use the padded size
  for the write/finalize and segment maximum guards. Keep the library
  able to open earlier unpadded takes and preserve LIST layout. Leave
  PCM conversion and dithering unchanged.
- **Regression test.** In `crates/recording/src/lib.rs` update
  `pcm24_writes_three_bytes_per_sample_and_sanitizes_nonfinite` to assert
  54 bytes, RIFF size 46, a zero final pad and nine declared data bytes.
  Add `recovered_mono_pcm24_pads_odd_data` with three complete frames
  and an incomplete tail. Assert three recovered frames, matching header
  sizes and one pad byte even on repeated recovery.
- **Verify with.** `cargo test -p audiorouter-recording pcm24`;
  `cargo test -p audiorouter-recording wav_metadata_survives_an_odd_sized_data_chunk`;
  `cargo test -p audiorouter-recording default_wav_segment_frames`.

### BE-011 — Generic CLI API calls misread an optional database flag

**P2 · Confirmed · Size S · Dependencies none · Flags none.** AUTO-01/03.

- **Location and trace.** `api_subcommand` in `crates/cli/src/lib.rs:925`
  treats the fourth argument as a params file or stdin before checking
  `--database`. The documented `api call sessions.list --database <path>
  --json` requests no params, so the parser treats `--database` as a
  relative filename and rejects it.
- **Fix instructions.** Parse the optional params argument only if the
  first trailing argument precedes the optional `--database <path>` pair.
  Validate remaining arguments before performing reads. Retain `-` stdin,
  bounded JSON object decoding, absolute params paths and the same
  `ControlPlane::dispatch` route.
- **Regression test.** Extend
  `generic_api_call_uses_the_shared_dispatcher` in `crates/cli/src/lib.rs`
  with a temporary database containing a known session. Pass the argv
  from the API reference with no params file and assert it returns that
  session. Add missing value and trailing extra argument cases.
- **Verify with.** `cargo test -p audiorouter-cli generic_api_call_uses_the_shared_dispatcher`.

### BE-012 — Explicit null JSON-RPC IDs are read as absent

**P2 · Confirmed · Size S · Dependencies none · Flags touches-api
(protocol envelope only).** API-01.

- **Location and trace.** `JsonRpcRequest` and `parse_rpc_message`
  in `crates/protocol/src/lib.rs:227–300` deserialize both omitted and
  present-null `id` as `None` despite validation permitting null.
  `ControlPlane::dispatch_message_authorized_with_client`
  (`crates/control/src/lib.rs:1134–1178`) suppresses replies to ordinary
  reads with `id: null`, including inside batches. Only an absent ID makes
  a notification. [JSON-RPC 2.0 request object](https://www.jsonrpc.org/specification#request_object).
- **Fix instructions.** Use
  `#[serde(default, deserialize_with = "deserialize_present_request_id", skip_serializing_if = "Option::is_none")]`
  on the request ID. Deserialize a present ID as `Value` then wrap in
  `Some`. Preserve response serialization of null, existing per-method
  notification policy, bounds and authorization checks.
- **Regression test.** In `crates/protocol/src/lib.rs` add
  `explicit_null_id_is_distinct_from_notification` covering singles,
  mixed batches, and serialization of Rust `None`. In control's
  dispatcher tests add `null_id_receives_a_response` using a framed
  `status.get` and assert the response ID stays null while an omitted
  ID still follows the notification path.
- **Verify with.** `cargo test -p audiorouter-protocol explicit_null_id_is_distinct_from_notification`;
  `cargo test -p audiorouter-control null_id_receives_a_response`;
  apply AUTO-18 below.

### BE-013 — Late process-loopback completion retains its result and activation state

**P2 · Confirmed for the leak, likely for the pointer hazard · Size M ·
Dependencies none · Flags needs-windows-hardware for final WASAPI evidence.**
CAP-06, ARCH-05.

- **Location and trace.** `ProcessLoopbackCapture::open` at
  `crates/windows-audio/src/lib.rs:4693–4774` passes a pointer to a
  stack field and forgets the owning struct on timeout or poison. This
  strands the COM operation, handler and heap-backed parameter payload.
  `ProcessLoopbackCompletionHandler::ActivateCompleted` at lines
  4527–4559 publishes the raw owned result after the waiter has gone,
  with no release path. Forgetting the struct cannot extend the lifetime
  of the stack field if an OS implementation retains its address. That
  last behavior was inferred from the code's stated lifetime assumption.
  [Microsoft activation callback lifetime](https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-activateaudiointerfaceasync).
- **Fix instructions.** Give activation parameters stable heap storage
  owned through callback completion. Use a shared waiting/completed/abandoned
  state and explicit ownership transfer; a late callback keeps and releases
  its own successful COM result. Handle completion racing timeout: the
  side that claims the result is the sole owner. Release the operation and
  handler after completion without a retained reference cycle, using existing
  apartment rules or explicit marshaling where required. Keep the five-second
  caller budget and preserve the exact selected process tree with no fallback.
- **Regression test.** Add
  `process_loopback_activation_storage_survives_timeout_and_late_completion`
  in `crates/windows-audio/src/lib.rs`, with a device-free deferred
  completion seam and a drop-counted payload/result. Simulate immediate
  success, timeout followed by success, and immediate start failure. Assert
  the parameter address stays stable until completion and each owned value
  is released once. Document the safety invariants.
- **Verify with.** `cargo test -p audiorouter-windows-audio process_loopback_activation_storage_survives_timeout_and_late_completion`.
  Run attended process capture separately on an authorized Windows endpoint.

### BE-014 — Duplicate edge IDs can delete an unrelated connection during insertion

**P2 · Confirmed · Size M · Dependencies none · Flags touches-api
(existing graph validation).** GRAPH-01/07/09, STATE-06.

- **Location and trace.** `validate_session` in
  `crates/domain/src/lib.rs:2733–2837` validates the ID string and
  deduplicates the four connection endpoints, leaving duplicate edge ID
  strings on different connections valid. `insert_on_edge` in
  `crates/control/src/simple.rs:331–341` removes all edges with the chosen
  edge's ID. With two distinct fan-out edges sharing an ID in a saved or
  imported graph, inserting a tool on one can remove the other silently.
- **Fix instructions.** Track unique edge IDs in the domain validation
  path for new plans and imports, returning `ValidationError::DuplicateId`
  on the second edge with `edges[i].id`. Protect existing saved sessions
  before enabling stricter storage validation. Use a deterministic,
  collision-checked repair of duplicate edge IDs in the legacy read path
  or a tested schema migration. Preserve the first ID, all edge endpoints,
  matrices, enable flags and session revision. Change `insert_on_edge`
  to remove only the selected exact connection as defense for legacy
  data. Keep ordinary fan-out and independent node/edge ID namespaces.
- **Regression test.** Add `duplicate_edge_ids_are_rejected_for_distinct_connections`
  in `crates/domain/src/lib.rs` and
  `inserting_a_tool_keeps_the_other_fanout_connection` in
  `crates/control/src/simple_tests.rs`. Start with two distinct outgoing
  edges carrying the same ID via a legacy stored-session fixture. Verify
  legacy read and insertion keep both branches (one now split into two
  edges), and a fresh planned duplicate gets the exact second-edge error.
- **Verify with.** `cargo test -p audiorouter-domain duplicate_edge_ids_are_rejected_for_distinct_connections`;
  `cargo test -p audiorouter-control inserting_a_tool_keeps_the_other_fanout_connection`;
  `cargo test -p audiorouter-storage session_inventory`; apply AUTO-18 below.

### BE-015 — WAV splitting drops live frames and misses in-chunk boundaries

**P0 · Confirmed · Size L · Dependencies none · Flags touches-api,
touches-audio-thread.** REC-04/06/08.

- **Location and trace.** `maintain_node_recordings` in
  `crates/control/src/recording.rs:529–559` samples the queue's committed
  end, then dispatches a split. `ThreadedRecorderWorker::split`
  (`crates/control/src/threaded_recorder.rs:174–187`) closes tap admission
  via `drain_before_recorder_pause`
  (`crates/control/src/recorder_workers.rs:1879–1895`). A dedicated pump
  continues, so blocks arriving during split are discarded. The next block
  can fail the discontinuity check. A block admitted since the snapshot can
  instead advance the worker past the requested boundary and fail the split.
  Separately, `SegmentedWavRecorder::split` and
  `drain_queue_with_checkpoint` (`crates/recording/src/lib.rs:2575–2658`)
  advance controller time on request and rotate only if an iteration starts
  at the exact marker. A local scratch run with a split at frame 2 and six
  frames in one chunk wrote one part with six frames. Chunks of one and five
  frames produced `FrameWentBackwards`. Both should produce parts of two
  and four frames.
- **Fix instructions.** Keep the tap open for split. Schedule and serialize
  the split in the encoder worker. Pick the actual boundary at or after the
  already-written frontier. While draining, cap each write by both segment
  room and frames to the pending boundary. Update `RecorderController` and
  rotate at the actual boundary once, including when the size limit and
  manual split coincide. Change `control_recorder_node` and the maintenance
  timer to use the actual accepted boundary for events/metadata and the next
  interval. Preserve pause/stop admission barriers, paused-split semantics,
  the ordinary size limit, and failure reporting for a genuine queue overrun.
- **Regression test.** Add `manual_wav_split_hits_boundary_inside_chunk` in
  `crates/recording/src/lib.rs` with the two scratch cases and verify all
  frames, file sizes and checkpoint part boundaries. In
  `crates/control/src/threaded_recorder.rs`, add
  `wav_split_preserves_blocks_produced_while_split_is_pending`: gate a
  worker split, produce blocks via the tap while the command is pending,
  then release it and verify admission never closed and all frames occur
  once. Dispatch split with a fake recorder through normal control entry,
  including an already-written frontier and a paused recorder.
- **Verify with.** `cargo test -p audiorouter-recording manual_wav_split_hits_boundary_inside_chunk`;
  `cargo test -p audiorouter-control wav_split_preserves_blocks_produced_while_split_is_pending`;
  `cargo test -p audiorouter-recording segmented_wav_recorder`; apply AUTO-18.

### BE-016 — Push-to-talk can leave the microphone unmuted after key-up

**P1 · Confirmed · Size L · Dependencies none · Flags touches-api,
touches-audio-thread, needs-owner-decision.** SEC-06, UI-10.

- **Location and trace.** `execute_invocation` in
  `src-tauri/src/keybinds.rs:642–664` uses two separate writes to the durable
  global latch. `dispatch_privacy_mute`
  (`crates/control/src/safety.rs:691–740`) persists the press's unmute.
  A backend/transport failure on release is logged at `keybinds.rs:747`
  and can leave the route unmuted through restart. Reliable delivery to
  the shell's keybind queue cannot establish durable application of key-up.
- **Fix instructions.** Leave the manual latch durable. Add a backend-owned
  expiring PTT permit keyed to each hold, with bounded refreshes while the
  shell identifies that hold as active. Set or release permits with an
  authenticated action and handle stale release/refresh safely. Feed a
  prepublished deadline/permit into the existing audio privacy gate so expiry
  is fail-closed even when control dispatch stalls. Clear holds on shutdown,
  sleep/lock, device recovery and startup. Preserve protected microphone
  failure mute and independent manual mute/toggle behavior. Owner decision
  before implementation: choose one active hold at a time or overlapping
  holds, and approve the maximum time audio may remain open after a lost
  release. Prefer a single hold and an explicitly bounded short expiry.
- **Regression test.** In `crates/control/src/safety_tests.rs` add
  `ptt_lost_release_expires_without_persisting_unmute`. Use an injected
  clock and fake audio gate, send press and refresh through the production
  authorization/dispatch path, advance without release and assert silence.
  Reopen the temp DB and assert the original manual latch. Check that a late
  message from the old hold cannot authorize or release a newer hold.
- **Verify with.** `cargo test -p audiorouter-control ptt_lost_release_expires_without_persisting_unmute`;
  `cargo test --manifest-path src-tauri/Cargo.toml keybinds`;
  `cargo test -p audiorouter-engine --test source_combinations`; apply AUTO-18.

### BE-017 — A live endpoint edit can report applied while using the old device

**P1 · Confirmed · Size M · Dependencies none · Flags touches-audio-thread,
needs-windows-hardware for final binding evidence.** CAP-02/13, GRAPH-08.

- **Location and trace.** Native multi-input preparation binds actual device
  IDs in `crates/control/src/native_dispatch.rs:665–728`. A later change
  to `endpointId` on the same node can be classified as parameters-only
  (`graph.rs:62–87`). `republish_running_native_graph` in
  `crates/control/src/status.rs:245–265,371–408` checks spatial options
  and reports success after `replace_path_set`. The engine's
  `RealtimeMixerFanout::replace_paths` in `crates/engine/src/lib.rs:4810`
  compares node IDs and shape. It leaves the existing WASAPI capture/render
  objects intact. The saved destination and active audio can disagree.
- **Fix instructions.** Keep the exact prepared device selectors and
  resolved IDs/directions alongside the attached worker. Compare candidate
  binding settings against those applied values before live publication
  and when starting a previously prepared worker. Classify a changed binding
  as restart-required and use existing restart authorization and recording
  guards. Keep explicit endpoint identity, allow unrelated live parameter and
  alias/name changes without device restart, and preserve the old actual
  binding when restart is refused. Never substitute another capture.
- **Regression test.** In `crates/control/src/native_paths_tests.rs`, add
  `live_endpoint_edit_requires_rebind_even_when_node_ids_match`. Attach a
  fake multi-path worker with old exact IDs; commit new input and output
  IDs separately with automatic restart disabled. Assert saved desired
  revision, restart required, and unchanged actual bindings. Assert
  that gain-only edits still publish. In attended qualification inspect
  device identity and which endpoint receives the synthetic test signal.
- **Verify with.** `cargo test -p audiorouter-control live_endpoint_edit_requires_rebind_even_when_node_ids_match`;
  `cargo test -p audiorouter-engine --test source_combinations`.

### BE-018 — Sidechain VST3 editors still snap back to saved parameter values

**P1 · Confirmed · Size S · Dependencies none · Flags none.** GRAPH-08,
plugin editor control. Recurrence of the 0.0.21 slider finding on a
different worker path.

- **Location and trace.** Ordinary plugin processing uses
  `changed_parameters` at `crates/plugin-host/src/lib.rs:5819,6326`.
  `run_supervised_bus_worker` (lines 2390–2400 and 2465) sends its entire
  saved template with every `ProcessBuses` request. In
  `tools/m06-vst3-worker/main.cpp:2648` these events are forwarded to
  `effect.process_buses`. A saved host-controlled parameter on a loaded
  sidechain plugin is reasserted when audio keeps running, so the editor's
  knob adjustment cannot persist.
- **Fix instructions.** Remember the last sent parameter template per
  worker generation in `run_supervised_bus_worker`. Send the initial or
  changed template once; send an empty event list for unchanged quanta.
  Reset sent state when recovery creates a replacement worker. Preserve
  explicit control writes, MIDI/parameter ordering, reconnect semantics
  and the ordinary single-bus behavior.
- **Regression test.** In `crates/plugin-host/tests/worker_process.rs`
  add `sidechain_parameter_events_are_sent_once_per_change_and_after_restart`.
  Use the multi-bus fixture to capture successive event lists across
  first process, unchanged process, template edit and replacement. Assert
  the second call has no parameter events and the other three send the
  appropriate saved template.
- **Verify with.** `cargo test -p audiorouter-plugin-host --features test-fixtures --test worker_process sidechain_parameter_events_are_sent_once_per_change_and_after_restart`;
  `cargo test -p audiorouter-plugin-host slider_events_are_sent_once_per_change_so_editor_edits_survive`.

### BE-019 — Input Switch rejects the specified one-live-input layout

**P1 · Confirmed · Size S · Dependencies none · Flags none.** DSP-14, GRAPH-05.

- **Location and trace.** `compile_mixer_entry` in
  `crates/engine/src/lib.rs:7882–7897` requires two incoming switch edges.
  The connected-mixer compiler
  (`crates/engine/src/connected_mixers.rs:283–294`) also requires both A
  and B. `compile_native_paths_with_plugins_and_audio` prunes disabled
  source branches before this check. Both an unwired side and a pruned
  side can make the route fail preparation instead of allowing the
  remaining side to play as specified.
- **Fix instructions.** Allow one or two distinct named A/B feeds at each
  check. Keep side identity by its name, never by position in a compacted
  list. Use `InputSwitchState`'s side mapping so the selected missing side
  is silent. Preserve duplicate-side/empty topology validation, gain and
  fade behavior for two inputs, and connected Mixer summation.
- **Regression test.** Add
  `input_switch_accepts_one_live_side_in_direct_and_connected_layouts`
  to `crates/engine/tests/source_combinations.rs`. Compile via the native
  route layout selector with one A, one B, and both wired but one disabled.
  Cover direct output and output through a downstream Mixer. For each,
  select the available side and assert tone after settling the fade, then
  select the missing side and assert only the unrelated mixer input remains.
- **Verify with.** `cargo test -p audiorouter-engine --test source_combinations`;
  `cargo test -p audiorouter-engine --test tool_combinations`.

### BE-020 — An in-flight Audio File block can undo Stop's rewind

**P1 · Confirmed · Size M · Dependencies none · Flags touches-audio-thread.**
ARCH-04, GRAPH-08.

- **Location and trace.** `dispatch_audio_source_transport`
  (`crates/control/src/audio_media.rs:707–735`) uses a shared source handle.
  `AudioFileSource::process` in
  `crates/engine/src/audio_file_source.rs:338–393` captures the cursor
  and playing flag, then writes progress and EOF state unconditionally.
  Stop at lines 313–315 can rewind during rendering, after which the
  old write reinstates a nonzero cursor. Next Play resumes mid-file.
  An old EOF can also overwrite a newer transport state.
- **Fix instructions.** Publish state, cursor and a command revision
  together. A bounded packed atomic with checked bit allocation is one
  option; the audio callback takes one snapshot and makes one
  compare-exchange for progress/EOF. A concurrent command invalidates
  that commit. Document the maximum cursor and revision-wrap assumptions
  and keep the audio path bounded. Preserve pause cursor, loop behavior,
  status vocabulary and no allocation/locking in `process`.
- **Regression test.** In `crates/engine/src/audio_file_source.rs`, add
  `audio_file_inflight_block_cannot_undo_transport_command`. Pause at a
  deterministic seam between render and progress commit, Stop and then
  release render. Assert next Play begins with the first marker. Add the
  newer command versus stale EOF case. Exercise the existing control
  `audioSource.transport` dispatcher fixture as well.
- **Verify with.** `cargo test -p audiorouter-engine audio_file_inflight_block_cannot_undo_transport_command`;
  `cargo test -p audiorouter-control audio_source_transport`;
  `cargo test -p audiorouter-engine --test source_combinations`.

### BE-021 — Cancel and Install can both win during update finalization

**P1 · Confirmed · Size M · Dependencies none · Flags none.** UI-18, SEC-11.

- **Location and trace.** `install` in `src-tauri/src/app_update.rs:522–570`
  clones a verified update and waits for backend finalization while the
  phase stays Ready. `cancel` (lines 263–281) can supersede the generation
  and remove the staged file. `AppUpdate::set` (lines 230–242) ignores a
  stale generation, but the install task still launches using the bytes
  it holds. A second Install can also claim the same ready update.
- **Fix instructions.** Atomically reserve Ready plus its version, verifier
  and generation under one synchronization boundary before finalization.
  Report Installing for the claimed attempt and make cancellation ineffective
  for that phase, including leaving the generation unchanged. Only the claim
  owner may finalize or invoke the installer.
  Return to Ready after a refused finalization if the verified stage is
  intact. Keep failure reporting for missing/bad bytes and launch failure,
  and preserve signature verification and explicit restart consent.
- **Regression test.** In `src-tauri/src/app_update.rs` add
  `running_install_owns_the_verified_update`. Inject verifier, installer
  and a gated finalizer. Start Install, attempt Cancel and a second Install
  before releasing the finalizer, and assert one finalizer and one launch
  from the still-current claim. Inject a refused finalization and assert
  zero launches and a verified stage still available to retry.
- **Verify with.** `cargo test --manifest-path src-tauri/Cargo.toml running_install_owns_the_verified_update`;
  `cargo test --manifest-path src-tauri/Cargo.toml app_update::tests`.

### BE-022 — Queued network audio survives a live sender or pairing change

**P1 · Confirmed · Size M · Dependencies BE-004 · Flags touches-audio-thread.**
CAP-13, network pairing and desired/observed separation.

- **Location and trace.** `NetworkReceiver::reconfigure` and
  `set_pairing_key` (`crates/windows-audio/src/network_audio.rs:875–916`)
  change endpoint/key state. `receive_loop` (lines 998–1010) resets replay
  state but leaves the ready/current packets. `Playout::read`
  (lines 1202–1235) can continue playing the previous sender's buffered
  audio after selecting a different, silent sender.
- **Fix instructions.** Apply a coherent receiver configuration epoch that
  changes for actual peer/key changes. Stamp each accepted packet with the
  epoch it was validated under, discard stale current/ready packets with
  bounded work, recycle each once, and account its unconsumed frames. At
  the commit boundary invalidate that input's feeder carry and mixer pending
  input state. Preserve the clock, existing pairing protocol, no-op/key
  equality behavior and buffer-length-only edits.
- **Regression test.** In `crates/windows-audio/src/network_audio.rs`
  add `network_receive_drops_buffered_audio_on_live_peer_or_key_change`.
  Seed old markers in both current and ready queues and a fresh marker
  after changing the peer or key. Assert the old markers never reach the
  output, buffer accounting converges, and identical settings keep existing
  buffered audio. Cover a packet validated just before epoch change.
- **Verify with.** `cargo test -p audiorouter-windows-audio network_receive_drops_buffered_audio_on_live_peer_or_key_change`;
  `cargo test -p audiorouter-windows-audio replayed_paired_packets_are_rejected_and_counted`;
  `cargo test -p audiorouter-engine --test source_combinations`.

### BE-023 — Timed-out VST2 editor shutdown can unload an executing plugin

**P1 · Confirmed · Size M · Dependencies none · Flags none.** SEC-07,
ARCH-02/05. Windows process and window fixtures are needed. Audio hardware
is unnecessary for this regression.

- **Location and trace.** `Vst2EditorThread::spawn_loading_selected`
  (`crates/plugin-host/src/vst2.rs:3099–3102`) leaves the UI thread with
  the effect pointer while transferring the library to the worker thread.
  `Vst2EditorThread::drop` (lines 3169–3180) can leave the UI thread
  running after a two-second wait. Worker local drop order
  (`crates/plugin-host/src/bin/audiorouter-plugin-worker.rs:224–232`)
  then reaches `Vst2Library::drop` (`vst2.rs:2473–2492`), which closes
  the effect and unloads its DLL while an editor callback may still be
  using both. The crash is isolated to the plugin worker.
- **Fix instructions.** Make editor retirement return a positive join
  outcome before library destruction, including error exits and chain
  replacement. Give the disposable worker an explicit bounded process-exit
  path on timeout that bypasses VST2 Rust destructors, or transfer both
  owners into a single lifetime whose storage stays alive through callback
  exit. Keep the loading/editor thread affinity, ordinary joined shutdown,
  supervisor failure reporting and crash containment. Document how the
  callback's raw pointer remains valid.
- **Regression test.** Add
  `vst2_shutdown_never_unloads_while_editor_callback_is_in_flight` in
  `crates/plugin-host/tests/worker_process.rs`. Block editor Close in a
  fixture DLL, signal when it enters, request worker shutdown, and observe
  a bounded worker exit without an effect-close/unload callback while
  editor Close remains in flight. Run the existing pumped-parent editor
  test to check the normal join path.
- **Verify with.** `cargo test -p audiorouter-plugin-host --features test-fixtures --test worker_process vst2_shutdown_never_unloads_while_editor_callback_is_in_flight`;
  `cargo test -p audiorouter-plugin-host --features test-fixtures --test worker_process supervised_vst2_worker_survives_its_editor_window_being_built`.

### BE-024 — Credential verification performs disk and DPAPI work before pumping

**P1 · Confirmed · Size M · Dependencies none · Flags touches-audio-thread.**
ARCH-04, SEC-02/03.

- **Location and trace.** `serve_control_plane_frames` in
  `crates/transport/src/lib.rs:2294–2334` dispatches before servicing
  native audio. Its `dispatch_control_frame` at lines 2378–2392 verifies
  credentials for an enrolled pipe request before looking up the grant.
  `client_credentials::verify` (line 151 in the adjacent module) checks
  paths, reads the credential and calls DPAPI synchronously. Slow storage
  or DPAPI stalls service passes, including for a read or a refusal.
  This is separate from the repaired live revocation behavior.
- **Fix instructions.** Decode and verify the bounded credential envelope
  in the authenticated I/O worker before queueing a control frame.
  Convey a private typed identity proof or failure from that boundary.
  Keep live grant lookup/revocation on the control plane for each call,
  preserve trusted same-process adapter identity and fail-closed behavior,
  and avoid sending credential bytes to diagnostics or the service queue.
  Preserve existing framing and scope handling for legacy reads.
- **Regression test.** In `crates/transport/src/lib.rs` add
  `credential_verification_does_not_stall_service_passes`. Use a private
  production pipe and an injected verifier barrier. Assert service observer
  ticks advance while verification is pending. Release it and exercise
  authorized, denied and newly revoked identities through existing fixtures.
- **Verify with.** `cargo test -p audiorouter-transport credential_verification_does_not_stall_service_passes`;
  `cargo test -p audiorouter-cli --test security_boundaries real_mcp_pipe_preserves_roles_and_live_revocation`.

### BE-025 — Endpoint Loopback passes the portable matrix but fails native multi-path preparation

**P1 · Confirmed · Size M · Dependencies BE-017 for binding retention ·
Flags touches-api, needs-windows-hardware.** CAP-08/13 and the source-layout owner rule.

- **Location and trace.** `source_combinations.rs:37–47` classifies
  `EndpointLoopback` as a source and the portable engine uses it in
  its fixture matrix. `dispatch_native_paths_prepare`
  (`crates/control/src/native_dispatch.rs:777–782`) explicitly rejects
  the node when real Play selects the multi-path worker. A user can
  play a loopback route that uses the single-path worker, then add an
  unrelated Mixer input and be refused by native preparation despite
  the now-mixed route compiling.
- **Fix instructions.** Add an exact render-endpoint binding to
  `NativeMultiInputSourceBinding` in `native_paths.rs`. Resolve both
  pinned-ID and explicit default-role sources through the existing
  loopback selector policy. Validate the resolved endpoint and
  feedback before opening it. Use `SharedCapture::open_loopback_at_rate`
  and the existing channel/rate conversion rules in multi-input preparation.
  Extend the exhaustive classification and native binding diagnostics.
  Preserve the selected source identity, explicit follow-default behavior,
  data format and graph feedback checks. Handle managed virtual cable
  sources under their separate bridge ownership rules.
- **Regression test.** Add `endpoint_loopback_can_feed_native_mixers` in
  `crates/control/src/native_paths_tests.rs`. Inject a render inventory and
  capture factory at the binding seam, use the normal path selector and
  invoke `nativePaths.prepare` for pinned and role-selected loopback
  combined with another source. Assert exact loopback binding, correct rate,
  no fallback, and rejection of a known self-loop. Add a connected Mixer
  case. Separately exercise real Windows loopback in standalone, fan-out,
  Mixer and connected Mixer layouts during authorized hardware checks.
- **Verify with.** `cargo test -p audiorouter-control endpoint_loopback_can_feed_native_mixers`;
  `cargo test -p audiorouter-engine --test source_combinations`;
  `cargo test -p audiorouter-engine --test tool_combinations`; apply AUTO-18.

### BE-026 — A multi-bus plugin result can be accepted under the wrong quantum identity

**P2 · Confirmed · Size S · Dependencies none · Flags none.** ARCH-06/09.

- **Location and trace.** `WorkerProcess::process_buses` in
  `crates/plugin-host/src/lib.rs:7760–7794` verifies result layout and
  internally consistent frame shapes. It doesn't compare the result set
  against the submitted identity. `run_supervised_bus_worker`
  (lines 2465 and 2521–2527) then assigns the submitted identity when
  publishing samples. A stale result with matching shape and internally
  consistent bus identities can therefore play as the current quantum.
- **Fix instructions.** Compare sequence, deadline tick and frame count
  against the actual submitted set after validating output layout.
  Share the comparison with the existing `WorkerBusSession::accept_result`
  where practical. Return the same protocol error class used for other
  mismatches and let supervision retire the worker. Keep asymmetric
  layouts, existing timeout semantics, and the protected-path failure
  policy.
- **Regression test.** In `crates/plugin-host/tests/worker_process.rs`
  add `multi_bus_result_requires_matching_quantum_identity`. Use a
  bounded worker fixture for internally consistent frames with a different
  sequence, deadline or frame count, and assert protocol refusal with no
  output published. Assert a well-formed result of the correct identity
  still publishes on an asymmetric layout.
- **Verify with.** `cargo test -p audiorouter-plugin-host --features test-fixtures --test worker_process multi_bus_result_requires_matching_quantum_identity`;
  `cargo test -p audiorouter-plugin-host --features test-fixtures --test worker_process typed_multi_bus_worker_preserves_main_output_for_asymmetric_layout`.

## Fix plan

Each batch gets its own branch and commit. The instructions above are
proposed tests, with no claim that they were run as part of this review.

1. **Quit (BE-001).** Cheaper model. Ship independently. Exercise the actual
   tray dispatch path with a disposable database and fake recorder.
2. **Recorder splitting (BE-015).** Strong model. Fix before the next
   release. Require continuous tap admission, exact file boundaries and a
   distinct pause/stop test.
3. **Push-to-talk (BE-016).** Strong model with owner decision on hold
   lifetime. Verify expiry when service dispatch is delayed.
4. **Isolated file and CLI correctness (BE-005, BE-010, BE-011).** Cheaper
   model. Exercise fake driver repair before and after durable state
   publication, assert WAV bytes, and run the exact documented CLI argv.
5. **Validation and portability (BE-006, BE-007, BE-012, BE-014).** Cheaper
   model for the isolated validation changes. Strong review of BE-014's
   legacy compatibility and BE-006's publication cleanup. Exercise covered
   behavior at both storage/protocol and dispatcher boundaries.
6. **Engine routing and plugin messages (BE-002, BE-018, BE-019, BE-026).**
   Cheaper model with review of the audio gate change. Run both route
   combination suites.
7. **Live worker publication and native bindings (BE-003, BE-004, BE-017,
   BE-020, BE-022, BE-025).**
   Strong model. Retire outside the slot first, make network publication
   atomic, then reject stale packets. Qualify physical device changes and
   continuity under isolated authorized conditions.
8. **Shell lifecycle (BE-008, BE-021).** Strong review of asynchronous
   cancellation and user action precedence. Use fake finalizer and readiness.
9. **Native lifetime and transport (BE-009, BE-013, BE-023, BE-024).**
   Strong model for overlapped I/O, COM ownership, VST2 retirement and
   authentication handoff. Use private IPC and fake completion tests, with
   attended Windows capture qualification for BE-013.

For **each batch**, the done checklist is:

- [ ] Start with the listed failing regression per defect and rerun through the
      named production entry point. Run the per-finding commands and record
      command, platform, result and evidence location. Check applicable
      source/tool combinations, signal continuity and device evidence
      separately from portable tests.
- [ ] Run `cargo fmt --all` and
      `cargo fmt --manifest-path src-tauri/Cargo.toml`. Confirm both using
      `-- --check`.
- [ ] Run `cargo clippy --workspace --all-targets --all-features -- -D warnings`
      and `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings`.
      Record any gated evidence explicitly.
- [ ] Apply AUTO-18 to flagged items. Inspect the full diff, record migration
      or compatibility effects, and preserve unrelated workspace edits.
      Roll back the affected batch by reverting its commit, with a backup
      and explicit compatibility handling before any persisted-schema change.

**AUTO-18 for BE-006, BE-007, BE-012, BE-014, BE-015, BE-016 and BE-025.** Exercise the
method through `ControlPlane::dispatch` (or the framed dispatcher for
envelope semantics), and through `mcp_tool_call` where an existing default
tool reaches it. Verify REST uses the same authorization and result.
If a method contract changes, update `API_METHODS`, input/output schemas,
authorization and `contracts/src/index.ts`; verify the default MCP
tool/annotations or the reason in `MCP_EXCLUDED_METHODS`. Keep reachability
with `every_api_method_is_reached_by_a_default_mcp_tool_or_excluded`.
Keep node-targeted operations on optional `sessionId` and backend-resolved
ID/exact-name `nodeId`. Update the exhaustive `node_parameter_schema`
if a node setting changes. Refresh recipes for non-obvious workflows,
preserve Observer/Editor/Operator guidance, and regenerate
`docs/operations/api-reference.md` and the site catalogs when their
contract inputs change. Run `npm --prefix contracts run check:drift`
and `cargo test -p audiorouter-cli every_api_method_is_reached_by_a_default_mcp_tool_or_excluded`.

## Rejected / not a bug

- Ordinary recorder worker file writes do not require control-thread draining.
  `ThreadedRecorderWorker` owns queue draining, as established by the
  earlier recorder follow-up. BE-001 skips finalization on a different path.
- The previous 100 MiB SQLite backup finding is repaired. The current total
  includes the audio library and is checked before copying and on output.
  Session ZIP limits in BE-006 are separate.
- Level-only or identical pairing settings should keep their existing replay
  window. The network setter checks equality before clearing crypto state.
- The CABLE-B eight-channel output restriction and licensed plugin latency
  qualification remain explicit owner gates in the active plan.
- The WAV inspector's refusal of a short payload is intentional. Its simple
  header parser explains why the previous writer regression never required the
  final pad byte.
- The old Network Receive frame-count wrap is repaired. The receiver accounts
  for frames before queue publication and rolls back rejected pushes.
- MCP live grant revocation remains effective. The enrolled pipe path looks
  up the current role on each request after credential verification.
- The native file dialog frees the COM-returned path before returning a string
  conversion failure.

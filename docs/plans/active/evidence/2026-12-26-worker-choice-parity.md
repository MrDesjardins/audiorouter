# Worker choice parity (configuration review WP3, F14-F17, F25, F31)

Branch `fix/cfgrev-wp3` (from `6bc07ed5e`). Date 2026-12-27. Nothing here ran against a
live device, the built exe, or Playwright.

## The map before the change

| Door | Entry | Worker decision | Compiler |
|---|---|---|---|
| Desktop | `ui/src/App.tsx` `startSession` | UI branches on `needsNativePaths`, `generatedOnlyRoute`, `applicationOnlyRouteSource`, `mixerRouteSources`, `routeEndpointBinding` (this last fell back to a localStorage endpoint hint) | `nativeEndpoints.prepare` -> endpoint worker (`compile_session`, a straight chain); `nativeApplications.prepare`; `nativePaths.prepare` -> `native_paths_session` + `compile_native_paths_with_plugin_flags` |
| REST | `sessions.play` -> `simple_play` (`crates/control/src/simple.rs`) | always `dispatch_native_paths_prepare` | multi-path compiler |
| MCP | default tool `play` -> `sessions.play` | same as REST | multi-path compiler |

Sessions that got different answers (from `ui/src/configurationMatrix.fixture.json`, 57
cases): any with an application source by name or two apps or apps in connected Mixers
(UI refused, backend resolved them); mono/stereo device pairs and mono tools between
stereo devices (endpoint compiler refused, multi-path played: F31); a connection that
reaches no output (endpoint compiler played the input: F25); a Mixer or device that is
off or bypassed (endpoint played dry, multi-path refuses until WP4); a route with an
unchosen device (UI rescued it from a localStorage hint, REST/MCP refused).

## What changed

- `crates/control/src/worker_choice.rs`: one backend predicate, `choose_native_worker`.
  Exhaustive `match` on `NodeKind`, no `_` arm. Single-endpoint only for exactly one
  enabled microphone -> a straight chain of one width -> one output device. Everything
  else is `Paths` with a reason.
- Why single-endpoint stays: it is the owner's everyday route, and it is the only worker
  that can preview an unsaved edit (`candidate`, spec `10-api.md`).
- `nativePaths.prepare` follows the predicate, replaces this session's stopped worker
  (REST Play, Stop, Play used to fail with "native worker is already attached"), takes an
  optional `candidate`, and answers `worker` and `prepared`. Updated: `api_schema.rs`,
  `api_output_schema.rs`, `authorization.rs`, `contracts/src/index.ts`, `api-reference.md`,
  `10-api.md`. `nativePaths.prepare` stays in the MCP exclusion list (native reason); the
  `play` tool reaches it through `sessions.play`. Drift check passes.
- An unchosen or unplugged device is reported as `nodeNotReady` against its node.
- UI: `startSession` sends the route to the backend and lets it pick (`playPlan.ts`,
  `prepareNativePaths(sessionId, candidate?)`). Deleted `needsNativePaths`,
  `generatedOnlyRoute`, `applicationOnlyRouteSource`, `mixerRouteSources`,
  `unboundDeviceNodes`, `routeEndpointBinding` and the rest of the UI's own choice.
- F25: the choice sends a connection-less route to Paths (NoRender), and
  `input_silence::input_is_silent` (WP1) mutes an input no enabled path reaches during a
  live edit on the endpoint worker. A test pins the mute.
- Item 5: `removeSinglePathDraftMixer` keeps `defaultChannelMatrix` when both neighbouring
  matrices are plain (stereo stays stereo); user-drawn matrices are composed.
- F14: not supported. It needs a binding arm for `EndpointLoopback`, a validation arm and
  loopback capture opening, none verifiable without a live device. The Devices panel no
  longer offers "Add loopback" for new cards. Saved cards stay readable; the library entry
  already says "needs setup". `appendEndpointLoopbackNode` stays in `draft.ts` for a
  Chinese-UI audit test.

## Findings

| Finding | Status | Evidence |
|---|---|---|
| F14 | Stopped offering for new cards | guard test in `ui/src/playPlan.test.ts` |
| F15 | Fixed | `worker_choice.rs` tests; `the_chosen_workers_own_compiler_gives_the_answer_the_matrix_recorded` |
| F16 | Fixed: UI no longer refuses apps by name, two apps or apps in connected Mixers | `App.lifecycle.test.tsx`; source guard in `playPlan.test.ts` |
| F17 | Fixed: all doors reach one predicate | `the_desktop_rest_and_mcp_doors_give_the_same_answer_for_every_matrix_session`; `the_mcp_play_tool_answers_like_the_desktop_prepare_for_every_matrix_session` |
| F25 | Fixed for choice; live-edit mute pinned | `a_connection_to_the_output_that_is_off_is_silent_on_the_input` |
| F31 | Fixed: those pairs go to Paths | `every_session_the_endpoint_compiler_refuses_for_width_goes_to_paths` |
| F41 | Not found in the plan text under that id; not examined | - |

## Tests

- Vitest `playPlan.test.ts`: every one of the 57 fixture sessions goes through the UI's
  real play plan (saved -> no candidate, edited -> candidate); source guards.
- Rust `worker_parity_tests.rs` (Windows): every fixture session through `nativePaths.prepare`
  and `sessions.play` on `ControlPlane::dispatch` agree; the chosen worker's own compiler
  gives the recorded answer (F32/F34 run-time failures and AudioFile/Instrument cases are
  exempt).
- Rust `crates/cli`: `the_mcp_play_tool_answers_like_the_desktop_prepare_for_every_matrix_session`
  runs the real `mcp_tool_call` "play".
- Existing: `worker_choice.rs` unit tests, `App.lifecycle.test.tsx`, `draft-connection.test.ts`,
  `every_api_method_is_reached_by_a_default_mcp_tool_or_excluded`.

## User-visible changes

- A device card with no chosen device is no longer rescued by the remembered hint; Play
  refuses and names the card.
- An unsaved draft previews only on the single-endpoint shape; other shapes show the existing
  "save the route" message (its wording still says "several paths": WP5).
- Test Signal with a microphone in a Mixer plays on the paths worker.
- An off or bypassed input, output, Mixer or Input Switch goes to Paths and is refused there
  until WP4 (F7, F8, F9, F18); the desktop used to play it dry.
- Application-only and name-only app routes play on every door.
- A mic to a cable output no longer asks for an output device.
- REST and MCP Play works a second time after Stop.
- The Devices panel loses "Add loopback".

## Checks run

`cargo test -p audiorouter-control` (613 passed), `cargo test -p audiorouter-cli`
(76 + 6 + 3 passed), `cargo clippy --workspace --all-targets --all-features -- -D warnings`
clean, `cargo fmt --all -- --check` and the `src-tauri` check clean, `npm --prefix contracts
run check:drift` passes, UI format, lint, typecheck and vitest clean at the last UI commit
(1375 passed; `e2e/audio-tools.spec.ts` is a Playwright file vitest cannot collect, not
checked on the base).

## Not done

- Playwright e2e not run. `ui/e2e/audio-tools.pw.ts` (~lines 690, 729) still asserts the old
  "Choose the speaker or headphones" wording and probably needs updating.
- `src-tauri` clippy not built (no `ui/dist`; no `src-tauri` file references the changed code).
- No live device, app launch or exe run; the parity tests use fake endpoint ids.
- No latency or buffer comparison between the endpoint and paths workers.
- WP5: a generic "save the route first" text and the "cannot feed a multi-path session yet"
  wording are unchanged. Dead i18n keys stay.

## Follow-up after the merge (2026-12-27)

- The route harness now answers like the backend: the typed `deviceNotChosen` reason
  (`invalidRequest`, `reasons[]`), only for cards that are on, not bypassed and connected by
  an enabled edge. The real backend was checked first: an idle card with no device does not
  stop another route (`a_card_with_no_device_that_is_connected_to_nothing_does_not_stop_another_route`,
  through `ControlPlane::dispatch`, both workers). No backend change was needed.
- Browser tests choose the device on the card, as a user does. New `ui/e2e/device-not-chosen.pw.ts`:
  an older saved route with a remembered hint but no `endpointId` on its cards is refused with a
  message naming the first card, both cards are marked, Properties opens on the first, one choice per
  card then Play works with no Save (one microphone, a straight chain, one output is previewed from the
  unsaved edit). A route of another shape would need Save first, and the existing message says so.
- The troubleshooting page (Prepare, Rebind, Detach, VB-Cable shortcuts) still works but no longer
  feeds Play. Its three step texts now say so (en, fr, zh-Hans).
- Removed unused keys: `appNoAudioPickDevices`, `appChooseDevice`, `appEndpointLoopback`,
  `appEndpointLoopbackFail`, `neAddLoopback`.
- Typed refusals carry no "Go to <card>" button (that was tied to the old message keys); Play itself
  marks the named cards and opens Properties on the first, so `ui-round-20-fixes` now asserts that.
- Full `npm --prefix ui run e2e:development` in four shards: the first run found 17 failures, all
  tests that relied on the old harness refusal (device-access-consent, header-canvas-usability,
  live-controls, slow-lifecycle, ui-round-20-fixes, unfed-processors); fixed. Second run:
  shards 2, 3, 4 clean; shard 1 had one failure, `contrast-states` high-contrast hover (150 s
  timeout, browser closed); it passes alone in 45 s. Not compared with base `99a09a74e`.

## Defect list from the independent review (2026-12-27)

Items 3, 9 and 10 belong to WP4c (`refusal_reason.rs`) and are not done here. Item 2 is stopped
for a decision (below). Everything else is committed on `fix/cfgrev-wp3`, each with a test that
failed first.

- **1 Cable to Cable no longer stopped at Play.** `nativePaths.prepare` for a cable route now
  answers `{ state: "configured-stopped", worker: "cable", prepared: true }`; contract and output
  schema list `worker: "cable"`. An unsaved edit that is a cable route answers
  `prepared: false, worker: "cable"` (Save first). The candidate is judged, not the saved route.
  The session's own stopped worker is released before the cable route prepares
  (`a_cable_route_replaces_the_stopped_worker_the_same_session_left_attached`).
- **4, 6 Every card without a device, at once, by its name in the route being judged**, in both
  worker shapes (`missing_device_reasons`).
- **5 Play after another session was stopped.** A stopped session's worker, and its cable
  preparation, are released; the refusal now exists only while that session plays ("Another
  session is playing: <name>. Stop it first, then press Play.") or its recorder is still finishing
  ("Another session is still saving its recording: <name>. ..."). Both checked before anything is
  detached. WP6's tests that pinned "already attached" now pin the new sentences.
- **7 Typed, translated reasons** (en, fr, zh-Hans): `applicationNotRunning`,
  `applicationSeveralCopies`, `deviceNotConnected`, and one code per cable shape error
  (`cableCount`, `cableTool`, `cableNotChosen`, `cableFeedsItself`, `cableStereoOnly`,
  `cableDirectLink`). Setup check and Play take them from the same `cable_route_check`, so they
  name the same cards with the same sentence
  (`every_cable_route_refusal_is_typed_and_setup_check_says_the_same`).
- **8** "(1 more problem also stops it from playing.)".
- **11 Marks.** A refusal now replaces the earlier marks, so one that names no card clears them. A
  reason about the whole route (too many inputs, a loop, a Mixer over its limit, ...) keeps its
  mark only until anything in the route changes, because the fix is on another card.
- **12** "No audio started. This route can only play once it is saved. Save the route, then press
  Play." for every route Play cannot preview (one-path routes included), in all three languages.
- **13 Harness and tests.** `routeHarnessWorker.ts` copies the worker rule and is checked against
  `workerChoice.fixture.json`, which `worker_choice.rs` writes for every matrix session (cable,
  paths or endpoint). The harness answers not-prepared, cable and all missing cards like the
  backend. The three-door test (two callers of one function on failing opens) is replaced by a test
  that really prepares and starts every matrix session on fake devices through the desktop's calls
  and through `sessions.play`, and by one that starts a candidate, a second session, a cable route
  and Play after Stop. Every `nativePaths.prepare` answer inside the control crate's tests is
  checked against its output schema (`dispatch_native_paths_prepare` asserts it under `cfg(test)`).

### Item 2 (recovery for the simple route): decision taken, see "Recovery by session" below

The decision asked for saved sessions to use the multi-path worker from every door, and to stop and
report the numbers first if that worker is slower or loses a feature. It adds delay, so nothing was
switched. From the code (no device clock exists in the fakes, so nothing was measured):

- Endpoint worker: one capture packet goes through the graph straight to the render buffer.
  No cushion in AudioRouter; the delay is the two device buffers.
- Multi-path worker: the output pump holds `RENDER_JITTER_CUSHION_FRAMES = 480` (10 ms at 48 kHz),
  grows it by 240 frames (5 ms) for each underrun up to 1920 (40 ms), trims backlog above 960 frames
  (20 ms) over the cushion, and lets it decay after about five quiet minutes. The 2026-11-11 latency
  repair measured simulated queues up to 28 ms, with cushions settling at 15-20 ms.
- So the switch adds about 10 ms in the steady state, 15-28 ms typically, up to 40 ms after
  underruns. Automatic recovery (`arm_device_loss_recovery`, `sleep_route_recovery`) exists only for
  the multi-path worker; the endpoint route is stopped by `session_stop` when its device goes.

Awaiting a decision: accept the added delay for saved simple routes, or give the endpoint worker
its own recovery.

## Recovery by session (decision of 2026-12-27)

Decision: keep the endpoint worker for saved simple routes (no added delay for a live microphone)
and give it the recovery the multi-path worker has.

What changed (`fix/cfgrev-wp3`):

- `ControlPlane::route_recoveries` is a list of `SleepRouteRecovery`, one per session, replacing the
  single optional recovery. Device loss (`invalidate_changed_native_endpoint_worker`) and sleep/resume
  (`handle_os_transition`) now cover every session that has a native worker: the endpoint worker (both
  slots) and the multi-path worker, and the cable route as far as `native_worker_attached_to` sees it.
  The restart is `dispatch_native_paths_prepare` + `session_start`, i.e. Play's own path, so the worker
  rule is applied again.
- Limits kept: exact same device only (the fakes now report which device a capture stands for, so the
  tests prove `mic-two` is never opened), not while recording, not with a failed plugin, not after
  Stop, not after a revision change, not while another session runs, bounded attempts, and the flap
  limit (`MAX_DEVICE_RECOVERY_ARMS`). Privacy mute and input gates are applied by the worker before the
  first block (tested across unplug and sleep on both workers).
- A preview of an unsaved edit (`preview_sessions` marker, voided by a save) is never restarted as the
  older saved route: the route stops, `runtime.previewStopped` is appended (new state-event category,
  contracts and UI updated) and status says "the route was an unsaved preview ...". The desktop shows
  the notice in three languages ahead of the generic device-change one.
- While waiting, the route is "running" with a silenced worker, the same as a multi-path route;
  status/REST/MCP report the same fields because they come from the same runtime and recovery state.

Tests: `device_recovery_tests` (one table over `NativeWorker`: unplug and replug, sleep and resume,
unplug-Stop-replug, unplug with another microphone present, privacy mute across restart, a changed
revision, preview stop on unplug and on sleep, two endpoint routes recovering independently) and
`live_save_worker_tests` (item 2 of the brief, below).

Live save that needs the other worker: adding a second output or a Recorder to a playing endpoint
route restarts it on the multi-path worker with the privacy mute on, started through `sessions.play`
and through the desktop's `nativePaths.prepare` + `session.start`; nothing passes during the restart
and the route sounds when the mute is lifted. While a recording runs, a save that needs a worker
restart is held (`restartRequired`), the take continues, and the reason now says a recording is
running and that Stopping ends it (before it only said "stop and press Play to apply").

Merge fallout fixed on the way: the merged `RuntimeProcessor` now clears its output during the privacy
latch, so the recorded tail table in `privacy_tails.rs` no longer has a Limiter, Pitch or Declick sound
during the latch (the tails after release are unchanged).

Not run: real devices, a real sleep/resume, the cable route's start (no cable driver on the fakes; its
own reconnect service and the sleep recovery are not exercised), the app, MCP clients (the MCP tools
call the same dispatcher; the CLI crate cannot reach the control crate's fake devices).

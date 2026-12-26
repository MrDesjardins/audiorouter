# Configuration review: no user blocked while setting up audio

Status: **approved by the owner 2026-12-26, in progress** on
`fix/configuration-review` (worktree `C:\code\ar-config-review`, base
`99a09a74e`). Execution uses the `team` skill, Claude, difficulty **hard**
(realtime engine, privacy, cross-layer), one worker at a time, two reviewers.
Local builds were approved the same day.

## Objective

Every configuration a user can build and save must do one of two things:

1. play the correct audio; or
2. give a specific reason that names the tool and the fix, before or at Play.

Tests must fail when a configuration does neither. This does not promise a
flawless product: real drivers, third-party plugins and hardware timing stay
outside what generated tests can prove, and are listed under
[Not covered](#not-covered).

Requirements: GRAPH-02, 03, 05, 06, 10, 11, 13, 14, 15, 17; CAP-02, 03;
UI-27; AUTO-18; QUAL-01, 02, 05; ENG-01, 02.

## Why the current matrix is not enough

| Current suite | What it proves | What it misses |
| --- | --- | --- |
| `engine/tests/tool_combinations.rs` | 21 tools, 63 chains, 5 layouts, 6 flag patterns | Stereo and identity connections only; flags on chain tools only, never on a source, Mixer, switch or output; hand-kept `TOOLS`; no Plugin |
| `engine/tests/source_combinations.rs` | Every source alone, in fan-out, pairs and triples in Mixers | Same fixed layouts; no parallel branches |
| `engine/tests/bounded_fuzz.rs` | 1,500 random graphs never panic | **Counts every structured refusal as a pass**, so it cannot see a sensible route being refused |
| `control/src/setup_check_tests.rs` | Device format and loop findings | Setup check never looks at the route shape |
| UI and e2e suites | Individual screens and flows | No check that the UI's choice of audio worker accepts the shape |

A route crosses several gates, each with its own rules: UI draft rules, domain
validation, the UI's worker choice (`needsNativePaths` in `ui/src/draft.ts`),
backend binding, one of several compilers, then Windows formats. No test
compares them.

## Evidence so far

A throwaway probe ([source](evidence/2026-12-26-configuration-probe.rs.txt))
called `validate_session` and `compile_native_paths_with_plugins_and_audio` on
42 hand-written routes and 40,000 seeded random ones, on commit `06dd4be21`,
and compared the output with a simple reference model.

- 23,196 random graphs were accepted by validation and refused by the engine.
  Random graphs contain many unused tools, so this is **not** a failure rate
  for real users. The distinct shapes below are what matters.
- 14,523 of those had everything turned on. Adding two pass-through Mixers
  (same meaning, different compiler) made 8,111 of them compile, and all 8,111
  gave the expected level. Those are compiler gaps, not impossible routes.
- 423 graphs compiled but gave wrong audio. All 423 have two Mixers and an
  input that is off or bypassed (F1).

Limits: constant signal, left channel only, Gain and Meter only, physical
inputs only, one compiler only. It cannot see misaligned delays, swapped
channels, repeated blocks, or what the other workers refuse.

### Findings

**Confirmed** = the probe reproduced it in the engine. **Read** = plain in the
code, not run. **Suspected** = needs a test first.

| ID | Finding | Status |
| --- | --- | --- |
| F1 | With two or more Mixers, the engine plays an input that is bypassed, or off when nothing else is on. `connected_mixers::compile` never checks the source's flags | **Fixed in WP1** (engine, local commit; not pushed) |
| F1a | F1 may reach a live microphone. Play refuses such inputs, and a flag-only edit silences them, but `normalize_live_path_flags` (`control/src/status.rs`) runs only for `LiveEdit::FlagsOnly`. Bypass the mic, then move a slider: the mic may become audible while shown as bypassed | **Reproduced and fixed in WP1** (control, local commits; not pushed). Test `every_edit_class_keeps_a_bypassed_or_off_microphone_silent_with_connected_mixers`: output 0.52 instead of 0.02 after the slider. Hardened after review: see "WP1 review round" |
| F2 | Same mic dry and processed into one Mixer: refused | Confirmed |
| F3 | Processed mic to a Mixer plus the raw mic to a second output or a Recorder: refused | Confirmed |
| F4 | Second output taken from the middle of a chain before a Mixer: refused | Confirmed |
| F5 | One unused Meter or other tool hanging off a playable route: the whole route is refused. The same shape plays with two Mixers | Confirmed |
| F6 | One unfinished path stops every other path in the session | Confirmed |
| F7 | Only Mixer or Input Switch off or bypassed: Play refused. GRAPH-05 says silence, and a live flag edit does silence it, so a route that is playing cannot be started again after Stop | Confirmed (Play side); Read (live side) |
| F8 | Output bypassed: refused. Turned off: accepted | Confirmed |
| F9 | Input bypassed, or the only input off: refused with a message about shape, not about the input | Confirmed |
| F10 | Both Output Switch sides into one Mixer, or one mic to both sides of an Input Switch (A/B): refused | Confirmed |
| F11 | 9 outputs, 9 Mixer inputs, or 17 tools before a Mixer can be saved, then Play refuses without naming the limit | Confirmed |
| F12 | The refusal text is wrong: "a path needs one source or one Mixer, then a single chain", although connected Mixers work. For more than 2 channels it is appended to an unrelated sentence. About 100 different refusals share one unnamed error | Read |
| F13 | The UI translates only `native graph rejected: UnsupportedTopology`; the multi-path worker says `multi-input graph rejected: …`, so users see the raw text | Read |
| F14 | Endpoint Loopback can be added in the UI, and Play always refuses it: "cannot feed a multi-path session yet" | Read |
| F15 | A shape can be accepted by one worker and refused by another. With one mic and one output the UI appears to choose the single-endpoint worker, which accepts only a straight chain, even for connected Mixers | Suspected |
| F16 | Two application sources chosen by name (no process ID), or an application in connected Mixers, may hit UI refusals that the backend would not make | Suspected |
| F17 | REST and MCP always use `nativePaths.prepare`; the desktop may use another worker, so the same session may play in one and not the other | Suspected |

Found by the WP2 matrix (2026-12-26). Each has a minimal graph in the WP2
progress section below and an entry in `crates/engine/tests/configuration_matrix/gaps.rs`.

| ID | Finding | Status |
| --- | --- | --- |
| F18 | Two or more Mixers or switches with every output off: refused. With 0 or 1 Mixer the same route plays silence | Confirmed |
| F19 | A Recorder with anything after it is refused, even `mic → Recorder → output` ("record and pass on") | Confirmed |
| F20 | (Withdrawn: an Output Switch with one side unconnected plays.) | Withdrawn |
| F21 | A session where every node would be pruned is compiled as written. An unfed Mixer or switch that is on is then refused; an unfed one that is off or bypassed plays silence | Confirmed |
| F22 | GRAPH-10 latency compensation is not applied by any compiler (`calculate_latency_compensation` and `FixedDelay` are used only in tests). 22 of 56 alignment layouts arrive misaligned, for example a Limiter beside a dry input arrives at frames `[240, 0]` | Confirmed |
| F23 | A generated sound (Test Signal, file, Soundboard, instrument) straight into a mono Plugin card with no Mixer first: refused | Confirmed |
| F24 | A Mixer declared mono keeps the left and right it was given instead of mixing down. The UI cannot build one (all UI nodes are stereo), so it is API only | Confirmed, API only |

## Owner decision

**Decided 2026-12-26: F2–F10 must all play**, not be refused with a message. The owner rule of 2026-10-29 says every tool works in every
layout, and 8,111 rewritten graphs show the engine can already do most of it.
F11 limits stay (NFR-12) and get clear messages. F14 is separate work: either
support it, or stop offering it (recommended for this plan) until it is.

## Work packages

Create a fresh worktree from `origin/main` on `fix/configuration-review`. Do
not use the current checkout: `test/cables-16-all` is unrelated driver work.
Each package is one commit series, formatted and Clippy-clean.

### WP1 — Microphone that is off stays silent (F1, F1a)

- Files: `crates/engine/src/connected_mixers.rs`, `crates/engine/src/lib.rs`
  (`prune_unfed_nodes`, its `keeps_nothing` case), `crates/control/src/status.rs`.
- First write failing tests: the engine case, then the real commit and
  republish path with bypass followed by a parameter edit, flag and parameter
  in one save, flag and connection in one save, and turning off the only input.
- Fix in both layers: the engine compiles an off or bypassed source as silence
  in every compiler; live edits normalize flags for every edit class.
- Done when: the output is exactly zero in each case, for every source kind,
  through an exhaustive `NodeKind` match. If F1a does not reproduce, record
  that and keep the tests.

#### WP1 progress (2026-12-26, worker, branch `fix/configuration-review`)

Design. The engine gets one pass, `silence_inactive_sources` (`engine/src/lib.rs`),
that zeroes the outgoing connection matrices of every off or bypassed source
(`is_audio_source`, exhaustive). It runs in `compile_native_paths_with_plugins_and_audio`
and `compile_mixer_fanout_session_with_plugins_and_audio`, after the steps that
rebuild matrices. The source keeps its place in the compiled graph (same input
IDs), so `replace_paths` still matches and turning it back on needs no restart.
`compile_mixer_entry` and `compile_direct_entry` no longer refuse an off or
bypassed source (a mixer input also gets volume 0). The single-chain compiler
(`compile_session...`, the single-endpoint worker) treats a bypassed source as
off (`bypassed_sources_as_off`), so a live bypass applies there too, and a
generator is muted in its chain. The `keeps_nothing` case of `prune_unfed_nodes`
is untouched (processor-only API).
In `control`, `prepare_live_native_paths` (extracted from
`republish_running_native_graph`, which now calls it) normalizes input, output
and Mixer flags for every `LiveEdit` class, not only `FlagsOnly`, on the
unpruned saved session. Kinds outside the old PhysicalInput/ApplicationCapture
list are handled through `is_audio_source`; an inactive Mixer or Input Switch
also zeroes its incoming matrices (a tool after a Mixer ignores them).
`restart_or_keep_multi_input_route` no longer stops a route whose saved graph
holds an inactive input, because Play would refuse it and the route would die.

#### WP1 review round (2026-12-26): what was wrong, what guarantees silence now

Two independent reviews found that the first WP1 change did not keep the goal:
*an input that is off, bypassed or removed by a save is silent on every running
route from that save onward, whatever happens to the live graph update.* It
silenced by compiling flags into the graph, so any failed, refused or replaced
graph put the microphone back.

| ID | Defect | Fix | Test (fails without the fix) |
| --- | --- | --- | --- |
| C1 (critical) | `harmonize_chain_widths` rebuilds a resized connection with non-zero defaults, undoing the control plane's zeroed matrices (stereo Mixer before a mono tool): bypass the mic, edit anything, mic plays at 0.5 | A connection whose matrix is entirely zero stays zero when resized (`engine/src/lib.rs`, `harmonize_chain_widths`). The other matrix steps (`fold_input_channel_modes`, `adapt_native_paths_session`, the capture + Test Signal mixer) multiply, so zeros stay zero | engine `inactive_sources::a_connection_that_carries_nothing_still_carries_nothing_after_the_compiler_resizes_it` (315 checks, exact count asserted; 30 fail without the fix, all `ZeroedConnections`); control `zeroed_connections_stay_zero_when_a_mono_tool_makes_the_engine_resize_them` (without the fix: "bypass the Mixer and move the slider: the output carries 0.35 but should carry 0") |
| M1 | A refused save during hold-to-compare: the restore republished the old graph with the mic on | The mute is a gate in the mixer, set from the saved session after every commit and republish; it survives `replace_paths`/`replace_capture` | control `a_hold_to_compare_restore_does_not_bring_back_a_microphone_a_refused_save_bypassed`; fails with the mutes disabled |
| M2 | The surround check compared the worker with the saved session even for the graph being restored: silencing/restoring was refused for good | `republish_running_native_graph` compares the worker with the graph it publishes (`candidate`, else the saved one) | control `a_hold_restore_is_checked_against_the_graph_it_republishes` (fails with the check reverted: the restore never publishes) and `a_save_that_bypasses_the_microphone_and_changes_its_spatial_mode_silences_it` |
| M3 | The overlay was built from the last saved session, not the playing graph; after two refused saves it was `None` or failed; inputs deleted or fully disconnected in a refused save kept playing | The overlay is deleted (`silence_inputs_in_kept_graph`, `kept_graph_silencing_overlay`). `input_silence::input_is_silent` derives the muted set from the saved session: node missing, off, bypassed, or no enabled connection path to an active output or recording sink (final round, D1: first version looked only at the input's own connections) | control `refused_saves_keep_silencing_what_the_saved_graph_silences`, `an_input_a_refused_save_removes_or_disconnects_is_silent_in_the_kept_graph`; all six refused-save tests fail with the mutes disabled |
| M4 | A Duck keyed on an off or bypassed mic, and telemetry, followed the raw level (the meter observed before gains and matrices) | The mute clears the staged source block before any graph code; a generator is cleared inside its own stage, with its transport still running; the meter and Duck key read silence | engine `input_mute` (9 tests: exact zero on every output and both channels, drained and delivered unchanged, survives `replace_paths`, tail ends at once on a chain and on an output branch, generator audio/meter/key, Duck keyed on a muted input stays open, a muted file keeps playing) and `inactive_sources` (Duck and sidechain layouts) |
| Stale key | A Duck keyed on a node the pruned graph lacks followed the last level an earlier graph left in the shared registry (flat 0.10 for ~100 ms) | `drop_keys_of_pruned_nodes` in the path compiler | engine `a_duck_keyed_on_a_pruned_input_does_not_read_a_level_left_by_another_graph` (0.10 without the fix, 0.31 with it) |
| Never opened | A bypassed input or output the worker never opened blocked the rest of a save (restart) | `normalize_live_path_flags` treats it as off (pruned), generators included | control `a_bypassed_input_the_worker_never_opened_does_not_block_the_rest_of_the_save`, `graph::tests::a_bypassed_input_or_output_the_worker_never_opened_is_treated_as_off` |
| Warnings | "Stop and Play" promised while Play refuses the input; a plugin warning overwritten; wrong grammar for several names; messages about a route that does not play; a whole-route mute described as one input | `input_silence::kept_graph_message`, `add_to_warning`, `kept_graph_warning` (only when a worker is attached to the session; a multi-input worker names only its own inputs, a one-input worker says the whole route is silent). A silenced input is stated, not alarmed; what waits and what to do are said. Example: "Some changes wait. "mic" is silent now. Play will not start with "mic" off or bypassed. Turn it back on or remove it to apply the rest." | `input_silence::tests`, control `the_commit_warning_names_every_silenced_input_and_what_waits`, `a_refused_save_still_silences_the_microphone_it_bypassed` |

What guarantees the silence now (final round, 2026-12-26). A mute is a pure
function of three things: the saved session, the user's privacy mute, and the
sources the worker carries. Nothing is remembered between saves (the
`playing_sources` record and everything built on it are deleted), so no
sequence of refused saves, stops and starts can leave it stale.

1. **Multi-input worker.** A per-input mute in `RealtimeMixerFanout`
   (`set_input_muted_by_node`), applied where the input's audio enters the
   worker (`stage_path_inputs`), before any graph code: an atomic read, no
   allocation, lock or log. A connected-Mixer chain whose every feeding input is
   muted is cleared too (`chain_fed_by`, `chain_is_silenced` in
   `engine/src/lib.rs`, N5), so a tool's tail ends at once.
2. **One-source workers (endpoint primary and secondary, process loopback,
   render-source, duplex).** Each plays its graph through a `RuntimeProcessor`,
   which now holds per-source mutes by node ID (`set_muted_sources`, bound to
   every published graph in `RuntimeGraph::bind_source_mutes`, so a mute set
   before the first graph applies to it). A muted capture clears the entering
   block; a muted generator is silent at its own stage while its transport keeps
   running (`skip_stereo`); for a Test Signal mixed into a capture only the tone
   goes, never the microphone. The user's privacy mute is a separate switch and
   is not touched. The mutes are decided by `input_silence::wanted_mutes`.
3. **Cable route.** One latch, shared with the user's mute: closed when the
   user muted, or the route's Cable input (`ActiveCableRoute.source_id`) is
   silent in the saved graph. It always refuses live edits and compiles the
   saved graph once, at open.
4. **When it is applied.** After the durable write and before the publish
   (additive, `mute_silent_inputs`); after the outcome of the live update, and
   after a save made while stopped (exact, `sync_silent_inputs`); when a worker
   attaches, for every worker kind; at Start for every worker kind (a preview
   Start judges by the candidate session, not the saved one); in the republish
   before the graph is built and after the swap; on a privacy mute change; and
   when the cable route opens or reconnects.
5. **What counts as silent** (`input_is_silent`): node missing, off, bypassed,
   or no enabled connection path from it to an active output or recording sink.
   A path runs through tools (a sidechain connection is a connection) and stops
   at a Mixer or output that is off or bypassed. It first also stopped at an
   off Recorder or switch, which would have muted a microphone the engine
   plays through them (5 routes; found by the orchestrator's check after the
   last review). `a_source_the_engine_plays_is_never_called_silent` now
   compares the walk with both compilers for every inline kind.
   `role(kind)` is an exhaustive `match`.
6. **Second layer and Play.** The compiled graph still silences the input
   (zeroed matrices, kept through resizing). Play still refuses a bypassed input
   (`saved_route_holds_inactive_input`, `multi_input_restart_held`).

Worker kinds, final. "Decision" = the function that decides the mutes was run
on every slot; "processor" = a real `RuntimeProcessor` stood in for the worker;
"worker" = the real worker object ran. No test opened a device, the driver or a
real endpoint.

| Worker | Mute and decided by | What ran |
| --- | --- | --- |
| Multi-input (`NativeMultiInputWorker`; REST, MCP, UI default) | Per-input mute, `wanted_mutes` Sources slot; the carried inputs are the worker's own | Real worker, `ControlPlane::dispatch` (`graph.commit`, `nodes.set`, `nodes.toggle`, `graph.undoPlan`, `graph.restorePlan`, `nodes.compare`), constant-level captures and an output tap, `meters.levels` |
| Endpoint primary and secondary, process loopback | Processor mutes by node ID from the saved graph and the sources the published graph carries | Processor standing in for the worker (control tests) and the engine processor tests; the endpoint worker itself was not run |
| Render-source, duplex (input and output workers) | Same | Same: processor standing in; not run on the worker |
| Cable route | One latch: user mute OR the Cable input silent in the saved graph | Decision test with the latch recorded by a test hook (`the_cable_route_latch_follows_its_cable_input_in_the_saved_graph`); needs the driver, not run |
| Single-chain worker, microphone and Test Signal | The two are muted separately; only the silent one goes | Engine `single_chain_mutes` and the processor control test |

Evidence (final run, after the last commit).

| Check | Result |
| --- | --- |
| `cargo test -p audiorouter-engine` | lib 191 passed 1 ignored; bounded_fuzz 5; cable_route 5; deterministic_audio 33; inactive_sources 6; input_mute 12; planar_kernels 7; single_chain_mutes 7; source_combinations 7; tool_combinations 6; tool_routes 8; voice_changer 6; 0 failed |
| `cargo test -p audiorouter-control` | 602 passed, 0 failed, 33 ignored (of which `live_silence_tests` 35, `input_silence::tests` 8) |
| `cargo test -p audiorouter-windows-audio --lib` | 172 passed, 4 ignored |
| `cargo fmt --all -- --check`; `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean; `src-tauri` Clippy not run |
| `inactive_sources` | 9 source kinds x 3 silences x 23 layouts = 621 checks (the number is written out in the test), now with Virtual Cable sink and Network Send outputs; the single-chain test runs 9 x 3 outputs x (all on + 3 silences) = 108 with generators started and an all-on control; the all-on test checks the live outputs, not only `a` |
| Revert proofs (final round, each undone alone, then restored) | capture clear off (4 `single_chain_mutes` fail); post-stage clear hitting MixTestSignal; no bind at publish (6 of 7 fail); `skip_stereo` not advancing; mix meter from the stage; N5 old rule and "any muted" rule; no single-worker mutes (6 control tests); no sync at Start; no sync for a stopped route; `input_is_silent` without reachability; republish before-build mute removed and after-swap sync removed (`the_republish_puts_the_gates_right_before_and_after_the_swap` fails each time); attach sync removed; pre-publish mute removed (3 refused-save tests and `undo_follows_the_saved_graph_after_a_refused_save` fail on the running maximum); post-outcome sync removed (`nodes_toggle_…` fails); restart guard without the inactive-input term (`the_restart_is_held_for_…` fails) |

Final-round fixes (N1/D2 stop, restart, refused save; N2 edits between prepare
and Start; N3 sync both ways while stopped; N4/D3 generator while the mic is
cut; N5 connected Mixers; N8 dropout of other sources; D1 downstream
connections) are each covered by a named test in `live_silence_tests.rs`,
`input_silence.rs`, `single_chain_mutes.rs` and `input_mute.rs`. The restart
guard test runs the refusing path with `active_device_restart_allowed` None,
`Some(true)` and `Some(false)`: a save that bypasses the microphone is always
held (`multi_input_restart_held` is true), so no restart, and no device, is
reached. The decision is tested on its own in a separate test, because undoing
that guard in the first test would open a device.

Known limits, left on purpose:

- The mute edge is hard (no ramp): the output can step from the signal to zero
  inside one block.
- A partial disconnect (an input that still reaches one output but no longer
  another) is not silenced; the compiled graph decides what it plays.
- In the single-chain graph a Duck key keeps its last level for about 100 ms
  after its input is muted.
- An input named only as a Duck's `keyNodeId` has no connection. `input_is_silent`
  calls it silent, and the compilers never open it (engine
  `an_input_used_only_as_a_duck_key_is_not_opened`).
- An Input Switch's unselected side is not treated as silent.
- An off Input or Output Switch plays its dry path on the single-chain worker
  but is silent with several inputs. WP3 must make them agree.
- A preview Start is judged by the candidate session, which is what the preview
  plays; the saved session may differ.
- The user's privacy mute does not reach generators on a one-source worker; it
  clears the capture entering the block, as before.
- Recording while saving was not driven (no recorder tap in the harness).
- The generators' own internal meter (`TestSignalSource`) still measures before
  the mute clears; the node meter, the Duck key and the audio are silent.
- `src-tauri` Clippy and the UI were not run; no app, installer or ignored
  live-device test was run.
- The fixes in the first rounds were edited with Python scripts, and in the
  final round with Perl substitution scripts, against the brief's request to use
  the Edit/Write tools; the diffs were reviewed and the suites rerun after each.


Left for WP4 (first Play). `prepare_native_path_worker` still refuses a bypassed
input with "multi-input capture sources must be enabled and not bypassed", and
the UI/REST bindings still list the input. Playing it silent without opening
its microphone needs (1) a silent stand-in capture for an inactive input in
that function, (2) a live un-bypass of an input that was never opened to ask
for a restart (the worker would otherwise keep the stand-in and stay silent),
and (3) the same in the UI's binding list. An off input that other inputs
outlive is already dropped before binding, so its microphone is not opened.
The legacy `compile_mixer_session` / `compile_fanout_session` still refuse a
bypassed source (fail closed, not used by the multi-path worker), and
`compile_session...` still refuses a bypassed output (F8, WP4).

Found while reviewing, now closed. (a) A Duck keyed on a bypassed or off input
followed that input's raw meter: the mute now clears the block before the
meter and the key read it (engine `a_duck_keyed_on_a_muted_input_treats_it_as_silent`,
`a_muted_generator_is_silent_in_audio_meter_and_duck_key_and_keeps_playing`).
(b) Control-level sequences for the other source kinds:
`every_source_kind_is_silent_on_the_running_worker_when_off_or_bypassed` runs
every kind the harness can feed through the real worker, and the rest are
proven in `crates/engine/tests/input_mute.rs` and `single_chain_mutes.rs`.

### WP2 — A matrix that treats a refusal as a failure

- Files: new `crates/engine/tests/configuration_matrix.rs`, reusing
  `tests/support/fuzz.rs`. Start from the saved probe.
- A generator makes graphs a user can build (it follows `appendDraftConnection`
  rules) and an independent model computes the expected audio at each output.
- Each graph must play the expected audio or match a named, listed refusal.
  Anything else fails and prints the smallest graph that reproduces it.
- Two layers: **exhaustive** for small graphs (up to 2 sources, 3 tools,
  2 Mixers, 2 outputs, each node on/off/bypassed); **seeded random** above that.
- Dimensions: every kind from `NodeKind::ALL`; mono and stereo ports; default
  and custom connection matrices; disabled connections; limits at N and N+1;
  minimum and maximum settings per tool.
- Check both channels with different signals per source, impulses for delay
  alignment (GRAPH-10), and tools that add latency (Limiter lookahead, Pitch).
- Shard it to finish in about a minute in CI; `AUDIOROUTER_FUZZ_SCALE` for the
  nightly run. It lands with F2–F11 as a named list of known gaps, which
  WP4 and WP5 must empty.

#### WP2 progress (2026-12-26, worker, branch `fix/configuration-review`, not pushed)

**Built.** `crates/engine/tests/configuration_matrix.rs` plus modules in
`crates/engine/tests/configuration_matrix/`: `graph` (UI-buildable generator,
rules from `ui/src/draft.ts` and `validate_session`), `oracle` (independent
model, no engine helper), `harness` (both compilers, constant distinct level per
source, stubs for Plugin ×0.5, Instrument and AudioFile, 24-quantum settle),
`verdict`, `refusal` (structural predicates), `gaps` (the known-gap table),
`judge`, layers `layer_a`…`layer_g`, `align` and `fixture`. The settings layer
is `crates/control/src/settings_matrix_tests.rs` (a deviation: it needs the
control crate's `node_parameter_schema`). CI: the `fuzz` job in
`.github/workflows/quality.yml` now also runs `--test configuration_matrix`.

**Rule.** Every graph must (1) play the audio the oracle expects at every output
in the multi-path compiler, (2) agree with the single-chain compiler where it
accepts, or (3) be refused and match a known-gap entry by an exact predicate.
It fails on an unexplained refusal, wrong audio, a gap entry whose example
plays, an entry that matches nothing, or a refusal the predicates do not name.

**Counts** (debug build, existing target folder).

| Layer | What | Count |
| --- | --- | --- |
| a | Exhaustive small graphs: 272 units (15 complete, the rest stride-sampled) | 68,992 graphs run of 2,882,675,594 possible (41,551,494 wirings) |
| a | Straight chains of 0–3 of {Gain, Mixer, Input Switch ×2} × 3ⁿ states, complete | 16,965; 10,086 played by multi-path, 4,920 by single-chain, 12,045 refused by single-chain (exactly the F7/F8 bypass predicate) |
| b | Seeded random with shrinking, seeds `0x00C0FFEE`, `0x0A0D10FE`, `0x5EED0003`, 400 each | 1,200 any-graph (558 played, 642 refused with a known gap); 1,200 clean graphs, all played |
| c | Every `NodeKind` (38) in every role position × on/off/bypassed | 1,110 graphs |
| d | Every setting of 21 tools at minimum, maximum, default, enum values, booleans, all-min, all-max | 650 runs, all finite and ≤ 64 |
| e | Limits at N and N+1 (Mixer inputs 8/9, outputs 8/9, routes 8/9, tools before a Mixer 16/17, nodes 64/65, edges 128/129, delay) | all N play, all N+1 refused (unnamed, F12) |
| f | Widths, matrices, `channelMode`, disabled connections | 119 graphs: 115 played, 4 refused with named gaps (I2, F5, F6, F9) |
| g | Impulse alignment (GRAPH-10) | 56 checks: 22 misaligned (F22) |
| fixture | `ui/src/configurationMatrix.fixture.json` for WP3 | 117 cases, 217,122 bytes, drift test `the_ui_fixture_is_current` |

Zero unexplained refusals, zero wrong audio and zero plays-despite-entry at scales
1, 3 and 10. Time: `configuration_matrix` takes about 21 s at the default scale
(23 tests, 4 layer-a shards, longest the straight chains at about 20 s), 60 s at
`AUDIOROUTER_FUZZ_SCALE=3`, 192 s at 10. The full `cargo test -p audiorouter-engine`
takes about 1 m 52 s.

**Known-gap table.** Gaps are for WP4/WP5 to empty; intended entries stay.

| Entry | Predicate (structural) | Example | Standing |
| --- | --- | --- | --- |
| F2 | One input reaches a Mixer on two paths (dry and through a tool) | mic → Mixer, mic → Gain → Mixer, Mixer → out | Gap |
| F3 | Raw input also feeds a second output or Recorder while a processed copy feeds a Mixer | mic → Mixer → out, mic → Recorder | Gap |
| F4 | A second output taken from the middle of a chain before a Mixer | mic → Gain → Mixer → out, Gain → out 2 | Gap |
| F5 | A tool whose audio goes nowhere beside a route that plays | mic → out, mic → Meter | Gap |
| F6 | An unfinished path (input into a Mixer with no output) beside a complete one | mic → out, mic 2 → Mixer | Gap |
| F7 | The only Mixer or Input Switch on the route is off or bypassed | mic → Mixer (bypassed) → out | Gap |
| F8 | An output or Recorder is bypassed (off is accepted) | mic → out (bypassed) | Gap |
| F9 | The only connected input is off, beside an input nothing is connected to | mic (off) → out, mic 2 unconnected | Gap |
| F10 | One input into both sides of an Input Switch, or both Output Switch sides into one Mixer | mic → A and B of a switch | Gap |
| F11 | More than 8 outputs, inputs, Mixer inputs or 16 tools before a Mixer | 9 outputs | Intended (NFR-12), message is F12 |
| F18 | Two or more Mixers or switches, every output off | mic → Mixer → Mixer → out (off) | Gap |
| F19 | A Recorder with anything after it | mic → Recorder → out | Gap |
| F21 | Nothing can sound and an unfed Mixer or switch that is on leads to an output | Mixer → out | Gap |
| F23 | A generator straight into a Plugin card narrower than itself, before any Mixer | Soundboard → mono Plugin → out | Gap |
| I1 | The only path has an input and nothing to receive it | mic alone | Intended |
| I2 | No connection exists, so there is no route | two unconnected nodes | Intended |

**New findings** (full rows in the findings table above). Minimal graphs:

- **F18.** Two Mixers in a row and the only output off: `Mic → Mixer → Mixer → Out(off)` is refused; with one Mixer it plays silence. Expected: silence both ways.
- **F19.** `Mic → Recorder → Out`: refused. The Recorder is a tap in the engine, not a pass-through.
- **F21.** `Mixer → Out` with nothing connected to the Mixer: refused when the Mixer is on; the same with the Mixer off plays silence.
- **F22.** `Mic → Limiter → Mixer` beside `Mic → Mixer`: the impulse arrives at frames `[240, 0]`. Measured peaks alone: Limiter 240, Pitch 896 (declared 1024), Declick 64, Denoise, Speech Denoise, Spectral Gate and Fun Voice Changer 1024, FIR Filter 0 (declared 512), Time Shift 0. The same-mic dry-plus-wet layout is also refused by F2/F3, so those 9 latency tools have 0 played alignments there. No mutation can test compensation because it does not exist.
- **F23.** `Soundboard → Plugin(mono) → Out`: refused. A Test Signal or file does the same. A mixer placed first plays.
- **F24.** API only: `stereo source → Mixer (mono) → stereo tool` keeps left and right unmixed. The UI cannot build a mono Mixer, Gain or generator, so the matrix does not generate one; this was seen once by hand in a probe and has no test yet (WP4 should add one).
- Also observed: the single-chain compiler refuses a bypassed Mixer, Input Switch or output exactly as F7/F8; a delay of 251 ms compiles (Delay is not compensated, so the 250 ms budget never applies).

**Spec questions** (listed in the oracle as disputed, not settled):

1. **Q1** An off or bypassed Input or Output Switch: dry in the single-chain compiler, silent in the multi-path one. Which?
2. **Q2** Does a bypassed Recorder record?
3. **Q3** Is a deliberate Delay compensated at a Mixer?
4. **Q4** Does a bypassed or off latency tool keep its delay? Today it arrives at frame 0.
5. **Q5** What width does a Mixer declared mono produce (F24)?

**Mutations.** Each applied to `crates/engine/src`, run through the matrix, then
restored with `git checkout -- crates/engine/src` and `git diff --exit-code -- crates/engine/src` clean.

| # | Mutation | Caught by |
| --- | --- | --- |
| M1 | Single-Mixer path ignores Mixer input volume (`lib.rs`) | a (all shards), b, e, fixture; "want 0.0025 got 0.005" |
| M2 | Connected Mixers ignore volume (`connected_mixers.rs`) | a, b |
| M3 | Bypassed source not silenced (3 sites in `lib.rs`, `connected_mixers.rs`) | a, b, c, f, straight chains, fixture |
| M4 | L/R swapped in `scaled_matrix` for 4-coefficient matrices | a, b, c, e, f, straight chains, fixture |
| M5 | Connected Mixers drop every output after the first | a, b, c |
| M6 | Single-Mixer and direct paths drop every output after the first | a, b, c, e, f, fixture |
| M7c | `independent_path_sessions` connectivity ignores `enabled` | layer f only (random and exhaustive layers have no disabled connections: a gap in the matrix) |
| M8 | Single-chain compiler processes a bypassed tool | a, b, c, g, fixture |
| M9 | `harmonize_chain_widths` does nothing | b (both tests), f |
| M10 | `channelMode: left` takes the right channel | f |

Two mutations were equivalent and not caught: M7 (connected-Mixer compiler
ignores `edge.enabled`; disabled edges are removed upstream) and M7b (disabled
edges kept in the `independent_path_sessions` edge filter). Latency compensation
cannot be mutated because it is not implemented (F22).

**Not covered by WP2.**

- Layer a is stride-sampled (68,992 of 2.88 billion graphs; 15 of 272 units complete) and not symmetry-reduced; all its nodes are stereo.
- The random layer does not generate disabled connections, or a mono Mixer (F24).
- A silent output the engine drops is indistinguishable from one the prune removed, so a missing output is flagged only when the oracle expects audio.
- Q1–Q4 behaviours are not asserted either way.
- Plugin, Instrument and AudioFile are stubs; real plugins, devices, rates other than the test rate and live clock drift are not exercised.
- The settings layer checks that audio stays finite and bounded, not that each setting sounds right.
- REST, MCP and the UI worker choice (F14–F17) are WP3.

**Checks run** (2026-12-26, `CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=8`):
`cargo fmt --all -- --check` and `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` clean;
`cargo clippy --workspace --all-targets --all-features -- -D warnings` clean and
the same in `src-tauri`; `cargo test -p audiorouter-engine` all passing;
`cargo test -p audiorouter-control --lib settings_matrix` 1 passed (650 runs);
`AUDIOROUTER_FUZZ_SCALE=10` 23 passed in 192 s.
The WP3 fixture is regenerated with
`AUDIOROUTER_MATRIX_FIXTURE=1 cargo test -p audiorouter-engine --test configuration_matrix write_the_ui_fixture`.

### WP3 — Every gate gives the same answer (F14–F17)

- Files: `ui/src/draft.ts`, `ui/src/App.tsx` (`startSession`),
  `crates/control/src/native_dispatch.rs`, UI and control tests.
- WP2 exports its graphs as a JSON fixture. A UI test runs the real worker
  choice on each; a Rust test runs that worker's compiler and binding.
- Assert: if one of desktop, REST or MCP plays a session, all do.
- Preferred fix: send every shape the single-endpoint worker cannot take to
  `nativePaths`, decided by one backend predicate instead of a UI copy.

### WP4 — Make sensible routes play (F2–F10)

- Files: `crates/engine/src/lib.rs`, `crates/engine/src/connected_mixers.rs`.
- Likely approach: compile every path that is not a plain chain with the
  connected compiler, and drop unused branches and unfinished paths with a
  visible note. Confirm by impulse tests first; the probe did not check delay.
- Must not regress: live replacement (`replace_paths`), switch positions,
  meters, privacy mute, sidechain keys, no allocation while processing,
  protected-path silence (GRAPH-14), and the 8-input and 8-output limits.
- Done when WP2's known-gap list has no F2–F10 entry.

### WP5 — Refusals a user can act on (F9, F11–F13)

- Replace the shared error with typed reasons carrying the node, the limit and
  the fix. The compile error, the Play message, REST and MCP use the same one.
- `system.checkSetup` runs the same predicate, so the problem shows in Setup
  check **before** Play. Mark the card, with no layout shift (UI-17).
- Translate through the catalogs. Update the contracts, API reference and MCP
  guidance (AUTO-18).
- Done when every reason has a test, and no refusal in WP2 reaches the user as
  a raw code.

### WP6 — Devices, formats and sequences

- A table-driven test over fake endpoints: mono, stereo and surround; 16-bit
  and float; 8, 44.1, 48, 96 and 192 kHz; device missing, unplugged, re-created
  with a new ID, in use, chosen twice; cable feedback; application closed,
  restarted or running twice; no device access yet.
- Compare Setup check with Play for each row: they must agree.
- Sequences: random series of flag, setting, connection, Stop, Play, undo and
  session switch. After each step the audio must equal a fresh Play of the
  same saved session. This is the general form of F1a and F7.

### WP7 — Try it as a user

- Build the app and run six routes end to end: voice chain to a cable;
  game, Discord and mic to headphones; dry and processed mic (F2); raw mic
  Recorder (F3); A/B switch; two unrelated paths with one unfinished.
- For each: Play, turn tools off and on, Stop, Play, and read `backend.jsonl`
  for `outcome":"error"`. Also run the fresh-install check.
- Test the owner's saved session from a database copy.

## Order and validation

WP1 → WP2 → WP3 → WP4 → WP5 → WP6 → WP7. WP1 can ship alone.

| Package | Checks |
| --- | --- |
| All | `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets --all-features -- -D warnings`; the same two for `src-tauri` |
| WP1 | `cargo test -p audiorouter-engine`; `cargo test -p audiorouter-control` |
| WP2, WP4 | The above plus `configuration_matrix`, `tool_combinations`, `source_combinations`, `cable_route`, `deterministic_audio` |
| WP3, WP5 | The above plus `npm --prefix ui run lint`, `test`, `build`; `npm --prefix contracts run check:drift`; `cargo test -p audiorouter-cli`; `e2e` after rebuilding `e2e_backend` |
| WP6 | `cargo test -p audiorouter-control -p audiorouter-windows-audio` |
| WP7 | Built app, sine-continuity harness, `fresh_install_shell` |

Local builds are heavy and can break up live audio. Ask the owner before
building while they are in a call or a game; otherwise use a low priority and
few jobs, or let CI build the branch once pushing is approved.

## Risks and rollback

- **WP4 changes the compiler for routes that work today.** Before switching,
  run old and new compilers on every route both accept and require equal audio.
- **More routes may cost more CPU.** Compare the engine benchmark before and
  after.
- **A wrong model would hide defects.** Keep it separate from engine code, and
  prove it by breaking the engine on purpose once per rule.
- Rollback: each package reverts on its own. No saved-session format changes.

## Not covered

Real driver behaviour, Bluetooth, other people's plugins, clock drift between
real devices, physical latency, and other Windows builds. These need hardware
or the owner.

## Next action

WP3 (every gate gives the same answer), starting from the WP2 fixture `ui/src/configurationMatrix.fixture.json`. WP1 and WP2 are finished locally on `fix/configuration-review` and not pushed; the WP1 final-round limits are listed under WP1 above and the WP2 results and open spec questions Q1–Q5 under WP2. Opening a pull request needs separate approval.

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
| F1a | F1 may reach a live microphone. Play refuses such inputs, and a flag-only edit silences them, but `normalize_live_path_flags` (`control/src/status.rs`) runs only for `LiveEdit::FlagsOnly`. Bypass the mic, then move a slider: the mic may become audible while shown as bypassed | **Reproduced and fixed in WP1** (control, local commit; not pushed). Test `every_edit_class_keeps_a_bypassed_or_off_microphone_silent_with_connected_mixers`: output 0.52 instead of 0.02 after the slider |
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
When a save cannot be applied live (`restartRequired`) the old graph keeps
playing, so `silence_inputs_in_kept_graph` republishes it with the inputs that
save turned off or bypassed silenced, and the commit warns "... is silent now".
`restart_or_keep_multi_input_route` no longer stops a route whose saved graph
holds an inactive input, because Play would refuse it and the route would die.

Evidence.

| Check | Result |
| --- | --- |
| New engine test `crates/engine/tests/inactive_sources.rs`, 5 tests (the fifth runs the single-chain compiler, and fails without `bypassed_sources_as_off`: "single chain PhysicalInput Bypassed: refused (UnsupportedTopology)"): 9 source kinds x off/bypassed/both x 19 layouts (direct, fan-out, tool, one Mixer, connected Mixers, source into two Mixers, Input Switch both sides, switch beside a Mixer), exactly zero output, live source exactly 0.2, back on is heard, identity unchanged | **Failed before the fix** (367 failures over 280 compiled checks, many of them refusals; leaks of 0.5 into connected Mixers for every native source, bypassed generators refused). Passes after |
| New control test `crates/control/src/live_silence_tests.rs`, 6 tests (3 below, plus a bypassed or off Mixer before a Gain, a refused structural save that must keep the bypassed mic silent and warn, and the overlay unit test), through `plan_graph` + `commit_graph` on a playing worker (silent captures, no device): bypass, off, slider, flag+slider, flag+connection, only input, back on | Base: **F1a reproduced**, connected Mixers, bypass then slider: output 0.52, expected 0.02, commit reports `applied`. One Mixer and direct: the commit reports `restartRequired`. After the engine fix alone: off mic then slider reports `restartRequired` (the worker's identity is pruned). After the control change: all pass |
| `cargo test -p audiorouter-engine` | lib 191 passed 1 ignored; bounded_fuzz 5; cable_route 5; deterministic_audio 33; inactive_sources 5; planar_kernels 7; source_combinations 7; tool_combinations 6; tool_routes 8; voice_changer 6; soundboard_saved_route and voice_tools 1 ignored each; 0 failed |
| `cargo test -p audiorouter-control` | 564 passed, 0 failed, 33 ignored |
| `cargo test -p audiorouter-windows-audio --lib` | 172 passed, 4 ignored |
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | clean (`src-tauri` not run) |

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

Not fixed, found while reviewing. (a) A Duck keyed on a bypassed or off input
still follows that input's raw meter (`link_node_levels` publishes the
pre-matrix capture level by node ID, and a bypassed input is still captured),
so the microphone can duck the game while it is silent. Read from the code, not
exercised by a test. The fix has to change what the input meter measures or
clear the published level, which also changes the input's own meter in the UI,
so it needs an owner decision. (b) The control tests cover PhysicalInput as the
microphone; the other source kinds are covered by the engine test and share
`is_audio_source`, but no control-level sequence runs them.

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

WP1: scout, then one worker. Opening a pull request needs separate approval.

# WP6 — devices, formats and edit sequences (2026-12-26/27)

Branch `fix/cfgrev-wp6` (from `6bc07ed5e`, local commit of `fix/configuration-review`).
Released base for the "is it in the release?" column: `99a09a74e`.
Scope: configuration review WP6. Requirement areas: device/format handling,
live editing (`graph.commit` → republish), microphone privacy (a silent mic stays silent).

Everything here ran on the host, with no real device, no app launch and no ignored/live test.
A fake device is not Windows evidence; the attended checklist at the end lists what needs the real stack.

## What was built

| Piece | File | What it does |
| --- | --- | --- |
| Fake-device seam (`#[cfg(test)]`) | `crates/control/src/fake_devices.rs`, small hooks in `lib.rs`, `native_dispatch.rs`, `native_bindings.rs`, `native_paths.rs`, `graph.rs`, `setup_check.rs` | A list of fake endpoints (any channels, bits, float/integer, rate) that `ControlPlane` uses instead of `enumerate_active_endpoints`. Capture opens a feedable `SilentCapture`; render opens a level tap. Failures `InUse` / `AccessDenied` can be forced per device. An opened-ID log proves only the saved IDs are ever opened (a missing mic is never replaced). |
| Feedable capture | `crates/windows-audio/src/lib.rs` (`CaptureFeed`, `SilentCapture::with_feed`) | Left and right level set at run time, so the test signal has L≠R and can change while playing. |
| Device table | `crates/control/src/device_table_tests.rs` | Per row: what `nativePaths.prepare` (Play, REST), and `system.checkSetup` say; they must agree. 192 input-format rows, 96 output-format rows, 27 scenario rows. |
| Format table | `crates/windows-audio/src/format_table_tests.rs` | Distinct per-channel values through `widen_float32_frames` (11 source/device widths), 16-bit expansion, and `InterleavedStreamingResampler` for all 36 rate pairs of 8/16/44.1/48/96/192 kHz. |
| Edit sequences | `crates/control/src/edit_sequence_tests.rs` | Seeded random edits through `ControlPlane::dispatch` on 8 templates (direct, one Mixer, two Mixers, Input Switch, Output Switch, fan-out, two paths, Recorder). |
| Nightly | `.github/workflows/quality.yml` | Target `edit-sequences` runs both modules under `AUDIOROUTER_FUZZ_SCALE`. |

### Edit-sequence checks (after every step)

* The live sound equals a fresh Play of the saved session (oracle: a second control plane prepares the saved session; levels read after the 250 ms Input Switch crossfade settles).
* An edit that silences an input (mute, bypass, off, disconnect, privacy mute) is silent at once and stays silent. After a `restartRequired` edit, the stale route is silent whenever the saved session silences every input.
* A refused edit leaves the saved session unchanged; a revisited saved state sounds as it did.
* Undo (`graph.undoPlan`, no idempotency key) returns the earlier sound. Each template must apply at least one undo.
* An edit that stops the route is counted and listed, not hidden. The share of sequences the oracle refuses is capped at 40 %.
* Ops: flag (bypass/off), gain, mute, switch side, disconnect, reconnect, add tool, remove, undo, stop, play, switch session, privacy mute, mic level.
* Seeds `0x5EED_0001..4`, 18 ops. `AUDIOROUTER_EDIT_SEQ_SEED=<decimal|0xhex>` replays one seed (an invalid value stops the run). `AUDIOROUTER_FUZZ_SCALE` adds derived seeds. A failing sequence is shrunk (at most 40 reruns) and prints its replay seed.
* Known refusals live in one table, `KNOWN_REASONS` (7 entries after the merge, matched on the start of the product's own message). A sequence that meets any refused edit, route stopped by an edit, or refused fresh Play whose message is not listed fails and shrinks. `known_reasons_still_happen` replays one small sequence per entry and fails when an entry no longer occurs. `KNOWN_REFUSED_SHAPES` (shapes a template cannot start from) is empty: all 8 templates play, and `known_refused_shapes_still_refuse` guards that. The device table has the same kind of table, `KNOWN_DISAGREEMENTS`, checked in both directions.
* An edit that stops the route (`activation.state` `stopped`, "automatic restart failed") is judged: if a fresh Play of the saved session plays, the step fails (the restart should have worked); if it refuses, the stop is a listed shape refusal.
* `a_silenced_microphone_never_replays_what_it_heard_while_silent`: input off, input bypassed and privacy mute on direct, recorder, fan-out and Output Switch routes. The feed is loud while the microphone is silenced (nothing comes out), quiet when it is let back in; the output must then never exceed the quiet level. (Mutation-tested after the merge: see "After the WP3 and WP5 merge".)
* `the_input_gate_alone_silences_a_microphone_on_a_stale_route`: a route whose live graph could not be updated (`restartRequired`, old graph still playing) and a microphone then turned off, bypassed or disconnected must be silent at once; only the input gate can do that.

Counts at the default seeds (per template: 72 steps; judged against a fresh Play; steps where the route was stale or stopped, or the step was a no-op, are not judged): direct 60 judged, one-mixer 54, two-mixers 70, input-switch 42, output-switch 47, fan-out 31, two-paths 44, recorder 47. Events: 25 stale routes (`restartRequired`; 9 of them after a Disconnect, 10 on fan-out), 2 refused Plays ("native worker is already attached"), 0 stops, 0 refused fresh Plays. At scale 20 (414 steps per template) there was 1 stop (the one in defect 6), 2 judged steps whose fresh Play was refused (`UnsupportedTopology`, one-mixer), a few refused Play edits (bypassed input, input off, `UnsupportedTopology`, second session) and no unlisted reason.

Time: the exact nightly filter (`cargo test --locked -p audiorouter-control --lib -- edit_sequence_tests device_table_tests`, 20 tests) takes about 14 s in parallel (scale 20: about 40 s); the format table is under 1 s. Far below the 60 s budget.

## Device table: rows tested

"agree" = Play succeeds exactly when Setup check has no problem. All rows agree except the rows named under "Disagreements".

| Row group | Rows | Result |
| --- | --- | --- |
| Input 1/2/6/8 channels × 16/24/32-bit int and 32-bit float × 8k/16k/44.1k/48k/96k/192k × node 1 or 2 channels | 192 | Play: only 32-bit float with 1 or 2 channels plays. Setup check **now** says the same (it said nothing for 168 rows before this change). |
| Output of the same grid | 96 | Play: float32, 2–32 channels at 8–192 kHz plays; the rest is refused. Setup check agrees. |
| Healthy | 1 | plays |
| Input missing, input unplugged while stopped, output unplugged while stopped, no devices at all | 4 | refused, `deviceMissing` |
| Re-created with a new ID after a driver update (input, output) | 2 | refused, `deviceMissing` (the saved ID is never swapped for the new one) |
| Plugged back in (same ID) | 1 | plays |
| No device chosen (input, output) | 2 | refused; Setup check **now** says `deviceNotChosen` (it said nothing) |
| Output ID names an input and the reverse | 2 | refused, `deviceMissing` |
| Chosen twice: two inputs on one device, two outputs on one device (and the two-device control) | 3 | all play (Windows shared mode allows it); all agree |
| Bluetooth hands-free profile as Windows shares it (`GetMixFormat`: one float32 channel at 16 kHz): output, input | 2 | the output is refused (`outputFormat`: a stereo route needs 2 to 32 channels); the input plays (one float32 channel). Both agree. |
| A spare input that nothing is connected to: no device chosen, off, bypassed, 8-channel, 16-bit, device gone | 6 | all play; Setup check reports nothing (the new rules apply only to a node Play would bind) |
| Cable feedback: output to a cable whose capture is the input; mic to a cable | 2 | feedback refused, `feedbackLoop`; no loop plays |
| Output off with input device missing | 1 | refused, agree |
| In use (input, output), access denied (input) | 3 | disagree, only visible when Windows refuses the open (see below) |
| Bypassed input / off input / bypassed output / unconnected input, each with a missing device | 4 | disagree (F9, F9, F8, F6) |

### Disagreements that remain (in `KNOWN_DISAGREEMENTS`, each fails the test when it stops being true)

* Input in use, output in use, input access denied: Play learns it when Windows refuses the open; no portable check can know. Attended only.
* (Superseded after the merge, see below.) Off input with its device missing: Play refuses; Setup check is silent. The off-input message also says "no device or application is chosen for mic" although a device is chosen. WP3/WP4 own the Play rule (F9).
* Bypassed output with its device missing: Play refuses with a shape message (F8).
* Input unconnected with its device missing: Play refuses with `UnsupportedTopology` (F6).

### Not testable on the host (attended checklist)

Run on the owner's PC with real devices, a built release exe launched as a fresh install (no `AUDIOROUTER_ALLOW_DEVICE_ADMIN`), then read `%LOCALAPPDATA%\AudioRouter\logs\backend.jsonl` for `outcome":"error"` after each step.

1. **Input in use.** Open the microphone in an app that takes it exclusively (Sound settings → Properties → Advanced → "Allow applications to take exclusive control", then start such an app). Press Play. Expect a clear "in use" message and no worker left attached; close the app and press Play again, expect audio.
2. **No permission.** Windows Settings → Privacy → Microphone off. Press Play. Expect "Windows denied access" and a way to the setting; switch it on, press Play, expect audio. Also check the first-run "Allow AudioRouter to use your audio devices?" question (`devices.setAccess`) by declining it.
3. **Real conversion by Windows at 44.1/96/192 kHz.** Set the Windows format of the mic and of the speakers to each rate in turn (Sound settings → Properties → Advanced), Play, speak, and check pitch and channel balance (play a left-only test tone).
4. **Bluetooth profile change.** Pair a headset, Play to it, then start a call app so Windows switches to hands-free. Expect Play/Setup check to say the output format is unusable (or, while playing, a clear stop), not silence without a message. Close the call app and Play again.
5. **Device unplugged while playing** (USB mic and USB speakers, one at a time). Expect the route to stop or go silent with a message; a missing mic must never be replaced by another input. Plug back in, Play.
6. **Driver update / new endpoint ID.** After a driver update that re-creates the device, expect "device not connected, choose it again", never another device.
7. **No default device.** Disable every playback device (or every recording device) in Sound settings; open the app and press Play. Expect a message, no crash.
8. **Applications** (Application Capture): the app closed; restarted (new process ID); running twice; chosen by name. Each needs a real process-loopback stream.
9. **8-channel interface**, if available: input and output; confirm channel 1/2 are the front pair (owner decision A4).
10. **Bypassed or off input whose device is unplugged** (F9) and **bypassed output** (F8): record what Play says once WP3/WP4 change the rule.

## Defects, ranked by how likely a user is to hit them

| # | Defect | Smallest repro | Root cause | Who | Severity | In base `99a09a74e`? | Status |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | Play after Stop fails for scripts, MCP assistants and Stream Deck: "native worker is already attached" | `sessions.play`, `sessions.stop`, `sessions.play` (test `known_defect_play_after_stop_without_detach_is_refused`) | `simple_play` (`simple.rs:684`) → `dispatch_native_paths_prepare` → `prepare_native_path_worker` refuses while a stopped worker stays attached (`native_paths.rs:364`). `sessions.stop` keeps the worker; only the UI calls `nativeEndpoints.detach` first (`ui/src/backend.ts:1172`); neither `tools/streamdeck/src` nor the default MCP tools in `crates/cli/src/lib.rs` call it (grep). | Everyone who drives AudioRouter by REST, MCP or a Stream Deck | High | Yes: `simple.rs:691` and `native_paths.rs:359` are the same | **Not fixed** (`simple.rs` is outside this work package). The test asserts today's refusal and the detach workaround; fix by detaching a stopped worker inside Play. When fixed, the first assertion fails: delete the refusal half. |
| 2 | Setup check was silent about an unusable input format (168 of the 192 grid rows): every integer capture format and 6/8-channel float | An 8-channel audio interface chosen as an input (Windows shares a 6- or 8-channel mix format); Play refused it, Setup check showed green. 16-bit mix formats are exotic (`GetMixFormat` normally reports float32), so they are in the sweep for completeness | Setup check had no input-format rule (`capture_format_problem` is applied by Play only) | Users of multi-channel audio interfaces | Medium (the user is told at Play, but the check they use to prepare says all is well) | Yes: base `setup_check.rs` has no `inputFormat` rule | **Fixed**: finding `inputFormat` (`setup_check.rs:366`); the sweep is the regression test |
| 3 | Setup check was silent when a Physical Input/Output has no device chosen | New route, device not yet chosen | Missing rule | Everyone building a route from scratch | Medium | Yes: base `setup_check.rs` has no `deviceNotChosen` rule | **Fixed**: finding `deviceNotChosen` (`setup_check.rs:225`) |
| 4 | A refused Play of another session overwrote the playing route's mono-microphone widening, so the playing route's next live edit failed with `Mixer(Block(ShapeMismatch))` | Play a mono-mic session; call `nativePaths.prepare` for another session (refused: a worker is attached); then change a gain on the playing one | `dispatch_native_paths_prepare` stored `native_multi_input_device_channels` before learning that preparation was refused (`native_dispatch.rs`, base line 821; now `:838`) | Anyone with a mono microphone who clicks Play on a second session, or whose assistant does | Medium | Yes | **Fixed**: the value is swapped in and restored on error (`:838`–`:849`); regression test `a_refused_prepare_of_another_session_does_not_change_the_playing_route` |
| 5 | Play refuses a bypassed or off input with a missing device, a bypassed output, and an unconnected route (F9, F8, F6); the off-input message is wrong ("no device or application is chosen") | Bypass the mic, unplug it, press Play | Shape and binding rules in Play | Anyone who bypasses a tool they do not use | Low–medium | F9 yes (the messages are in base `native_paths.rs:414` and `:433`); F6/F8 come from the engine compiler, not checked on base | **Not fixed** (WP3/WP4 own the rule); each is a `KNOWN_DISAGREEMENTS` entry that fails when it changes |
| 6 | After a cable is removed on a running route the live graph is not updated (`restartRequired`: the old graph keeps playing); a later edit then stops the route with "stop and press Play to apply; automatic restart failed: …UnsupportedTopology". The saved session is a shape Play refuses (F6), so the stop is consistent with a fresh Play | Two-paths template, shrunk from seed `0xa42649b91` (scale 20): flag the mic bypassed, add a tool on an edge, remove a tool, disconnect, undo, then toggle another node back on (`reason_repros`, test `known_reasons_still_happen`) | `graph.rs:822` (base `graph.rs:776`): a republish that fails with a non-restartable error marks the live graph stale, and every later edit is then tried as a full restart of a saved shape that Play refuses | Editors of a playing route who remove cables | Low–medium: the route stops with a message instead of playing the wrong thing, but a user mid-session loses their sound | Yes (same code) | Reported, not fixed (WP3/WP4: shape rules); listed in `KNOWN_REASONS` |
| 7 | An in-use or access-denied device cannot be predicted by Setup check | See the checklist | Only the open can say | Everyone | Low | Yes | Not fixable by a check; attended rows 1–2 |

The scale-20 run (also with the new stop check and the table of known reasons) found no further failure.

## Mutations that must be caught (Part E)

Each was applied by a one-line edit, the suite run, and the file reverted with `git checkout` (clean tree afterwards).

| Mutation | File | Result |
| --- | --- | --- |
| M1 a live edit keeps the old graph (skip `replace_path_set` for parameter-only edits) | `status.rs` | **Caught**, 6 templates fail (for example "direct step 0 SetMute: live 0.5/0.3 against fresh 0/0") |
| M2b the privacy mute applies one edit late | `safety.rs` | **Caught**, 4 failures |
| M2c the input gates are never applied | `input_silence.rs` | **Caught**, 5 failures ("out should be silent but carried 0.5000 since the edit") |
| M2 only the input gates apply a mute one edit late (`sync_silent_inputs_for` hands the worker the previous set) | `input_silence.rs` | **Caught** by `the_input_gate_alone_silences_a_microphone_on_a_stale_route` ("two-paths, input off: 0.5000 came out after the microphone was silenced on a stale route"). It **survived** the random sequences alone, because they undo a stale route at once and the engine zeroes a silenced input's matrices on a fresh graph; only a stale route leaves the gate as the sole layer. |
| M3 undo restores the session but not the sound (skip republish for undo plans) | `graph.rs` | **Caught**, 5 failures ("input-switch step 1: live 0.2233/0.1340 against fresh 0.5000/0.3000"). The first attempt survived because the harness sent an idempotency key that `graph.undoPlan` rejects, so no undo ever ran; fixed, and each template now asserts at least one applied undo. |
| M4a a format conversion that swaps two channels (`widen_float32_frames`) | `windows-audio/src/lib.rs` | **Caught** (`widening_keeps_every_source_channel_in_place_…`) |
| M4b left and right swapped in the 16-bit expansion | same | **Caught** (`integer_loopback_samples_keep_left_and_right_apart`) |
| M4c the resampler interpolates a channel with its neighbour | same | **Caught** (`every_rate_pair_keeps_each_channel_its_own`, at 8000 → 16000) |

## What is not checked

* The real worker and WASAPI: all device rows use fake endpoints. The fake capture is wall-clock paced, not driven by a frame clock, so drift and underrun behaviour are not covered (`drift_sim_tests` covers those).
* The duplex, cable, render-source, loopback and Network workers. The multi-path and the endpoint worker are both driven (the endpoint worker through a `test-fakes` seam, see below).
* Redo and a separate input-mute method do not exist; input mute is a Mute tool, a bypass/off, or the privacy mute, and those are what the sequences use.
* Recorder file contents (the Recorder template checks that the route sounds right with a Recorder in it, not the file), plugins, surround, Application Capture, more than two sessions, and the UI's own sequencing (it detaches before Play).
* Stale routes are not judged against a fresh Play (their sound is the old graph by design); a sequence leaves 3–57 % of its steps unjudged for that reason, most on the fan-out template. Only "silent when the saved session silences every input" is checked there.
* Setup check findings are exercised through `dispatch`, but `docs/operations/api-reference.md` and the site catalogs do not list finding codes, so nothing there changed; `npm --prefix contracts run check:drift` passes.
* `cargo clippy --manifest-path src-tauri/Cargo.toml` did not run: this worktree has no `ui/dist` (`frontendDist` missing), and `src-tauri` is untouched. `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` is clean. Workspace clippy (`--all-targets --all-features -D warnings`) is clean; `cargo test -p audiorouter-cli -p audiorouter-transport` passes.
* Sample-accurate silence: "silent at once" is checked on the next listened block, not on the exact frame.
* The conversion Windows itself does for a shared-mode stream at 44.1/96/192 kHz is attended row 3.
* Nothing was run in the built exe. `ui/` was not touched, so no UI format/lint run.

## After the WP3 and WP5 merge (2026-12-27, branch `fix/cfgrev-wp6`, merge base `454ff49c0`)

WP3 sends a plain capture-to-output chain to the endpoint worker, and WP5 changed the refusal words. This section supersedes the lines above where they differ.

### What changed in the harness

* **Endpoint-worker seam.** `WasapiEndpointWorker` has a `fake` field and `new_with_fakes`, all behind the cargo feature `test-fakes` (enabled only by `audiorouter-control`'s dev-dependency). Real-time code is unchanged without the feature: the product build has no new branch (`resolver = "2"`; `cargo tree -e normal,features` for `audiorouter-cli`, `audiorouter-control` and `src-tauri` shows no `test-fakes`). In tests, `prepare_native_endpoint_worker` opens the fake capture and render instead of the WASAPI clients (no monitor), and the bridge pumps them through the same `pump_internal` it uses for real devices.
* `Rig::attached()` says which worker plays; `listen` and the device table follow it. Direct routes now run on the endpoint worker, the others on the multi-path worker.
* `KNOWN_REASONS` (7) and `KNOWN_DISAGREEMENTS` (6) use WP5's words. What is true now: off input with a missing device (wrong words, Setup check silent), bypassed output (F8) and unconnected input (F6) still refuse as a shape with Setup check silent (WP4c will change those), in use / access denied (attended only). A bypassed input with a missing device now agrees (`inputOff`). The second session's Play while a multi-path route plays still says "native endpoint worker limit reached or session is already attached" (jargon, WP5's text, listed in `KNOWN_REASONS`, not changed here).
* The shrinker keeps the failure kind; the stop check uses a real Play of the saved session (`plays_as_saved`), not the oracle.

### Defects found after the merge, by what a user would notice

1. **A silent route that says it is running (live edit on the endpoint worker that needs the multi-path worker).** A fan-out playing on the multi-path worker: remove one output cable (restarts onto the endpoint worker, fine), add it back: the route reported `restartRequired` with "wired in a way AudioRouter cannot play yet" and stayed "running" while the pump failed with "no matching prepared graph". Fixed in `status.rs` (`republish_running_native_graph` asks for the restart when the shape needs the other worker; `restart_or_keep_multi_input_route` handles an endpoint route). Only a change of shape asks for it: an input or output turned off or bypassed keeps its worker (my first version restarted on those too, which the sequences caught). Test: `a_live_edit_that_changes_the_worker_kind_restarts_with_the_privacy_mute_in_place` (both directions, privacy on and off; with privacy on, nothing passes before the mute is lifted, and lifting it with a quiet feed plays only the quiet level). It fails without the fix.
2. **The same silence when a restart is held** (the owner forbade opening devices, or a recording would be split). The older graph stayed on the endpoint worker under the older generation, and the pump refused it: a "running" route with no sound. The pump now serves the older graph while the stale marker is set (`native_workers.rs`). Tests: `a_held_restart_keeps_the_endpoint_route_sounding_and_silenceable` (also checks the privacy mute still silences it; it failed before the fix) and `the_input_gate_alone_silences_a_microphone_on_a_stale_endpoint_route`.
3. **Raw "audio frame size was invalid"** for a 16/24-bit or 6/8-channel input, or an integer, mono or 33-channel output, on the endpoint worker. Now refused in words that name the card, in Play, in `nativeEndpoints.prepare` and in rebind (`endpoint_pair_refusal`). Test: `the_endpoint_worker_refuses_a_bad_format_in_words_naming_the_card`.
4. **A cable feedback loop was no longer refused on a plain chain** (the endpoint branch skipped the check). Fixed; row "output to a cable whose capture is the input".
5. Right level and both channels on the endpoint worker: mono device with stereo cards (0.5, 0.5), stereo with stereo cards (0.5, 0.3), and on the multi-path worker a stereo device with a mono mic card (0.4, 0.4) and a mono device with a mono card (0.5, 0.5). Test: `mono_and_stereo_devices_play_at_the_right_level_on_the_worker_each_route_gets`.

Observed, not asserted: a chain whose mic card and output card are both mono is silent in this harness on the endpoint worker (frames flow, level zero). Not investigated (engine and bridge are not mine); not proven on a real card.

**Found, not fixed (engine, not mine): after the privacy mute is pressed, up to the Delay's length of earlier microphone sound still goes out on the endpoint worker.** `RuntimeProcessor::process` (`crates/engine/src/lib.rs`, the one-chain processor) applies the privacy latch to the block that enters the graph (`self.privacy_mute.apply(block)` before `graph.process_instrumented`) and never to the block that leaves it, so what a Delay (or any tool that holds sound: lookahead, Time Shift, a reverb tail) already held plays out. The multi-path graph clears after every branch ("Enforce privacy after every branch") and does not leak: the same test passes strictly on a Delay + Recorder route (multi-path worker). Test: `a_silenced_microphone_never_replays_what_it_heard_while_silent`, route "delayed" (endpoint) carries a named known-defect check that fails when the engine is fixed (make it strict then); route "delayed-recorder" is strict. WP3 is moving saved sessions to the multi-path worker, which narrows who meets this to unsaved previews.

### Mutations on the merged code (each applied, the suite run, the file reverted)

| Mutation | Worker | Result |
| --- | --- | --- |
| M1 a parameter-only live edit keeps the old graph | multi-path (`replace_path_set` skipped) | **Caught**, 6 templates fail ("recorder step 0 SetGain: the live sound differs from a fresh Play: out 0.5/0.3 against 0.28/0.17") |
| M1 the same | endpoint (`activate_native_graph_candidate_with_flags` skipped) | **Caught** (direct, fan-out: "step 0 SetMute: the route is still running but the attached worker cannot be pumped") |
| M2b privacy never reaches the multi-path worker | multi-path | **Caught**, 5 failures |
| M2b privacy never applied to the endpoint worker's gates | endpoint | **Caught**, 3 failures ("direct, privacy mute: 0.9000 came out while silenced") |
| M2c the input gates are never applied | multi-path | **Caught**, 5 failures |
| M2c the same | endpoint | **Survived the random sequences and the old stale test** (the engine zeroes a silenced input on a fresh graph, as the earlier M2 did on the multi-path worker). **Caught** by `the_input_gate_alone_silences_a_microphone_on_a_stale_endpoint_route` ("endpoint, input bypassed: 0.5000 came out after the microphone was silenced on a stale route") once the held restart gave the endpoint worker a stale route. |
| M2e gates only ever add, never open | endpoint | **Caught** ("direct, input off: nothing came out after the microphone was let back in") |
| M4a a format conversion swaps two channels | windows-audio | **Caught** (`widening_keeps_every_source_channel_in_place_and_silences_the_rest`). |
| M4b left and right swapped in the 16-bit expansion | windows-audio | **Caught** (`integer_loopback_samples_keep_left_and_right_apart`) |
| M4c the resampler interpolates a channel with its neighbour | windows-audio | **Caught** (`every_rate_pair_keeps_each_channel_its_own`, 8000 -> 16000) |
| M2 the input gates apply a mute one edit late | multi-path (`sync_input_mutes`) | **Caught** by `the_input_gate_alone_silences_a_microphone_on_a_stale_route` only (the random sequences survive it) |
| M2 the same | endpoint (`set_muted_sources`) | **Caught**, 2 failures ("direct, input off: nothing came out after the microphone was let back in"; "direct step 16 Flag: the live sound differs from a fresh Play: out 0.0000 against 0.5000") |
| M3 undo restores the session but not the sound (republish skipped for undo plans) | both | **Caught**, on the multi-path templates (two-paths, recorder, two-mixers, input-switch) and on the endpoint worker (fan-out step 10 Undo: "the attached worker cannot be pumped") |
| M5 the privacy latch stops clearing at staging (a tool can hold sound captured while muted) | multi-path | **Caught** by the never-replays test with a Delay route ("0.9000 came out after the microphone was let back in; the feed is 0.05: the loud sound heard while silent was replayed"). It **survived on a route without a Recorder** (the endpoint worker has its own staging) until the test also ran a Delay + Recorder route. The endpoint worker's own staging is not mutated: not done. |
| M5b an input mute keeps its tools' tails | multi-path | **Survived**: the other layers (node off, gates) already silence it; a defence in depth, not a gap in the test. |
| M5 the feed delay line ignores a privacy change | engine `feed_delay.rs` | **Survived**: no route in the harness has an aligned feed delay line. The engine's own tests cover it. |

M2 and M3 use the one-line expressions of the first phase (recovered from the session log). The Mutation table has the "M5 feed delay line" row: the engine's own tests cover it.

### Still not checked

* A mono mic card with a mono output card is silent in this harness on the endpoint worker, and the fake multi-path branch cannot carry it either (it needs a stereo block), so neither worker is proven for it; the realistic rows pass, real WASAPI, wall-clock pacing, duplex, cable, render-source, loopback and Network workers.
* The held restart on the multi-path worker was already covered; on the endpoint worker only the plain, no-recorder route was tried held (a held restart because of a recording uses the same branch).
* Nothing was run in the built exe. `ui/` was not touched.

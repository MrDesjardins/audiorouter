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
* Known refusals live in one table, `KNOWN_REFUSED_SHAPES` (currently empty: all 8 templates play), and `known_refused_shapes_still_refuse` fails when an entry stops being true. The device table has the same kind of table, `KNOWN_DISAGREEMENTS`, checked in both directions.

Time: edit sequences about 9.4 s by default (scale 20: 35 s), device table about 1 s, format table under 1 s; far below the 60 s budget.

## Device table: rows tested

"agree" = Play succeeds exactly when Setup check has no problem. All rows agree except the rows named under "Disagreements".

| Row group | Rows | Result |
| --- | --- | --- |
| Input 1/2/6/8 channels × 16/24/32-bit int and 32-bit float × 8k/16k/44.1k/48k/96k/192k × node 1 or 2 channels | 192 | Play: only 32-bit float with 1 or 2 channels plays. Setup check **now** says the same (it said nothing for 168 rows before this change). |
| Output of the same grid | 96 | Play: float32, 2–32 channels at 8–192 kHz plays; the rest is refused. Setup check agrees. |
| Healthy | 1 | plays |
| Device missing, unplugged while stopped, no devices at all (input and output) | 5 | refused, `deviceMissing` |
| Re-created with a new ID after a driver update (input, output) | 2 | refused, `deviceMissing` (the saved ID is never swapped for the new one) |
| Plugged back in (same ID) | 1 | plays |
| No device chosen (input, output) | 2 | refused; Setup check **now** says `deviceNotChosen` (it said nothing) |
| Output ID names an input and the reverse | 2 | refused, `deviceMissing` |
| Chosen twice: two inputs on one device, two outputs on one device | 2 | both play (Windows shared mode allows it); both agree |
| Bluetooth hands-free profile (render mono 16-bit 16 kHz; capture the same) | 2 | refused, `outputFormat` / `inputFormat` |
| Cable feedback: output to a cable whose capture is the input; mic to a cable | 2 | feedback refused, `feedbackLoop`; no loop plays |
| Output off with input device missing | 1 | refused, agree |
| In use (input, output), access denied (input) | 3 | disagree, only visible when Windows refuses the open (see below) |
| Bypassed input / off input / bypassed output / unconnected input, each with a missing device | 4 | disagree (F9, F9, F8, F6) |

### Disagreements that remain (in `KNOWN_DISAGREEMENTS`, each fails the test when it stops being true)

* Input in use, output in use, input access denied: Play learns it when Windows refuses the open; no portable check can know. Attended only.
* Bypassed input with its device missing, off input with its device missing: Play refuses; Setup check is silent. The off-input message also says "no device or application is chosen for mic" although a device is chosen. WP3/WP4 own the Play rule (F9).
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
| 1 | Play after Stop fails for scripts, MCP assistants and Stream Deck: "native worker is already attached" | `sessions.play`, `sessions.stop`, `sessions.play` (test `known_defect_play_after_stop_without_detach_is_refused`) | `simple_play` (`simple.rs:684`) → `dispatch_native_paths_prepare` → `prepare_native_path_worker` refuses while a stopped worker stays attached (`native_paths.rs:364`). `sessions.stop` keeps the worker; only the UI calls `nativeEndpoints.detach` first (`ui/src/backend.ts:1172`). | Everyone who drives AudioRouter by REST, MCP or a Stream Deck | High | Yes: `simple.rs:691` and `native_paths.rs:359` are the same | **Not fixed** (`simple.rs` is outside this work package). The test asserts today's refusal and the detach workaround; fix by detaching a stopped worker inside Play. When fixed, the first assertion fails: delete the refusal half. |
| 2 | Setup check was silent about an unusable input format (168 of the 192 grid rows): every integer capture format and 6/8-channel float | An 8-channel audio interface, or a 16-bit headset mic; Play refused it, Setup check showed green | Setup check had no input-format rule (`capture_format_problem` is applied by Play only) | Audio-interface and Bluetooth users | Medium (the user is told at Play, but the check they use to prepare says all is well) | Yes | **Fixed**: finding `inputFormat` (`setup_check.rs:366`); the sweep is the regression test |
| 3 | Setup check was silent when a Physical Input/Output has no device chosen | New route, device not yet chosen | Missing rule | Everyone building a route from scratch | Medium | Yes | **Fixed**: finding `deviceNotChosen` (`setup_check.rs:225`) |
| 4 | A refused Play of another session overwrote the playing route's mono-microphone widening, so the playing route's next live edit failed with `Mixer(Block(ShapeMismatch))` | Play a mono-mic session; call `nativePaths.prepare` for another session (refused: a worker is attached); then change a gain on the playing one | `dispatch_native_paths_prepare` stored `native_multi_input_device_channels` before learning that preparation was refused (`native_dispatch.rs`, base line 821; now `:838`) | Anyone with a mono microphone who clicks Play on a second session, or whose assistant does | Medium | Yes | **Fixed**: the value is swapped in and restored on error (`:838`–`:849`); regression test `a_refused_prepare_of_another_session_does_not_change_the_playing_route` |
| 5 | Play refuses a bypassed or off input with a missing device, a bypassed output, and an unconnected route (F9, F8, F6); the off-input message is wrong ("no device or application is chosen") | Bypass the mic, unplug it, press Play | Shape and binding rules in Play | Anyone who bypasses a tool they do not use | Low–medium | Yes | **Not fixed** (WP3/WP4 own the rule); each is a `KNOWN_DISAGREEMENTS` entry that fails when it changes |
| 6 | Some live structural edits stop the route ("the route's sources or outputs changed; stop and press Play to apply"). The edit-sequence run counts these and the stale route is silent when it should be | Add or remove a Mixer on a running route | Shape refusals on republish | Editors of a playing route | Low (the route stops rather than playing the wrong thing) | Not checked against base | Reported; counted per template, not failed |
| 7 | An in-use or access-denied device cannot be predicted by Setup check | See the checklist | Only the open can say | Everyone | Low | Yes | Not fixable by a check; attended rows 1–2 |

The nightly scale-20 run found no further failure once undo really applied.

## Mutations that must be caught (Part E)

Each was applied by a one-line edit, the suite run, and the file reverted with `git checkout` (clean tree afterwards).

| Mutation | File | Result |
| --- | --- | --- |
| M1 a live edit keeps the old graph (skip `replace_path_set` for parameter-only edits) | `status.rs` | **Caught**, 6 templates fail (for example "direct step 0 SetMute: live 0.5/0.3 against fresh 0/0") |
| M2b the privacy mute applies one edit late | `safety.rs` | **Caught**, 4 failures |
| M2c the input gates are never applied | `input_silence.rs` | **Caught**, 5 failures ("out should be silent but carried 0.5000 since the edit") |
| M2 only the input gates apply a mute one edit late | `input_silence.rs` | **Survives, by design**: the engine zeroes the matrices of a silenced input as a second layer, so the sound is silent at once. The gates are caught when removed (M2c). Reported honestly: no test can see the gate lag alone. |
| M3 undo restores the session but not the sound (skip republish for undo plans) | `graph.rs` | **Caught**, 5 failures ("input-switch step 1: live 0.2233/0.1340 against fresh 0.5000/0.3000"). The first attempt survived because the harness sent an idempotency key that `graph.undoPlan` rejects, so no undo ever ran; fixed, and each template now asserts at least one applied undo. |
| M4a a format conversion that swaps two channels (`widen_float32_frames`) | `windows-audio/src/lib.rs` | **Caught** (`widening_keeps_every_source_channel_in_place_…`) |
| M4b left and right swapped in the 16-bit expansion | same | **Caught** (`integer_loopback_samples_keep_left_and_right_apart`) |
| M4c the resampler interpolates a channel with its neighbour | same | **Caught** (`every_rate_pair_keeps_each_channel_its_own`, at 8000 → 16000) |

## What is not checked

* The real worker and WASAPI: all device rows use fake endpoints. The fake capture is wall-clock paced, not driven by a frame clock, so drift and underrun behaviour are not covered (`drift_sim_tests` covers those).
* The endpoint, duplex, cable, render-source and Network workers; only the multi-input worker with fan-out taps is driven.
* Redo and a separate input-mute method do not exist; input mute is a Mute tool, a bypass/off, or the privacy mute, and those are what the sequences use.
* Recorder file contents (the Recorder template checks that the route sounds right with a Recorder in it, not the file), plugins, surround, Application Capture, more than two sessions, and the UI's own sequencing (it detaches before Play).
* Sample-accurate silence: "silent at once" is checked on the next listened block, not on the exact frame.
* The conversion Windows itself does for a shared-mode stream at 44.1/96/192 kHz is attended row 3.
* Nothing was run in the built exe. `ui/` was not touched, so no UI format/lint run.

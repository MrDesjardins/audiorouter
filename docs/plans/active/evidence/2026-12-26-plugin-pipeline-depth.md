# Plugin bridge pipeline depth (configuration review round 2, F42)

Branch `fix/cfgrev-plugin-delay` (from `6bc07ed5e`). Crate `audiorouter-plugin-host`
only. Not pushed.

## Two findings for the owner first

1. **Side-chain plugins are silent for about 73% of quanta on a normal device.**
   `SidechainStage` (engine) is a strict one-quantum pipeline. A real device
   delivers 480-frame packets, so the callback runs 3 or 4 quanta back to back
   and the worker cannot answer the first before the last is handed over.
   Measured (release, stub multi-bus worker, 1 ms timers): 2195 of 3000 quanta
   silent with 480-frame packets, on the code before this branch and after it.
   Paced single-quantum delivery was also bad before (6% silent at 1 ms
   timers, 83% at default timers); the callback wake added here brings that to
   0. The fix for packets is a depth above one in `SidechainStage`
   (`crates/engine/src/sidechain.rs`: `pending` holds one identity) with a
   matching `latency_samples` in `sidechain_bridge.rs`. Not done: engine file
   owned by another worker.
2. **A plugin's real delay on a normal device is 4 quanta (10.7 ms), not 1.**
   The old bridge reached 4 by missing and then kept growing on every late
   pass; the figure alignment used was 1. A dry copy beside a plugin is
   therefore 3 to 5 quanta early today. With this branch the figure is exact
   and constant only when control passes `PipelineDepth::Fixed(n)`; with the
   default `Learn` the figure is 1 when a route is compiled and 4 after the
   first 64 calls. **Dry-plus-plugin routes must stay closed until control
   passes `Fixed(n)`** (n = ceil(source packet frames / 128),
   `crates/control/src/plugins.rs` near line 973, not mine), or re-reads the
   figure after warm-up. A live edit that recompiles after warm-up would see
   the figure change from 1 to 4 otherwise.

## Problem

`PluginRuntimeBridge::process` handed a quantum to the worker and played what
had come back, or silence. A miss took a free slot and nothing ever gave one
back, so the delay was `1 + misses` quanta, forever, up to the 8 slots, and
`alignment_latency_samples` said 1.

## Characterisation (old code, stub worker, sample content)

Every input quantum carries its own number and the stub gives it back
unchanged, so the delay is read from the audio, not from a counter
(`crates/plugin-host/tests/pipeline_delay.rs`; caller on a spin clock so the
measuring loop adds no timer rounding of its own; a "late pass" is a caller
stall followed by back-to-back catch-up, as the engine does). The machine
shared its CPU with other builds, so single runs wobble: a run during heavy load
(see "Not checked") showed depth 5 for a paced route that was 1 in quiet runs.
The figures below are quiet runs; the shape (never drains) did not vary.

Settled delay in quanta (128 frames, 2.67 ms), figure used for alignment = 1:

| Case (old code) | debug | release |
|---|---|---|
| default 15.6 ms timers, paced, clean | 6 | 7 |
| 1 ms timers, paced, clean | 3 (load) | 1 |
| 1 ms, one 6 ms late pass | 2 | 5 |
| 1 ms, one 12 ms late pass | 5 | 4 |
| 1 ms, one 25 ms late pass | 8 (and one input lost) | 8 |
| 1 ms, four 12 ms late passes | 5 | 5 |
| 1 ms, 480-frame packets (passes of 4,4,4,3), clean | not run | 4 |
| 1 ms, 256-frame packets, clean | not run | 2 |
| 1 ms, 480-frame packets, 12 ms late pass | not run | 6 |
| default timers, 480-frame packets | not run | 8 |
| three plugins in series, 480-frame packets | not run | 12, then 18 after one late pass |

Causes, kept apart:

1. **The runtime thread's poll** (`park_timeout(100 us)`) rounds up to the
   Windows timer tick: 15.6 ms at default, about 1 ms with `timeBeginPeriod(1)`
   (the audio thread sets 1 ms while a route runs, `service_thread.rs`). This
   is lateness the bridge caused itself.
2. **The device cadence.** `pump_and_process_outputs`
   (`windows-audio/src/lib.rs:8245`) loops `pump_inputs` + `process_fanout_once`
   (one quantum each) until nothing progresses, so a 480-frame packet gives
   3 or 4 plugin calls back to back, then nothing for about 10 ms (read from
   the code; not measured live). The worker cannot answer the first before the
   last is handed over, so the correct depth is the quanta per pass (4), not 1.

## Design

New `crates/plugin-host/src/pipeline.rs` (`PluginPipeline`): the whole
callback-side handoff, testable without threads or clocks.

- Each handed-over quantum carries its **call number**. Call `c` plays only the
  result numbered `c - depth`, else silence. A result older than the one due
  (it came back late) is recycled when the callback meets it and never played.
  Audible output is exactly `depth` quanta late, always.
- The call number advances on **every** call, also when the input could not be
  handed over (no free quantum, shape error): a drop never shifts the delay.
- **Reset and gaps.** `reset()` makes everything handed over before it stale:
  the next `depth` calls are silent. The engine calls it from the workers'
  `stop()` (`reset_stream` -> `reset_processing_state` -> each plugin stage).
  A pause by `set_pumping(false)` does not reset, and live replacement
  (Hold-to-compare, flag toggles) deliberately reuses the playing bridge with
  no reset, so audio continues. For the pause, calls more than 200 ms apart
  also make what is in flight stale (own clock read in the callback). Bypass
  keeps passing through the same queue, so numbering is untouched. The bridge
  has no worker restart (a failed worker clears the block for good, as
  before); the control plane builds a new bridge with fresh queues.
- **Depth.** `PipelineDepth::Fixed(n)` (new
  `PluginRuntimeBridge::start_with_pipeline`; never changes) or
  `PipelineDepth::Learn` (what `start`, `start_chain` and `start_instrument`
  use, so control needs no change to keep working):
  - start at 1; each miss in the first `LEARN_CALLS` = 64 calls adds one
    (the old bridge's behaviour for the start, bounded by slots - 1);
  - afterwards, in windows of 64 calls: results that keep coming back after
    their turn on at least 8 calls in two windows in a row add one (an
    always-late worker, or a device that now delivers bigger passes). A
    worker that was away (plugin window opening, state save: hundreds of ms)
    hands back at most `slots` results once and moves nothing;
  - spare depth (a stall at the start made it overshoot) steps down: if on
    every call of 8 windows the results behind the one due were already back
    and nothing missed or came late, the depth drops by that spare in one
    step (it skips the quanta it jumps, once). A burst route never qualifies:
    the last call of a pass has only just handed over what follows the one due.
- `latency_samples`, `alignment_latency_samples` and
  `alignment_pipeline_samples` report `depth x 128` (+ the plugin's own delay
  where it applied), from before the first call. Chain members with index != 0
  are as before. Readers (engine alignment, telemetry, UI, MCP) get the same
  meaning, the stage delay in samples; only the live read changed (it was the
  number of in-flight quanta, 0 before the first call).
- **Wake.** After handing an input over, the callback calls `Thread::unpark` on
  the runtime thread (and on the side-chain owner thread). No lock, no
  allocation, no wait, no OS call when the thread is not parked. Decision for
  the owner, see below; `WAKE_WORKER_FROM_CALLBACK` in `lib.rs` turns it off.
- Realtime: `exchange` allocates nothing, takes no lock, waits for nothing,
  logs nothing; preallocated `ArrayQueue`s and a few atomics; one `Instant`
  read per call (user mode).

### What the owner hears on a miss

| | old | new |
|---|---|---|
| first late answer | 1 quantum (2.67 ms) of silence, **then every quantum is one more late forever** (a dry copy beside it echoes) | silence for as long as the worker is late (6 ms stall: 2 quanta, 12 ms: 4, 25 ms: 10), then **the same delay as before** |
| what plays | silence (no dry, no repeat), hard cut | the same: silence, never the dry input, never a repeated or old block; hard cut (no fade) as before |
| protected voice path | failed or late plugin: silence | unchanged (`process` clears on `failed`; unchanged-audio silencing is still in the worker thread; no path copies the input to the output) |
| pause or stop with no reset | old in-flight audio plays on resume | first `depth` quanta silent |

A repeated stall now costs its length each time (four 12 ms stalls: 16 silent
quanta) where the old bridge paid once and carried the delay.

### Nominal depth and what it costs

Strict depth 1 for everybody is wrong: with 480-frame packets it silences 3 of
every 4 quanta (unit test `device_passes_of_four_quanta_need_and_get_a_depth_
of_four`, more than 400 of about 800 lost at depth 1). The depth is the quanta
per pass: 4 on a 10 ms device (as today), 2 on a 5.3 ms one, 1 on a paced one.
Nobody gets a delay they did not have; paced routes that keep up stay at 1
quantum. Raising everyone to 2 would cost 128 frames (2.67 ms) on the paced
routes for fewer dropouts: not done.

### Wake or no wake (owner decision)

Without the wake the worker finds its input only at its next poll, a tick
later, and the depth/dropout figures degrade. Release, same harness:

| | wake (this branch) | no wake |
|---|---|---|
| default timers, paced | depth 1, 0 silent | depth 6 |
| default timers, 480 packets | depth 4, 0 silent | depth 7, 135 silent |
| 1 ms, paced, clean | depth 1, 0 silent (quiet runs) | depth 1, 0 silent |
| 1 ms, 25 ms late pass | 10 silent | 488 silent |
| 1 ms, four 12 ms late passes | 16 silent | depth 3, 553 silent |
| side-chain, 1 ms paced | 0 silent | 272 of 3000 |
| side-chain, default timers paced | 0 silent | 2548 of 3000 |

`process()` cost, release, 6000 calls on a 2.67 ms clock, stub worker
running, caller registered as Pro Audio (the production audio thread is),
three runs each; machine shared with other builds:

| | median | p99 | p99.9 | max |
|---|---|---|---|---|
| before this branch | 0.2 to 0.4 us | 0.9 to 2.1 us | 1.3 to 4.7 us | 4.5 to 74 us |
| new, no wake | 0.3 to 0.9 us | 1.1 to 3.5 us | 1.7 to 14.6 us | 4.1 to 280 us |
| new, wake | 2.5 to 2.9 us | 6.1 to 8.6 us | 13.8 to 110 us | 34 us, **2.0 ms, 2.0 ms** (1.0 ms in a fourth run) |

The wake costs about 2.5 us per call (0.1% of the 2.67 ms quantum) and, on
this loaded PC, **occasionally lets the woken worker thread preempt the
callback for a millisecond or two** (three of four wake runs; none in the
before and no-wake runs). The callback budget is 2.67 ms, so that matters.
I kept the wake on because without it the one-quantum side-chain and any
delayed worker degrade as shown above, and the preemption was seen under
heavy contention only; the owner should decide, ideally after a measurement
on a quiet machine with real audio. `WAKE_WORKER_FROM_CALLBACK = false`
removes the syscall from the callback entirely.

## After (new code, release, quiet runs)

Delay in quanta; the figure is what `alignment_latency_samples` reports:

| Case | settled delay | silent quanta | figure |
|---|---|---|---|
| default timers, paced, clean | 1 | 0 | 1 |
| default timers, one 6 ms late pass | 1 | 2 | 1 |
| 1 ms, paced, clean | 1 | 0 | 1 |
| 1 ms, 6 / 12 / 25 ms late pass | 1 | 2 / 4 / 10 | 1 |
| 1 ms, four 12 ms late passes | 1 | 16 | 1 |
| 1 ms, 480-frame packets clean | 4 | 0 | 4 (Learn: 1 at compile time) |
| 1 ms, 480-frame packets, 12 ms late pass | 4 | 2 | 4 |
| default timers, 480-frame packets | 4 (old 8) | 0 | 4 |
| 1 ms, 256-frame packets | 2 | 0 | 2 |
| three plugins in series, paced / 480 packets | 3 / 12 (old: 3 / 12, then 18) | 0 / 4 | 3 / 12 (old: 3) |
| side-chain, 1 ms paced | 1 | 0 (before: 6%) | 1 |
| side-chain, default timers paced | 1 | 0 (before: 83%) | 1 |
| side-chain, 480-frame packets | 1 | **2195 of 3000, unchanged** | 1 |

Debug build of the new code: the same delays and silent counts (default timers
1, 1 ms rows 1 with 0 / 2 / 4 / 10 / 16 silent, 480 packets 4), so the old
debug/release difference (6 vs 7, 3 vs 1) is gone. Under heavy CPU contention
(another job compiling) a quiet-run 1 is not guaranteed: one run showed depth
5 to 7 for a paced route with 186 to 300 silent quanta, because late results
on many calls are exactly the signal that grows the depth (the old bridge did
the same, more). The step-down brings it back after 8 clean windows (about
1.4 s) once the load is gone; one quiet run showed that after a 25 ms stall
(depth 2 for about 1000 calls, then 1).

## Tests

- `src/pipeline.rs`, 18 unit tests, no threads, simulated worker with lag in
  ticks, every audible output asserted to be exactly `depth` late, in order,
  once each: 6000-quanta prompt run; 480-frame passes at depth 4 and the loss
  at depth 1; one late answer (exactly one quantum lost, late result counted);
  two 12-quantum stalls at depth 2 (back on time within a few quanta, inputs
  dropped, numbering right); 30000 random schedules; reset (first `depth` calls
  silent, nothing from before it ever, stale not counted as late); reset with a
  result in flight; pause longer than 200 ms with nothing reset; Learn: 1 when
  paced, 4 for passes of four and never stepped down over 20000 calls, late
  passes after the start change nothing, a worker that is always late gets one
  more quantum, one that becomes late is noticed once, a **1 s worker stall
  (400 quanta) does not deepen it**, a **9-quantum stall at call 10 steps back
  to 1**, a device that **changes to 480-frame passes after warm-up is followed
  to 4**; fixed depth validation; shape change.
- `tests/pipeline_depth.rs` (real stub worker; assertions hold for any timing):
  figure constant from before the first quantum; random passes and stalls:
  every audible quantum exactly `depth` late; bypass and back; reset; Learn
  keeps every audible output exactly its depth late (depth bounds are the unit
  tests'; this file only asserts it did not shrink and the figure follows).
- `tests/pipeline_delay.rs`: the measurements above. They spin for minutes, so
  they run only with `AUDIOROUTER_MEASURE=1` (`-- --nocapture --test-threads=1`,
  `--features test-fixtures` adds the side-chain).
- `tests/worker_process.rs::runtime_bridge_counts_the_plugin_reported_latency`
  updated: 64 own + 128 pipeline from before the first block.

### Mutations (each fails the unit suite; the file is restored after)

| Mutation | Failing tests |
|---|---|
| M1 late result kept and played | 9 |
| M2 depth grows on every miss (the old bug) | 9 |
| M3a call number advances only on a successful hand-over | 2 |
| M3b wrong sequence (off by one) | 15 |
| M4 reset ignored | 1 |
| M5 a result not yet due is played | 2 |
| M6 pre-reset results not recognised as stale | 1 |
| M7 growth counts misses instead of late results | 1 (the long stall) |
| M8 no step down | 1 (the stall at the start) |
| M9 no gap rule | 1 (the pause) |
| M10 step down ignores the results already back | 6 (burst, learn, late worker) |

Verification on this branch: `cargo test -p audiorouter-plugin-host --features
test-fixtures` (all pass, 21 ignored need fixtures), `cargo test -p
audiorouter-control --lib plugin` (48 pass), `cargo fmt --all -- --check` and
`cargo clippy --workspace --all-targets --all-features -- -D warnings` clean.

## Not checked

- No real plugin, no real device, no app launch, no live tests. The worker is
  the stub (pass-through, microseconds of DSP); a plugin that needs several ms
  of CPU per quantum was not measured.
- `start_chain` with real VST2 fixtures (ignored tests need fixture DLLs): the
  chain members share the head's `Arc<PluginPipeline>`; only instance 0 runs
  `exchange`. Not exercised live.
- The stop/pause/live-replacement behaviour in the app was read from the code
  (`windows-audio` `stop()`, `set_pumping`, Hold-to-compare reuse), not run.
- (Superseded: the side-chain is fixed, see "Follow-up" below.)
- Timings ran while other builds shared the PC; ranges are given where runs
  differed. The wake's callback outliers need a quiet-machine confirmation.
- (Superseded: control passes `Fixed` now, see "Follow-up".) `control` did not pass `PipelineDepth::Fixed`; telemetry, UI and MCP
  read the same trait methods and were not run against the change.
- The step-down skips quanta once per step (a click); not listened to.
- (Superseded: the slow bus-loop test is explained and fixed, see "Follow-up".)

## Follow-up (2026-12-27): control passes the depth, side-chain, wake, slow test

Commits on `fix/cfgrev-plugin-delay`: `c8209aaf4` (control), `375f43bb8`
(side-chain), `076d759f3` (slow test), `3ed07d438` (wake and rank), then the
dry-beside-plugin helper test.

### Control passes the depth (`c8209aaf4`)

Every bridge (single, chain, instrument, side-chain) now starts with
`PipelineDepth::Fixed(n)`, `n = ceil(packet / 128)` clamped to 1..=12, and
`n + 4` slots (at most 16). The packet is what the worker really receives per
pass, stored per session when the worker is prepared and cleared at detach, so
an edit, Hold-to-compare, reload or restart finds the same figure:

| Route | Packet used |
| --- | --- |
| Endpoint worker (plain capture to output) | capture `default_period_100ns` at 48 kHz (480 for 10 ms: depth 4) |
| Paths worker, device inputs | the largest endpoint period over its inputs |
| Paths worker, application capture | 480 (assumed, not measured) |
| Paths worker, generated source | 128 |
| Paths worker, network receive | 256 (assumed) |
| Cable route (render source) | the bridge hello's `frames_per_quantum` |
| Unknown (editor-only worker, direct attach, tests) | 480, depth 4 |

Tests: `plugin_depth` unit tests, `the_prepared_route_records_the_packet_its_devices_hand_over`
(both worker kinds through `nativePaths.prepare`), `every_start_of_a_route_asks_for_the_packet_it_was_prepared_with`,
`a_live_bridge_with_another_depth_is_not_reused`. Risk: a depth of 12 with many
plugins in series can reach the alignment cap (250 ms); typical depth 4 is far under.

### Side-chain stage (`375f43bb8`)

`SidechainStage` now numbers its calls and plays the result of call `c - depth`
(same rule as the bridge), `depth` 1..=12; the bridge reports the latency figure
as reported + `depth * 128`. On 480-frame bursts (4, 4, 4, 3 quanta per pass),
10 ms apart:

| | silent quanta |
| --- | --- |
| Before (depth 1), engine simulation and real fixture worker | 73% (165 of 225) |
| After (depth 4), both | 0% (0 of 225), constant delay |

A late pass costs exactly its own quanta; a lost result costs one; a failed
plugin stays silent; nothing old plays after reset or a pause; a result of the
wrong generation or identity is never played. The unchanged-audio privacy watch
runs in the worker on the same quantum's input and output, so the depth does
not touch it. Mutations (each caught): wrong depth, no idle gap, older result
played, newer result dropped, any generation accepted, wrong identity played.
One equivalent survivor (reset keeping the floor; reset also clears history).

### Wake (`3ed07d438`)

The audio thread can be preempted by the thread it wakes (release build, Pro
Audio caller, 1 ms timer, ~30,000 calls per variant, other activity on the PC
not controlled):

| Variant | calls over 100 us, quiet | calls over 100 us, one spinner per core |
| --- | --- | --- |
| No wake | 0 | 1 (a 2.0 ms gap) |
| Wake, bridge at audio rank | 0 | about 8 (0.15 to 2.0 ms) |
| Wake, bridge below audio (MMCSS low) | 0 | 3 to 4 (up to 2.0 ms) |
| Product rule (wake only at depth 1, below rank) | 0 | 0 in 6,000 calls (small sample) |

Lowering the rank helps but does not remove it. So the wake stays only at depth
1 (a result is due in 2.7 ms), and is dropped for depth 2 and more (results due
in 5 ms or more, against a poll of 1 ms). Depth 2 and more rely on the 1 ms
timer the audio service thread sets while a route plays. Caveat: a 2 ms outlier
also appeared without the wake, so not every long call is the wake's doing.

**Superseded by Follow-up 2 (2026-12-27):** depth 2 and more no longer rely on
the 1 ms timer: the bridge threads wait on a high-resolution timer of their
own, and only depth 1 (or a machine where that timer cannot be created) keeps a
callback wake.

### Slow test (`076d759f3`)

`supervised_bus_worker_loop_keeps_repeated_quanta_bounded` took about 250 s: 16,384
serial round trips, each waiting with `sleep(1 ms)`, which at the default timer
is a whole 15.6 ms tick. The test now wakes the loop itself and spins; same
quanta, same 100 ms bound: 1.6 s.

### Dry copy beside a plugin (F42 follow-up)

`crates/engine/tests/dry_beside_plugin.rs` plays a stand-in plugin with a fixed
delay (1, 2, 4 and 8 quanta) beside the dry copy:

- Two Mixers (shipped compiler): dry copy and plugin copy are in step; an
  independent mic stays undelayed (`SharedSource` rule). Passes today.
- One Mixer through the connected compiler: in step. Passes today.
- One Mixer through the shipped compiler: **refused** (`UnsupportedPath`).
  The test is `#[ignore]`d.

**Which check to remove.** The refusal is not about plugins. In
`compile_native_paths_choosing` a component with one Mixer goes to
`compile_path_graph` and `compile_mixer_entry`, which returns
`UnsupportedTopology` when the node that produces an input has already been
used by another input of that Mixer (`participants.insert(source.id)` at the
"An off or bypassed source keeps its input" step: the same source reached by two
feeds). The smallest change is not to delete that check but to make
`shipped_compiler_is_connected` also return true when two enabled feeds of a
one-Mixer component trace back to one source. Tried locally (temporarily forcing
the connected compiler for every component): the ignored test passes for
depths 1, 2, 4 and 8, nothing else blocks it; `lib.rs` was restored. WP4c must
then re-check its gap list (F2, F3, F4) and the configuration-matrix oracle.


### Still not checked after the follow-up

- No real device, plugin or app launch. Application-capture (480) and network
  (256) packets are assumptions modelled in tests; the cable packet comes from
  the hello but was not run against the driver.
- The endpoint period is taken as the packet the capture hands over; the
  polling fallback hands over smaller packets, so the depth is then higher than
  needed (a little more delay, never a silent quantum).
- Wake measurements were taken with other builds and activity on the PC.


## Follow-up 2 (2026-12-27): the timer, depth for generated sources, the watch

Branch `fix/cfgrev-plugin-delay`. Commits (oldest first): `0f342fdc9` timer,
`7d71914ac` health counters and latency poll, `00d946fb7` depth floor and
simulation, `873bc3266` rebind, `8e4f3ef36` CI and real-worker bounds,
`7fab2eb45` privacy tails, `ab39698d5` turns and calm gate, `fbca34ac8` watch
state machine, `0284a0cae` watch wiring, `37a91deb7` plugin card text,
`abcb85326` real-worker counters test, `a8c88f61a` hopeless-plugin rule.

### 1. The 1 ms timer (major)

The bridge used `park_timeout(100 us)`, which lasts a whole timer tick (15.6 ms
by default) when nobody holds `timeBeginPeriod(1)`. Windows 11 can also ignore
that request for a process it considers hidden or inaudible (a tray app).

- **Fix (a)**: `windows_audio::opt_out_of_timer_throttling()` calls
  `SetProcessInformation(ProcessPowerThrottling)` with
  `IGNORE_TIMER_RESOLUTION` in ControlMask and 0 in StateMask. Called by the
  shell (right after the panic hook; logged as `shell.timerThrottling`), the
  CLI backend (`run_control_server`, one stderr line if refused) and the audio
  service thread. A refusal (older Windows: error 87) is logged once and is not
  fatal. Read back with `GetProcessInformation` in a test: Applied here.
- **Fix (b)**: `plugin-host/src/idle_wait.rs`. Both bridge loops (plain and
  side-chain) wait on a high-resolution waitable timer
  (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`, 100 us due, about 0.5 ms real)
  that does not depend on the timer tick. Depth 1 also keeps a callback wake,
  now an event waited together with the timer. Depth 2 and more make no syscall
  in the callback. If the timer cannot be created the loop falls back to
  `park_timeout` and the callback wake.
- **Numbers** (`tests/default_timer.rs`, never sets the timer, 600 quanta paced
  like a device, 1.5 ms plugin, 0.8 ms at depth 1), share of silent quanta:

  | | before | after |
  | --- | --- | --- |
  | bridge depth 1 / 2 / 4 / 8 | 0 / 70 / 36 / 17 % | 0 of ~580 in every case |
  | side-chain depth 1 / 4 / 8 | 73 / ~60 / ~27 % | 0 of ~580 in every case |

  After-numbers are from calm moments. The other workers' builds kept the 24
  threads at about 90%, and runs under that load lost 1 to 5% in some cases, so
  the tests skip a run when a calibration spin (200 x 1.5 ms) shows the machine
  cannot give a thread its CPU, and fail only when two calm runs both lose more
  than 1%.
- **What else relies on the 1 ms timer** (not changed; all depend on the
  process-wide request, now protected by the opt-out): `cable_route_worker.rs`
  (sleeps of 1 ms), `network_audio.rs` (300 to 500 us and 1 ms sleeps),
  `windows-audio/src/lib.rs` (1 ms poll fallback in capture wait),
  `control/src/audio_thread.rs` (`sleep(1 ms)` on the service thread, which
  holds the request itself), the plugin worker's `recv_timeout(4 ms)` in its
  editor loop. The plugin worker process was not given the opt-out: its waits
  are blocking pipe reads.

### 2. Depth for generated sources

`Binding::Generated` and `Binding::Network` routes are paced by the audio
service thread (a wake every 1 to 2 ms), so a pass is zero, one or two quanta
and a result is due 2.7 ms after its input. `SERVICE_PACED_MIN_DEPTH = 3`
(`plugin_depth.rs`, `RoutePipeline.floor`). The simulation is in
`pipeline.rs` (`Sim`, tick 1/100 quantum), share of silent quanta by depth:

| plugin | 1 | 2 | 3 | 4 | 5 |
| --- | --- | --- | --- | --- | --- |
| steady 0.5 ms | 0.4 | 0 | 0 | 0 | 0 |
| steady 1.0 ms | 6.0 | 0 | 0 | 0 | 0 |
| steady 1.5 ms | 21.6 | 0 | 0 | 0 | 0 |
| steady 2.0 ms | 35.2 | 0 | 0 | 0 | 0 |
| blocks of 4 quanta, 4 ms | 28.0 | 3.1 | 0 | 0 | 0 |
| blocks of 8 quanta, 6 ms | 24.4 | 11.9 | 0.1 | 0 | 0 |

Devices whose packet matches (1, 2, 4, 8 quanta) are silent 0% at depth =
quanta. Packets larger than the reported period (Bluetooth, VB-Cable, rate
jitter): 8-quanta packets at depth 4 are 50% silent, so the watch is the safety
net; a late wake of a one-quantum device loses 14.3% at depth 1 and 0% at 2.
**Added delay**: generated routes now hold 3 quanta (8.0 ms) instead of 1
(2.7 ms), +5.3 ms per plugin bridge, which includes an Instrument played live
(8 ms from key to sound plus the plugin's own latency; still playable live).

### 3. The watch (`pipeline_watch.rs`, `pipeline_watch_service.rs`)

- **Counters.** `PipelineHealth {depth, due_calls, due_misses,
  round_trip_micros}` per bridge, side-chain included. `due_*` count only calls
  whose result was due, so warm-up and the quanta after a reset are not
  misses (`output_misses` still includes them, as before). The latency poll
  (every 0.5 s) now waits for a gap between quanta, forced after 16 periods.
- **Rule.** Windows of at least 1 s; a window with fewer than 120 due calls is
  ignored; more than 2% late is a late window; 3 late windows in a row add one
  quantum; nothing is judged for 2 s after a step; bridges replaced by an edit
  (counters fall) restart the window. Up to start+4 quanta (at least 8, at
  most 12). A round trip of 1.25 quanta or more in every late window is the
  plugin (a worker takes one quantum at a time, so no depth hides it): it ends
  at once as `pluginTooSlow`. When the steps run out: `pluginTooSlow` if the
  round trip was a quantum or more, else `stillLate` (the machine, not the
  plugin). A refused deeper graph (250 ms alignment limit, a plugin that will
  not start): the step is undone, the old graph keeps playing, `couldNotDeepen`.
  A verdict stays until Stop or a plugin change; there is no restart loop.
- **Step.** Saves plugin states as Stop does, then
  `republish_running_native_graph(.., LiveEdit::ParametersOnly, Some(saved), None)`
  with the depth the watch holds (`route_depth` adds the steps): bridges of
  another depth are not reused, sources keep playing, no commit, revision or
  undo entry. The gates follow the saved graph (`sync_silent_inputs`).
- **Never while**: privacy mute on, a comparison held, `live_graph_stale`, a
  bridge failed, quarantined, silenced for unchanged audio or not yet there, or
  inside a service pass nested in a request handler (`audio_service_nesting`).
  The cable route has no live replacement and is not watched.
- **Reported** in each plugin's health (`plugin.pipeline`: `state`, `depthQuanta`,
  `addedQuanta`, `dueResults`, `lateResults`, `roundTripMs`) in REST, MCP and
  the UI card (one reserved three-line slot, plain words, English, French and
  Chinese; an alert only for `pluginTooSlow`). Schema, contracts drift check and
  UI tests updated; no new API method, so no MCP tool change.
- **Tests.** State machine (11), plane level on the real worker harness
  (`live_silence_tests::pipeline_watch_plane`: a late verdict deepens by one
  with the same revision and generation and the same level at the outputs; a
  refused step keeps the old graph, undoes the step and holds the verdict for
  30 more late windows; mute, comparison, stale graph and a down plugin each
  block it; a nested pass only looks), real-worker counters (a 3.5 ms plugin:
  round trip 3.75 ms and 290 of 296 results late; 0.3 ms: 0.58 ms and none),
  UI states.

### 4. Other items

- **Rebind.** `nativeEndpoints.rebind` records the new device's packet
  (`note_rebound_capture_period`); test `a_rebound_capture_device_records_its_own_packet`.
- **CI.** `rust-tests` now also runs
  `cargo test -p audiorouter-plugin-host --features test-fixtures --locked`
  (the workspace run never turned the fixtures on, so the real-worker tests
  never ran in CI): 44 s with build on this PC. The timing tests take turns, skip
  a run on a machine that cannot give the worker its CPU and bound silence at
  1% with the timer set (`pipeline_depth.rs`, `sidechain_depth.rs`) and at the
  default timer (`default_timer.rs`). `realtime_plugin_bridge_hands_off_without_callback_ipc`
  accepts the first answer (0.25) or the second (0.5) when the first is late.
- **Privacy tails.** `a_plugin_holding_sound_plays_none_of_it_under_the_latch`
  (one-source graph and every Mixer layout); it fails without the output-side
  mute in `RuntimeProcessor::process` and passes with it. That mute also makes
  three rows of the recorded tail table stale (`KNOWN`: Limiter, Pitch,
  Declick were "audible during the latch" in the one-source graph, now
  silent): updated, a table other branches may also touch.
- **Latency poll** costs no quantum at a tight depth (item 7): it waits for a
  gap between quanta (`the_latency_read_waits_for_a_gap_between_quanta`).
- **250 ms cap** (`MAX_ALIGNMENT_FRAMES` 12,000): a bridge holds depth x 128
  frames plus the plugin's own latency, so the plugins in series beside a dry
  copy that fit are, before their own latency: depth 3: 31, depth 4: 23,
  depth 7: 13, depth 8: 11. Only consecutive VST2 effects share one bridge
  (up to 8, one exclusive identity connection each, equal channels, no
  branches: `plugin_chain_groups`); every VST3 and every effect with a side-chain
  has its own, so a chain of five VST3 plugins at depth 4 uses 5 x 512 = 2,560
  frames (53 ms). Each watch step lowers these numbers; a step that would
  cross the cap is refused and ends as `couldNotDeepen`.

### Still not checked after Follow-up 2

- No real device, plugin or app launch, no live (ignored) test. The Windows 11
  behaviour of ignoring `timeBeginPeriod` for hidden or inaudible processes
  could not be reproduced here (this machine is Windows 11 Home but a plain
  session); the opt-out was applied and read back, nothing more.
- Measurements ran while other workers' builds loaded the PC (about 90% CPU);
  the after-numbers are from calm moments chosen by the calibration spin.
- The watch was exercised with synthetic counters on the real worker harness
  and with the real worker counters separately; no end-to-end run of a real
  plugin that falls behind, no editor open during a step (the plugin's window
  closes when its bridge is replaced; its state is saved first).
- `plugin.pipeline` was not read from a live status of a playing plugin route.
- `nativeEndpoints.rebind` was exercised through the control plane helper, not
  against a live endpoint monitor.
- A plugin whose round trip is between 1 and 1.25 quanta is stepped four
  times before it is called too slow (four short gaps); chosen so that a plugin a
  depth can still carry is not blamed.

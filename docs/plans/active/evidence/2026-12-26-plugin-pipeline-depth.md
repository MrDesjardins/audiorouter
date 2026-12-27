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
- The side-chain with 480-frame packets (73% silent) is not fixed (engine).
- Timings ran while other builds shared the PC; ranges are given where runs
  differed. The wake's callback outliers need a quiet-machine confirmation.
- `control` does not yet pass `PipelineDepth::Fixed`; telemetry, UI and MCP
  read the same trait methods and were not run against the change.
- The step-down skips quanta once per step (a click); not listened to.
- `worker_process::supervised_bus_worker_loop_keeps_repeated_quanta_bounded`
  (side-chain bus loop, not the bridge) takes about 250 s in every run. Run
  alone on the code before this branch it also took 256 s and **failed**; on
  this branch it passes. Not investigated; it uses the bus loop whose owner
  thread now gets the same wake.

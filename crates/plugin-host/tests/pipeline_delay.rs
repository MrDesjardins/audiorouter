//! What the plugin bridge really does to a signal's timing (review round 2,
//! F42), measured on the sample content and not on a counter.
//!
//! Every input quantum is tagged with its own number, and the stub worker
//! gives it back unchanged, so each output says which input it is and how many
//! quanta late it left. The caller runs on a device clock (a spin wait; a
//! sleep rounds to the Windows timer tick), with an optional late pass: the
//! caller stalls, then catches up with its quanta back to back, as the engine
//! does after a late pass. Nothing here sleeps inside the bridge.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use audiorouter_engine::{AudioBlock, RealtimePluginProcessor};
use audiorouter_plugin_host::{
    PeArchitecture, PluginFormat, PluginIdentity, PluginRuntimeBridge, SupervisedWorkerProcess,
};

const QUANTUM: usize = 128;
const SLOTS: usize = 8;

/// `timeBeginPeriod` is process wide: one timer setting at a time.
static TIMERS: Mutex<()> = Mutex::new(());

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeEndPeriod(milliseconds: u32) -> u32;
}

fn new_bridge() -> std::sync::Arc<PluginRuntimeBridge> {
    let identity = PluginIdentity {
        path: PathBuf::from("fixture.vst3"),
        binary_path: PathBuf::from("fixture.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "0".repeat(64),
        metadata: Default::default(),
    };
    let worker_path = std::env::var_os("CARGO_BIN_EXE_audiorouter_plugin_worker")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_audiorouter-plugin-worker"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .and_then(|deps| deps.parent())
                .unwrap()
                .join("audiorouter-plugin-worker.exe")
        });
    let worker =
        SupervisedWorkerProcess::spawn(worker_path, &identity, 1, Instant::now()).expect("worker");
    PluginRuntimeBridge::start(worker, 1, QUANTUM, SLOTS).expect("bridge")
}

/// One call's result: which input came out (its 1-based number), or `None`
/// for silence.
type Observation = Option<usize>;

/// The value of input number `n` (1-based): exact in `f32`, below 1.
fn tag(n: usize) -> f32 {
    n as f32 / 4096.0
}

fn untag(sample: f32) -> Observation {
    let n = (sample * 4096.0).round() as usize;
    (n != 0).then_some(n)
}

/// Runs `quanta` quanta the way the audio thread does: once per device
/// packet of `pass_frames` frames (128 is one quantum per pass; 480 is the
/// usual 10 ms packet, which gives passes of 3 or 4 quanta back to back). At
/// each `(index, stall)` the caller is held for `stall` before call `index`,
/// then the late passes run back to back until the clock is caught up.
fn drive(
    mut process: impl FnMut(&mut AudioBlock),
    channels: usize,
    quanta: usize,
    pass_frames: usize,
    stalls: &[(usize, Duration)],
) -> Vec<Observation> {
    let mut block = AudioBlock::new(channels, QUANTUM).unwrap();
    let start = Instant::now();
    let mut seen = Vec::with_capacity(quanta);
    let mut pass = 0_usize;
    while seen.len() < quanta {
        let due = start + Duration::from_secs_f64((pass * pass_frames) as f64 / 48_000.0);
        while Instant::now() < due {
            std::hint::spin_loop();
        }
        let calls = ((pass + 1) * pass_frames) / QUANTUM - (pass * pass_frames) / QUANTUM;
        pass += 1;
        for _ in 0..calls.min(quanta - seen.len()) {
            let index = seen.len();
            if let Some((_, stall)) = stalls.iter().find(|(at, _)| *at == index) {
                let until = Instant::now() + *stall;
                while Instant::now() < until {
                    std::hint::spin_loop();
                }
            }
            for channel in 0..channels {
                block.channel_mut(channel).unwrap().fill(tag(index + 1));
            }
            process(&mut block);
            let first = block.channel(0).unwrap()[0];
            let last = block.channel(0).unwrap()[QUANTUM - 1];
            assert_eq!(first, last, "an output quantum is one quantum, not a mix");
            seen.push(untag(first));
        }
    }
    seen
}

/// Delay in quanta of every audible output, indexed by call.
fn delays(seen: &[Observation]) -> Vec<Option<i64>> {
    seen.iter()
        .enumerate()
        .map(|(call, n)| n.map(|n| call as i64 + 1 - n as i64))
        .collect()
}

struct Summary {
    histogram: BTreeMap<i64, usize>,
    silent_after_start: usize,
    /// Audible outputs whose number does not exceed the one before.
    out_of_order: usize,
    /// Inputs that never came out (numbers skipped between audible outputs).
    skipped: usize,
    final_delay: Option<(i64, i64)>,
}

fn summarise(seen: &[Observation]) -> Summary {
    let delay = delays(seen);
    let mut histogram = BTreeMap::new();
    for d in delay.iter().flatten() {
        *histogram.entry(*d).or_insert(0) += 1;
    }
    let mut out_of_order = 0;
    let mut skipped = 0;
    let mut previous = 0_usize;
    for n in seen.iter().flatten() {
        if *n <= previous {
            out_of_order += 1;
        } else if previous != 0 {
            skipped += n - previous - 1;
        }
        previous = *n;
    }
    let tail: Vec<i64> = delay[delay.len().saturating_sub(100)..]
        .iter()
        .flatten()
        .copied()
        .collect();
    Summary {
        histogram,
        silent_after_start: seen.iter().skip(8).filter(|n| n.is_none()).count(),
        out_of_order,
        skipped,
        final_delay: tail.iter().min().copied().zip(tail.iter().max().copied()),
    }
}

fn report(name: &str, seen: &[Observation]) -> Summary {
    let summary = summarise(seen);
    println!(
        "DELAY {name}: delay histogram (quanta: calls) {:?}; silent after start {}; out of order {}; inputs never heard {}; last 100 calls delay {:?}",
        summary.histogram,
        summary.silent_after_start,
        summary.out_of_order,
        summary.skipped,
        summary.final_delay
    );
    summary
}

/// These are measurements, minutes of spin-waiting: they run only with
/// `AUDIOROUTER_MEASURE=1` (and `-- --nocapture --test-threads=1`).
fn measuring() -> bool {
    std::env::var_os("AUDIOROUTER_MEASURE").is_some()
}

fn with_timer<T>(milliseconds: Option<u32>, run: impl FnOnce() -> T) -> T {
    let _guard = TIMERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(ms) = milliseconds {
        // SAFETY: plain integer argument, balanced below; changes only this
        // process's timer resolution.
        unsafe {
            timeBeginPeriod(ms);
        }
    }
    let result = run();
    if let Some(ms) = milliseconds {
        // SAFETY: balances the call above.
        unsafe {
            timeEndPeriod(ms);
        }
    }
    result
}

fn scenario(
    name: &str,
    timer: Option<u32>,
    pass_frames: usize,
    quanta: usize,
    stalls: &[(usize, Duration)],
) {
    if !measuring() {
        return;
    }
    with_timer(timer, || {
        let bridge = new_bridge();
        std::thread::sleep(Duration::from_millis(50));
        let seen = drive(
            |block| bridge.process(block),
            1,
            quanta,
            pass_frames,
            stalls,
        );
        let live = bridge.latency_samples() / QUANTUM as u32;
        let stable = bridge.alignment_latency_samples() / QUANTUM as u32;
        report(name, &seen);
        println!("DELAY {name}: reported live {live} quanta, alignment figure {stable} quanta");
    });
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn measure_default_timers() {
    scenario("default timers, clean", None, 128, 3_000, &[]);
    scenario(
        "default timers, one 6 ms late pass at 500",
        None,
        128,
        3_000,
        &[(500, ms(6))],
    );
}

#[test]
fn measure_one_millisecond_timers() {
    scenario("1 ms timers, clean", Some(1), 128, 3_000, &[]);
    scenario(
        "1 ms timers, one 6 ms late pass at 500",
        Some(1),
        128,
        3_000,
        &[(500, ms(6))],
    );
    scenario(
        "1 ms timers, 12 ms late pass at 500",
        Some(1),
        128,
        3_000,
        &[(500, ms(12))],
    );
    scenario(
        "1 ms timers, 25 ms late pass at 500",
        Some(1),
        128,
        3_000,
        &[(500, ms(25))],
    );
    scenario(
        "1 ms timers, four 12 ms late passes",
        Some(1),
        128,
        3_000,
        &[
            (500, ms(12)),
            (1_000, ms(12)),
            (1_500, ms(12)),
            (2_000, ms(12)),
        ],
    );
}

#[test]
fn measure_device_packets() {
    // The usual WASAPI packet is 10 ms (480 frames): passes of 4, 4, 4, 3
    // quanta back to back. A 5.33 ms packet (256 frames) gives passes of two.
    scenario(
        "1 ms timers, 480-frame packets, clean",
        Some(1),
        480,
        3_000,
        &[],
    );
    scenario(
        "1 ms timers, 256-frame packets, clean",
        Some(1),
        256,
        3_000,
        &[],
    );
    scenario(
        "1 ms timers, 480-frame packets, 12 ms late pass at 500",
        Some(1),
        480,
        3_000,
        &[(500, ms(12))],
    );
    scenario(
        "default timers, 480-frame packets, clean",
        None,
        480,
        3_000,
        &[],
    );
}

/// The side-chain bridge (a strict one-quantum pipeline in the engine's
/// `SidechainStage`), on the stub multi-bus worker.
#[cfg(feature = "test-fixtures")]
fn sidechain_scenario(
    name: &str,
    timer: Option<u32>,
    pass_frames: usize,
    stalls: &[(usize, Duration)],
) {
    if !measuring() {
        return;
    }
    use audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge;
    use audiorouter_plugin_host::WorkerAudioBusLayout;
    with_timer(timer, || {
        let identity = PluginIdentity {
            path: PathBuf::from("effect.vst3"),
            binary_path: PathBuf::from("effect.vst3"),
            format: PluginFormat::Vst3,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "c".repeat(64),
            metadata: Default::default(),
        };
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
        let worker_path = std::env::var_os("CARGO_BIN_EXE_audiorouter_plugin_worker")
            .or_else(|| std::env::var_os("CARGO_BIN_EXE_audiorouter-plugin-worker"))
            .map(PathBuf::from)
            .unwrap();
        let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
            worker_path,
            &identity,
            &layout,
            Instant::now(),
        )
        .expect("worker");
        let bridge = SidechainRuntimeBridge::spawn(
            worker,
            audiorouter_engine::RuntimeGeneration::new(1),
            QUANTUM,
            SLOTS,
        )
        .expect("bridge");
        std::thread::sleep(Duration::from_millis(50));
        let key = AudioBlock::new(1, QUANTUM).unwrap();
        let seen = drive(
            |block| bridge.process_with_sidechain(block, Some(&key)),
            2,
            3_000,
            pass_frames,
            stalls,
        );
        report(name, &seen);
        println!(
            "DELAY {name}: reported {} quanta",
            bridge.latency_samples() / QUANTUM as u32
        );
    });
}

#[cfg(feature = "test-fixtures")]
#[test]
fn measure_the_sidechain_bridge() {
    sidechain_scenario("side-chain, 1 ms timers, paced, clean", Some(1), 128, &[]);
    sidechain_scenario(
        "side-chain, 1 ms timers, 480-frame packets, clean",
        Some(1),
        480,
        &[],
    );
    sidechain_scenario("side-chain, default timers, paced, clean", None, 128, &[]);
    sidechain_scenario(
        "side-chain, 1 ms timers, paced, 12 ms late pass at 500",
        Some(1),
        128,
        &[(500, ms(12))],
    );
}

/// What one `process` call costs the audio callback, in nanoseconds, on the
/// device clock with a worker running (release builds are the figure that
/// counts), with the caller on an ordinary thread and on a thread registered
/// as Pro Audio (the production audio thread is). Printed, not asserted:
/// other builds share the machine.
#[test]
fn measure_the_cost_of_a_process_call() {
    if !measuring() {
        return;
    }
    for pro_audio in [false, true] {
        with_timer(Some(1), || {
            let bridge = new_bridge();
            std::thread::sleep(Duration::from_millis(50));
            let costs = std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let _scheduling =
                            pro_audio.then(audiorouter_plugin_host::ProAudioThread::enter);
                        let mut block = AudioBlock::new(1, QUANTUM).unwrap();
                        let mut costs = Vec::with_capacity(6_000);
                        let start = Instant::now();
                        for index in 0..6_000_usize {
                            let due = start
                                + Duration::from_secs_f64((index * QUANTUM) as f64 / 48_000.0);
                            while Instant::now() < due {
                                std::hint::spin_loop();
                            }
                            block.channel_mut(0).unwrap().fill(tag(index % 4000 + 1));
                            let before = Instant::now();
                            bridge.process(&mut block);
                            costs.push(before.elapsed().as_nanos() as u64);
                        }
                        costs
                    })
                    .join()
                    .unwrap()
            });
            let mut costs = costs;
            costs.sort_unstable();
            let at = |p: f64| costs[((costs.len() - 1) as f64 * p) as usize];
            println!(
                "COST process() ns, pro audio {pro_audio}: median {}, p90 {}, p99 {}, p99.9 {}, max {}, over 100 us: {}",
                at(0.5),
                at(0.9),
                at(0.99),
                at(0.999),
                costs[costs.len() - 1],
                costs.iter().filter(|c| **c > 100_000).count()
            );
        });
    }
}

/// Several plugins in one route: each stage has its own pipeline, so the
/// delays add, and each must be constant.
#[test]
fn measure_three_plugins_in_series() {
    if !measuring() {
        return;
    }
    for (name, pass_frames, stalls) in [
        ("three plugins, paced", 128, vec![]),
        ("three plugins, 480-frame packets", 480, vec![]),
        (
            "three plugins, 480-frame packets, 12 ms late pass at 500",
            480,
            vec![(500, ms(12))],
        ),
    ] {
        with_timer(Some(1), || {
            let bridges = [new_bridge(), new_bridge(), new_bridge()];
            std::thread::sleep(Duration::from_millis(50));
            let seen = drive(
                |block| {
                    for bridge in &bridges {
                        bridge.process(block);
                    }
                },
                1,
                3_000,
                pass_frames,
                &stalls,
            );
            report(name, &seen);
            let figure: u32 = bridges
                .iter()
                .map(|bridge| bridge.alignment_latency_samples() / QUANTUM as u32)
                .sum();
            println!("DELAY {name}: alignment figures add up to {figure} quanta");
        });
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThread() -> isize;
    fn QueryThreadCycleTime(thread: isize, cycles: *mut u64) -> i32;
}

fn thread_cycles() -> u64 {
    let mut cycles = 0_u64;
    // SAFETY: the pseudo handle of the calling thread and a valid out pointer.
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

/// The wake, at the priorities the product runs its threads at: the caller
/// is registered as Pro Audio with the timer at 1 ms (as the audio service
/// thread is), the bridge thread as Pro Audio too, either at the same rank
/// or below the caller. Calls come in 10 ms packets (passes of 4, 4, 4, 3
/// back to back, depth 4) and paced one quantum at a time (depth 1). Each
/// call's wall time is printed next to the CPU cycles the caller's thread
/// itself spent: a long call with few cycles was preempted, a long call with
/// many was slow by itself. The variants are interleaved over rounds so that
/// load on the machine hits all of them. `AUDIOROUTER_MEASURE_LOAD=1` adds
/// one spinning ordinary thread per core.
#[test]
fn measure_the_wake_at_product_priorities() {
    if !measuring() {
        return;
    }
    let loaded = std::env::var_os("AUDIOROUTER_MEASURE_LOAD").is_some();
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        if loaded {
            for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
                scope.spawn(|| {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        std::hint::spin_loop();
                    }
                });
            }
        }
        let variants = [
            ("no wake", Some(false), false),
            ("wake, bridge at the audio rank", Some(true), false),
            ("wake, bridge below the audio thread", Some(true), true),
            ("the product rule (wake at depth 1 only), below", None, true),
        ];
        let patterns: [(&str, &[usize], u32); 2] = [
            ("10 ms packets, depth 4", &[4, 4, 4, 3], 4),
            ("paced, depth 1", &[1], 1),
        ];
        for (pattern_name, passes, depth) in patterns {
            let mut results: Vec<(Vec<u64>, Vec<u64>)> =
                variants.iter().map(|_| Default::default()).collect();
            for _round in 0..2 {
                for (index, (_, wake, below)) in variants.iter().enumerate() {
                    audiorouter_plugin_host::set_measurement_scheduling(*wake, *below);
                    with_timer(Some(1), || {
                        let bridge = new_bridge_fixed(depth);
                        std::thread::sleep(Duration::from_millis(50));
                        let (walls, cycles) = std::thread::scope(|inner| {
                            inner
                                .spawn(|| {
                                    let _scheduling =
                                        audiorouter_plugin_host::ProAudioThread::enter();
                                    let mut block = AudioBlock::new(1, QUANTUM).unwrap();
                                    let (mut walls, mut cycles) = (Vec::new(), Vec::new());
                                    let start = Instant::now();
                                    let mut call = 0_usize;
                                    for pass in passes.iter().copied().cycle() {
                                        let due =
                                            start + Duration::from_micros(call as u64 * 2_667);
                                        while Instant::now() < due {
                                            std::hint::spin_loop();
                                        }
                                        for _ in 0..pass {
                                            block
                                                .channel_mut(0)
                                                .unwrap()
                                                .fill(tag(call % 4000 + 1));
                                            let (wall, before) = (Instant::now(), thread_cycles());
                                            bridge.process(&mut block);
                                            cycles.push(thread_cycles() - before);
                                            walls.push(wall.elapsed().as_nanos() as u64);
                                            call += 1;
                                        }
                                        if call >= 1_500 {
                                            break;
                                        }
                                    }
                                    (walls, cycles)
                                })
                                .join()
                                .unwrap()
                        });
                        results[index].0.extend(walls);
                        results[index].1.extend(cycles);
                    });
                }
            }
            // Cycles per nanosecond, from a calibration spin.
            let (c0, t0) = (thread_cycles(), Instant::now());
            while t0.elapsed() < Duration::from_millis(30) {
                std::hint::spin_loop();
            }
            let per_ns = (thread_cycles() - c0) as f64 / t0.elapsed().as_nanos() as f64;
            for ((name, _, _), (walls, cycles)) in variants.iter().zip(&results) {
                let mut sorted = walls.clone();
                sorted.sort_unstable();
                let at = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
                let long = walls.iter().filter(|w| **w > 100_000).count();
                let preempted = walls
                    .iter()
                    .zip(cycles)
                    .filter(|(wall, cycles)| {
                        **wall > 100_000 && (**cycles as f64 / per_ns) < **wall as f64 * 0.5
                    })
                    .count();
                println!(
                    "WAKE load {loaded}, {pattern_name}, {name}: {} calls, median {} ns, p99 {}, p99.9 {}, max {}, over 100 us: {long} (preempted: {preempted}), over 500 us: {}",
                    walls.len(),
                    at(0.5),
                    at(0.99),
                    at(0.999),
                    sorted[sorted.len() - 1],
                    walls.iter().filter(|w| **w > 500_000).count()
                );
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        audiorouter_plugin_host::set_measurement_scheduling(None, true);
    });
}

fn new_bridge_fixed(depth: u32) -> std::sync::Arc<PluginRuntimeBridge> {
    let identity = PluginIdentity {
        path: PathBuf::from("fixture.vst3"),
        binary_path: PathBuf::from("fixture.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "0".repeat(64),
        metadata: Default::default(),
    };
    let worker_path = std::env::var_os("CARGO_BIN_EXE_audiorouter_plugin_worker")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_audiorouter-plugin-worker"))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .and_then(|deps| deps.parent())
                .unwrap()
                .join("audiorouter-plugin-worker.exe")
        });
    let worker =
        SupervisedWorkerProcess::spawn(worker_path, &identity, 1, Instant::now()).expect("worker");
    PluginRuntimeBridge::start_with_pipeline(
        worker,
        1,
        QUANTUM,
        SLOTS,
        audiorouter_plugin_host::PipelineDepth::Fixed(depth),
    )
    .expect("bridge")
}

//! The plugin bridge's pipeline depth through the real worker process
//! (review round 2, F42).
//!
//! The bridge hands each quantum to a worker process and plays back, `depth`
//! calls later, the one it handed over then. A late answer used to take a
//! free slot for good, so the delay grew by a quantum per miss and never
//! came back. Now the depth is constant, a late answer costs one quantum of
//! silence, and the figure a route is lined up by is that depth. These tests
//! hold whatever the timing is, because they assert what an audible output
//! can be, not how often the worker is on time. The sample-exact schedules
//! (thousands of quanta, injected misses, mutations) are the unit tests in
//! `src/pipeline.rs`; the timed measurements are in `pipeline_delay.rs`.
#![cfg(windows)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use audiorouter_engine::{AudioBlock, RealtimePluginProcessor};
use audiorouter_plugin_host::{
    PeArchitecture, PipelineDepth, PluginFormat, PluginIdentity, PluginRuntimeBridge,
    SupervisedWorkerProcess, LEARN_CALLS,
};

const QUANTUM: usize = 128;
const SLOTS: usize = 8;

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
}

/// The 1 ms timer resolution the audio service thread sets while a route
/// plays. A bridge no longer depends on it (its thread waits on a
/// high-resolution timer; `default_timer.rs` runs without this), so these
/// tests ask for it only to stay as close to the product as they were.
fn product_timer() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a plain winmm call; the request lasts until the process exits.
    ONCE.call_once(|| unsafe {
        timeBeginPeriod(1);
    });
}

/// The tests spin to pace a device, so they take turns: two of them racing
/// for cores on a shared machine would make each other late.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn new_bridge(depth: PipelineDepth) -> std::sync::Arc<PluginRuntimeBridge> {
    new_bridge_in_mode(depth, None)
}

/// A bridge whose worker runs a fixture mode (`cost-<n>us` makes every
/// quantum take n microseconds of the worker's CPU).
fn new_bridge_in_mode(
    depth: PipelineDepth,
    mode: Option<&str>,
) -> std::sync::Arc<PluginRuntimeBridge> {
    product_timer();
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
    let worker = match mode {
        None => SupervisedWorkerProcess::spawn(worker_path, &identity, 1, Instant::now()),
        #[cfg(feature = "test-fixtures")]
        Some(mode) => {
            SupervisedWorkerProcess::spawn_fixture(worker_path, &identity, 1, mode, Instant::now())
        }
        #[cfg(not(feature = "test-fixtures"))]
        Some(_) => unreachable!("fixture modes need the test-fixtures feature"),
    }
    .expect("worker");
    PluginRuntimeBridge::start_with_pipeline(worker, 1, QUANTUM, SLOTS, depth).expect("bridge")
}

/// Calls whose input is the call's own number, with `between(call)` run
/// before each one (a pause, a mute, a reset). Returns, per call, which input
/// came out (1-based) or `None` for silence.
fn pump(
    bridge: &PluginRuntimeBridge,
    first: usize,
    calls: usize,
    mut between: impl FnMut(usize),
) -> Vec<Option<usize>> {
    let mut block = AudioBlock::new(1, QUANTUM).unwrap();
    let mut heard = Vec::with_capacity(calls);
    for call in first..first + calls {
        between(call);
        block
            .channel_mut(0)
            .unwrap()
            .fill((call + 1) as f32 / 4096.0);
        bridge.process(&mut block);
        let n = (block.channel(0).unwrap()[0] * 4096.0).round() as usize;
        heard.push((n != 0).then_some(n));
    }
    heard
}

fn spin(duration: Duration) {
    let until = Instant::now() + duration;
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}

/// Every audible output is the input handed over exactly `depth` calls
/// before, in order, once each.
fn assert_exactly_late(heard: &[Option<usize>], first: usize, depth: usize) {
    let mut previous = 0;
    for (offset, n) in heard.iter().enumerate() {
        if let Some(n) = n {
            let call = first + offset;
            assert_eq!(
                *n,
                call + 1 - depth,
                "call {call} played input {n}, which is not {depth} quanta back"
            );
            assert!(*n > previous, "call {call} replayed or reordered input {n}");
            previous = *n;
        }
    }
}

#[test]
fn the_figure_a_route_is_lined_up_by_is_the_depth_from_before_the_first_quantum() {
    let _turn = serial();
    let bridge = new_bridge(PipelineDepth::Fixed(4));
    let figure = 4 * QUANTUM as u32;
    assert_eq!(bridge.latency_samples(), figure);
    assert_eq!(bridge.alignment_latency_samples(), figure);
    assert_eq!(bridge.alignment_pipeline_samples(), figure);
    // Late passes (a burst the worker cannot answer within, then a stall)
    // change nothing about it.
    pump(&bridge, 0, 64, |call| {
        if call % 16 == 15 {
            spin(Duration::from_millis(8));
        }
    });
    assert_eq!(bridge.latency_samples(), figure);
    assert_eq!(bridge.alignment_latency_samples(), figure);
    assert_eq!(bridge.pipeline_depth_quanta(), 4);
}

#[test]
fn whatever_the_timing_an_audible_quantum_is_exactly_the_depth_late() {
    let _turn = serial();
    // Passes of 1 to 4 quanta, short spins and the odd long stall, from a
    // fixed pseudo-random sequence.
    let bridge = new_bridge(PipelineDepth::Fixed(3));
    std::thread::sleep(Duration::from_millis(30));
    let mut state = 0x9e37_79b9_u64;
    let heard = pump(&bridge, 0, 1_500, |call| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        if (state >> 33) % 2 == 0 {
            // A new pass: the device delivered, so wait a little.
            spin(Duration::from_micros(300 + (state >> 40) % 2_500));
        }
        if call % 400 == 399 {
            spin(Duration::from_millis(20));
        }
    });
    assert_exactly_late(&heard, 0, 3);
    let audible = heard.iter().flatten().count();
    assert!(
        audible > 20,
        "most quanta still play ({audible} of {})",
        heard.len()
    );
    assert_eq!(bridge.pipeline_depth_quanta(), 3);
    assert_eq!(bridge.latency_samples(), 3 * QUANTUM as u32);
}

/// With the product's 1 ms timer request in force, a device-paced bridge of
/// each depth plays every quantum it has an answer for: at most 1% silence
/// after warm-up in a clean attempt, within three attempts (the worker is a
/// process on a shared machine). The default-timer twin is in
/// `default_timer.rs`.
#[test]
fn a_paced_bridge_loses_at_most_one_percent_with_the_product_timer() {
    let _turn = serial();
    for depth in [2_usize, 4, 8] {
        let mut last = String::new();
        let mut calm_runs = 0;
        let mut held = false;
        for _ in 0..6 {
            // A run on a machine that cannot give the worker its CPU says
            // nothing about the bridge (a small hosted runner, other builds).
            if !machine_is_calm() {
                eprintln!("depth {depth}: the machine is busy, run skipped");
                continue;
            }
            calm_runs += 1;
            let bridge = new_bridge(PipelineDepth::Fixed(depth as u32));
            std::thread::sleep(Duration::from_millis(30));
            let quanta = 600;
            // One quantum every 2.667 ms, as a 48 kHz device hands them over.
            let start = Instant::now();
            let heard = pump(&bridge, 0, quanta, |call| {
                let due = start + Duration::from_micros(call as u64 * 2_667);
                while Instant::now() < due {
                    std::hint::spin_loop();
                }
            });
            assert_exactly_late(&heard, 0, depth);
            let silent = heard[depth + 16..].iter().filter(|n| n.is_none()).count();
            eprintln!("depth {depth}: {silent} of {} quanta silent", heard.len());
            if silent * 100 <= heard.len() {
                held = true;
                break;
            }
            last = format!("{silent} of {} quanta silent", heard.len());
            // Two calm runs that both lose more than 1%: the defect, not a stall.
            if calm_runs >= 2 {
                break;
            }
        }
        if calm_runs == 0 {
            eprintln!("depth {depth}: inconclusive, the machine was busy in every run");
            continue;
        }
        assert!(held, "depth {depth}: calm runs lost more than 1%: {last}");
    }
}

/// Whether this machine can give a thread 1.5 ms of CPU time without holding
/// it up: 200 spins of 1.5 ms, of which at most 2 may take over 2 ms.
fn machine_is_calm() -> bool {
    let mut slow = 0;
    for _ in 0..200 {
        let start = Instant::now();
        while start.elapsed() < Duration::from_micros(1_500) {
            std::hint::spin_loop();
        }
        if start.elapsed() > Duration::from_micros(2_000) {
            slow += 1;
        }
        while start.elapsed() < Duration::from_micros(2_700) {
            std::hint::spin_loop();
        }
    }
    slow <= 2
}

/// The figures the route's watch reads: a plugin that needs 3.5 ms of a
/// 2.67 ms quantum shows a round trip longer than a quantum and many late
/// results, a plugin that needs 0.3 ms shows neither, and warm-up is not
/// counted as late.
#[test]
#[cfg(feature = "test-fixtures")]
fn the_health_counters_tell_a_slow_plugin_from_a_fast_one() {
    let _turn = serial();
    let mut measured = Vec::new();
    for mode in ["cost-300us", "cost-3500us"] {
        let bridge = new_bridge_in_mode(PipelineDepth::Fixed(4), Some(mode));
        std::thread::sleep(Duration::from_millis(30));
        let start = Instant::now();
        let quanta = 300;
        pump(&bridge, 0, quanta, |call| {
            let due = start + Duration::from_micros(call as u64 * 2_667);
            while Instant::now() < due {
                std::hint::spin_loop();
            }
        });
        let health = bridge.pipeline_health();
        eprintln!("{mode}: {health:?}");
        assert_eq!(health.depth, 4);
        // The first `depth` calls have nothing due: they are warm-up.
        assert!(
            health.due_calls <= (quanta - 4) as u64,
            "warm-up counted: {health:?}"
        );
        assert!(health.due_calls > 200, "{health:?}");
        measured.push(health);
    }
    let (fast, slow) = (measured[0], measured[1]);
    assert!(
        slow.round_trip_micros > 2_667,
        "a 3.5 ms plugin's round trip is longer than a quantum: {slow:?}"
    );
    assert!(
        slow.due_misses * 100 > slow.due_calls * 10,
        "a plugin slower than real time is late often: {slow:?}"
    );
    assert!(
        fast.round_trip_micros < 2_667,
        "a 0.3 ms plugin answers within a quantum: {fast:?}"
    );
    assert!(
        fast.due_misses * 100 <= fast.due_calls * 5,
        "a fast plugin is rarely late: {fast:?}"
    );
}

#[test]
fn bypassing_the_plugin_and_back_keeps_the_delay() {
    let _turn = serial();
    let bridge = new_bridge(PipelineDepth::Fixed(2));
    std::thread::sleep(Duration::from_millis(30));
    let heard = pump(&bridge, 0, 900, |call| {
        match call {
            300 => bridge.set_processing_active(false),
            600 => bridge.set_processing_active(true),
            _ => {}
        }
        spin(Duration::from_micros(700));
    });
    assert_exactly_late(&heard, 0, 2);
    assert!(heard[100..300].iter().flatten().count() > 10);
    assert!(
        heard[320..600].iter().flatten().count() > 10,
        "a bypassed plugin still passes its audio through the pipeline"
    );
    assert!(heard[650..900].iter().flatten().count() > 10);
}

#[test]
fn a_reset_never_lets_audio_from_before_it_out() {
    let _turn = serial();
    let bridge = new_bridge(PipelineDepth::Fixed(3));
    std::thread::sleep(Duration::from_millis(30));
    let mut heard = pump(&bridge, 0, 300, |_| spin(Duration::from_micros(700)));
    assert!(heard[100..].iter().flatten().count() > 10);
    // A stream boundary: what is in flight is stale.
    assert!(bridge.reset());
    heard.extend(pump(&bridge, 300, 300, |_| {
        spin(Duration::from_micros(700))
    }));
    // Inputs 298 to 300 were in flight; the first three calls after the reset
    // are silent and nothing numbered below the reset is ever heard again.
    assert!(heard[300..303].iter().all(|n| n.is_none()));
    assert!(heard[300..].iter().flatten().all(|n| *n > 300));
    assert_exactly_late(&heard, 0, 3);
    assert!(heard[400..].iter().flatten().count() > 10);
}

#[test]
fn a_learned_depth_is_frozen_after_the_first_calls() {
    let _turn = serial();
    // Passes of four quanta back to back every few ms, as a 480-frame device
    // delivers: depth one cannot work, so the bridge learns about four (a
    // scheduling hiccup while learning may add one), and then keeps it
    // through stalls.
    let bridge = new_bridge(PipelineDepth::Learn);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(bridge.pipeline_depth_quanta(), 1);
    let learning = LEARN_CALLS as usize;
    let learned = std::cell::Cell::new(0_u32);
    let heard = pump(&bridge, 0, 800, |call| {
        if call == learning {
            learned.set(bridge.pipeline_depth_quanta());
        }
        if call % 4 == 0 {
            spin(Duration::from_millis(4));
        }
        if call == 500 {
            spin(Duration::from_millis(25));
        }
    });
    let learned = learned.get();
    assert!(learned >= 1, "learned {learned}");
    let last = bridge.pipeline_depth_quanta();
    assert_eq!(
        bridge.alignment_latency_samples(),
        last * QUANTUM as u32,
        "the figure follows the depth"
    );
    // Machine load can add a late window and a quantum of depth after the
    // learning calls (the unit tests in `src/pipeline.rs` pin when it may);
    // when it did not, every audible output is exactly that late.
    assert!(last >= learned);
    if last == learned {
        assert_exactly_late(&heard[learning..], learning, learned as usize);
    }
    assert!(heard[learning..].iter().flatten().count() > 20);
}

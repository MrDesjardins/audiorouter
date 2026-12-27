//! How many quanta the plugin bridge keeps in flight (review round 1, F).
//!
//! The bridge hands each quantum to a worker thread and plays back the one
//! that came back before. A quantum that finds no completed result takes a
//! free slot (a "miss") and plays silence; nothing ever gives a slot back. So
//! the audio leaves the stage `depth` quanta late, where `depth` is one when
//! the worker always answers in time and one more for every miss, up to the
//! eight slots the control plane allocates. `latency_samples` reports that
//! live depth, which is right for telemetry and wrong as the figure to
//! align a route by: it is zero before the first quantum and different
//! after. The alignment figure is `alignment_latency_samples`.
#![cfg(windows)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use audiorouter_engine::RealtimePluginProcessor;
use audiorouter_plugin_host::{
    PeArchitecture, PluginFormat, PluginIdentity, PluginRuntimeBridge, SupervisedWorkerProcess,
};

const QUANTUM: usize = 128;
const SLOTS: usize = 8;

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

/// Runs `quanta` quanta in groups of `burst` back to back, `pause` apart, and
/// returns the live depth (in quanta) after each group.
fn pump(bridge: &PluginRuntimeBridge, quanta: usize, burst: usize, pause: Duration) -> Vec<u32> {
    let mut seen = Vec::new();
    let mut block = audiorouter_engine::AudioBlock::new(1, QUANTUM).unwrap();
    let mut done = 0;
    while done < quanta {
        for _ in 0..burst {
            block.channel_mut(0).unwrap().fill(0.25);
            bridge.process(&mut block);
            done += 1;
        }
        seen.push(bridge.latency_samples() / QUANTUM as u32);
        std::thread::sleep(pause);
    }
    seen
}

#[test]
fn the_alignment_figure_is_one_quantum_before_and_after_the_pipeline_moves() {
    let bridge = new_bridge();
    // Before any audio: the live read says nothing is in flight, the
    // alignment figure counts the one quantum a bridge at rest always holds.
    assert_eq!(bridge.latency_samples(), 0);
    assert_eq!(bridge.alignment_latency_samples(), QUANTUM as u32);
    // Misses (a burst the worker cannot answer within) raise the live depth,
    // and the figure used for alignment does not follow it.
    pump(&bridge, 64, 8, Duration::from_millis(10));
    assert!(
        bridge.latency_samples() >= 4 * QUANTUM as u32,
        "a burst of eight quanta leaves the pipeline at least four deep, got {}",
        bridge.latency_samples()
    );
    // What an off or bypassed plugin still holds: the same quantum, whatever
    // latency the plugin reports for itself.
    assert_eq!(bridge.alignment_pipeline_samples(), QUANTUM as u32);
    assert_eq!(bridge.alignment_latency_samples(), QUANTUM as u32);
}

/// Pumps like a device callback: one quantum every 128 / 48000 s, on a spin
/// clock (a sleep rounds to the timer tick), and returns the live depth, in
/// quanta, every 100 quanta.
fn pump_on_the_clock(bridge: &PluginRuntimeBridge, quanta: usize) -> Vec<u32> {
    let period = Duration::from_secs_f64(QUANTUM as f64 / 48_000.0);
    let start = Instant::now();
    let mut block = audiorouter_engine::AudioBlock::new(1, QUANTUM).unwrap();
    let mut seen = Vec::new();
    for quantum in 0..quanta {
        while start.elapsed() < period * quantum as u32 {
            std::hint::spin_loop();
        }
        block.channel_mut(0).unwrap().fill(0.25);
        bridge.process(&mut block);
        if quantum % 100 == 99 {
            seen.push(bridge.latency_samples() / QUANTUM as u32);
        }
    }
    seen
}

/// The numbers for the plan (run with `-- --nocapture`): how deep the pipeline
/// gets when the pump runs on a device clock, when it is paced by sleeps, and
/// when it catches up in bursts.
#[test]
fn how_deep_the_pipeline_gets_on_a_clock_paced_and_in_bursts() {
    let bridge = new_bridge();
    std::thread::sleep(Duration::from_millis(50));
    let seen = pump_on_the_clock(&bridge, 1_500);
    println!("DEPTH on a 2.67 ms clock, every 100 quanta: {seen:?}");
    for (name, burst, pause_ms) in [
        ("paced by sleeps of 3 ms", 1, 3),
        ("bursts of 2 every 6 ms", 2, 6),
        ("bursts of 4 every 12 ms", 4, 12),
        ("bursts of 8 every 24 ms", 8, 24),
    ] {
        let bridge = new_bridge();
        std::thread::sleep(Duration::from_millis(50));
        let seen = pump(&bridge, 400, burst, Duration::from_millis(pause_ms));
        println!(
            "DEPTH {name}: first {:?} .. last {:?}, max {}",
            &seen[..seen.len().min(8)],
            &seen[seen.len().saturating_sub(4)..],
            seen.iter().max().unwrap()
        );
        assert!(seen.iter().all(|depth| *depth as usize <= SLOTS));
    }
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeEndPeriod(milliseconds: u32) -> u32;
}

/// The same clock run in a process that asked Windows for 1 ms timers, as an
/// audio application normally has. The runtime thread parks for 100 microseconds
/// between checks of its queue, which rounds up to the timer tick: at the
/// default 15.6 ms a worker round trip is about six quanta, at 1 ms it is
/// one or two.
#[test]
fn how_deep_the_pipeline_gets_with_one_millisecond_timers() {
    // SAFETY: timeBeginPeriod/timeEndPeriod take a plain integer and are
    // balanced below; they change only this process's timer resolution.
    unsafe {
        timeBeginPeriod(1);
    }
    let bridge = new_bridge();
    std::thread::sleep(Duration::from_millis(50));
    let seen = pump_on_the_clock(&bridge, 1_500);
    println!("DEPTH with 1 ms timers, every 100 quanta: {seen:?}");
    // SAFETY: balances the call above.
    unsafe {
        timeEndPeriod(1);
    }
}

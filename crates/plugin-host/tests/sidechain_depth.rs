//! The side-chain bridge on a device that hands over 10 ms packets, through the
//! real worker process (review round 2, F42 follow-up).
//!
//! A 480-frame packet is passes of 4, 4, 4 and 3 quanta back to back. The
//! side-chain stage used to hold one quantum in flight, so only the first
//! quantum of each pass could be answered in time: 73% of the quanta were
//! silent on a 10 ms device. The stage now holds as many quanta as the pass
//! has, and the latency figure says so. The sample-exact schedules (late
//! pass, lost result, reset, pause) are the engine's `sidechain` tests; this
//! file proves the same behaviour with a worker process in the loop.
#![cfg(all(windows, feature = "test-fixtures"))]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use audiorouter_engine::{AudioBlock, RealtimePluginProcessor, RuntimeGeneration};
use audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge;
use audiorouter_plugin_host::{
    PeArchitecture, PluginFormat, PluginIdentity, SupervisedWorkerProcess, WorkerAudioBusLayout,
};

const QUANTUM: usize = 128;

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(milliseconds: u32) -> u32;
    fn timeEndPeriod(milliseconds: u32) -> u32;
}

/// The timer resolution the audio service thread sets while a route plays.
/// Without it a thread that polls every 100 us wakes once per 15.6 ms tick,
/// longer than a 10 ms packet; the product never runs a plugin without it.
struct OneMillisecondTimer;

impl OneMillisecondTimer {
    fn begin() -> Self {
        // SAFETY: a plain winmm call, balanced by `timeEndPeriod` on drop.
        unsafe { timeBeginPeriod(1) };
        Self
    }
}

impl Drop for OneMillisecondTimer {
    fn drop(&mut self) {
        // SAFETY: balances the `timeBeginPeriod(1)` in `begin`.
        unsafe { timeEndPeriod(1) };
    }
}

fn bridge(slots: usize, depth: usize) -> std::sync::Arc<SidechainRuntimeBridge> {
    try_bridge(slots, depth).expect("bridge")
}

fn try_bridge(
    slots: usize,
    depth: usize,
) -> Result<std::sync::Arc<SidechainRuntimeBridge>, audiorouter_plugin_host::WorkerLoopError> {
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "e".repeat(64),
        metadata: Default::default(),
    };
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let worker_path = std::env::var_os("CARGO_BIN_EXE_audiorouter_plugin_worker")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_audiorouter-plugin-worker"))
        .map(PathBuf::from)
        .expect("the worker binary");
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        worker_path,
        &identity,
        &layout,
        Instant::now(),
    )
    .expect("worker");
    SidechainRuntimeBridge::spawn_with_pipeline(
        worker,
        RuntimeGeneration::new(1),
        QUANTUM,
        slots,
        depth,
        Vec::new(),
    )
}

/// What each call heard, as the call number of the quantum played (1-based),
/// 0 for silence, over `passes` of 480-frame packets at the device's pace.
fn run_packets(bridge: &SidechainRuntimeBridge, passes: usize) -> Vec<usize> {
    let key = AudioBlock::new(1, QUANTUM).unwrap();
    let mut heard = Vec::new();
    let mut call = 0_usize;
    for pass in [4, 4, 4, 3].into_iter().cycle().take(passes) {
        for _ in 0..pass {
            call += 1;
            let mut main = AudioBlock::new(2, QUANTUM).unwrap();
            for channel in 0..2 {
                main.channel_mut(channel).unwrap().fill(call as f32);
            }
            bridge.process_with_sidechain(&mut main, Some(&key));
            heard.push(main.channel(0).unwrap()[0] as usize);
        }
        // The rest of the 10 ms packet: the worker answers meanwhile.
        std::thread::sleep(Duration::from_millis(10));
    }
    heard
}

fn silent_after(heard: &[usize], from: usize) -> usize {
    heard[from..].iter().filter(|heard| **heard == 0).count()
}

/// Whatever is played is the quantum made `depth` calls earlier, always.
fn assert_constant_delay(heard: &[usize], depth: usize) {
    for (index, heard) in heard.iter().enumerate() {
        let call = index + 1;
        assert!(
            *heard == 0 || *heard == call - depth,
            "call {call} played quantum {heard}, wanted {}",
            call - depth
        );
    }
}

/// The defect, through the real worker: with one quantum in flight most of a
/// 10 ms packet is silent. The figure is the engine's own 73%.
#[test]
fn a_one_quantum_stage_is_silent_for_most_of_a_ten_millisecond_packet() {
    let _timer = OneMillisecondTimer::begin();
    let bridge = bridge(8, 1);
    std::thread::sleep(Duration::from_millis(100));
    let heard = run_packets(&bridge, 60);
    let silent = silent_after(&heard, 1);
    eprintln!("depth 1: {silent} of {} quanta silent", heard.len());
    assert!(
        silent * 100 / heard.len() >= 60,
        "{silent} of {} quanta silent",
        heard.len()
    );
    assert_constant_delay(&heard, 1);
}

#[test]
fn a_four_quantum_stage_plays_every_quantum_of_a_ten_millisecond_packet() {
    let _timer = OneMillisecondTimer::begin();
    // The worker is a process on a shared machine, so one attempt can lose a
    // pass to a descheduled thread. The stage holds when a clean attempt
    // loses at most 1% (two of 225), within three attempts; a stage that is
    // persistently silent or has another delay fails every attempt.
    let mut last = String::new();
    for attempt in 1..=3 {
        let bridge = bridge(8, 4);
        assert_eq!(bridge.pipeline_depth_quanta(), 4);
        // The figure the route is lined up by says what the stage really adds.
        assert_eq!(
            bridge.latency_samples(),
            bridge.reported_latency_samples() + 4 * QUANTUM as u32
        );
        std::thread::sleep(Duration::from_millis(100));
        let heard = run_packets(&bridge, 60);
        assert_eq!(heard.len(), 60 * 15 / 4);
        // The first four quanta have nothing to play yet.
        assert!(heard[..4].iter().all(|heard| *heard == 0));
        assert_constant_delay(&heard, 4);
        let silent = silent_after(&heard, 4);
        eprintln!(
            "depth 4, attempt {attempt}: {silent} of {} quanta silent",
            heard.len()
        );
        if silent * 100 <= heard.len() {
            return;
        }
        last = format!("{silent} of {} quanta silent after warm-up", heard.len());
    }
    panic!("no attempt held within 1%: {last}");
}

#[test]
fn a_stage_with_no_room_for_its_depth_is_refused() {
    // Room for a pass of the depth and one more, no less.
    assert!(try_bridge(5, 4).is_ok());
    assert!(try_bridge(4, 4).is_err());
    assert!(try_bridge(8, 0).is_err());
    assert!(try_bridge(16, 13).is_err());
    assert!(try_bridge(17, 4).is_err());
}

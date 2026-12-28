#[cfg(windows)]
use audiorouter_plugin_host::inspect_binary;
#[cfg(feature = "test-fixtures")]
use audiorouter_plugin_host::stage_engine_worker_result;
#[cfg(all(windows, feature = "test-fixtures"))]
use audiorouter_plugin_host::vst2::Vst2EditorThread;
#[cfg(feature = "test-fixtures")]
use audiorouter_plugin_host::ParameterEvent;
#[cfg(feature = "test-fixtures")]
use audiorouter_plugin_host::SupervisedBusWorkerLoop;
#[cfg(all(windows, feature = "test-fixtures"))]
use audiorouter_plugin_host::WorkerProcessError;
use audiorouter_plugin_host::{
    decode_worker_message, encode_worker_message, worker_clock_tick,
    EditorParentAuthorizationIssuer, PeArchitecture, PluginFormat, PluginIdentity,
    PluginStateAsset, SharedAudioLayout, SharedAudioTransport, SupervisedWorkerProcess,
    WorkerFrame, WorkerLatency, WorkerMessage, WorkerProcess,
};
#[cfg(feature = "test-fixtures")]
use audiorouter_plugin_host::{WorkerAudioBusLayout, WorkerBusSession};
#[cfg(feature = "test-fixtures")]
use audiorouter_plugin_host::{MAX_WORKER_SAMPLE_RATE_HZ, MIN_WORKER_SAMPLE_RATE_HZ};
#[cfg(feature = "test-fixtures")]
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
#[cfg(feature = "test-fixtures")]
use std::process::{Command, Stdio};
#[cfg(feature = "test-fixtures")]
use std::sync::Arc;
#[cfg(feature = "test-fixtures")]
use std::time::Duration;
use std::time::Instant;

#[cfg(all(windows, feature = "test-fixtures"))]
#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        extended_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: *mut std::ffi::c_void,
        menu: *mut std::ffi::c_void,
        instance: *mut std::ffi::c_void,
        parameter: *mut std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
    fn DestroyWindow(window: *mut std::ffi::c_void) -> i32;
}

#[cfg(feature = "test-fixtures")]
fn fixture_worker_path() -> String {
    std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
        let test_exe = std::env::current_exe().expect("integration test path");
        test_exe
            .parent()
            .and_then(|deps| deps.parent())
            .expect("Cargo target directory")
            .join(if cfg!(windows) {
                "audiorouter-plugin-worker.exe"
            } else {
                "audiorouter-plugin-worker"
            })
            .to_string_lossy()
            .into_owned()
    })
}

#[test]
fn disposable_worker_process_round_trips_control_and_audio_frames() {
    let hash = "d".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let mut worker = WorkerProcess::spawn(worker_path, &hash, 2).expect("spawn worker client");
    assert!(worker.describe_parameters().unwrap().is_empty());
    let authorization = EditorParentAuthorizationIssuer::from_key([7; 32])
        .issue(1, std::process::id())
        .unwrap();
    assert!(matches!(
        worker.open_editor(&authorization),
        Err(audiorouter_plugin_host::WorkerProcessError::UnsupportedFeature(
            code
        )) if code == "editorUnavailable"
    ));
    let deadline = worker_clock_tick().saturating_add(10_000);
    let frame = WorkerFrame::new(1, deadline, 2, vec![0.25, -0.25, 0.0, 0.1]).unwrap();
    assert_eq!(worker.process(frame.clone(), Vec::new()).unwrap(), frame);
    let latency = WorkerLatency::new(240, 48_000).unwrap();
    assert_eq!(worker.report_latency(latency).unwrap(), latency);
    let asset = PluginStateAsset::new(3, vec![1, 2, 3, 4]).unwrap();
    assert!(matches!(
        worker.restore_state_for_version(asset.clone(), 2),
        Err(audiorouter_plugin_host::WorkerProcessError::State(
            audiorouter_plugin_host::StateError::VersionMismatch
        ))
    ));
    worker.restore_state(asset.clone()).unwrap();
    assert_eq!(worker.save_state().unwrap(), asset);
    assert!(worker.shutdown().unwrap().success());

    // Keep the generic framing helpers exercised in this process-level test.
    let encoded = encode_worker_message(&WorkerMessage::Ready).unwrap();
    assert_eq!(
        decode_worker_message(&encoded).unwrap(),
        WorkerMessage::Ready
    );
}

#[cfg(feature = "test-fixtures")]
#[test]
fn plugin_initialization_has_a_longer_deadline_than_audio_exchange() {
    let started = Instant::now();
    let worker =
        WorkerProcess::spawn_fixture(fixture_worker_path(), &"d".repeat(64), 1, "slow-load")
            .unwrap();
    assert!(started.elapsed() >= Duration::from_secs(6));
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn a_declined_state_save_keeps_a_healthy_worker_processing() {
    let mut worker =
        WorkerProcess::spawn_fixture(fixture_worker_path(), &"d".repeat(64), 1, "state-refused")
            .unwrap();
    assert!(matches!(
        worker.save_state(),
        Err(audiorouter_plugin_host::WorkerProcessError::UnsupportedFeature(_))
    ));
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        1,
        vec![0.25; 128],
    )
    .unwrap();
    assert_eq!(worker.process(frame.clone(), vec![]).unwrap(), frame);
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
fn chain_fixture(name: &str) -> audiorouter_plugin_host::WorkerChainPlugin {
    let root = PathBuf::from(
        std::env::var_os("AUDIOROUTER_VST2_CHAIN_FIXTURES").expect("chain fixture directory"),
    );
    let path = root.join(name);
    let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
    audiorouter_plugin_host::WorkerChainPlugin {
        path,
        sha256: identity.sha256,
        configured_roots: vec![root],
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires repository VST2 state, legacy, crash, hang and nonfinite DLL fixtures"]
fn shared_vst2_chain_routes_parameters_and_individual_state() {
    let plugins = vec![
        chain_fixture("audiorouter-vst2-state-fixture.dll"),
        chain_fixture("audiorouter-vst2-legacy-main-fixture.dll"),
    ];
    let mut worker = SupervisedWorkerProcess::spawn_verified_chain(
        fixture_worker_path(),
        &plugins,
        1,
        48_000,
        Instant::now(),
    )
    .unwrap();
    // Each DLL's state is independent. Processing both in one frame incurs
    // no intermediate pipeline and applies member-specific parameter events.
    let frame = WorkerFrame::new(1, worker_clock_tick() + 10_000, 1, vec![0.8; 128]).unwrap();
    let result = worker
        .process_chain(
            frame,
            vec![
                vec![ParameterEvent {
                    parameter_id: 0,
                    normalized_value: 0.25,
                    sample_offset: 0,
                }],
                vec![ParameterEvent {
                    parameter_id: 0,
                    normalized_value: 0.75,
                    sample_offset: 0,
                }],
            ],
            Instant::now(),
        )
        .unwrap();
    assert!(result
        .samples
        .iter()
        .all(|value| (*value - 0.15).abs() < 1e-6));
    worker.select_instance(0, Instant::now()).unwrap();
    let first = worker.save_state(Instant::now()).unwrap();
    worker.select_instance(1, Instant::now()).unwrap();
    let second = worker.save_state(Instant::now()).unwrap();
    assert_ne!(first.bytes, second.bytes);
    worker.restore_state(first.clone(), Instant::now()).unwrap();
    assert_eq!(worker.save_state(Instant::now()).unwrap(), first);
    worker.select_instance(0, Instant::now()).unwrap();
    assert_eq!(worker.save_state(Instant::now()).unwrap(), first);
    worker.select_instance(1, Instant::now()).unwrap();
    worker.restore_state(second, Instant::now()).unwrap();
    let result = worker
        .process_chain(
            WorkerFrame::new(2, worker_clock_tick() + 10_000, 1, vec![0.8; 128]).unwrap(),
            vec![vec![], vec![]],
            Instant::now(),
        )
        .unwrap();
    assert!(result
        .samples
        .iter()
        .all(|value| (*value - 0.15).abs() < 1e-6));
    worker.shutdown().unwrap();

    // Published graph handles share one bounded queue; later stages cannot
    // double-process or count its delay again, and retain the owner lifetime.
    let worker = SupervisedWorkerProcess::spawn_verified_chain(
        fixture_worker_path(),
        &plugins,
        1,
        48_000,
        Instant::now(),
    )
    .unwrap();
    let mut bridges =
        audiorouter_plugin_host::PluginRuntimeBridge::start_chain(worker, 1, 128, 8, 2).unwrap();
    use audiorouter_engine::RealtimePluginProcessor;
    bridges[0]
        .set_parameters(vec![ParameterEvent {
            parameter_id: 0,
            normalized_value: 0.25,
            sample_offset: 0,
        }])
        .unwrap();
    bridges[1]
        .set_parameters(vec![ParameterEvent {
            parameter_id: 0,
            normalized_value: 0.75,
            sample_offset: 0,
        }])
        .unwrap();
    let mut block = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
    let until = Instant::now() + Duration::from_secs(2);
    let mut heard = false;
    while Instant::now() < until {
        block.copy_from_interleaved(&vec![0.8; 128]).unwrap();
        bridges[0].process(&mut block);
        bridges[1].process(&mut block);
        let mut output = vec![0.0; 128];
        block.copy_to_interleaved(&mut output).unwrap();
        if output.iter().all(|sample| (*sample - 0.15).abs() < 1e-6) {
            heard = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(heard, "shared bridge delivered the sequential result");
    assert!(bridges[0].shares_worker_with(&bridges[1]));
    for (active, expected) in [
        ([false, true], 0.6),
        ([true, false], 0.2),
        ([false, false], 0.8),
        ([true, true], 0.15),
    ] {
        for (bridge, enabled) in bridges.iter().zip(active) {
            bridge.set_processing_active(enabled);
        }
        let until = Instant::now() + Duration::from_secs(2);
        let mut consecutive = 0;
        while Instant::now() < until && consecutive < 4 {
            block.channel_mut(0).unwrap().fill(0.8);
            bridges[0].process(&mut block);
            bridges[1].process(&mut block);
            if block
                .channel(0)
                .unwrap()
                .iter()
                .all(|sample| (*sample - expected).abs() < 1e-6)
            {
                consecutive += 1;
            } else {
                consecutive = 0;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        assert_eq!(
            consecutive, 4,
            "active mask {active:?} must deliver {expected}"
        );
        assert!(bridges[0].shares_worker_with(&bridges[1]));
        assert!(bridges.iter().all(|bridge| !bridge.failed()));
    }
    assert_eq!(bridges[1].latency_samples(), 0);
    assert!(bridges[0].latency_samples() <= 8 * 128);
    let first = bridges[0].save_state().unwrap();
    let second = bridges[1].save_state().unwrap();
    assert_ne!(first.bytes, second.bytes);
    bridges.remove(0);
    assert!(!bridges[0].failed());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires repository VST2 crash/hang/nonfinite DLL fixtures"]
fn shared_vst2_chain_fault_silences_all_members_and_preserves_other_workers() {
    use audiorouter_engine::{PluginWorkerState, RealtimePluginProcessor};
    let good = chain_fixture("audiorouter-vst2-state-fixture.dll");
    for name in [
        "audiorouter-vst2-crash-fixture.dll",
        "audiorouter-vst2-hang-fixture.dll",
        "audiorouter-vst2-nonfinite-fixture.dll",
    ] {
        let identity = inspect_binary(&good.path, &good.configured_roots).unwrap();
        let mut independent = SupervisedWorkerProcess::spawn_verified(
            fixture_worker_path(),
            &identity,
            &good.configured_roots,
            1,
            Instant::now(),
        )
        .unwrap();
        let bad = chain_fixture(name);
        let worker = SupervisedWorkerProcess::spawn_verified_chain(
            fixture_worker_path(),
            &[good.clone(), bad],
            1,
            48_000,
            Instant::now(),
        )
        .unwrap();
        let bridges =
            audiorouter_plugin_host::PluginRuntimeBridge::start_chain(worker, 1, 128, 8, 2)
                .unwrap();
        let mut block = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
        block.copy_from_interleaved(&vec![0.5; 128]).unwrap();
        let before = Instant::now();
        bridges[0].process(&mut block);
        bridges[1].process(&mut block);
        assert!(
            before.elapsed() < Duration::from_millis(100),
            "callback must not await hung member"
        );
        let until = Instant::now() + Duration::from_secs(7);
        while !bridges[0].failed() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        for bridge in &bridges {
            assert!(
                bridge.failed(),
                "{name}: all members latch the shared fault"
            );
            assert_eq!(bridge.health().state, PluginWorkerState::Failed);
            block.copy_from_interleaved(&vec![0.5; 128]).unwrap();
            bridge.process(&mut block);
            let mut output = vec![1.0; 128];
            block.copy_to_interleaved(&mut output).unwrap();
            assert!(output.iter().all(|value| *value == 0.0));
            assert!(!bridge.reset());
        }
        let result = independent
            .process(
                WorkerFrame::new(1, worker_clock_tick() + 10_000, 1, vec![0.8; 128]).unwrap(),
                vec![],
                Instant::now(),
            )
            .unwrap();
        assert!(result
            .samples
            .iter()
            .all(|value| (*value - 0.4).abs() < 1e-6));
        independent.shutdown().unwrap();
    }
    // Every fingerprint is checked, not just the chain head.
    let mut changed = chain_fixture("audiorouter-vst2-legacy-main-fixture.dll");
    changed.sha256 = "0".repeat(64);
    assert!(SupervisedWorkerProcess::spawn_verified_chain(
        fixture_worker_path(),
        &[good, changed],
        1,
        48_000,
        Instant::now()
    )
    .is_err());
}

/// Two unity-gain VST2 plugins in one shared chain pass a microphone through
/// unchanged, as two unlicensed plugins would. The chain is watched as one
/// unit: it is silenced when any member is on a protected path, Retry keeps
/// it silent, and lifting the policy on every member lets audio through
/// (review 2026-11-01, P2-1; before the fix no watch ran for chains).
#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires repository VST2 state DLL fixtures"]
fn shared_vst2_chain_is_silenced_when_it_passes_protected_audio_through() {
    use audiorouter_engine::RealtimePluginProcessor;
    let plugins = vec![
        chain_fixture("audiorouter-vst2-state-fixture.dll"),
        chain_fixture("audiorouter-vst2-state-fixture.dll"),
    ];
    let worker = SupervisedWorkerProcess::spawn_verified_chain(
        fixture_worker_path(),
        &plugins,
        1,
        48_000,
        Instant::now(),
    )
    .unwrap();
    let bridges =
        audiorouter_plugin_host::PluginRuntimeBridge::start_chain(worker, 1, 128, 8, 2).unwrap();
    for bridge in &bridges {
        bridge
            .set_parameters(vec![ParameterEvent {
                parameter_id: 0,
                normalized_value: 1.0,
                sample_offset: 0,
            }])
            .unwrap();
    }
    // Only the second member is guarded; the whole chain is silenced.
    bridges[1].set_silence_if_unchanged(true);
    let mut block = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
    let mut pump = |count: usize| -> Vec<Vec<f32>> {
        (0..count)
            .map(|_| {
                block.copy_from_interleaved(&vec![0.5; 128]).unwrap();
                bridges[0].process(&mut block);
                bridges[1].process(&mut block);
                let mut output = vec![0.0; 128];
                block.copy_to_interleaved(&mut output).unwrap();
                std::thread::sleep(Duration::from_micros(500));
                output
            })
            .collect()
    };
    let until = Instant::now() + Duration::from_secs(10);
    while !bridges[0].silenced_for_unchanged_audio() && Instant::now() < until {
        pump(1);
    }
    assert!(bridges.iter().all(|bridge| bridge.passes_audio_unchanged()));
    assert!(bridges
        .iter()
        .all(|bridge| bridge.silenced_for_unchanged_audio()));
    pump(16);
    assert!(pump(64).iter().flatten().all(|sample| *sample == 0.0));
    assert!(!bridges[0].resume_after_unchanged());
    // Lifting the policy on one member is not enough while another asks.
    bridges[0].set_silence_if_unchanged(true);
    bridges[1].set_silence_if_unchanged(false);
    assert!(bridges[0].silenced_for_unchanged_audio());
    bridges[0].set_silence_if_unchanged(false);
    assert!(!bridges[0].silenced_for_unchanged_audio());
    assert!(
        pump(64)
            .iter()
            .any(|quantum| quantum.iter().all(|sample| (*sample - 0.5).abs() < 1e-6)),
        "the unchanged audio must play again"
    );
    assert!(bridges.iter().all(|bridge| !bridge.failed()));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn multi_bus_fixture_worker_negotiates_and_echoes_a_complete_bus_set() {
    let hash = "e".repeat(64);
    let mut child = Command::new(fixture_worker_path())
        .args([
            "--plugin-sha256",
            &hash,
            "--channels",
            "2",
            "--input-buses",
            "2,1",
            "--output-buses",
            "2,1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn multi-bus fixture worker");
    let stdin = child.stdin.take().expect("multi-bus worker stdin");
    let stdout = child.stdout.take().expect("multi-bus worker stdout");
    let mut writer = BufWriter::new(stdin);
    let mut reader = BufReader::new(stdout);

    let hello = audiorouter_plugin_host::read_worker_message(&mut reader).unwrap();
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let mut session = WorkerBusSession::new(&hash, layout.clone()).unwrap();
    assert_eq!(
        hello,
        WorkerMessage::HelloBuses {
            protocol_version: audiorouter_plugin_host::WORKER_PROTOCOL_VERSION,
            plugin_sha256: hash.clone(),
            layout: layout.clone(),
        }
    );
    session.accept(&hello, 0).unwrap();
    audiorouter_plugin_host::write_worker_message(&mut writer, &WorkerMessage::Ready).unwrap();
    session.accept(&WorkerMessage::Ready, 0).unwrap();

    let deadline = worker_clock_tick().saturating_add(10_000);
    let frames = layout
        .input_frames(vec![
            WorkerFrame::new(7, deadline, 2, vec![0.1, 0.2, 0.3, 0.4]).unwrap(),
            WorkerFrame::new(7, deadline, 1, vec![0.5, 0.6]).unwrap(),
        ])
        .unwrap();
    let request = WorkerMessage::ProcessBuses {
        layout: layout.clone(),
        frames: frames.frames().to_vec(),
        parameters: Vec::new(),
    };
    session.accept(&request, 0).unwrap();
    audiorouter_plugin_host::write_worker_message(&mut writer, &request).unwrap();
    let response = audiorouter_plugin_host::read_worker_message(&mut reader).unwrap();
    assert_eq!(
        response,
        WorkerMessage::ProcessedBuses {
            layout: layout.clone(),
            frames: frames.frames().to_vec(),
        }
    );
    let processed = session.accept_result(&response).unwrap();
    assert_eq!(processed.frames(), frames.frames());
    audiorouter_plugin_host::write_worker_message(&mut writer, &WorkerMessage::Shutdown).unwrap();
    drop(writer);
    assert!(child.wait().unwrap().success());

    let expired_hash = "f".repeat(64);
    let mut expired_child = Command::new(fixture_worker_path())
        .args([
            "--plugin-sha256",
            &expired_hash,
            "--channels",
            "2",
            "--input-buses",
            "2,1",
            "--output-buses",
            "2,1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn expired multi-bus fixture worker");
    let expired_stdin = expired_child.stdin.take().expect("expired worker stdin");
    let expired_stdout = expired_child.stdout.take().expect("expired worker stdout");
    let mut expired_writer = BufWriter::new(expired_stdin);
    let mut expired_reader = BufReader::new(expired_stdout);
    assert!(matches!(
        audiorouter_plugin_host::read_worker_message(&mut expired_reader).unwrap(),
        WorkerMessage::HelloBuses { .. }
    ));
    audiorouter_plugin_host::write_worker_message(&mut expired_writer, &WorkerMessage::Ready)
        .unwrap();
    let expired_layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let expired_frames = expired_layout
        .input_frames(vec![
            WorkerFrame::new(1, 0, 2, vec![0.0, 0.0]).unwrap(),
            WorkerFrame::new(1, 0, 1, vec![0.0]).unwrap(),
        ])
        .unwrap();
    audiorouter_plugin_host::write_worker_message(
        &mut expired_writer,
        &WorkerMessage::ProcessBuses {
            layout: expired_layout,
            frames: expired_frames.frames().to_vec(),
            parameters: Vec::new(),
        },
    )
    .unwrap();
    assert!(matches!(
        audiorouter_plugin_host::read_worker_message(&mut expired_reader).unwrap(),
        WorkerMessage::Failure { code } if code.starts_with("multiBusIdentity:")
    ));
    drop(expired_writer);
    assert!(!expired_child.wait().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn typed_multi_bus_worker_process_client_round_trips_buses() {
    let hash = "b".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let mut worker = WorkerProcess::spawn_multi_bus_fixture(fixture_worker_path(), &hash, &layout)
        .expect("spawn typed multi-bus worker client");
    let deadline = worker_clock_tick().saturating_add(10_000);
    let frames = layout
        .input_frames(vec![
            WorkerFrame::new(11, deadline, 2, vec![0.1, 0.2]).unwrap(),
            WorkerFrame::new(11, deadline, 1, vec![0.3]).unwrap(),
        ])
        .unwrap();
    let processed = worker
        .process_buses(
            frames.clone(),
            vec![ParameterEvent::new(7, 0.5, 0).unwrap()],
        )
        .expect("round trip typed multi-bus quantum");
    assert_eq!(processed.frames(), frames.frames());
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_multi_bus_result_stages_into_engine_generation() {
    let hash = "e".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let started = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &layout,
        started,
    )
    .expect("spawn supervised multi-bus worker");
    let deadline = worker_clock_tick().saturating_add(10_000);
    let input = layout
        .input_frames(vec![
            WorkerFrame::new(31, deadline, 2, vec![0.1, 0.2]).unwrap(),
            WorkerFrame::new(31, deadline, 1, vec![0.3]).unwrap(),
        ])
        .unwrap();
    let output = worker
        .process_buses(input, Vec::new(), started)
        .expect("supervised multi-bus result");

    let mut storage = [
        audiorouter_engine::AudioBlock::new(2, 1).unwrap(),
        audiorouter_engine::AudioBlock::new(1, 1).unwrap(),
    ];
    let mut references = [None, None];
    let result = stage_engine_worker_result(&output, &mut storage, &mut references).unwrap();
    let generation = audiorouter_engine::RuntimeBusGeneration::prepare(
        audiorouter_engine::RuntimeGeneration::new(9),
        audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2, 1]).unwrap(),
    )
    .unwrap();
    let mut main = audiorouter_engine::AudioBlock::new(2, 1).unwrap();
    let mut sidechain = audiorouter_engine::AudioBlock::new(1, 1).unwrap();
    let mut destinations = [&mut main, &mut sidechain];
    assert_eq!(
        generation
            .accept_worker_result(result.identity(), &result, &mut destinations)
            .unwrap(),
        audiorouter_engine::RuntimeBusProcessOutcome::Processed
    );
    assert_eq!(result.identity().sequence, 31);
    assert_eq!(main.channel(0).unwrap(), &[0.1]);
    assert_eq!(sidechain.channel(0).unwrap(), &[0.3]);
    let _ = worker.shutdown();
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_bus_worker_loop_bridges_bounded_scheduler_without_callback_waits() {
    let hash = "a".repeat(64);
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            1,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &worker_layout,
        Instant::now(),
    )
    .expect("spawn supervised loop worker");
    let loop_owner = SupervisedBusWorkerLoop::spawn(worker, Arc::clone(&scheduler)).unwrap();
    let generation = audiorouter_engine::RuntimeGeneration::new(12);
    let quantum = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        42,
        worker_clock_tick().saturating_add(10_000),
        4,
    )
    .unwrap();
    let mut main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    main.channel_mut(0).unwrap().fill(0.25);
    main.channel_mut(1).unwrap().fill(-0.25);
    let sidechain = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
    let inputs = [&main, &sidechain];
    scheduler
        .try_submit_inputs(generation, quantum, &inputs)
        .expect("submit callback-owned input quantum");

    for _ in 0..200 {
        if scheduler.output_ready() != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!loop_owner.has_failed());
    let mut output = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    let mut destinations = [&mut output];
    assert_eq!(
        scheduler
            .try_publish_output(generation, quantum, &mut destinations)
            .unwrap(),
        audiorouter_engine::RuntimeBusProcessOutcome::Processed
    );
    assert_eq!(output.channel(0).unwrap(), &[0.25; 4]);
    exercise_sidechain_stage(Arc::clone(&scheduler), generation, &mut main, &sidechain);
    assert!(loop_owner.stop());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_bus_loop_silences_protected_unchanged_audio_until_resume() {
    let hash = "b".repeat(64);
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            8,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &worker_layout,
        Instant::now(),
    )
    .expect("spawn supervised loop worker");
    // A zero rate makes the unchanged window one quantum, so a single loud
    // unchanged quantum is enough to latch the protected-path silence.
    let loop_owner = SupervisedBusWorkerLoop::spawn_with_restart_policy_and_rate(
        worker,
        Arc::clone(&scheduler),
        Vec::new(),
        0,
        0,
        0,
    )
    .unwrap();
    loop_owner.set_silence_if_unchanged(true);
    let generation = audiorouter_engine::RuntimeGeneration::new(13);

    let identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        4,
    )
    .unwrap();
    let mut main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    main.channel_mut(0).unwrap().fill(0.25);
    main.channel_mut(1).unwrap().fill(-0.25);
    let sidechain = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
    scheduler
        .try_submit_inputs(generation, identity, &[&main, &sidechain])
        .unwrap();
    for _ in 0..500 {
        if scheduler.output_ready() != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut output = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    let mut destinations = [&mut output];
    scheduler
        .try_publish_output(generation, identity, &mut destinations)
        .unwrap();
    // The fixture passes the loud main input through unchanged, so the
    // protected path must latch a silence on that same quantum.
    assert!(loop_owner.passes_audio_unchanged());
    assert!(loop_owner.silenced_for_unchanged_audio());
    assert!(output
        .channel(0)
        .unwrap()
        .iter()
        .all(|sample| *sample == 0.0));
    assert!(
        !loop_owner.resume_after_unchanged(),
        "a plugin still passing audio unchanged must stay silenced"
    );
    assert!(loop_owner.stop());
}

#[cfg(feature = "test-fixtures")]
fn exercise_sidechain_stage(
    scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
    generation: audiorouter_engine::RuntimeGeneration,
    main: &mut audiorouter_engine::AudioBlock,
    sidechain: &audiorouter_engine::AudioBlock,
) {
    let stage =
        audiorouter_engine::sidechain::SidechainStage::new(Arc::clone(&scheduler), generation, 4)
            .unwrap();
    main.channel_mut(0).unwrap().fill(0.1);
    main.channel_mut(1).unwrap().fill(-0.1);
    let first = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        100,
        worker_clock_tick().saturating_add(10_000),
        4,
    )
    .unwrap();
    stage.process(first, main, None);
    assert_eq!(main.channel(0).unwrap(), &[0.0; 4]);
    for _ in 0..500 {
        if scheduler.output_ready() != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    main.channel_mut(0).unwrap().fill(0.1);
    let second = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        101,
        worker_clock_tick().saturating_add(10_000),
        4,
    )
    .unwrap();
    stage.process(second, main, Some(sidechain));
    assert!(main
        .channel(0)
        .unwrap()
        .iter()
        .all(|sample| sample.is_finite()));
    assert!(main
        .channel(0)
        .unwrap()
        .iter()
        .any(|sample| sample.abs() > 0.0));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_bus_worker_loop_rejects_an_unbounded_restart_policy() {
    let hash = "c".repeat(64);
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            1,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &worker_layout,
        Instant::now(),
    )
    .unwrap();
    assert!(matches!(
        SupervisedBusWorkerLoop::spawn_with_restart_policy(
            worker,
            scheduler,
            Vec::new(),
            audiorouter_plugin_host::MAX_AUTOMATIC_WORKER_RESTARTS + 1,
        ),
        Err(audiorouter_plugin_host::WorkerLoopError::InvalidRestartPolicy)
    ));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_bus_worker_loop_keeps_repeated_quanta_bounded() {
    let hash = "d".repeat(64);
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            2,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &worker_layout,
        Instant::now(),
    )
    .unwrap();
    let loop_owner = SupervisedBusWorkerLoop::spawn(worker, Arc::clone(&scheduler)).unwrap();
    let generation = audiorouter_engine::RuntimeGeneration::new(15);
    let mut main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    main.channel_mut(0).unwrap().fill(0.125);
    main.channel_mut(1).unwrap().fill(-0.125);
    let sidechain = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
    let mut maximum_elapsed = Duration::ZERO;
    for sequence in 1..=16_384 {
        let identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
            sequence,
            worker_clock_tick().saturating_add(10_000),
            4,
        )
        .unwrap();
        let started = Instant::now();
        scheduler
            .try_submit_inputs(generation, identity, &[&main, &sidechain])
            .expect("submit repeated bounded quantum");
        // Wake the loop as the callback does, and wait for its answer without
        // a timer: `sleep(1 ms)` waits a whole Windows tick (15.6 ms at the
        // default resolution), which made this test take four minutes.
        loop_owner.wake();
        let waiting = Instant::now();
        while scheduler.output_ready() == 0 && waiting.elapsed() < Duration::from_millis(500) {
            std::thread::yield_now();
        }
        maximum_elapsed = maximum_elapsed.max(started.elapsed());
        let mut output = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
        let mut destinations = [&mut output];
        assert_eq!(
            scheduler
                .try_publish_output(generation, identity, &mut destinations)
                .unwrap(),
            audiorouter_engine::RuntimeBusProcessOutcome::Processed
        );
        assert!(output
            .channel(0)
            .unwrap()
            .iter()
            .chain(output.channel(1).unwrap().iter())
            .all(|sample| sample.is_finite()));
    }
    assert!(!loop_owner.has_failed());
    assert!(maximum_elapsed < Duration::from_millis(100));
    assert!(loop_owner.stop());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_bus_worker_loop_silences_after_a_bounded_worker_failure() {
    let hash = "b".repeat(64);
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("hang.vst3"),
        binary_path: PathBuf::from("hang.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            1,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture_mode(
        fixture_worker_path(),
        &identity,
        &worker_layout,
        Some("hang"),
        Instant::now(),
    )
    .expect("spawn hanging supervised loop worker");
    let loop_owner = SupervisedBusWorkerLoop::spawn_with_restart_policy(
        worker,
        Arc::clone(&scheduler),
        Vec::new(),
        2,
    )
    .unwrap();
    let generation = audiorouter_engine::RuntimeGeneration::new(14);
    let main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    let sidechain = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
    let mut identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        8,
        worker_clock_tick().saturating_add(100),
        4,
    )
    .unwrap();
    for sequence in 8..=10 {
        identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
            sequence,
            worker_clock_tick().saturating_add(100),
            4,
        )
        .unwrap();
        scheduler
            .try_submit_inputs(generation, identity, &[&main, &sidechain])
            .expect("submit hanging worker quantum");
        for _ in 0..500 {
            if scheduler.input_ready() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for _ in 0..1_000 {
        if loop_owner.has_failed() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(loop_owner.has_failed());
    assert!(loop_owner.is_quarantined());
    let mut output = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    output.channel_mut(0).unwrap().fill(1.0);
    output.channel_mut(1).unwrap().fill(1.0);
    let mut destinations = [&mut output];
    assert_eq!(
        scheduler
            .try_publish_output(generation, identity, &mut destinations)
            .unwrap(),
        audiorouter_engine::RuntimeBusProcessOutcome::SilencedWorkerResult
    );
    assert!(output
        .channel(0)
        .unwrap()
        .iter()
        .all(|sample| *sample == 0.0));
    assert!(loop_owner.stop());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn typed_multi_bus_worker_preserves_main_output_for_asymmetric_layout() {
    let hash = "f".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2, 2], &[2]).unwrap();
    let mut worker = WorkerProcess::spawn_multi_bus_fixture(fixture_worker_path(), &hash, &layout)
        .expect("spawn asymmetric multi-bus worker client");
    let deadline = worker_clock_tick().saturating_add(10_000);
    let frames = layout
        .input_frames(vec![
            WorkerFrame::new(32, deadline, 2, vec![0.1, 0.2]).unwrap(),
            WorkerFrame::new(32, deadline, 2, vec![0.7, 0.8]).unwrap(),
        ])
        .unwrap();
    let processed = worker
        .process_buses(frames, Vec::new())
        .expect("process asymmetric multi-bus quantum");
    assert_eq!(processed.frames().len(), 1);
    assert_eq!(processed.frames()[0].samples, vec![0.1, 0.2]);
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn multi_bus_worker_rejects_undeclared_input_for_output_bus() {
    let hash = "7".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2], &[2, 1]).unwrap();
    let error = match WorkerProcess::spawn_multi_bus_fixture(fixture_worker_path(), &hash, &layout)
    {
        Ok(_) => panic!("worker must reject an output bus without a source input"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        audiorouter_plugin_host::WorkerProcessError::Message(_)
            | audiorouter_plugin_host::WorkerProcessError::Protocol(_)
            | audiorouter_plugin_host::WorkerProcessError::Spawn(_)
    ));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn typed_multi_bus_worker_client_bounds_a_missing_result() {
    let hash = "a".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let mut worker = WorkerProcess::spawn_multi_bus_fixture_mode(
        fixture_worker_path(),
        &hash,
        &layout,
        Some("hang"),
    )
    .expect("spawn hanging multi-bus worker fixture");
    let deadline = worker_clock_tick().saturating_add(100);
    let frames = layout
        .input_frames(vec![
            WorkerFrame::new(12, deadline, 2, vec![0.1, 0.2]).unwrap(),
            WorkerFrame::new(12, deadline, 1, vec![0.3]).unwrap(),
        ])
        .unwrap();
    let started = Instant::now();
    assert!(worker.process_buses(frames, Vec::new()).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(worker);
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_multi_bus_worker_restarts_with_same_layout_and_ledger() {
    let hash = "c".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &layout,
        start,
    )
    .expect("spawn supervised multi-bus worker");
    let deadline = worker_clock_tick().saturating_add(10_000);
    let frames = layout
        .input_frames(vec![
            WorkerFrame::new(21, deadline, 2, vec![0.1, 0.2]).unwrap(),
            WorkerFrame::new(21, deadline, 1, vec![0.3]).unwrap(),
        ])
        .unwrap();
    assert_eq!(
        worker
            .process_buses(frames.clone(), Vec::new(), start)
            .unwrap()
            .frames(),
        frames.frames()
    );
    assert_eq!(
        worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut replacement = worker
        .restart(start)
        .expect("restart supervised multi-bus worker");
    assert_eq!(replacement.failure_diagnostic().unwrap().failure_count, 1);
    assert_eq!(
        replacement
            .process_buses(frames, Vec::new(), start)
            .unwrap()
            .sequence(),
        21
    );
    assert!(replacement.shutdown().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_multi_bus_worker_fails_closed_on_expired_quantum() {
    let hash = "d".repeat(64);
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let now = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_multi_bus_fixture(
        fixture_worker_path(),
        &identity,
        &layout,
        now,
    )
    .expect("spawn supervised expired multi-bus worker");
    let expired = layout
        .input_frames(vec![
            WorkerFrame::new(1, 0, 2, vec![0.0, 0.0]).unwrap(),
            WorkerFrame::new(1, 0, 1, vec![0.0]).unwrap(),
        ])
        .unwrap();
    let error = worker
        .process_buses(expired, Vec::new(), now)
        .expect_err("expired quantum must fail closed");
    assert!(matches!(
        error,
        audiorouter_plugin_host::WorkerProcessError::Message(_)
    ));
    assert_eq!(worker.state(), audiorouter_plugin_host::WorkerState::Failed);
    let diagnostic = worker.failure_diagnostic().unwrap();
    assert_eq!(diagnostic.identity.sha256, identity.sha256);
    assert_eq!(diagnostic.failure_count, 1);
    let _ = worker.shutdown();
}

#[cfg(feature = "test-fixtures")]
#[test]
fn disposable_worker_rejects_invalid_sample_rate_before_spawn() {
    for sample_rate_hz in [MIN_WORKER_SAMPLE_RATE_HZ - 1, MAX_WORKER_SAMPLE_RATE_HZ + 1] {
        assert!(matches!(
            WorkerProcess::spawn_with_sample_rate(
                fixture_worker_path(),
                &"d".repeat(64),
                2,
                sample_rate_hz,
            ),
            Err(audiorouter_plugin_host::WorkerProcessError::Protocol(message))
                if message == "invalid sample rate"
        ));
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires AUDIOROUTER_VST2_FIXTURE pointing to an approved local VST2 DLL"]
fn verified_worker_loads_and_processes_an_opt_in_vst2_fixture() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the opt-in VST2 acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST2 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST2 fixture without loading it");
    assert_eq!(identity.format, PluginFormat::Vst2);
    assert_eq!(identity.architecture, PeArchitecture::X64);
    let worker_path = fixture_worker_path();
    let sample_rate_hz = std::env::var("AUDIOROUTER_VST2_SAMPLE_RATE")
        .ok()
        .map(|value| {
            value
                .parse::<u32>()
                .expect("valid AUDIOROUTER_VST2_SAMPLE_RATE")
        })
        .unwrap_or(44_100);
    let mut worker = SupervisedWorkerProcess::spawn_verified_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        sample_rate_hz,
        Instant::now(),
    )
    .expect("load VST2 fixture in the isolated worker");
    let descriptors = worker
        .describe_parameters(Instant::now())
        .expect("describe VST2 parameters");
    assert!(!descriptors.is_empty());
    let editor = worker
        .describe_editor(Instant::now())
        .expect("describe VST2 editor capability");
    assert!(editor.width <= 4096 && editor.height <= 4096);
    let saved_state = match worker.save_state(Instant::now()) {
        Ok(state) => {
            assert!(state.bytes.len() <= 512 * 1024);
            worker
                .restore_state(state.clone(), Instant::now())
                .expect("restore VST2 state");
            Some(state)
        }
        Err(audiorouter_plugin_host::WorkerProcessError::UnsupportedFeature(message)) => {
            assert!(message.contains("StateUnsupported"));
            None
        }
        Err(error) => panic!("unexpected VST2 state result: {error:?}"),
    };
    let mut samples = vec![0.0; 256];
    samples[2] = 0.1;
    samples[3] = -0.1;
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        2,
        samples.clone(),
    )
    .unwrap();
    let processed = worker
        .process(
            frame,
            vec![
                audiorouter_plugin_host::ParameterEvent {
                    parameter_id: descriptors[0].parameter_id,
                    normalized_value: descriptors[0].default_value,
                    sample_offset: 0,
                },
                audiorouter_plugin_host::ParameterEvent {
                    parameter_id: descriptors[0].parameter_id,
                    normalized_value: descriptors[0].default_value,
                    sample_offset: 64,
                },
            ],
            Instant::now(),
        )
        .expect("VST2 worker processing");
    assert!(processed.samples.iter().all(|sample| sample.is_finite()));
    if let Some(gain_parameter) = descriptors
        .iter()
        .find(|descriptor| descriptor.title.ends_with("-Gain"))
    {
        let changed = worker
            .process(
                WorkerFrame::new(2, worker_clock_tick().saturating_add(10_000), 2, samples)
                    .unwrap(),
                vec![audiorouter_plugin_host::ParameterEvent {
                    parameter_id: gain_parameter.parameter_id,
                    normalized_value: if gain_parameter.default_value <= 0.5 {
                        0.75
                    } else {
                        0.25
                    },
                    sample_offset: 0,
                }],
                Instant::now(),
            )
            .expect("VST2 worker applies an explicit non-default parameter");
        assert!(changed.samples.iter().all(|sample| sample.is_finite()));
        assert!(
            changed.samples.iter().zip(&processed.samples).any(|(changed, baseline)| {
                (changed - baseline).abs() > 1.0e-5
            }),
            "a plugin exposing a Gain parameter must alter processed samples when its normalized value changes"
        );
    }
    let latency = worker
        .report_latency(
            WorkerLatency::new(0, sample_rate_hz).unwrap(),
            Instant::now(),
        )
        .expect("query VST2 latency");
    assert!(latency.samples <= sample_rate_hz * 10);
    if let Some(state) = saved_state {
        assert_eq!(
            worker.record_failure(Instant::now()),
            audiorouter_plugin_host::WorkerState::Failed
        );
        let mut replacement = worker
            .restart_with_state(state.clone(), state.version, Instant::now())
            .map_err(|(error, _)| error)
            .expect("restart and restore VST2 state");
        let restarted = replacement
            .process(
                WorkerFrame::new(
                    2,
                    worker_clock_tick().saturating_add(10_000),
                    2,
                    vec![0.1, -0.1, 0.0, 0.0],
                )
                .unwrap(),
                Vec::new(),
                Instant::now(),
            )
            .expect("process after restored VST2 replacement");
        assert!(restarted.samples.iter().all(|sample| sample.is_finite()));
        assert!(replacement.shutdown().unwrap().success());
    } else {
        assert!(worker.shutdown().unwrap().success());
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-local native VST3 worker and AGain bundle"]
fn verified_native_vst3_worker_processes_an_opt_in_fixture() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_FIXTURE")
            .expect("set AUDIOROUTER_VST3_FIXTURE for native VST3 acceptance"),
    );
    let worker_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER")
            .expect("set AUDIOROUTER_VST3_NATIVE_WORKER for native VST3 acceptance"),
    );
    let sample_rate_hz = std::env::var("AUDIOROUTER_VST3_SAMPLE_RATE")
        .ok()
        .map(|value| {
            value
                .parse::<u32>()
                .expect("valid AUDIOROUTER_VST3_SAMPLE_RATE")
        })
        .unwrap_or(48_000);
    let root = plugin_path
        .parent()
        .expect("VST3 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST3 fixture without loading it");
    assert_eq!(identity.format, PluginFormat::Vst3);
    assert_eq!(identity.architecture, PeArchitecture::X64);
    let mut worker = SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        sample_rate_hz,
        Instant::now(),
    )
    .expect("launch native VST3 worker");
    let editor = worker
        .describe_editor(Instant::now())
        .expect("native VST3 editor description response");
    // native_vst3_editor_opens_in_a_pumping_parent opens a real editor; a
    // plugin without one reports no size.
    assert!(editor.has_editor || (editor.width == 0 && editor.height == 0));
    let descriptors = worker
        .describe_parameters(Instant::now())
        .expect("native VST3 parameter description response");
    assert!(descriptors.iter().all(|descriptor| {
        descriptor.default_value.is_finite()
            && (0.0..=1.0).contains(&descriptor.default_value)
            && descriptor.minimum == 0.0
            && descriptor.maximum == 1.0
    }));
    let mut parameter_ids = descriptors
        .iter()
        .map(|descriptor| descriptor.parameter_id)
        .collect::<Vec<_>>();
    parameter_ids.sort_unstable();
    parameter_ids.dedup();
    assert_eq!(parameter_ids.len(), descriptors.len());
    // Closing an editor that is not open is a no-op.
    worker
        .close_editor(Instant::now())
        .expect("closing a closed editor");
    let mut samples = vec![0.0; 256];
    samples[2] = 0.1;
    samples[3] = -0.1;
    samples[130] = 0.1;
    samples[131] = -0.1;
    let frame = WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 2, samples)
        .expect("native VST3 test frame");
    let input_samples = frame.samples.clone();
    let processed = worker
        .process(
            frame,
            vec![
                ParameterEvent {
                    parameter_id: 0,
                    normalized_value: 0.75,
                    sample_offset: 0,
                },
                ParameterEvent {
                    parameter_id: 0,
                    normalized_value: 0.75,
                    sample_offset: 64,
                },
            ],
            Instant::now(),
        )
        .expect("native VST3 worker processing");
    assert!(processed.samples.iter().all(|sample| sample.is_finite()));
    assert!(processed
        .samples
        .iter()
        .zip(input_samples)
        .any(|(output, input)| (output - input).abs() > 1.0e-5));
    let saved_state = worker
        .save_state(Instant::now())
        .expect("save native VST3 state before replacement");
    assert_eq!(
        worker.record_failure(Instant::now()),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut worker =
        match worker.restart_with_state(saved_state.clone(), saved_state.version, Instant::now()) {
            Ok(worker) => worker,
            Err((WorkerProcessError::UnsupportedFeature(_), _))
                if std::env::var_os("AUDIOROUTER_VST3_ALLOW_STATE_UNSUPPORTED").is_some() =>
            {
                return
            }
            Err((error, _)) => panic!("restart native VST3 worker and restore state: {error:?}"),
        };
    let restarted = WorkerFrame::new(
        2,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.1, -0.1, 0.0, 0.0],
    )
    .expect("native VST3 restarted frame");
    let restarted_output = worker
        .process(restarted, Vec::new(), Instant::now())
        .expect("native VST3 restarted processing");
    assert!(restarted_output
        .samples
        .iter()
        .all(|sample| sample.is_finite()));
    assert!(restarted_output
        .samples
        .iter()
        .zip([0.1, -0.1, 0.0, 0.0])
        .any(|(output, input)| (output - input).abs() > 1.0e-5));
    assert!(worker
        .shutdown()
        .expect("reap native VST3 worker")
        .success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires an explicitly selected controller-less VST3 audio effect and native worker"]
fn verified_native_vst3_worker_processes_a_controllerless_opt_in_fixture() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_FIXTURE")
            .expect("set AUDIOROUTER_VST3_FIXTURE for controller-less VST3 acceptance"),
    );
    let worker_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER")
            .expect("set AUDIOROUTER_VST3_NATIVE_WORKER for controller-less VST3 acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST3 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect controller-less VST3 fixture without loading it");
    assert_eq!(identity.format, PluginFormat::Vst3);
    assert_eq!(identity.architecture, PeArchitecture::X64);
    let mut worker = SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        48_000,
        Instant::now(),
    )
    .expect("launch controller-less native VST3 worker");
    assert!(worker
        .describe_parameters(Instant::now())
        .expect("controller-less parameter description response")
        .is_empty());
    let mut samples = vec![0.0; 256];
    samples[2] = 0.1;
    samples[3] = -0.1;
    let input = samples.clone();
    let frame = WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 2, samples)
        .expect("controller-less VST3 test frame");
    let processed = worker
        .process(frame, Vec::new(), Instant::now())
        .expect("controller-less VST3 processing");
    assert!(processed.samples.iter().all(|sample| sample.is_finite()));
    assert!(processed
        .samples
        .iter()
        .zip(input)
        .any(|(output, input)| (output - input).abs() > 1.0e-5));
    assert!(worker
        .shutdown()
        .expect("reap controller-less VST3 worker")
        .success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires an explicitly selected VST3 fixture that is expected to fail in the worker"]
fn verified_native_vst3_worker_contains_an_opt_in_fixture_failure() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_FIXTURE")
            .expect("set AUDIOROUTER_VST3_FIXTURE for native VST3 failure acceptance"),
    );
    let worker_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER")
            .expect("set AUDIOROUTER_VST3_NATIVE_WORKER for native VST3 failure acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST3 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST3 fixture without loading it");
    assert_eq!(identity.format, PluginFormat::Vst3);
    assert_eq!(identity.architecture, PeArchitecture::X64);
    let mut worker = match SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        48_000,
        Instant::now(),
    ) {
        Err(error) => {
            assert!(matches!(
                error,
                WorkerProcessError::Message(_)
                    | WorkerProcessError::Protocol(_)
                    | WorkerProcessError::Exited
                    | WorkerProcessError::Timeout
            ));
            return;
        }
        Ok(worker) => worker,
    };
    let descriptors = match worker.describe_parameters(Instant::now()) {
        Ok(descriptors) => descriptors,
        Err(error) => {
            assert!(matches!(
                error,
                WorkerProcessError::Message(_)
                    | WorkerProcessError::Protocol(_)
                    | WorkerProcessError::Exited
                    | WorkerProcessError::Timeout
            ));
            return;
        }
    };
    assert!(!descriptors.is_empty());
    let state = match worker.save_state(Instant::now()) {
        Ok(state) => state,
        Err(error) => {
            assert!(matches!(
                error,
                WorkerProcessError::Message(_)
                    | WorkerProcessError::Protocol(_)
                    | WorkerProcessError::Exited
                    | WorkerProcessError::Timeout
            ));
            return;
        }
    };
    assert_eq!(
        worker.record_failure(Instant::now()),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let replacement = worker.restart_with_state(state.clone(), state.version, Instant::now());
    match replacement {
        Err((error, _)) => assert!(matches!(
            error,
            WorkerProcessError::Message(_)
                | WorkerProcessError::Protocol(_)
                | WorkerProcessError::Exited
                | WorkerProcessError::Timeout
        )),
        Ok(replacement) => {
            let _ = replacement.shutdown();
            panic!("expected the selected VST3 fixture to fail during its contained lifecycle");
        }
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-local native VST3 worker and AGain side-chain bundle"]
fn verified_native_vst3_worker_processes_an_opt_in_multi_bus_fixture() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_FIXTURE")
            .expect("set AUDIOROUTER_VST3_FIXTURE for native VST3 acceptance"),
    );
    let worker_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER")
            .expect("set AUDIOROUTER_VST3_NATIVE_WORKER for native VST3 acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST3 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST3 fixture without loading it");
    let mut identity = identity;
    identity.metadata.class_ids = vec!["41347FD6FED64094AFBB12B7DBA1D441".into()];
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).expect("side-chain layout");
    let sample_rate_hz = std::env::var("AUDIOROUTER_VST3_SAMPLE_RATE")
        .ok()
        .map(|value| {
            value
                .parse::<u32>()
                .expect("valid AUDIOROUTER_VST3_SAMPLE_RATE")
        })
        .unwrap_or(48_000);
    let mut worker =
        SupervisedWorkerProcess::spawn_verified_native_vst3_multi_bus_with_sample_rate(
            worker_path,
            &identity,
            std::slice::from_ref(&root),
            &layout,
            sample_rate_hz,
            Instant::now(),
        )
        .expect("launch native VST3 multi-bus worker");
    let discovered = worker
        .describe_buses(Instant::now())
        .expect("discover native auxiliary bus");
    assert_eq!(discovered.processing_layout().unwrap(), layout);
    assert_eq!(discovered.inputs[1].native_index, 1);
    assert_eq!(
        discovered.inputs[1].role,
        audiorouter_plugin_host::bus_discovery::AudioBusRole::Auxiliary
    );
    let main = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.1, -0.1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    )
    .expect("native VST3 main bus frame");
    let main_samples = main.samples.clone();
    let sidechain = WorkerFrame::new(1, main.deadline_tick, 1, vec![0.2, 0.0, 0.0, 0.0])
        .expect("native VST3 side-chain frame");
    let inputs = layout
        .input_frames(vec![main, sidechain])
        .expect("native VST3 input bus set");
    let processed = worker
        .process_buses(inputs, Vec::new(), Instant::now())
        .expect("native VST3 multi-bus processing");
    assert_eq!(processed.frames().len(), 1);
    assert!(processed.frames()[0]
        .samples
        .iter()
        .all(|sample| sample.is_finite()));
    assert!(processed.frames()[0]
        .samples
        .iter()
        .zip(main_samples)
        .any(|(output, input)| (output - input).abs() > 1.0e-5));
    let mut staged = [audiorouter_engine::AudioBlock::new(2, 4).unwrap()];
    let mut references = [None];
    let engine_result = stage_engine_worker_result(&processed, &mut staged, &mut references)
        .expect("stage native VST3 output into graph-owned storage");
    let identity = engine_result.identity();
    let engine_layout = audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2])
        .expect("native VST3 graph bus layout");
    let generation = audiorouter_engine::RuntimeBusGeneration::prepare(
        audiorouter_engine::RuntimeGeneration::new(1),
        engine_layout,
    )
    .expect("native VST3 graph generation");
    let mut destination = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    let mut destinations = [&mut destination];
    assert_eq!(
        generation
            .accept_worker_result(identity, &engine_result, &mut destinations)
            .expect("publish native VST3 output to graph generation"),
        audiorouter_engine::RuntimeBusProcessOutcome::Processed
    );
    assert!(worker
        .shutdown()
        .expect("reap native VST3 multi-bus worker")
        .success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-local native VST3 worker and AGain side-chain bundle"]
fn verified_native_vst3_async_bus_worker_bridges_the_graph_scheduler() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_FIXTURE")
            .expect("set AUDIOROUTER_VST3_FIXTURE for native VST3 acceptance"),
    );
    let worker_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER")
            .expect("set AUDIOROUTER_VST3_NATIVE_WORKER for native VST3 acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST3 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST3 fixture without loading it");
    let mut identity = identity;
    identity.metadata.class_ids = vec!["41347FD6FED64094AFBB12B7DBA1D441".into()];
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            1,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let mut worker = SupervisedWorkerProcess::spawn_verified_native_vst3_multi_bus(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        &worker_layout,
        Instant::now(),
    )
    .expect("launch native VST3 asynchronous worker");
    assert_eq!(
        worker.record_failure(Instant::now()),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let loop_owner = SupervisedBusWorkerLoop::spawn_with_restart_policy(
        worker,
        Arc::clone(&scheduler),
        vec![ParameterEvent::new(0, 0.75, 0).unwrap()],
        1,
    )
    .expect("start native VST3 asynchronous owner");
    let generation = audiorouter_engine::RuntimeGeneration::new(13);
    let identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        7,
        worker_clock_tick().saturating_add(10_000),
        4,
    )
    .unwrap();
    let mut main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    main.channel_mut(0).unwrap().fill(0.1);
    main.channel_mut(1).unwrap().fill(-0.1);
    let sidechain = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
    submit_bus_quantum_with_retry(&scheduler, generation, identity, &[&main, &sidechain]);
    for _ in 0..500 {
        if scheduler.input_ready() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!loop_owner.has_failed());
    let identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        8,
        worker_clock_tick().saturating_add(10_000),
        4,
    )
    .unwrap();
    submit_bus_quantum_with_retry(&scheduler, generation, identity, &[&main, &sidechain]);
    for _ in 0..500 {
        if scheduler.output_ready() != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!loop_owner.has_failed());
    let mut output = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    let mut destinations = [&mut output];
    assert_eq!(
        scheduler
            .try_publish_output(generation, identity, &mut destinations)
            .expect("publish native VST3 graph output"),
        audiorouter_engine::RuntimeBusProcessOutcome::Processed
    );
    assert!(output
        .channel(0)
        .unwrap()
        .iter()
        .all(|sample| sample.is_finite()));
    assert!(output
        .channel(0)
        .unwrap()
        .iter()
        .zip([0.1; 4])
        .any(|(actual, input)| (actual - input).abs() > 1.0e-5));
    exercise_sidechain_stage(Arc::clone(&scheduler), generation, &mut main, &sidechain);
    assert!(loop_owner.stop());
}

#[cfg(all(windows, feature = "test-fixtures"))]
fn submit_bus_quantum_with_retry(
    scheduler: &audiorouter_engine::RuntimeBusScheduler,
    generation: audiorouter_engine::RuntimeGeneration,
    identity: audiorouter_engine::RuntimeBusQuantumIdentity,
    inputs: &[&audiorouter_engine::AudioBlock],
) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match scheduler.try_submit_inputs(generation, identity, inputs) {
            Ok(()) => return,
            Err(audiorouter_engine::RuntimeBusSchedulerError::InputQueueFull)
                if Instant::now() < deadline =>
            {
                std::thread::yield_now()
            }
            Err(error) => panic!("submit native VST3 graph quantum: {error:?}"),
        }
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-owned non-finite VST2 fixture"]
fn verified_worker_rejects_nonfinite_vst2_output() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 invalid-output acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST2 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST2 invalid-output fixture");
    let mut worker = SupervisedWorkerProcess::spawn_verified(
        fixture_worker_path(),
        &identity,
        std::slice::from_ref(&root),
        2,
        Instant::now(),
    )
    .expect("spawn VST2 invalid-output worker");
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.5, -0.5, 0.0, 0.0],
    )
    .unwrap();
    let error = worker
        .process(frame, Vec::new(), Instant::now())
        .unwrap_err();
    assert!(
        matches!(
            &error,
            audiorouter_plugin_host::WorkerProcessError::Protocol(message)
                if message.contains("vst2Processing") && message.contains("NonFiniteOutput")
        ),
        "unexpected non-finite VST2 error: {error:?}"
    );
    assert_eq!(worker.state(), audiorouter_plugin_host::WorkerState::Failed);
    assert_eq!(
        worker.failure_diagnostic().unwrap().last_failure,
        Some(audiorouter_plugin_host::WorkerFailureReason::Immediate)
    );
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires a repository-owned crashing or hanging VST2 fixture"]
fn verified_worker_contains_native_vst2_fault() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 fault acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST2 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST2 fault fixture");
    let mut worker = SupervisedWorkerProcess::spawn_verified(
        fixture_worker_path(),
        &identity,
        std::slice::from_ref(&root),
        2,
        Instant::now(),
    )
    .expect("spawn VST2 fault worker");
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.5, -0.5, 0.0, 0.0],
    )
    .unwrap();
    assert!(worker.process(frame, Vec::new(), Instant::now()).is_err());
    assert_eq!(worker.state(), audiorouter_plugin_host::WorkerState::Failed);
    assert_eq!(worker.failure_diagnostic().unwrap().failure_count, 1);
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-owned VST2 chunk-state fixture"]
fn verified_worker_applies_restored_vst2_chunk_state() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 state acceptance"),
    );
    assert!(plugin_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            matches!(
                name,
                "audiorouter-vst2-state-fixture.dll" | "audiorouter-vst2-legacy-main-fixture.dll"
            )
        }));
    let root = plugin_path
        .parent()
        .expect("VST2 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST2 state fixture without loading it");
    let worker_path = fixture_worker_path();
    let sample_rate_hz = std::env::var("AUDIOROUTER_VST2_SAMPLE_RATE")
        .ok()
        .map(|value| {
            value
                .parse::<u32>()
                .expect("valid AUDIOROUTER_VST2_SAMPLE_RATE")
        })
        .unwrap_or(44_100);
    let mut worker = SupervisedWorkerProcess::spawn_verified_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        sample_rate_hz,
        Instant::now(),
    )
    .expect("load VST2 state fixture in the isolated worker");
    let descriptors = worker
        .describe_parameters(Instant::now())
        .expect("describe VST2 state fixture parameters");
    assert_eq!(descriptors.len(), 1);
    let saved = worker
        .save_state(Instant::now())
        .expect("save VST2 chunk state");
    assert_eq!(saved.bytes.len(), std::mem::size_of::<f32>());

    let changed = worker
        .process(
            WorkerFrame::new(
                1,
                worker_clock_tick().saturating_add(10_000),
                2,
                vec![1.0, -1.0, 0.0, 0.0],
            )
            .unwrap(),
            vec![audiorouter_plugin_host::ParameterEvent {
                parameter_id: descriptors[0].parameter_id,
                normalized_value: 0.25,
                sample_offset: 0,
            }],
            Instant::now(),
        )
        .expect("process changed VST2 state");
    assert!((changed.samples[0] - 0.25).abs() < f32::EPSILON);

    worker
        .restore_state(saved.clone(), Instant::now())
        .expect("restore VST2 chunk state");
    let restored = worker
        .process(
            WorkerFrame::new(
                2,
                worker_clock_tick().saturating_add(10_000),
                2,
                vec![1.0, -1.0, 0.0, 0.0],
            )
            .unwrap(),
            Vec::new(),
            Instant::now(),
        )
        .expect("process restored VST2 state");
    assert!((restored.samples[0] - 0.5).abs() < f32::EPSILON);
    assert_eq!(
        worker.record_failure(Instant::now()),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut replacement = worker
        .restart_with_state(saved.clone(), saved.version, Instant::now())
        .expect("restart and restore VST2 chunk state");
    let restarted = replacement
        .process(
            WorkerFrame::new(
                3,
                worker_clock_tick().saturating_add(10_000),
                2,
                vec![1.0, -1.0, 0.0, 0.0],
            )
            .unwrap(),
            Vec::new(),
            Instant::now(),
        )
        .expect("process after restored VST2 worker replacement");
    assert!((restarted.samples[0] - 0.5).abs() < f32::EPSILON);
    assert!(replacement.shutdown().unwrap().success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-owned VST2 bank-chunk fixture"]
fn verified_worker_applies_vst2_bank_chunk_with_bank_scope_index() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 bank-state acceptance"),
    );
    assert_eq!(
        plugin_path.file_name().and_then(|name| name.to_str()),
        Some("audiorouter-vst2-bank-fixture.dll")
    );
    let root = plugin_path.parent().expect("fixture parent").to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root)).unwrap();
    let mut worker = SupervisedWorkerProcess::spawn_verified_with_sample_rate(
        fixture_worker_path(),
        &identity,
        std::slice::from_ref(&root),
        2,
        48_000,
        Instant::now(),
    )
    .expect("start bank chunk fixture worker");

    // FBCh: version-2 bank header (zero indexed/current plus reserved bytes),
    // then a four-byte plugin-owned bank chunk holding normalized mix=0.75.
    let mut body = Vec::new();
    body.extend_from_slice(b"FBCh");
    body.extend_from_slice(&2_u32.to_be_bytes());
    body.extend_from_slice(&0x4152_5354_u32.to_be_bytes());
    body.extend_from_slice(&1_u32.to_be_bytes());
    body.extend_from_slice(&0_u32.to_be_bytes());
    body.extend_from_slice(&0_u32.to_be_bytes());
    body.extend_from_slice(&[0_u8; 124]);
    body.extend_from_slice(&4_u32.to_be_bytes());
    body.extend_from_slice(&0.75_f32.to_ne_bytes());
    let mut preset = b"CcnK".to_vec();
    preset.extend_from_slice(&(body.len() as u32).to_be_bytes());
    preset.extend_from_slice(&body);
    worker
        .apply_preset(&preset, Instant::now())
        .expect("bank chunk must dispatch with index zero");
    let output = worker
        .process(
            WorkerFrame::new(
                1,
                worker_clock_tick().saturating_add(10_000),
                2,
                vec![1.0, -1.0, 0.0, 0.0],
            )
            .unwrap(),
            Vec::new(),
            Instant::now(),
        )
        .expect("process restored bank chunk");
    assert!((output.samples[0] - 0.75).abs() < f32::EPSILON);
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires the repository-owned VST2 program-chunk fixture"]
fn verified_worker_imports_vst2_program_chunk_with_program_scope_index() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 preset acceptance"),
    );
    assert_eq!(
        plugin_path.file_name().and_then(|name| name.to_str()),
        Some("audiorouter-vst2-state-fixture.dll")
    );
    let root = plugin_path.parent().expect("fixture parent").to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root)).unwrap();
    let mut worker = SupervisedWorkerProcess::spawn_verified_with_sample_rate(
        fixture_worker_path(),
        &identity,
        std::slice::from_ref(&root),
        2,
        48_000,
        Instant::now(),
    )
    .expect("start program chunk fixture worker");

    // FPCh program preset with a plugin-owned native-endian float chunk.
    let mut body = Vec::new();
    body.extend_from_slice(b"FPCh");
    body.extend_from_slice(&1_u32.to_be_bytes());
    body.extend_from_slice(&0x4152_5354_u32.to_be_bytes());
    body.extend_from_slice(&1_u32.to_be_bytes());
    body.extend_from_slice(&1_u32.to_be_bytes());
    let mut name = [0_u8; 28];
    name[..12].copy_from_slice(b"Program test");
    body.extend_from_slice(&name);
    body.extend_from_slice(&4_u32.to_be_bytes());
    body.extend_from_slice(&0.75_f32.to_ne_bytes());
    let mut preset = b"CcnK".to_vec();
    preset.extend_from_slice(&(body.len() as u32).to_be_bytes());
    preset.extend_from_slice(&body);
    worker
        .apply_preset(&preset, Instant::now())
        .expect("program preset must dispatch with index one");
    let output = worker
        .process(
            WorkerFrame::new(
                1,
                worker_clock_tick().saturating_add(10_000),
                2,
                vec![1.0, -1.0, 0.0, 0.0],
            )
            .unwrap(),
            Vec::new(),
            Instant::now(),
        )
        .expect("process restored program chunk");
    assert!((output.samples[0] - 0.75).abs() < f32::EPSILON);
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires an editor-capable local VST2 DLL and a Windows desktop"]
fn vst2_editor_shows_the_processing_instance_without_blocking_its_caller() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 editor acceptance"),
    );
    let parent_class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let parent_title: Vec<u16> = "AudioRouter VST2 acceptance\0".encode_utf16().collect();
    // SAFETY: The class/title buffers are NUL-terminated and live through the
    // synchronous Win32 call. A zero style keeps this parent hidden.
    let parent = unsafe {
        CreateWindowExW(
            0,
            parent_class.as_ptr(),
            parent_title.as_ptr(),
            0,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert!(!parent.is_null(), "hidden editor parent creation failed");
    // This test thread owns the parent, so it pumps messages while the
    // editor thread builds the plugin window (as the desktop shell does).
    let pump = |duration: Duration| {
        let until = Instant::now() + duration;
        let mut message = [0_usize; 6];
        while Instant::now() < until {
            // SAFETY: the message buffer outlives each synchronous call.
            unsafe {
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // The editor attaches to the instance that processes audio, loaded on
    // the editor's own UI thread as the worker does.
    let (library, editor) =
        Vst2EditorThread::spawn_loading(&plugin_path).expect("load VST2 fixture on its UI thread");
    let wrong_owner = editor.open(
        parent as usize,
        std::process::id().saturating_add(1),
        "acceptance-token",
    );
    assert!(
        wrong_owner
            .as_ref()
            .is_err_and(|error| error.contains("not valid")),
        "an HWND bound to another owner process must be rejected: {wrong_owner:?}"
    );
    let started = Instant::now();
    editor
        .open(parent as usize, std::process::id(), "acceptance-token")
        .expect("open request");
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "opening must not wait for the plugin to build its window"
    );
    pump(Duration::from_millis(600));
    editor.close().expect("close request");
    pump(Duration::from_millis(300));
    let dropped = Instant::now();
    drop(editor);
    assert!(
        dropped.elapsed() < Duration::from_secs(3),
        "editor thread shutdown is bounded"
    );
    drop(library);
    // SAFETY: The handle was returned by CreateWindowExW and is no longer
    // needed after the editor has closed.
    unsafe { assert_ne!(DestroyWindow(parent), 0) };
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires an editor-capable local VST2 DLL and a Windows desktop"]
fn supervised_vst2_worker_keeps_processing_while_an_editor_hangs() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 editor acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST2 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST2 fixture before spawning");
    let parent_class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let parent_title: Vec<u16> = "AudioRouter VST2 worker acceptance\0"
        .encode_utf16()
        .collect();
    // SAFETY: The class/title buffers are NUL-terminated and live through the
    // synchronous Win32 call. A zero style keeps this parent hidden.
    let parent = unsafe {
        CreateWindowExW(
            0,
            parent_class.as_ptr(),
            parent_title.as_ptr(),
            0,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert!(!parent.is_null(), "hidden editor parent creation failed");
    let mut worker = SupervisedWorkerProcess::spawn_verified(
        fixture_worker_path(),
        &identity,
        std::slice::from_ref(&root),
        2,
        Instant::now(),
    )
    .expect("spawn VST2 worker");
    let authorization = audiorouter_plugin_host::EditorParentAuthorizationIssuer::from_key([7; 32])
        .issue(parent as u64, std::process::id())
        .expect("editor authorization");
    // This parent's thread never pumps messages, so the plugin cannot finish
    // building its window. Opening returns at once and audio keeps flowing,
    // instead of stalling the worker (which dropped audio blocks).
    let started = Instant::now();
    worker
        .open_editor(&authorization, Instant::now())
        .expect("open request is accepted without waiting for the window");
    assert!(started.elapsed() < Duration::from_secs(1));
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.25; 256],
    )
    .unwrap();
    worker
        .process(frame, Vec::new(), Instant::now())
        .expect("audio keeps processing while the editor hangs");
    assert_eq!(
        worker.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    drop(worker);
    // SAFETY: The handle was returned by CreateWindowExW and the worker is
    // gone before the parent is destroyed.
    unsafe { assert_ne!(DestroyWindow(parent), 0) };
}

#[cfg(feature = "test-fixtures")]
#[test]
fn disposable_worker_process_round_trips_non_empty_parameter_descriptors() {
    let mut worker =
        WorkerProcess::spawn_fixture(fixture_worker_path(), &"e".repeat(64), 1, "descriptors")
            .expect("spawn descriptor fixture");
    let descriptors = worker.describe_parameters().expect("describe parameters");
    assert_eq!(descriptors.len(), 2);
    assert_eq!(descriptors[0].title, "Mix");
    assert_eq!(descriptors[0].parameter_id, 1);
    assert_eq!(descriptors[1].title, "Output");
    assert_eq!(descriptors[1].minimum, 0.0);
    assert!(worker
        .shutdown()
        .expect("shutdown descriptor fixture")
        .success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn disposable_worker_process_exercises_dynamic_latency_updates() {
    let mut worker =
        WorkerProcess::spawn_fixture(fixture_worker_path(), &"f".repeat(64), 1, "latency")
            .expect("spawn latency fixture");
    let first = worker
        .report_latency(WorkerLatency::new(128, 48_000).unwrap())
        .expect("first latency report");
    assert_eq!(first.samples, 192);
    let second = worker.report_latency(first).expect("second latency report");
    assert_eq!(second.samples, 256);
    assert_eq!(second.sample_rate_hz, 48_000);
    assert!(worker
        .shutdown()
        .expect("shutdown latency fixture")
        .success());
}

// Inspection accepts only x64 PE binaries, and this test uses the built
// worker executable as the plugin file, so it needs a Windows build.
#[cfg(windows)]
#[test]
fn verified_supervised_launch_rechecks_the_scanned_plugin_identity() {
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let root = std::env::temp_dir().join(format!("audiorouter-identity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let plugin_path = root.join("effect.vst3");
    std::fs::copy(&worker_path, &plugin_path).unwrap();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root)).unwrap();
    let now = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_verified(
        &worker_path,
        &identity,
        std::slice::from_ref(&root),
        1,
        now,
    )
    .expect("verified worker launch");
    let frame =
        WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 1, vec![0.25]).unwrap();
    assert_eq!(
        worker.process(frame.clone(), Vec::new(), now).unwrap(),
        frame
    );
    assert!(worker.shutdown().unwrap().success());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn verified_supervised_launch_rejects_missing_identity_before_spawning() {
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let root = std::env::temp_dir().join(format!(
        "audiorouter-missing-identity-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let identity = PluginIdentity {
        path: root.join("missing.vst3"),
        binary_path: root.join("missing.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "0".repeat(64),
        metadata: Default::default(),
    };
    let result = SupervisedWorkerProcess::spawn_verified(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        1,
        Instant::now(),
    );
    assert!(matches!(
        result,
        Err(audiorouter_plugin_host::WorkerProcessError::PluginIdentity(
            audiorouter_plugin_host::IdentityVerificationError::Inspection(
                audiorouter_plugin_host::InspectionError::Missing
            )
        ))
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn supervised_worker_round_trips_versioned_state_without_restarting() {
    let hash = "7".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let now = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn(worker_path, &identity, 1, now)
        .expect("spawn supervised worker");
    let asset = PluginStateAsset::new(8, vec![9, 8, 7]).unwrap();
    assert!(matches!(
        worker.restore_state_for_version(asset.clone(), 7, now),
        Err(audiorouter_plugin_host::WorkerProcessError::State(
            audiorouter_plugin_host::StateError::VersionMismatch
        ))
    ));
    assert_eq!(
        worker.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    worker
        .restore_state_for_version(asset.clone(), 8, now)
        .unwrap();
    assert_eq!(worker.save_state(now).unwrap(), asset);
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_worker_fixture_preserves_dynamic_latency_and_descriptors() {
    let hash = "8".repeat(64);
    let worker_path = fixture_worker_path();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let now = Instant::now();
    let mut worker =
        SupervisedWorkerProcess::spawn_fixture(worker_path, &identity, 1, "latency", now)
            .expect("spawn supervised latency fixture");
    let first = worker
        .report_latency(WorkerLatency::new(128, 48_000).unwrap(), now)
        .expect("supervised latency report");
    assert_eq!(first.samples, 192);
    assert_eq!(
        worker.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    assert!(worker.shutdown().unwrap().success());

    let mut descriptor_worker = SupervisedWorkerProcess::spawn_fixture(
        fixture_worker_path(),
        &identity,
        1,
        "descriptors",
        now,
    )
    .expect("spawn supervised descriptor fixture");
    let descriptors = descriptor_worker
        .describe_parameters(now)
        .expect("supervised parameter description");
    assert_eq!(descriptors.len(), 2);
    assert_eq!(descriptors[1].parameter_id, 2);
    assert!(descriptor_worker.shutdown().unwrap().success());
}

/// The delay a plugin reports for itself is part of the stage latency the
/// engine shows, not only the quanta queued for the worker.
#[cfg(feature = "test-fixtures")]
#[test]
fn runtime_bridge_counts_the_plugin_reported_latency() {
    use audiorouter_engine::RealtimePluginProcessor;
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "d".repeat(64),
        metadata: Default::default(),
    };
    // The latency fixture reports 64 samples more than it is asked about.
    let worker = SupervisedWorkerProcess::spawn_fixture(
        fixture_worker_path(),
        &identity,
        1,
        "latency",
        Instant::now(),
    )
    .expect("spawn latency fixture");
    let bridge = audiorouter_plugin_host::PluginRuntimeBridge::start(worker, 1, 128, 4)
        .expect("start bridge");
    // The plugin's own 64 samples plus the pipeline's constant one quantum,
    // from before the first block (the depth no longer grows with misses).
    assert_eq!(bridge.reported_latency_samples(), 64);
    assert_eq!(bridge.latency_samples(), 64 + 128);
    assert_eq!(bridge.alignment_latency_samples(), 64 + 128);
}

#[cfg(feature = "test-fixtures")]
fn fixture_bridge(mode: &str) -> Arc<audiorouter_plugin_host::PluginRuntimeBridge> {
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "e".repeat(64),
        metadata: Default::default(),
    };
    let worker = SupervisedWorkerProcess::spawn_fixture(
        fixture_worker_path(),
        &identity,
        1,
        mode,
        Instant::now(),
    )
    .expect("spawn fixture");
    audiorouter_plugin_host::PluginRuntimeBridge::start(worker, 1, 128, 4).expect("start bridge")
}

/// Feed `block_value` quanta, as the engine callback does, until `done` holds
/// or ten seconds pass. Returns the last output quantum.
#[cfg(feature = "test-fixtures")]
fn pump_bridge_until(
    bridge: &audiorouter_plugin_host::PluginRuntimeBridge,
    block_value: f32,
    mut done: impl FnMut(&audiorouter_plugin_host::PluginRuntimeBridge) -> bool,
) -> Vec<f32> {
    use audiorouter_engine::RealtimePluginProcessor;
    let mut block = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
    let mut output = vec![0.0; 128];
    let until = Instant::now() + Duration::from_secs(10);
    while !done(bridge) && Instant::now() < until {
        block
            .copy_from_interleaved(&vec![block_value; 128])
            .unwrap();
        bridge.process(&mut block);
        block.copy_to_interleaved(&mut output).unwrap();
        std::thread::sleep(Duration::from_micros(500));
    }
    output
}

/// A plugin that changes its delay while it runs (PLUG-05, owner decision
/// 2026-10-31): the bridge re-reads it between frames, so the reported
/// stage delay follows without a restart.
#[cfg(feature = "test-fixtures")]
#[test]
fn runtime_bridge_follows_a_latency_change_while_running() {
    let bridge = fixture_bridge("latency-steps");
    // Read once at start.
    assert_eq!(bridge.reported_latency_samples(), 64);
    pump_bridge_until(&bridge, 0.1, |bridge| {
        bridge.reported_latency_samples() > 64
    });
    assert!(
        bridge.reported_latency_samples() >= 128,
        "the delay must be re-read while audio runs"
    );
    assert!(!bridge.failed());
}

/// The fixture worker returns audio unchanged, as a signed-out UADx effect
/// does. On a protected path the bridge must silence it after the verdict
/// and keep it silent through a Retry while it still passes audio through.
#[cfg(feature = "test-fixtures")]
#[test]
fn runtime_bridge_silences_a_plugin_that_passes_protected_audio_through() {
    let bridge = fixture_bridge("latency");
    bridge.set_silence_if_unchanged(true);
    pump_bridge_until(&bridge, 0.5, |bridge| bridge.silenced_for_unchanged_audio());
    assert!(bridge.passes_audio_unchanged());
    assert!(bridge.silenced_for_unchanged_audio());
    // Let the quanta already in flight drain, then no output carries sound.
    // (A late worker quantum is also silent, fail-closed, so only "never
    // audible" is checked here, not one particular quantum.)
    pump_quanta(&bridge, 0.5, 16);
    let outputs = pump_quanta(&bridge, 0.5, 64);
    assert!(outputs.iter().flatten().all(|sample| *sample == 0.0));
    // Still passing audio through: Retry refuses and stays silent.
    assert!(!bridge.resume_after_unchanged());
    assert!(bridge.silenced_for_unchanged_audio());
    // The user marks the plugin as meant to be neutral: audio flows again.
    bridge.set_silence_if_unchanged(false);
    assert!(!bridge.silenced_for_unchanged_audio());
    let outputs = pump_quanta(&bridge, 0.5, 64);
    assert!(
        outputs
            .iter()
            .any(|quantum| quantum.iter().all(|sample| (*sample - 0.5).abs() < 1e-6)),
        "the unchanged audio must play again"
    );
}

/// Feed `count` quanta of `value` and return every output quantum.
#[cfg(feature = "test-fixtures")]
fn pump_quanta(
    bridge: &audiorouter_plugin_host::PluginRuntimeBridge,
    value: f32,
    count: usize,
) -> Vec<Vec<f32>> {
    use audiorouter_engine::RealtimePluginProcessor;
    let mut block = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
    (0..count)
        .map(|_| {
            block.copy_from_interleaved(&vec![value; 128]).unwrap();
            bridge.process(&mut block);
            let mut output = vec![0.0; 128];
            block.copy_to_interleaved(&mut output).unwrap();
            std::thread::sleep(Duration::from_micros(500));
            output
        })
        .collect()
}

/// Off a protected path the same verdict is only a hint.
#[cfg(feature = "test-fixtures")]
#[test]
fn runtime_bridge_only_flags_unchanged_audio_off_a_protected_path() {
    let bridge = fixture_bridge("latency");
    pump_bridge_until(&bridge, 0.5, |bridge| bridge.passes_audio_unchanged());
    assert!(bridge.passes_audio_unchanged());
    assert!(!bridge.silenced_for_unchanged_audio());
    assert!(bridge.resume_after_unchanged());
}

#[test]
fn disposable_worker_rejects_a_runtime_sample_rate_change() {
    let hash = "1".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let mut worker = WorkerProcess::spawn(worker_path, &hash, 1).expect("spawn worker client");
    let initial = WorkerLatency::new(128, 48_000).unwrap();
    assert_eq!(worker.report_latency(initial).unwrap(), initial);

    let rejected = worker.report_latency(WorkerLatency::new(128, 44_100).unwrap());
    assert!(
        matches!(
            &rejected,
            Err(audiorouter_plugin_host::WorkerProcessError::Protocol(code))
                if code.starts_with("session:InvalidLatency")
        ),
        "unexpected rejection: {rejected:?}"
    );
    assert!(!worker.shutdown().unwrap().success());
}

#[test]
fn disposable_worker_declines_unavailable_state_without_stopping_audio() {
    let hash = "6".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let mut worker = WorkerProcess::spawn(worker_path, &hash, 1).expect("spawn worker client");
    assert!(matches!(
        worker.save_state(),
        Err(audiorouter_plugin_host::WorkerProcessError::UnsupportedFeature(code))
            if code == "stateUnavailable"
    ));
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        1,
        vec![0.25; 128],
    )
    .unwrap();
    assert_eq!(worker.process(frame.clone(), vec![]).unwrap(), frame);
    assert!(worker.shutdown().unwrap().success());
}

#[test]
fn supervised_worker_refreshes_heartbeat_on_successful_processing() {
    let hash = "f".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn(worker_path, &identity, 1, start)
        .expect("spawn supervised worker");
    let frame =
        WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 1, vec![0.5]).unwrap();
    assert_eq!(
        worker.process(frame.clone(), Vec::new(), start).unwrap(),
        frame
    );
    assert_eq!(
        worker.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    let mut worker = worker
        .poll_and_restart(start + audiorouter_plugin_host::WORKER_HEARTBEAT_TIMEOUT)
        .expect("healthy worker must not be replaced");
    assert_eq!(
        worker.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    let next = WorkerFrame::new(
        2,
        worker_clock_tick().saturating_add(10_000),
        1,
        vec![-0.25],
    )
    .unwrap();
    assert_eq!(
        worker.process(next.clone(), Vec::new(), start).unwrap(),
        next
    );
    assert!(worker.shutdown().unwrap().success());
}

#[test]
fn supervised_worker_fails_closed_after_heartbeat_timeout() {
    let hash = "a".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn(worker_path, &identity, 1, start)
        .expect("spawn supervised worker");
    assert_eq!(
        worker.poll(
            start
                + audiorouter_plugin_host::WORKER_HEARTBEAT_TIMEOUT
                + std::time::Duration::from_millis(1)
        ),
        audiorouter_plugin_host::WorkerState::Failed
    );
    assert_eq!(
        worker.failure_diagnostic().unwrap().last_failure,
        Some(audiorouter_plugin_host::WorkerFailureReason::HeartbeatTimeout)
    );
    let frame =
        WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 1, vec![0.5]).unwrap();
    let error = worker
        .process(frame.clone(), Vec::new(), start)
        .unwrap_err();
    assert!(
        matches!(error, audiorouter_plugin_host::WorkerProcessError::Protocol(message) if message.contains("not running under supervision"))
    );
    let mut replacement = worker
        .poll_and_restart(start)
        .expect("recover failed worker");
    assert_eq!(
        replacement.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    assert_eq!(
        replacement
            .process(frame.clone(), Vec::new(), start)
            .unwrap(),
        frame
    );
    assert!(replacement.shutdown().unwrap().success());
}

#[test]
fn supervised_worker_accepts_outer_process_failure_reports() {
    let hash = "b".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn(worker_path, &identity, 1, start)
        .expect("spawn supervised worker");
    assert_eq!(
        worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let frame =
        WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 1, vec![0.5]).unwrap();
    let error = worker.process(frame, Vec::new(), start).unwrap_err();
    assert!(
        matches!(error, audiorouter_plugin_host::WorkerProcessError::Protocol(message) if message.contains("not running under supervision"))
    );
    let status = worker.shutdown().unwrap();
    assert!(!status.success());
}

#[test]
fn supervised_worker_replacement_preserves_quarantine_history() {
    let hash = "c".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn(worker_path.clone(), &identity, 1, start)
        .expect("spawn supervised worker");
    assert_eq!(
        worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut replacement = worker.restart(start).expect("spawn replacement");
    assert_eq!(
        replacement.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut final_worker = replacement.restart(start).expect("spawn final replacement");
    assert_eq!(
        final_worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Quarantined
    );
    assert_eq!(
        final_worker.state(),
        audiorouter_plugin_host::WorkerState::Quarantined
    );
    let (error, supervisor) = match final_worker.poll_and_restart(start) {
        Ok(_) => panic!("quarantine must prevent automatic replacement"),
        Err(result) => result,
    };
    assert!(
        matches!(
            error,
            audiorouter_plugin_host::WorkerProcessError::Quarantined
        ),
        "unexpected quarantine error: {error:?}"
    );
    assert_eq!(
        supervisor.state(),
        audiorouter_plugin_host::WorkerState::Quarantined
    );
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_worker_restart_restores_validated_state() {
    let hash = "e".repeat(64);
    let identity = PluginIdentity {
        path: PathBuf::from("state.vst3"),
        binary_path: PathBuf::from("state.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_fixture(
        fixture_worker_path(),
        &identity,
        1,
        "latency",
        start,
    )
    .expect("spawn state fixture worker");
    let asset = PluginStateAsset::new(7, vec![4, 3, 2, 1]).unwrap();
    worker
        .restore_state(asset.clone(), start)
        .expect("seed opaque state");
    assert_eq!(
        worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut replacement = worker
        .restart_with_state(asset.clone(), 7, start)
        .expect("restart and restore opaque state");
    assert_eq!(replacement.save_state(start).unwrap(), asset);
    assert!(replacement.shutdown().unwrap().success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_worker_restart_rejects_invalid_state_before_replacement() {
    let identity = PluginIdentity {
        path: PathBuf::from("state.vst3"),
        binary_path: PathBuf::from("state.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "e".repeat(64),
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_fixture(
        fixture_worker_path(),
        &identity,
        1,
        "latency",
        start,
    )
    .expect("spawn state fixture worker");
    let asset = PluginStateAsset::new(7, vec![4, 3, 2, 1]).unwrap();
    assert_eq!(
        worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let (error, supervisor) = match worker.restart_with_state(asset, 8, start) {
        Ok(_) => panic!("invalid state version must not spawn a replacement"),
        Err(result) => result,
    };
    assert!(matches!(
        error,
        audiorouter_plugin_host::WorkerProcessError::State(_)
    ));
    assert_eq!(
        supervisor.state(),
        audiorouter_plugin_host::WorkerState::Failed
    );
    assert_eq!(supervisor.failure_count(), 1);
}

#[test]
fn disposable_worker_process_round_trips_shared_audio_frames() {
    let hash = "e".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let stem = format!("audiorouter-worker-shared-{}", std::process::id());
    let input_path = std::env::temp_dir().join(format!("{stem}-input"));
    let output_path = std::env::temp_dir().join(format!("{stem}-output"));
    let _ = std::fs::remove_file(&input_path);
    let _ = std::fs::remove_file(&output_path);
    let transport = SharedAudioTransport::create(
        &input_path,
        &output_path,
        SharedAudioLayout::new(2).unwrap(),
    )
    .expect("create shared transport");
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let start = Instant::now();
    let mut worker =
        SupervisedWorkerProcess::spawn_shared(worker_path, &identity, 2, transport, start)
            .expect("spawn worker");
    let frame = WorkerFrame::new(
        1,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.25, -0.25, 0.0, 0.1],
    )
    .unwrap();
    assert_eq!(
        worker
            .process_shared(frame.clone(), Vec::new(), start)
            .unwrap(),
        frame
    );
    assert_eq!(
        worker.record_failure(start),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let mut replacement = worker.restart(start).expect("restart shared worker");
    let replacement_frame = WorkerFrame::new(
        2,
        worker_clock_tick().saturating_add(10_000),
        2,
        vec![0.5, -0.5, 0.2, -0.2],
    )
    .unwrap();
    assert_eq!(
        replacement
            .process_shared(replacement_frame.clone(), Vec::new(), start)
            .unwrap(),
        replacement_frame
    );
    assert!(replacement.shutdown().unwrap().success());
    std::fs::remove_file(input_path).unwrap();
    std::fs::remove_file(output_path).unwrap();
}

#[test]
fn disposable_worker_rejects_duplicate_sequence_frames() {
    let hash = "f".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let mut worker = WorkerProcess::spawn(worker_path, &hash, 1).expect("spawn worker");
    let frame =
        WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 1, vec![0.25]).unwrap();
    assert_eq!(worker.process(frame.clone(), Vec::new()).unwrap(), frame);
    let error = worker.process(frame, Vec::new()).unwrap_err();
    assert!(matches!(
        error,
        audiorouter_plugin_host::WorkerProcessError::Protocol(code)
            if code.contains("SequenceRegression")
    ));
}

#[test]
fn disposable_worker_rejects_expired_deadline_frames() {
    let hash = "1".repeat(64);
    let worker_path =
        std::env::var("CARGO_BIN_EXE_audiorouter_plugin_worker").unwrap_or_else(|_| {
            let test_exe = std::env::current_exe().expect("integration test path");
            test_exe
                .parent()
                .and_then(|deps| deps.parent())
                .expect("Cargo target directory")
                .join(if cfg!(windows) {
                    "audiorouter-plugin-worker.exe"
                } else {
                    "audiorouter-plugin-worker"
                })
                .to_string_lossy()
                .into_owned()
        });
    let mut worker = WorkerProcess::spawn(worker_path, &hash, 1).expect("spawn worker");
    let frame = WorkerFrame::new(1, 0, 1, vec![0.25]).unwrap();
    let error = worker.process(frame, Vec::new()).unwrap_err();
    assert!(matches!(
        error,
        audiorouter_plugin_host::WorkerProcessError::Protocol(code)
            if code.contains("DeadlineExpired")
    ));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn controlled_worker_crash_is_reaped_without_host_panic() {
    let worker = WorkerProcess::spawn_fixture(fixture_worker_path(), &"2".repeat(64), 1, "crash")
        .expect("spawn crash fixture");
    std::thread::sleep(Duration::from_millis(20));
    let status = worker.shutdown().expect("reap crashed fixture");
    assert!(!status.success());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn controlled_worker_hang_is_killed_by_bounded_shutdown() {
    let worker = WorkerProcess::spawn_fixture(fixture_worker_path(), &"3".repeat(64), 1, "hang")
        .expect("spawn hang fixture");
    assert!(matches!(
        worker.shutdown_with_timeout(Duration::from_millis(20)),
        Err(audiorouter_plugin_host::WorkerProcessError::Timeout)
    ));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn controlled_worker_invalid_output_is_rejected_at_reader_boundary() {
    let mut worker =
        WorkerProcess::spawn_fixture(fixture_worker_path(), &"4".repeat(64), 1, "invalid-output")
            .expect("spawn invalid-output fixture");
    let frame =
        WorkerFrame::new(1, worker_clock_tick().saturating_add(10_000), 1, vec![0.25]).unwrap();
    assert!(matches!(
        worker.process(frame, Vec::new()),
        Err(audiorouter_plugin_host::WorkerProcessError::Message(_))
    ));
    let _ = worker.shutdown();
}

#[cfg(feature = "test-fixtures")]
#[test]
fn supervised_worker_contains_a_real_hang_fixture() {
    let hash = "5".repeat(64);
    let identity = audiorouter_plugin_host::PluginIdentity {
        path: PathBuf::from("fixture.vst3"),
        binary_path: PathBuf::from("fixture.vst3"),
        format: audiorouter_plugin_host::PluginFormat::Vst3,
        architecture: audiorouter_plugin_host::PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let now = Instant::now();
    let worker =
        SupervisedWorkerProcess::spawn_fixture(fixture_worker_path(), &identity, 1, "hang", now)
            .expect("spawn supervised hang fixture");
    let mut worker = worker;
    assert_eq!(
        worker.poll(
            now + audiorouter_plugin_host::WORKER_HEARTBEAT_TIMEOUT + Duration::from_millis(1)
        ),
        audiorouter_plugin_host::WorkerState::Failed
    );
    let status = worker.shutdown().expect("reap supervised hang fixture");
    assert!(!status.success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[link(name = "user32")]
unsafe extern "system" {
    fn PeekMessageW(
        message: *mut [usize; 6],
        window: *mut std::ffi::c_void,
        min: u32,
        max: u32,
        remove: u32,
    ) -> i32;
    fn TranslateMessage(message: *const [usize; 6]) -> i32;
    fn DispatchMessageW(message: *const [usize; 6]) -> isize;
}

/// Mirrors the desktop shell: the editor parent lives on its own thread that
/// keeps pumping messages (a cross-process child window needs its parent's
/// thread to respond), unlike the containment tests whose parent thread is
/// blocked on purpose.
#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires AUDIOROUTER_VST2_FIXTURE pointing to an approved local VST2 DLL and a Windows desktop"]
fn runtime_bridge_saves_state_and_opens_the_editor_in_a_pumping_parent() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE").expect("set AUDIOROUTER_VST2_FIXTURE"),
    );
    let root = plugin_path.parent().expect("fixture parent").to_path_buf();
    let identity =
        inspect_binary(&plugin_path, std::slice::from_ref(&root)).expect("inspect fixture");
    let bridges = if let Some(other) = std::env::var_os("AUDIOROUTER_VST2_EDITOR_CHAIN_MEMBER") {
        let other = PathBuf::from(other);
        let other_root = other.parent().unwrap().to_path_buf();
        let other_identity = inspect_binary(&other, std::slice::from_ref(&other_root)).unwrap();
        let plugins = vec![
            audiorouter_plugin_host::WorkerChainPlugin {
                path: identity.path.clone(),
                sha256: identity.sha256.clone(),
                configured_roots: vec![root.clone()],
            },
            audiorouter_plugin_host::WorkerChainPlugin {
                path: other_identity.path,
                sha256: other_identity.sha256,
                configured_roots: vec![other_root],
            },
        ];
        let worker = SupervisedWorkerProcess::spawn_verified_chain(
            fixture_worker_path(),
            &plugins,
            2,
            48_000,
            Instant::now(),
        )
        .unwrap();
        audiorouter_plugin_host::PluginRuntimeBridge::start_chain(worker, 2, 128, 8, 2).unwrap()
    } else {
        let worker = SupervisedWorkerProcess::spawn_verified_with_sample_rate(
            fixture_worker_path(),
            &identity,
            std::slice::from_ref(&root),
            2,
            48_000,
            Instant::now(),
        )
        .expect("spawn VST2 worker");
        vec![
            audiorouter_plugin_host::PluginRuntimeBridge::start(worker, 2, 128, 8).expect("bridge"),
        ]
    };

    for bridge in &bridges {
        match bridge.save_state() {
            Ok(state) => assert!(!state.bytes.is_empty() && state.bytes.len() <= 512 * 1024),
            Err(error) => assert!(
                error.contains("StateUnsupported"),
                "unexpected state result: {error}"
            ),
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let (window_sender, window_receiver) = std::sync::mpsc::channel();
    let pump_stop = Arc::clone(&stop);
    let pump = std::thread::spawn(move || {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "AudioRouter editor host test\0".encode_utf16().collect();
        // SAFETY: NUL-terminated buffers outlive the synchronous call; style 0 keeps it hidden.
        let parent = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                0,
                0,
                0,
                800,
                600,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        window_sender.send(parent as usize).expect("send parent");
        let mut message = [0usize; 6];
        while !pump_stop.load(Ordering::Acquire) {
            // SAFETY: standard non-blocking message pump for this thread's windows.
            unsafe {
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // SAFETY: the window was created on this thread and the editor is closed.
        unsafe { DestroyWindow(parent) };
    });
    let parent = window_receiver.recv().expect("parent window");
    assert_ne!(parent, 0, "editor parent creation failed");
    let authorization = audiorouter_plugin_host::EditorParentAuthorizationIssuer::from_key([5; 32])
        .issue(parent as u64, std::process::id())
        .expect("authorization");
    let outcomes = bridges
        .iter()
        .map(|bridge| {
            let opened = bridge.open_editor(authorization.clone());
            let closed = opened.as_ref().ok().map(|()| bridge.close_editor());
            (opened, closed)
        })
        .collect::<Vec<_>>();
    stop.store(true, Ordering::Release);
    pump.join().expect("pump thread");
    for (opened, closed) in outcomes {
        opened.expect("the editor opens when its parent thread pumps messages");
        closed
            .expect("close attempted")
            .expect("the editor closes and hands back its state");
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetClientRect(window: *mut std::ffi::c_void, rect: *mut [i32; 4]) -> i32;
    fn GetWindow(window: *mut std::ffi::c_void, command: u32) -> *mut std::ffi::c_void;
}

/// Opt-in check of a VST3 effect's own editor: it opens inside a visible,
/// pumping parent window owned by this process, sizes that window to fit,
/// keeps processing generated audio while open, and closes cleanly. The
/// parent stays hidden unless the attended run explicitly enables visibility.
#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires AUDIOROUTER_VST3_FIXTURE, AUDIOROUTER_VST3_NATIVE_WORKER and a Windows desktop"]
fn native_vst3_editor_opens_in_a_pumping_parent() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let plugin_path = PathBuf::from(std::env::var("AUDIOROUTER_VST3_FIXTURE").unwrap());
    let worker_path = PathBuf::from(std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER").unwrap());
    let visible = std::env::var("AUDIOROUTER_VST3_EDITOR_VISIBLE").as_deref() == Ok("1");
    let hold = Duration::from_millis(
        std::env::var("AUDIOROUTER_VST3_EDITOR_HOLD_MS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(1_000),
    );
    let root = plugin_path.parent().unwrap().to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root)).unwrap();
    let mut worker = SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        48_000,
        Instant::now(),
    )
    .expect("launch native VST3 worker");
    let editor = worker.describe_editor(Instant::now()).unwrap();
    assert!(editor.has_editor, "the fixture reports no editor");
    assert!(editor.width > 0 && editor.height > 0, "{editor:?}");

    let stop = Arc::new(AtomicBool::new(false));
    let (window_sender, window_receiver) = std::sync::mpsc::channel();
    let pump_stop = Arc::clone(&stop);
    let pump = std::thread::spawn(move || {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "AudioRouter VST3 editor host test\0"
            .encode_utf16()
            .collect();
        // WS_OVERLAPPEDWINDOW, optionally WS_VISIBLE for attended runs.
        let style = 0x00CF_0000 | if visible { 0x1000_0000 } else { 0 };
        // SAFETY: NUL-terminated buffers outlive the synchronous call.
        let parent = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                100,
                100,
                320,
                200,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        window_sender.send(parent as usize).unwrap();
        let mut message = [0usize; 6];
        while !pump_stop.load(Ordering::Acquire) {
            // SAFETY: standard non-blocking message pump for this thread's windows.
            unsafe {
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // SAFETY: the window was created on this thread.
        unsafe { DestroyWindow(parent) };
    });
    let parent = window_receiver.recv().unwrap();
    assert_ne!(parent, 0, "editor parent creation failed");
    let authorization = EditorParentAuthorizationIssuer::from_key([6; 32])
        .issue(parent as u64, std::process::id())
        .unwrap();
    worker
        .open_editor(&authorization, Instant::now())
        .expect("the editor opens in a pumping parent");

    // Audio keeps flowing while the editor is up.
    let started = Instant::now();
    let mut sequence = 0;
    let mut fitted = false;
    let mut child = std::ptr::null_mut();
    while started.elapsed() < hold.max(Duration::from_millis(500)) {
        sequence += 1;
        let samples = (0..256)
            .map(|index| 0.1 * ((index / 2) as f32 * 0.03).sin())
            .collect::<Vec<_>>();
        let frame = WorkerFrame::new(
            sequence,
            worker_clock_tick().saturating_add(10_000),
            2,
            samples,
        )
        .unwrap();
        let processed = worker.process(frame, Vec::new(), Instant::now()).unwrap();
        assert!(processed.samples.iter().all(|sample| sample.is_finite()));
        let mut client = [0i32; 4];
        // SAFETY: GetClientRect/GetWindow only read the (live) parent window.
        unsafe {
            GetClientRect(parent as *mut _, &mut client);
            child = GetWindow(parent as *mut _, 5); // GW_CHILD
        }
        fitted |= client[2] == i32::from(editor.width) && client[3] == i32::from(editor.height);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        !child.is_null(),
        "the plugin created no window in its parent"
    );
    assert!(fitted, "the parent was not sized to the {editor:?}");
    worker
        .close_editor(Instant::now())
        .expect("the editor closes");
    worker
        .save_state(Instant::now())
        .expect("state after close");
    stop.store(true, Ordering::Release);
    pump.join().unwrap();
    assert!(worker.shutdown().unwrap().success());
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowPos(
        window: *mut std::ffi::c_void,
        after: *mut std::ffi::c_void,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
    fn IsWindow(window: *mut std::ffi::c_void) -> i32;
}

/// Opt-in, hidden-window check of a VST3 editor's lifecycle (VSTC-10): in one
/// worker, the editor is opened, its parent is resized larger, smaller and
/// back, and it is closed, three times, while audio keeps flowing. A
/// resizable editor must follow the parent; a fixed-size editor must keep
/// its own size (never stretched). The worker must keep processing finite
/// audio, reopen in the same parent and save its state afterwards.
#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires AUDIOROUTER_VST3_FIXTURE and AUDIOROUTER_VST3_NATIVE_WORKER"]
fn native_vst3_editor_survives_repeated_open_resize_and_close() {
    use std::sync::atomic::{AtomicBool, Ordering};
    const SWP_NOMOVE_NOZORDER_NOACTIVATE_ASYNC: u32 = 0x0002 | 0x0004 | 0x0010 | 0x4000;
    let plugin_path = PathBuf::from(std::env::var("AUDIOROUTER_VST3_FIXTURE").unwrap());
    let worker_path = PathBuf::from(std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER").unwrap());
    let visible = std::env::var("AUDIOROUTER_VST3_EDITOR_VISIBLE").as_deref() == Ok("1");
    let root = plugin_path.parent().unwrap().to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root)).unwrap();
    let mut worker = SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        2,
        48_000,
        Instant::now(),
    )
    .expect("launch native VST3 worker");
    let editor = worker.describe_editor(Instant::now()).unwrap();
    assert!(
        editor.has_editor && editor.width > 0 && editor.height > 0,
        "{editor:?}"
    );

    let stop = Arc::new(AtomicBool::new(false));
    let (window_sender, window_receiver) = std::sync::mpsc::channel();
    let pump_stop = Arc::clone(&stop);
    let pump = std::thread::spawn(move || {
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "AudioRouter VST3 editor lifecycle test\0"
            .encode_utf16()
            .collect();
        // WS_OVERLAPPEDWINDOW (resizable frame), optionally WS_VISIBLE.
        let style = 0x00CF_0000 | if visible { 0x1000_0000 } else { 0 };
        // SAFETY: NUL-terminated buffers outlive the synchronous call.
        let parent = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                100,
                100,
                320,
                200,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        window_sender.send(parent as usize).unwrap();
        let mut message = [0usize; 6];
        while !pump_stop.load(Ordering::Acquire) {
            // SAFETY: standard non-blocking message pump for this thread's windows.
            unsafe {
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // SAFETY: the window was created on this thread.
        unsafe { DestroyWindow(parent) };
    });
    let parent = window_receiver.recv().unwrap() as *mut std::ffi::c_void;
    assert!(!parent.is_null(), "editor parent creation failed");
    let authorization = EditorParentAuthorizationIssuer::from_key([7; 32])
        .issue(parent as u64, std::process::id())
        .unwrap();

    let mut sequence = 0u64;
    // Process audio for `duration` and return the editor's child window and
    // its client size at the end (null when the plugin made no window).
    let mut run = |worker: &mut SupervisedWorkerProcess, duration: Duration| {
        let started = Instant::now();
        let mut child = std::ptr::null_mut();
        let mut size = [0i32; 4];
        while started.elapsed() < duration {
            sequence += 1;
            let samples = (0..256)
                .map(|index| 0.1 * ((index / 2) as f32 * 0.03).sin())
                .collect::<Vec<_>>();
            let frame = WorkerFrame::new(
                sequence,
                worker_clock_tick().saturating_add(10_000),
                2,
                samples,
            )
            .unwrap();
            let processed = worker.process(frame, Vec::new(), Instant::now()).unwrap();
            assert!(processed.samples.iter().all(|sample| sample.is_finite()));
            // SAFETY: GetWindow/GetClientRect only read windows; a stale child
            // handle is checked with IsWindow before it is read.
            unsafe {
                child = GetWindow(parent, 5); // GW_CHILD
                if !child.is_null() && IsWindow(child) != 0 {
                    GetClientRect(child, &mut size);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        (child, size[2], size[3])
    };
    let resize = |width: i32, height: i32| {
        // SAFETY: asynchronous SetWindowPos on a live window owned by the
        // pump thread; no pointer outlives the call.
        unsafe {
            SetWindowPos(
                parent,
                std::ptr::null_mut(),
                0,
                0,
                width,
                height,
                SWP_NOMOVE_NOZORDER_NOACTIVATE_ASYNC,
            )
        };
    };

    let (width, height) = (i32::from(editor.width), i32::from(editor.height));
    for cycle in 0..3 {
        worker
            .open_editor(&authorization, Instant::now())
            .unwrap_or_else(|error| panic!("cycle {cycle}: the editor opens: {error:?}"));
        let (child, child_width, child_height) = run(&mut worker, Duration::from_millis(600));
        assert!(
            !child.is_null(),
            "cycle {cycle}: the plugin created no window"
        );
        let opened = (child_width, child_height);
        // Larger: a resizable editor grows with the parent, a fixed one keeps
        // its size. The window frame adds a border, so compare with the
        // opened size rather than the requested outer size.
        resize(width + 200, height + 150);
        let (child, grown_width, grown_height) = run(&mut worker, Duration::from_millis(600));
        assert!(
            !child.is_null(),
            "cycle {cycle}: the editor vanished on resize"
        );
        let resizable = (grown_width, grown_height) != opened;
        if resizable {
            assert!(
                grown_width >= opened.0 && grown_height >= opened.1,
                "cycle {cycle}: a resizable editor shrank when its parent grew: {opened:?} -> {grown_width}x{grown_height}"
            );
        }
        // Smaller, then back to the editor's own size.
        resize((width / 2).max(120), (height / 2).max(90));
        let (child, small_width, small_height) = run(&mut worker, Duration::from_millis(600));
        assert!(
            !child.is_null(),
            "cycle {cycle}: the editor vanished on shrink"
        );
        if !resizable {
            assert_eq!(
                (small_width, small_height),
                opened,
                "cycle {cycle}: a fixed-size editor was stretched or squeezed"
            );
        }
        resize(width + 16, height + 39);
        let (child, _, _) = run(&mut worker, Duration::from_millis(300));
        assert!(!child.is_null(), "cycle {cycle}: the editor vanished");
        eprintln!(
            "cycle {cycle}: opened {opened:?}, grown {grown_width}x{grown_height}, small {small_width}x{small_height}, resizable {resizable}"
        );
        worker
            .close_editor(Instant::now())
            .unwrap_or_else(|error| panic!("cycle {cycle}: the editor closes: {error:?}"));
        let (child, _, _) = run(&mut worker, Duration::from_millis(300));
        assert!(
            child.is_null(),
            "cycle {cycle}: the editor window stayed after close"
        );
    }
    worker
        .save_state(Instant::now())
        .expect("state after the cycles");
    stop.store(true, Ordering::Release);
    pump.join().unwrap();
    assert!(worker.shutdown().unwrap().success());
}

/// Opt-in signal report for an installed VST3 effect: lists the exposed
/// parameters, then plays a 220 Hz sine through 200 blocks (optionally with
/// one parameter held at a value) and reports the output level, the largest
/// difference from the input and the delay of the first audible output.
/// Used to qualify vendor plugins (UADx first); it asserts only finite output.
#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires AUDIOROUTER_VST3_FIXTURE and AUDIOROUTER_VST3_NATIVE_WORKER"]
fn native_vst3_fixture_signal_report() {
    let plugin_path = PathBuf::from(std::env::var("AUDIOROUTER_VST3_FIXTURE").expect("fixture"));
    let worker_path =
        PathBuf::from(std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER").expect("worker"));
    let channels = std::env::var("AUDIOROUTER_VST3_CHANNELS")
        .ok()
        .map(|value| value.parse::<u16>().expect("1 or 2"))
        .unwrap_or(2);
    let held_parameter = std::env::var("AUDIOROUTER_VST3_PARAMETER")
        .ok()
        .map(|value| {
            let (id, normalized) = value.split_once('=').expect("ID=VALUE");
            (
                id.parse::<u32>().expect("parameter ID"),
                normalized.parse::<f32>().expect("normalized value"),
            )
        });
    let root = plugin_path.parent().expect("fixture parent").to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root)).expect("inspect");
    let started = Instant::now();
    let mut worker = SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path,
        &identity,
        std::slice::from_ref(&root),
        channels,
        48_000,
        Instant::now(),
    )
    .expect("launch native VST3 worker");
    let descriptors = worker
        .describe_parameters(Instant::now())
        .expect("parameter descriptors");
    let latency = worker
        .report_latency(
            WorkerLatency::new(0, 48_000).expect("latency query"),
            Instant::now(),
        )
        .expect("plugin latency");
    println!(
        "started in {:?}; {} exposed parameters; reported latency {} samples",
        started.elapsed(),
        descriptors.len(),
        latency.samples
    );
    for descriptor in &descriptors {
        println!(
            "  parameter {} \"{}\" default {:.4}",
            descriptor.parameter_id, descriptor.title, descriptor.default_value
        );
    }
    if let Some(milliseconds) = std::env::var("AUDIOROUTER_VST3_WARMUP_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        // Some vendor plugins finish licensing asynchronously after load.
        std::thread::sleep(Duration::from_millis(milliseconds));
    }
    const FRAMES: usize = 128;
    let mut peak_output = 0.0f32;
    let mut peak_difference = 0.0f32;
    let mut sum_squares = 0.0f64;
    let mut first_audible_frame = None;
    for block in 0..200u64 {
        let mut samples = Vec::with_capacity(FRAMES * channels as usize);
        for frame in 0..FRAMES {
            let index = block as usize * FRAMES + frame;
            let value = 0.25 * (2.0 * std::f32::consts::PI * 220.0 * index as f32 / 48_000.0).sin();
            samples.extend(std::iter::repeat_n(value, channels as usize));
        }
        let input = samples.clone();
        let events = held_parameter
            .filter(|_| block == 0)
            .map(|(parameter_id, normalized_value)| {
                vec![ParameterEvent {
                    parameter_id,
                    normalized_value,
                    sample_offset: 0,
                }]
            })
            .unwrap_or_default();
        let frame = WorkerFrame::new(
            block + 1,
            worker_clock_tick().saturating_add(10_000),
            channels,
            samples,
        )
        .expect("frame");
        let processed = worker
            .process(frame, events, Instant::now())
            .expect("process");
        for (index, (output, input)) in processed.samples.iter().zip(&input).enumerate() {
            assert!(output.is_finite());
            peak_output = peak_output.max(output.abs());
            peak_difference = peak_difference.max((output - input).abs());
            sum_squares += f64::from(*output) * f64::from(*output);
            if first_audible_frame.is_none() && output.abs() > 1.0e-3 {
                first_audible_frame = Some(block as usize * FRAMES + index / channels as usize);
            }
        }
    }
    let rms = (sum_squares / (200 * FRAMES * channels as usize) as f64).sqrt();
    println!(
        "signal: input peak 0.2500 rms {:.4}; output peak {peak_output:.4} rms {rms:.4}; \
         largest difference from input {peak_difference:.4}; first audible output at frame {:?}",
        0.25 / std::f64::consts::SQRT_2,
        first_audible_frame
    );
    // Stop saves the plugin's state and the next Play restores it, so a
    // snapshot must restore into a fresh instance as well as this one.
    let state = worker.save_state(Instant::now()).expect("save state");
    println!("state: saved");
    worker
        .restore_state(state.clone(), Instant::now())
        .expect("restore state into the same instance");
    assert!(worker.shutdown().unwrap().success());
    let worker_path_again =
        PathBuf::from(std::env::var("AUDIOROUTER_VST3_NATIVE_WORKER").expect("worker"));
    let mut fresh = SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
        worker_path_again,
        &identity,
        std::slice::from_ref(&root),
        channels,
        48_000,
        Instant::now(),
    )
    .expect("fresh worker");
    fresh
        .restore_state(state, Instant::now())
        .expect("restore state into a fresh instance");
    println!("state: restored into the same and a fresh instance");
    assert!(fresh.shutdown().unwrap().success());
}

/// Owner report 2026-11-12: Pitchproof's worker died ("The pipe is being
/// closed") the moment its window opened, because the editor was opened on a
/// thread other than the one that loaded the plugin. This pumps the parent's
/// messages as the desktop shell does, so the plugin really builds its
/// window, and keeps audio flowing through the worker while it is open.
#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
#[ignore = "requires an editor-capable local VST2 DLL and a Windows desktop"]
fn supervised_vst2_worker_survives_its_editor_window_being_built() {
    let plugin_path = PathBuf::from(
        std::env::var("AUDIOROUTER_VST2_FIXTURE")
            .expect("set AUDIOROUTER_VST2_FIXTURE for the VST2 editor acceptance"),
    );
    let root = plugin_path
        .parent()
        .expect("VST2 fixture parent")
        .to_path_buf();
    let identity = inspect_binary(&plugin_path, std::slice::from_ref(&root))
        .expect("inspect VST2 fixture before spawning");
    let parent_class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let parent_title: Vec<u16> = "AudioRouter VST2 editor build\0".encode_utf16().collect();
    // SAFETY: The class/title buffers are NUL-terminated and live through the
    // synchronous Win32 call. A zero style keeps this parent hidden.
    let parent = unsafe {
        CreateWindowExW(
            0,
            parent_class.as_ptr(),
            parent_title.as_ptr(),
            0,
            0,
            0,
            1,
            1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert!(!parent.is_null(), "hidden editor parent creation failed");
    // Mono, as the UI creates plugin nodes.
    let mut worker = SupervisedWorkerProcess::spawn_verified(
        fixture_worker_path(),
        &identity,
        std::slice::from_ref(&root),
        1,
        Instant::now(),
    )
    .expect("spawn VST2 worker");
    let mut sequence = 1_u64;
    let mut process = |worker: &mut SupervisedWorkerProcess, label: &str| {
        let frame = WorkerFrame::new(
            sequence,
            worker_clock_tick().saturating_add(10_000),
            1,
            vec![0.25; 128],
        )
        .unwrap();
        sequence += 1;
        worker
            .process(frame, Vec::new(), Instant::now())
            .unwrap_or_else(|error| panic!("worker stopped {label}: {error:?}"));
    };
    for _ in 0..10 {
        process(&mut worker, "before the editor opened");
    }
    let authorization = audiorouter_plugin_host::EditorParentAuthorizationIssuer::from_key([7; 32])
        .issue(parent as u64, std::process::id())
        .expect("editor authorization");
    worker
        .open_editor(&authorization, Instant::now())
        .expect("open the plugin window");
    // Pump the parent's messages so the plugin builds its window, and keep
    // processing meanwhile, for about a second.
    let until = Instant::now() + Duration::from_secs(1);
    let mut message = [0_usize; 6];
    while Instant::now() < until {
        // SAFETY: the message buffer outlives each synchronous call.
        unsafe {
            while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        process(&mut worker, "while its window was open");
        std::thread::sleep(Duration::from_millis(3));
    }
    worker
        .close_editor(Instant::now())
        .expect("close the plugin window");
    for _ in 0..10 {
        process(&mut worker, "after the editor closed");
    }
    assert_eq!(
        worker.state(),
        audiorouter_plugin_host::WorkerState::Running
    );
    assert!(worker.shutdown().unwrap().success());
    // SAFETY: The handle was returned by CreateWindowExW and the worker is
    // gone before the parent is destroyed.
    unsafe { assert_ne!(DestroyWindow(parent), 0) };
}

#[cfg(feature = "test-fixtures")]
#[test]
fn sidechain_parameter_events_are_sent_once_per_change_and_after_restart() {
    let hash = "f".repeat(64);
    let worker_layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: hash,
        metadata: Default::default(),
    };
    let scheduler = Arc::new(
        audiorouter_engine::RuntimeBusScheduler::new(
            1,
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            audiorouter_engine::RuntimeBusLayout::new(vec![2, 1], vec![2]).unwrap(),
            4,
        )
        .unwrap(),
    );
    let worker = SupervisedWorkerProcess::spawn_multi_bus_fixture_mode(
        fixture_worker_path(),
        &identity,
        &worker_layout,
        Some("echo-parameters"),
        Instant::now(),
    )
    .expect("spawn parameter-echo multi-bus worker");
    let first_template = vec![ParameterEvent::new(0, 0.25, 0).unwrap()];
    let loop_owner = SupervisedBusWorkerLoop::spawn_with_parameters(
        worker,
        Arc::clone(&scheduler),
        first_template,
        48_000,
        0,
    )
    .unwrap();
    let generation = audiorouter_engine::RuntimeGeneration::new(16);
    let main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
    let sidechain = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
    let run = |sequence: u64| -> f32 {
        let quantum = audiorouter_engine::RuntimeBusQuantumIdentity::new(
            sequence,
            worker_clock_tick().saturating_add(10_000),
            4,
        )
        .unwrap();
        scheduler
            .try_submit_inputs(generation, quantum, &[&main, &sidechain])
            .expect("submit quantum");
        for _ in 0..500 {
            if scheduler.output_ready() != 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!loop_owner.has_failed());
        let mut output = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
        let mut destinations = [&mut output];
        assert_eq!(
            scheduler
                .try_publish_output(generation, quantum, &mut destinations)
                .unwrap(),
            audiorouter_engine::RuntimeBusProcessOutcome::Processed
        );
        output.channel(0).unwrap()[0]
    };

    assert_eq!(run(1), 1.0, "the first quantum sends the saved template");
    assert_eq!(
        run(2),
        0.0,
        "an unchanged quantum sends no parameter events"
    );
    loop_owner
        .set_parameters(vec![ParameterEvent::new(0, 0.75, 0).unwrap()])
        .unwrap();
    assert_eq!(run(3), 1.0, "a changed template is sent once");
    assert_eq!(run(4), 0.0, "the changed template is not repeated");
    assert!(loop_owner.stop());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn multi_bus_result_requires_matching_quantum_identity() {
    let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
    let identity = PluginIdentity {
        path: PathBuf::from("effect.vst3"),
        binary_path: PathBuf::from("effect.vst3"),
        format: PluginFormat::Vst3,
        architecture: PeArchitecture::X64,
        file_bytes: 1,
        sha256: "9".repeat(64),
        metadata: Default::default(),
    };
    let spawn = |mode: Option<&str>| {
        SupervisedWorkerProcess::spawn_multi_bus_fixture_mode(
            fixture_worker_path(),
            &identity,
            &layout,
            mode,
            Instant::now(),
        )
        .expect("spawn multi-bus fixture")
    };
    let deadline = worker_clock_tick().saturating_add(10_000);
    let main = WorkerFrame::new(21, deadline, 2, vec![0.1; 8]).unwrap();
    let sidechain = WorkerFrame::new(21, deadline, 1, vec![0.2; 4]).unwrap();
    let frames = layout.input_frames(vec![main, sidechain]).unwrap();

    let mut stale = spawn(Some("stale-identity"));
    let error = stale
        .process_buses(frames.clone(), Vec::new(), Instant::now())
        .expect_err("a stale result identity must be refused");
    assert!(
        matches!(error, WorkerProcessError::Protocol(_)),
        "{error:?}"
    );
    let _ = stale.shutdown();

    let mut good = spawn(None);
    let processed = good
        .process_buses(frames, Vec::new(), Instant::now())
        .expect("a well-formed asymmetric result still publishes");
    assert_eq!(processed.sequence(), 21);
    assert_eq!(processed.deadline_tick(), deadline);
    assert_eq!(processed.frames().len(), 1);
    assert!(good.shutdown().unwrap().success());
}

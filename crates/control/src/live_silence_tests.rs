//! A playing route keeps an off or bypassed input silent through every kind of
//! live edit (GRAPH-05, GRAPH-06, GRAPH-14, GRAPH-08).
//!
//! Configuration review F1/F1a (2026-12-26): the live republish normalized
//! the flags of inputs, outputs and Mixers only for a flags-only save. A
//! parameter edit (a slider) or a structural edit (a connection) compiled the
//! raw session, and with two or more Mixers the engine played an input that
//! was bypassed, or off while nothing else was on.
//!
//! These tests drive the real commit path: a route "plays" on a worker built
//! from the saved graph with silent captures (no device is opened), each edit
//! goes through `plan_graph` and `commit_graph`, and the commit must apply to
//! the playing worker (`applied`, not a restart). The compiled paths each
//! commit swaps in come from `prepare_live_native_paths`, the function the
//! commit calls; they are processed with constant microphone levels, and the
//! level at the outputs is compared with the level the user's switches mean.

use super::*;
use crate::test_support::*;
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, AudioBlock, AudioTap, AudioTapSet,
    RealtimeMixerFanout, PROCESSING_QUANTUM_FRAMES,
};
use audiorouter_windows_audio::{
    MultiInputCaptureSource, NativeMultiInputWorker, SilentCapture, WasapiMultiInputFanout,
    MAX_FLOAT32_ACCUMULATOR_FRAMES,
};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const MIC_LEVEL: f32 = 0.5;
const GAME_LEVEL: f32 = 0.2;

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind) -> Node {
    let ports = match kind {
        NodeKind::PhysicalInput => vec![port("out", PortDirection::Output)],
        NodeKind::PhysicalOutput => vec![port("in", PortDirection::Input)],
        _ => vec![
            port("in", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
    };
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: Default::default(),
        ports,
    }
}

fn session(label: &str, nodes: Vec<Node>, edges: &[(&str, &str)]) -> Session {
    Session {
        id: EntityId::new(label),
        name: label.into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges: edges
            .iter()
            .map(|(from, to)| Edge {
                id: EntityId::new(format!("{from}->{to}")),
                source_node: EntityId::new(*from),
                source_port: "out".into(),
                destination_node: EntityId::new(*to),
                destination_port: "in".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            })
            .collect(),
    }
}

/// Microphone and game into two connected Mixers. The game goes through a
/// Gain, whose slider is the parameter edit.
fn connected_mixers() -> Session {
    session(
        "connected-mixers",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("game", NodeKind::PhysicalInput),
            node("gain", NodeKind::Gain),
            node("m1", NodeKind::Mixer),
            node("m2", NodeKind::Mixer),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[
            ("mic", "m1"),
            ("game", "gain"),
            ("gain", "m1"),
            ("m1", "m2"),
            ("m2", "out"),
        ],
    )
}

/// The same with one Mixer: the layout the single-Mixer compiler builds.
fn single_mixer() -> Session {
    session(
        "single-mixer",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("game", NodeKind::PhysicalInput),
            node("gain", NodeKind::Gain),
            node("m1", NodeKind::Mixer),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[
            ("mic", "m1"),
            ("game", "gain"),
            ("gain", "m1"),
            ("m1", "out"),
        ],
    )
}

/// The microphone is the only input.
fn only_input_connected_mixers() -> Session {
    session(
        "only-input-connected",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("gain", NodeKind::Gain),
            node("m1", NodeKind::Mixer),
            node("m2", NodeKind::Mixer),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "gain"), ("gain", "m1"), ("m1", "m2"), ("m2", "out")],
    )
}

fn only_input_direct() -> Session {
    session(
        "only-input-direct",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("gain", NodeKind::Gain),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "gain"), ("gain", "out")],
    )
}

fn set_gain_db(session: &mut Session, gain_db: f64) {
    session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == "gain")
        .unwrap()
        .parameters
        .insert("gainDb".into(), json!(gain_db));
}

fn mic_mut(session: &mut Session) -> &mut Node {
    session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == "mic")
        .unwrap()
}

/// Peak of the latest block on each channel at an output, and how many blocks
/// the output has had. Attached as a tap-only branch of the real worker, so
/// it hears what the worker's own graph puts out.
#[derive(Default)]
struct LevelTap {
    peaks: [AtomicU32; 2],
    /// Highest sample level since the last reset, as `f32` bits (levels are
    /// never negative, so the bits order like the values).
    highest: AtomicU32,
    blocks: AtomicU64,
}

impl AudioTap for LevelTap {
    fn on_processed_block(&self, _start_frame: u64, block: &AudioBlock) {
        for (channel, peak) in self.peaks.iter().enumerate() {
            let level = block.channel(channel).map_or(0.0, |samples| {
                samples.iter().fold(0.0_f32, |m, v| m.max(v.abs()))
            });
            peak.store(level.to_bits(), Ordering::Relaxed);
            self.highest.fetch_max(level.to_bits(), Ordering::Relaxed);
        }
        self.blocks.fetch_add(1, Ordering::Relaxed);
    }
}

/// Quanta of audio that must pass after an edit before the level is read.
const SETTLE_QUANTA: u64 = 12;

/// The constant level an input node delivers: the microphone louder than the
/// game, and every other source at the game's level.
fn level_of(node_id: &EntityId) -> f32 {
    if node_id.as_str() == "mic" {
        MIC_LEVEL
    } else {
        GAME_LEVEL
    }
}

/// A route that is playing: a fake runtime that runs, and a multi-path worker
/// built from the saved graph. Its captures deliver constant levels and each
/// output is a tap-only branch, so a test hears what the worker's real graph
/// plays (not a second compile of the session).
struct Playing {
    plane: ControlPlane,
    id: EntityId,
    commits: u32,
    /// The `activation.native` object of the last commit.
    last_native: Value,
    /// One tap per output of the worker, in its output order.
    taps: Vec<(EntityId, Arc<LevelTap>)>,
}

impl Playing {
    fn new(saved: Session) -> Self {
        let id = saved.id.clone();
        // A refused live swap must not open devices to restart the route.
        let mut plane = ControlPlane {
            active_device_restart_allowed: Some(false),
            ..Default::default()
        };
        plane.insert_session(saved.clone()).unwrap();
        plane.session_start(&id).unwrap();
        let generation = plane.runtimes[&id].generation();
        let set = compile_native_paths_with_plugins_and_audio(
            &saved,
            RuntimeGeneration::new(generation),
            &Default::default(),
            &Default::default(),
        )
        .expect("the playing graph compiles with every node on");
        let input_ids = set.input_node_ids().to_vec();
        let output_ids = set.output_node_ids().to_vec();
        let channels = vec![2; input_ids.len()];
        let mixer =
            RealtimeMixerFanout::from_paths(set, 4, &channels, PROCESSING_QUANTUM_FRAMES).unwrap();
        let feeder = WasapiMultiInputFanout::new(
            mixer,
            &channels,
            PROCESSING_QUANTUM_FRAMES,
            MAX_FLOAT32_ACCUMULATOR_FRAMES,
        )
        .unwrap();
        let captures = input_ids
            .iter()
            .map(|input| {
                MultiInputCaptureSource::Silence(SilentCapture::constant_level(
                    PROCESSING_QUANTUM_FRAMES,
                    level_of(input),
                ))
            })
            .collect();
        let mut worker = NativeMultiInputWorker::new(captures, feeder).unwrap();
        let taps: Vec<(EntityId, Arc<LevelTap>)> = output_ids
            .iter()
            .map(|output| (output.clone(), Arc::new(LevelTap::default())))
            .collect();
        let tap_sets = taps
            .iter()
            .map(|(_, tap)| {
                let mut set = AudioTapSet::new();
                set.add_shared(tap.clone()).unwrap();
                set
            })
            .collect();
        worker
            .attach_tap_only_branches(tap_sets, 2, PROCESSING_QUANTUM_FRAMES)
            .unwrap();
        plane
            .attach_native_multi_input_worker(id.clone(), generation, worker)
            .unwrap();
        plane
            .native_multi_input_worker
            .as_ref()
            .unwrap()
            .start()
            .expect("the worker starts");
        Self {
            plane,
            id,
            commits: 0,
            last_native: Value::Null,
            taps,
        }
    }

    fn saved(&self) -> Session {
        self.plane.get_session(&self.id).unwrap().clone()
    }

    /// Save `edit` applied to the saved graph through the real plan and
    /// commit, and return the state the commit reports for the playing worker.
    fn commit(&mut self, edit: impl FnOnce(&mut Session)) -> String {
        let mut candidate = self.saved();
        edit(&mut candidate);
        self.commit_session(candidate)
    }

    /// Start watching for a leak: forget the highest level any output has had.
    fn reset_highest(&self) {
        for (_, tap) in &self.taps {
            tap.highest.store(0, Ordering::Relaxed);
        }
    }

    /// The highest sample level `output` has carried since `reset_highest`
    /// (every commit resets it first), in any block, not only the latest.
    fn highest_since_reset(&self, output: &str) -> f32 {
        let (_, tap) = self
            .taps
            .iter()
            .find(|(id, _)| id.as_str() == output)
            .unwrap_or_else(|| panic!("no output {output}"));
        f32::from_bits(tap.highest.load(Ordering::Relaxed))
    }

    /// The goal is silence from the save onward, so no block since the save may
    /// have carried more than `limit`, not only the last one.
    fn assert_never_above(&self, step: &str, output: &str, limit: f32) {
        let highest = self.highest_since_reset(output);
        assert!(
            highest <= limit + 1e-4,
            "{step}: {output} carried {highest} at some point since the save, above {limit}"
        );
    }

    /// One request through `ControlPlane::dispatch`, as a client sends it.
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let response = self.plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        });
        if let Some(error) = response.error {
            panic!("{method} failed: {}", error.message);
        }
        response.result.expect("a result")
    }

    /// Save a whole candidate through `graph.plan` and `graph.commit`.
    fn commit_session(&mut self, candidate: Session) -> String {
        self.reset_highest();
        let revision = self.saved().revision;
        let plan = self.rpc(
            "graph.plan",
            json!({ "sessionId": self.id, "baseRevision": revision, "candidate": candidate }),
        );
        self.commits += 1;
        let result = self.rpc(
            "graph.commit",
            json!({
                "planId": plan["planId"],
                "baseRevision": revision,
                "idempotencyKey": format!("silence-{}", self.commits),
                "acknowledgments": plan["warnings"],
            }),
        );
        self.record(&result)
    }

    /// One small edit through a single-flag method (`nodes.set`), the path a
    /// switch in the window or a script takes.
    fn set_flag(&mut self, node: &str, flag: &str, value: bool) -> String {
        self.reset_highest();
        self.commits += 1;
        let result = self.rpc(
            "nodes.set",
            json!({
                "sessionId": self.id,
                "node": node,
                flag: value,
                "idempotencyKey": format!("flag-{}", self.commits),
            }),
        );
        self.record(&result)
    }

    fn record(&mut self, result: &Value) -> String {
        self.last_native = result["activation"]["native"].clone();
        self.last_native["state"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{result}"))
    }

    /// Press Play on a Test Signal (a generator starts stopped, and a new
    /// graph brings its own transport).
    fn play_tone(&self, id: &str) {
        let worker = self.plane.native_multi_input_worker.as_ref().unwrap();
        if let Some(source) = worker.test_signal_source_for_node(&EntityId::new(id)) {
            source.play();
        }
    }

    /// The warning of the last commit, or an empty string.
    fn warning(&self) -> String {
        self.last_native["warning"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    /// Pump the real worker until every output has had `SETTLE_QUANTA` more
    /// blocks, then read the peak of the latest one: `(output id, level)`.
    /// Both channels must carry the same level in these stereo layouts.
    fn heard(&mut self) -> Vec<(String, f32)> {
        let worker = self.plane.native_multi_input_worker.as_ref().unwrap();
        let before: Vec<u64> = self
            .taps
            .iter()
            .map(|(_, tap)| tap.blocks.load(Ordering::Relaxed))
            .collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            worker
                .pump_and_process_outputs(8)
                .expect("the worker pumps");
            let settled = self
                .taps
                .iter()
                .zip(&before)
                .all(|((_, tap), at)| tap.blocks.load(Ordering::Relaxed) >= at + SETTLE_QUANTA);
            if settled {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the worker did not deliver audio to every output"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.taps
            .iter()
            .map(|(id, tap)| {
                let left = f32::from_bits(tap.peaks[0].load(Ordering::Relaxed));
                let right = f32::from_bits(tap.peaks[1].load(Ordering::Relaxed));
                assert!(
                    (left - right).abs() < 1e-6,
                    "{}: the channels differ ({left} and {right})",
                    id.as_str()
                );
                (id.as_str().to_owned(), left)
            })
            .collect()
    }
}

fn assert_level(step: &str, heard: &[(String, f32)], expected: f32) {
    let out = heard
        .iter()
        .find(|(id, _)| id == "out")
        .unwrap_or_else(|| panic!("{step}: no output in {heard:?}"));
    assert!(
        (out.1 - expected).abs() < 1e-4,
        "{step}: the output carries {} but should carry {expected}",
        out.1
    );
}

fn db(gain_db: f64) -> f32 {
    10.0_f32.powf(gain_db as f32 / 20.0)
}

/// One edit in a sequence and what the output must carry afterwards.
struct Step {
    name: &'static str,
    edit: fn(&mut Session),
    mic_heard: bool,
    gain_db: f64,
    /// Scale of the game's connection to the Gain (an edge edit).
    game_connection: f32,
}

fn scale_game_connection(session: &mut Session, scale: f32) {
    let edge = session
        .edges
        .iter_mut()
        .find(|edge| edge.source_node.as_str() == "game")
        .unwrap();
    edge.matrix = vec![scale, 0.0, 0.0, scale];
}

/// Every edit class, in the order a user meets them: bypass, then a slider
/// while bypassed, off, a slider while off, flag and slider in one save, flag
/// and connection in one save, and back on.
fn two_input_sequence() -> Vec<Step> {
    vec![
        Step {
            name: "bypass the microphone",
            edit: |s| mic_mut(s).bypass = true,
            mic_heard: false,
            gain_db: 0.0,
            game_connection: 1.0,
        },
        Step {
            name: "move the game's slider while the microphone is bypassed",
            edit: |s| set_gain_db(s, -20.0),
            mic_heard: false,
            gain_db: -20.0,
            game_connection: 1.0,
        },
        Step {
            name: "un-bypass the microphone",
            edit: |s| mic_mut(s).bypass = false,
            mic_heard: true,
            gain_db: -20.0,
            game_connection: 1.0,
        },
        Step {
            name: "turn the microphone off",
            edit: |s| mic_mut(s).enabled = false,
            mic_heard: false,
            gain_db: -20.0,
            game_connection: 1.0,
        },
        Step {
            name: "move the game's slider while the microphone is off",
            edit: |s| set_gain_db(s, 0.0),
            mic_heard: false,
            gain_db: 0.0,
            game_connection: 1.0,
        },
        Step {
            name: "turn the microphone back on",
            edit: |s| mic_mut(s).enabled = true,
            mic_heard: true,
            gain_db: 0.0,
            game_connection: 1.0,
        },
        Step {
            name: "bypass the microphone and move the slider in one save",
            edit: |s| {
                mic_mut(s).bypass = true;
                set_gain_db(s, -20.0);
            },
            mic_heard: false,
            gain_db: -20.0,
            game_connection: 1.0,
        },
        Step {
            name: "turn the microphone off and change a connection in one save",
            edit: |s| {
                let mic = mic_mut(s);
                mic.bypass = false;
                mic.enabled = false;
                scale_game_connection(s, 0.5);
            },
            mic_heard: false,
            gain_db: -20.0,
            game_connection: 0.5,
        },
        Step {
            name: "bypass the microphone and change the connection back in one save",
            edit: |s| {
                let mic = mic_mut(s);
                mic.enabled = true;
                mic.bypass = true;
                scale_game_connection(s, 1.0);
            },
            mic_heard: false,
            gain_db: -20.0,
            game_connection: 1.0,
        },
        Step {
            name: "bring the microphone back",
            edit: |s| mic_mut(s).bypass = false,
            mic_heard: true,
            gain_db: -20.0,
            game_connection: 1.0,
        },
    ]
}

fn run_two_input_sequence(label: &str, saved: Session) {
    let mut playing = Playing::new(saved);
    for step in two_input_sequence() {
        let step_label = format!("{label}: {}", step.name);
        let state = playing.commit(step.edit);
        assert_eq!(
            state, "applied",
            "{step_label}: the commit did not apply to the playing route"
        );
        let heard = playing.heard();
        let game = GAME_LEVEL * step.game_connection * db(step.gain_db);
        let expected = game + if step.mic_heard { MIC_LEVEL } else { 0.0 };
        assert_level(&step_label, &heard, expected);
    }
}

/// F1a: bypass or switch off the microphone, then move a slider. The slider's
/// save is a parameters-only edit, which used to compile the raw session.
#[test]
fn every_edit_class_keeps_a_bypassed_or_off_microphone_silent_with_connected_mixers() {
    run_two_input_sequence("connected Mixers", connected_mixers());
}

#[test]
fn every_edit_class_keeps_a_bypassed_or_off_microphone_silent_with_one_mixer() {
    run_two_input_sequence("one Mixer", single_mixer());
}

/// The only input: nothing else keeps the route alive, so the off microphone
/// was the case where the engine had nothing to prune and played it.
fn run_only_input_sequence(label: &str, saved: Session) {
    let mut playing = Playing::new(saved);
    /// Name, edit, whether the microphone is heard, the slider afterwards.
    type OnlyInputStep = (&'static str, fn(&mut Session), bool, f64);
    let steps: Vec<OnlyInputStep> = vec![
        (
            "turn the only input off",
            |s| mic_mut(s).enabled = false,
            false,
            0.0,
        ),
        (
            "move the slider while it is off",
            |s| set_gain_db(s, -20.0),
            false,
            -20.0,
        ),
        (
            "change a connection while it is off",
            |s| {
                s.edges
                    .iter_mut()
                    .find(|edge| edge.source_node.as_str() == "mic")
                    .unwrap()
                    .matrix = vec![0.5, 0.0, 0.0, 0.5]
            },
            false,
            -20.0,
        ),
        (
            "turn it back on and restore the connection",
            |s| {
                mic_mut(s).enabled = true;
                s.edges
                    .iter_mut()
                    .find(|edge| edge.source_node.as_str() == "mic")
                    .unwrap()
                    .matrix = vec![1.0, 0.0, 0.0, 1.0]
            },
            true,
            -20.0,
        ),
        (
            "bypass the only input",
            |s| mic_mut(s).bypass = true,
            false,
            -20.0,
        ),
        (
            "move the slider while it is bypassed",
            |s| set_gain_db(s, 0.0),
            false,
            0.0,
        ),
        (
            "bypass it and move the slider in one save",
            |s| set_gain_db(s, -20.0),
            false,
            -20.0,
        ),
        ("un-bypass it", |s| mic_mut(s).bypass = false, true, -20.0),
    ];
    for (name, edit, heard_mic, gain_db) in steps {
        let step_label = format!("{label}: {name}");
        let state = playing.commit(edit);
        assert_eq!(
            state, "applied",
            "{step_label}: the commit did not apply to the playing route"
        );
        let heard = playing.heard();
        let expected = if heard_mic {
            MIC_LEVEL * db(gain_db)
        } else {
            0.0
        };
        assert_level(&step_label, &heard, expected);
        if !heard_mic {
            // Silence, not a quiet signal.
            let out = heard.iter().find(|(id, _)| id == "out").unwrap().1;
            assert_eq!(out, 0.0, "{step_label}");
        }
    }
}

#[test]
fn the_only_input_stays_silent_when_off_or_bypassed_through_every_edit_class() {
    run_only_input_sequence("direct", only_input_direct());
    run_only_input_sequence("connected Mixers", only_input_connected_mixers());
}

fn node_mut<'a>(session: &'a mut Session, id: &str) -> &'a mut Node {
    session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == id)
        .unwrap()
}

/// Microphone and game into a Mixer whose output goes through a Gain.
fn mixer_then_gain() -> Session {
    session(
        "mixer-then-gain",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("game", NodeKind::PhysicalInput),
            node("m1", NodeKind::Mixer),
            node("gain", NodeKind::Gain),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[
            ("mic", "m1"),
            ("game", "m1"),
            ("m1", "gain"),
            ("gain", "out"),
        ],
    )
}

/// A bypassed or off Mixer is silent for everything after it, also a tool
/// that does not apply the connection's matrix (review item: Mixer bypass).
#[test]
fn a_bypassed_or_off_mixer_is_silent_through_every_edit_class() {
    let mut playing = Playing::new(mixer_then_gain());
    let full = MIC_LEVEL + GAME_LEVEL;
    type MixerStep = (&'static str, fn(&mut Session), f32);
    let steps: Vec<MixerStep> = vec![
        ("bypass the Mixer", |s| node_mut(s, "m1").bypass = true, 0.0),
        (
            "move the slider while the Mixer is bypassed",
            |s| set_gain_db(s, -20.0),
            0.0,
        ),
        (
            "un-bypass the Mixer",
            |s| node_mut(s, "m1").bypass = false,
            full * db(-20.0),
        ),
        (
            "turn the Mixer off",
            |s| node_mut(s, "m1").enabled = false,
            0.0,
        ),
        (
            "move the slider while the Mixer is off",
            |s| set_gain_db(s, 0.0),
            0.0,
        ),
        (
            "turn the Mixer back on",
            |s| node_mut(s, "m1").enabled = true,
            full,
        ),
    ];
    for (name, edit, expected) in steps {
        let state = playing.commit(edit);
        assert_eq!(state, "applied", "{name}: not applied to the playing route");
        let heard = playing.heard();
        assert_level(name, &heard, expected);
    }
}

/// Microphone and game into two connected Mixers, then a second output on
/// the last Mixer.
fn add_second_output(session: &mut Session) {
    session.nodes.push(node("out2", NodeKind::PhysicalOutput));
    session.edges.push(Edge {
        id: EntityId::new("m2->out2"),
        source_node: EntityId::new("m2"),
        source_port: "out".into(),
        destination_node: EntityId::new("out2"),
        destination_port: "in".into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    });
}

fn out_level(heard: &[(String, f32)], id: &str) -> f32 {
    heard
        .iter()
        .find(|(output, _)| output == id)
        .unwrap_or_else(|| panic!("no output {id} in {heard:?}"))
        .1
}

fn node_gain_param(session: &mut Session, id: &str, gain_db: f64) {
    node_mut(session, id)
        .parameters
        .insert("gainDb".into(), json!(gain_db));
}

fn remove_node(session: &mut Session, id: &str) {
    session.nodes.retain(|node| node.id.as_str() != id);
    session
        .edges
        .retain(|edge| edge.source_node.as_str() != id && edge.destination_node.as_str() != id);
}

fn remove_connection(session: &mut Session, from: &str, to: &str) {
    session.edges.retain(|edge| {
        !(edge.source_node.as_str() == from && edge.destination_node.as_str() == to)
    });
}

/// Microphone and game into a stereo Mixer, then a Gain with mono ports (so the
/// compiler narrows the Mixer and rebuilds the connection into it), then the
/// output. The configuration review's C1 layout.
fn mixer_then_mono_gain() -> Session {
    let mut layout = session(
        "mixer-then-mono-gain",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("game", NodeKind::PhysicalInput),
            node("m1", NodeKind::Mixer),
            node("mono", NodeKind::Gain),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[
            ("mic", "m1"),
            ("game", "m1"),
            ("m1", "mono"),
            ("mono", "out"),
        ],
    );
    let mono = node_mut(&mut layout, "mono");
    for port in &mut mono.ports {
        port.channels = 1;
    }
    for edge in &mut layout.edges {
        match (edge.source_node.as_str(), edge.destination_node.as_str()) {
            ("m1", "mono") => edge.matrix = vec![0.5, 0.5],
            ("mono", "out") => edge.matrix = vec![1.0, 1.0],
            _ => {}
        }
    }
    layout
}

/// C1: the control plane zeroes the connections of an input that is off, and the
/// engine rebuilds a connection when it narrows a stereo Mixer for a mono tool.
/// The rebuilt connection must still carry nothing. The microphone's own mute
/// would hide this, so the Mixer and the output, which have no mute, are
/// switched off here too, and the microphone is checked in the same save.
#[test]
fn zeroed_connections_stay_zero_when_a_mono_tool_makes_the_engine_resize_them() {
    let mut playing = Playing::new(mixer_then_mono_gain());
    let all_on = playing.heard();
    assert_level("everything on", &all_on, MIC_LEVEL + GAME_LEVEL);

    // The Mixer is off: nothing passes it, through the resized connection too.
    for (step, edit) in [
        (
            "bypass the Mixer and move the slider",
            (|s: &mut Session| {
                node_mut(s, "m1").bypass = true;
                node_gain_param(s, "mono", -6.0);
            }) as fn(&mut Session),
        ),
        ("slider while the Mixer is bypassed", |s: &mut Session| {
            node_gain_param(s, "mono", 0.0)
        }),
    ] {
        let state = playing.commit(edit);
        assert_eq!(state, "applied", "{step}");
        assert_level(step, &playing.heard(), 0.0);
    }
    let state = playing.commit(|s| node_mut(s, "m1").bypass = false);
    assert_eq!(state, "applied");
    assert_level("Mixer back on", &playing.heard(), MIC_LEVEL + GAME_LEVEL);

    // The output is off: it carries nothing, whatever the connections were.
    let state = playing.commit(|s| node_mut(s, "out").bypass = true);
    assert_eq!(state, "applied");
    assert_level("output bypassed", &playing.heard(), 0.0);
    let state = playing.commit(|s| node_gain_param(s, "mono", -6.0));
    assert_eq!(state, "applied");
    assert_level("slider with the output bypassed", &playing.heard(), 0.0);
    let state = playing.commit(|s| node_mut(s, "out").bypass = false);
    assert_eq!(state, "applied");
    assert_level(
        "output back on",
        &playing.heard(),
        (MIC_LEVEL + GAME_LEVEL) * db(-6.0),
    );
}

/// C1 for the microphone, on every edit class, with a single-flag method too.
#[test]
fn a_bypassed_microphone_is_silent_behind_a_mono_tool_after_a_stereo_mixer() {
    let mut playing = Playing::new(mixer_then_mono_gain());
    assert_eq!(playing.set_flag("mic", "bypass", true), "applied");
    assert_level("microphone bypassed", &playing.heard(), GAME_LEVEL);
    // Any later live edit rebuilds the matrices again.
    assert_eq!(
        playing.commit(|s| node_gain_param(s, "mono", -6.0)),
        "applied"
    );
    assert_level("slider moved", &playing.heard(), GAME_LEVEL * db(-6.0));
    assert_eq!(playing.set_flag("mic", "enabled", false), "applied");
    assert_level("microphone off", &playing.heard(), GAME_LEVEL * db(-6.0));
    assert_eq!(playing.set_flag("mic", "bypass", false), "applied");
    assert_level(
        "microphone bypass cleared but off",
        &playing.heard(),
        GAME_LEVEL * db(-6.0),
    );
    assert_eq!(playing.set_flag("mic", "enabled", true), "applied");
    assert_level(
        "microphone back on, at its exact level",
        &playing.heard(),
        (MIC_LEVEL + GAME_LEVEL) * db(-6.0),
    );
}

/// A save the playing worker cannot absorb (a new output) leaves the old graph
/// playing. Whatever else it changed, the microphone it bypassed is silent
/// from that save on, and the route keeps playing.
#[test]
fn a_refused_save_still_silences_the_microphone_it_bypassed() {
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        mic_mut(s).bypass = true;
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired", "a new output needs a new route");
    assert!(
        playing.plane.runtimes[&playing.id].state() == RuntimeState::Running,
        "the old route must keep playing"
    );
    assert!(
        playing.plane.native_multi_input_worker.is_some(),
        "the playing worker must stay attached"
    );
    assert_level("kept graph", &playing.heard(), GAME_LEVEL);
    playing.assert_never_above("kept graph", "out", GAME_LEVEL);
    let warning = playing.warning();
    assert_eq!(
        warning,
        "Some changes wait. \"mic\" is silent now. Play will not start with \"mic\" off or bypassed. Turn it back on or remove it to apply the rest."
    );
}

/// M1: a refused save while the user holds a comparison. The hold is released
/// by the save and its restore republishes the graph that was playing, with the
/// microphone on; the microphone must still be silent afterwards.
#[test]
fn a_hold_to_compare_restore_does_not_bring_back_a_microphone_a_refused_save_bypassed() {
    let mut playing = Playing::new(connected_mixers());
    playing.rpc(
        "nodes.compare",
        json!({ "sessionId": playing.id, "nodes": ["gain"], "idempotencyKey": "hold" }),
    );
    assert_level("held", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
    let state = playing.commit(|s| {
        mic_mut(s).bypass = true;
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("save refused", &playing.heard(), GAME_LEVEL);
    // The service pass that restores the graph that was playing.
    playing.reset_highest();
    playing.plane.expire_comparison(std::time::Instant::now());
    assert!(
        playing.plane.comparison.is_empty(),
        "the restore must have run, or this test proves nothing"
    );
    assert_level("restore published", &playing.heard(), GAME_LEVEL);
    playing.assert_never_above("restore published", "out", GAME_LEVEL);
}

/// M2: a save that bypasses the microphone and changes its spatial mode, which
/// the playing worker cannot take live. The old graph keeps playing; the
/// microphone is silent in it.
#[test]
fn a_save_that_bypasses_the_microphone_and_changes_its_spatial_mode_silences_it() {
    let mut playing = Playing::new(single_mixer());
    let state = playing.commit(|s| {
        let mic = mic_mut(s);
        mic.bypass = true;
        mic.parameters
            .insert("spatialMode".into(), json!("headphones"));
    });
    assert!(
        playing.plane.runtimes[&playing.id].state() == RuntimeState::Running,
        "the route keeps playing ({state})"
    );
    assert_level(
        &format!("microphone bypassed with a spatial change ({state})"),
        &playing.heard(),
        GAME_LEVEL,
    );
}

/// M3: several refused saves in a row, and the inputs a refused save removes.
#[test]
fn refused_saves_keep_silencing_what_the_saved_graph_silences() {
    let mut playing = Playing::new(connected_mixers());
    // Refused save 1: bypass the microphone, new output.
    let state = playing.commit(|s| {
        mic_mut(s).bypass = true;
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("first refused save", &playing.heard(), GAME_LEVEL);
    playing.assert_never_above("first refused save", "out", GAME_LEVEL);
    // Refused save 2: another change the worker cannot take; the microphone is
    // still bypassed in the saved graph.
    let state = playing.commit(|s| {
        s.nodes.push(node("out3", NodeKind::PhysicalOutput));
        s.edges.push(Edge {
            id: EntityId::new("m2->out3"),
            source_node: EntityId::new("m2"),
            source_port: "out".into(),
            destination_node: EntityId::new("out3"),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        });
    });
    assert_eq!(state, "restartRequired");
    assert_level("second refused save", &playing.heard(), GAME_LEVEL);
    playing.assert_never_above("second refused save", "out", GAME_LEVEL);
    // Refused save 3: the microphone is turned back on in the saved graph, so
    // the old graph that still carries it plays it at its exact level again.
    let state = playing.commit(|s| mic_mut(s).bypass = false);
    assert_eq!(state, "restartRequired");
    assert_level(
        "microphone back on in a refused save",
        &playing.heard(),
        MIC_LEVEL + GAME_LEVEL,
    );
}

#[test]
fn an_input_a_refused_save_removes_or_disconnects_is_silent_in_the_kept_graph() {
    // Removed.
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        remove_node(s, "game");
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("game removed", &playing.heard(), MIC_LEVEL);
    playing.assert_never_above("game removed", "out", MIC_LEVEL);
    // Disconnected: the node stays, nothing leaves it.
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        remove_connection(s, "game", "gain");
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("game disconnected", &playing.heard(), MIC_LEVEL);
    playing.assert_never_above("game disconnected", "out", MIC_LEVEL);
}

/// Saved versions and undo save through the same plan and commit, so a restore
/// of an older graph that had the microphone on is a save like any other.
#[test]
fn the_mutes_follow_the_saved_graph_back_on_after_a_refused_save() {
    let mut playing = Playing::new(connected_mixers());
    let before = playing.saved();
    assert_eq!(playing.commit(|s| mic_mut(s).bypass = true), "applied");
    assert_level("bypassed", &playing.heard(), GAME_LEVEL);
    let mut restored = before;
    restored.revision = playing.saved().revision;
    assert_eq!(playing.commit_session(restored), "applied");
    assert_level("restored", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
}

/// How a source kind is exercised. An exhaustive `match` (no `_` arm), so a new
/// `NodeKind` cannot be added without deciding where its silence is proven.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Coverage {
    /// An input the worker feeds from a capture: tested below on the real worker.
    Capture,
    /// Renders its own audio; needs no media: tested below.
    Generator,
    /// Renders its own audio from media or MIDI that this harness has no way to
    /// load; the same per-input mute is proven for it in
    /// `crates/engine/tests/input_mute.rs` and `inactive_sources.rs`.
    GeneratorWithMedia,
    NotASource,
}

fn coverage(kind: NodeKind) -> Coverage {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive => Coverage::Capture,
        NodeKind::TestSignal => Coverage::Generator,
        NodeKind::AudioFile | NodeKind::Soundboard | NodeKind::Instrument => {
            Coverage::GeneratorWithMedia
        }
        NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => Coverage::NotASource,
    }
}

#[test]
fn the_source_classification_matches_the_engines() {
    for kind in NodeKind::ALL {
        assert_eq!(
            coverage(kind) != Coverage::NotASource,
            audiorouter_engine::is_audio_source(kind),
            "{kind:?}"
        );
    }
}

fn source_with_parameters(id: &str, kind: NodeKind) -> Node {
    let parameters = match kind {
        NodeKind::EndpointLoopback => json!({ "defaultRole": "console" }),
        NodeKind::VirtualRenderSource => json!({ "busId": "bus-1" }),
        NodeKind::NetworkReceive => json!({ "sender": "192.168.1.20", "port": 48000 }),
        NodeKind::ApplicationCapture => {
            json!({ "executable": "game.exe", "processPolicy": "allVerifiedInstances" })
        }
        _ => json!({}),
    };
    let mut source = node(id, kind);
    source.ports = vec![port("out", PortDirection::Output)];
    source.parameters = serde_json::from_value(parameters).unwrap();
    source
}

/// Every kind of source this harness can play, as the second input of a Mixer
/// beside the microphone: bypassed or off it adds nothing, and back on it
/// returns at once.
#[test]
fn every_source_kind_is_silent_on_the_running_worker_when_off_or_bypassed() {
    let mut ran = Vec::new();
    for kind in NodeKind::ALL {
        let class = coverage(kind);
        if !matches!(class, Coverage::Capture | Coverage::Generator) {
            continue;
        }
        if kind == NodeKind::PhysicalInput {
            // The microphone's own tests are above; here it is the "other" input.
            continue;
        }
        let layout = session(
            "source-kind",
            vec![
                node("mic", NodeKind::PhysicalInput),
                source_with_parameters("src", kind),
                node("m1", NodeKind::Mixer),
                node("out", NodeKind::PhysicalOutput),
            ],
            &[("mic", "m1"), ("src", "m1"), ("m1", "out")],
        );
        let mut playing = Playing::new(layout);
        let label = format!("{kind:?}");
        playing.play_tone("src");
        let on = out_level(&playing.heard(), "out");
        assert!(on > MIC_LEVEL + 0.02, "{label} on: {on}");
        for (step, edit) in [
            (
                "bypassed",
                (|s: &mut Session| node_mut(s, "src").bypass = true) as fn(&mut Session),
            ),
            ("bypass cleared", |s: &mut Session| {
                node_mut(s, "src").bypass = false
            }),
            ("off", |s: &mut Session| node_mut(s, "src").enabled = false),
        ] {
            let state = playing.commit(edit);
            playing.play_tone("src");
            let heard = out_level(&playing.heard(), "out");
            let silent = step != "bypass cleared";
            if silent {
                assert!(
                    (heard - MIC_LEVEL).abs() < 1e-4,
                    "{label} {step} ({state}): the output carries {heard}, the microphone alone is {MIC_LEVEL}"
                );
            } else {
                assert!(
                    heard > MIC_LEVEL + 0.02,
                    "{label} {step} ({state}): {heard}"
                );
            }
        }
        // Back on: the exact level returns without a restart.
        let state = playing.commit(|s| node_mut(s, "src").enabled = true);
        playing.play_tone("src");
        let heard = out_level(&playing.heard(), "out");
        assert!(
            heard > MIC_LEVEL + 0.02,
            "{label} back on ({state}): {heard}"
        );
        ran.push(kind);
    }
    // The kinds that ran, so a classification change cannot empty this test.
    assert_eq!(
        ran,
        vec![
            NodeKind::ApplicationCapture,
            NodeKind::EndpointLoopback,
            NodeKind::VirtualRenderSource,
            NodeKind::TestSignal,
            NodeKind::NetworkReceive,
        ]
    );
}

/// A plane with a saved session and the record of the graph a worker plays
/// (what attaching a worker writes). Saves go through `graph.plan` and
/// `graph.commit` with nothing running, so they publish nothing, exactly as a
/// refused save leaves the worker's graph alone.
fn plane_playing(session: Session) -> (ControlPlane, EntityId) {
    let mut plane = ControlPlane::default();
    let id = session.id.clone();
    plane.insert_session(session).unwrap();
    plane.note_playing_graph(&id);
    (plane, id)
}

fn save_without_publishing(
    plane: &mut ControlPlane,
    id: &EntityId,
    edit: impl FnOnce(&mut Session),
) {
    let mut candidate = plane.get_session(id).unwrap().clone();
    edit(&mut candidate);
    let revision = candidate.revision;
    let plan = plane.plan_graph(id, revision, candidate).unwrap();
    plane
        .commit_graph(&plan, revision, &format!("save-{revision}"))
        .unwrap();
}

/// A worker with one input has no per-input gate. While the graph it plays
/// carries a source the saved graph silences, it is held quiet as a whole,
/// apart from the user's privacy mute: neither state clears the other, and the
/// reported status stays the user's. The state follows the saved graph at once,
/// before any publication outcome, so a failed or refused publish cannot leave
/// the input live.
#[test]
fn a_one_input_worker_is_held_quiet_apart_from_the_privacy_mute() {
    let (mut plane, id) = plane_playing(connected_mixers());
    assert!(!plane.worker_mute_for(&id));
    save_without_publishing(&mut plane, &id, |s| mic_mut(s).bypass = true);
    assert!(
        plane.worker_mute_for(&id),
        "held quiet from the save, before any publish"
    );
    assert!(!plane.privacy_muted, "the user's mute is not set by it");

    // The user mutes and unmutes: the saved graph still holds the worker.
    let toggle = |plane: &mut ControlPlane, muted: bool, key: &str| {
        plane
            .dispatch(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "safety.setPrivacyMute".into(),
                params: Some(json!({ "muted": muted, "idempotencyKey": key })),
            })
            .result
            .expect("privacy mute")
    };
    assert_eq!(toggle(&mut plane, true, "on")["muted"], json!(true));
    assert!(plane.worker_mute_for(&id));
    assert_eq!(toggle(&mut plane, false, "off")["muted"], json!(false));
    assert!(!plane.privacy_muted);
    assert!(plane.worker_mute_for(&id), "still held by the saved graph");

    // Several refused saves in a row keep the same answer.
    save_without_publishing(&mut plane, &id, |s| set_gain_db(s, -6.0));
    save_without_publishing(&mut plane, &id, |s| set_gain_db(s, -12.0));
    assert!(plane.worker_mute_for(&id));
    assert_eq!(
        plane
            .silenced_in_playing_graph(&id)
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>(),
        vec!["mic".to_owned()]
    );

    // A publish is confirmed: the worker plays the saved graph, which no
    // longer carries the microphone, so nothing is held. The user's mute stays.
    assert_eq!(toggle(&mut plane, true, "on-again")["muted"], json!(true));
    plane.note_playing_graph(&id);
    assert!(plane.privacy_muted);
    assert!(plane.worker_mute_for(&id), "the user's mute still holds");
    assert_eq!(
        toggle(&mut plane, false, "off-again")["muted"],
        json!(false)
    );
    assert!(!plane.worker_mute_for(&id));
}

/// The playing graph is what the worker carries, not what the last save was.
/// A source added in one refused save and bypassed in the next never played, so
/// it must not mute the worker's active microphone; a microphone turned back on
/// in a refused save is carried by the playing graph and must not stay muted.
#[test]
fn refused_saves_are_compared_with_the_playing_graph_not_the_last_save() {
    let (mut plane, id) = plane_playing(connected_mixers());
    // Save 1: a new input, on. Save 2: the new input is bypassed.
    save_without_publishing(&mut plane, &id, |s| {
        let mut extra = node("extra", NodeKind::PhysicalInput);
        extra.bypass = false;
        s.nodes.push(extra);
        s.edges.push(Edge {
            id: EntityId::new("extra->m1"),
            source_node: EntityId::new("extra"),
            source_port: "out".into(),
            destination_node: EntityId::new("m1"),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        });
    });
    save_without_publishing(&mut plane, &id, |s| node_mut(s, "extra").bypass = true);
    assert!(
        !plane.worker_mute_for(&id),
        "a source that never played cannot silence the worker"
    );
    assert!(plane.silenced_in_playing_graph(&id).is_empty());

    // The microphone is bypassed, then turned back on, both refused.
    save_without_publishing(&mut plane, &id, |s| mic_mut(s).bypass = true);
    assert!(plane.worker_mute_for(&id));
    save_without_publishing(&mut plane, &id, |s| mic_mut(s).bypass = false);
    assert!(
        !plane.worker_mute_for(&id),
        "the playing graph carries the microphone and the saved graph wants it"
    );
}

/// A save that adds an input the worker never opened, bypassed. It cannot be
/// kept silent live, so it is treated as off: the rest of the save applies.
#[test]
fn a_bypassed_input_the_worker_never_opened_does_not_block_the_rest_of_the_save() {
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        let mut extra = node("extra", NodeKind::PhysicalInput);
        extra.bypass = true;
        s.nodes.push(extra);
        s.edges.push(Edge {
            id: EntityId::new("extra->m1"),
            source_node: EntityId::new("extra"),
            source_port: "out".into(),
            destination_node: EntityId::new("m1"),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        });
        set_gain_db(s, -6.0);
    });
    assert_eq!(state, "applied");
    assert_level(
        "slider applied, the new input is not heard",
        &playing.heard(),
        MIC_LEVEL + GAME_LEVEL * db(-6.0),
    );
    // Play still refuses the bypassed input, and the commit says what to do.
    assert!(playing.plane.saved_route_holds_inactive_input(&playing.id));
}

/// Replacing a capture (a device change) keeps the input's mute, which lives in
/// the mixer and not in the capture.
#[test]
fn replacing_a_capture_keeps_a_silenced_input_silent() {
    let mut playing = Playing::new(connected_mixers());
    assert_eq!(playing.commit(|s| mic_mut(s).bypass = true), "applied");
    assert_level("bypassed", &playing.heard(), GAME_LEVEL);
    let worker = playing.plane.native_multi_input_worker.as_ref().unwrap();
    let index = worker
        .input_node_ids()
        .iter()
        .position(|id| id.as_str() == "mic")
        .unwrap();
    worker
        .replace_capture(
            index,
            MultiInputCaptureSource::Silence(SilentCapture::constant_level(
                PROCESSING_QUANTUM_FRAMES,
                MIC_LEVEL,
            )),
        )
        .expect("the capture is replaced");
    assert_level("capture replaced", &playing.heard(), GAME_LEVEL);
    assert_eq!(playing.commit(|s| mic_mut(s).bypass = false), "applied");
    assert_level("back on", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
}

/// Play still refuses a bypassed input (WP4 changes that), and the commit
/// warning leans on this answer, so it has its own test.
#[test]
fn the_saved_route_holds_an_inactive_input_when_play_would_refuse_it() {
    let mut plane = ControlPlane::default();
    let all_on = connected_mixers();
    let id = all_on.id.clone();
    plane.insert_session(all_on.clone()).unwrap();
    assert!(!plane.saved_route_holds_inactive_input(&id));
    assert!(plane.inactive_inputs_held(&id).is_empty());

    let held = |plane: &mut ControlPlane, edit: fn(&mut Session)| {
        let mut candidate = plane.get_session(&id).unwrap().clone();
        edit(&mut candidate);
        let revision = candidate.revision;
        let plan = plane.plan_graph(&id, revision, candidate).unwrap();
        plane.commit_graph(&plan, revision, "held").unwrap();
        plane.inactive_inputs_held(&id)
    };
    // Bypassed: Play refuses it.
    assert_eq!(
        held(&mut plane, |s| mic_mut(s).bypass = true),
        vec!["mic".to_owned()]
    );
    // Off, with another input still on: it is pruned, Play accepts the rest.
    let mut plane = ControlPlane::default();
    plane.insert_session(all_on).unwrap();
    assert!(held(&mut plane, |s| mic_mut(s).enabled = false).is_empty());
    // Off and the only input: nothing would play.
    let mut plane = ControlPlane::default();
    let only = only_input_direct();
    let only_id = only.id.clone();
    plane.insert_session(only).unwrap();
    let mut candidate = plane.get_session(&only_id).unwrap().clone();
    mic_mut(&mut candidate).enabled = false;
    let plan = plane.plan_graph(&only_id, 0, candidate).unwrap();
    plane.commit_graph(&plan, 0, "only").unwrap();
    assert!(plane.saved_route_holds_inactive_input(&only_id));
}

/// The commit tells the user only what they can act on, in short plain words,
/// and says "are" for several names.
#[test]
fn the_commit_warning_names_every_silenced_input_and_what_waits() {
    let mut playing = Playing::new(connected_mixers());
    // A refused save that bypasses two inputs.
    let state = playing.commit(|s| {
        mic_mut(s).bypass = true;
        node_mut(s, "game").bypass = true;
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_eq!(
        playing.warning(),
        "Some changes wait. \"game\" and \"mic\" are silent now. Play will not start with \"game\" and \"mic\" off or bypassed. Turn them back on or remove them to apply the rest."
    );
    // Nothing plays after the route stops: no message about a playing route.
    let mut idle = ControlPlane::default();
    idle.insert_session(connected_mixers()).unwrap();
    assert_eq!(
        idle.kept_graph_warning(&EntityId::new("connected-mixers")),
        None
    );
}

/// M2: the restore of a hold must compare the worker with the graph it
/// republishes (the one that was playing), not with the refused save. A save
/// that also changes the microphone's spatial mode differs from the worker
/// there, so comparing with it refused the restore for good, and the held
/// graph stayed published.
#[test]
fn a_hold_restore_is_checked_against_the_graph_it_republishes() {
    let mut playing = Playing::new(connected_mixers());
    playing.rpc(
        "nodes.compare",
        json!({ "sessionId": playing.id, "nodes": ["gain"], "idempotencyKey": "hold" }),
    );
    let state = playing.commit(|s| {
        let mic = mic_mut(s);
        mic.bypass = true;
        mic.parameters
            .insert("spatialMode".into(), json!("headphones"));
    });
    assert!(
        playing.plane.runtimes[&playing.id].state() == RuntimeState::Running,
        "the route keeps playing ({state})"
    );
    assert_level("save refused", &playing.heard(), GAME_LEVEL);
    playing.reset_highest();
    playing.plane.expire_comparison(std::time::Instant::now());
    assert!(
        playing.plane.comparison.is_empty(),
        "the restore of the playing graph must publish, not be refused for the save's spatial mode"
    );
    assert_level("restore published", &playing.heard(), GAME_LEVEL);
}

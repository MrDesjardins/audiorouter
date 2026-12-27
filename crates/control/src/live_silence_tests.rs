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
        Self::with_graph(saved.clone(), saved)
    }

    /// The saved graph is `saved`; the worker was built from `graph_session`
    /// (what it carries and plays), as when edits were saved between the
    /// worker's preparation and its attachment.
    fn with_graph(saved: Session, graph_session: Session) -> Self {
        Self::build(saved, graph_session, true)
    }

    /// A worker prepared for the next Start (the generation Start will use),
    /// attached and stopped, with no route playing: what `nativePaths.prepare`
    /// leaves behind.
    fn prepared_stopped(saved: Session) -> Self {
        Self::build(saved.clone(), saved, false)
    }

    fn build(saved: Session, graph_session: Session, started: bool) -> Self {
        let id = saved.id.clone();
        // A refused live swap must not open devices to restart the route.
        let mut plane = ControlPlane {
            active_device_restart_allowed: Some(false),
            ..Default::default()
        };
        plane.insert_session(saved.clone()).unwrap();
        let generation = if started {
            plane.session_start(&id).unwrap();
            plane.runtimes[&id].generation()
        } else {
            plane.requested_or_next_generation(&json!({}), &id).unwrap()
        };
        let set = compile_native_paths_with_plugins_and_audio(
            &graph_session,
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
        if started {
            plane
                .native_multi_input_worker
                .as_ref()
                .unwrap()
                .start()
                .expect("the worker starts");
        }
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
        idle.kept_graph_warning(&EntityId::new("connected-mixers"), None),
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

// ---------------------------------------------------------------------------
// One-source workers (endpoint, secondary, process loopback, render-source,
// duplex, cable). None can be built without a device or the driver, so a real
// `RuntimeProcessor` (the object each of them plays its graph through) stands
// in for the worker, attached to the plane in the slot the worker would have.
// The graphs are published into it by the test, as Start and a confirmed live
// publish do; a save that the worker refuses leaves them alone.
// ---------------------------------------------------------------------------

use crate::input_silence::Slot;
use audiorouter_engine::{compile_session_at_sample_rate_with_plugins_and_audio, RuntimeProcessor};

const SINGLE_RATE_HZ: u32 = 48_000;

/// Microphone through a Gain to one output.
fn mic_chain() -> Session {
    session(
        "single-chain",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("gain", NodeKind::Gain),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "gain"), ("gain", "out")],
    )
}

/// Microphone and a Test Signal into one Mixer and one output: the layout the
/// single-chain compiler plays as one stage that adds the tone to the capture.
fn mic_and_tone() -> Session {
    let mut tone = node("tone", NodeKind::TestSignal);
    tone.ports = vec![port("out", PortDirection::Output)];
    tone.parameters.insert("frequencyHz".into(), json!(440.0));
    tone.parameters.insert("levelDb".into(), json!(-12.0));
    tone.parameters
        .insert("durationMs".into(), json!(600_000.0));
    session(
        "mic-and-tone",
        vec![
            node("mic", NodeKind::PhysicalInput),
            tone,
            node("mix", NodeKind::Mixer),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "mix"), ("tone", "mix"), ("mix", "out")],
    )
}

fn commit_candidate(
    plane: &mut ControlPlane,
    id: &EntityId,
    candidate: Session,
    key: &str,
) -> Value {
    let rpc = |plane: &mut ControlPlane, method: &str, params: Value| {
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        });
        if let Some(error) = response.error {
            panic!("{method} failed: {}", error.message);
        }
        response.result.expect("a result")
    };
    let revision = plane.get_session(id).unwrap().revision;
    let plan = rpc(
        plane,
        "graph.plan",
        json!({ "sessionId": id, "baseRevision": revision, "candidate": candidate }),
    );
    rpc(
        plane,
        "graph.commit",
        json!({
            "planId": plan["planId"],
            "baseRevision": revision,
            "idempotencyKey": key,
            "acknowledgments": plan["warnings"],
        }),
    )
}

/// A one-source worker without a device: a processor in a slot of the plane.
struct SingleWorker {
    plane: ControlPlane,
    id: EntityId,
    processor: Arc<RuntimeProcessor>,
    commits: u32,
}

impl SingleWorker {
    /// The worker is attached to `saved`: its gates follow that graph at once.
    fn attach(saved: Session, slot: Slot) -> Self {
        let id = saved.id.clone();
        let mut plane = ControlPlane {
            active_device_restart_allowed: Some(false),
            ..Default::default()
        };
        plane.insert_session(saved).unwrap();
        let processor = Arc::new(RuntimeProcessor::default());
        plane
            .test_single_workers
            .push((slot, id.clone(), Arc::clone(&processor)));
        plane.apply_single_worker_mutes(false);
        Self {
            plane,
            id,
            processor,
            commits: 0,
        }
    }

    /// What Start and a confirmed publish do: compile `graph_session` and
    /// publish it. A Test Signal is started, as the user's Play would.
    fn publish(&self, graph_session: &Session) {
        let graph = compile_session_at_sample_rate_with_plugins_and_audio(
            graph_session,
            RuntimeGeneration::new(1),
            SINGLE_RATE_HZ,
            &Default::default(),
            &Default::default(),
        )
        .expect("the graph compiles");
        for node in &graph_session.nodes {
            if let Some(tone) = graph.test_signal_source_for_node(&node.id) {
                tone.play();
            }
        }
        self.processor.publish(graph);
    }

    fn start(&mut self) {
        self.plane
            .session_start(&self.id)
            .expect("the session starts");
    }

    fn stop(&mut self) {
        self.plane
            .session_stop(&self.id)
            .expect("the session stops");
    }

    fn saved(&self) -> Session {
        self.plane.get_session(&self.id).unwrap().clone()
    }

    /// Save an edit through `graph.plan` and `graph.commit`. Nothing in the
    /// slot is republished by it, as for a worker that refuses the save.
    fn commit(&mut self, edit: impl FnOnce(&mut Session)) -> Value {
        let mut candidate = self.saved();
        edit(&mut candidate);
        self.commits += 1;
        let key = format!("single-{}", self.commits);
        commit_candidate(&mut self.plane, &self.id, candidate, &key)
    }

    /// One quantum with the capture at `capture_level`: both channels, and
    /// every sample.
    fn quantum(&self, capture_level: f32) -> Vec<f32> {
        let mut block = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
        for channel in 0..2 {
            block.channel_mut(channel).unwrap().fill(capture_level);
        }
        self.processor.process(&mut block);
        (0..2)
            .flat_map(|channel| block.channel(channel).unwrap().to_vec())
            .collect()
    }

    /// The most any sample reaches over `quanta` quanta.
    fn peak(&self, quanta: usize, capture_level: f32) -> f32 {
        (0..quanta)
            .flat_map(|_| self.quantum(capture_level))
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }
}

/// N1/D2: Stop, then Start on the still-attached worker, then a refused save
/// that bypasses the microphone. The old graph keeps playing, and the
/// microphone must not be heard in it.
#[test]
fn a_restarted_one_source_worker_is_silenced_by_a_refused_save() {
    let saved = mic_chain();
    let mut worker = SingleWorker::attach(saved.clone(), Slot::Endpoint);
    worker.start();
    worker.publish(&saved);
    assert!(
        (worker.peak(4, MIC_LEVEL) - MIC_LEVEL).abs() < 1e-5,
        "control: the microphone is heard at its level"
    );
    worker.stop();
    worker.start();
    // The graph is still the one that was published; the save is not applied.
    worker.commit(|s| mic_mut(s).bypass = true);
    assert_eq!(
        worker.peak(6, MIC_LEVEL),
        0.0,
        "the bypassed microphone is heard"
    );
    // Back on: heard again at its exact level, no restart.
    worker.commit(|s| mic_mut(s).bypass = false);
    assert!((worker.peak(4, MIC_LEVEL) - MIC_LEVEL).abs() < 1e-5);
}

/// N2: edits between Prepare and Start. The worker is attached with the graph
/// of the moment, edited while stopped, then started; the gates at Start follow
/// the saved graph in both directions.
#[test]
fn edits_between_prepare_and_start_decide_what_the_worker_plays() {
    // a) Prepared with the microphone on, bypassed before Start: silent.
    let on = mic_chain();
    let mut worker = SingleWorker::attach(on.clone(), Slot::Endpoint);
    worker.publish(&on);
    worker.commit(|s| mic_mut(s).bypass = true);
    assert_eq!(
        worker.peak(2, MIC_LEVEL),
        0.0,
        "a save made while stopped silences the prepared graph at once"
    );
    worker.start();
    assert_eq!(
        worker.peak(4, MIC_LEVEL),
        0.0,
        "the prepared graph plays the microphone the save bypassed"
    );
    // b) Prepared bypassed (so muted at attach), turned back on before Start:
    // the graph carries it, and it is heard at its exact level.
    let mut bypassed = mic_chain();
    mic_mut(&mut bypassed).bypass = true;
    let mut worker = SingleWorker::attach(bypassed, Slot::Endpoint);
    worker.publish(&on);
    assert_eq!(worker.peak(2, MIC_LEVEL), 0.0, "born muted at attach");
    worker.commit(|s| mic_mut(s).bypass = false);
    assert!(
        (worker.peak(2, MIC_LEVEL) - MIC_LEVEL).abs() < 1e-5,
        "a save made while stopped opens the microphone again"
    );
    worker.start();
    assert!(
        (worker.peak(4, MIC_LEVEL) - MIC_LEVEL).abs() < 1e-5,
        "the microphone stays muted after being turned back on"
    );
    // c) A mute left behind out of band is cleared by Start: the saved graph
    // wants the microphone.
    worker.processor.set_muted_sources(&[EntityId::new("mic")]);
    worker.stop();
    worker.start();
    assert!((worker.peak(4, MIC_LEVEL) - MIC_LEVEL).abs() < 1e-5);
}

/// N4/D3/N8: a microphone and a Test Signal on one worker. Cutting the
/// microphone leaves the tone playing; cutting the tone leaves the microphone
/// at its exact level, with no dropout.
#[test]
fn one_source_on_a_shared_worker_is_cut_without_touching_the_other() {
    let saved = mic_and_tone();
    let mut worker = SingleWorker::attach(saved.clone(), Slot::Endpoint);
    worker.start();
    worker.publish(&saved);
    let both = worker.peak(8, MIC_LEVEL);
    assert!(
        both > MIC_LEVEL + 0.05,
        "control: microphone and tone ({both})"
    );

    // The microphone is bypassed by a refused save: the tone plays on, and the
    // microphone's level is not in what is heard.
    worker.commit(|s| mic_mut(s).bypass = true);
    let tone_only: Vec<f32> = (0..8).flat_map(|_| worker.quantum(MIC_LEVEL)).collect();
    let tone_peak = tone_only.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
    assert!(
        tone_peak > 0.05,
        "the tone stopped with the microphone ({tone_peak})"
    );
    assert!(
        tone_peak < MIC_LEVEL,
        "the microphone is still in the output ({tone_peak})"
    );
    // Back on, then the tone is bypassed: the microphone stays exactly where it
    // was, every sample of every quantum.
    worker.commit(|s| mic_mut(s).bypass = false);
    worker.commit(|s| node_mut(s, "tone").bypass = true);
    for quantum in 0..8 {
        let heard = worker.quantum(MIC_LEVEL);
        assert!(
            heard.iter().all(|sample| *sample == MIC_LEVEL),
            "quantum {quantum}: the microphone changed while only the tone was cut"
        );
    }
    // Both cut: exact silence.
    worker.commit(|s| mic_mut(s).bypass = true);
    assert_eq!(worker.peak(4, MIC_LEVEL), 0.0);
}

/// D1 on a one-source worker: a refused save that removes or disables a
/// connection downstream silences the microphone, though the microphone's own
/// connection and flags are untouched.
#[test]
fn a_connection_removed_downstream_silences_the_microphone_on_a_one_source_worker() {
    for removal in ["removed", "disabled"] {
        let saved = mic_chain();
        let mut worker = SingleWorker::attach(saved.clone(), Slot::Endpoint);
        worker.start();
        worker.publish(&saved);
        assert!((worker.peak(2, MIC_LEVEL) - MIC_LEVEL).abs() < 1e-5);
        worker.commit(|s| match removal {
            "removed" => s.edges.retain(|edge| edge.source_node.as_str() != "gain"),
            _ => {
                s.edges
                    .iter_mut()
                    .find(|edge| edge.source_node.as_str() == "gain")
                    .unwrap()
                    .enabled = false
            }
        });
        assert_eq!(
            worker.peak(4, MIC_LEVEL),
            0.0,
            "{removal}: the microphone no longer reaches the output but is heard"
        );
    }
}

/// Every slot follows its own session: the same node ID is silent on one
/// worker and open on another, and a save to one changes only that one.
#[test]
fn each_one_source_slot_follows_the_session_it_plays() {
    let sessions: Vec<(Slot, Session)> = [
        (Slot::Endpoint, "endpoint-session", true),
        (Slot::EndpointSecondary, "secondary-session", false),
        (Slot::RenderSource, "render-session", true),
        (Slot::Duplex, "duplex-session", false),
    ]
    .into_iter()
    .map(|(slot, label, bypassed)| {
        let mut chain = mic_chain();
        chain.id = EntityId::new(label);
        chain.name = label.into();
        mic_mut(&mut chain).bypass = bypassed;
        (slot, chain)
    })
    .collect();
    let mut plane = ControlPlane::default();
    let mut processors = Vec::new();
    for (slot, chain) in &sessions {
        plane.insert_session(chain.clone()).unwrap();
        let processor = Arc::new(RuntimeProcessor::default());
        plane
            .test_single_workers
            .push((*slot, chain.id.clone(), Arc::clone(&processor)));
        processors.push(processor);
    }
    plane.apply_single_worker_mutes(false);
    let muted: Vec<bool> = processors
        .iter()
        .map(|p| p.muted_sources().contains(&EntityId::new("mic")))
        .collect();
    assert_eq!(muted, vec![true, false, true, false]);
    // A save to the secondary session bypasses its microphone: only that slot
    // changes.
    let mut edited = sessions[1].1.clone();
    mic_mut(&mut edited).bypass = true;
    commit_candidate(&mut plane, &edited.id.clone(), edited, "secondary");
    let muted: Vec<bool> = processors
        .iter()
        .map(|p| p.muted_sources().contains(&EntityId::new("mic")))
        .collect();
    assert_eq!(muted, vec![true, true, true, false]);
}

/// The cable route has one latch, shared with the user's mute: its Cable input
/// silent in the saved graph, or the user's mute, closes it.
#[test]
fn the_cable_route_latch_follows_its_cable_input_in_the_saved_graph() {
    let mut chain = session(
        "cable-chain",
        vec![
            node("cable-in", NodeKind::VirtualRenderSource),
            node("cable-out", NodeKind::VirtualCaptureSink),
        ],
        &[("cable-in", "cable-out")],
    );
    for node in &mut chain.nodes {
        let bus = if node.kind == NodeKind::VirtualRenderSource {
            "cable-a"
        } else {
            "cable-b"
        };
        node.parameters.insert("busId".into(), json!(bus));
        node.ports = match node.kind {
            NodeKind::VirtualRenderSource => vec![port("out", PortDirection::Output)],
            _ => vec![port("in", PortDirection::Input)],
        };
    }
    let id = chain.id.clone();
    let mut plane = ControlPlane::default();
    plane.insert_session(chain.clone()).unwrap();
    plane.test_cable_route = Some((id.clone(), EntityId::new("cable-in")));
    let latch = |plane: &ControlPlane| plane.test_cable_latch.load(Ordering::SeqCst);
    plane.apply_single_worker_mutes(false);
    assert!(!latch(&plane));
    let mut bypassed = chain.clone();
    bypassed.nodes[0].bypass = true;
    commit_candidate(&mut plane, &id, bypassed, "cable-1");
    assert!(
        latch(&plane),
        "the Cable input is bypassed in the saved graph"
    );
    let mut open = plane.get_session(&id).unwrap().clone();
    open.nodes[0].bypass = false;
    commit_candidate(&mut plane, &id, open, "cable-2");
    assert!(!latch(&plane), "back on");
    plane.privacy_muted = true;
    plane.apply_single_worker_mutes(false);
    assert!(latch(&plane), "the user's mute closes it too");
}

// ---------------------------------------------------------------------------
// The multi-input worker, final round: edits while stopped, Start, downstream
// connections, the other ways to save, and the two calls inside the live
// republish.
// ---------------------------------------------------------------------------

impl Playing {
    fn mic_muted(&self) -> Option<bool> {
        self.plane
            .native_multi_input_worker
            .as_ref()
            .unwrap()
            .input_muted(&EntityId::new("mic"))
    }

    fn mute_mic_out_of_band(&self, muted: bool) {
        assert!(self
            .plane
            .native_multi_input_worker
            .as_ref()
            .unwrap()
            .set_input_muted(&EntityId::new("mic"), muted));
    }
}

/// N3: prepare, bypass the microphone, turn it back on, all while stopped, then
/// Start. The gates follow each save in both directions, so Start finds the
/// microphone open.
#[test]
fn a_microphone_turned_back_on_while_stopped_is_heard_after_start() {
    let mut playing = Playing::prepared_stopped(connected_mixers());
    playing.commit(|s| mic_mut(s).bypass = true);
    assert_eq!(playing.mic_muted(), Some(true), "bypassed while stopped");
    playing.commit(|s| mic_mut(s).bypass = false);
    assert_eq!(
        playing.mic_muted(),
        Some(false),
        "turned back on while stopped"
    );
    playing.plane.session_start(&playing.id.clone()).unwrap();
    assert_eq!(playing.mic_muted(), Some(false), "after Start");
    assert_level("after Start", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
}

/// Start syncs the gates for the multi-input worker as well: a mute left
/// behind out of band, or a bypass the gates missed, is put right.
#[test]
fn start_puts_the_multi_input_gates_right_in_both_directions() {
    let mut playing = Playing::prepared_stopped(connected_mixers());
    let id = playing.id.clone();
    playing.mute_mic_out_of_band(true);
    playing.plane.session_start(&id).unwrap();
    assert_eq!(playing.mic_muted(), Some(false), "the saved graph wants it");
    assert_level("opened by Start", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
    // The other direction: a bypass saved while stopped, then the gate cleared
    // behind the control plane's back.
    let mut playing = Playing::prepared_stopped(connected_mixers());
    playing.commit(|s| mic_mut(s).bypass = true);
    playing.mute_mic_out_of_band(false);
    playing.plane.session_start(&playing.id.clone()).unwrap();
    assert_eq!(
        playing.mic_muted(),
        Some(true),
        "the saved graph silences it"
    );
    assert_level("after Start", &playing.heard(), GAME_LEVEL);
}

/// D1 on the shared worker: a refused save that removes or disables a
/// connection downstream of an input silences that input, though the input's
/// own connection and flags are untouched. A connection that every input
/// shares silences them all.
#[test]
fn a_connection_removed_or_disabled_downstream_silences_the_input_on_the_shared_worker() {
    let disable = |s: &mut Session, from: &str, to: &str| {
        s.edges
            .iter_mut()
            .find(|e| e.source_node.as_str() == from && e.destination_node.as_str() == to)
            .unwrap()
            .enabled = false;
    };
    // Between the Gain and the first Mixer: only the game is cut off.
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        remove_connection(s, "gain", "m1");
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("gain->m1 removed", &playing.heard(), MIC_LEVEL);
    playing.assert_never_above("gain->m1 removed", "out", MIC_LEVEL);
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        disable(s, "gain", "m1");
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("gain->m1 disabled", &playing.heard(), MIC_LEVEL);
    playing.assert_never_above("gain->m1 disabled", "out", MIC_LEVEL);
    // Between the two Mixers: both inputs lose the output.
    let mut playing = Playing::new(connected_mixers());
    let state = playing.commit(|s| {
        disable(s, "m1", "m2");
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired");
    assert_level("m1->m2 disabled", &playing.heard(), 0.0);
    playing.assert_never_above("m1->m2 disabled", "out", 0.0);
    // Back on in a later save: both are heard again.
    let state = playing.commit(|s| disable_back(s, "m1", "m2"));
    assert_eq!(state, "restartRequired");
    assert_level("m1->m2 back", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
}

fn disable_back(s: &mut Session, from: &str, to: &str) {
    s.edges
        .iter_mut()
        .find(|e| e.source_node.as_str() == from && e.destination_node.as_str() == to)
        .unwrap()
        .enabled = true;
}

impl Playing {
    /// The microphone's peak in dBFS as `meters.levels` reports it.
    fn mic_peak_db(&mut self) -> Option<f64> {
        let id = self.id.clone();
        let levels = self.rpc("meters.levels", json!({ "sessionId": id }));
        levels["levels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|level| level["nodeId"] == "mic")
            .and_then(|level| level["peakDb"].as_f64())
    }

    /// Put the saved graph into the state the refused-save tests start from:
    /// the microphone bypassed in a refused save (a new output).
    fn refuse_a_mic_bypass(&mut self) {
        let state = self.commit(|s| {
            mic_mut(s).bypass = true;
            add_second_output(s);
        });
        assert_eq!(state, "restartRequired");
        assert_level("refused", &self.heard(), GAME_LEVEL);
        self.assert_never_above("refused", "out", GAME_LEVEL);
    }
}

/// `nodes.toggle` on top of a refused save, and the level the meters report.
#[test]
fn nodes_toggle_keeps_the_microphone_silent_and_the_meter_at_the_floor() {
    let mut playing = Playing::new(connected_mixers());
    // A refused save that changes nothing about the microphone.
    let state = playing.commit(add_second_output);
    assert_eq!(state, "restartRequired");
    assert_level("refused", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
    let id = playing.id.clone();
    playing.reset_highest();
    playing.rpc(
        "nodes.toggle",
        json!({ "sessionId": id, "node": "mic", "target": "bypass", "idempotencyKey": "toggle-1" }),
    );
    assert!(playing
        .saved()
        .nodes
        .iter()
        .any(|n| n.id.as_str() == "mic" && n.bypass));
    assert_level("toggled", &playing.heard(), GAME_LEVEL);
    playing.assert_never_above("toggled", "out", GAME_LEVEL);
    let peak = playing.mic_peak_db().expect("the microphone is metered");
    assert!(
        peak <= -119.0,
        "a bypassed microphone must read the floor, not {peak} dB"
    );
    // And back.
    playing.rpc(
        "nodes.toggle",
        json!({ "sessionId": id, "node": "mic", "target": "bypass", "idempotencyKey": "toggle-2" }),
    );
    assert_level("toggled back", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
    assert!(playing.mic_peak_db().unwrap() > -20.0);
}

/// `graph.undoPlan` then `graph.commit`: undoing the refused save that bypassed
/// the microphone brings it back; undoing a later one leaves it bypassed.
#[test]
fn undo_follows_the_saved_graph_after_a_refused_save() {
    let mut playing = Playing::new(connected_mixers());
    playing.refuse_a_mic_bypass();
    // A later refused save, then its undo: the saved graph goes back to the
    // one with the microphone bypassed, which the worker never played.
    let state = playing.commit(|s| set_gain_db(s, -6.0));
    assert_eq!(state, "restartRequired");
    assert_level("refused again", &playing.heard(), GAME_LEVEL);
    let id = playing.id.clone();
    // Undo the gain change: the microphone stays bypassed.
    playing.reset_highest();
    let revision = playing.saved().revision;
    let plan = playing.rpc(
        "graph.undoPlan",
        json!({ "sessionId": id, "baseRevision": revision }),
    );
    playing.rpc(
        "graph.commit",
        json!({
            "planId": plan["planId"], "baseRevision": revision,
            "idempotencyKey": "undo-1", "acknowledgments": plan["warnings"],
        }),
    );
    assert!(playing
        .saved()
        .nodes
        .iter()
        .any(|n| n.id.as_str() == "mic" && n.bypass));
    assert_level("undo of the output", &playing.heard(), GAME_LEVEL);
    playing.assert_never_above("undo of the output", "out", GAME_LEVEL);
    // Undo a refused save that bypassed the microphone: it is heard again.
    let mut playing = Playing::new(connected_mixers());
    playing.refuse_a_mic_bypass();
    let revision = playing.saved().revision;
    let plan = playing.rpc(
        "graph.undoPlan",
        json!({ "sessionId": id, "baseRevision": revision }),
    );
    playing.rpc(
        "graph.commit",
        json!({
            "planId": plan["planId"], "baseRevision": revision,
            "idempotencyKey": "undo-2", "acknowledgments": plan["warnings"],
        }),
    );
    assert!(playing
        .saved()
        .nodes
        .iter()
        .any(|n| n.id.as_str() == "mic" && !n.bypass));
    assert_level(
        "undo of the bypass",
        &playing.heard(),
        MIC_LEVEL + GAME_LEVEL,
    );
}

/// `graph.restorePlan` of a saved version, committed over a refused save.
#[test]
fn restoring_a_saved_version_follows_it_after_a_refused_save() {
    let mut playing = Playing::new(connected_mixers());
    let all_on = playing.saved().revision;
    assert_eq!(playing.commit(|s| mic_mut(s).bypass = true), "applied");
    let bypassed = playing.saved().revision;
    playing.commit(add_second_output);
    assert_level("refused", &playing.heard(), GAME_LEVEL);
    let id = playing.id.clone();
    let versions = playing.rpc("graph.versions", json!({ "sessionId": id }));
    let listed: Vec<u64> = versions["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["revision"].as_u64())
        .collect();
    assert!(
        listed.contains(&all_on) && listed.contains(&bypassed),
        "versions {listed:?} must hold {all_on} and {bypassed}"
    );
    // Restore the version with the microphone on: it is heard again.
    for (revision, expected, label) in [
        (
            all_on,
            MIC_LEVEL + GAME_LEVEL,
            "restored with the microphone on",
        ),
        (
            bypassed,
            GAME_LEVEL,
            "restored with the microphone bypassed",
        ),
    ] {
        playing.reset_highest();
        let base = playing.saved().revision;
        let plan = playing.rpc(
            "graph.restorePlan",
            json!({ "sessionId": id, "baseRevision": base, "revision": revision }),
        );
        playing.rpc(
            "graph.commit",
            json!({
                "planId": plan["planId"], "baseRevision": base,
                "idempotencyKey": format!("restore-{revision}"),
                "acknowledgments": plan["warnings"],
            }),
        );
        assert_level(label, &playing.heard(), expected);
        if expected == GAME_LEVEL {
            playing.assert_never_above(label, "out", GAME_LEVEL);
        }
    }
}

/// The attach-time sync: a worker built from a graph with every input on is
/// attached while the saved graph has the microphone bypassed (an edit between
/// preparation and attachment). It plays without the microphone from the first
/// block.
#[test]
fn a_worker_attached_after_the_microphone_was_bypassed_is_silent_at_once() {
    let mut saved = connected_mixers();
    mic_mut(&mut saved).bypass = true;
    let mut playing = Playing::with_graph(saved, connected_mixers());
    assert_eq!(playing.mic_muted(), Some(true));
    assert_level("attached", &playing.heard(), GAME_LEVEL);
}

/// The two syncs inside the live republish. Before the graph is built, a mute
/// the worker lost is put back, so a publication that fails still leaves the
/// saved graph's silence. After the swap, the gates follow the saved graph.
#[test]
fn the_republish_puts_the_gates_right_before_and_after_the_swap() {
    // Before: a failing publication (a new output the worker cannot take).
    let mut saved = connected_mixers();
    mic_mut(&mut saved).bypass = true;
    let mut playing = Playing::with_graph(saved.clone(), saved.clone());
    playing.mute_mic_out_of_band(false);
    let mut candidate = saved.clone();
    add_second_output(&mut candidate);
    let id = playing.id.clone();
    let generation = playing.plane.runtimes[&id].generation();
    let refused = playing.plane.republish_running_native_graph(
        &id,
        generation,
        LiveEdit::Structural,
        None,
        Some(&candidate),
    );
    assert!(refused.is_err(), "a new output cannot be swapped in live");
    assert_eq!(
        playing.mic_muted(),
        Some(true),
        "the failed publication must still leave the saved graph's mute"
    );
    // After: the swap succeeds and the saved graph has everything on.
    let mut playing = Playing::new(connected_mixers());
    playing.mute_mic_out_of_band(true);
    let saved = playing.saved();
    let id = playing.id.clone();
    let generation = playing.plane.runtimes[&id].generation();
    playing
        .plane
        .republish_running_native_graph(
            &id,
            generation,
            LiveEdit::ParametersOnly,
            None,
            Some(&saved),
        )
        .expect("the same graph swaps in live");
    assert_eq!(
        playing.mic_muted(),
        Some(false),
        "the swap must open what the saved graph turns on"
    );
    assert_level("republished", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
}

/// A refused save that bypasses the microphone must never restart the route:
/// the restart would stop it and Play would refuse the bypassed input. The
/// decision does not depend on the owner's device-restart setting, and the
/// route, its worker and the silence stay as they were.
#[test]
fn a_save_bypassing_the_microphone_never_restarts_the_route_whatever_the_setting() {
    for allowed in [None, Some(true), Some(false)] {
        let mut playing = Playing::new(connected_mixers());
        playing.plane.active_device_restart_allowed = allowed;
        let state = playing.commit(|s| {
            mic_mut(s).bypass = true;
            add_second_output(s);
        });
        assert_eq!(state, "restartRequired", "setting {allowed:?}");
        assert!(
            playing.plane.runtimes[&playing.id].state() == RuntimeState::Running,
            "setting {allowed:?}: the route keeps playing"
        );
        assert!(
            playing.plane.native_multi_input_worker.is_some(),
            "setting {allowed:?}: the worker stays attached"
        );
        assert_level(
            &format!("setting {allowed:?}"),
            &playing.heard(),
            GAME_LEVEL,
        );
    }
}

/// The restart decision on its own, which opens nothing: held for a refused
/// input or the owner's veto, free to restart only when nothing is held. (The
/// test above never reaches a restart, so it cannot open a device; this one
/// is the proof of why.)
#[test]
fn the_restart_is_held_for_an_input_play_would_refuse_or_the_owners_veto() {
    for (allowed, bypass, held) in [
        (None, false, false),
        (Some(true), false, false),
        (Some(false), false, true),
        (None, true, true),
        (Some(true), true, true),
        (Some(false), true, true),
    ] {
        let mut saved = connected_mixers();
        mic_mut(&mut saved).bypass = bypass;
        let mut playing = Playing::with_graph(saved.clone(), saved);
        playing.plane.active_device_restart_allowed = allowed;
        assert_eq!(
            playing.plane.multi_input_restart_held(&playing.id),
            held,
            "setting {allowed:?}, mic bypassed {bypass}"
        );
    }
}

/// F29: a Recorder in the chain before connected Mixers. The worker's own mute
/// silences the microphone whatever the compiled graph does behind it.
#[test]
fn a_microphone_through_a_recorder_and_connected_mixers_is_silent_when_bypassed() {
    let saved = session(
        "recorder-connected",
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("rec", NodeKind::Recorder),
            node("m1", NodeKind::Mixer),
            node("m2", NodeKind::Mixer),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "rec"), ("rec", "m1"), ("m1", "m2"), ("m2", "out")],
    );
    let mut playing = Playing::new(saved);
    assert_level("as saved", &playing.heard(), MIC_LEVEL);
    assert_eq!(playing.commit(|s| mic_mut(s).bypass = true), "applied");
    assert_level("bypassed", &playing.heard(), 0.0);
    assert_eq!(playing.commit(|s| mic_mut(s).bypass = false), "applied");
    assert_level("back on", &playing.heard(), MIC_LEVEL);
}

/// The pipeline watch (item 3 of the plugin-delay review): late windows on a
/// playing route deepen its plugin pipelines through the live republish, with
/// no commit behind it, and every state in which that would lose something is
/// left alone.
mod pipeline_watch_plane {
    use super::*;
    use crate::pipeline_watch::{Counters, Verdict, WINDOW};
    use std::time::Instant;

    /// Counters of one route read once a second, late by a share.
    struct Reading {
        now: Instant,
        counters: Counters,
    }

    impl Reading {
        fn new() -> Self {
            Self {
                now: Instant::now(),
                counters: Counters {
                    bridges: 1,
                    ..Counters::default()
                },
            }
        }

        fn judge(&mut self, playing: &mut Playing, late_per_mille: u64, blocked: bool) {
            self.counters.due_calls += 375;
            self.counters.due_misses += 375 * late_per_mille / 1000;
            self.counters.round_trip_micros = 4_000;
            self.now += WINDOW;
            let id = playing.id.clone();
            playing
                .plane
                .judge_route(&id, self.now, self.counters, vec!["plugin".into()], blocked);
        }

        /// The first reading opens the window; three late ones make a step.
        fn three_late_windows(&mut self, playing: &mut Playing, blocked: bool) {
            self.judge(playing, 0, blocked);
            for _ in 0..3 {
                self.judge(playing, 300, blocked);
            }
        }
    }

    fn revision_and_generation(playing: &Playing) -> (u64, u64) {
        (
            playing.saved().revision,
            playing.plane.runtimes[&playing.id].generation(),
        )
    }

    #[test]
    fn late_windows_deepen_the_route_by_a_republish_that_commits_nothing() {
        let mut playing = Playing::new(connected_mixers());
        let id = playing.id.clone();
        let before = revision_and_generation(&playing);
        let base = playing.plane.route_depth(&id);
        let mut reading = Reading::new();
        reading.three_late_windows(&mut playing, false);
        assert_eq!(playing.plane.route_depth(&id), base + 1);
        let report = playing.plane.pipeline_report(&id);
        assert_eq!((report.added_quanta, report.state()), (1, "deepened"));
        // No save happened: the same revision, the same generation, and the
        // route plays what it played.
        assert_eq!(revision_and_generation(&playing), before);
        assert_level("deepened", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
        // Every later bridge start reads the deeper figure (an edit, a
        // Hold-to-compare): it is part of the route, not of the step.
        assert_eq!(playing.plane.route_depth(&id), base + 1);
        // Stopping the route takes what the watch learned with it.
        playing.plane.runtimes.get_mut(&id).unwrap().stop();
        playing.plane.service_pipeline_watch(reading.now);
        assert_eq!(playing.plane.route_depth(&id), base);
    }

    #[test]
    fn a_refused_deeper_route_keeps_the_old_graph_and_ends_in_a_verdict() {
        let mut playing = Playing::new(connected_mixers());
        let id = playing.id.clone();
        let base = playing.plane.route_depth(&id);
        playing.plane.live_publication_refused = true;
        let mut reading = Reading::new();
        reading.three_late_windows(&mut playing, false);
        assert_eq!(playing.plane.route_depth(&id), base, "the step is undone");
        assert_eq!(
            playing.plane.pipeline_report(&id).state(),
            Verdict::CouldNotDeepen.label()
        );
        assert_level("old graph", &playing.heard(), MIC_LEVEL + GAME_LEVEL);
        // No loop: the verdict holds however late the route stays.
        let before = revision_and_generation(&playing);
        for _ in 0..30 {
            reading.judge(&mut playing, 900, false);
        }
        assert_eq!(playing.plane.route_depth(&id), base);
        assert_eq!(revision_and_generation(&playing), before);
    }

    #[test]
    fn nothing_is_replaced_while_muted_compared_stale_or_a_plugin_is_down() {
        for gate in [
            "privacy mute",
            "held comparison",
            "stale graph",
            "plugin down",
        ] {
            let mut playing = Playing::new(connected_mixers());
            let id = playing.id.clone();
            let base = playing.plane.route_depth(&id);
            match gate {
                "privacy mute" => playing.plane.privacy_muted = true,
                "stale graph" => {
                    playing.plane.live_graph_stale.insert(id.clone());
                }
                "held comparison" => {
                    playing.plane.comparison.insert(
                        id.clone(),
                        crate::compare::Comparison::held(
                            Vec::new(),
                            Instant::now() + std::time::Duration::from_secs(30),
                        ),
                    );
                }
                _ => {}
            }
            let mut reading = Reading::new();
            for _ in 0..3 {
                reading.three_late_windows(&mut playing, gate == "plugin down");
            }
            assert_eq!(playing.plane.route_depth(&id), base, "{gate}");
            assert_eq!(playing.plane.pipeline_report(&id).state(), "ok", "{gate}");
        }
    }

    #[test]
    fn a_pass_nested_in_a_request_only_looks() {
        let mut playing = Playing::new(connected_mixers());
        playing.plane.audio_service_nesting = 1;
        playing.plane.service_pipeline_watch(Instant::now());
        assert!(playing.plane.pipeline_watch_sampled_at.is_none());
        playing.plane.audio_service_nesting = 0;
        playing.plane.service_pipeline_watch(Instant::now());
        assert!(playing.plane.pipeline_watch_sampled_at.is_some());
    }
}

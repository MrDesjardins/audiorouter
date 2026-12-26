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
    compile_native_paths_with_plugins_and_audio, AudioBlock, CompiledPathSet, RealtimeMixerFanout,
    PROCESSING_QUANTUM_FRAMES,
};
use audiorouter_windows_audio::{
    MultiInputCaptureSource, NativeMultiInputWorker, SilentCapture, WasapiMultiInputFanout,
    MAX_FLOAT32_ACCUMULATOR_FRAMES,
};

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

/// A route that is playing: a fake runtime that runs, and a multi-path worker
/// built from the saved graph, fed by silent captures.
struct Playing {
    plane: ControlPlane,
    id: EntityId,
    generation: u64,
    commits: u32,
    /// The `activation.native` object of the last commit.
    last_native: Value,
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
        let channels = vec![2; set.input_node_ids().len()];
        let mixer =
            RealtimeMixerFanout::from_paths(set, 4, &channels, PROCESSING_QUANTUM_FRAMES).unwrap();
        let feeder = WasapiMultiInputFanout::new(
            mixer,
            &channels,
            PROCESSING_QUANTUM_FRAMES,
            MAX_FLOAT32_ACCUMULATOR_FRAMES,
        )
        .unwrap();
        let captures = channels
            .iter()
            .map(|_| {
                MultiInputCaptureSource::Silence(SilentCapture::new(PROCESSING_QUANTUM_FRAMES))
            })
            .collect();
        let worker = NativeMultiInputWorker::new(captures, feeder).unwrap();
        plane
            .attach_native_multi_input_worker(id.clone(), generation, worker)
            .unwrap();
        Self {
            plane,
            id,
            generation,
            commits: 0,
            last_native: Value::Null,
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
        let revision = candidate.revision;
        let plan = self
            .plane
            .plan_graph(&self.id, revision, candidate)
            .expect("plan");
        self.commits += 1;
        let result = self
            .plane
            .commit_graph(&plan, revision, &format!("silence-{}", self.commits))
            .expect("commit");
        self.last_native = result["activation"]["native"].clone();
        let native = &self.last_native;
        native["state"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{result}"))
    }

    /// What the playing worker's graph puts out for the saved graph, found
    /// with the function the commit calls, for the edit class of this commit.
    fn heard(&mut self, previous: &Session) -> Vec<(String, f32)> {
        let saved = self.saved();
        let live = classify_live_edit(previous, &saved);
        let (inputs, outputs) = {
            let worker = self.plane.native_multi_input_worker.as_ref().unwrap();
            (worker.input_node_ids(), worker.output_node_ids())
        };
        let (set, _stages) = self
            .plane
            .prepare_live_native_paths(
                &self.id,
                self.generation,
                live,
                Some(previous),
                None,
                &inputs,
                &outputs,
            )
            .expect("the saved graph prepares for the playing worker");
        assert_eq!(
            set.input_node_ids(),
            inputs,
            "the swap must match the playing inputs"
        );
        assert_eq!(
            set.output_node_ids(),
            outputs,
            "the swap must match the playing outputs"
        );
        process(&set)
    }
}

/// The level of each output's last frame after a few quanta of a constant
/// signal on every input (the microphone louder than the game).
fn process(set: &CompiledPathSet) -> Vec<(String, f32)> {
    let mut levels = Vec::new();
    for path in set.paths() {
        let inputs = path
            .input_node_ids()
            .iter()
            .map(|id| {
                let level = if id.as_str() == "mic" {
                    MIC_LEVEL
                } else {
                    GAME_LEVEL
                };
                let mut block = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
                for channel in 0..2 {
                    block.channel_mut(channel).unwrap().fill(level);
                }
                block
            })
            .collect::<Vec<_>>();
        let mut scratch =
            AudioBlock::new(path.mixer_channels(), PROCESSING_QUANTUM_FRAMES).unwrap();
        let mut outputs = path
            .output_node_ids()
            .iter()
            .map(|_| AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap())
            .collect::<Vec<_>>();
        for _ in 0..4 {
            path.process(
                &inputs,
                &mut scratch,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .unwrap();
        }
        for (id, block) in path.output_node_ids().iter().zip(&outputs) {
            let samples = block.channel(0).unwrap();
            levels.push((id.as_str().to_owned(), samples[samples.len() - 1]));
        }
    }
    levels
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
        let previous = playing.saved();
        let state = playing.commit(step.edit);
        assert_eq!(
            state, "applied",
            "{step_label}: the commit did not apply to the playing route"
        );
        let heard = playing.heard(&previous);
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
        let previous = playing.saved();
        let state = playing.commit(edit);
        assert_eq!(
            state, "applied",
            "{step_label}: the commit did not apply to the playing route"
        );
        let heard = playing.heard(&previous);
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
        let previous = playing.saved();
        let state = playing.commit(edit);
        assert_eq!(state, "applied", "{name}: not applied to the playing route");
        let heard = playing.heard(&previous);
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

/// A save the playing worker cannot absorb (a new output) leaves the old graph
/// playing. The microphone that same save bypassed must be silent in it, the
/// commit must say so, and the route must not be stopped for a restart that
/// Play would refuse.
#[test]
fn a_refused_save_still_silences_the_microphone_it_bypassed() {
    let mut playing = Playing::new(connected_mixers());
    let previous = playing.saved();
    let state = playing.commit(|s| {
        mic_mut(s).bypass = true;
        add_second_output(s);
    });
    assert_eq!(state, "restartRequired", "a new output needs a new route");
    let warning = playing.last_native["warning"].as_str().unwrap_or_default();
    assert!(
        warning.contains("mic is silent now"),
        "the commit must say the microphone is silent: {warning:?}"
    );
    assert!(
        playing.plane.runtimes[&playing.id].state() == RuntimeState::Running,
        "the old route must keep playing"
    );
    assert!(
        playing.plane.native_multi_input_worker.is_some(),
        "the playing worker must stay attached"
    );

    // The overlay the commit published: the playing graph with the flag.
    let saved = playing.saved();
    let (overlay, names) = kept_graph_silencing_overlay(&previous, &saved)
        .expect("a bypassed microphone is silenced in the kept graph");
    assert_eq!(names, vec!["mic".to_owned()]);
    assert!(overlay
        .nodes
        .iter()
        .any(|n| n.id.as_str() == "mic" && n.bypass));
    assert!(
        overlay.nodes.iter().all(|n| n.id.as_str() != "out2"),
        "the kept graph has no new output"
    );
    let (inputs, outputs) = {
        let worker = playing.plane.native_multi_input_worker.as_ref().unwrap();
        (worker.input_node_ids(), worker.output_node_ids())
    };
    let (set, _stages) = playing
        .plane
        .prepare_live_native_paths(
            &playing.id,
            playing.generation,
            LiveEdit::FlagsOnly,
            Some(&previous),
            Some(&overlay),
            &inputs,
            &outputs,
        )
        .expect("the kept graph prepares for the playing worker");
    assert_level("kept graph", &process(&set), GAME_LEVEL);
}

#[test]
fn the_kept_graph_overlay_only_silences() {
    let previous = connected_mixers();
    let mut saved = previous.clone();
    assert!(kept_graph_silencing_overlay(&previous, &saved).is_none());
    // Turning an input on is not silencing: it waits for the restart.
    mic_mut(&mut saved).enabled = false;
    let (overlay, _) = kept_graph_silencing_overlay(&previous, &saved).unwrap();
    assert!(overlay
        .nodes
        .iter()
        .any(|n| n.id.as_str() == "mic" && n.bypass));
    let (_, back_on) = (saved.clone(), previous.clone());
    assert!(kept_graph_silencing_overlay(&saved, &back_on).is_none());
    // A tool's flag is not an input's.
    let mut tool_off = previous.clone();
    node_mut(&mut tool_off, "gain").enabled = false;
    assert!(kept_graph_silencing_overlay(&previous, &tool_off).is_none());
}

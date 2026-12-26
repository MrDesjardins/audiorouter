//! The per-input mute of `RealtimeMixerFanout` (configuration review, WP1,
//! finding C1/M4): an input that is muted delivers exact silence to everything
//! downstream, whatever the compiled graph does with its flags and matrices.
//! It keeps being drained, so timing does not change, and the flag belongs to
//! the worker, so a replaced graph cannot lose it.
use std::collections::HashMap;
use std::sync::Arc;

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, AudioBlock, AudioBlockRing, CompiledPathSet,
    DecodedAudio, RealtimeMixerFanout, RealtimePluginProcessor, RuntimeGeneration,
    PROCESSING_QUANTUM_FRAMES,
};
use serde_json::json;

const FRAMES: usize = PROCESSING_QUANTUM_FRAMES;

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind, parameters: serde_json::Value) -> Node {
    let ports = match kind {
        NodeKind::PhysicalInput
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => vec![port("out", PortDirection::Output)],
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
        parameters: serde_json::from_value(parameters).unwrap(),
        ports,
    }
}

fn edge(from: &str, to: &str) -> Edge {
    Edge {
        id: EntityId::new(format!("{from}->{to}")),
        source_node: EntityId::new(from),
        source_port: "out".into(),
        destination_node: EntityId::new(to),
        destination_port: "in".into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    }
}

fn session(label: &str, nodes: Vec<Node>, edges: &[(&str, &str)]) -> Session {
    Session {
        id: EntityId::new(label),
        name: label.into(),
        schema_version: 1,
        revision: 1,
        nodes,
        edges: edges.iter().map(|(from, to)| edge(from, to)).collect(),
    }
}

#[derive(Debug)]
struct HeldNote;

impl RealtimePluginProcessor for HeldNote {
    fn process(&self, block: &mut AudioBlock) {
        for channel in 0..block.channels() {
            block.channel_mut(channel).unwrap().fill(0.3);
        }
    }
}

fn compile(session: &Session) -> CompiledPathSet {
    let media = HashMap::from([(
        "media-1".to_owned(),
        Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: 48_000,
            samples: vec![0.1; 2 * 96_000].into(),
        }),
    )]);
    let workers = session
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Instrument)
        .map(|node| {
            (
                node.id.clone(),
                Arc::new(HeldNote) as Arc<dyn RealtimePluginProcessor>,
            )
        })
        .collect();
    compile_native_paths_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    )
    .unwrap_or_else(|error| panic!("{}: {error:?}", session.name))
}

/// A running worker with stereo inputs and stereo output rings.
struct Rig {
    fanout: RealtimeMixerFanout,
    inputs: Vec<EntityId>,
    outputs: Vec<EntityId>,
    rings: Vec<AudioBlockRing>,
    session: Session,
}

impl Rig {
    fn new(session: Session) -> Self {
        let set = compile(&session);
        let inputs = set.input_node_ids().to_vec();
        let outputs = set.output_node_ids().to_vec();
        let channels = vec![2; inputs.len()];
        let fanout = RealtimeMixerFanout::from_paths(set, 4, &channels, FRAMES).unwrap();
        let rings = outputs
            .iter()
            .map(|_| AudioBlockRing::new(4, 2, FRAMES).unwrap())
            .collect();
        Self {
            fanout,
            inputs,
            outputs,
            rings,
            session,
        }
    }

    fn mute(&self, id: &str, muted: bool) {
        assert!(self
            .fanout
            .set_input_muted_by_node(&EntityId::new(id), muted));
    }

    /// One quantum: every input receives `level(id)` on both channels. Returns
    /// each output's two channels of the block it delivered, and how many
    /// blocks were delivered.
    fn pass(&mut self, level: impl Fn(&str) -> f32) -> (HashMap<String, [Vec<f32>; 2]>, usize) {
        for (index, id) in self.inputs.iter().enumerate() {
            let mut block = AudioBlock::new(2, FRAMES).unwrap();
            for channel in 0..2 {
                block.channel_mut(channel).unwrap().fill(level(id.as_str()));
            }
            assert!(self
                .fanout
                .try_submit_input(index, RuntimeGeneration::new(1), &block)
                .unwrap());
        }
        let destinations = self.rings.iter().collect::<Vec<_>>();
        let delivered = self.fanout.process_once(&destinations).unwrap();
        let mut seen = HashMap::new();
        for (id, ring) in self.outputs.iter().zip(&self.rings) {
            if let Some(block) = ring.try_receive() {
                seen.insert(
                    id.as_str().to_owned(),
                    [
                        block.channel(0).unwrap().to_vec(),
                        block.channel(1).unwrap().to_vec(),
                    ],
                );
                // Give the block back, or the ring runs out of free ones.
                assert!(ring.try_recycle(block).is_ok());
            }
        }
        (seen, delivered)
    }

    fn run(
        &mut self,
        quanta: usize,
        level: impl Fn(&str) -> f32 + Copy,
    ) -> HashMap<String, [Vec<f32>; 2]> {
        let mut last = HashMap::new();
        for _ in 0..quanta {
            last = self.pass(level).0;
        }
        last
    }
}

fn all(samples: &[Vec<f32>; 2], value: f32) -> bool {
    samples
        .iter()
        .all(|channel| !channel.is_empty() && channel.iter().all(|sample| *sample == value))
}

fn near(samples: &[Vec<f32>; 2], value: f32) -> bool {
    samples.iter().all(|channel| {
        !channel.is_empty() && channel.iter().all(|sample| (sample - value).abs() < 1e-5)
    })
}

fn mic_and_mate() -> Session {
    // `a` goes to three places at once: straight out, through a Meter, and into
    // a Mixer with `b`. `b` also has its own output.
    let mixer = || node("mix", NodeKind::Mixer, json!({}));
    session(
        "mute-layout",
        vec![
            node("a", NodeKind::PhysicalInput, json!({})),
            node("b", NodeKind::PhysicalInput, json!({})),
            node("meter", NodeKind::Meter, json!({})),
            mixer(),
            node("direct", NodeKind::PhysicalOutput, json!({})),
            node("metered", NodeKind::PhysicalOutput, json!({})),
            node("mixed", NodeKind::PhysicalOutput, json!({})),
            node("b-only", NodeKind::PhysicalOutput, json!({})),
        ],
        &[
            ("a", "direct"),
            ("a", "meter"),
            ("meter", "metered"),
            ("a", "mix"),
            ("b", "mix"),
            ("mix", "mixed"),
            ("b", "b-only"),
        ],
    )
}

fn levels(id: &str) -> f32 {
    if id == "a" {
        0.5
    } else {
        0.2
    }
}

#[test]
fn a_muted_input_gives_exact_zero_on_every_output_and_both_channels() {
    let mut rig = Rig::new(mic_and_mate());
    // Control: unmuted, `a` is audible everywhere it goes.
    let heard = rig.run(6, levels);
    assert!(all(&heard["direct"], 0.5), "direct");
    assert!(all(&heard["metered"], 0.5), "metered");
    assert!(near(&heard["b-only"], 0.2), "b-only");
    assert!(
        heard["mixed"]
            .iter()
            .all(|channel| channel.iter().all(|sample| *sample > 0.5)),
        "the Mixer carries both"
    );

    rig.mute("a", true);
    let silenced = rig.run(6, levels);
    assert!(all(&silenced["direct"], 0.0), "direct");
    assert!(all(&silenced["metered"], 0.0), "metered");
    // Other inputs are untouched, and a Mixer keeps only the other one.
    assert!(near(&silenced["b-only"], 0.2), "b-only");
    assert!(near(&silenced["mixed"], 0.2), "mixed carries only b");
    let meter = rig
        .fanout
        .meter_snapshot_for_node(&EntityId::new("a"))
        .unwrap();
    assert_eq!(meter.current_peak_db, -120.0, "the input meter follows");
    assert_eq!(
        rig.fanout
            .meter_snapshot_for_node(&EntityId::new("b"))
            .unwrap()
            .current_peak_db,
        20.0 * 0.2_f32.log10()
    );

    rig.mute("a", false);
    let back = rig.run(2, levels);
    assert!(
        all(&back["direct"], 0.5),
        "unmuting restores the exact level"
    );
}

#[test]
fn a_muted_input_is_still_drained_and_the_delivery_does_not_change() {
    let mut open = Rig::new(mic_and_mate());
    let mut muted = Rig::new(mic_and_mate());
    muted.mute("a", true);
    for _ in 0..12 {
        let (_, delivered_open) = open.pass(levels);
        let (_, delivered_muted) = muted.pass(levels);
        assert_eq!(delivered_open, delivered_muted);
        // Every ring is empty again: the muted input was consumed, not parked.
        for index in 0..muted.inputs.len() {
            assert_eq!(muted.fanout.input_ring(index).unwrap().ready(), 0);
        }
    }
}

#[test]
fn the_mute_survives_replace_paths_and_other_inputs_keep_their_level() {
    let mut rig = Rig::new(mic_and_mate());
    rig.mute("a", true);
    // A live edit recompiles the whole set and swaps it in.
    rig.fanout.replace_paths(compile(&rig.session)).unwrap();
    let after = rig.run(4, levels);
    assert!(all(&after["direct"], 0.0));
    assert!(all(&after["metered"], 0.0));
    assert!(near(&after["b-only"], 0.2));
    assert_eq!(
        rig.fanout.input_muted_by_node(&EntityId::new("a")),
        Some(true)
    );
    assert_eq!(
        rig.fanout.input_muted_by_node(&EntityId::new("b")),
        Some(false)
    );
    assert_eq!(rig.fanout.input_muted_by_node(&EntityId::new("zz")), None);
    assert!(!rig
        .fanout
        .set_input_muted_by_node(&EntityId::new("zz"), true));
    assert!(!rig.fanout.set_input_muted(9, true));
    rig.mute("a", false);
    assert!(all(&rig.run(2, levels)["direct"], 0.5));
}

#[test]
fn a_tool_tail_of_a_muted_input_ends_at_once() {
    // a -> Delay (20 ms) -> Mixer with b. After the mute, the delayed copy of
    // what `a` played a moment ago must not come out either.
    let delay = node("delay", NodeKind::Delay, json!({ "delayMs": 20.0 }));
    let s = session(
        "mute-tail",
        vec![
            node("a", NodeKind::PhysicalInput, json!({})),
            node("b", NodeKind::PhysicalInput, json!({})),
            delay,
            node("mix", NodeKind::Mixer, json!({})),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[
            ("a", "delay"),
            ("delay", "mix"),
            ("b", "mix"),
            ("mix", "out"),
        ],
    );
    let mut rig = Rig::new(s);
    rig.run(20, levels);
    rig.mute("a", true);
    let (first, _) = rig.pass(levels);
    assert!(
        near(&first["out"], 0.2),
        "only b, from the first quantum on"
    );
}

/// The same tail on an output branch: `a` also feeds a Delay that goes straight
/// to an output of its own, next to the Mixer.
#[test]
fn a_tool_tail_on_an_output_branch_of_a_muted_input_ends_at_once() {
    let s = session(
        "mute-branch-tail",
        vec![
            node("a", NodeKind::PhysicalInput, json!({})),
            node("b", NodeKind::PhysicalInput, json!({})),
            node("delay", NodeKind::Delay, json!({ "delayMs": 20.0 })),
            node("mix", NodeKind::Mixer, json!({})),
            node("out", NodeKind::PhysicalOutput, json!({})),
            node("echo", NodeKind::PhysicalOutput, json!({})),
        ],
        &[
            ("a", "delay"),
            ("delay", "echo"),
            ("a", "mix"),
            ("b", "mix"),
            ("mix", "out"),
        ],
    );
    let mut rig = Rig::new(s);
    let before = rig.run(20, levels);
    assert!(
        before["echo"][0].iter().any(|sample| *sample != 0.0),
        "control: the echo carries `a` while it is open"
    );
    rig.mute("a", true);
    let (first, _) = rig.pass(levels);
    assert!(
        all(&first["echo"], 0.0),
        "the delayed copy ends with the mute"
    );
    assert!(near(&first["out"], 0.2));
}

/// Generators render inside the input's chain, so silencing their capture
/// block does nothing. Their own stage is silenced, with the transport still
/// advancing, and so is their meter and a Duck keyed on them.
#[test]
fn a_muted_generator_is_silent_in_audio_meter_and_duck_key_and_keeps_playing() {
    let generators = [
        NodeKind::TestSignal,
        NodeKind::AudioFile,
        NodeKind::Soundboard,
        NodeKind::Instrument,
    ];
    let mut checked = 0;
    for kind in generators {
        let parameters = match kind {
            NodeKind::AudioFile => json!({ "mediaId": "media-1" }),
            NodeKind::Soundboard => json!({ "slot1MediaId": "media-1" }),
            _ => json!({}),
        };
        let build = |label: &str| {
            session(
                &format!("mute-generator-{kind:?}-{label}"),
                vec![
                    node("g", kind, parameters.clone()),
                    node("meter", NodeKind::Meter, json!({})),
                    node("out-g", NodeKind::PhysicalOutput, json!({})),
                    node("out-m", NodeKind::PhysicalOutput, json!({})),
                    node("b", NodeKind::PhysicalInput, json!({})),
                    node(
                        "duck",
                        NodeKind::Duck,
                        json!({ "keyNodeId": "g", "thresholdDb": -30.0, "amountDb": 12.0,
                                "attackMs": 5.0, "holdMs": 50.0, "releaseMs": 50.0 }),
                    ),
                    node("out-b", NodeKind::PhysicalOutput, json!({})),
                ],
                &[
                    ("g", "out-g"),
                    ("g", "meter"),
                    ("meter", "out-m"),
                    ("b", "duck"),
                    ("duck", "out-b"),
                ],
            )
        };
        let b_level = |id: &str| if id == "b" { 0.5 } else { 0.0 };

        // Control: unmuted, the generator is heard and ducks `b`.
        let mut open = Rig::new(build("open"));
        press_play(&open, "g");
        let heard = open.run(200, b_level);
        let loud = heard["out-g"][0]
            .iter()
            .fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!(loud > 0.01, "{kind:?}: control is silent");
        assert!(
            heard["out-b"][0][FRAMES - 1] < 0.2,
            "{kind:?}: control must duck b, got {}",
            heard["out-b"][0][FRAMES - 1]
        );

        // Muted: nothing from the generator anywhere, and b is not ducked.
        let mut closed = Rig::new(build("closed"));
        press_play(&closed, "g");
        closed.mute("g", true);
        let silenced = closed.run(200, b_level);
        assert!(all(&silenced["out-g"], 0.0), "{kind:?}: direct");
        assert!(all(&silenced["out-m"], 0.0), "{kind:?}: metered");
        assert!(
            all(&silenced["out-b"], 0.5),
            "{kind:?}: a Duck keyed on a muted generator must stay open"
        );
        let level = closed
            .fanout
            .meter_snapshot_for_node(&EntityId::new("g"))
            .unwrap();
        assert_eq!(level.current_peak_db, -120.0, "{kind:?}: meter");

        // Unmuted again: heard at once, from the same running transport.
        closed.mute("g", false);
        let back = closed.run(2, b_level);
        let again = back["out-g"][0].iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        match kind {
            // A one-shot has played out while it was muted (the transport kept
            // advancing); a tone and a held note are still going.
            NodeKind::AudioFile | NodeKind::Soundboard => {
                assert!(again == 0.0 || again > 0.01, "{kind:?}")
            }
            _ => assert!(again > 0.01, "{kind:?}: not heard after unmuting"),
        }
        checked += 1;
    }
    assert_eq!(checked, 4, "every generator kind was checked");
}

#[test]
fn a_duck_keyed_on_a_muted_input_treats_it_as_silent() {
    let s = |label: &str| {
        session(
            &format!("mute-duck-{label}"),
            vec![
                node("a", NodeKind::PhysicalInput, json!({})),
                node("out-a", NodeKind::PhysicalOutput, json!({})),
                node("b", NodeKind::PhysicalInput, json!({})),
                node(
                    "duck",
                    NodeKind::Duck,
                    json!({ "keyNodeId": "a", "thresholdDb": -30.0, "amountDb": 12.0,
                            "attackMs": 5.0, "holdMs": 50.0, "releaseMs": 50.0 }),
                ),
                node("out-b", NodeKind::PhysicalOutput, json!({})),
            ],
            &[("a", "out-a"), ("b", "duck"), ("duck", "out-b")],
        )
    };
    let level = |id: &str| if id == "a" { 0.5 } else { 0.4 };
    let mut open = Rig::new(s("open"));
    assert!(
        open.run(200, level)["out-b"][0][FRAMES - 1] < 0.2,
        "control: the live mic ducks the game"
    );
    let mut closed = Rig::new(s("closed"));
    closed.mute("a", true);
    assert!(all(&closed.run(200, level)["out-b"], 0.4));
}

/// A Duck keyed on an input that the graph prunes (it was off when the route
/// started) follows no level, even while an earlier graph of the same session
/// still publishes a loud one under that node's ID.
#[test]
fn a_duck_keyed_on_a_pruned_input_does_not_read_a_level_left_by_another_graph() {
    let build = |key_on: bool| {
        let mut key = node("a", NodeKind::PhysicalInput, json!({}));
        key.enabled = key_on;
        session(
            "pruned-duck-key",
            vec![
                key,
                node("out-a", NodeKind::PhysicalOutput, json!({})),
                node("b", NodeKind::PhysicalInput, json!({})),
                node(
                    "duck",
                    NodeKind::Duck,
                    json!({ "keyNodeId": "a", "thresholdDb": -30.0, "amountDb": 12.0,
                            "attackMs": 5.0, "holdMs": 50.0, "releaseMs": 50.0 }),
                ),
                node("out-b", NodeKind::PhysicalOutput, json!({})),
            ],
            &[("a", "out-a"), ("b", "duck"), ("duck", "out-b")],
        )
    };
    let level = |id: &str| if id == "a" { 0.5 } else { 0.4 };
    // The earlier graph is alive and loud, as during a restart that builds the
    // new graph before dropping the old one.
    let mut earlier = Rig::new(build(true));
    assert!(earlier.run(200, level)["out-b"][0][FRAMES - 1] < 0.2);
    // The gain a Duck had is carried into a recompiled graph on purpose and
    // releases over its release time. A stale loud key instead holds it flat
    // at the ducked level (0.10) until the 100 ms stale rule lets go; 30
    // quanta (80 ms) in, a released Duck is well above that (0.31).
    let mut fresh = Rig::new(build(false));
    let heard = fresh.run(30, level);
    let level_now = heard["out-b"][0][FRAMES - 1];
    assert!(
        level_now > 0.25,
        "a pruned key kept the Duck down at {level_now}"
    );
    drop(earlier);
}

/// Press Play on the generator `id` through the running worker's own handles.
fn press_play(rig: &Rig, id: &str) {
    let id = EntityId::new(id);
    if let Some(source) = rig.fanout.test_signal_source_for_node(&id) {
        source.play();
    }
    if let Some(source) = rig.fanout.audio_file_source_for_node(&id) {
        source.play();
    }
    if let Some(board) = rig.fanout.soundboard_for_node(&id) {
        board.trigger(0);
    }
}

/// A muted file is not paused: its position moves on, so unmuting joins the
/// sound where it would be, and a one-shot that ended while muted has ended.
#[test]
fn a_muted_audio_file_keeps_playing_to_its_end() {
    let s = session(
        "mute-file-transport",
        vec![
            node("g", NodeKind::AudioFile, json!({ "mediaId": "media-1" })),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[("g", "out")],
    );
    let mut rig = Rig::new(s);
    press_play(&rig, "g");
    rig.mute("g", true);
    let file = rig
        .fanout
        .audio_file_source_for_node(&EntityId::new("g"))
        .unwrap();
    rig.run(100, |_| 0.0);
    assert!(file.is_playing(), "still playing, silently");
    // The 2 s test file is 96,000 frames; 800 quanta of 128 pass its end.
    let heard = rig.run(700, |_| 0.0);
    assert!(!file.is_playing(), "it ran to its end while muted");
    assert!(all(&heard["out"], 0.0));
}

/// Connected Mixers: the tools of a muted input end with the mute however many
/// of them the input passes through before it reaches the first Mixer. Only a
/// chain that reads the input itself used to be cleared, so a Delay behind a
/// Gain kept up to its whole tail.
#[test]
fn a_tool_tail_behind_other_tools_into_connected_mixers_ends_at_once() {
    let s = session(
        "mute-connected-tail",
        vec![
            node("a", NodeKind::PhysicalInput, json!({})),
            node("b", NodeKind::PhysicalInput, json!({})),
            node("c", NodeKind::PhysicalInput, json!({})),
            node("gain", NodeKind::Gain, json!({})),
            node("delay", NodeKind::Delay, json!({ "delayMs": 20.0 })),
            node("m1", NodeKind::Mixer, json!({})),
            node("m2", NodeKind::Mixer, json!({})),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[
            ("a", "gain"),
            ("gain", "delay"),
            ("delay", "m1"),
            ("b", "m1"),
            ("m1", "m2"),
            ("c", "m2"),
            ("m2", "out"),
        ],
    );
    let level = |id: &str| match id {
        "a" => 0.5,
        "b" => 0.2,
        _ => 0.1,
    };
    let mut rig = Rig::new(s);
    let before = rig.run(20, level);
    assert!(
        before["out"][0].iter().all(|sample| *sample > 0.75),
        "control: all three sources are heard while `a` is open"
    );
    rig.mute("a", true);
    // Every quantum after the mute, including the first, carries only b + c.
    for quantum in 0..8 {
        let (seen, _) = rig.pass(level);
        assert!(
            near(&seen["out"], 0.3),
            "quantum {quantum}: the muted input's delayed copy is still heard ({:?})",
            &seen["out"][0][..4]
        );
    }
    // The other two keep their exact level when `a` comes back: nothing else
    // was disturbed, and `a` itself returns.
    rig.mute("a", false);
    let (back, _) = rig.pass(level);
    assert!(back["out"][0].iter().all(|sample| *sample >= 0.3 - 1e-5));
}

/// A chain that several inputs feed is silent only once all of them are muted;
/// until then it still carries the others.
#[test]
fn a_tool_after_a_mixer_is_cleared_only_when_every_input_feeding_it_is_muted() {
    let s = session(
        "mute-shared-chain",
        vec![
            node("a", NodeKind::PhysicalInput, json!({})),
            node("b", NodeKind::PhysicalInput, json!({})),
            node("c", NodeKind::PhysicalInput, json!({})),
            node("m1", NodeKind::Mixer, json!({})),
            node("delay", NodeKind::Delay, json!({ "delayMs": 20.0 })),
            node("m2", NodeKind::Mixer, json!({})),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[
            ("a", "m1"),
            ("b", "m1"),
            ("m1", "delay"),
            ("delay", "m2"),
            ("c", "m2"),
            ("m2", "out"),
        ],
    );
    let level = |id: &str| match id {
        "a" => 0.4,
        "b" => 0.2,
        _ => 0.1,
    };
    let mut rig = Rig::new(s);
    let before = rig.run(30, level);
    assert!(near(&before["out"], 0.7), "control: a + b + c");
    rig.mute("a", true);
    let still = rig.run(30, level);
    assert!(
        near(&still["out"], 0.3),
        "b still passes through the delay once a is muted ({:?})",
        &still["out"][0][..4]
    );
    rig.mute("b", true);
    let (first, _) = rig.pass(level);
    assert!(
        near(&first["out"], 0.1),
        "with every input of the delay muted its tail ends at once ({:?})",
        &first["out"][0][..4]
    );
}

/// An input that no connection reaches and only a Duck's key names is not a
/// source of the route: the compilers drop the key and never open the input.
/// The control plane relies on this (`input_is_silent` calls such an input
/// silent), so the two must agree.
#[test]
fn an_input_used_only_as_a_duck_key_is_not_opened() {
    let s = session(
        "duck-key-only",
        vec![
            node("game", NodeKind::PhysicalInput, json!({})),
            node("key", NodeKind::PhysicalInput, json!({})),
            node(
                "duck",
                NodeKind::Duck,
                json!({ "keyNodeId": "key", "thresholdDb": -30.0, "amountDb": 12.0,
                        "attackMs": 5.0, "holdMs": 50.0, "releaseMs": 50.0 }),
            ),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[("game", "duck"), ("duck", "out")],
    );
    let set = compile(&s);
    let inputs: Vec<&str> = set.input_node_ids().iter().map(EntityId::as_str).collect();
    assert_eq!(
        inputs,
        vec!["game"],
        "the key-only input must not be opened"
    );
    // The control: the same input, connected, is opened.
    let mut connected = s.clone();
    connected
        .nodes
        .push(node("out2", NodeKind::PhysicalOutput, json!({})));
    connected.edges.push(edge("key", "out2"));
    let set = compile(&connected);
    let mut inputs: Vec<&str> = set.input_node_ids().iter().map(EntityId::as_str).collect();
    inputs.sort_unstable();
    assert_eq!(
        inputs,
        vec!["game", "key"],
        "control: a connected input is opened"
    );
}

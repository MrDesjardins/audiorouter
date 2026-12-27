//! The per-source mutes of `RuntimeProcessor` (configuration review, WP1, final
//! round): the one-source graph that the endpoint, process-loopback,
//! render-source, duplex and cable workers play silences a source by its node
//! ID, whatever happens to the graph that is published, and nothing else on
//! that route changes level.
//!
//! Every source kind is covered through exhaustive classification (no `_`
//! arm), so a new kind fails the build until someone decides how it is muted.
use std::collections::HashMap;
use std::sync::Arc;

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_session_at_sample_rate_with_plugins_and_audio, is_capture_source, AudioBlock,
    DecodedAudio, RealtimePluginProcessor, RuntimeGeneration, RuntimeGraph, RuntimeProcessor,
    PROCESSING_QUANTUM_FRAMES,
};
use serde_json::json;

const FRAMES: usize = PROCESSING_QUANTUM_FRAMES;
const RATE: u32 = 48_000;
/// What the capture delivers.
const CAPTURE_LEVEL: f32 = 0.5;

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
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => vec![port("out", PortDirection::Output)],
        NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => {
            vec![port("in", PortDirection::Input)]
        }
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

fn source(id: &str, kind: NodeKind) -> Node {
    let parameters = match kind {
        NodeKind::AudioFile => json!({ "mediaId": "media-1", "loop": true }),
        NodeKind::Soundboard => json!({ "slot1MediaId": "media-1" }),
        NodeKind::EndpointLoopback => json!({ "defaultRole": "console" }),
        NodeKind::VirtualRenderSource => json!({ "busId": "bus-1" }),
        NodeKind::NetworkReceive => json!({ "sender": "192.168.1.20", "port": 48000 }),
        NodeKind::ApplicationCapture => {
            json!({ "executable": "game.exe", "processPolicy": "allVerifiedInstances" })
        }
        _ => json!({}),
    };
    node(id, kind, parameters)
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

/// An instrument worker holding a note.
#[derive(Debug)]
struct HeldNote;

impl RealtimePluginProcessor for HeldNote {
    fn process(&self, block: &mut AudioBlock) {
        for channel in 0..block.channels() {
            block.channel_mut(channel).unwrap().fill(0.3);
        }
    }
}

fn compile(session: &Session, generation: u64) -> RuntimeGraph {
    let media = HashMap::from([(
        "media-1".to_owned(),
        Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: RATE,
            samples: vec![0.1; 2 * 48_000].into(),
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
    compile_session_at_sample_rate_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(generation),
        RATE,
        &workers,
        &media,
    )
    .unwrap_or_else(|error| panic!("{}: {error:?}", session.name))
}

/// Press Play on every generator of the graph.
fn start_generators(graph: &RuntimeGraph, session: &Session) {
    for node in &session.nodes {
        if let Some(source) = graph.test_signal_source_for_node(&node.id) {
            source.play();
        }
        if let Some(source) = graph.audio_file_source_for_node(&node.id) {
            source.play();
        }
        if let Some(board) = graph.soundboard_for_node(&node.id) {
            board.trigger(0);
        }
    }
}

/// One quantum through the processor; a capture delivers `capture_level`.
fn block(processor: &RuntimeProcessor, capture_level: f32) -> AudioBlock {
    let mut block = AudioBlock::new(2, FRAMES).unwrap();
    for channel in 0..2 {
        block.channel_mut(channel).unwrap().fill(capture_level);
    }
    processor.process(&mut block);
    block
}

fn samples(block: &AudioBlock) -> Vec<f32> {
    (0..2)
        .flat_map(|channel| block.channel(channel).unwrap().to_vec())
        .collect()
}

fn peak(block: &AudioBlock) -> f32 {
    samples(block).iter().fold(0.0_f32, |p, v| p.max(v.abs()))
}

fn silent(block: &AudioBlock) -> bool {
    samples(block).iter().all(|sample| *sample == 0.0)
}

/// Exhaustive: how a source kind gets its audio on a one-source graph.
fn is_generator(kind: NodeKind) -> bool {
    match kind {
        NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive => false,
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
        | NodeKind::FunVoiceChanger => false,
    }
}

fn source_kinds() -> Vec<NodeKind> {
    NodeKind::ALL
        .into_iter()
        .filter(|kind| is_capture_source(*kind) || is_generator(*kind))
        .collect()
}

fn chain(kind: NodeKind) -> Session {
    session(
        &format!("chain {kind:?}"),
        vec![
            source("a", kind),
            node("t1", NodeKind::Meter, json!({})),
            node("o1", NodeKind::PhysicalOutput, json!({})),
        ],
        &[("a", "t1"), ("t1", "o1")],
    )
}

fn id(name: &str) -> EntityId {
    EntityId::new(name)
}

/// Every source kind is silenced by its node ID, stays silent when a graph is
/// published over the muted one, and comes back when the mute is lifted,
/// without a publish either way.
#[test]
fn every_source_kind_on_a_one_source_graph_is_silenced_by_its_node_id() {
    for kind in source_kinds() {
        let label = format!("{kind:?}");
        let s = chain(kind);
        let level = if is_generator(kind) {
            0.0
        } else {
            CAPTURE_LEVEL
        };
        let processor = RuntimeProcessor::default();
        let graph = compile(&s, 1);
        start_generators(&graph, &s);
        processor.publish(graph);
        let heard = peak(&block(&processor, level));
        assert!(
            heard > 0.01,
            "{label}: not audible before the mute ({heard})"
        );

        processor.set_muted_sources(&[id("a")]);
        for _ in 0..3 {
            assert!(
                silent(&block(&processor, level)),
                "{label}: muted but heard"
            );
        }

        // A graph published while muted is born muted.
        let again = compile(&s, 2);
        start_generators(&again, &s);
        processor.publish(again);
        for _ in 0..3 {
            assert!(
                silent(&block(&processor, level)),
                "{label}: heard after a republish"
            );
        }

        processor.set_muted_sources(&[]);
        let heard = peak(&block(&processor, level));
        assert!(heard > 0.01, "{label}: stayed silent after the mute ended");
    }
}

/// The mute can be set before any graph exists (edits between prepare and
/// Start): the first graph published is silent from its first block.
#[test]
fn a_mute_set_before_the_first_graph_applies_to_it() {
    for kind in source_kinds() {
        let label = format!("{kind:?}");
        let s = chain(kind);
        let level = if is_generator(kind) {
            0.0
        } else {
            CAPTURE_LEVEL
        };
        let processor = RuntimeProcessor::default();
        processor.set_muted_sources(&[id("a")]);
        let graph = compile(&s, 1);
        start_generators(&graph, &s);
        processor.publish(graph);
        assert!(
            silent(&block(&processor, level)),
            "{label}: first block was heard"
        );
        assert_eq!(processor.muted_sources(), vec![id("a")]);
    }
}

/// Muting one source never touches another node, and muting is by identity:
/// naming a node the graph does not have changes nothing.
#[test]
fn a_mute_for_another_node_changes_nothing() {
    let s = chain(NodeKind::PhysicalInput);
    let processor = RuntimeProcessor::default();
    processor.publish(compile(&s, 1));
    processor.set_muted_sources(&[id("somebody-else")]);
    let out = block(&processor, CAPTURE_LEVEL);
    assert!(samples(&out)
        .iter()
        .all(|sample| (*sample - CAPTURE_LEVEL).abs() < 1e-6));
}

/// "Microphone + Test Signal -> Mixer -> output": the tone is added into the
/// microphone's block, so muting the tone must leave the microphone at its
/// exact level, and muting the microphone must leave the tone.
fn mic_and_tone() -> Session {
    let mut signal = node(
        "tone",
        NodeKind::TestSignal,
        json!({ "frequencyHz": 440.0, "levelDb": -12.0, "durationMs": 60_000.0 }),
    );
    signal.ports = vec![port("out", PortDirection::Output)];
    session(
        "mic and tone",
        vec![
            source("mic", NodeKind::PhysicalInput),
            signal,
            node("mix", NodeKind::Mixer, json!({})),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[("mic", "mix"), ("tone", "mix"), ("mix", "out")],
    )
}

fn run_mic_and_tone(
    muted_at: impl Fn(usize) -> Vec<EntityId>,
    blocks: usize,
    mic_level: f32,
) -> Vec<Vec<f32>> {
    let s = mic_and_tone();
    let processor = RuntimeProcessor::default();
    let graph = compile(&s, 1);
    start_generators(&graph, &s);
    processor.publish(graph);
    (0..blocks)
        .map(|index| {
            processor.set_muted_sources(&muted_at(index));
            samples(&block(&processor, mic_level))
        })
        .collect()
}

#[test]
fn muting_the_mixed_in_tone_leaves_the_microphone_at_its_exact_level() {
    let both = run_mic_and_tone(|_| vec![], 4, CAPTURE_LEVEL);
    assert!(
        both[2]
            .iter()
            .any(|sample| (*sample - CAPTURE_LEVEL).abs() > 0.01),
        "the tone is not mixed in at all"
    );
    let tone_muted = run_mic_and_tone(|_| vec![id("tone")], 4, CAPTURE_LEVEL);
    for (index, out) in tone_muted.iter().enumerate() {
        assert!(
            out.iter().all(|sample| *sample == CAPTURE_LEVEL),
            "block {index}: the microphone changed while only the tone was muted"
        );
    }
}

#[test]
fn muting_the_microphone_leaves_the_tone() {
    let tone_alone = run_mic_and_tone(|_| vec![], 4, 0.0);
    let mic_muted = run_mic_and_tone(|_| vec![id("mic")], 4, CAPTURE_LEVEL);
    assert_eq!(mic_muted, tone_alone, "the tone changed with the mic muted");
    assert!(mic_muted[2].iter().any(|sample| sample.abs() > 0.01));
}

#[test]
fn muting_both_is_silent_and_the_tone_keeps_its_place_in_time() {
    let both = run_mic_and_tone(|_| vec![id("mic"), id("tone")], 3, CAPTURE_LEVEL);
    assert!(both
        .iter()
        .all(|out| out.iter().all(|sample| *sample == 0.0)));

    // A tone muted for two blocks resumes where an unmuted one is: the muted
    // transport kept running.
    let reference = run_mic_and_tone(|_| vec![], 5, 0.0);
    let resumed = run_mic_and_tone(
        |index| {
            if index < 2 {
                vec![id("tone")]
            } else {
                vec![]
            }
        },
        5,
        0.0,
    );
    assert!(resumed[0].iter().all(|sample| *sample == 0.0));
    assert!(resumed[1].iter().all(|sample| *sample == 0.0));
    assert_eq!(resumed[2], reference[2], "the tone lost its place");
    assert_eq!(resumed[4], reference[4]);
}

/// The tone's meter is the tone's own level, not the capture it is added to.
#[test]
fn a_muted_mixed_in_tone_reports_silence_and_not_the_microphone() {
    let s = mic_and_tone();
    let processor = RuntimeProcessor::default();
    let graph = compile(&s, 1);
    start_generators(&graph, &s);
    processor.publish(graph);
    processor.set_muted_sources(&[id("tone")]);
    for _ in 0..4 {
        block(&processor, CAPTURE_LEVEL);
    }
    let tone = processor.meter_snapshot_for_node(&id("tone")).unwrap();
    assert!(
        tone.peak_abs < 1e-6,
        "the muted tone's meter shows {}",
        tone.peak_abs
    );
}

/// Configuration review, WP6: the privacy mute reached only the block entering
/// the graph, so a Delay went on playing the microphone it had already heard.
#[test]
fn the_privacy_mute_silences_what_a_delay_already_holds() {
    let session = session(
        "delay",
        vec![
            node("mic", NodeKind::PhysicalInput, json!({})),
            node("delay", NodeKind::Delay, json!({ "delayMs": 200.0 })),
            node("out", NodeKind::PhysicalOutput, json!({})),
        ],
        &[("mic", "delay"), ("delay", "out")],
    );
    let processor = RuntimeProcessor::default();
    processor.publish(compile(&session, 1));
    let loudest = |blocks: usize| {
        (0..blocks)
            .map(|_| peak(&block(&processor, CAPTURE_LEVEL)))
            .fold(0.0_f32, f32::max)
    };
    assert!(loudest(200) > 0.4, "the delay plays before the mute");
    processor.set_privacy_muted(true);
    assert_eq!(loudest(200), 0.0, "the delay kept playing after the mute");
    processor.set_privacy_muted(false);
    assert!(loudest(200) > 0.4, "the route plays again");
}

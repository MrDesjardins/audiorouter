//! An input that is turned off or bypassed must be silent in every route
//! layout (GRAPH-05, GRAPH-06, GRAPH-14): a microphone the user switched off
//! may never become audible because the route has two Mixers, a fan-out, an
//! Input Switch or no other live input.
//!
//! Regression origin (configuration review, 2026-12-26, finding F1): with two
//! or more Mixers the engine played a bypassed microphone at full level, and
//! an off one when nothing else was on, because `connected_mixers::compile`
//! never read the source's flags. `kind_class` has no `_` arm, so a new
//! `NodeKind` fails the build until someone decides what it is; a new source
//! is then covered by every layout below automatically.
use std::collections::HashMap;
use std::sync::Arc;

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, renders_own_audio, AudioBlock,
    CompiledMixerFanoutGraph, CompiledPathSet, DecodedAudio, RealtimePluginProcessor,
    RuntimeGeneration,
};
use serde_json::json;

const FRAMES: usize = 128;
/// What the silenced source's own capture delivers, and what the other live
/// source delivers. Different on purpose, so a leak is attributable.
const SILENCED_LEVEL: f32 = 0.5;
const LIVE_LEVEL: f32 = 0.2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Class {
    /// Produces audio and has no input port.
    Source,
    Other,
}

/// Exhaustive on purpose: no `_` arm.
fn kind_class(kind: NodeKind) -> Class {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::NetworkReceive
        | NodeKind::Instrument
        | NodeKind::Soundboard => Class::Source,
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
        | NodeKind::FunVoiceChanger => Class::Other,
    }
}

fn sources() -> Vec<NodeKind> {
    NodeKind::ALL
        .into_iter()
        .filter(|kind| kind_class(*kind) == Class::Source)
        .collect()
}

#[derive(Clone, Copy, Debug)]
enum Silence {
    Off,
    Bypassed,
    OffAndBypassed,
}

const SILENCES: [Silence; 3] = [Silence::Off, Silence::Bypassed, Silence::OffAndBypassed];

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn source_node(id: &str, kind: NodeKind) -> Node {
    let parameters = match kind {
        NodeKind::AudioFile => json!({ "mediaId": "media-1" }),
        NodeKind::Soundboard => json!({ "slot1MediaId": "media-1" }),
        NodeKind::EndpointLoopback => json!({ "defaultRole": "console" }),
        NodeKind::VirtualRenderSource => json!({ "busId": "bus-1" }),
        NodeKind::NetworkReceive => json!({ "sender": "192.168.1.20", "port": 48000 }),
        NodeKind::ApplicationCapture => {
            json!({ "executable": "game.exe", "processPolicy": "allVerifiedInstances" })
        }
        _ => json!({}),
    };
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: serde_json::from_value(parameters).unwrap(),
        ports: vec![port("out", PortDirection::Output)],
    }
}

fn plain(id: &str, kind: NodeKind, ports: Vec<Port>) -> Node {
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

fn through(id: &str, kind: NodeKind) -> Node {
    plain(
        id,
        kind,
        vec![
            port("in", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
    )
}

fn input_switch(id: &str, selected: &str) -> Node {
    let mut node = plain(
        id,
        NodeKind::InputSwitch,
        vec![
            port("a", PortDirection::Input),
            port("b", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
    );
    node.parameters = serde_json::from_value(json!({ "selected": selected })).unwrap();
    node
}

fn output(id: &str) -> Node {
    output_of(id, NodeKind::PhysicalOutput)
}

/// An output of any kind: a device, a Virtual Cable sink or a network sender.
fn output_of(id: &str, kind: NodeKind) -> Node {
    let mut node = plain(id, kind, vec![port("in", PortDirection::Input)]);
    match kind {
        NodeKind::NetworkSend => {
            node.parameters =
                serde_json::from_value(json!({ "host": "192.168.1.30", "port": 48000 })).unwrap();
        }
        NodeKind::VirtualCaptureSink => {
            node.parameters = serde_json::from_value(json!({ "busId": "bus-2" })).unwrap();
        }
        _ => {}
    }
    node
}

/// `from` is `node` or `node.port`; `to` likewise (default port `in`).
fn edge(from: &str, to: &str) -> Edge {
    let split = |text: &str, default: &str| {
        let mut parts = text.split('.');
        (
            parts.next().unwrap().to_owned(),
            parts.next().unwrap_or(default).to_owned(),
        )
    };
    let (source, source_port) = split(from, "out");
    let (destination, destination_port) = split(to, "in");
    Edge {
        id: EntityId::new(format!("{from}->{to}")),
        source_node: EntityId::new(source),
        source_port,
        destination_node: EntityId::new(destination),
        destination_port,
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

/// Stands in for an instrument worker with one note held.
#[derive(Debug)]
struct HeldNote;

impl RealtimePluginProcessor for HeldNote {
    fn process(&self, block: &mut AudioBlock) {
        for channel in 0..block.channels() {
            for (index, sample) in block.channel_mut(channel).unwrap().iter_mut().enumerate() {
                *sample = 0.3 * (index as f32 * 0.1).sin().max(0.2);
            }
        }
    }
}

fn compile(session: &Session) -> Result<CompiledPathSet, String> {
    let media = HashMap::from([(
        "media-1".to_owned(),
        Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: 48_000,
            samples: vec![0.1; 2 * 4_800].into(),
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
    .map_err(|error| format!("{error:?}"))
}

/// Press Play on every generator the compiled paths hold.
fn start_generators(set: &CompiledPathSet, session: &Session) {
    for path in set.paths() {
        for node in &session.nodes {
            if let Some(source) = path.test_signal_source_for_node(&node.id) {
                source.play();
            }
            if let Some(source) = path.audio_file_source_for_node(&node.id) {
                source.play();
            }
            if let Some(board) = path.soundboard_for_node(&node.id) {
                board.trigger(0);
            }
        }
    }
}

/// What a native capture delivers. A generator's native input only paces it
/// with silence, so it gets none.
fn capture_level(session: &Session, id: &EntityId) -> f32 {
    let kind = session.nodes.iter().find(|n| &n.id == id).unwrap().kind;
    if renders_own_audio(kind) {
        0.0
    } else if id.as_str() == "a" {
        SILENCED_LEVEL
    } else {
        LIVE_LEVEL
    }
}

/// Every sample of every output of every path, over a few quanta, by output ID.
fn run(session: &Session, label: &str, set: &CompiledPathSet) -> HashMap<String, Vec<f32>> {
    let mut samples = HashMap::<String, Vec<f32>>::new();
    for _ in 0..4 {
        for path in set.paths() {
            process_quantum(session, label, path, &mut samples);
        }
    }
    samples
}

fn process_quantum(
    session: &Session,
    label: &str,
    path: &CompiledMixerFanoutGraph,
    samples: &mut HashMap<String, Vec<f32>>,
) {
    let inputs = path
        .input_node_ids()
        .iter()
        .map(|id| {
            let level = capture_level(session, id);
            let mut block = AudioBlock::new(2, FRAMES).unwrap();
            for channel in 0..2 {
                block.channel_mut(channel).unwrap().fill(level);
            }
            block
        })
        .collect::<Vec<_>>();
    let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
    let mut outputs = path
        .output_node_ids()
        .iter()
        .map(|id| {
            let node = session.nodes.iter().find(|node| &node.id == id).unwrap();
            AudioBlock::new(usize::from(node.ports[0].channels), FRAMES).unwrap()
        })
        .collect::<Vec<_>>();
    path.process(
        &inputs,
        &mut scratch,
        &mut outputs.iter_mut().collect::<Vec<_>>(),
    )
    .unwrap_or_else(|error| panic!("{label}: {error:?}"));
    for (id, block) in path.output_node_ids().iter().zip(&outputs) {
        let entry = samples.entry(id.as_str().to_owned()).or_default();
        for channel in 0..block.channels() {
            entry.extend_from_slice(block.channel(channel).unwrap());
        }
    }
}

/// One route shape. `a` is the source that gets silenced; `b` is a plain live
/// microphone (0.2). `silent` outputs may carry nothing of `b` and are exactly
/// zero once `a` is silenced; `live` outputs carry exactly `b` (0.2).
struct Layout {
    name: &'static str,
    /// Whether `a` is silent because of its flags or because the layout never
    /// plays it (an Input Switch set to the other side).
    nodes: Vec<Node>,
    edges: Vec<(&'static str, &'static str)>,
    /// Outputs `a` reaches when it is on.
    a_reaches: Vec<&'static str>,
    silent: Vec<&'static str>,
    live: Vec<&'static str>,
}

fn layouts(a: NodeKind) -> Vec<Layout> {
    let a_node = || source_node("a", a);
    let b_node = || source_node("b", NodeKind::PhysicalInput);
    let mix = |id: &str| through(id, NodeKind::Mixer);
    let meter = |id: &str| through(id, NodeKind::Meter);
    vec![
        // Every kind of output ends a route the same way.
        Layout {
            name: "direct to a Virtual Cable sink",
            nodes: vec![a_node(), output_of("o1", NodeKind::VirtualCaptureSink)],
            edges: vec![("a", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "direct to a network sender",
            nodes: vec![a_node(), output_of("o1", NodeKind::NetworkSend)],
            edges: vec![("a", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "Mixer with another live source into a sink and a sender",
            nodes: vec![
                a_node(),
                b_node(),
                mix("m1"),
                output_of("o1", NodeKind::VirtualCaptureSink),
                output_of("o2", NodeKind::NetworkSend),
            ],
            edges: vec![("a", "m1"), ("b", "m1"), ("m1", "o1"), ("m1", "o2")],
            a_reaches: vec!["o1", "o2"],
            silent: vec![],
            live: vec!["o1", "o2"],
        },
        Layout {
            name: "connected Mixers into a sender, another live source in the second",
            nodes: vec![
                a_node(),
                b_node(),
                mix("m1"),
                mix("m2"),
                output_of("o1", NodeKind::NetworkSend),
            ],
            edges: vec![("a", "m1"), ("m1", "m2"), ("b", "m2"), ("m2", "o1")],
            a_reaches: vec!["o1"],
            silent: vec![],
            live: vec!["o1"],
        },
        // Direct and fan-out paths.
        Layout {
            name: "direct",
            nodes: vec![a_node(), output("o1")],
            edges: vec![("a", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "fan-out",
            nodes: vec![a_node(), output("o1"), output("o2")],
            edges: vec![("a", "o1"), ("a", "o2")],
            a_reaches: vec!["o1", "o2"],
            silent: vec!["o1", "o2"],
            live: vec![],
        },
        Layout {
            name: "direct through a tool",
            nodes: vec![a_node(), meter("t1"), output("o1")],
            edges: vec![("a", "t1"), ("t1", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "direct next to an unrelated live microphone",
            nodes: vec![a_node(), output("o1"), b_node(), output("o2")],
            edges: vec![("a", "o1"), ("b", "o2")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec!["o2"],
        },
        // One Mixer.
        Layout {
            name: "Mixer with only this source",
            nodes: vec![a_node(), mix("m1"), output("o1")],
            edges: vec![("a", "m1"), ("m1", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "Mixer with another live source",
            nodes: vec![a_node(), b_node(), mix("m1"), output("o1")],
            edges: vec![("a", "m1"), ("b", "m1"), ("m1", "o1")],
            a_reaches: vec!["o1"],
            silent: vec![],
            live: vec!["o1"],
        },
        Layout {
            name: "Mixer, source also straight to a second output",
            nodes: vec![a_node(), b_node(), mix("m1"), output("o1"), output("o2")],
            edges: vec![("a", "m1"), ("b", "m1"), ("m1", "o1"), ("a", "o2")],
            a_reaches: vec!["o1", "o2"],
            silent: vec!["o2"],
            live: vec!["o1"],
        },
        Layout {
            name: "source through a tool into a Mixer",
            nodes: vec![a_node(), meter("t1"), b_node(), mix("m1"), output("o1")],
            edges: vec![("a", "t1"), ("t1", "m1"), ("b", "m1"), ("m1", "o1")],
            a_reaches: vec!["o1"],
            silent: vec![],
            live: vec!["o1"],
        },
        // Connected Mixers: the shapes of the configuration probe, then more.
        Layout {
            name: "connected Mixers, source into both, one without output",
            nodes: vec![a_node(), mix("m0"), mix("m1"), output("o1")],
            edges: vec![("a", "m0"), ("a", "m1"), ("m1", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "connected Mixers, source into both and straight to the output",
            nodes: vec![a_node(), mix("m0"), mix("m1"), output("o1")],
            edges: vec![("a", "m1"), ("a", "m0"), ("a", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "connected Mixers in a row, only source",
            nodes: vec![a_node(), mix("m1"), mix("m2"), output("o1")],
            edges: vec![("a", "m1"), ("m1", "m2"), ("m2", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "connected Mixers in a row, another live source in the first",
            nodes: vec![a_node(), b_node(), mix("m1"), mix("m2"), output("o1")],
            edges: vec![("a", "m1"), ("b", "m1"), ("m1", "m2"), ("m2", "o1")],
            a_reaches: vec!["o1"],
            silent: vec![],
            live: vec!["o1"],
        },
        Layout {
            name: "connected Mixers in a row, another live source in the second",
            nodes: vec![a_node(), b_node(), mix("m1"), mix("m2"), output("o1")],
            edges: vec![("a", "m1"), ("m1", "m2"), ("b", "m2"), ("m2", "o1")],
            a_reaches: vec!["o1"],
            silent: vec![],
            live: vec!["o1"],
        },
        Layout {
            name: "source feeding two Mixers, each with its own output",
            nodes: vec![
                a_node(),
                b_node(),
                mix("m1"),
                mix("m2"),
                output("o1"),
                output("o2"),
            ],
            edges: vec![
                ("a", "m1"),
                ("m1", "o1"),
                ("a", "m2"),
                ("b", "m2"),
                ("m2", "o2"),
            ],
            a_reaches: vec!["o1", "o2"],
            silent: vec!["o1"],
            live: vec!["o2"],
        },
        Layout {
            name: "source through a tool into a Mixer, connected to a second Mixer",
            nodes: vec![
                a_node(),
                meter("t1"),
                b_node(),
                mix("m1"),
                mix("m2"),
                output("o1"),
                output("o2"),
            ],
            edges: vec![
                ("a", "t1"),
                ("t1", "m1"),
                ("b", "m1"),
                ("m1", "m2"),
                ("m2", "o1"),
                ("m1", "o2"),
            ],
            a_reaches: vec!["o1", "o2"],
            silent: vec![],
            live: vec!["o1", "o2"],
        },
        // A Recorder in the chain records and passes its input on (F29: what
        // followed it was wired past the silenced connection).
        Layout {
            name: "Recorder before connected Mixers",
            nodes: vec![
                a_node(),
                through("r1", NodeKind::Recorder),
                mix("m1"),
                mix("m2"),
                output("o1"),
            ],
            edges: vec![("a", "r1"), ("r1", "m1"), ("m1", "m2"), ("m2", "o1")],
            a_reaches: vec!["o1", "r1"],
            silent: vec!["o1", "r1"],
            live: vec![],
        },
        Layout {
            name: "two Recorders in a row before connected Mixers",
            nodes: vec![
                a_node(),
                through("r1", NodeKind::Recorder),
                through("r2", NodeKind::Recorder),
                b_node(),
                mix("m1"),
                mix("m2"),
                output("o1"),
            ],
            edges: vec![
                ("a", "r1"),
                ("r1", "r2"),
                ("r2", "m1"),
                ("b", "m1"),
                ("m1", "m2"),
                ("m2", "o1"),
            ],
            a_reaches: vec!["o1", "r1", "r2"],
            silent: vec!["r1", "r2"],
            live: vec!["o1"],
        },
        // Input Switch, on the side of the source and on the other side.
        Layout {
            name: "Input Switch on this source's side",
            nodes: vec![a_node(), b_node(), input_switch("sw", "a"), output("o1")],
            edges: vec![("a", "sw.a"), ("b", "sw.b"), ("sw", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "Input Switch on the other side",
            nodes: vec![a_node(), b_node(), input_switch("sw", "b"), output("o1")],
            edges: vec![("a", "sw.a"), ("b", "sw.b"), ("sw", "o1")],
            a_reaches: vec![],
            silent: vec![],
            live: vec!["o1"],
        },
        Layout {
            name: "Input Switch only side, selected",
            nodes: vec![a_node(), input_switch("sw", "a"), output("o1")],
            edges: vec![("a", "sw.a"), ("sw", "o1")],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
        Layout {
            name: "Input Switch beside a Mixer (connected)",
            nodes: vec![
                a_node(),
                b_node(),
                input_switch("sw", "a"),
                mix("m1"),
                output("o1"),
            ],
            edges: vec![
                ("a", "sw.a"),
                ("b", "sw.b"),
                ("sw", "m1"),
                ("a", "m1"),
                ("m1", "o1"),
            ],
            a_reaches: vec!["o1"],
            silent: vec!["o1"],
            live: vec![],
        },
    ]
}

fn silence(mut session: Session, how: Silence) -> Session {
    let node = session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == "a")
        .unwrap();
    match how {
        Silence::Off => node.enabled = false,
        Silence::Bypassed => node.bypass = true,
        Silence::OffAndBypassed => {
            node.enabled = false;
            node.bypass = true;
        }
    }
    session
}

fn is_exactly(samples: &[f32], value: f32) -> bool {
    !samples.is_empty() && samples.iter().all(|sample| *sample == value)
}

/// Whether every source that can reach `output` through the layout's
/// connections is `a`: only then may the compiler leave that output out when
/// `a` is off.
fn fed_only_by_a(layout: &Layout, output: &str) -> bool {
    let kind_of = |id: &str| {
        layout
            .nodes
            .iter()
            .find(|node| node.id.as_str() == id)
            .map(|node| node.kind)
            .unwrap_or_else(|| panic!("layout {} has no node {id}", layout.name))
    };
    let mut seen = vec![output];
    let mut pending = vec![output];
    while let Some(current) = pending.pop() {
        for (from, to) in &layout.edges {
            if *to == current && !seen.contains(from) {
                seen.push(from);
                pending.push(from);
            }
        }
    }
    seen.iter()
        .filter(|id| kind_class(kind_of(id)) == Class::Source)
        .all(|id| *id == "a")
}

/// The number of source kinds and of layouts, written down on their own: the
/// count the silence test checks is derived from these, so a layout or a
/// source that stops being exercised (or a table that silently grows) shows up.
const SOURCE_KINDS: usize = 9;
const LAYOUTS: usize = 25;

/// The layouts must be real routes: with every node on, `a` reaches the
/// outputs the table says it does (a generator once it plays), the other
/// source reaches every `live` output (at exactly its own level where `a` does
/// not also reach it), and every output the table lists is there.
#[test]
fn every_layout_plays_when_everything_is_on() {
    assert_eq!(sources().len(), SOURCE_KINDS, "the source kinds");
    for kind in sources() {
        assert_eq!(layouts(kind).len(), LAYOUTS, "the layouts of {kind:?}");
        for layout in layouts(kind) {
            let label = format!("{kind:?} / {} / all on", layout.name);
            let s = session(&label, layout.nodes.clone(), &layout.edges);
            let set = compile(&s).unwrap_or_else(|error| panic!("{label}: {error}"));
            start_generators(&set, &s);
            let out = run(&s, &label, &set);
            let peak_of = |id: &str| {
                out.get(id)
                    .unwrap_or_else(|| panic!("{label}: {id} has no output"))
                    .iter()
                    .fold(0.0_f32, |peak, v| peak.max(v.abs()))
            };
            for id in &layout.a_reaches {
                let peak = peak_of(id);
                assert!(peak > 0.01, "{label}: {id} is silent ({peak})");
            }
            for id in &layout.live {
                if layout.a_reaches.contains(id) {
                    let peak = peak_of(id);
                    assert!(
                        peak > LIVE_LEVEL + 0.01,
                        "{label}: {id} carries only the other source ({peak})"
                    );
                } else {
                    // A switch scales by a gain that is one to the last bit
                    // or two, so this is within rounding, not bit-exact.
                    assert!(
                        out[*id].iter().all(|v| (v - LIVE_LEVEL).abs() < 1e-6),
                        "{label}: {id} should carry exactly the live source, got {:?}",
                        &out[*id][..4]
                    );
                }
            }
        }
    }
}

/// What a Recorder passes on is its input through its own connection: the
/// saved matrix (here only the left channel) applies, and a Recorder narrower
/// than its feeder is not a processing error.
#[test]
fn a_recorder_passes_on_its_input_through_its_own_connection() {
    let base = |label: &str| {
        session(
            label,
            vec![
                source_node("a", NodeKind::PhysicalInput),
                through("r1", NodeKind::Recorder),
                through("m1", NodeKind::Mixer),
                through("m2", NodeKind::Mixer),
                output("o1"),
            ],
            &[("a", "r1"), ("r1", "m1"), ("m1", "m2"), ("m2", "o1")],
        )
    };
    let channels = |s: &Session, label: &str| {
        let out = run(s, label, &compile(s).unwrap());
        let samples = &out["o1"];
        let last = &samples[samples.len() - 2 * FRAMES..];
        (last[FRAMES - 1], last[2 * FRAMES - 1])
    };
    let mut left_only = base("recorder-left-only");
    left_only.edges[0].matrix = vec![1.0, 0.0, 0.0, 0.0];
    assert_eq!(
        channels(&left_only, "recorder-left-only"),
        (SILENCED_LEVEL, 0.0)
    );
    let mut mono = base("recorder-mono");
    for port in &mut mono.nodes[1].ports {
        port.channels = 1;
    }
    mono.edges[0].matrix = vec![0.5, 0.0];
    mono.edges[1].matrix = vec![1.0, 1.0];
    assert_eq!(
        channels(&mono, "recorder-mono"),
        (SILENCED_LEVEL * 0.5, SILENCED_LEVEL * 0.5)
    );
}

#[test]
fn an_off_or_bypassed_source_is_exactly_silent_in_every_layout() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for kind in sources() {
        for how in SILENCES {
            for layout in layouts(kind) {
                let label = format!("{kind:?} {how:?} / {}", layout.name);
                let s = silence(session(&label, layout.nodes.clone(), &layout.edges), how);
                let set = match compile(&s) {
                    Ok(set) => set,
                    Err(error) => {
                        failures.push(format!("{label}: refused ({error})"));
                        continue;
                    }
                };
                start_generators(&set, &s);
                let out = run(&s, &label, &set);
                checked += 1;
                for id in &layout.silent {
                    match out.get(*id) {
                        Some(samples) if is_exactly(samples, 0.0) => {}
                        // An off source's own branch is dropped when other
                        // inputs remain, so that output is never opened. Only
                        // when nothing else feeds it: an output another source
                        // reaches must always be there.
                        None if !matches!(how, Silence::Bypassed) && fed_only_by_a(&layout, id) => {
                        }
                        Some(samples) => failures.push(format!(
                            "{label}: {id} is not silent (peak {})",
                            samples.iter().fold(0.0_f32, |peak, v| peak.max(v.abs()))
                        )),
                        None => failures.push(format!("{label}: {id} has no output")),
                    }
                }
                for id in &layout.live {
                    match out.get(*id) {
                        Some(samples) if is_exactly(samples, LIVE_LEVEL) => {}
                        Some(samples) => failures.push(format!(
                            "{label}: {id} should carry only the live source ({LIVE_LEVEL}), peak {}",
                            samples.iter().fold(0.0_f32, |peak, v| peak.max(v.abs()))
                        )),
                        None => failures.push(format!("{label}: {id} has no output")),
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {checked} checks failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // 9 source kinds x 3 ways of being silent x 25 layouts, written out so the
    // loop's own bookkeeping is not the only judge.
    assert_eq!(checked, 675, "the checks that ran");
    assert_eq!(checked, SOURCE_KINDS * SILENCES.len() * LAYOUTS);
}

/// Turning the source back on brings it back: the silence is a state of the
/// compiled graph, not a lost connection.
#[test]
fn a_source_that_is_turned_back_on_is_heard_again() {
    for kind in sources() {
        for layout in layouts(kind) {
            if layout.a_reaches.is_empty() {
                continue;
            }
            let label = format!("{kind:?} / {} / back on", layout.name);
            let silenced = silence(
                session(&label, layout.nodes.clone(), &layout.edges),
                Silence::Bypassed,
            );
            let mut restored = silenced.clone();
            for node in &mut restored.nodes {
                node.bypass = false;
            }
            let set = compile(&restored).unwrap_or_else(|error| panic!("{label}: {error}"));
            start_generators(&set, &restored);
            let out = run(&restored, &label, &set);
            for id in &layout.a_reaches {
                let peak = out[*id].iter().fold(0.0_f32, |peak, v| peak.max(v.abs()));
                assert!(peak > 0.01, "{label}: {id} stayed silent ({peak})");
            }
        }
    }
}

/// A live replacement swaps compiled paths by input identity. An off or
/// bypassed source must keep its place in the compiled graph whenever it was
/// there before, so a flag edit never needs a restart.
#[test]
fn a_bypassed_source_keeps_its_place_in_the_compiled_graph() {
    for kind in sources() {
        for layout in layouts(kind) {
            let label = format!("{kind:?} / {} / identity", layout.name);
            let on = session(&label, layout.nodes.clone(), &layout.edges);
            let bypassed = silence(on.clone(), Silence::Bypassed);
            let before = compile(&on).unwrap_or_else(|error| panic!("{label}: {error}"));
            let after = compile(&bypassed).unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_eq!(
                before.input_node_ids(),
                after.input_node_ids(),
                "{label}: inputs changed"
            );
            assert_eq!(
                before.output_node_ids(),
                after.output_node_ids(),
                "{label}: outputs changed"
            );
        }
    }
}

/// The single-chain compiler (the one plain "microphone -> tools -> output"
/// route of the single-endpoint worker uses) silenced an off source with a mute
/// stage but refused a bypassed one, so a live bypass was never applied and the
/// old graph went on playing the microphone. Every source kind, every kind of
/// output, with the generators started; the same chain with everything on is
/// the control, so a chain that never played proves nothing.
#[test]
fn the_single_chain_compiler_silences_an_off_or_bypassed_source() {
    use audiorouter_engine::{
        compile_session_at_sample_rate_with_plugins_and_audio, RuntimeProcessor,
    };
    let media = HashMap::from([(
        "media-1".to_owned(),
        Arc::new(DecodedAudio {
            channels: 2,
            sample_rate_hz: 48_000,
            samples: vec![0.1; 2 * 48_000].into(),
        }),
    )]);
    let mut checked = 0;
    for kind in sources() {
        for sink in [
            NodeKind::PhysicalOutput,
            NodeKind::VirtualCaptureSink,
            NodeKind::NetworkSend,
        ] {
            for how in [
                None,
                Some(Silence::Off),
                Some(Silence::Bypassed),
                Some(Silence::OffAndBypassed),
            ] {
                let label = format!("single chain {kind:?} -> {sink:?} {how:?}");
                let on = session(
                    &label,
                    vec![
                        source_node("a", kind),
                        through("t1", NodeKind::Meter),
                        output_of("o1", sink),
                    ],
                    &[("a", "t1"), ("t1", "o1")],
                );
                let s = how.map_or_else(|| on.clone(), |how| silence(on.clone(), how));
                let workers = s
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
                let graph = compile_session_at_sample_rate_with_plugins_and_audio(
                    &s,
                    RuntimeGeneration::new(1),
                    48_000,
                    &workers,
                    &media,
                )
                .unwrap_or_else(|error| panic!("{label}: refused ({error:?})"));
                for node in &s.nodes {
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
                let processor = RuntimeProcessor::default();
                processor.publish(graph);
                let mut peak = 0.0_f32;
                for _ in 0..4 {
                    let mut block = AudioBlock::new(2, FRAMES).unwrap();
                    for channel in 0..2 {
                        block
                            .channel_mut(channel)
                            .unwrap()
                            .fill(capture_level(&s, &EntityId::new("a")));
                    }
                    processor.process(&mut block);
                    for channel in 0..2 {
                        let samples = block.channel(channel).unwrap();
                        peak = samples.iter().fold(peak, |peak, v| peak.max(v.abs()));
                        if how.is_some() {
                            assert!(
                                is_exactly(samples, 0.0),
                                "{label}: channel {channel} is not silent"
                            );
                        }
                    }
                }
                if how.is_none() {
                    assert!(peak > 0.01, "{label}: the control chain is silent ({peak})");
                }
                checked += 1;
            }
        }
    }
    // 9 source kinds x 3 outputs x (everything on + 3 ways to be silent).
    assert_eq!(checked, 108);
}

// ---------------------------------------------------------------------------
// Connections that carry nothing must still carry nothing after the compiler
// resizes them (configuration review, C1). The control plane silences an
// input that is off or bypassed by zeroing its connections and presenting the
// node as on, so a step that rebuilds a matrix at another width with the
// default coefficients turned the microphone back on. These layouts all make
// the compiler resize or fold or re-route a connection.
// ---------------------------------------------------------------------------

use audiorouter_engine::{AudioBlockRing, RealtimeMixerFanout};

/// Passes the main signal through.
#[derive(Debug)]
struct Passthrough;

impl RealtimePluginProcessor for Passthrough {
    fn process(&self, _block: &mut AudioBlock) {}
}

/// Halves the main signal while its key carries anything.
#[derive(Debug)]
struct KeyGain;

impl RealtimePluginProcessor for KeyGain {
    fn process(&self, block: &mut AudioBlock) {
        block.clear();
    }
    fn process_with_sidechain(&self, main: &mut AudioBlock, key: Option<&AudioBlock>) {
        let active = key
            .and_then(|block| block.channel(0))
            .is_some_and(|samples| samples.iter().any(|sample| sample.abs() > 0.0));
        main.apply_gain(if active { 0.5 } else { 1.0 });
    }
}

fn sized_port(name: &str, direction: PortDirection, channels: u8) -> Port {
    Port {
        name: name.into(),
        direction,
        channels,
    }
}

fn edge_with(from: &str, to: &str, matrix: &[f32]) -> Edge {
    Edge {
        matrix: matrix.to_vec(),
        ..edge(from, to)
    }
}

fn mono_tool(id: &str, kind: NodeKind) -> Node {
    let mut node = plain(
        id,
        kind,
        vec![
            sized_port("in", PortDirection::Input, 1),
            sized_port("out", PortDirection::Output, 1),
        ],
    );
    if kind == NodeKind::Plugin {
        node.parameters = serde_json::from_value(json!({
            "path": "fixture.dll", "format": "vst2", "fingerprint": "a".repeat(64)
        }))
        .unwrap();
    }
    node
}

/// How a layout proves the silenced input is audible when it is on.
enum Control {
    /// These outputs carry the input: a peak on both channels.
    Peak(Vec<&'static str>),
    /// This output carries `b`, turned down by the input.
    Ducks(&'static str),
}

struct Resized {
    name: &'static str,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    control: Control,
    /// Carry only the input: exactly zero once it is silenced.
    silent: Vec<&'static str>,
    /// Carry only `b`: exactly its level.
    live: Vec<&'static str>,
    /// The layout reads the input's raw level (a Duck key), which only the
    /// per-input mute can silence.
    needs_mute: bool,
}

fn resized_layouts(a: NodeKind, with_b: bool) -> Vec<Resized> {
    let a_node = |channel_mode: Option<&str>| {
        let mut node = source_node("a", a);
        if let Some(mode) = channel_mode {
            node.parameters = serde_json::from_value(json!({ "channelMode": mode })).unwrap();
        }
        node
    };
    let b_node = || source_node("b", NodeKind::PhysicalInput);
    let mix = || through("mix", NodeKind::Mixer);
    // The output `out` carries only `a` without `b`, only `b` with it.
    let only = |outputs: &[&'static str]| -> (Vec<&'static str>, Vec<&'static str>) {
        if with_b {
            (vec![], outputs.to_vec())
        } else {
            (outputs.to_vec(), vec![])
        }
    };
    let b_nodes = |nodes: Vec<Node>| -> Vec<Node> {
        let mut nodes = nodes;
        if with_b {
            nodes.push(b_node());
        }
        nodes
    };
    let b_edges = |edges: Vec<Edge>, extra: Vec<Edge>| -> Vec<Edge> {
        let mut edges = edges;
        if with_b {
            edges.extend(extra);
        }
        edges
    };
    let identity = [1.0, 0.0, 0.0, 1.0];
    let mut layouts = Vec::new();

    // A stereo Mixer before a mono tool: the compiler narrows the Mixer.
    for (name, tool) in [
        (
            "stereo Mixer into a mono Plugin",
            mono_tool("tool", NodeKind::Plugin),
        ),
        (
            "stereo Mixer into a mono Gain",
            mono_tool("tool", NodeKind::Gain),
        ),
    ] {
        let (silent, live) = only(&["out"]);
        layouts.push(Resized {
            name,
            nodes: b_nodes(vec![a_node(None), mix(), tool, output("out")]),
            edges: b_edges(
                vec![
                    edge_with("a", "mix", &identity),
                    edge_with("mix", "tool", &[0.5, 0.5]),
                    edge_with("tool", "out", &[1.0, 1.0]),
                ],
                vec![edge_with("b", "mix", &identity)],
            ),
            control: Control::Peak(vec!["out"]),
            silent,
            live,
            needs_mute: false,
        });
    }
    // The microphone also reaches a second Mixer and a plain output.
    {
        let (silent, live) = only(&["out"]);
        let mut silent = silent;
        silent.push("tap");
        layouts.push(Resized {
            name: "stereo Mixer into a mono Plugin, source also straight to an output",
            nodes: b_nodes(vec![
                a_node(None),
                mix(),
                mono_tool("tool", NodeKind::Plugin),
                output("out"),
                output("tap"),
            ]),
            edges: b_edges(
                vec![
                    edge_with("a", "mix", &identity),
                    edge_with("mix", "tool", &[0.5, 0.5]),
                    edge_with("tool", "out", &[1.0, 1.0]),
                    edge_with("a", "tap", &identity),
                ],
                vec![edge_with("b", "mix", &identity)],
            ),
            control: Control::Peak(vec!["out", "tap"]),
            silent,
            live,
            needs_mute: false,
        });
    }
    // Folding a stereo interface input to one signal.
    // Only an Input Device folds its channels (`input_channel_mode_weights`).
    let modes: &[&str] = if a == NodeKind::PhysicalInput {
        &["mono", "left", "right"]
    } else {
        &[]
    };
    for mode in modes.iter().copied() {
        let (silent, live) = only(&["out"]);
        layouts.push(Resized {
            name: match mode {
                "mono" => "channelMode mono into a Mixer",
                "left" => "channelMode left into a Mixer",
                _ => "channelMode right into a Mixer",
            },
            nodes: b_nodes(vec![a_node(Some(mode)), mix(), output("out")]),
            edges: b_edges(
                vec![
                    edge_with("a", "mix", &identity),
                    edge_with("mix", "out", &identity),
                ],
                vec![edge_with("b", "mix", &identity)],
            ),
            control: Control::Peak(vec!["out"]),
            silent,
            live,
            needs_mute: false,
        });
    }
    // An Output Switch after the Mixer: one side gets the sound, one nothing.
    {
        let (mut silent, live) = only(&["side-a"]);
        silent.push("side-b");
        let mut switch = plain(
            "osw",
            NodeKind::OutputSwitch,
            vec![
                port("in", PortDirection::Input),
                port("a", PortDirection::Output),
                port("b", PortDirection::Output),
            ],
        );
        switch.parameters = serde_json::from_value(json!({ "selected": "a" })).unwrap();
        layouts.push(Resized {
            name: "Mixer into an Output Switch",
            nodes: b_nodes(vec![
                a_node(None),
                mix(),
                switch,
                output("side-a"),
                output("side-b"),
            ]),
            edges: b_edges(
                vec![
                    edge_with("a", "mix", &identity),
                    edge_with("mix", "osw", &identity),
                    edge_with("osw.a", "side-a", &identity),
                    edge_with("osw.b", "side-b", &identity),
                ],
                vec![edge_with("b", "mix", &identity)],
            ),
            control: Control::Peak(vec!["side-a"]),
            silent,
            live,
            needs_mute: false,
        });
    }
    // A Recorder is a sink on the microphone's own path: its branch carries
    // what the microphone delivers to it.
    {
        layouts.push(Resized {
            name: "Recorder on the source",
            nodes: b_nodes(vec![
                a_node(None),
                plain(
                    "rec",
                    NodeKind::Recorder,
                    vec![port("in", PortDirection::Input)],
                ),
                output("out"),
                output("other"),
            ]),
            edges: b_edges(
                vec![
                    edge_with("a", "rec", &identity),
                    edge_with("a", "out", &identity),
                ],
                vec![edge_with("b", "other", &identity)],
            ),
            control: Control::Peak(vec!["rec", "out"]),
            silent: vec!["rec", "out"],
            live: if with_b { vec!["other"] } else { vec![] },
            needs_mute: false,
        });
    }
    // A Duck keyed on the input ducks another path by the input's raw level.
    if with_b {
        layouts.push(Resized {
            name: "Duck keyed on the input",
            nodes: vec![
                a_node(None),
                output("heard"),
                b_node(),
                {
                    let mut duck = through("duck", NodeKind::Duck);
                    duck.parameters = serde_json::from_value(json!({
                        "keyNodeId": "a", "thresholdDb": -30.0, "amountDb": 12.0,
                        "attackMs": 5.0, "holdMs": 50.0, "releaseMs": 50.0
                    }))
                    .unwrap();
                    duck
                },
                output("ducked"),
            ],
            edges: vec![
                edge_with("a", "heard", &identity),
                edge_with("b", "duck", &identity),
                edge_with("duck", "ducked", &identity),
            ],
            control: Control::Ducks("ducked"),
            silent: vec!["heard"],
            live: vec!["ducked"],
            needs_mute: true,
        });
    }
    // The input as the key of a plugin's side-chain.
    if with_b {
        let mut plug = plain(
            "plug",
            NodeKind::Plugin,
            vec![
                port("in", PortDirection::Input),
                port("out", PortDirection::Output),
                sized_port("sidechain", PortDirection::Input, 1),
            ],
        );
        plug.parameters = serde_json::from_value(json!({
            "path": "fixture.dll", "format": "vst2", "fingerprint": "a".repeat(64)
        }))
        .unwrap();
        layouts.push(Resized {
            name: "input as a plugin's key",
            nodes: vec![a_node(None), b_node(), plug, output("out")],
            edges: vec![
                edge_with("a", "plug.sidechain", &[0.5, 0.5]),
                edge_with("b", "plug", &identity),
                edge_with("plug", "out", &identity),
            ],
            control: Control::Ducks("out"),
            silent: vec![],
            live: vec!["out"],
            needs_mute: false,
        });
    }
    layouts
}

#[derive(Clone, Copy, Debug)]
enum Way {
    /// The control plane's form: on, with every connection zeroed.
    ZeroedConnections,
    /// The same, and the worker's per-input mute set.
    ZeroedAndMuted,
    /// The engine's own flags, with nothing else done.
    Off,
    Bypassed,
}

fn compile_with_stubs(session: &Session) -> CompiledPathSet {
    let media = HashMap::new();
    let workers = session
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Plugin)
        .map(|node| {
            let stub: Arc<dyn RealtimePluginProcessor> = if node.plugin_sidechain_port().is_some() {
                Arc::new(KeyGain)
            } else {
                Arc::new(Passthrough)
            };
            (node.id.clone(), stub)
        })
        .collect();
    compile_native_paths_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        &workers,
        &media,
    )
    .unwrap_or_else(|error| panic!("{}: refused ({error:?})", session.name))
}

/// Run the route on a real worker (the realtime fan-out) and return, for each
/// output, every sample of both channels over the last quanta.
fn play_on_worker(
    session: &Session,
    muted: &[&str],
    quanta: usize,
) -> HashMap<String, [Vec<f32>; 2]> {
    let set = compile_with_stubs(session);
    let inputs = set.input_node_ids().to_vec();
    let outputs = set.output_node_ids().to_vec();
    let mut fanout =
        RealtimeMixerFanout::from_paths(set, 4, &vec![2; inputs.len()], FRAMES).unwrap();
    for id in muted {
        assert!(fanout.set_input_muted_by_node(&EntityId::new(*id), true));
    }
    let rings = outputs
        .iter()
        .map(|_| AudioBlockRing::new(4, 2, FRAMES).unwrap())
        .collect::<Vec<_>>();
    let destinations = rings.iter().collect::<Vec<_>>();
    let mut seen = HashMap::<String, [Vec<f32>; 2]>::new();
    for quantum in 0..quanta {
        for (index, id) in inputs.iter().enumerate() {
            let level = capture_level(session, id);
            let mut block = AudioBlock::new(2, FRAMES).unwrap();
            for channel in 0..2 {
                block.channel_mut(channel).unwrap().fill(level);
            }
            assert!(fanout
                .try_submit_input(index, RuntimeGeneration::new(1), &block)
                .unwrap());
        }
        fanout.process_once(&destinations).unwrap();
        for (id, ring) in outputs.iter().zip(&rings) {
            if let Some(block) = ring.try_receive() {
                if quantum + 8 >= quanta {
                    let entry = seen.entry(id.as_str().to_owned()).or_default();
                    for (channel, samples) in entry.iter_mut().enumerate() {
                        samples.extend_from_slice(block.channel(channel).unwrap());
                    }
                }
                assert!(ring.try_recycle(block).is_ok());
            }
        }
    }
    let _ = &mut fanout;
    seen
}

fn silenced_session(layout: &Resized, label: &str, way: Option<Way>) -> Session {
    let mut s = session(label, layout.nodes.clone(), &[]);
    s.edges = layout.edges.clone();
    match way {
        None => {}
        Some(Way::ZeroedConnections | Way::ZeroedAndMuted) => {
            for edge in s
                .edges
                .iter_mut()
                .filter(|edge| edge.source_node.as_str() == "a")
            {
                edge.matrix.fill(0.0);
            }
        }
        Some(Way::Off) => {
            s.nodes
                .iter_mut()
                .find(|n| n.id.as_str() == "a")
                .unwrap()
                .enabled = false;
        }
        Some(Way::Bypassed) => {
            s.nodes
                .iter_mut()
                .find(|n| n.id.as_str() == "a")
                .unwrap()
                .bypass = true;
        }
    }
    s
}

fn both(samples: &[Vec<f32>; 2], test: impl Fn(f32) -> bool) -> bool {
    samples
        .iter()
        .all(|channel| !channel.is_empty() && channel.iter().copied().all(&test))
}

#[test]
fn a_connection_that_carries_nothing_still_carries_nothing_after_the_compiler_resizes_it() {
    let natives = sources()
        .into_iter()
        .filter(|kind| !renders_own_audio(*kind))
        .collect::<Vec<_>>();
    assert_eq!(natives.len(), 5, "the native sources the table covers");
    let ways_without_key = [
        Way::ZeroedConnections,
        Way::ZeroedAndMuted,
        Way::Off,
        Way::Bypassed,
    ];
    let mut failures = Vec::new();
    let mut checked = 0;
    let mut expected = 0;
    for with_b in [false, true] {
        for kind in &natives {
            for layout in resized_layouts(*kind, with_b) {
                let ways: &[Way] = if layout.needs_mute {
                    &[Way::ZeroedAndMuted]
                } else {
                    &ways_without_key
                };
                // The control, plus one run per way.
                expected += 1 + ways.len();

                let label = format!("{kind:?} / {} / on", layout.name);
                let on = silenced_session(&layout, &label, None);
                let heard = play_on_worker(&on, &[], 220);
                checked += 1;
                match &layout.control {
                    Control::Peak(outputs) => {
                        for id in outputs {
                            let ok = heard
                                .get(*id)
                                .is_some_and(|samples| both(samples, |_| true))
                                && heard[*id]
                                    .iter()
                                    .all(|channel| channel.iter().any(|v| v.abs() > 0.01));
                            if !ok {
                                failures
                                    .push(format!("{label}: {id} is not audible on both channels"));
                            }
                        }
                    }
                    Control::Ducks(id) => {
                        let last = heard.get(*id).map(|s| s[0][s[0].len() - 1]);
                        if !last.is_some_and(|v| v < LIVE_LEVEL - 0.02) {
                            failures.push(format!("{label}: {id} is not turned down ({last:?})"));
                        }
                    }
                }

                for way in ways {
                    let label = format!("{kind:?} / {} / {way:?}", layout.name);
                    let s = silenced_session(&layout, &label, Some(*way));
                    let muted: &[&str] = if matches!(way, Way::ZeroedAndMuted) {
                        &["a"]
                    } else {
                        &[]
                    };
                    let out = play_on_worker(&s, muted, 220);
                    checked += 1;
                    for id in &layout.silent {
                        match out.get(*id) {
                            Some(samples) if both(samples, |v| v == 0.0) => {}
                            // An off input is dropped from the graph, and an
                            // output only it fed (`silent` lists exactly those) is never opened.
                            None if matches!(way, Way::Off) => {}
                            Some(samples) => failures.push(format!(
                                "{label}: {id} is not silent (peak {})",
                                samples
                                    .iter()
                                    .flatten()
                                    .fold(0.0_f32, |peak, v| peak.max(v.abs()))
                            )),
                            None => failures.push(format!("{label}: {id} has no output")),
                        }
                    }
                    for id in &layout.live {
                        match out.get(*id) {
                            Some(samples) if both(samples, |v| (v - LIVE_LEVEL).abs() < 1e-5) => {}
                            Some(samples) => failures.push(format!(
                                "{label}: {id} should carry only b ({LIVE_LEVEL}), peak {}",
                                samples
                                    .iter()
                                    .flatten()
                                    .fold(0.0_f32, |peak, v| peak.max(v.abs()))
                            )),
                            None => failures.push(format!("{label}: {id} has no output")),
                        }
                    }
                }
            }
        }
    }
    assert_eq!(checked, expected, "every planned check ran");
    // Per source and `b` setting: every layout costs a control and four ways,
    // except the Duck layout (with `b` only), which needs the mute and costs a
    // control and one way. The plugin-key layout also exists with `b` only.
    let expected_total: usize = natives
        .iter()
        .map(|kind| {
            let layouts = 5 + if *kind == NodeKind::PhysicalInput {
                3
            } else {
                0
            };
            let without_b = layouts * 5;
            let with_b = (layouts + 1) * 5 + 2;
            without_b + with_b
        })
        .sum();
    assert_eq!(checked, expected_total, "the planned count");
    assert!(
        failures.is_empty(),
        "{} of {checked} checks failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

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
    plain(
        id,
        NodeKind::PhysicalOutput,
        vec![port("in", PortDirection::Input)],
    )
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
        .map(|_| AudioBlock::new(2, FRAMES).unwrap())
        .collect::<Vec<_>>();
    path.process(
        &inputs,
        &mut scratch,
        &mut outputs.iter_mut().collect::<Vec<_>>(),
    )
    .unwrap_or_else(|error| panic!("{label}: {error:?}"));
    for (id, block) in path.output_node_ids().iter().zip(&outputs) {
        let entry = samples.entry(id.as_str().to_owned()).or_default();
        for channel in 0..2 {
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

/// The layouts must be real routes: with every node on, `a` reaches the
/// outputs the table says it does (a generator once it plays), and the
/// other source reaches the `live` outputs at its own level.
#[test]
fn every_layout_plays_when_everything_is_on() {
    for kind in sources() {
        for layout in layouts(kind) {
            let label = format!("{kind:?} / {} / all on", layout.name);
            let s = session(&label, layout.nodes, &layout.edges);
            let set = compile(&s).unwrap_or_else(|error| panic!("{label}: {error}"));
            start_generators(&set, &s);
            let out = run(&s, &label, &set);
            for id in &layout.a_reaches {
                let peak = out[*id].iter().fold(0.0_f32, |peak, v| peak.max(v.abs()));
                assert!(peak > 0.01, "{label}: {id} is silent ({peak})");
            }
        }
    }
}

#[test]
fn an_off_or_bypassed_source_is_exactly_silent_in_every_layout() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for kind in sources() {
        for how in SILENCES {
            for layout in layouts(kind) {
                let label = format!("{kind:?} {how:?} / {}", layout.name);
                let s = silence(session(&label, layout.nodes, &layout.edges), how);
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
                        // inputs remain, so that output is never opened.
                        None if !matches!(how, Silence::Bypassed) => {}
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
/// old graph went on playing the microphone.
#[test]
fn the_single_chain_compiler_silences_an_off_or_bypassed_source() {
    use audiorouter_engine::{compile_session, RuntimeProcessor};
    for kind in sources() {
        for how in SILENCES {
            let label = format!("single chain {kind:?} {how:?}");
            let s = silence(
                session(
                    &label,
                    vec![
                        source_node("a", kind),
                        through("t1", NodeKind::Meter),
                        output("o1"),
                    ],
                    &[("a", "t1"), ("t1", "o1")],
                ),
                how,
            );
            let graph = compile_session(&s, RuntimeGeneration::new(1))
                .unwrap_or_else(|error| panic!("{label}: refused ({error:?})"));
            let processor = RuntimeProcessor::default();
            processor.publish(graph);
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
                    assert!(
                        is_exactly(block.channel(channel).unwrap(), 0.0),
                        "{label}: channel {channel} is not silent"
                    );
                }
            }
        }
    }
}

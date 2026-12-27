//! Mono and stereo cards in every combination (configuration review WP6,
//! follow-up). Whatever mix of one- and two-channel cards a route has (input,
//! tool, output), it must be heard on both ears at the level the card widths
//! imply: a mono signal is copied to both ears, a stereo one folded as
//! 0.5 left + 0.5 right, and nothing else changes the level.
//!
//! The control plane widens the cards before it compiles for any worker
//! (`adapt_native_paths_session` and `compile_session_graph_with_audio`); the
//! tests do the same, with the engine functions it calls.
//!
//! Both compilers are driven: the one-chain graph of `RuntimeProcessor` (the
//! endpoint worker feeds it stereo blocks) and the multi-path set (its input
//! blocks have the width of the input card). Before the output cards were
//! widened inside the engine (`widen_output_cards`), a mono output card made
//! the one-chain graph clear its block, with no error (a running, silent
//! route), and made the multi-path set refuse its stereo output ring.
use std::collections::HashMap;

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio,
    compile_session_at_sample_rate_with_plugins_and_audio, widen_output_cards, widen_plain_chain,
    AudioBlock, RuntimeGeneration, RuntimeProcessor, PROCESSING_QUANTUM_FRAMES,
};

const FRAMES: usize = PROCESSING_QUANTUM_FRAMES;
const FED: [f32; 2] = [0.5, 0.3];

fn port(name: &str, direction: PortDirection, channels: u8) -> Port {
    Port {
        name: name.into(),
        direction,
        channels,
    }
}

fn card(id: &str, kind: NodeKind, channels: u8) -> Node {
    let ports = match kind {
        NodeKind::PhysicalInput => vec![port("out", PortDirection::Output, channels)],
        NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Recorder => vec![port("in", PortDirection::Input, channels)],
        _ => vec![
            port("in", PortDirection::Input, channels),
            port("out", PortDirection::Output, channels),
        ],
    };
    let parameters = match kind {
        NodeKind::NetworkSend => {
            serde_json::from_value(serde_json::json!({ "host": "192.168.1.20", "port": 48000 }))
                .unwrap()
        }
        NodeKind::VirtualCaptureSink => {
            serde_json::from_value(serde_json::json!({ "busId": "bus-1" })).unwrap()
        }
        _ => Default::default(),
    };
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters,
        ports,
    }
}

/// The matrix the control plane and the UI give a connection between cards of
/// these widths (rows are destination channels).
fn matrix(from: u8, to: u8) -> Vec<f32> {
    match (from, to) {
        (1, 2) => vec![1.0, 1.0],
        (2, 1) => vec![0.5, 0.5],
        (_, _) => (0..usize::from(from) * usize::from(to))
            .map(|index| {
                if index / usize::from(from) == index % usize::from(from) {
                    1.0
                } else {
                    0.0
                }
            })
            .collect(),
    }
}

fn edge(from: &str, to: &str, from_width: u8, to_width: u8) -> Edge {
    Edge {
        id: EntityId::new(format!("{from}->{to}")),
        source_node: EntityId::new(from),
        source_port: "out".into(),
        destination_node: EntityId::new(to),
        destination_port: "in".into(),
        matrix: matrix(from_width, to_width),
        enabled: true,
    }
}

/// `mic -> gain -> sink`, each card with its own width.
fn route(sink: NodeKind, input: u8, tool: u8, output: u8) -> Session {
    Session {
        id: EntityId::new("widths"),
        name: "widths".into(),
        schema_version: 1,
        revision: 1,
        nodes: vec![
            card("mic", NodeKind::PhysicalInput, input),
            card("gain", NodeKind::Gain, tool),
            card("out", sink, output),
        ],
        edges: vec![
            edge("mic", "gain", input, tool),
            edge("gain", "out", tool, output),
        ],
    }
}

/// The reference: a mono signal is copied, a stereo one folded to 0.5 L + 0.5 R.
fn convert(signal: &[f32], width: usize) -> Vec<f32> {
    match (signal.len(), width) {
        (from, to) if from == to => signal.to_vec(),
        (1, to) => vec![signal[0]; to],
        (from, 1) => vec![signal.iter().sum::<f32>() / from as f32],
        _ => unreachable!("only 1 and 2 channels are modelled"),
    }
}

fn levels(block: &AudioBlock) -> [f32; 2] {
    let peak = |channel: usize| {
        block
            .channel(channel)
            .unwrap()
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    };
    [peak(0), peak(1)]
}

fn close(heard: [f32; 2], wanted: [f32; 2]) -> bool {
    (heard[0] - wanted[0]).abs() < 1e-3 && (heard[1] - wanted[1]).abs() < 1e-3
}

const SINKS: [NodeKind; 4] = [
    NodeKind::PhysicalOutput,
    NodeKind::VirtualCaptureSink,
    NodeKind::NetworkSend,
    NodeKind::Recorder,
];

#[test]
fn the_one_chain_graph_plays_every_mix_of_mono_and_stereo_cards() {
    let mut wrong = Vec::new();
    for sink in SINKS {
        for input in [1_u8, 2] {
            for tool in [1_u8, 2] {
                for output in [1_u8, 2] {
                    let name = format!("{sink:?}: input {input}, tool {tool}, output {output}");
                    let session = route(sink, input, tool, output);
                    // The control plane widens a plain chain before it compiles it
                    // for any worker (`compile_session_graph_with_audio`).
                    let widened = widen_plain_chain(&session);
                    let graph = match compile_session_at_sample_rate_with_plugins_and_audio(
                        &widened,
                        RuntimeGeneration::new(1),
                        48_000,
                        &HashMap::new(),
                        &HashMap::new(),
                    ) {
                        Ok(graph) => graph,
                        Err(error) => {
                            wrong.push(format!("{name}: refused {error:?}"));
                            continue;
                        }
                    };
                    let processor = RuntimeProcessor::default();
                    processor.publish(graph);
                    // The endpoint worker always hands over a stereo block.
                    let mut block = AudioBlock::new(2, FRAMES).unwrap();
                    for (channel, level) in FED.iter().enumerate() {
                        block.channel_mut(channel).unwrap().fill(*level);
                    }
                    for _ in 0..8 {
                        for (channel, level) in FED.iter().enumerate() {
                            block.channel_mut(channel).unwrap().fill(*level);
                        }
                        processor.process(&mut block);
                    }
                    let mut signal = convert(&FED, usize::from(input));
                    signal = convert(&signal, usize::from(tool));
                    signal = convert(&signal, usize::from(output));
                    signal = convert(&signal, 2);
                    let wanted = [signal[0], signal[1]];
                    let heard = levels(&block);
                    if !close(heard, wanted) {
                        wrong.push(format!("{name}: heard {heard:?}, wanted {wanted:?}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn the_multi_path_set_plays_every_mix_of_mono_and_stereo_cards() {
    let mut wrong = Vec::new();
    for sink in SINKS {
        for input in [1_u8, 2] {
            for tool in [1_u8, 2] {
                for output in [1_u8, 2] {
                    let name = format!("{sink:?}: input {input}, tool {tool}, output {output}");
                    let session = route(sink, input, tool, output);
                    let set = match compile_native_paths_with_plugins_and_audio(
                        &widen_output_cards(&session),
                        RuntimeGeneration::new(1),
                        &Default::default(),
                        &Default::default(),
                    ) {
                        Ok(set) => set,
                        Err(error) => {
                            wrong.push(format!("{name}: refused {error:?}"));
                            continue;
                        }
                    };
                    let path = &set.paths()[0];
                    // The input block has the width of the input card.
                    let fed = &FED[..usize::from(input)];
                    let mut source = AudioBlock::new(usize::from(input), FRAMES).unwrap();
                    for (channel, level) in fed.iter().enumerate() {
                        source.channel_mut(channel).unwrap().fill(*level);
                    }
                    let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
                    let mut out = AudioBlock::new(2, FRAMES).unwrap();
                    let mut failed = None;
                    for _ in 0..8 {
                        if let Err(error) = path.process(
                            std::slice::from_ref(&source),
                            &mut scratch,
                            &mut [&mut out],
                        ) {
                            failed = Some(error);
                            break;
                        }
                    }
                    if let Some(error) = failed {
                        wrong.push(format!("{name}: process failed {error:?}"));
                        continue;
                    }
                    let mut signal = convert(fed, usize::from(tool));
                    signal = convert(&signal, usize::from(output));
                    signal = convert(&signal, 2);
                    let wanted = [signal[0], signal[1]];
                    let heard = levels(&out);
                    if !close(heard, wanted) {
                        wrong.push(format!("{name}: heard {heard:?}, wanted {wanted:?}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Two inputs meeting in a Mixer or an Input Switch, then a tool and an
/// output card, in every width combination.
#[test]
fn the_multi_path_set_plays_mono_and_stereo_cards_through_a_mixer_and_a_switch() {
    let mut wrong = Vec::new();
    for hub in [NodeKind::Mixer, NodeKind::InputSwitch] {
        for first in [1_u8, 2] {
            for second in [1_u8, 2] {
                for hub_width in [1_u8, 2] {
                    for tool in [1_u8, 2] {
                        for output in [1_u8, 2] {
                            let name = format!(
                                "{hub:?}: inputs {first}+{second}, hub {hub_width}, tool {tool}, output {output}"
                            );
                            let ports = |from: &str| {
                                if hub == NodeKind::InputSwitch {
                                    if from == "game" {
                                        "b"
                                    } else {
                                        "a"
                                    }
                                } else {
                                    "in"
                                }
                            };
                            let mut mixer = card("hub", hub, hub_width);
                            if hub == NodeKind::InputSwitch {
                                mixer.ports = vec![
                                    port("a", PortDirection::Input, hub_width),
                                    port("b", PortDirection::Input, hub_width),
                                    port("out", PortDirection::Output, hub_width),
                                ];
                            } else {
                                mixer.ports = vec![
                                    port("in", PortDirection::Input, hub_width),
                                    port("out", PortDirection::Output, hub_width),
                                ];
                            }
                            let feed = |from: &str, width: u8| {
                                let mut e = edge(from, "hub", width, hub_width);
                                e.destination_port = ports(from).into();
                                e.id = EntityId::new(format!("{from}->hub"));
                                e
                            };
                            let session = Session {
                                id: EntityId::new("widths"),
                                name: "widths".into(),
                                schema_version: 1,
                                revision: 1,
                                nodes: vec![
                                    card("mic", NodeKind::PhysicalInput, first),
                                    card("game", NodeKind::PhysicalInput, second),
                                    mixer,
                                    card("gain", NodeKind::Gain, tool),
                                    card("out", NodeKind::PhysicalOutput, output),
                                ],
                                edges: vec![
                                    feed("mic", first),
                                    feed("game", second),
                                    edge("hub", "gain", hub_width, tool),
                                    edge("gain", "out", tool, output),
                                ],
                            };
                            let set = match compile_native_paths_with_plugins_and_audio(
                                &widen_output_cards(&session),
                                RuntimeGeneration::new(1),
                                &Default::default(),
                                &Default::default(),
                            ) {
                                Ok(set) => set,
                                Err(error) => {
                                    wrong.push(format!("{name}: refused {error:?}"));
                                    continue;
                                }
                            };
                            let path = &set.paths()[0];
                            // A switch plays side A; a Mixer adds both inputs.
                            let fed = |width: u8, level: f32| {
                                let mut block =
                                    AudioBlock::new(usize::from(width), FRAMES).unwrap();
                                for (channel, fed_level) in
                                    FED.iter().enumerate().take(usize::from(width))
                                {
                                    block.channel_mut(channel).unwrap().fill(*fed_level * level);
                                }
                                block
                            };
                            let sources: Vec<AudioBlock> = path
                                .input_node_ids()
                                .iter()
                                .map(|id| {
                                    if id.as_str() == "mic" {
                                        fed(first, 1.0)
                                    } else {
                                        fed(second, 0.5)
                                    }
                                })
                                .collect();
                            let mut scratch =
                                AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
                            let mut out = AudioBlock::new(2, FRAMES).unwrap();
                            let mut failed = None;
                            for _ in 0..40 {
                                if let Err(error) =
                                    path.process(&sources, &mut scratch, &mut [&mut out])
                                {
                                    failed = Some(error);
                                    break;
                                }
                            }
                            if let Some(error) = failed {
                                wrong.push(format!("{name}: process failed {error:?}"));
                                continue;
                            }
                            // Reference: each input converted to the hub's width. The connected
                            // compiler (stage 4c) keeps a Mixer or switch at its own width and
                            // widens only the edge that leaves it.
                            let a = convert(&FED[..usize::from(first)], usize::from(hub_width));
                            let b: Vec<f32> =
                                convert(&FED[..usize::from(second)], usize::from(hub_width))
                                    .iter()
                                    .map(|v| v * 0.5)
                                    .collect();
                            let mut signal: Vec<f32> = if hub == NodeKind::Mixer {
                                a.iter().zip(&b).map(|(x, y)| x + y).collect()
                            } else {
                                a
                            };
                            signal = convert(&signal, usize::from(tool));
                            signal = convert(&signal, usize::from(output));
                            signal = convert(&signal, 2);
                            let wanted = [signal[0], signal[1]];
                            let heard = levels(&out);
                            if !close(heard, wanted) {
                                wrong.push(format!("{name}: heard {heard:?}, wanted {wanted:?}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// An edge between ports of different widths cannot be played by the one-chain
/// graph (its matrices are square, one per port width): the first block used to
/// fail and be cleared with no error, a running, silent route. It is refused when
/// the route is compiled. `widen_plain_chain` is what makes such a chain legal.
#[test]
fn an_edge_between_ports_of_different_widths_is_refused_at_compile_time() {
    for (input, tool, output) in [(1_u8, 2_u8, 2_u8), (2, 2, 1), (1, 1, 2), (2, 1, 1)] {
        let session = route(NodeKind::PhysicalOutput, input, tool, output);
        let compile = |session: &Session| {
            compile_session_at_sample_rate_with_plugins_and_audio(
                session,
                RuntimeGeneration::new(1),
                48_000,
                &HashMap::new(),
                &HashMap::new(),
            )
        };
        assert!(
            compile(&session).is_err(),
            "{input}-{tool}-{output}: a mixed-width one-chain graph compiled"
        );
        assert!(
            compile(&widen_plain_chain(&session)).is_ok(),
            "{input}-{tool}-{output}: the widened chain is refused"
        );
    }
}

/// `mic -> Recorder -> Mixer -> Mixer -> output` (the connected compiler): a Recorder that passes the audio on
/// has an output port as well, and both are widened together. Its input and
/// output widths must never differ (the engine refuses that shape).
#[test]
fn an_in_line_recorder_plays_in_every_mono_and_stereo_mix() {
    let mut wrong = Vec::new();
    for input in [1_u8, 2] {
        for recorder in [1_u8, 2] {
            for output in [1_u8, 2] {
                let name = format!("input {input}, recorder {recorder}, output {output}");
                let mut rec = card("rec", NodeKind::Recorder, recorder);
                rec.ports = vec![
                    port("in", PortDirection::Input, recorder),
                    port("out", PortDirection::Output, recorder),
                ];
                let session = Session {
                    id: EntityId::new("widths"),
                    name: "widths".into(),
                    schema_version: 1,
                    revision: 1,
                    nodes: vec![
                        card("mic", NodeKind::PhysicalInput, input),
                        rec,
                        card("hub", NodeKind::Mixer, recorder),
                        card("hub2", NodeKind::Mixer, recorder),
                        card("out", NodeKind::PhysicalOutput, output),
                    ],
                    edges: vec![
                        edge("mic", "rec", input, recorder),
                        edge("rec", "hub", recorder, recorder),
                        edge("hub", "hub2", recorder, recorder),
                        edge("hub2", "out", recorder, output),
                    ],
                };
                let set = match compile_native_paths_with_plugins_and_audio(
                    &widen_output_cards(&session),
                    RuntimeGeneration::new(1),
                    &Default::default(),
                    &Default::default(),
                ) {
                    Ok(set) => set,
                    Err(error) => {
                        wrong.push(format!("{name}: refused {error:?}"));
                        continue;
                    }
                };
                let path = &set.paths()[0];
                let mut source = AudioBlock::new(usize::from(input), FRAMES).unwrap();
                for (channel, level) in FED.iter().enumerate().take(usize::from(input)) {
                    source.channel_mut(channel).unwrap().fill(*level);
                }
                let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
                // Every output card is stereo once widened; the Recorder's own
                // branch is one of them.
                let mut outputs: Vec<AudioBlock> = path
                    .output_node_ids()
                    .iter()
                    .map(|_| AudioBlock::new(2, FRAMES).unwrap())
                    .collect();
                let mut failed = None;
                for _ in 0..40 {
                    let mut refs: Vec<&mut AudioBlock> = outputs.iter_mut().collect();
                    if let Err(error) =
                        path.process(std::slice::from_ref(&source), &mut scratch, &mut refs)
                    {
                        failed = Some(error);
                        break;
                    }
                }
                if let Some(error) = failed {
                    wrong.push(format!("{name}: process failed {error:?}"));
                    continue;
                }
                let mut signal = convert(&FED[..usize::from(input)], usize::from(recorder));
                signal = convert(&signal, usize::from(output));
                signal = convert(&signal, 2);
                let wanted = [signal[0], signal[1]];
                let index = path
                    .output_node_ids()
                    .iter()
                    .position(|id| id.as_str() == "out")
                    .unwrap();
                let heard = levels(&outputs[index]);
                if !close(heard, wanted) {
                    wrong.push(format!("{name}: heard {heard:?}, wanted {wanted:?}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// `mic -> Output Switch -> two output cards`: every width of the switch and of
/// both cards. Side A plays by default, and it is heard on both ears.
#[test]
fn the_multi_path_set_plays_mono_and_stereo_cards_through_an_output_switch() {
    let mut wrong = Vec::new();
    for input in [1_u8, 2] {
        for switch in [1_u8, 2] {
            for side_a in [1_u8, 2] {
                for side_b in [1_u8, 2] {
                    let name = format!("input {input}, switch {switch}, A {side_a}, B {side_b}");
                    let mut hub = card("sw", NodeKind::OutputSwitch, switch);
                    hub.ports = vec![
                        port("in", PortDirection::Input, switch),
                        port("a", PortDirection::Output, switch),
                        port("b", PortDirection::Output, switch),
                    ];
                    let from_side = |side: &str, to: &str, width: u8| {
                        let mut e = edge("sw", to, switch, width);
                        e.source_port = side.into();
                        e.id = EntityId::new(format!("sw-{side}->{to}"));
                        e
                    };
                    let session = Session {
                        id: EntityId::new("widths"),
                        name: "widths".into(),
                        schema_version: 1,
                        revision: 1,
                        nodes: vec![
                            card("mic", NodeKind::PhysicalInput, input),
                            hub,
                            card("outa", NodeKind::PhysicalOutput, side_a),
                            card("outb", NodeKind::PhysicalOutput, side_b),
                        ],
                        edges: vec![
                            edge("mic", "sw", input, switch),
                            from_side("a", "outa", side_a),
                            from_side("b", "outb", side_b),
                        ],
                    };
                    let set = match compile_native_paths_with_plugins_and_audio(
                        &widen_output_cards(&session),
                        RuntimeGeneration::new(1),
                        &Default::default(),
                        &Default::default(),
                    ) {
                        Ok(set) => set,
                        Err(error) => {
                            wrong.push(format!("{name}: refused {error:?}"));
                            continue;
                        }
                    };
                    let path = &set.paths()[0];
                    let mut source = AudioBlock::new(usize::from(input), FRAMES).unwrap();
                    for (channel, level) in FED.iter().enumerate().take(usize::from(input)) {
                        source.channel_mut(channel).unwrap().fill(*level);
                    }
                    let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
                    let mut outputs: Vec<AudioBlock> = path
                        .output_node_ids()
                        .iter()
                        .map(|_| AudioBlock::new(2, FRAMES).unwrap())
                        .collect();
                    let mut failed = None;
                    for _ in 0..40 {
                        let mut refs: Vec<&mut AudioBlock> = outputs.iter_mut().collect();
                        if let Err(error) =
                            path.process(std::slice::from_ref(&source), &mut scratch, &mut refs)
                        {
                            failed = Some(error);
                            break;
                        }
                    }
                    if let Some(error) = failed {
                        wrong.push(format!("{name}: process failed {error:?}"));
                        continue;
                    }
                    let mut signal = convert(&FED[..usize::from(input)], usize::from(switch));
                    signal = convert(&signal, usize::from(side_a));
                    signal = convert(&signal, 2);
                    let wanted = [signal[0], signal[1]];
                    let index = path
                        .output_node_ids()
                        .iter()
                        .position(|id| id.as_str() == "outa")
                        .unwrap();
                    let heard = levels(&outputs[index]);
                    if !close(heard, wanted) {
                        wrong.push(format!("{name}: heard {heard:?}, wanted {wanted:?}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A plugin that halves what it is given, so a bypassed or skipped plugin
/// cannot pass the level check.
#[derive(Debug)]
struct Halver;

impl audiorouter_engine::RealtimePluginProcessor for Halver {
    fn process(&self, block: &mut AudioBlock) {
        for channel in 0..block.channels() {
            for sample in block.channel_mut(channel).unwrap() {
                *sample *= 0.5;
            }
        }
    }
}

/// `mic -> Plugin -> output` with every width mix. The UI creates plugin nodes
/// with one channel, so the all-mono chain is the ordinary case; it is not a
/// plain chain, so the control plane gives it to the multi-path worker.
#[test]
fn the_multi_path_set_plays_a_plugin_between_mono_and_stereo_cards() {
    let mut wrong = Vec::new();
    for input in [1_u8, 2] {
        for plugin in [1_u8, 2] {
            for output in [1_u8, 2] {
                let name = format!("input {input}, plugin {plugin}, output {output}");
                let mut session = route(NodeKind::PhysicalOutput, input, plugin, output);
                session.nodes[1] = card("gain", NodeKind::Plugin, plugin);
                let plugins: HashMap<
                    EntityId,
                    std::sync::Arc<dyn audiorouter_engine::RealtimePluginProcessor>,
                > = HashMap::from([(
                    EntityId::new("gain"),
                    std::sync::Arc::new(Halver) as std::sync::Arc<_>,
                )]);
                let set = match compile_native_paths_with_plugins_and_audio(
                    &widen_output_cards(&session),
                    RuntimeGeneration::new(1),
                    &plugins,
                    &HashMap::new(),
                ) {
                    Ok(set) => set,
                    Err(error) => {
                        wrong.push(format!("{name}: refused {error:?}"));
                        continue;
                    }
                };
                let path = &set.paths()[0];
                let mut source = AudioBlock::new(usize::from(input), FRAMES).unwrap();
                for (channel, level) in FED.iter().enumerate().take(usize::from(input)) {
                    source.channel_mut(channel).unwrap().fill(*level);
                }
                let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
                let mut out = AudioBlock::new(2, FRAMES).unwrap();
                let mut failed = None;
                for _ in 0..40 {
                    if let Err(error) =
                        path.process(std::slice::from_ref(&source), &mut scratch, &mut [&mut out])
                    {
                        failed = Some(error);
                        break;
                    }
                }
                if let Some(error) = failed {
                    wrong.push(format!("{name}: process failed {error:?}"));
                    continue;
                }
                let mut signal = convert(&FED[..usize::from(input)], usize::from(plugin));
                for level in &mut signal {
                    *level *= 0.5;
                }
                signal = convert(&signal, usize::from(output));
                signal = convert(&signal, 2);
                let wanted = [signal[0], signal[1]];
                let heard = levels(&out);
                if !close(heard, wanted) {
                    wrong.push(format!("{name}: heard {heard:?}, wanted {wanted:?}"));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

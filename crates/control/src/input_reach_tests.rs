//! `input_is_silent` decides from the saved graph alone which sources a
//! running worker mutes. If it calls a source silent that the engine plays, a
//! working microphone goes dead with nothing off that explains it. So the rule
//! is checked against what the compilers really play, for every node kind that
//! can sit between an input and an output, off and bypassed, in each layout.

use super::*;
use audiorouter_domain::{Edge, Node, NodeKind, Port, PortDirection};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, compile_session, AudioBlock, AudioTap,
    RealtimeMixerFanout, RuntimeGeneration, RuntimeProcessor, PROCESSING_QUANTUM_FRAMES,
};

const MIC_LEVEL: f32 = 0.5;

struct NoTap;
impl AudioTap for NoTap {
    fn on_processed_block(&self, _start_frame: u64, _block: &AudioBlock) {}
}

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind) -> Node {
    let inputs: &[&str] = match (role(kind), kind) {
        (Role::Source, _) => &[],
        (_, NodeKind::InputSwitch) => &["a", "b"],
        _ => &["in"],
    };
    let outputs: &[&str] = match kind {
        NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => &[],
        NodeKind::OutputSwitch => &["a", "b"],
        _ => &["out"],
    };
    let mut ports: Vec<Port> = inputs
        .iter()
        .map(|name| port(name, PortDirection::Input))
        .collect();
    ports.extend(outputs.iter().map(|name| port(name, PortDirection::Output)));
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

/// `mic` through `tool` to `out`: directly, through one Mixer shared with a
/// second (silent) input, and through two connected Mixers.
fn layout(mixers: usize, tool: Node) -> Session {
    let mut nodes = vec![node("mic", NodeKind::PhysicalInput), tool];
    let mut links = vec![("mic".to_owned(), "tool".to_owned())];
    let mut last = "tool".to_owned();
    if mixers > 0 {
        nodes.push(node("game", NodeKind::PhysicalInput));
        links.push(("game".into(), "m1".into()));
    }
    for index in 1..=mixers {
        let id = format!("m{index}");
        nodes.push(node(&id, NodeKind::Mixer));
        links.push((last, id.clone()));
        last = id;
    }
    nodes.push(node("out", NodeKind::PhysicalOutput));
    links.push((last, "out".into()));
    let first = |id: &str, direction: PortDirection| {
        nodes
            .iter()
            .find(|node| node.id.as_str() == id)
            .and_then(|node| node.ports.iter().find(|port| port.direction == direction))
            .map(|port| port.name.clone())
            .expect("a port")
    };
    let edges = links
        .iter()
        .map(|(from, to)| Edge {
            id: EntityId::new(format!("{from}->{to}")),
            source_node: EntityId::new(from.as_str()),
            source_port: first(from, PortDirection::Output),
            destination_node: EntityId::new(to.as_str()),
            destination_port: first(to, PortDirection::Input),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        })
        .collect();
    Session {
        id: EntityId::new("reach"),
        name: "reach".into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges,
    }
}

fn mic_block(level: f32) -> AudioBlock {
    let mut block = AudioBlock::new(2, PROCESSING_QUANTUM_FRAMES).unwrap();
    for channel in 0..2 {
        block.channel_mut(channel).unwrap().fill(level);
    }
    block
}

fn peak(block: &AudioBlock) -> f32 {
    (0..2)
        .flat_map(|channel| block.channel(channel).unwrap().to_vec())
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

/// Whether the single-chain compiler plays the microphone; `None` if it
/// refuses the route.
fn heard_on_single_chain(session: &Session) -> Option<bool> {
    let graph = compile_session(session, RuntimeGeneration::new(1)).ok()?;
    let processor = RuntimeProcessor::default();
    processor.publish(graph);
    let highest = (0..8)
        .map(|_| {
            let mut block = mic_block(MIC_LEVEL);
            processor.process(&mut block);
            peak(&block)
        })
        .fold(0.0_f32, f32::max);
    Some(highest > 1e-6)
}

/// The same for the multi-path compilers.
fn heard_on_paths(session: &Session) -> Option<bool> {
    let set = compile_native_paths_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        &Default::default(),
        &Default::default(),
    )
    .ok()?;
    let inputs = set.input_node_ids().to_vec();
    let outputs = set.output_node_ids().len();
    let mut mixer =
        RealtimeMixerFanout::from_paths(set, 4, &vec![2; inputs.len()], PROCESSING_QUANTUM_FRAMES)
            .unwrap();
    let mut highest = 0.0_f32;
    for quantum in 0..8_u64 {
        for (index, id) in inputs.iter().enumerate() {
            let level = if id.as_str() == "mic" { MIC_LEVEL } else { 0.0 };
            mixer
                .try_submit_input(index, RuntimeGeneration::new(1), &mic_block(level))
                .unwrap();
        }
        let mut blocks: Vec<AudioBlock> = (0..outputs).map(|_| mic_block(0.0)).collect();
        let mut destinations: Vec<&mut AudioBlock> = blocks.iter_mut().collect();
        let taps: Vec<&dyn AudioTap> = vec![&NoTap; outputs];
        mixer
            .process_once_with_taps(
                quantum * PROCESSING_QUANTUM_FRAMES as u64,
                &mut destinations,
                &taps,
            )
            .unwrap();
        highest = blocks.iter().map(peak).fold(highest, f32::max);
    }
    Some(highest > 1e-6)
}

#[test]
fn a_source_the_engine_plays_is_never_called_silent() {
    let mut wrong = Vec::new();
    let mut heard = 0;
    for kind in NodeKind::ALL {
        let probe = node("tool", kind);
        // Only kinds that can sit between an input and an output.
        let inline = probe
            .ports
            .iter()
            .any(|p| p.direction == PortDirection::Input)
            && probe
                .ports
                .iter()
                .any(|p| p.direction == PortDirection::Output);
        if !inline {
            continue;
        }
        for (flag, enabled, bypass) in [("off", false, false), ("bypassed", true, true)] {
            for mixers in 0..=2 {
                let mut tool = probe.clone();
                tool.enabled = enabled;
                tool.bypass = bypass;
                let session = layout(mixers, tool);
                let plays = [
                    ("single chain", heard_on_single_chain(&session)),
                    ("paths", heard_on_paths(&session)),
                ];
                for (compiler, plays) in plays {
                    if plays != Some(true) {
                        continue;
                    }
                    heard += 1;
                    if input_is_silent(&session, &EntityId::new("mic")) {
                        wrong.push(format!("{kind:?} {flag}, {mixers} Mixers, {compiler}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "the engine plays the microphone but it would be muted:\n{}",
        wrong.join("\n")
    );
    // Dry bypass is the rule, so most of the sweep must really be audible.
    assert!(heard > 100, "only {heard} audible routes were checked");
}

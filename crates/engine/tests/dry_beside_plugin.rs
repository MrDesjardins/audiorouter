//! A dry copy of an input beside the same input through a Plugin card, both
//! reaching one Mixer (and, as variants, two connected Mixers).
//!
//! Until the plugin pipeline depth was constant (F42) the engine could not line
//! the dry copy up: the plugin's delay grew while the route played. A bridge
//! now reports one fixed figure (`alignment_latency_samples`), so the alignment
//! planner can delay the dry copy by exactly that figure. This suite plays a
//! stand-in plugin that delays by a fixed number of whole quanta, like a bridge
//! at `PipelineDepth::Fixed(n)`, and requires the Mixer to sum two copies that
//! are in step.
//!
//! Two Mixers already play in step. One Mixer is refused by the shipped
//! compiler; its test is `#[ignore]`d until WP4c routes it to the connected
//! compiler (`cargo test -p audiorouter-engine --test dry_beside_plugin --
//! --ignored`). See the evidence note
//! `docs/plans/active/evidence/2026-12-26-plugin-pipeline-depth.md`.
use std::collections::VecDeque;
use std::sync::Mutex;

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_native_paths_always_connected_for_differential_tests,
    compile_native_paths_with_plugins_and_audio, AudioBlock, CompiledPathSet,
    RealtimePluginProcessor, RuntimeGeneration,
};

const FRAMES: usize = 128;

/// Delays every block by `quanta` whole quanta and reports that as its fixed
/// alignment figure, like a plugin bridge with a constant pipeline depth.
#[derive(Debug)]
struct DelayedPlugin {
    quanta: usize,
    held: Mutex<VecDeque<Vec<Vec<f32>>>>,
}

impl DelayedPlugin {
    fn new(quanta: usize) -> Self {
        Self {
            quanta,
            held: Mutex::new(VecDeque::new()),
        }
    }
}

impl RealtimePluginProcessor for DelayedPlugin {
    fn process(&self, block: &mut AudioBlock) {
        let mut held = self.held.lock().unwrap();
        let channels = block.channels();
        let current: Vec<Vec<f32>> = (0..channels)
            .map(|channel| block.channel(channel).unwrap().to_vec())
            .collect();
        held.push_back(current);
        let out = if held.len() > self.quanta {
            held.pop_front().unwrap()
        } else {
            vec![vec![0.0; FRAMES]; channels]
        };
        for (channel, samples) in out.iter().enumerate() {
            block.channel_mut(channel).unwrap().copy_from_slice(samples);
        }
    }

    fn latency_samples(&self) -> u32 {
        (self.quanta * FRAMES) as u32
    }

    fn alignment_latency_samples(&self) -> u32 {
        (self.quanta * FRAMES) as u32
    }
}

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

fn edge(source: &str, destination: &str) -> Edge {
    Edge {
        id: EntityId::new(format!("{source}->{destination}")),
        source_node: EntityId::new(source),
        source_port: "out".into(),
        destination_node: EntityId::new(destination),
        destination_port: "in".into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    }
}

fn session(id: &str, nodes: &[(&str, NodeKind)], edges: &[(&str, &str)]) -> Session {
    Session {
        id: EntityId::new(id),
        name: id.into(),
        schema_version: 1,
        revision: 1,
        nodes: nodes.iter().map(|(id, kind)| node(id, *kind)).collect(),
        edges: edges.iter().map(|(from, to)| edge(from, to)).collect(),
    }
}

/// `s` straight into the Mixer and through the plugin `p` into it.
fn one_mixer() -> Session {
    session(
        "dry-beside-plugin-one-mixer",
        &[
            ("s", NodeKind::PhysicalInput),
            ("p", NodeKind::Plugin),
            ("m", NodeKind::Mixer),
            ("o", NodeKind::PhysicalOutput),
        ],
        &[("s", "p"), ("p", "m"), ("s", "m"), ("m", "o")],
    )
}

/// The same pair feeding a first Mixer that feeds a second one with a mic.
fn connected_mixers() -> Session {
    session(
        "dry-beside-plugin-connected",
        &[
            ("s", NodeKind::PhysicalInput),
            ("t", NodeKind::PhysicalInput),
            ("p", NodeKind::Plugin),
            ("m1", NodeKind::Mixer),
            ("m2", NodeKind::Mixer),
            ("o", NodeKind::PhysicalOutput),
        ],
        &[
            ("s", "p"),
            ("p", "m1"),
            ("s", "m1"),
            ("m1", "m2"),
            ("t", "m2"),
            ("m2", "o"),
        ],
    )
}

/// Which compiler: the one the product picks for the shape, or the connected
/// Mixer compiler for every shape (what the one-Mixer case needs).
#[derive(Clone, Copy, Debug)]
enum Compiler {
    Shipped,
    Connected,
}

fn compile(session: &Session, quanta: usize, compiler: Compiler) -> CompiledPathSet {
    let workers: std::collections::HashMap<EntityId, std::sync::Arc<dyn RealtimePluginProcessor>> =
        [(
            EntityId::new("p"),
            std::sync::Arc::new(DelayedPlugin::new(quanta)) as std::sync::Arc<_>,
        )]
        .into_iter()
        .collect();
    let compiled = match compiler {
        Compiler::Shipped => compile_native_paths_with_plugins_and_audio(
            session,
            RuntimeGeneration::new(1),
            &workers,
            &Default::default(),
        ),
        Compiler::Connected => compile_native_paths_always_connected_for_differential_tests(
            session,
            RuntimeGeneration::new(1),
            &workers,
            &Default::default(),
        ),
    };
    compiled.unwrap_or_else(|error| panic!("{} is refused: {error:?}", session.id.as_str()))
}

/// A tone that differs per source and quantum (so a misaligned copy shows).
fn source_block(source: &str, quantum: usize) -> AudioBlock {
    let frequency = if source == "s" { 220.0 } else { 330.0 };
    let mut block = AudioBlock::new(2, FRAMES).unwrap();
    for channel in 0..2 {
        for (frame, sample) in block.channel_mut(channel).unwrap().iter_mut().enumerate() {
            let t = (quantum * FRAMES + frame) as f64 / 48_000.0;
            *sample = (0.2 * (std::f64::consts::TAU * frequency * (1.0 + channel as f64) * t).sin())
                as f32;
        }
    }
    block
}

/// The output block of every quantum.
fn run(set: &CompiledPathSet, quanta: usize) -> Vec<AudioBlock> {
    let mut out = Vec::new();
    for quantum in 0..quanta {
        for path in set.paths() {
            let inputs = path
                .input_node_ids()
                .iter()
                .map(|id| source_block(id.as_str(), quantum))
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
            .unwrap();
            out.push(outputs.remove(0));
        }
    }
    out
}

/// After the plugin's pipeline has filled, the Mixer carries the dry copy and
/// the plugin copy of the same source quantum, summed: `2 * source(q - depth)`.
/// In the connected layout the second Mixer also takes an independent mic,
/// which the product's alignment rule (`AlignmentRule::SharedSource`) leaves
/// undelayed: only feeds that carry the same source arrive together.
fn assert_copies_in_step(set: &CompiledPathSet, depth: usize, with_mic: bool) {
    let quanta = depth + 12;
    let out = run(set, quanta);
    for (quantum, block) in out.iter().enumerate().skip(depth + 2) {
        let wanted = quantum - depth;
        let source = source_block("s", wanted);
        let mic = source_block("t", quantum);
        for channel in 0..2 {
            let got = block.channel(channel).unwrap();
            let s = source.channel(channel).unwrap();
            let t = mic.channel(channel).unwrap();
            for frame in 0..FRAMES {
                let expected = 2.0 * s[frame] + if with_mic { t[frame] } else { 0.0 };
                assert!(
                    (got[frame] - expected).abs() < 1e-4,
                    "quantum {quantum} channel {channel} frame {frame}: {} != {expected}",
                    got[frame]
                );
            }
        }
    }
}

/// Plays today: two Mixers go to the connected compiler, which lines the dry
/// copy up with the plugin figure.
#[test]
fn connected_mixers_a_dry_copy_beside_a_plugin_stays_in_step() {
    for depth in [1, 2, 4, 8] {
        let set = compile(&connected_mixers(), depth, Compiler::Shipped);
        assert_copies_in_step(&set, depth, true);
    }
}

/// The one-Mixer shape through the connected compiler (reached only by the
/// differential-test entry point today): the engine can already hold this
/// route in step, so removing the one-Mixer compiler's refusal is enough.
#[test]
fn one_mixer_through_the_connected_compiler_a_dry_copy_beside_a_plugin_stays_in_step() {
    for depth in [1, 2, 4, 8] {
        let set = compile(&one_mixer(), depth, Compiler::Connected);
        assert_copies_in_step(&set, depth, false);
    }
}

/// What the product does with the one-Mixer shape: it refuses it
/// (`UnsupportedPath`). Enable once `shipped_compiler_is_connected` sends a
/// Mixer fed twice by one source to the connected compiler.
#[test]
#[ignore = "enable once the shipped compiler accepts a dry copy beside a plugin (WP4c)"]
fn one_mixer_a_dry_copy_beside_a_plugin_stays_in_step() {
    for depth in [1, 2, 4, 8] {
        let set = compile(&one_mixer(), depth, Compiler::Shipped);
        assert_copies_in_step(&set, depth, false);
    }
}

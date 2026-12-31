//! How audio processing cost grows with route size.
//!
//! `cargo bench -p audiorouter-engine --bench graph_scale` prints, for each
//! route shape, tool mix and node count, the time to process one 128-frame
//! quantum at 48 kHz (2,667 us) on one thread, as the app does. Set
//! `AUDIOROUTER_SCALE_OUT` to a file to also write JSON lines. A series stops
//! once its p99.9 passes the whole quantum. Sizes above the product limits are
//! refused by validation, so they are reported as such.
use std::hint::black_box;
use std::io::Write as _;
use std::time::{Duration, Instant};

use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, AudioBlock, CompiledPathSet, RuntimeGeneration,
};

const FRAMES: usize = 128;
const SAMPLE_RATE: f64 = 48_000.0;
const WARM_UP_QUANTA: usize = 200;
const MEASURED_QUANTA: usize = 4_000;
const SIZES: &[usize] = &[32, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536];

const MIXES: &[(&str, &[NodeKind])] = &[
    (
        "light",
        &[NodeKind::Gain, NodeKind::Volume, NodeKind::Meter],
    ),
    (
        "typical",
        &[
            NodeKind::Gain,
            NodeKind::ParametricEq,
            NodeKind::Compressor,
            NodeKind::Meter,
            NodeKind::Gate,
            NodeKind::Delay,
            NodeKind::Limiter,
            NodeKind::BassTreble,
        ],
    ),
    (
        "heavy",
        &[
            NodeKind::SpeechDenoise,
            NodeKind::Denoise,
            NodeKind::SpectralGate,
            NodeKind::Pitch,
            NodeKind::FunVoiceChanger,
            NodeKind::GraphicEq,
        ],
    ),
];

#[derive(Clone, Copy)]
enum Shape {
    /// One input, one long run of tools, one output.
    Chain,
    /// Eight separate input -> tools -> output paths (the most a route holds).
    Paths,
    /// Eight inputs with tools -> one Mixer -> tools -> output.
    Mixers,
    /// About two connections per tool.
    Dense,
}

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: String, kind: NodeKind) -> Node {
    let ports = match kind {
        NodeKind::PhysicalInput => vec![port("out", PortDirection::Output)],
        NodeKind::PhysicalOutput => vec![port("in", PortDirection::Input)],
        _ => vec![
            port("in", PortDirection::Input),
            port("out", PortDirection::Output),
        ],
    };
    Node {
        id: EntityId::new(&id),
        kind,
        type_version: 1,
        name: id,
        enabled: true,
        bypass: false,
        parameters: Default::default(),
        ports,
    }
}

fn edge(source: &str, destination: &str) -> Edge {
    Edge {
        id: EntityId::new(format!("{source}>{destination}")),
        source_node: EntityId::new(source),
        source_port: "out".into(),
        destination_node: EntityId::new(destination),
        destination_port: "in".into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    }
}

struct Builder<'a> {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    tools: &'a [NodeKind],
    used: usize,
}

impl Builder<'_> {
    fn add(&mut self, kind: NodeKind) -> String {
        let id = format!("n{}", self.nodes.len());
        self.nodes.push(node(id.clone(), kind));
        id
    }

    fn tool(&mut self, after: &str) -> String {
        let id = self.add(self.tools[self.used % self.tools.len()]);
        self.used += 1;
        self.edges.push(edge(after, &id));
        id
    }

    fn path(&mut self, tools: usize) {
        let mut last = self.add(NodeKind::PhysicalInput);
        for _ in 0..tools {
            last = self.tool(&last);
        }
        let output = self.add(NodeKind::PhysicalOutput);
        self.edges.push(edge(&last, &output));
    }

    /// 8 sources, each through `before` tools, into one Mixer, then `after`.
    fn mixer_group(&mut self, before: usize, after: usize) {
        let mixer = self.add(NodeKind::Mixer);
        for _ in 0..8 {
            let mut last = self.add(NodeKind::PhysicalInput);
            for _ in 0..before {
                last = self.tool(&last);
            }
            self.edges.push(edge(&last, &mixer));
        }
        let mut last = mixer;
        for _ in 0..after {
            last = self.tool(&last);
        }
        let output = self.add(NodeKind::PhysicalOutput);
        self.edges.push(edge(&last, &output));
    }
}

impl Builder<'_> {
    /// Connection-heavy: stages of 7 parallel tools rejoining in a Mixer.
    fn dense(&mut self, size: usize) {
        let mut last = self.add(NodeKind::PhysicalInput);
        for _ in 0..(size - 2) / 8 {
            let mixer = self.add(NodeKind::Mixer);
            for _ in 0..7 {
                let branch = self.tool(&last);
                self.edges.push(edge(&branch, &mixer));
            }
            last = mixer;
        }
        let output = self.add(NodeKind::PhysicalOutput);
        self.edges.push(edge(&last, &output));
    }
}

fn session(shape: Shape, size: usize, tools: &[NodeKind]) -> Session {
    let mut builder = Builder {
        nodes: Vec::new(),
        edges: Vec::new(),
        tools,
        used: 0,
    };
    match shape {
        Shape::Chain => builder.path(size - 2),
        Shape::Dense => builder.dense(size),
        Shape::Paths => {
            for _ in 0..8 {
                builder.path(size / 8 - 2);
            }
        }
        Shape::Mixers => {
            // A Mixer input takes at most 16 tools; the rest follow the Mixer.
            let before = ((size - 10) / 8).min(16);
            builder.mixer_group(before, size - 10 - 8 * before);
        }
    }
    Session {
        id: EntityId::new("scale"),
        name: "scale".into(),
        schema_version: 1,
        revision: 1,
        nodes: builder.nodes,
        edges: builder.edges,
    }
}

/// A voice-like tone with a little noise, so no tool sees silence.
fn voice_block(quantum: usize) -> AudioBlock {
    let mut block = AudioBlock::new(2, FRAMES).unwrap();
    let mut seed = 0x2545_f491_u32.wrapping_add(quantum as u32);
    for channel in 0..2 {
        for (frame, sample) in block.channel_mut(channel).unwrap().iter_mut().enumerate() {
            let t = (quantum * FRAMES + frame) as f64 / SAMPLE_RATE;
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = (seed as f64 / u32::MAX as f64 - 0.5) * 0.02;
            *sample = (0.15 * (std::f64::consts::TAU * 140.0 * t).sin() + noise) as f32;
        }
    }
    block
}

/// Sorted times to process one quantum through every path of the route.
fn measure(set: &CompiledPathSet) -> Vec<Duration> {
    let mut paths = set
        .paths()
        .iter()
        .map(|path| {
            let inputs = (0..64)
                .map(|quantum| {
                    (0..path.input_node_ids().len())
                        .map(|_| voice_block(quantum))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
            let outputs = path
                .output_node_ids()
                .iter()
                .map(|_| AudioBlock::new(2, FRAMES).unwrap())
                .collect::<Vec<_>>();
            (path, inputs, scratch, outputs)
        })
        .collect::<Vec<_>>();
    let mut samples = Vec::with_capacity(MEASURED_QUANTA);
    for quantum in 0..WARM_UP_QUANTA + MEASURED_QUANTA {
        let mut elapsed = Duration::ZERO;
        for (path, inputs, scratch, outputs) in &mut paths {
            let mut refs = outputs.iter_mut().collect::<Vec<_>>();
            let start = Instant::now();
            path.process(black_box(&inputs[quantum % 64]), scratch, &mut refs)
                .unwrap();
            elapsed += start.elapsed();
        }
        if quantum >= WARM_UP_QUANTA {
            samples.push(elapsed);
        }
    }
    samples.sort_unstable();
    samples
}

fn main() {
    let budget = FRAMES as f64 / SAMPLE_RATE * 1e6;
    let mut out = std::env::var_os("AUDIOROUTER_SCALE_OUT")
        .map(|path| std::fs::File::create(path).expect("scale output file"));
    for (shape_name, shape) in [
        ("chain", Shape::Chain),
        ("paths", Shape::Paths),
        ("mixers", Shape::Mixers),
        ("dense", Shape::Dense),
    ] {
        for (mix, tools) in MIXES {
            for &size in SIZES {
                let session = session(shape, size, tools);
                let (nodes, edges) = (session.nodes.len(), session.edges.len());
                let start = Instant::now();
                let set = compile_native_paths_with_plugins_and_audio(
                    &session,
                    RuntimeGeneration::new(1),
                    &Default::default(),
                    &Default::default(),
                );
                let compile_ms = start.elapsed().as_secs_f64() * 1e3;
                let set = match set {
                    Ok(set) => set,
                    Err(error) => {
                        println!("{shape_name:<7} {mix:<8} {nodes:>5} refused: {error:?}");
                        break;
                    }
                };
                let samples = measure(&set);
                let at = |fraction: f64| {
                    samples[((samples.len() - 1) as f64 * fraction) as usize].as_secs_f64() * 1e6
                };
                let (p50, p999) = (at(0.5), at(0.999));
                println!(
                    "{shape_name:<7} {mix:<8} {nodes:>5} nodes {p50:>8.0} us p50 {:>6.1}% {p999:>8.0} us p99.9 {:>6.1}%  compile {compile_ms:>7.1} ms",
                    100.0 * p50 / budget,
                    100.0 * p999 / budget,
                );
                if let Some(file) = &mut out {
                    writeln!(
                        file,
                        "{{\"layer\":\"engine\",\"shape\":\"{shape_name}\",\"mix\":\"{mix}\",\"nodes\":{nodes},\"edges\":{edges},\"p50Us\":{p50:.1},\"p999Us\":{p999:.1},\"compileMs\":{compile_ms:.2}}}"
                    )
                    .unwrap();
                }
                if p999 > budget {
                    break;
                }
            }
        }
    }
}

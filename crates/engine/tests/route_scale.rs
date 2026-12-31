//! A route at the size limit must still compile, play, and cost in proportion
//! to its size. Sizes come from the domain constants, so raising a limit
//! re-qualifies it here. `benches/graph_scale.rs` measures how far beyond the
//! limit there is room.
use std::time::{Duration, Instant};

use audiorouter_domain::{
    Edge, EntityId, Node, NodeKind, Port, PortDirection, Session, MAX_EDGES_PER_SESSION,
    MAX_NODES_PER_SESSION,
};
use audiorouter_engine::{
    compile_native_paths_with_plugins_and_audio, AudioBlock, CompiledPathSet, RuntimeGeneration,
};

const FRAMES: usize = 128;
const TOOLS: &[NodeKind] = &[
    NodeKind::Gain,
    NodeKind::ParametricEq,
    NodeKind::Compressor,
    NodeKind::Meter,
    NodeKind::Gate,
    NodeKind::Delay,
    NodeKind::Limiter,
    NodeKind::BassTreble,
];

fn node(id: String, kind: NodeKind) -> Node {
    let port = |name: &str, direction| Port {
        name: name.into(),
        direction,
        channels: 2,
    };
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

#[derive(Default)]
struct Route {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

impl Route {
    fn add(&mut self, kind: NodeKind) -> String {
        let id = format!("n{}", self.nodes.len());
        self.nodes.push(node(id.clone(), kind));
        id
    }

    fn connect(&mut self, from: &str, to: &str) {
        self.edges.push(Edge {
            id: EntityId::new(format!("{from}>{to}")),
            source_node: EntityId::new(from),
            source_port: "out".into(),
            destination_node: EntityId::new(to),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        });
    }

    fn tool(&mut self, after: &str) -> String {
        let id = self.add(TOOLS[self.nodes.len() % TOOLS.len()]);
        self.connect(after, &id);
        id
    }

    fn session(self) -> Session {
        Session {
            id: EntityId::new("scale"),
            name: "scale".into(),
            schema_version: 1,
            revision: 1,
            nodes: self.nodes,
            edges: self.edges,
        }
    }
}

/// One input, `size - 2` tools in a row, one output.
fn chain(size: usize) -> Session {
    let mut route = Route::default();
    let mut last = route.add(NodeKind::PhysicalInput);
    for _ in 0..size - 2 {
        last = route.tool(&last);
    }
    let output = route.add(NodeKind::PhysicalOutput);
    route.connect(&last, &output);
    route.session()
}

/// About two connections per tool: stages of 7 parallel tools into a Mixer.
fn dense(size: usize) -> Session {
    let mut route = Route::default();
    let mut last = route.add(NodeKind::PhysicalInput);
    for _ in 0..(size - 2) / 8 {
        let mixer = route.add(NodeKind::Mixer);
        for _ in 0..7 {
            let branch = route.tool(&last);
            route.connect(&branch, &mixer);
        }
        last = mixer;
    }
    let output = route.add(NodeKind::PhysicalOutput);
    route.connect(&last, &output);
    route.session()
}

fn compile(session: &Session) -> CompiledPathSet {
    compile_native_paths_with_plugins_and_audio(
        session,
        RuntimeGeneration::new(1),
        &Default::default(),
        &Default::default(),
    )
    .unwrap_or_else(|error| panic!("{} tools: {error:?}", session.nodes.len()))
}

/// Median time for one quantum, after checking the output is finite.
fn median_quantum(set: &CompiledPathSet) -> Duration {
    let path = &set.paths()[0];
    let mut input = AudioBlock::new(2, FRAMES).unwrap();
    for channel in 0..2 {
        for (frame, sample) in input.channel_mut(channel).unwrap().iter_mut().enumerate() {
            *sample = 0.2 * (frame as f32 * 0.05).sin();
        }
    }
    let inputs = [input];
    let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
    let mut output = AudioBlock::new(2, FRAMES).unwrap();
    let mut times = Vec::with_capacity(200);
    for _ in 0..200 {
        let start = Instant::now();
        path.process(&inputs, &mut scratch, &mut [&mut output])
            .unwrap();
        times.push(start.elapsed());
        for channel in 0..2 {
            assert!(output
                .channel(channel)
                .unwrap()
                .iter()
                .all(|s| s.is_finite()));
        }
    }
    times.sort_unstable();
    times[times.len() / 2]
}

#[test]
fn routes_at_the_size_limit_compile_and_play() {
    for session in [chain(MAX_NODES_PER_SESSION), dense(MAX_NODES_PER_SESSION)] {
        assert!(session.nodes.len() + 8 > MAX_NODES_PER_SESSION);
        assert!(session.edges.len() <= MAX_EDGES_PER_SESSION);
        median_quantum(&compile(&session));
    }
}

/// Four times the tools must not cost much more than four times as long. A
/// step that grows with the square of the route size would cost sixteen times.
/// A ratio, not a time limit, so a slow or busy CI machine does not fail it.
#[test]
fn processing_cost_grows_in_proportion_to_route_size() {
    for build in [chain as fn(usize) -> Session, dense] {
        let best = |size| {
            let set = compile(&build(size));
            (0..3).map(|_| median_quantum(&set)).min().unwrap()
        };
        let small = best(MAX_NODES_PER_SESSION / 4);
        let large = best(MAX_NODES_PER_SESSION);
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-9);
        assert!(
            ratio < 8.0,
            "4x the tools cost {ratio:.1}x ({small:?} to {large:?})"
        );
    }
}

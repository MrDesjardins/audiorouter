//! The independent model: what every sink and Recorder should carry, computed
//! from the saved session and `docs/spec/04-graph.md` alone.
//!
//! It never calls the engine, and it does not use helpers the engine shares
//! with the domain crate (`mixer_input_volume`, `node_latency_samples`): those
//! rules are written out again below so a mistake in a shared helper shows up
//! as a disagreement.
//!
//! The answer is a *transfer matrix*: for each channel of each observed node,
//! a coefficient for every source channel ("column"). A test then drives each
//! column with its own signal, so a leak, a swap or a missing input changes
//! the output in a way that names its cause.
//!
//! Where the spec is silent the oracle does not guess. It marks the answer
//! `disputed` with a question ID (see [`QUESTIONS`]) and the tests keep those
//! graphs apart from the verdicts.
use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Session};
use std::collections::{BTreeSet, HashMap};

use crate::graph::{edges_into, find, role, Role};

/// Open questions for the owner. Never settled by bending the oracle.
pub const QUESTIONS: &[(&str, &str)] = &[
    (
        "Q1",
        "An Input Switch or Output Switch that is off or bypassed: dry (the single-chain \
         compiler), or silent (the multi-path compilers)? GRAPH-05 says processors go dry and \
         Mixers go silent; a switch is neither.",
    ),
    (
        "Q2",
        "A bypassed Recorder: does it keep recording its input, or stop like an off one?",
    ),
    (
        "Q3",
        "A deliberate Delay (\"Sync\") before a Mixer input: is it compensated away to align \
         the other inputs (GRAPH-10 says branches are aligned before they converge), or kept \
         because the user asked for it?",
    ),
    (
        "Q4",
        "A bypassed or off tool that adds latency (Limiter lookahead, Pitch, Denoise): does the \
         dry path keep that delay, so toggling the tool does not shift the timing?",
    ),
];

/// One source channel the signals are driven through.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Column {
    pub node: EntityId,
    pub channel: usize,
}

/// Every channel of every source node, in node order.
pub fn columns(session: &Session) -> Vec<Column> {
    session
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Source)
        .flat_map(|node| {
            (0..width_of(node, "out")).map(|channel| Column {
                node: node.id.clone(),
                channel,
            })
        })
        .collect()
}

fn width_of(node: &Node, port: &str) -> usize {
    node.ports
        .iter()
        .find(|candidate| candidate.name == port)
        .map_or(0, |port| usize::from(port.channels))
}

/// How much of one column reaches a point: nothing, a known factor, or
/// "something we cannot predict" (a pitch shifter, a denoiser).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coef {
    Zero,
    Val(f32),
    Unknown,
}

impl Coef {
    fn add(self, other: Self) -> Self {
        match (self, other) {
            (Self::Zero, x) | (x, Self::Zero) => x,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Val(a), Self::Val(b)) => Self::Val(a + b),
        }
    }

    fn scale(self, factor: f32) -> Self {
        match self {
            _ if factor == 0.0 => Self::Zero,
            Self::Zero => Self::Zero,
            Self::Val(value) => Self::Val(value * factor),
            Self::Unknown => Self::Unknown,
        }
    }

    pub fn is_zero(self) -> bool {
        matches!(self, Self::Zero) || matches!(self, Self::Val(value) if value == 0.0)
    }
}

/// The audio at one port: a row of coefficients per channel.
#[derive(Clone, Debug)]
pub struct Sig {
    pub rows: Vec<Vec<Coef>>,
    /// Open questions this signal depends on; see [`QUESTIONS`].
    pub disputed: BTreeSet<&'static str>,
}

impl Sig {
    fn silent(channels: usize, columns: usize) -> Self {
        Self {
            rows: vec![vec![Coef::Zero; columns]; channels],
            disputed: BTreeSet::new(),
        }
    }

    fn add(&mut self, other: &Self) {
        for (row, other_row) in self.rows.iter_mut().zip(&other.rows) {
            for (a, b) in row.iter_mut().zip(other_row) {
                *a = a.add(*b);
            }
        }
        self.disputed.extend(other.disputed.iter().copied());
    }

    fn scaled(&self, factor: f32) -> Self {
        Self {
            rows: self
                .rows
                .iter()
                .map(|row| row.iter().map(|c| c.scale(factor)).collect())
                .collect(),
            disputed: self.disputed.clone(),
        }
    }

    /// Whether any coefficient is not exactly zero.
    pub fn has_audio(&self) -> bool {
        self.rows.iter().flatten().any(|c| !c.is_zero())
    }
}

/// What a tool does to a signal when it is on, for the settings the matrix
/// uses (see `graph::neutral_settings`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Behaviour {
    /// Every channel is multiplied by this factor.
    Scale(f32),
    /// Sound changes in a way a constant signal cannot predict (pitch,
    /// spectral noise removal, a convolution, a voice effect, a delay line).
    Opaque,
}

fn number(node: &Node, name: &str) -> Option<f64> {
    node.parameters
        .get(name)
        .and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite())
}

/// Exhaustive over tool kinds: a new tool must say what it does here.
fn behaviour(node: &Node) -> Behaviour {
    match node.kind {
        NodeKind::Gain => {
            Behaviour::Scale(10f64.powf(number(node, "gainDb").unwrap_or(0.0) / 20.0) as f32)
        }
        NodeKind::Volume => {
            Behaviour::Scale((number(node, "percent").unwrap_or(100.0) / 100.0) as f32)
        }
        NodeKind::Mute => {
            let muted = node
                .parameters
                .get("muted")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            Behaviour::Scale(if muted { 0.0 } else { 1.0 })
        }
        // The matrix binds a stand-in plugin worker that halves its input.
        NodeKind::Plugin => Behaviour::Scale(0.5),
        // Transparent at their neutral settings for a constant, moderate signal.
        NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::GraphicEq
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::Duck => Behaviour::Scale(1.0),
        NodeKind::Pitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::SpectralGate
        | NodeKind::FirFilter
        | NodeKind::FunVoiceChanger
        | NodeKind::TimeShift => Behaviour::Opaque,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Mixer
        | NodeKind::Recorder
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch => unreachable!("{:?} is not a tool", node.kind),
    }
}

/// True when a tool's sound cannot be predicted from a constant (see
/// [`Behaviour::Opaque`]). Such graphs also get a run per source, so a leak
/// is still caught.
pub fn is_opaque(node: &Node) -> bool {
    matches!(role(node.kind), Role::Tool) && matches!(behaviour(node), Behaviour::Opaque)
}

/// A generator whose level cannot be predicted: a sine with its own envelope,
/// or a Soundboard slot.
fn generator_is_unpredictable(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::TestSignal | NodeKind::Soundboard)
}

/// A Mixer's linear volume for one upstream node, from the saved percent
/// (0 to 100); anything missing or out of range is unity.
fn mixer_volume(mixer: &Node, upstream: &EntityId) -> f32 {
    number(mixer, &format!("inputVolume:{}", upstream.as_str()))
        .filter(|percent| (0.0..=100.0).contains(percent))
        .map_or(1.0, |percent| (percent / 100.0) as f32)
}

/// The expected audio of every sink and Recorder, by node ID.
pub struct Model<'a> {
    session: &'a Session,
    columns: Vec<Column>,
    memo: HashMap<(EntityId, String), Sig>,
}

impl<'a> Model<'a> {
    pub fn new(session: &'a Session) -> Self {
        Self {
            session,
            columns: columns(session),
            memo: HashMap::new(),
        }
    }

    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// What the node `id` plays or records. For a Recorder this is the
    /// recorded branch, not its pass-through.
    pub fn observed(&mut self, id: &str) -> Sig {
        let node = find(self.session, id);
        let width = width_of(node, "in");
        match role(node.kind) {
            Role::Sink => {
                if node.enabled && !node.bypass {
                    self.input(id, "in")
                } else {
                    // Off: no playback (GRAPH-05). Bypassed: silence (spec line
                    // "source, output and Mixer bypass means silence").
                    Sig::silent(width, self.columns.len())
                }
            }
            Role::Recorder => {
                if node.enabled && !node.bypass {
                    self.input(id, "in")
                } else {
                    let mut silent = Sig::silent(width, self.columns.len());
                    if node.bypass && node.enabled {
                        silent.disputed.insert("Q2");
                    }
                    silent
                }
            }
            _ => panic!("{id} is not observed"),
        }
    }

    /// Everything arriving at one input port: the sum of its enabled
    /// connections, each through its saved matrix (GRAPH-02, GRAPH-03).
    fn input(&mut self, node: &str, port: &str) -> Sig {
        let target = find(self.session, node);
        let width = width_of(target, port);
        let mut total = Sig::silent(width, self.columns.len());
        let edges: Vec<Edge> = edges_into(self.session, node, port)
            .into_iter()
            .filter(|edge| edge.enabled)
            .cloned()
            .collect();
        for edge in edges {
            let upstream = self.output(edge.source_node.as_str(), &edge.source_port);
            let mapped = map_through(&upstream, &edge.matrix, width);
            // A Mixer scales each connection by its own volume.
            let mapped = if target.kind == NodeKind::Mixer {
                mapped.scaled(mixer_volume(target, &edge.source_node))
            } else {
                mapped
            };
            total.add(&mapped);
        }
        total
    }

    /// The audio leaving one output port of a node.
    fn output(&mut self, node_id: &str, port: &str) -> Sig {
        let key = (EntityId::new(node_id), port.to_owned());
        if let Some(known) = self.memo.get(&key) {
            return known.clone();
        }
        let node = find(self.session, node_id).clone();
        let channels = width_of(&node, port);
        let silent = Sig::silent(channels, self.columns.len());
        let inactive = !node.enabled || node.bypass;
        let signal = match role(node.kind) {
            Role::Source => {
                if inactive {
                    // GRAPH-05: off is silence. Spec: bypass of a source is silence.
                    silent
                } else {
                    let mut signal = silent;
                    for (index, column) in self.columns.iter().enumerate() {
                        if column.node == node.id {
                            signal.rows[column.channel][index] =
                                if generator_is_unpredictable(node.kind) {
                                    Coef::Unknown
                                } else {
                                    Coef::Val(1.0)
                                };
                        }
                    }
                    // CAP-03 (`channelMode`): a stereo device is sent as one
                    // signal on both channels, both mixed ("mono", 0.5L+0.5R,
                    // GRAPH-03) or one interface input only ("left", "right").
                    let weights = match node.parameters.get("channelMode").and_then(|v| v.as_str())
                    {
                        Some("mono") => Some([0.5, 0.5]),
                        Some("left") => Some([1.0, 0.0]),
                        Some("right") => Some([0.0, 1.0]),
                        _ => None,
                    };
                    if let (Some([left, right]), 2, NodeKind::PhysicalInput) =
                        (weights, channels, node.kind)
                    {
                        // The folded signal is `left` of the first channel plus
                        // `right` of the second, on both channels.
                        let left_columns = self
                            .columns
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.node == node.id && c.channel == 0)
                            .map(|(i, _)| i);
                        let right_columns = self
                            .columns
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.node == node.id && c.channel == 1)
                            .map(|(i, _)| i);
                        for column in left_columns.collect::<Vec<_>>() {
                            for channel in 0..2 {
                                signal.rows[channel][column] = Coef::Val(left);
                            }
                        }
                        for column in right_columns.collect::<Vec<_>>() {
                            for channel in 0..2 {
                                signal.rows[channel][column] = Coef::Val(right);
                            }
                        }
                    }
                    signal
                }
            }
            // A sink has no output; nothing reads one.
            Role::Sink => silent,
            Role::Tool => {
                let dry = self.input(node_id, "in");
                if inactive {
                    // GRAPH-05, GRAPH-06: off or bypassed means dry.
                    dry
                } else {
                    match behaviour(&node) {
                        Behaviour::Scale(factor) => dry.scaled(factor),
                        Behaviour::Opaque => Sig {
                            rows: dry
                                .rows
                                .iter()
                                .map(|row| {
                                    row.iter()
                                        .map(|c| {
                                            if c.is_zero() {
                                                Coef::Zero
                                            } else {
                                                Coef::Unknown
                                            }
                                        })
                                        .collect()
                                })
                                .collect(),
                            disputed: dry.disputed,
                        },
                    }
                }
            }
            Role::Mixer => {
                if inactive {
                    // GRAPH-05: a disabled Mixer produces silence; bypass of a
                    // Mixer means silence on prepared native paths.
                    silent
                } else {
                    self.input(node_id, "in")
                }
            }
            Role::Recorder => {
                // A Recorder sits in the chain: it passes audio on whether or
                // not it records (WP1: an off Recorder must not mute the mic).
                self.input(node_id, "in")
            }
            Role::InputSwitch => {
                let selected = selected_side(&node);
                let mut signal = self.input(node_id, selected);
                if inactive {
                    signal.disputed.insert("Q1");
                }
                signal
            }
            Role::OutputSwitch => {
                let selected = selected_side(&node);
                let mut signal = if port == selected {
                    self.input(node_id, "in")
                } else {
                    // GRAPH-17: the inactive side is silent; no fallback.
                    silent
                };
                if inactive {
                    signal.disputed.insert("Q1");
                }
                signal
            }
        };
        self.memo.insert(key, signal.clone());
        signal
    }
}

fn selected_side(node: &Node) -> &'static str {
    match node
        .parameters
        .get("selected")
        .and_then(serde_json::Value::as_str)
    {
        Some("b") => "b",
        _ => "a",
    }
}

/// `matrix` is destination-major: row `d` holds the weight of each source
/// channel in destination channel `d` (domain validation: "destination ×
/// source").
fn map_through(source: &Sig, matrix: &[f32], destination_width: usize) -> Sig {
    let source_width = source.rows.len();
    assert_eq!(
        matrix.len(),
        source_width * destination_width,
        "matrix size"
    );
    let columns = source.rows.first().map_or(0, Vec::len);
    let mut result = Sig::silent(destination_width, columns);
    result.disputed = source.disputed.clone();
    for destination in 0..destination_width {
        for channel in 0..source_width {
            let weight = matrix[destination * source_width + channel];
            for column in 0..columns {
                result.rows[destination][column] = result.rows[destination][column]
                    .add(source.rows[channel][column].scale(weight));
            }
        }
    }
    result
}

/// The value a row should have when column `p` carries `values[p]`, or `None`
/// when an unpredictable tool or generator contributes.
pub fn evaluate(row: &[Coef], values: &[f32]) -> Option<f32> {
    let mut total = 0.0;
    for (coefficient, value) in row.iter().zip(values) {
        match coefficient {
            Coef::Zero => {}
            Coef::Val(factor) => total += factor * value,
            Coef::Unknown => return None,
        }
    }
    Some(total)
}

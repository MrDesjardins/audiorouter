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
//! Nothing is left disputed: the open questions were decided (see
//! [`DECISIONS`]), and where the engine differs a named [`Rules`] quirk says
//! exactly how, so a difference can never excuse anything else.
use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Session};
use std::collections::HashMap;

use crate::graph::{edges_into, find, role, Role};

/// The five spec questions of the first round, as the orchestrator decided
/// them (2026-12-26, announced to the owner). The oracle asserts these; where
/// the engine differs, a named quirk below records exactly how.
pub const DECISIONS: &[(&str, &str)] = &[
    (
        "Q1",
        "An Input Switch or Output Switch that is off or bypassed passes the selected side dry.",
    ),
    (
        "Q2",
        "A bypassed Recorder stops recording and passes the audio on, like an off one.",
    ),
    (
        "Q3",
        "A deliberate Delay is never compensated away (DSP-05); a Mixer keeps it.",
    ),
    (
        "Q4",
        "An off or bypassed tool that adds latency adds no delay (as today).",
    ),
    (
        "Q5",
        "A Mixer declared mono mixes its inputs down by 0.5L + 0.5R (GRAPH-03).",
    ),
];

/// Ways the engine is known to differ from the decisions, each one named and
/// exact. A quirk is on for a session only when it changes what that session
/// should carry, and the engine must then match the model with the quirk on.
/// A graph where it applies but the engine matches the decisions fails: the
/// gap is closed and the entry must go.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Rules {
    /// W1 (Q1): an off or bypassed Input or Output Switch is silent, not dry.
    pub switch_inactive_silent: bool,
    /// W2 (Q2): a bypassed Recorder still records its input.
    pub recorder_bypass_records: bool,
    /// W5 (F29): in a path with two or more Mixers or switches, an input that
    /// is off or bypassed still sounds when a Recorder follows it directly.
    pub recorder_leaks_inactive_source: bool,
    /// W4 (Q1, single-chain compiler only): an off or bypassed Input or Output
    /// Switch passes whichever side is connected, not the selected one.
    pub input_switch_inactive_any_side: bool,
}

/// What each quirk is, in the order of [`Rules`], for messages and the plan.
pub const QUIRKS: &[(&str, &str)] = &[
    (
        "W1",
        "an off or bypassed Input/Output Switch is silent in the multi-path compiler (Q1: dry)",
    ),
    ("W2", "a bypassed Recorder keeps recording (Q2: it stops)"),
    (
        "W5",
        "an off or bypassed input still sounds through a Recorder placed straight after it, with two or more Mixers or switches on the path (privacy)",
    ),
    (
        "W4",
        "the single-chain compiler passes either side of an off or bypassed Input Switch (Q1: the selected one)",
    ),
];

impl Rules {
    /// The decisions, with no quirk.
    pub const SPEC: Rules = Rules {
        switch_inactive_silent: false,
        recorder_bypass_records: false,
        input_switch_inactive_any_side: false,
        recorder_leaks_inactive_source: false,
    };

    /// The quirk of the single-chain compiler.
    pub fn single() -> [(&'static str, Rules); 1] {
        [(
            "W4",
            Rules {
                input_switch_inactive_any_side: true,
                ..Rules::SPEC
            },
        )]
    }

    /// Every single quirk of the multi-path compiler, with its ID.
    pub fn each() -> [(&'static str, Rules); 3] {
        [
            (
                "W1",
                Rules {
                    switch_inactive_silent: true,
                    ..Rules::SPEC
                },
            ),
            (
                "W2",
                Rules {
                    recorder_bypass_records: true,
                    ..Rules::SPEC
                },
            ),
            (
                "W5",
                Rules {
                    recorder_leaks_inactive_source: true,
                    ..Rules::SPEC
                },
            ),
        ]
    }

    pub fn union(self, other: Rules) -> Rules {
        Rules {
            switch_inactive_silent: self.switch_inactive_silent || other.switch_inactive_silent,
            recorder_bypass_records: self.recorder_bypass_records || other.recorder_bypass_records,
            input_switch_inactive_any_side: self.input_switch_inactive_any_side
                || other.input_switch_inactive_any_side,
            recorder_leaks_inactive_source: self.recorder_leaks_inactive_source
                || other.recorder_leaks_inactive_source,
        }
    }
}

/// One source channel the signals are driven through. A Test Signal is one
/// column on every channel: it renders the same sine to all of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub node: EntityId,
    pub channel: usize,
    /// For a Test Signal, the amplitude of its sine; `None` for a constant.
    pub tone: Option<f32>,
}

/// Every channel of every source node, in node order (one per Test Signal).
pub fn columns(session: &Session) -> Vec<Column> {
    let mut result = Vec::new();
    for node in session
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Source)
    {
        if node.kind == NodeKind::TestSignal {
            let level_db = number(node, "levelDb").unwrap_or(-18.0);
            result.push(Column {
                node: node.id.clone(),
                channel: 0,
                tone: Some(10f64.powf(level_db / 20.0) as f32),
            });
        } else {
            for channel in 0..width_of(node, "out") {
                result.push(Column {
                    node: node.id.clone(),
                    channel,
                    tone: None,
                });
            }
        }
    }
    result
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
}

impl Sig {
    fn silent(channels: usize, columns: usize) -> Self {
        Self {
            rows: vec![vec![Coef::Zero; columns]; channels],
        }
    }

    fn add(&mut self, other: &Self) {
        for (row, other_row) in self.rows.iter_mut().zip(&other.rows) {
            for (a, b) in row.iter_mut().zip(other_row) {
                *a = a.add(*b);
            }
        }
    }

    fn scaled(&self, factor: f32) -> Self {
        Self {
            rows: self
                .rows
                .iter()
                .map(|row| row.iter().map(|c| c.scale(factor)).collect())
                .collect(),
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
    rules: Rules,
    memo: HashMap<(EntityId, String), Sig>,
}

impl<'a> Model<'a> {
    pub fn new(session: &'a Session, rules: Rules) -> Self {
        Self {
            session,
            columns: columns(session),
            rules,
            memo: HashMap::new(),
        }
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
                } else if node.bypass
                    && node.enabled
                    && self.rules.recorder_bypass_records
                    && convergence_nodes_in_path(self.session, id) <= 1
                {
                    // W2: on a path with one Mixer or none, the engine keeps
                    // recording a bypassed Recorder (connected Mixers do not).
                    self.input(id, "in")
                } else {
                    // Q2: a bypassed Recorder stops recording, like an off one.
                    Sig::silent(width, self.columns.len())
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
        // F24: a tool or Mixer declared narrower than what feeds it sometimes
        // keeps the channels it gets and sometimes mixes down, depending on
        // what follows it (the engine makes a chain one width, `harmonize_chain_widths`).
        // Its rows are not predicted; the zero columns and the energy are
        // still held, and `layer_f` pins the minimal examples exactly.
        let unpredictable = matches!(role(target.kind), Role::Tool | Role::Mixer);
        let edges: Vec<Edge> = edges_into(self.session, node, port)
            .into_iter()
            .filter(|edge| edge.enabled)
            .cloned()
            .collect();
        for edge in edges {
            // W5 brings an inactive input back into what a Recorder passes on
            // to a Mixer, a switch or an output; a Recorder fed straight from
            // that Recorder records without it (seed 11: two Mixers and no
            // output beside it, silence recorded).
            let upstream = if self.rules.recorder_leaks_inactive_source
                && target.kind == NodeKind::Recorder
                && find(self.session, edge.source_node.as_str()).kind == NodeKind::Recorder
            {
                let calm = Rules {
                    recorder_leaks_inactive_source: false,
                    ..self.rules
                };
                Model::new(self.session, calm).output(edge.source_node.as_str(), &edge.source_port)
            } else {
                self.output(edge.source_node.as_str(), &edge.source_port)
            };
            let mapped = if unpredictable && upstream.rows.len() > width {
                opaque(&map_through(&upstream, &edge.matrix, width, false))
            } else {
                map_through(&upstream, &edge.matrix, width, false)
            };
            // A Mixer scales each connection by its own volume.
            let mapped = if target.kind == NodeKind::Mixer {
                mapped.scaled(mixer_volume(target, &edge.source_node))
            } else {
                mapped
            };
            if mapped.rows.len() > total.rows.len() {
                let columns = self.columns.len();
                total
                    .rows
                    .resize(mapped.rows.len(), vec![Coef::Zero; columns]);
            }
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
                            if column.tone.is_some() {
                                // One sine, on every channel.
                                for row in &mut signal.rows {
                                    row[index] = Coef::Val(1.0);
                                }
                            } else {
                                signal.rows[column.channel][index] = Coef::Val(1.0);
                            }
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
                        Behaviour::Opaque => opaque(&dry),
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
                let mut through = self.input(node_id, "in");
                // W5: with two or more Mixers or switches on the path, it
                // also brings back an off or bypassed input that feeds it.
                if self.rules.recorder_leaks_inactive_source
                    && convergence_nodes_in_path(self.session, node_id) >= 2
                {
                    let edges: Vec<Edge> = edges_into(self.session, node_id, "in")
                        .into_iter()
                        .filter(|edge| edge.enabled)
                        .cloned()
                        .collect();
                    for edge in edges {
                        let source = find(self.session, edge.source_node.as_str());
                        // A bypassed input stays in the path; an off one stays
                        // only when nothing is enabled and the session is kept whole.
                        let nothing_on = kept_nodes(self.session).len() == self.session.nodes.len()
                            && !self
                                .session
                                .nodes
                                .iter()
                                .any(|n| role(n.kind) == Role::Source && n.enabled);
                        // Only a capture input leaks. A bypassed file, test
                        // signal, Soundboard or instrument stays silent (seen
                        // with seeds 11 to 66: engine silent where it was
                        // predicted to leak).
                        if role(source.kind) == Role::Source
                            && !crate::graph::is_generator(source.kind)
                            && (source.bypass || (!source.enabled && nothing_on))
                        {
                            let mut copy = self.session.clone();
                            set_active(&mut copy, source.id.as_str());
                            let revived = Model::new(&copy, Rules::SPEC)
                                .output(source.id.as_str(), &edge.source_port);
                            through.add(&map_through(
                                &revived,
                                &edge.matrix,
                                width_of(&node, "in"),
                                false,
                            ));
                        }
                    }
                }
                through
            }
            Role::InputSwitch => {
                // Q1: off or bypassed, a switch still passes the selected side
                // (W1: the multi-path compiler is silent instead).
                if inactive && self.rules.switch_inactive_silent {
                    silent
                } else if inactive && self.rules.input_switch_inactive_any_side {
                    let mut both = self.input(node_id, "a");
                    both.add(&self.input(node_id, "b"));
                    both
                } else {
                    self.input(node_id, selected_side(&node))
                }
            }
            Role::OutputSwitch => {
                // GRAPH-17: the side that is not selected is silent; no fallback.
                let any_side = inactive && self.rules.input_switch_inactive_any_side;
                if (inactive && self.rules.switch_inactive_silent)
                    || (port != selected_side(&node) && !any_side)
                {
                    silent
                } else {
                    self.input(node_id, "in")
                }
            }
        };
        self.memo.insert(key, signal.clone());
        signal
    }
}

/// Turns a node on and takes its bypass off.
fn set_active(session: &mut Session, id: &str) {
    let node = session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == id)
        .expect("a node to revive");
    node.enabled = true;
    node.bypass = false;
}

/// The same signal with every contribution unpredictable (zero stays zero).
fn opaque(sig: &Sig) -> Sig {
    Sig {
        rows: sig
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
    }
}

/// The nodes the engine keeps: those an enabled input reaches over enabled
/// connections (a bypassed input stays, it is only silenced). When no input
/// is enabled at all, nothing would remain, so it keeps the session whole.
fn kept_nodes(session: &Session) -> Vec<String> {
    let mut kept: Vec<String> = session
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Source && node.enabled)
        .map(|node| node.id.as_str().to_owned())
        .collect();
    if kept.is_empty() {
        return session
            .nodes
            .iter()
            .map(|n| n.id.as_str().to_owned())
            .collect();
    }
    let mut next = 0;
    while next < kept.len() {
        let current = kept[next].clone();
        next += 1;
        for edge in session.edges.iter().filter(|e| e.enabled) {
            if edge.source_node.as_str() == current
                && !kept.iter().any(|k| k == edge.destination_node.as_str())
            {
                kept.push(edge.destination_node.as_str().to_owned());
            }
        }
    }
    kept
}

/// How many Mixers and Input Switches the path of node `id` holds: the kept
/// nodes joined to it by enabled connections, in either direction.
fn convergence_nodes_in_path(session: &Session, id: &str) -> usize {
    let kept = kept_nodes(session);
    let mut seen = vec![id.to_owned()];
    let mut next = 0;
    while next < seen.len() {
        let current = seen[next].clone();
        next += 1;
        for edge in session.edges.iter().filter(|edge| edge.enabled) {
            let other = if edge.source_node.as_str() == current {
                edge.destination_node.as_str()
            } else if edge.destination_node.as_str() == current {
                edge.source_node.as_str()
            } else {
                continue;
            };
            if kept.iter().any(|k| k == other) && !seen.iter().any(|known| known == other) {
                seen.push(other.to_owned());
            }
        }
    }
    seen.iter()
        .filter(|node| {
            matches!(
                role(find(session, node).kind),
                Role::Mixer | Role::InputSwitch
            )
        })
        .count()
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
fn map_through(source: &Sig, matrix: &[f32], destination_width: usize, tolerant: bool) -> Sig {
    let source_width = source.rows.len();
    let fallback;
    let matrix = if tolerant && matrix.len() != source_width * destination_width {
        // W3: the signal is wider than the port it left; the connection's
        // saved matrix no longer fits, and the default one stands in.
        fallback = crate::graph::default_matrix(source_width, destination_width);
        &fallback[..]
    } else {
        matrix
    };
    assert_eq!(
        matrix.len(),
        source_width * destination_width,
        "matrix size"
    );
    let columns = source.rows.first().map_or(0, Vec::len);
    let mut result = Sig::silent(destination_width, columns);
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

/// What a row carries: a constant level and the amplitude of the 375 Hz sine
/// (every Test Signal is a coherent copy of it, so the amplitudes add).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expect {
    pub dc: f32,
    pub ac: f32,
}

/// What a row should carry when column `p` carries `values[p]` (a constant,
/// or the tone's amplitude for a Test Signal), or `None` when an unpredictable
/// tool contributes.
pub fn evaluate(row: &[Coef], columns: &[Column], values: &[f32]) -> Option<Expect> {
    let mut expect = Expect { dc: 0.0, ac: 0.0 };
    for ((coefficient, value), column) in row.iter().zip(values).zip(columns) {
        match coefficient {
            Coef::Zero => {}
            Coef::Val(factor) => match column.tone {
                Some(amplitude) => expect.ac += factor * amplitude,
                None => expect.dc += factor * value,
            },
            Coef::Unknown => return None,
        }
    }
    Some(expect)
}

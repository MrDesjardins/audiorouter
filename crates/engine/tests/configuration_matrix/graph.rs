//! Building sessions the way a user can in the UI, and describing them.
//!
//! The rules here follow `ui/src/draft.ts`:
//!
//! * `libraryNodeDefinitions` (draft.ts:115-380): the ports and default
//!   parameters of each node a user can add. Every port is stereo there; a
//!   mono port comes from the device format the backend binds.
//! * `defaultChannelMatrix` (draft.ts:1305): the matrix a new connection gets.
//! * `appendDraftConnection` (draft.ts:1324): no self link, output to input
//!   only, no second identical link, and an input port that already has a link
//!   refuses another unless its node is a Mixer.
//!
//! `validate_session` (domain `lib.rs:2161`) repeats those rules plus the
//! cycle check, so [`ui_buildable`] asks both.
use audiorouter_domain::{
    validate_session, Edge, EntityId, Node, NodeKind, Port, PortDirection, Session,
    MIXER_INPUT_VOLUME_PREFIX,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What a node does in a route. Exhaustive on purpose (owner rule 2026-10-29):
/// a new `NodeKind` fails the build here until someone decides its role, and
/// the matrix then covers it through [`tool_kinds`] / [`source_kinds`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// Starts audio: no input port.
    Source,
    /// Ends audio: no output port.
    Sink,
    /// One `in`, one `out`.
    Tool,
    /// Sums any number of connections into its single `in` port.
    Mixer,
    /// Ports `a` and `b` in, `out` out; one side plays.
    InputSwitch,
    /// Port `in` in, `a` and `b` out; one side plays.
    OutputSwitch,
    /// `in` and `out`: records its input and passes it on.
    Recorder,
}

pub fn role(kind: NodeKind) -> Role {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => Role::Source,
        NodeKind::PhysicalOutput | NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => {
            Role::Sink
        }
        NodeKind::Mixer => Role::Mixer,
        NodeKind::InputSwitch => Role::InputSwitch,
        NodeKind::OutputSwitch => Role::OutputSwitch,
        NodeKind::Recorder => Role::Recorder,
        NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => Role::Tool,
    }
}

pub fn kinds_with(role_wanted: Role) -> Vec<NodeKind> {
    NodeKind::ALL
        .into_iter()
        .filter(|kind| role(*kind) == role_wanted)
        .collect()
}

pub fn source_kinds() -> Vec<NodeKind> {
    kinds_with(Role::Source)
}

pub fn tool_kinds() -> Vec<NodeKind> {
    kinds_with(Role::Tool)
}

pub fn sink_kinds() -> Vec<NodeKind> {
    kinds_with(Role::Sink)
}

/// Whether the engine renders the source itself (a generator) rather than
/// reading a block that a device delivers. Exhaustive, like the engine's own
/// classifier, but written separately so the two can be compared.
pub fn is_generator(kind: NodeKind) -> bool {
    match kind {
        NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::PhysicalOutput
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

fn port(name: &str, direction: PortDirection, channels: u8) -> Port {
    Port {
        name: name.into(),
        direction,
        channels,
    }
}

/// The ports a node of `kind` has in the UI, all `width` channels wide.
pub fn ports_for(kind: NodeKind, width: u8) -> Vec<Port> {
    use PortDirection::{Input, Output};
    match role(kind) {
        Role::Source => vec![port("out", Output, width)],
        Role::Sink => vec![port("in", Input, width)],
        Role::Tool | Role::Mixer | Role::Recorder => {
            vec![port("in", Input, width), port("out", Output, width)]
        }
        Role::InputSwitch => vec![
            port("a", Input, width),
            port("b", Input, width),
            port("out", Output, width),
        ],
        Role::OutputSwitch => vec![
            port("in", Input, width),
            port("a", Output, width),
            port("b", Output, width),
        ],
    }
}

/// Parameters a node needs to be valid, and nothing else.
fn required_parameters(kind: NodeKind, id: &str) -> Value {
    match kind {
        NodeKind::ApplicationCapture => {
            json!({ "executable": "game.exe", "processPolicy": "allVerifiedInstances" })
        }
        NodeKind::EndpointLoopback => json!({ "defaultRole": "console" }),
        NodeKind::VirtualRenderSource | NodeKind::VirtualCaptureSink => json!({ "busId": "bus-1" }),
        NodeKind::NetworkReceive => json!({ "sender": "192.168.1.20", "port": 48000 }),
        NodeKind::NetworkSend => json!({ "host": "192.168.1.3", "port": 48000 }),
        // One media file per node, so each file has its own level.
        NodeKind::AudioFile => json!({ "mediaId": format!("media-{id}"), "loop": true }),
        NodeKind::Soundboard => json!({ "slot1MediaId": format!("media-{id}") }),
        _ => json!({}),
    }
}

/// A node as the UI adds it, with the settings the matrix uses where they
/// matter (see [`neutral_settings`]).
pub fn node(id: &str, kind: NodeKind, width: u8) -> Node {
    let mut parameters = match required_parameters(kind, id) {
        Value::Object(map) => map,
        _ => unreachable!("parameters are objects"),
    };
    if let Value::Object(extra) = neutral_settings(kind) {
        parameters.extend(extra);
    }
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters,
        ports: ports_for(kind, width),
    }
}

/// Settings that make a tool transparent to a constant signal of moderate
/// level, so the oracle can say exactly what comes out. The registry
/// parameter ranges are covered separately (`configuration_settings` in the
/// control crate); here the point is routing, not tone.
pub fn neutral_settings(kind: NodeKind) -> Value {
    match kind {
        NodeKind::Compressor => {
            json!({ "thresholdDb": 0.0, "ratio": 1.0, "kneeDb": 0.0, "makeupDb": 0.0 })
        }
        NodeKind::Gate => json!({ "thresholdDb": -80.0, "rangeDb": 0.0 }),
        NodeKind::Limiter => json!({ "ceilingDb": 0.0 }),
        NodeKind::Dehum => json!({ "amountPercent": 0.0 }),
        NodeKind::Declick => json!({ "thresholdPercent": 100.0 }),
        NodeKind::Pitch => json!({ "semitones": 0.0, "cents": 0.0 }),
        NodeKind::TimeShift => json!({ "bufferSeconds": 10 }),
        NodeKind::Mute => json!({ "muted": false }),
        NodeKind::Gain => json!({ "gainDb": 0.0 }),
        NodeKind::Volume => json!({ "percent": 100.0 }),
        // 750 Hz is exactly 64 frames a period at 48 kHz, so every quantum
        // holds whole periods and a delay of 64 or 128 frames (Declick, a
        // latent plugin) puts a copy back in phase: its mean is the constant
        // part and its RMS the tone, whatever those tools do to the timing.
        NodeKind::TestSignal => {
            json!({ "frequencyHz": 750.0, "levelDb": -12.0, "durationMs": 600_000.0 })
        }
        _ => json!({}),
    }
}

static SESSION_SERIAL: AtomicUsize = AtomicUsize::new(0);

/// A session with a fresh ID. Duck levels and Time Shift buffers are shared
/// by session ID, so two compiles must never reuse one.
pub fn new_session(nodes: Vec<Node>) -> Session {
    Session {
        id: EntityId::new(format!(
            "cm-{}",
            SESSION_SERIAL.fetch_add(1, Ordering::Relaxed)
        )),
        name: "configuration matrix".into(),
        schema_version: 1,
        revision: 1,
        nodes,
        edges: Vec::new(),
    }
}

pub fn find<'a>(session: &'a Session, id: &str) -> &'a Node {
    session
        .nodes
        .iter()
        .find(|node| node.id.as_str() == id)
        .unwrap_or_else(|| panic!("no node {id}"))
}

pub fn find_mut<'a>(session: &'a mut Session, id: &str) -> &'a mut Node {
    session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == id)
        .unwrap_or_else(|| panic!("no node {id}"))
}

pub fn port_width(node: &Node, name: &str) -> usize {
    node.ports
        .iter()
        .find(|port| port.name == name)
        .unwrap_or_else(|| panic!("{} has no port {name}", node.id.as_str()))
        .channels as usize
}

/// `defaultChannelMatrix` of draft.ts:1305, destination-major: mono is copied
/// to every destination channel, a wider source is averaged, equal widths are
/// the identity.
pub fn default_matrix(source: usize, destination: usize) -> Vec<f32> {
    let mut matrix = vec![0.0; source * destination];
    if source <= destination {
        for row in 0..destination {
            matrix[row * source + row.min(source - 1)] = 1.0;
        }
    } else {
        matrix.fill(1.0 / source as f32);
    }
    matrix
}

/// Splits `"node.port"`; a bare node uses its only output (`out`) or input
/// (`in`) port, like dragging between the two cards in the UI.
fn split_endpoint<'a>(text: &'a str, default_port: &'a str) -> (&'a str, &'a str) {
    text.split_once('.').unwrap_or((text, default_port))
}

/// Connects two ports with the default matrix. `from` and `to` are `"node"`
/// or `"node.port"`.
pub fn connect(session: &mut Session, from: &str, to: &str) {
    let (source, source_port) = split_endpoint(from, "out");
    let (destination, destination_port) = split_endpoint(to, "in");
    let matrix = default_matrix(
        port_width(find(session, source), source_port),
        port_width(find(session, destination), destination_port),
    );
    let id = format!("e{}", session.edges.len() + 1);
    session.edges.push(Edge {
        id: EntityId::new(id),
        source_node: EntityId::new(source),
        source_port: source_port.into(),
        destination_node: EntityId::new(destination),
        destination_port: destination_port.into(),
        matrix,
        enabled: true,
    });
}

/// Sets the Mixer's volume for the connection coming from `upstream` (percent).
pub fn set_mixer_volume(session: &mut Session, mixer: &str, upstream: &str, percent: f64) {
    find_mut(session, mixer).parameters.insert(
        format!("{MIXER_INPUT_VOLUME_PREFIX}{upstream}"),
        json!(percent),
    );
}

pub fn set_flags(session: &mut Session, id: &str, enabled: bool, bypass: bool) {
    let node = find_mut(session, id);
    node.enabled = enabled;
    node.bypass = bypass;
}

/// Whether a user could have built `session` in the UI and saved it: the
/// domain accepts it and the draft rules hold. `validate_session` repeats the
/// draft rules, so a failure here is a bug in a generator or a shrinker.
pub fn ui_buildable(session: &Session) -> bool {
    if validate_session(session).is_err() {
        return false;
    }
    // The UI adds every card stereo (`draft.ts` templates), but a tool, Mixer
    // or switch inserted into a connection takes the width of the port it
    // follows (`insertDraftMixer`, `insertDraftProcessor` and
    // `insertDraftPluginProcessor` copy `sourcePort.channels`), a device takes
    // its width from the endpoint, and a Plugin card is created mono. Only a
    // generator (Test Signal, file, Soundboard, instrument) is always stereo.
    // Every port of a node has one width.
    let widths_ok = session.nodes.iter().all(|candidate| {
        let uniform = candidate
            .ports
            .iter()
            .all(|port| port.channels == candidate.ports[0].channels);
        let generator_stereo =
            !is_generator(candidate.kind) || candidate.ports.iter().all(|port| port.channels == 2);
        uniform && generator_stereo
    });
    if !widths_ok {
        return false;
    }
    let mut seen = HashSet::new();
    session.edges.iter().all(|edge| {
        edge.source_node != edge.destination_node
            && seen.insert((
                edge.source_node.clone(),
                edge.source_port.clone(),
                edge.destination_node.clone(),
                edge.destination_port.clone(),
            ))
    })
}

/// The edges that carry audio into `(node, port)`, enabled or not.
pub fn edges_into<'a>(session: &'a Session, node: &str, port: &str) -> Vec<&'a Edge> {
    session
        .edges
        .iter()
        .filter(|edge| edge.destination_node.as_str() == node && edge.destination_port == port)
        .collect()
}

/// A readable one-line description, for failure messages and gap examples.
pub fn describe(session: &Session) -> String {
    let nodes = session
        .nodes
        .iter()
        .map(|node| {
            let flag = if !node.enabled {
                " OFF"
            } else if node.bypass {
                " BYPASS"
            } else {
                ""
            };
            let width = node
                .ports
                .first()
                .map_or(0, |port| usize::from(port.channels));
            format!("{}:{:?}/{width}{flag}", node.id.as_str(), node.kind)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let edges = session
        .edges
        .iter()
        .map(|edge| {
            format!(
                "{}.{}>{}.{}{}",
                edge.source_node.as_str(),
                edge.source_port,
                edge.destination_node.as_str(),
                edge.destination_port,
                if edge.enabled { "" } else { "(off)" }
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!("[{nodes}] [{edges}]")
}

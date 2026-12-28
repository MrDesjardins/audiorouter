//! Which native worker plays a saved session. One rule, kept here and nowhere
//! else: the desktop Play button, `sessions.play` (REST and MCP) and
//! `nativePaths.prepare` all ask `choose_native_worker`.
//!
//! The multi-path worker (`Paths`) plays every shape the connected compiler
//! accepts: any number of sources, outputs, Mixers, switches and recorders.
//! The single-endpoint worker (`SingleEndpoint`) is kept for exactly one
//! shape, because it is the worker the owner's everyday microphone route has
//! always used and because it is the only one that can preview an unsaved edit
//! (`session.start` with a `candidate`, spec API-10): one microphone, one
//! output device, and between them a straight chain of tools whose
//! connections all carry the same channel count. Every other shape goes to
//! `Paths`, so a session that plays on one door plays on all of them.
//!
//! The rule reads only what is saved on the nodes and connections. It never
//! looks at a device inventory, a running worker or a UI preference, so the
//! three doors cannot disagree about it, and it does not change when a live
//! edit turns something on or off (a route keeps its worker until Stop).

use audiorouter_domain::{EntityId, Node, NodeKind, Session};
use std::collections::HashSet;

/// The worker a session plays on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeWorker {
    /// The multi-path worker (`nativePaths`).
    Paths,
    /// The single-endpoint worker: one capture device, one render device.
    SingleEndpoint,
}

/// Why a session is not on the single-endpoint worker (or `None` when it is).
/// A code for tests and diagnostics, not text for a person.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PathsReason {
    /// A source that is not a microphone or line input: an application, a
    /// loopback or cable source, a network feed or generated sound.
    OtherSource,
    /// A sink that is not an output device: a cable output or a network send.
    OtherSink,
    /// A Recorder or an Output Switch that takes audio in.
    RecorderOrSwitch,
    /// Two or more connected input devices, or two or more output devices.
    SeveralDevices,
    /// A connection joins ports of different channel counts (a mono
    /// microphone into stereo headphones, a mono tool between stereo ones).
    ChannelMismatch,
    /// A connection of one-channel cards in a chain with a Mixer, a switch or a
    /// plugin. The endpoint worker is fed stereo blocks and widens only a plain
    /// chain (engine `output_cards`); the multi-path worker adapts the rest.
    MonoBesideMixerSwitchOrPlugin,
    /// Several independent paths in one session.
    SeveralPaths,
    /// The endpoint compiler requires all cards left after pruning
    /// to be in the same connected chain.
    SpareCard,
    /// No input device is connected, so there is nothing for the endpoint
    /// worker to capture.
    NoCapture,
    /// No output device is connected.
    NoRender,
    /// A connected input or output device that is off or bypassed. The
    /// multi-path worker keeps each device's place in the route and silences
    /// it; the endpoint worker would open it.
    DeviceOff,
    /// An input that renders surround to two ears. It may capture a playback
    /// device, which only the multi-path worker can open.
    Surround,
    /// A Mixer or Input Switch that is off or bypassed. GRAPH-05 says it
    /// passes nothing; the endpoint compiler passes the audio on dry.
    GateOff,
}

/// The choice and, for `Paths`, the reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WorkerChoice {
    pub(crate) worker: NativeWorker,
    pub(crate) reason: Option<PathsReason>,
}

impl WorkerChoice {
    fn paths(reason: PathsReason) -> Self {
        Self {
            worker: NativeWorker::Paths,
            reason: Some(reason),
        }
    }
}

/// What a kind is to this rule. Exhaustive on purpose (no `_` arm): a new
/// `NodeKind` must say here which worker may carry it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Part {
    /// The microphone or line input the endpoint worker captures.
    CaptureDevice,
    /// The output device the endpoint worker renders to.
    RenderDevice,
    /// A source only the multi-path worker can open.
    OtherSource,
    /// A sink only the multi-path worker can open.
    OtherSink,
    /// A Recorder or an Output Switch (it branches or records).
    Branching,
    /// A tool, Mixer or Input Switch in the straight chain.
    Chain,
}

fn part(kind: NodeKind) -> Part {
    match kind {
        NodeKind::PhysicalInput => Part::CaptureDevice,
        NodeKind::PhysicalOutput => Part::RenderDevice,
        NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument => Part::OtherSource,
        NodeKind::VirtualCaptureSink | NodeKind::NetworkSend => Part::OtherSink,
        NodeKind::Recorder | NodeKind::OutputSwitch => Part::Branching,
        NodeKind::Mixer
        | NodeKind::InputSwitch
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
        | NodeKind::FunVoiceChanger => Part::Chain,
    }
}

fn channels(session: &Session, node: &EntityId, port: &str) -> Option<u8> {
    session
        .nodes
        .iter()
        .find(|candidate| candidate.id == *node)
        .and_then(|node| node.ports.iter().find(|candidate| candidate.name == port))
        .map(|port| port.channels)
}

/// The groups of nodes joined by enabled connections (GRAPH-15), after
/// sources that cannot sound were pruned. Unconnected nodes are in none.
fn independent_paths(session: &Session) -> Vec<Vec<&Node>> {
    let mut groups: Vec<HashSet<&EntityId>> = Vec::new();
    for edge in session.edges.iter().filter(|edge| edge.enabled) {
        let a = groups
            .iter()
            .position(|group| group.contains(&edge.source_node));
        let b = groups
            .iter()
            .position(|group| group.contains(&edge.destination_node));
        match (a, b) {
            (None, None) => {
                groups.push(HashSet::from([&edge.source_node, &edge.destination_node]));
            }
            (Some(index), None) => {
                groups[index].insert(&edge.destination_node);
            }
            (None, Some(index)) => {
                groups[index].insert(&edge.source_node);
            }
            (Some(a), Some(b)) if a != b => {
                let moved = std::mem::take(&mut groups[b]);
                groups[a].extend(moved);
            }
            (Some(_), Some(_)) => {}
        }
    }
    groups
        .into_iter()
        .filter(|group| !group.is_empty())
        .map(|group| {
            session
                .nodes
                .iter()
                .filter(|node| group.contains(&node.id))
                .collect()
        })
        .collect()
}

/// Decide the worker for a saved session (or a candidate, for a preview).
pub(crate) fn choose_native_worker(session: &Session) -> WorkerChoice {
    let connected = |node: &Node| {
        session.edges.iter().any(|edge| {
            edge.enabled && (edge.source_node == node.id || edge.destination_node == node.id)
        })
    };
    // A connection that is switched off still ties the device to this route.
    let has_connection = |node: &Node| {
        session
            .edges
            .iter()
            .any(|edge| edge.source_node == node.id || edge.destination_node == node.id)
    };
    let fed = |node: &Node| {
        session
            .edges
            .iter()
            .any(|edge| edge.enabled && edge.destination_node == node.id)
    };
    for node in session.nodes.iter().filter(|node| node.enabled) {
        match part(node.kind) {
            Part::OtherSource if connected(node) => {
                return WorkerChoice::paths(PathsReason::OtherSource)
            }
            Part::OtherSink if connected(node) => {
                return WorkerChoice::paths(PathsReason::OtherSink)
            }
            Part::Branching if fed(node) => {
                return WorkerChoice::paths(PathsReason::RecorderOrSwitch)
            }
            Part::CaptureDevice
            | Part::RenderDevice
            | Part::OtherSource
            | Part::OtherSink
            | Part::Branching
            | Part::Chain => {}
        }
    }
    let count = |wanted: Part| {
        session
            .nodes
            .iter()
            .filter(|node| part(node.kind) == wanted && has_connection(node))
            .count()
    };
    let (captures, renders) = (count(Part::CaptureDevice), count(Part::RenderDevice));
    if captures > 1 || renders > 1 {
        return WorkerChoice::paths(PathsReason::SeveralDevices);
    }
    if session
        .edges
        .iter()
        .filter(|edge| edge.enabled)
        .any(|edge| {
            channels(session, &edge.source_node, &edge.source_port)
                != channels(session, &edge.destination_node, &edge.destination_port)
                || channels(session, &edge.source_node, &edge.source_port).is_none()
        })
    {
        return WorkerChoice::paths(PathsReason::ChannelMismatch);
    }
    // Asked of the same functions the endpoint compile uses, so the choice and
    // the compile cannot disagree: a one-channel connection that widening
    // cannot reach would clear every stereo block, with no error.
    if audiorouter_engine::mono_connection_left(&audiorouter_engine::widen_plain_chain(session))
        .is_some()
    {
        return WorkerChoice::paths(PathsReason::MonoBesideMixerSwitchOrPlugin);
    }
    // Several paths are counted after sources that cannot sound are pruned,
    // but a device that is off still counts above: its endpoint stays its own.
    if independent_paths(&audiorouter_engine::prune_inactive_upstream(session)).len() > 1 {
        return WorkerChoice::paths(PathsReason::SeveralPaths);
    }
    // Both devices must be reached by an enabled connection. An output whose
    // connection is off is F25: the single-chain compiler would still play the
    // input into it, and the decision is silence, which the multi-path
    // worker's gates give.
    let reached = |wanted: Part| {
        session
            .nodes
            .iter()
            .any(|node| part(node.kind) == wanted && connected(node))
    };
    if !reached(Part::CaptureDevice) {
        return WorkerChoice::paths(PathsReason::NoCapture);
    }
    if !reached(Part::RenderDevice) {
        return WorkerChoice::paths(PathsReason::NoRender);
    }
    if audiorouter_engine::prune_unfed_upstream(session)
        .nodes
        .iter()
        .any(|node| !connected(node))
    {
        return WorkerChoice::paths(PathsReason::SpareCard);
    }
    // Shape changes win over flag-only restrictions: the endpoint worker
    // can keep some flags live, but it cannot add an output or change shape.
    if session
        .nodes
        .iter()
        .any(|node| node.enabled && connected(node) && crate::graph::node_spatial_headphones(node))
    {
        return WorkerChoice::paths(PathsReason::Surround);
    }
    if session.nodes.iter().any(|node| {
        matches!(node.kind, NodeKind::Mixer | NodeKind::InputSwitch)
            && (!node.enabled || node.bypass)
            && connected(node)
    }) {
        return WorkerChoice::paths(PathsReason::GateOff);
    }
    if session.nodes.iter().any(|node| {
        matches!(part(node.kind), Part::CaptureDevice | Part::RenderDevice)
            && (!node.enabled || node.bypass)
            && connected(node)
    }) {
        return WorkerChoice::paths(PathsReason::DeviceOff);
    }
    WorkerChoice {
        worker: NativeWorker::SingleEndpoint,
        reason: None,
    }
}

/// The capture and render device nodes of a session `choose_native_worker`
/// gave to the endpoint worker: the ones an enabled connection reaches.
pub(crate) fn single_endpoint_devices(session: &Session) -> Option<(&Node, &Node)> {
    let reached = |wanted: Part| {
        session.nodes.iter().find(|node| {
            part(node.kind) == wanted
                && node.enabled
                && session.edges.iter().any(|edge| {
                    edge.enabled
                        && (edge.source_node == node.id || edge.destination_node == node.id)
                })
        })
    };
    Some((reached(Part::CaptureDevice)?, reached(Part::RenderDevice)?))
}

/// One named session of the engine's configuration matrix, with what the
/// single-chain compiler and the multi-path compiler said about it.
#[cfg(test)]
pub(crate) struct FixtureCase {
    pub(crate) name: String,
    pub(crate) session: Session,
    /// `plays`, `refused` or `notApplicable`.
    pub(crate) single: String,
    /// `plays` or `refused`.
    pub(crate) multi: String,
}

/// The fixture the engine's configuration matrix writes (WP2): named sessions
/// with both compilers' answers.
#[cfg(test)]
pub(crate) fn fixture_cases() -> Vec<FixtureCase> {
    let text = include_str!("../../../ui/src/configurationMatrix.fixture.json");
    let value: serde_json::Value = serde_json::from_str(text).unwrap();
    value["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| FixtureCase {
            name: case["name"].as_str().unwrap().to_owned(),
            session: serde_json::from_value(case["session"].clone()).unwrap(),
            single: case["singleChain"].as_str().unwrap().to_owned(),
            multi: case["multiPath"]["result"].as_str().unwrap().to_owned(),
        })
        .collect()
}

#[cfg(all(test, windows))]
#[path = "worker_parity_tests.rs"]
mod parity;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<(String, Session, String, String)> {
        fixture_cases()
            .into_iter()
            .map(|case| (case.name, case.session, case.single, case.multi))
            .collect()
    }

    /// Bypassed Cable cases judged by the same rule as the browser harness
    /// (`ui/src/routeHarnessWorker.ts`), with their full sessions.
    fn bypassed_cable_fixture() -> Vec<serde_json::Value> {
        let node = |id: &str, kind: NodeKind, channels: u8, bypass: bool| {
            let port = |name: &str, direction| audiorouter_domain::Port {
                name: name.into(),
                direction,
                channels,
            };
            let ports = match kind {
                NodeKind::VirtualRenderSource => {
                    vec![port("out", audiorouter_domain::PortDirection::Output)]
                }
                NodeKind::VirtualCaptureSink => {
                    vec![port("in", audiorouter_domain::PortDirection::Input)]
                }
                NodeKind::PhysicalInput => {
                    vec![port("out", audiorouter_domain::PortDirection::Output)]
                }
                NodeKind::PhysicalOutput => {
                    vec![port("in", audiorouter_domain::PortDirection::Input)]
                }
                _ => vec![
                    port("in", audiorouter_domain::PortDirection::Input),
                    port("out", audiorouter_domain::PortDirection::Output),
                ],
            };
            Node {
                id: EntityId::new(id),
                kind,
                type_version: 1,
                name: id.into(),
                enabled: true,
                bypass,
                parameters: Default::default(),
                ports,
            }
        };
        let cable = |id: &str, kind: NodeKind, channels: u8, bus: &str, bypass: bool| {
            let mut node = node(id, kind, channels, bypass);
            node.parameters
                .insert("busId".into(), serde_json::json!(bus));
            node
        };
        let device = |id: &str, kind: NodeKind| {
            let mut node = node(id, kind, 2, false);
            node.parameters.insert(
                "endpointId".into(),
                serde_json::json!(format!("{id}-endpoint")),
            );
            node
        };
        let edge =
            |from: &str, to: &str, from_channels: u8, to_channels: u8| audiorouter_domain::Edge {
                id: EntityId::new(format!("{from}->{to}")),
                source_node: EntityId::new(from),
                source_port: "out".into(),
                destination_node: EntityId::new(to),
                destination_port: "in".into(),
                matrix: (0..usize::from(from_channels) * usize::from(to_channels))
                    .map(|index| {
                        if index / usize::from(to_channels) == index % usize::from(from_channels) {
                            1.0
                        } else {
                            0.0
                        }
                    })
                    .collect(),
                enabled: true,
            };
        let session = |id: &str, nodes: Vec<Node>, edges: Vec<audiorouter_domain::Edge>| Session {
            id: EntityId::new(id),
            name: id.into(),
            schema_version: 1,
            revision: 1,
            nodes,
            edges,
        };
        let cases = vec![
            (
                "bypassed cable input beside cable A -> B",
                session(
                    "bypassed-cable-beside",
                    vec![
                        cable("in", NodeKind::VirtualRenderSource, 2, "cable-a", false),
                        cable("in2", NodeKind::VirtualRenderSource, 2, "cable-c", true),
                        cable("out", NodeKind::VirtualCaptureSink, 2, "cable-b", false),
                    ],
                    vec![edge("in", "out", 2, 2)],
                ),
            ),
            (
                "bypassed 8-channel cable input beside a mic",
                session(
                    "bypassed-cable-8ch",
                    vec![
                        cable("cin", NodeKind::VirtualRenderSource, 8, "cable-a", true),
                        device("mic", NodeKind::PhysicalInput),
                        node("mix", NodeKind::Mixer, 2, false),
                        device("out", NodeKind::PhysicalOutput),
                    ],
                    vec![
                        edge("cin", "mix", 8, 2),
                        edge("mic", "mix", 2, 2),
                        edge("mix", "out", 2, 2),
                    ],
                ),
            ),
            (
                "bypassed cable input before a cable output",
                session(
                    "bypassed-cable-output",
                    vec![
                        cable("cin", NodeKind::VirtualRenderSource, 2, "cable-a", true),
                        device("mic", NodeKind::PhysicalInput),
                        node("mix", NodeKind::Mixer, 2, false),
                        cable("cout", NodeKind::VirtualCaptureSink, 2, "cable-b", false),
                    ],
                    vec![
                        edge("cin", "mix", 2, 2),
                        edge("mic", "mix", 2, 2),
                        edge("mix", "cout", 2, 2),
                    ],
                ),
            ),
        ];
        cases
            .into_iter()
            .map(|(name, session)| {
                let pruned = audiorouter_engine::prune_inactive_upstream(&session);
                let worker = if crate::cable_routes::cable_route_check(&pruned).is_some() {
                    "cable"
                } else if choose_native_worker(&session).worker == NativeWorker::SingleEndpoint {
                    "endpoint"
                } else {
                    "paths"
                };
                // Serialized as a string so the UI formatter cannot reflow
                // the session JSON differently from this generator.
                serde_json::json!({
                    "name": name,
                    "session": serde_json::to_string(&session).unwrap(),
                    "worker": worker,
                })
            })
            .collect()
    }

    /// The worker each matrix session plays on, as the browser harness
    /// (`ui/src/routeHarness.tsx`) must answer it: the same rule as
    /// `dispatch_native_paths_prepare`, cable routes first.
    fn ui_worker_fixture() -> String {
        let cases: Vec<serde_json::Value> = fixture_cases()
            .into_iter()
            .map(|case| {
                let pruned = audiorouter_engine::prune_inactive_upstream(&case.session);
                let worker = if crate::cable_routes::cable_route_check(&pruned).is_some() {
                    "cable"
                } else if choose_native_worker(&case.session).worker == NativeWorker::SingleEndpoint
                {
                    "endpoint"
                } else {
                    "paths"
                };
                serde_json::json!({ "name": case.name, "worker": worker })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "source": "crates/control/src/worker_choice.rs (tests::write_the_ui_worker_fixture); do not edit by hand",
            "cases": cases,
            "bypassedCable": bypassed_cable_fixture(),
        }))
        .unwrap();
        text.push('\n');
        text
    }

    /// Regenerate with
    /// `AUDIOROUTER_WORKER_FIXTURE=1 cargo test -p audiorouter-control write_the_ui_worker_fixture`.
    #[test]
    fn write_the_ui_worker_fixture() {
        if std::env::var_os("AUDIOROUTER_WORKER_FIXTURE").is_none() {
            return;
        }
        std::fs::write(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../ui/src/workerChoice.fixture.json"
            ),
            ui_worker_fixture(),
        )
        .unwrap();
    }

    #[test]
    fn the_ui_worker_fixture_is_current() {
        let committed = include_str!("../../../ui/src/workerChoice.fixture.json");
        assert_eq!(
            committed.replace("\r\n", "\n"),
            ui_worker_fixture(),
            "regenerate ui/src/workerChoice.fixture.json (see write_the_ui_worker_fixture)"
        );
    }

    #[test]
    fn the_endpoint_worker_is_chosen_only_where_both_compilers_agree() {
        let mut checked = 0;
        for (name, session, single, multi) in fixture() {
            if choose_native_worker(&session).worker == NativeWorker::SingleEndpoint {
                checked += 1;
                assert_eq!(
                    single, multi,
                    "{name}: the endpoint worker and the multi-path worker disagree"
                );
            }
        }
        assert!(
            checked >= 8,
            "only {checked} fixture cases use the endpoint worker"
        );
    }

    #[test]
    fn every_session_the_endpoint_compiler_refuses_for_width_goes_to_paths() {
        for (name, session, single, multi) in fixture() {
            if single == "refused" && multi == "plays" {
                assert_eq!(
                    choose_native_worker(&session).worker,
                    NativeWorker::Paths,
                    "{name}: refused by the endpoint compiler but played by the multi-path one"
                );
            }
        }
    }

    /// The named sessions that stay on the endpoint worker. Every other
    /// named session (the "gap" cases are checked by the agreement test) goes
    /// to the multi-path worker.
    const ON_THE_ENDPOINT_WORKER: [&str; 9] = [
        "bound devices",
        "mono input to mono output",
        "chain: a tool",
        "chain: a Mixer",
        "chain: an Input Switch fed on side a",
        "chain: an Input Switch fed on side a, side b selected",
        "chain: a bypassed tool",
        "kind: PhysicalInput / alone / on",
        "kind: PhysicalOutput / alone / on",
    ];

    #[test]
    fn only_one_input_one_output_and_a_straight_chain_stay_on_the_endpoint_worker() {
        for (name, session, _, _) in fixture() {
            if name.starts_with("gap ") {
                continue;
            }
            let worker = choose_native_worker(&session).worker;
            let expected = if ON_THE_ENDPOINT_WORKER.contains(&name.as_str()) {
                NativeWorker::SingleEndpoint
            } else {
                NativeWorker::Paths
            };
            assert_eq!(worker, expected, "{name}");
        }
    }

    /// The endpoint worker is fed stereo blocks and widens a plain chain of mono
    /// cards. A Mixer, a switch or a plugin in a mono chain cannot be widened
    /// that way, so the session goes to the multi-path worker (it adapts those
    /// itself). A stereo chain with the same nodes stays on the endpoint worker.
    #[test]
    fn a_mono_chain_stays_on_the_endpoint_worker_only_when_it_can_be_widened() {
        use crate::device_table_tests::{device_node, edge, mic_to_out};
        for (kind, widened) in [
            (NodeKind::Gain, true),
            (NodeKind::Mixer, false),
            (NodeKind::InputSwitch, false),
            (NodeKind::Plugin, false),
        ] {
            for width in [1_u8, 2] {
                let mut session = mic_to_out(Some("mic"), Some("out"), width, width);
                session.nodes.push(device_node("tool", kind, None, width));
                session.edges = vec![
                    edge("mic", "tool", width, width),
                    edge("tool", "out", width, width),
                ];
                let choice = choose_native_worker(&session);
                if width == 1 && !widened {
                    assert_eq!(
                        choice.reason,
                        Some(PathsReason::MonoBesideMixerSwitchOrPlugin),
                        "{kind:?} at {width} channel"
                    );
                } else {
                    assert_eq!(
                        choice.worker,
                        NativeWorker::SingleEndpoint,
                        "{kind:?} at {width} channels"
                    );
                }
            }
        }
    }

    #[test]
    fn a_connection_to_the_output_that_is_off_is_silent_on_the_input() {
        // F25: the single-chain compiler would play this input into an output
        // no enabled connection reaches. The route is on the multi-path worker,
        // and the input is silenced by the control plane as well, for a live
        // edit that turns the connection off while the endpoint worker plays.
        let (_, session, _, _) = fixture()
            .into_iter()
            .find(|case| case.0 == "the connection to the output disabled")
            .unwrap();
        let mic = session
            .nodes
            .iter()
            .find(|node| node.kind == NodeKind::PhysicalInput)
            .unwrap();
        assert!(crate::input_silence::input_is_silent(&session, &mic.id));
        assert_eq!(
            choose_native_worker(&session).reason,
            Some(PathsReason::NoRender)
        );
    }
}

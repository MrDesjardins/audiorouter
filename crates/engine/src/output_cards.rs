//! Output cards are always stereo inside the engine.
//!
//! Every worker hands the graph stereo blocks and takes stereo blocks back: a
//! device with more channels is served by its front pair, a mono microphone is
//! copied to both. A card that ends a route (Physical Output, Virtual Capture
//! Sink, Network Send, Recorder) saved with ONE channel therefore could not be
//! played: the one-chain graph cleared a block whose width its last matrix did
//! not match (a running, silent route), and the multi-path worker's output
//! branch refused a one-channel block against its stereo ring.
//!
//! This is the one place that owns the rule. The control plane calls
//! [`widen_output_cards`] (multi-path worker) and [`widen_plain_chain`] (every
//! one-chain worker) on the session it compiles, so no worker carries a patch of
//! its own. A Recorder passes audio through, so both its ports are widened.
//!
//! The card keeps what the user chose (the saved session is untouched); the
//! compiled copy has two-channel ports, and each edge into a widened input gets
//! the same row twice: a mono signal reaches both ears, a stereo
//! one folded to mono by its own matrix (0.5 left + 0.5 right) reaches both
//! ears at the same level.

use audiorouter_domain::{NodeKind, PortDirection, Session};
use std::borrow::Cow;

/// The cards that end a route and take a block from the graph as it is.
fn is_output_card(kind: NodeKind) -> bool {
    // No `_` arm: a new kind must say whether it ends a route as a card.
    match kind {
        NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Recorder => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::NetworkReceive
        | NodeKind::Instrument
        | NodeKind::Soundboard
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

/// The session as the compilers play it: every output card has a two-channel
/// input. Returns the session unchanged when no card is mono.
pub fn widen_output_cards(session: &Session) -> Cow<'_, Session> {
    widen(session, |node| is_output_card(node.kind))
}

/// For the one-chain graph, which has no way to change width between two
/// cards: a plain chain (sources, built-in tools, output cards: no Mixer, no
/// switch, no plugin whose worker is sized for its own width) is played at
/// stereo from end to end, so a chain of mono cards is not left with a stereo
/// block it cannot take. A mono card keeps its sound: the stereo block is
/// folded to its mono view (0.5 left + 0.5 right) on the way in, and the mono
/// result is copied to both ears. Any other session gets only its output
/// cards widened.
pub fn widen_plain_chain(session: &Session) -> Cow<'_, Session> {
    if is_plain_chain(session) {
        widen(session, |_| true)
    } else {
        widen_output_cards(session)
    }
}

/// Whether every node is a source, a built-in one-in one-out tool or an output
/// card: a chain [`widen_plain_chain`] can play at stereo from end to end. A
/// Mixer, a switch or a plugin makes it not plain.
pub fn is_plain_chain(session: &Session) -> bool {
    session
        .nodes
        .iter()
        .all(|node| is_plain_chain_member(node.kind))
}

/// The first node with a connected one-channel port, if any. The one-chain
/// graph is fed stereo blocks, so a one-channel connection left after
/// [`widen_plain_chain`] would clear every block with no error (a running,
/// silent route): the caller must refuse it in words.
pub fn mono_connection_left(session: &Session) -> Option<&audiorouter_domain::Node> {
    let mono = |id: &audiorouter_domain::EntityId, name: &str| {
        session
            .nodes
            .iter()
            .find(|node| &node.id == id)
            .filter(|node| {
                node.ports
                    .iter()
                    .any(|port| port.name == name && port.channels == 1)
            })
    };
    session
        .edges
        .iter()
        .filter(|edge| edge.enabled)
        .find_map(|edge| {
            mono(&edge.source_node, &edge.source_port)
                .or_else(|| mono(&edge.destination_node, &edge.destination_port))
        })
}

/// Sources, built-in one-in one-out tools and output cards. Exhaustive.
fn is_plain_chain_member(kind: NodeKind) -> bool {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::NetworkReceive
        | NodeKind::Instrument
        | NodeKind::Soundboard
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Recorder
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
        | NodeKind::FunVoiceChanger => true,
        NodeKind::Mixer | NodeKind::InputSwitch | NodeKind::OutputSwitch | NodeKind::Plugin => {
            false
        }
    }
}

/// Give every one-channel port of the selected nodes two channels, and fit the
/// matrix of each edge that touches one. Matrices are row-major
/// `[destination][source]`.
/// * A widened destination (one row) gets the same row twice.
/// * A widened source (one column) is read as the fold of the pair, half of
///   the weight from each channel, so a mono signal that was copied to both
///   channels comes back at its own level.
fn widen(
    session: &Session,
    selected: impl Fn(&audiorouter_domain::Node) -> bool,
) -> Cow<'_, Session> {
    // Which ports of a selected node change width.
    let takes_part = |port: &audiorouter_domain::Port| port.channels == 1;
    let is_mono = |node: &audiorouter_domain::Node| node.ports.iter().any(takes_part);
    if !session
        .nodes
        .iter()
        .any(|node| selected(node) && is_mono(node))
    {
        return Cow::Borrowed(session);
    }
    let widened = |id: &audiorouter_domain::EntityId, name: &str, direction: PortDirection| {
        session
            .nodes
            .iter()
            .find(|node| &node.id == id)
            .is_some_and(|node| {
                selected(node)
                    && node.ports.iter().any(|port| {
                        port.name == name && port.direction == direction && takes_part(port)
                    })
            })
    };
    let width = |id: &audiorouter_domain::EntityId, name: &str| {
        session
            .nodes
            .iter()
            .find(|node| &node.id == id)
            .and_then(|node| node.ports.iter().find(|port| port.name == name))
            .map(|port| usize::from(port.channels))
    };
    let mut owned = session.clone();
    for edge in &mut owned.edges {
        let wide_source = widened(&edge.source_node, &edge.source_port, PortDirection::Output);
        let wide_destination = widened(
            &edge.destination_node,
            &edge.destination_port,
            PortDirection::Input,
        );
        if !wide_source && !wide_destination {
            continue;
        }
        let (Some(from), Some(to)) = (
            width(&edge.source_node, &edge.source_port),
            width(&edge.destination_node, &edge.destination_port),
        ) else {
            continue;
        };
        if edge.matrix.len() != from * to {
            continue;
        }
        let (new_from, new_to) = (
            if wide_source { 2 } else { from },
            if wide_destination { 2 } else { to },
        );
        let mut matrix = Vec::with_capacity(new_from * new_to);
        for row in 0..new_to {
            let old_row = if wide_destination { 0 } else { row };
            for column in 0..new_from {
                let old_column = if wide_source { 0 } else { column };
                let weight = edge.matrix[old_row * from + old_column];
                matrix.push(if wide_source { weight * 0.5 } else { weight });
            }
        }
        edge.matrix = matrix;
    }
    for node in owned.nodes.iter_mut().filter(|node| selected(node)) {
        for port in &mut node.ports {
            if takes_part(port) {
                port.channels = 2;
            }
        }
    }
    Cow::Owned(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_domain::{Edge, EntityId, Node, Port};

    fn node(id: &str, kind: NodeKind, input: Option<u8>, output: Option<u8>) -> Node {
        let mut ports = Vec::new();
        if let Some(channels) = input {
            ports.push(Port {
                name: "in".into(),
                direction: PortDirection::Input,
                channels,
            });
        }
        if let Some(channels) = output {
            ports.push(Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels,
            });
        }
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

    fn session(source_width: u8, matrix: Vec<f32>) -> Session {
        Session {
            id: EntityId::new("s"),
            name: "s".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node("mic", NodeKind::PhysicalInput, None, Some(source_width)),
                node("out", NodeKind::PhysicalOutput, Some(1), None),
            ],
            edges: vec![Edge {
                id: EntityId::new("e"),
                source_node: EntityId::new("mic"),
                source_port: "out".into(),
                destination_node: EntityId::new("out"),
                destination_port: "in".into(),
                matrix,
                enabled: true,
            }],
        }
    }

    #[test]
    fn a_mono_card_gets_the_same_row_for_both_ears() {
        let from_mono = session(1, vec![1.0]);
        let wide = widen_output_cards(&from_mono);
        assert_eq!(wide.edges[0].matrix, vec![1.0, 1.0]);
        assert_eq!(wide.nodes[1].ports[0].channels, 2);
        // Stereo folded by its own row: 0.5 left + 0.5 right, on both ears.
        let from_stereo = session(2, vec![0.5, 0.5]);
        let wide = widen_output_cards(&from_stereo);
        assert_eq!(wide.edges[0].matrix, vec![0.5, 0.5, 0.5, 0.5]);
    }

    #[test]
    fn a_stereo_card_and_a_session_without_one_are_left_alone() {
        let mut stereo = session(2, vec![1.0, 0.0, 0.0, 1.0]);
        stereo.nodes[1].ports[0].channels = 2;
        assert!(matches!(widen_output_cards(&stereo), Cow::Borrowed(_)));
    }

    #[test]
    fn widening_twice_changes_nothing_more() {
        let once = widen_output_cards(&session(1, vec![1.0])).into_owned();
        assert!(matches!(widen_output_cards(&once), Cow::Borrowed(_)));
    }

    #[test]
    fn what_widening_cannot_reach_is_named_and_a_plain_chain_has_none() {
        // A plain mono chain is widened from end to end: nothing is left.
        let plain = session(1, vec![1.0]);
        assert!(is_plain_chain(&plain));
        assert!(mono_connection_left(&widen_plain_chain(&plain)).is_none());
        // With a Mixer in it only the output card is widened: the mic is named.
        let mut mixed = session(1, vec![1.0]);
        mixed
            .nodes
            .push(node("hub", NodeKind::Mixer, Some(1), Some(1)));
        assert!(!is_plain_chain(&mixed));
        let left = mono_connection_left(&widen_plain_chain(&mixed))
            .map(|node| node.id.as_str().to_string());
        assert_eq!(left.as_deref(), Some("mic"));
    }

    #[test]
    fn a_recorder_that_passes_audio_on_gets_both_ports_widened() {
        let mut chain = session(1, vec![1.0]);
        chain.nodes[1] = node("out", NodeKind::Recorder, Some(1), Some(1));
        let wide = widen_output_cards(&chain);
        assert!(wide.nodes[1].ports.iter().all(|port| port.channels == 2));
    }
}

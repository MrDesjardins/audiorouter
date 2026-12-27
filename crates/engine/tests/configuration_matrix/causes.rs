//! The named list of intended differences between the shipped compiler ("A",
//! `compile_path_graph`) and the connected-Mixer compiler ("B") for the
//! differential test (WP4 stage 4a).
//!
//! Every difference the differential finds must be explained by an entry of
//! [`CAUSES`]. An entry has
//!
//! * a structural predicate over the session (never over a flag alone: a
//!   difference that depends only on enabled/bypassed would not be structural),
//!   so it can explain a difference only in a graph that has the shape;
//! * the kinds of difference it explains;
//! * which side is right and why (the plan's rules);
//! * for entries that change audio, a neutraliser: the session with the cause
//!   removed. After neutralising every applicable entry the two compilers must
//!   agree sample for sample, so an entry cannot hide an unrelated difference.
//!
//! The corpus tests assert that nothing is left unexplained, that the residue
//! after neutralising is empty, and the number of graphs each entry explains
//! (a changed count means the matrix or a compiler changed and the entry must
//! be reviewed). An entry that explains no graph at all fails, so an entry that
//! stops being true cannot stay in the list.
use audiorouter_domain::{NodeKind, Session};

use crate::differential::{Difference, Kind, Outcome};
use crate::graph::{role, Role};

/// Which compiler is right for an entry, by the plan's rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Right {
    /// The connected compiler plays what the matrix oracle expects.
    B,
    /// Neither is a defect: the behaviour is an arbitrary order or a width
    /// that no consumer needs to share.
    Neither,
}

pub struct Cause {
    pub id: &'static str,
    pub right: Right,
    pub why: &'static str,
    /// The kinds of difference this entry accounts for.
    pub explains: &'static [Kind],
    pub applies: fn(&Session) -> bool,
    /// The session without the cause, for entries that change audio.
    pub neutralize: Option<fn(&Session) -> Session>,
}

const AUDIO_KINDS: &[Kind] = &[
    Kind::Samples,
    Kind::Meter,
    Kind::PublishedLevel,
    Kind::Telemetry,
    Kind::MuteSamples,
    Kind::PrivacySamples,
    Kind::LiveSamples,
];

fn count_roles(session: &Session, wanted: &[Role]) -> usize {
    session
        .nodes
        .iter()
        .filter(|node| wanted.contains(&role(node.kind)))
        .count()
}

fn has_role(session: &Session, wanted: Role) -> bool {
    count_roles(session, &[wanted]) > 0
}

fn is_identity(matrix: &[f32]) -> bool {
    matrix == [1.0, 0.0, 0.0, 1.0]
}

/// Tools with no memory: a muted input leaves no tail in them.
fn memoryless(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Gain | NodeKind::Mute | NodeKind::Meter | NodeKind::Volume
    )
}

// ---------------------------------------------------------------------------
// Predicates.
// ---------------------------------------------------------------------------

fn two_inputs(session: &Session) -> bool {
    count_roles(session, &[Role::Source, Role::Recorder]) >= 2
}

fn two_outputs(session: &Session) -> bool {
    count_roles(session, &[Role::Sink, Role::Recorder]) >= 2
}

fn width_other_than_two(session: &Session) -> bool {
    session
        .nodes
        .iter()
        .any(|node| node.ports.iter().any(|port| port.channels != 2))
}

/// Two tools in a row whose ports have different widths (a stereo Gain beside
/// a mono plugin card).
fn tools_of_two_widths_in_a_row(session: &Session) -> bool {
    let width = |node: &audiorouter_domain::Node| node.ports.first().map(|port| port.channels);
    session.edges.iter().any(|edge| {
        let (Some(from), Some(to)) = (
            session
                .nodes
                .iter()
                .find(|node| node.id == edge.source_node),
            session
                .nodes
                .iter()
                .find(|node| node.id == edge.destination_node),
        ) else {
            return false;
        };
        edge.enabled
            && role(from.kind) == Role::Tool
            && role(to.kind) == Role::Tool
            && width(from) != width(to)
    })
}

fn tool_connection_with_a_matrix(session: &Session) -> bool {
    session.edges.iter().any(|edge| {
        let into_tool = session
            .nodes
            .iter()
            .any(|node| node.id == edge.destination_node && role(node.kind) == Role::Tool);
        into_tool && edge.matrix.len() == 4 && !is_identity(&edge.matrix)
    })
}

fn neutralize_tool_matrices(session: &Session) -> Session {
    let mut copy = session.clone();
    let tools: Vec<_> = copy
        .nodes
        .iter()
        .filter(|node| role(node.kind) == Role::Tool)
        .map(|node| node.id.clone())
        .collect();
    for edge in &mut copy.edges {
        if tools.contains(&edge.destination_node) && edge.matrix.len() == 4 {
            edge.matrix = vec![1.0, 0.0, 0.0, 1.0];
        }
    }
    copy
}

fn has_recorder(session: &Session) -> bool {
    has_role(session, Role::Recorder)
}

/// An Output Switch that is off or bypassed, with something after it.
pub fn an_inactive_output_switch_is_used(session: &Session) -> bool {
    session.nodes.iter().any(|node| {
        role(node.kind) == Role::OutputSwitch
            && (!node.enabled || node.bypass)
            && session.edges.iter().any(|edge| edge.source_node == node.id)
    })
}

/// Every Output Switch turned on: what both dispatches should play once Q1 has
/// the off one pass its selected side.
pub fn output_switches_turned_on(session: &Session) -> Session {
    let mut copy = session.clone();
    for node in &mut copy.nodes {
        if role(node.kind) == Role::OutputSwitch {
            node.enabled = true;
            node.bypass = false;
        }
    }
    copy
}

fn recorders_become_gains(session: &Session) -> Session {
    let mut copy = session.clone();
    for node in &mut copy.nodes {
        if node.kind == NodeKind::Recorder {
            node.kind = NodeKind::Gain;
            node.parameters.clear();
        }
    }
    copy
}

fn has_switched_off_or_bypassed_node_beside_a_route(session: &Session) -> bool {
    session.nodes.iter().any(|node| {
        matches!(
            role(node.kind),
            Role::Tool | Role::Mixer | Role::InputSwitch | Role::Recorder
        ) && (!node.enabled || node.bypass)
    })
}

fn has_a_keyed_duck(session: &Session) -> bool {
    session
        .nodes
        .iter()
        .any(|node| node.kind == NodeKind::Duck && node.parameters.contains_key("keyNodeId"))
}

fn unkey_ducks(session: &Session) -> Session {
    let mut copy = session.clone();
    for node in &mut copy.nodes {
        if node.kind == NodeKind::Duck {
            node.parameters.remove("keyNodeId");
        }
    }
    copy
}

/// Exactly one Mixer or Input Switch in the session: the live edit that turns it
/// off leaves no convergence at all, the only case A cannot recompile (F7).
fn has_exactly_one_mixer_or_switch(session: &Session) -> bool {
    session
        .nodes
        .iter()
        .filter(|node| matches!(role(node.kind), Role::Mixer | Role::InputSwitch))
        .count()
        == 1
}

/// A path with nothing to receive it (no output, Recorder or sink in its group
/// of connected nodes) beside a path that has one: B leaves it out (F6).
fn has_a_path_nothing_receives(session: &Session) -> bool {
    // Over every connection, whether or not it survives pruning: a live edit
    // can bring the path back to what is written.
    let mut group_of: Vec<usize> = (0..session.nodes.len()).collect();
    let index = |id: &str| session.nodes.iter().position(|node| node.id.as_str() == id);
    for edge in session.edges.iter().filter(|edge| edge.enabled) {
        if let (Some(a), Some(b)) = (
            index(edge.source_node.as_str()),
            index(edge.destination_node.as_str()),
        ) {
            let (from, to) = (group_of[a], group_of[b]);
            for group in &mut group_of {
                if *group == from {
                    *group = to;
                }
            }
        }
    }
    let linked = |position: usize| {
        session.edges.iter().any(|edge| {
            edge.enabled
                && (edge.source_node == session.nodes[position].id
                    || edge.destination_node == session.nodes[position].id)
        })
    };
    (0..session.nodes.len())
        .filter(|&node| linked(node))
        .any(|node| {
            !(0..session.nodes.len()).any(|other| {
                group_of[other] == group_of[node] && crate::refusal::is_sink(&session.nodes[other])
            })
        })
}

fn has_a_tool_with_memory(session: &Session) -> bool {
    session
        .nodes
        .iter()
        .any(|node| role(node.kind) == Role::Tool && !memoryless(node.kind))
}

/// An Output Switch fed (through enabled connections) by a source that is off:
/// A takes the switch for a capture input of the path.
fn node_of<'a>(
    session: &'a Session,
    id: &audiorouter_domain::EntityId,
) -> Option<&'a audiorouter_domain::Node> {
    session.nodes.iter().find(|node| node.id == *id)
}

/// An Output Switch that an enabled connection leads into a Mixer or Input Switch.
fn output_switch_feeds_a_convergence(session: &Session) -> bool {
    session.edges.iter().any(|edge| {
        edge.enabled
            && node_of(session, &edge.source_node)
                .is_some_and(|n| role(n.kind) == Role::OutputSwitch)
            && node_of(session, &edge.destination_node)
                .is_some_and(|n| matches!(role(n.kind), Role::Mixer | Role::InputSwitch))
    })
}

fn output_switch_after_an_off_source(session: &Session) -> bool {
    session.edges.iter().any(|edge| {
        let kind = |id: &audiorouter_domain::EntityId| session.nodes.iter().find(|n| n.id == *id);
        edge.enabled
            && kind(&edge.destination_node).is_some_and(|n| role(n.kind) == Role::OutputSwitch)
            && kind(&edge.source_node).is_some_and(|n| role(n.kind) == Role::Source && !n.enabled)
    })
}

/// Every Output Switch an enabled connection leads into a Mixer or Input Switch
/// becomes a Gain at its input width, with its connections leaving from `out`:
/// the shape both compilers read the same way, so the residue shows whatever the
/// switch-as-capture-input cause does not account for (a muted or latched path
/// that still plays).
fn output_switches_into_a_convergence_become_gains(session: &Session) -> Session {
    let mut copy = session.clone();
    let switches: Vec<_> = copy
        .edges
        .iter()
        .filter(|edge| edge.enabled)
        .filter(|edge| {
            node_of(session, &edge.source_node).is_some_and(|n| role(n.kind) == Role::OutputSwitch)
                && node_of(session, &edge.destination_node)
                    .is_some_and(|n| matches!(role(n.kind), Role::Mixer | Role::InputSwitch))
        })
        .map(|edge| edge.source_node.clone())
        .collect();
    for node in &mut copy.nodes {
        if !switches.contains(&node.id) {
            continue;
        }
        let width = node
            .ports
            .iter()
            .find(|port| port.name == "in")
            .map_or(2, |port| port.channels);
        node.kind = NodeKind::Gain;
        node.parameters.clear();
        node.ports = crate::graph::ports_for(NodeKind::Gain, width);
    }
    for edge in &mut copy.edges {
        if switches.contains(&edge.source_node) {
            edge.source_port = "out".into();
        }
    }
    copy
}

fn tools_with_memory_become_gains(session: &Session) -> Session {
    let mut copy = session.clone();
    for node in &mut copy.nodes {
        if role(node.kind) == Role::Tool && !memoryless(node.kind) {
            node.kind = NodeKind::Gain;
            node.parameters.clear();
        }
    }
    copy
}

// ---------------------------------------------------------------------------
// The list.
// ---------------------------------------------------------------------------

pub const CAUSES: &[Cause] = &[
    Cause {
        id: "input-order",
        right: Right::Neither,
        why:
            "A orders inputs by the Mixer's edge order, B by the session's node order. \
              Both hold the same IDs; only a consumer that binds by position cares (see the audit).",
        explains: &[Kind::InputOrder],
        applies: two_inputs,
        neutralize: None,
    },
    Cause {
        id: "output-order",
        right: Right::Neither,
        why: "A orders outputs by a depth-first walk of the edges (input taps last), B by node \
              order. Same IDs, so by ID nothing changes.",
        explains: &[Kind::OutputOrder],
        applies: two_outputs,
        neutralize: None,
    },
    Cause {
        id: "mixer-channels",
        right: Right::B,
        why: "A's mixer_channels() is the Mixer or first stage width (a mono path reports 1), B's \
              is always 2, so B never trips replace_paths on a width change alone.",
        explains: &[Kind::MixerChannels],
        applies: width_other_than_two,
        neutralize: None,
    },
    Cause {
        id: "inactive-output-switch",
        right: Right::B,
        why: "A fails an Output Switch that is off or bypassed closed on both sides (silence); B \
              sends the audio to its selected side, dry (decision Q1, WP4 4c step 3). The \
              residue is judged with the switch turned on.",
        explains: AUDIO_KINDS,
        applies: an_inactive_output_switch_is_used,
        neutralize: Some(output_switches_turned_on),
    },
    Cause {
        id: "run-width",
        right: Right::B,
        why: "A gives every non-plugin tool of a run the width of the run's first plugin (or first \
              tool) before compiling, so a stereo Gain beside a mono plugin card meters and \
              publishes its mono mix. B keeps each node at the width of its own ports, with the \
              matrix its own connection carries, so the meter shows the Gain's own two channels. \
              The audio at the outputs is the same (the entry lists Meter and PublishedLevel \
              only: a difference in samples is never explained by it). Closes F24, F36 and F37 \
              for the connected compiler.",
        explains: &[Kind::Meter, Kind::PublishedLevel],
        applies: tools_of_two_widths_in_a_row,
        neutralize: None,
    },
    Cause {
        id: "tool-connection-matrix",
        right: Right::B,
        why: "A joins the tools of a chain with identity and ignores the matrix authored on a \
              connection into a tool; B applies it, as the oracle does.",
        explains: AUDIO_KINDS,
        applies: tool_connection_with_a_matrix,
        neutralize: Some(neutralize_tool_matrices),
    },
    Cause {
        id: "recorder-in-chain",
        right: Right::B,
        why: "A treats a Recorder ending an input chain as a capture input and drops one that \
              feeds a Mixer (F33/W6); B records and passes the audio on.",
        explains: &[
            Kind::InputIds,
            Kind::OutputIds,
            Kind::PathCount,
            Kind::InputOrder,
            Kind::OutputOrder,
            Kind::Samples,
            Kind::Meter,
            Kind::PublishedLevel,
            Kind::Telemetry,
            Kind::MuteSamples,
            Kind::PrivacySamples,
            Kind::LiveSamples,
        ],
        applies: has_recorder,
        neutralize: Some(recorders_become_gains),
    },
    Cause {
        id: "output-switch-after-off-source",
        right: Right::B,
        why: "With the source before it off, A takes an Output Switch for the capture input of 
              the path (compile_path_entry treats a non-input kind as an input, F33/W6), so 
              it lists the switch as an input and publishes no level for the source; B lists 
              the source. The audio is silent either way.",
        explains: &[
            Kind::InputIds,
            Kind::InputOrder,
            Kind::Meter,
            Kind::PublishedLevel,
        ],
        applies: output_switch_after_an_off_source,
        neutralize: None,
    },
    Cause {
        id: "output-switch-feeds-convergence",
        right: Right::B,
        why: "A takes an Output Switch that feeds a Mixer for a second capture input of the path 
              (F33/W6, compile_path_entry), so it lists the switch as an input and plays the 
              branch dropped or doubled; B treats it as the tool it is. The residue is
              judged with the switch turned into a Gain (it may not excuse a mute or a privacy difference).",
        explains: &[
            Kind::InputIds,
            Kind::InputOrder,
            Kind::Samples,
            Kind::Meter,
            Kind::PublishedLevel,
            Kind::MuteSamples,
            Kind::PrivacySamples,
            Kind::LiveSamples,
        ],
        applies: output_switch_feeds_a_convergence,
        neutralize: Some(output_switches_into_a_convergence_become_gains),
    },
    Cause {
        id: "dangling-node-meter",
        right: Right::B,
        why: "A prunes an off or bypassed tool or Mixer that hangs beside a route and publishes \
              no meter or level for it; B keeps and publishes it (F5).",
        explains: &[Kind::Meter, Kind::PublishedLevel],
        applies: has_switched_off_or_bypassed_node_beside_a_route,
        neutralize: None,
    },
    Cause {
        id: "duck-key-order",
        right: Right::B,
        why: "A reads a Duck's key level in the order of the Mixer's edges: a key input that \
              comes later is one quantum stale (lib.rs mix_inputs). B reads every source meter \
              before any chain runs, so the key is always current.",
        explains: AUDIO_KINDS,
        applies: has_a_keyed_duck,
        neutralize: Some(unkey_ducks),
    },
    Cause {
        id: "muted-tail",
        right: Right::B,
        why: "A runs the tools behind its (first stage or) Mixer on the silenced block \
              (lib.rs processing_graph.process, ~4613), so a filter or Denoise rings on after \
              the input is muted; B clears the chain (lib.rs chain_is_silenced, ~4174; WP1 N5).",
        explains: &[Kind::MuteSamples],
        applies: has_a_tool_with_memory,
        neutralize: Some(tools_with_memory_become_gains),
    },
    Cause {
        id: "only-switch-off",
        right: Right::B,
        why: "A cannot recompile a session whose only Mixer or Input Switch is off (F7; the cause applies only to a session with exactly one); B can, \
              so replace_paths accepts the live edit in B only (GRAPH-05).",
        explains: &[Kind::ReplaceOutcome],
        applies: has_exactly_one_mixer_or_switch,
        neutralize: None,
    },
    Cause {
        id: "unfinished-path-skipped",
        right: Right::B,
        why: "A refuses a session that holds a path with nothing to receive it (F6); B leaves that path out and plays the others (WP4 4c step 4). \
              The live edit that leaves the session in such a shape is accepted by B only.",
        explains: &[Kind::ReplaceOutcome],
        applies: has_a_path_nothing_receives,
        neutralize: None,
    },
];

/// What the named list made of one outcome.
#[derive(Default)]
pub struct Verdict {
    /// Entries that explained at least one difference.
    pub causes: Vec<&'static str>,
    /// Differences no applicable entry explains, and residue after the
    /// neutralisers.
    pub unexplained: Vec<Difference>,
    /// Neutralised sessions the shipped compiler refuses (the residue of an
    /// entry could not be compared).
    pub unchecked: usize,
}

fn explaining<'a>(applicable: &[&'a Cause], kind: Kind) -> Vec<&'a Cause> {
    applicable
        .iter()
        .copied()
        .filter(|cause| cause.explains.contains(&kind))
        .collect()
}

/// Explains every difference of `outcome` by the named list. `rerun` repeats
/// the comparison on another session (the residue check).
pub fn classify(
    session: &Session,
    outcome: &Outcome,
    rerun: &dyn Fn(&Session) -> Outcome,
) -> Verdict {
    let Outcome::Differs(found) = outcome else {
        return Verdict::default();
    };
    let applicable: Vec<&Cause> = CAUSES
        .iter()
        .filter(|cause| (cause.applies)(session))
        .collect();
    let mut verdict = Verdict::default();
    let mut neutralisers: Vec<&Cause> = Vec::new();
    for difference in found {
        let causes = explaining(&applicable, difference.kind);
        if causes.is_empty() {
            verdict.unexplained.push(difference.clone());
            continue;
        }
        for cause in causes {
            if !verdict.causes.contains(&cause.id) {
                verdict.causes.push(cause.id);
            }
            if cause.neutralize.is_some()
                && AUDIO_KINDS.contains(&difference.kind)
                && !neutralisers.iter().any(|other| other.id == cause.id)
            {
                neutralisers.push(cause);
            }
        }
    }
    // The residue: with every audio cause removed the two sides must agree on
    // everything but what a structural entry (no neutraliser) explains.
    if !neutralisers.is_empty() {
        let mut clean = session.clone();
        for cause in &neutralisers {
            clean = (cause.neutralize.expect("filtered above"))(&clean);
        }
        match rerun(&clean) {
            Outcome::Same => {}
            Outcome::Skipped(_) => verdict.unchecked += 1,
            Outcome::Differs(rest) => {
                let structural: Vec<&Cause> = applicable
                    .iter()
                    .copied()
                    .filter(|cause| cause.neutralize.is_none())
                    .collect();
                for difference in rest {
                    if explaining(&structural, difference.kind).is_empty() {
                        verdict.unexplained.push(Difference {
                            kind: difference.kind,
                            detail: format!("residue after neutralising: {}", difference.detail),
                        });
                    }
                }
            }
        }
    }
    verdict
}

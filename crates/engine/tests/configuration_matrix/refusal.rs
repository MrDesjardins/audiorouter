//! Why a route the user built may be refused today, stated as structure.
//!
//! After WP4 stage 4c every path goes to the connected compiler, which plays
//! what the single-path compiler used to refuse (F2 to F10, F18, F19, F21,
//! F23, F27, F28, F32 to F34, F36, F37). What is left is short:
//!
//! * a limit (NFR-12: 8 inputs, 8 outputs, 8 Mixer inputs, 16 tools in a row
//!   in front of a Mixer input);
//! * a route with nothing connected, and a route no output, Recorder or sink
//!   receives (a path that has no receiver is left out when another path plays);
//!
//! It reads only the session. The tests hold it to account both ways: every
//! refusal must have one of these reasons, and a graph that has a reason must
//! really be refused, so the list cannot quietly become "the engine said no".
use audiorouter_domain::{Edge, Node, PortDirection, Session};
use std::collections::BTreeSet;

use crate::graph::{role, Role};

/// Largest number of inputs, outputs, Mixer feeds and tools per Mixer input
/// the native worker allows (NFR-12: 8 inputs/outputs, 16 tools per chain).
pub const MAX_PER_PATH: usize = 8;
pub const MAX_CHAIN_TOOLS: usize = 16;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reason {
    /// F11: more than 8 inputs, 8 outputs, 8 Mixer inputs or 16 tools in a row.
    OverLimit,
    /// Intended: the only path has a live source and nothing to receive it.
    NoOutputAlone,
    /// Intended: no connection exists, so there is no route to play.
    NothingConnected,
}

pub fn is_sink(node: &Node) -> bool {
    matches!(role(node.kind), Role::Sink | Role::Recorder)
}

fn node<'a>(session: &'a Session, id: &str) -> &'a Node {
    crate::graph::find(session, id)
}

fn enabled_edges(session: &Session) -> impl Iterator<Item = &Edge> {
    session.edges.iter().filter(|edge| edge.enabled)
}

fn feeds<'a>(session: &'a Session, id: &str) -> Vec<&'a Edge> {
    enabled_edges(session)
        .filter(|edge| edge.destination_node.as_str() == id && edge.destination_port != "sidechain")
        .collect()
}

fn has_input_port(node: &Node) -> bool {
    node.ports
        .iter()
        .any(|port| port.direction == PortDirection::Input)
}

/// Nodes that cannot carry audio and are left out before compiling: an off
/// source, and anything with an input port but no enabled connection from a
/// remaining node, repeated until nothing changes. Spec lines 88-92.
pub fn dropped(session: &Session) -> BTreeSet<String> {
    let mut gone = BTreeSet::new();
    loop {
        let before = gone.len();
        for candidate in &session.nodes {
            let id = candidate.id.as_str();
            if gone.contains(id) {
                continue;
            }
            let incoming: Vec<&Edge> = enabled_edges(session)
                .filter(|edge| edge.destination_node.as_str() == id)
                .collect();
            let fed = incoming
                .iter()
                .any(|edge| !gone.contains(edge.source_node.as_str()));
            let lost = incoming
                .iter()
                .any(|edge| gone.contains(edge.source_node.as_str()));
            if !fed && (!candidate.enabled || lost || has_input_port(candidate)) {
                gone.insert(id.to_owned());
            }
        }
        if gone.len() == before {
            return gone;
        }
    }
}

/// `session` without the dropped nodes and their connections.
fn without(session: &Session, gone: &BTreeSet<String>) -> Session {
    let mut kept = session.clone();
    kept.nodes.retain(|node| !gone.contains(node.id.as_str()));
    kept.edges.retain(|edge| {
        !gone.contains(edge.source_node.as_str()) && !gone.contains(edge.destination_node.as_str())
    });
    kept
}

/// The weakly connected groups of nodes that remain, each in node order.
fn components(session: &Session) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut seen = BTreeSet::new();
    for start in &session.nodes {
        let id = start.id.as_str();
        let linked = enabled_edges(session)
            .any(|edge| edge.source_node.as_str() == id || edge.destination_node.as_str() == id);
        if !linked || seen.contains(id) {
            continue;
        }
        let mut group = BTreeSet::new();
        let mut stack = vec![id.to_owned()];
        while let Some(next) = stack.pop() {
            if !group.insert(next.clone()) {
                continue;
            }
            for edge in enabled_edges(session) {
                let (a, b) = (edge.source_node.as_str(), edge.destination_node.as_str());
                if a == next {
                    stack.push(b.to_owned());
                }
                if b == next {
                    stack.push(a.to_owned());
                }
            }
        }
        seen.extend(group.iter().cloned());
        groups.push(
            session
                .nodes
                .iter()
                .filter(|candidate| group.contains(candidate.id.as_str()))
                .map(|candidate| candidate.id.as_str().to_owned())
                .collect(),
        );
    }
    groups
}

/// All the reasons the engine may refuse `session`. Empty when it should
/// compile.
pub fn reasons(session: &Session) -> BTreeSet<Reason> {
    let analysis = analyse(session);
    let mut all = analysis.global;
    for component in analysis.components {
        all.extend(component);
    }
    all
}

/// The reasons, kept apart per path so a test can say which path is at fault
/// and whether another path was fine.
#[derive(Debug, Default)]
pub struct Analysis {
    /// Reasons that belong to the whole session (limits, nothing connected).
    pub global: BTreeSet<Reason>,
    /// One set per path that remains after dropping what cannot carry audio.
    pub components: Vec<BTreeSet<Reason>>,
    /// The node IDs of each path in `components`, in the same order.
    pub groups: Vec<Vec<String>>,
    /// Nothing would remain after pruning, so the compiler took the session
    /// as written (and one path may hold nodes the pruning would have dropped).
    pub as_written: bool,
}

pub fn analyse(session: &Session) -> Analysis {
    let mut analysis = Analysis::default();
    let gone = dropped(session);
    // When no connection would remain, the compiler keeps the session whole
    // (it must still serve the processor-only API, and a route whose inputs are
    // all off or bypassed plays silence, F9), so it is judged as written.
    let everything_dropped = gone.len() == session.nodes.len()
        || !enabled_edges(session).any(|edge| {
            !gone.contains(edge.source_node.as_str())
                && !gone.contains(edge.destination_node.as_str())
        });
    analysis.as_written = everything_dropped;
    let pruned = if everything_dropped {
        session.clone()
    } else {
        without(session, &gone)
    };
    let session = &pruned;
    let groups = components(session);
    if groups.is_empty() {
        analysis.global.insert(Reason::NothingConnected);
        return analysis;
    }
    let (mut inputs, mut outputs) = (0, 0);
    let mut received = Vec::new();
    for group in &groups {
        let mut found = BTreeSet::new();
        let in_group = |id: &str| group.iter().any(|member| member == id);
        let members: Vec<&Node> = group.iter().map(|id| node(session, id)).collect();
        let sources = members
            .iter()
            .filter(|member| {
                feeds(session, member.id.as_str())
                    .iter()
                    .all(|edge| !in_group(edge.source_node.as_str()))
            })
            .count();
        let sinks = members
            .iter()
            .filter(|member| is_sink(member) && member.enabled)
            .count();
        inputs += sources;
        outputs += sinks;
        if sources > MAX_PER_PATH || sinks > MAX_PER_PATH || over_a_limit(session, &members) {
            found.insert(Reason::OverLimit);
        }
        received.push(members.iter().any(|member| is_sink(member)));
        analysis.components.push(found);
        analysis.groups.push(group.clone());
    }
    if inputs > MAX_PER_PATH || outputs > MAX_PER_PATH {
        analysis.global.insert(Reason::OverLimit);
    }
    // A path nothing receives is left out when another path plays, and refused
    // when it is the only one (or when none has a receiver).
    if received.iter().all(|received| !received) {
        for component in &mut analysis.components {
            component.insert(Reason::NoOutputAlone);
        }
    }
    analysis
}

/// More than 8 feeds into a Mixer or switch, or more than 16 tools in a row
/// in front of one of its inputs.
fn over_a_limit(session: &Session, members: &[&Node]) -> bool {
    members
        .iter()
        .filter(|member| matches!(role(member.kind), Role::Mixer | Role::InputSwitch))
        .any(|convergence| {
            let incoming = feeds(session, convergence.id.as_str());
            incoming.len() > MAX_PER_PATH
                || incoming.iter().any(|feed| {
                    let mut tools = 0;
                    let mut current = feed.source_node.as_str().to_owned();
                    loop {
                        let up = node(session, &current);
                        let above = feeds(session, &current);
                        if role(up.kind) != Role::Tool || above.len() != 1 {
                            return false;
                        }
                        tools += 1;
                        if tools > MAX_CHAIN_TOOLS {
                            return true;
                        }
                        current = above[0].source_node.as_str().to_owned();
                    }
                })
        })
}

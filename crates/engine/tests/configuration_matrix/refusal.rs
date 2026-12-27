//! Why a route the user built may be refused today, stated as structure.
//!
//! This is a restatement of the *shape rules* of the multi-path compiler in
//! terms a user would recognise ("the same microphone reaches one Mixer twice",
//! "a tool with nothing after it"). It reads only the session. The tests hold
//! it to account both ways: every refusal must have at least one of these
//! reasons, and a graph that has a reason must really be refused. A reason
//! that is too broad, or too narrow, fails the suite, so the list below cannot
//! quietly become "the engine said no".
//!
//! Sources of the rules, for whoever changes them: `compile_native_paths_with_
//! plugins_and_audio` (which compiler a path gets), `compile_mixer_entry` and
//! `compile_direct_entry` (what may feed a Mixer), `OutputBranchCompiler`
//! (what may follow it) in `crates/engine/src/lib.rs`, and the unfed-node rule
//! of `docs/spec/04-graph.md` ("Input-bearing tools and sinks with no enabled
//! upstream input are also excluded, transitively").
use audiorouter_domain::{Edge, Node, PortDirection, Session};
use std::collections::BTreeSet;

use crate::graph::{role, Role};

/// Largest number of inputs, outputs, Mixer feeds and tools per Mixer input
/// the native worker allows (NFR-12: 8 inputs/outputs, 16 tools per chain).
pub const MAX_PER_PATH: usize = 8;
pub const MAX_CHAIN_TOOLS: usize = 16;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reason {
    /// F7: the only Mixer or Input Switch of the path is off or bypassed.
    InactiveConvergence,
    /// F2: two inputs of one Mixer trace back to the same node.
    SharedUpstreamMixer,
    /// F10: both sides of an Input Switch trace back to the same node.
    SharedUpstreamSwitch,
    /// F3: a connection leaves the origin of an input chain that has tools,
    /// for example the raw microphone while a processed copy feeds a Mixer.
    TapFromOrigin,
    /// F4: a connection leaves the middle of an input chain.
    TapFromChain,
    /// F5: a tool whose audio goes nowhere.
    DanglingTool,
    /// F8: an output or Recorder turned to bypass.
    BypassedOutput,
    /// F6: a path with a live source and nothing to receive it, while another
    /// path of the same session is complete. The unfinished path stops both.
    NoOutputBesidePlayable,
    /// Intended: the only path has a live source and nothing to receive it.
    NoOutputAlone,
    /// Internal: turned into one of the two above once the other paths are known.
    NoOutput,
    /// F11: more than 8 inputs, 8 outputs, 8 Mixer inputs or 16 tools in a chain.
    OverLimit,
    /// F9, F7: after dropping what cannot carry audio, nothing is left, though
    /// connections exist.
    NothingLeft,
    /// F18: a path with two or more Mixers or switches whose every output is
    /// off. With one Mixer or none, the same route plays in silence.
    NoEnabledOutput,
    /// Intended: no connection exists, so there is no route to play.
    NothingConnected,
    /// A Recorder with something after it, on the single-Mixer path.
    RecorderInChain,
    /// F23: with no Mixer or switch, a generator (Test Signal, Audio File,
    /// Soundboard, Instrument) reaches a tool (a Plugin card, or any tool
    /// inserted after a mono device) narrower than itself.
    GeneratorIntoNarrowPlugin,
    /// F28: on a path with one Mixer or Input Switch, an Output Switch sits in
    /// front of one of its inputs.
    OutputSwitchBeforeMixer,
    /// F27: an Output Switch with nothing connected to either side, on a path
    /// that has other work to do.
    DanglingOutputSwitch,
    /// F26: with two or more Mixers or switches on the path, a Recorder with
    /// something after it whose width is not the width of what feeds it. Compiles, then fails while
    /// processing ("ShapeMismatch").
    RecorderWidthMismatch,
    /// F21: nothing in the session can sound, and a connection leaves an active
    /// Mixer or switch that nothing feeds.
    StartsAtUnfedNode,
}

pub fn is_sink(node: &Node) -> bool {
    matches!(role(node.kind), Role::Sink | Role::Recorder)
}

fn active(node: &Node) -> bool {
    node.enabled && !node.bypass
}

fn node<'a>(session: &'a Session, id: &str) -> &'a Node {
    crate::graph::find(session, id)
}

fn enabled_edges(session: &Session) -> impl Iterator<Item = &Edge> {
    session.edges.iter().filter(|edge| edge.enabled)
}

fn feeds<'a>(session: &'a Session, id: &str) -> Vec<&'a Edge> {
    enabled_edges(session)
        .filter(|edge| edge.destination_node.as_str() == id)
        .collect()
}

fn consumers<'a>(session: &'a Session, id: &str) -> Vec<&'a Edge> {
    enabled_edges(session)
        .filter(|edge| edge.source_node.as_str() == id)
        .collect()
}

/// A tool that is off and has nothing after it, fed only by Recorders. The
/// engine leaves it out and plays the route (probed: Recorder → off tool, with
/// and without a Mixer on the path), unlike the same tool hanging off a source
/// (F5) or a Recorder with an on tool or an output after it (F19).
fn off_end_after_recorder(session: &Session, node: &Node) -> bool {
    role(node.kind) == Role::Tool
        && !node.enabled
        && consumers(session, node.id.as_str()).is_empty()
        && !feeds(session, node.id.as_str()).is_empty()
        && feeds(session, node.id.as_str())
            .iter()
            .all(|edge| role(self::node(session, edge.source_node.as_str()).kind) == Role::Recorder)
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
            let incoming = feeds(session, id);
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
fn components(session: &Session, gone: &BTreeSet<String>) -> Vec<Vec<String>> {
    let remaining = |id: &str| !gone.contains(id);
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut seen = BTreeSet::new();
    for start in &session.nodes {
        let id = start.id.as_str();
        let linked = enabled_edges(session).any(|edge| {
            remaining(edge.source_node.as_str())
                && remaining(edge.destination_node.as_str())
                && (edge.source_node.as_str() == id || edge.destination_node.as_str() == id)
        });
        if !remaining(id) || !linked || seen.contains(id) {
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
                if !remaining(a) || !remaining(b) {
                    continue;
                }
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

/// Whether the node's audio can reach any sink (an enabled or turned-off one).
fn reaches_a_sink(session: &Session, id: &str, gone: &BTreeSet<String>) -> bool {
    let mut stack = vec![id.to_owned()];
    let mut seen = BTreeSet::new();
    while let Some(next) = stack.pop() {
        if !seen.insert(next.clone()) {
            continue;
        }
        for edge in consumers(session, &next) {
            let destination = edge.destination_node.as_str();
            if gone.contains(destination) {
                continue;
            }
            if is_sink(node(session, destination)) {
                return true;
            }
            stack.push(destination.to_owned());
        }
    }
    false
}

/// Everything a path's compiler would visit going forward from `start`
/// (excluded): tools, switches and sinks, through enabled connections.
fn forward(session: &Session, start: &str, gone: &BTreeSet<String>) -> BTreeSet<String> {
    let mut visited = BTreeSet::new();
    let mut stack = vec![start.to_owned()];
    while let Some(next) = stack.pop() {
        for edge in consumers(session, &next) {
            let destination = edge.destination_node.as_str();
            if gone.contains(destination) || !visited.insert(destination.to_owned()) {
                continue;
            }
            // A sink ends the walk; so does a Mixer, which starts its own region.
            if !is_sink(node(session, destination)) {
                stack.push(destination.to_owned());
            }
        }
    }
    visited
}

/// An active Mixer or switch with nothing connected to its input, and a
/// connection leaving it.
fn starts_at_unfed_convergence(session: &Session) -> bool {
    session.nodes.iter().any(|candidate| {
        matches!(role(candidate.kind), Role::Mixer | Role::InputSwitch)
            && active(candidate)
            && feeds(session, candidate.id.as_str()).is_empty()
            && !consumers(session, candidate.id.as_str()).is_empty()
    })
}

/// All the reasons the multi-path compiler may refuse `session`. Empty when it
/// should compile. A path with a Mixer or Input Switch appearing twice or more
/// goes to the general compiler, which only has the limits and switch rules.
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
    let original = session;
    let mut analysis = Analysis::default();
    let connected = enabled_edges(session).next().is_some();
    let gone = dropped(session);
    // When nothing at all would remain, the compiler keeps the session whole
    // (it must still serve the processor-only API), so it is judged as written.
    let everything_dropped = gone.len() == session.nodes.len();
    analysis.as_written = everything_dropped;
    if everything_dropped {
        // Judged as written. An unfed Mixer or switch that is off or bypassed
        // then acts as a silent source; an active one is refused (F21). The
        // paths below are still examined, so no other reason is hidden.
        if starts_at_unfed_convergence(session) {
            analysis.global.insert(Reason::StartsAtUnfedNode);
        }
    }
    let found = &mut analysis.global;
    let pruned = if everything_dropped {
        session.clone()
    } else {
        without(session, &gone)
    };
    let session = &pruned;
    let gone = BTreeSet::new();
    let groups = components(session, &gone);
    if groups.is_empty() {
        found.insert(if connected {
            Reason::NothingLeft
        } else {
            Reason::NothingConnected
        });
        return analysis;
    }
    let mut inputs = 0;
    let mut outputs = 0;
    for group in &groups {
        let mut found = BTreeSet::new();
        let in_group = |id: &str| group.iter().any(|member| member == id);
        let members: Vec<&Node> = group.iter().map(|id| node(session, id)).collect();
        let convergence: Vec<&Node> = members
            .iter()
            .copied()
            .filter(|member| matches!(role(member.kind), Role::Mixer | Role::InputSwitch))
            .collect();
        let sources = members
            .iter()
            .filter(|member| {
                feeds(session, member.id.as_str())
                    .iter()
                    .all(|edge| !in_group(edge.source_node.as_str()))
            })
            .count();
        inputs += sources;
        if members.iter().any(|member| {
            member.kind == audiorouter_domain::NodeKind::OutputSwitch
                && consumers(session, member.id.as_str()).is_empty()
        }) {
            found.insert(Reason::DanglingOutputSwitch);
        }
        let sinks = members
            .iter()
            .filter(|member| is_sink(member) && member.enabled)
            .count();
        outputs += sinks;
        if sources > MAX_PER_PATH || sinks > MAX_PER_PATH {
            found.insert(Reason::OverLimit);
        }
        if convergence.len() > 1 {
            // The general compiler: only limits (a Mixer with more than 8
            // feeds is counted below).
            for mixer in &convergence {
                if feeds(session, mixer.id.as_str()).len() > MAX_PER_PATH {
                    found.insert(Reason::OverLimit);
                }
            }
            if sinks == 0 {
                found.insert(Reason::NoEnabledOutput);
            }
            // An output that is off after the Recorder is left out, so it is
            // not "something after it" (seed 22 at scale 3).
            for recorder in members.iter().filter(|m| {
                role(m.kind) == Role::Recorder
                    && consumers(session, m.id.as_str()).iter().any(|edge| {
                        let after = node(session, edge.destination_node.as_str());
                        after.enabled || role(after.kind) != Role::Sink
                    })
            }) {
                let width = recorder.ports.iter().map(|p| p.channels).max().unwrap_or(0);
                if feeds(session, recorder.id.as_str()).iter().any(|edge| {
                    node(session, edge.source_node.as_str())
                        .ports
                        .iter()
                        .find(|port| port.name == edge.source_port)
                        .is_some_and(|port| port.channels != width)
                }) {
                    found.insert(Reason::RecorderWidthMismatch);
                }
            }
            // The general compiler takes every node nothing feeds as a source
            // and refuses one that is not an input kind. Pruning removes such
            // nodes, so this only happens when the session is judged as written.
            if everything_dropped
                && members.iter().any(|member| {
                    has_input_port(member) && feeds(session, member.id.as_str()).is_empty()
                })
            {
                found.insert(Reason::StartsAtUnfedNode);
            }
            analysis.components.push(found);
            analysis.groups.push(group.clone());
            continue;
        }
        // Only an active Mixer or switch makes the single-convergence compiler
        // start there; an inactive one is met on the way (F7).
        let active_convergence: Vec<&Node> =
            convergence.iter().copied().filter(|n| active(n)).collect();
        single_convergence(session, &members, &active_convergence, &gone, &mut found);
        analysis.components.push(found);
        analysis.groups.push(group.clone());
    }
    if inputs > MAX_PER_PATH || outputs > MAX_PER_PATH {
        analysis.global.insert(Reason::OverLimit);
    }
    // One rule for "nothing receives this audio", whatever the shape:
    // * no output or Recorder anywhere in the session: intended (I1);
    // * outputs exist and every one is off: F18;
    // * an enabled output exists, but not on this path: F6, because the
    //   unfinished path stops the complete one.
    let any_output = original
        .nodes
        .iter()
        .any(|n| matches!(role(n.kind), Role::Sink | Role::Recorder));
    let any_enabled_output = original
        .nodes
        .iter()
        .any(|n| matches!(role(n.kind), Role::Sink | Role::Recorder) && n.enabled);
    let mut nothing_receives = false;
    for component in &mut analysis.components {
        let none_here =
            component.remove(&Reason::NoOutput) | component.remove(&Reason::NoEnabledOutput);
        if none_here {
            component.insert(if !any_output {
                nothing_receives = true;
                Reason::NoOutputAlone
            } else if !any_enabled_output {
                Reason::NoEnabledOutput
            } else {
                Reason::NoOutputBesidePlayable
            });
        }
    }
    if nothing_receives {
        // Nothing can sound anywhere, so a tool that goes nowhere is no
        // separate defect.
        for component in &mut analysis.components {
            component.remove(&Reason::DanglingTool);
        }
    }
    analysis
}

/// One Mixer or Input Switch, or none: the compiler with a strict shape.
fn single_convergence(
    session: &Session,
    members: &[&Node],
    convergence: &[&Node],
    gone: &BTreeSet<String>,
    found: &mut BTreeSet<Reason>,
) {
    let mut region: BTreeSet<String> = BTreeSet::new();
    let mut visited: BTreeSet<String> = BTreeSet::new();
    let start_ids: Vec<String> = match convergence {
        [] => {
            // Direct: the one source and what follows it.
            members
                .iter()
                .filter(|member| {
                    feeds(session, member.id.as_str())
                        .iter()
                        .all(|edge| gone.contains(edge.source_node.as_str()))
                })
                .map(|member| member.id.as_str().to_owned())
                .collect()
        }
        [mixer] => vec![mixer.id.as_str().to_owned()],
        _ => unreachable!("one convergence node at most"),
    };
    if let [mixer] = convergence {
        let incoming = feeds(session, mixer.id.as_str());
        if incoming.len() > MAX_PER_PATH {
            found.insert(Reason::OverLimit);
        }
        visited.insert(mixer.id.as_str().to_owned());
        for feed in &incoming {
            // Walk up the input chain through tools with exactly one feed.
            let mut current = feed.source_node.as_str().to_owned();
            let mut chain = 0;
            let adjacent = current.clone();
            loop {
                let up = node(session, &current);
                if !visited.insert(current.clone()) {
                    found.insert(if mixer.kind == audiorouter_domain::NodeKind::Mixer {
                        Reason::SharedUpstreamMixer
                    } else {
                        Reason::SharedUpstreamSwitch
                    });
                    break;
                }
                // F28: an Output Switch in front of the Mixer is refused.
                if role(up.kind) == Role::OutputSwitch {
                    found.insert(Reason::OutputSwitchBeforeMixer);
                    // What feeds the switch is part of the same refusal, not a tap.
                    let mut above = feeds(session, &current);
                    while let Some(edge) = above.first() {
                        let upper = edge.source_node.as_str().to_owned();
                        if !visited.insert(upper.clone()) {
                            break;
                        }
                        above = feeds(session, &upper);
                    }
                    break;
                }
                if role(up.kind) != Role::Tool {
                    break;
                }
                chain += 1;
                if chain > MAX_CHAIN_TOOLS {
                    found.insert(Reason::OverLimit);
                    break;
                }
                let above = feeds(session, &current);
                match above.as_slice() {
                    [single] => current = single.source_node.as_str().to_owned(),
                    _ => break,
                }
            }
            // Taps: other consumers of the node next to the Mixer are compiled.
            for edge in consumers(session, &adjacent) {
                if edge.destination_node == mixer.id {
                    continue;
                }
                let destination = edge.destination_node.as_str();
                if gone.contains(destination) {
                    continue;
                }
                region.insert(destination.to_owned());
                region.extend(forward(session, destination, gone));
            }
        }
        region.extend(forward(session, mixer.id.as_str(), gone));
    } else {
        for start in &start_ids {
            visited.insert(start.clone());
            region.extend(forward(session, start, gone));
        }
    }
    // F23: a generated sound meets a mono plugin card before any Mixer.
    for generator in members
        .iter()
        .filter(|member| crate::graph::is_generator(member.kind))
    {
        let width = generator
            .ports
            .iter()
            .map(|port| port.channels)
            .max()
            .unwrap_or(0);
        let mut stack = vec![generator.id.as_str().to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(next) = stack.pop() {
            for edge in consumers(session, &next) {
                let destination = node(session, edge.destination_node.as_str());
                if !seen.insert(destination.id.as_str().to_owned()) {
                    continue;
                }
                match role(destination.kind) {
                    Role::Mixer | Role::InputSwitch => continue,
                    _ => {}
                }
                if role(destination.kind) == Role::Tool
                    && destination.ports.iter().any(|port| port.channels < width)
                {
                    found.insert(Reason::GeneratorIntoNarrowPlugin);
                }
                stack.push(destination.id.as_str().to_owned());
            }
        }
    }
    visited.extend(region.iter().cloned());
    let mut sink_count = 0;
    for id in &region {
        let member = node(session, id);
        match role(member.kind) {
            Role::Sink => {
                if member.enabled && member.bypass {
                    found.insert(Reason::BypassedOutput);
                }
                if member.enabled {
                    sink_count += 1;
                }
            }
            Role::Recorder => {
                if member.enabled && member.bypass {
                    found.insert(Reason::BypassedOutput);
                }
                if member.enabled {
                    sink_count += 1;
                }
                // A Recorder ends the branch: what follows it is not visited.
                if consumers(session, id).iter().any(|edge| {
                    let after = node(session, edge.destination_node.as_str());
                    // An output that is off is left out; an off tool is not,
                    // unless it ends the branch (probed).
                    (after.enabled || role(after.kind) != Role::Sink)
                        && !off_end_after_recorder(session, after)
                }) {
                    found.insert(Reason::RecorderInChain);
                }
            }
            Role::Tool => {
                if !reaches_a_sink(session, id, gone) && !off_end_after_recorder(session, member) {
                    found.insert(Reason::DanglingTool);
                }
            }
            Role::Mixer | Role::InputSwitch => {
                if !active(member) {
                    found.insert(Reason::InactiveConvergence);
                }
            }
            Role::OutputSwitch | Role::Source => {}
        }
    }
    let first_hop = if let [mixer] = convergence {
        consumers(session, mixer.id.as_str()).len()
    } else {
        start_ids
            .first()
            .map_or(0, |start| consumers(session, start).len())
    };
    let output_in_region = region
        .iter()
        .any(|id| matches!(role(node(session, id).kind), Role::Sink | Role::Recorder));
    if first_hop == 0
        || (region.is_empty() && sink_count == 0 && first_hop > 0)
        || !output_in_region
    {
        found.insert(Reason::NoOutput);
    }
    if sink_count > MAX_PER_PATH {
        found.insert(Reason::OverLimit);
    }
    // Past a limit the walk stops, so the nodes it never reached are not taps.
    if found.contains(&Reason::OverLimit) {
        return;
    }
    // Every enabled node must be visited by the walk. A node that is not
    // hangs off a visited one: the middle of an input chain (F4) or the origin
    // of one (F3).
    for member in members
        .iter()
        .filter(|member| member.enabled && !visited.contains(member.id.as_str()))
    {
        let mut up = member.id.as_str().to_owned();
        let anchor = loop {
            let Some(feed) = feeds(session, &up)
                .first()
                .map(|e| e.source_node.as_str().to_owned())
            else {
                break None;
            };
            if visited.contains(&feed) {
                break Some(feed);
            }
            up = feed;
        };
        match anchor {
            // What follows a Recorder is F19, already found above.
            Some(anchor) if role(node(session, &anchor).kind) == Role::Recorder => {}
            Some(anchor) if role(node(session, &anchor).kind) == Role::Tool => {
                found.insert(Reason::TapFromChain);
            }
            Some(anchor) if role(node(session, &anchor).kind) == Role::Source => {
                found.insert(Reason::TapFromOrigin);
            }
            // An origin that feeds the chain from outside it, such as the input
            // of an Output Switch one side of which goes into the Mixer.
            None if role(node(session, &up).kind) == Role::Source => {
                found.insert(Reason::TapFromOrigin);
            }
            // Any other shape has no name, so a refusal that depends on it is
            // unexplained and fails the matrix until someone names it.
            _ => {}
        }
    }
}

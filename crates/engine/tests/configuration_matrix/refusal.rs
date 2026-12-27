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
    /// F32: an Output Switch narrower than the Mixer it feeds, on a route that
    /// compiles (a Recorder in front of the switch, or a source shared with
    /// another feed of the Mixer). The route starts and then fails while
    /// processing (`Mixer(Block(ShapeMismatch))`); probed with a stereo and a
    /// mono source (seed 0x0a0d10fe, scale 10).
    NarrowSwitchBeforeMixer,
    /// F34: nothing in the session can sound, and a mono Output Switch that
    /// nothing feeds has a connection leaving it. Judged as written, the switch
    /// is a silent stereo source, and the route fails while processing.
    UnfedNarrowSwitch,
    /// F27: an Output Switch with nothing connected to either side, on a path
    /// that has other work to do.
    DanglingOutputSwitch,
    /// F37: with one Mixer or none, a linear run of tools holds two Plugin
    /// cards of different widths (`harmonize_chain_widths` sizes a run by its
    /// first plugin, then the other plugin's worker no longer fits).
    MixedWidthPlugins,
    /// F36: a Mixer input chain of two or more tools whose first tool has
    /// another width than its last, and a tool in it other than the last also
    /// feeds something that is off (a tap the compiler drops). The off branch
    /// stops `harmonize_chain_widths` from unifying the chain, then
    /// `compile_path_entry` refuses the entry matrix.
    MixedWidthChainCutByOffTap,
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
    let recorders: Vec<&Edge> = feeds(session, node.id.as_str());
    // Where nothing would remain after pruning, the compiler keeps everything
    // as written, and an off end beside another branch of its Recorder is an
    // ordinary dangling node again (probed, seeds 13 and 20261231: an unfed
    // Recorder with an output and an off tool, or an off Output Switch, on two
    // branches). With one branch the route still plays (layer i, shard 2).
    let as_written = dropped(session).len() == session.nodes.len();
    let split = recorders
        .iter()
        .any(|edge| consumers(session, edge.source_node.as_str()).len() >= 2);
    !(as_written && split)
        && matches!(role(node.kind), Role::Tool | Role::OutputSwitch)
        && !node.enabled
        && consumers(session, node.id.as_str()).is_empty()
        && !recorders.is_empty()
        && recorders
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

/// F37: a run of tools (each with one feed and one connection on, as the
/// compiler's `harmonize_chain_widths` reads it) that holds two Plugin cards
/// of different input widths. Probed (seed 0xc0ffee): plugin 2 then plugin 1
/// is refused with a mic or loopback in front, through a Gain, with a Mixer
/// before or after, even with the second plugin off or bypassed; a tap between
/// them splits the run and the route plays; with two Mixers it plays too.
fn mixed_width_plugin_run(session: &Session, members: &[&Node]) -> bool {
    let in_chain = |node: &Node| role(node.kind) == Role::Tool;
    let width = |node: &Node| {
        node.ports
            .iter()
            .find(|port| port.direction == PortDirection::Input)
            .map(|port| port.channels)
    };
    members
        .iter()
        .copied()
        .filter(|n| in_chain(n))
        .any(|start| {
            let into = feeds(session, start.id.as_str());
            let continues = into.len() == 1 && {
                let upstream = node(session, into[0].source_node.as_str());
                in_chain(upstream) && consumers(session, upstream.id.as_str()).len() == 1
            };
            if continues {
                return false;
            }
            let mut run = vec![start];
            while let [edge] = consumers(session, run[run.len() - 1].id.as_str()).as_slice() {
                let next = node(session, edge.destination_node.as_str());
                if !in_chain(next)
                    || feeds(session, next.id.as_str()).len() != 1
                    || run.iter().any(|member| member.id == next.id)
                {
                    break;
                }
                run.push(next);
            }
            let mut plugin_widths = run
                .iter()
                .filter(|member| member.kind == audiorouter_domain::NodeKind::Plugin)
                .map(|member| width(member));
            let first = plugin_widths.next().flatten();
            plugin_widths.any(|other| other != first)
        })
}

/// Whether an input chain of `mixer` is a run of tools of two widths with an
/// off branch hanging from one of them (F36). `chain[0]` is the tool next to
/// the Mixer; the run is cut where a tool has a second connection.
fn width_chain_cut_by_off_tap(session: &Session, mixer: &Node) -> bool {
    feeds(session, mixer.id.as_str()).iter().any(|feed| {
        let mut chain: Vec<&Node> = Vec::new();
        let mut current = node(session, feed.source_node.as_str());
        while role(current.kind) == Role::Tool && !chain.iter().any(|seen| seen.id == current.id) {
            chain.push(current);
            match feeds(session, current.id.as_str()).as_slice() {
                [one] => current = node(session, one.source_node.as_str()),
                _ => break,
            }
        }
        let width = |node: &Node, direction: PortDirection| {
            node.ports
                .iter()
                .find(|port| port.direction == direction)
                .map(|port| port.channels)
        };
        let [last, .., first] = chain.as_slice() else {
            return false;
        };
        let cut = chain[1..].iter().any(|member| {
            let others: Vec<&Edge> = consumers(session, member.id.as_str())
                .into_iter()
                .filter(|edge| {
                    // The edge that continues the chain toward the Mixer.
                    !chain.iter().any(|next| next.id == edge.destination_node)
                })
                .collect();
            !others.is_empty()
                && others
                    .iter()
                    .all(|edge| dead_end(session, node(session, edge.destination_node.as_str())))
        });
        cut && width(first, PortDirection::Input) != width(last, PortDirection::Output)
    })
}

/// An active Mixer or switch with nothing connected to its input, and a
/// connection leaving it.
///
/// Also an Output Switch nothing feeds with a connection leaving its **b**
/// side to something that can be heard (probed: side a plays silence, side b
/// is refused, on, off or bypassed; seed 55; side b into an output that is off
/// plays, seed 65537).
///
/// Not an unfed Recorder: with two or more branches it plays as well (probed
/// with 1 to 3 outputs, on, off, bypassed, mono and stereo, seeds 20261231
/// and 13; the refusal seed 13 showed was an off tool left dangling beside it,
/// see `off_end_after_recorder`).
fn starts_at_unfed_convergence(session: &Session) -> bool {
    session.nodes.iter().any(|candidate| {
        let unfed = feeds(session, candidate.id.as_str()).is_empty();
        let mixer_or_switch = matches!(role(candidate.kind), Role::Mixer | Role::InputSwitch)
            && active(candidate)
            && unfed
            && !consumers(session, candidate.id.as_str()).is_empty();
        let output_switch_b = role(candidate.kind) == Role::OutputSwitch
            && unfed
            && consumers(session, candidate.id.as_str())
                .iter()
                .any(|edge| {
                    edge.source_port == "b"
                        && !dead_end(session, node(session, edge.destination_node.as_str()))
                });
        mixer_or_switch || output_switch_b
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
        let width = |node: &Node| {
            node.ports
                .iter()
                .map(|port| port.channels)
                .max()
                .unwrap_or(0)
        };
        // The silent stand-in of an unfed Output Switch is stereo: a mono one
        // fails every block whatever it feeds (probed with 1 and 2 channel
        // outputs and a virtual capture sink, seeds 645974 and 741002; a stereo
        // switch plays into either).
        if session.nodes.iter().any(|switch| {
            role(switch.kind) == Role::OutputSwitch
                && feeds(session, switch.id.as_str()).is_empty()
                && !consumers(session, switch.id.as_str()).is_empty()
                && width(switch) < 2
        }) {
            analysis.global.insert(Reason::UnfedNarrowSwitch);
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
                // An Output Switch that is off plays when a Mixer carries the
                // route (probed); beside a direct route, or bypassed, it does not.
                && (!off_end_after_recorder(session, member) || convergence.len() > 1)
                && (member.enabled
                    || everything_dropped
                    // The general compiler refuses it beside any Mixer (probed).
                    || convergence.len() > 1
                    || !members
                        .iter()
                        .any(|other| matches!(role(other.kind), Role::Mixer | Role::InputSwitch)))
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
        if mixed_width_plugin_run(session, &members) {
            found.insert(Reason::MixedWidthPlugins);
        }
        // F7 also when the off Mixer or switch is not in the region the walk
        // visits, because a Recorder ends the walk before it (seed 40006: two
        // mics, each through a Recorder, into one Mixer that is off). With no
        // active Mixer or switch the compiler takes the path as direct, which
        // needs exactly one source (the `PathConvergence::Direct` arm of
        // `compile_native_paths_with_plugins_and_audio`, lib.rs ~8731).
        if !convergence.is_empty()
            && active_convergence.is_empty()
            && members
                .iter()
                .filter(|member| feeds(session, member.id.as_str()).is_empty())
                .count()
                != 1
        {
            found.insert(Reason::InactiveConvergence);
        }
        single_convergence(session, &members, &active_convergence, &gone, &mut found);
        // Seed 0x0a0d10fe and 630136: an Output Switch narrower than the Mixer
        // it feeds, on a route that compiles (a shared source, or a session
        // kept as written because nothing in it can sound), fails every block.
        if let [mixer] = active_convergence.as_slice().iter().as_slice() {
            for edge in feeds(session, mixer.id.as_str()) {
                let switch = node(session, edge.source_node.as_str());
                let after_recorder = feeds(session, switch.id.as_str()).iter().any(|feed| {
                    role(node(session, feed.source_node.as_str()).kind) == Role::Recorder
                });
                if role(switch.kind) == Role::OutputSwitch
                    && !after_recorder
                    && ![
                        Reason::SharedUpstreamMixer,
                        Reason::SharedUpstreamSwitch,
                        Reason::OutputSwitchBeforeMixer,
                        Reason::TapFromOrigin,
                        Reason::TapFromChain,
                        Reason::RecorderInChain,
                    ]
                    .iter()
                    .any(|reason| found.contains(reason))
                    && switch.ports.iter().map(|port| port.channels).max()
                        < mixer.ports.iter().map(|port| port.channels).max()
                {
                    found.insert(Reason::NarrowSwitchBeforeMixer);
                }
            }
        }
        // A Recorder in front of an Output Switch that feeds the Mixer: the
        // engine compiles the route (probed in both widths, seed 55), so F2,
        // F19 and F28 do not apply to it; a narrow switch fails later (F32).
        // Probed: with the switch as the Mixer's only feed the route is refused.
        if let [mixer] = active_convergence.as_slice().iter().as_slice() {
            if feeds(session, mixer.id.as_str()).len() < 2 {
                analysis.components.push(found);
                analysis.groups.push(group.clone());
                continue;
            }
            for edge in feeds(session, mixer.id.as_str()) {
                let switch = node(session, edge.source_node.as_str());
                let recorder = feeds(session, switch.id.as_str())
                    .into_iter()
                    .map(|feed| node(session, feed.source_node.as_str()))
                    .find(|feed| role(feed.kind) == Role::Recorder);
                if role(switch.kind) == Role::OutputSwitch {
                    // (Not when the Recorder also feeds the Mixer itself: that
                    // is a shared source again, refused; probed in layer i.)
                    // Nor when it feeds anything besides the switch (probed).
                    if let Some(recorder) = recorder.filter(|recorder| {
                        consumers(session, recorder.id.as_str()).len() == 1
                            && !feeds(session, mixer.id.as_str())
                                .iter()
                                .any(|other| other.source_node == recorder.id)
                    }) {
                        for reason in [
                            Reason::SharedUpstreamMixer,
                            Reason::RecorderInChain,
                            Reason::OutputSwitchBeforeMixer,
                        ] {
                            found.remove(&reason);
                        }
                        let width = |node: &Node| {
                            node.ports
                                .iter()
                                .map(|port| port.channels)
                                .max()
                                .unwrap_or(0)
                        };
                        if width(switch) < width(recorder) {
                            found.insert(Reason::NarrowSwitchBeforeMixer);
                        }
                    }
                }
            }
        }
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
    // Judged as written (an off source, or nothing fed): the engine plays an
    // Output Switch in front of a Mixer when the switch is fed by an input
    // directly (probed with an off source). It is still refused when it is
    // off, fed through a tool or Recorder, or bypassed with side b connected
    // (layer i).
    if analysis.as_written {
        for (component, group) in analysis.components.iter_mut().zip(&analysis.groups) {
            let refused_anyway = group.iter().any(|id| {
                let member = node(original, id);
                let into_a_mixer = consumers(original, id).iter().any(|edge| {
                    node(original, edge.destination_node.as_str()).kind
                        == audiorouter_domain::NodeKind::Mixer
                });
                role(member.kind) == Role::OutputSwitch
                    // An off switch beside a Mixer is refused; one before an
                    // Input Switch plays (probed once, layer i).
                    && into_a_mixer
                    && (!member.enabled
                        // A bypassed switch whose side b is connected too is
                        // refused (probed once, layer i); one side plays.
                        || (member.bypass
                            && consumers(original, id)
                                .iter()
                                .any(|edge| edge.source_port == "b"))
                        || (!member.bypass
                            && feeds(original, id).iter().any(|edge| {
                                role(node(original, edge.source_node.as_str()).kind)
                                    != Role::Source
                            })))
            });
            if !refused_anyway {
                component.remove(&Reason::OutputSwitchBeforeMixer);
            }
            // A switch that plays here (F28 removed) and is narrower than its
            // Mixer fails every block, as it does on a route with a shared
            // source (F32; seed 630136: off source, mono switch, stereo Mixer).
            let blocked = [
                Reason::SharedUpstreamMixer,
                Reason::SharedUpstreamSwitch,
                Reason::OutputSwitchBeforeMixer,
                Reason::TapFromOrigin,
                Reason::TapFromChain,
                Reason::RecorderInChain,
            ];
            if blocked.iter().any(|reason| component.contains(reason)) {
                continue;
            }
            let width = |node: &Node| node.ports.iter().map(|port| port.channels).max();
            // Only on a path with one Mixer or switch: with two or more the
            // general compiler plays a narrow switch (seed 0x0a0d10fe, scale
            // 10, case 2634).
            let convergence_nodes = group
                .iter()
                .filter(|id| {
                    matches!(
                        role(node(original, id).kind),
                        Role::Mixer | Role::InputSwitch
                    )
                })
                .count();
            let narrow = convergence_nodes == 1
                && group.iter().any(|id| {
                    let mixer = node(original, id);
                    role(mixer.kind) == Role::Mixer
                        && active(mixer)
                        && feeds(original, id).iter().any(|edge| {
                            let switch = node(original, edge.source_node.as_str());
                            role(switch.kind) == Role::OutputSwitch
                                && !feeds(original, switch.id.as_str()).iter().any(|feed| {
                                    role(node(original, feed.source_node.as_str()).kind)
                                        == Role::Recorder
                                })
                                && width(switch) < width(mixer)
                        })
                });
            if narrow {
                component.insert(Reason::NarrowSwitchBeforeMixer);
            }
        }
    }
    analysis
}

/// `start` and the nodes above it, walking up through tools with one feed.
fn upward_nodes(session: &Session, start: &str) -> BTreeSet<String> {
    let mut nodes = BTreeSet::new();
    let mut current = start.to_owned();
    loop {
        nodes.insert(current.clone());
        let up = node(session, &current);
        if role(up.kind) != Role::Tool {
            return nodes;
        }
        match feeds(session, &current).as_slice() {
            [single] => current = single.source_node.as_str().to_owned(),
            _ => return nodes,
        }
    }
}

/// The Recorders a Mixer's inputs tap: from the node next to the Mixer on each
/// input, forward through tools to the first Recorder (a Recorder ends the walk).
fn tapped_recorders(session: &Session, mixer: &Node) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for feed in feeds(session, mixer.id.as_str()) {
        let adjacent = feed.source_node.as_str();
        let mut stack: Vec<String> = consumers(session, adjacent)
            .iter()
            .filter(|edge| edge.destination_node != mixer.id)
            .map(|edge| edge.destination_node.as_str().to_owned())
            .collect();
        let mut seen = BTreeSet::new();
        while let Some(next) = stack.pop() {
            if !seen.insert(next.clone()) {
                continue;
            }
            match role(node(session, &next).kind) {
                Role::Recorder => {
                    found.insert(next);
                }
                Role::Tool | Role::OutputSwitch => stack.extend(
                    consumers(session, &next)
                        .iter()
                        .map(|edge| edge.destination_node.as_str().to_owned()),
                ),
                _ => {}
            }
        }
    }
    found
}

/// The node an input chain of a Mixer stops at: `start`, or the first node
/// above it that is not a tool with exactly one feed.
fn walk_end(session: &Session, start: &str) -> String {
    let mut current = start.to_owned();
    let mut seen = BTreeSet::new();
    while seen.insert(current.clone()) && role(node(session, &current).kind) == Role::Tool {
        match feeds(session, &current).as_slice() {
            [single] => current = single.source_node.as_str().to_owned(),
            _ => break,
        }
    }
    current
}

/// Every node that feeds `id`, directly or not.
fn ancestors(session: &Session, id: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut stack = vec![id.to_owned()];
    while let Some(next) = stack.pop() {
        for edge in feeds(session, &next) {
            let source = edge.source_node.as_str().to_owned();
            if found.insert(source.clone()) {
                stack.push(source);
            }
        }
    }
    found
}

/// Whether `start` reaches the Mixer or Input Switch through tools and
/// Recorders only, so that it is part of one of the Mixer's own input chains.
fn leads_to_the_mixer(session: &Session, start: &Node, convergence: &[&Node]) -> bool {
    let [mixer] = convergence else {
        return false;
    };
    let mut stack = vec![start.id.as_str().to_owned()];
    let mut seen = BTreeSet::new();
    while let Some(next) = stack.pop() {
        if next == mixer.id.as_str() {
            return true;
        }
        if !seen.insert(next.clone()) {
            continue;
        }
        if !matches!(role(node(session, &next).kind), Role::Tool | Role::Recorder) {
            continue;
        }
        for edge in consumers(session, &next) {
            stack.push(edge.destination_node.as_str().to_owned());
        }
    }
    false
}

/// A node that nothing after it can hear: it is off and everything it feeds is
/// off the same way (probed: a Recorder followed only by such nodes plays).
fn dead_end(session: &Session, node: &Node) -> bool {
    !node.enabled
        && consumers(session, node.id.as_str())
            .iter()
            .all(|edge| dead_end(session, self::node(session, edge.destination_node.as_str())))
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
        if width_chain_cut_by_off_tap(session, mixer) {
            found.insert(Reason::MixedWidthChainCutByOffTap);
        }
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
                    // The engine takes the switch for an input of its own and
                    // refuses the route only when what feeds the switch is not
                    // covered some other way. When another input of the Mixer
                    // walks up to every node above the switch, it plays, and
                    // the switch carries nothing (W6, lib.rs `compile_path_entry`).
                    let others: BTreeSet<String> = incoming
                        .iter()
                        .filter(|other| other.source_node != feed.source_node)
                        .flat_map(|other| upward_nodes(session, other.source_node.as_str()))
                        .collect();
                    let above = ancestors(session, &current);
                    // A tap of the node next to another feed (a switch that
                    // shares its source with a Mixer feed) is refused (probed).
                    let tapped = feeds(session, &current).iter().any(|edge| {
                        incoming
                            .iter()
                            .any(|other| other.source_node == edge.source_node)
                    });
                    if tapped {
                        found.insert(if mixer.kind == audiorouter_domain::NodeKind::Mixer {
                            Reason::SharedUpstreamMixer
                        } else {
                            Reason::SharedUpstreamSwitch
                        });
                    } else if !above.is_empty() && above.iter().all(|id| others.contains(id)) {
                        break;
                    }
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
        // Only a generator with a single connection takes the direct path
        // (`compile_direct_entry`, lib.rs `[edge] if !generator`); with a
        // second output beside it the route plays (probed with every
        // generator and tool, seed 33).
        // A second connection that goes only to something off does not count:
        // the compiler leaves that branch out first (seed 99999: an off
        // SpeechDenoise beside a mono Gain still refused).
        // Not when the session is kept as written (nothing in it can sound):
        // then nothing is left out and an off branch counts (seed 527189).
        let as_written = dropped(session).len() == session.nodes.len();
        let all = consumers(session, generator.id.as_str());
        let live: Vec<&Edge> = all
            .iter()
            .copied()
            .filter(|edge| {
                as_written || !dead_end(session, node(session, edge.destination_node.as_str()))
            })
            .collect();
        // Every branch dead (an AudioFile into an off Gain into an off output,
        // seed 527189): nothing is left to prune toward, and the route is
        // refused as it is when the branches are live.
        let live = if live.is_empty() { all } else { live };
        if live.len() != 1 {
            continue;
        }
        // Only the first tool after the generator is affected (probed, seed
        // 4242: a stereo Gain then a mono Gain plays).
        for edge in &live {
            let destination = node(session, edge.destination_node.as_str());
            if role(destination.kind) == Role::Tool
                && destination.ports.iter().any(|port| port.channels < width)
            {
                found.insert(Reason::GeneratorIntoNarrowPlugin);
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
                // What leads to the Mixer is the Mixer's own input, which the
                // engine takes for a capture input (W6), not a Recorder in the
                // chain; nodes that nothing can hear do not count (probed).
                let after_nodes: Vec<&Node> = consumers(session, id)
                    .iter()
                    .map(|edge| node(session, edge.destination_node.as_str()))
                    .collect();
                // Probed in layer i: a Recorder that leads to the Mixer plays,
                // unless it is on and the Mixer is its very next node.
                // A Recorder met here is a tap of a node next to the Mixer; if the
                // walk of a Mixer input also ends at it, it is refused (probed).
                // (The engine's own walk: up through tools with one feed.)
                let ends_a_feed = convergence.iter().any(|mixer| {
                    feeds(session, mixer.id.as_str())
                        .iter()
                        .any(|edge| walk_end(session, edge.source_node.as_str()) == id.as_str())
                        && tapped_recorders(session, mixer).contains(id.as_str())
                });
                let next_is_the_mixer = member.enabled && ends_a_feed;
                if (next_is_the_mixer
                    || !after_nodes
                        .iter()
                        .any(|after| leads_to_the_mixer(session, after, convergence)))
                    && after_nodes.iter().any(|after| !dead_end(session, after))
                {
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
            // An off Output Switch with nothing after it plays when it is not
            // compiled (a tap from further up the chain); inside the compiled
            // region, next to the Mixer's feed, it is refused (probed, F27).
            Role::OutputSwitch => {
                if !member.enabled
                    && consumers(session, id).is_empty()
                    && !off_end_after_recorder(session, member)
                {
                    found.insert(Reason::DanglingOutputSwitch);
                }
            }
            Role::Source => {}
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

//! GRAPH-10 latency alignment, planned from the session before anything is
//! built (WP4 stage 4b). Control thread only.
//!
//! Every node adds a latency to the sound that passes through it. At a Mixer or
//! Input Switch the feeds that carry the same source (the same microphone, dry
//! on one feed and through a Limiter on another) must arrive together or the
//! sum is a comb filter or an echo, so the earlier ones are delayed by a fixed,
//! preallocated amount. Feeds that carry nothing in common are left alone: a
//! game must not wait for an unrelated voice chain (the open question in the
//! plan is whether GRAPH-10 means every feed; [`DEFAULT_ALIGNMENT_RULE`] and
//! [`feeds_pair_up`] are the one place that answers it).
//!
//! The plan tracks, for each node, when the sound of each source arrives
//! (`Arrival`, in frames). A deliberate Delay and Time Shift add nothing to it
//! (DSP-05, Q3): the user asked for that delay. An off or bypassed tool adds
//! nothing either (Q4).
use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Session};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::{GraphCompileError, INTERNAL_SAMPLE_RATE_HZ, MAX_EXTRA_COMPENSATION_MS};

/// The most frames of compensation one feed may be given: 250 ms (GRAPH-10).
pub const MAX_ALIGNMENT_FRAMES: usize =
    (INTERNAL_SAMPLE_RATE_HZ as usize * MAX_EXTRA_COMPENSATION_MS as usize).div_ceil(1_000);

/// What the compiler knows about a node that its saved settings do not say.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AlignmentFacts {
    /// The latency a loaded plugin worker reports.
    pub plugin_latency_samples: u32,
    /// Whether the impulse response a FIR Filter names is loaded.
    pub media_loaded: bool,
}

/// The latency, in samples at the internal rate, that alignment counts for
/// `node`: where the sound of the tool really arrives, measured alone by the
/// matrix (layer g compares every tool with this function). Every kind is
/// listed, with no catch-all, so a new tool must say what it adds.
///
/// * Off or bypassed: 0 (Q4).
/// * Delay and Time Shift: 0, the delay is deliberate (Q3, DSP-05). The
///   domain's figure for a Delay includes `delayMs`; that is for route
///   inspection and is never compensated.
/// * FIR Filter: its block length, but only with its impulse response loaded;
///   without one it passes the audio through.
/// * Plugin: what its worker reports now. The figure is read when the graph is
///   compiled, so a plugin whose latency changes needs a new compile (see
///   `RealtimePluginProcessor::latency_samples`).
pub fn alignment_latency_samples(node: &Node, facts: AlignmentFacts) -> u32 {
    if !node.enabled || node.bypass {
        return 0;
    }
    match node.kind {
        NodeKind::Pitch
        | NodeKind::Limiter
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::SpectralGate
        | NodeKind::FunVoiceChanger => audiorouter_domain::node_latency_samples(node),
        NodeKind::FirFilter => {
            if facts.media_loaded {
                audiorouter_domain::node_latency_samples(node)
            } else {
                0
            }
        }
        NodeKind::Plugin => facts.plugin_latency_samples,
        NodeKind::Delay
        | NodeKind::TimeShift
        | NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::TestSignal
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::GraphicEq
        | NodeKind::Recorder
        | NodeKind::AudioFile
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Duck
        | NodeKind::Soundboard
        | NodeKind::Instrument => 0,
    }
}

/// Which feeds of a Mixer are aligned with each other.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AlignmentRule {
    /// Feeds that carry the same source (transitively) arrive together.
    SharedSource,
    /// GRAPH-10 read literally: every feed of a Mixer arrives together.
    EveryFeed,
}

/// The rule the product uses. The open question (plan, WP4 4b): the literal
/// rule is `AlignmentRule::EveryFeed`; changing this one line selects it.
pub const DEFAULT_ALIGNMENT_RULE: AlignmentRule = AlignmentRule::SharedSource;

/// How two feeds of one convergence are tied together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pairing {
    /// Not aligned with each other.
    Apart,
    /// Each source they share arrives together.
    SharedSources,
    /// Their latest sounds arrive together.
    Latest,
}

/// The one place that decides which feeds of a Mixer or Input Switch are
/// aligned. An Input Switch always aligns its two feeds: its output has one
/// latency, so choosing a side never moves the sound and the crossfade is clean.
fn feeds_pair_up(
    rule: AlignmentRule,
    convergence: NodeKind,
    first: &Arrival,
    second: &Arrival,
) -> Pairing {
    if convergence == NodeKind::InputSwitch || rule == AlignmentRule::EveryFeed {
        return Pairing::Latest;
    }
    if first.keys().any(|source| second.contains_key(source)) {
        Pairing::SharedSources
    } else {
        Pairing::Apart
    }
}

/// When the sound of each source arrives at a node's output, in frames.
type Arrival = BTreeMap<String, i64>;

/// What one feed of a Mixer or Input Switch gets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FeedPlan {
    /// Frames the feed is delayed by.
    pub delay_frames: usize,
    /// The feed is aligned with another one, so it keeps a delay line (a live
    /// edit can start delaying it without a gap) even while its delay is 0.
    pub keeps_ring: bool,
    /// The sources that are audible on this feed (on, not bypassed, reaching
    /// it through a connection that is not silenced): history may be carried
    /// across a live replacement only if none of them went silent.
    pub audible_sources: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct AlignmentPlan {
    /// By the ID of the edge that carries the feed.
    pub feeds: HashMap<EntityId, FeedPlan>,
}

enum PlanError {
    /// The feeds of this convergence cannot be aligned by one delay each.
    Inconsistent(EntityId),
    Refused(GraphCompileError),
}

/// Plans the compensation of every Mixer and Input Switch of `session`.
///
/// When one delay per feed cannot align every shared source (two sources that
/// are early on one feed and late on the other, meeting again downstream),
/// the Mixers upstream of that convergence are aligned literally, every feed
/// together, which makes each of their outputs one arrival; that always
/// solves it. The choice is deterministic: all upstream Mixers, in one step.
pub(crate) fn plan_alignment(
    session: &Session,
    rule: AlignmentRule,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> Result<AlignmentPlan, GraphCompileError> {
    let mut literal: HashSet<EntityId> = HashSet::new();
    loop {
        match plan_with(session, rule, &literal, facts_of) {
            Ok(plan) => return Ok(plan),
            Err(PlanError::Refused(error)) => return Err(error),
            Err(PlanError::Inconsistent(at)) => {
                let before = literal.len();
                literal.extend(convergences_upstream_of(session, &at));
                literal.insert(at.clone());
                if literal.len() == before {
                    return Err(GraphCompileError::UnsupportedPath(format!(
                        "the inputs of {} cannot be lined up",
                        name_of(session, &at)
                    )));
                }
            }
        }
    }
}

fn name_of(session: &Session, id: &EntityId) -> String {
    session
        .nodes
        .iter()
        .find(|node| node.id == *id)
        .map_or_else(|| id.as_str().to_owned(), |node| node.name.clone())
}

fn is_convergence(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Mixer | NodeKind::InputSwitch)
}

fn feeds_of<'a>(session: &'a Session, id: &EntityId) -> Vec<&'a Edge> {
    session
        .edges
        .iter()
        .filter(|edge| {
            edge.enabled && edge.destination_node == *id && edge.destination_port != "sidechain"
        })
        .collect()
}

/// Every Mixer or Input Switch that sound reaches `id` through.
fn convergences_upstream_of(session: &Session, id: &EntityId) -> Vec<EntityId> {
    let mut seen: HashSet<EntityId> = HashSet::new();
    let mut found = Vec::new();
    let mut stack = vec![id.clone()];
    while let Some(next) = stack.pop() {
        for edge in feeds_of(session, &next) {
            if seen.insert(edge.source_node.clone()) {
                if session
                    .nodes
                    .iter()
                    .any(|node| node.id == edge.source_node && is_convergence(node.kind))
                {
                    found.push(edge.source_node.clone());
                }
                stack.push(edge.source_node.clone());
            }
        }
    }
    found.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    found
}

fn plan_with(
    session: &Session,
    rule: AlignmentRule,
    literal: &HashSet<EntityId>,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> Result<AlignmentPlan, PlanError> {
    let mut arrivals: HashMap<EntityId, Arrival> = HashMap::new();
    let mut audible: HashMap<EntityId, BTreeSet<String>> = HashMap::new();
    let mut plan = AlignmentPlan::default();
    let mut pending: Vec<&Node> = session.nodes.iter().collect();
    while !pending.is_empty() {
        let Some(position) = pending.iter().position(|node| {
            feeds_of(session, &node.id)
                .iter()
                .all(|edge| arrivals.contains_key(&edge.source_node))
        }) else {
            // A cycle cannot be validated; the compiler refuses it on its own.
            return Err(PlanError::Refused(GraphCompileError::UnsupportedTopology));
        };
        let node = pending.remove(position);
        let feeds = feeds_of(session, &node.id);
        let silenced = |edge: &Edge| edge.matrix.iter().all(|value| *value == 0.0);
        let feed_audible = |edge: &Edge| -> BTreeSet<String> {
            if silenced(edge) {
                BTreeSet::new()
            } else {
                audible.get(&edge.source_node).cloned().unwrap_or_default()
            }
        };
        if feeds.is_empty() {
            arrivals.insert(
                node.id.clone(),
                Arrival::from([(node.id.as_str().to_owned(), 0)]),
            );
            audible.insert(
                node.id.clone(),
                if node.enabled && !node.bypass {
                    BTreeSet::from([node.id.as_str().to_owned()])
                } else {
                    BTreeSet::new()
                },
            );
            continue;
        }
        if !is_convergence(node.kind) {
            let mut arrival = arrivals[&feeds[0].source_node].clone();
            let added = i64::from(alignment_latency_samples(node, facts_of(node)));
            for frames in arrival.values_mut() {
                *frames += added;
            }
            arrivals.insert(node.id.clone(), arrival);
            audible.insert(node.id.clone(), feed_audible(feeds[0]));
            continue;
        }
        let feed_arrivals: Vec<&Arrival> = feeds
            .iter()
            .map(|edge| &arrivals[&edge.source_node])
            .collect();
        let delays = solve(
            node,
            if literal.contains(&node.id) {
                AlignmentRule::EveryFeed
            } else {
                rule
            },
            &feed_arrivals,
            session,
        )?;
        let mut out = Arrival::new();
        for ((arrival, delay), edge) in feed_arrivals.iter().zip(&delays).zip(&feeds) {
            for (source, frames) in *arrival {
                let at = out.entry(source.clone()).or_insert(i64::MIN);
                *at = (*at).max(frames + delay.frames as i64);
            }
            plan.feeds.insert(
                edge.id.clone(),
                FeedPlan {
                    delay_frames: delay.frames,
                    keeps_ring: delay.paired,
                    audible_sources: feed_audible(edge).into_iter().collect(),
                },
            );
        }
        arrivals.insert(node.id.clone(), out);
        audible.insert(
            node.id.clone(),
            if node.enabled && !node.bypass {
                feeds.iter().flat_map(|edge| feed_audible(edge)).collect()
            } else {
                BTreeSet::new()
            },
        );
    }
    Ok(plan)
}

struct FeedDelaySolution {
    frames: usize,
    /// Tied to at least one other feed.
    paired: bool,
}

/// The delay of every feed of one convergence, or why none exists.
fn solve(
    node: &Node,
    rule: AlignmentRule,
    feeds: &[&Arrival],
    session: &Session,
) -> Result<Vec<FeedDelaySolution>, PlanError> {
    // `delay[j] - delay[i] == difference` for each (i, j, difference).
    let mut constraints: Vec<(usize, usize, i64)> = Vec::new();
    let mut paired = vec![false; feeds.len()];
    let latest = |arrival: &Arrival| arrival.values().copied().max().unwrap_or(0);
    for i in 0..feeds.len() {
        for j in i + 1..feeds.len() {
            match feeds_pair_up(rule, node.kind, feeds[i], feeds[j]) {
                Pairing::Apart => {}
                Pairing::SharedSources => {
                    paired[i] = true;
                    paired[j] = true;
                    for (source, first) in feeds[i] {
                        if let Some(second) = feeds[j].get(source) {
                            constraints.push((i, j, first - second));
                        }
                    }
                }
                Pairing::Latest => {
                    paired[i] = true;
                    paired[j] = true;
                    constraints.push((i, j, latest(feeds[i]) - latest(feeds[j])));
                }
            }
        }
    }
    // Potentials by search over each tied group, then a check of every
    // constraint (a cycle that does not add up has no solution).
    let mut potential: Vec<Option<i64>> = vec![None; feeds.len()];
    let mut group: Vec<usize> = vec![usize::MAX; feeds.len()];
    let mut groups = 0;
    for start in 0..feeds.len() {
        if potential[start].is_some() {
            continue;
        }
        potential[start] = Some(0);
        group[start] = groups;
        let mut stack = vec![start];
        while let Some(at) = stack.pop() {
            let here = potential[at].expect("set before it is pushed");
            for &(i, j, difference) in &constraints {
                let (other, value) = if i == at {
                    (j, here + difference)
                } else if j == at {
                    (i, here - difference)
                } else {
                    continue;
                };
                if potential[other].is_none() {
                    potential[other] = Some(value);
                    group[other] = groups;
                    stack.push(other);
                }
            }
        }
        groups += 1;
    }
    for &(i, j, difference) in &constraints {
        if potential[j].unwrap_or(0) - potential[i].unwrap_or(0) != difference {
            return Err(PlanError::Inconsistent(node.id.clone()));
        }
    }
    let mut solutions = Vec::with_capacity(feeds.len());
    for feed in 0..feeds.len() {
        let floor = (0..feeds.len())
            .filter(|other| group[*other] == group[feed])
            .filter_map(|other| potential[other])
            .min()
            .unwrap_or(0);
        let frames = (potential[feed].unwrap_or(0) - floor) as usize;
        if frames > MAX_ALIGNMENT_FRAMES {
            return Err(PlanError::Refused(GraphCompileError::UnsupportedPath(
                format!(
                    "{} would need {} ms of delay to line up its inputs; the most is {} ms",
                    name_of(session, &node.id),
                    (frames * 1_000).div_ceil(INTERNAL_SAMPLE_RATE_HZ as usize),
                    MAX_EXTRA_COMPENSATION_MS
                ),
            )));
        }
        solutions.push(FeedDelaySolution {
            frames,
            paired: paired[feed],
        });
    }
    Ok(solutions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_domain::{Port, PortDirection};

    fn node(id: &str, kind: NodeKind) -> Node {
        let ports: Vec<(&str, PortDirection)> = match kind {
            NodeKind::PhysicalInput | NodeKind::ApplicationCapture => {
                vec![("out", PortDirection::Output)]
            }
            NodeKind::PhysicalOutput => vec![("in", PortDirection::Input)],
            NodeKind::InputSwitch => vec![
                ("a", PortDirection::Input),
                ("b", PortDirection::Input),
                ("out", PortDirection::Output),
            ],
            _ => vec![("in", PortDirection::Input), ("out", PortDirection::Output)],
        };
        Node {
            id: EntityId::new(id),
            name: id.into(),
            kind,
            type_version: 1,
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: ports
                .into_iter()
                .map(|(name, direction)| Port {
                    name: name.into(),
                    direction,
                    channels: 2,
                })
                .collect(),
        }
    }

    /// `from` and `to` are `node` or `node.port`.
    fn session(nodes: &[(&str, NodeKind)], links: &[(&str, &str)]) -> Session {
        let mut session = Session {
            id: EntityId::new("plan"),
            name: "plan".into(),
            schema_version: 1,
            revision: 1,
            nodes: nodes.iter().map(|(id, kind)| node(id, *kind)).collect(),
            edges: Vec::new(),
        };
        for (index, (from, to)) in links.iter().enumerate() {
            let split = |end: &str, default: &str| {
                end.split_once('.')
                    .map_or((end.to_owned(), default.to_owned()), |(node, port)| {
                        (node.to_owned(), port.to_owned())
                    })
            };
            let (source_node, source_port) = split(from, "out");
            let (destination_node, destination_port) = split(to, "in");
            session.edges.push(Edge {
                id: EntityId::new(format!("e{index}")),
                source_node: EntityId::new(source_node),
                source_port,
                destination_node: EntityId::new(destination_node),
                destination_port,
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            });
        }
        session
    }

    fn delays(session: &Session, rule: AlignmentRule) -> Result<Vec<(String, usize)>, String> {
        let plan = plan_alignment(session, rule, &|_| AlignmentFacts::default())
            .map_err(|error| format!("{error:?}"))?;
        let mut found: Vec<(String, usize)> = plan
            .feeds
            .iter()
            .map(|(edge, feed)| (edge.as_str().to_owned(), feed.delay_frames))
            .collect();
        found.sort();
        Ok(found)
    }

    const LIMITER: u32 = 240;

    #[test]
    fn a_source_dry_and_through_a_limiter_is_delayed_on_the_dry_feed() {
        // e0 s>m dry, e1 s>t, e2 t>m, e3 m>o
        let s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("t", NodeKind::Limiter),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
        );
        let found = delays(&s, AlignmentRule::SharedSource).unwrap();
        assert_eq!(
            found,
            vec![("e0".into(), LIMITER as usize), ("e2".into(), 0)]
        );
    }

    #[test]
    fn unrelated_feeds_get_no_delay_by_the_shared_source_rule_and_one_by_the_literal_rule() {
        let s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("p", NodeKind::PhysicalInput),
                ("t", NodeKind::Limiter),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "t"), ("t", "m"), ("p", "m"), ("m", "o")],
        );
        assert_eq!(
            delays(&s, AlignmentRule::SharedSource).unwrap(),
            vec![("e1".into(), 0), ("e2".into(), 0)]
        );
        assert_eq!(
            delays(&s, AlignmentRule::EveryFeed).unwrap(),
            vec![("e1".into(), 0), ("e2".into(), LIMITER as usize)]
        );
    }

    #[test]
    fn an_input_switch_always_lines_up_its_two_feeds() {
        let s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("p", NodeKind::PhysicalInput),
                ("t", NodeKind::Limiter),
                ("w", NodeKind::InputSwitch),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "t"), ("t", "w.a"), ("p", "w.b"), ("w", "o")],
        );
        assert_eq!(
            delays(&s, AlignmentRule::SharedSource).unwrap(),
            vec![("e1".into(), 0), ("e2".into(), LIMITER as usize)]
        );
    }

    #[test]
    fn a_deliberate_delay_and_an_inactive_tool_are_not_compensated() {
        for (kind, enabled, bypass) in [
            (NodeKind::Delay, true, false),
            (NodeKind::TimeShift, true, false),
            (NodeKind::Limiter, false, false),
            (NodeKind::Limiter, true, true),
        ] {
            let mut s = session(
                &[
                    ("s", NodeKind::PhysicalInput),
                    ("t", kind),
                    ("m", NodeKind::Mixer),
                    ("o", NodeKind::PhysicalOutput),
                ],
                &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
            );
            s.nodes[1].enabled = enabled;
            s.nodes[1].bypass = bypass;
            if kind == NodeKind::Delay {
                s.nodes[1]
                    .parameters
                    .insert("delayMs".into(), serde_json::json!(10.0));
            }
            assert_eq!(
                delays(&s, AlignmentRule::SharedSource).unwrap(),
                vec![("e0".into(), 0), ("e2".into(), 0)],
                "{kind:?} {enabled} {bypass}"
            );
        }
    }

    #[test]
    fn latencies_add_along_a_chain_and_group_transitively() {
        // s feeds three feeds: dry, one Limiter, a Limiter and a Denoise. The
        // dry one waits for the longest; the Limiter one for the difference.
        let s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("l1", NodeKind::Limiter),
                ("l2", NodeKind::Limiter),
                ("dn", NodeKind::Denoise),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[
                ("s", "m"),
                ("s", "l1"),
                ("l1", "m"),
                ("s", "l2"),
                ("l2", "dn"),
                ("dn", "m"),
                ("m", "o"),
            ],
        );
        let found = delays(&s, AlignmentRule::SharedSource).unwrap();
        assert_eq!(
            found,
            vec![
                ("e0".into(), 240 + 1024),
                ("e2".into(), 1024),
                ("e5".into(), 0),
            ]
        );
    }

    #[test]
    fn two_sources_with_opposite_offsets_are_solved_by_aligning_the_mixers_before() {
        // m1 takes a dry and b through a Limiter; m2 takes a through a Limiter
        // and b dry; c takes m1 and m2. a is early on m1's feed and late on
        // m2's, b the other way round: no delay per feed fixes both.
        let s = session(
            &[
                ("a", NodeKind::PhysicalInput),
                ("b", NodeKind::PhysicalInput),
                ("la", NodeKind::Limiter),
                ("lb", NodeKind::Limiter),
                ("m1", NodeKind::Mixer),
                ("m2", NodeKind::Mixer),
                ("c", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[
                ("a", "m1"),
                ("b", "lb"),
                ("lb", "m1"),
                ("a", "la"),
                ("la", "m2"),
                ("b", "m2"),
                ("m1", "c"),
                ("m2", "c"),
                ("c", "o"),
            ],
        );
        let found = delays(&s, AlignmentRule::SharedSource).unwrap();
        // m1 and m2 are aligned literally (a dry waits for b's Limiter, and
        // b dry for a's), which makes both outputs arrive at 240; c then has
        // nothing to fix.
        assert_eq!(
            found,
            vec![
                ("e0".into(), 240),
                ("e2".into(), 0),
                ("e4".into(), 0),
                ("e5".into(), 240),
                ("e6".into(), 0),
                ("e7".into(), 0),
            ]
        );
    }

    #[test]
    fn more_than_250_ms_of_compensation_is_refused_naming_the_mixer() {
        let mut s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("t", NodeKind::Pitch),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
        );
        s.nodes[2].name = "Main mix".into();
        // Stand in for a plugin that reports 300 ms.
        s.nodes[1].kind = NodeKind::Plugin;
        let error = plan_alignment(&s, AlignmentRule::SharedSource, &|_| AlignmentFacts {
            plugin_latency_samples: 14_400,
            media_loaded: false,
        })
        .unwrap_err();
        let GraphCompileError::UnsupportedPath(message) = error else {
            panic!("{error:?}");
        };
        assert!(
            message.contains("Main mix") && message.contains("300 ms"),
            "{message}"
        );
        // Exactly 250 ms is allowed.
        assert!(
            plan_alignment(&s, AlignmentRule::SharedSource, &|_| AlignmentFacts {
                plugin_latency_samples: 12_000,
                media_loaded: false,
            })
            .is_ok()
        );
    }

    #[test]
    fn a_feed_that_is_silenced_does_not_count_as_audible() {
        let mut s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "m"), ("m", "o")],
        );
        let plan = plan_alignment(&s, AlignmentRule::SharedSource, &|_| {
            AlignmentFacts::default()
        })
        .unwrap();
        assert_eq!(plan.feeds[&EntityId::new("e0")].audible_sources.len(), 1);
        s.nodes[0].bypass = true;
        let plan = plan_alignment(&s, AlignmentRule::SharedSource, &|_| {
            AlignmentFacts::default()
        })
        .unwrap();
        assert!(plan.feeds[&EntityId::new("e0")].audible_sources.is_empty());
    }
}

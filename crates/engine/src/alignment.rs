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
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    /// Which worker a plugin node has (its address), so a live edit can tell
    /// a kept worker from a replaced one. 0 for anything else.
    pub plugin_identity: usize,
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
        // The limiter's own formula, fed what the compiler feeds the limiter, so
        // the count and the delay cannot differ by a frame.
        NodeKind::Limiter => {
            let lookahead_ms = node
                .parameters
                .get("lookaheadMs")
                .and_then(|value| value.as_f64())
                .unwrap_or(audiorouter_domain::LIMITER_DEFAULT_LOOKAHEAD_MS)
                as f32;
            audiorouter_dsp::limiter_lookahead_frames(lookahead_ms, INTERNAL_SAMPLE_RATE_HZ as f32)
                as u32
        }
        NodeKind::Pitch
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

/// Which feeds of a Mixer or Input Switch are aligned with each other.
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

/// When the sound of each audible source arrives at a node's output, in frames.
type Arrival = BTreeMap<String, i64>;

/// Groups of sources whose sound must arrive together wherever they meet.
///
/// This is the one place that says which feeds of a Mixer or Input Switch
/// are aligned: two feeds are tied when they carry sources of one class.
/// Every source starts in a class of its own, so only a source carried on two
/// feeds ties them (the shared-source rule); the literal reading of GRAPH-10
/// starts with every source in one class, so every feed ties to every other.
/// An Input Switch has no special case: its two sides are tied exactly when
/// they carry a source of one class.
///
/// When one delay per feed cannot give every class one arrival at a
/// convergence (two sources early on one feed and late on the other), the
/// sources involved are merged into one class and the plan is made again.
/// Every Mixer where members of that class meet then aligns them too, which is
/// what makes the earlier arrivals agree. Each merge shrinks the number of
/// classes, so planning ends, and the result does not depend on any order.
struct Classes {
    index: BTreeMap<String, usize>,
    parent: Vec<usize>,
}

impl Classes {
    fn new(sources: &[String], rule: AlignmentRule) -> Self {
        let index: BTreeMap<String, usize> = sources
            .iter()
            .enumerate()
            .map(|(position, source)| (source.clone(), position))
            .collect();
        let mut classes = Self {
            parent: (0..sources.len()).collect(),
            index,
        };
        if rule == AlignmentRule::EveryFeed {
            classes.merge(sources);
        }
        classes
    }

    fn find(&mut self, mut at: usize) -> usize {
        while self.parent[at] != at {
            self.parent[at] = self.parent[self.parent[at]];
            at = self.parent[at];
        }
        at
    }

    fn of(&mut self, source: &str) -> usize {
        match self.index.get(source).copied() {
            Some(at) => self.find(at),
            None => usize::MAX,
        }
    }

    /// Puts every one of `sources` in one class; whether that changed anything.
    fn merge(&mut self, sources: &[String]) -> bool {
        let mut changed = false;
        let mut first: Option<usize> = None;
        for source in sources {
            let Some(at) = self.index.get(source).copied() else {
                continue;
            };
            let root = self.find(at);
            match first {
                None => first = Some(root),
                Some(target) if target != root => {
                    self.parent[root] = target;
                    changed = true;
                }
                Some(_) => {}
            }
        }
        changed
    }
}

/// What one feed of a Mixer or Input Switch gets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FeedPlan {
    /// Frames the feed is delayed by.
    pub delay_frames: usize,
    /// The feed shares a source (or a class of sources) with another feed, so
    /// it keeps a delay line: a live edit that adds latency to the other feed
    /// can then delay this one from real history instead of from a gap. It
    /// holds even while the delay is 0 and while the other feed is silent.
    pub keeps_ring: bool,
    /// The connection, the convergence and the input volume let sound through
    /// (the effective gain the mixer applies is not zero).
    pub gain_live: bool,
    /// Sound reaches the feed now: the gain is live and a source is on. A feed
    /// that is not recording writes silence into its line, because its source
    /// block is raw and only the mixer's gain would silence it.
    pub records: bool,
    /// Everything upstream of the feed, as prepared: nodes with their settings,
    /// on and bypass flags and ports, and every connection with its matrix.
    /// A live replacement carries a line's history only when this is equal on
    /// both sides, so an edit that silences or changes what the line recorded
    /// (a Mute tool, a volume, a switch) starts the line empty.
    pub upstream: String,
}

#[derive(Debug, Default)]
pub(crate) struct AlignmentPlan {
    /// By the ID of the edge that carries the feed.
    pub feeds: HashMap<EntityId, FeedPlan>,
}

enum PlanError {
    /// The feeds of this convergence cannot be aligned by one delay each; the
    /// sources whose classes must be merged to align them.
    Conflict(Vec<String>),
    Refused(GraphCompileError),
}

/// What a connected Mixer or Input Switch does to one feed: the gain the mixer
/// applies, from the same settings the compiler hands it. Zero is silence.
pub(crate) fn feed_gain(convergence: &Node, edge: &Edge) -> f32 {
    if !convergence.enabled || convergence.bypass {
        0.0
    } else if convergence.kind == NodeKind::InputSwitch {
        1.0
    } else {
        audiorouter_domain::mixer_input_volume(convergence, &edge.source_node)
    }
}

/// Plans the compensation of every Mixer and Input Switch of `session`.
pub(crate) fn plan_alignment(
    session: &Session,
    rule: AlignmentRule,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> Result<AlignmentPlan, GraphCompileError> {
    let sources: Vec<String> = session
        .nodes
        .iter()
        .filter(|node| feeds_of(session, &node.id).is_empty())
        .map(|node| node.id.as_str().to_owned())
        .collect();
    let mut classes = Classes::new(&sources, rule);
    loop {
        match plan_with(session, &mut classes, facts_of) {
            Ok(plan) => return Ok(plan),
            Err(PlanError::Refused(error)) => return Err(error),
            Err(PlanError::Conflict(involved)) => {
                if !classes.merge(&involved) {
                    return Err(GraphCompileError::UnsupportedPath(
                        "the inputs of a Mixer cannot be lined up".into(),
                    ));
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

pub(crate) fn is_convergence(kind: NodeKind) -> bool {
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

/// Everything upstream of `edge` (its own source node and port, every node
/// and every connection that can reach it, with side-chain keys) as one
/// string, for comparing a feed before and after a live edit. Names are left
/// out; a plugin counts by its worker's identity.
fn upstream_fingerprint(
    session: &Session,
    edge: &Edge,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> String {
    let mut nodes: BTreeSet<&str> = BTreeSet::new();
    let mut stack = vec![edge.source_node.as_str()];
    while let Some(next) = stack.pop() {
        if !nodes.insert(next) {
            continue;
        }
        for incoming in session
            .edges
            .iter()
            .filter(|incoming| incoming.destination_node.as_str() == next)
        {
            stack.push(incoming.source_node.as_str());
        }
    }
    let mut text = format!("{}.{}", edge.source_node.as_str(), edge.source_port);
    for node in session
        .nodes
        .iter()
        .filter(|node| nodes.contains(node.id.as_str()))
    {
        let identity = if node.kind == NodeKind::Plugin {
            facts_of(node).plugin_identity
        } else {
            0
        };
        text.push_str(&format!(
            "|N{}:{:?}:{}:{}:{}:{}:{}",
            node.id.as_str(),
            node.kind,
            node.enabled,
            node.bypass,
            serde_json::to_string(&node.parameters).unwrap_or_default(),
            serde_json::to_string(&node.ports).unwrap_or_default(),
            identity
        ));
    }
    let mut edges: Vec<&Edge> = session
        .edges
        .iter()
        .filter(|incoming| nodes.contains(incoming.destination_node.as_str()))
        .collect();
    edges.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    for incoming in edges {
        text.push_str(&format!(
            "|E{}:{}.{}>{}.{}:{}:{:?}",
            incoming.id.as_str(),
            incoming.source_node.as_str(),
            incoming.source_port,
            incoming.destination_node.as_str(),
            incoming.destination_port,
            incoming.enabled,
            incoming.matrix
        ));
    }
    text
}

fn plan_with(
    session: &Session,
    classes: &mut Classes,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> Result<AlignmentPlan, PlanError> {
    // What is audible at each node's output, and every source that reaches it
    // by any connection that is on (for deciding which feeds keep a line).
    let mut arrivals: HashMap<EntityId, Arrival> = HashMap::new();
    let mut structural: HashMap<EntityId, BTreeSet<String>> = HashMap::new();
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
        if feeds.is_empty() {
            let own = node.id.as_str().to_owned();
            arrivals.insert(
                node.id.clone(),
                if node.enabled && !node.bypass {
                    Arrival::from([(own.clone(), 0)])
                } else {
                    Arrival::new()
                },
            );
            structural.insert(node.id.clone(), BTreeSet::from([own]));
            continue;
        }
        if !is_convergence(node.kind) {
            let mut arrival = if silenced(feeds[0]) {
                Arrival::new()
            } else {
                arrivals[&feeds[0].source_node].clone()
            };
            let added = i64::from(alignment_latency_samples(node, facts_of(node)));
            for frames in arrival.values_mut() {
                *frames += added;
            }
            arrivals.insert(node.id.clone(), arrival);
            structural.insert(node.id.clone(), structural[&feeds[0].source_node].clone());
            continue;
        }
        // A Mixer or Input Switch. A feed counts only while sound can reach it.
        let gains: Vec<bool> = feeds
            .iter()
            .map(|edge| feed_gain(node, edge) != 0.0 && !silenced(edge))
            .collect();
        let feed_arrivals: Vec<Arrival> = feeds
            .iter()
            .zip(&gains)
            .map(|(edge, live)| {
                if *live {
                    arrivals[&edge.source_node].clone()
                } else {
                    Arrival::new()
                }
            })
            .collect();
        let solved = solve(node, &feed_arrivals, classes, session)?;
        // Which feeds share a source class, whether or not it is audible now.
        let structural_classes: Vec<BTreeSet<usize>> = feeds
            .iter()
            .map(|edge| {
                structural[&edge.source_node]
                    .iter()
                    .map(|source| classes.of(source))
                    .collect()
            })
            .collect();
        let mut out = Arrival::new();
        let mut union = BTreeSet::new();
        for (position, edge) in feeds.iter().enumerate() {
            let delay = &solved[position];
            for (source, frames) in &feed_arrivals[position] {
                let at = out.entry(source.clone()).or_insert(i64::MIN);
                *at = (*at).max(frames + delay.frames as i64);
            }
            union.extend(structural[&edge.source_node].iter().cloned());
            let shares_structurally = (0..feeds.len()).any(|other| {
                other != position
                    && structural_classes[position]
                        .intersection(&structural_classes[other])
                        .next()
                        .is_some()
            });
            plan.feeds.insert(
                edge.id.clone(),
                FeedPlan {
                    delay_frames: delay.frames,
                    keeps_ring: delay.tied || shares_structurally,
                    gain_live: gains[position],
                    records: gains[position] && !feed_arrivals[position].is_empty(),
                    upstream: upstream_fingerprint(session, edge, facts_of),
                },
            );
        }
        arrivals.insert(node.id.clone(), out);
        structural.insert(node.id.clone(), union);
    }
    Ok(plan)
}

struct FeedDelaySolution {
    frames: usize,
    /// Tied to at least one other feed.
    tied: bool,
}

/// The delay of every feed of one convergence, or why none exists. A feed with
/// nothing audible is left alone.
fn solve(
    node: &Node,
    feeds: &[Arrival],
    classes: &mut Classes,
    session: &Session,
) -> Result<Vec<FeedDelaySolution>, PlanError> {
    // The latest arrival of each class of source on each feed.
    let by_class: Vec<BTreeMap<usize, i64>> = feeds
        .iter()
        .map(|arrival| {
            let mut latest = BTreeMap::new();
            for (source, frames) in arrival {
                let at = latest.entry(classes.of(source)).or_insert(i64::MIN);
                *at = (*at).max(*frames);
            }
            latest
        })
        .collect();
    // `delay[j] - delay[i] == difference` for each (i, j, difference, class).
    let mut constraints: Vec<(usize, usize, i64, usize)> = Vec::new();
    let mut tied = vec![false; feeds.len()];
    for i in 0..feeds.len() {
        for j in i + 1..feeds.len() {
            for (class, first) in &by_class[i] {
                if let Some(second) = by_class[j].get(class) {
                    tied[i] = true;
                    tied[j] = true;
                    constraints.push((i, j, first - second, *class));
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
            for &(i, j, difference, _) in &constraints {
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
    for &(i, j, difference, _) in &constraints {
        if potential[j].unwrap_or(0) - potential[i].unwrap_or(0) != difference {
            // Every source of the group that broke is merged into one class.
            let broken = group[i];
            let involved_classes: BTreeSet<usize> = constraints
                .iter()
                .filter(|(a, _, _, _)| group[*a] == broken)
                .map(|(_, _, _, class)| *class)
                .collect();
            let mut involved = Vec::new();
            for (position, arrival) in feeds.iter().enumerate() {
                if group[position] != broken {
                    continue;
                }
                for source in arrival.keys() {
                    if involved_classes.contains(&classes.of(source)) {
                        involved.push(source.clone());
                    }
                }
            }
            return Err(PlanError::Conflict(involved));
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
            tied: tied[feed],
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

    fn plan(session: &Session, rule: AlignmentRule) -> Result<AlignmentPlan, String> {
        plan_alignment(session, rule, &|_| AlignmentFacts::default())
            .map_err(|error| format!("{error:?}"))
    }

    fn delays(session: &Session, rule: AlignmentRule) -> Result<Vec<(String, usize)>, String> {
        let mut found: Vec<(String, usize)> = plan(session, rule)?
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

    /// An Input Switch is a Mixer as far as alignment goes: its sides are tied
    /// only through a source they both carry.
    #[test]
    fn an_input_switch_has_no_special_case() {
        let unrelated = session(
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
            delays(&unrelated, AlignmentRule::SharedSource).unwrap(),
            vec![("e1".into(), 0), ("e2".into(), 0)]
        );
        let shared = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("t", NodeKind::Limiter),
                ("w", NodeKind::InputSwitch),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "w.a"), ("s", "t"), ("t", "w.b"), ("w", "o")],
        );
        assert_eq!(
            delays(&shared, AlignmentRule::SharedSource).unwrap(),
            vec![("e0".into(), LIMITER as usize), ("e2".into(), 0)]
        );
    }

    /// The Limiter's delay is counted by the formula the limiter uses, for every
    /// lookahead from 0 to 10 ms in steps of a microsecond-thousandth of a
    /// second: the count, the limiter's own delay and the route inspection's
    /// figure never differ, not even by one frame.
    #[test]
    fn the_limiter_count_equals_the_limiter_delay_at_every_lookahead() {
        // The steps of a thousandth of a millisecond, and every half-frame
        // point (where rounding in one precision and another part ways: at
        // 0.0729 ms the old route-inspection formula said 4 frames, the limiter
        // delays 3).
        let steps = (0..=10_000).map(|step| f64::from(step) * 0.001);
        let half_frames = (0..480).map(|frame| (f64::from(frame) + 0.5) / 48.0);
        for lookahead_ms in steps.chain(half_frames) {
            let mut limiter = node("t", NodeKind::Limiter);
            limiter
                .parameters
                .insert("lookaheadMs".into(), serde_json::json!(lookahead_ms));
            let delay = audiorouter_dsp::PeakLimiter::new_at_sample_rate(
                audiorouter_dsp::LimiterParams {
                    ceiling_db: -1.0,
                    lookahead_ms: lookahead_ms as f32,
                    release_ms: 100.0,
                },
                INTERNAL_SAMPLE_RATE_HZ as f32,
                1,
            )
            .unwrap()
            .lookahead_frames() as u32;
            assert_eq!(
                alignment_latency_samples(&limiter, AlignmentFacts::default()),
                delay,
                "alignment at {lookahead_ms} ms"
            );
            assert_eq!(
                audiorouter_domain::node_latency_samples(&limiter),
                delay,
                "route inspection at {lookahead_ms} ms"
            );
        }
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

    /// m1 takes a dry and b through a Limiter; m2 takes a through a Limiter and
    /// b dry; c takes m1 and m2. a is early on m1's feed and late on m2's, b
    /// the other way round: no delay per feed fixes both at c. The two sources
    /// become one class, so m1 and m2 align them too, and c has nothing to fix.
    #[test]
    fn two_sources_with_opposite_offsets_are_solved_by_one_class() {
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
        assert_eq!(
            delays(&s, AlignmentRule::SharedSource).unwrap(),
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

    /// A Mixer no source of the conflict reaches is left alone: `z` is
    /// unrelated to a and b, so its Mixer ties nothing.
    #[test]
    fn the_fallback_only_touches_mixers_where_the_conflicting_sources_meet() {
        let s = session(
            &[
                ("a", NodeKind::PhysicalInput),
                ("b", NodeKind::PhysicalInput),
                ("z", NodeKind::PhysicalInput),
                ("la", NodeKind::Limiter),
                ("lb", NodeKind::Limiter),
                ("lz", NodeKind::Limiter),
                ("m1", NodeKind::Mixer),
                ("m2", NodeKind::Mixer),
                ("c", NodeKind::Mixer),
                ("q", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
                ("p", NodeKind::PhysicalOutput),
            ],
            &[
                ("a", "m1"),  // e0
                ("b", "lb"),  // e1
                ("lb", "m1"), // e2
                ("a", "la"),  // e3
                ("la", "m2"), // e4
                ("b", "m2"),  // e5
                ("m1", "c"),  // e6
                ("m2", "c"),  // e7
                ("c", "o"),   // e8
                ("z", "lz"),  // e9
                ("lz", "q"),  // e10
                ("z", "q"),   // e11: z dry and through a Limiter, unrelated to a, b
                ("q", "p"),   // e12
            ],
        );
        let found: HashMap<String, usize> = delays(&s, AlignmentRule::SharedSource)
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(found["e0"], 240);
        // q is a separate group: z dry waits for its own Limiter only.
        assert_eq!(found["e11"], 240);
        assert_eq!(found["e10"], 0);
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
            ..AlignmentFacts::default()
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
                ..AlignmentFacts::default()
            })
            .is_ok()
        );
    }

    /// A feed with nothing audible is not tied to anything (a silent branch
    /// must not make a live feed wait), writes silence, and still keeps a line
    /// so turning the branch on later does not open a gap on the live feed.
    #[test]
    fn a_silent_feed_is_not_tied_and_does_not_record() {
        let mut s = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("x", NodeKind::Mixer),
                ("d", NodeKind::Denoise),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "x"), ("x", "d"), ("d", "m"), ("s", "m"), ("m", "o")],
        );
        s.nodes[1].enabled = false;
        let planned = plan(&s, AlignmentRule::SharedSource).unwrap();
        // e0 s>x, e1 x>d, e2 d>m, e3 s>m
        assert_eq!(planned.feeds[&EntityId::new("e3")].delay_frames, 0);
        assert!(planned.feeds[&EntityId::new("e3")].keeps_ring);
        assert!(planned.feeds[&EntityId::new("e3")].records);
        assert!(!planned.feeds[&EntityId::new("e2")].records);
        // Turned on, the dry feed waits for the Denoise.
        s.nodes[1].enabled = true;
        assert_eq!(
            plan(&s, AlignmentRule::SharedSource).unwrap().feeds[&EntityId::new("e3")].delay_frames,
            1024
        );
    }

    /// A feed whose effective gain is zero (a Mixer volume at 0, a zeroed
    /// connection, a Mixer that is off) does not record and is not live.
    #[test]
    fn a_feed_with_no_gain_writes_silence() {
        let base = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("t", NodeKind::Limiter),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
        );
        let live = plan(&base, AlignmentRule::SharedSource).unwrap();
        assert!(
            live.feeds[&EntityId::new("e0")].records && live.feeds[&EntityId::new("e0")].gain_live
        );
        let mut volume = base.clone();
        volume.nodes[2]
            .parameters
            .insert("inputVolume:s".into(), serde_json::json!(0.0));
        let planned = plan(&volume, AlignmentRule::SharedSource).unwrap();
        assert!(!planned.feeds[&EntityId::new("e0")].gain_live);
        assert!(!planned.feeds[&EntityId::new("e0")].records);
        assert!(planned.feeds[&EntityId::new("e2")].records);
        let mut off = base.clone();
        off.nodes[2].enabled = false;
        let planned = plan(&off, AlignmentRule::SharedSource).unwrap();
        assert!(planned
            .feeds
            .values()
            .all(|feed| !feed.records && !feed.gain_live));
        let mut zeroed = base;
        zeroed.edges[0].matrix = vec![0.0; 4];
        let planned = plan(&zeroed, AlignmentRule::SharedSource).unwrap();
        assert!(!planned.feeds[&EntityId::new("e0")].gain_live);
    }

    /// What a live replacement may carry: the upstream fingerprint of a feed
    /// moves with anything upstream of it and with nothing else.
    #[test]
    fn the_upstream_fingerprint_follows_only_what_is_upstream() {
        let base = session(
            &[
                ("s", NodeKind::PhysicalInput),
                ("u", NodeKind::Mute),
                ("t", NodeKind::Limiter),
                ("m", NodeKind::Mixer),
                ("o", NodeKind::PhysicalOutput),
            ],
            &[("s", "u"), ("u", "m"), ("u", "t"), ("t", "m"), ("m", "o")],
        );
        let print = |session: &Session, edge: &str| {
            plan(session, AlignmentRule::SharedSource).unwrap().feeds[&EntityId::new(edge)]
                .upstream
                .clone()
        };
        // e0 s>u, e1 u>m (dry), e2 u>t, e3 t>m (wet), e4 m>o
        let before = print(&base, "e1");
        let mut renamed = base.clone();
        renamed.nodes[2].name = "other name".into();
        assert_eq!(print(&renamed, "e1"), before, "a name is not upstream");
        let mut slider = base.clone();
        slider.nodes[2]
            .parameters
            .insert("lookaheadMs".into(), serde_json::json!(2.5));
        assert_eq!(
            print(&slider, "e1"),
            before,
            "the other branch is not upstream"
        );
        assert_ne!(print(&slider, "e3"), print(&base, "e3"));
        let mut muted = base.clone();
        muted.nodes[1]
            .parameters
            .insert("muted".into(), serde_json::json!(true));
        assert_ne!(print(&muted, "e1"), before);
        let mut matrix = base.clone();
        matrix.edges[0].matrix = vec![0.5, 0.0, 0.0, 0.5];
        assert_ne!(print(&matrix, "e1"), before);
        let mut mixer = base;
        mixer.nodes[3]
            .parameters
            .insert("inputVolume:u".into(), serde_json::json!(50.0));
        assert_eq!(
            print(&mixer, "e1"),
            before,
            "the convergence is its gain, not upstream"
        );
    }
}

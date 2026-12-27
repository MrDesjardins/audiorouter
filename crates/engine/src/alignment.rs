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
    /// What the plugin's worker pipeline holds when the plugin itself is off
    /// (the quantum its queue keeps), with no plugin latency.
    pub plugin_pipeline_samples: u32,
    /// The plugin is off or bypassed in the saved session although the node
    /// handed to the planner says on: the control layer keeps such a plugin
    /// running in the graph, passing the audio dry (see
    /// `compile_native_paths_with_plugin_flags`). Only the pipeline remains.
    pub plugin_inactive: bool,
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
/// * Plugin: what its worker reports now. A plugin that the saved session has
///   off or bypassed (`plugin_inactive`) still takes the worker's pipeline, and
///   only that. The figure is read when the graph is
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
        NodeKind::Plugin if facts.plugin_inactive => facts.plugin_pipeline_samples,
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
/// The merge holds only where it is needed: at the convergence that
/// conflicted and at the convergences between those sources and it (its
/// scope). A merge is never global, so a conflict in one corner of a route
/// does not delay feeds elsewhere that merely carry the same microphone. The
/// planner meets nodes and feeds in the order of their IDs, so the plan does
/// not depend on the order a session lists them in. Each merge ties at least
/// one more pair of sources somewhere, so planning ends.
struct Classes {
    sources: Vec<String>,
    index: BTreeMap<String, usize>,
    merges: Vec<Merge>,
}

/// Sources that arrive together at every node of `scope` (everywhere when it
/// is `None`).
struct Merge {
    sources: Vec<usize>,
    scope: Option<HashSet<EntityId>>,
}

/// The classes in force at one node.
struct ClassView<'a> {
    index: &'a BTreeMap<String, usize>,
    parent: Vec<usize>,
}

impl ClassView<'_> {
    fn find(&self, mut at: usize) -> usize {
        while self.parent[at] != at {
            at = self.parent[at];
        }
        at
    }

    /// The class of `source`, `usize::MAX` for one that is not a source.
    fn of(&self, source: &str) -> usize {
        self.index
            .get(source)
            .map_or(usize::MAX, |at| self.find(*at))
    }
}

impl Classes {
    /// `sources` must be sorted: class numbers then follow the IDs, not the
    /// order the session lists its nodes in.
    fn new(sources: Vec<String>, rule: AlignmentRule) -> Self {
        let index = sources
            .iter()
            .enumerate()
            .map(|(position, source)| (source.clone(), position))
            .collect();
        let mut classes = Self {
            sources,
            index,
            merges: Vec::new(),
        };
        if rule == AlignmentRule::EveryFeed {
            classes.merges.push(Merge {
                sources: (0..classes.sources.len()).collect(),
                scope: None,
            });
        }
        classes
    }

    fn view(&self, node: &EntityId) -> ClassView<'_> {
        let mut view = ClassView {
            index: &self.index,
            parent: (0..self.sources.len()).collect(),
        };
        for merge in &self.merges {
            if merge
                .scope
                .as_ref()
                .is_some_and(|scope| !scope.contains(node))
            {
                continue;
            }
            let mut first: Option<usize> = None;
            for at in &merge.sources {
                let root = view.find(*at);
                match first {
                    None => first = Some(root),
                    Some(target) if target != root => {
                        // The lower number stays the root, whatever order
                        // the merges were found in.
                        let (keep, drop) = (target.min(root), target.max(root));
                        view.parent[drop] = keep;
                        first = Some(keep);
                    }
                    Some(_) => {}
                }
            }
        }
        view
    }

    /// Adds a merge of `sources` over `scope`; false when every node of the
    /// scope already has them in one class (nothing would change).
    fn merge(&mut self, sources: &[String], scope: HashSet<EntityId>) -> bool {
        let wanted: Vec<usize> = sources
            .iter()
            .filter_map(|source| self.index.get(source).copied())
            .collect();
        let changes_something = scope.iter().any(|node| {
            let view = self.view(node);
            wanted
                .iter()
                .map(|at| view.find(*at))
                .collect::<BTreeSet<_>>()
                .len()
                > 1
        });
        if changes_something {
            self.merges.push(Merge {
                sources: wanted,
                scope: Some(scope),
            });
        }
        changes_something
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
    /// Sound reaches the feed now: the gain is live and a source is on. A feed
    /// that is not recording writes silence into its line, because its source
    /// block is raw and only the mixer's gain would silence it.
    pub records: bool,
}

#[derive(Debug, Default)]
pub(crate) struct AlignmentPlan {
    /// By the ID of the edge that carries the feed.
    pub feeds: HashMap<EntityId, FeedPlan>,
}

enum PlanError {
    /// The feeds of this convergence cannot be aligned by one delay each; the
    /// sources whose classes must be merged to align them.
    Conflict {
        /// The convergence whose feeds could not be lined up.
        at: EntityId,
        sources: Vec<String>,
    },
    Refused(GraphCompileError),
    /// One feed would have to wait longer than the most there is.
    TooLong {
        at: EntityId,
        frames: usize,
    },
}

/// Why the planner refused, with the Mixer it names (`refusal_reason`).
pub(crate) enum AlignmentRefusal {
    /// `at` would need `milliseconds` of delay to line up its inputs.
    TooLong {
        at: EntityId,
        milliseconds: u32,
    },
    /// The feeds of `at` reach it by routes that cannot be matched.
    CannotLineUp {
        at: EntityId,
    },
    Other(GraphCompileError),
}

/// What a connected Mixer or Input Switch does to one feed: the gain the mixer
/// applies, from the same settings the compiler hands it. Zero is silence.
pub(crate) fn feed_gain(convergence: &Node, edge: &Edge) -> f32 {
    if convergence.kind == NodeKind::InputSwitch {
        // Q1: an Input Switch that is off or bypassed still passes its selected
        // side, dry. The unselected side is silent either way (the switch's own
        // state decides it), so the flags are not read.
        1.0
    } else if !convergence.enabled || convergence.bypass {
        0.0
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
    plan_alignment_typed(session, rule, facts_of).map_err(|refusal| match refusal {
        AlignmentRefusal::TooLong { at, milliseconds } => {
            GraphCompileError::UnsupportedPath(format!(
                "{} would need {} ms of delay to line up its inputs; the most is {} ms",
                name_of(session, &at),
                milliseconds,
                MAX_EXTRA_COMPENSATION_MS
            ))
        }
        AlignmentRefusal::CannotLineUp { .. } => {
            GraphCompileError::UnsupportedPath("the inputs of a Mixer cannot be lined up".into())
        }
        AlignmentRefusal::Other(error) => error,
    })
}

/// [`plan_alignment`] with the refusal typed, so the diagnosis can name the
/// Mixer and the delay.
pub(crate) fn plan_alignment_typed(
    session: &Session,
    rule: AlignmentRule,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> Result<AlignmentPlan, AlignmentRefusal> {
    let mut sources: Vec<String> = session
        .nodes
        .iter()
        .filter(|node| feeds_of(session, &node.id).is_empty())
        .map(|node| node.id.as_str().to_owned())
        .collect();
    sources.sort();
    let mut classes = Classes::new(sources, rule);
    loop {
        match plan_with(session, &classes, facts_of) {
            Ok(plan) => return Ok(plan),
            Err(PlanError::Refused(error)) => return Err(AlignmentRefusal::Other(error)),
            Err(PlanError::TooLong { at, frames }) => {
                return Err(AlignmentRefusal::TooLong {
                    at,
                    milliseconds: (frames * 1_000).div_ceil(INTERNAL_SAMPLE_RATE_HZ as usize)
                        as u32,
                });
            }
            Err(PlanError::Conflict { at, sources }) => {
                let scope = conflict_scope(session, &at, &sources);
                if !classes.merge(&sources, scope) {
                    return Err(AlignmentRefusal::CannotLineUp { at });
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

/// The feeds of a node, in the order of their IDs (not the order the session
/// lists them in).
fn feeds_of<'a>(session: &'a Session, id: &EntityId) -> Vec<&'a Edge> {
    let mut feeds: Vec<&Edge> = session
        .edges
        .iter()
        .filter(|edge| {
            edge.enabled && edge.destination_node == *id && edge.destination_port != "sidechain"
        })
        .collect();
    feeds.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    feeds
}

/// Where a merge of `sources` is needed to settle a conflict at `at`: `at`
/// itself and the nodes between those sources and it (every node that is on a
/// way from one of the sources to `at`). A node that cannot lead to `at`, such
/// as a monitor Mixer fed by the same microphones, is left out.
fn conflict_scope(session: &Session, at: &EntityId, sources: &[String]) -> HashSet<EntityId> {
    let walk = |start: Vec<EntityId>, forward: bool| {
        let mut seen: HashSet<EntityId> = start.iter().cloned().collect();
        let mut stack = start;
        while let Some(node) = stack.pop() {
            for edge in session.edges.iter().filter(|edge| {
                edge.enabled
                    && edge.destination_port != "sidechain"
                    && if forward {
                        edge.source_node == node
                    } else {
                        edge.destination_node == node
                    }
            }) {
                let next = if forward {
                    &edge.destination_node
                } else {
                    &edge.source_node
                };
                if seen.insert(next.clone()) {
                    stack.push(next.clone());
                }
            }
        }
        seen
    };
    let upstream = walk(vec![at.clone()], false);
    let downstream = walk(
        sources
            .iter()
            .map(|source| EntityId::new(source.as_str()))
            .collect(),
        true,
    );
    upstream.intersection(&downstream).cloned().collect()
}

/// Where a source arrives by two ways that do not cross the same Plugin cards.
pub(crate) struct DryBesidePlugin {
    /// The Mixer or Input Switch where the two copies meet.
    pub convergence: EntityId,
    /// The Plugin cards crossed by one copy and not by the other.
    pub plugins: Vec<EntityId>,
}

/// The Mixer or Input Switch where one source arrives by two ways that do not
/// cross the same Plugin cards, with those cards, if there is one: a dry copy
/// beside a plugin
/// (F42, WP4 stage 4c). Such a route is refused until the plugin worker's
/// pipeline depth is bounded: the figure the plan uses for the plugin cannot
/// follow a depth that moves, so the dry copy would drift out of step.
///
/// Read from the structure alone (what is connected, never whether it is on),
/// so an edit of a flag cannot turn a playing route into a refused one. A
/// Plugin counts whether it is on, off or bypassed: its worker keeps the
/// pipeline either way.
pub(crate) fn dry_copy_beside_plugin(session: &Session) -> Option<DryBesidePlugin> {
    // For each node: every source that reaches it, with the Plugin cards that
    // sound crosses on the way (over every connection that reaches it).
    type Carried = BTreeMap<String, BTreeSet<String>>;
    let mut carried: HashMap<EntityId, Carried> = HashMap::new();
    let mut pending: Vec<&Node> = session.nodes.iter().collect();
    pending.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    while !pending.is_empty() {
        // A cycle cannot be validated; the compiler refuses it on its own.
        let position = pending.iter().position(|node| {
            feeds_of(session, &node.id)
                .iter()
                .all(|edge| carried.contains_key(&edge.source_node))
        })?;
        let node = pending.remove(position);
        let feeds = feeds_of(session, &node.id);
        if feeds.is_empty() {
            carried.insert(
                node.id.clone(),
                Carried::from([(node.id.as_str().to_owned(), BTreeSet::new())]),
            );
            continue;
        }
        if !is_convergence(node.kind) {
            let mut through = carried[&feeds[0].source_node].clone();
            if node.kind == NodeKind::Plugin {
                for plugins in through.values_mut() {
                    plugins.insert(node.id.as_str().to_owned());
                }
            }
            carried.insert(node.id.clone(), through);
            continue;
        }
        let mut merged = Carried::new();
        for edge in &feeds {
            for (source, plugins) in &carried[&edge.source_node] {
                match merged.get(source) {
                    Some(seen) if seen != plugins => {
                        return Some(DryBesidePlugin {
                            convergence: node.id.clone(),
                            plugins: seen
                                .symmetric_difference(plugins)
                                .map(|id| EntityId::new(id.as_str()))
                                .collect(),
                        });
                    }
                    Some(_) => {}
                    None => {
                        merged.insert(source.clone(), plugins.clone());
                    }
                }
            }
        }
        carried.insert(node.id.clone(), merged);
    }
    None
}

fn plan_with(
    session: &Session,
    classes: &Classes,
    facts_of: &dyn Fn(&Node) -> AlignmentFacts,
) -> Result<AlignmentPlan, PlanError> {
    // What is audible at each node's output, and every source that reaches it
    // by any connection that is on (for deciding which feeds keep a line).
    let mut arrivals: HashMap<EntityId, Arrival> = HashMap::new();
    let mut structural: HashMap<EntityId, BTreeSet<String>> = HashMap::new();
    let mut plan = AlignmentPlan::default();
    let mut pending: Vec<&Node> = session.nodes.iter().collect();
    pending.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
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
        let view = classes.view(&node.id);
        let solved = solve(node, &feed_arrivals, &view)?;
        // Which feeds share a source class, whether or not it is audible now.
        let structural_classes: Vec<BTreeSet<usize>> = feeds
            .iter()
            .map(|edge| {
                structural[&edge.source_node]
                    .iter()
                    .map(|source| view.of(source))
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
                    records: gains[position] && !feed_arrivals[position].is_empty(),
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
    classes: &ClassView<'_>,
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
            return Err(PlanError::Conflict {
                at: node.id.clone(),
                sources: involved,
            });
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
            return Err(PlanError::TooLong {
                at: node.id.clone(),
                frames,
            });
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
        assert!(live.feeds[&EntityId::new("e0")].records);
        let mut volume = base.clone();
        volume.nodes[2]
            .parameters
            .insert("inputVolume:s".into(), serde_json::json!(0.0));
        let planned = plan(&volume, AlignmentRule::SharedSource).unwrap();
        assert!(!planned.feeds[&EntityId::new("e0")].records);
        assert!(planned.feeds[&EntityId::new("e2")].records);
        let mut off = base.clone();
        off.nodes[2].enabled = false;
        let planned = plan(&off, AlignmentRule::SharedSource).unwrap();
        assert!(planned.feeds.values().all(|feed| !feed.records));
        let mut zeroed = base;
        zeroed.edges[0].matrix = vec![0.0; 4];
        let planned = plan(&zeroed, AlignmentRule::SharedSource).unwrap();
        assert!(!planned.feeds[&EntityId::new("e0")].records);
    }

    /// The delay of every feed, by `source>destination` (the graphs of these
    /// tests join two nodes once), so sessions built in a different order can
    /// be compared.
    fn named_delays(session: &Session) -> Result<Vec<(String, usize)>, String> {
        let plan = plan(session, AlignmentRule::SharedSource)?;
        let mut found: Vec<(String, usize)> = session
            .edges
            .iter()
            .map(|edge| {
                (
                    format!(
                        "{}>{}",
                        edge.source_node.as_str(),
                        edge.destination_node.as_str()
                    ),
                    plan.feeds.get(&edge.id).map_or(0, |feed| feed.delay_frames),
                )
            })
            .collect();
        found.sort();
        Ok(found)
    }

    /// The same graph with its nodes and its connections in another order.
    /// Edge IDs follow the connection they name, as they do when a user edits.
    fn shuffled(nodes: &[(&str, NodeKind)], links: &[(&str, &str)], seed: u64) -> Session {
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };
        let mut order = |len: usize| {
            let mut order: Vec<usize> = (0..len).collect();
            for at in (1..len).rev() {
                order.swap(at, next() % (at + 1));
            }
            order
        };
        let nodes_order = order(nodes.len());
        let links_order = order(links.len());
        let mut session = session(&[], &[]);
        session.nodes = nodes_order
            .iter()
            .map(|at| node(nodes[*at].0, nodes[*at].1))
            .collect();
        let base = self::session(nodes, links);
        session.edges = links_order
            .iter()
            .map(|at| base.edges[*at].clone())
            .collect();
        session
    }

    /// Review 4b3 P2: two Mixers each need both sources lined up, and the plan
    /// depended on which of them the planner met first.
    const ORDER_NODES: &[(&str, NodeKind)] = &[
        ("a", NodeKind::PhysicalInput),
        ("b", NodeKind::PhysicalInput),
        ("z", NodeKind::PhysicalInput),
        ("la", NodeKind::Limiter),
        ("lb", NodeKind::Limiter),
        ("lz", NodeKind::Limiter),
        ("m1", NodeKind::Mixer),
        ("m2", NodeKind::Mixer),
        ("m3", NodeKind::Mixer),
        ("c1", NodeKind::Mixer),
        ("c2", NodeKind::Mixer),
        ("o1", NodeKind::PhysicalOutput),
        ("o2", NodeKind::PhysicalOutput),
    ];
    const ORDER_LINKS: &[(&str, &str)] = &[
        ("a", "m1"),
        ("b", "lb"),
        ("lb", "m1"),
        ("a", "la"),
        ("la", "m2"),
        ("b", "m2"),
        ("b", "m3"),
        ("z", "lz"),
        ("lz", "m3"),
        ("m1", "c1"),
        ("m2", "c1"),
        ("m1", "c2"),
        ("m2", "c2"),
        ("m3", "c2"),
        ("z", "c2"),
        ("c1", "o1"),
        ("c2", "o2"),
    ];

    /// Review 4b3 P3: a monitor Mixer that has nothing to do with the
    /// conflict between `m1` and `m2` at `c`.
    const MONITOR_NODES: &[(&str, NodeKind)] = &[
        ("a", NodeKind::PhysicalInput),
        ("b", NodeKind::PhysicalInput),
        ("la", NodeKind::Limiter),
        ("lb", NodeKind::Limiter),
        ("lq", NodeKind::Limiter),
        ("m1", NodeKind::Mixer),
        ("m2", NodeKind::Mixer),
        ("c", NodeKind::Mixer),
        ("q", NodeKind::Mixer),
        ("o", NodeKind::PhysicalOutput),
        ("p", NodeKind::PhysicalOutput),
    ];
    const MONITOR_LINKS: &[(&str, &str)] = &[
        ("a", "m1"),
        ("b", "lb"),
        ("lb", "m1"),
        ("a", "la"),
        ("la", "m2"),
        ("b", "m2"),
        ("m1", "c"),
        ("m2", "c"),
        ("c", "o"),
        ("a", "lq"),
        ("lq", "q"),
        ("b", "q"),
        ("q", "p"),
    ];

    #[test]
    fn the_plan_does_not_depend_on_the_order_of_nodes_and_connections() {
        for (nodes, links) in [(ORDER_NODES, ORDER_LINKS), (MONITOR_NODES, MONITOR_LINKS)] {
            let reference = named_delays(&shuffled(nodes, links, 0)).unwrap();
            for seed in 1..60 {
                assert_eq!(
                    named_delays(&shuffled(nodes, links, seed)).unwrap(),
                    reference,
                    "seed {seed}"
                );
            }
        }
    }

    #[test]
    fn a_conflict_delays_only_the_feeds_it_involves() {
        // `a` and `b` meet again at `c` with opposite lead, so they must be
        // lined up at `m1` and `m2`. The monitor Mixer `q` sees them as two
        // unrelated sources and must leave them alone.
        let found = named_delays(&session(MONITOR_NODES, MONITOR_LINKS)).unwrap();
        let delay = |edge: &str| found.iter().find(|(name, _)| name == edge).unwrap().1;
        assert_eq!(delay("b>q"), 0, "{found:?}");
        assert_eq!(delay("lq>q"), 0, "{found:?}");
        // What the conflict does need: each dry copy waits for the tool.
        assert_eq!(delay("a>m1"), LIMITER as usize, "{found:?}");
        assert_eq!(delay("b>m2"), LIMITER as usize, "{found:?}");
    }

    #[test]
    fn a_second_chain_is_planned_on_its_own_whichever_mixer_comes_first() {
        // `c2` is fed by `m3`, which carries `b` dry and `z` through a
        // limiter, and by the lined-up `m1`, which carries `b` 240 late. Its
        // ties need no merge: `m3` waits 240 for `b` to match `m1`, and `z`
        // dry then waits for the tool and for that wait (480). The same
        // plan comes out of every ordering (the test above).
        let found = named_delays(&session(ORDER_NODES, ORDER_LINKS)).unwrap();
        let delay = |edge: &str| found.iter().find(|(name, _)| name == edge).unwrap().1;
        assert_eq!(delay("b>m3"), 0, "{found:?}");
        assert_eq!(delay("m3>c2"), LIMITER as usize, "{found:?}");
        assert_eq!(delay("z>c2"), 2 * LIMITER as usize, "{found:?}");
    }
}

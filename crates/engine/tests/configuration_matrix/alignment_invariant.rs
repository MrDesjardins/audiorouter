//! WP4 stage 4b, review round 1 (E): the alignment invariant, checked on every
//! graph of the generated corpora.
//!
//! After planning, every source that reaches a Mixer or Input Switch by
//! sound that can be heard arrives there at ONE time, however many feeds and
//! paths carry it. The check does not read the planner's own arrivals (a
//! maximum hides a split): it walks every audible path from each source to each
//! convergence and adds up what the path itself adds, the latency of every
//! tool on it (as `alignment_latency_samples` counts them) and the delay the
//! planner gave every feed it crosses, read from the prepared graph by edge ID.
//!
//! "Audible" follows the rules the compiler states and nothing else: a source
//! that is on, a connection whose matrix is not all zero, and a Mixer or
//! Input Switch that is on and gives the feed a volume that is not zero.
//!
//! Review 4b3 (item 6) tightened it three ways. The latency of a plugin and of
//! a FIR Filter is the one the planner was given (`alignment_facts`), not 0.
//! The arrivals are summed on the prepared paths the planner saw (unfed tools
//! are pruned before planning; reading the saved session reported splits that
//! never play). And each corpus states how many plans gave a feed a delay
//! (`Delays`): layers a and i carry only tools with no latency and plan none,
//! so the delay corpus below (random graphs with real plugin and FIR
//! latencies) is where delays are checked, including that none is needless: a
//! feed delayed by a plan must split some source when its delay is taken off.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use audiorouter_domain::EntityId;
use audiorouter_domain::{Edge, Node, NodeKind, Session};
use audiorouter_engine::{alignment_latency_samples, AlignmentFacts, AlignmentRule};

use crate::differential::noise_drive;
use crate::harness::{alignment_facts, compile_choosing, with_alignment_rule};

fn is_convergence(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Mixer | NodeKind::InputSwitch)
}

fn feeds_of<'a>(session: &'a Session, node: &Node) -> Vec<&'a Edge> {
    session
        .edges
        .iter()
        .filter(|edge| {
            edge.enabled && edge.destination_node == node.id && edge.destination_port != "sidechain"
        })
        .collect()
}

fn silenced(edge: &Edge) -> bool {
    edge.matrix.iter().all(|value| *value == 0.0)
}

fn lets_sound_through(convergence: &Node, edge: &Edge) -> bool {
    if convergence.kind == NodeKind::InputSwitch {
        // An off or bypassed Input Switch still passes its selected side (Q1).
        true
    } else if !convergence.enabled || convergence.bypass {
        false
    } else {
        audiorouter_domain::mixer_input_volume(convergence, &edge.source_node) != 0.0
    }
}

/// For each node: every distinct total time at which each source's sound can
/// leave it, over all audible paths.
type Times = BTreeMap<String, BTreeSet<i64>>;

/// The first convergence and source whose audible paths arrive at different
/// times, with the times.
fn first_split(
    session: &Session,
    delays: &HashMap<EntityId, usize>,
    facts: &HashMap<EntityId, AlignmentFacts>,
) -> Option<String> {
    let mut times: HashMap<&str, Times> = HashMap::new();
    let mut pending: Vec<&Node> = session.nodes.iter().collect();
    while !pending.is_empty() {
        let position = pending.iter().position(|node| {
            feeds_of(session, node)
                .iter()
                .all(|edge| times.contains_key(edge.source_node.as_str()))
        })?;
        let node = pending.remove(position);
        let feeds = feeds_of(session, node);
        if feeds.is_empty() {
            let mut own = Times::new();
            if node.enabled && !node.bypass {
                own.insert(node.id.as_str().to_owned(), BTreeSet::from([0]));
            }
            times.insert(node.id.as_str(), own);
            continue;
        }
        if !is_convergence(node.kind) {
            let mut out = if silenced(feeds[0]) {
                Times::new()
            } else {
                times[feeds[0].source_node.as_str()].clone()
            };
            // The latency the planner counted: a plugin reports its own, a FIR
            // Filter has its block only with its impulse response loaded.
            let added = i64::from(alignment_latency_samples(
                node,
                facts.get(&node.id).copied().unwrap_or_default(),
            ));
            for set in out.values_mut() {
                *set = set.iter().map(|time| time + added).collect();
            }
            times.insert(node.id.as_str(), out);
            continue;
        }
        let mut out = Times::new();
        for edge in feeds {
            if silenced(edge) || !lets_sound_through(node, edge) {
                continue;
            }
            let delay = delays.get(&edge.id).copied().unwrap_or(0) as i64;
            for (source, set) in &times[edge.source_node.as_str()] {
                out.entry(source.clone())
                    .or_default()
                    .extend(set.iter().map(|time| time + delay));
            }
        }
        if let Some((source, set)) = out.iter().find(|(_, set)| set.len() > 1) {
            return Some(format!("{}: source {source} arrives at {set:?}", node.name));
        }
        times.insert(node.id.as_str(), out);
    }
    None
}

/// The first split in any of the prepared paths.
fn first_split_in(
    paths: &[Session],
    delays: &HashMap<EntityId, usize>,
    facts: &HashMap<EntityId, AlignmentFacts>,
) -> Option<String> {
    paths
        .iter()
        .find_map(|path| first_split(path, delays, facts))
}

/// What one plan looked like.
enum Outcome {
    /// Refused (over budget, or a shape the compiler does not take): the
    /// invariant is about plans that were made.
    Refused,
    Planned {
        /// Some feed was given a delay.
        delayed: bool,
        /// Feeds whose delay no source needs (see `needless_delays`).
        needless: Vec<String>,
    },
}

/// Feeds delayed by a plan although nothing needs it: with the delay taken
/// off, every source still arrives at one time everywhere. A delay is needed
/// when a shared source or a conflict of the plan ties the feed to another;
/// taking it off then splits some source in two. Checked for the shared-source
/// rule only: the literal rule delays every feed on purpose.
fn needless_delays(
    paths: &[Session],
    delays: &HashMap<EntityId, usize>,
    facts: &HashMap<EntityId, AlignmentFacts>,
) -> Vec<String> {
    let mut needless = Vec::new();
    for (edge, delay) in delays.iter().filter(|(_, delay)| **delay > 0) {
        let mut without = delays.clone();
        without.insert(edge.clone(), 0);
        if first_split_in(paths, &without, facts).is_none() {
            needless.push(format!("{} (delay {delay})", edge.as_str()));
        }
    }
    needless.sort();
    needless
}

/// Plays the invariant over one session; `Err` names the split.
fn check(session: &Session, rule: AlignmentRule) -> Result<Outcome, String> {
    let drive = noise_drive(session);
    let Ok(compiled) = with_alignment_rule(rule, || compile_choosing(session, &drive, true, false))
    else {
        return Ok(Outcome::Refused);
    };
    let delays = compiled.set.planned_delays_for_differential_tests();
    let facts = alignment_facts(&compiled.session, &drive);
    // The plan is made on the prepared paths (unfed tools pruned, silent
    // sources silenced), so that is what the arrivals are summed on.
    let Some(mut paths) =
        audiorouter_engine::prepared_paths_for_differential_tests(&compiled.session)
    else {
        return Ok(Outcome::Refused);
    };
    // A path nothing receives is left out of the compile (F6), so it has no plan.
    paths.retain(|path| path.nodes.iter().any(crate::refusal::is_sink));
    if let Some(split) = first_split_in(&paths, &delays, &facts) {
        return Err(split);
    }
    let needless = if rule == AlignmentRule::SharedSource {
        needless_delays(&paths, &delays, &facts)
    } else {
        Vec::new()
    };
    Ok(Outcome::Planned {
        delayed: delays.values().any(|delay| *delay > 0),
        needless,
    })
}

/// How many plans of a corpus must give some feed a delay.
#[derive(Clone, Copy)]
enum Delays {
    /// None: the corpus carries only tools with no latency, so the planner has
    /// nothing to line up (a count that moves is a change worth reading).
    None,
    AtLeast(usize),
}

fn run(name: &str, delays: Delays, each: impl FnOnce(&mut dyn FnMut(Session))) {
    let (mut planned, mut graphs, mut refused, mut delayed) = (0usize, 0usize, 0usize, 0usize);
    let mut failures: Vec<String> = Vec::new();
    let mut needless_found: Vec<String> = Vec::new();
    each(&mut |session| {
        graphs += 1;
        for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
            match check(&session, rule) {
                Ok(Outcome::Planned {
                    delayed: some,
                    needless,
                }) => {
                    planned += 1;
                    delayed += usize::from(some);
                    if !needless.is_empty() && needless_found.len() < 5 {
                        needless_found.push(format!(
                            "{rule:?}: delay no source needs on {needless:?}\n{}",
                            crate::graph::describe(&session)
                        ));
                    }
                }
                Ok(Outcome::Refused) => refused += 1,
                Err(split) => {
                    if failures.len() < 5 {
                        failures.push(format!(
                            "{rule:?}: {split}\n{}",
                            crate::graph::describe(&session)
                        ));
                    }
                }
            }
        }
    });
    println!(
        "{name}: {graphs} graphs, {planned} plans checked ({delayed} with a delay), {refused} refused"
    );
    assert!(
        failures.is_empty(),
        "{name}: a source arrives at two times:\n{}",
        failures.join("\n")
    );
    assert!(
        needless_found.is_empty(),
        "{name}: a feed is delayed and nothing needs it:\n{}",
        needless_found.join("\n")
    );
    assert!(planned > 0, "{name}: nothing was planned");
    match delays {
        Delays::None => assert_eq!(
            delayed, 0,
            "{name}: this corpus has no latency tools, yet plans delayed feeds"
        ),
        Delays::AtLeast(floor) => assert!(
            delayed >= floor,
            "{name}: only {delayed} plans gave a feed a delay, expected {floor}: a run that plans nothing proves nothing about delays"
        ),
    }
}

#[test]
fn layer_b_every_source_arrives_at_one_time() {
    run("layer b", Delays::AtLeast(20), |each| {
        crate::layer_b::for_each_graph(each)
    });
}

macro_rules! shards {
    ($($test:ident: $name:literal, $walk:path, $shard:literal;)*) => {$(
        #[test]
        fn $test() {
            run(concat!($name, " shard ", $shard), Delays::None, |each| $walk($shard, each));
        }
    )*};
}

shards! {
    layer_a_shard_0_every_source_arrives_at_one_time: "layer a", crate::layer_a::for_each_graph, 0;
    layer_a_shard_1_every_source_arrives_at_one_time: "layer a", crate::layer_a::for_each_graph, 1;
    layer_a_shard_2_every_source_arrives_at_one_time: "layer a", crate::layer_a::for_each_graph, 2;
    layer_a_shard_3_every_source_arrives_at_one_time: "layer a", crate::layer_a::for_each_graph, 3;
    layer_i_shard_0_every_source_arrives_at_one_time: "layer i", crate::layer_i::for_each_graph, 0;
    layer_i_shard_1_every_source_arrives_at_one_time: "layer i", crate::layer_i::for_each_graph, 1;
    layer_i_shard_2_every_source_arrives_at_one_time: "layer i", crate::layer_i::for_each_graph, 2;
    layer_i_shard_3_every_source_arrives_at_one_time: "layer i", crate::layer_i::for_each_graph, 3;
}

/// `session` with the plugins and FIR Filters that really add latency: the
/// first Plugin becomes the stand-in the harness binds as a latent worker, the
/// second as one that answers like the runtime bridge (a quantum in its
/// pipeline), and every FIR Filter gets an impulse response, so the planner
/// counts their delays as it does in a product route. Without this the
/// corpora only carry the tools whose latency is in their settings.
fn with_real_latencies(session: &Session) -> Session {
    let mut session = session.clone();
    let mut names = ["latent", "pipelined"].into_iter();
    let plugins: Vec<EntityId> = session
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Plugin)
        .map(|node| node.id.clone())
        .collect();
    for old in plugins {
        let Some(new) = names.next() else { break };
        let new = EntityId::new(new);
        for node in session.nodes.iter_mut().filter(|node| node.id == old) {
            node.id = new.clone();
            node.name = new.as_str().to_owned();
        }
        for edge in &mut session.edges {
            if edge.source_node == old {
                edge.source_node = new.clone();
            }
            if edge.destination_node == old {
                edge.destination_node = new.clone();
            }
        }
    }
    for node in session
        .nodes
        .iter_mut()
        .filter(|node| node.kind == NodeKind::FirFilter)
    {
        node.parameters
            .insert("mediaId".into(), serde_json::json!("ir"));
    }
    session
}

/// How many graphs of the delay corpus there are: enough that the planner is
/// asked to line up a few hundred plans, with real plugin and FIR latencies.
const DELAY_SEEDS: std::ops::Range<u64> = 1_000..1_040;
const DELAY_CASES: usize = 300;

#[test]
fn random_graphs_with_real_plugin_and_fir_latencies_arrive_at_one_time() {
    // Plugin and FIR latencies are counted from the facts the harness gives
    // the planner; `check` reads the same ones. The run is pinned to a floor of
    // plans with a delay, so it cannot pass by planning nothing.
    run("delay corpus", Delays::AtLeast(300), |each| {
        for seed in DELAY_SEEDS {
            for case in 0..DELAY_CASES {
                let mut rng = crate::fuzz::case_rng(seed, case);
                each(with_real_latencies(&crate::layer_b::random_session(
                    &mut rng, false,
                )));
            }
        }
    });
}

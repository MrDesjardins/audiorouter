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
use std::collections::{BTreeMap, BTreeSet, HashMap};

use audiorouter_domain::{Edge, Node, NodeKind, Session};
use audiorouter_engine::{alignment_latency_samples, AlignmentFacts, AlignmentRule};

use crate::differential::noise_drive;
use crate::harness::{compile_choosing, with_alignment_rule};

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
    if !convergence.enabled || convergence.bypass {
        false
    } else if convergence.kind == NodeKind::InputSwitch {
        true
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
    delays: &HashMap<audiorouter_domain::EntityId, usize>,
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
            let added = i64::from(alignment_latency_samples(node, AlignmentFacts::default()));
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

/// Plays the invariant over one session; `Err` names the split.
fn check(session: &Session, rule: AlignmentRule) -> Result<bool, String> {
    let drive = noise_drive(session);
    let Ok(compiled) = with_alignment_rule(rule, || compile_choosing(session, &drive, true, false))
    else {
        // Refused (over budget, or a shape the compiler does not take): the
        // invariant is about plans that were made.
        return Ok(false);
    };
    let delays = compiled.set.planned_delays_for_differential_tests();
    match first_split(&compiled.session, &delays) {
        Some(split) => Err(split),
        None => Ok(true),
    }
}

fn run(name: &str, each: impl FnOnce(&mut dyn FnMut(Session))) {
    let (mut planned, mut graphs) = (0usize, 0usize);
    let mut failures: Vec<String> = Vec::new();
    each(&mut |session| {
        graphs += 1;
        for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
            match check(&session, rule) {
                Ok(true) => planned += 1,
                Ok(false) => {}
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
    println!("{name}: {graphs} graphs, {planned} plans checked");
    assert!(
        failures.is_empty(),
        "{name}: a source arrives at two times:\n{}",
        failures.join("\n")
    );
    assert!(planned > 0, "{name}: nothing was planned");
}

#[test]
fn layer_b_every_source_arrives_at_one_time() {
    run("layer b", |each| crate::layer_b::for_each_graph(each));
}

macro_rules! shards {
    ($($test:ident: $name:literal, $walk:path, $shard:literal;)*) => {$(
        #[test]
        fn $test() {
            run(concat!($name, " shard ", $shard), |each| $walk($shard, each));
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

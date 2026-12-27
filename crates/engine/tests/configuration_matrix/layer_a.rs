//! Layer (a): small graphs, every wiring, every state.
//!
//! Shapes: 1 to 2 sources, 0 to 3 tools, 0 to 2 Mixers, 1 to 2 outputs, with
//! every node on, off or bypassed. Wirings come from `generate::wiring_at`
//! (every acyclic wiring a user can draw, `draft.ts`), states from a
//! strength-3 covering array (every combination of states of any three nodes
//! appears), so a flag bug that needs three nodes in one state each is found
//! by every wiring that has them.
//!
//! The full product is too large for a debug run (see `COMPLETE_LIMIT`):
//! a unit (one shape, one order of tools and Mixers) is run completely when it
//! has at most `UNIT_BUDGET` graphs, and otherwise a fixed stride samples
//! `UNIT_BUDGET` of them, spread over every wiring and every flag row.
//! Nothing is random; the counts below are asserted, so a change in the
//! generator shows as a changed number. `AUDIOROUTER_FUZZ_SCALE` raises the
//! budget (by the scale), and the nightly job sets it.
//!
//! Not covered here: symmetric duplicates are not removed (two sources of
//! one kind with different levels are different graphs to the oracle);
//! inputs nothing is connected to are the `UNFED` units below, sampled
//! thinner; every node is stereo (widths are layer (f)).
use crate::fuzz;
use crate::generate::{build, covering_rows, orderings, wiring_at, wiring_count, Flag, Shape};
use crate::judge::Tally;
use audiorouter_domain::NodeKind;
use audiorouter_domain::Session;

/// Graphs per unit in a default run.
const UNIT_BUDGET: u64 = 500;
/// Graphs per unit for graphs with an input nothing is connected to.
const UNFED_BUDGET: u64 = 60;
/// How many `#[test]` functions share the work.
const SHARDS: usize = 4;

/// One shape in one order of tools and Mixers.
#[derive(Clone, Debug)]
pub struct Unit {
    pub shape: Shape,
    pub order: Vec<bool>,
    pub unfed: bool,
    pub wirings: u64,
    pub rows: u64,
    /// Graphs this unit runs.
    pub graphs: u64,
    /// Step between graph numbers (1: the unit is complete).
    pub stride: u64,
    /// Graphs run first: every wiring with every extra row (all on, and each
    /// node off alone). Zero when the unit is complete or too large for that.
    pub extras: u64,
}

/// Rows of a unit: first the extra rows (everything on, then each node off
/// alone), then the strength-3 covering array without the ones already listed.
pub fn rows_of(nodes: usize) -> Vec<Vec<Flag>> {
    let mut rows = vec![vec![Flag::On; nodes]];
    for off in 0..nodes {
        let mut row = vec![Flag::On; nodes];
        row[off] = Flag::Off;
        rows.push(row);
    }
    for row in covering_rows(nodes, 3) {
        if !rows.contains(&row) {
            rows.push(row);
        }
    }
    rows
}

/// How many leading rows of [`rows_of`] are the extra rows.
pub fn extra_rows(nodes: usize) -> u64 {
    nodes as u64 + 1
}

impl Unit {
    pub fn complete(&self) -> bool {
        self.stride == 1
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Every unit of the layer, in a fixed order.
pub fn units(scale: u64) -> Vec<Unit> {
    let mut units = Vec::new();
    for unfed in [false, true] {
        let budget = if unfed { UNFED_BUDGET } else { UNIT_BUDGET } * scale;
        for sources in 1..=2 {
            for tools in 0..=3 {
                for mixers in 0..=2 {
                    for outputs in 1..=2 {
                        let shape = Shape {
                            sources,
                            tools,
                            mixers,
                            outputs,
                        };
                        let rows = rows_of(shape.nodes()).len() as u64;
                        let extra = extra_rows(shape.nodes());
                        for order in orderings(shape) {
                            let wirings = wiring_count(shape, &order, unfed);
                            let total = wirings * rows;
                            let (graphs, stride, extras) = if total <= budget {
                                (total, 1, 0)
                            } else {
                                // Every wiring with every extra row, when that takes
                                // at most half the budget.
                                let extras = if wirings * extra <= budget / 2 {
                                    wirings * extra
                                } else {
                                    0
                                };
                                // A stride that shares no factor with the row
                                // count visits every row.
                                let mut stride = total.div_ceil(budget - extras);
                                while gcd(stride, rows) != 1 {
                                    stride += 1;
                                }
                                (extras + total.div_ceil(stride), stride, extras)
                            };
                            units.push(Unit {
                                shape,
                                order,
                                unfed,
                                wirings,
                                rows,
                                graphs,
                                stride,
                                extras,
                            });
                        }
                    }
                }
            }
        }
    }
    units
}

/// The (wiring number, row number) of graph `number` (`0 .. unit.graphs`).
pub fn position_of(unit: &Unit, number: u64) -> (u64, u64) {
    if number < unit.extras {
        let extra = extra_rows(unit.shape.nodes());
        return (number / extra, number % extra);
    }
    let index = (number - unit.extras) * unit.stride;
    (index / unit.rows, index % unit.rows)
}

/// Graph number `number` (`0 .. unit.graphs`) of `unit`.
pub fn graph_at(unit: &Unit, rows: &[Vec<Flag>], number: u64) -> Session {
    let (wiring, row) = position_of(unit, number);
    build(
        &wiring_at(unit.shape, &unit.order, unit.unfed, wiring),
        &rows[row as usize],
    )
}

/// Runs the graphs of `unit` whose position in the whole layer is `shard`
/// modulo `SHARDS`.
fn run_unit(unit: &Unit, shard: usize, position: &mut usize, tally: &mut Tally) {
    let rows = rows_of(unit.shape.nodes());
    for number in 0..unit.graphs {
        *position += 1;
        if *position % SHARDS != shard {
            continue;
        }
        let session = graph_at(unit, &rows, number);
        assert!(
            crate::graph::ui_buildable(&session),
            "a generated graph is not buildable in the UI: {}",
            serde_json::to_string(&session).unwrap()
        );
        tally.record(&session);
    }
}

/// Every graph of the sampled layer that shard `shard` (of 4) of a default
/// run plays, in order.
pub fn for_each_graph(shard: usize, mut each: impl FnMut(Session)) {
    let mut position = 0;
    for unit in units(fuzz::iterations(1) as u64) {
        let rows = rows_of(unit.shape.nodes());
        for number in 0..unit.graphs {
            position += 1;
            if position % SHARDS == shard {
                each(graph_at(&unit, &rows, number));
            }
        }
    }
}

fn run_shard(shard: usize) -> Tally {
    let scale = fuzz::iterations(1) as u64;
    let mut tally = Tally::default();
    let mut position = 0;
    for unit in units(scale) {
        run_unit(&unit, shard, &mut position, &mut tally);
    }
    tally
}

#[test]
fn plan_is_the_documented_size() {
    let units = units(1);
    let complete = units.iter().filter(|u| u.complete()).count();
    let total: u64 = units.iter().map(|u| u.graphs).sum();
    let wirings: u64 = units.iter().map(|u| u.wirings).sum();
    println!(
        "layer a: {} units, {complete} complete, {total} graphs run of {} possible ({wirings} wirings)",
        units.len(),
        units.iter().map(|u| u.wirings * u.rows).sum::<u64>(),
    );
    assert_eq!(units.len(), PLAN_UNITS);
    assert_eq!(complete, PLAN_COMPLETE_UNITS);
    assert_eq!(total, PLAN_GRAPHS);
}

pub const PLAN_UNITS: usize = 272;
pub const PLAN_COMPLETE_UNITS: usize = 15;
pub const PLAN_GRAPHS: u64 = 68_967;

fn shard_test(shard: usize) {
    let tally = run_shard(shard);
    println!(
        "layer a shard {shard}: {} graphs, {} played, {} judged channels, {} straight chains played by the single-chain compiler, {} refused (F7/F8), refused by {:?}",
        tally.graphs, tally.played, tally.counts.judged(), tally.single_played, tally.single_refused, tally.refused
    );
    tally.assert_clean(&format!("layer a shard {shard}"));
    if fuzz::iterations(1) == 1 {
        crate::counts::check(&format!("layer a shard {shard}"), &tally);
    }
    assert!(
        tally.played * 20 > tally.graphs,
        "too few graphs played to mean anything: {} of {}",
        tally.played,
        tally.graphs
    );
}

/// Rule (iii): an entry no generated graph matches is dead weight, or the
/// generator no longer reaches that shape. Cheap: no compiling.
#[test]
fn every_entry_matches_a_graph_of_this_layer() {
    let mut seen = std::collections::BTreeSet::new();
    for unit in units(1) {
        let rows = rows_of(unit.shape.nodes());
        for number in 0..unit.graphs {
            let session = graph_at(&unit, &rows, number);
            seen.extend(crate::judge::matching_entries(&session));
        }
    }
    let missing: Vec<_> = crate::gaps::ENTRIES
        .iter()
        .map(|entry| entry.id)
        .filter(|id| !seen.contains(id))
        .collect();
    // F10 needs an Input Switch, F19 a Recorder, F27 and F28 an Output Switch, and F23 a plugin (layers b and c); F11 needs more nodes (layer e); I1 needs a session with no output at all (layers c and f).
    assert_eq!(
        missing,
        vec!["F10", "F11", "F19", "F23", "F27", "F28", "F34", "F36", "F37", "F32", "I1",],
        "entries this layer does not reach"
    );
}

#[test]
fn layer_a_shard_0() {
    shard_test(0);
}
#[test]
fn layer_a_shard_1() {
    shard_test(1);
}
#[test]
fn layer_a_shard_2() {
    shard_test(2);
}
#[test]
fn layer_a_shard_3() {
    shard_test(3);
}

/// Straight chains are what the single-chain compiler takes, and the sample
/// above meets few of them, so they are enumerated whole here: one input, 0 to
/// 3 of {Gain, Mixer, Input Switch fed on side a, Input Switch fed on side b},
/// one output, every node on, off or bypassed.
const CHAIN_LINKS: [(NodeKind, &str); 4] = [
    (NodeKind::Gain, "in"),
    (NodeKind::Mixer, "in"),
    (NodeKind::InputSwitch, "a"),
    (NodeKind::InputSwitch, "b"),
];
pub const STRAIGHT_CHAINS: u64 = 16_965;

const CHAIN_SHARDS: usize = 4;

/// Graphs shard `shard` of the straight chains runs, counted without compiling.
fn chain_graphs(shard: usize) -> u64 {
    (0..=3usize)
        .map(|middle| {
            (0..CHAIN_LINKS.len().pow(middle as u32))
                .filter(|variant| variant % CHAIN_SHARDS == shard)
                .count() as u64
                * 3u64.pow(middle as u32 + 2)
        })
        .sum()
}

#[test]
fn the_straight_chain_shards_add_up() {
    assert_eq!(
        (0..CHAIN_SHARDS).map(chain_graphs).sum::<u64>(),
        STRAIGHT_CHAINS
    );
}

/// Every graph straight-chain shard `shard` runs, in order.
pub fn for_each_straight_chain(shard: usize, mut each: impl FnMut(Session)) {
    for middle in 0..=3usize {
        for variant in 0..CHAIN_LINKS.len().pow(middle as u32) {
            if variant % CHAIN_SHARDS != shard {
                continue;
            }
            let picks: Vec<(NodeKind, &str)> = (0..middle)
                .map(|slot| {
                    CHAIN_LINKS[variant / CHAIN_LINKS.len().pow(slot as u32) % CHAIN_LINKS.len()]
                })
                .collect();
            for states in 0..3usize.pow(middle as u32 + 2) {
                let mut nodes = vec![("s".to_owned(), NodeKind::PhysicalInput)];
                nodes.extend(
                    picks
                        .iter()
                        .enumerate()
                        .map(|(i, (kind, _))| (format!("c{i}"), *kind)),
                );
                nodes.push(("o".to_owned(), NodeKind::PhysicalOutput));
                let mut session = crate::graph::new_session(
                    nodes
                        .iter()
                        .map(|(id, kind)| crate::graph::node(id, *kind, 2))
                        .collect(),
                );
                for position in 0..=middle {
                    let from = nodes[position].0.clone();
                    let to = if position == middle {
                        "o".to_owned()
                    } else {
                        format!("{}.{}", nodes[position + 1].0, picks[position].1)
                    };
                    crate::graph::connect(&mut session, &from, &to);
                }
                for (index, (id, _)) in nodes.iter().enumerate() {
                    match states / 3usize.pow(index as u32) % 3 {
                        1 => crate::graph::set_flags(&mut session, id, false, false),
                        2 => crate::graph::set_flags(&mut session, id, true, true),
                        _ => {}
                    }
                }
                assert!(crate::graph::ui_buildable(&session));
                each(session);
            }
        }
    }
}

fn straight_chain_shard(shard: usize) {
    let mut tally = Tally::default();
    for_each_straight_chain(shard, |session| tally.record(&session));
    println!(
        "straight chains: {} graphs, {} played by both compilers or one, {} played by the single-chain compiler, {} refused by it (F7/F8)",
        tally.graphs, tally.played, tally.single_played, tally.single_refused
    );
    assert_eq!(tally.graphs, chain_graphs(shard));
    tally.assert_clean("straight chains");
    crate::counts::check(&format!("straight chains shard {shard}"), &tally);
}

#[test]
fn straight_chains_shard_0() {
    straight_chain_shard(0);
}
#[test]
fn straight_chains_shard_1() {
    straight_chain_shard(1);
}
#[test]
fn straight_chains_shard_2() {
    straight_chain_shard(2);
}
#[test]
fn straight_chains_shard_3() {
    straight_chain_shard(3);
}

/// What the selection of each unit covers, checked without compiling
/// anything: every row is used when the unit has room for them; the all-on
/// and each-node-off rows meet every wiring when the unit has room for that;
/// every pair of node states appears (strength 2, strength 3 comes from the
/// covering array); a complete unit holds every wiring and row.
#[test]
fn the_selection_covers_what_it_claims() {
    let (mut all_rows, mut every_wiring_with_extras, mut complete, mut units_seen) = (0, 0, 0, 0);
    for unit in units(1) {
        units_seen += 1;
        let nodes = unit.shape.nodes();
        let rows = rows_of(nodes);
        let mut used = vec![false; rows.len()];
        let mut pairs = std::collections::BTreeSet::new();
        let mut extras_for = std::collections::BTreeMap::<u64, u64>::new();
        for number in 0..unit.graphs {
            let (wiring, row) = position_of(&unit, number);
            assert!(
                wiring < unit.wirings && row < unit.rows,
                "{unit:?} #{number}"
            );
            used[row as usize] = true;
            if row < extra_rows(nodes) {
                *extras_for.entry(wiring).or_default() += 1;
            }
            for first in 0..nodes {
                for second in first + 1..nodes {
                    pairs.insert((
                        first,
                        second,
                        rows[row as usize][first],
                        rows[row as usize][second],
                    ));
                }
            }
        }
        if used.iter().all(|used| *used) {
            all_rows += 1;
        }
        // Strength 2: every pair of nodes in every pair of states.
        if nodes >= 2 && used.iter().all(|used| *used) {
            assert_eq!(
                pairs.len(),
                nodes * (nodes - 1) / 2 * 9,
                "{unit:?}: a pair of states is missing"
            );
        }
        if unit.extras > 0 {
            assert!(
                extras_for.len() as u64 == unit.wirings
                    && extras_for.values().all(|count| *count >= extra_rows(nodes)),
                "{unit:?}: not every wiring has every extra row"
            );
            every_wiring_with_extras += 1;
        }
        if unit.complete() {
            assert_eq!(unit.graphs, unit.wirings * unit.rows);
            complete += 1;
        }
    }
    println!(
        "layer a selection: {units_seen} units, {all_rows} use every row, {every_wiring_with_extras} give every wiring the all-on and each-node-off rows, {complete} are complete"
    );
    assert_eq!(
        (units_seen, all_rows, every_wiring_with_extras, complete),
        SELECTION
    );
}

pub const SELECTION: (usize, usize, usize, usize) = (272, 195, 16, 15);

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
use crate::generate::{build, covering_rows, orderings, wiring_at, wiring_count, Shape};
use crate::judge::Tally;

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
                        let rows = covering_rows(shape.nodes(), 3).len() as u64;
                        for order in orderings(shape) {
                            let wirings = wiring_count(shape, &order, unfed);
                            let total = wirings * rows;
                            let (graphs, stride) = if total <= budget {
                                (total, 1)
                            } else {
                                // A stride that shares no factor with the row
                                // count visits every row.
                                let mut stride = total.div_ceil(budget);
                                while gcd(stride, rows) != 1 {
                                    stride += 1;
                                }
                                (total.div_ceil(stride), stride)
                            };
                            units.push(Unit {
                                shape,
                                order,
                                unfed,
                                wirings,
                                rows,
                                graphs,
                                stride,
                            });
                        }
                    }
                }
            }
        }
    }
    units
}

/// Runs the graphs of `unit` whose position in the whole layer is `shard`
/// modulo `SHARDS`.
fn run_unit(unit: &Unit, shard: usize, position: &mut usize, tally: &mut Tally) {
    let rows = covering_rows(unit.shape.nodes(), 3);
    for number in 0..unit.graphs {
        *position += 1;
        if *position % SHARDS != shard {
            continue;
        }
        let index = number * unit.stride;
        let wiring = wiring_at(unit.shape, &unit.order, unit.unfed, index / unit.rows);
        let session = build(&wiring, &rows[(index % unit.rows) as usize]);
        assert!(
            crate::graph::ui_buildable(&session),
            "a generated graph is not buildable in the UI: {}",
            serde_json::to_string(&session).unwrap()
        );
        tally.record(&session);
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
pub const PLAN_GRAPHS: u64 = 68_992;

fn shard_test(shard: usize) {
    let tally = run_shard(shard);
    println!(
        "layer a shard {shard}: {} graphs, {} played, {} judged channels, refused by {:?}",
        tally.graphs, tally.played, tally.judged_channels, tally.refused
    );
    tally.assert_clean(&format!("layer a shard {shard}"));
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
        let rows = covering_rows(unit.shape.nodes(), 3);
        for number in 0..unit.graphs {
            let index = number * unit.stride;
            let wiring = wiring_at(unit.shape, &unit.order, unit.unfed, index / unit.rows);
            let session = build(&wiring, &rows[(index % unit.rows) as usize]);
            seen.extend(crate::judge::matching_entries(&session));
        }
    }
    let missing: Vec<_> = crate::gaps::ENTRIES
        .iter()
        .map(|entry| entry.id)
        .filter(|id| !seen.contains(id))
        .collect();
    // F10 needs an Input Switch and F19 a Recorder (layer c); F11 needs more nodes (layer e).
    assert_eq!(
        missing,
        vec!["F10", "F11", "F19"],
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

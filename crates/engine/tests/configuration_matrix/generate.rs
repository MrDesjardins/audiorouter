//! Making graphs a user can build.
//!
//! The exhaustive layer enumerates *wirings*: sources first, then tools and
//! Mixers in some order, then outputs, where every node takes its inputs from
//! nodes before it. That is every acyclic graph the UI lets a user draw, up to
//! the order the nodes were added (draft.ts `appendDraftConnection`: an input
//! takes one connection unless it belongs to a Mixer; fan-out is free; a
//! connection never closes a loop). Tools are Gains with their own level and
//! each Mixer input gets its own volume, so a missing or swapped input is
//! visible in the output.
use audiorouter_domain::{NodeKind, Session};

use crate::graph::{connect, new_session, node, set_flags, set_mixer_volume};

/// How many of each node a graph has.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Shape {
    pub sources: usize,
    pub tools: usize,
    pub mixers: usize,
    pub outputs: usize,
}

impl Shape {
    pub fn nodes(self) -> usize {
        self.sources + self.tools + self.mixers + self.outputs
    }

    pub fn middle(self) -> usize {
        self.tools + self.mixers
    }
}

/// The ways to interleave tools and Mixers: `true` marks a Mixer.
pub fn orderings(shape: Shape) -> Vec<Vec<bool>> {
    let length = shape.middle();
    (0u32..1 << length)
        .filter(|bits| bits.count_ones() as usize == shape.mixers)
        .map(|bits| (0..length).map(|i| bits >> i & 1 == 1).collect())
        .collect()
}

/// How many choices each node has for its inputs, in node order (middle nodes
/// then outputs). `unfed` allows a node with no input at all.
fn radices(shape: Shape, order: &[bool], unfed: bool) -> Vec<u64> {
    let mut radices = Vec::new();
    for (index, is_mixer) in order.iter().enumerate() {
        let earlier = (shape.sources + index) as u32;
        radices.push(if *is_mixer {
            (1u64 << earlier) - u64::from(!unfed)
        } else {
            u64::from(earlier) + u64::from(unfed)
        });
    }
    let before_outputs = (shape.sources + shape.middle()) as u64;
    for _ in 0..shape.outputs {
        radices.push(before_outputs + u64::from(unfed));
    }
    radices
}

/// How many wirings one ordering has.
pub fn wiring_count(shape: Shape, order: &[bool], unfed: bool) -> u64 {
    radices(shape, order, unfed).iter().product()
}

/// One wiring: for each node after the sources, the indexes of the nodes that
/// feed it. Node `i` is a source for `i < sources`, then the middle nodes,
/// then the outputs.
#[derive(Clone, Debug)]
pub struct Wiring {
    pub shape: Shape,
    pub order: Vec<bool>,
    pub inputs: Vec<Vec<usize>>,
}

/// Decodes wiring number `index` (`0 .. wiring_count`) of one ordering.
pub fn wiring_at(shape: Shape, order: &[bool], unfed: bool, mut index: u64) -> Wiring {
    let radices = radices(shape, order, unfed);
    let mut inputs = Vec::with_capacity(radices.len());
    for (position, radix) in radices.iter().enumerate() {
        let digit = index % radix;
        index /= radix;
        let is_mixer = order.get(position).copied().unwrap_or(false);
        inputs.push(if is_mixer {
            // A subset of the earlier nodes; without `unfed` the empty one is skipped.
            let mask = digit + u64::from(!unfed);
            (0..shape.sources + position)
                .filter(|bit| mask >> bit & 1 == 1)
                .collect()
        } else if unfed && digit == 0 {
            Vec::new()
        } else {
            vec![(digit - u64::from(unfed)) as usize]
        });
    }
    Wiring {
        shape,
        order: order.to_vec(),
        inputs,
    }
}

/// Which nodes are on, off or bypassed.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Flag {
    On,
    Off,
    Bypass,
}

pub const FLAGS: [Flag; 3] = [Flag::On, Flag::Off, Flag::Bypass];

/// A covering array of strength `strength` over `nodes` columns of three
/// states: every combination of states of any `strength` nodes appears in at
/// least one row. With `nodes <= strength` that is every row. Greedy and
/// deterministic, so the count is fixed and can be asserted.
pub fn covering_rows(nodes: usize, strength: usize) -> Vec<Vec<Flag>> {
    let states = FLAGS.len();
    if nodes <= strength {
        return (0..states.pow(nodes as u32))
            .map(|row| {
                (0..nodes)
                    .map(|column| FLAGS[row / states.pow(column as u32) % states])
                    .collect()
            })
            .collect();
    }
    // Every group of `strength` columns, and for each the states not yet seen.
    let groups = combinations(nodes, strength);
    let width = states.pow(strength as u32);
    let mut unseen = vec![vec![true; width]; groups.len()];
    let mut remaining = groups.len() * width;
    let mut rows = Vec::new();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize
    };
    let key = |row: &[usize], group: &[usize]| {
        group
            .iter()
            .fold(0, |acc, column| acc * states + row[*column])
    };
    while remaining > 0 {
        let mut best: Option<(usize, Vec<usize>)> = None;
        for _ in 0..64 {
            let row = (0..nodes).map(|_| next() % states).collect::<Vec<_>>();
            let gain = groups
                .iter()
                .zip(&unseen)
                .filter(|(group, seen)| seen[key(&row, group)])
                .count();
            if best.as_ref().is_none_or(|(most, _)| gain > *most) {
                best = Some((gain, row));
            }
        }
        let (_, row) = best.unwrap();
        for (group, seen) in groups.iter().zip(&mut unseen) {
            let slot = &mut seen[key(&row, group)];
            if *slot {
                *slot = false;
                remaining -= 1;
            }
        }
        rows.push(row.iter().map(|state| FLAGS[*state]).collect());
    }
    rows
}

fn combinations(n: usize, k: usize) -> Vec<Vec<usize>> {
    fn go(start: usize, n: usize, k: usize, current: &mut Vec<usize>, all: &mut Vec<Vec<usize>>) {
        if current.len() == k {
            all.push(current.clone());
            return;
        }
        for next in start..n {
            current.push(next);
            go(next + 1, n, k, current, all);
            current.pop();
        }
    }
    let mut all = Vec::new();
    go(0, n, k, &mut Vec::new(), &mut all);
    all
}

/// Node IDs for a wiring: `s0..`, `t0..`, `m0..`, `o0..`.
pub fn node_ids(wiring: &Wiring) -> Vec<String> {
    let shape = wiring.shape;
    let mut ids = (0..shape.sources)
        .map(|i| format!("s{i}"))
        .collect::<Vec<_>>();
    let (mut tool, mut mixer) = (0, 0);
    for is_mixer in &wiring.order {
        if *is_mixer {
            ids.push(format!("m{mixer}"));
            mixer += 1;
        } else {
            ids.push(format!("t{tool}"));
            tool += 1;
        }
    }
    ids.extend((0..shape.outputs).map(|i| format!("o{i}")));
    ids
}

/// The gain of tool number `index`: different for each, none unity.
const TOOL_GAINS_DB: [f64; 4] = [-6.0206, -3.0103, 2.0, -9.5424];
/// The percent of the Mixer input with this position; some are unity.
const MIXER_VOLUMES: [Option<f64>; 4] = [Some(50.0), None, Some(25.0), Some(75.0)];

/// Builds the session of a wiring with the given flags (one per node, in node
/// order).
pub fn build(wiring: &Wiring, flags: &[Flag]) -> Session {
    let ids = node_ids(wiring);
    let shape = wiring.shape;
    let mut nodes = Vec::new();
    let mut tool = 0;
    for (index, id) in ids.iter().enumerate() {
        let kind = if index < shape.sources {
            NodeKind::PhysicalInput
        } else if index < shape.sources + shape.middle() {
            if wiring.order[index - shape.sources] {
                NodeKind::Mixer
            } else {
                NodeKind::Gain
            }
        } else {
            NodeKind::PhysicalOutput
        };
        let mut created = node(id, kind, 2);
        if kind == NodeKind::Gain {
            created.parameters.insert(
                "gainDb".into(),
                serde_json::json!(TOOL_GAINS_DB[tool % TOOL_GAINS_DB.len()]),
            );
            tool += 1;
        }
        nodes.push(created);
    }
    let mut session = new_session(nodes);
    for (position, feeds) in wiring.inputs.iter().enumerate() {
        let destination = &ids[shape.sources + position];
        for (slot, feed) in feeds.iter().enumerate() {
            connect(&mut session, &ids[*feed], destination);
            if let Some(percent) = MIXER_VOLUMES[slot % MIXER_VOLUMES.len()] {
                if destination.starts_with('m') {
                    set_mixer_volume(&mut session, destination, &ids[*feed], percent);
                }
            }
        }
    }
    for (id, flag) in ids.iter().zip(flags) {
        match flag {
            Flag::On => {}
            Flag::Off => set_flags(&mut session, id, false, false),
            Flag::Bypass => set_flags(&mut session, id, true, true),
        }
    }
    session
}

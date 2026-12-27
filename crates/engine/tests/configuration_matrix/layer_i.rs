//! Layer (i): a covering array over wiring, node states and switch sides.
//!
//! Layer (a) enumerates every wiring but samples the states. This layer treats
//! the wiring itself as factors too, next to the states, so one array covers
//! them all:
//!
//! * **wiring factors**: the input of each tool, Recorder, Output Switch and
//!   output (one earlier node), the feed set of each Mixer (a bit per earlier
//!   node, not empty) and the two sides of each Input Switch;
//! * **state factors**: every node on, off or bypassed;
//! * **side factors**: the selected side of each switch, and which side each
//!   consumer of an Output Switch takes (a, b, or a for the first and b for the
//!   next).
//!
//! Every unit (sources, 1 to 3 middle nodes from Gain, Mixer, Recorder,
//! Input Switch and Output Switch, outputs) gets all pairs of factor values,
//! triples where that stays small. For a unit with few wirings, every wiring
//! is also run with everything on and with each node off alone.
//!
//! The coverage is checked without compiling (`the_arrays_cover_what_they_claim`):
//! the rows are decoded again and every wiring × wiring, wiring × state and
//! state × state pair (and triple, where claimed) must appear.
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use audiorouter_domain::{NodeKind, Session};

use crate::graph::{connect, find_mut, new_session, node, set_flags, set_mixer_volume};
use crate::judge::Tally;

const SHARDS: usize = 4;
/// A unit gets triples when that is at most this many value triples.
const TRIPLE_LIMIT: u64 = 2_500;
/// A unit with at most this many wirings also runs every wiring with all on
/// and each node off alone.
const EXTRAS_WIRING_LIMIT: u64 = 60;

const MIDDLE: [NodeKind; 5] = [
    NodeKind::Gain,
    NodeKind::Mixer,
    NodeKind::Recorder,
    NodeKind::InputSwitch,
    NodeKind::OutputSwitch,
];

/// What one factor decides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    Wiring,
    State,
    Side,
}

#[derive(Clone, Debug)]
pub struct Unit {
    pub sources: usize,
    pub middle: Vec<NodeKind>,
    pub outputs: usize,
}

impl Unit {
    fn nodes(&self) -> usize {
        self.sources + self.middle.len() + self.outputs
    }

    fn kind(&self, index: usize) -> NodeKind {
        if index < self.sources {
            NodeKind::PhysicalInput
        } else if index < self.sources + self.middle.len() {
            self.middle[index - self.sources]
        } else {
            NodeKind::PhysicalOutput
        }
    }

    fn id(&self, index: usize) -> String {
        if index < self.sources {
            format!("s{index}")
        } else if index < self.sources + self.middle.len() {
            format!("n{}", index - self.sources)
        } else {
            format!("o{}", index - self.sources - self.middle.len())
        }
    }

    /// The factors in order: (class, radix).
    pub fn factors(&self) -> Vec<(Class, u64)> {
        let mut factors = Vec::new();
        for index in self.sources..self.nodes() {
            let earlier = index.min(self.sources + self.middle.len()) as u64;
            match self.kind(index) {
                NodeKind::Mixer => factors.push((Class::Wiring, (1u64 << earlier) - 1)),
                NodeKind::InputSwitch => {
                    factors.push((Class::Wiring, earlier));
                    factors.push((Class::Wiring, earlier + 1));
                }
                _ => factors.push((Class::Wiring, earlier)),
            }
        }
        for _ in 0..self.nodes() {
            factors.push((Class::State, 3));
        }
        for kind in &self.middle {
            match kind {
                NodeKind::InputSwitch => factors.push((Class::Side, 2)),
                NodeKind::OutputSwitch => {
                    factors.push((Class::Side, 2));
                    factors.push((Class::Side, 3));
                }
                _ => {}
            }
        }
        factors
    }

    /// How many wirings (the product of the wiring factors).
    pub fn wirings(&self) -> u64 {
        self.factors()
            .iter()
            .filter(|(class, _)| *class == Class::Wiring)
            .map(|(_, radix)| radix)
            .product()
    }
}

/// Every unit, in a fixed order.
pub fn units() -> Vec<Unit> {
    let mut units = Vec::new();
    for length in 1..=3usize {
        for code in 0..MIDDLE.len().pow(length as u32) {
            let middle: Vec<NodeKind> = (0..length)
                .map(|position| MIDDLE[code / MIDDLE.len().pow(position as u32) % MIDDLE.len()])
                .collect();
            for sources in 1..=2 {
                for outputs in 1..=2 {
                    units.push(Unit {
                        sources,
                        middle: middle.clone(),
                        outputs,
                    });
                }
            }
        }
    }
    units
}

type Row = Vec<u64>;
/// The memo of covering arrays, by radices and strength.
type Memo = HashMap<(Vec<u64>, usize), Vec<Row>>;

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

/// How many value tuples of `strength` the radices have.
fn tuples(radices: &[u64], strength: usize) -> u64 {
    combinations(radices.len(), strength)
        .iter()
        .map(|group| group.iter().map(|factor| radices[*factor]).product::<u64>())
        .sum()
}

/// The strength a unit gets: 3 when that is small, otherwise 2.
fn strength_of(radices: &[u64]) -> usize {
    if tuples(radices, 3) <= TRIPLE_LIMIT {
        3
    } else {
        2
    }
}

/// A greedy, deterministic covering array of the given strength over factors
/// with the given radices. Memoised: units with the same radices share it.
fn covering(radices: &[u64], strength: usize) -> Vec<Row> {
    static CACHE: OnceLock<Mutex<Memo>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(rows) = cache.lock().unwrap().get(&(radices.to_vec(), strength)) {
        return rows.clone();
    }
    let groups = combinations(radices.len(), strength);
    let key = |row: &[u64], group: &[usize]| {
        group
            .iter()
            .fold(0usize, |acc, factor| acc * 1000 + row[*factor] as usize)
    };
    // The unseen value tuples of each group, as a set of keys.
    let mut unseen: Vec<std::collections::BTreeSet<usize>> = groups
        .iter()
        .map(|group| {
            let mut all = vec![0usize];
            for factor in group {
                all = all
                    .iter()
                    .flat_map(|prefix| {
                        (0..radices[*factor]).map(move |v| prefix * 1000 + v as usize)
                    })
                    .collect();
            }
            all.into_iter().collect()
        })
        .collect();
    let mut remaining: usize = unseen.iter().map(|set| set.len()).sum();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        seed >> 33
    };
    let mut rows = Vec::new();
    while remaining > 0 {
        let mut best: Option<(usize, Row)> = None;
        for _ in 0..24 {
            let row: Row = radices.iter().map(|radix| next() % radix).collect();
            let gain = groups
                .iter()
                .zip(&unseen)
                .filter(|(group, set)| set.contains(&key(&row, group)))
                .count();
            if best.as_ref().is_none_or(|(most, _)| gain > *most) {
                best = Some((gain, row));
            }
        }
        let (gain, mut row) = best.unwrap();
        if gain == 0 {
            // Aim at one unseen tuple directly.
            let (group, set) = groups
                .iter()
                .zip(&unseen)
                .find(|(_, set)| !set.is_empty())
                .unwrap();
            let mut wanted = *set.iter().next().unwrap();
            for factor in group.iter().rev() {
                row[*factor] = (wanted % 1000) as u64;
                wanted /= 1000;
            }
        }
        for (group, set) in groups.iter().zip(&mut unseen) {
            if set.remove(&key(&row, group)) {
                remaining -= 1;
            }
        }
        rows.push(row);
    }
    cache
        .lock()
        .unwrap()
        .insert((radices.to_vec(), strength), rows.clone());
    rows
}

/// The rows of one unit and the strength they claim.
pub fn rows_of(unit: &Unit) -> (Vec<Row>, usize) {
    let radices: Vec<u64> = unit.factors().iter().map(|(_, radix)| *radix).collect();
    let strength = strength_of(&radices);
    (covering(&radices, strength), strength)
}

/// Rows added for a unit with few wirings: every wiring with all on and each
/// node off alone, all sides at their first choice.
fn extra_rows(unit: &Unit) -> Vec<Row> {
    if unit.wirings() > EXTRAS_WIRING_LIMIT {
        return Vec::new();
    }
    let factors = unit.factors();
    let wiring_factors: Vec<usize> = (0..factors.len())
        .filter(|factor| factors[*factor].0 == Class::Wiring)
        .collect();
    let first_state = wiring_factors.len();
    let mut rows = Vec::new();
    for wiring in 0..unit.wirings() {
        let mut rest = wiring;
        let mut base: Row = vec![0; factors.len()];
        for factor in &wiring_factors {
            base[*factor] = rest % factors[*factor].1;
            rest /= factors[*factor].1;
        }
        rows.push(base.clone());
        for off in 0..unit.nodes() {
            let mut row = base.clone();
            row[first_state + off] = 1;
            rows.push(row);
        }
    }
    rows
}

/// Builds the session of one row.
pub fn build(unit: &Unit, row: &[u64]) -> Session {
    let factors = unit.factors();
    let first_state = factors
        .iter()
        .position(|(class, _)| *class == Class::State)
        .unwrap();
    let first_side = first_state + unit.nodes();
    let nodes = (0..unit.nodes())
        .map(|index| node(&unit.id(index), unit.kind(index), 2))
        .collect();
    let mut session = new_session(nodes);
    // Walk the wiring factors in node order.
    let mut factor = 0;
    let mut side_factor = first_side;
    let mut switch_sides: HashMap<usize, (u64, u64)> = HashMap::new();
    for index in unit.sources..unit.nodes() {
        if unit.kind(index) == NodeKind::OutputSwitch {
            switch_sides.insert(index, (row[side_factor], row[side_factor + 1]));
            side_factor += 2;
        } else if unit.kind(index) == NodeKind::InputSwitch {
            side_factor += 1;
        }
    }
    side_factor = first_side;
    // Output Switch consumers seen so far, to alternate sides.
    let mut consumed: HashMap<usize, usize> = HashMap::new();
    let mut from = |session: &mut Session, upstream: usize, to: &str| {
        let id = unit.id(upstream);
        if unit.kind(upstream) == NodeKind::OutputSwitch {
            let (_, mode) = switch_sides[&upstream];
            let count = consumed.entry(upstream).or_default();
            let side = match mode {
                0 => "a",
                1 => "b",
                _ => {
                    if *count == 0 {
                        "a"
                    } else {
                        "b"
                    }
                }
            };
            *count += 1;
            connect(session, &format!("{id}.{side}"), to);
        } else {
            connect(session, &id, to);
        }
    };
    let mut tool_number = 0;
    for index in unit.sources..unit.nodes() {
        let id = unit.id(index);
        match unit.kind(index) {
            NodeKind::Mixer => {
                let mask = row[factor] + 1;
                factor += 1;
                let mut slot = 0;
                for upstream in 0..index.min(unit.sources + unit.middle.len()) {
                    if mask >> upstream & 1 == 1 {
                        from(&mut session, upstream, &id);
                        let percent = [Some(50.0), None, Some(25.0), Some(75.0)][slot % 4];
                        if let Some(percent) = percent {
                            set_mixer_volume(&mut session, &id, &unit.id(upstream), percent);
                        }
                        slot += 1;
                    }
                }
            }
            NodeKind::InputSwitch => {
                let a = row[factor] as usize;
                let b = row[factor + 1] as usize;
                factor += 2;
                from(&mut session, a, &format!("{id}.a"));
                if b > 0 {
                    from(&mut session, b - 1, &format!("{id}.b"));
                }
                if row[side_factor] == 1 {
                    find_mut(&mut session, &id)
                        .parameters
                        .insert("selected".into(), serde_json::json!("b"));
                }
                side_factor += 1;
            }
            kind => {
                let upstream = row[factor] as usize;
                factor += 1;
                from(&mut session, upstream, &id);
                if kind == NodeKind::Gain {
                    let gain = [-6.0206, -3.0103, 2.0, -9.5424][tool_number % 4];
                    find_mut(&mut session, &id)
                        .parameters
                        .insert("gainDb".into(), serde_json::json!(gain));
                    tool_number += 1;
                }
                if kind == NodeKind::OutputSwitch {
                    if row[side_factor] == 1 {
                        find_mut(&mut session, &id)
                            .parameters
                            .insert("selected".into(), serde_json::json!("b"));
                    }
                    side_factor += 2;
                }
            }
        }
    }
    for index in 0..unit.nodes() {
        match row[first_state + index] {
            1 => set_flags(&mut session, &unit.id(index), false, false),
            2 => set_flags(&mut session, &unit.id(index), true, true),
            _ => {}
        }
    }
    session
}

/// Every graph of a unit: the covering rows, then the extras.
fn graphs_of(unit: &Unit) -> Vec<Session> {
    let (rows, _) = rows_of(unit);
    rows.iter()
        .chain(extra_rows(unit).iter())
        .map(|row| build(unit, row))
        .collect()
}

/// Counts of the whole layer: (units, units with triples, graphs, covering
/// rows, extra rows).
pub fn plan() -> (usize, usize, u64, u64, u64) {
    let units = units();
    let mut triples = 0;
    let (mut rows, mut extras) = (0u64, 0u64);
    for unit in &units {
        let (covering, strength) = rows_of(unit);
        if strength == 3 {
            triples += 1;
        }
        rows += covering.len() as u64;
        extras += extra_rows(unit).len() as u64;
    }
    (units.len(), triples, rows + extras, rows, extras)
}

/// Units, units with triples, graphs, covering rows, extra rows.
pub const PLAN: (usize, usize, u64, u64, u64) = (620, 76, 50_213, 26_096, 24_117);

fn run_shard(shard: usize) -> Tally {
    let mut tally = Tally::default();
    let mut position = 0usize;
    for unit in units() {
        for session in graphs_of(&unit) {
            position += 1;
            if position % SHARDS != shard {
                continue;
            }
            assert!(
                crate::graph::ui_buildable(&session),
                "a generated graph is not buildable in the UI: {}",
                serde_json::to_string(&session).unwrap()
            );
            tally.record(&session);
        }
    }
    tally
}

fn shard_test(shard: usize) {
    let tally = run_shard(shard);
    println!(
        "layer i shard {shard}: {} graphs, {} played, refused by {:?}",
        tally.graphs, tally.played, tally.refused
    );
    tally.assert_clean(&format!("layer i shard {shard}"));
}

#[test]
fn layer_i_shard_0() {
    shard_test(0);
}
#[test]
fn layer_i_shard_1() {
    shard_test(1);
}
#[test]
fn layer_i_shard_2() {
    shard_test(2);
}
#[test]
fn layer_i_shard_3() {
    shard_test(3);
}

/// The coverage is read back from the rows, without compiling anything: for
/// every unit, every pair of factors shows every pair of values (wiring ×
/// wiring, wiring × state, state × state, and the side factors), and every
/// triple where the unit claims triples.
#[test]
fn the_arrays_cover_what_they_claim() {
    let mut pairs = std::collections::BTreeMap::<&str, u64>::new();
    let mut triples_units = 0;
    for unit in units() {
        let factors = unit.factors();
        let (rows, strength) = rows_of(&unit);
        let seen = |group: &[usize]| {
            let mut set = std::collections::BTreeSet::new();
            for row in &rows {
                set.insert(group.iter().map(|f| row[*f]).collect::<Vec<_>>());
            }
            set
        };
        for group in combinations(factors.len(), 2) {
            let want: u64 = group.iter().map(|f| factors[*f].1).product();
            assert_eq!(
                seen(&group).len() as u64,
                want,
                "{unit:?}: pair of factors {group:?} is not fully covered"
            );
            let name = match (factors[group[0]].0, factors[group[1]].0) {
                (Class::Wiring, Class::Wiring) => "wiring x wiring",
                (Class::Wiring, Class::State) | (Class::State, Class::Wiring) => "wiring x state",
                (Class::State, Class::State) => "state x state",
                _ => "with a side",
            };
            *pairs.entry(name).or_default() += want;
        }
        if strength == 3 {
            triples_units += 1;
            for group in combinations(factors.len(), 3) {
                let want: u64 = group.iter().map(|f| factors[*f].1).product();
                assert_eq!(
                    seen(&group).len() as u64,
                    want,
                    "{unit:?}: triple of factors {group:?} is not fully covered"
                );
            }
        }
    }
    println!("layer i pairs checked: {pairs:?}, {triples_units} units with triples");
    for class in [
        "wiring x wiring",
        "wiring x state",
        "state x state",
        "with a side",
    ] {
        assert!(pairs.get(class).copied().unwrap_or(0) > 0, "{class}");
    }
    let (units, triples, graphs, rows, extras) = plan();
    println!("layer i plan: {units} units, {triples} with triples, {graphs} graphs ({rows} covering rows, {extras} extra)");
    assert_eq!(PLAN, (units, triples, graphs, rows, extras));
}

/// An entry the layer is meant to reach: it matches a graph here, or says why.
#[test]
fn the_layer_reaches_the_recorder_and_switch_gaps() {
    let mut seen = std::collections::BTreeSet::new();
    for unit in units() {
        for session in graphs_of(&unit) {
            seen.extend(crate::judge::matching_entries(&session));
        }
    }
    for id in ["F10", "F19", "F27", "F28"] {
        assert!(seen.contains(id), "{id} is not reached by layer i");
    }
}

/// Lists every failing graph of the layer, one smallest example for each class
/// and shape (the kinds in order). Run it with
/// `cargo test -p audiorouter-engine --test configuration_matrix survey -- --ignored --nocapture`.
#[test]
#[ignore]
fn survey() {
    use crate::judge::{judge_full, Judgement};
    let mut groups: std::collections::BTreeMap<String, (usize, String, usize)> = Default::default();
    let mut all = Vec::new();
    for unit in units() {
        for session in graphs_of(&unit) {
            if let Some(want) = std::env::var_os("SURVEY_QUIRK") {
                if let (Judgement::Played { quirks, .. }, _) = judge_full(&session) {
                    if quirks.contains(want.to_str().unwrap()) {
                        all.push(format!(
                            "{} {}",
                            session.nodes.len() + session.edges.len(),
                            crate::graph::describe(&session)
                        ));
                    }
                }
                continue;
            }
            if let (Judgement::Failed(failure), _) = judge_full(&session) {
                let key = match &failure {
                    crate::judge::Failure::PlaysDespiteEntry(ids) => {
                        format!("PlaysDespiteEntry {ids:?}")
                    }
                    other => format!("{} {:?}", other.class(), other)
                        .chars()
                        .take(60)
                        .collect(),
                };
                all.push(format!("{key} {}", crate::graph::describe(&session)));
                let size = session.nodes.len() + session.edges.len();
                let entry = groups.entry(key).or_insert((0, String::new(), usize::MAX));
                entry.0 += 1;
                if size < entry.2 {
                    entry.1 = format!("{failure:?}\n   {}", crate::graph::describe(&session));
                    entry.2 = size;
                }
            }
        }
    }
    if let Some(path) = std::env::var_os("SURVEY_OUT") {
        std::fs::write(path, all.join("\n")).unwrap();
    }
    for (key, (count, example, _)) in groups {
        println!("SURVEY {count}x {key}\n   {example}");
    }
}

//! Layer (b): seeded random graphs, larger than layer (a) can enumerate.
//!
//! Up to 4 sources, 8 middle nodes (at most 5 tools, 3 Mixers, 2 Input
//! Switches, 2 Output Switches and 3 Recorders) and 4 outputs. Tools, Mixers,
//! switches and Recorders may be mono or stereo, because the UI gives an
//! inserted node the width of the port it follows (`draft.ts`
//! `insertDraftMixer`, `insertDraftProcessor`). Mixer volumes include 0 %,
//! connections may be disabled, either side of a switch may be used, and
//! nodes may be off or bypassed. Wiring follows `appendDraftConnection`: an
//! input takes one connection unless it is a Mixer's, fan-out is free, and a
//! connection never closes a loop (here: it only reaches back to earlier
//! nodes). A graph that `ui_buildable` rejects is discarded and redrawn.
//!
//! A failure prints the seed, the case number and the smallest session that
//! still fails in the same way (see [`shrink`]), as JSON. Replay one case with
//! `fuzz::case_rng(seed, case)`.
//!
//! `AUDIOROUTER_FUZZ_SCALE` multiplies the number of cases (nightly), and
//! `AUDIOROUTER_MATRIX_SEED=<number>` adds one more seed, printed in the
//! summary, so a nightly run explores new graphs and can be replayed.
use audiorouter_domain::{NodeKind, Session};

use crate::fuzz::{self, Rng};
use crate::graph::{
    connect, describe, is_generator, new_session, node, role, set_flags, set_mixer_volume,
    sink_kinds, source_kinds, tool_kinds, ui_buildable, Role,
};
use crate::judge::{judge, matching_entries, Failure, Judgement};

/// Fixed seeds; each runs `CASES` cases.
pub const SEEDS: [u64; 3] = [0x00C0_FFEE, 0x0A0D_10FE, 0x5EED_0003];
pub const CASES: usize = 400;

const GAINS_DB: [f64; 4] = [-6.0206, -3.0103, 2.0, -9.5424];
const VOLUMES: [f64; 5] = [0.0, 25.0, 50.0, 75.0, 100.0];

/// A seed as written in `AUDIOROUTER_MATRIX_SEED`: decimal (`20261226`) or
/// hex (`0xC0FFEE`). Anything else is an error, never a silent default: a
/// run that quietly drops the seed it was asked to replay proves nothing.
pub fn parse_seed(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse::<u64>(),
    };
    parsed.map_err(|error| {
        format!(
            "AUDIOROUTER_MATRIX_SEED {text:?} is neither a decimal nor a 0x hex number ({error})"
        )
    })
}

/// The seeds of this run: the fixed ones, and the nightly one if set. A blank
/// variable counts as unset; any other value that is not a number stops the
/// run.
pub fn seeds() -> Vec<u64> {
    let mut all = SEEDS.to_vec();
    if let Some(text) = std::env::var("AUDIOROUTER_MATRIX_SEED")
        .ok()
        .filter(|text| !text.trim().is_empty())
    {
        let extra = parse_seed(&text).unwrap_or_else(|message| panic!("{message}"));
        println!("configuration matrix: extra seed {extra} (AUDIOROUTER_MATRIX_SEED)");
        all.push(extra);
    }
    all
}

/// One random session. `clean` redraws until no known gap applies, so every
/// graph must play.
pub fn random_session(rng: &mut Rng, clean: bool) -> Session {
    loop {
        let session = draw(rng);
        if ui_buildable(&session) && (!clean || matching_entries(&session).is_empty()) {
            return session;
        }
    }
}

fn width(rng: &mut Rng) -> u8 {
    if rng.one_in(4) {
        1
    } else {
        2
    }
}

fn draw(rng: &mut Rng) -> Session {
    let sources = rng.range(1, 4);
    let middle = rng.range(0, 8);
    let sinks = rng.range(1, 4);
    let mut nodes = Vec::new();
    for index in 0..sources {
        let kind = if rng.one_in(6) {
            *rng.pick(&source_kinds())
        } else {
            NodeKind::PhysicalInput
        };
        let source_width = if is_generator(kind) { 2 } else { width(rng) };
        nodes.push(node(&format!("s{index}"), kind, source_width));
    }
    let (mut tools, mut mixers, mut input_switches, mut output_switches, mut recorders) =
        (0, 0, 0, 0, 0);
    for index in 0..middle {
        let kind = match rng.below(12) {
            0..=2 if mixers < 3 => {
                mixers += 1;
                NodeKind::Mixer
            }
            3 if input_switches < 2 => {
                input_switches += 1;
                NodeKind::InputSwitch
            }
            4 if output_switches < 2 => {
                output_switches += 1;
                NodeKind::OutputSwitch
            }
            5 | 6 if recorders < 3 => {
                recorders += 1;
                NodeKind::Recorder
            }
            _ if tools < 5 => {
                tools += 1;
                if rng.one_in(2) {
                    NodeKind::Gain
                } else {
                    *rng.pick(&tool_kinds())
                }
            }
            _ => continue,
        };
        let mut created = node(&format!("t{index}"), kind, width(rng));
        if kind == NodeKind::Gain {
            created
                .parameters
                .insert("gainDb".into(), serde_json::json!(*rng.pick(&GAINS_DB)));
        }
        nodes.push(created);
    }
    let first_sink = nodes.len();
    for index in 0..sinks {
        let kind = if rng.one_in(5) {
            *rng.pick(&sink_kinds())
        } else {
            NodeKind::PhysicalOutput
        };
        nodes.push(node(&format!("o{index}"), kind, width(rng)));
    }
    let ids: Vec<String> = nodes.iter().map(|n| n.id.as_str().to_owned()).collect();
    let kinds: Vec<NodeKind> = nodes.iter().map(|n| n.kind).collect();
    let mut session = new_session(nodes);
    for position in sources..ids.len() {
        // Anything before this node that is not an output can feed it.
        let earlier: Vec<usize> = (0..position.min(first_sink))
            .filter(|&i| role(kinds[i]) != Role::Sink)
            .collect();
        if earlier.is_empty() || rng.one_in(12) {
            continue;
        }
        let count = match kinds[position] {
            NodeKind::Mixer => rng.range(1, earlier.len().min(4)),
            NodeKind::InputSwitch => rng.range(1, earlier.len().min(2)),
            _ => 1,
        };
        let mut chosen: Vec<usize> = Vec::new();
        while chosen.len() < count {
            let candidate = *rng.pick(&earlier);
            if !chosen.contains(&candidate) {
                chosen.push(candidate);
            }
        }
        let first_side = rng.one_in(2);
        for (order, from) in chosen.into_iter().enumerate() {
            // An Output Switch feeds from one side or the other.
            let origin = if kinds[from] == NodeKind::OutputSwitch {
                format!("{}.{}", ids[from], if rng.one_in(2) { "a" } else { "b" })
            } else {
                ids[from].clone()
            };
            // An Input Switch takes one connection a side.
            let target = if kinds[position] == NodeKind::InputSwitch {
                let a = (order == 0) == first_side;
                format!("{}.{}", ids[position], if a { "a" } else { "b" })
            } else {
                ids[position].clone()
            };
            connect(&mut session, &origin, &target);
            if kinds[position] == NodeKind::Mixer {
                set_mixer_volume(
                    &mut session,
                    &ids[position],
                    &ids[from],
                    *rng.pick(&VOLUMES),
                );
            }
        }
        if kinds[position] == NodeKind::InputSwitch && rng.one_in(2) {
            find_mut_selected(&mut session, &ids[position]);
        }
    }
    for edge in &mut session.edges {
        if rng.one_in(15) {
            edge.enabled = false;
        }
    }
    for id in &ids {
        match rng.below(10) {
            0 => set_flags(&mut session, id, false, false),
            1 => set_flags(&mut session, id, true, true),
            _ => {}
        }
    }
    session
}

/// Selects side b of a switch (the UI saves `"selected": "b"`).
fn find_mut_selected(session: &mut Session, id: &str) {
    crate::graph::find_mut(session, id)
        .parameters
        .insert("selected".into(), serde_json::json!("b"));
}

/// Every smaller session reachable in one step: a node removed with its
/// connections, a tool removed with its feed joined to its consumers (a
/// contracted chain), a connection removed, a flag turned back on, a kind
/// reset to Gain, a width reset to stereo, a matrix reset to the default.
fn steps(session: &Session) -> Vec<Session> {
    let mut found = Vec::new();
    for index in 0..session.nodes.len() {
        let mut candidate = session.clone();
        let id = candidate.nodes.remove(index).id;
        candidate
            .edges
            .retain(|edge| edge.source_node != id && edge.destination_node != id);
        found.push(candidate);
    }
    // Contract: remove a one-in one-out node and join its neighbours.
    for node in &session.nodes {
        if !matches!(role(node.kind), Role::Tool | Role::Recorder) {
            continue;
        }
        let id = node.id.clone();
        let incoming: Vec<_> = session
            .edges
            .iter()
            .filter(|e| e.destination_node == id)
            .collect();
        let outgoing: Vec<_> = session
            .edges
            .iter()
            .filter(|e| e.source_node == id)
            .collect();
        if let [feed] = incoming.as_slice() {
            let mut candidate = session.clone();
            candidate
                .edges
                .retain(|e| e.source_node != id && e.destination_node != id);
            candidate.nodes.retain(|n| n.id != id);
            for out in &outgoing {
                let from = format!("{}.{}", feed.source_node.as_str(), feed.source_port);
                let to = format!("{}.{}", out.destination_node.as_str(), out.destination_port);
                connect(&mut candidate, &from, &to);
            }
            found.push(candidate);
        }
    }
    for index in 0..session.edges.len() {
        let mut candidate = session.clone();
        candidate.edges.remove(index);
        found.push(candidate);
    }
    for node in &session.nodes {
        if !node.enabled || node.bypass {
            let mut candidate = session.clone();
            set_flags(&mut candidate, node.id.as_str(), true, false);
            found.push(candidate);
        }
        if matches!(role(node.kind), Role::Tool) && node.kind != NodeKind::Gain {
            let mut candidate = session.clone();
            let id = node.id.as_str().to_owned();
            let reset = crate::graph::node(&id, NodeKind::Gain, node.ports[0].channels);
            *crate::graph::find_mut(&mut candidate, &id) = reset;
            found.push(candidate);
        }
        if node.ports.iter().any(|port| port.channels == 1)
            && !matches!(role(node.kind), Role::Source | Role::Sink)
        {
            let mut candidate = session.clone();
            let id = node.id.as_str().to_owned();
            for port in &mut crate::graph::find_mut(&mut candidate, &id).ports {
                port.channels = 2;
            }
            found.push(candidate);
        }
    }
    found
}

/// The smallest session, found by taking [`steps`] while the failure keeps
/// the same signature (class, and the entry, fault or run it names).
pub fn shrink(mut session: Session, signature: &str) -> Session {
    let still_fails = |candidate: &Session| {
        ui_buildable(candidate)
            && matches!(judge(candidate), Judgement::Failed(f) if f.signature() == signature)
    };
    loop {
        let size = |s: &Session| s.nodes.len() * 4 + s.edges.len();
        let next = steps(&session)
            .into_iter()
            .find(|candidate| size(candidate) <= size(&session) && still_fails(candidate));
        match next {
            Some(smaller) if size(&smaller) < size(&session) || differs(&smaller, &session) => {
                session = smaller;
            }
            _ => return session,
        }
    }
}

/// Whether a same-size candidate is a real simplification (a flag, kind or
/// width reset) rather than the same session again.
fn differs(a: &Session, b: &Session) -> bool {
    serde_json::to_string(a).ok() != serde_json::to_string(b).ok()
}

fn report(seed: u64, case: usize, session: Session, failure: &Failure) -> ! {
    let original = session.clone();
    let signature = failure.signature();
    let small = shrink(session, &signature);
    panic!(
        "configuration matrix (random) failed: {failure:?}\nseed {seed} ({seed:#x}) case {case}\nsignature: {signature}\n\
         original session ({} nodes, {} edges): {}\n{}\n\
         smallest session with the same signature ({} nodes, {} edges): {}\n{}",
        original.nodes.len(),
        original.edges.len(),
        describe(&original),
        serde_json::to_string(&original).unwrap(),
        small.nodes.len(),
        small.edges.len(),
        describe(&small),
        serde_json::to_string(&small).unwrap()
    );
}

/// The random graphs of the fixed seeds (not the nightly one), in order.
pub fn for_each_graph(mut each: impl FnMut(Session)) {
    for seed in SEEDS {
        for case in 0..CASES {
            each(random_session(&mut fuzz::case_rng(seed, case), false));
        }
    }
}

/// What a batch of random graphs did.
#[derive(Debug, Default)]
pub struct Batch {
    pub played: usize,
    pub refused: usize,
    pub quirks: usize,
}

fn run_seed(seed: u64, clean: bool) -> Batch {
    let mut batch = Batch::default();
    for case in 0..fuzz::iterations(CASES) {
        let mut rng = fuzz::case_rng(seed, case);
        let session = random_session(&mut rng, clean);
        match judge(&session) {
            Judgement::Played { quirks, .. } => {
                batch.played += 1;
                batch.quirks += usize::from(!quirks.is_empty());
            }
            Judgement::Refused { .. } if !clean => batch.refused += 1,
            Judgement::Refused { entries, .. } => {
                panic!(
                    "a clean graph was refused ({entries:?}): {}",
                    describe(&session)
                )
            }
            Judgement::Failed(failure) => report(seed, case, session, &failure),
        }
    }
    batch
}

/// The graphs of the default seeds, played and refused (760 refused before WP4
/// stage 4c: F2 to F10, F18 and the rest closed; 70 are nothing-receives or
/// over a limit; the 3 dry-copy-beside-plugin graphs play since F42 closed),
/// so a test can assert them and a plan can quote them.
pub const ANY_PLAYED: usize = 1130;
pub const ANY_REFUSED: usize = 70;

/// Any buildable graph: it plays right, or a named gap explains the refusal.
#[test]
fn random_graphs_play_right_or_hit_a_known_gap() {
    let mut total = Batch::default();
    let all = seeds();
    for seed in &all {
        let batch = run_seed(*seed, false);
        total.played += batch.played;
        total.refused += batch.refused;
        total.quirks += batch.quirks;
    }
    println!(
        "layer b (any): {} played ({} of them with a known wrong-audio quirk), {} refused with a known gap",
        total.played, total.quirks, total.refused
    );
    assert!(
        total.played > 0 && total.refused > 0,
        "a layer that never plays or never refuses tests nothing"
    );
    if all.len() == SEEDS.len() && fuzz::iterations(CASES) == CASES {
        assert_eq!(
            (total.played, total.refused),
            (ANY_PLAYED, ANY_REFUSED),
            "layer b (any) counts changed: update the constants and the plan"
        );
    }
}

/// Graphs no gap matches: every one must play, and play right.
#[test]
fn random_graphs_no_gap_matches_all_play() {
    let mut played = 0;
    let all = seeds();
    for seed in &all {
        played += run_seed(*seed, true).played;
    }
    println!("layer b (clean): {played} played");
    assert_eq!(played, all.len() * fuzz::iterations(CASES));
}

#[test]
fn a_seed_is_read_as_decimal_or_hex_and_anything_else_is_an_error() {
    assert_eq!(parse_seed("20261226"), Ok(20_261_226));
    assert_eq!(parse_seed(" 3735928559 "), Ok(0xDEAD_BEEF));
    assert_eq!(parse_seed("0xDEADBEEF"), Ok(0xDEAD_BEEF));
    assert_eq!(parse_seed("0Xc0ffee"), Ok(0x00C0_FFEE));
    for bad in [
        "",
        "0x",
        "deadbeef",
        "12ab",
        "-1",
        "0xZZ",
        "1.5",
        "99999999999999999999",
    ] {
        assert!(parse_seed(bad).is_err(), "{bad:?} must be refused");
    }
}

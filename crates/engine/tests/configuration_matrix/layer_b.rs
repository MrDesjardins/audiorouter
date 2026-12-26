//! Layer (b): seeded random graphs, larger than layer (a) can enumerate.
//!
//! Up to 4 sources, 5 tools (any tool kind), 3 Mixers and 4 outputs, mono or
//! stereo nodes, random Mixer volumes and random on/off/bypass flags. Wiring
//! follows the UI rules in `ui/src/draft.ts` (`appendDraftConnection`): an
//! input takes one connection unless it is a Mixer's, fan-out is free, and a
//! connection never closes a loop (here: it only reaches back to earlier
//! nodes). A graph that `ui_buildable` rejects is discarded and redrawn.
//!
//! A failure prints the seed, the case number and the smallest session that
//! still fails in the same way (see [`shrink`]), as JSON. Replay one case with
//! `fuzz::case_rng(seed, case)`.
//!
//! `AUDIOROUTER_FUZZ_SCALE` multiplies the number of cases (nightly).
use audiorouter_domain::{NodeKind, Session};

use crate::fuzz::{self, Rng};
use crate::graph::{
    connect, describe, is_generator, new_session, node, role, set_flags, set_mixer_volume,
    sink_kinds, source_kinds, tool_kinds, ui_buildable, Role,
};
use crate::judge::{judge, matching_entries, Failure, Judgement};

/// Fixed seeds; each runs `CASES` cases.
const SEEDS: [u64; 3] = [0x00C0_FFEE, 0x0A0D_10FE, 0x5EED_0003];
const CASES: usize = 400;

const GAINS_DB: [f64; 4] = [-6.0206, -3.0103, 2.0, -9.5424];
const VOLUMES: [f64; 4] = [25.0, 50.0, 75.0, 100.0];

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
    let mut mixers = 0;
    for index in 0..sources {
        let kind = if rng.one_in(6) {
            *rng.pick(&source_kinds())
        } else {
            NodeKind::PhysicalInput
        };
        let source_width = if is_generator(kind) { 2 } else { width(rng) };
        nodes.push(node(&format!("s{index}"), kind, source_width));
    }
    let mut tools = 0;
    for index in 0..middle {
        // At most three Mixers and five tools.
        let want_mixer = mixers < 3 && rng.one_in(3);
        if want_mixer || tools >= 5 {
            if mixers >= 3 {
                continue;
            }
            nodes.push(node(&format!("m{mixers}"), NodeKind::Mixer, 2));
            mixers += 1;
        } else {
            let kind = if rng.one_in(2) {
                NodeKind::Gain
            } else {
                *rng.pick(&tool_kinds())
            };
            // Only a plugin card is mono (see `ui_buildable`).
            let tool_width = if kind == NodeKind::Plugin {
                width(rng)
            } else {
                2
            };
            let mut created = node(&format!("t{index}"), kind, tool_width);
            if kind == NodeKind::Gain {
                created
                    .parameters
                    .insert("gainDb".into(), serde_json::json!(*rng.pick(&GAINS_DB)));
            }
            nodes.push(created);
            tools += 1;
        }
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
        let count = if kinds[position] == NodeKind::Mixer {
            rng.range(1, earlier.len().min(4))
        } else {
            1
        };
        let mut chosen: Vec<usize> = Vec::new();
        while chosen.len() < count {
            let candidate = *rng.pick(&earlier);
            if !chosen.contains(&candidate) {
                chosen.push(candidate);
            }
        }
        for from in chosen {
            connect(&mut session, &ids[from], &ids[position]);
            if kinds[position] == NodeKind::Mixer {
                set_mixer_volume(
                    &mut session,
                    &ids[position],
                    &ids[from],
                    *rng.pick(&VOLUMES),
                );
            }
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

/// The smallest session, found by removing nodes and connections and turning
/// flags back on, that still fails in the way `class` names.
pub fn shrink(mut session: Session, class: &str) -> Session {
    let still_fails = |candidate: &Session| {
        ui_buildable(candidate)
            && matches!(judge(candidate), Judgement::Failed(f) if f.class() == class)
    };
    loop {
        let mut smaller = None;
        for index in 0..session.nodes.len() {
            let mut candidate = session.clone();
            let id = candidate.nodes.remove(index).id;
            candidate
                .edges
                .retain(|edge| edge.source_node != id && edge.destination_node != id);
            if still_fails(&candidate) {
                smaller = Some(candidate);
                break;
            }
        }
        if smaller.is_none() {
            for index in 0..session.edges.len() {
                let mut candidate = session.clone();
                candidate.edges.remove(index);
                if still_fails(&candidate) {
                    smaller = Some(candidate);
                    break;
                }
            }
        }
        if smaller.is_none() {
            for index in 0..session.nodes.len() {
                if session.nodes[index].enabled && !session.nodes[index].bypass {
                    continue;
                }
                let mut candidate = session.clone();
                let id = candidate.nodes[index].id.as_str().to_owned();
                set_flags(&mut candidate, &id, true, false);
                if still_fails(&candidate) {
                    smaller = Some(candidate);
                    break;
                }
            }
        }
        match smaller {
            Some(next) => session = next,
            None => return session,
        }
    }
}

fn report(seed: u64, case: usize, session: Session, failure: &Failure) -> ! {
    let small = shrink(session, failure.class());
    panic!(
        "configuration matrix (random) failed: {failure:?}\nseed {seed:#x} case {case}\nsmallest session: {}\n{}",
        describe(&small),
        serde_json::to_string(&small).unwrap()
    );
}

fn run_seed(seed: u64, clean: bool) -> (usize, usize) {
    let (mut played, mut refused) = (0, 0);
    for case in 0..fuzz::iterations(CASES) {
        let mut rng = fuzz::case_rng(seed, case);
        let session = random_session(&mut rng, clean);
        match judge(&session) {
            Judgement::Played { .. } => played += 1,
            Judgement::Refused { .. } if !clean => refused += 1,
            Judgement::Refused { entries, .. } => {
                panic!(
                    "a clean graph was refused ({entries:?}): {}",
                    describe(&session)
                )
            }
            Judgement::Failed(failure) => report(seed, case, session, &failure),
        }
    }
    (played, refused)
}

/// Any buildable graph: it plays right, or a named gap explains the refusal.
#[test]
fn random_graphs_play_right_or_hit_a_known_gap() {
    let (mut played, mut refused) = (0, 0);
    for seed in SEEDS {
        let (p, r) = run_seed(seed, false);
        played += p;
        refused += r;
    }
    println!("layer b (any): {played} played, {refused} refused with a known gap");
    assert!(
        played > 0 && refused > 0,
        "a layer that never plays or never refuses tests nothing"
    );
}

/// Graphs no gap matches: every one must play, and play right.
#[test]
fn random_graphs_no_gap_matches_all_play() {
    let mut played = 0;
    for seed in SEEDS {
        played += run_seed(seed, true).0;
    }
    println!("layer b (clean): {played} played");
    assert_eq!(played, SEEDS.len() * fuzz::iterations(CASES));
}

//! Layer (c): every kind of node, in every position a route can put it.
//!
//! The list of kinds is `NodeKind::ALL`; what a kind does in a route is
//! `graph::role`, an exhaustive `match` with no `_` arm. A new `NodeKind`
//! therefore fails to compile until it has a role, and then gets every
//! template of that role below, in each of the states on, off and bypassed
//! (AGENTS.md: a new kind is not finished until the matrix passes with it).
//! Plugins and instruments run on stand-in workers (`harness::bindings`).
//!
//! Each template is one layout (a row of `positions`). The first template of
//! a role is its *baseline*, the simplest route that uses the kind; with the
//! kind on it must play, not merely avoid wrong sound.
//!
//! Companion nodes are always: `p`, `r` (inputs), `g`, `h` (Gain), `m`, `n`
//! (Mixers), `o`, `q` (outputs).
use audiorouter_domain::{NodeKind, Session};
use std::collections::BTreeMap;

use crate::gaps::build;
use crate::graph::{describe, role, ui_buildable, Role};
use crate::judge::{judge, Failure, Judgement, Tally};

use NodeKind::{Gain, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

/// A layout with the subject `x` of kind `kind`, and a name for messages.
type Template = (&'static str, fn(NodeKind) -> Session);

fn at(nodes: &[(&str, NodeKind)], links: &[(&str, &str)], flags: &[(&str, bool, bool)]) -> Session {
    build(nodes, links, flags)
}

const SOURCE: &[Template] = &[
    ("alone", |k| at(&[("x", k), ("o", Out)], &[("x", "o")], &[])),
    ("fan-out", |k| {
        at(
            &[("x", k), ("o", Out), ("q", Out)],
            &[("x", "o"), ("x", "q")],
            &[],
        )
    }),
    ("through a tool", |k| {
        at(
            &[("x", k), ("g", Gain), ("h", Gain), ("o", Out)],
            &[("x", "g"), ("g", "h"), ("h", "o")],
            &[],
        )
    }),
    ("Mixer with a microphone", |k| {
        at(
            &[("x", k), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("x", "m"), ("p", "m"), ("m", "o")],
            &[],
        )
    }),
    ("Mixer, second input", |k| {
        at(
            &[("p", Mic), ("x", k), ("m", Mixer), ("o", Out)],
            &[("p", "m"), ("x", "m"), ("m", "o")],
            &[],
        )
    }),
    ("Mixer with a second of its kind", |k| {
        at(
            &[("x", k), ("p", k), ("m", Mixer), ("o", Out)],
            &[("x", "m"), ("p", "m"), ("m", "o")],
            &[],
        )
    }),
    ("tool, then Mixer", |k| {
        at(
            &[("x", k), ("g", Gain), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("x", "g"), ("g", "m"), ("p", "m"), ("m", "o")],
            &[],
        )
    }),
    ("Mixer, fan-out", |k| {
        at(
            &[("x", k), ("p", Mic), ("m", Mixer), ("o", Out), ("q", Out)],
            &[("x", "m"), ("p", "m"), ("m", "o"), ("m", "q")],
            &[],
        )
    }),
    ("connected Mixers, first", |k| {
        at(
            &[
                ("x", k),
                ("p", Mic),
                ("r", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("x", "m"), ("p", "m"), ("m", "n"), ("r", "n"), ("n", "o")],
            &[],
        )
    }),
    ("connected Mixers, second", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("x", k),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("p", "m"), ("r", "m"), ("m", "n"), ("x", "n"), ("n", "o")],
            &[],
        )
    }),
    ("connected Mixers, fan-out", |k| {
        at(
            &[
                ("x", k),
                ("p", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
                ("q", Out),
            ],
            &[("x", "m"), ("p", "m"), ("m", "n"), ("n", "o"), ("m", "q")],
            &[],
        )
    }),
];

const TOOL: &[Template] = &[
    ("only tool", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("x", "o")],
            &[],
        )
    }),
    ("middle of a chain", |k| {
        at(
            &[("p", Mic), ("g", Gain), ("x", k), ("h", Gain), ("o", Out)],
            &[("p", "g"), ("g", "x"), ("x", "h"), ("h", "o")],
            &[],
        )
    }),
    ("two of its kind in a row", |k| {
        at(
            &[("p", Mic), ("x", k), ("g", k), ("o", Out)],
            &[("p", "x"), ("x", "g"), ("g", "o")],
            &[],
        )
    }),
    ("before a Mixer", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("m", Mixer), ("o", Out)],
            &[("p", "x"), ("x", "m"), ("r", "m"), ("m", "o")],
            &[],
        )
    }),
    ("after a Mixer", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("x", k), ("o", Out)],
            &[("p", "m"), ("r", "m"), ("m", "x"), ("x", "o")],
            &[],
        )
    }),
    ("on one of two inputs", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("x", k),
                ("g", Gain),
                ("m", Mixer),
                ("o", Out),
            ],
            &[("p", "x"), ("x", "m"), ("r", "g"), ("g", "m"), ("m", "o")],
            &[],
        )
    }),
    ("between two Mixers", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("m", Mixer),
                ("x", k),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("p", "m"), ("m", "x"), ("x", "n"), ("r", "n"), ("n", "o")],
            &[],
        )
    }),
    ("before connected Mixers", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("x", k),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("p", "x"), ("x", "m"), ("m", "n"), ("r", "n"), ("n", "o")],
            &[],
        )
    }),
    ("fan-out after it", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out), ("q", Out)],
            &[("p", "x"), ("x", "o"), ("x", "q")],
            &[],
        )
    }),
    ("fan-out after it and a Mixer", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("m", Mixer),
                ("x", k),
                ("o", Out),
                ("q", Out),
            ],
            &[("p", "m"), ("r", "m"), ("m", "x"), ("x", "o"), ("x", "q")],
            &[],
        )
    }),
];

const SINK: &[Template] = &[
    ("alone", |k| at(&[("p", Mic), ("x", k)], &[("p", "x")], &[])),
    ("beside an output", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("p", "o")],
            &[],
        )
    }),
    ("two of its kind", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", k)],
            &[("p", "x"), ("p", "o")],
            &[],
        )
    }),
    ("after a tool", |k| {
        at(
            &[("p", Mic), ("g", Gain), ("x", k)],
            &[("p", "g"), ("g", "x")],
            &[],
        )
    }),
    ("after a Mixer", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("x", k)],
            &[("p", "m"), ("r", "m"), ("m", "x")],
            &[],
        )
    }),
    ("after a Mixer, beside an output", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("x", k), ("o", Out)],
            &[("p", "m"), ("r", "m"), ("m", "x"), ("m", "o")],
            &[],
        )
    }),
    ("after connected Mixers", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("n", Mixer), ("x", k)],
            &[("p", "m"), ("m", "n"), ("r", "n"), ("n", "x")],
            &[],
        )
    }),
];

const MIXER: &[Template] = &[
    ("two inputs", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("r", "x"), ("x", "o")],
            &[],
        )
    }),
    ("one input", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("x", "o")],
            &[],
        )
    }),
    ("after a tool, before a tool", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("g", Gain),
                ("x", k),
                ("h", Gain),
                ("o", Out),
            ],
            &[("p", "g"), ("g", "x"), ("r", "x"), ("x", "h"), ("h", "o")],
            &[],
        )
    }),
    ("fan-out", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("o", Out), ("q", Out)],
            &[("p", "x"), ("r", "x"), ("x", "o"), ("x", "q")],
            &[],
        )
    }),
    ("first of two connected", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("n", Mixer), ("o", Out)],
            &[("p", "x"), ("x", "n"), ("r", "n"), ("n", "o")],
            &[],
        )
    }),
    ("second of two connected", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("x", k), ("o", Out)],
            &[("p", "m"), ("m", "x"), ("r", "x"), ("x", "o")],
            &[],
        )
    }),
    ("three connected", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("m", Mixer),
                ("x", k),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("p", "m"), ("m", "x"), ("r", "x"), ("x", "n"), ("n", "o")],
            &[],
        )
    }),
];

const INPUT_SWITCH: &[Template] = &[
    ("two inputs", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("o", Out)],
            &[("p", "x.a"), ("r", "x.b"), ("x", "o")],
            &[],
        )
    }),
    ("one input on both sides", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x.a"), ("p", "x.b"), ("x", "o")],
            &[],
        )
    }),
    ("one side only", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x.a"), ("x", "o")],
            &[],
        )
    }),
    ("other side only", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x.b"), ("x", "o")],
            &[],
        )
    }),
    ("with a tool on each side", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("g", Gain),
                ("h", Gain),
                ("x", k),
                ("o", Out),
            ],
            &[
                ("p", "g"),
                ("r", "h"),
                ("g", "x.a"),
                ("h", "x.b"),
                ("x", "o"),
            ],
            &[],
        )
    }),
    ("then a Mixer", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("s", Mic),
                ("x", k),
                ("m", Mixer),
                ("o", Out),
            ],
            &[
                ("p", "x.a"),
                ("r", "x.b"),
                ("x", "m"),
                ("s", "m"),
                ("m", "o"),
            ],
            &[],
        )
    }),
    ("after a Mixer", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("s", Mic),
                ("m", Mixer),
                ("x", k),
                ("o", Out),
            ],
            &[
                ("p", "m"),
                ("r", "m"),
                ("m", "x.a"),
                ("s", "x.b"),
                ("x", "o"),
            ],
            &[],
        )
    }),
    ("fan-out", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("o", Out), ("q", Out)],
            &[("p", "x.a"), ("r", "x.b"), ("x", "o"), ("x", "q")],
            &[],
        )
    }),
];

const OUTPUT_SWITCH: &[Template] = &[
    ("two outputs", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out), ("q", Out)],
            &[("p", "x"), ("x.a", "o"), ("x.b", "q")],
            &[],
        )
    }),
    ("one side only", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("x.a", "o")],
            &[],
        )
    }),
    ("other side only", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("x.b", "o")],
            &[],
        )
    }),
    ("a tool on a side", |k| {
        at(
            &[("p", Mic), ("x", k), ("g", Gain), ("o", Out), ("q", Out)],
            &[("p", "x"), ("x.a", "g"), ("g", "o"), ("x.b", "q")],
            &[],
        )
    }),
    ("after a Mixer", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("m", Mixer),
                ("x", k),
                ("o", Out),
                ("q", Out),
            ],
            &[
                ("p", "m"),
                ("r", "m"),
                ("m", "x"),
                ("x.a", "o"),
                ("x.b", "q"),
            ],
            &[],
        )
    }),
    ("a side into a Mixer", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("x", k),
                ("m", Mixer),
                ("o", Out),
                ("q", Out),
            ],
            &[
                ("p", "x"),
                ("x.a", "m"),
                ("r", "m"),
                ("m", "o"),
                ("x.b", "q"),
            ],
            &[],
        )
    }),
    ("both sides into one Mixer", |k| {
        at(
            &[("p", Mic), ("x", k), ("m", Mixer), ("o", Out)],
            &[("p", "x"), ("x.a", "m"), ("x.b", "m"), ("m", "o")],
            &[],
        )
    }),
];

const RECORDER: &[Template] = &[
    ("end of a route", |k| {
        at(&[("p", Mic), ("x", k)], &[("p", "x")], &[])
    }),
    ("pass-through", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("x", "o")],
            &[],
        )
    }),
    ("beside an output", |k| {
        at(
            &[("p", Mic), ("x", k), ("o", Out)],
            &[("p", "x"), ("p", "o")],
            &[],
        )
    }),
    ("after a tool", |k| {
        at(
            &[("p", Mic), ("g", Gain), ("x", k), ("o", Out)],
            &[("p", "g"), ("g", "x"), ("x", "o")],
            &[],
        )
    }),
    ("after a Mixer, pass-through", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("x", k), ("o", Out)],
            &[("p", "m"), ("r", "m"), ("m", "x"), ("x", "o")],
            &[],
        )
    }),
    ("after a Mixer, end", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("m", Mixer), ("x", k)],
            &[("p", "m"), ("r", "m"), ("m", "x")],
            &[],
        )
    }),
    ("before a Mixer", |k| {
        at(
            &[("p", Mic), ("r", Mic), ("x", k), ("m", Mixer), ("o", Out)],
            &[("p", "x"), ("x", "m"), ("r", "m"), ("m", "o")],
            &[],
        )
    }),
    ("connected Mixers", |k| {
        at(
            &[
                ("p", Mic),
                ("r", Mic),
                ("m", Mixer),
                ("x", k),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("p", "m"), ("m", "x"), ("x", "n"), ("r", "n"), ("n", "o")],
            &[],
        )
    }),
];

/// The templates of a role, and the number that must play with everything on
/// (the baseline: the first).
fn templates(kind: NodeKind) -> &'static [Template] {
    match role(kind) {
        Role::Source => SOURCE,
        Role::Tool => TOOL,
        Role::Sink => SINK,
        Role::Mixer => MIXER,
        Role::InputSwitch => INPUT_SWITCH,
        Role::OutputSwitch => OUTPUT_SWITCH,
        Role::Recorder => RECORDER,
    }
}

/// The three states of the subject.
const STATES: [(&str, bool, bool); 3] = [
    ("on", true, false),
    ("off", false, false),
    ("bypassed", true, true),
];

/// Every graph of the layer with a name, in a fixed order.
pub fn all_cases() -> Vec<(String, Session)> {
    let mut cases = Vec::new();
    for kind in NodeKind::ALL {
        for (position, make) in templates(kind) {
            for (state, enabled, bypass) in STATES {
                cases.push((
                    format!("{kind:?} / {position} / {state}"),
                    with_state(make(kind), enabled, bypass),
                ));
            }
        }
    }
    cases
}

fn with_state(mut session: Session, enabled: bool, bypass: bool) -> Session {
    crate::graph::set_flags(&mut session, "x", enabled, bypass);
    session
}

#[derive(Default)]
struct PerKind {
    graphs: u64,
    played: u64,
    refused: BTreeMap<&'static str, u64>,
}

fn run_kinds(kinds: &[NodeKind]) -> Vec<(NodeKind, PerKind)> {
    let mut results = Vec::new();
    let mut tally = Tally::default();
    for &kind in kinds {
        let mut kind_results = PerKind::default();
        for (position, make) in templates(kind) {
            for (state, enabled, bypass) in STATES {
                let session = with_state(make(kind), enabled, bypass);
                assert!(
                    ui_buildable(&session),
                    "{kind:?} / {position} / {state} is not a graph the UI can build: {}",
                    describe(&session)
                );
                kind_results.graphs += 1;
                match judge(&session) {
                    Judgement::Played { .. } => kind_results.played += 1,
                    Judgement::Refused { entries, .. } => {
                        for id in entries {
                            *kind_results.refused.entry(id).or_default() += 1;
                        }
                    }
                    Judgement::Failed(failure) => {
                        tally.failure_count += 1;
                        tally.failures.insert(
                            "failure",
                            (
                                session.clone(),
                                Failure::Other(format!(
                                    "{kind:?} / {position} / {state}: {failure:?}"
                                )),
                            ),
                        );
                        eprintln!(
                            "{kind:?} / {position} / {state}: {failure:?}\n   {}",
                            describe(&session)
                        );
                    }
                }
                // The baseline, with the subject on, must play.
                if *position == templates(kind)[0].0 && enabled && !bypass {
                    // Sinks and Recorders may legitimately start with nothing
                    // after them; the baseline of each role is chosen to play.
                    assert!(
                        matches!(judge(&session), Judgement::Played { .. }),
                        "{kind:?} does not play in its baseline position ({position}): {}",
                        describe(&session)
                    );
                }
            }
        }
        results.push((kind, kind_results));
    }
    tally.assert_clean("layer c");
    results
}

fn report(results: &[(NodeKind, PerKind)]) -> (u64, u64) {
    let (mut graphs, mut played) = (0, 0);
    for (kind, result) in results {
        println!(
            "layer c {kind:?}: {} graphs, {} played, refused {:?}",
            result.graphs, result.played, result.refused
        );
        graphs += result.graphs;
        played += result.played;
    }
    (graphs, played)
}

/// Splits `NodeKind::ALL` so the shards run in parallel.
fn shard(index: usize, of: usize) -> Vec<NodeKind> {
    NodeKind::ALL
        .iter()
        .copied()
        .enumerate()
        .filter(|(position, _)| position % of == index)
        .map(|(_, kind)| kind)
        .collect()
}

fn check_shard(index: usize) -> (u64, u64) {
    let results = run_kinds(&shard(index, 3));
    report(&results)
}

#[test]
fn layer_c_shard_0() {
    check_shard(0);
}

#[test]
fn layer_c_shard_1() {
    check_shard(1);
}

#[test]
fn layer_c_shard_2() {
    check_shard(2);
}

/// Every kind has templates, every template is buildable, and the total is
/// the documented size.
#[test]
fn layer_c_covers_every_kind_with_the_documented_count() {
    let mut total = 0;
    for kind in NodeKind::ALL {
        let count = templates(kind).len() * STATES.len();
        assert!(count >= 3 * 7, "{kind:?} has too few positions: {count}");
        total += count;
    }
    println!("layer c: {} kinds, {total} graphs", NodeKind::ALL.len());
    assert_eq!(total, LAYER_C_GRAPHS);
}

pub const LAYER_C_GRAPHS: usize = 1110;

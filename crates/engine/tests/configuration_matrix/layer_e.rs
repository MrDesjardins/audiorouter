//! Layer (e): limits, at N and at N+1.
//!
//! Each limit is NFR-12 or a constant in `crates/engine` / `crates/domain`.
//! At N the route must compile (and play where the audio can settle in the
//! harness's 24 quanta); at N+1 it must be refused, the refusal must be one
//! the gap table names (`F11`, intended), and the message the user sees is
//! printed so WP5 can judge whether it names the limit (finding F12).
use audiorouter_domain::{
    validate_session, NodeKind, Session, MAX_EDGES_PER_SESSION, MAX_NODES_PER_SESSION,
};

use crate::gaps::build;
use crate::graph::{connect, describe, find_mut, new_session, node, set_mixer_volume};
use crate::harness::{compile_multi, drive_all};
use crate::judge::{judge, matching_entries, Judgement};

use NodeKind::{Delay, Gain, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

/// `count` inputs into one Mixer, then one output.
pub fn mixer_inputs(count: usize) -> Session {
    let mut nodes = vec![node("m", Mixer, 2), node("o", Out, 2)];
    nodes.extend((0..count).map(|i| node(&format!("s{i}"), Mic, 2)));
    let mut session = new_session(nodes);
    for i in 0..count {
        connect(&mut session, &format!("s{i}"), "m");
        set_mixer_volume(&mut session, "m", &format!("s{i}"), 50.0);
    }
    connect(&mut session, "m", "o");
    session
}

/// One input to `count` outputs.
pub fn outputs(count: usize) -> Session {
    let mut nodes = vec![node("s", Mic, 2)];
    nodes.extend((0..count).map(|i| node(&format!("o{i}"), Out, 2)));
    let mut session = new_session(nodes);
    for i in 0..count {
        connect(&mut session, "s", &format!("o{i}"));
    }
    session
}

/// `count` separate input to output routes.
pub fn separate_routes(count: usize) -> Session {
    let mut nodes = Vec::new();
    for i in 0..count {
        nodes.push(node(&format!("s{i}"), Mic, 2));
        nodes.push(node(&format!("o{i}"), Out, 2));
    }
    let mut session = new_session(nodes);
    for i in 0..count {
        connect(&mut session, &format!("s{i}"), &format!("o{i}"));
    }
    session
}

/// An input, `count` Gains, a Mixer (with a second input) and an output.
pub fn chain_before_mixer(count: usize) -> Session {
    let mut nodes = vec![
        node("s", Mic, 2),
        node("p", Mic, 2),
        node("m", Mixer, 2),
        node("o", Out, 2),
    ];
    nodes.extend((0..count).map(|i| node(&format!("g{i}"), Gain, 2)));
    let mut session = new_session(nodes);
    let mut previous = "s".to_owned();
    for i in 0..count {
        connect(&mut session, &previous, &format!("g{i}"));
        previous = format!("g{i}");
    }
    connect(&mut session, &previous, "m");
    connect(&mut session, "p", "m");
    connect(&mut session, "m", "o");
    session
}

/// An input, `count` Gains and an output, no Mixer.
fn chain_alone(count: usize) -> Session {
    let mut nodes = vec![node("s", Mic, 2), node("o", Out, 2)];
    nodes.extend((0..count).map(|i| node(&format!("g{i}"), Gain, 2)));
    let mut session = new_session(nodes);
    let mut previous = "s".to_owned();
    for i in 0..count {
        connect(&mut session, &previous, &format!("g{i}"));
        previous = format!("g{i}");
    }
    connect(&mut session, &previous, "o");
    session
}

/// Two inputs into a Mixer, one through a Delay of `milliseconds`.
fn delay_beside_dry(milliseconds: f64) -> Session {
    let mut session = build(
        &[
            ("s", Mic),
            ("p", Mic),
            ("d", Delay),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "d"), ("d", "m"), ("p", "m"), ("m", "o")],
        &[],
    );
    find_mut(&mut session, "d")
        .parameters
        .insert("delayMs".into(), serde_json::json!(milliseconds));
    session
}

/// The sessions at each limit's N (all of them play), and the Delay beside a
/// dry path, named.
pub fn sessions() -> Vec<(String, Session)> {
    let mut found: Vec<(String, Session)> = LIMITS
        .iter()
        .map(|limit| {
            (
                format!("{} at {}", limit.name, limit.n),
                (limit.make)(limit.n),
            )
        })
        .collect();
    found.push(("Delay beside a dry path".into(), delay_beside_dry(10.0)));
    found
}

struct Limit {
    name: &'static str,
    /// The largest accepted size, and the session at a given size.
    n: usize,
    make: fn(usize) -> Session,
}

const LIMITS: &[Limit] = &[
    Limit {
        name: "inputs of one Mixer (MAX_MIXER_INPUTS)",
        n: 8,
        make: mixer_inputs,
    },
    Limit {
        name: "outputs of one route (MAX_FANOUT_BRANCHES)",
        n: 8,
        make: outputs,
    },
    Limit {
        name: "separate routes (inputs and outputs, NFR-12)",
        n: 8,
        make: separate_routes,
    },
    Limit {
        name: "tools before a Mixer (MAX_MIXER_INPUT_CHAIN_NODES)",
        n: 16,
        make: chain_before_mixer,
    },
];

fn refusal_text(session: &Session) -> String {
    match compile_multi(session, &drive_all(session)) {
        Ok(_) => "compiled".to_owned(),
        Err(error) => error.to_string(),
    }
}

#[test]
fn engine_limits_at_n_play_and_at_n_plus_one_are_refused_by_name() {
    for limit in LIMITS {
        let at_n = (limit.make)(limit.n);
        assert!(
            validate_session(&at_n).is_ok(),
            "{}: N is not a saved session",
            limit.name
        );
        assert!(
            matching_entries(&at_n).is_empty(),
            "{}: N must not match a gap: {:?}",
            limit.name,
            matching_entries(&at_n)
        );
        match judge(&at_n) {
            Judgement::Played { .. } => {}
            other => panic!(
                "{}: at N={} {other:?}\n{}",
                limit.name,
                limit.n,
                describe(&at_n)
            ),
        }
        let over = (limit.make)(limit.n + 1);
        assert!(
            validate_session(&over).is_ok(),
            "{}: N+1 must still be a session the UI can save (F11): {:?}",
            limit.name,
            validate_session(&over)
        );
        assert_eq!(
            matching_entries(&over),
            std::collections::BTreeSet::from(["F11"]),
            "{}: N+1 is not named as over the limit",
            limit.name
        );
        let text = refusal_text(&over);
        assert_ne!(
            text, "compiled",
            "{}: N+1 compiled; raise the limit here",
            limit.name
        );
        println!(
            "layer e: {} N={} plays, N+1 refused: {text}",
            limit.name, limit.n
        );
    }
}

/// A chain with no Mixer has no tool limit; nothing refuses a long one.
#[test]
fn a_chain_without_a_mixer_has_no_tool_limit_in_the_matrix_range() {
    for count in [16, 17, 32] {
        let session = chain_alone(count);
        assert!(validate_session(&session).is_ok());
        assert!(
            matches!(judge(&session), Judgement::Played { .. }),
            "{count} tools in one chain: {}",
            refusal_text(&session)
        );
    }
}

#[test]
fn session_size_limits_are_named_by_the_domain() {
    // Nodes: 64 plays or at least saves; 65 is refused by validate_session.
    let nodes = |count: usize| {
        let mut list = vec![node("s", Mic, 2)];
        list.extend((1..count).map(|i| node(&format!("g{i}"), Gain, 2)));
        new_session(list)
    };
    assert!(validate_session(&nodes(MAX_NODES_PER_SESSION)).is_ok());
    let error = validate_session(&nodes(MAX_NODES_PER_SESSION + 1)).unwrap_err();
    println!("layer e: node limit {MAX_NODES_PER_SESSION} refused with {error:?}");
    assert!(format!("{error:?}").to_lowercase().contains("node"));

    // Edges: 16 inputs into each of enough Mixers make the limit; one more is
    // refused. (Sessions of this shape are not for playing: they exceed the
    // per-path limits, so only the saved-session limit is judged.)
    let mixers = MAX_EDGES_PER_SESSION / 16;
    let edges = |extra: bool| {
        let mut list: Vec<_> = (0..16).map(|i| node(&format!("s{i}"), Mic, 2)).collect();
        list.extend((0..mixers).map(|j| node(&format!("m{j}"), Mixer, 2)));
        if extra {
            list.push(node("s16", Mic, 2));
        }
        let mut session = new_session(list);
        for j in 0..mixers {
            for i in 0..16 {
                connect(&mut session, &format!("s{i}"), &format!("m{j}"));
            }
        }
        if extra {
            connect(&mut session, "s16", "m0");
        }
        session
    };
    assert_eq!(edges(false).edges.len(), MAX_EDGES_PER_SESSION);
    assert!(validate_session(&edges(false)).is_ok());
    let error = validate_session(&edges(true)).unwrap_err();
    println!("layer e: edge limit {MAX_EDGES_PER_SESSION} refused with {error:?}");
    assert!(format!("{error:?}").to_lowercase().contains("edges"));
}

#[test]
fn deliberate_delay_and_its_compensation_budget() {
    // The domain accepts a Delay up to 1000 ms.
    for (ms, valid) in [(1000.0, true), (1000.5, false)] {
        let session = delay_beside_dry(ms);
        assert_eq!(validate_session(&session).is_ok(), valid, "delayMs {ms}");
    }
    // GRAPH-10 aligns the paths of a Mixer by their *latency*. A deliberate
    // Delay is not compensated (see Q3 in the plan), so no Delay can exceed the
    // 250 ms compensation budget (MAX_EXTRA_COMPENSATION_MS): even the largest
    // one beside a dry input compiles. The budget is reachable only through
    // a latency tool, and the largest of those is far below it.
    for ms in [250.0, 251.0, 1000.0] {
        let session = delay_beside_dry(ms);
        assert_eq!(refusal_text(&session), "compiled", "Delay {ms} ms");
    }
    // The same delay on the only input has nothing to compensate.
    let alone = build(
        &[("s", Mic), ("d", Delay), ("o", Out)],
        &[("s", "d"), ("d", "o")],
        &[],
    );
    let mut alone = alone;
    find_mut(&mut alone, "d")
        .parameters
        .insert("delayMs".into(), serde_json::json!(1000.0));
    assert_eq!(refusal_text(&alone), "compiled");
}

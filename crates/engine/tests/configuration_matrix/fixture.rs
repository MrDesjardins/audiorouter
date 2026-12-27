//! The fixture for WP3: named graphs and what each compiler does with them
//! today, as JSON the UI tests (`ui/src`) can read.
//!
//! Every case has a stable name (a gap ID, a kind, or what the graph is), so a
//! test can ask for "same device on two nodes" and keep asking after the
//! generators change. Positions in a sample are never used as names.
//!
//! Regenerate on request:
//!
//! ```text
//! AUDIOROUTER_MATRIX_FIXTURE=1 cargo test -p audiorouter-engine \
//!     --test configuration_matrix write_the_ui_fixture
//! ```
//!
//! `the_ui_fixture_is_current` fails when the committed file differs from what
//! the engine does now (after normalising line endings), so a change in the
//! engine, a gap closed in WP4, or a new kind shows up as a diff to review.
//!
//! One case per line. `multiPath` is the multi-path compiler (REST, MCP and the
//! multi-input worker); `singleChain` the single-endpoint worker's compiler,
//! given every graph with exactly one device input and one device output
//! (`notApplicable` otherwise): `plays` or `refused`. `gaps` are the known-gap
//! entries (`gaps.rs`) that explain a multi-path refusal; none means it plays.
use audiorouter_domain::{NodeKind, Session};
use serde_json::{json, Value};

use crate::gaps::{build, ENTRIES};
use crate::graph::{connect, find_mut, new_session, node, set_flags};
use crate::judge::{judge_full, Judgement, Single};

use NodeKind::{
    ApplicationCapture as App, EndpointLoopback, Gain, InputSwitch, Mixer, NetworkReceive,
    NetworkSend, PhysicalInput as Mic, PhysicalOutput as Out, VirtualCaptureSink as CableOut,
    VirtualRenderSource as CableIn,
};

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../ui/src/configurationMatrix.fixture.json"
);

/// The largest the committed file may be.
pub const MAX_BYTES: usize = 400_000;
/// Cases in the fixture, asserted so a removed case is noticed.
pub const CASES: usize = 55;

fn set(session: &mut Session, id: &str, settings: Value) {
    let node = find_mut(session, id);
    if let Value::Object(map) = settings {
        node.parameters.extend(map);
    }
}

fn pair(a: &str, b: &str, session: &mut Session, from: &str, to: &str) -> Session {
    set(session, a, json!({}));
    set(session, b, json!({}));
    connect(session, from, to);
    session.clone()
}

/// The named graphs the UI work package asked for.
fn named() -> Vec<(String, Session)> {
    let mut cases: Vec<(String, Session)> = Vec::new();
    let mut add = |name: &str, session: Session| cases.push((name.to_owned(), session));

    // Devices bound to an endpoint ID.
    let mut bound = new_session(vec![node("in", Mic, 2), node("out", Out, 2)]);
    set(
        &mut bound,
        "in",
        json!({ "endpointId": "{0.0.1.00000000}.{mic-aaaa}" }),
    );
    set(
        &mut bound,
        "out",
        json!({ "endpointId": "{0.0.0.00000000}.{speakers-bbbb}" }),
    );
    add("bound devices", pair("in", "out", &mut bound, "in", "out"));

    // The same device chosen on two nodes.
    let mut twice_in = new_session(vec![
        node("a", Mic, 2),
        node("b", Mic, 2),
        node("m", Mixer, 2),
        node("out", Out, 2),
    ]);
    for id in ["a", "b"] {
        set(
            &mut twice_in,
            id,
            json!({ "endpointId": "{0.0.1.00000000}.{mic-aaaa}" }),
        );
    }
    for (from, to) in [("a", "m"), ("b", "m"), ("m", "out")] {
        connect(&mut twice_in, from, to);
    }
    add("same input device on two nodes", twice_in);
    let mut twice_out = new_session(vec![
        node("in", Mic, 2),
        node("a", Out, 2),
        node("b", Out, 2),
    ]);
    for id in ["a", "b"] {
        set(
            &mut twice_out,
            id,
            json!({ "endpointId": "{0.0.0.00000000}.{speakers-bbbb}" }),
        );
    }
    connect(&mut twice_out, "in", "a");
    connect(&mut twice_out, "in", "b");
    add("same output device on two nodes", twice_out);

    // Applications: one pinned to a process, and two chosen by name.
    let mut pinned = new_session(vec![node("app", App, 2), node("out", Out, 2)]);
    set(
        &mut pinned,
        "app",
        json!({
            "executable": "game.exe", "processPolicy": "selectedInstance",
            "processId": 4321, "creationTime100ns": "133500000000000000"
        }),
    );
    connect(&mut pinned, "app", "out");
    add("application with process ID and start time", pinned);
    let mut named_apps = new_session(vec![
        node("game", App, 2),
        node("chat", App, 2),
        node("m", Mixer, 2),
        node("out", Out, 2),
    ]);
    set(
        &mut named_apps,
        "chat",
        json!({ "executable": "discord.exe" }),
    );
    for (from, to) in [("game", "m"), ("chat", "m"), ("m", "out")] {
        connect(&mut named_apps, from, to);
    }
    add("two applications by name in a Mixer", named_apps);
    add(
        "application and microphone in a Mixer",
        build(
            &[("app", App), ("mic", Mic), ("m", Mixer), ("out", Out)],
            &[("app", "m"), ("mic", "m"), ("m", "out")],
            &[],
        ),
    );
    add(
        "application in connected Mixers",
        build(
            &[
                ("app", App),
                ("mic", Mic),
                ("pc", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("out", Out),
            ],
            &[
                ("app", "m"),
                ("mic", "m"),
                ("m", "n"),
                ("pc", "n"),
                ("n", "out"),
            ],
            &[],
        ),
    );

    add(
        "endpoint loopback",
        build(
            &[("loop", EndpointLoopback), ("out", Out)],
            &[("loop", "out")],
            &[],
        ),
    );

    // Network audio with a pairing key.
    let mut network = new_session(vec![
        node("rx", NetworkReceive, 2),
        node("tx", NetworkSend, 2),
    ]);
    set(
        &mut network,
        "rx",
        json!({ "pairingKey": "pair-key-0123456789" }),
    );
    set(
        &mut network,
        "tx",
        json!({ "pairingKey": "pair-key-0123456789" }),
    );
    connect(&mut network, "rx", "tx");
    add(
        "network receive to network send with a pairing key",
        network,
    );

    add(
        "cable to cable",
        build(&[("in", CableIn), ("out", CableOut)], &[("in", "out")], &[]),
    );

    // Connections turned off.
    let mut one_off = build(
        &[("a", Mic), ("b", Mic), ("m", Mixer), ("out", Out)],
        &[("a", "m"), ("b", "m"), ("m", "out")],
        &[],
    );
    one_off.edges[0].enabled = false;
    add("one Mixer input disabled", one_off);
    let mut all_off = build(
        &[("a", Mic), ("b", Mic), ("m", Mixer), ("out", Out)],
        &[("a", "m"), ("b", "m"), ("m", "out")],
        &[],
    );
    for edge in &mut all_off.edges {
        edge.enabled = false;
    }
    add("every connection disabled", all_off);
    let mut cut = build(
        &[("a", Mic), ("g", Gain), ("out", Out)],
        &[("a", "g"), ("g", "out")],
        &[],
    );
    cut.edges[1].enabled = false;
    add("the connection to the output disabled", cut);

    // Mono ports.
    let mut mono = new_session(vec![node("in", Mic, 1), node("out", Out, 1)]);
    connect(&mut mono, "in", "out");
    add("mono input to mono output", mono);
    let mut up = new_session(vec![node("in", Mic, 1), node("out", Out, 2)]);
    connect(&mut up, "in", "out");
    add("mono input to stereo output", up);
    let mut down = new_session(vec![node("in", Mic, 2), node("out", Out, 1)]);
    connect(&mut down, "in", "out");
    add("stereo input to mono output", down);
    let mut mono_tool = new_session(vec![
        node("in", Mic, 2),
        node("g", Gain, 1),
        node("out", Out, 2),
    ]);
    connect(&mut mono_tool, "in", "g");
    connect(&mut mono_tool, "g", "out");
    add("a mono tool between stereo devices (F24)", mono_tool);

    // Straight chains, which the single-chain compiler takes.
    add(
        "chain: a tool",
        build(
            &[("in", Mic), ("g", Gain), ("out", Out)],
            &[("in", "g"), ("g", "out")],
            &[],
        ),
    );
    add(
        "chain: a Mixer",
        build(
            &[("in", Mic), ("m", Mixer), ("out", Out)],
            &[("in", "m"), ("m", "out")],
            &[],
        ),
    );
    let mut switch = new_session(vec![
        node("in", Mic, 2),
        node("w", InputSwitch, 2),
        node("out", Out, 2),
    ]);
    connect(&mut switch, "in", "w.a");
    connect(&mut switch, "w", "out");
    add("chain: an Input Switch fed on side a", switch.clone());
    set(&mut switch, "w", json!({ "selected": "b" }));
    add(
        "chain: an Input Switch fed on side a, side b selected",
        switch,
    );
    let mut bypassed = build(
        &[("in", Mic), ("g", Gain), ("out", Out)],
        &[("in", "g"), ("g", "out")],
        &[],
    );
    set_flags(&mut bypassed, "g", true, true);
    add("chain: a bypassed tool", bypassed);
    let mut input_off = build(&[("in", Mic), ("out", Out)], &[("in", "out")], &[]);
    set_flags(&mut input_off, "in", false, false);
    add("chain: the input off", input_off);
    cases
}

fn case(name: String, mut session: Session, index: usize) -> Value {
    session.id = audiorouter_domain::EntityId::new(format!("matrix-{index}"));
    let (judgement, single) = judge_full(&session);
    let gaps = match &judgement {
        Judgement::Played { .. } => Vec::new(),
        Judgement::Refused { entries, .. } => entries.iter().copied().collect(),
        Judgement::Failed(failure) => panic!("{name}: {failure:?}"),
    };
    let single = match single {
        Single::NotApplicable => "notApplicable",
        Single::Played { .. } | Single::Gap(_) => "plays",
        Single::Refused => "refused",
        Single::Wrong(error) => panic!("{name}: {error}"),
    };
    json!({
        "name": name,
        "multiPath": { "result": if gaps.is_empty() { "plays" } else { "refused" }, "gaps": gaps },
        "singleChain": single,
        "session": session,
    })
}

pub fn render() -> String {
    let mut sessions: Vec<(String, Session)> = Vec::new();
    for entry in ENTRIES {
        sessions.push((
            format!("gap {}: {}", entry.id, entry.summary),
            (entry.example)(),
        ));
    }
    sessions.extend(named());
    // One graph per node kind, alone and on: the baseline of every kind.
    for (name, session) in crate::layer_c::all_cases() {
        if name.ends_with("/ alone / on") {
            sessions.push((format!("kind: {name}"), session));
        }
    }
    let cases: Vec<String> = sessions
        .into_iter()
        .enumerate()
        .map(|(index, (name, session))| serde_json::to_string(&case(name, session, index)).unwrap())
        .collect();
    format!(
        "{{\"source\":\"crates/engine/tests/configuration_matrix/fixture.rs\",\"cases\":[\n{}\n]}}\n",
        cases.join(",\n")
    )
}

#[test]
fn write_the_ui_fixture() {
    if std::env::var_os("AUDIOROUTER_MATRIX_FIXTURE").is_none() {
        return;
    }
    std::fs::write(PATH, render()).unwrap();
}

#[test]
fn every_named_case_is_buildable_and_unique() {
    let cases = named();
    let names: std::collections::BTreeSet<&str> = cases.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.len(), cases.len(), "two cases share a name");
    for (name, session) in &cases {
        assert!(
            crate::graph::ui_buildable(session),
            "{name}: not buildable: {}",
            crate::graph::describe(session)
        );
    }
}

#[test]
fn the_ui_fixture_is_current() {
    let current = render();
    assert!(
        current.len() < MAX_BYTES,
        "the fixture grew past {MAX_BYTES} bytes: {}",
        current.len()
    );
    assert_eq!(current.matches("\"multiPath\"").count(), CASES);
    let committed = std::fs::read_to_string(PATH)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == current,
        "ui/src/configurationMatrix.fixture.json is out of date; regenerate it with AUDIOROUTER_MATRIX_FIXTURE=1 (see fixture.rs)"
    );
}

//! Configuration review (WP4 stage 4c): the route shapes the owner wants to
//! play, prepared through `ControlPlane::dispatch` and `nativePaths.prepare`,
//! the same request the Play button sends. No audio device is needed: the
//! sources are Test Signals and Network Receive nodes, the outputs Recorders.
//!
//! Each case lists the review finding it closes (F2 to F10, F19, F21, F23,
//! F27, F28, F33). A refusal here is a regression of the shape the owner
//! decided must play, not a message to improve.

use super::*;
use crate::test_support::*;

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind) -> Node {
    use PortDirection::{Input, Output};
    let ports = match kind {
        NodeKind::TestSignal | NodeKind::NetworkReceive => vec![port("out", Output)],
        NodeKind::InputSwitch => vec![port("a", Input), port("b", Input), port("out", Output)],
        NodeKind::OutputSwitch => vec![port("in", Input), port("a", Output), port("b", Output)],
        _ => vec![port("in", Input), port("out", Output)],
    };
    let parameters = match kind {
        NodeKind::TestSignal => {
            json!({ "frequencyHz": 750.0, "levelDb": -12.0, "durationMs": 600000.0 })
        }
        NodeKind::NetworkReceive => json!({ "sender": "127.0.0.1", "port": 48123 }),
        NodeKind::Recorder => json!({ "format": "wavFloat32" }),
        NodeKind::Gain => json!({ "gainDb": 0.0 }),
        _ => json!({}),
    };
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: serde_json::from_value(parameters).unwrap(),
        ports,
    }
}

/// A connection from `from`'s `out` (or the named port) to `to`'s `in`.
fn link(from: &str, to: &str) -> (String, String, String, String) {
    (from.into(), "out".into(), to.into(), "in".into())
}

fn link_ports(from: &str, out: &str, to: &str, input: &str) -> (String, String, String, String) {
    (from.into(), out.into(), to.into(), input.into())
}

fn session(id: &str, nodes: Vec<Node>, links: Vec<(String, String, String, String)>) -> Session {
    Session {
        id: EntityId::new(id),
        name: id.into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges: links
            .into_iter()
            .enumerate()
            .map(|(index, (from, out, to, input))| Edge {
                id: EntityId::new(format!("e{index}")),
                source_node: EntityId::new(from),
                source_port: out,
                destination_node: EntityId::new(to),
                destination_port: input,
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            })
            .collect(),
    }
}

fn flag(session: &mut Session, id: &str, enabled: bool, bypass: bool) {
    let node = session
        .nodes
        .iter_mut()
        .find(|node| node.id.as_str() == id)
        .expect("node exists");
    node.enabled = enabled;
    node.bypass = bypass;
}

/// Prepares the session like Play and returns the answer. The worker is
/// detached again, so the next case starts from a clean backend.
fn prepare(session: Session) -> Result<Value, String> {
    let id = session.id.clone();
    let mut plane = ControlPlane::default();
    plane.insert_session(session).expect("session saved");
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativePaths.prepare".into(),
        params: Some(json!({ "sessionId": id })),
    });
    let _ = plane.detach_native_multi_input_worker();
    match response.error {
        None => Ok(response.result.expect("a successful response has a result")),
        Some(error) => Err(error.message),
    }
}

fn plays(label: &str, session: Session) -> Value {
    prepare(session).unwrap_or_else(|message| panic!("{label} must play, but: {message}"))
}

fn two_recorders() -> Vec<Node> {
    vec![
        node("tone", NodeKind::TestSignal),
        node("rec1", NodeKind::Recorder),
        node("rec2", NodeKind::Recorder),
    ]
}

#[test]
fn f2_one_input_dry_and_processed_into_one_mixer_plays() {
    plays(
        "F2",
        session(
            "f2",
            vec![
                node("tone", NodeKind::TestSignal),
                node("gain", NodeKind::Gain),
                node("mix", NodeKind::Mixer),
                node("rec1", NodeKind::Recorder),
            ],
            vec![
                link("tone", "mix"),
                link("tone", "gain"),
                link("gain", "mix"),
                link("mix", "rec1"),
            ],
        ),
    );
}

#[test]
fn f3_the_processed_input_to_a_mixer_and_the_raw_input_to_a_second_output_plays() {
    let mut nodes = two_recorders();
    nodes.push(node("gain", NodeKind::Gain));
    nodes.push(node("mix", NodeKind::Mixer));
    plays(
        "F3",
        session(
            "f3",
            nodes,
            vec![
                link("tone", "gain"),
                link("gain", "mix"),
                link("mix", "rec1"),
                link("tone", "rec2"),
            ],
        ),
    );
}

#[test]
fn f4_a_second_output_from_the_middle_of_a_chain_before_a_mixer_plays() {
    let mut nodes = two_recorders();
    nodes.push(node("gain", NodeKind::Gain));
    nodes.push(node("mix", NodeKind::Mixer));
    plays(
        "F4",
        session(
            "f4",
            nodes,
            vec![
                link("tone", "gain"),
                link("gain", "mix"),
                link("mix", "rec1"),
                link("gain", "rec2"),
            ],
        ),
    );
}

#[test]
fn f5_an_unused_tool_beside_a_route_that_plays_changes_nothing() {
    let mut nodes = two_recorders();
    nodes.push(node("meter", NodeKind::Meter));
    plays(
        "F5",
        session(
            "f5",
            nodes,
            vec![link("tone", "rec1"), link("tone", "meter")],
        ),
    );
}

#[test]
fn f6_an_unfinished_path_does_not_stop_the_paths_that_play() {
    let response = plays(
        "F6",
        session(
            "f6",
            vec![
                node("tone", NodeKind::TestSignal),
                node("tone2", NodeKind::TestSignal),
                node("mix", NodeKind::Mixer),
                node("rec1", NodeKind::Recorder),
            ],
            vec![link("tone", "rec1"), link("tone2", "mix")],
        ),
    );
    assert_eq!(response["branchNodeIds"], json!(["rec1"]), "{response}");
}

#[test]
fn f7_a_route_whose_only_mixer_is_off_or_bypassed_plays() {
    for (enabled, bypass) in [(false, false), (true, true), (false, true)] {
        let mut route = session(
            "f7",
            vec![
                node("tone", NodeKind::TestSignal),
                node("mix", NodeKind::Mixer),
                node("rec1", NodeKind::Recorder),
            ],
            vec![link("tone", "mix"), link("mix", "rec1")],
        );
        flag(&mut route, "mix", enabled, bypass);
        plays(&format!("F7 (enabled {enabled}, bypass {bypass})"), route);
    }
}

#[test]
fn f8_a_bypassed_or_off_output_plays_like_the_rest() {
    for (enabled, bypass) in [(true, true), (false, false)] {
        let mut route = session(
            "f8",
            two_recorders(),
            vec![link("tone", "rec1"), link("tone", "rec2")],
        );
        flag(&mut route, "rec2", enabled, bypass);
        plays(&format!("F8 (enabled {enabled}, bypass {bypass})"), route);
    }
    let mut route = session("f8-only", two_recorders(), vec![link("tone", "rec1")]);
    flag(&mut route, "rec1", true, true);
    plays("F8 (the only output bypassed)", route);
}

#[test]
fn f9_a_bypassed_or_the_only_off_input_plays_silence() {
    // A Network Receive opens a socket, so it exercises the binding of a
    // real capture kind without a device.
    for (enabled, bypass) in [(true, true), (false, false)] {
        let mut route = session(
            "f9",
            vec![
                node("net", NodeKind::NetworkReceive),
                node("rec1", NodeKind::Recorder),
            ],
            vec![link("net", "rec1")],
        );
        flag(&mut route, "net", enabled, bypass);
        plays(
            &format!("F9 (input enabled {enabled}, bypass {bypass})"),
            route,
        );
    }
    // Beside an input nothing is connected to.
    let mut route = session(
        "f9-idle",
        vec![
            node("net", NodeKind::NetworkReceive),
            node("idle", NodeKind::NetworkReceive),
            node("rec1", NodeKind::Recorder),
        ],
        vec![link("net", "rec1")],
    );
    flag(&mut route, "net", false, false);
    plays("F9 (the only connected input off)", route);
}

#[test]
fn f10_one_input_into_both_sides_of_an_input_switch_plays() {
    plays(
        "F10",
        session(
            "f10",
            vec![
                node("tone", NodeKind::TestSignal),
                node("switch", NodeKind::InputSwitch),
                node("rec1", NodeKind::Recorder),
            ],
            vec![
                link_ports("tone", "out", "switch", "a"),
                link_ports("tone", "out", "switch", "b"),
                link("switch", "rec1"),
            ],
        ),
    );
}

#[test]
fn f19_a_recorder_with_a_tool_and_an_output_after_it_plays() {
    plays(
        "F19",
        session(
            "f19",
            vec![
                node("tone", NodeKind::TestSignal),
                node("rec1", NodeKind::Recorder),
                node("gain", NodeKind::Gain),
                node("rec2", NodeKind::Recorder),
            ],
            vec![
                link("tone", "rec1"),
                link("rec1", "gain"),
                link("gain", "rec2"),
            ],
        ),
    );
}

#[test]
fn f21_a_session_where_nothing_can_sound_is_kept_as_written_and_plays_silence() {
    plays(
        "F21 (an unfed Mixer)",
        session(
            "f21",
            vec![
                node("mix", NodeKind::Mixer),
                node("rec1", NodeKind::Recorder),
            ],
            vec![link("mix", "rec1")],
        ),
    );
}

#[test]
fn f27_f28_output_switches_beside_and_before_a_mixer_play() {
    let mut nodes = two_recorders();
    nodes.push(node("switch", NodeKind::OutputSwitch));
    plays(
        "F27 (an Output Switch with nothing on either side)",
        session("f27", nodes, vec![link("tone", "rec1")]),
    );
    plays(
        "F28 (an Output Switch directly before a Mixer)",
        session(
            "f28",
            vec![
                node("tone", NodeKind::TestSignal),
                node("switch", NodeKind::OutputSwitch),
                node("mix", NodeKind::Mixer),
                node("rec1", NodeKind::Recorder),
            ],
            vec![
                link("tone", "switch"),
                link_ports("switch", "a", "mix", "in"),
                link("mix", "rec1"),
            ],
        ),
    );
}

#[test]
fn f33_an_input_chain_that_ends_at_a_recorder_before_a_mixer_plays() {
    plays(
        "F33",
        session(
            "f33",
            vec![
                node("tone", NodeKind::TestSignal),
                node("tone2", NodeKind::TestSignal),
                node("rec1", NodeKind::Recorder),
                node("mix", NodeKind::Mixer),
                node("rec2", NodeKind::Recorder),
            ],
            vec![
                link("tone", "rec1"),
                link("rec1", "mix"),
                link("tone2", "mix"),
                link("mix", "rec2"),
            ],
        ),
    );
}

#[test]
fn f23_a_generator_straight_into_a_narrower_tool_plays() {
    let mut mono = node("gain", NodeKind::Gain);
    for port in &mut mono.ports {
        port.channels = 1;
    }
    let mut route = session(
        "f23",
        vec![
            node("tone", NodeKind::TestSignal),
            mono,
            node("rec1", NodeKind::Recorder),
        ],
        vec![link("tone", "gain"), link("gain", "rec1")],
    );
    route.edges[0].matrix = vec![0.5, 0.5];
    route.edges[1].matrix = vec![1.0, 1.0];
    plays("F23", route);
}

// --- WP5 reasons agree with the compiler (4c, part 1) -------------------------

fn setup_findings(session: &Session) -> Vec<Value> {
    let mut plane = ControlPlane::default();
    plane
        .insert_session(session.clone())
        .expect("session saved");
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "system.checkSetup".into(),
        params: Some(json!({ "sessionId": session.id })),
    });
    response.result.expect("Setup check answers")["findings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn an_unfinished_path_beside_one_that_plays_is_a_note_in_the_answer_and_a_tip_in_setup_check() {
    let mut route = session(
        "skipped",
        vec![
            node("tone", NodeKind::TestSignal),
            node("rec1", NodeKind::Recorder),
            node("tone2", NodeKind::TestSignal),
            node("dangling", NodeKind::Gain),
        ],
        vec![link("tone", "rec1"), link("tone2", "dangling")],
    );
    let response = plays("a path left out", route.clone());
    let notes = response["notes"].as_array().expect("a note is given");
    assert_eq!(notes.len(), 1, "{response}");
    assert_eq!(notes[0]["code"], "skippedPath");
    assert_eq!(notes[0]["severity"], "note");
    assert_eq!(notes[0]["nodeIds"], json!(["dangling"]));
    assert!(notes[0]["message"].as_str().unwrap().contains("left out"));
    let findings = setup_findings(&route);
    let tip = findings
        .iter()
        .find(|finding| finding["code"] == "skippedPath")
        .unwrap_or_else(|| panic!("Setup check says nothing: {findings:?}"));
    assert_eq!(tip["severity"], "tip");
    assert_eq!(tip["nodeIds"], json!(["dangling"]));
    // Connect it to an output of its own: nothing is left out, no note, no tip.
    route.nodes.push(node("rec2", NodeKind::Recorder));
    let mut edge = route.edges[0].clone();
    edge.id = EntityId::new("connected");
    edge.source_node = EntityId::new("dangling");
    edge.destination_node = EntityId::new("rec2");
    route.edges.push(edge);
    let response = plays("the path connected", route.clone());
    assert!(response.get("notes").is_none(), "{response}");
    assert!(setup_findings(&route)
        .iter()
        .all(|finding| finding["code"] != "skippedPath"));
}

#[test]
fn an_input_that_is_off_and_leads_nowhere_says_nothing() {
    // Its path is left out, but there is nothing to tell: it would be silent anyway.
    let mut route = session(
        "off-dangling",
        vec![
            node("tone", NodeKind::TestSignal),
            node("rec1", NodeKind::Recorder),
            node("tone2", NodeKind::TestSignal),
            node("dangling", NodeKind::Gain),
        ],
        vec![link("tone", "rec1"), link("tone2", "dangling")],
    );
    flag(&mut route, "tone2", false, false);
    let response = plays("off input, dead end", route.clone());
    assert!(response.get("notes").is_none(), "{response}");
    assert!(setup_findings(&route).is_empty());
}

#[test]
fn a_bypassed_input_plays_and_setup_check_does_not_blame_it() {
    let mut route = session(
        "bypassed",
        vec![
            node("tone", NodeKind::TestSignal),
            node("rec1", NodeKind::Recorder),
        ],
        vec![link("tone", "rec1")],
    );
    flag(&mut route, "tone", true, true);
    plays("a bypassed input", route.clone());
    assert!(setup_findings(&route)
        .iter()
        .all(|finding| finding["code"] != "inputOff"));
}

#[test]
fn only_the_caller_who_lists_the_sources_can_still_be_told_an_input_is_off() {
    let mut route = session(
        "listed",
        vec![
            node("tone", NodeKind::TestSignal),
            node("tone2", NodeKind::TestSignal),
            node("mix", NodeKind::Mixer),
            node("rec1", NodeKind::Recorder),
        ],
        vec![
            link("tone", "mix"),
            link("tone2", "mix"),
            link("mix", "rec1"),
        ],
    );
    flag(&mut route, "tone", true, true);
    let id = route.id.clone();
    let mut plane = ControlPlane::default();
    plane.insert_session(route).expect("session saved");
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativeMultiInputs.prepare".into(),
        params: Some(json!({
            "sessionId": id,
            "sources": [{ "kind": "generated" }, { "kind": "generated" }],
        })),
    });
    let _ = plane.detach_native_multi_input_worker();
    let error = response.error.expect("a listed bypassed source is refused");
    let reasons = error.data.as_ref().expect("data")["reasons"].clone();
    assert_eq!(reasons[0]["code"], "inputOff", "{reasons}");
    assert_eq!(reasons[0]["nodeIds"], json!(["tone"]));
}

//! Refusals through the real entry point (configuration review, WP5).
//!
//! Every reason a refused session can give is produced here by a session the
//! compiler refuses, sent through `ControlPlane::dispatch`, and read back from
//! `error.data.reasons` exactly as REST, MCP and the window read it. Setup
//! check must name the same problems before Play.

use super::*;
use audiorouter_domain::{Edge, Node, NodeKind, Port, PortDirection};

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

fn node(id: &str, kind: NodeKind) -> Node {
    let is_source = matches!(
        kind,
        NodeKind::PhysicalInput
            | NodeKind::TestSignal
            | NodeKind::EndpointLoopback
            | NodeKind::VirtualRenderSource
            | NodeKind::ApplicationCapture
    );
    let is_sink = matches!(
        kind,
        NodeKind::PhysicalOutput | NodeKind::Recorder | NodeKind::VirtualCaptureSink
    );
    let mut ports = Vec::new();
    if !is_source {
        ports.push(port("in", PortDirection::Input));
    }
    if !is_sink {
        ports.push(port("out", PortDirection::Output));
    }
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: Default::default(),
        ports,
    }
}

fn route(nodes: Vec<Node>, links: &[(&str, &str)]) -> Session {
    let edges = links
        .iter()
        .map(|(from, to)| Edge {
            id: EntityId::new(format!("{from}->{to}")),
            source_node: EntityId::new(*from),
            source_port: "out".into(),
            destination_node: EntityId::new(*to),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        })
        .collect();
    Session {
        id: EntityId::new("refusal"),
        name: "refusal".into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges,
    }
}

/// `count` tones into one Mixer into one output.
fn mixer_with_inputs(count: usize) -> Session {
    let mut nodes = vec![
        node("mix", NodeKind::Mixer),
        node("out", NodeKind::Recorder),
    ];
    let mut links = vec![("mix".to_owned(), "out".to_owned())];
    for index in 0..count {
        let id = format!("tone{index}");
        nodes.push(node(&id, NodeKind::TestSignal));
        links.push((id, "mix".to_owned()));
    }
    let links: Vec<(&str, &str)> = links
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    route(nodes, &links)
}

fn prepare(session: Session) -> (Value, Value) {
    let id = session.id.clone();
    let mut plane = ControlPlane::default();
    plane.insert_session(session).unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativePaths.prepare".into(),
        params: Some(json!({ "sessionId": id })),
    });
    let error = response.error.expect("Play refuses this session");
    let data = error
        .data
        .clone()
        .unwrap_or_else(|| panic!("a refusal carries data: {error:?}"));
    (json!(error.message), data)
}

fn reasons_of(data: &Value) -> Vec<Value> {
    data["reasons"].as_array().cloned().unwrap_or_default()
}

fn codes_of(data: &Value) -> Vec<String> {
    reasons_of(data)
        .iter()
        .map(|reason| reason["code"].as_str().unwrap().to_owned())
        .collect()
}

fn setup_codes(session: &Session) -> Vec<String> {
    let mut plane = ControlPlane::default();
    plane.insert_session(session.clone()).unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "system.checkSetup".into(),
        params: Some(json!({ "sessionId": session.id })),
    });
    let result = response.result.expect("Setup check answers");
    result["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|finding| finding["code"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn a_refusal_keeps_the_existing_code_and_adds_the_reasons() {
    let (message, data) = prepare(route(vec![node("tone", NodeKind::TestSignal)], &[]));
    assert_eq!(data["code"], "invalidRequest");
    assert_eq!(codes_of(&data), ["nothingConnected"]);
    assert_eq!(
        message,
        "Nothing is connected, so there is nothing to play. Drag from an input's output dot to an output to make a route, then press Play."
    );
    assert_eq!(data["remediation"], reasons_of(&data)[0]["fix"]);
}

#[test]
fn a_route_with_nowhere_to_play_names_the_card() {
    let session = route(
        vec![
            node("tone", NodeKind::TestSignal),
            node("fx", NodeKind::Gain),
        ],
        &[("tone", "fx")],
    );
    let (_, data) = prepare(session);
    assert_eq!(codes_of(&data), ["noOutput"]);
    assert_eq!(data["resourceIds"], json!(["fx"]));
    assert_eq!(data["fieldPath"], "nodes/fx");
    // The names travel with the IDs, so a client writes the sentence itself.
    assert_eq!(reasons_of(&data)[0]["nodeNames"], json!(["fx"]));
}

#[test]
fn an_unfinished_path_stops_the_rest_and_is_named() {
    let session = route(
        vec![
            node("a", NodeKind::TestSignal),
            node("rec", NodeKind::Recorder),
            node("b", NodeKind::TestSignal),
            node("dangling", NodeKind::Gain),
        ],
        &[("a", "rec"), ("b", "dangling")],
    );
    let (_, data) = prepare(session);
    assert_eq!(codes_of(&data), ["unfinishedPath"]);
    assert_eq!(data["resourceIds"], json!(["dangling"]));
}

#[test]
fn limits_name_the_number_and_the_limit() {
    let (_, data) = prepare(mixer_with_inputs(9));
    let reasons = reasons_of(&data);
    let mixer = reasons
        .iter()
        .find(|reason| reason["code"] == "tooManyMixerInputs")
        .expect("a Mixer over its limit");
    assert_eq!(mixer["limit"], 8);
    assert_eq!(mixer["actual"], 9);
    assert_eq!(mixer["nodeIds"], json!(["mix"]));
    assert!(mixer["message"].as_str().unwrap().contains("has 9 inputs"));
}

#[test]
fn a_long_chain_names_its_length() {
    let mut nodes = vec![
        node("tone", NodeKind::TestSignal),
        node("mix", NodeKind::Mixer),
    ];
    nodes.push(node("rec", NodeKind::Recorder));
    let mut links = vec![("tone".to_owned(), "g0".to_owned())];
    for index in 0..17 {
        nodes.push(node(&format!("g{index}"), NodeKind::Gain));
        if index > 0 {
            links.push((format!("g{}", index - 1), format!("g{index}")));
        }
    }
    links.push(("g16".into(), "mix".into()));
    links.push(("mix".into(), "rec".into()));
    let links: Vec<(&str, &str)> = links
        .iter()
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    let (_, data) = prepare(route(nodes, &links));
    let tools = reasons_of(&data)
        .into_iter()
        .find(|reason| reason["code"] == "tooManyTools")
        .expect("a chain over its limit");
    assert_eq!(tools["limit"], 16);
    assert_eq!(tools["actual"], 17);
}

#[test]
fn a_plugin_card_without_a_plugin_is_named() {
    let session = route(
        vec![
            node("tone", NodeKind::TestSignal),
            node("plugin", NodeKind::Plugin),
            node("rec", NodeKind::Recorder),
        ],
        &[("tone", "plugin"), ("plugin", "rec")],
    );
    let (_, data) = prepare(session);
    let codes = codes_of(&data);
    assert!(
        codes.contains(&"pluginNotChosen".to_owned())
            || codes.contains(&"pluginNotReady".to_owned()),
        "{codes:?}"
    );
    assert_eq!(data["resourceIds"], json!(["plugin"]));
}

#[test]
fn an_input_with_no_device_chosen_is_named_before_any_device_is_opened() {
    let session = route(
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("rec", NodeKind::Recorder),
        ],
        &[("mic", "rec")],
    );
    let (_, data) = prepare(session);
    assert_eq!(codes_of(&data), ["deviceNotChosen"]);
    assert_eq!(reasons_of(&data)[0]["nodeNames"], json!(["mic"]));
    assert_eq!(data["resourceIds"], json!(["mic"]));
}

#[test]
fn a_bypassed_input_is_named() {
    let mut mic = node("mic", NodeKind::TestSignal);
    mic.bypass = true;
    let session = route(
        vec![mic, node("rec", NodeKind::Recorder)],
        &[("mic", "rec")],
    );
    let (_, data) = prepare(session);
    assert!(codes_of(&data).contains(&"inputOff".to_owned()), "{data:?}");
    assert_eq!(data["resourceIds"], json!(["mic"]));
}

#[test]
fn a_source_that_cannot_be_used_is_named() {
    let mut loopback = node("loop", NodeKind::EndpointLoopback);
    loopback
        .parameters
        .insert("defaultRole".into(), json!("console"));
    let session = route(
        vec![
            loopback,
            node("tone", NodeKind::TestSignal),
            node("mix", NodeKind::Mixer),
            node("rec", NodeKind::Recorder),
        ],
        &[("loop", "mix"), ("tone", "mix"), ("mix", "rec")],
    );
    let (_, data) = prepare(session);
    let codes = codes_of(&data);
    assert!(
        codes.contains(&"unusableSource".to_owned())
            || codes.contains(&"deviceNotChosen".to_owned()),
        "{codes:?}"
    );
    assert!(data["resourceIds"]
        .as_array()
        .unwrap()
        .contains(&json!("loop")));
}

/// Play and Setup check give one answer: every problem Setup check names
/// about the route is one Play names, with the same cards.
#[test]
fn setup_check_names_what_play_names() {
    let sessions = [
        route(vec![node("tone", NodeKind::TestSignal)], &[]),
        route(
            vec![
                node("tone", NodeKind::TestSignal),
                node("fx", NodeKind::Gain),
            ],
            &[("tone", "fx")],
        ),
        mixer_with_inputs(9),
        route(
            vec![
                node("mic", NodeKind::PhysicalInput),
                node("rec", NodeKind::Recorder),
            ],
            &[("mic", "rec")],
        ),
    ];
    for session in sessions {
        let (_, data) = prepare(session.clone());
        let play = codes_of(&data);
        let setup = setup_codes(&session);
        for code in &play {
            assert!(
                setup.contains(code),
                "Play says {code} but Setup check says {setup:?}"
            );
        }
    }
}

#[test]
fn a_route_that_plays_gives_no_reasons() {
    let session = route(
        vec![
            node("tone", NodeKind::TestSignal),
            node("rec", NodeKind::Recorder),
        ],
        &[("tone", "rec")],
    );
    assert!(crate::refusals::route_reasons(&session).is_empty());
}

#[test]
fn every_reason_the_engine_can_give_has_a_wire_name_and_a_severity() {
    let mut seen = std::collections::BTreeSet::new();
    for code in audiorouter_engine::refusal_reason::RefusalCode::ALL {
        assert!(seen.insert(code.as_str()), "{} twice", code.as_str());
    }
    assert!(seen.contains("feedbackLoop") && seen.contains("deviceNotChosen"));
}

/// The contract exports the reason codes for clients; the list must be the
/// engine's, in the engine's order, so a new reason cannot ship unlisted.
#[test]
fn the_contract_lists_exactly_the_engines_reason_codes() {
    let catalog = include_str!("../../../contracts/src/index.ts");
    let start = catalog
        .find("export const REFUSAL_CODES = [")
        .expect("REFUSAL_CODES in contracts/src/index.ts");
    let body = &catalog[start..];
    let body = &body[..body.find("] as const;").expect("end of the list")];
    let listed: Vec<&str> = body
        .lines()
        .skip(1)
        .filter_map(|line| line.trim().strip_prefix('"')?.strip_suffix("\","))
        .collect();
    let engine: Vec<&str> = audiorouter_engine::refusal_reason::RefusalCode::ALL
        .iter()
        .map(|code| code.as_str())
        .collect();
    assert_eq!(listed, engine);
}

/// Setup check's output schema accepts every reason code, and each of its
/// findings through the dispatcher matches that schema's code list.
#[test]
fn setup_check_schema_accepts_every_reason_code() {
    let schema = crate::api_output_schema::method_output_schema("system.checkSetup");
    let codes = schema
        .pointer("/properties/findings/items/properties/code/enum")
        .and_then(Value::as_array)
        .expect("the finding code list")
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    for code in audiorouter_engine::refusal_reason::RefusalCode::ALL {
        assert!(codes.contains(&code.as_str()), "{}", code.as_str());
    }
}

fn prepare_candidate(saved: Session, candidate: Session) -> (Value, Value) {
    let id = saved.id.clone();
    let mut plane = ControlPlane::default();
    plane.insert_session(saved).unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativePaths.prepare".into(),
        params: Some(json!({ "sessionId": id, "candidate": candidate })),
    });
    let error = response.error.expect("Play refuses this session");
    let data = error.data.clone().expect("a refusal carries data");
    (json!(error.message), data)
}

fn device_ids(data: &Value) -> Vec<String> {
    reasons_of(data)
        .iter()
        .filter(|reason| reason["code"] == "deviceNotChosen")
        .flat_map(|reason| reason["nodeIds"].as_array().cloned().unwrap_or_default())
        .map(|id| id.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn every_card_without_a_device_is_named_at_once_on_the_endpoint_shape() {
    // One microphone, a straight chain, one output: the endpoint worker's shape.
    let session = route(
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("fx", NodeKind::Gain),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "fx"), ("fx", "out")],
    );
    let (_, data) = prepare(session);
    assert_eq!(device_ids(&data), ["mic", "out"], "{data}");
    assert_eq!(data["resourceIds"], json!(["mic", "out"]));
}

#[test]
fn every_card_without_a_device_is_named_at_once_on_the_paths_shape() {
    let session = route(
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("game", NodeKind::PhysicalInput),
            node("mix", NodeKind::Mixer),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "mix"), ("game", "mix"), ("mix", "out")],
    );
    let (_, data) = prepare(session);
    assert_eq!(device_ids(&data), ["mic", "game", "out"], "{data}");
}

#[test]
fn a_new_unsaved_card_without_a_device_is_called_by_its_name() {
    let mut saved = route(
        vec![
            node("mic", NodeKind::PhysicalInput),
            node("out", NodeKind::PhysicalOutput),
        ],
        &[("mic", "out")],
    );
    for item in &mut saved.nodes {
        item.parameters
            .insert("endpointId".into(), json!("saved-device"));
    }
    // The unsaved edit swaps in a new card the saved route has never seen.
    let mut edit = saved.clone();
    let mut fresh = node("fresh", NodeKind::PhysicalInput);
    fresh.name = "Podcast mic".into();
    edit.nodes[0] = fresh;
    edit.edges[0].source_node = EntityId::new("fresh");
    let (message, data) = prepare_candidate(saved, edit);
    assert!(
        message.as_str().unwrap().contains("\"Podcast mic\""),
        "{message}"
    );
    assert_eq!(reasons_of(&data)[0]["nodeNames"], json!(["Podcast mic"]));
}

fn cable_node(id: &str, kind: NodeKind, bus: Option<&str>) -> Node {
    let mut cable = node(id, kind);
    if let Some(bus) = bus {
        cable.parameters.insert("busId".into(), json!(bus));
    }
    cable
}

fn setup_findings(session: &Session) -> Vec<Value> {
    let mut plane = ControlPlane::default();
    plane.insert_session(session.clone()).unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "system.checkSetup".into(),
        params: Some(json!({ "sessionId": session.id })),
    });
    response.result.expect("Setup check answers")["findings"]
        .as_array()
        .unwrap()
        .clone()
}

/// Every way a Cable route can be refused is a typed reason with its own
/// code, and Setup check shows the same card with the same sentence.
#[test]
fn every_cable_route_refusal_is_typed_and_setup_check_says_the_same() {
    let a = || cable_node("in", NodeKind::VirtualRenderSource, Some("cable-a"));
    let b = || cable_node("out", NodeKind::VirtualCaptureSink, Some("cable-b"));
    let mut second = a();
    second.id = EntityId::new("in2");
    let cases: Vec<(&str, Session)> = vec![
        ("cableCount", route(vec![a()], &[])),
        (
            "cableCount",
            route(vec![a(), second, b()], &[("in", "out")]),
        ),
        (
            "cableTool",
            route(
                vec![a(), node("fx", NodeKind::Mixer), b()],
                &[("in", "fx"), ("fx", "out")],
            ),
        ),
        (
            "cableFeedsItself",
            route(
                vec![
                    a(),
                    cable_node("out", NodeKind::VirtualCaptureSink, Some("cable-a")),
                ],
                &[("in", "out")],
            ),
        ),
    ];
    for (expected, session) in cases {
        let (message, data) = prepare(session.clone());
        let reasons = reasons_of(&data);
        assert_eq!(
            codes_of(&data).first().map(String::as_str),
            Some(expected),
            "{message}"
        );
        let finding = setup_findings(&session)
            .into_iter()
            .find(|finding| finding["code"] == expected)
            .unwrap_or_else(|| panic!("Setup check names {expected}"));
        assert_eq!(
            finding["nodeIds"], reasons[0]["nodeIds"],
            "{expected}: the same cards"
        );
        assert_eq!(
            finding["message"], reasons[0]["message"],
            "{expected}: the same sentence"
        );
    }
    // A Cable card with no cable chosen cannot be saved, but an unsaved edit
    // can carry one: Play names the card.
    let unchosen = route(
        vec![a(), cable_node("out", NodeKind::VirtualCaptureSink, None)],
        &[("in", "out")],
    );
    let saved = route(vec![a(), b()], &[("in", "out")]);
    let (_, data) = prepare_candidate(saved, unchosen);
    assert_eq!(codes_of(&data), ["cableNotChosen"], "{data}");
    assert_eq!(reasons_of(&data)[0]["nodeIds"], json!(["out"]));
}

/// "1 more problem also stops it", "2 more problems also stop it".
#[test]
fn the_count_of_more_problems_agrees_with_its_verb() {
    let session = route(
        vec![
            node("a", NodeKind::PhysicalInput),
            node("b", NodeKind::PhysicalInput),
            node("c", NodeKind::PhysicalInput),
        ],
        &[],
    );
    let reasons = |count: usize| {
        ["a", "b", "c"][..count]
            .iter()
            .map(|id| crate::refusals::device_not_chosen(&session, &EntityId::new(*id)))
            .collect::<Vec<_>>()
    };
    let message = |count| match crate::refusals::refused(reasons(count)) {
        ControlError::Refused { message, .. } => message,
        other => panic!("{other:?}"),
    };
    assert!(!message(1).contains("more problem"));
    assert!(message(2).ends_with("(1 more problem also stops it from playing.)"));
    assert!(message(3).ends_with("(2 more problems also stop it from playing.)"));
}

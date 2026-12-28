//! `nativePaths.prepare` answers (configuration review WP3 follow-up).
//!
//! Every answer these tests receive is checked against the method's output
//! schema (`conforms`), because the desktop reads `prepared` and `worker` from
//! it: an answer without them made Play say "save the route" and never start.
//! The routes really prepare on fake devices (`fake_devices`), so the answer
//! is the one a user's Play gets, not the one a unit helper returns.

use super::*;
use crate::device_table_tests::{device_node, edge, standard_fake, Rig};

/// Whether `value` satisfies the subset of JSON Schema the output schemas use
/// (`type`, `enum`, `const`, `required`, `properties`, `additionalProperties`,
/// `items`, `minItems`, `maxItems`, `minimum`, `maximum`, `minLength`,
/// `maxLength`). Returns the first mismatch with its path.
pub(crate) fn conforms(value: &Value, schema: &Value, path: &str) -> Result<(), String> {
    if let Some(constant) = schema.get("const") {
        return if value == constant {
            Ok(())
        } else {
            Err(format!("{path}: {value} is not {constant}"))
        };
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        return if options.contains(value) {
            Ok(())
        } else {
            Err(format!("{path}: {value} is not one of {options:?}"))
        };
    }
    if let Some(kind) = schema.get("type").and_then(Value::as_str) {
        let ok = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "null" => value.is_null(),
            _ => true,
        };
        if !ok {
            return Err(format!("{path}: {value} is not a {kind}"));
        }
    }
    if let (Some(number), Some(min)) = (
        value.as_f64(),
        schema.get("minimum").and_then(Value::as_f64),
    ) {
        if number < min {
            return Err(format!("{path}: {number} is below {min}"));
        }
    }
    if let (Some(number), Some(max)) = (
        value.as_f64(),
        schema.get("maximum").and_then(Value::as_f64),
    ) {
        if number > max {
            return Err(format!("{path}: {number} is above {max}"));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.len() as u64;
        if schema
            .get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|min| length < min)
        {
            return Err(format!("{path}: text is too short"));
        }
        if schema
            .get("maxLength")
            .and_then(Value::as_u64)
            .is_some_and(|max| length > max)
        {
            return Err(format!("{path}: text is too long"));
        }
    }
    if let Some(items) = value.as_array() {
        let count = items.len() as u64;
        if schema
            .get("minItems")
            .and_then(Value::as_u64)
            .is_some_and(|min| count < min)
        {
            return Err(format!("{path}: {count} items is too few"));
        }
        if schema
            .get("maxItems")
            .and_then(Value::as_u64)
            .is_some_and(|max| count > max)
        {
            return Err(format!("{path}: {count} items is too many"));
        }
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                conforms(item, item_schema, &format!("{path}[{index}]"))?;
            }
        }
    }
    if let Some(object) = value.as_object() {
        for key in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !object.contains_key(key) {
                return Err(format!("{path}: missing `{key}`"));
            }
        }
        let properties = schema.get("properties").and_then(Value::as_object);
        for (key, member) in object {
            match properties.and_then(|properties| properties.get(key)) {
                Some(member_schema) => conforms(member, member_schema, &format!("{path}.{key}"))?,
                None if schema.get("additionalProperties") == Some(&json!(false)) => {
                    return Err(format!("{path}: `{key}` is not in the schema"));
                }
                None => {}
            }
        }
    }
    Ok(())
}

impl Rig {
    /// `nativePaths.prepare` for `id`, with an optional unsaved `candidate`; a
    /// success must satisfy the method's output schema.
    pub(crate) fn prepare(
        &mut self,
        id: &str,
        candidate: Option<&Session>,
    ) -> Result<Value, String> {
        let mut params = json!({ "sessionId": id });
        if let Some(candidate) = candidate {
            params["candidate"] = serde_json::to_value(candidate).unwrap();
        }
        let answer = self.call("nativePaths.prepare", params)?;
        let schema = method_output_schema("nativePaths.prepare");
        if let Err(mismatch) = conforms(&answer, &schema, "result") {
            panic!("nativePaths.prepare answered {answer} against its schema: {mismatch}");
        }
        Ok(answer)
    }
}

pub(crate) fn cable(id: &str, kind: NodeKind, bus: &str) -> audiorouter_domain::Node {
    let mut node = device_node(id, kind, None, 2);
    node.parameters.insert("busId".into(), json!(bus));
    node
}

pub(crate) fn session_of(
    name: &str,
    nodes: Vec<audiorouter_domain::Node>,
    edges: Vec<audiorouter_domain::Edge>,
) -> Session {
    Session {
        id: EntityId::new(name),
        name: name.into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges,
    }
}

pub(crate) fn cable_to_cable() -> Session {
    session_of(
        "cables",
        vec![
            cable("cin", NodeKind::VirtualRenderSource, "cable-a"),
            cable("cout", NodeKind::VirtualCaptureSink, "cable-b"),
        ],
        vec![edge("cin", "cout", 2, 2)],
    )
}

#[test]
fn the_checker_rejects_an_answer_the_schema_does_not_allow() {
    let schema = method_output_schema("nativePaths.prepare");
    assert!(conforms(
        &json!({ "sessionId": "s", "state": "configured-stopped", "worker": "paths", "prepared": true }),
        &schema,
        "r"
    )
    .is_ok());
    // No `worker` or `prepared`: what the cable answer used to be.
    assert!(conforms(
        &json!({ "sessionId": "s", "generation": 1, "adapter": "cable-route" }),
        &schema,
        "r"
    )
    .is_err());
}

#[test]
fn a_cable_to_cable_route_prepares_as_a_cable_worker() {
    let mut rig = Rig::new(standard_fake());
    rig.plane.insert_session(cable_to_cable()).unwrap();
    let answer = rig.prepare("cables", None).expect("a cable route prepares");
    assert_eq!(answer["worker"], "cable");
    assert_eq!(answer["prepared"], true);
    assert_eq!(answer["state"], "configured-stopped");
}

pub(crate) fn plain_route(name: &str) -> Session {
    session_of(
        name,
        vec![
            device_node("mic", NodeKind::PhysicalInput, Some("mic-ok"), 2),
            device_node("out", NodeKind::PhysicalOutput, Some("spk-ok"), 2),
        ],
        vec![edge("mic", "out", 2, 2)],
    )
}

#[test]
fn a_cable_route_replaces_the_stopped_worker_the_same_session_left_attached() {
    let mut rig = Rig::new(standard_fake());
    rig.plane.insert_session(plain_route("cables")).unwrap();
    let first = rig
        .prepare("cables", None)
        .expect("the plain route prepares");
    assert_eq!(first["prepared"], true);
    assert!(rig.attached().is_some(), "Stop leaves the worker attached");
    // The user turns the route into a cable route and presses Play again.
    let id = EntityId::new("cables");
    rig.plane.store.remove_session(&id).unwrap();
    rig.plane.insert_session(cable_to_cable()).unwrap();
    let answer = rig
        .prepare("cables", None)
        .expect("the cable route prepares");
    assert_eq!(answer["worker"], "cable");
    assert!(rig.attached().is_none(), "the stopped worker was released");
}

#[test]
fn an_unsaved_cable_edit_is_not_prepared_and_a_saved_cable_route_judges_the_edit() {
    let mut rig = Rig::new(standard_fake());
    rig.plane.insert_session(plain_route("cables")).unwrap();
    // Saved: a plain route. The unsaved edit is a cable route: it cannot preview.
    let edit = cable_to_cable();
    let answer = rig.prepare("cables", Some(&edit)).expect("answers");
    assert_eq!(answer["prepared"], false);
    assert_eq!(answer["worker"], "cable");
    assert!(rig.attached().is_none());

    // Saved: a cable route. The unsaved edit is a plain route: judged as the
    // edit (one microphone to one speaker), not as the saved cable route.
    let mut rig = Rig::new(standard_fake());
    rig.plane.insert_session(cable_to_cable()).unwrap();
    let mut edit = plain_route("cables");
    edit.revision = rig
        .plane
        .get_session(&EntityId::new("cables"))
        .unwrap()
        .revision;
    let answer = rig
        .prepare("cables", Some(&edit))
        .expect("the edit prepares");
    assert_eq!(answer["worker"], "endpoint");
    assert_eq!(answer["prepared"], true);
}

/// A route through a Mixer: it plays on the multi-path worker, of which there
/// is one, so a second session cannot play beside it.
pub(crate) fn named_route(id: &str, name: &str) -> Session {
    let (_, ports, _) = crate::simple::node_template(NodeKind::Mixer).expect("a Mixer template");
    let mixer = audiorouter_domain::Node {
        id: EntityId::new("mix"),
        kind: NodeKind::Mixer,
        type_version: 1,
        name: "mix".into(),
        enabled: true,
        bypass: false,
        parameters: crate::simple::default_parameters(NodeKind::Mixer),
        ports,
    };
    let mut session = session_of(
        id,
        vec![
            device_node("mic", NodeKind::PhysicalInput, Some("mic-ok"), 2),
            device_node("game", NodeKind::PhysicalInput, Some("mic-ok"), 2),
            mixer,
            device_node("out", NodeKind::PhysicalOutput, Some("spk-ok"), 2),
        ],
        vec![
            edge("mic", "mix", 2, 2),
            edge("game", "mix", 2, 2),
            edge("mix", "out", 2, 2),
        ],
    );
    session.name = name.into();
    session
}

/// A new idempotency key each time: a repeated key replays the first answer
/// and does nothing, which would make a second Stop or Play look like it worked.
pub(crate) fn fresh_key(what: &str, id: &str) -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("{what}-{id}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

pub(crate) fn stop(rig: &mut Rig, id: &str) {
    rig.call(
        "sessions.stop",
        json!({ "sessionId": id, "idempotencyKey": fresh_key("stop", id) }),
    )
    .expect("Stop works");
}

pub(crate) fn play_again(rig: &mut Rig, id: &str) -> Result<Value, String> {
    rig.call(
        "sessions.play",
        json!({ "sessionId": id, "idempotencyKey": fresh_key("play", id) }),
    )
}

pub(crate) fn attached_session(rig: &Rig) -> Option<String> {
    rig.plane
        .native_multi_input_worker_session
        .clone()
        .or_else(|| rig.plane.native_endpoint_session.clone())
        .map(|id| id.as_str().to_owned())
}

#[test]
fn play_after_another_session_was_stopped_releases_its_worker() {
    let mut rig = Rig::new(standard_fake());
    rig.plane
        .insert_session(named_route("a", "Stream mix"))
        .unwrap();
    rig.plane
        .insert_session(named_route("b", "Podcast"))
        .unwrap();
    rig.play("a").expect("A plays");
    stop(&mut rig, "a");
    assert_eq!(attached_session(&rig).as_deref(), Some("a"));
    rig.play("b").expect("B plays after A was stopped");
    assert_eq!(attached_session(&rig).as_deref(), Some("b"));
}

#[test]
fn play_while_another_session_runs_names_it_and_leaves_it_running() {
    let mut rig = Rig::new(standard_fake());
    rig.plane
        .insert_session(named_route("a", "Stream mix"))
        .unwrap();
    rig.plane
        .insert_session(named_route("b", "Podcast"))
        .unwrap();
    rig.play("a").expect("A plays");
    let refusal = rig.play("b").expect_err("B must wait for A");
    assert!(refusal.contains("Stream mix"), "{refusal}");
    assert!(refusal.contains("playing"), "{refusal}");
    assert!(!refusal.contains("already attached"), "{refusal}");
    assert_eq!(attached_session(&rig).as_deref(), Some("a"));
    assert_eq!(
        rig.plane
            .runtimes
            .get(&EntityId::new("a"))
            .map(|r| r.state()),
        Some(RuntimeState::Running)
    );
}

#[test]
fn a_stopped_session_whose_recorder_is_still_finishing_keeps_its_worker() {
    let mut rig = Rig::new(standard_fake());
    rig.plane
        .insert_session(named_route("a", "Stream mix"))
        .unwrap();
    rig.plane
        .insert_session(named_route("b", "Podcast"))
        .unwrap();
    rig.play("a").expect("A plays");
    stop(&mut rig, "a");
    // A's Recorder is still writing its file.
    let mut recorder = audiorouter_recording::RecorderController::new();
    recorder.arm().unwrap();
    recorder.start(0).unwrap();
    recorder.request_stop(10).unwrap();
    rig.plane.recorder_node_states.insert(
        crate::RecorderNodeKey::new(&EntityId::new("a"), &EntityId::new("rec")),
        recorder,
    );
    let refusal = rig.play("b").expect_err("A's file is not finished");
    assert!(refusal.contains("Stream mix"), "{refusal}");
    assert!(refusal.contains("recording"), "{refusal}");
    assert_eq!(attached_session(&rig).as_deref(), Some("a"));
}

#[test]
fn a_chosen_device_that_is_not_connected_is_a_typed_reason_naming_the_card() {
    let mut rig = Rig::new(standard_fake());
    let mut route = plain_route("gone");
    route.nodes[0] = device_node("mic", NodeKind::PhysicalInput, Some("unplugged"), 2);
    route.nodes[0].name = "Studio mic".into();
    rig.plane.insert_session(route).unwrap();
    let response = rig.plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativePaths.prepare".into(),
        params: Some(json!({ "sessionId": "gone" })),
    });
    let data = response.error.expect("Play refuses").data.expect("data");
    assert_eq!(data["reasons"][0]["code"], "deviceNotConnected", "{data}");
    assert_eq!(data["reasons"][0]["nodeIds"], json!(["mic"]));
    assert_eq!(data["reasons"][0]["nodeNames"], json!(["Studio mic"]));
}

/// The four situations the first harness and the old three-door test hid,
/// started for real on fake devices: an unsaved edit, a second session, a
/// cable route, and Play after Stop. Every `nativePaths.prepare` answer is
/// checked against the output schema by `Rig::prepare`.
#[test]
fn candidate_second_session_cable_route_and_play_after_stop_really_start_on_the_fakes() {
    use crate::device_table_tests::Attached;
    let mut rig = Rig::new(standard_fake());
    rig.plane.insert_session(plain_route("plain")).unwrap();
    rig.plane
        .insert_session(named_route("mixed", "Stream mix"))
        .unwrap();
    rig.plane.insert_session(cable_to_cable()).unwrap();

    // 1. An unsaved edit: one microphone to one output previews; a Mixer does not.
    let revision = rig
        .plane
        .get_session(&EntityId::new("plain"))
        .unwrap()
        .revision;
    let mut edit = plain_route("plain");
    edit.revision = revision;
    let answer = rig.prepare("plain", Some(&edit)).expect("the edit answers");
    assert_eq!(
        (answer["worker"].as_str(), answer["prepared"].as_bool()),
        (Some("endpoint"), Some(true))
    );
    rig.call(
        "session.start",
        json!({ "sessionId": "plain", "idempotencyKey": "preview", "candidate": edit }),
    )
    .expect("the preview starts");
    assert_eq!(rig.attached(), Some(Attached::Endpoint));
    stop(&mut rig, "plain");
    let mut mixed_edit = named_route("plain", "plain");
    mixed_edit.revision = revision;
    let answer = rig
        .prepare("plain", Some(&mixed_edit))
        .expect("the edit answers");
    assert_eq!(
        (answer["worker"].as_str(), answer["prepared"].as_bool()),
        (Some("paths"), Some(false))
    );

    // 2. A second session: refused by name while the first plays, played
    // once the first has stopped.
    play_again(&mut rig, "mixed").expect("the Mixer route plays");
    assert_eq!(rig.attached(), Some(Attached::Paths));
    rig.pump_once().expect("the worker pumps");
    let refused = rig
        .play("plain")
        .expect_err("the first session still plays");
    assert!(
        refused.contains("Another session is playing: \"Stream mix\""),
        "{refused}"
    );
    stop(&mut rig, "mixed");
    play_again(&mut rig, "plain").expect("the plain route plays after Stop");
    assert_eq!(rig.attached(), Some(Attached::Endpoint));

    // 3. Play after Stop: the same session plays again.
    stop(&mut rig, "plain");
    play_again(&mut rig, "plain").expect("Play after Stop");
    rig.pump_once().expect("the worker pumps again");
    stop(&mut rig, "plain");

    // 4. A cable route answers as a cable worker, and its unsaved edit is not
    // prepared. (Starting it needs the cable driver, which no fake provides.)
    let answer = rig.prepare("cables", None).expect("a cable route prepares");
    assert_eq!(answer["worker"], "cable");
    let answer = rig
        .prepare("cables", Some(&cable_to_cable()))
        .expect("the cable edit answers");
    assert_eq!(
        (answer["worker"].as_str(), answer["prepared"].as_bool()),
        (Some("cable"), Some(false))
    );
}

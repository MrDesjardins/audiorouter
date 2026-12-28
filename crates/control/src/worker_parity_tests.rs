//! WP3 (configuration review F14–F17): the desktop, REST and MCP must give the
//! same answer when a saved session is played. All three reach
//! `nativePaths.prepare` (the desktop calls it; `sessions.play`, which REST and
//! the MCP `play` tool use, calls the same handler), so the worker is chosen by
//! `choose_native_worker` and nowhere else.
//!
//! Every named session of the engine's configuration matrix runs here, with
//! every device node given an exact endpoint and a fake inventory that lists
//! them (an unbound or missing device would make every door say "choose the
//! device" and prove nothing). No sound card is touched: the endpoints are
//! names no machine has.

use super::{choose_native_worker, fixture_cases, FixtureCase, NativeWorker};
use crate::ControlPlane;
use audiorouter_domain::{EntityId, NodeKind, Session};
use audiorouter_engine::compile_native_paths_with_plugin_flags;
use audiorouter_protocol::JsonRpcRequest;
use audiorouter_windows_audio::{EndpointDirection, EndpointInfo};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn endpoint(id: &str, direction: EndpointDirection, channels: u8) -> EndpointInfo {
    EndpointInfo {
        id: id.to_owned(),
        direction,
        default_period_100ns: 100_000,
        minimum_period_100ns: 30_000,
        sample_rate_hz: 48_000,
        channels: u16::from(channels),
        bits_per_sample: 32,
        format_tag: 3,
        channel_mask: 0,
        subformat_guid: String::new(),
    }
}

/// The session with an exact endpoint on every device node that has none, and
/// the inventory that lists each of them.
fn bound(case: &FixtureCase) -> (Session, Vec<EndpointInfo>) {
    let mut session = case.session.clone();
    let mut inventory: Vec<EndpointInfo> = Vec::new();
    for node in &mut session.nodes {
        let direction = match node.kind {
            NodeKind::PhysicalInput => EndpointDirection::Capture,
            NodeKind::PhysicalOutput => EndpointDirection::Render,
            _ => continue,
        };
        let channels = node.ports.first().map_or(2, |port| port.channels);
        let id = match node.parameters.get("endpointId").and_then(Value::as_str) {
            Some(id) => id.to_owned(),
            None => {
                let id = format!("test-endpoint-{}", node.id.as_str());
                node.parameters.insert("endpointId".into(), json!(id));
                id
            }
        };
        if !inventory
            .iter()
            .any(|item| item.id == id && item.direction == direction)
        {
            inventory.push(endpoint(&id, direction, channels));
        }
    }
    (session, inventory)
}

fn plane_with(session: &Session, inventory: Vec<EndpointInfo>) -> ControlPlane {
    let mut plane = ControlPlane {
        test_endpoint_inventory: Some(inventory),
        ..ControlPlane::default()
    };
    plane.insert_session(session.clone()).unwrap();
    plane
}

/// What a door answered: nothing on success, else the code and the message.
fn answer(plane: &mut ControlPlane, method: &str, params: Value) -> Option<(i64, String)> {
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: Some(params),
    });
    response
        .error
        .map(|error| (i64::from(error.code), error.message))
}

/// Fake devices that list every endpoint the bound session names.
fn fake_listing(inventory: &[EndpointInfo]) -> std::sync::Arc<crate::fake_devices::FakeDevices> {
    let fake = crate::fake_devices::FakeDevices::new();
    for info in inventory {
        fake.add(info.clone(), &info.id);
    }
    fake
}

/// What a door did, really: the answer of the call and the worker it left
/// attached. The workers open fake devices, so Play really prepares and starts.
#[derive(Debug, PartialEq)]
struct Outcome {
    answer: Result<(), String>,
    attached: Option<crate::device_table_tests::Attached>,
}

fn started_by_the_desktop(session: &Session, inventory: &[EndpointInfo]) -> Outcome {
    let mut rig = crate::device_table_tests::Rig::new(fake_listing(inventory));
    rig.plane.insert_session(session.clone()).unwrap();
    let id = session.id.as_str();
    let answer = rig
        .call("nativePaths.prepare", json!({ "sessionId": id }))
        .and_then(|_| {
            rig.call(
                "session.start",
                json!({ "sessionId": id, "idempotencyKey": "start-1" }),
            )
        })
        .map(|_| ());
    Outcome {
        answer,
        attached: rig.attached(),
    }
}

fn started_by_rest_and_mcp(session: &Session, inventory: &[EndpointInfo]) -> Outcome {
    let mut rig = crate::device_table_tests::Rig::new(fake_listing(inventory));
    rig.plane.insert_session(session.clone()).unwrap();
    let answer = rig.play(session.id.as_str()).map(|_| ());
    Outcome {
        answer,
        attached: rig.attached(),
    }
}

/// Every matrix session is really started on fake devices through the
/// desktop's two calls and through `sessions.play`: the answers are the same,
/// and a session that plays is on the worker the one rule chose.
#[test]
fn the_desktop_and_sessions_play_really_start_the_chosen_worker_for_every_matrix_session() {
    use crate::device_table_tests::Attached;
    let (mut on_endpoint, mut on_paths) = (0, 0);
    for case in fixture_cases() {
        let (session, inventory) = bound(&case);
        let desktop = started_by_the_desktop(&session, &inventory);
        let play = started_by_rest_and_mcp(&session, &inventory);
        assert_eq!(desktop, play, "{}", case.name);
        if desktop.answer.is_ok() && desktop.attached.is_some() {
            let expected = match choose_native_worker(&session).worker {
                NativeWorker::SingleEndpoint => {
                    on_endpoint += 1;
                    Attached::Endpoint
                }
                NativeWorker::Paths => {
                    on_paths += 1;
                    Attached::Paths
                }
            };
            assert_eq!(desktop.attached, Some(expected), "{}", case.name);
        }
    }
    assert!(
        on_endpoint >= 8,
        "{on_endpoint} sessions played on the endpoint worker"
    );
    assert!(
        on_paths >= 10,
        "{on_paths} sessions played on the multi-path worker"
    );
}

#[test]
fn the_chosen_workers_own_compiler_gives_the_answer_the_matrix_recorded() {
    let generation = crate::RuntimeGeneration::new(1);
    let mut on_endpoint = 0;
    let mut differ: Vec<String> = Vec::new();
    for case in fixture_cases() {
        let (session, inventory) = bound(&case);
        let plane = plane_with(&session, inventory);
        let plays = match choose_native_worker(&session).worker {
            NativeWorker::SingleEndpoint => {
                on_endpoint += 1;
                assert_ne!(
                    case.single, "notApplicable",
                    "{}: chosen for the endpoint worker, whose compiler takes one input and one output",
                    case.name
                );
                (
                    audiorouter_engine::compile_session(&session, generation).is_ok(),
                    &case.single,
                )
            }
            NativeWorker::Paths => {
                let prepared = plane.native_paths_session(&session.id);
                let compiled = prepared.and_then(|prepared| {
                    compile_native_paths_with_plugin_flags(
                        &prepared,
                        generation,
                        &HashMap::new(),
                        &HashMap::new(),
                        &HashSet::new(),
                    )
                    .map(|_| ())
                    .map_err(|error| crate::ControlError::InvalidRequest(format!("{error:?}")))
                });
                (compiled.is_ok(), &case.multi)
            }
        };
        let got = if plays.0 { "plays" } else { "refused" };
        if got != plays.1 {
            differ.push(format!(
                "{}: compiles as {got}, matrix says {}",
                case.name, plays.1
            ));
        }
    }
    // F32 and F34 start and then fail while processing: the compilers accept
    // them, and the matrix records the run-time refusal. Nothing else may differ.
    differ.retain(|line| !line.starts_with("gap F32") && !line.starts_with("gap F34"));
    // An Audio File needs its decoded media and an Instrument its plugin stage,
    // which the control plane supplies when it prepares; this test has neither.
    differ.retain(|line| {
        !line.starts_with("kind: AudioFile") && !line.starts_with("kind: Instrument")
    });
    assert!(differ.is_empty(), "{differ:#?}");
    assert!(on_endpoint >= 8);
}

/// The default Microphone card has no device and is connected to nothing. It
/// must not stop Play of another route: the answer with it must be the answer
/// without it, on both workers, through the dispatcher.
#[test]
fn a_card_with_no_device_that_is_connected_to_nothing_does_not_stop_another_route() {
    let mut checked_single = false;
    let mut checked_paths = false;
    for case in fixture_cases() {
        let (session, inventory) = bound(&case);
        let worker = choose_native_worker(&session).worker;
        if (worker == NativeWorker::SingleEndpoint && checked_single)
            || (worker == NativeWorker::Paths && checked_paths)
        {
            continue;
        }
        let Some(template) = session
            .nodes
            .iter()
            .find(|node| node.kind == NodeKind::PhysicalInput)
        else {
            continue;
        };
        let mut with_idle = session.clone();
        for (index, kind) in [NodeKind::PhysicalInput, NodeKind::PhysicalOutput]
            .into_iter()
            .enumerate()
        {
            let mut idle = session
                .nodes
                .iter()
                .find(|node| node.kind == kind)
                .unwrap_or(template)
                .clone();
            idle.kind = kind;
            idle.id = EntityId::new(format!("idle-card-{index}"));
            idle.name = format!("Idle card {index}");
            idle.parameters.remove("endpointId");
            with_idle.nodes.push(idle);
        }
        let id = session.id.clone();
        let params = || json!({ "sessionId": id });
        let without = answer(
            &mut plane_with(&session, inventory.clone()),
            "nativePaths.prepare",
            params(),
        );
        let with = answer(
            &mut plane_with(&with_idle, inventory),
            "nativePaths.prepare",
            params(),
        );
        assert_eq!(with, without, "{}", case.name);
        if let Some((_, message)) = &with {
            assert!(!message.contains("Idle card"), "{}: {message}", case.name);
        }
        match worker {
            NativeWorker::SingleEndpoint => checked_single = true,
            NativeWorker::Paths => checked_paths = true,
        }
    }
    assert!(checked_single && checked_paths);
}

/// What `nativePaths.prepare` records as the route's source packet, with the
/// capture devices given these periods (in order), or `None` when it records
/// nothing. No sound card is touched: the prepare stops at opening the device,
/// after the figure is recorded.
fn packet_after_prepare(case_name: &str, periods_100ns: &[i64]) -> (NativeWorker, Option<u32>) {
    let case = fixture_cases()
        .into_iter()
        .find(|case| case.name == case_name)
        .unwrap_or_else(|| panic!("no fixture named {case_name}"));
    let (mut session, mut inventory) = bound(&case);
    // Every microphone node gets a device of its own, with its own period.
    inventory.retain(|endpoint| endpoint.direction != EndpointDirection::Capture);
    let microphones = session
        .nodes
        .iter_mut()
        .filter(|node| node.kind == NodeKind::PhysicalInput)
        .collect::<Vec<_>>();
    assert_eq!(microphones.len(), periods_100ns.len(), "{case_name}");
    for (node, period) in microphones.into_iter().zip(periods_100ns) {
        let id = format!("test-capture-{}", node.id.as_str());
        node.parameters.insert("endpointId".into(), json!(id));
        let channels = node.ports.first().map_or(2, |port| port.channels);
        let mut capture = endpoint(&id, EndpointDirection::Capture, channels);
        capture.default_period_100ns = *period;
        inventory.push(capture);
    }
    let worker = choose_native_worker(&session).worker;
    let mut plane = plane_with(&session, inventory);
    let id = session.id.clone();
    let _ = answer(
        &mut plane,
        "nativePaths.prepare",
        json!({ "sessionId": id }),
    );
    let recorded = plane
        .plugin_routes
        .get(&id)
        .map(|route| route.packet_frames);
    (worker, recorded)
}

/// The depth every plugin bridge of a route is lined up by is fixed when the
/// route's worker is prepared, from the periods of its capture devices, for
/// the endpoint worker and for the paths worker alike.
#[test]
fn the_prepared_route_records_the_packet_its_devices_hand_over() {
    // One microphone through a tool: the endpoint worker, whatever its period.
    for (period, frames) in [(50_000, 240), (100_000, 480), (200_000, 960), (0, 480)] {
        assert_eq!(
            packet_after_prepare("chain: a tool", &[period]),
            (NativeWorker::SingleEndpoint, Some(frames)),
            "period {period}"
        );
    }
    // Two microphones in a Mixer: the paths worker, and the larger packet.
    for (periods, frames) in [
        ([100_000, 100_000], 480),
        ([50_000, 200_000], 960),
        ([200_000, 50_000], 960),
    ] {
        assert_eq!(
            packet_after_prepare("same input device on two nodes", &periods),
            (NativeWorker::Paths, Some(frames)),
            "periods {periods:?}"
        );
    }
}

/// `nativeEndpoints.rebind` swaps the capture device under a prepared
/// worker. The new device's period, not the old one's, lines the route's
/// plugin bridges up from then on. (The rebind itself needs a live endpoint
/// monitor; this is the step it takes on success.)
#[cfg(windows)]
#[test]
fn a_rebound_capture_device_records_its_own_packet() {
    let mut plane = ControlPlane::default();
    let id = EntityId::new("route");
    plane.set_route_packet_frames(&id, 480);
    assert_eq!(plane.route_depth(&id), 4);
    let mut capture = endpoint("mic-2", EndpointDirection::Capture, 2);
    // 20 ms: the new device hands over twice the packet.
    capture.default_period_100ns = 200_000;
    plane.note_rebound_capture_period(&id, &capture);
    assert_eq!(plane.route_pipeline(&id).packet_frames, 960);
    assert_eq!(plane.route_depth(&id), 8);
    // A device that reports no period falls back to the 10 ms packet.
    capture.default_period_100ns = 0;
    plane.note_rebound_capture_period(&id, &capture);
    assert_eq!(plane.route_depth(&id), 4);
}

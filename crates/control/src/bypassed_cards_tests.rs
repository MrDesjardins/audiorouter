//! A bypassed card never blocks Play (configuration review, WP4 part 4).
//!
//! A bypassed input plays silence: when its device cannot be found or cannot be
//! opened, its application is not running, or Play cannot open its kind at
//! all, a silent stand-in takes its place and nothing else is opened for it. A
//! bypassed output never stops the other outputs. Turning the bypass off while
//! there is still nothing to open keeps the old graph playing and says why.
//!
//! Everything goes through `ControlPlane::dispatch` on the fake devices, so the
//! requests are the ones the desktop, REST and MCP send.

use super::*;
use crate::device_table_tests::{device_node, edge, standard_fake, Rig};
use crate::fake_devices::{endpoint_info, OpenFailure};
use crate::test_support::*;
use audiorouter_windows_audio::EndpointDirection::{Capture, Render};

const MIC: (f32, f32) = (0.4, 0.4);
const GAME: (f32, f32) = (0.1, 0.1);

fn fake() -> Arc<crate::fake_devices::FakeDevices> {
    let fake = standard_fake();
    fake.add(
        endpoint_info("game-ok", Capture, 2, 32, true, 48_000),
        "Game",
    );
    fake.add(
        endpoint_info("hp-ok", Render, 2, 32, true, 48_000),
        "Headphones",
    );
    fake.feed("mic-ok").set(MIC.0, MIC.1);
    fake.feed("game-ok").set(GAME.0, GAME.1);
    fake
}

/// The bypassed capture card `a` of a case, built for `kind`; `None` for a
/// kind that is not a capture, or whose source is not a device or application
/// that can be missing. Exhaustive on purpose (no `_` arm): a new kind must say
/// here what a bypassed one does.
fn bypassed_capture(kind: NodeKind) -> Option<Node> {
    let mut node = device_node("a", kind, None, 2);
    node.bypass = true;
    // A capture has an output port only.
    node.ports
        .retain(|port| port.direction == audiorouter_domain::PortDirection::Output);
    match kind {
        // The device it names is not plugged in.
        NodeKind::PhysicalInput => {
            node.parameters
                .insert("endpointId".into(), json!("mic-unplugged"));
            Some(node)
        }
        // The application is not running.
        NodeKind::ApplicationCapture => {
            node.parameters
                .insert("executable".into(), json!("no-such-application.exe"));
            node.parameters
                .insert("processPolicy".into(), json!("allVerifiedInstances"));
            Some(node)
        }
        // Sources Play cannot open at all (refused with `unusableSource` when
        // they are on): bypassed, they play silence like the others.
        NodeKind::EndpointLoopback => {
            node.parameters
                .insert("endpointId".into(), json!("spk-unplugged"));
            Some(node)
        }
        NodeKind::VirtualRenderSource => {
            node.parameters.insert("busId".into(), json!("cable-a"));
            Some(node)
        }
        // A socket, not a device or an application: nothing can be missing.
        NodeKind::NetworkReceive => None,
        NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => None,
    }
}

/// `a` and the game feed a Mixer into the speakers, so the route plays
/// something whatever `a` does.
fn route(a: Node) -> Session {
    Session {
        id: EntityId::new("bypassed-cards"),
        name: "bypassed-cards".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![
            a,
            device_node("game", NodeKind::PhysicalInput, Some("game-ok"), 2),
            device_node("mix", NodeKind::Mixer, None, 2),
            device_node("out", NodeKind::PhysicalOutput, Some("spk-ok"), 2),
        ],
        edges: vec![
            edge("a", "mix", 2, 2),
            edge("game", "mix", 2, 2),
            edge("mix", "out", 2, 2),
        ],
    }
}

fn play(rig: &mut Rig, session: Session) -> Result<Value, String> {
    let id = session.id.clone();
    rig.plane.insert_session(session).unwrap();
    rig.play(id.as_str())
}

fn assert_level(what: &str, got: [f32; 2], want: (f32, f32)) {
    assert!(
        (got[0] - want.0).abs() < 2e-3 && (got[1] - want.1).abs() < 2e-3,
        "{what}: heard {got:?}, wanted {want:?}"
    );
}

fn only_the_game_and_the_speakers_were_opened(rig: &Rig, what: &str) {
    for id in rig.fake.opened() {
        assert!(
            id == "game-ok" || id == "spk-ok",
            "{what}: opened {id}, which the route did not ask for ({:?})",
            rig.fake.opened()
        );
    }
}

/// For every capture kind: a bypassed card with nothing to open plays silence,
/// opens no other device, and the route plays what else it carries.
#[test]
fn a_bypassed_card_with_nothing_to_open_plays_silence_for_every_capture_kind() {
    let mut cases = 0;
    for kind in NodeKind::ALL {
        let Some(card) = bypassed_capture(kind) else {
            continue;
        };
        cases += 1;
        let what = format!("{kind:?}");
        let mut rig = Rig::new(fake());
        play(&mut rig, route(card)).unwrap_or_else(|error| panic!("{what}: Play refused: {error}"));
        // Only the game is heard, and no other microphone took its place.
        assert_level(&what, rig.heard("spk-ok"), GAME);
        only_the_game_and_the_speakers_were_opened(&rig, &what);
        // Setup check says the same as Play: nothing to fix on this card.
        let findings = rig
            .call(
                "system.checkSetup",
                json!({ "sessionId": "bypassed-cards" }),
            )
            .expect("Setup check answers");
        assert!(
            !findings.to_string().contains("unusableSource"),
            "{what}: {findings}"
        );
    }
    assert!(cases >= 4, "only {cases} capture kinds were exercised");
}

/// A pure cable-to-cable route with a bypassed Cable input stays on the cable
/// worker, whose latch keeps it silent.
#[test]
fn a_pure_cable_route_with_a_bypassed_input_stays_a_cable_route() {
    let mut source = bypassed_capture(NodeKind::VirtualRenderSource).unwrap();
    source.parameters.insert("busId".into(), json!("cable-a"));
    let mut sink = device_node("cable-out", NodeKind::VirtualCaptureSink, None, 2);
    sink.parameters.insert("busId".into(), json!("cable-b"));
    sink.ports
        .retain(|port| port.direction == audiorouter_domain::PortDirection::Input);
    let session = Session {
        id: EntityId::new("bypassed-cards"),
        name: "bypassed-cards".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![source, sink],
        edges: vec![edge("a", "cable-out", 2, 2)],
    };
    let mut rig = Rig::new(fake());
    rig.plane.insert_session(session).unwrap();
    let prepared = rig
        .call(
            "nativePaths.prepare",
            json!({ "sessionId": "bypassed-cards" }),
        )
        .expect("prepare");
    assert_eq!(prepared["worker"], "cable", "{prepared}");
    assert_eq!(prepared["adapter"], "cable-route", "{prepared}");
    assert!(
        rig.fake.opened().is_empty(),
        "a cable route opens no device: {:?}",
        rig.fake.opened()
    );
}

/// A card that names no device at all is the same: silence, not a refusal.
#[test]
fn a_bypassed_input_with_no_device_chosen_plays_silence() {
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.clear();
    let mut rig = Rig::new(fake());
    play(&mut rig, route(card)).expect("Play");
    assert_level("no device chosen", rig.heard("spk-ok"), GAME);
    only_the_game_and_the_speakers_were_opened(&rig, "no device chosen");
}

/// With its device there, a bypassed input is opened as before and muted.
#[test]
fn a_bypassed_input_whose_device_is_there_is_opened_and_muted() {
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    let mut rig = Rig::new(fake());
    play(&mut rig, route(card)).expect("Play");
    assert!(rig.fake.opened().contains(&"mic-ok".to_owned()));
    assert_level("muted", rig.heard("spk-ok"), GAME);
}

/// The privacy mute is on before the first block, stand-in or not.
#[test]
fn the_privacy_mute_holds_from_the_first_block_with_a_stand_in() {
    let mut rig = Rig::new(fake());
    rig.call(
        "safety.setPrivacyMute",
        json!({ "muted": true, "idempotencyKey": "mute" }),
    )
    .expect("the latch");
    play(
        &mut rig,
        route(bypassed_capture(NodeKind::PhysicalInput).unwrap()),
    )
    .expect("Play");
    let tap = rig.fake.tap("spk-ok");
    let before = tap.blocks();
    while tap.blocks() < before + 12 {
        rig.pump_once().unwrap();
    }
    assert!(
        tap.highest() < 1e-4,
        "the speakers carried {} under the privacy mute",
        tap.highest()
    );
}

/// A bypassed output never blocks Play: with its device gone, there, or
/// refusing to open, the other output plays.
#[test]
fn a_bypassed_output_blocks_nothing() {
    for (device, failure) in [
        ("hp-unplugged", None),
        ("hp-ok", None),
        ("hp-ok", Some(OpenFailure::InUse)),
        ("hp-ok", Some(OpenFailure::AccessDenied)),
    ] {
        let what = format!("{device} {failure:?}");
        let mut session = route(device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2));
        let mut second = device_node("out2", NodeKind::PhysicalOutput, Some(device), 2);
        second.bypass = true;
        session.nodes.push(second);
        session.edges.push(edge("mix", "out2", 2, 2));
        let mut rig = Rig::new(fake());
        rig.fake.fail_open(device, failure);
        play(&mut rig, session).unwrap_or_else(|error| panic!("{what}: Play refused: {error}"));
        assert_level(&what, rig.heard("spk-ok"), (MIC.0 + GAME.0, MIC.1 + GAME.1));
    }
}

/// The same for a bypassed input whose device is there and refuses to open.
#[test]
fn a_bypassed_input_that_refuses_to_open_blocks_nothing() {
    for failure in [OpenFailure::InUse, OpenFailure::AccessDenied] {
        let what = format!("{failure:?}");
        let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
        card.parameters.insert("endpointId".into(), json!("mic-ok"));
        let mut rig = Rig::new(fake());
        rig.fake.fail_open("mic-ok", Some(failure));
        play(&mut rig, route(card)).unwrap_or_else(|error| panic!("{what}: Play refused: {error}"));
        assert_level(&what, rig.heard("spk-ok"), GAME);
    }
}

/// A bypassed card that is the only source, straight into the speakers, plays
/// silence too: no Mixer is needed to get past it.
#[test]
fn a_bypassed_card_alone_before_the_output_plays_silence() {
    for kind in [
        NodeKind::PhysicalInput,
        NodeKind::EndpointLoopback,
        NodeKind::VirtualRenderSource,
    ] {
        let mut session = route(bypassed_capture(kind).unwrap());
        session.nodes.retain(|node| node.id.as_str() != "game");
        session.nodes.retain(|node| node.id.as_str() != "mix");
        session.edges = vec![edge("a", "out", 2, 2)];
        let mut rig = Rig::new(fake());
        play(&mut rig, session).unwrap_or_else(|error| panic!("{kind:?}: Play refused: {error}"));
        assert_level(&format!("{kind:?}"), rig.heard("spk-ok"), (0.0, 0.0));
    }
}

/// An input card that leads nowhere never blocks the rest.
#[test]
fn an_input_card_with_no_connection_blocks_nothing() {
    let mut session = route(device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2));
    session.edges = vec![edge("a", "out", 2, 2)];
    session.nodes.retain(|node| node.id.as_str() != "mix");
    let mut rig = Rig::new(fake());
    play(&mut rig, session).expect("Play");
    assert_level("unconnected card", rig.heard("spk-ok"), MIC);
}

fn toggle_bypass(rig: &mut Rig) -> Value {
    rig.call(
        "nodes.toggle",
        json!({
            "sessionId": "bypassed-cards", "node": "a", "target": "bypass",
            "idempotencyKey": "unbypass",
        }),
    )
    .expect("the edit is saved")
}

/// Turning the bypass off with the device back: the route restarts, opens it
/// and plays it.
#[test]
fn turning_the_bypass_off_with_the_device_back_restarts_and_plays_it() {
    let mut rig = Rig::new(fake());
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters
        .insert("endpointId".into(), json!("mic-back"));
    play(&mut rig, route(card)).expect("Play");
    assert_level("silent first", rig.heard("spk-ok"), GAME);
    // The microphone comes back, then the bypass goes.
    rig.fake.add(
        endpoint_info("mic-back", Capture, 2, 32, true, 48_000),
        "Mic again",
    );
    rig.fake.feed("mic-back").set(MIC.0, MIC.1);
    let result = toggle_bypass(&mut rig);
    assert_eq!(
        result["activation"]["native"]["state"], "restarted",
        "{result}"
    );
    assert!(rig.fake.opened().contains(&"mic-back".to_owned()));
    assert_level(
        "heard after",
        rig.heard("spk-ok"),
        (MIC.0 + GAME.0, MIC.1 + GAME.1),
    );
}

/// Turning the bypass off while there is still nothing to open: the edit is
/// saved, the old graph keeps playing (the card stays silent), and the answer
/// says which card stands in the way. Nothing else is bound in its place.
#[test]
fn turning_the_bypass_off_with_nothing_to_open_says_why_and_keeps_playing() {
    for kind in [
        NodeKind::PhysicalInput,
        NodeKind::EndpointLoopback,
        NodeKind::VirtualRenderSource,
    ] {
        let mut rig = Rig::new(fake());
        play(&mut rig, route(bypassed_capture(kind).unwrap())).expect("Play");
        let result = toggle_bypass(&mut rig);
        let native = &result["activation"]["native"];
        assert_eq!(native["state"], "restartRequired", "{kind:?}: {result}");
        let reason = native["reason"].as_str().unwrap();
        assert!(reason.contains("\"a\""), "{kind:?}: {reason}");
        assert_level("still silent", rig.heard("spk-ok"), GAME);
        only_the_game_and_the_speakers_were_opened(&rig, "after");
    }
}

/// The device behind a stand-in is connected but still refuses to open when its
/// bypass goes: the other audio must keep playing and the answer says why. Once
/// the device opens, Play picks it up.
#[test]
fn turning_the_bypass_off_while_the_device_is_still_busy_keeps_the_rest_playing() {
    for failure in [OpenFailure::InUse, OpenFailure::AccessDenied] {
        for output in [false, true] {
            let what = format!("{failure:?} output={output}");
            let mut session = route(device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2));
            let busy = if output {
                let mut second = device_node("out2", NodeKind::PhysicalOutput, Some("hp-ok"), 2);
                second.bypass = true;
                session.nodes.push(second);
                session.edges.push(edge("mix", "out2", 2, 2));
                "hp-ok"
            } else {
                session.nodes[0].bypass = true;
                "mic-ok"
            };
            let before = if output {
                (MIC.0 + GAME.0, MIC.1 + GAME.1)
            } else {
                GAME
            };
            let mut rig = Rig::new(fake());
            rig.fake.fail_open(busy, Some(failure));
            play(&mut rig, session).unwrap_or_else(|error| panic!("{what}: {error}"));
            let opened_before = rig.fake.opened();
            let worker_generation_before = rig.plane.native_multi_input_worker_generation;
            let result = rig
                .call(
                    "nodes.toggle",
                    json!({
                        "sessionId": "bypassed-cards",
                        "node": if output { "out2" } else { "a" },
                        "target": "bypass", "idempotencyKey": "unbypass",
                    }),
                )
                .expect("the edit is saved");
            let native = &result["activation"]["native"];
            assert_eq!(native["state"], "restartRequired", "{what}: {result}");
            assert_eq!(
                result["activation"]["state"], "running",
                "{what}: the old route keeps playing: {result}"
            );
            let reason = native["reason"].as_str().unwrap();
            let card = if output { "out2" } else { "a" };
            assert!(
                reason.contains(&format!("\"{card}\""))
                    && reason.contains("saved; press Stop, then Play to use this device"),
                "{what}: {result}"
            );
            assert_eq!(rig.fake.opened(), opened_before, "{what}: no device opened");
            assert_eq!(
                rig.plane.native_multi_input_worker_generation, worker_generation_before,
                "{what}: the route did not restart"
            );
            assert_level(&what, rig.heard("spk-ok"), before);
            // The device opens again: the next Play uses it.
            rig.fake.fail_open(busy, None);
            rig.call(
                "sessions.stop",
                json!({ "sessionId": "bypassed-cards", "idempotencyKey": "stop" }),
            )
            .expect("Stop");
            rig.call(
                "sessions.play",
                json!({ "sessionId": "bypassed-cards", "idempotencyKey": "again" }),
            )
            .unwrap_or_else(|error| panic!("{what}: {error}"));
            assert_level(&what, rig.heard("spk-ok"), (MIC.0 + GAME.0, MIC.1 + GAME.1));
            if output {
                assert_level(&what, rig.heard("hp-ok"), (MIC.0 + GAME.0, MIC.1 + GAME.1));
            }
        }
    }
}

/// REST and MCP may name the generation; the second attempt accepts it too.
#[test]
fn preparing_with_a_generation_gets_past_a_busy_bypassed_output() {
    let mut session = route(device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2));
    let mut second = device_node("out2", NodeKind::PhysicalOutput, Some("hp-ok"), 2);
    second.bypass = true;
    session.nodes.push(second);
    session.edges.push(edge("mix", "out2", 2, 2));
    let mut rig = Rig::new(fake());
    rig.fake.fail_open("hp-ok", Some(OpenFailure::InUse));
    rig.plane.insert_session(session).unwrap();
    let answer = rig
        .call(
            "nativePaths.prepare",
            json!({ "sessionId": "bypassed-cards", "generation": 7 }),
        )
        .expect("prepare");
    assert_eq!(answer["prepared"], true, "{answer}");
    assert_eq!(answer["generation"], 7, "{answer}");
}

fn cable_node(id: &str, kind: NodeKind, bus: &str, channels: u8) -> Node {
    let mut node = device_node(id, kind, None, channels);
    node.ports.retain(|port| match kind {
        NodeKind::VirtualRenderSource => {
            port.direction == audiorouter_domain::PortDirection::Output
        }
        NodeKind::VirtualCaptureSink => port.direction == audiorouter_domain::PortDirection::Input,
        _ => true,
    });
    node.parameters.insert("busId".into(), json!(bus));
    node
}

fn cable_session(nodes: Vec<Node>, edges: Vec<Edge>) -> Session {
    Session {
        id: EntityId::new("bypassed-cards"),
        name: "bypassed-cards".into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges,
    }
}

fn setup_findings(rig: &mut Rig) -> String {
    let findings = rig
        .call(
            "system.checkSetup",
            json!({ "sessionId": "bypassed-cards" }),
        )
        .expect("Setup check answers");
    findings["findings"].to_string()
}

/// A pure Cable A -> Cable B route with an extra bypassed Cable input is
/// refused by name (both cards), before Stop or Play, as before f6142f61f:
/// Start compiles its own session and has no single selected Cable input.
/// The same route without the extra card prepares and plays.
#[test]
fn a_pure_cable_route_with_an_extra_bypassed_cable_input_is_refused_by_name() {
    for channels in [2u8, 8u8] {
        for extra_first in [true, false] {
            let what = format!("{channels} channels, extra first={extra_first}");
            let active = cable_node("in", NodeKind::VirtualRenderSource, "cable-a", channels);
            let mut extra = cable_node("extra", NodeKind::VirtualRenderSource, "cable-c", channels);
            extra.bypass = true;
            let mut nodes = Vec::new();
            if extra_first {
                nodes.push(extra);
                nodes.push(active);
            } else {
                nodes.push(active);
                nodes.push(extra);
            }
            nodes.push(cable_node(
                "out",
                NodeKind::VirtualCaptureSink,
                "cable-b",
                channels,
            ));
            let edges = vec![edge("in", "out", channels, channels)];
            let mut rig = Rig::new(fake());
            rig.plane
                .insert_session(cable_session(nodes.clone(), edges.clone()))
                .unwrap();
            let response = rig.plane.dispatch(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "nativePaths.prepare".into(),
                params: Some(json!({ "sessionId": "bypassed-cards" })),
            });
            let error = response
                .error
                .unwrap_or_else(|| panic!("{what}: prepare succeeded"));
            let data = error.data.unwrap_or(Value::Null);
            assert_eq!(data["reasons"][0]["code"], "cableCount", "{what}: {data}");
            let ids = data["resourceIds"].as_array().unwrap();
            assert!(
                ids.iter().any(|id| id == "in") && ids.iter().any(|id| id == "extra"),
                "{what}: {data}"
            );
            let findings = rig
                .call(
                    "system.checkSetup",
                    json!({ "sessionId": "bypassed-cards" }),
                )
                .expect("Setup check answers");
            let listed = findings["findings"].as_array().unwrap();
            assert!(
                listed.iter().any(|finding| {
                    finding["code"] == "cableCount"
                        && finding["nodeIds"].as_array().is_some_and(|ids| {
                            ids.iter().any(|id| id == "in") && ids.iter().any(|id| id == "extra")
                        })
                }),
                "{what}: Setup check agrees: {findings}"
            );
            let play_error = rig
                .play("bypassed-cards")
                .expect_err("Play refuses the same shape");
            assert!(
                play_error.contains("exactly one Cable input"),
                "{what}: {play_error}"
            );
            // The same route without the bypassed extra card prepares as a
            // cable route from Cable A to Cable B.
            let mut deleted = cable_session(nodes, edges);
            deleted.nodes.retain(|node| node.id.as_str() != "extra");
            let mut clean = Rig::new(fake());
            clean.plane.insert_session(deleted).unwrap();
            let prepared = clean
                .call(
                    "nativePaths.prepare",
                    json!({ "sessionId": "bypassed-cards" }),
                )
                .unwrap_or_else(|error| panic!("{what}: clean route refused: {error}"));
            assert_eq!(prepared["worker"], "cable", "{what}: {prepared}");
            assert_eq!(prepared["renderBus"], "cable-a", "{what}: {prepared}");
            assert_eq!(prepared["captureBus"], "cable-b", "{what}: {prepared}");
            let clean_findings = setup_findings(&mut clean);
            if channels == 2 {
                assert!(clean_findings == "[]", "{what}: {clean_findings}");
            }
        }
    }
}

/// A bypassed 8-channel Cable input beside a working microphone behaves like
/// the card deleted: Play succeeds, Setup check is clean and the microphone
/// sounds the same.
#[test]
fn a_bypassed_eight_channel_cable_input_beside_a_mic_behaves_like_no_card() {
    let nodes = vec![
        device_node("mic", NodeKind::PhysicalInput, Some("mic-ok"), 2),
        cable_node("cin", NodeKind::VirtualRenderSource, "cable-a", 8),
        device_node("mix", NodeKind::Mixer, None, 2),
        device_node("out", NodeKind::PhysicalOutput, Some("spk-ok"), 2),
    ];
    let edges = vec![
        edge("mic", "mix", 2, 2),
        edge("cin", "mix", 8, 2),
        edge("mix", "out", 2, 2),
    ];
    let mut bypassed = cable_session(nodes.clone(), edges.clone());
    bypassed.nodes[1].bypass = true;
    let mut deleted = cable_session(nodes, edges);
    deleted.nodes.retain(|node| node.id.as_str() != "cin");
    deleted
        .edges
        .retain(|edge| edge.source_node.as_str() != "cin");
    let mut levels = Vec::new();
    let mut opened = Vec::new();
    for session in [bypassed, deleted] {
        let mut rig = Rig::new(fake());
        rig.plane.insert_session(session).unwrap();
        let prepared = rig
            .call(
                "nativePaths.prepare",
                json!({ "sessionId": "bypassed-cards" }),
            )
            .expect("prepare");
        assert_eq!(prepared["prepared"], true, "{prepared}");
        assert!(setup_findings(&mut rig) == "[]");
        rig.call(
            "sessions.stop",
            json!({ "sessionId": "bypassed-cards", "idempotencyKey": "stop" }),
        )
        .expect("Stop");
        rig.play("bypassed-cards").expect("Play");
        levels.push(rig.heard("spk-ok"));
        opened.push(rig.fake.opened());
    }
    assert_level("bypassed 8ch cable input", levels[0], MIC);
    assert_level("deleted card", levels[1], MIC);
    assert_eq!(opened[0], opened[1], "{opened:?}");
    assert!(!opened[0].iter().any(|id| id == "cable-a"));
}

/// Mic and a bypassed Cable input into a Mixer to a Cable output behaves like
/// the card deleted: the same worker, answer and opened devices. A Cable
/// output on the multi-path worker has no writer without a virtual-bus route,
/// and a plain mic -> Cable output route already behaved that way before this
/// change; the bypassed card does not change it.
#[test]
fn a_bypassed_cable_input_before_a_cable_output_behaves_like_no_card() {
    let nodes = vec![
        device_node("mic", NodeKind::PhysicalInput, Some("mic-ok"), 2),
        cable_node("cin", NodeKind::VirtualRenderSource, "cable-a", 2),
        device_node("mix", NodeKind::Mixer, None, 2),
        cable_node("cout", NodeKind::VirtualCaptureSink, "cable-b", 2),
    ];
    let edges = vec![
        edge("mic", "mix", 2, 2),
        edge("cin", "mix", 2, 2),
        edge("mix", "cout", 2, 2),
    ];
    let mut bypassed = cable_session(nodes.clone(), edges.clone());
    bypassed.nodes[1].bypass = true;
    let mut deleted = cable_session(nodes, edges);
    deleted.nodes.retain(|node| node.id.as_str() != "cin");
    deleted
        .edges
        .retain(|edge| edge.source_node.as_str() != "cin");
    let mut prepared_answers = Vec::new();
    for session in [bypassed, deleted] {
        let mut rig = Rig::new(fake());
        rig.plane.insert_session(session).unwrap();
        let prepared = rig
            .call(
                "nativePaths.prepare",
                json!({ "sessionId": "bypassed-cards" }),
            )
            .expect("prepare");
        assert_eq!(prepared["prepared"], true, "{prepared}");
        assert!(setup_findings(&mut rig) == "[]");
        rig.call(
            "sessions.stop",
            json!({ "sessionId": "bypassed-cards", "idempotencyKey": "stop" }),
        )
        .expect("Stop");
        rig.play("bypassed-cards").expect("Play");
        rig.pump_once().expect("the worker pumps");
        prepared_answers.push(prepared);
        assert_eq!(
            rig.fake.opened(),
            ["mic-ok", "mic-ok"],
            "only the microphone is opened"
        );
    }
    assert_eq!(prepared_answers[0]["worker"], "paths");
    assert_eq!(prepared_answers[0]["worker"], prepared_answers[1]["worker"]);
}

/// A bypassed microphone that is busy costs only its own silent card: when
/// the route still cannot play because an active output is busy, the answer
/// names the output, not the bypassed card, and no worker stays attached.
#[test]
fn a_busy_bypassed_mic_does_not_hide_a_busy_active_output() {
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    let mut rig = Rig::new(fake());
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    rig.fake.fail_open("spk-ok", Some(OpenFailure::InUse));
    rig.plane.insert_session(route(card)).unwrap();
    let response = rig.plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativePaths.prepare".into(),
        params: Some(json!({ "sessionId": "bypassed-cards" })),
    });
    let error = response.error.expect("prepare refused");
    let data = error.data.unwrap_or(Value::Null);
    assert_eq!(data["code"], "deviceInUse", "{data}");
    assert_eq!(data["resourceIds"], json!(["spk-ok"]), "{data}");
    assert_eq!(rig.attached(), None, "no worker stays attached");
}

/// The same when the active output is disconnected: the refusal names that
/// output, not the busy bypassed microphone.
#[test]
fn a_busy_bypassed_mic_does_not_hide_a_disconnected_active_output() {
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    let mut rig = Rig::new(fake());
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    rig.fake.remove("spk-ok");
    rig.plane.insert_session(route(card)).unwrap();
    let response = rig.plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "nativePaths.prepare".into(),
        params: Some(json!({ "sessionId": "bypassed-cards" })),
    });
    let error = response.error.expect("prepare refused");
    assert!(
        error.message.contains("\"out\" is not connected"),
        "{}",
        error.message
    );
    assert_eq!(rig.attached(), None, "no worker stays attached");
}

/// A failed preparation never leaves a prepared worker attached, even when
/// the failure comes after the worker was attached (a disconnected output).
#[test]
fn a_failed_preparation_leaves_no_worker_attached() {
    let mut rig = Rig::new(fake());
    rig.fake.remove("spk-ok");
    rig.plane
        .insert_session(route(device_node(
            "a",
            NodeKind::PhysicalInput,
            Some("mic-ok"),
            2,
        )))
        .unwrap();
    rig.call(
        "nativePaths.prepare",
        json!({ "sessionId": "bypassed-cards" }),
    )
    .expect_err("the output is disconnected");
    assert_eq!(rig.attached(), None, "no worker stays attached");
    let opened = rig.fake.opened();
    assert!(opened.iter().any(|id| id == "mic-ok"), "{opened:?}");
    assert!(opened.iter().any(|id| id == "game-ok"), "{opened:?}");
    assert!(!opened.iter().any(|id| id == "spk-ok"), "{opened:?}");
}

/// A retry error is kept as the report only when it names an active card or a
/// device open; an error naming only bypassed cards, or a generic graph
/// refusal from leaving them out, keeps the first error.
#[test]
fn a_retry_error_names_the_card_only_when_it_is_an_active_one() {
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    let session = route(card);
    let mut rig = Rig::new(fake());
    let bypassed_id = EntityId::new("a");
    let active_id = EntityId::new("game");
    let refused = |id: &EntityId| ControlError::Refused {
        reasons: vec![crate::refusals::device_not_connected(&session, id)],
        message: "refused".into(),
    };
    rig.plane.insert_session(session.clone()).unwrap();
    let id = EntityId::new("bypassed-cards");
    assert!(rig
        .plane
        .retry_error_is_exclusion_only(&id, &refused(&bypassed_id)));
    assert!(!rig
        .plane
        .retry_error_is_exclusion_only(&id, &refused(&active_id)));
    assert!(rig.plane.retry_error_is_exclusion_only(
        &id,
        &ControlError::InvalidRequest("multi-input graph rejected: UnsupportedTopology".into())
    ));
    assert!(!rig.plane.retry_error_is_exclusion_only(
        &id,
        &ControlError::InvalidRequest(
            "output fan-out endpoints must be IEEE float32 with 2 to 32 channels at 8–192 kHz"
                .into()
        )
    ));
    assert!(!rig.plane.retry_error_is_exclusion_only(
        &id,
        &ControlError::Audio {
            code: "deviceInUse",
            operation: Some("open"),
            hresult: 0,
            retryable: true,
            remediation: "",
            message: "busy".into(),
            resource_ids: vec!["spk-ok".into()],
        }
    ));
}

/// Toggling the bypass of a card whose device came back opens no device for a
/// client that may not restart devices: an Editor, or the desktop without the
/// user's device consent. The old route keeps playing and says what is needed.
#[test]
fn an_unbypass_without_device_permission_opens_no_device() {
    for (what, grant) in [
        ("editor", ClientGrant::for_role(ClientRole::Editor)),
        ("desktop without consent", ClientGrant::for_desktop_shell()),
    ] {
        let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
        card.parameters
            .insert("endpointId".into(), json!("mic-back"));
        let mut rig = Rig::new(fake());
        play(&mut rig, route(card)).expect("Play");
        assert_level(&format!("{what}: before"), rig.heard("spk-ok"), GAME);
        // The device comes back: only a permitted Play may open it.
        rig.fake.add(
            endpoint_info("mic-back", Capture, 2, 32, true, 48_000),
            "Mic again",
        );
        rig.fake.feed("mic-back").set(MIC.0, MIC.1);
        let opened_before = rig.fake.opened();
        let worker_generation_before = rig.plane.native_multi_input_worker_generation;
        let worker_session_before = rig.plane.native_multi_input_worker_session.clone();
        let response = rig.plane.dispatch_authorized(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "nodes.toggle".into(),
                params: Some(json!({
                    "sessionId": "bypassed-cards", "node": "a", "target": "bypass",
                    "idempotencyKey": "unbypass",
                })),
            },
            &grant,
        );
        assert!(response.error.is_none(), "{what}: {:?}", response.error);
        let result = response.result.expect("the edit is saved");
        assert_eq!(
            result["activation"]["native"]["state"], "restartRequired",
            "{what}: {result}"
        );
        assert_eq!(
            rig.fake.opened(),
            opened_before,
            "{what}: an unbypass opened a device without permission"
        );
        assert_eq!(
            rig.plane.native_multi_input_worker_generation, worker_generation_before,
            "{what}: the route did not restart"
        );
        assert_eq!(
            rig.plane.native_multi_input_worker_session, worker_session_before,
            "{what}: the same worker stays attached"
        );
        assert_level(&format!("{what}: after"), rig.heard("spk-ok"), GAME);
    }
}

/// Turning a bypass off when the device's format is refused keeps the old
/// audio playing, reports the card, and leaves the card silent.
#[test]
fn an_unbypass_whose_format_is_refused_keeps_audio_playing_and_later_edits_do_not_reopen_devices() {
    let fake = fake();
    fake.add(
        endpoint_info("hp-mono", Render, 1, 32, true, 48_000),
        "Mono out",
    );
    let mut session = route(device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2));
    session
        .nodes
        .push(device_node("gain", NodeKind::Gain, None, 2));
    session
        .edges
        .retain(|edge| edge.source_node.as_str() != "game");
    session.edges.push(edge("game", "gain", 2, 2));
    session.edges.push(edge("gain", "mix", 2, 2));
    let mut out2 = device_node("out2", NodeKind::PhysicalOutput, Some("hp-mono"), 2);
    out2.bypass = true;
    session.nodes.push(out2);
    session.edges.push(edge("mix", "out2", 2, 2));
    let mut rig = Rig::new(fake);
    play(&mut rig, session).expect("Play");
    assert_level(
        "mic and game play",
        rig.heard("spk-ok"),
        (MIC.0 + GAME.0, MIC.1 + GAME.1),
    );
    let opened_before = rig.fake.opened();
    let worker_generation_before = rig.plane.native_multi_input_worker_generation;
    let toggle = rig
        .call(
            "nodes.toggle",
            json!({
                "sessionId": "bypassed-cards", "node": "out2", "target": "bypass",
                "idempotencyKey": "unbypass",
            }),
        )
        .expect("the edit is saved");
    assert_eq!(
        toggle["activation"]["native"]["state"], "restartRequired",
        "{toggle}"
    );
    assert_eq!(
        toggle["activation"]["state"], "running",
        "the route keeps playing: {toggle}"
    );
    assert!(
        toggle["activation"]["native"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("\"out2\"")
                && reason.contains("saved; press Stop, then Play to use this device")),
        "{toggle}"
    );
    assert_eq!(rig.fake.opened(), opened_before, "no device opened");
    assert_eq!(
        rig.plane.native_multi_input_worker_generation, worker_generation_before,
        "the route did not restart"
    );
    assert!(!rig.fake.opened().iter().any(|id| id == "hp-mono"));
    assert_level(
        "audio kept playing",
        rig.heard("spk-ok"),
        (MIC.0 + GAME.0, MIC.1 + GAME.1),
    );
    // A later slider move reports the same card and does not reopen the
    // devices or restart the route again.
    let edited = rig
        .call(
            "nodes.set",
            json!({
                "sessionId": "bypassed-cards", "node": "gain",
                "parameters": { "gainDb": -6.0 }, "idempotencyKey": "slider",
            }),
        )
        .expect("the edit is saved");
    assert_eq!(
        edited["activation"]["native"]["state"], "restartRequired",
        "{edited}"
    );
    assert!(
        edited["activation"]["native"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("\"out2\"")
                && reason.contains("saved; press Stop, then Play to use this device")),
        "{edited}"
    );
    assert_eq!(rig.fake.opened(), opened_before, "no device reopened");
    assert_eq!(
        rig.plane.native_multi_input_worker_generation, worker_generation_before,
        "the route did not restart again"
    );
    let after = rig.heard("spk-ok");
    assert!(after[0] > 0.0 && after[1] > 0.0, "still playing: {after:?}");
}

/// A busy microphone whose bypass is turned off while it is still busy leaves
/// the old route playing, reports the card, and later edits do not reopen it
/// or make the microphone audible.
#[test]
fn a_refused_unbypass_keeps_audio_playing_and_later_edits_do_not_reopen_devices() {
    let mut session = route(device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2));
    session.nodes[0].bypass = true;
    session
        .nodes
        .push(device_node("gain", NodeKind::Gain, None, 2));
    session
        .edges
        .retain(|edge| edge.source_node.as_str() != "game");
    session.edges.push(edge("game", "gain", 2, 2));
    session.edges.push(edge("gain", "mix", 2, 2));
    let mut rig = Rig::new(fake());
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    play(&mut rig, session).expect("Play");
    assert_level("bypassed mic silent", rig.heard("spk-ok"), GAME);
    let opened_before = rig.fake.opened();
    let worker_generation_before = rig.plane.native_multi_input_worker_generation;
    let toggle = toggle_bypass(&mut rig);
    assert_eq!(
        toggle["activation"]["native"]["state"], "restartRequired",
        "{toggle}"
    );
    assert_eq!(
        toggle["activation"]["state"], "running",
        "the old route keeps playing: {toggle}"
    );
    assert!(
        toggle["activation"]["native"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("\"a\"")
                && reason.contains("saved; press Stop, then Play to use this device")),
        "{toggle}"
    );
    assert_eq!(rig.fake.opened(), opened_before, "no device opened");
    assert_eq!(
        rig.plane.native_multi_input_worker_generation, worker_generation_before,
        "the route did not restart"
    );
    assert_level("the mic stays a silent stand-in", rig.heard("spk-ok"), GAME);
    let edited = rig
        .call(
            "nodes.set",
            json!({
                "sessionId": "bypassed-cards", "node": "gain",
                "parameters": { "gainDb": -6.0 }, "idempotencyKey": "slider",
            }),
        )
        .expect("the edit is saved");
    assert_eq!(
        edited["activation"]["native"]["state"], "restartRequired",
        "{edited}"
    );
    assert!(
        edited["activation"]["native"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("\"a\"")
                && reason.contains("saved; press Stop, then Play to use this device")),
        "{edited}"
    );
    assert_eq!(rig.fake.opened(), opened_before, "no device reopened");
    assert_eq!(
        rig.plane.native_multi_input_worker_generation, worker_generation_before,
        "the route did not restart again"
    );
    assert_level("the mic never became audible", rig.heard("spk-ok"), GAME);
}

fn loop_fake() -> Arc<crate::fake_devices::FakeDevices> {
    let fake = fake();
    fake.add_cable_end(
        endpoint_info("loop-out", Render, 2, 32, true, 48_000),
        "Loop Out",
        "loop-cable",
    );
    fake.add_cable_end(
        endpoint_info("loop-in", Capture, 2, 32, true, 48_000),
        "Loop In",
        "loop-cable",
    );
    fake
}

fn loop_session(kind: NodeKind, bypass: bool) -> Session {
    let mut card = device_node("a", kind, None, 2);
    card.bypass = bypass;
    card.ports
        .retain(|port| port.direction == audiorouter_domain::PortDirection::Output);
    match kind {
        NodeKind::PhysicalInput => {
            card.parameters
                .insert("endpointId".into(), json!("loop-in"));
        }
        NodeKind::EndpointLoopback => {
            card.parameters
                .insert("endpointId".into(), json!("loop-out"));
        }
        _ => unreachable!(),
    }
    Session {
        id: EntityId::new("bypassed-cards"),
        name: "bypassed-cards".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![
            card,
            device_node("gain", NodeKind::Gain, None, 2),
            device_node("out", NodeKind::PhysicalOutput, Some("loop-out"), 2),
        ],
        edges: vec![edge("a", "gain", 2, 2), edge("gain", "out", 2, 2)],
    }
}

/// A bypassed Input Device whose route returns into its own device is still
/// refused at Play and by Setup check: its device is opened, so one toggle
/// would make the loop live.
#[test]
fn a_bypassed_physical_input_feeding_its_own_render_device_is_refused_at_play() {
    let mut rig = Rig::new(loop_fake());
    rig.plane
        .insert_session(loop_session(NodeKind::PhysicalInput, true))
        .unwrap();
    let error = rig
        .play("bypassed-cards")
        .expect_err("a loop through an input device is refused even while bypassed");
    assert!(error.to_lowercase().contains("feedback"), "{error}");
    assert!(
        rig.fake.opened().is_empty(),
        "no device opened: {:?}",
        rig.fake.opened()
    );
    let findings = rig
        .call(
            "system.checkSetup",
            json!({ "sessionId": "bypassed-cards" }),
        )
        .expect("Setup check answers");
    assert!(findings.to_string().contains("feedbackLoop"), "{findings}");
}

/// A bypassed Endpoint Loopback is never opened, so Play allows it as
/// silence. Turning its bypass off while running is refused: it must not
/// become audible, open a device, restart, or form a loop.
#[test]
fn a_bypassed_endpoint_loopback_plays_silent_and_unbypass_while_running_is_refused() {
    let mut rig = Rig::new(loop_fake());
    play(&mut rig, loop_session(NodeKind::EndpointLoopback, true))
        .expect("a bypassed loopback plays silence");
    let findings = rig
        .call(
            "system.checkSetup",
            json!({ "sessionId": "bypassed-cards" }),
        )
        .expect("Setup check answers");
    assert!(!findings.to_string().contains("feedbackLoop"), "{findings}");
    assert_level(
        "bypassed loopback silent",
        rig.heard("loop-out"),
        (0.0, 0.0),
    );
    let opened_before = rig.fake.opened();
    let worker_generation_before = rig.plane.native_multi_input_worker_generation;
    let toggle = toggle_bypass(&mut rig);
    assert_eq!(
        toggle["activation"]["native"]["state"], "restartRequired",
        "{toggle}"
    );
    assert_eq!(
        toggle["activation"]["state"], "running",
        "the old route keeps playing: {toggle}"
    );
    assert!(
        toggle["activation"]["native"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("\"a\"")),
        "{toggle}"
    );
    assert_eq!(rig.fake.opened(), opened_before, "no device opened");
    assert_eq!(
        rig.plane.native_multi_input_worker_generation, worker_generation_before,
        "the route did not restart"
    );
    assert_level("still silent", rig.heard("loop-out"), (0.0, 0.0));
    let findings = rig
        .call(
            "system.checkSetup",
            json!({ "sessionId": "bypassed-cards" }),
        )
        .expect("Setup check answers");
    assert!(findings.to_string().contains("feedbackLoop"), "{findings}");
}

/// A PCM WAV of constant `sample` at 48 kHz mono, `frames` long.
fn constant_wav(sample: i16, frames: usize) -> Vec<u8> {
    let data_len = (frames * 2) as u32;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&(48_000u32 * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for _ in 0..frames {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

fn audio_file_node(id: &str, media_id: &str) -> Node {
    let mut node = device_node(id, NodeKind::AudioFile, None, 2);
    node.parameters = serde_json::from_value(json!({
        "mediaId": media_id,
        "fileName": "tone.wav",
        "loop": true
    }))
    .unwrap();
    node.ports = vec![audiorouter_domain::Port {
        name: "out".into(),
        direction: audiorouter_domain::PortDirection::Output,
        channels: 2,
    }];
    node
}

struct EditBaseline {
    opened: Vec<String>,
    worker_generation: Option<u64>,
    worker_session: Option<EntityId>,
}

fn edit_baseline(rig: &Rig) -> EditBaseline {
    EditBaseline {
        opened: rig.fake.opened(),
        worker_generation: rig.plane.native_multi_input_worker_generation,
        worker_session: rig.plane.native_multi_input_worker_session.clone(),
    }
}

fn assert_refused_unbypass_kept_playing(
    rig: &mut Rig,
    what: &str,
    result: &Value,
    card: &str,
    want: (f32, f32),
    before: &EditBaseline,
) {
    let native = &result["activation"]["native"];
    assert_eq!(native["state"], "restartRequired", "{what}: {result}");
    assert_eq!(
        result["activation"]["state"], "running",
        "{what}: the old route keeps playing: {result}"
    );
    let reason = native["reason"].as_str().unwrap_or_default();
    assert!(
        reason.contains(&format!("\"{card}\""))
            && reason.contains("saved; press Stop, then Play to use this device"),
        "{what}: {result}"
    );
    assert_eq!(rig.fake.opened(), before.opened, "{what}: no device opened");
    assert_eq!(
        rig.plane.native_multi_input_worker_generation, before.worker_generation,
        "{what}: the route did not restart"
    );
    assert_eq!(
        rig.plane.native_multi_input_worker_session, before.worker_session,
        "{what}: the same worker stays attached"
    );
    assert_level(what, rig.heard("spk-ok"), want);
}

/// A busy microphone straight into the speakers, with no Mixer, keeps its
/// silence when its bypass is turned off while it is still busy.
#[test]
fn a_busy_mic_straight_to_speakers_with_no_mixer_keeps_silence_after_a_refused_unbypass() {
    let mut rig = Rig::new(fake());
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    let mut session = route(card);
    session.nodes.retain(|node| node.id.as_str() != "game");
    session.nodes.retain(|node| node.id.as_str() != "mix");
    session.edges = vec![edge("a", "out", 2, 2)];
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    play(&mut rig, session).expect("Play");
    assert_level("silent first", rig.heard("spk-ok"), (0.0, 0.0));
    let before = edit_baseline(&rig);
    let result = toggle_bypass(&mut rig);
    assert_refused_unbypass_kept_playing(
        &mut rig,
        "busy mic straight to speakers",
        &result,
        "a",
        (0.0, 0.0),
        &before,
    );
}

/// A busy microphone beside a playing Audio File: turning its bypass off is
/// refused and the Audio File keeps sounding at the same level.
#[test]
fn a_busy_mic_beside_a_playing_audio_file_keeps_the_audio_after_a_refused_unbypass() {
    let storage = Storage::open_memory().unwrap();
    storage
        .store_audio_media("tone", "tone.wav", "wav", &constant_wav(8192, 16), None)
        .unwrap();
    let fake = fake();
    let mut plane = ControlPlane::with_storage("bypassed-cards-tone", storage);
    plane.fake_devices = Some(fake.clone());
    let mut rig = Rig { plane, fake };
    let mut card = device_node("a", NodeKind::PhysicalInput, Some("mic-ok"), 2);
    card.bypass = true;
    let session = Session {
        id: EntityId::new("bypassed-cards"),
        name: "bypassed-cards".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![
            card,
            audio_file_node("file", "tone"),
            device_node("mix", NodeKind::Mixer, None, 2),
            device_node("out", NodeKind::PhysicalOutput, Some("spk-ok"), 2),
        ],
        edges: vec![
            edge("a", "mix", 2, 2),
            edge("file", "mix", 2, 2),
            edge("mix", "out", 2, 2),
        ],
    };
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    play(&mut rig, session).expect("Play");
    rig.call(
        "audioSources.transport",
        json!({
            "sessionId": "bypassed-cards", "nodeId": "file", "action": "play",
        }),
    )
    .expect("the Audio File starts");
    assert_level("file playing", rig.heard("spk-ok"), (0.25, 0.25));
    let before = edit_baseline(&rig);
    let result = toggle_bypass(&mut rig);
    assert_refused_unbypass_kept_playing(
        &mut rig,
        "busy mic beside an Audio File",
        &result,
        "a",
        (0.25, 0.25),
        &before,
    );
}

/// One save that un-bypasses the busy microphone AND adds a disconnected
/// output: the old graph keeps playing at the same level, nothing opens, the
/// route does not restart, and the save is kept with the card named.
#[test]
fn one_save_that_unbypasses_a_busy_mic_and_adds_a_disconnected_output_keeps_playing() {
    let mut rig = Rig::new(fake());
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    play(&mut rig, route(card)).expect("Play");
    assert_level("game playing", rig.heard("spk-ok"), GAME);
    let before = edit_baseline(&rig);
    let saved = rig
        .plane
        .get_session(&EntityId::new("bypassed-cards"))
        .unwrap()
        .clone();
    let mut candidate = saved.clone();
    candidate.nodes[0].bypass = false;
    candidate.nodes.push(device_node(
        "out2",
        NodeKind::PhysicalOutput,
        Some("out-missing"),
        2,
    ));
    candidate.edges.push(edge("mix", "out2", 2, 2));
    let plan = rig
        .call(
            "graph.plan",
            json!({
                "sessionId": "bypassed-cards",
                "baseRevision": saved.revision,
                "candidate": candidate,
            }),
        )
        .expect("plan");
    let result = rig
        .call(
            "graph.commit",
            json!({
                "planId": plan["planId"],
                "baseRevision": saved.revision,
                "idempotencyKey": "one-save",
            }),
        )
        .expect("the edit is saved");
    assert_refused_unbypass_kept_playing(
        &mut rig,
        "un-bypass plus disconnected output",
        &result,
        "a",
        GAME,
        &before,
    );
    let saved = rig
        .plane
        .get_session(&EntityId::new("bypassed-cards"))
        .unwrap()
        .clone();
    assert!(!saved.nodes[0].bypass, "the un-bypass was saved");
    assert!(
        saved.nodes.iter().any(|node| node.id.as_str() == "out2"),
        "the disconnected output was saved"
    );
}

/// An Editor grant turning the busy bypass off opens no device, keeps the old
/// route playing at the same level, and names the card.
#[test]
fn a_busy_mic_unbypassed_by_an_editor_keeps_playing_without_opening_a_device() {
    let mut rig = Rig::new(fake());
    let mut card = bypassed_capture(NodeKind::PhysicalInput).unwrap();
    card.parameters.insert("endpointId".into(), json!("mic-ok"));
    rig.fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    play(&mut rig, route(card)).expect("Play");
    assert_level("game playing", rig.heard("spk-ok"), GAME);
    let before = edit_baseline(&rig);
    let response = rig.plane.dispatch_authorized(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "nodes.toggle".into(),
            params: Some(json!({
                "sessionId": "bypassed-cards", "node": "a", "target": "bypass",
                "idempotencyKey": "unbypass",
            })),
        },
        &ClientGrant::for_role(ClientRole::Editor),
    );
    assert!(response.error.is_none(), "{:?}", response.error);
    let result = response.result.expect("the edit is saved");
    assert_refused_unbypass_kept_playing(&mut rig, "editor grant", &result, "a", GAME, &before);
}

//! A live save that changes which worker a route needs (configuration review,
//! decision of 2026-12-27, item 2).
//!
//! A route on the single-endpoint worker that gets a second output or a
//! Recorder is restarted on the multi-path worker by the save itself (WP6,
//! `restart_or_keep_multi_input_route`). These tests start the route the two
//! ways a person can, through `sessions.play` (REST, MCP and the Stream Deck)
//! and through the desktop's `nativePaths.prepare` + `session.start`, then
//! save the edit with the privacy mute on, and check that nothing passes the
//! mute, that the route sounds again once it is lifted, and that a recording
//! in progress is never split: the save is then held and says so.
//!
//! The MCP door is the same `sessions.play` / `nodes.add` / `connections.add`
//! dispatch these tests use; the CLI crate cannot see the control crate's
//! fake devices, so an MCP-specific run on fakes is not made here.

use super::*;
use crate::device_table_tests::{device_node, edge, standard_fake, Attached, Rig};
use crate::fake_devices::endpoint_info;
use crate::prepare_answer_tests::{fresh_key, play_again, session_of};
use audiorouter_windows_audio::EndpointDirection::Render;

/// Which door starts the route.
#[derive(Clone, Copy, Debug)]
enum Door {
    /// `sessions.play`: REST, MCP and the Stream Deck.
    Play,
    /// What the window's Play button sends.
    Desktop,
}

/// What the live save adds.
#[derive(Clone, Copy, Debug)]
enum Addition {
    SecondOutput,
    Recorder,
}

fn fake() -> Arc<crate::fake_devices::FakeDevices> {
    let fake = standard_fake();
    fake.add(
        endpoint_info("hp-ok", Render, 2, 32, true, 48_000),
        "Phones",
    );
    fake
}

fn plain_with_spare_output() -> Session {
    let mut route = session_of(
        "route",
        vec![
            device_node("mic", NodeKind::PhysicalInput, Some("mic-ok"), 2),
            device_node("out", NodeKind::PhysicalOutput, Some("spk-ok"), 2),
            device_node("phones", NodeKind::PhysicalOutput, Some("hp-ok"), 2),
        ],
        vec![edge("mic", "out", 2, 2)],
    );
    route.name = "route".into();
    route
}

fn start(rig: &mut Rig, door: Door) {
    match door {
        Door::Play => {
            play_again(rig, "route").expect("sessions.play");
        }
        Door::Desktop => {
            rig.prepare("route", None).expect("nativePaths.prepare");
            rig.call(
                "session.start",
                json!({ "sessionId": "route", "idempotencyKey": fresh_key("start", "route") }),
            )
            .expect("session.start");
        }
    }
}

fn change(rig: &mut Rig, method: &str, mut params: Value) -> Value {
    params["idempotencyKey"] = json!(fresh_key("edit", "route"));
    if !method.starts_with("safety.") && !method.starts_with("recordings.") {
        params["sessionId"] = json!("route");
    }
    rig.call(method, params)
        .unwrap_or_else(|error| panic!("{method}: {error}"))
}

fn add(rig: &mut Rig, addition: Addition) -> Value {
    match addition {
        Addition::SecondOutput => change(
            rig,
            "connections.add",
            json!({ "from": "mic", "to": "phones" }),
        ),
        Addition::Recorder => {
            let added = change(
                rig,
                "nodes.add",
                json!({ "kind": "recorder", "name": "Take" }),
            );
            // A Recorder with nothing connected plays nothing yet: the route keeps
            // playing as it was, on the same worker.
            assert_ne!(added["activation"]["state"], "stopped", "{added}");
            assert_eq!(rig.attached(), Some(Attached::Endpoint), "{added}");
            let recorder = added["nodeId"].as_str().unwrap().to_owned();
            change(
                rig,
                "connections.add",
                json!({ "from": "mic", "to": recorder }),
            )
        }
    }
}

fn heard(rig: &mut Rig) -> f32 {
    let taps = ["spk-ok", "hp-ok"].map(|id| rig.fake.tap(id));
    let before: Vec<u64> = taps.iter().map(|tap| tap.blocks()).collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while taps[0].blocks() < before[0] + 16 {
        rig.pump_once().expect("the worker pumps");
        assert!(
            std::time::Instant::now() < deadline,
            "no audio reached the speaker"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    taps.iter().map(|tap| tap.highest()).fold(0.0, f32::max)
}

fn reset(rig: &Rig) {
    for id in ["spk-ok", "hp-ok"] {
        rig.fake.tap(id).reset_highest();
    }
}

#[test]
fn a_live_save_that_needs_the_other_worker_restarts_with_the_privacy_mute_on_from_every_door() {
    for door in [Door::Play, Door::Desktop] {
        for addition in [Addition::SecondOutput, Addition::Recorder] {
            for privacy in [true, false] {
                let at = format!("{door:?} + {addition:?}, privacy {privacy}");
                let mut rig = Rig::new(fake());
                rig.plane.insert_session(plain_with_spare_output()).unwrap();
                rig.fake.feed("mic-ok").set(0.7, 0.7);
                start(&mut rig, door);
                assert_eq!(rig.attached(), Some(Attached::Endpoint), "{at}: start");
                reset(&rig);
                assert!(heard(&mut rig) > 0.3, "{at}: silent before the save");
                if privacy {
                    change(&mut rig, "safety.setPrivacyMute", json!({ "muted": true }));
                    for _ in 0..3 {
                        heard(&mut rig);
                    }
                }
                reset(&rig);
                let result = add(&mut rig, addition);
                assert_eq!(
                    result["activation"]["native"]["state"], "restarted",
                    "{at}: {result}"
                );
                assert_eq!(rig.attached(), Some(Attached::Paths), "{at}: worker");
                for _ in 0..3 {
                    heard(&mut rig);
                }
                let level = rig.fake.tap("spk-ok").highest();
                if privacy {
                    assert!(
                        level < 1e-4,
                        "{at}: {level:.4} passed during the restart with the mute on"
                    );
                    reset(&rig);
                    change(&mut rig, "safety.setPrivacyMute", json!({ "muted": false }));
                    for _ in 0..4 {
                        heard(&mut rig);
                    }
                    assert!(
                        rig.fake.tap("spk-ok").highest() > 0.3,
                        "{at}: silent after the mute was lifted"
                    );
                } else {
                    assert!(level > 0.3, "{at}: the restarted route is silent");
                }
            }
        }
    }
}

/// A take in progress is never split by a save: the save is held (the old
/// route keeps playing and recording, `restartRequired` tells the caller),
/// and the recording is still the same one afterwards.
#[test]
fn a_live_save_never_splits_a_running_recording_and_says_it_is_held() {
    for door in [Door::Play, Door::Desktop] {
        let at = format!("{door:?}");
        let mut rig = Rig::new(fake());
        let root = std::env::temp_dir().join(format!(
            "audiorouter-live-save-{}-{}",
            std::process::id(),
            fresh_key("root", "x")
        ));
        let mut route = plain_with_spare_output();
        // A route that already needs the multi-path worker: mic to speakers and
        // a Recorder.
        let mut recorder = device_node("rec", NodeKind::Recorder, None, 2);
        recorder.name = "Take".into();
        route.nodes.push(recorder);
        route.edges.push(edge("mic", "rec", 2, 2));
        rig.plane.insert_session(route).unwrap();
        rig.fake.feed("mic-ok").set(0.7, 0.7);
        change(
            &mut rig,
            "recordings.setRoot",
            json!({ "root": root.to_string_lossy(), "create": true }),
        );
        start(&mut rig, door);
        assert_eq!(rig.attached(), Some(Attached::Paths), "{at}: start");
        heard(&mut rig);
        let started = change(
            &mut rig,
            "recorders.startRecording",
            json!({ "nodeId": "rec" }),
        );
        assert!(
            matches!(started["state"].as_str(), Some("recording" | "armed")),
            "{at}: {started}"
        );
        let recording_before = rig.plane.session_is_recording(&EntityId::new("route"));
        assert!(recording_before, "{at}: the take did not start");
        // The user adds a second output while the take runs: the multi-path
        // worker would have to restart, which would cut the file in two.
        let result = change(
            &mut rig,
            "connections.add",
            json!({ "from": "mic", "to": "phones" }),
        );
        assert_eq!(
            result["activation"]["native"]["state"], "restartRequired",
            "{at}: {result}"
        );
        let reason = result["activation"]["native"]["reason"]
            .as_str()
            .unwrap_or("");
        assert!(
            reason.contains("record"),
            "{at}: the held save does not say why: {reason}"
        );
        assert_eq!(rig.attached(), Some(Attached::Paths), "{at}: worker kept");
        assert!(
            rig.plane.session_is_recording(&EntityId::new("route")),
            "{at}: the take was split or ended by the save"
        );
        assert!(heard(&mut rig) > 0.3, "{at}: the held route went silent");
        let _ = std::fs::remove_dir_all(&root);
    }
}

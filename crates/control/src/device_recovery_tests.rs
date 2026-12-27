//! Device loss and sleep recovery on every worker kind (configuration review,
//! decision of 2026-12-27): a route that lost a device, or slept, comes back by
//! itself on the exact same devices whichever worker plays it, and in every
//! other case stays where the user left it.
//!
//! Everything runs through `ControlPlane` on the fake devices: Play through
//! `sessions.play`, an unplug as the endpoint monitor reports it
//! (`invalidate_changed_native_endpoint_worker`), sleep and resume through
//! `system.osTransition`, and the recovery through the same service pass the
//! audio thread runs. One table covers every `NativeWorker` kind; a third kind
//! does not compile until it has a route here.

use super::*;
use crate::device_table_tests::{device_node, edge, standard_fake, Attached, Rig};
use crate::fake_devices::endpoint_info;
use crate::prepare_answer_tests::{
    fresh_key, named_route, plain_route, play_again, session_of, stop,
};
use crate::worker_choice::NativeWorker;
use audiorouter_windows_audio::{EndpointChange, EndpointDirection};

/// Every worker kind with the route that plays on it.
const WORKERS: [NativeWorker; 2] = [NativeWorker::SingleEndpoint, NativeWorker::Paths];

/// A route that plays on `worker`. Exhaustive: a new kind needs a row.
fn route_for(worker: NativeWorker) -> Session {
    match worker {
        NativeWorker::SingleEndpoint => plain_route("route"),
        NativeWorker::Paths => named_route("route", "route"),
    }
}

fn attached_for(worker: NativeWorker) -> Attached {
    match worker {
        NativeWorker::SingleEndpoint => Attached::Endpoint,
        NativeWorker::Paths => Attached::Paths,
    }
}

fn two_mics() -> Arc<crate::fake_devices::FakeDevices> {
    let fake = standard_fake();
    fake.add(
        endpoint_info("mic-two", EndpointDirection::Capture, 2, 32, true, 48_000),
        "Other mic",
    );
    fake
}

fn rig_with(worker: NativeWorker) -> Rig {
    let mut rig = Rig::new(two_mics());
    rig.plane.insert_session(route_for(worker)).unwrap();
    rig
}

fn running(rig: &Rig, id: &str) -> bool {
    rig.plane
        .runtimes
        .get(&EntityId::new(id))
        .is_some_and(|runtime| runtime.state() == RuntimeState::Running)
}

fn os(rig: &mut Rig, transition: &str) {
    rig.call(
        "system.osTransition",
        json!({ "transition": transition, "idempotencyKey": fresh_key(transition, "os") }),
    )
    .unwrap();
}

fn events(rig: &mut Rig) -> Vec<String> {
    rig.plane
        .events
        .since(0, 500)
        .unwrap()
        .into_iter()
        .map(|event| event.category)
        .collect()
}

fn info(id: &str, direction: EndpointDirection) -> audiorouter_windows_audio::EndpointInfo {
    endpoint_info(id, direction, 2, 32, true, 48_000)
}

/// The endpoint monitor's report of an unplugged device.
fn unplug(rig: &mut Rig, id: &str, direction: EndpointDirection) {
    rig.fake.set_active(id, false);
    rig.plane
        .invalidate_changed_native_endpoint_worker(&[EndpointChange::Removed(info(id, direction))])
        .unwrap();
}

fn unplug_mic(rig: &mut Rig) {
    unplug(rig, "mic-ok", EndpointDirection::Capture);
}

/// One recovery pass, as the audio thread runs it, `seconds` from now.
fn pass(rig: &mut Rig, seconds: u64) {
    rig.plane
        .service_sleep_route_recovery(Instant::now() + std::time::Duration::from_secs(seconds));
}

/// Pump the attached worker until the speaker has 12 more blocks; the highest
/// level that reached it since `reset_highest`.
fn hear(rig: &mut Rig) -> f32 {
    let tap = rig.fake.tap("spk-ok");
    let before = tap.blocks();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while tap.blocks() < before + 12 {
        rig.pump_once().expect("the worker pumps");
        assert!(
            std::time::Instant::now() < deadline,
            "no audio reached the speaker"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    tap.highest()
}

fn feed_loud(rig: &Rig) {
    rig.fake.feed("mic-ok").set(0.6, 0.6);
    rig.fake.feed("mic-two").set(0.9, 0.9);
}

/// Play `route`, check the right worker took it and it sounds.
fn play_and_hear(rig: &mut Rig, worker: NativeWorker) {
    feed_loud(rig);
    play_again(rig, "route").expect("Play works");
    assert_eq!(rig.attached(), Some(attached_for(worker)));
    rig.fake.tap("spk-ok").reset_highest();
    assert!(
        hear(rig) > 0.2,
        "{worker:?} is silent before the test starts"
    );
}

#[test]
fn every_worker_kind_has_a_route_in_this_table() {
    for worker in WORKERS {
        let route = route_for(worker);
        assert_eq!(
            crate::worker_choice::choose_native_worker(&route).worker,
            worker
        );
    }
}

#[test]
fn unplug_replug_brings_the_route_back_on_the_same_devices() {
    for worker in WORKERS {
        let mut rig = rig_with(worker);
        play_and_hear(&mut rig, worker);
        unplug_mic(&mut rig);
        // Waiting: the route is still "running", silent, and Play says why.
        assert!(running(&rig, "route"), "{worker:?}: waiting state");
        assert_eq!(rig.plane.route_recoveries.len(), 1, "{worker:?}");
        let refused = rig.play("route").expect_err("Play waits for the device");
        assert!(
            refused.contains("audio device was lost"),
            "{worker:?}: {refused}"
        );
        // Still unplugged: the attempt fails, the recovery stays pending.
        pass(&mut rig, 0);
        assert_eq!(rig.plane.route_recoveries.len(), 1, "{worker:?}");
        assert!(!running(&rig, "route"), "{worker:?}");
        // Plugged back in: the next attempt restarts the saved route.
        rig.fake.set_active("mic-ok", true);
        pass(&mut rig, 5);
        assert!(running(&rig, "route"), "{worker:?}: not restarted");
        assert!(rig.plane.route_recoveries.is_empty(), "{worker:?}");
        assert_eq!(rig.attached(), Some(attached_for(worker)), "{worker:?}");
        rig.fake.tap("spk-ok").reset_highest();
        assert!(hear(&mut rig) > 0.2, "{worker:?}: silent after recovery");
        assert!(events(&mut rig).iter().any(|e| e == "runtime.recovered"));
        let opened = rig.fake.opened();
        assert!(
            !opened.iter().any(|id| id == "mic-two"),
            "{worker:?}: opened another microphone: {opened:?}"
        );
    }
}

#[test]
fn sleep_resume_brings_the_route_back() {
    for worker in WORKERS {
        let mut rig = rig_with(worker);
        play_and_hear(&mut rig, worker);
        os(&mut rig, "sleep");
        assert!(!running(&rig, "route"), "{worker:?}: Sleep stops the route");
        assert_eq!(rig.plane.route_recoveries.len(), 1, "{worker:?}");
        // Nothing restarts while the PC sleeps.
        pass(&mut rig, 30);
        assert!(
            !running(&rig, "route"),
            "{worker:?}: restarted in its sleep"
        );
        os(&mut rig, "resume");
        pass(&mut rig, 1);
        assert!(
            running(&rig, "route"),
            "{worker:?}: not restarted on resume"
        );
        assert_eq!(rig.attached(), Some(attached_for(worker)), "{worker:?}");
        rig.fake.tap("spk-ok").reset_highest();
        assert!(hear(&mut rig) > 0.2, "{worker:?}: silent after resume");
        assert!(events(&mut rig).iter().any(|e| e == "runtime.recovered"));
    }
}

#[test]
fn unplug_stop_replug_stays_stopped() {
    for worker in WORKERS {
        let mut rig = rig_with(worker);
        play_and_hear(&mut rig, worker);
        unplug_mic(&mut rig);
        stop(&mut rig, "route");
        assert!(rig.plane.route_recoveries.is_empty(), "{worker:?}");
        rig.fake.set_active("mic-ok", true);
        for seconds in [0, 2, 10, 60] {
            pass(&mut rig, seconds);
        }
        assert!(!running(&rig, "route"), "{worker:?}: restarted after Stop");
        assert!(
            !events(&mut rig).iter().any(|e| e == "runtime.recovered"),
            "{worker:?}"
        );
    }
}

#[test]
fn a_changed_revision_cancels_the_recovery_and_says_so() {
    for worker in WORKERS {
        let mut rig = rig_with(worker);
        play_and_hear(&mut rig, worker);
        unplug_mic(&mut rig);
        // The user saves another revision meanwhile.
        let mut candidate = rig
            .plane
            .get_session(&EntityId::new("route"))
            .unwrap()
            .clone();
        let revision = candidate.revision;
        candidate.name = "renamed while the device was away".into();
        let plan = rig
            .call(
                "graph.plan",
                json!({ "sessionId": "route", "baseRevision": revision, "candidate": candidate }),
            )
            .unwrap();
        rig.call(
            "graph.commit",
            json!({ "planId": plan["planId"], "baseRevision": revision,
                    "idempotencyKey": fresh_key("commit", "route") }),
        )
        .unwrap();
        rig.fake.set_active("mic-ok", true);
        pass(&mut rig, 1);
        assert!(!running(&rig, "route"), "{worker:?}");
        assert!(
            events(&mut rig)
                .iter()
                .any(|e| e == "runtime.recoveryFailed"),
            "{worker:?}"
        );
        assert!(rig.plane.route_recoveries.is_empty(), "{worker:?}");
    }
}

#[test]
fn unplug_the_mic_with_another_mic_present_stays_silent_and_never_binds_the_other() {
    for worker in WORKERS {
        let mut rig = rig_with(worker);
        play_and_hear(&mut rig, worker);
        unplug_mic(&mut rig);
        rig.fake.tap("spk-ok").reset_highest();
        // mic-two is present and loud; nothing may bind it.
        for seconds in [0, 2, 4, 6] {
            pass(&mut rig, seconds);
            let _ = rig.pump_once();
        }
        assert!(
            !running(&rig, "route"),
            "{worker:?}: restarted without its mic"
        );
        assert!(
            rig.fake.tap("spk-ok").highest() < 1e-4,
            "{worker:?}: something was heard with the microphone gone"
        );
        let opened = rig.fake.opened();
        assert!(
            !opened.iter().any(|id| id == "mic-two"),
            "{worker:?}: bound another microphone: {opened:?}"
        );
        assert!(
            !events(&mut rig).iter().any(|e| e == "runtime.recovered"),
            "{worker:?}"
        );
    }
}

#[test]
fn the_privacy_mute_holds_before_the_first_block_after_every_restart() {
    for worker in WORKERS {
        for how in ["unplug", "sleep"] {
            let mut rig = rig_with(worker);
            play_and_hear(&mut rig, worker);
            rig.call(
                "safety.setPrivacyMute",
                json!({ "muted": true, "idempotencyKey": fresh_key("mute", "route") }),
            )
            .unwrap();
            for _ in 0..4 {
                hear(&mut rig);
            }
            rig.fake.tap("spk-ok").reset_highest();
            if how == "unplug" {
                unplug_mic(&mut rig);
                rig.fake.set_active("mic-ok", true);
                pass(&mut rig, 1);
            } else {
                os(&mut rig, "sleep");
                os(&mut rig, "resume");
                pass(&mut rig, 1);
            }
            assert!(running(&rig, "route"), "{worker:?} {how}: not restarted");
            for _ in 0..3 {
                hear(&mut rig);
            }
            let heard = rig.fake.tap("spk-ok").highest();
            assert!(
                heard < 1e-4,
                "{worker:?} {how}: {heard:.4} passed after the restart with the privacy mute on"
            );
        }
    }
}

#[test]
fn a_preview_of_an_unsaved_edit_is_stopped_and_said_so_never_swapped_for_the_saved_route() {
    let mut rig = Rig::new(two_mics());
    rig.plane.insert_session(plain_route("route")).unwrap();
    let saved = rig
        .plane
        .get_session(&EntityId::new("route"))
        .unwrap()
        .clone();
    // The unsaved edit: a different output node setting.
    let mut edit = plain_route("route");
    edit.revision = saved.revision;
    edit.nodes[1].name = "Edited speakers".into();
    feed_loud(&rig);
    let answer = rig.prepare("route", Some(&edit)).unwrap();
    assert_eq!(answer["prepared"], true);
    rig.call(
        "session.start",
        json!({ "sessionId": "route", "idempotencyKey": "preview", "candidate": edit }),
    )
    .unwrap();
    assert!(rig
        .plane
        .session_is_unsaved_preview(&EntityId::new("route")));
    unplug_mic(&mut rig);
    assert!(!running(&rig, "route"), "the preview must stop");
    assert!(rig.plane.route_recoveries.is_empty());
    rig.fake.set_active("mic-ok", true);
    for seconds in [0, 3, 9] {
        pass(&mut rig, seconds);
    }
    assert!(!running(&rig, "route"), "the preview came back by itself");
    assert!(events(&mut rig)
        .iter()
        .any(|e| e == "runtime.previewStopped"));
    let status = rig.call("status.get", json!({})).unwrap();
    assert!(
        status["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("unsaved preview")),
        "{status}"
    );
    // Play works again, on the saved route.
    play_again(&mut rig, "route").expect("Play after the stopped preview");
    assert!(!rig
        .plane
        .session_is_unsaved_preview(&EntityId::new("route")));
}

#[test]
fn late_plugin_results_do_not_replace_a_silent_preview_with_the_saved_route() {
    use crate::pipeline_watch::{Counters, WINDOW};

    let mut rig = rig_with(NativeWorker::SingleEndpoint);
    let id = EntityId::new("route");
    let mut draft = rig.plane.get_session(&id).unwrap().clone();
    draft.edges[0].matrix.fill(0.0);
    feed_loud(&rig);
    let prepared = rig.prepare("route", Some(&draft)).unwrap();
    assert_eq!(prepared["prepared"], true);
    rig.call(
        "session.start",
        json!({ "sessionId": id, "idempotencyKey": "silent-preview", "candidate": draft }),
    )
    .unwrap();
    assert!(rig.plane.session_is_unsaved_preview(&id));
    assert!(hear(&mut rig) < 1e-4);

    let start = Instant::now();
    let depth = rig.plane.route_depth(&id);
    for window in 0..=4 {
        rig.plane.judge_route(
            &id,
            start + WINDOW * window,
            Counters {
                due_calls: 375 * u64::from(window),
                due_misses: 100 * u64::from(window),
                round_trip_micros: 1_500,
                bridges: 1,
            },
            vec!["fixture-plugin".into()],
            false,
        );
    }
    assert_eq!(rig.plane.route_depth(&id), depth);
    assert!(hear(&mut rig) < 1e-4, "the saved microphone became audible");
}

#[test]
fn a_preview_is_not_restarted_after_sleep_either() {
    let mut rig = Rig::new(two_mics());
    rig.plane.insert_session(plain_route("route")).unwrap();
    let revision = rig
        .plane
        .get_session(&EntityId::new("route"))
        .unwrap()
        .revision;
    let mut edit = plain_route("route");
    edit.revision = revision;
    edit.nodes[1].name = "Edited speakers".into();
    rig.prepare("route", Some(&edit)).unwrap();
    rig.call(
        "session.start",
        json!({ "sessionId": "route", "idempotencyKey": "preview", "candidate": edit }),
    )
    .unwrap();
    os(&mut rig, "sleep");
    os(&mut rig, "resume");
    pass(&mut rig, 5);
    assert!(!running(&rig, "route"));
    assert!(rig.plane.route_recoveries.is_empty());
    assert!(events(&mut rig)
        .iter()
        .any(|e| e == "runtime.previewStopped"));
}

/// Two routes on the two endpoint slots that lose a device at once each get
/// their own recovery.
#[test]
fn two_endpoint_routes_recover_independently() {
    let fake = two_mics();
    fake.add(
        endpoint_info("spk-two", EndpointDirection::Render, 2, 32, true, 48_000),
        "Other speakers",
    );
    let mut rig = Rig::new(fake);
    let second = session_of(
        "second",
        vec![
            device_node("mic", NodeKind::PhysicalInput, Some("mic-two"), 2),
            device_node("out", NodeKind::PhysicalOutput, Some("spk-two"), 2),
        ],
        vec![edge("mic", "out", 2, 2)],
    );
    rig.plane.insert_session(plain_route("route")).unwrap();
    rig.plane.insert_session(second).unwrap();
    play_again(&mut rig, "route").unwrap();
    play_again(&mut rig, "second").unwrap();
    rig.fake.set_active("mic-ok", false);
    rig.fake.set_active("spk-two", false);
    rig.plane
        .invalidate_changed_native_endpoint_worker(&[
            EndpointChange::Removed(info("mic-ok", EndpointDirection::Capture)),
            EndpointChange::Removed(info("spk-two", EndpointDirection::Render)),
        ])
        .unwrap();
    assert_eq!(rig.plane.route_recoveries.len(), 2);
    rig.fake.set_active("mic-ok", true);
    pass(&mut rig, 1);
    assert!(running(&rig, "route"));
    assert!(!running(&rig, "second"), "its speaker is still away");
    assert_eq!(rig.plane.route_recoveries.len(), 1);
    rig.fake.set_active("spk-two", true);
    pass(&mut rig, 4);
    assert!(running(&rig, "second"));
    assert!(rig.plane.route_recoveries.is_empty());
}

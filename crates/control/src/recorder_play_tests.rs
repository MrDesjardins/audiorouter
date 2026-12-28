//! API-07 idempotency rules for runtime actions, through the real dispatcher.
//!
//! A same-key retry reveals the outcome that was recorded, and must never
//! perform the side effect again. That holds inside one backend lifetime even
//! when the live route has since been stopped or started under another key.
//! Across a restart the journal survives but the runtime does not, so a
//! recorded "running" outcome cannot be replayed or re-executed: the request is
//! refused as an idempotency conflict and the caller sends a new request.

use super::*;

fn tone_recorder_session() -> Session {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/installer-recorder-session.json"
    ))
    .expect("installer recorder fixture parses")
}

fn dispatch(plane: &mut ControlPlane, method: &str, params: Value) -> JsonRpcResponse {
    plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: Some(params),
    })
}

fn ok(plane: &mut ControlPlane, method: &str, params: Value) -> Value {
    let response = dispatch(plane, method, params);
    assert!(
        response.error.is_none(),
        "{method} failed: {:?}",
        response.error
    );
    response.result.expect("a successful response has a result")
}

fn error_code(plane: &mut ControlPlane, method: &str, params: Value) -> String {
    let response = dispatch(plane, method, params);
    let error = response
        .error
        .expect("the request must be refused, not executed");
    assert!(response.result.is_none(), "a refusal has no result");
    error
        .data
        .as_ref()
        .and_then(|data| data["code"].as_str())
        .unwrap_or_default()
        .to_owned()
}

fn playing(plane: &mut ControlPlane) -> bool {
    ok(
        plane,
        "sessions.summary",
        json!({ "sessionId": "qualification-recorder" }),
    )["playing"]
        .as_bool()
        .expect("summary reports playing")
}

fn start(plane: &mut ControlPlane, key: &str) -> Value {
    ok(
        plane,
        "sessions.start",
        json!({ "sessionId": "qualification-recorder", "idempotencyKey": key }),
    )
}

fn play(plane: &mut ControlPlane, key: &str) -> Value {
    ok(
        plane,
        "sessions.play",
        json!({ "sessionId": "qualification-recorder", "idempotencyKey": key }),
    )
}

fn toggle(plane: &mut ControlPlane, key: &str) -> Value {
    ok(
        plane,
        "sessions.togglePlay",
        json!({ "sessionId": "qualification-recorder", "idempotencyKey": key }),
    )
}

fn stop(plane: &mut ControlPlane, key: &str) -> Value {
    ok(
        plane,
        "sessions.stop",
        json!({ "sessionId": "qualification-recorder", "idempotencyKey": key }),
    )
}

fn database(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-{name}-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos()
    ));
    remove_database(&path);
    path
}

fn remove_database(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
    let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
}

fn open(path: &std::path::Path) -> ControlPlane {
    ControlPlane::with_storage(
        "recorder-rules",
        Storage::open(path).expect("storage opens"),
    )
}

#[test]
fn a_same_lifetime_replay_after_stop_reveals_the_outcome_without_restarting_audio() {
    let mut plane = ControlPlane::default();
    plane
        .insert_session(tone_recorder_session())
        .expect("fixture saved");
    let first = play(&mut plane, "play-k");
    assert_eq!(first["state"], "running", "{first}");
    stop(&mut plane, "stop-k");
    assert!(!playing(&mut plane), "Stop must stop the route");
    let replay = play(&mut plane, "play-k");
    assert_eq!(
        replay, first,
        "a same-key retry must replay the recorded result"
    );
    assert!(
        !playing(&mut plane),
        "a same-key retry must not start the route again after Stop"
    );
}

#[test]
fn a_replayed_toggle_does_not_stop_a_route_started_under_another_key() {
    let mut plane = ControlPlane::default();
    plane
        .insert_session(tone_recorder_session())
        .expect("fixture saved");
    play(&mut plane, "start-k");
    let toggled = toggle(&mut plane, "toggle-k");
    assert_eq!(toggled["state"], "stopped", "{toggled}");
    let started = play(&mut plane, "play-again");
    assert_eq!(started["state"], "running", "{started}");
    assert!(playing(&mut plane));
    let replay = toggle(&mut plane, "toggle-k");
    assert_eq!(
        replay, toggled,
        "a same-key retry must replay the recorded result"
    );
    assert!(
        playing(&mut plane),
        "a replayed toggle must not stop a route started under another key"
    );
}

#[test]
fn withdrawing_device_consent_still_allows_the_controller_to_stop() {
    let mut plane = ControlPlane::with_storage("withdraw", Storage::open_memory().unwrap());
    plane.insert_session(tone_recorder_session()).unwrap();
    let mut call = |method: &str, params| {
        plane.dispatch_authorized_for_client(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            },
            "consent-test",
            &ClientGrant::for_desktop_shell(),
        )
    };
    assert_eq!(
        call(
            "devices.setAccess",
            json!({"allowed":true,"idempotencyKey":"on"})
        )
        .result
        .unwrap()["allowed"],
        true
    );
    assert_eq!(
        call("sessions.togglePlay", json!({"idempotencyKey":"start"}))
            .result
            .unwrap()["state"],
        "running"
    );
    assert_eq!(
        call(
            "devices.setAccess",
            json!({"allowed":false,"idempotencyKey":"off"})
        )
        .result
        .unwrap()["allowed"],
        false
    );
    assert_eq!(
        call("sessions.togglePlay", json!({"idempotencyKey":"blocked"}))
            .error
            .unwrap()
            .data
            .unwrap()["code"],
        "permissionDenied"
    );
    assert_eq!(
        call("sessions.summary", json!({})).result.unwrap()["playing"],
        true
    );
    assert_eq!(
        call("session.stop", json!({"idempotencyKey":"stop"}))
            .result
            .unwrap()["state"],
        "stopped"
    );
}

#[test]
fn a_replayed_toggle_does_not_start_a_route_stopped_under_another_key() {
    let mut plane = ControlPlane::default();
    plane
        .insert_session(tone_recorder_session())
        .expect("fixture saved");
    let toggled = toggle(&mut plane, "toggle-k");
    assert_eq!(toggled["state"], "running", "{toggled}");
    stop(&mut plane, "stop-k");
    assert!(!playing(&mut plane));
    let replay = toggle(&mut plane, "toggle-k");
    assert_eq!(
        replay, toggled,
        "a same-key retry must replay the recorded result"
    );
    assert!(
        !playing(&mut plane),
        "a replayed toggle must not start a route stopped under another key"
    );
}

#[test]
fn a_replayed_start_keeps_its_recorded_generation() {
    let mut plane = ControlPlane::default();
    plane
        .insert_session(tone_recorder_session())
        .expect("fixture saved");
    let first = start(&mut plane, "start-a");
    let first_generation = first["generation"].as_u64().expect("first generation");
    stop(&mut plane, "stop-a");
    let second = start(&mut plane, "start-b");
    assert_ne!(second["generation"].as_u64(), Some(first_generation));
    assert!(playing(&mut plane));
    let replay = start(&mut plane, "start-a");
    assert_eq!(
        replay, first,
        "a same-key retry must replay the recorded generation, not the live one"
    );
    assert!(playing(&mut plane), "the live route keeps playing");
}

#[test]
fn a_replayed_play_from_an_earlier_lifetime_is_refused_then_a_new_key_plays() {
    let path = database("replay-restart");
    {
        let mut plane = open(&path);
        plane
            .insert_session(tone_recorder_session())
            .expect("fixture saved");
        let first = play(&mut plane, "play-k");
        assert_eq!(first["state"], "running", "{first}");
        stop(&mut plane, "stop-k");
    }
    let mut restarted = open(&path);
    assert!(!playing(&mut restarted), "a restart loses the runtime");
    assert_eq!(
        error_code(
            &mut restarted,
            "sessions.play",
            json!({ "sessionId": "qualification-recorder", "idempotencyKey": "play-k" })
        ),
        "idempotencyConflict",
        "an earlier-lifetime replay must be refused"
    );
    assert!(
        !playing(&mut restarted),
        "the refused request starts nothing"
    );
    let fresh = play(&mut restarted, "play-fresh");
    assert_eq!(fresh["state"], "running", "{fresh}");
    assert!(playing(&mut restarted));
    drop(restarted);
    remove_database(&path);
}

#[test]
fn a_replayed_play_across_a_restart_after_stop_is_refused() {
    let path = database("replay-restart-after-stop");
    {
        let mut plane = open(&path);
        plane
            .insert_session(tone_recorder_session())
            .expect("fixture saved");
        play(&mut plane, "play-k");
    }
    let mut restarted = open(&path);
    assert_eq!(
        error_code(
            &mut restarted,
            "sessions.play",
            json!({ "sessionId": "qualification-recorder", "idempotencyKey": "play-k" })
        ),
        "idempotencyConflict"
    );
    assert!(!playing(&mut restarted));
    drop(restarted);
    remove_database(&path);
}

#[test]
fn a_replayed_play_from_an_earlier_lifetime_is_refused_even_when_another_key_is_running() {
    let path = database("replay-restart-running");
    {
        let mut plane = open(&path);
        plane
            .insert_session(tone_recorder_session())
            .expect("fixture saved");
        play(&mut plane, "play-k");
    }
    let mut restarted = open(&path);
    let fresh = play(&mut restarted, "play-fresh");
    assert_eq!(fresh["state"], "running", "{fresh}");
    assert!(playing(&mut restarted));
    assert_eq!(
        error_code(
            &mut restarted,
            "sessions.play",
            json!({ "sessionId": "qualification-recorder", "idempotencyKey": "play-k" })
        ),
        "idempotencyConflict",
        "a stale outcome is refused even while a different request plays the route"
    );
    assert!(playing(&mut restarted));
    drop(restarted);
    remove_database(&path);
}

#[test]
fn a_replayed_recorder_start_from_an_earlier_lifetime_is_refused() {
    let path = database("replay-recorder-start");
    let root = std::env::temp_dir().join(format!(
        "audiorouter-replay-recordings-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos()
    ));
    {
        let mut plane = open(&path);
        plane
            .insert_session(tone_recorder_session())
            .expect("fixture saved");
        ok(
            &mut plane,
            "recordings.setRoot",
            json!({
                "root": root.to_string_lossy(),
                "create": true,
                "idempotencyKey": "record-root"
            }),
        );
        play(&mut plane, "play-k");
        let started = ok(
            &mut plane,
            "recorders.startRecording",
            json!({
                "sessionId": "qualification-recorder",
                "nodeId": "recorder",
                "idempotencyKey": "record-k"
            }),
        );
        assert!(
            matches!(started["state"].as_str(), Some("recording" | "armed")),
            "{started}"
        );
    }
    let mut restarted = open(&path);
    assert_eq!(
        error_code(
            &mut restarted,
            "recorders.startRecording",
            json!({
                "sessionId": "qualification-recorder",
                "nodeId": "recorder",
                "idempotencyKey": "record-k"
            })
        ),
        "idempotencyConflict",
        "an earlier-lifetime recording cannot be reported as running"
    );
    drop(restarted);
    remove_database(&path);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_replayed_stop_from_an_earlier_lifetime_is_refused_when_the_route_plays_again() {
    let path = database("replay-stop-running");
    {
        let mut plane = open(&path);
        plane
            .insert_session(tone_recorder_session())
            .expect("fixture saved");
        play(&mut plane, "play-k");
        stop(&mut plane, "stop-k");
    }
    let mut restarted = open(&path);
    play(&mut restarted, "play-fresh");
    assert!(playing(&mut restarted));
    assert_eq!(
        error_code(
            &mut restarted,
            "sessions.stop",
            json!({ "sessionId": "qualification-recorder", "idempotencyKey": "stop-k" })
        ),
        "idempotencyConflict",
        "a stale stopped outcome must not be returned while the route plays"
    );
    assert!(playing(&mut restarted));
    drop(restarted);
    remove_database(&path);
}

#[test]
fn a_replayed_stop_from_an_earlier_lifetime_replays_while_nothing_plays() {
    let path = database("replay-stop-idle");
    {
        let mut plane = open(&path);
        plane
            .insert_session(tone_recorder_session())
            .expect("fixture saved");
        play(&mut plane, "play-k");
        stop(&mut plane, "stop-k");
    }
    let mut restarted = open(&path);
    assert_eq!(
        ok(
            &mut restarted,
            "sessions.stop",
            json!({ "sessionId": "qualification-recorder", "idempotencyKey": "stop-k" })
        )["state"],
        "stopped"
    );
    assert!(!playing(&mut restarted));
    drop(restarted);
    remove_database(&path);
}

#[test]
fn one_click_recording_retries_use_the_pre_guard_journal() {
    let path = database("legacy-one-click-retry");
    let mut original = open(&path);
    let session = tone_recorder_session();
    original.insert_session(session.clone()).unwrap();
    let stopped = json!({ "sessionId": session.id, "nodeId": "recorder", "state": "idle" });
    let mut started = stopped.clone();
    started["state"] = json!("recording");
    for (method, key, outcome) in [
        ("recorders.startRecording", "legacy-start", &started),
        ("recorders.stopRecording", "legacy-stop", &stopped),
    ] {
        let hash = ControlPlane::request_hash(&json!({
            "method": method, "sessionId": session.id, "nodeId": "recorder",
        }));
        original
            .journal_idempotent_result(key, method, &hash, outcome)
            .unwrap();
    }
    let merged_hash = ControlPlane::request_hash(&json!({
        "method": "recorders.stopRecording", "sessionId": session.id, "nodeId": "recorder",
        "expectedRecorderId": null,
    }));
    original
        .journal_idempotent_result(
            "merged-stop",
            "recorders.stopRecording",
            &merged_hash,
            &stopped,
        )
        .unwrap();
    drop(original);
    let mut restarted = open(&path);
    let params =
        |key| json!({ "sessionId": session.id, "nodeId": "recorder", "idempotencyKey": key });
    let error = dispatch(
        &mut restarted,
        "recorders.startRecording",
        params("legacy-start"),
    )
    .error
    .unwrap();
    assert!(
        format!("{error:?}").contains("the recording is no longer running"),
        "{error:?}"
    );
    assert_eq!(
        ok(
            &mut restarted,
            "recorders.stopRecording",
            params("legacy-stop")
        ),
        stopped
    );
    assert_eq!(
        ok(
            &mut restarted,
            "recorders.stopRecording",
            params("merged-stop")
        ),
        stopped
    );
    let mut guarded = params("legacy-stop");
    guarded["expectedRecorderId"] = json!("take-a");
    assert_eq!(
        error_code(&mut restarted, "recorders.stopRecording", guarded),
        "idempotencyConflict"
    );
    drop(restarted);
    remove_database(&path);
}

#[test]
fn stop_recording_preserves_replacement_take() {
    let run_id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "audiorouter-take-guard-{}-{run_id}",
        std::process::id()
    ));
    let mut plane = ControlPlane::default();
    plane
        .insert_session(tone_recorder_session())
        .expect("fixture saved");
    ok(
        &mut plane,
        "recordings.setRoot",
        json!({
            "root": root.to_string_lossy(),
            "create": true,
            "idempotencyKey": "take-guard-root"
        }),
    );
    play(&mut plane, "take-guard-play");
    let created = ok(
        &mut plane,
        "recorders.create",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "recorderId": "take-old",
            "format": "wavPcm16",
            "sequence": 1,
            "channels": 2,
            "sampleRate": 48000,
            "dither": false,
            "queueCapacity": 8,
            "maximumChunksPerPass": 1,
            "idempotencyKey": "take-guard-create"
        }),
    );
    assert_eq!(created["recorderId"], "take-old");
    ok(
        &mut plane,
        "recorders.arm",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "idempotencyKey": "take-guard-arm"
        }),
    );
    ok(
        &mut plane,
        "recorders.start",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "frame": 0,
            "idempotencyKey": "take-guard-start"
        }),
    );
    let stopped_old = ok(
        &mut plane,
        "recorders.stopRecording",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "expectedRecorderId": "take-old",
            "idempotencyKey": "take-guard-stop-old"
        }),
    );
    assert!(
        matches!(stopped_old["state"].as_str(), Some("completed" | "failed")),
        "{stopped_old}"
    );

    let replacement = ok(
        &mut plane,
        "recorders.startRecording",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "idempotencyKey": "take-guard-start-replacement"
        }),
    );
    assert_eq!(replacement["state"], "recording", "{replacement}");

    // A retry of the original stop reveals its recorded result and must not
    // cut the replacement take.
    let replay = ok(
        &mut plane,
        "recorders.stopRecording",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "expectedRecorderId": "take-old",
            "idempotencyKey": "take-guard-stop-old"
        }),
    );
    assert_eq!(replay, stopped_old);

    // A fresh deadline stop that still names the old take is refused without
    // touching the replacement worker.
    let guarded = ok(
        &mut plane,
        "recorders.stopRecording",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "expectedRecorderId": "take-old",
            "idempotencyKey": "take-guard-stop-old-again"
        }),
    );
    assert_eq!(guarded["state"], "mismatch", "{guarded}");
    assert_eq!(guarded["expectedRecorderId"], "take-old");
    assert!(guarded["recorderId"]
        .as_str()
        .is_some_and(|id| id != "take-old"));

    let stopped_replacement = ok(
        &mut plane,
        "recorders.stopRecording",
        json!({
            "sessionId": "qualification-recorder",
            "nodeId": "recorder",
            "idempotencyKey": "take-guard-stop-replacement"
        }),
    );
    assert_ne!(stopped_replacement["state"], "mismatch");
    let _ = std::fs::remove_dir_all(&root);
}

//! Device table (configuration review WP6, part A): what Play (`nativePaths.prepare`
//! through `ControlPlane::dispatch`, the call REST and MCP make) and Setup
//! check (`system.checkSetup`) each say for the same session and the same fake
//! devices. They must agree: Play is refused if and only if Setup check
//! reports a `problem` finding, and a device refusal names the same node.
//!
//! Devices are fake (`fake_devices`): nothing reaches WASAPI. What the table
//! cannot reach (real drivers, Windows' own format conversion, a device that
//! is in use, applications) is listed in
//! `docs/plans/active/evidence/2026-12-26-devices-and-edit-sequences.md`.

use super::*;
use crate::fake_devices::{endpoint_info, FakeDevices, OpenFailure};
use crate::test_support::*;
use audiorouter_windows_audio::EndpointDirection::{Capture, Render};

const RATES: [u32; 6] = [8_000, 16_000, 44_100, 48_000, 96_000, 192_000];
const CHANNELS: [u16; 4] = [1, 2, 6, 8];
/// (bits, float) as the Windows shared-mode mix format reports it.
const SAMPLES: [(u16, bool); 4] = [(16, false), (24, false), (32, false), (32, true)];

fn port(name: &str, direction: PortDirection, channels: u8) -> Port {
    Port {
        name: name.into(),
        direction,
        channels,
    }
}

pub(crate) fn device_node(id: &str, kind: NodeKind, endpoint: Option<&str>, channels: u8) -> Node {
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: endpoint
            .map(|endpoint| serde_json::from_value(json!({ "endpointId": endpoint })).unwrap())
            .unwrap_or_default(),
        ports: match kind {
            NodeKind::PhysicalInput => vec![port("out", PortDirection::Output, channels)],
            NodeKind::PhysicalOutput => vec![port("in", PortDirection::Input, channels)],
            _ => vec![
                port("in", PortDirection::Input, channels),
                port("out", PortDirection::Output, channels),
            ],
        },
    }
}

pub(crate) fn matrix(source: u8, destination: u8) -> Vec<f32> {
    match (source, destination) {
        (1, 2) => vec![1.0, 1.0],
        (2, 1) => vec![0.5, 0.5],
        (from, to) => (0..usize::from(from) * usize::from(to))
            .map(|index| {
                if index / usize::from(from) == index % usize::from(from) {
                    1.0
                } else {
                    0.0
                }
            })
            .collect(),
    }
}

pub(crate) fn edge(from: &str, to: &str, source: u8, destination: u8) -> Edge {
    Edge {
        id: EntityId::new(format!("{from}->{to}")),
        source_node: EntityId::new(from),
        source_port: "out".into(),
        destination_node: EntityId::new(to),
        destination_port: "in".into(),
        matrix: matrix(source, destination),
        enabled: true,
    }
}

/// `mic` (a device with `mic_channels` node channels) to `out`.
pub(crate) fn mic_to_out(
    mic: Option<&str>,
    out: Option<&str>,
    mic_channels: u8,
    out_channels: u8,
) -> Session {
    Session {
        id: EntityId::new("table"),
        name: "table".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![
            device_node("mic", NodeKind::PhysicalInput, mic, mic_channels),
            device_node("out", NodeKind::PhysicalOutput, out, out_channels),
        ],
        edges: vec![edge("mic", "out", mic_channels, out_channels)],
    }
}

pub(crate) struct Rig {
    pub(crate) plane: ControlPlane,
    pub(crate) fake: Arc<FakeDevices>,
}

/// What Play and Setup check said.
#[derive(Debug)]
struct Verdict {
    /// The refusal message of `nativePaths.prepare`, or `None` when it prepared.
    play: Option<String>,
    /// `(code, nodeId)` of every `problem` finding of `system.checkSetup`.
    problems: Vec<(String, Option<String>)>,
}

impl Verdict {
    fn agrees(&self) -> bool {
        self.play.is_none() == self.problems.is_empty()
    }
}

impl Rig {
    pub(crate) fn new(fake: Arc<FakeDevices>) -> Self {
        let plane = ControlPlane {
            fake_devices: Some(fake.clone()),
            ..Default::default()
        };
        Self { plane, fake }
    }

    pub(crate) fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let response = self.plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        });
        match response.error {
            Some(error) => Err(error.message),
            None => Ok(response.result.expect("a result")),
        }
    }

    fn judge(&mut self, session: Session) -> Verdict {
        let id = session.id.clone();
        self.plane.insert_session(session).unwrap();
        self.judge_saved(&id)
    }

    fn judge_saved(&mut self, id: &EntityId) -> Verdict {
        let play = self
            .call("nativePaths.prepare", json!({ "sessionId": id }))
            .err();
        let setup = self
            .call("system.checkSetup", json!({ "sessionId": id }))
            .expect("Setup check answers");
        let problems = setup["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| finding["severity"] == "problem")
            .map(|finding| {
                (
                    finding["code"].as_str().unwrap().to_owned(),
                    finding["nodeId"].as_str().map(str::to_owned),
                )
            })
            .collect();
        Verdict { play, problems }
    }
}

pub(crate) fn standard_fake() -> Arc<FakeDevices> {
    let fake = FakeDevices::new();
    fake.add(endpoint_info("mic-ok", Capture, 2, 32, true, 48_000), "Mic");
    fake.add(
        endpoint_info("spk-ok", Render, 2, 32, true, 48_000),
        "Speakers",
    );
    fake
}

/// Rows where Play and Setup check disagree today, each with what is wrong.
/// An entry that stops being true fails `known_disagreements_are_still_true`,
/// and a new disagreement fails the sweeps, so this table cannot rot.
const KNOWN_DISAGREEMENTS: &[(&str, &str)] = &[
    (
        "input in use",
        "another program holds the device exclusively: only visible when Windows refuses the open",
    ),
    (
        "output in use",
        "another program holds the device exclusively: only visible when Windows refuses the open",
    ),
    (
        "input access denied",
        "the Windows microphone privacy switch: only visible when Windows refuses the open",
    ),
    (
        "bypassed input, device missing",
        "F9: Play refuses a bypassed input (and opens nothing); WP3/WP4 make it play silent, then this entry goes",
    ),
    (
        "off input, device missing",
        "F9: same, and the message says \"no device or application is chosen\" although a device is chosen",
    ),
    (
        "bypassed output, device missing",
        "F8: Play refuses a bypassed output as a shape, not as a device",
    ),
    (
        "input unconnected, device missing",
        "F6: a route with no live path is refused as a shape",
    ),
];

fn known(row: &str) -> bool {
    KNOWN_DISAGREEMENTS.iter().any(|(name, _)| *name == row)
}

#[test]
fn sweep_input_formats() {
    let mut disagreements = Vec::new();
    let mut summary = std::collections::BTreeMap::<String, (usize, String)>::new();
    for channels in CHANNELS {
        for (bits, float) in SAMPLES {
            for rate in RATES {
                for node_channels in [1u8, 2] {
                    let row = format!(
                        "input {channels}ch {bits}{} {rate}Hz node{node_channels}ch",
                        if float { "f" } else { "i" }
                    );
                    let fake = standard_fake();
                    fake.add(
                        endpoint_info("mic-x", Capture, channels, bits, float, rate),
                        "Interface",
                    );
                    let mut rig = Rig::new(fake);
                    let verdict =
                        rig.judge(mic_to_out(Some("mic-x"), Some("spk-ok"), node_channels, 2));
                    // A refused Play must never fall back to another input.
                    assert!(
                        rig.fake
                            .opened()
                            .iter()
                            .all(|id| id == "mic-x" || id == "spk-ok"),
                        "{row}: opened {:?}",
                        rig.fake.opened()
                    );
                    let key = format!("play={:?} problems={:?}", verdict.play, verdict.problems);
                    let entry = summary.entry(key).or_insert((0, row.clone()));
                    entry.0 += 1;
                    if !verdict.agrees() && !known(&row) {
                        disagreements.push(format!("{row}: {verdict:?}"));
                    }
                }
            }
        }
    }
    for (key, (count, first)) in &summary {
        println!(
            "{count:3} rows, first {first}: {}",
            &key[..key.len().min(260)]
        );
    }
    assert!(
        disagreements.is_empty(),
        "{} rows:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}

#[test]
fn sweep_output_formats() {
    let mut disagreements = Vec::new();
    let mut summary = std::collections::BTreeMap::<String, (usize, String)>::new();
    for channels in CHANNELS {
        for (bits, float) in SAMPLES {
            for rate in RATES {
                let row = format!(
                    "output {channels}ch {bits}{} {rate}Hz",
                    if float { "f" } else { "i" }
                );
                let fake = standard_fake();
                fake.add(
                    endpoint_info("spk-x", Render, channels, bits, float, rate),
                    "Interface out",
                );
                let mut rig = Rig::new(fake);
                let verdict = rig.judge(mic_to_out(Some("mic-ok"), Some("spk-x"), 2, 2));
                assert!(
                    rig.fake
                        .opened()
                        .iter()
                        .all(|id| id == "mic-ok" || id == "spk-x"),
                    "{row}: opened {:?}",
                    rig.fake.opened()
                );
                let key = format!("play={:?} problems={:?}", verdict.play, verdict.problems);
                let entry = summary.entry(key).or_insert((0, row.clone()));
                entry.0 += 1;
                if !verdict.agrees() && !known(&row) {
                    disagreements.push(format!("{row}: {verdict:?}"));
                }
            }
        }
    }
    for (key, (count, first)) in &summary {
        println!(
            "{count:3} rows, first {first}: {}",
            &key[..key.len().min(260)]
        );
    }
    assert!(
        disagreements.is_empty(),
        "{} rows:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}

/// Scenario rows: (name, how the devices are set up, the session). Each row
/// prints what Play and Setup check said.
fn scenarios() -> Vec<(&'static str, Rig, Session)> {
    let mut rows: Vec<(&'static str, Rig, Session)> = Vec::new();
    let healthy = || mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    rows.push(("healthy", Rig::new(standard_fake()), healthy()));
    // Input missing, unplugged while stopped, no devices at all.
    let fake = standard_fake();
    fake.remove("mic-ok");
    rows.push(("input missing", Rig::new(fake), healthy()));
    let fake = standard_fake();
    fake.set_active("mic-ok", false);
    rows.push(("input unplugged while stopped", Rig::new(fake), healthy()));
    let fake = standard_fake();
    fake.set_active("spk-ok", false);
    rows.push(("output unplugged while stopped", Rig::new(fake), healthy()));
    rows.push(("no devices at all", Rig::new(FakeDevices::new()), healthy()));
    // Driver update: the same device under a new ID.
    let fake = standard_fake();
    fake.remove("mic-ok");
    fake.add(
        endpoint_info("mic-new", Capture, 2, 32, true, 48_000),
        "Mic",
    );
    rows.push(("input re-created with a new ID", Rig::new(fake), healthy()));
    let fake = standard_fake();
    fake.remove("spk-ok");
    fake.add(
        endpoint_info("spk-new", Render, 2, 32, true, 48_000),
        "Speakers",
    );
    rows.push(("output re-created with a new ID", Rig::new(fake), healthy()));
    // In use (exclusive elsewhere) and no permission: Windows refuses at open.
    let fake = standard_fake();
    fake.fail_open("mic-ok", Some(OpenFailure::InUse));
    rows.push(("input in use", Rig::new(fake), healthy()));
    let fake = standard_fake();
    fake.fail_open("spk-ok", Some(OpenFailure::InUse));
    rows.push(("output in use", Rig::new(fake), healthy()));
    let fake = standard_fake();
    fake.fail_open("mic-ok", Some(OpenFailure::AccessDenied));
    rows.push(("input access denied", Rig::new(fake), healthy()));
    // No device chosen on a node.
    rows.push((
        "input has no device chosen",
        Rig::new(standard_fake()),
        mic_to_out(None, Some("spk-ok"), 2, 2),
    ));
    rows.push((
        "output has no device chosen",
        Rig::new(standard_fake()),
        mic_to_out(Some("mic-ok"), None, 2, 2),
    ));
    // The output id names an input, the input id names an output.
    rows.push((
        "input id is an output device",
        Rig::new(standard_fake()),
        mic_to_out(Some("spk-ok"), Some("spk-ok"), 2, 2),
    ));
    rows.push((
        "output id is an input device",
        Rig::new(standard_fake()),
        mic_to_out(Some("mic-ok"), Some("mic-ok"), 2, 2),
    ));
    // A bypassed or off input whose device is gone, and a missing device on a
    // branch that only reaches something turned off.
    let fake = standard_fake();
    fake.remove("mic-ok");
    let mut session = healthy();
    session.nodes[0].bypass = true;
    rows.push(("bypassed input, device missing", Rig::new(fake), session));
    let fake = standard_fake();
    fake.remove("mic-ok");
    let mut session = healthy();
    session.nodes[0].enabled = false;
    rows.push(("off input, device missing", Rig::new(fake), session));
    let fake = standard_fake();
    fake.remove("mic-ok");
    let mut session = healthy();
    session.nodes[1].enabled = false;
    rows.push(("output off, input device missing", Rig::new(fake), session));
    let fake = standard_fake();
    fake.remove("spk-ok");
    let mut session = healthy();
    session.nodes[1].bypass = true;
    rows.push(("bypassed output, device missing", Rig::new(fake), session));
    // A disabled connection leaves both ends unused.
    let fake = standard_fake();
    fake.remove("mic-ok");
    let mut session = healthy();
    session.edges[0].enabled = false;
    rows.push(("input unconnected, device missing", Rig::new(fake), session));
    // Cable feedback: the route plays into a cable whose other end it records.
    let fake = standard_fake();
    fake.add_cable_end(
        endpoint_info("cable-in", Render, 2, 32, true, 48_000),
        "CABLE Input",
        "a",
    );
    fake.add_cable_end(
        endpoint_info("cable-out", Capture, 2, 32, true, 48_000),
        "CABLE Output",
        "a",
    );
    rows.push((
        "output to a cable whose capture is the input",
        Rig::new(fake.clone()),
        mic_to_out(Some("cable-out"), Some("cable-in"), 2, 2),
    ));
    rows.push((
        "mic to a cable (no loop)",
        Rig::new(fake),
        mic_to_out(Some("mic-ok"), Some("cable-in"), 2, 2),
    ));
    rows
}

#[test]
fn scenario_rows_print_what_play_and_setup_check_say() {
    let mut disagreements = Vec::new();
    for (name, mut rig, session) in scenarios() {
        let verdict = rig.judge(session);
        println!(
            "{name:48} | agree={} | play={:?} | problems={:?} | opened={:?}",
            verdict.agrees(),
            verdict.play,
            verdict.problems,
            rig.fake.opened()
        );
        // Strict both ways: a new disagreement fails, and so does a listed
        // one that stopped being true.
        if verdict.agrees() == known(name) {
            disagreements.push(name);
        }
        if verdict.play.is_some() {
            assert!(
                !rig.plane.any_native_worker_attached(),
                "{name}: a refused Play left a worker attached"
            );
        }
    }
    assert!(disagreements.is_empty(), "{disagreements:?}");
}

impl Rig {
    /// Pump the playing worker until the listener at `output` has had 12 more
    /// blocks, then read the peak of its latest block per channel.
    fn heard(&mut self, output: &str) -> [f32; 2] {
        let tap = self.fake.tap(output);
        let before = tap.blocks();
        let worker = self.plane.native_multi_input_worker.as_ref().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while tap.blocks() < before + 12 {
            worker
                .pump_and_process_outputs(8)
                .expect("the worker pumps");
            assert!(
                std::time::Instant::now() < deadline,
                "no audio reached {output}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        [tap.peak(0), tap.peak(1)]
    }

    pub(crate) fn play(&mut self, id: &str) -> Result<Value, String> {
        self.call(
            "sessions.play",
            json!({ "sessionId": id, "idempotencyKey": format!("play-{id}") }),
        )
    }
}

/// Another session's refused Play must leave the playing route as it was.
/// `dispatch_native_paths_prepare` stores the mono-device widening of the
/// session it prepares before it learns that a worker is already attached.
#[test]
fn a_refused_prepare_of_another_session_does_not_change_the_playing_route() {
    let fake = standard_fake();
    fake.add(
        endpoint_info("mic-mono", Capture, 1, 32, true, 48_000),
        "Mono mic",
    );
    let mut rig = Rig::new(fake.clone());
    let mut playing = mic_to_out(Some("mic-mono"), Some("spk-ok"), 2, 2);
    playing
        .nodes
        .insert(1, device_node("gain", NodeKind::Gain, None, 2));
    playing.edges = vec![edge("mic", "gain", 2, 2), edge("gain", "out", 2, 2)];
    playing.id = EntityId::new("a");
    playing.name = "a".into();
    rig.plane.insert_session(playing).unwrap();
    let mut other = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    other.id = EntityId::new("b");
    other.name = "b".into();
    rig.plane.insert_session(other).unwrap();
    fake.feed("mic-mono").set(0.5, 0.0);
    rig.play("a").expect("a mono microphone plays");
    let before = rig.heard("spk-ok");
    assert!(before[0] > 0.0, "the route is silent: {before:?}");
    let refused = rig
        .call("nativePaths.prepare", json!({ "sessionId": "b" }))
        .expect_err("a second route is refused while one plays");
    assert!(refused.contains("already attached"), "{refused}");
    let committed = rig
        .call(
            "nodes.set",
            json!({ "sessionId": "a", "node": "gain", "parameters": { "gainDb": -6.0 }, "idempotencyKey": "k1" }),
        )
        .expect("the edit is saved");
    let after = rig.heard("spk-ok");
    assert_eq!(
        committed["activation"]["native"]["state"], "applied",
        "{committed}"
    );
    assert!(
        (after[0] - before[0] * 0.5012).abs() < 2e-3
            && (after[1] - before[1] * 0.5012).abs() < 2e-3,
        "-6 dB after another session's refused Play should halve {before:?}, got {after:?}"
    );
}

/// Two independent routes in one session: `a_in -> a_out` and `b_in -> b_out`.
fn two_routes(a_in: &str, a_out: &str, b_in: &str, b_out: &str) -> Session {
    let mut session = mic_to_out(Some(a_in), Some(a_out), 2, 2);
    let second = mic_to_out(Some(b_in), Some(b_out), 2, 2);
    for mut node in second.nodes {
        node.id = EntityId::new(format!("{}2", node.id.as_str()));
        node.name = node.id.as_str().to_owned();
        session.nodes.push(node);
    }
    session.edges.push(edge("mic2", "out2", 2, 2));
    session
}

/// Devices chosen twice, a device that was unplugged and came back, and a
/// Bluetooth headset that dropped to its hands-free profile.
#[test]
fn chosen_twice_replugged_and_bluetooth_rows_agree() {
    let two_devices = || {
        let fake = standard_fake();
        fake.add(
            endpoint_info("mic-two", Capture, 2, 32, true, 48_000),
            "Mic two",
        );
        fake.add(
            endpoint_info("spk-two", Render, 2, 32, true, 48_000),
            "Speakers two",
        );
        fake
    };
    let mut rows: Vec<(&str, Rig, Session)> = vec![
        (
            "two inputs on two devices",
            Rig::new(two_devices()),
            two_routes("mic-ok", "spk-ok", "mic-two", "spk-two"),
        ),
        (
            "two inputs on one device",
            Rig::new(two_devices()),
            two_routes("mic-ok", "spk-ok", "mic-ok", "spk-two"),
        ),
        (
            "two outputs on one device",
            Rig::new(two_devices()),
            two_routes("mic-ok", "spk-ok", "mic-two", "spk-ok"),
        ),
    ];
    // Unplugged, then plugged back in: the same ID plays again.
    let fake = standard_fake();
    fake.set_active("mic-ok", false);
    fake.set_active("mic-ok", true);
    rows.push((
        "input replugged",
        Rig::new(fake),
        mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2),
    ));
    // Bluetooth hands-free: Windows shares the headset as one float32 channel at
    // 16 kHz (the mix format is what `GetMixFormat` reports, normally float32).
    let fake = standard_fake();
    fake.add(
        endpoint_info("bt-out", Render, 1, 32, true, 16_000),
        "Headset",
    );
    rows.push((
        "output in Bluetooth hands-free profile",
        Rig::new(fake),
        mic_to_out(Some("mic-ok"), Some("bt-out"), 2, 2),
    ));
    let fake = standard_fake();
    fake.add(
        endpoint_info("bt-mic", Capture, 1, 32, true, 16_000),
        "Headset mic",
    );
    rows.push((
        "input in Bluetooth hands-free profile",
        Rig::new(fake),
        mic_to_out(Some("bt-mic"), Some("spk-ok"), 1, 2),
    ));
    for (name, mut rig, session) in rows {
        let verdict = rig.judge(session);
        println!(
            "{name:48} | agree={} | play={:?} | problems={:?}",
            verdict.agrees(),
            verdict.play,
            verdict.problems
        );
        assert_eq!(
            verdict.agrees(),
            !known(name),
            "{name}: Play and Setup check disagree: {verdict:?}"
        );
    }
}

/// KNOWN DEFECT (WP6 finding 1). A script, an MCP assistant or a Stream Deck
/// that presses Play after Stop is refused, because `sessions.stop` keeps the
/// stopped worker attached and `sessions.play` does not detach it; only the UI
/// calls `nativeEndpoints.detach` first (ui/src/backend.ts). It is the same in
/// the released base `99a09a74e`. When this is fixed the first assertion fails:
/// delete the "refused" half and keep the "plays again" half.
#[test]
fn known_defect_play_after_stop_without_detach_is_refused() {
    let mut rig = Rig::new(standard_fake());
    let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    session.id = EntityId::new("a");
    session.name = "a".into();
    rig.plane.insert_session(session).unwrap();
    rig.fake.feed("mic-ok").set(0.5, 0.3);
    rig.play("a").expect("the first Play works");
    rig.call(
        "sessions.stop",
        json!({ "sessionId": "a", "idempotencyKey": "stop-1" }),
    )
    .expect("Stop works");
    let refused = rig
        .call(
            "sessions.play",
            json!({ "sessionId": "a", "idempotencyKey": "play-again" }),
        )
        .expect_err("Play after Stop is refused today");
    assert!(refused.contains("already attached"), "{refused}");
    // What the UI does makes it play again.
    rig.call("nativeEndpoints.detach", json!({ "sessionId": "a" }))
        .expect("detach works");
    rig.call(
        "sessions.play",
        json!({ "sessionId": "a", "idempotencyKey": "play-after-detach" }),
    )
    .expect("Play after a detach works");
}

/// A freshly dropped card is a common state: a healthy route plus one spare
/// input that nothing is connected to. Setup check must not report a Problem
/// that Play does not raise (the new `deviceNotChosen` and `inputFormat`
/// rules apply only to a node Play would bind).
#[test]
fn a_spare_input_that_is_not_connected_raises_no_problem_that_play_does_not() {
    let wide = || {
        let fake = standard_fake();
        fake.add(
            endpoint_info("mic-8ch", Capture, 8, 32, true, 48_000),
            "Interface",
        );
        fake.add(
            endpoint_info("mic-int", Capture, 2, 16, false, 44_100),
            "Headset",
        );
        fake
    };
    let spare = |endpoint: Option<&str>, channels: u8, tweak: fn(&mut Node)| {
        let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
        let mut node = device_node("spare", NodeKind::PhysicalInput, endpoint, channels);
        tweak(&mut node);
        session.nodes.push(node);
        session
    };
    let rows: Vec<(&str, Session)> = vec![
        ("spare input, no device", spare(None, 2, |_| {})),
        (
            "spare input, no device, off",
            spare(None, 2, |node| node.enabled = false),
        ),
        (
            "spare input, no device, bypassed",
            spare(None, 2, |node| node.bypass = true),
        ),
        ("spare 8-channel input", spare(Some("mic-8ch"), 2, |_| {})),
        ("spare 16-bit input", spare(Some("mic-int"), 2, |_| {})),
        (
            "spare input whose device is gone",
            spare(Some("mic-gone"), 2, |_| {}),
        ),
    ];
    for (name, session) in rows {
        let mut rig = Rig::new(wide());
        let verdict = rig.judge(session);
        println!(
            "{name:48} | agree={} | play={:?} | problems={:?}",
            verdict.agrees(),
            verdict.play,
            verdict.problems
        );
        assert!(
            verdict.agrees(),
            "{name}: Play and Setup check disagree: {verdict:?}"
        );
    }
}

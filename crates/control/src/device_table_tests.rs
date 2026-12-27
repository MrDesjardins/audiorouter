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
        "input unconnected, device missing",
        "F6: Play refuses \"Nothing is connected\"; Setup check is silent. WP4c plays it",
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
        if matches!(
            name,
            "bypassed input, device missing" | "bypassed output, device missing"
        ) {
            assert!(verdict.play.is_none(), "{name}: {:?}", verdict.play);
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

/// The worker that plays, whichever kind `choose_native_worker` gave the route.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Attached {
    Paths,
    Endpoint,
}

impl Rig {
    /// The kind of worker attached and playing, if any.
    pub(crate) fn attached(&self) -> Option<Attached> {
        if self.plane.native_multi_input_worker.is_some() {
            Some(Attached::Paths)
        } else if self.plane.native_endpoint_worker.is_some() {
            Some(Attached::Endpoint)
        } else {
            None
        }
    }

    /// One bounded service pass of the attached worker.
    pub(crate) fn pump_once(&mut self) -> Result<(), String> {
        match self.attached() {
            Some(Attached::Paths) => self
                .plane
                .native_multi_input_worker
                .as_ref()
                .unwrap()
                .pump_and_process_outputs(8)
                .map(|_| ())
                .map_err(|error| format!("{error:?}")),
            Some(Attached::Endpoint) => {
                let id = self.plane.native_endpoint_session.clone().unwrap();
                let generation = self.plane.runtimes.get(&id).map_or(0, |r| r.generation());
                self.plane
                    .pump_native_endpoint_worker_with_bound_taps(&id, generation, 8)
                    .map(|_| ())
                    .map_err(|error| format!("{error:?}"))
            }
            None => Err("no audio worker is attached".into()),
        }
    }

    /// `(output node id, endpoint id)` of the outputs the attached worker plays.
    pub(crate) fn worker_outputs(&self, session: &Session) -> Vec<(String, String)> {
        match self.attached() {
            Some(Attached::Paths) => {
                let worker = self.plane.native_multi_input_worker.as_ref().unwrap();
                worker
                    .output_node_ids()
                    .iter()
                    .filter_map(|id| output_endpoint(session, id.as_str()))
                    .collect()
            }
            Some(Attached::Endpoint) => crate::worker_choice::single_endpoint_devices(session)
                .and_then(|(_, render)| output_endpoint(session, render.id.as_str()))
                .into_iter()
                .collect(),
            None => Vec::new(),
        }
    }

    /// Pump the playing worker until the listener at `output` has had 12 more
    /// blocks, then read the peak of its latest block per channel.
    pub(crate) fn heard(&mut self, output: &str) -> [f32; 2] {
        self.heard_or_error(output).expect("the worker pumps")
    }

    /// [`Self::heard`], or what the worker said when it could not be pumped.
    pub(crate) fn heard_or_error(&mut self, output: &str) -> Result<[f32; 2], String> {
        let tap = self.fake.tap(output);
        let before = tap.blocks();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while tap.blocks() < before + 12 {
            self.pump_once()?;
            assert!(
                std::time::Instant::now() < deadline,
                "no audio reached {output}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok([tap.peak(0), tap.peak(1)])
    }

    pub(crate) fn play(&mut self, id: &str) -> Result<Value, String> {
        self.call(
            "sessions.play",
            json!({ "sessionId": id, "idempotencyKey": format!("play-{id}") }),
        )
    }
}

#[test]
fn an_unavailable_bypassed_output_does_not_interrupt_another_output() {
    let fake = standard_fake();
    fake.feed("mic-ok").set(0.4, 0.2);
    let mut rig = Rig::new(fake.clone());
    let mut session = mic_to_out(Some("mic-ok"), Some("disconnected"), 2, 2);
    session.nodes[1].bypass = true;
    session.nodes.push(device_node(
        "monitor",
        NodeKind::PhysicalOutput,
        Some("spk-ok"),
        2,
    ));
    session.edges.push(edge("mic", "monitor", 2, 2));
    rig.plane.insert_session(session).unwrap();
    rig.play("table").unwrap();
    let [left, right] = rig.heard("spk-ok");
    assert!((left - 0.4).abs() < 1e-4 && (right - 0.2).abs() < 1e-4);
    assert!(!fake.opened().iter().any(|id| id == "disconnected"));

    let edit = rig
        .call(
            "nodes.toggle",
            json!({
                "sessionId": "table", "node": "out", "target": "bypass",
                "idempotencyKey": "unbypass-disconnected-output"
            }),
        )
        .unwrap();
    assert_eq!(edit["activation"]["native"]["state"], "restartRequired");
    assert!(edit["activation"]["native"]["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("\"out\" is not connected")));
    let [left, right] = rig.heard("spk-ok");
    assert!((left - 0.4).abs() < 1e-4 && (right - 0.2).abs() < 1e-4);
}

#[test]
fn a_route_with_no_available_outputs_starts_and_pumps_silently() {
    for bypass in [false, true] {
        let mut rig = Rig::new(standard_fake());
        let mut session = mic_to_out(Some("mic-ok"), Some("disconnected"), 2, 2);
        session.nodes[1].enabled = bypass;
        session.nodes[1].bypass = bypass;
        rig.plane.insert_session(session).unwrap();
        rig.play("table").unwrap();
        for _ in 0..4 {
            rig.pump_once().unwrap();
        }
        assert_eq!(rig.fake.opened(), ["mic-ok"]);
    }
}

#[test]
fn enabling_the_only_input_opens_it_and_restarts_the_silent_route() {
    let fake = standard_fake();
    fake.feed("mic-ok").set(0.4, 0.2);
    let mut rig = Rig::new(fake.clone());
    let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    session.nodes[0].enabled = false;
    rig.plane.insert_session(session).unwrap();
    rig.play("table").unwrap();
    assert_eq!(rig.heard("spk-ok"), [0.0, 0.0]);
    assert_eq!(fake.opened(), ["spk-ok"]);

    let edit = rig
        .call(
            "nodes.toggle",
            json!({
                "sessionId": "table", "node": "mic", "target": "enabled",
                "idempotencyKey": "enable-silent-input"
            }),
        )
        .unwrap();
    assert_eq!(edit["activation"]["native"]["state"], "restarted", "{edit}");
    let [left, right] = rig.heard("spk-ok");
    assert!((left - 0.4).abs() < 1e-4 && (right - 0.2).abs() < 1e-4);
}

#[test]
fn a_bypassed_closed_application_can_play_silence() {
    let mut rig = Rig::new(standard_fake());
    let mut session = mic_to_out(None, Some("spk-ok"), 2, 2);
    let app = &mut session.nodes[0];
    app.kind = NodeKind::ApplicationCapture;
    app.bypass = true;
    app.parameters = serde_json::from_value(json!({
        "executable": "AudioRouterTestClosedApplication.exe", "processPolicy": "allVerifiedInstances",
        "executablePath": "C:\\AudioRouterTestClosedApplication.exe"
    })).unwrap();
    let verdict = rig.judge(session);
    assert!(verdict.agrees() && verdict.play.is_none(), "{verdict:?}");
    rig.play("table").unwrap();
    assert_eq!(rig.heard("spk-ok"), [0.0, 0.0]);
}

#[test]
fn an_unavailable_source_keeps_the_working_route_even_when_another_can_open() {
    let fake = standard_fake();
    fake.feed("mic-ok").set(0.4, 0.2);
    fake.add(endpoint_info("extra", Render, 2, 32, true, 48_000), "Extra");
    fake.add(
        endpoint_info("returning", Capture, 2, 32, true, 48_000),
        "Returning input",
    );
    fake.set_active("returning", false);
    let mut rig = Rig::new(fake.clone());
    let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    let mut app = device_node("app", NodeKind::PhysicalInput, None, 2);
    app.kind = NodeKind::ApplicationCapture;
    app.bypass = true;
    app.parameters = serde_json::from_value(json!({
        "executable": "AudioRouterTestClosedApplication.exe", "processPolicy": "allVerifiedInstances",
        "executablePath": "C:\\AudioRouterTestClosedApplication.exe"
    })).unwrap();
    let mut returning = device_node("returning", NodeKind::PhysicalInput, Some("returning"), 2);
    returning.bypass = true;
    session.nodes.push(returning);
    session.nodes.push(device_node(
        "out3",
        NodeKind::PhysicalOutput,
        Some("extra"),
        2,
    ));
    session.edges.push(edge("returning", "out3", 2, 2));
    session.nodes.push(app);
    session.nodes.push(device_node(
        "out2",
        NodeKind::PhysicalOutput,
        Some("extra"),
        2,
    ));
    session.edges.push(edge("app", "out2", 2, 2));
    rig.plane.insert_session(session).unwrap();
    rig.play("table").unwrap();
    let edit = rig.call("nodes.toggle", json!({
        "sessionId":"table", "node":"app", "target":"bypass", "idempotencyKey":"enable-closed-app"
    })).unwrap();
    assert_eq!(
        edit["activation"]["native"]["state"], "restartRequired",
        "{edit}"
    );
    assert!(
        edit["activation"]["native"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("is not running")),
        "{edit}"
    );
    let [left, right] = rig.heard("spk-ok");
    assert!((left - 0.4).abs() < 1e-4 && (right - 0.2).abs() < 1e-4);
    fake.set_active("returning", true);
    let edit = rig.call("nodes.toggle", json!({
        "sessionId":"table", "node":"returning", "target":"bypass", "idempotencyKey":"enable-returning-input"
    })).unwrap();
    assert_eq!(
        edit["activation"]["native"]["state"], "restartRequired",
        "{edit}"
    );
    assert!(!fake.opened().iter().any(|id| id == "returning"));
    let [left, right] = rig.heard("spk-ok");
    assert!((left - 0.4).abs() < 1e-4 && (right - 0.2).abs() < 1e-4);
}

#[test]
fn a_bypassed_output_does_not_hide_a_second_output_added_during_play() {
    let fake = standard_fake();
    fake.feed("mic-ok").set(0.4, 0.2);
    fake.add(endpoint_info("extra", Render, 2, 32, true, 48_000), "Extra");
    let mut rig = Rig::new(fake);
    let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    session.nodes.push(device_node(
        "out2",
        NodeKind::PhysicalOutput,
        Some("extra"),
        2,
    ));
    rig.plane.insert_session(session).unwrap();
    rig.play("table").unwrap();
    assert_eq!(rig.attached(), Some(Attached::Endpoint));
    rig.call(
        "nodes.toggle",
        json!({
            "sessionId":"table", "node":"out", "target":"bypass", "idempotencyKey":"bypass-out"
        }),
    )
    .unwrap();
    let edit = rig
        .call(
            "connections.add",
            json!({
                "sessionId":"table", "from":"mic", "to":"out2",
                "fromOutput":"out", "toInput":"in", "idempotencyKey":"second-output"
            }),
        )
        .unwrap();
    assert_eq!(edit["activation"]["native"]["state"], "restarted", "{edit}");
    assert_eq!(rig.attached(), Some(Attached::Paths));
    assert_eq!(rig.heard("spk-ok"), [0.0, 0.0]);
    let [left, right] = rig.heard("extra");
    assert!((left - 0.4).abs() < 1e-4 && (right - 0.2).abs() < 1e-4);
}

/// `(node id, endpoint id)` of a Physical Output node of `session`.
pub(crate) fn output_endpoint(session: &Session, id: &str) -> Option<(String, String)> {
    let node = session.nodes.iter().find(|node| node.id.as_str() == id)?;
    if node.kind != NodeKind::PhysicalOutput {
        return None;
    }
    let endpoint = node.parameters.get("endpointId")?.as_str()?;
    Some((id.to_owned(), endpoint.to_owned()))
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
    // A Recorder beside the output puts the route on the multi-path worker
    // (a plain chain would play on the endpoint worker, which keeps no such
    // state).
    playing
        .nodes
        .push(device_node("rec", NodeKind::Recorder, None, 2));
    playing.edges = vec![
        edge("mic", "gain", 2, 2),
        edge("gain", "out", 2, 2),
        edge("gain", "rec", 2, 2),
    ];
    playing.id = EntityId::new("a");
    playing.name = "a".into();
    rig.plane.insert_session(playing).unwrap();
    let mut other = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
    other
        .nodes
        .push(device_node("rec", NodeKind::Recorder, None, 2));
    other.edges.push(edge("mic", "rec", 2, 2));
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
    assert!(
        refused.contains("Another session is playing: \"a\""),
        "{refused}"
    );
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

/// A script, an MCP assistant or a Stream Deck presses Play after Stop with no
/// `nativeEndpoints.detach` between them: Play replaces the worker Stop left
/// attached. The released base `99a09a74e` refused with "already attached".
#[test]
fn play_works_again_after_stop_without_a_detach() {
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
    rig.call(
        "sessions.play",
        json!({ "sessionId": "a", "idempotencyKey": "play-again" }),
    )
    .expect("Play after Stop works");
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
        rig.play("table")
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

/// The endpoint worker plays a plain microphone-to-output route. Its formats
/// must be refused with the sentence the multi-path worker gives, naming the
/// card, not with the bridge's "audio frame size was invalid".
#[test]
fn the_endpoint_worker_refuses_a_bad_format_in_words_naming_the_card() {
    let bad_inputs: [(&str, u16, u16, bool); 4] = [
        ("16-bit", 2, 16, false),
        ("24-bit", 2, 24, false),
        ("6 channels", 6, 32, true),
        ("8 channels", 8, 32, true),
    ];
    for (name, channels, bits, float) in bad_inputs {
        let fake = standard_fake();
        fake.add(
            endpoint_info("mic-bad", Capture, channels, bits, float, 48_000),
            "Card",
        );
        let mut rig = Rig::new(fake);
        let session = mic_to_out(Some("mic-bad"), Some("spk-ok"), 2, 2);
        rig.plane.insert_session(session).unwrap();
        let play = rig.play("table").expect_err(name);
        assert_eq!(rig.attached(), None, "{name}: a worker stayed attached");
        assert!(
            play.starts_with("mic cannot use its device:") && !play.contains("frame size"),
            "{name}: {play}"
        );
        let raw = rig
            .call(
                "nativeEndpoints.prepare",
                json!({ "sessionId": "table", "captureEndpointId": "mic-bad", "renderEndpointId": "spk-ok" }),
            )
            .expect_err(name);
        assert!(
            raw.starts_with("the input cannot use its device:") && !raw.contains("frame size"),
            "{name}: {raw}"
        );
    }
    let bad_outputs: [(&str, u16, u16, bool); 3] = [
        ("integer", 2, 16, false),
        ("mono", 1, 32, true),
        ("33 channels", 33, 32, true),
    ];
    for (name, channels, bits, float) in bad_outputs {
        let fake = standard_fake();
        fake.add(
            endpoint_info("spk-bad", Render, channels, bits, float, 48_000),
            "Card",
        );
        let mut rig = Rig::new(fake);
        let session = mic_to_out(Some("mic-ok"), Some("spk-bad"), 2, 2);
        rig.plane.insert_session(session).unwrap();
        let play = rig.play("table").expect_err(name);
        assert_eq!(rig.attached(), None, "{name}: a worker stayed attached");
        assert!(
            play.starts_with("out cannot play to its device:") && !play.contains("frame size"),
            "{name}: {play}"
        );
        let raw = rig
            .call(
                "nativeEndpoints.prepare",
                json!({ "sessionId": "table", "captureEndpointId": "mic-ok", "renderEndpointId": "spk-bad" }),
            )
            .expect_err(name);
        assert!(
            raw.starts_with("the output cannot play to its device:") && !raw.contains("frame size"),
            "{name}: {raw}"
        );
    }
}

/// Mono and stereo devices behind the cards a user really builds sound right,
/// whichever worker plays them, with the feed at 0.5 left and 0.3 right:
///
/// * a mono device behind stereo cards: the one channel on both ears (0.5);
/// * a stereo device behind stereo cards: each ear its own (0.5, 0.3), endpoint worker;
/// * a mono microphone card (one channel) on a stereo device: the average of
///   the pair on both ears (0.4), multi-path worker (the connection widens);
/// * a mono microphone card on a mono device: 0.5 on both ears.
#[test]
fn mono_and_stereo_devices_play_at_the_right_level_on_the_worker_each_route_gets() {
    // (row, device channels, mic card channels, worker, expected peaks)
    let rows: [(&str, u16, u8, Attached, [f32; 2]); 4] = [
        (
            "mono device, stereo cards",
            1,
            2,
            Attached::Endpoint,
            [0.5, 0.5],
        ),
        (
            "stereo device, stereo cards",
            2,
            2,
            Attached::Endpoint,
            [0.5, 0.3],
        ),
        (
            "stereo device, mono mic card",
            2,
            1,
            Attached::Paths,
            [0.4, 0.4],
        ),
        (
            "mono device, mono mic card",
            1,
            1,
            Attached::Paths,
            [0.5, 0.5],
        ),
    ];
    for (name, device_channels, card_channels, worker, expected) in rows {
        let fake = standard_fake();
        fake.add(
            endpoint_info("mic-x", Capture, device_channels, 32, true, 48_000),
            "Mic",
        );
        let mut rig = Rig::new(fake.clone());
        let session = mic_to_out(Some("mic-x"), Some("spk-ok"), card_channels, 2);
        rig.plane.insert_session(session).unwrap();
        fake.feed("mic-x").set(0.5, 0.3);
        rig.play("table").unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(rig.attached(), Some(worker), "{name}: the worker");
        let heard = rig.heard("spk-ok");
        assert!(
            (heard[0] - expected[0]).abs() < 2e-3 && (heard[1] - expected[1]).abs() < 2e-3,
            "{name}: heard {heard:?}, expected {expected:?}"
        );
    }
}

/// What a listener should hear for a signal that passes cards of the given
/// widths: a mono signal is copied to both ears, a stereo one folded as
/// 0.5 left + 0.5 right, and nothing else changes the level.
fn reference_levels(device_in: usize, cards: &[usize], device_out: usize) -> [f32; 2] {
    fn convert(signal: &[f32], width: usize) -> Vec<f32> {
        match (signal.len(), width) {
            (from, to) if from == to => signal.to_vec(),
            (1, to) => vec![signal[0]; to],
            (from, 1) => vec![signal.iter().sum::<f32>() / from as f32],
            _ => unreachable!("only 1 and 2 channels are modelled"),
        }
    }
    let fed = [0.5_f32, 0.3];
    let mut signal = fed[..device_in].to_vec();
    for width in cards {
        signal = convert(&signal, *width);
    }
    let signal = convert(&signal, device_out);
    [signal[0], signal.get(1).copied().unwrap_or(0.0)]
}

/// Every mix of one- and two-channel cards (microphone, tool, output) on mono
/// and stereo microphones, played through `sessions.play` on the fake devices:
/// whichever worker the route gets, it is heard on both ears at the level the
/// card widths imply (a mono signal copied, a stereo one folded as
/// 0.5 left + 0.5 right). Before the output cards were widened, every mono
/// output card was silent on the endpoint worker and refused or failing on the
/// multi-path worker.
///
/// An output DEVICE with one channel is not played at all (Windows shared mode
/// gives AudioRouter float devices with 2 to 32 channels); the row at the end
/// checks the refusal names the card.
#[test]
fn every_mix_of_mono_and_stereo_cards_is_heard_on_both_ears_on_both_workers() {
    let mut wrong = Vec::new();
    let mut workers = std::collections::BTreeSet::new();
    for device_in in [1_u16, 2] {
        for card_in in [1_u8, 2] {
            for tool in [1_u8, 2] {
                for card_out in [1_u8, 2] {
                    let name = format!(
                        "mic device {device_in} ch, mic card {card_in}, tool {tool}, output card {card_out}"
                    );
                    let fake = standard_fake();
                    fake.add(
                        endpoint_info("mic-x", Capture, device_in, 32, true, 48_000),
                        "Mic",
                    );
                    let mut rig = Rig::new(fake.clone());
                    let mut session = mic_to_out(Some("mic-x"), Some("spk-ok"), card_in, card_out);
                    session
                        .nodes
                        .push(device_node("gain", NodeKind::Gain, None, tool));
                    session.edges = vec![
                        edge("mic", "gain", card_in, tool),
                        edge("gain", "out", tool, card_out),
                    ];
                    rig.plane.insert_session(session).unwrap();
                    fake.feed("mic-x").set(0.5, 0.3);
                    if let Err(error) = rig.play("table") {
                        wrong.push(format!("{name}: refused: {error}"));
                        continue;
                    }
                    let worker = rig.attached();
                    workers.insert(format!("{worker:?}"));
                    let want = reference_levels(
                        usize::from(device_in),
                        &[
                            usize::from(card_in),
                            usize::from(tool),
                            usize::from(card_out),
                        ],
                        2,
                    );
                    match rig.heard_or_error("spk-ok") {
                        Err(error) => wrong.push(format!("{name}: {worker:?}: {error}")),
                        Ok(heard) => {
                            if (heard[0] - want[0]).abs() > 2e-3
                                || (heard[1] - want[1]).abs() > 2e-3
                            {
                                wrong.push(format!(
                                    "{name}: {worker:?}: heard {heard:?}, expected {want:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of 16 rows wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(
        workers.len(),
        2,
        "the rows should reach both workers, reached {workers:?}"
    );

    // An output device with one channel is refused in words that name the card.
    let fake = standard_fake();
    fake.add(
        endpoint_info("spk-mono", Render, 1, 32, true, 48_000),
        "Mono speaker",
    );
    let mut rig = Rig::new(fake);
    rig.plane
        .insert_session(mic_to_out(Some("mic-ok"), Some("spk-mono"), 2, 2))
        .unwrap();
    let refusal = rig.play("table").unwrap_err();
    assert!(
        refusal.contains("1 channel") && !refusal.contains("frame size"),
        "{refusal}"
    );
}

/// A hub in the route (a Mixer) and a tap beside the output (a Recorder) with
/// one-channel cards, through `sessions.play`. A route of mono cards with a
/// Mixer cannot be widened for the endpoint worker, so it goes to the
/// multi-path worker (`MonoBesideMixerSwitchOrPlugin`); a mono Recorder beside
/// the output used to be refused with "tap-only output branches must be stereo".
#[test]
fn mono_cards_beside_a_mixer_or_a_recorder_are_heard_on_both_ears() {
    let mut wrong = Vec::new();
    for hub in [1_u8, 2] {
        for card_in in [1_u8, 2] {
            for card_out in [1_u8, 2] {
                let name = format!("mixer {hub}: mic card {card_in}, output card {card_out}");
                let fake = standard_fake();
                let mut rig = Rig::new(fake.clone());
                let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), card_in, card_out);
                session
                    .nodes
                    .push(device_node("hub", NodeKind::Mixer, None, hub));
                session.edges = vec![
                    edge("mic", "hub", card_in, hub),
                    edge("hub", "out", hub, card_out),
                ];
                rig.plane.insert_session(session).unwrap();
                fake.feed("mic-ok").set(0.5, 0.3);
                if let Err(error) = rig.play("table") {
                    wrong.push(format!("{name}: refused: {error}"));
                    continue;
                }
                let want = reference_levels(
                    2,
                    &[
                        usize::from(card_in),
                        usize::from(hub),
                        usize::from(card_out),
                    ],
                    2,
                );
                match rig.heard_or_error("spk-ok") {
                    Err(error) => wrong.push(format!("{name}: {error}")),
                    Ok(heard) => {
                        if (heard[0] - want[0]).abs() > 2e-3 || (heard[1] - want[1]).abs() > 2e-3 {
                            wrong.push(format!("{name}: heard {heard:?}, expected {want:?}"));
                        }
                    }
                }
            }
        }
    }
    for card_in in [1_u8, 2] {
        for recorder in [1_u8, 2] {
            let name = format!("mic card {card_in}, recorder beside the output {recorder}");
            let fake = standard_fake();
            let mut rig = Rig::new(fake.clone());
            let mut session = mic_to_out(Some("mic-ok"), Some("spk-ok"), card_in, 2);
            session
                .nodes
                .push(device_node("rec", NodeKind::Recorder, None, recorder));
            session.edges.push(edge("mic", "rec", card_in, recorder));
            rig.plane.insert_session(session).unwrap();
            fake.feed("mic-ok").set(0.5, 0.3);
            if let Err(error) = rig.play("table") {
                wrong.push(format!("{name}: refused: {error}"));
                continue;
            }
            let want = reference_levels(2, &[usize::from(card_in), 2], 2);
            match rig.heard_or_error("spk-ok") {
                Err(error) => wrong.push(format!("{name}: {error}")),
                Ok(heard) => {
                    if (heard[0] - want[0]).abs() > 2e-3 || (heard[1] - want[1]).abs() > 2e-3 {
                        wrong.push(format!("{name}: heard {heard:?}, expected {want:?}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// An unsaved edit is previewed on the endpoint worker only. A mono chain of
/// plain tools is widened for it and is heard on both ears; a mono chain with a
/// Mixer is not prepared at all (the caller is told to save it), never played
/// silent.
#[test]
fn a_preview_of_an_unsaved_mono_chain_plays_or_is_not_prepared_never_silent() {
    for hub in [false, true] {
        let fake = standard_fake();
        let mut rig = Rig::new(fake.clone());
        let saved = mic_to_out(Some("mic-ok"), Some("spk-ok"), 2, 2);
        rig.plane.insert_session(saved.clone()).unwrap();
        let mut candidate = mic_to_out(Some("mic-ok"), Some("spk-ok"), 1, 1);
        candidate.revision = saved.revision;
        let kind = if hub { NodeKind::Mixer } else { NodeKind::Gain };
        candidate.nodes.push(device_node("tool", kind, None, 1));
        candidate.edges = vec![edge("mic", "tool", 1, 1), edge("tool", "out", 1, 1)];
        fake.feed("mic-ok").set(0.5, 0.3);
        let started = rig
            .call(
                "nativePaths.prepare",
                json!({ "sessionId": "table", "candidate": candidate }),
            )
            .unwrap_or_else(|error| panic!("mixer {hub}: prepare failed: {error}"));
        if hub {
            assert_eq!(started["state"], "not-prepared", "{started}");
            assert_eq!(started["prepared"], false, "{started}");
        } else {
            rig.call(
                "sessions.start",
                json!({ "sessionId": "table", "candidate": candidate, "idempotencyKey": "preview" }),
            )
            .unwrap_or_else(|error| panic!("the preview did not start: {error} ({started})"));
            let heard = rig.heard("spk-ok");
            let want = reference_levels(2, &[1, 1, 1], 2);
            assert!(
                (heard[0] - want[0]).abs() < 2e-3 && (heard[1] - want[1]).abs() < 2e-3,
                "a mono preview is silent or off: heard {heard:?}, expected {want:?} ({started})"
            );
        }
    }
}

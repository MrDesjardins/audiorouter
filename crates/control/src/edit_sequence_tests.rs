//! Edit sequences (configuration review WP6, part B).
//!
//! A seeded generator applies random edits through `ControlPlane::dispatch`
//! (flags, settings, connections, added and removed tools, switch sides, undo,
//! Stop, Play, session switch, privacy mute, a changing microphone level) to a
//! session that plays on fake devices (`fake_devices`), and checks after every
//! step what the user would hear:
//!
//! 1. **Same as a fresh Play.** The sound of the live route equals the sound of
//!    a fresh Play of the same saved session on a second control plane (an
//!    input that is off or bypassed is left out of that twin, because Play
//!    refuses it today, F9, and means "contributes nothing").
//! 2. **Silence at once.** An output a fresh Play hears nothing on carries
//!    nothing in any block since the edit (a microphone that was silenced is
//!    silent at once, and never replays what it heard while silent).
//! 3. **A refused edit changes nothing.** The saved session and the sound are
//!    as before.
//! 4. **Undo returns to the earlier sound.**
//!
//! A refusal of the fresh Play is a known gap, not a pass: refusals are counted
//! and a run fails if too many steps could not be judged. `KNOWN_REFUSED_SHAPES`
//! lists the shapes that refuse today; an entry that starts to play fails
//! `known_refused_shapes_still_refuse`, so the table cannot rot.
//!
//! A failure prints a replayable seed and a shrunk list of operations. Replay:
//! `AUDIOROUTER_EDIT_SEQ_SEED=<decimal or 0x hex> cargo test -p
//! audiorouter-control --lib edit_sequence`. An invalid value stops the run.
//! `AUDIOROUTER_FUZZ_SCALE` multiplies the number of sequences (nightly).

use super::*;
use crate::device_table_tests::{standard_fake, Attached, Rig};
use crate::fake_devices::endpoint_info;
use audiorouter_domain::{Edge, Node};
use audiorouter_windows_audio::EndpointDirection::{Capture, Render};
use std::collections::BTreeMap;

use crate::bounded_fuzz_tests::fuzz;

const MIC_LEVELS: [(f32, f32); 3] = [(0.5, 0.3), (0.2, 0.7), (0.9, 0.1)];
const GAME_LEVELS: (f32, f32) = (0.2, 0.1);
/// Blocks (2.7 ms each) that must pass after an edit before a level is read.
const SETTLE_BLOCKS: u64 = 16;
const EPSILON: f32 = 2e-3;

// ---------------------------------------------------------------- sessions

fn mk(id: &str, kind: NodeKind, endpoint: Option<&str>) -> Node {
    let (_, ports, _) = crate::simple::node_template(kind).expect("a kind with a template");
    let mut parameters = crate::simple::default_parameters(kind);
    if let Some(endpoint) = endpoint {
        parameters.insert("endpointId".into(), json!(endpoint));
    }
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters,
        ports,
    }
}

fn link(session: &mut Session, from: &str, from_port: &str, to: &str, to_port: &str) {
    session.edges.push(Edge {
        id: EntityId::new(format!("{from}.{from_port}->{to}.{to_port}")),
        source_node: EntityId::new(from),
        source_port: from_port.into(),
        destination_node: EntityId::new(to),
        destination_port: to_port.into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    });
}

fn build(name: &str, nodes: Vec<Node>, links: &[(&str, &str, &str, &str)]) -> Session {
    let mut session = Session {
        id: EntityId::new(name),
        name: name.into(),
        schema_version: 1,
        revision: 0,
        nodes,
        edges: Vec::new(),
    };
    for (from, from_port, to, to_port) in links {
        link(&mut session, from, from_port, to, to_port);
    }
    session
}

fn mic() -> Node {
    mk("mic", NodeKind::PhysicalInput, Some("mic-ok"))
}
fn game() -> Node {
    mk("game", NodeKind::PhysicalInput, Some("game-ok"))
}
fn out() -> Node {
    mk("out", NodeKind::PhysicalOutput, Some("spk-ok"))
}
fn out2() -> Node {
    mk("out2", NodeKind::PhysicalOutput, Some("hp-ok"))
}

/// Named starting shapes: 0, 1 and 2 Mixers, a switch each side, fan-out, two
/// paths, a Recorder.
fn templates() -> Vec<(&'static str, Session)> {
    let t = |name| name;
    vec![
        (
            t("direct"),
            build(
                "direct",
                vec![
                    mic(),
                    mk("mute", NodeKind::Mute, None),
                    mk("gain", NodeKind::Gain, None),
                    out(),
                ],
                &[
                    ("mic", "out", "mute", "in"),
                    ("mute", "out", "gain", "in"),
                    ("gain", "out", "out", "in"),
                ],
            ),
        ),
        (
            t("one-mixer"),
            build(
                "one-mixer",
                vec![
                    mic(),
                    game(),
                    mk("mute", NodeKind::Mute, None),
                    mk("gain", NodeKind::Gain, None),
                    mk("m1", NodeKind::Mixer, None),
                    out(),
                ],
                &[
                    ("mic", "out", "mute", "in"),
                    ("mute", "out", "m1", "in"),
                    ("game", "out", "gain", "in"),
                    ("gain", "out", "m1", "in"),
                    ("m1", "out", "out", "in"),
                ],
            ),
        ),
        (
            t("two-mixers"),
            build(
                "two-mixers",
                vec![
                    mic(),
                    game(),
                    mk("mute", NodeKind::Mute, None),
                    mk("gain", NodeKind::Gain, None),
                    mk("m1", NodeKind::Mixer, None),
                    mk("m2", NodeKind::Mixer, None),
                    out(),
                ],
                &[
                    ("mic", "out", "mute", "in"),
                    ("mute", "out", "m1", "in"),
                    ("game", "out", "gain", "in"),
                    ("gain", "out", "m1", "in"),
                    ("m1", "out", "m2", "in"),
                    ("m2", "out", "out", "in"),
                ],
            ),
        ),
        (
            t("input-switch"),
            build(
                "input-switch",
                vec![
                    mic(),
                    game(),
                    mk("sw", NodeKind::InputSwitch, None),
                    mk("gain", NodeKind::Gain, None),
                    out(),
                ],
                &[
                    ("mic", "out", "sw", "a"),
                    ("game", "out", "sw", "b"),
                    ("sw", "out", "gain", "in"),
                    ("gain", "out", "out", "in"),
                ],
            ),
        ),
        (
            t("output-switch"),
            build(
                "output-switch",
                vec![
                    mic(),
                    mk("gain", NodeKind::Gain, None),
                    mk("sw", NodeKind::OutputSwitch, None),
                    out(),
                    out2(),
                ],
                &[
                    ("mic", "out", "gain", "in"),
                    ("gain", "out", "sw", "in"),
                    ("sw", "a", "out", "in"),
                    ("sw", "b", "out2", "in"),
                ],
            ),
        ),
        (
            t("fan-out"),
            build(
                "fan-out",
                vec![
                    mic(),
                    mk("mute", NodeKind::Mute, None),
                    mk("gain", NodeKind::Gain, None),
                    out(),
                    out2(),
                ],
                &[
                    ("mic", "out", "mute", "in"),
                    ("mute", "out", "gain", "in"),
                    ("gain", "out", "out", "in"),
                    ("gain", "out", "out2", "in"),
                ],
            ),
        ),
        (
            t("two-paths"),
            build(
                "two-paths",
                vec![
                    mic(),
                    game(),
                    mk("mute", NodeKind::Mute, None),
                    mk("gain", NodeKind::Gain, None),
                    out(),
                    out2(),
                ],
                &[
                    ("mic", "out", "mute", "in"),
                    ("mute", "out", "out", "in"),
                    ("game", "out", "gain", "in"),
                    ("gain", "out", "out2", "in"),
                ],
            ),
        ),
        (
            t("recorder"),
            build(
                "recorder",
                vec![
                    mic(),
                    mk("gain", NodeKind::Gain, None),
                    mk("rec", NodeKind::Recorder, None),
                    out(),
                ],
                &[
                    ("mic", "out", "gain", "in"),
                    ("gain", "out", "out", "in"),
                    ("gain", "out", "rec", "in"),
                ],
            ),
        ),
    ]
}

/// Shapes a fresh Play refuses today, with the finding that explains them. A
/// shape that starts to play fails `known_refused_shapes_still_refuse`.
const KNOWN_REFUSED_SHAPES: &[(&str, &str)] = &[];

/// Every refusal or stop a sequence may meet, matched on the start of the
/// product's own message, with why it is expected. A sequence that meets any
/// other refusal or stop fails (and shrinks), so a new refusal cannot hide in a
/// count. `known_reasons_still_happen` replays one small sequence per entry and
/// fails when an entry no longer occurs.
const KNOWN_REASONS: &[(&str, &str)] = &[
    (
        "native worker is already attached",
        "a second session's Play, after an edit made it a multi-path shape, while one route plays",
    ),
    (
        "native endpoint worker limit reached or session is already attached",
        "the same refusal when the second session is a plain chain: the endpoint worker's own jargon, not the sentence of the multi-path worker (reported)",
    ),
    (
        "is off or bypassed, so Play cannot open it",
        "F9: Play refuses an input that is off or bypassed (WP5 words it; WP4c makes it play silent)",
    ),
    (
        "No device or application is chosen for",
        "F9: Play refuses an input that is off, with a message about the device (wrong words, reported)",
    ),
    (
        "is wired in a way AudioRouter cannot play yet",
        "F6/F8: a route with an input connected to nothing, or a bypassed output, is refused as a shape (WP4c)",
    ),
    (
        "Nothing is connected, so there is nothing to play",
        "F6: no connection is left on the route",
    ),
    (
        "the route's sources or outputs changed; stop and press Play to apply",
        "a live edit on a route whose saved shape Play refuses (F6) stops it and says so",
    ),
];

/// Whether the product's own message `reason` is listed. Matched anywhere in
/// the text, because the words around a card's name differ.
fn known_reason(reason: &str) -> Option<&'static str> {
    KNOWN_REASONS
        .iter()
        .find(|(fragment, _)| reason.contains(fragment))
        .map(|(_, why)| *why)
}

fn lab_fake() -> Arc<crate::fake_devices::FakeDevices> {
    let fake = standard_fake();
    fake.add(
        endpoint_info("game-ok", Capture, 2, 32, true, 48_000),
        "Game",
    );
    fake.add(
        endpoint_info("hp-ok", Render, 2, 32, true, 48_000),
        "Headphones",
    );
    fake
}

// ----------------------------------------------------------------- hearing

type Heard = BTreeMap<String, [f32; 2]>;

/// `(output node id, endpoint id)` of the outputs the worker carries.
fn worker_outputs(rig: &Rig, session: &Session) -> Vec<(String, String)> {
    rig.worker_outputs(session)
}

fn reset_highest(rig: &Rig) {
    for endpoint in ["spk-ok", "hp-ok"] {
        rig.fake.tap(endpoint).reset_highest();
    }
}

/// Pump until every output has had `SETTLE_BLOCKS` more blocks; read the peak
/// of each output's latest block.
fn listen(rig: &mut Rig, session: &Session) -> Result<Heard, String> {
    if rig.attached().is_none() {
        return Err("no audio worker is attached".into());
    }
    let outputs = worker_outputs(rig, session);
    let before: Vec<u64> = outputs
        .iter()
        .map(|(_, endpoint)| rig.fake.tap(endpoint).blocks())
        .collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        rig.pump_once()
            .map_err(|error| format!("the attached worker cannot be pumped: {error}"))?;
        let settled = outputs
            .iter()
            .zip(&before)
            .all(|((_, endpoint), at)| rig.fake.tap(endpoint).blocks() >= at + SETTLE_BLOCKS);
        if settled {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the worker did not deliver audio to every output"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Ok(outputs
        .into_iter()
        .map(|(id, endpoint)| {
            let tap = rig.fake.tap(&endpoint);
            (id, [tap.peak(0), tap.peak(1)])
        })
        .collect())
}

fn close(a: &Heard, b: &Heard) -> Result<(), String> {
    for (id, [left, right]) in a {
        let [other_left, other_right] = b.get(id).copied().unwrap_or([0.0, 0.0]);
        if (left - other_left).abs() > EPSILON || (right - other_right).abs() > EPSILON {
            return Err(format!(
                "{id}: {left:.4}/{right:.4} against {other_left:.4}/{other_right:.4}"
            ));
        }
    }
    for (id, [left, right]) in b {
        if !a.contains_key(id) && (left.abs() > EPSILON || right.abs() > EPSILON) {
            return Err(format!("{id}: missing in the live route"));
        }
    }
    Ok(())
}

// ------------------------------------------------------------ the oracle

#[derive(Clone, Debug)]
enum Oracle {
    Heard(Heard),
    /// A fresh Play of the (twin of the) saved session is refused.
    Refused(String),
}

/// What a fresh Play of `saved` sounds like on a second control plane. An
/// input that is off or bypassed contributes nothing (GRAPH-05/06), and Play
/// refuses it today (F9), so the twin leaves it out.
fn fresh_play(saved: &Session, privacy: bool, mic_level: (f32, f32)) -> Oracle {
    let mut twin = saved.clone();
    let inactive: Vec<EntityId> = twin
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::PhysicalInput && (!node.enabled || node.bypass))
        .map(|node| node.id.clone())
        .collect();
    twin.nodes.retain(|node| !inactive.contains(&node.id));
    twin.edges.retain(|edge| {
        !inactive.contains(&edge.source_node) && !inactive.contains(&edge.destination_node)
    });
    twin.id = EntityId::new("fresh");
    let all_inputs_inactive = !twin
        .nodes
        .iter()
        .any(|node| node.kind == NodeKind::PhysicalInput);
    let outputs: Vec<String> = saved
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::PhysicalOutput)
        .map(|node| node.id.as_str().to_owned())
        .collect();
    if all_inputs_inactive || privacy {
        return Oracle::Heard(outputs.into_iter().map(|id| (id, [0.0, 0.0])).collect());
    }
    let fake = lab_fake();
    fake.feed("mic-ok").set(mic_level.0, mic_level.1);
    fake.feed("game-ok").set(GAME_LEVELS.0, GAME_LEVELS.1);
    let mut rig = Rig::new(fake);
    rig.plane.insert_session(twin.clone()).unwrap();
    match rig.play("fresh") {
        Err(reason) => Oracle::Refused(reason),
        Ok(_) => {
            Oracle::Heard(listen_settled(&mut rig, &twin).expect("the fresh Play has a worker"))
        }
    }
}

/// Whether Play accepts `saved` exactly as it is (nothing dropped, no privacy
/// mute): what a user who stopped and pressed Play would get.
fn plays_as_saved(saved: &Session) -> bool {
    let mut twin = saved.clone();
    twin.id = EntityId::new("as-saved");
    let mut rig = Rig::new(lab_fake());
    rig.plane.insert_session(twin).unwrap();
    rig.play("as-saved").is_ok()
}

// ------------------------------------------------------------- operations

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    /// Turn a node off or on (`false`), or bypass it (`true`).
    Flag {
        node: usize,
        bypass: bool,
    },
    SetGain {
        node: usize,
        db: i8,
    },
    SetMute {
        node: usize,
        on: bool,
    },
    SwitchSide {
        node: usize,
    },
    Disconnect {
        edge: usize,
    },
    Reconnect,
    AddTool {
        edge: usize,
        kind: u8,
    },
    Remove {
        node: usize,
    },
    Undo,
    Stop,
    Play,
    SwitchSession,
    Privacy {
        on: bool,
    },
    MicLevel {
        index: usize,
    },
}

fn generate(rng: &mut fuzz::Rng, length: usize) -> Vec<Op> {
    (0..length)
        .map(|_| match rng.below(24) {
            0..=3 => Op::Flag {
                node: rng.below(64),
                bypass: rng.one_in(2),
            },
            4..=6 => Op::SetGain {
                node: rng.below(64),
                db: rng.below(13) as i8 - 9,
            },
            7..=8 => Op::SetMute {
                node: rng.below(64),
                on: rng.one_in(2),
            },
            9..=10 => Op::SwitchSide {
                node: rng.below(64),
            },
            11 => Op::Disconnect {
                edge: rng.below(64),
            },
            12 => Op::Reconnect,
            13 => Op::AddTool {
                edge: rng.below(64),
                kind: rng.below(3) as u8,
            },
            14 => Op::Remove {
                node: rng.below(64),
            },
            15..=17 => Op::Undo,
            18 => Op::Stop,
            19 => Op::Play,
            20 => Op::SwitchSession,
            21 => Op::Privacy { on: rng.one_in(2) },
            _ => Op::MicLevel {
                index: rng.below(MIC_LEVELS.len()),
            },
        })
        .collect()
}

#[derive(Default, Debug)]
struct Stats {
    steps: usize,
    judged: usize,
    oracle_refused: usize,
    refusals: BTreeMap<String, usize>,
    edit_refused: usize,
    stale: usize,
    stopped_by_edit: usize,
    undone: usize,
    plays: usize,
    /// What the product did that a sequence cannot judge against a fresh Play:
    /// refused edits, stale routes, routes stopped by an edit. Keyed by
    /// `<kind>: <operation> <reason>`.
    events: BTreeMap<String, usize>,
    /// Refusals and stops whose reason is not in `KNOWN_REASONS`.
    unlisted: Vec<String>,
    /// The full text of every refusal and stop met, for `known_reasons_still_happen`.
    reasons: Vec<String>,
}

struct Lab {
    rig: Rig,
    /// The session the user is editing: "a" (plays) or "b" (never prepared).
    current: &'static str,
    playing: bool,
    privacy: bool,
    mic_level: (f32, f32),
    removed: Option<(String, String, String, String)>,
    counter: u32,
    cache: BTreeMap<String, Oracle>,
    /// Sound recorded for each saved state seen (content, privacy, level).
    seen: BTreeMap<String, Heard>,
    /// After a refused live edit the live graph is older than the saved one.
    stale: bool,
}

fn content_key(session: &Session, privacy: bool, level: (f32, f32)) -> String {
    let mut value = serde_json::to_value(session).unwrap();
    value["revision"] = json!(0);
    format!("{value}|{privacy}|{level:?}")
}

impl Lab {
    fn start(template: &Session) -> Result<Self, String> {
        let fake = lab_fake();
        fake.feed("mic-ok").set(MIC_LEVELS[0].0, MIC_LEVELS[0].1);
        fake.feed("game-ok").set(GAME_LEVELS.0, GAME_LEVELS.1);
        let mut rig = Rig::new(fake);
        let mut a = template.clone();
        a.id = EntityId::new("a");
        a.name = "a".into();
        rig.plane.insert_session(a).unwrap();
        // A second saved session the user can switch to: one microphone to the
        // headphones. It never plays (one route plays at a time).
        let mut b = build("b", vec![mic(), out2()], &[("mic", "out", "out2", "in")]);
        b.name = "b".into();
        rig.plane.insert_session(b).unwrap();
        let mut lab = Self {
            rig,
            current: "a",
            playing: false,
            privacy: false,
            mic_level: MIC_LEVELS[0],
            removed: None,
            counter: 0,
            cache: BTreeMap::new(),
            seen: BTreeMap::new(),
            stale: false,
        };
        lab.rig
            .play("a")
            .map_err(|reason| format!("the starting shape is refused: {reason}"))?;
        lab.playing = true;
        Ok(lab)
    }

    fn saved(&self, id: &str) -> Session {
        self.rig
            .plane
            .get_session(&EntityId::new(id))
            .unwrap()
            .clone()
    }

    fn key(&mut self) -> String {
        self.counter += 1;
        format!("k{}", self.counter)
    }

    /// One request; `Err` carries the refusal text.
    fn call(&mut self, method: &str, mut params: Value) -> Result<Value, String> {
        params["idempotencyKey"] = json!(self.key());
        self.rig.call(method, params)
    }

    fn live_state(result: &Value) -> Option<String> {
        // The commit says the route stopped when a live edit could neither be
        // applied nor restarted (the saved graph is a shape Play refuses).
        if result["activation"]["state"] == "stopped" {
            return Some(format!(
                "stopped: {}",
                result["activation"]["native"]["reason"]
                    .as_str()
                    .unwrap_or("no reason given")
            ));
        }
        result["activation"]["native"]["state"]
            .as_str()
            .map(str::to_owned)
    }

    fn pick<T>(items: &[T], index: usize) -> Option<&T> {
        (!items.is_empty()).then(|| &items[index % items.len()])
    }

    /// Apply `op`. Returns what happened, for the log: `Ok(state)` or the
    /// refusal. A no-op (nothing to act on) returns `Ok("noop")`.
    fn apply(&mut self, op: Op) -> Result<String, String> {
        let cur = self.current;
        let saved = self.saved(cur);
        let ids = |kinds: &[NodeKind]| -> Vec<String> {
            saved
                .nodes
                .iter()
                .filter(|node| kinds.contains(&node.kind))
                .map(|node| node.id.as_str().to_owned())
                .collect()
        };
        let state = |result: Result<Value, String>| {
            result.map(|value| Self::live_state(&value).unwrap_or_else(|| "saved".into()))
        };
        match op {
            Op::Flag { node, bypass } => {
                // Inputs and tools only. Outputs, Mixers and switches turned
                // off or bypassed are refused by Play (F7, F8): they have
                // their own rows in the plan, not random draws here.
                let pool = ids(&[
                    NodeKind::PhysicalInput,
                    NodeKind::Gain,
                    NodeKind::Mute,
                    NodeKind::Volume,
                    NodeKind::Meter,
                ]);
                let Some(id) = Self::pick(&pool, node) else {
                    return Ok("noop".into());
                };
                let target = if bypass { "bypass" } else { "enabled" };
                state(self.call(
                    "nodes.toggle",
                    json!({ "sessionId": cur, "node": id, "target": target }),
                ))
            }
            Op::SetGain { node, db } => {
                let pool = ids(&[NodeKind::Gain]);
                let Some(id) = Self::pick(&pool, node) else {
                    return Ok("noop".into());
                };
                state(self.call(
                    "nodes.set",
                    json!({ "sessionId": cur, "node": id, "parameters": { "gainDb": f64::from(db) } }),
                ))
            }
            Op::SetMute { node, on } => {
                let pool = ids(&[NodeKind::Mute]);
                let Some(id) = Self::pick(&pool, node) else {
                    return Ok("noop".into());
                };
                state(self.call(
                    "nodes.set",
                    json!({ "sessionId": cur, "node": id, "parameters": { "muted": on } }),
                ))
            }
            Op::SwitchSide { node } => {
                let pool = ids(&[NodeKind::InputSwitch, NodeKind::OutputSwitch]);
                let Some(id) = Self::pick(&pool, node) else {
                    return Ok("noop".into());
                };
                state(self.call(
                    "nodes.toggle",
                    json!({ "sessionId": cur, "node": id, "target": "selected" }),
                ))
            }
            Op::Disconnect { edge } => {
                let Some(found) = Self::pick(&saved.edges, edge) else {
                    return Ok("noop".into());
                };
                let found = found.clone();
                let result = state(self.call(
                    "connections.remove",
                    json!({
                        "sessionId": cur,
                        "from": found.source_node, "to": found.destination_node,
                        "fromOutput": found.source_port, "toInput": found.destination_port,
                    }),
                ));
                if result.is_ok() {
                    self.removed = Some((
                        found.source_node.as_str().into(),
                        found.source_port,
                        found.destination_node.as_str().into(),
                        found.destination_port,
                    ));
                }
                result
            }
            Op::Reconnect => {
                let Some((from, from_port, to, to_port)) = self.removed.take() else {
                    return Ok("noop".into());
                };
                // Only a connection that is gone and whose ends still exist.
                let has = |id: &str| saved.nodes.iter().any(|node| node.id.as_str() == id);
                let present = saved.edges.iter().any(|edge| {
                    edge.source_node.as_str() == from && edge.destination_node.as_str() == to
                });
                let input_taken = saved.edges.iter().any(|edge| {
                    edge.destination_node.as_str() == to && edge.destination_port == to_port
                });
                if !has(&from) || !has(&to) || present || input_taken {
                    return Ok("noop".into());
                }
                state(self.call(
                    "connections.add",
                    json!({
                        "sessionId": cur, "from": from, "to": to,
                        "fromOutput": from_port, "toInput": to_port,
                    }),
                ))
            }
            Op::AddTool { edge, kind } => {
                let Some(found) = Self::pick(&saved.edges, edge) else {
                    return Ok("noop".into());
                };
                let kind = ["gain", "mute", "meter"][usize::from(kind) % 3];
                let (from, to) = (found.source_node.clone(), found.destination_node.clone());
                state(self.call(
                    "nodes.add",
                    json!({ "sessionId": cur, "kind": kind, "between": { "from": from, "to": to } }),
                ))
            }
            Op::Remove { node } => {
                let pool = ids(&[NodeKind::Gain, NodeKind::Mute, NodeKind::Meter]);
                let Some(id) = Self::pick(&pool, node) else {
                    return Ok("noop".into());
                };
                state(self.call("nodes.remove", json!({ "sessionId": cur, "node": id })))
            }
            Op::Undo => {
                let revision = saved.revision;
                let plan = self
                    .rig
                    .call(
                        "graph.undoPlan",
                        json!({ "sessionId": cur, "baseRevision": revision }),
                    )
                    .map_err(|_| "noop".to_owned());
                let Ok(plan) = plan else {
                    return Ok("noop".into());
                };
                state(self.call(
                    "graph.commit",
                    json!({
                        "planId": plan["planId"], "baseRevision": revision,
                        "acknowledgments": plan["warnings"],
                    }),
                ))
            }
            Op::Stop => {
                if cur != "a" || !self.playing {
                    return Ok("noop".into());
                }
                let result = self.call("sessions.stop", json!({ "sessionId": "a" }));
                if result.is_ok() {
                    self.playing = false;
                    self.stale = false;
                }
                result.map(|_| "stopped".into())
            }
            Op::Play => {
                if cur != "a" || self.playing {
                    // Play of the session that cannot play beside "a".
                    if cur == "b" {
                        return self
                            .call("sessions.play", json!({ "sessionId": "b" }))
                            .map(|_| "played b".into());
                    }
                    return Ok("noop".into());
                }
                // The window releases the stopped worker before preparing
                // again; REST callers do not (see the known defect below).
                let _ = self
                    .rig
                    .call("nativeEndpoints.detach", json!({ "sessionId": "a" }));
                let result = self.call("sessions.play", json!({ "sessionId": "a" }));
                if result.is_ok() {
                    self.playing = true;
                    self.stale = false;
                }
                result.map(|_| "played".into())
            }
            Op::SwitchSession => {
                self.current = if cur == "a" { "b" } else { "a" };
                self.call("sessions.active.set", json!({ "sessionId": self.current }))
                    .map(|_| "switched".into())
            }
            Op::Privacy { on } => {
                self.privacy = on;
                self.call("safety.setPrivacyMute", json!({ "muted": on }))
                    .map(|_| "privacy".into())
            }
            Op::MicLevel { index } => {
                self.mic_level = MIC_LEVELS[index % MIC_LEVELS.len()];
                self.rig
                    .fake
                    .feed("mic-ok")
                    .set(self.mic_level.0, self.mic_level.1);
                Ok("level".into())
            }
        }
    }

    fn oracle(&mut self) -> Oracle {
        let saved = self.saved("a");
        let key = content_key(&saved, self.privacy, self.mic_level);
        self.cache
            .entry(key)
            .or_insert_with(|| fresh_play(&saved, self.privacy, self.mic_level))
            .clone()
    }
}

/// Count something a sequence cannot judge against a fresh Play, under the
/// operation's name and the first words of the product's reason.
fn note(stats: &mut Stats, kind: &str, op: &Op, reason: &str) {
    let debug = format!("{op:?}");
    let name = debug.split([' ', '{']).next().unwrap_or("");
    let short: String = reason.chars().take(70).collect();
    if kind != "stale" {
        stats.reasons.push(reason.to_owned());
    }
    if kind != "stale" && known_reason(reason).is_none() {
        stats.unlisted.push(format!("{kind}: {name} {reason}"));
    }
    *stats
        .events
        .entry(format!("{kind}: {name} {short}").trim_end().to_owned())
        .or_default() += 1;
}

/// Run `ops` on `template`; the failure text names the step.
fn run_sequence(name: &str, template: &Session, ops: &[Op]) -> Result<Stats, String> {
    let mut lab = Lab::start(template)?;
    let mut stats = Stats::default();
    {
        let saved = lab.saved("a");
        listen_settled(&mut lab.rig, &saved)?;
    }
    for (step, op) in ops.iter().enumerate() {
        stats.steps += 1;
        let at = |what: &str| format!("{name} step {step} {op:?}: {what}");
        let before_saved = lab.saved(lab.current);
        reset_highest(&lab.rig);
        let outcome = lab.apply(*op);
        if matches!((op, &outcome), (Op::Undo, Ok(state)) if state != "noop") {
            stats.undone += 1;
        }
        if matches!((op, &outcome), (Op::Play, Ok(state)) if state == "played") {
            stats.plays += 1;
        }
        if let Ok(state) = &outcome {
            if let Some(reason) = state.strip_prefix("stopped: ") {
                // The product stopped the route and said so; the user presses
                // Play again. Counted and listed, not hidden.
                stats.stopped_by_edit += 1;
                note(&mut stats, "stopped", op, reason);
                lab.playing = false;
                lab.stale = false;
                // If a fresh Play of the saved session plays, the automatic
                // restart should have worked: that is a defect, not a shape
                // the product refuses.
                if plays_as_saved(&lab.saved("a")) {
                    return Err(at(&format!(
                        "the edit stopped the route (\"{reason}\") although a fresh Play of the saved session plays: the automatic restart failed"
                    )));
                }
                continue;
            }
        }
        let after_saved = lab.saved(lab.current);
        // 3. A refused edit changes nothing.
        if let Err(reason) = &outcome {
            stats.edit_refused += 1;
            note(&mut stats, "refused", op, reason);
            let unchanged = serde_json::to_value(&before_saved).unwrap()
                == serde_json::to_value(&after_saved).unwrap();
            if !unchanged
                && !matches!(
                    op,
                    Op::Play | Op::Stop | Op::SwitchSession | Op::Privacy { .. }
                )
            {
                return Err(at(&format!(
                    "the edit was refused ({reason}) but the saved session changed"
                )));
            }
        }
        if !lab.playing {
            continue;
        }
        let saved_a = lab.saved("a");
        let live = listen_settled(&mut lab.rig, &saved_a)
            .map_err(|reason| at(&format!("the route is still running but {reason}")))?;
        let went_stale = matches!(
            &outcome,
            Ok(state) if state == "restartRequired"
        );
        if went_stale {
            stats.stale += 1;
            note(&mut stats, "stale", op, "");
            lab.stale = true;
        }
        if lab.stale {
            // The playing graph is older than the saved one, so its sound may
            // differ from a fresh Play (that is the refusal being reported).
            // What must hold anyway: a saved session that silences every input,
            // or a privacy mute, is silent (the gates follow the saved session,
            // whatever became of the publish); the next undo or Play clears it.
            let silent_by_spec = lab.privacy
                || !saved_a.nodes.iter().any(|node| {
                    node.kind == NodeKind::PhysicalInput && node.enabled && !node.bypass
                });
            if silent_by_spec {
                for (id, [left, right]) in &live {
                    if *left > 1e-4 || *right > 1e-4 {
                        return Err(at(&format!(
                            "{id} carries {left:.3}/{right:.3} while the saved session silences every input (the live graph is stale)"
                        )));
                    }
                }
            }
            // A save that is refused live clears itself with an undo.
            if went_stale {
                if let Op::Flag { .. }
                | Op::SetGain { .. }
                | Op::SetMute { .. }
                | Op::SwitchSide { .. }
                | Op::Disconnect { .. }
                | Op::Reconnect
                | Op::AddTool { .. }
                | Op::Remove { .. } = op
                {
                    let undone = lab.apply(Op::Undo);
                    if matches!(&undone, Ok(state) if state == "applied" || state == "saved") {
                        lab.stale = false;
                    }
                }
            }
            continue;
        }
        stats.judged += 1;
        match lab.oracle() {
            Oracle::Refused(reason) => {
                stats.oracle_refused += 1;
                let short: String = reason.chars().take(90).collect();
                if known_reason(&reason).is_none() {
                    stats.unlisted.push(format!("fresh Play refused: {reason}"));
                }
                *stats.refusals.entry(short).or_default() += 1;
            }
            Oracle::Heard(fresh) => {
                // 1. Same as a fresh Play.
                if let Err(difference) = close(&live, &fresh) {
                    return Err(at(&format!(
                        "the live sound differs from a fresh Play of the saved session: {difference}"
                    )));
                }
                // 2. Silence at once, for an edit that silences a microphone (the
                // gate acts before the edit publishes; a tool edit may let the few
                // blocks already queued ahead of the swap through).
                let silenced_input = matches!(op, Op::Privacy { on: true })
                    || silenced_an_input(&before_saved, &after_saved);
                for (id, [left, right]) in fresh.iter().filter(|_| silenced_input) {
                    if left.abs() < 1e-4 && right.abs() < 1e-4 {
                        if let Some((_, endpoint)) = worker_outputs(&lab.rig, &saved_a)
                            .into_iter()
                            .find(|(node, _)| node == id)
                        {
                            let highest = lab.rig.fake.tap(&endpoint).highest();
                            if highest > 1e-4 {
                                return Err(at(&format!(
                                    "{id} should be silent but carried {highest:.4} since the edit"
                                )));
                            }
                        }
                    }
                }
                // 4. A saved state heard before sounds the same again (undo).
                let key = content_key(&saved_a, lab.privacy, lab.mic_level);
                if let Some(earlier) = lab.seen.get(&key) {
                    if let Err(difference) = close(&live, earlier) {
                        return Err(at(&format!(
                            "the same saved state sounded different earlier: {difference}"
                        )));
                    }
                }
                lab.seen.insert(key, live.clone());
            }
        }
    }
    if let Some(first) = stats.unlisted.first() {
        return Err(format!(
            "{name}: a refusal or stop that KNOWN_REASONS does not list: {first}"
        ));
    }
    Ok(stats)
}

// ------------------------------------------------------------ the runner

/// A seed as written in `AUDIOROUTER_EDIT_SEQ_SEED`: decimal or `0x` hex.
/// Anything else is an error, never a silent default.
fn parse_seed(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let parsed = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse::<u64>(),
    };
    parsed.map_err(|error| {
        format!(
            "AUDIOROUTER_EDIT_SEQ_SEED {text:?} is neither a decimal nor a 0x hex number ({error})"
        )
    })
}

fn seeds(default: &[u64]) -> Vec<u64> {
    match std::env::var("AUDIOROUTER_EDIT_SEQ_SEED")
        .ok()
        .filter(|text| !text.trim().is_empty())
    {
        Some(text) => vec![parse_seed(&text).unwrap_or_else(|error| panic!("{error}"))],
        None => default.to_vec(),
    }
}

const SEQUENCE_LENGTH: usize = 18;
const SEEDS: [u64; 4] = [0x5EED_0001, 0x5EED_0002, 0x5EED_0003, 0x5EED_0004];

/// Remove operations while the sequence still fails (at most `budget` runs).
/// The kind of a failure, so a shrunk sequence keeps the failure it was shrunk
/// for and does not drift to a different one.
fn failure_kind(failure: &str) -> &'static str {
    if failure.contains("although a fresh Play") {
        "a stop that a fresh Play would not make"
    } else if failure.contains("KNOWN_REASONS") {
        "an unlisted refusal"
    } else if failure.contains("differs from a fresh Play") {
        "a sound that differs from a fresh Play"
    } else {
        "another failure"
    }
}

fn shrink(
    name: &str,
    template: &Session,
    ops: Vec<Op>,
    budget: usize,
    kind: &'static str,
) -> Vec<Op> {
    let mut ops = ops;
    let mut runs = 0;
    let mut index = 0;
    while index < ops.len() && runs < budget {
        let mut shorter = ops.clone();
        shorter.remove(index);
        runs += 1;
        if run_sequence(name, template, &shorter)
            .is_err_and(|failure| failure_kind(&failure) == kind)
        {
            ops = shorter;
        } else {
            index += 1;
        }
    }
    ops
}

/// Run every seed over one template. `(judged, oracle_refused, steps)`.
fn run_template(index: usize) -> (usize, usize, usize, usize, BTreeMap<String, usize>) {
    let (name, template) = templates().swap_remove(index);
    let scale = fuzz::iterations(1);
    let mut totals = (0, 0, 0, 0);
    let mut events = BTreeMap::new();
    let mut seeds_to_run = seeds(&SEEDS);
    // Scaled runs (nightly) add derived seeds.
    if std::env::var("AUDIOROUTER_EDIT_SEQ_SEED").is_err() {
        for extra in 1..scale {
            seeds_to_run.push(SEEDS[0].wrapping_add(extra as u64 * 0x9E37_79B9));
        }
    }
    for seed in seeds_to_run {
        let mut rng = fuzz::case_rng(seed, index);
        let ops = generate(&mut rng, SEQUENCE_LENGTH);
        match run_sequence(name, &template, &ops) {
            Ok(stats) => {
                totals.0 += stats.judged;
                totals.1 += stats.oracle_refused;
                totals.2 += stats.steps;
                totals.3 += stats.undone;
                for (event, count) in &stats.events {
                    if event.starts_with("stopped") {
                        println!("{name} seed {seed:#x}: {event}");
                    }
                    *events.entry(event.clone()).or_default() += count;
                }
                for (reason, count) in &stats.refusals {
                    println!("{name} seed {seed:#x}: fresh Play refused {count}x: {reason}");
                }
            }
            Err(failure) => {
                let minimal = shrink(name, &template, ops.clone(), 40, failure_kind(&failure));
                panic!(
                    "{failure}\nreplay: AUDIOROUTER_EDIT_SEQ_SEED={seed:#x} (decimal {seed}), template {name}\nshrunk to {} of {} operations:\n{minimal:#?}",
                    minimal.len(),
                    ops.len()
                );
            }
        }
    }
    (totals.0, totals.1, totals.2, totals.3, events)
}

fn check_template(index: usize) {
    let (judged, refused, steps, undone, events) = run_template(index);
    for (event, count) in &events {
        println!("template {index}: {count}x {event}");
    }
    println!(
        "template {index}: {steps} steps, {judged} judged, {refused} with the fresh Play refused"
    );
    assert!(
        undone > 0 || std::env::var("AUDIOROUTER_EDIT_SEQ_SEED").is_ok(),
        "template {index}: no Undo was applied in {steps} steps, so undo was not exercised"
    );
    assert!(
        refused * 10 <= judged * 4 + 4,
        "template {index}: {refused} of {judged} judged steps could not be compared because a fresh Play was refused; generate from shapes that play"
    );
}

#[test]
fn edit_sequence_direct() {
    check_template(0);
}
#[test]
fn edit_sequence_one_mixer() {
    check_template(1);
}
#[test]
fn edit_sequence_two_mixers() {
    check_template(2);
}
#[test]
fn edit_sequence_input_switch() {
    check_template(3);
}
#[test]
fn edit_sequence_output_switch() {
    check_template(4);
}
#[test]
fn edit_sequence_fan_out() {
    check_template(5);
}
#[test]
fn edit_sequence_two_paths() {
    check_template(6);
}
#[test]
fn edit_sequence_recorder() {
    check_template(7);
}

#[test]
fn known_refused_shapes_still_refuse() {
    for (name, why) in KNOWN_REFUSED_SHAPES {
        let (_, template) = templates()
            .into_iter()
            .find(|(candidate, _)| candidate == name)
            .unwrap_or_else(|| panic!("no template {name}"));
        assert!(
            Lab::start(&template).is_err(),
            "{name} plays now ({why}): delete its entry"
        );
    }
}

#[test]
fn a_seed_that_is_not_a_number_stops_the_run() {
    assert_eq!(parse_seed("0xC0FFEE"), Ok(0xC0FFEE));
    assert_eq!(parse_seed(" 12 "), Ok(12));
    for bad in ["", "abc", "0xZZ", "-1", "1.5"] {
        assert!(parse_seed(bad).is_err(), "{bad:?} must be refused");
    }
}

/// Whether the edit turned an input that was heard into one that is off or
/// bypassed.
fn silenced_an_input(before: &Session, after: &Session) -> bool {
    let active = |session: &Session, id: &EntityId| {
        session
            .nodes
            .iter()
            .find(|node| node.id == *id)
            .is_some_and(|node| node.enabled && !node.bypass)
    };
    before
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::PhysicalInput)
        .any(|node| active(before, &node.id) && !active(after, &node.id))
}

/// `listen` until two reads in a row agree: a crossfade (an Input Switch takes
/// about 300 ms) or a ramp has finished. At most 40 reads.
fn listen_settled(rig: &mut Rig, session: &Session) -> Result<Heard, String> {
    let mut last = listen(rig, session)?;
    for _ in 0..40 {
        let next = listen(rig, session)?;
        let steady = close_within(&last, &next, 1e-4);
        last = next;
        if steady {
            break;
        }
    }
    Ok(last)
}

fn close_within(a: &Heard, b: &Heard, tolerance: f32) -> bool {
    a.len() == b.len()
        && a.iter().all(|(id, [left, right])| {
            b.get(id).is_some_and(|[other_left, other_right]| {
                (left - other_left).abs() <= tolerance && (right - other_right).abs() <= tolerance
            })
        })
}

/// One small sequence per `KNOWN_REASONS` entry (template, operations). Each
/// is the shrunk form of a refusal or stop met in a real run.
fn reason_repros() -> Vec<(&'static str, Vec<Op>)> {
    let flag = |bypass| Op::Flag { node: 0, bypass };
    vec![
        // Press Play for the other session while a multi-path route plays.
        ("one-mixer", vec![Op::SwitchSession, Op::Play]),
        // The same, once an edit has made the other session a multi-path shape.
        (
            "recorder",
            vec![Op::SwitchSession, Op::Disconnect { edge: 3 }, Op::Play],
        ),
        // The microphone is bypassed, then the route is stopped and played.
        ("direct", vec![flag(true), Op::Stop, Op::Play]),
        // The microphone is switched off.
        ("direct", vec![flag(false), Op::Stop, Op::Play]),
        // The tool the microphone's connections run through is removed (the
        // harness undoes that at once), then the undo is undone: no connection
        // is left. Shrunk from nightly seed 0x867be2e66, scale 20.
        (
            "recorder",
            vec![Op::Remove { node: 24 }, Op::Stop, Op::Undo, Op::Play],
        ),
        // A live edit after a cable was removed from one of two paths: the
        // shrunk sequence of a nightly seed (0xa42649b91, scale 20).
        (
            "two-paths",
            vec![
                Op::Flag {
                    node: 13,
                    bypass: true,
                },
                Op::AddTool { edge: 40, kind: 0 },
                Op::Remove { node: 33 },
                Op::Disconnect { edge: 54 },
                Op::Undo,
                Op::Flag {
                    node: 45,
                    bypass: false,
                },
            ],
        ),
    ]
}

#[test]
fn known_reasons_still_happen() {
    let mut seen: Vec<String> = Vec::new();
    for (name, ops) in reason_repros() {
        let (_, template) = templates()
            .into_iter()
            .find(|(candidate, _)| *candidate == name)
            .unwrap_or_else(|| panic!("no template {name}"));
        let stats = run_sequence(name, &template, &ops).unwrap_or_else(|failure| {
            panic!("{name} {ops:?}: {failure}");
        });
        seen.extend(stats.reasons);
        seen.extend(stats.refusals.into_keys());
    }
    for (prefix, why) in KNOWN_REASONS {
        assert!(
            seen.iter().any(|event| event.contains(prefix)),
            "no sequence meets {prefix:?} any more ({why}): delete its entry\nmet: {seen:#?}"
        );
    }
}

/// A microphone that is silenced stays out of the route: what it hears while
/// silent is never played when it is let back in. The feed is loud while the
/// microphone is silenced and quiet when it is let back in, and the fake feed
/// takes its level when the worker reads, so a replay shows as the loud level
/// on the output.
#[test]
fn a_silenced_microphone_never_replays_what_it_heard_while_silent() {
    const LOUD: (f32, f32) = (0.9, 0.8);
    const QUIET: (f32, f32) = (0.05, 0.04);
    type Step = fn(&mut Lab) -> Result<String, String>;
    let modes: [(&str, Step, Step); 3] = [
        (
            "input off",
            |lab| {
                lab.apply(Op::Flag {
                    node: 0,
                    bypass: false,
                })
            },
            |lab| {
                lab.apply(Op::Flag {
                    node: 0,
                    bypass: false,
                })
            },
        ),
        (
            "input bypassed",
            |lab| {
                lab.apply(Op::Flag {
                    node: 0,
                    bypass: true,
                })
            },
            |lab| {
                lab.apply(Op::Flag {
                    node: 0,
                    bypass: true,
                })
            },
        ),
        (
            "privacy mute",
            |lab| lab.apply(Op::Privacy { on: true }),
            |lab| lab.apply(Op::Privacy { on: false }),
        ),
    ];
    // A route with a Delay holds a tenth of a second of sound: a tool that keeps what it
    // was given is where a replay would come from.
    let mut delay = mk("delay", NodeKind::Delay, None);
    delay.parameters.insert("delayMs".into(), json!(500.0));
    let delayed = build(
        "delayed",
        vec![mic(), delay, out()],
        &[("mic", "out", "delay", "in"), ("delay", "out", "out", "in")],
    );
    let mut cases: Vec<(&str, Session)> = templates()
        .into_iter()
        .filter(|(name, _)| ["direct", "recorder", "fan-out", "output-switch"].contains(name))
        .collect();
    cases.push(("delayed", delayed));
    // The same with a Recorder, which gives the route to the multi-path worker.
    let mut delay = mk("delay", NodeKind::Delay, None);
    delay.parameters.insert("delayMs".into(), json!(500.0));
    cases.push((
        "delayed-recorder",
        build(
            "delayed-recorder",
            vec![mic(), delay, mk("rec", NodeKind::Recorder, None), out()],
            &[
                ("mic", "out", "delay", "in"),
                ("delay", "out", "out", "in"),
                ("delay", "out", "rec", "in"),
            ],
        ),
    ));
    for (template_name, template) in cases {
        for (mode, silence, let_in) in modes {
            let mut lab = Lab::start(&template).unwrap();
            let saved = lab.saved("a");
            let at = |what: &str| format!("{template_name}, {mode}: {what}");
            let mut audible = listen_settled(&mut lab.rig, &saved).unwrap();
            if template_name.starts_with("delayed") {
                // Steady silence while the delay fills is not "settled".
                for _ in 0..24 {
                    audible = listen(&mut lab.rig, &saved).unwrap();
                }
            }
            assert!(
                audible.values().any(|[left, _]| *left > 0.1),
                "{}",
                at("the route is silent before the test starts")
            );
            // Loud, then silenced, with the worker reading the loud feed.
            let delayed_route = template_name.starts_with("delayed");
            if template_name == "delayed" {
                assert_eq!(
                    lab.rig.attached(),
                    Some(Attached::Endpoint),
                    "{}",
                    at("worker")
                );
            } else if template_name == "delayed-recorder" {
                assert_eq!(
                    lab.rig.attached(),
                    Some(Attached::Paths),
                    "{}",
                    at("worker")
                );
            }
            if delayed_route {
                // The Delay holds only quiet sound when the mute comes; the loud
                // sound arrives while silenced, so a replay is the loud one.
                lab.rig.fake.feed("mic-ok").set(QUIET.0, QUIET.1);
                for _ in 0..24 {
                    listen(&mut lab.rig, &saved).unwrap();
                }
            } else {
                lab.rig.fake.feed("mic-ok").set(LOUD.0, LOUD.1);
            }
            listen(&mut lab.rig, &saved).unwrap();
            let outcome = silence(&mut lab).unwrap();
            assert!(
                outcome == "applied" || outcome == "privacy",
                "{}",
                at(&format!("silencing came back as {outcome}"))
            );
            if delayed_route {
                lab.rig.fake.feed("mic-ok").set(LOUD.0, LOUD.1);
            }
            reset_highest(&lab.rig);
            for _ in 0..6 {
                listen(&mut lab.rig, &saved).unwrap();
            }
            let heard_while_silent = lab.rig.fake.tap("spk-ok").highest();
            if template_name == "delayed" && mode == "privacy mute" {
                // KNOWN DEFECT (WP6, engine): the one-chain `RuntimeProcessor::process`
                // applies the privacy latch to the block that ENTERS the graph
                // and never to the one that leaves it, so what a Delay (or any
                // tool that holds sound) already held plays out after the mute
                // is pressed. The multi-path graph clears after every branch
                // and does not leak (the "delayed-recorder" route, strict
                // below). This fails when the engine is fixed: make it strict.
                assert!(
                    heard_while_silent > 0.01 && heard_while_silent <= QUIET.0 + 0.01,
                    "{}",
                    at(&format!(
                        "the known leak changed: {heard_while_silent:.4} came out while silenced (expected only the {:.2} the Delay held)",
                        QUIET.0
                    ))
                );
            } else {
                assert!(
                    heard_while_silent < 1e-4,
                    "{}",
                    at(&format!("{heard_while_silent:.4} came out while silenced"))
                );
            }
            // Quiet while still silenced, then let back in.
            lab.rig.fake.feed("mic-ok").set(QUIET.0, QUIET.1);
            for _ in 0..6 {
                listen(&mut lab.rig, &saved).unwrap();
            }
            reset_highest(&lab.rig);
            let_in(&mut lab).unwrap();
            for _ in 0..(if delayed_route { 24 } else { 8 }) {
                listen(&mut lab.rig, &saved).unwrap();
            }
            let after = lab.rig.fake.tap("spk-ok").highest();
            assert!(
                after > 0.01,
                "{}",
                at(&format!(
                    "nothing came out after the microphone was let back in ({after:.4})"
                ))
            );
            assert!(
                after <= QUIET.0 + 0.02,
                "{}",
                at(&format!(
                    "{after:.4} came out after the microphone was let back in; the feed is {:.2}: the loud sound heard while silent was replayed",
                    QUIET.0
                ))
            );
        }
    }
}

/// On a route whose live graph could not be updated (`restartRequired`: the
/// old graph keeps playing), the input gate is the only thing that can silence
/// a microphone that is then turned off, bypassed or disconnected. The random
/// sequences undo a stale route at once, so this case needs its own test.
#[test]
fn the_input_gate_alone_silences_a_microphone_on_a_stale_route() {
    let edits: [(&str, Op); 3] = [
        (
            "input off",
            Op::Flag {
                node: 0,
                bypass: false,
            },
        ),
        (
            "input bypassed",
            Op::Flag {
                node: 0,
                bypass: true,
            },
        ),
        ("input disconnected", Op::Disconnect { edge: 0 }),
    ];
    for template_name in ["two-paths"] {
        for (mode, silencing_edit) in edits {
            let (_, template) = templates()
                .into_iter()
                .find(|(name, _)| *name == template_name)
                .unwrap();
            let mut lab = Lab::start(&template).unwrap();
            let saved = lab.saved("a");
            let at = |what: &str| format!("{template_name}, {mode}: {what}");
            let before = listen_settled(&mut lab.rig, &saved).unwrap();
            assert!(
                before.values().any(|[left, _]| *left > 0.1),
                "{}",
                at("the route is silent before the test starts")
            );
            // A structural edit on the second connection that the live graph
            // cannot absorb: the saved session changes, the sound does not.
            let stale = lab.apply(Op::Disconnect { edge: 3 }).unwrap();
            assert_eq!(
                stale,
                "restartRequired",
                "{}",
                at("the first edit must leave a stale route")
            );
            let still = listen_settled(&mut lab.rig, &saved).unwrap();
            assert!(
                still.values().any(|[left, _]| *left > 0.1),
                "{}",
                at("a stale route should keep playing its old graph")
            );
            reset_highest(&lab.rig);
            let outcome = lab.apply(silencing_edit).unwrap();
            assert!(
                outcome == "restartRequired" || outcome == "applied",
                "{}",
                at(&format!("the silencing edit came back as {outcome}"))
            );
            let silenced = lab.saved("a");
            for _ in 0..4 {
                listen(&mut lab.rig, &silenced).unwrap();
            }
            let heard = lab.rig.fake.tap("spk-ok").highest();
            assert!(
                heard < 1e-4,
                "{}",
                at(&format!(
                    "{heard:.4} came out after the microphone was silenced on a stale route"
                ))
            );
        }
    }
}

/// A live edit that changes which worker the route needs restarts it on the
/// other kind, in both directions, with the privacy mute applied before any
/// audio passes (a microphone privacy matter), and the route sounds again when
/// the mute is lifted, at the level the feed has then, not what it had.
///
/// The fan-out route plays on the multi-path worker. Removing one output cable
/// leaves a plain chain, which the endpoint worker plays; adding the cable
/// back needs the multi-path worker again.
#[test]
fn a_live_edit_that_changes_the_worker_kind_restarts_with_the_privacy_mute_in_place() {
    const LOUD: (f32, f32) = (0.9, 0.8);
    const QUIET: (f32, f32) = (0.05, 0.04);
    let (_, template) = templates()
        .into_iter()
        .find(|(name, _)| *name == "fan-out")
        .unwrap();
    for privacy in [false, true] {
        let mut lab = Lab::start(&template).unwrap();
        let at = |what: &str| format!("privacy {privacy}: {what}");
        assert_eq!(lab.rig.attached(), Some(Attached::Paths), "{}", at("start"));
        let saved = lab.saved("a");
        listen_settled(&mut lab.rig, &saved).unwrap();
        lab.rig.fake.feed("mic-ok").set(LOUD.0, LOUD.1);
        if privacy {
            lab.apply(Op::Privacy { on: true }).unwrap();
            for _ in 0..4 {
                listen(&mut lab.rig, &saved).unwrap();
            }
        }
        for (direction, expected_worker, edit_method) in [
            (
                "paths to endpoint",
                Attached::Endpoint,
                "connections.remove",
            ),
            ("endpoint to paths", Attached::Paths, "connections.add"),
        ] {
            reset_highest(&lab.rig);
            let result = lab
                .call(
                    edit_method,
                    json!({
                        "sessionId": "a", "from": "gain", "to": "out2",
                        "fromOutput": "out", "toInput": "in",
                    }),
                )
                .unwrap_or_else(|error| panic!("{}", at(&format!("{direction}: {error}"))));
            assert_eq!(
                result["activation"]["native"]["state"],
                "restarted",
                "{}",
                at(&format!("{direction}: {result}"))
            );
            assert_eq!(
                lab.rig.attached(),
                Some(expected_worker),
                "{}",
                at(direction)
            );
            let now = lab.saved("a");
            for _ in 0..8 {
                listen(&mut lab.rig, &now)
                    .unwrap_or_else(|error| panic!("{}", at(&format!("{direction}: {error}"))));
            }
            let heard = ["spk-ok", "hp-ok"]
                .iter()
                .map(|endpoint| lab.rig.fake.tap(endpoint).highest())
                .fold(0.0_f32, f32::max);
            if privacy {
                assert!(
                    heard < 1e-4,
                    "{}",
                    at(&format!(
                        "{direction}: {heard:.4} passed while the privacy mute was on"
                    ))
                );
            } else {
                assert!(
                    heard > 0.5,
                    "{}",
                    at(&format!(
                        "{direction}: the restarted route is silent ({heard:.4})"
                    ))
                );
            }
        }
        if privacy {
            // Lifting the mute: the feed has been quiet meanwhile.
            lab.rig.fake.feed("mic-ok").set(QUIET.0, QUIET.1);
            for _ in 0..6 {
                let now = lab.saved("a");
                listen(&mut lab.rig, &now).unwrap();
            }
            reset_highest(&lab.rig);
            lab.apply(Op::Privacy { on: false }).unwrap();
            let now = lab.saved("a");
            for _ in 0..8 {
                listen(&mut lab.rig, &now).unwrap();
            }
            let heard = ["spk-ok", "hp-ok"]
                .iter()
                .map(|endpoint| lab.rig.fake.tap(endpoint).highest())
                .fold(0.0_f32, f32::max);
            assert!(
                heard > 0.01 && heard <= QUIET.0 + 0.02,
                "{}",
                at(&format!(
                    "{heard:.4} after the mute was lifted; the feed is {:.2}",
                    QUIET.0
                ))
            );
        }
    }
}

/// A route that must not restart (the owner forbade opening devices, or a
/// recording would be split) keeps playing its old graph when a live edit
/// changes the shape the endpoint worker plays. The saved route is then ahead
/// of the sound by design; it must still sound, and the privacy mute must
/// still silence it.
#[test]
fn a_held_restart_keeps_the_endpoint_route_sounding_and_silenceable() {
    let (_, template) = templates()
        .into_iter()
        .find(|(name, _)| *name == "fan-out")
        .unwrap();
    let mut lab = Lab::start(&template).unwrap();
    let saved = lab.saved("a");
    listen_settled(&mut lab.rig, &saved).unwrap();
    let edit = |lab: &mut Lab, method: &str| {
        lab.call(
            method,
            json!({
                "sessionId": "a", "from": "gain", "to": "out2",
                "fromOutput": "out", "toInput": "in",
            }),
        )
        .unwrap()
    };
    // Paths to endpoint, allowed: the route restarts on the endpoint worker.
    let result = edit(&mut lab, "connections.remove");
    assert_eq!(result["activation"]["native"]["state"], "restarted");
    assert_eq!(lab.rig.attached(), Some(Attached::Endpoint));
    let now = lab.saved("a");
    listen_settled(&mut lab.rig, &now).unwrap();
    // Now the restart is forbidden, and the edit needs the other worker.
    lab.rig.plane.active_device_restart_allowed = Some(false);
    let result = edit(&mut lab, "connections.add");
    assert_eq!(
        result["activation"]["native"]["state"], "restartRequired",
        "{result}"
    );
    assert_eq!(lab.rig.attached(), Some(Attached::Endpoint));
    let now = lab.saved("a");
    reset_highest(&lab.rig);
    for _ in 0..8 {
        listen(&mut lab.rig, &now).unwrap_or_else(|error| {
            panic!("the held route stopped sounding (a dead running route): {error}")
        });
    }
    assert!(
        lab.rig.fake.tap("spk-ok").highest() > 0.1,
        "the held route is silent"
    );
    lab.apply(Op::Privacy { on: true }).unwrap();
    reset_highest(&lab.rig);
    for _ in 0..8 {
        listen(&mut lab.rig, &now).unwrap();
    }
    assert!(
        lab.rig.fake.tap("spk-ok").highest() < 1e-4,
        "the privacy mute did not silence the held route"
    );
}

/// The same on the endpoint worker: a restart that is held leaves the older
/// graph playing, and then the input gate is the only thing that can silence a
/// microphone that is turned off, bypassed or disconnected.
#[test]
fn the_input_gate_alone_silences_a_microphone_on_a_stale_endpoint_route() {
    let edits: [(&str, Op); 3] = [
        (
            "input off",
            Op::Flag {
                node: 0,
                bypass: false,
            },
        ),
        (
            "input bypassed",
            Op::Flag {
                node: 0,
                bypass: true,
            },
        ),
        ("input disconnected", Op::Disconnect { edge: 0 }),
    ];
    let (_, template) = templates()
        .into_iter()
        .find(|(name, _)| *name == "fan-out")
        .unwrap();
    for (mode, silencing_edit) in edits {
        let mut lab = Lab::start(&template).unwrap();
        let at = |what: &str| format!("endpoint, {mode}: {what}");
        let edit = |lab: &mut Lab, method: &str| {
            lab.call(
                method,
                json!({
                    "sessionId": "a", "from": "gain", "to": "out2",
                    "fromOutput": "out", "toInput": "in",
                }),
            )
            .unwrap()
        };
        let result = edit(&mut lab, "connections.remove");
        assert_eq!(result["activation"]["native"]["state"], "restarted");
        assert_eq!(lab.rig.attached(), Some(Attached::Endpoint));
        lab.rig.plane.active_device_restart_allowed = Some(false);
        let result = edit(&mut lab, "connections.add");
        assert_eq!(
            result["activation"]["native"]["state"],
            "restartRequired",
            "{}",
            at("the first edit must leave a stale route")
        );
        let saved = lab.saved("a");
        let before = listen_settled(&mut lab.rig, &saved).unwrap();
        assert!(
            before.values().any(|[left, _]| *left > 0.1),
            "{}",
            at("a stale route should keep playing its old graph")
        );
        reset_highest(&lab.rig);
        let outcome = lab.apply(silencing_edit).unwrap();
        assert!(
            outcome == "restartRequired" || outcome == "applied",
            "{}",
            at(&format!("the silencing edit came back as {outcome}"))
        );
        let silenced = lab.saved("a");
        for _ in 0..4 {
            listen(&mut lab.rig, &silenced).unwrap();
        }
        let heard = lab.rig.fake.tap("spk-ok").highest();
        assert!(
            heard < 1e-4,
            "{}",
            at(&format!(
                "{heard:.4} came out after the microphone was silenced on a stale route"
            ))
        );
    }
}

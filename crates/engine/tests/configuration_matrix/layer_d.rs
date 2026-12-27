//! Layer (d): tools whose sound depends on something outside their own chain
//! or on how an older version saved them (review item B3): a Duck and the node
//! that keys it, a plugin with a side-chain port, a plugin that reports
//! latency, a Meter saved without an output port, a single-band Parametric EQ
//! and a Mute saved without `muted`.
use audiorouter_domain::{NodeKind, Port, PortDirection, Session};
use serde_json::json;

use crate::align::{lag, send, Stimulus};
use crate::gaps::build;
use crate::graph::{connect, find_mut, new_session, node, set_flags};
use crate::harness::{play_multi, Drive, Signal};
use crate::judge::{judge, Judgement};
use crate::oracle::columns as columns_of;

use NodeKind::{
    Duck, Gain, Meter, Mute, ParametricEq, PhysicalInput as Mic, PhysicalOutput as Out, Plugin,
};

fn db(value: f32) -> f32 {
    10f32.powf(value / 20.0)
}

/// A Duck on the game, and three inputs that can key it: `k` (with a tool
/// `kg` between it and its output), `x` on a path of its own, and the game
/// `g` itself.
fn ducked(key: &str) -> Session {
    let mut session = build(
        &[
            ("k", Mic),
            ("kg", Gain),
            ("ok", Out),
            ("g", Mic),
            ("d", Duck),
            ("og", Out),
            ("x", Mic),
            ("ox", Out),
        ],
        &[
            ("k", "kg"),
            ("kg", "ok"),
            ("g", "d"),
            ("d", "og"),
            ("x", "ox"),
        ],
        &[],
    );
    let duck = find_mut(&mut session, "d");
    duck.parameters.extend(
        [
            ("thresholdDb", json!(-50.0)),
            ("amountDb", json!(12.0)),
            ("attackMs", json!(1.0)),
            ("holdMs", json!(0.0)),
            ("releaseMs", json!(20.0)),
            ("keyNodeId", json!(key)),
        ]
        .map(|(name, value)| (name.to_owned(), value)),
    );
    session
}

/// Plays with each named source at its level (left and right alike) and returns
/// the last block of `sink`, channel 0.
fn level_at(session: &Session, levels: &[(&str, f32)], sink: &str) -> f32 {
    let values = columns_of(session)
        .iter()
        .map(|column| {
            levels
                .iter()
                .find(|(id, _)| *id == column.node.as_str())
                .map_or(0.0, |(_, level)| *level)
        })
        .collect();
    let drive = Drive {
        values,
        signal: Signal::Constant,
    };
    let run = play_multi(session, &drive).unwrap_or_else(|error| panic!("{error}"));
    let block = &run.last()[sink];
    block[0].iter().sum::<f32>() / block[0].len() as f32
}

const GAME: f32 = 0.05;
const LOUD: f32 = 0.1;
const DUCKED: f32 = GAME * 0.251_188_64;

fn assert_level(got: f32, want: f32, what: &str) {
    assert!(
        (got - want).abs() <= 1.0e-4 + 0.01 * want,
        "{what}: want {want:.5}, got {got:.5}"
    );
}

#[test]
fn a_duck_follows_exactly_the_node_that_keys_it() {
    // A loud key ducks by amountDb; a silent one does not.
    let loud = level_at(&ducked("k"), &[("g", GAME), ("k", LOUD)], "og");
    assert_level(loud, DUCKED, "key k loud");
    let quiet = level_at(&ducked("k"), &[("g", GAME)], "og");
    assert_level(quiet, GAME, "key k silent");

    // The key may be on another path, or a tool in the middle of one.
    let other_path = level_at(&ducked("x"), &[("g", GAME), ("x", LOUD)], "og");
    assert_level(other_path, DUCKED, "key x on a path of its own, loud");
    let tool = level_at(&ducked("kg"), &[("g", GAME), ("k", LOUD)], "og");
    assert_level(tool, DUCKED, "key kg (a tool), loud");

    // Reading the wrong key must show: x is loud, k is silent, the key is k.
    let wrong = level_at(&ducked("k"), &[("g", GAME), ("x", LOUD)], "og");
    assert_level(wrong, GAME, "key k silent while x is loud");
    let wrong = level_at(&ducked("x"), &[("g", GAME), ("k", LOUD)], "og");
    assert_level(wrong, GAME, "key x silent while k is loud");

    // No key: the UI saves "" for none; itself and a missing node are no key.
    for key in ["", "d", "gone"] {
        let level = level_at(&ducked(key), &[("g", GAME), ("k", LOUD), ("x", LOUD)], "og");
        assert_level(level, GAME, &format!("key {key:?}"));
    }

    // A key that is off publishes nothing, so the Duck has no key.
    let mut off = ducked("k");
    set_flags(&mut off, "k", false, false);
    assert_level(
        level_at(&off, &[("g", GAME), ("k", LOUD)], "og"),
        GAME,
        "key off",
    );

    // The Duck itself bypassed passes the game unchanged.
    let mut bypassed = ducked("k");
    set_flags(&mut bypassed, "d", true, true);
    assert_level(
        level_at(&bypassed, &[("g", GAME), ("k", LOUD)], "og"),
        GAME,
        "Duck bypassed",
    );
}

/// The sessions of this layer's tests that stand on their own, named: a Duck
/// keyed by a source of another path, by a tool, by a node that is missing.
pub fn sessions() -> Vec<(String, Session)> {
    let mut found = Vec::new();
    for key in ["k", "kg", "g", "x", "nobody"] {
        found.push((format!("Duck keyed by {key}"), ducked(key)));
    }
    found.push(("plugin side-chain".into(), keyed_plugin(true)));
    found.push(("plugin without a key".into(), keyed_plugin(false)));
    found
}

/// A plugin card with a side-chain input, as a plugin with an auxiliary bus
/// is saved: main in, `sidechain` in, `out`.
fn keyed_plugin(connect_key: bool) -> Session {
    let mut session = new_session(vec![
        node("s", Mic, 2),
        node("k", Mic, 2),
        node("keyed", Plugin, 2),
        node("o", Out, 2),
    ]);
    let plugin = find_mut(&mut session, "keyed");
    plugin.ports.push(Port {
        name: "sidechain".into(),
        direction: PortDirection::Input,
        channels: 2,
    });
    connect(&mut session, "s", "keyed");
    if connect_key {
        connect(&mut session, "k", "keyed.sidechain");
    }
    connect(&mut session, "keyed", "o");
    session
}

#[test]
fn a_plugin_side_chain_is_delivered_and_an_unconnected_one_is_a_silent_key() {
    let session = keyed_plugin(true);
    let got = level_at(&session, &[("s", 0.04), ("k", 0.08)], "o");
    assert_level(
        got,
        0.5 * 0.04 + 0.25 * 0.08,
        "main halved plus a quarter of the key",
    );
    // The key alone changes the output: it is not ignored.
    let other = level_at(&session, &[("s", 0.04), ("k", 0.02)], "o");
    assert_level(other, 0.5 * 0.04 + 0.25 * 0.02, "a different key");
    // Nothing on the side-chain: the plugin gets a silent key, so the main
    // sound still plays (halved by the stand-in), not silence.
    let unconnected = level_at(&keyed_plugin(false), &[("s", 0.04), ("k", 0.08)], "o");
    assert_level(
        unconnected,
        0.5 * 0.04,
        "side-chain port with nothing connected",
    );
}

#[test]
fn a_plugin_that_reports_latency_really_arrives_late_and_is_not_compensated() {
    let mut alone = new_session(vec![
        node("s", Mic, 2),
        node("latent", Plugin, 2),
        node("o", Out, 2),
    ]);
    connect(&mut alone, "s", "latent");
    connect(&mut alone, "latent", "o");
    let recording = send(&alone, "s", 0, Stimulus::Noise).unwrap();
    assert_eq!(
        lag(&recording["o"][0]),
        Some(128),
        "the plugin delays by a quantum"
    );

    // Beside a dry input in a Mixer: GRAPH-10 asks for both to arrive together
    // (F22). Today the plugin's wet side arrives a quantum after the dry one.
    let mut beside = new_session(vec![
        node("s", Mic, 2),
        node("q", Mic, 2),
        node("latent", Plugin, 2),
        node("m", NodeKind::Mixer, 2),
        node("o", Out, 2),
    ]);
    for (from, to) in [("s", "latent"), ("latent", "m"), ("q", "m"), ("m", "o")] {
        connect(&mut beside, from, to);
    }
    let arrivals: Vec<Option<usize>> = ["s", "q"]
        .iter()
        .map(|source| {
            let recording = send(&beside, source, 0, Stimulus::Noise).unwrap();
            lag(&recording["o"][0])
        })
        .collect();
    assert_eq!(
        arrivals,
        [Some(128), Some(0)],
        "F22 for a plugin: the wet side is a quantum late (decided: both at 128)"
    );
}

/// A Meter saved by an older version has an input port and no output port. It
/// is a leaf that reads, so it hangs off a route like any unused tool (F5).
#[test]
fn a_legacy_meter_without_an_output_port_is_judged_like_a_hanging_tool() {
    let mut session = build(
        &[("s", Mic), ("o", Out), ("t", Meter)],
        &[("s", "o"), ("s", "t")],
        &[],
    );
    find_mut(&mut session, "t")
        .ports
        .retain(|port| port.name != "out");
    assert!(crate::graph::ui_buildable(&session) || session.edges.len() == 2);
    match judge(&session) {
        Judgement::Played { .. } | Judgement::Refused { .. } => {}
        Judgement::Failed(failure) => panic!("{failure:?}"),
    }
}

/// A Parametric EQ saved before bands existed: one filter from `frequencyHz`,
/// `q` and `gainDb`. +6 dB at 1 kHz lifts a 1 kHz tone by 6 dB.
#[test]
fn a_legacy_single_band_parametric_eq_still_filters() {
    let mut session = build(
        &[("m", Mic), ("e", ParametricEq), ("o", Out)],
        &[("m", "e"), ("e", "o")],
        &[],
    );
    {
        let source = find_mut(&mut session, "m");
        source.kind = NodeKind::TestSignal;
        source
            .parameters
            .insert("frequencyHz".into(), json!(1000.0));
        source.parameters.insert("levelDb".into(), json!(-20.0));
        source
            .parameters
            .insert("durationMs".into(), json!(600_000.0));
    }
    let eq = find_mut(&mut session, "e");
    eq.parameters.clear();
    eq.parameters.extend(
        [
            ("frequencyHz", json!(1000.0)),
            ("q", json!(1.0)),
            ("gainDb", json!(6.0)),
        ]
        .map(|(name, value)| (name.to_owned(), value)),
    );
    let drive = crate::harness::drive_all(&session);
    let run = play_multi(&session, &drive).unwrap();
    let stream = run.stream("o").unwrap();
    let tail = &stream[0][stream[0].len() - 384..];
    let rms = (tail.iter().map(|s| s * s).sum::<f32>() / 384.0).sqrt();
    let input = 0.1 / std::f32::consts::SQRT_2;
    assert!(
        (rms - input * db(6.0)).abs() < 0.03 * input,
        "legacy EQ: want {:.5}, got {rms:.5}",
        input * db(6.0)
    );
}

/// F30: a Mute saved with no `muted` setting. The catalog says the default is
/// "not muted" (`nodes.add` saves it), the engine reads a missing value as
/// muted. It fails safe, but the two disagree; reachable by a hand-written or
/// imported session only.
#[test]
fn f30_a_mute_with_no_saved_state_is_muted_though_the_catalog_says_it_is_not() {
    let mut session = build(
        &[("s", Mic), ("t", Mute), ("o", Out)],
        &[("s", "t"), ("t", "o")],
        &[],
    );
    find_mut(&mut session, "t").parameters.clear();
    let got = level_at(&session, &[("s", 0.04)], "o");
    assert_level(
        got,
        0.0,
        "F30 today: silent; the catalog default would pass 0.04",
    );
}

/// An Input Switch passes the side it is set to, an Output Switch sends to the
/// side it is set to. The layers that generate graphs leave `selected` on its
/// default for most graphs, so a switch that ignored it would pass them.
#[test]
fn the_switches_follow_selected() {
    for (selected, want_s, want_p) in [("a", 0.04, 0.0), ("b", 0.0, 0.07)] {
        let mut input = new_session(vec![
            node("s", Mic, 2),
            node("p", Mic, 2),
            node("w", NodeKind::InputSwitch, 2),
            node("o", Out, 2),
        ]);
        for (from, to) in [("s", "w.a"), ("p", "w.b"), ("w", "o")] {
            connect(&mut input, from, to);
        }
        find_mut(&mut input, "w")
            .parameters
            .insert("selected".into(), json!(selected));
        let got = level_at(&input, &[("s", 0.04), ("p", 0.07)], "o");
        assert_level(got, want_s + want_p, &format!("Input Switch on {selected}"));

        let mut output = new_session(vec![
            node("s", Mic, 2),
            node("x", NodeKind::OutputSwitch, 2),
            node("oa", Out, 2),
            node("ob", Out, 2),
        ]);
        for (from, to) in [("s", "x"), ("x.a", "oa"), ("x.b", "ob")] {
            connect(&mut output, from, to);
        }
        find_mut(&mut output, "x")
            .parameters
            .insert("selected".into(), json!(selected));
        let (on, off) = if selected == "a" {
            ("oa", "ob")
        } else {
            ("ob", "oa")
        };
        assert_level(
            level_at(&output, &[("s", 0.04)], on),
            0.04,
            &format!("Output Switch on {selected}: its side"),
        );
        assert_level(
            level_at(&output, &[("s", 0.04)], off),
            0.0,
            &format!("Output Switch on {selected}: the other side"),
        );
    }
}

/// Found by the scale-3 run: an *off* tool that only ends a Recorder branch is
/// left out and the route plays, while the same tool hanging off a source, or
/// a Recorder with an on tool or an output after it, is refused (F5, F19).
/// The predicates name exactly this difference (`off_end_after_recorder`).
#[test]
fn an_off_tool_ending_a_recorder_branch_plays_but_the_same_tool_elsewhere_is_refused() {
    use crate::judge::gather_runs;
    use NodeKind::{Gain, Mixer, Recorder, TimeShift};
    let off = [("t", false, false)];
    let plays = |name: &str, session: Session| {
        assert!(gather_runs(&session).is_ok(), "{name} should play");
        assert!(
            crate::refusal::reasons(&session).is_empty(),
            "{name}: no reason for a route that plays"
        );
    };
    let refused = |name: &str, session: Session| {
        assert!(gather_runs(&session).is_err(), "{name} should be refused");
        assert!(
            !crate::refusal::reasons(&session).is_empty(),
            "{name}: a refusal needs a named reason"
        );
    };
    plays(
        "Mixer, Recorder, off TimeShift at the end",
        build(
            &[
                ("s", Mic),
                ("m", Mixer),
                ("r", Recorder),
                ("t", TimeShift),
                ("o", Out),
            ],
            &[("s", "m"), ("s", "r"), ("r", "t"), ("m", "o")],
            &off,
        ),
    );
    plays(
        "Recorder, off Gain at the end, direct output",
        build(
            &[("s", Mic), ("r", Recorder), ("t", Gain), ("o", Out)],
            &[("s", "r"), ("r", "t"), ("s", "o")],
            &off,
        ),
    );
    refused(
        "an off Meter off a source",
        build(
            &[("s", Mic), ("t", Meter), ("o", Out)],
            &[("s", "t"), ("s", "o")],
            &off,
        ),
    );
    refused(
        "an off Gain with an output after the Recorder",
        build(
            &[
                ("s", Mic),
                ("r", Recorder),
                ("t", Gain),
                ("o", Out),
                ("p", Out),
            ],
            &[("s", "r"), ("r", "t"), ("t", "p"), ("s", "o")],
            &off,
        ),
    );
    refused(
        "an on Gain at the end of a Recorder branch",
        build(
            &[("s", Mic), ("r", Recorder), ("t", Gain), ("o", Out)],
            &[("s", "r"), ("r", "t"), ("s", "o")],
            &[],
        ),
    );
}

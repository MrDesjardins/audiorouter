//! Layer (f): channel widths, custom channel matrices, `channelMode` and
//! disabled connections.
//!
//! The sources give every channel its own level (`harness::drive_all`), so a
//! swapped, summed, lost or doubled channel changes the number and the oracle
//! (`oracle.rs`, which reads each connection's matrix) names it. A matrix is
//! destination-major: `matrix[destination * source_width + source]`
//! (`crates/domain`, `ChannelMatrix`).
//!
//! The widths are the ones the UI can produce: devices with 1 or 2 channels
//! and a mono plugin card (`graph::ui_buildable`). A mono Mixer or Gain is
//! reachable by the UI (it copies the source port width), and finding F24 pins it.
use audiorouter_domain::{NodeKind, Session};

use crate::gaps::build;
use crate::graph::{connect, describe, find_mut, new_session, node, set_flags, ui_buildable};
use crate::judge::{judge, Judgement};

use NodeKind::{Gain, Mixer, PhysicalInput as Mic, PhysicalOutput as Out, Plugin};

fn set_matrix(session: &mut Session, from: &str, to: &str, matrix: &[f32]) {
    let edge = session
        .edges
        .iter_mut()
        .find(|e| e.source_node.as_str() == from && e.destination_node.as_str() == to)
        .expect("the connection exists");
    assert_eq!(
        edge.matrix.len(),
        matrix.len(),
        "matrix size for {from}>{to}"
    );
    edge.matrix = matrix.to_vec();
}

fn disable(session: &mut Session, from: &str, to: &str) {
    session
        .edges
        .iter_mut()
        .find(|e| e.source_node.as_str() == from && e.destination_node.as_str() == to)
        .expect("the connection exists")
        .enabled = false;
}

/// Matrices of a stereo to stereo connection worth trying.
const STEREO: [(&str, [f32; 4]); 9] = [
    ("identity", [1.0, 0.0, 0.0, 1.0]),
    ("swap", [0.0, 1.0, 1.0, 0.0]),
    ("left to both", [1.0, 0.0, 1.0, 0.0]),
    ("right to both", [0.0, 1.0, 0.0, 1.0]),
    ("mix to both", [0.5, 0.5, 0.5, 0.5]),
    ("inverted", [-1.0, 0.0, 0.0, -1.0]),
    ("silent", [0.0, 0.0, 0.0, 0.0]),
    ("double", [2.0, 0.0, 0.0, 2.0]),
    ("uneven", [0.25, 0.75, 0.6, 0.1]),
];

/// A named graph and what must come of it.
struct Case {
    name: String,
    session: Session,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    let mut add = |name: String, session: Session| cases.push(Case { name, session });

    // Device and plugin widths: every pair of input and output width, alone,
    // through a stereo tool, through a mono plugin card, and in a Mixer.
    for source in [1u8, 2] {
        for sink in [1u8, 2] {
            let mut alone = new_session(vec![node("s", Mic, source), node("o", Out, sink)]);
            connect(&mut alone, "s", "o");
            add(format!("{source}ch to {sink}ch"), alone);

            let mut tool = new_session(vec![
                node("s", Mic, source),
                node("g", Gain, 2),
                node("o", Out, sink),
            ]);
            connect(&mut tool, "s", "g");
            connect(&mut tool, "g", "o");
            add(format!("{source}ch, stereo tool, {sink}ch"), tool);

            let mut plugin = new_session(vec![
                node("s", Mic, source),
                node("g", Gain, 2),
                node("x", Plugin, 1),
                node("h", Gain, 2),
                node("o", Out, sink),
            ]);
            for (from, to) in [("s", "g"), ("g", "x"), ("x", "h"), ("h", "o")] {
                connect(&mut plugin, from, to);
            }
            add(
                format!("{source}ch, mono plugin in a stereo chain, {sink}ch"),
                plugin,
            );

            let mut mixer = new_session(vec![
                node("s", Mic, source),
                node("p", Mic, 2),
                node("m", Mixer, 2),
                node("o", Out, sink),
            ]);
            for (from, to) in [("s", "m"), ("p", "m"), ("m", "o")] {
                connect(&mut mixer, from, to);
            }
            add(
                format!("{source}ch and stereo into a Mixer, {sink}ch"),
                mixer,
            );
        }
    }

    // A custom matrix on each kind of connection of a stereo route.
    for (name, matrix) in STEREO {
        let mut a = build(&[("s", Mic), ("o", Out)], &[("s", "o")], &[]);
        set_matrix(&mut a, "s", "o", &matrix);
        add(format!("{name}: input to output"), a);

        let mut b = build(
            &[("s", Mic), ("g", Gain), ("o", Out)],
            &[("s", "g"), ("g", "o")],
            &[],
        );
        set_matrix(&mut b, "s", "g", &matrix);
        add(format!("{name}: input to tool"), b);

        let mut c = build(
            &[("s", Mic), ("g", Gain), ("o", Out)],
            &[("s", "g"), ("g", "o")],
            &[],
        );
        set_matrix(&mut c, "g", "o", &matrix);
        add(format!("{name}: tool to output"), c);

        let mut d = build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o")],
            &[],
        );
        set_matrix(&mut d, "s", "m", &matrix);
        add(format!("{name}: input to Mixer"), d);

        let mut e = build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o")],
            &[],
        );
        set_matrix(&mut e, "m", "o", &matrix);
        add(format!("{name}: Mixer to output"), e);

        let mut f = build(
            &[("s", Mic), ("o", Out), ("q", Out)],
            &[("s", "o"), ("s", "q")],
            &[],
        );
        set_matrix(&mut f, "s", "o", &matrix);
        set_matrix(&mut f, "s", "q", &[1.0, 0.0, 0.0, 1.0]);
        add(format!("{name}: one of two outputs"), f);

        let mut g = build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("s", "m"), ("m", "n"), ("p", "n"), ("n", "o")],
            &[],
        );
        set_matrix(&mut g, "m", "n", &matrix);
        add(format!("{name}: between connected Mixers"), g);
    }

    // Mono and stereo mixed matrices: 1 to 2 and 2 to 1.
    for (name, matrix) in [
        ("mono to both", [1.0f32, 1.0]),
        ("mono to left", [1.0, 0.0]),
        ("mono uneven", [0.3, 0.7]),
    ] {
        let mut a = new_session(vec![node("s", Mic, 1), node("o", Out, 2)]);
        connect(&mut a, "s", "o");
        set_matrix(&mut a, "s", "o", &matrix);
        add(format!("{name}: 1 to 2"), a);
    }
    for (name, matrix) in [
        ("average", [0.5f32, 0.5]),
        ("left", [1.0, 0.0]),
        ("sum", [1.0, 1.0]),
        ("uneven", [0.2, 0.8]),
    ] {
        let mut a = new_session(vec![node("s", Mic, 2), node("o", Out, 1)]);
        connect(&mut a, "s", "o");
        set_matrix(&mut a, "s", "o", &matrix);
        add(format!("{name}: 2 to 1"), a);
    }

    // A custom matrix on a connection whose far end is a mono plugin card
    // (the engine resizes chain widths; the matrix must still mean the same).
    {
        let mut a = new_session(vec![
            node("s", Mic, 2),
            node("x", Plugin, 1),
            node("o", Out, 2),
        ]);
        connect(&mut a, "s", "x");
        connect(&mut a, "x", "o");
        set_matrix(&mut a, "s", "x", &[0.7, 0.3]);
        set_matrix(&mut a, "x", "o", &[0.9, 0.1]);
        add("custom matrices around a mono plugin".to_owned(), a);
    }

    // channelMode of a stereo input device, alone, with a matrix, with
    // another input and with the device off or bypassed.
    for mode in ["stereo", "mono", "left", "right"] {
        let mut a = build(&[("s", Mic), ("o", Out)], &[("s", "o")], &[]);
        find_mut(&mut a, "s")
            .parameters
            .insert("channelMode".into(), serde_json::json!(mode));
        add(format!("channelMode {mode}"), a.clone());

        let mut b = a.clone();
        set_matrix(&mut b, "s", "o", &[0.0, 1.0, 1.0, 0.0]);
        add(format!("channelMode {mode}, swapped matrix"), b);

        let mut c = build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o")],
            &[],
        );
        find_mut(&mut c, "s")
            .parameters
            .insert("channelMode".into(), serde_json::json!(mode));
        add(format!("channelMode {mode}, in a Mixer"), c.clone());

        let mut d = c.clone();
        set_flags(&mut d, "s", true, true);
        add(format!("channelMode {mode}, bypassed in a Mixer"), d);

        let mut e = c.clone();
        set_flags(&mut e, "s", false, false);
        add(format!("channelMode {mode}, off in a Mixer"), e);

        let mut f = build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("s", "m"), ("m", "n"), ("p", "n"), ("n", "o")],
            &[],
        );
        find_mut(&mut f, "s")
            .parameters
            .insert("channelMode".into(), serde_json::json!(mode));
        add(format!("channelMode {mode}, in connected Mixers"), f);
    }

    // Disabled connections: a route whose only link is disabled, a disabled
    // branch of a fan-out, a disabled Mixer input, a break in a chain.
    {
        let mut a = build(&[("s", Mic), ("o", Out)], &[("s", "o")], &[]);
        disable(&mut a, "s", "o");
        add("only connection disabled".to_owned(), a);

        let mut b = build(
            &[("s", Mic), ("o", Out), ("q", Out)],
            &[("s", "o"), ("s", "q")],
            &[],
        );
        disable(&mut b, "s", "q");
        add("one fan-out branch disabled".to_owned(), b);

        let mut c = build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o")],
            &[],
        );
        disable(&mut c, "p", "m");
        add("one Mixer input disabled".to_owned(), c);

        let mut d = build(
            &[("s", Mic), ("g", Gain), ("h", Gain), ("o", Out)],
            &[("s", "g"), ("g", "h"), ("h", "o")],
            &[],
        );
        disable(&mut d, "g", "h");
        add("a chain broken in the middle".to_owned(), d);

        let mut e = build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("s", "m"), ("m", "n"), ("p", "n"), ("n", "o")],
            &[],
        );
        disable(&mut e, "m", "n");
        add("connected Mixers, link between them disabled".to_owned(), e);

        let mut f = build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("s", "m"), ("m", "n"), ("p", "n"), ("n", "o")],
            &[],
        );
        disable(&mut f, "p", "n");
        add("connected Mixers, second input disabled".to_owned(), f);

        let mut g = build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out), ("q", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o"), ("m", "q")],
            &[],
        );
        disable(&mut g, "m", "q");
        add("Mixer, one output link disabled".to_owned(), g);

        let mut h = build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o")],
            &[],
        );
        disable(&mut h, "s", "m");
        disable(&mut h, "p", "m");
        add("both Mixer inputs disabled".to_owned(), h);
    }
    cases
}

pub const LAYER_F_GRAPHS: usize = 119;

/// Every graph of the layer, named.
pub fn sessions() -> Vec<(String, Session)> {
    cases()
        .into_iter()
        .map(|case| (case.name, case.session))
        .collect()
}

#[test]
fn widths_matrices_channel_modes_and_disabled_connections() {
    let cases = cases();
    let mut played = 0;
    let mut refused = Vec::new();
    for case in &cases {
        assert!(
            ui_buildable(&case.session),
            "{}: not a graph the UI can build: {}",
            case.name,
            describe(&case.session)
        );
        match judge(&case.session) {
            Judgement::Played { .. } => played += 1,
            Judgement::Refused { entries, .. } => {
                refused.push(format!("{} -> {entries:?}", case.name))
            }
            Judgement::Failed(failure) => panic!(
                "{}: {failure:?}\n   {}\n{}",
                case.name,
                describe(&case.session),
                serde_json::to_string(&case.session).unwrap()
            ),
        }
    }
    println!(
        "layer f: {} graphs, {played} played, {} refused with a known gap: {refused:?}",
        cases.len(),
        refused.len()
    );
    assert_eq!(cases.len(), LAYER_F_GRAPHS);
}

/// Findings pinned to their exact numbers, today and as decided. Each fails
/// both ways: when the engine changes (the test says which number moved) and
/// when the decided value is reached (delete the pin, the matrix then judges
/// the shape).
mod pins {
    use super::*;
    use crate::harness::{drive_all, play_multi, play_single};

    fn last(session: &Session, id: &str) -> Vec<f32> {
        let drive = drive_all(session);
        let run = play_multi(session, &drive).expect("plays");
        run.last()[id].iter().map(|c| c[c.len() - 1]).collect()
    }

    fn two(session: &Session) -> (Vec<f32>, Vec<f32>) {
        (drive_all(session).values, last(session, "o"))
    }

    fn assert_exactly(got: &[f32], want: &[f32], what: &str) {
        assert_eq!(got.len(), want.len(), "{what}: channels");
        for (index, (got, want)) in got.iter().zip(want).enumerate() {
            assert!(
                (got - want).abs() <= 1.0e-6,
                "{what} ch{index}: got {got}, pinned {want}"
            );
        }
    }

    /// F24: a tool declared mono straight after a stereo one keeps the two
    /// channels. Decided (GRAPH-03, Q5): both channels carry 0.5 L + 0.5 R.
    /// Built in the UI by `insertDraftProcessor` (draft.ts:1517), which copies
    /// the source port's width.
    #[test]
    fn f24_a_mono_tool_after_a_stereo_tool_keeps_both_channels() {
        let mut session = new_session(vec![
            node("s", Mic, 2),
            node("g", Gain, 2),
            node("h", Gain, 1),
            node("o", Out, 2),
        ]);
        for (from, to) in [("s", "g"), ("g", "h"), ("h", "o")] {
            connect(&mut session, from, to);
        }
        assert!(ui_buildable(&session));
        let (levels, out) = two(&session);
        let mixed = 0.5 * (levels[0] + levels[1]);
        assert_exactly(&out, &levels, "F24 today (left and right kept)");
        assert!(
            (out[0] - mixed).abs() > 1.0e-3,
            "the decided value is reached: delete this pin"
        );
    }

    /// F24, the Input Switch form (seed 33): a mono switch with a stereo input,
    /// then a stereo tool, keeps left and right.
    #[test]
    fn f24_a_mono_input_switch_before_a_stereo_tool_keeps_both_channels() {
        let mut session = new_session(vec![
            node("s", Mic, 2),
            node("w", NodeKind::InputSwitch, 1),
            node("g", Gain, 2),
            node("o", Out, 2),
        ]);
        for (from, to) in [("s", "w.a"), ("w", "g"), ("g", "o")] {
            connect(&mut session, from, to);
        }
        let (levels, out) = two(&session);
        let mixed = 0.5 * (levels[0] + levels[1]);
        assert_exactly(&out, &levels, "F24 Input Switch today");
        assert!(
            (out[0] - mixed).abs() > 1.0e-3,
            "the decided value is reached: delete this pin"
        );
    }

    /// F24, the Mixer form: a mono Mixer followed by a stereo tool.
    #[test]
    fn f24_a_mono_mixer_before_a_stereo_tool_keeps_both_channels() {
        let mut session = new_session(vec![
            node("s", Mic, 2),
            node("m", Mixer, 1),
            node("g", Gain, 2),
            node("o", Out, 2),
        ]);
        for (from, to) in [("s", "m"), ("m", "g"), ("g", "o")] {
            connect(&mut session, from, to);
        }
        assert!(ui_buildable(&session));
        let (levels, out) = two(&session);
        let mixed = 0.5 * (levels[0] + levels[1]);
        assert_exactly(&out, &levels, "F24 Mixer today");
        assert!(
            (out[0] - mixed).abs() > 1.0e-3,
            "the decided value is reached: delete this pin"
        );
    }

    /// F25: the single-chain compiler plays an input to an output that no
    /// connection reaches. Decided (I2): no route, so no sound.
    #[test]
    fn f25_single_chain_plays_an_unconnected_input_to_an_unconnected_output() {
        let session = new_session(vec![node("s", Mic, 2), node("o", Out, 2)]);
        let drive = drive_all(&session);
        let run = play_single(&session, &drive).expect("the single-chain compiler accepts it");
        let out: Vec<f32> = run.last()["o"].iter().map(|c| c[c.len() - 1]).collect();
        assert_exactly(&out, &drive.values, "F25 today (the input is audible)");
    }

    /// F29 (fixed in the engine): a bypassed input followed by a Recorder and
    /// two Mixers is silent, with and without the Recorder (it used to sound
    /// through the Recorder).
    #[test]
    fn f29_a_bypassed_input_followed_by_a_recorder_is_silent() {
        let build_it = |recorder: bool| {
            let mut nodes = vec![node("s", Mic, 2)];
            if recorder {
                nodes.push(node("r", NodeKind::Recorder, 2));
            }
            nodes.extend([node("m", Mixer, 2), node("n", Mixer, 2), node("o", Out, 2)]);
            let mut session = new_session(nodes);
            let chain: &[(&str, &str)] = if recorder {
                &[("s", "r"), ("r", "m"), ("m", "n"), ("n", "o")]
            } else {
                &[("s", "m"), ("m", "n"), ("n", "o")]
            };
            for (from, to) in chain {
                connect(&mut session, from, to);
            }
            set_flags(&mut session, "s", true, true);
            session
        };
        let (_, out) = two(&build_it(true));
        assert_exactly(&out, &[0.0, 0.0], "F29: the bypassed input stays silent");
        let (_, silent) = two(&build_it(false));
        assert_exactly(
            &silent,
            &[0.0, 0.0],
            "without the Recorder the bypass works",
        );
    }

    /// F19, F28, W6 (root cause: `compile_path_entry`, lib.rs ~8118): a Recorder
    /// or Output Switch that ends a Mixer's input chain is taken for a capture
    /// input. Probed outcomes, pinned so a change in either direction fails:
    /// it plays with that feed dropped (quirk W6) when the Recorder is off, or
    /// when another feed already walks up to everything above the switch, and
    /// is refused when a Recorder that is on, or a switch, shares its source
    /// with a plain feed.
    #[test]
    fn f33_a_recorder_or_switch_ending_an_input_chain_plays_dropped_or_is_refused() {
        use crate::judge::judge;
        let plays_dropped = |name: &str, session: &Session| match judge(session) {
            Judgement::Played { quirks, .. } => {
                assert!(
                    quirks.contains("W6"),
                    "{name}: plays, dropped (W6): {quirks:?}"
                )
            }
            other => panic!("{name}: {other:?}"),
        };
        let refused_by = |name: &str, session: &Session, entry: &str| match judge(session) {
            Judgement::Refused { entries, .. } => {
                assert!(
                    entries.contains(entry),
                    "{name}: {entry} expected: {entries:?}"
                )
            }
            other => panic!("{name}: {other:?}"),
        };
        let shared = |kind: NodeKind, on: bool, covered: bool| {
            let mut nodes = vec![
                node("s", Mic, 2),
                node("x", kind, 2),
                node("m", Mixer, 2),
                node("o", Out, 2),
            ];
            if covered {
                nodes.push(node("g", NodeKind::Gain, 2));
            }
            let mut session = new_session(nodes);
            connect(&mut session, "s", "x");
            connect(
                &mut session,
                if kind == NodeKind::OutputSwitch {
                    "x.a"
                } else {
                    "x"
                },
                "m",
            );
            if covered {
                connect(&mut session, "s", "g");
                connect(&mut session, "g", "m");
            } else {
                connect(&mut session, "s", "m");
            }
            connect(&mut session, "m", "o");
            set_flags(&mut session, "x", on, false);
            session
        };
        plays_dropped(
            "off Recorder, shared source",
            &shared(NodeKind::Recorder, false, false),
        );
        plays_dropped(
            "Output Switch covered by a Gain feed",
            &shared(NodeKind::OutputSwitch, true, true),
        );
        refused_by(
            "Recorder on, shared source",
            &shared(NodeKind::Recorder, true, false),
            "F19",
        );
        refused_by(
            "Output Switch, shared source",
            &shared(NodeKind::OutputSwitch, true, false),
            "F28",
        );
    }
    /// Seeds 20261231, 65537 and 13 (round 4). Nothing in the session can
    /// sound, so the compiler keeps it as written. An unfed Recorder with two
    /// or more branches plays (the old F21 predicate refused it); an unfed
    /// Output Switch whose side b goes only to an output that is off plays too;
    /// an off tool or Output Switch left dangling on a Recorder that has
    /// another branch is refused (F5, F27), while the same off end on a
    /// Recorder with one branch plays.
    #[test]
    fn unfed_recorders_and_switches_in_a_session_that_cannot_sound() {
        use crate::judge::judge;
        use NodeKind::{OutputSwitch, Pitch, Recorder};
        let played = |name: &str, session: &Session| match judge(session) {
            Judgement::Played { .. } => {}
            other => panic!("{name}: should play: {other:?}"),
        };
        let refused_by = |name: &str, session: &Session, entry: &str| match judge(session) {
            Judgement::Refused { entries, .. } => {
                assert!(entries.contains(entry), "{name}: {entry}: {entries:?}")
            }
            other => panic!("{name}: should be refused by {entry}: {other:?}"),
        };
        for on in [true, false] {
            let mut two = build(
                &[("r", Recorder), ("o", Out), ("p", Out)],
                &[("r", "o"), ("r", "p")],
                &[],
            );
            set_flags(&mut two, "r", on, false);
            played("unfed Recorder, two outputs", &two);
        }
        let mut switch = build(
            &[("x", OutputSwitch), ("o", Out)],
            &[("x.b", "o")],
            &[("o", false, false)],
        );
        played("unfed Output Switch, side b into an off output", &switch);
        set_flags(&mut switch, "o", true, false);
        refused_by("unfed Output Switch, side b into an output", &switch, "F21");
        let mut tool = build(
            &[("r", Recorder), ("y", Out), ("p", Pitch)],
            &[("r", "y"), ("r", "p")],
            &[("p", false, false)],
        );
        refused_by("unfed Recorder, an output and an off tool", &tool, "F5");
        tool = build(
            &[("r", Recorder), ("p", Pitch), ("y", Out)],
            &[("r", "p"), ("p", "y")],
            &[("p", false, false)],
        );
        played("unfed Recorder, an off tool before the output", &tool);
        let lone = build(
            &[
                ("s", Mic),
                ("r", Recorder),
                ("x", OutputSwitch),
                ("n", NodeKind::InputSwitch),
                ("o", Out),
            ],
            &[("s", "r"), ("r", "x"), ("s", "n.a"), ("n", "o")],
            &[("s", false, false), ("x", false, false)],
        );
        played("a Recorder with one branch, an off Output Switch", &lone);
    }
    /// Seed 99999 (round 4): an off tool beside the generator's only live
    /// connection is left out first, so the generator still has one
    /// connection and meets the mono Gain (F23).
    #[test]
    fn f23_ignores_an_off_branch_beside_the_generators_live_connection() {
        use crate::judge::judge;
        use NodeKind::{Instrument, SpeechDenoise};
        let mut session = new_session(vec![
            node("s", Instrument, 2),
            node("t", Gain, 1),
            node("x", SpeechDenoise, 2),
            node("w", NodeKind::InputSwitch, 2),
            node("o", Out, 2),
        ]);
        for (a, b) in [("s", "x"), ("s", "t"), ("t", "w.b"), ("w", "o")] {
            connect(&mut session, a, b);
        }
        set_flags(&mut session, "x", false, false);
        match judge(&session) {
            Judgement::Refused { entries, .. } => assert!(entries.contains("F23"), "{entries:?}"),
            other => panic!("F23 expected: {other:?}"),
        }
        // A live second connection makes the route play (seed 33).
        let mut live = new_session(vec![
            node("s", NodeKind::Instrument, 2),
            node("t", Gain, 1),
            node("o", Out, 2),
            node("y", Out, 2),
        ]);
        for (a, b) in [("s", "y"), ("s", "t"), ("t", "o")] {
            connect(&mut live, a, b);
        }
        assert!(
            matches!(judge(&live), Judgement::Played { .. }),
            "{}",
            describe(&live)
        );
    }
    /// Seed 40006 (round 4): two mics, each through a Recorder, into one Mixer
    /// that is off with nothing after it. The compiler finds no active Mixer,
    /// takes the path as direct and needs one source (F7). With one Recorder
    /// the route plays.
    #[test]
    fn f7_an_off_mixer_behind_two_recorders_is_refused_and_behind_one_plays() {
        use crate::judge::judge;
        use NodeKind::Recorder;
        let build_with = |two: bool| {
            let mut nodes = vec![
                node("a", Mic, 2),
                node("r", Recorder, 1),
                node("m", Mixer, 2),
            ];
            let mut links = vec![("a", "r"), ("r", "m")];
            if two {
                nodes.push(node("b", Mic, 2));
                nodes.push(node("q", Recorder, 1));
                links.extend([("b", "q"), ("q", "m")]);
            }
            let mut session = new_session(nodes);
            for (from, to) in links {
                connect(&mut session, from, to);
            }
            set_flags(&mut session, "m", false, false);
            session
        };
        match judge(&build_with(true)) {
            Judgement::Refused { entries, .. } => assert!(entries.contains("F7"), "{entries:?}"),
            other => panic!("F7 expected: {other:?}"),
        }
        assert!(matches!(
            judge(&build_with(false)),
            Judgement::Played { .. }
        ));
    }

    /// Seed 0xdeadbeef (round 4): `s -> Gain(1) -> {Recorder(1) off, Gain(2)} ->
    /// Mixer -> out` is refused although `s -> Gain(1) -> Gain(2) -> Mixer`
    /// and the same shape with every width 2 both play (F36).
    #[test]
    fn f36_a_mono_then_stereo_chain_with_an_off_branch_is_refused() {
        use crate::judge::judge;
        use NodeKind::Recorder;
        let shape = |mono: u8, tap: bool| {
            let mut nodes = vec![
                node("s", Mic, 2),
                node("g", Gain, mono),
                node("h", Gain, 2),
                node("m", Mixer, 2),
                node("o", Out, 2),
            ];
            let mut links = vec![("s", "g"), ("g", "h"), ("h", "m"), ("m", "o")];
            if tap {
                nodes.push(node("r", Recorder, mono));
                links.push(("g", "r"));
            }
            let mut session = new_session(nodes);
            for (from, to) in links {
                connect(&mut session, from, to);
            }
            if tap {
                set_flags(&mut session, "r", false, false);
            }
            session
        };
        match judge(&shape(1, true)) {
            Judgement::Refused { entries, .. } => assert!(entries.contains("F36"), "{entries:?}"),
            other => panic!("F36 expected: {other:?}"),
        }
        for (name, session) in [
            ("without the off branch", shape(1, false)),
            ("all stereo, with the off branch", shape(2, true)),
        ] {
            assert!(
                matches!(judge(&session), Judgement::Played { .. }),
                "{name}: {}",
                describe(&session)
            );
        }
    }
    /// Seed 0xc0ffee at scale 4 and above (case 1525): a stereo Plugin card
    /// followed by a mono one, in one run of tools, is refused (F37), through a
    /// Gain too; a tap between them, equal widths, or two Mixers play.
    #[test]
    fn f37_two_plugin_cards_of_different_widths_in_one_run() {
        use crate::judge::judge;
        let chain = |first: u8, second: u8, tap: bool, middle: Option<NodeKind>| {
            let mut nodes = vec![
                node("s", Mic, 2),
                node("a", Plugin, first),
                node("b", Plugin, second),
                node("o", Out, 2),
            ];
            let mut links = vec![("s", "a"), ("b", "o")];
            match middle {
                Some(kind) => {
                    nodes.push(node("g", kind, 2));
                    links.extend([("a", "g"), ("g", "b")]);
                }
                None => links.push(("a", "b")),
            }
            if tap {
                nodes.push(node("p", Out, 2));
                links.push(("a", "p"));
            }
            let mut session = new_session(nodes);
            for (from, to) in links {
                connect(&mut session, from, to);
            }
            session
        };
        for (name, session) in [
            ("2 then 1", chain(2, 1, false, None)),
            ("1 then 2", chain(1, 2, false, None)),
            ("2, Gain, 1", chain(2, 1, false, Some(Gain))),
        ] {
            match judge(&session) {
                Judgement::Refused { entries, .. } => {
                    assert!(entries.contains("F37"), "{name}: {entries:?}")
                }
                other => panic!("{name}: F37 expected: {other:?}"),
            }
        }
        for (name, session) in [
            ("2 then 2", chain(2, 2, false, None)),
            ("1 then 1", chain(1, 1, false, None)),
            ("2 then 1 with a tap between", chain(2, 1, true, None)),
        ] {
            assert!(
                matches!(judge(&session), Judgement::Played { .. }),
                "{name}: {}",
                describe(&session)
            );
        }
    }
    /// Seed 0x0a0d10fe at scale 10 (case 1417): `Mic -> {Gain, Output Switch
    /// (mono)} -> Mixer` is accepted and then fails every block; the same
    /// route with a stereo switch plays (F32, no Recorder needed).
    #[test]
    fn f32_a_mono_switch_into_a_stereo_mixer_with_a_shared_source() {
        use crate::judge::judge;
        let shape = |switch: u8| {
            let mut session = new_session(vec![
                node("s", Mic, 2),
                node("g", Gain, 2),
                node("x", NodeKind::OutputSwitch, switch),
                node("m", Mixer, 2),
                node("o", Out, 1),
            ]);
            for (a, b) in [("s", "g"), ("s", "x"), ("g", "m"), ("x.b", "m"), ("m", "o")] {
                connect(&mut session, a, b);
            }
            session
        };
        match judge(&shape(1)) {
            Judgement::Refused { entries, .. } => assert!(entries.contains("F32"), "{entries:?}"),
            other => panic!("F32 expected: {other:?}"),
        }
        assert!(matches!(judge(&shape(2)), Judgement::Played { .. }));
    }
    /// Round 4 sweep (seeds 645974, 741002, 527189, 630136), one pin each.
    #[test]
    fn narrow_switches_and_dead_branches_in_a_session_that_cannot_sound() {
        use crate::judge::judge;
        use NodeKind::{AudioFile, OutputSwitch, VirtualCaptureSink};
        let refused_by = |name: &str, session: &Session, entry: &str| match judge(session) {
            Judgement::Refused { entries, .. } => {
                assert!(entries.contains(entry), "{name}: {entry}: {entries:?}")
            }
            other => panic!("{name}: should be refused by {entry}: {other:?}"),
        };
        // F34: a mono Output Switch nothing feeds fails every block, into a
        // mono output or a virtual capture sink as into a stereo output.
        for (name, kind) in [("output", Out), ("capture sink", VirtualCaptureSink)] {
            let mut session = new_session(vec![node("x", OutputSwitch, 1), node("o", kind, 1)]);
            connect(&mut session, "x.a", "o");
            refused_by(name, &session, "F34");
        }
        let mut stereo = new_session(vec![node("x", OutputSwitch, 2), node("o", Out, 1)]);
        connect(&mut stereo, "x.a", "o");
        assert!(matches!(judge(&stereo), Judgement::Played { .. }));
        // F23: a file into an off mono Gain into an off output is refused.
        let mut dead = new_session(vec![
            node("s", AudioFile, 2),
            node("t", Gain, 1),
            node("o", Out, 2),
        ]);
        connect(&mut dead, "s", "t");
        connect(&mut dead, "t", "o");
        set_flags(&mut dead, "t", false, false);
        set_flags(&mut dead, "o", false, false);
        refused_by("file into dead branch", &dead, "F23");
        // F32: an off source, a mono Output Switch, a stereo Mixer.
        let mut narrow = new_session(vec![
            node("s", Mic, 2),
            node("x", OutputSwitch, 1),
            node("m", Mixer, 2),
            node("o", Out, 1),
        ]);
        connect(&mut narrow, "s", "x");
        connect(&mut narrow, "x.a", "m");
        connect(&mut narrow, "m", "o");
        set_flags(&mut narrow, "s", false, false);
        refused_by("narrow switch, off source", &narrow, "F32");
    }
}

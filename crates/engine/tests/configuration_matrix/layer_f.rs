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
//! API-only; see finding F22.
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

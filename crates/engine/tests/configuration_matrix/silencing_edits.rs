//! WP4 stage 4b, review round 3 (item 1): a delay line never plays sound it
//! recorded while its feed was silent.
//!
//! Every way a user can silence a route, in every place it can sit, is switched
//! on by one live replacement and off again by another. The microphone is noise
//! throughout. A replacement graph starts with empty lines, so for one delay
//! length after the restoring edit nothing may come out of the dry copy, and
//! the wet copy (a new Limiter) is empty for as long; any frame there is sound
//! that was recorded while the route was silent.
//!
//! The runs go through the product's own dispatch (two Mixers, so the connected
//! compiler is chosen by the session) and through the forced connected entry.
use audiorouter_domain::{NodeKind, Session};
use NodeKind::{Gain, Limiter, Mixer, Mute, OutputSwitch, PhysicalInput as Mic, Volume};

use crate::differential::{fanout_trace, noise_drive, Event};
use crate::gaps::build;
use crate::graph::{find_mut, set_flags, set_mixer_volume};
use crate::harness::FRAMES;

/// The Limiter's lookahead at its defaults.
const LIMITER: usize = 240;

/// Where the silencer sits.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// Before the source splits into the dry and the processed copy.
    Trunk,
    /// On the dry copy, before the Mixer.
    Dry,
    /// On the processed copy, after the Limiter.
    Wet,
    /// After the Mixer that joins the copies.
    After,
}

/// How the route is silenced.
#[derive(Clone, Copy, Debug)]
enum How {
    MuteTool,
    VolumeZero,
    ZeroedMatrix,
    OutputSwitchOff,
}

/// `s` splits into a dry copy and one through a Limiter that meet in `m1`;
/// `m1` feeds `m2`, which feeds the output `o`. `silencer` is a node of the
/// kind `how` needs placed at `place`.
fn layout(how: How, place: Place) -> (Session, Session) {
    let kind = match how {
        How::MuteTool => Mute,
        How::VolumeZero => Volume,
        How::ZeroedMatrix => Gain,
        How::OutputSwitchOff => OutputSwitch,
    };
    let out = |id: &str| {
        if matches!(how, How::OutputSwitchOff) {
            format!("{id}.a")
        } else {
            id.to_owned()
        }
    };
    let mut nodes = vec![
        ("s", Mic),
        ("t", Limiter),
        ("m1", Mixer),
        ("m2", Mixer),
        ("o", NodeKind::PhysicalOutput),
        ("x", kind),
    ];
    let x = out("x");
    let links: Vec<(String, String)> = match place {
        Place::Trunk => vec![
            ("s", "x"),
            (x.as_str(), "m1"),
            (x.as_str(), "t"),
            ("t", "m1"),
            ("m1", "m2"),
            ("m2", "o"),
        ],
        Place::Dry => vec![
            ("s", "x"),
            (x.as_str(), "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("m1", "m2"),
            ("m2", "o"),
        ],
        Place::Wet => vec![
            ("s", "m1"),
            ("s", "t"),
            ("t", "x"),
            (x.as_str(), "m1"),
            ("m1", "m2"),
            ("m2", "o"),
        ],
        Place::After => vec![
            ("s", "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("m1", "x"),
            (x.as_str(), "m2"),
            ("m2", "o"),
        ],
    }
    .into_iter()
    .map(|(a, b)| (a.to_owned(), b.to_owned()))
    .collect();
    let refs: Vec<(&str, &str)> = links
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    nodes.sort_by_key(|(id, _)| *id);
    let normal = build(&nodes, &refs, &[]);
    let mut silenced = normal.clone();
    match how {
        How::MuteTool => {
            find_mut(&mut silenced, "x")
                .parameters
                .insert("muted".into(), serde_json::json!(true));
        }
        How::VolumeZero => {
            find_mut(&mut silenced, "x")
                .parameters
                .insert("percent".into(), serde_json::json!(0.0));
        }
        How::ZeroedMatrix => {
            for edge in &mut silenced.edges {
                if edge.source_node.as_str() == "x" {
                    edge.matrix.fill(0.0);
                }
            }
        }
        How::OutputSwitchOff => set_flags(&mut silenced, "x", false, false),
    }
    (normal, silenced)
}

/// The same, silenced by a Mixer slider or a disabled Mixer, with no silencer
/// node: `(session, silenced)`.
fn mixer_layout(edit: fn(&mut Session)) -> (Session, Session) {
    let normal = build(
        &[
            ("s", Mic),
            ("t", Limiter),
            ("m1", Mixer),
            ("m2", Mixer),
            ("o", NodeKind::PhysicalOutput),
        ],
        &[
            ("s", "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("m1", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    let mut silenced = normal.clone();
    edit(&mut silenced);
    (normal, silenced)
}

/// Plays `normal`, silences it at `off`, restores it at `back`, through the
/// product's dispatch or the forced connected entry, and returns output `o`.
fn play(normal: &Session, silenced: &Session, connected: bool) -> (Vec<f32>, usize) {
    let (off, back) = (4, 12);
    let drive = noise_drive(normal);
    let trace = fanout_trace(
        normal,
        &drive,
        connected,
        &[
            (off, Event::Replace(silenced.clone())),
            (back, Event::Replace(normal.clone())),
        ],
    )
    .unwrap_or_else(|error| panic!("the session did not play: {error}"));
    assert!(
        trace.replaced.iter().all(Result::is_ok),
        "a replacement was refused: {:?}",
        trace.replaced
    );
    (trace.run.stream("o").expect("output o").remove(0), back)
}

fn assert_no_recorded_sound_returns(label: &str, normal: &Session, silenced: &Session) {
    for connected in [false, true] {
        let (output, back) = play(normal, silenced, connected);
        let window = back * FRAMES..back * FRAMES + LIMITER;
        let leaked = output[window.clone()]
            .iter()
            .position(|sample| *sample != 0.0);
        assert!(
            leaked.is_none(),
            "{label} (forced connected: {connected}): sound recorded while silent came out at \
             frame {} after the restoring edit",
            leaked.unwrap_or(0)
        );
        // The route does play again afterwards (the test is not vacuous).
        let later = &output[window.end + 4 * FRAMES..];
        assert!(
            later.iter().any(|sample| sample.abs() > 1e-4),
            "{label} (forced connected: {connected}): the route never played again"
        );
    }
}

#[test]
fn no_silencing_method_in_any_place_lets_recorded_sound_return() {
    for how in [
        How::MuteTool,
        How::VolumeZero,
        How::ZeroedMatrix,
        How::OutputSwitchOff,
    ] {
        for place in [Place::Trunk, Place::Dry, Place::Wet, Place::After] {
            let (normal, silenced) = layout(how, place);
            assert_no_recorded_sound_returns(&format!("{how:?} at {place:?}"), &normal, &silenced);
        }
    }
}

#[test]
fn a_mixer_slider_or_a_disabled_mixer_lets_no_recorded_sound_return() {
    type Edit = (&'static str, fn(&mut Session));
    let cases: [Edit; 4] = [
        ("slider of the dry feed", |session| {
            set_mixer_volume(session, "m1", "s", 0.0)
        }),
        ("slider of the processed feed", |session| {
            set_mixer_volume(session, "m1", "t", 0.0)
        }),
        ("slider of the downstream Mixer", |session| {
            set_mixer_volume(session, "m2", "m1", 0.0)
        }),
        ("the downstream Mixer disabled", |session| {
            set_flags(session, "m2", false, false)
        }),
    ];
    for (label, edit) in cases {
        let (normal, silenced) = mixer_layout(edit);
        assert_no_recorded_sound_returns(label, &normal, &silenced);
    }
}

/// An Input Switch whose selected side moves by a replacement: the side that
/// was not selected has been recording its source all along.
#[test]
fn an_input_switch_moved_by_a_replacement_lets_no_recorded_sound_return() {
    let normal = build(
        &[
            ("s", Mic),
            ("t", Limiter),
            ("w", NodeKind::InputSwitch),
            ("m2", Mixer),
            ("o", NodeKind::PhysicalOutput),
        ],
        &[
            ("s", "w.a"),
            ("s", "t"),
            ("t", "w.b"),
            ("w", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    let mut silenced = normal.clone();
    find_mut(&mut silenced, "w")
        .parameters
        .insert("selected".into(), serde_json::json!("b"));
    assert_no_recorded_sound_returns("Input Switch moved to b and back", &normal, &silenced);
}

/// A muted side-chain key must empty the delay lines the keyed plugin's output
/// reaches: the stand-in plugin mixes a quarter of its key into its output, so
/// the line of that feed holds sound that came from the key.
#[test]
fn a_muted_side_chain_key_empties_the_lines_it_reaches() {
    use crate::graph::{connect, new_session, node};
    use audiorouter_domain::{Port, PortDirection};
    let mut session = new_session(vec![
        node("s", Mic, 2),
        node("k", Mic, 2),
        node("keyed", NodeKind::Plugin, 2),
        node("t", Limiter, 2),
        node("m", Mixer, 2),
        node("o", NodeKind::PhysicalOutput, 2),
    ]);
    find_mut(&mut session, "keyed").ports.push(Port {
        name: "sidechain".into(),
        direction: PortDirection::Input,
        channels: 2,
    });
    connect(&mut session, "s", "keyed");
    connect(&mut session, "k", "keyed.sidechain");
    connect(&mut session, "keyed", "m");
    connect(&mut session, "s", "t");
    connect(&mut session, "t", "m");
    connect(&mut session, "m", "o");
    // Only the key makes sound; the microphone `s` is silent.
    let columns = crate::oracle::columns(&session);
    let mut drive = noise_drive(&session);
    drive.values = columns
        .iter()
        .map(|column| {
            if column.node.as_str() == "k" {
                0.01
            } else {
                0.0
            }
        })
        .collect();
    let mute_at = 8;
    let trace = fanout_trace(
        &session,
        &drive,
        true,
        &[(mute_at, Event::MuteInput("k".into(), true))],
    )
    .expect("plays");
    let out = trace.run.stream("o").expect("o").remove(0);
    let before = out[(mute_at - 4) * FRAMES..mute_at * FRAMES]
        .iter()
        .filter(|sample| sample.abs() > 1e-7)
        .count();
    assert!(before > 0, "the key makes sound before the mute");
    let leaked = out[mute_at * FRAMES..]
        .iter()
        .position(|sample| sample.abs() > 1e-7);
    assert!(
        leaked.is_none(),
        "sound that came from the muted key played {} frames after the mute",
        leaked.unwrap_or(0)
    );
}

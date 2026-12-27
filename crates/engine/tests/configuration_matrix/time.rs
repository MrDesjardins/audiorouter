//! Time (review item B6): every block the engine delivers is the block that
//! belongs to its quantum. The sources carry a different level in every
//! quantum (`harness::counted`), so a block that is repeated, dropped,
//! reordered or late arrives with the wrong level, which the constants of the
//! other layers cannot show (a repeated block of a constant is the same
//! constant). Each layout is played by every compiler that accepts it, and
//! every quantum of every output channel is held to the model.
use audiorouter_domain::{NodeKind, Session};

use crate::gaps::build;
use crate::graph::{connect, new_session, node};
use crate::harness::{
    counted, drive_all, play_multi, play_single, Drive, Outputs, Run, Signal, FRAMES,
};
use crate::oracle::{columns, evaluate, Model, Rules};
use crate::verdict::observed_ids;

use NodeKind::{
    Gain, InputSwitch, Mixer, OutputSwitch, PhysicalInput as Mic, PhysicalOutput as Out, Recorder,
};

/// One layout: a name and the session. Every capture source is driven.
#[allow(clippy::vec_init_then_push)] // a list read top to bottom, one layout per push
fn layouts() -> Vec<(&'static str, Session)> {
    let mut layouts = Vec::new();
    layouts.push((
        "straight",
        build(&[("s", Mic), ("o", Out)], &[("s", "o")], &[]),
    ));
    layouts.push((
        "a tool",
        build(
            &[("s", Mic), ("g", Gain), ("o", Out)],
            &[("s", "g"), ("g", "o")],
            &[],
        ),
    ));
    layouts.push((
        "one Mixer",
        build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o")],
            &[],
        ),
    ));
    layouts.push((
        "one Mixer, one input",
        build(
            &[("s", Mic), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("m", "o")],
            &[],
        ),
    ));
    layouts.push((
        "two connected Mixers",
        build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("s", "m"), ("p", "m"), ("m", "n"), ("n", "o")],
            &[],
        ),
    ));
    layouts.push((
        "three connected Mixers",
        build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("q", Mic),
                ("m", Mixer),
                ("n", Mixer),
                ("r", Mixer),
                ("o", Out),
            ],
            &[
                ("s", "m"),
                ("p", "m"),
                ("m", "n"),
                ("q", "n"),
                ("n", "r"),
                ("r", "o"),
            ],
            &[],
        ),
    ));
    layouts.push((
        "tools between connected Mixers",
        build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("m", Mixer),
                ("g", Gain),
                ("n", Mixer),
                ("o", Out),
            ],
            &[("s", "m"), ("p", "m"), ("m", "g"), ("g", "n"), ("n", "o")],
            &[],
        ),
    ));
    layouts.push((
        "a Mixer fanned out to two outputs",
        build(
            &[("s", Mic), ("p", Mic), ("m", Mixer), ("o", Out), ("q", Out)],
            &[("s", "m"), ("p", "m"), ("m", "o"), ("m", "q")],
            &[],
        ),
    ));
    layouts.push((
        "an Input Switch",
        build(
            &[("s", Mic), ("p", Mic), ("w", InputSwitch), ("o", Out)],
            &[("s", "w.a"), ("p", "w.b"), ("w", "o")],
            &[],
        ),
    ));
    layouts.push((
        "an Input Switch and a Mixer",
        build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("q", Mic),
                ("w", InputSwitch),
                ("m", Mixer),
                ("o", Out),
            ],
            &[
                ("s", "w.a"),
                ("p", "w.b"),
                ("w", "m"),
                ("q", "m"),
                ("m", "o"),
            ],
            &[],
        ),
    ));
    // A Recorder that passes the audio on (F29): its own chain in the
    // connected-Mixer compiler, at its own width.
    layouts.push((
        "a Recorder before connected Mixers",
        build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("q", Mic),
                ("r", Recorder),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[
                ("s", "r"),
                ("r", "m"),
                ("p", "m"),
                ("m", "n"),
                ("q", "n"),
                ("n", "o"),
            ],
            &[],
        ),
    ));
    layouts.push((
        "a Recorder passing on to two connected Mixers and a tool",
        build(
            &[
                ("s", Mic),
                ("p", Mic),
                ("r", Recorder),
                ("g", Gain),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[
                ("s", "r"),
                ("r", "g"),
                ("g", "m"),
                ("p", "m"),
                ("m", "n"),
                ("p", "n"),
                ("n", "o"),
            ],
            &[],
        ),
    ));
    // A mono Recorder between stereo neighbours.
    let mut mono = new_session(vec![
        node("s", Mic, 2),
        node("p", Mic, 2),
        node("q", Mic, 2),
        node("r", Recorder, 1),
        node("m", Mixer, 2),
        node("n", Mixer, 2),
        node("o", Out, 2),
    ]);
    for (from, to) in [
        ("s", "r"),
        ("r", "m"),
        ("p", "m"),
        ("m", "n"),
        ("q", "n"),
        ("n", "o"),
    ] {
        connect(&mut mono, from, to);
    }
    layouts.push(("a mono Recorder before connected Mixers", mono));
    let mut outputs = new_session(vec![
        node("s", Mic, 2),
        node("x", OutputSwitch, 2),
        node("o", Out, 2),
    ]);
    connect(&mut outputs, "s", "x");
    connect(&mut outputs, "x.a", "o");
    layouts.push(("an Output Switch", outputs));
    let mut wide = build(
        &[("s", Mic), ("m", Mixer), ("o", Out)],
        &[("s", "m"), ("m", "o")],
        &[],
    );
    // A matrix that swaps the channels must swap them in every quantum.
    wide.edges[0].matrix = vec![0.0, 1.0, 1.0, 0.0];
    layouts.push(("a swapped matrix", wide));
    layouts
}

fn sample_mean(block: &[Vec<f32>], channel: usize) -> (f32, f32, f32) {
    let samples = &block[channel];
    let low = samples.iter().copied().fold(f32::INFINITY, f32::min);
    let high = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    (
        samples.iter().sum::<f32>() / samples.len() as f32,
        low,
        high,
    )
}

/// Holds every quantum of `run` to the model; returns the number of blocks held.
fn hold(name: &str, how: &str, session: &Session, drive: &Drive, run: &Run) -> usize {
    let columns = columns(session);
    let mut model = Model::new(session, Rules::SPEC);
    let mut held = 0;
    for id in observed_ids(session) {
        let expected = model.observed(&id);
        for (quantum, outputs) in run.quanta.iter().enumerate() {
            let Some(block): Option<&Vec<Vec<f32>>> = Outputs::get(outputs, &id) else {
                assert!(
                    !expected.has_audio(),
                    "{name} ({how}): {id} has no block in quantum {quantum}"
                );
                continue;
            };
            let factor = counted(quantum);
            let values: Vec<f32> = drive.values.iter().map(|v| v * factor).collect();
            for (channel, row) in expected.rows.iter().enumerate() {
                let want = evaluate(row, &columns, &values)
                    .unwrap_or_else(|| panic!("{name}: the model cannot predict {id}"))
                    .dc;
                let (mean, low, high) = sample_mean(block, channel);
                let allowed = 3.0e-5 + 5.0e-4 * want.abs();
                assert!(
                    (mean - want).abs() <= allowed && high - low <= 1.0e-6,
                    "{name} ({how}): {id} ch{channel} quantum {quantum}: want {want:.6}, got {mean:.6} \
                     (spread {:.6}); a block was repeated, dropped, reordered or late",
                    high - low
                );
                assert_eq!(block[channel].len(), FRAMES);
                held += 1;
            }
        }
    }
    held
}

pub const BLOCKS_HELD: usize = 1080;
pub const COMPILERS_RUN: usize = 19;

#[test]
fn every_quantum_carries_its_own_block_in_every_compiler_and_mixer_depth() {
    let mut held = 0;
    let mut runs = 0;
    for (name, session) in layouts() {
        let drive = Drive {
            signal: Signal::Counted,
            ..drive_all(&session)
        };
        let run = play_multi(&session, &drive)
            .unwrap_or_else(|error| panic!("{name} does not play: {error}"));
        held += hold(name, "multi-path", &session, &drive, &run);
        runs += 1;
        // The single-chain compiler takes every layout with one input and one
        // output; the rest are refused there by design.
        if let Ok(run) = play_single(&session, &drive) {
            held += hold(name, "single-chain", &session, &drive, &run);
            runs += 1;
        }
    }
    println!("time: {runs} compiler runs, {held} blocks held");
    assert_eq!((runs, held), (COMPILERS_RUN, BLOCKS_HELD));
}

/// The check itself: a run whose blocks were shifted a quantum (late), one that
/// repeated a block, and one that dropped a block are all caught.
fn the_two_connected_mixers() -> (Session, Drive, Run) {
    let (_, session) = layouts()
        .into_iter()
        .find(|(name, _)| *name == "two connected Mixers")
        .unwrap();
    let drive = Drive {
        signal: Signal::Counted,
        ..drive_all(&session)
    };
    let run = play_multi(&session, &drive).unwrap();
    (session, drive, run)
}

#[test]
fn the_genuine_run_passes_the_block_check() {
    let (session, drive, run) = the_two_connected_mixers();
    assert!(hold("two connected Mixers", "self-test", &session, &drive, &run) > 0);
}

#[test]
#[should_panic(expected = "repeated, dropped, reordered or late")]
fn a_block_one_quantum_late_is_caught() {
    let (session, drive, mut run) = the_two_connected_mixers();
    run.quanta.rotate_right(1);
    hold("late", "self-test", &session, &drive, &run);
}

#[test]
#[should_panic(expected = "repeated, dropped, reordered or late")]
fn a_repeated_block_is_caught() {
    let (session, drive, mut run) = the_two_connected_mixers();
    run.quanta[9] = run.quanta[8].clone();
    hold("repeated", "self-test", &session, &drive, &run);
}

#[test]
#[should_panic(expected = "repeated, dropped, reordered or late")]
fn a_dropped_block_is_caught() {
    let (session, drive, mut run) = the_two_connected_mixers();
    run.quanta.remove(9);
    run.quanta.push(run.quanta[22].clone());
    hold("dropped", "self-test", &session, &drive, &run);
}

/// Shapes whose timing cannot be held today because the engine refuses them
/// (a pass-through Recorder on a plain chain, an Output Switch feeding a
/// Mixer beside a shared source). Pinned so that the day they play, the
/// timing check must be extended to them: this test then fails.
#[test]
fn the_timing_of_the_refused_recorder_and_switch_shapes_is_pinned_as_refused() {
    use crate::graph::set_flags;
    use crate::judge::{judge, Judgement};
    let mut passthrough = new_session(vec![
        node("s", Mic, 2),
        node("r", Recorder, 2),
        node("o", Out, 2),
    ]);
    connect(&mut passthrough, "s", "r");
    connect(&mut passthrough, "r", "o");
    let mut switch = new_session(vec![
        node("s", Mic, 2),
        node("x", OutputSwitch, 2),
        node("m", Mixer, 2),
        node("o", Out, 2),
    ]);
    connect(&mut switch, "s", "x");
    connect(&mut switch, "x.a", "m");
    connect(&mut switch, "s", "m");
    connect(&mut switch, "m", "o");
    set_flags(&mut switch, "x", true, false);
    for (name, session, entry) in [
        ("Recorder pass-through", &passthrough, "F19"),
        ("Output Switch before a Mixer", &switch, "F28"),
    ] {
        match judge(session) {
            Judgement::Refused { entries, .. } => assert!(
                entries.contains(entry),
                "{name}: refused for {entry} expected, got {entries:?}"
            ),
            other => panic!(
                "{name} is no longer refused ({other:?}): hold its timing in `layouts` and drop this pin"
            ),
        }
    }
}

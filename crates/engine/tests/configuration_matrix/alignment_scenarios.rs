//! WP4 stage 4b, third review (item 6): more route shapes, played sample by
//! sample. The source is deterministic noise and the Limiter at its defaults
//! is a pure delay of 240 frames for it (see `alignment_runtime`), so every
//! expected output is built from the source's own stream.
//!
//! Shapes: four feeds on one Mixer; one source fanned out to several Mixers
//! and outputs; a Recorder hung on an aligned chain; an Output Switch moved at
//! run time (a replacement). A muted side-chain key and a bypassed plugin are
//! played in `silencing_edits` and `plugin_flags`.
use audiorouter_domain::NodeKind;
use audiorouter_engine::AlignmentRule;
use NodeKind::{Limiter, Mixer, OutputSwitch, PhysicalInput as Mic, PhysicalOutput as Out};

use crate::alignment_runtime::{at, drive, first_difference, source_stream, LIMITER};
use crate::differential::{fanout_trace, Event};
use crate::gaps::build;
use crate::graph::find_mut;
use crate::harness::{with_alignment_rule, Run, FRAMES};

fn play(session: &audiorouter_domain::Session, connected: bool, events: &[(usize, Event)]) -> Run {
    with_alignment_rule(AlignmentRule::SharedSource, || {
        fanout_trace(session, &drive(session), connected, events)
    })
    .unwrap_or_else(|error| panic!("the session did not play: {error}"))
    .run
}

fn channel0(run: &Run, id: &str) -> Vec<f32> {
    run.stream(id)
        .unwrap_or_else(|| panic!("output {id}"))
        .remove(0)
}

#[test]
fn four_feeds_on_one_mixer_arrive_together() {
    // s dry, s through one Limiter, s through two, and an unrelated source u.
    let session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("t1", Limiter),
            ("t2", Limiter),
            ("t3", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "t1"),
            ("t1", "m"),
            ("s", "t2"),
            ("t2", "t3"),
            ("t3", "m"),
            ("u", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let u = source_stream(&session, "u");
    let output = channel0(&play(&session, true, &[]), "o");
    first_difference(
        "four feeds",
        &output,
        |n| 3.0 * at(&s, n, 2 * LIMITER) + at(&u, n, 0),
        0..output.len(),
    )
    .unwrap();
}

#[test]
fn four_feeds_on_connected_mixers_arrive_together_in_the_product_dispatch() {
    let session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("t1", Limiter),
            ("t2", Limiter),
            ("t3", Limiter),
            ("m", Mixer),
            ("m2", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "t1"),
            ("t1", "m"),
            ("s", "t2"),
            ("t2", "t3"),
            ("t3", "m"),
            ("m", "m2"),
            ("u", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let u = source_stream(&session, "u");
    for connected in [false, true] {
        let output = channel0(&play(&session, connected, &[]), "o");
        first_difference(
            &format!("connected {connected}"),
            &output,
            |n| 3.0 * at(&s, n, 2 * LIMITER) + at(&u, n, 0),
            0..output.len(),
        )
        .unwrap();
    }
}

#[test]
fn a_source_fanned_out_to_several_mixers_and_outputs_plays_each_exactly() {
    // m1 and m2 both take s dry and through the Limiter; the processed copy
    // also goes to an output of its own.
    let session = build(
        &[
            ("s", Mic),
            ("t", Limiter),
            ("m1", Mixer),
            ("m2", Mixer),
            ("m3", Mixer),
            ("o1", Out),
            ("o2", Out),
            ("o3", Out),
        ],
        &[
            ("s", "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("s", "m2"),
            ("t", "m2"),
            ("m1", "m3"),
            ("m2", "m3"),
            ("m1", "o1"),
            ("m3", "o2"),
            ("t", "o3"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    for connected in [false, true] {
        let run = play(&session, connected, &[]);
        let o1 = channel0(&run, "o1");
        first_difference(
            &format!("m1 (connected {connected})"),
            &o1,
            |n| 2.0 * at(&s, n, LIMITER),
            0..o1.len(),
        )
        .unwrap();
        // m3 sums m1 and m2, each two copies lined up.
        let o2 = channel0(&run, "o2");
        first_difference(
            &format!("m3 (connected {connected})"),
            &o2,
            |n| 4.0 * at(&s, n, LIMITER),
            0..o2.len(),
        )
        .unwrap();
        // The processed copy alone, on its own output: not waited for.
        let o3 = channel0(&run, "o3");
        first_difference(
            &format!("the tool's own output (connected {connected})"),
            &o3,
            |n| at(&s, n, LIMITER),
            0..o3.len(),
        )
        .unwrap();
    }
}

#[test]
fn a_recorder_on_an_aligned_chain_records_what_the_chain_plays() {
    // The Recorders hang off the Mixer and off the Limiter branch.
    let session = build(
        &[
            ("s", Mic),
            ("t", Limiter),
            ("m1", Mixer),
            ("m2", Mixer),
            ("o", Out),
            ("rm", NodeKind::Recorder),
            ("rt", NodeKind::Recorder),
        ],
        &[
            ("s", "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("m1", "m2"),
            ("m2", "o"),
            ("m2", "rm"),
            ("t", "rt"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    for connected in [false, true] {
        let run = play(&session, connected, &[]);
        for (id, copies) in [("o", 2.0), ("rm", 2.0), ("rt", 1.0)] {
            let heard = channel0(&run, id);
            first_difference(
                &format!("{id} (connected {connected})"),
                &heard,
                |n| copies * at(&s, n, LIMITER),
                0..heard.len(),
            )
            .unwrap();
        }
    }
}

#[test]
fn an_output_switch_moved_by_a_replacement_plays_one_gap_and_no_recorded_sound() {
    // s feeds an Output Switch (side a: the Limiter that joins the Mixer with
    // the dry copy; side b: an output of its own). Moving the switch is a
    // replacement; the Mixer's sound carries the replacement's silent gap and
    // then plays exactly again.
    let normal = build(
        &[
            ("s", Mic),
            ("w", OutputSwitch),
            ("t", Limiter),
            ("m1", Mixer),
            ("m2", Mixer),
            ("o", Out),
            ("p", Out),
        ],
        &[
            ("s", "m1"),
            ("s", "w"),
            ("w.a", "t"),
            ("t", "m1"),
            ("w.b", "p"),
            ("m1", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    let mut moved = normal.clone();
    find_mut(&mut moved, "w")
        .parameters
        .insert("selected".into(), serde_json::json!("b"));
    let s = source_stream(&normal, "s");
    let (at_quantum, back) = (6, 14);
    let run = play(
        &normal,
        false,
        &[
            (at_quantum, Event::Replace(moved)),
            (back, Event::Replace(normal.clone())),
        ],
    );
    let o = channel0(&run, "o");
    first_difference(
        "before the move",
        &o,
        |n| 2.0 * at(&s, n, LIMITER),
        0..at_quantum * FRAMES,
    )
    .unwrap();
    // The replacement starts empty lines: LIMITER frames of silence, and no
    // sound recorded before it plays.
    first_difference(
        "the gap after the move",
        &o,
        |_| 0.0,
        at_quantum * FRAMES..at_quantum * FRAMES + LIMITER,
    )
    .unwrap();
    // After it the dry copy plays on, and the processed copy fades out with
    // the switch (the switch keeps its position across the replacement): the
    // sound is between one copy and two, never louder, never anything else.
    let from = at_quantum * FRAMES + LIMITER;
    for (offset, heard) in o[from..back * FRAMES].iter().enumerate() {
        let n = from + offset;
        let dry = at(&s, n, LIMITER);
        if dry.abs() > 1e-4 {
            let copies = heard / dry;
            assert!(
                (1.0 - 1e-3..=2.0 + 1e-3).contains(&copies),
                "frame {n}: {copies} copies of the dry sound"
            );
        }
    }
    // It has settled on the dry copy alone well before the move back (the
    // dry copy keeps the delay it was planned with; an off Output Switch
    // still delays the live feed beside it, a finding for 4c).
    first_difference(
        "settled on the dry copy",
        &o,
        |n| at(&s, n, LIMITER),
        (at_quantum + 8) * FRAMES..back * FRAMES,
    )
    .unwrap();
    // The move back is a replacement too: its own gap, again exactly zero.
    first_difference(
        "the gap after the move back",
        &o,
        |_| 0.0,
        back * FRAMES..back * FRAMES + LIMITER,
    )
    .unwrap();
}

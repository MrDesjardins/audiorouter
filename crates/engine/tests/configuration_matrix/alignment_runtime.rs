//! WP4 stage 4b (F22): GRAPH-10 alignment at run time, sample by sample.
//!
//! The source is deterministic noise, so a delay of one frame, a gap, a stale
//! copy or a second copy changes samples and nothing is judged by a threshold:
//! every expected output here is built from the source's own stream and
//! compared to within float rounding (`EXACT`).
//!
//! The Limiter at its defaults is a pure delay of 240 frames for a source this
//! quiet (layer g), which makes the expected sound exact:
//!
//! * one Mixer fed by `s` dry and through a Limiter: `2 * s[n - 240]`;
//! * connected Mixers with an unrelated source `u`: `2 * s[n - 240] + u[n]`
//!   (shared-source rule) or `2 * s[n - 240] + u[n - 240]` (literal GRAPH-10);
//! * an Input Switch: `s[n - 240]` whichever side is selected.
//!
//! The privacy tests are about sound recorded before a mute, a bypass or the
//! privacy latch coming out of a delay line after it.
use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::AlignmentRule;
use NodeKind::{Limiter, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

use crate::differential::{fanout_trace, Event};
use crate::gaps::build;
use crate::graph::{find_mut, set_flags};
use crate::harness::{with_alignment_rule, Drive, Signal, FRAMES};
use crate::oracle::columns;

/// The Limiter's lookahead at its defaults, in frames (5 ms at 48 kHz).
pub(crate) const LIMITER: usize = 240;
/// How close samples must be: the noise is at most 0.25, so rounding only.
pub(crate) const EXACT: f32 = 1e-5;

pub(crate) fn drive(session: &Session) -> Drive {
    Drive {
        values: vec![0.01; columns(session).len()],
        signal: Signal::Noise,
    }
}

/// Channel 0 of output `o` across a whole run of `session`, compiled by the
/// connected-Mixer compiler under `rule`, with `events` applied.
pub(crate) fn run(session: &Session, rule: AlignmentRule, events: &[(usize, Event)]) -> Vec<f32> {
    run_driving(session, drive(session), rule, events)
}

fn run_driving(
    session: &Session,
    drive: Drive,
    rule: AlignmentRule,
    events: &[(usize, Event)],
) -> Vec<f32> {
    with_alignment_rule(rule, || fanout_trace(session, &drive, true, events))
        .unwrap_or_else(|error| panic!("the session did not play: {error}"))
        .run
        .stream("o")
        .expect("output o")
        .remove(0)
}

/// The stream of source `id` alone, as the worker delivers it.
pub(crate) fn source_stream(session: &Session, id: &str) -> Vec<f32> {
    let alone = build(&[(id, Mic), ("o", Out)], &[(id, "o")], &[]);
    let drive = Drive {
        values: vec![0.01; columns(&alone).len()],
        signal: Signal::Noise,
    };
    let _ = session;
    fanout_trace(&alone, &drive, false, &[])
        .expect("the reference plays")
        .run
        .stream("o")
        .expect("output o")
        .remove(0)
}

pub(crate) fn at(stream: &[f32], frame: usize, delay: usize) -> f32 {
    frame.checked_sub(delay).map_or(0.0, |index| stream[index])
}

pub(crate) fn first_difference(
    what: &str,
    actual: &[f32],
    expected: impl Fn(usize) -> f32,
    frames: std::ops::Range<usize>,
) -> Result<(), String> {
    for frame in frames {
        let (got, want) = (actual[frame], expected(frame));
        if (got - want).abs() > EXACT {
            return Err(format!(
                "{what}: frame {frame} (quantum {}, offset {}) is {got}, expected {want}",
                frame / FRAMES,
                frame % FRAMES
            ));
        }
    }
    Ok(())
}

/// `s` dry and through a Limiter into one Mixer.
fn dry_and_wet() -> Session {
    build(
        &[("s", Mic), ("t", Limiter), ("m", Mixer), ("o", Out)],
        &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
        &[],
    )
}

#[test]
fn one_mixer_lines_up_the_dry_and_the_processed_copy_exactly() {
    for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
        let session = dry_and_wet();
        let output = run(&session, rule, &[]);
        let s = source_stream(&session, "s");
        first_difference(
            &format!("{rule:?}"),
            &output,
            |n| 2.0 * at(&s, n, LIMITER),
            0..output.len(),
        )
        .unwrap();
    }
}

/// Connected Mixers, with a source that shares nothing with the aligned pair:
/// the shared-source rule leaves it on time, the literal reading of GRAPH-10
/// waits for it too.
#[test]
fn an_unrelated_source_waits_only_under_the_literal_rule() {
    let session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("t", Limiter),
            ("m1", Mixer),
            ("m2", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("m1", "m2"),
            ("u", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let u = source_stream(&session, "u");
    let shared = run(&session, AlignmentRule::SharedSource, &[]);
    first_difference(
        "shared-source",
        &shared,
        |n| 2.0 * at(&s, n, LIMITER) + at(&u, n, 0),
        0..shared.len(),
    )
    .unwrap();
    let literal = run(&session, AlignmentRule::EveryFeed, &[]);
    first_difference(
        "literal",
        &literal,
        |n| 2.0 * at(&s, n, LIMITER) + at(&u, n, LIMITER),
        0..literal.len(),
    )
    .unwrap();
}

/// Both sides of an Input Switch arrive together, so choosing a side never
/// moves the sound and the crossfade is clean.
#[test]
fn an_input_switch_has_one_latency_whichever_side_is_selected() {
    for selected in ["a", "b"] {
        let mut session = build(
            &[
                ("s", Mic),
                ("t", Limiter),
                ("sw", NodeKind::InputSwitch),
                ("o", Out),
            ],
            &[("s", "sw.a"), ("s", "t"), ("t", "sw.b"), ("sw", "o")],
            &[],
        );
        find_mut(&mut session, "sw")
            .parameters
            .insert("selected".into(), serde_json::json!(selected));
        let s = source_stream(&session, "s");
        for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
            let output = run(&session, rule, &[]);
            first_difference(
                &format!("side {selected}, {rule:?}"),
                &output,
                |n| at(&s, n, LIMITER),
                0..output.len(),
            )
            .unwrap();
        }
    }
}

// ---------------------------------------------------------------------------
// Privacy: nothing recorded before a mute comes out after it.
// ---------------------------------------------------------------------------

/// A muted input is silent at once: from the very frame of the mute, with the
/// sound of the line gone, and after un-muting only what comes in afterwards
/// is heard (the dry copy is not the old microphone out of the ring).
#[test]
fn a_muted_input_is_silent_at_once_and_its_old_sound_never_returns() {
    let session = dry_and_wet();
    let s = source_stream(&session, "s");
    let (mute, unmute) = (8, 14);
    for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
        let output = run(
            &session,
            rule,
            &[
                (mute, Event::MuteInput("s".into(), true)),
                (unmute, Event::MuteInput("s".into(), false)),
            ],
        );
        first_difference(
            "before the mute",
            &output,
            |n| 2.0 * at(&s, n, LIMITER),
            0..mute * FRAMES,
        )
        .unwrap();
        first_difference("muted", &output, |_| 0.0, mute * FRAMES..unmute * FRAMES).unwrap();
        // After the un-mute the line holds what was written while muted:
        // silence, for LIMITER frames, then the new sound on both copies.
        first_difference(
            "after the un-mute",
            &output,
            |n| {
                if n < unmute * FRAMES + LIMITER {
                    0.0
                } else {
                    2.0 * at(&s, n, LIMITER)
                }
            },
            unmute * FRAMES..output.len(),
        )
        .unwrap();
    }
}

/// The privacy latch silences delivery AND what the tools take: nothing that
/// went into a delay line or a tool's lookahead while it was on comes out after
/// it is off (finding F40). Both copies are silent for the 240 frames the new
/// sound needs to get through the Limiter and the line.
#[test]
fn the_privacy_latch_empties_the_delay_line_both_ways() {
    let session = dry_and_wet();
    let s = source_stream(&session, "s");
    let (on, off) = (8, 12);
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[(on, Event::Privacy(true)), (off, Event::Privacy(false))],
    );
    first_difference(
        "before",
        &output,
        |n| 2.0 * at(&s, n, LIMITER),
        0..on * FRAMES,
    )
    .unwrap();
    first_difference("privacy on", &output, |_| 0.0, on * FRAMES..off * FRAMES).unwrap();
    first_difference(
        "after",
        &output,
        |n| {
            if n < off * FRAMES + LIMITER {
                0.0
            } else {
                2.0 * at(&s, n, LIMITER)
            }
        },
        off * FRAMES..output.len(),
    )
    .unwrap();
}

/// Bypassing or turning off the source in a live edit empties its line at
/// once and puts it back without a stale copy.
#[test]
fn a_bypassed_source_is_silent_at_once_and_returns_clean() {
    for bypass in [true, false] {
        let session = dry_and_wet();
        let s = source_stream(&session, "s");
        let mut edited = session.clone();
        if bypass {
            set_flags(&mut edited, "s", true, true);
        } else {
            set_flags(&mut edited, "s", false, false);
        }
        let (off, back) = (8, 14);
        let output = run(
            &session,
            AlignmentRule::SharedSource,
            &[
                (off, Event::Replace(edited)),
                (back, Event::Replace(session.clone())),
            ],
        );
        let what = if bypass { "bypassed" } else { "turned off" };
        first_difference(
            &format!("{what}, before"),
            &output,
            |n| 2.0 * at(&s, n, LIMITER),
            0..off * FRAMES,
        )
        .unwrap();
        first_difference(
            &format!("{what}, silent"),
            &output,
            |_| 0.0,
            off * FRAMES..back * FRAMES,
        )
        .unwrap();
        first_difference(
            &format!("{what}, back"),
            &output,
            |n| {
                if n < back * FRAMES + LIMITER {
                    0.0
                } else {
                    2.0 * at(&s, n, LIMITER)
                }
            },
            back * FRAMES..output.len(),
        )
        .unwrap();
    }
}

// ---------------------------------------------------------------------------
// Live replacement: every replacement graph starts with empty lines, so an edit
// costs one delay length of silence on the dry copy (the processed copy restarts
// its tool as long), and the line never plays sound it recorded before.
// ---------------------------------------------------------------------------

/// A slider edit that changes the latency (the Limiter's lookahead 5 ms to
/// 2.5 ms): both copies restart, each empty for the new delay, then play
/// together; the old 240 frames are never replayed.
#[test]
fn a_slider_edit_restarts_both_copies_at_the_new_delay() {
    let session = dry_and_wet();
    let s = source_stream(&session, "s");
    let mut edited = session.clone();
    find_mut(&mut edited, "t")
        .parameters
        .insert("lookaheadMs".into(), serde_json::json!(2.5));
    let change = 8;
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[(change, Event::Replace(edited))],
    );
    let new_delay = 120;
    first_difference(
        "before the edit",
        &output,
        |n| 2.0 * at(&s, n, LIMITER),
        0..change * FRAMES,
    )
    .unwrap();
    first_difference(
        "after the edit",
        &output,
        |n| {
            if n < change * FRAMES + new_delay {
                0.0
            } else {
                2.0 * at(&s, n, new_delay)
            }
        },
        change * FRAMES..output.len(),
    )
    .unwrap();
}

/// A latency tool turned off and on again: the delay follows (240, then 0,
/// then 240). Off, both copies are the live sound at once (no delay, no gap);
/// on again, both restart empty for 240 frames.
#[test]
fn turning_the_latency_tool_off_and_on_costs_one_delay_only_when_it_comes_back() {
    let session = dry_and_wet();
    let s = source_stream(&session, "s");
    let mut bypassed = session.clone();
    set_flags(&mut bypassed, "t", true, true);
    let (off, on) = (8, 14);
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[
            (off, Event::Replace(bypassed)),
            (on, Event::Replace(session.clone())),
        ],
    );
    first_difference(
        "tool on",
        &output,
        |n| 2.0 * at(&s, n, LIMITER),
        0..off * FRAMES,
    )
    .unwrap();
    // The bypassed tool adds nothing, so both copies are the live sound.
    first_difference(
        "tool off",
        &output,
        |n| 2.0 * at(&s, n, 0),
        off * FRAMES..on * FRAMES,
    )
    .unwrap();
    // Switched on again: the dry line is new and empty, the new Limiter needs
    // its 240 frames, so nothing plays for that long.
    first_difference(
        "tool on again",
        &output,
        |n| {
            if n < on * FRAMES + LIMITER {
                0.0
            } else {
                2.0 * at(&s, n, LIMITER)
            }
        },
        on * FRAMES..output.len(),
    )
    .unwrap();
}

/// An edit that has nothing to do with the aligned pair still replaces the
/// graph, so the pair restarts: one delay of silence and then exactly the sound
/// of a run with no edit. (`u`, the unrelated source, is silent so its Gain's
/// glide cannot show.)
#[test]
fn an_edit_on_an_unrelated_branch_costs_one_delay_of_silence_and_nothing_else() {
    let session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("g", NodeKind::Gain),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "t"),
            ("t", "m"),
            ("u", "g"),
            ("g", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let silent_u = || {
        let mut drive = drive(&session);
        for (value, column) in drive.values.iter_mut().zip(columns(&session)) {
            if column.node.as_str() == "u" {
                *value = 0.0;
            }
        }
        drive
    };
    let mut gain_edit = session.clone();
    find_mut(&mut gain_edit, "g")
        .parameters
        .insert("gainDb".into(), serde_json::json!(-6.0));
    let mut rename = session.clone();
    find_mut(&mut rename, "g").name = "a renamed Gain".into();
    let s = source_stream(&session, "s");
    for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
        for (what, edited) in [
            ("a gain change", gain_edit.clone()),
            ("a rename", rename.clone()),
        ] {
            let output = run_driving(&session, silent_u(), rule, &[(8, Event::Replace(edited))]);
            first_difference(
                &format!("{rule:?}, {what}"),
                &output,
                // The edited graph's delay line and Limiter both start empty, so for
                // LIMITER frames nothing is heard.
                |n| {
                    if (8 * FRAMES..8 * FRAMES + LIMITER).contains(&n) {
                        0.0
                    } else {
                        2.0 * at(&s, n, LIMITER)
                    }
                },
                0..output.len(),
            )
            .unwrap();
        }
    }
}

/// Processing a quantum with delay lines in the graph never allocates.
#[test]
fn processing_with_delay_lines_never_allocates() {
    let switch = build(
        &[
            ("s", Mic),
            ("t", Limiter),
            ("sw", NodeKind::InputSwitch),
            ("o", Out),
        ],
        &[("s", "sw.a"), ("s", "t"), ("t", "sw.b"), ("sw", "o")],
        &[],
    );
    let connected = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("t", Limiter),
            ("m1", Mixer),
            ("m2", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m1"),
            ("s", "t"),
            ("t", "m1"),
            ("m1", "m2"),
            ("u", "m2"),
            ("m2", "o"),
        ],
        &[],
    );
    for session in [dry_and_wet(), switch, connected] {
        let mut rig = crate::differential::rig(&session, true).expect("it plays");
        let ((), largest) = crate::fuzz::measure_allocation(|| rig.pump(48));
        assert_eq!(largest, 0, "processing allocated {largest} bytes");
    }
}

/// A plugin reports the delay its worker really adds: one input dry and
/// through it arrive together, whatever the worker says (here: the harness's
/// stand-in, which holds each block for one quantum).
#[test]
fn a_plugins_reported_latency_is_compensated() {
    let session = build(
        &[
            ("s", Mic),
            ("latent", NodeKind::Plugin),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "m"), ("s", "latent"), ("latent", "m"), ("m", "o")],
        &[],
    );
    let s = source_stream(&session, "s");
    for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
        let output = run(&session, rule, &[]);
        first_difference(
            &format!("{rule:?}"),
            &output,
            |n| 2.0 * at(&s, n, FRAMES),
            0..output.len(),
        )
        .unwrap();
    }
}

/// More than 250 ms of compensation is refused, naming the Mixer and what it
/// would need (WP5 will word it for people); exactly 250 ms plays. The plugin
/// here only reports its latency, which is what the compiler reads.
#[test]
fn more_than_250_ms_of_compensation_is_refused_naming_the_mixer() {
    #[derive(Debug)]
    struct Reports(u32);
    impl audiorouter_engine::RealtimePluginProcessor for Reports {
        fn process(&self, _block: &mut audiorouter_engine::AudioBlock) {}
        fn latency_samples(&self) -> u32 {
            self.0
        }
    }
    let mut session = build(
        &[
            ("s", Mic),
            ("p", NodeKind::Plugin),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "m"), ("s", "p"), ("p", "m"), ("m", "o")],
        &[],
    );
    find_mut(&mut session, "m").name = "Main mix".into();
    let compile = |latency: u32, rule: AlignmentRule| {
        let session = crate::harness::fresh(&session);
        let plugins: std::collections::HashMap<
            audiorouter_domain::EntityId,
            std::sync::Arc<dyn audiorouter_engine::RealtimePluginProcessor>,
        > = std::iter::once((
            audiorouter_domain::EntityId::new("p"),
            std::sync::Arc::new(Reports(latency)) as _,
        ))
        .collect();
        audiorouter_engine::compile_native_paths_always_connected_with_rule_for_differential_tests(
            &session,
            audiorouter_engine::RuntimeGeneration::new(1),
            &plugins,
            &std::collections::HashMap::new(),
            rule,
        )
    };
    for rule in [AlignmentRule::SharedSource, AlignmentRule::EveryFeed] {
        assert!(compile(12_000, rule).is_ok(), "250 ms is the most there is");
        let error = compile(12_001, rule).err().expect("251 ms is refused");
        let text = format!("{error:?}");
        assert!(
            text.contains("Main mix") && text.contains("251 ms"),
            "the refusal names the Mixer and what it needs: {text}"
        );
    }
}

// ---- Review round 1 (2026-12-26): a delay line must never replay what a tool
// ---- silenced after it was recorded (reviewer probes, now regression tests) ----

fn silenced_after(label: &str, session: Session, edited: Session) {
    silenced_after_within(label, session, edited, 0);
}

/// As `silenced_after`, with `fade` frames after the edit in which sound may
/// still play: a replacement keeps a switch's position, so a switch turned to
/// its other side fades the old side down over 10 ms (480 frames) first.
fn silenced_after_within(label: &str, session: Session, edited: Session, fade: usize) {
    let change = 8;
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[(change, Event::Replace(edited))],
    );
    let loud: Vec<usize> = (change * FRAMES..output.len())
        .filter(|n| output[*n].abs() > EXACT)
        .filter(|n| *n >= change * FRAMES + fade)
        .collect();
    assert!(
        loud.is_empty(),
        "{label}: {} non-zero frames after the silencing edit, first {:?}, last {:?}",
        loud.len(),
        loud.first().map(|n| n - change * FRAMES),
        loud.last().map(|n| n - change * FRAMES)
    );
}

#[test]
fn mute_tool_engaged_upstream_of_an_aligned_pair() {
    let mut session = build(
        &[
            ("s", Mic),
            ("u", NodeKind::Mute),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "u"), ("u", "m"), ("u", "t"), ("t", "m"), ("m", "o")],
        &[],
    );
    find_mut(&mut session, "u")
        .parameters
        .insert("muted".into(), serde_json::json!(false));
    let mut edited = session.clone();
    find_mut(&mut edited, "u")
        .parameters
        .insert("muted".into(), serde_json::json!(true));
    silenced_after("Mute tool", session, edited);
}

#[test]
fn upstream_mixer_volume_to_zero() {
    let session = build(
        &[
            ("s", Mic),
            ("m1", Mixer),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m1"),
            ("m1", "m"),
            ("m1", "t"),
            ("t", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let mut edited = session.clone();
    find_mut(&mut edited, "m1")
        .parameters
        .insert("inputVolume:s".into(), serde_json::json!(0.0));
    silenced_after("upstream Mixer volume 0", session, edited);
}

#[test]
fn upstream_output_switch_turned_off() {
    let session = build(
        &[
            ("s", Mic),
            ("w", NodeKind::OutputSwitch),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "w"),
            ("w.a", "m"),
            ("w.a", "t"),
            ("t", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let mut edited = session.clone();
    // An off Output Switch passes its selected side (Q1), so the silencing edit
    // turns it to the side nothing is connected to.
    find_mut(&mut edited, "w")
        .parameters
        .insert("selected".into(), serde_json::json!("b"));
    silenced_after_within(
        "upstream Output Switch turned to an unused side",
        session,
        edited,
        LIMITER + 480,
    );
}

#[test]
fn control_mute_tool_without_an_aligned_pair() {
    let mut session = build(
        &[
            ("s", Mic),
            ("u", NodeKind::Mute),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "u"), ("u", "t"), ("t", "m"), ("m", "o")],
        &[],
    );
    find_mut(&mut session, "u")
        .parameters
        .insert("muted".into(), serde_json::json!(false));
    let mut edited = session.clone();
    find_mut(&mut edited, "u")
        .parameters
        .insert("muted".into(), serde_json::json!(true));
    silenced_after("control: Mute tool, no tie", session, edited);
}

#[test]
fn mute_tool_engaged_under_the_literal_rule_too() {
    let mut session = build(
        &[
            ("s", Mic),
            ("u", NodeKind::Mute),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "u"), ("u", "m"), ("u", "t"), ("t", "m"), ("m", "o")],
        &[],
    );
    find_mut(&mut session, "u")
        .parameters
        .insert("muted".into(), serde_json::json!(false));
    let mut edited = session.clone();
    find_mut(&mut edited, "u")
        .parameters
        .insert("muted".into(), serde_json::json!(true));
    let output = run(
        &session,
        AlignmentRule::EveryFeed,
        &[(8, Event::Replace(edited))],
    );
    let loud = (8 * FRAMES..output.len())
        .filter(|n| output[*n].abs() > EXACT)
        .count();
    assert_eq!(loud, 0, "EveryFeed: {loud} non-zero frames");
}

#[test]
fn upstream_output_switch_off_with_an_extra_silent_feed() {
    let mut session = build(
        &[
            ("s", Mic),
            ("x", Mic),
            ("w", NodeKind::OutputSwitch),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "w"),
            ("w.a", "m"),
            ("w.a", "t"),
            ("t", "m"),
            ("x", "m"),
            ("m", "o"),
        ],
        &[],
    );
    find_mut(&mut session, "m")
        .parameters
        .insert("inputVolume:x".into(), serde_json::json!(0.0));
    let mut edited = session.clone();
    find_mut(&mut edited, "w")
        .parameters
        .insert("selected".into(), serde_json::json!("b"));
    silenced_after_within(
        "upstream Output Switch turned to a side nothing uses, gate not common",
        session,
        edited,
        LIMITER + 480,
    );
}

fn back_from_silence(label: &str, silenced: Session) {
    let session = dry_and_wet();
    let (quiet, back) = (8, 14);
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[
            (quiet, Event::Replace(silenced)),
            (back, Event::Replace(session.clone())),
        ],
    );
    let silent_phase = (quiet * FRAMES..back * FRAMES)
        .filter(|n| output[*n].abs() > EXACT)
        .count();
    let replayed = (back * FRAMES..back * FRAMES + LIMITER)
        .filter(|n| output[*n].abs() > EXACT)
        .count();
    assert_eq!(
        (silent_phase, replayed),
        (0, 0),
        "{label}: (frames heard while silenced, frames recorded while silenced heard after) "
    );
}

#[test]
fn mixer_sliders_at_zero_then_restored() {
    let mut silenced = dry_and_wet();
    for upstream in ["s", "t"] {
        find_mut(&mut silenced, "m")
            .parameters
            .insert(format!("inputVolume:{upstream}"), serde_json::json!(0.0));
    }
    back_from_silence("Mixer sliders at 0", silenced);
}

#[test]
fn mixer_bypassed_then_restored() {
    let mut silenced = dry_and_wet();
    set_flags(&mut silenced, "m", true, true);
    back_from_silence("Mixer bypassed", silenced);
}

#[test]
fn upstream_mixer_volume_to_zero_through_the_product_dispatch() {
    let session = build(
        &[
            ("s", Mic),
            ("m1", Mixer),
            ("t", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m1"),
            ("m1", "m"),
            ("m1", "t"),
            ("t", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let mut edited = session.clone();
    find_mut(&mut edited, "m1")
        .parameters
        .insert("inputVolume:s".into(), serde_json::json!(0.0));
    let output = fanout_trace(
        &session,
        &drive(&session),
        false,
        &[(8, Event::Replace(edited))],
    )
    .expect("plays")
    .run
    .stream("o")
    .expect("o")
    .remove(0);
    let loud = (8 * FRAMES..output.len())
        .filter(|n| output[*n].abs() > EXACT)
        .count();
    assert_eq!(
        loud, 0,
        "product dispatch: {loud} non-zero frames after volume 0"
    );
}

// ---- Review round 1 (2026-12-26), items E and G ----

/// An Input Switch is tied to nothing special: only a source that reaches both
/// of its sides is aligned. Side `b` is `s` alone and side `a` is a Mixer of
/// `s` and `u` (through a Denoise); `s` arrives at 0 on both, so nothing waits,
/// and a second Mixer that takes the switch beside `s` hears one copy.
#[test]
fn an_input_switch_delays_only_a_source_it_carries_on_both_sides() {
    let mut session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("d", NodeKind::Denoise),
            ("m1", Mixer),
            ("w", NodeKind::InputSwitch),
            ("m2", Mixer),
            ("o", Out),
            ("p", Out),
        ],
        &[
            ("s", "m1"),
            ("u", "d"),
            ("d", "m1"),
            ("m1", "w.a"),
            ("s", "w.b"),
            ("w", "o"),
            ("w", "m2"),
            ("s", "m2"),
            ("m2", "p"),
        ],
        &[],
    );
    find_mut(&mut session, "w")
        .parameters
        .insert("selected".into(), serde_json::json!("b"));
    let s = source_stream(&session, "s");
    let rule = AlignmentRule::SharedSource;
    let drive = drive(&session);
    let trace =
        with_alignment_rule(rule, || fanout_trace(&session, &drive, true, &[])).expect("plays");
    let o = trace.run.stream("o").unwrap().remove(0);
    first_difference("switch output", &o, |n| at(&s, n, 0), 0..o.len()).unwrap();
    let p = trace.run.stream("p").unwrap().remove(0);
    first_difference("beside the source", &p, |n| 2.0 * at(&s, n, 0), 0..p.len()).unwrap();
}

/// A feed that carries nothing audible (its Mixer is off) must not make a live
/// feed wait for its Denoise.
#[test]
fn a_silent_branch_does_not_delay_a_live_feed() {
    let mut session = build(
        &[
            ("s", Mic),
            ("x", Mixer),
            ("d", NodeKind::Denoise),
            ("m", Mixer),
            ("o", Out),
        ],
        &[("s", "x"), ("x", "d"), ("d", "m"), ("s", "m"), ("m", "o")],
        &[],
    );
    set_flags(&mut session, "x", false, false);
    let s = source_stream(&session, "s");
    let output = run(&session, AlignmentRule::SharedSource, &[]);
    first_difference("live feed", &output, |n| at(&s, n, 0), 0..output.len()).unwrap();
}

// ---- Review round 1, C and D: a mute that comes and goes between two quanta,
// ---- a path that waits, and a quantum the line misses ----

/// What a pulse (on, then off, between two quanta) leaves on `dry_and_wet`:
/// the source was never muted when a quantum ran, so the processed copy plays
/// on, but the line behind the dry copy was told the sound before the pulse
/// must not come out after it, and plays silence for its delay.
fn after_a_pulse(s: &[f32], n: usize, first_quantum: usize) -> f32 {
    let wet = at(s, n, LIMITER);
    let dry = if n < first_quantum * FRAMES + LIMITER {
        0.0
    } else {
        at(s, n, LIMITER)
    };
    wet + dry
}

#[test]
fn an_input_mute_that_comes_and_goes_between_two_quanta_empties_the_line() {
    let session = dry_and_wet();
    let s = source_stream(&session, "s");
    let pulse = 8;
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[
            (pulse, Event::MuteInput("s".into(), true)),
            (pulse, Event::MuteInput("s".into(), false)),
        ],
    );
    first_difference(
        "before",
        &output,
        |n| 2.0 * at(&s, n, LIMITER),
        0..pulse * FRAMES,
    )
    .unwrap();
    first_difference(
        "after the pulse",
        &output,
        |n| after_a_pulse(&s, n, pulse),
        pulse * FRAMES..output.len(),
    )
    .unwrap();
}

#[test]
fn the_privacy_latch_coming_and_going_between_two_quanta_empties_the_line() {
    let session = dry_and_wet();
    let s = source_stream(&session, "s");
    let pulse = 8;
    let output = run(
        &session,
        AlignmentRule::SharedSource,
        &[
            (pulse, Event::Privacy(true)),
            (pulse, Event::Privacy(false)),
        ],
    );
    first_difference(
        "after the pulse",
        &output,
        |n| after_a_pulse(&s, n, pulse),
        pulse * FRAMES..output.len(),
    )
    .unwrap();
}

/// The path waits for an input at the quantum the mute (or the latch) comes
/// and goes in, so no line runs then; the next quantum that does run empties
/// it. The wait removes that quantum from the stream both copies see.
#[test]
fn a_pulse_while_the_path_waits_still_empties_the_line() {
    for privacy in [false, true] {
        let session = dry_and_wet();
        let s = source_stream(&session, "s");
        let wait = 8;
        let mut events = vec![(wait, Event::Withhold("s".into()))];
        if privacy {
            events.push((wait, Event::Privacy(true)));
            events.push((wait, Event::Privacy(false)));
        } else {
            events.push((wait, Event::MuteInput("s".into(), true)));
            events.push((wait, Event::MuteInput("s".into(), false)));
        }
        let trace = with_alignment_rule(AlignmentRule::SharedSource, || {
            fanout_trace(&session, &drive(&session), true, &events)
        })
        .expect("plays");
        // The quanta that delivered, in order; the waiting one delivered none.
        let delivered: Vec<f32> = trace
            .run
            .quanta
            .iter()
            .filter_map(|quantum| quantum.get("o"))
            .flat_map(|block| block[0].iter().copied())
            .collect();
        assert_eq!(delivered.len(), trace.run.quanta.len() * FRAMES - FRAMES);
        // The source as the worker saw it: the waiting quantum never arrived.
        let seen: Vec<f32> = s
            .iter()
            .enumerate()
            .filter(|(n, _)| n / FRAMES != wait)
            .map(|(_, sample)| *sample)
            .collect();
        first_difference(
            &format!("privacy: {privacy}, before"),
            &delivered,
            |n| 2.0 * at(&seen, n, LIMITER),
            0..wait * FRAMES,
        )
        .unwrap();
        first_difference(
            &format!("privacy: {privacy}, after"),
            &delivered,
            |n| after_a_pulse(&seen, n, wait),
            wait * FRAMES..delivered.len(),
        )
        .unwrap();
    }
}

// ---- Review round 1, E: the shared-source rule at sample level ----

/// Three feeds of one Mixer carrying one source: dry, through one Limiter, and
/// through two. Every copy arrives with the slowest.
#[test]
fn three_feeds_of_one_source_arrive_together() {
    let session = build(
        &[
            ("s", Mic),
            ("t1", Limiter),
            ("t2", Limiter),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "t1"),
            ("t1", "m"),
            ("t1", "t2"),
            ("t2", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let output = run(&session, AlignmentRule::SharedSource, &[]);
    first_difference(
        "three feeds",
        &output,
        |n| 3.0 * at(&s, n, 2 * LIMITER),
        0..output.len(),
    )
    .unwrap();
}

/// Two sources, each dry and through its own tool: each source is lined up
/// with itself and not with the other (Limiter 240 for `s`, Denoise 1024 for `u`).
#[test]
fn two_shared_sources_each_arrive_with_themselves_only() {
    let session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("t", Limiter),
            ("d", NodeKind::Denoise),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "t"),
            ("t", "m"),
            ("u", "m"),
            ("u", "d"),
            ("d", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let u = source_stream(&session, "u");
    let output = run(&session, AlignmentRule::SharedSource, &[]);
    first_difference(
        "two shared sources",
        &output,
        |n| 2.0 * at(&s, n, LIMITER) + 2.0 * at(&u, n, 1024),
        0..output.len(),
    )
    .unwrap();
}

/// Two Mixers see the same two sources at opposite offsets, and a third joins
/// them. One delay per feed cannot line that up, so the two sources become one
/// class and the Mixers upstream line them up as well.
#[test]
fn the_upstream_fallback_lines_up_both_sources_in_both_mixers() {
    let session = build(
        &[
            ("s", Mic),
            ("u", Mic),
            ("ls", Limiter),
            ("lu", Limiter),
            ("ma", Mixer),
            ("mb", Mixer),
            ("c", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "ma"),
            ("u", "lu"),
            ("lu", "ma"),
            ("s", "ls"),
            ("ls", "mb"),
            ("u", "mb"),
            ("ma", "c"),
            ("mb", "c"),
            ("c", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let u = source_stream(&session, "u");
    let output = run(&session, AlignmentRule::SharedSource, &[]);
    first_difference(
        "fallback",
        &output,
        |n| 2.0 * at(&s, n, LIMITER) + 2.0 * at(&u, n, LIMITER),
        0..output.len(),
    )
    .unwrap();
}

/// An Input Switch whose side `a` carries two sources and side `b` one of
/// them: only the shared source is lined up, and each side sounds as it is.
#[test]
fn a_switch_side_that_carries_two_sources_is_lined_up_on_the_shared_one() {
    for selected in ["a", "b"] {
        let mut session = build(
            &[
                ("s", Mic),
                ("u", Mic),
                ("t", Limiter),
                ("m1", Mixer),
                ("sw", NodeKind::InputSwitch),
                ("o", Out),
            ],
            &[
                ("s", "m1"),
                ("u", "m1"),
                ("m1", "sw.a"),
                ("s", "t"),
                ("t", "sw.b"),
                ("sw", "o"),
            ],
            &[],
        );
        find_mut(&mut session, "sw")
            .parameters
            .insert("selected".into(), serde_json::json!(selected));
        let s = source_stream(&session, "s");
        let u = source_stream(&session, "u");
        let output = run(&session, AlignmentRule::SharedSource, &[]);
        first_difference(
            &format!("selected {selected}"),
            &output,
            |n| {
                if selected == "a" {
                    at(&s, n, LIMITER) + at(&u, n, LIMITER)
                } else {
                    at(&s, n, LIMITER)
                }
            },
            0..output.len(),
        )
        .unwrap();
    }
}

// ---- Review round 1, F: a plugin is lined up by a figure that does not move ----

/// A plugin whose live delay read is zero when the route is compiled (a bridge
/// before its first quantum) but that really holds one quantum: the route is
/// lined up by the stable figure, so the dry copy waits for exactly that.
#[test]
fn a_plugin_is_lined_up_by_its_stable_figure_not_its_live_read() {
    let session = build(
        &[
            ("s", Mic),
            ("pipelined", NodeKind::Plugin),
            ("m", Mixer),
            ("o", Out),
        ],
        &[
            ("s", "m"),
            ("s", "pipelined"),
            ("pipelined", "m"),
            ("m", "o"),
        ],
        &[],
    );
    let s = source_stream(&session, "s");
    let output = run(&session, AlignmentRule::SharedSource, &[]);
    first_difference(
        "stable figure",
        &output,
        |n| 2.0 * at(&s, n, FRAMES),
        0..output.len(),
    )
    .unwrap();
}

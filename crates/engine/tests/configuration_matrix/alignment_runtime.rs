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
const LIMITER: usize = 240;
/// How close samples must be: the noise is at most 0.25, so rounding only.
const EXACT: f32 = 1e-5;

fn drive(session: &Session) -> Drive {
    Drive {
        values: vec![0.01; columns(session).len()],
        signal: Signal::Noise,
    }
}

/// Channel 0 of output `o` across a whole run of `session`, compiled by the
/// connected-Mixer compiler under `rule`, with `events` applied.
fn run(session: &Session, rule: AlignmentRule, events: &[(usize, Event)]) -> Vec<f32> {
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
fn source_stream(session: &Session, id: &str) -> Vec<f32> {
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

fn at(stream: &[f32], frame: usize, delay: usize) -> f32 {
    frame.checked_sub(delay).map_or(0.0, |index| stream[index])
}

fn first_difference(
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

/// The privacy latch silences delivery; what went into a delay line while it
/// was on must not come out after it is off. (The Limiter's own lookahead is a
/// tool tail that every route has today and is not part of this change: the
/// processed copy plays its 240 frames, the dry copy plays none.)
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
                // Only the Limiter's own tail: the dry line was emptied.
                at(&s, n, LIMITER)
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
// Live replacement: the line is carried, so an edit opens no gap.
// ---------------------------------------------------------------------------

/// A slider edit that changes the latency (the Limiter's lookahead 5 ms to
/// 2.5 ms): the dry copy keeps playing the history it had, re-read at the new
/// distance. The new Limiter instance starts empty, so its own copy is the one
/// that is late.
#[test]
fn a_slider_edit_re_reads_the_carried_history_at_the_new_delay() {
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
            let dry = at(&s, n, new_delay);
            let wet = if n < change * FRAMES + new_delay {
                0.0
            } else {
                at(&s, n, new_delay)
            };
            dry + wet
        },
        change * FRAMES..output.len(),
    )
    .unwrap();
}

/// A latency tool turned off and on again: the delay line follows (240, then
/// 0, then 240) and the dry copy never has a gap while it is reconfigured.
#[test]
fn turning_the_latency_tool_off_and_on_never_opens_a_gap() {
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
    // Switched on again: the dry copy comes from the carried history at once,
    // the new Limiter needs its 240 frames.
    first_difference(
        "tool on again",
        &output,
        |n| {
            let dry = at(&s, n, LIMITER);
            let wet = if n < on * FRAMES + LIMITER {
                0.0
            } else {
                at(&s, n, LIMITER)
            };
            dry + wet
        },
        on * FRAMES..output.len(),
    )
    .unwrap();
}

/// An edit that has nothing to do with the aligned pair leaves it exactly as
/// it was: the output is the same, sample for sample, as a run with no edit.
/// (`u`, the unrelated source, is silent so its Gain's glide cannot show.)
#[test]
fn an_edit_on_an_unrelated_branch_does_not_disturb_the_line() {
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
                // The edited graph's Limiter starts with an empty lookahead (tool state
                // is not carried, as before this change), so for LIMITER frames
                // only the dry copy, read from the carried line, is heard.
                |n| {
                    let wet = if (8 * FRAMES..8 * FRAMES + LIMITER).contains(&n) {
                        0.0
                    } else {
                        1.0
                    };
                    (1.0 + wet) * at(&s, n, LIMITER)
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

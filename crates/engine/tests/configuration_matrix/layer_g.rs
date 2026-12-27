//! Layer (g) tests: GRAPH-10 alignment. See `align.rs` for the method.
//!
//! GRAPH-10 asks the engine to align the paths of a Mixer before they
//! converge. Today it does not (finding F22): `calculate_latency_compensation`
//! and `FixedDelay` exist but no compiler uses them, so a wet path with 240
//! frames of Limiter lookahead arrives 240 frames after the dry path beside
//! it.
//!
//! A burst of deterministic noise goes in at one source and the frame where
//! its cross-correlation with the output peaks is where that source's sound
//! arrives. That is exact for a pure delay and for a tool that smears an
//! impulse (a pitch shifter, a spectral denoiser), which an impulse peak is
//! not. Nothing is excused: `layer_g_pins.txt` records the exact arrivals of
//! every layout today (tolerance 0), so any change in either direction fails
//! the test. The same file is the list WP4 must change: each layout whose
//! sources arrive apart is the F22 finding, with the arrivals it must reach
//! (all at the latest one) stated in [`after_wp4`].
//!
//! A tool's declared latency (`node_latency_samples`) is also held against
//! where its sound really arrives alone; each difference is a finding.
use audiorouter_domain::{node_latency_samples, NodeKind, Session};

use crate::align::{
    echo_ratio, lag, latency_tools, one_copy_arrives, send, Stimulus, QUANTA, SMEAR_TOLERANCE,
};
use crate::gaps::build;
use crate::graph::{find, find_mut, set_flags};
use NodeKind::{Delay, FirFilter, Limiter, Mixer, PhysicalInput as Mic, PhysicalOutput as Out};

/// The tool with the settings the matrix uses: a 10 ms Delay, and a FIR
/// filter with an impulse response loaded (`harness` supplies it); every other
/// tool as `graph::neutral_settings` leaves it.
fn tool_session(kind: NodeKind, nodes: &[(&str, NodeKind)], links: &[(&str, &str)]) -> Session {
    let mut session = build(nodes, links, &[]);
    if kind == Delay {
        find_mut(&mut session, "t")
            .parameters
            .insert("delayMs".into(), serde_json::json!(10.0));
    }
    if kind == FirFilter {
        find_mut(&mut session, "t")
            .parameters
            .insert("mediaId".into(), serde_json::json!("ir"));
    }
    session
}

/// Where the sound of `source` arrives at output `o`, in frames.
fn arrival(session: &Session, source: &str) -> usize {
    let recording = send(session, source, 0, Stimulus::Noise).unwrap();
    lag(&recording["o"][0]).unwrap_or_else(|| panic!("{source}: nothing correlates with the noise"))
}

fn arrivals(session: &Session, sources: &[&str]) -> Vec<usize> {
    sources
        .iter()
        .map(|source| arrival(session, source))
        .collect()
}

/// The exact arrivals of every layout today, `label|a,b,c`.
const PINS: &str = include_str!("layer_g_pins.txt");

/// What a layout must reach once the paths of a Mixer are aligned: every
/// source at the latest arrival. A deliberate Delay is never compensated away
/// (Q3, DSP-05), so those layouts are left as they are.
pub fn after_wp4(label: &str, today: &[usize]) -> Vec<usize> {
    if label.starts_with("Delay ") {
        return today.to_vec();
    }
    vec![*today.iter().max().unwrap(); today.len()]
}

fn layouts() -> Vec<(String, Vec<usize>)> {
    let mut found = Vec::new();
    for kind in latency_tools() {
        let alone = tool_session(
            kind,
            &[("s", Mic), ("t", kind), ("o", Out)],
            &[("s", "t"), ("t", "o")],
        );
        found.push((format!("{kind:?} alone"), arrivals(&alone, &["s"])));

        let beside = tool_session(
            kind,
            &[
                ("s", Mic),
                ("p", Mic),
                ("t", kind),
                ("m", Mixer),
                ("o", Out),
            ],
            &[("s", "t"), ("t", "m"), ("p", "m"), ("m", "o")],
        );
        found.push((
            format!("{kind:?} beside a dry input"),
            arrivals(&beside, &["s", "p"]),
        ));

        let connected = tool_session(
            kind,
            &[
                ("s", Mic),
                ("p", Mic),
                ("q", Mic),
                ("t", kind),
                ("m", Mixer),
                ("n", Mixer),
                ("o", Out),
            ],
            &[
                ("s", "t"),
                ("t", "m"),
                ("p", "m"),
                ("m", "n"),
                ("q", "n"),
                ("n", "o"),
            ],
        );
        found.push((
            format!("{kind:?} in connected Mixers"),
            arrivals(&connected, &["s", "p", "q"]),
        ));

        let after = tool_session(
            kind,
            &[
                ("p", Mic),
                ("q", Mic),
                ("m", Mixer),
                ("t", kind),
                ("o", Out),
            ],
            &[("p", "m"), ("q", "m"), ("m", "t"), ("t", "o")],
        );
        found.push((
            format!("{kind:?} after a Mixer"),
            arrivals(&after, &["p", "q"]),
        ));

        if kind != Limiter {
            let two = tool_session(
                kind,
                &[
                    ("s", Mic),
                    ("p", Mic),
                    ("t", kind),
                    ("u", Limiter),
                    ("m", Mixer),
                    ("o", Out),
                ],
                &[("s", "t"), ("t", "m"), ("p", "u"), ("u", "m"), ("m", "o")],
            );
            found.push((
                format!("{kind:?} beside a Limiter"),
                arrivals(&two, &["s", "p"]),
            ));
        }

        // Q4: an off or bypassed tool adds no delay, so its side arrives with
        // the dry one.
        for (state, enabled, bypass) in [("off", false, false), ("bypassed", true, true)] {
            let mut inactive = beside.clone();
            set_flags(&mut inactive, "t", enabled, bypass);
            found.push((
                format!("{kind:?} {state} beside a dry input"),
                arrivals(&inactive, &["s", "p"]),
            ));
        }
    }
    found
}

fn render(layouts: &[(String, Vec<usize>)]) -> String {
    layouts
        .iter()
        .map(|(label, frames)| {
            let frames: Vec<String> = frames.iter().map(usize::to_string).collect();
            format!("{label}|{}\n", frames.join(","))
        })
        .collect()
}

#[test]
fn every_layout_arrives_exactly_where_it_does_today() {
    let found = layouts();
    let rendered = render(&found);
    if std::env::var_os("AUDIOROUTER_MATRIX_PRINT_PINS").is_some() {
        println!("{rendered}");
    }
    assert_eq!(
        rendered.replace("\r\n", "\n"),
        PINS.replace("\r\n", "\n"),
        "an arrival moved: if that is the WP4 fix, regenerate with AUDIOROUTER_MATRIX_PRINT_PINS=1 and `--nocapture`"
    );
    assert_eq!(found.len(), EXPECTED_LAYOUTS);

    // Q4: an off or bypassed tool is never the reason sources arrive apart.
    for (label, frames) in &found {
        if label.contains(" off ") || label.contains(" bypassed ") {
            assert!(
                frames.iter().all(|frame| *frame == frames[0]),
                "{label}: {frames:?}: an inactive tool must add no delay (Q4)"
            );
        }
    }

    // F22: the layouts whose sources arrive apart, which WP4 must align.
    let apart: Vec<&str> = found
        .iter()
        .filter(|(label, frames)| {
            !label.contains(" alone")
                && !label.starts_with("Delay ")
                && after_wp4(label, frames) != *frames
        })
        .map(|(label, _)| label.as_str())
        .collect();
    println!(
        "layer g: {} layouts, {} arrive apart (F22)",
        found.len(),
        apart.len()
    );
    assert_eq!(apart.len(), EXPECTED_APART, "{apart:#?}");
}

/// The number alignment uses for a tool against where its sound really arrives
/// alone (WP4 4b): they must be equal for every tool, so a new or changed tool
/// cannot drift. A deliberate Delay and Time Shift are the two exceptions (Q3):
/// the Delay really arrives at its setting and alignment counts 0 for it. The
/// domain's declared figure (`node_latency_samples`, shown on route
/// inspection) is held against the measurement too.
#[test]
fn alignment_uses_the_real_arrival_of_every_tool() {
    let mut differences = Vec::new();
    for kind in latency_tools() {
        let session = tool_session(
            kind,
            &[("s", Mic), ("t", kind), ("o", Out)],
            &[("s", "t"), ("t", "o")],
        );
        let real = arrival(&session, "s");
        let facts = audiorouter_engine::AlignmentFacts {
            plugin_latency_samples: 0,
            media_loaded: kind == FirFilter,
        };
        let used =
            audiorouter_engine::alignment_latency_samples(find(&session, "t"), facts) as usize;
        let deliberate = matches!(kind, Delay | NodeKind::TimeShift);
        let expected = if deliberate { 0 } else { real };
        if used != expected {
            differences.push(format!(
                "{kind:?}: arrives at {real}, alignment uses {used}"
            ));
        }
        let declared = node_latency_samples(find(&session, "t")) as usize;
        if declared != real {
            differences.push(format!(
                "{kind:?}: arrives at {real}, route inspection declares {declared}"
            ));
        }
    }
    // A FIR Filter with no impulse response loaded passes the audio through.
    let bare = build(
        &[("s", Mic), ("t", FirFilter), ("o", Out)],
        &[("s", "t"), ("t", "o")],
        &[],
    );
    let used = audiorouter_engine::alignment_latency_samples(
        find(&bare, "t"),
        audiorouter_engine::AlignmentFacts::default(),
    );
    if used != 0 {
        differences.push(format!("FirFilter without a file: alignment uses {used}"));
    }
    println!("layer g alignment-vs-real: {differences:?}");
    assert_eq!(differences, Vec::<String>::new());
}

/// A tool's latency must not move with its settings, or alignment would be
/// right for the neutral ones only: a Pitch shifted up and down, and a Limiter
/// with every lookahead its range allows, including fractions of a millisecond.
#[test]
fn alignment_follows_the_settings_that_move_a_latency() {
    let facts = audiorouter_engine::AlignmentFacts::default();
    let mut differences = Vec::new();
    for (semitones, cents) in [
        (0.0, 0.0),
        (7.0, 0.0),
        (-12.0, 0.0),
        (12.0, 0.0),
        (0.0, 50.0),
        (-3.0, -100.0),
    ] {
        let mut session = tool_session(
            NodeKind::Pitch,
            &[("s", Mic), ("t", NodeKind::Pitch), ("o", Out)],
            &[("s", "t"), ("t", "o")],
        );
        let parameters = &mut find_mut(&mut session, "t").parameters;
        parameters.insert("semitones".into(), serde_json::json!(semitones));
        parameters.insert("cents".into(), serde_json::json!(cents));
        let real = arrival(&session, "s");
        let used =
            audiorouter_engine::alignment_latency_samples(find(&session, "t"), facts) as usize;
        // The vocoder's delay moves a little with the shift (about 100 frames at an
        // octave); neutral must be exact, the rest within the smear tolerance.
        let tolerance = if semitones == 0.0 && cents == 0.0 {
            0
        } else {
            PITCH_SHIFT_TOLERANCE
        };
        if real.abs_diff(used) > tolerance {
            differences.push(format!(
                "Pitch {semitones} st {cents} ct: arrives at {real}, alignment uses {used}"
            ));
        }
    }
    for lookahead in [0.0, 0.01, 0.25, 0.5, 1.25, 2.5, 5.0, 7.3, 9.99, 10.0] {
        let mut session = tool_session(
            Limiter,
            &[("s", Mic), ("t", Limiter), ("o", Out)],
            &[("s", "t"), ("t", "o")],
        );
        find_mut(&mut session, "t")
            .parameters
            .insert("lookaheadMs".into(), serde_json::json!(lookahead));
        let used =
            audiorouter_engine::alignment_latency_samples(find(&session, "t"), facts) as usize;
        let real = send(&session, "s", 0, Stimulus::Noise)
            .ok()
            .and_then(|recording| lag(&recording["o"][0]));
        if real != Some(used) {
            differences.push(format!(
                "Limiter {lookahead} ms: arrives at {real:?}, alignment uses {used}"
            ));
        }
    }
    println!("layer g settings: {differences:?}");
    assert_eq!(differences, Vec::<String>::new());
}

/// How far a shifted Pitch's measured arrival may be from the neutral 896 frames.
const PITCH_SHIFT_TOLERANCE: usize = 128;

pub const EXPECTED_LAYOUTS: usize = 69;
pub const EXPECTED_APART: usize = 24;

/// Tools whose response to the noise burst is spread over many frames (a
/// pitch shifter, the denoisers, a spectral gate, a voice changer, a FIR with
/// a real response) are compared with a window; the rest are a pure delay.
fn smears(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Pitch
            | NodeKind::Denoise
            | NodeKind::SpeechDenoise
            | NodeKind::SpectralGate
            | NodeKind::FunVoiceChanger
            | NodeKind::FirFilter
    )
}

/// F2 and F3 are refused today (the same input dry and processed in one
/// Mixer). When WP4 lets them play, both copies of the sound must arrive
/// together (GRAPH-10): the burst comes out of the Mixer as **one** copy, at
/// the latest of the two paths' own arrivals (each measured alone), with no
/// second copy anywhere, and never as silence. The judgement is
/// [`one_copy_arrives`], proved on synthetic outputs below (a dry copy at 0
/// beside an equal one at 240, and silence, both fail).
#[test]
fn same_input_dry_and_processed_must_arrive_together_once_it_plays() {
    let mut refused = 0;
    let mut played = 0;
    for kind in latency_tools() {
        if kind == Delay {
            continue; // Q3
        }
        let session = tool_session(
            kind,
            &[("s", Mic), ("t", kind), ("m", Mixer), ("o", Out)],
            &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
        );
        match send(&session, "s", 0, Stimulus::Noise) {
            Err(_) => refused += 1,
            Ok(recording) => {
                played += 1;
                let dry = tool_session(
                    kind,
                    &[("s", Mic), ("m", Mixer), ("o", Out)],
                    &[("s", "m"), ("m", "o")],
                );
                let wet = tool_session(
                    kind,
                    &[("s", Mic), ("t", kind), ("m", Mixer), ("o", Out)],
                    &[("s", "t"), ("t", "m"), ("m", "o")],
                );
                let expected = arrival(&dry, "s").max(arrival(&wet, "s"));
                let tolerance = if smears(kind) { SMEAR_TOLERANCE } else { 0 };
                let allowed = recording_echo(&wet, tolerance).max(0.3) * 1.5;
                if let Err(why) = one_copy_arrives(&recording["o"][0], expected, tolerance, allowed)
                {
                    panic!("{kind:?}: the dry and processed copies do not arrive together: {why}");
                }
            }
        }
    }
    println!(
        "layer g: same input dry and processed in a Mixer: {refused} refused today (F2), {played} played"
    );
    assert_eq!(refused + played, latency_tools().len() - 1);
}

/// What the tool does to the burst by itself (the echo ratio of its own run).
fn recording_echo(wet: &Session, tolerance: usize) -> f32 {
    let recording = send(wet, "s", 0, Stimulus::Noise).unwrap();
    echo_ratio(&recording["o"][0], tolerance)
}

fn burst_at(copies: &[(usize, f32)]) -> Vec<f32> {
    let mut output = vec![0.0f32; QUANTA * crate::harness::FRAMES];
    for (at, gain) in copies {
        for (index, sample) in crate::align::noise().iter().enumerate() {
            output[at + index] += sample * gain;
        }
    }
    output
}

/// The check itself, on synthetic outputs: one copy at the right frame passes;
/// a split (the old check's blind spot), a late copy, silence, and a wrong
/// frame all fail.
#[test]
fn one_copy_arrives_rejects_a_split_silence_and_a_wrong_frame() {
    assert!(one_copy_arrives(&burst_at(&[(240, 0.5)]), 240, 0, 0.3).is_ok());
    // Within the smear window.
    assert!(one_copy_arrives(&burst_at(&[(300, 0.5)]), 240, 96, 0.3).is_ok());
    // Dry at 0 and processed at 240, equal: the earliest-peak rule passed this.
    let split = one_copy_arrives(&burst_at(&[(0, 0.5), (240, 0.5)]), 240, 0, 0.3);
    assert!(split.is_err(), "{split:?}");
    // The second copy is weaker but real.
    assert!(one_copy_arrives(&burst_at(&[(240, 0.5), (0, 0.25)]), 240, 0, 0.3).is_err());
    // Silence, and a near-silent output.
    assert!(one_copy_arrives(&burst_at(&[]), 240, 0, 0.3).is_err());
    assert!(one_copy_arrives(&burst_at(&[(240, 1.0e-4)]), 240, 0, 0.3).is_err());
    // One copy, in the wrong place.
    assert!(one_copy_arrives(&burst_at(&[(0, 0.5)]), 240, 0, 0.3).is_err());
}

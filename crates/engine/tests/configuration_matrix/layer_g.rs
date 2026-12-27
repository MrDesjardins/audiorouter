//! Layer (g) tests: GRAPH-10 alignment. See `align.rs` for the method.
//!
//! GRAPH-10 asks the engine to align the paths of a Mixer before they
//! converge (finding F22). Since WP4 stage 4b the connected-Mixer compiler does
//! it for feeds that carry the same source (`alignment.rs`), so a Limiter's
//! 240 frames no longer separate the dry and the processed copy of one input;
//! the shipped dispatch (`compile_path_graph`) still does not, until stage 4c
//! moves it. Feeds that share no source are left on time: the open question
//! whether GRAPH-10 means every feed is one setting, and `layer_g_literal_pins.txt`
//! records what the literal reading gives.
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
    echo_ratio, lag, latency_tools, one_copy_arrives, send, send_with, Stimulus, QUANTA,
    SMEAR_TOLERANCE,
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
    arrival_via(session, source, false)
}

/// As [`arrival`], with every path given to the connected-Mixer compiler when
/// `connected` is set.
fn arrival_via(session: &Session, source: &str, connected: bool) -> usize {
    let recording = send_with(session, source, 0, Stimulus::Noise, connected).unwrap();
    lag(&recording["o"][0]).unwrap_or_else(|| panic!("{source}: nothing correlates with the noise"))
}

fn arrivals_via(session: &Session, sources: &[&str], connected: bool) -> Vec<usize> {
    sources
        .iter()
        .map(|source| arrival_via(session, source, connected))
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
    layouts_via(false)
}

/// Every layout with its arrivals, as the product dispatches it (`connected`
/// false) or with every path given to the connected-Mixer compiler.
fn layouts_via(connected: bool) -> Vec<(String, Vec<usize>)> {
    let arrivals = |session: &Session, sources: &[&str]| arrivals_via(session, sources, connected);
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

/// One tool in a chain `s -> t -> o`, with the settings it is measured at:
/// neutral for every tool; a shifted Pitch (the vocoder's delay moves a little
/// with the shift); and every Fun Voice Changer preset (a fixed 1,024-sample
/// delay is declared whatever the preset).
fn variants_of(kind: NodeKind) -> Vec<(String, serde_json::Map<String, serde_json::Value>)> {
    let mut variants = vec![(format!("{kind:?} neutral"), serde_json::Map::new())];
    if kind == NodeKind::Pitch {
        for (semitones, cents) in [
            (7.0, 0.0),
            (-12.0, 0.0),
            (12.0, 0.0),
            (0.0, 50.0),
            (-3.0, -100.0),
        ] {
            let mut settings = serde_json::Map::new();
            settings.insert("semitones".into(), serde_json::json!(semitones));
            settings.insert("cents".into(), serde_json::json!(cents));
            variants.push((format!("Pitch {semitones} st {cents} ct"), settings));
        }
    }
    if kind == NodeKind::FunVoiceChanger {
        for preset in audiorouter_domain::voice_changer::VOICE_PRESETS.iter() {
            variants.push((
                format!("FunVoiceChanger preset {}", preset.id),
                audiorouter_domain::voice_changer::voice_preset_parameters(preset),
            ));
        }
    }
    variants
}

/// For every tool kind and every settings variant of it: where a noise burst
/// really arrives against the figure alignment uses. Every tool is in the loop
/// (`tool_kinds`, not only those known to delay): a tool that gained latency
/// without saying so, or a "neutral" one that does delay, appears here.
///
/// A deliberate Delay and Time Shift are counted as 0 on purpose (Q3), and a
/// tool whose output is silent for the noise (a Gate under its threshold) has
/// no arrival to measure. Everything else must agree exactly, apart from the
/// stated deviations in [`DEVIATIONS`].
#[test]
fn alignment_uses_the_real_arrival_of_every_tool() {
    let mut differences = Vec::new();
    let mut deviations: Vec<String> = Vec::new();
    let mut unmeasured: Vec<String> = Vec::new();
    for kind in crate::graph::tool_kinds() {
        for (label, settings) in variants_of(kind) {
            let mut session = tool_session(
                kind,
                &[("s", Mic), ("t", kind), ("o", Out)],
                &[("s", "t"), ("t", "o")],
            );
            find_mut(&mut session, "t").parameters.extend(settings);
            let facts = audiorouter_engine::AlignmentFacts {
                media_loaded: kind == FirFilter,
                ..Default::default()
            };
            let used =
                audiorouter_engine::alignment_latency_samples(find(&session, "t"), facts) as usize;
            let real = match send(&session, "s", 0, Stimulus::Noise) {
                Ok(recording) => lag(&recording["o"][0]),
                Err(error) => {
                    unmeasured.push(format!("{label}: does not play alone ({error})"));
                    continue;
                }
            };
            let Some(real) = real else {
                unmeasured.push(format!("{label}: no output correlates with the noise"));
                continue;
            };
            let deliberate = matches!(kind, Delay | NodeKind::TimeShift);
            let expected = if deliberate { 0 } else { real };
            if used != expected {
                deviations.push(format!("{label}: arrives at {real}, alignment uses {used}"));
            }
            // Route inspection's figure (neutral settings, as the catalog shows).
            if label.ends_with("neutral") && !deliberate {
                let declared = node_latency_samples(find(&session, "t")) as usize;
                if declared != real {
                    differences.push(format!(
                        "{label}: arrives at {real}, route inspection declares {declared}"
                    ));
                }
            }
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
    println!("layer g alignment-vs-real deviations: {deviations:#?}");
    println!("layer g alignment-vs-real unmeasured: {unmeasured:#?}");
    assert_eq!(differences, Vec::<String>::new());
    assert_eq!(deviations, DEVIATIONS, "stated deviations changed");
    assert_eq!(
        unmeasured, UNMEASURED,
        "tools that cannot be measured changed"
    );
}

/// Where a tool's measured arrival differs from the figure alignment uses (the
/// neutral figure, which is what the compiler can know), measured 2026-12-26.
/// Every other tool at every other setting arrives exactly where alignment
/// says, to the frame.
///
/// * Pitch moves a little with the shift: up to 103 frames (2.1 ms) early at an
///   octave down, a few frames late at the small shifts. Alignment uses 896
///   whatever the setting, so a shifted Pitch beside its own dry copy is up to
///   2.1 ms apart (a comb filter at about 470 Hz and its odd multiples). This is
///   a stated limit of the fixed figure, not a measurement error.
/// * Fun Voice Changer presets that filter (radio, megaphone, telephone) add the
///   group delay of their filters, 3 to 5 frames. Whisper replaces the sound
///   with noise shaped by the input's level; its correlation peak sits 160
///   frames (3.3 ms) late, and the cause is not investigated.
const DEVIATIONS: &[&str] = &[
    "Pitch 7 st 0 ct: arrives at 855, alignment uses 896",
    "Pitch -12 st 0 ct: arrives at 793, alignment uses 896",
    "Pitch 12 st 0 ct: arrives at 869, alignment uses 896",
    "Pitch 0 st 50 ct: arrives at 894, alignment uses 896",
    "Pitch -3 st -100 ct: arrives at 897, alignment uses 896",
    "FunVoiceChanger preset radio: arrives at 1027, alignment uses 1024",
    "FunVoiceChanger preset megaphone: arrives at 1027, alignment uses 1024",
    "FunVoiceChanger preset telephone: arrives at 1029, alignment uses 1024",
    "FunVoiceChanger preset whisper: arrives at 1184, alignment uses 1024",
];

/// Tools with no arrival to measure with a noise burst: the Fun Voice Changer
/// presets that shift the pitch (or correct it), whose output is not the input
/// delayed, so a cross-correlation with the noise finds nothing. Their delay is
/// the fixed 1,024 samples the effect declares, held by the neutral and
/// filtering presets above. Every other tool is measured.
const UNMEASURED: &[&str] = &[
    "FunVoiceChanger preset pitchCorrectSubtle: no output correlates with the noise",
    "FunVoiceChanger preset pitchCorrectHard: no output correlates with the noise",
    "FunVoiceChanger preset deep: no output correlates with the noise",
    "FunVoiceChanger preset chipmunk: no output correlates with the noise",
    "FunVoiceChanger preset monster: no output correlates with the noise",
    "FunVoiceChanger preset child: no output correlates with the noise",
    "FunVoiceChanger preset robot: no output correlates with the noise",
    "FunVoiceChanger preset alien: no output correlates with the noise",
];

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

/// F2 and F3: the same input dry and processed in one Mixer. The shipped
/// dispatch still refuses them (stage 4c moves the dispatch); the connected-Mixer
/// compiler plays them since stage 4b, and both copies must arrive together
/// (GRAPH-10): the burst comes out as **one** copy, at the latest of the two
/// paths' own arrivals (each measured alone), with no second copy anywhere, and
/// never as silence. The judgement is [`one_copy_arrives`], proved on synthetic
/// outputs below (a dry copy at 0 beside an equal one at 240, and silence, both
/// fail). Every latency tool is run in one Mixer, in connected Mixers and in an
/// Input Switch, under both readings of the rule: the aligned pair is the same
/// source in all of them.
#[test]
fn same_input_dry_and_processed_must_arrive_together_once_it_plays() {
    use audiorouter_engine::AlignmentRule::{EveryFeed, SharedSource};
    let mut played = 0;
    for rule in [SharedSource, EveryFeed] {
        for kind in latency_tools() {
            if kind == Delay {
                continue; // Q3: a deliberate delay stays an echo, by design.
            }
            let dry = build(
                &[("s", Mic), ("m", Mixer), ("o", Out)],
                &[("s", "m"), ("m", "o")],
                &[],
            );
            let wet = tool_session(
                kind,
                &[("s", Mic), ("t", kind), ("m", Mixer), ("o", Out)],
                &[("s", "t"), ("t", "m"), ("m", "o")],
            );
            let expected = arrival(&dry, "s").max(arrival(&wet, "s"));
            let tolerance = if smears(kind) { SMEAR_TOLERANCE } else { 0 };
            let allowed = recording_echo(&wet, tolerance).max(0.3) * 1.5;
            let mut layouts: Vec<(String, Session)> = vec![
                (
                    "one Mixer".into(),
                    tool_session(
                        kind,
                        &[("s", Mic), ("t", kind), ("m", Mixer), ("o", Out)],
                        &[("s", "m"), ("s", "t"), ("t", "m"), ("m", "o")],
                    ),
                ),
                (
                    "connected Mixers".into(),
                    tool_session(
                        kind,
                        &[
                            ("s", Mic),
                            ("q", Mic),
                            ("t", kind),
                            ("m", Mixer),
                            ("n", Mixer),
                            ("o", Out),
                        ],
                        &[
                            ("s", "m"),
                            ("s", "t"),
                            ("t", "m"),
                            ("m", "n"),
                            ("q", "n"),
                            ("n", "o"),
                        ],
                    ),
                ),
            ];
            for selected in ["a", "b"] {
                let mut session = tool_session(
                    kind,
                    &[
                        ("s", Mic),
                        ("t", kind),
                        ("w", NodeKind::InputSwitch),
                        ("o", Out),
                    ],
                    &[("s", "w.a"), ("s", "t"), ("t", "w.b"), ("w", "o")],
                );
                find_mut(&mut session, "w")
                    .parameters
                    .insert("selected".into(), serde_json::json!(selected));
                layouts.push((format!("Input Switch on {selected}"), session));
            }
            for (layout, session) in layouts {
                let recording = crate::harness::with_alignment_rule(rule, || {
                    send_with(&session, "s", 0, Stimulus::Noise, true)
                })
                .unwrap_or_else(|why| panic!("{kind:?} in {layout} did not play: {why}"));
                played += 1;
                if let Err(why) = one_copy_arrives(&recording["o"][0], expected, tolerance, allowed)
                {
                    panic!(
                        "{kind:?} in {layout} ({rule:?}): the dry and processed copies do not arrive together: {why}"
                    );
                }
            }
        }
    }
    println!(
        "layer g: same input dry and processed, through the connected compiler: {played} runs"
    );
    assert_eq!(played, 2 * (latency_tools().len() - 1) * 4);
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

/// Sources that share nothing keep the arrivals they have today under the
/// connected compiler too (the shared-source rule leaves them alone), and the
/// literal reading of GRAPH-10 puts every source of a Mixer at its latest
/// arrival. The literal rule's exact arrivals are pinned in
/// `layer_g_literal_pins.txt`: each line differs from `layer_g_pins.txt` only
/// where sources meet in a Mixer, and a Delay's deliberate 10 ms is added on
/// top of the aligned arrival of the others (Q3).
#[test]
fn the_connected_compiler_keeps_unshared_arrivals_and_the_literal_rule_aligns_them() {
    use audiorouter_engine::AlignmentRule::{EveryFeed, SharedSource};
    let today = render(&layouts());
    let shared = render(&crate::harness::with_alignment_rule(SharedSource, || {
        layouts_via(true)
    }));
    assert_eq!(
        shared.replace("\r\n", "\n"),
        today.replace("\r\n", "\n"),
        "feeds that share no source must keep their arrivals through the connected compiler"
    );
    let literal = crate::harness::with_alignment_rule(EveryFeed, || layouts_via(true));
    let rendered = render(&literal);
    if std::env::var_os("AUDIOROUTER_MATRIX_PRINT_PINS").is_some() {
        println!("{rendered}");
    }
    assert_eq!(
        rendered.replace("\r\n", "\n"),
        LITERAL_PINS.replace("\r\n", "\n"),
        "an arrival under the literal rule moved"
    );
    for (label, frames) in &literal {
        if label.starts_with("Delay ") || label.ends_with(" alone") {
            continue;
        }
        assert!(
            frames.iter().all(|frame| *frame == frames[0]),
            "{label}: {frames:?}: every feed of a Mixer must arrive together under the literal rule"
        );
    }
}

/// The exact arrivals of every layout with every path on the connected
/// compiler under `AlignmentRule::EveryFeed`, `label|a,b,c`.
const LITERAL_PINS: &str = include_str!("layer_g_literal_pins.txt");

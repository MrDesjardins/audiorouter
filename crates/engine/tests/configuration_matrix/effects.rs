//! A known, non-unity effect for every tool that has one the matrix can state
//! (review item A6). Layers a to c use neutral settings, so a tool that does
//! nothing at all passes them as a unity gain; here each tool is set to change
//! the sound by a stated amount and the engine must change it by that amount.
//!
//! Every tool kind is named in [`covered`], so a new tool fails the build of
//! this file until someone says how it is held, or why it cannot be.
use audiorouter_domain::{NodeKind, Session};
use serde_json::{json, Value};

use crate::gaps::build;
use crate::graph::{find_mut, set_flags, tool_kinds};
use crate::harness::{play_multi, play_single, Drive, Run, Signal, FRAMES};
use crate::oracle::columns;

use NodeKind::{PhysicalInput as Mic, PhysicalOutput as Out};

/// How a tool is held to a non-unity effect.
enum How {
    /// A constant `level` at the input comes out multiplied by `factor` (DC).
    Level { level: f32, factor: f32 },
    /// A tone of `hz` (-20 dB) comes out with its RMS multiplied by `factor`,
    /// within `tolerance` of the input's RMS, measured over the last 3 quanta
    /// (384 frames, a whole number of periods at 1 kHz).
    Tone {
        hz: f32,
        factor: f32,
        tolerance: f32,
    },
    /// The tool changes timing, pitch, spectrum or the signal itself, so a
    /// constant cannot show it. The reason is the review's, and the tool is
    /// held elsewhere (named here).
    Elsewhere(&'static str),
}

struct Case {
    kind: NodeKind,
    settings: Value,
    how: How,
}

fn db(value: f32) -> f32 {
    10f32.powf(value / 20.0)
}

/// Exhaustive on purpose: a new tool kind must be placed here.
fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for kind in tool_kinds() {
        let case = match kind {
            NodeKind::Gain => Case {
                kind,
                settings: json!({ "gainDb": -6.0 }),
                how: How::Level {
                    level: 0.008,
                    factor: db(-6.0),
                },
            },
            NodeKind::Volume => Case {
                kind,
                settings: json!({ "percent": 25.0 }),
                how: How::Level {
                    level: 0.008,
                    factor: 0.25,
                },
            },
            NodeKind::Mute => Case {
                kind,
                settings: json!({ "muted": true }),
                how: How::Level {
                    level: 0.008,
                    factor: 0.0,
                },
            },
            // Threshold out of reach and ratio 1: only the make-up gain acts.
            NodeKind::Compressor => Case {
                kind,
                settings: json!({ "thresholdDb": 0.0, "ratio": 1.0, "kneeDb": 0.0, "makeupDb": 6.0 }),
                how: How::Level {
                    level: 0.008,
                    factor: db(6.0),
                },
            },
            // Everything is below the threshold, so the gate is closed and
            // the signal is lowered by its range.
            NodeKind::Gate => Case {
                kind,
                settings: json!({ "thresholdDb": 0.0, "rangeDb": 20.0, "ratio": 20.0 }),
                how: How::Level {
                    level: 0.008,
                    factor: db(-20.0),
                },
            },
            // The loudest the limiter lets through is its ceiling.
            NodeKind::Limiter => Case {
                kind,
                settings: json!({ "ceilingDb": -12.0, "lookaheadMs": 0.0 }),
                how: How::Level {
                    level: 0.8,
                    factor: db(-12.0) / 0.8,
                },
            },
            // A low shelf of +6 dB below 500 Hz lifts a constant by 6 dB.
            NodeKind::BassTreble => Case {
                kind,
                settings: json!({ "bassDb": 6.0 }),
                how: How::Level {
                    level: 0.008,
                    factor: db(6.0),
                },
            },
            NodeKind::ParametricEq => Case {
                kind,
                settings: json!({
                    "band0Enabled": true, "band0Type": "lowShelf",
                    "band0FrequencyHz": 1000.0, "band0Q": 0.707, "band0GainDb": 6.0
                }),
                how: How::Level {
                    level: 0.008,
                    factor: db(6.0),
                },
            },
            // A peaking band leaves a constant alone, so the 1 kHz band is
            // held with a 1 kHz tone: 384 frames are exactly 8 periods.
            NodeKind::GraphicEq => Case {
                kind,
                settings: json!({ "band5Db": 6.0 }),
                how: How::Tone {
                    hz: 1000.0,
                    factor: db(6.0),
                    tolerance: 0.02,
                },
            },
            NodeKind::Plugin => Case {
                kind,
                settings: json!({}),
                // The stand-in plugin halves its input (see `harness`).
                how: How::Level {
                    level: 0.008,
                    factor: 0.5,
                },
            },
            NodeKind::Meter => Case {
                kind,
                settings: json!({}),
                how: How::Elsewhere(
                    "a Meter only reads; it must not change the sound (layer c, unity)",
                ),
            },
            NodeKind::Delay => Case {
                kind,
                settings: json!({}),
                how: How::Elsewhere("only timing changes; held by layer g and layer e"),
            },
            // Full strength takes a 50 Hz hum down. The notch is narrow and settles
            // slowly (44 % of the hum is left after 128 ms; the DSP states -36 dB
            // at the centre), so the case holds "well below half", not the limit.
            NodeKind::Dehum => Case {
                kind,
                settings: json!({ "frequencyHz": 50.0, "amountPercent": 100.0, "harmonics": 1 }),
                how: How::Tone {
                    hz: 50.0,
                    factor: 0.3,
                    tolerance: 0.3,
                },
            },
            NodeKind::Declick => Case {
                kind,
                settings: json!({}),
                how: How::Elsewhere(
                    "acts on clicks, not on a constant; held by the engine's own tests",
                ),
            },
            NodeKind::Duck => Case {
                kind,
                settings: json!({}),
                how: How::Elsewhere("acts on a key signal; held by `layer_d` (Duck with a key)"),
            },
            NodeKind::Pitch
            | NodeKind::Denoise
            | NodeKind::SpeechDenoise
            | NodeKind::SpectralGate
            | NodeKind::FirFilter
            | NodeKind::FunVoiceChanger
            | NodeKind::TimeShift => Case {
                kind,
                settings: json!({}),
                how: How::Elsewhere("opaque to a constant; rows are held by energy and by layer g"),
            },
            other => panic!("{other:?} is a tool kind with no entry here: say how it is held"),
        };
        cases.push(case);
    }
    cases
}

/// Every tool kind with the settings that make it change the sound (empty
/// where the catalog's own defaults already do, or where none can be stated).
pub fn audible_settings() -> Vec<(NodeKind, Value)> {
    cases()
        .into_iter()
        .map(|case| (case.kind, case.settings))
        .collect()
}

fn session_with(case: &Case) -> Session {
    let mut session = build(
        &[("x", case.kind), ("m", Mic), ("o", Out)],
        &[("m", "x"), ("x", "o")],
        &[],
    );
    // `build` made the source second in the list; the order does not matter.
    if let Value::Object(map) = &case.settings {
        let node = find_mut(&mut session, "x");
        for (name, value) in map {
            node.parameters.insert(name.clone(), value.clone());
        }
    }
    session
}

#[test]
fn every_tool_is_placed_and_the_levelled_ones_change_the_sound_as_stated() {
    let mut held = 0;
    let mut named = 0;
    let mut report = Vec::new();
    for case in cases() {
        match &case.how {
            How::Elsewhere(reason) => {
                named += 1;
                report.push(format!("{:?} is held elsewhere: {reason}", case.kind));
            }
            How::Tone {
                hz,
                factor,
                tolerance,
            } => {
                let mut session = session_with(&case);
                let source = find_mut(&mut session, "m");
                source.kind = NodeKind::TestSignal;
                source.parameters.insert("frequencyHz".into(), json!(hz));
                source.parameters.insert("levelDb".into(), json!(-20.0));
                source
                    .parameters
                    .insert("durationMs".into(), json!(600_000.0));
                // A burst run lasts 48 quanta, which a narrow notch needs to settle.
                let drive = Drive {
                    signal: Signal::Burst,
                    ..crate::harness::drive_all(&session)
                };
                let run =
                    play_multi(&session, &drive).unwrap_or_else(|e| panic!("{:?}: {e}", case.kind));
                let stream = run.stream("o").expect("the output plays");
                let window = whole_periods(*hz) * FRAMES;
                let tail = &stream[0][stream[0].len() - window..];
                let got = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
                let input = 0.1 / std::f32::consts::SQRT_2;
                let want = input * factor;
                report.push(format!("{:?}: want {want:.6}, got {got:.6}", case.kind));
                assert!(
                    (got - want).abs() <= input * tolerance,
                    "{:?}: tone RMS want {want:.6}, got {got:.6}",
                    case.kind
                );
                held += 1;
            }
            How::Level { level, factor } => {
                let session = session_with(&case);
                let drive = Drive {
                    values: vec![*level; 2],
                    signal: Signal::Constant,
                };
                let run =
                    play_multi(&session, &drive).unwrap_or_else(|e| panic!("{:?}: {e}", case.kind));
                let block = &run.last()["o"];
                for (channel, samples) in block.iter().enumerate() {
                    let mean = samples.iter().sum::<f32>() / samples.len() as f32;
                    let want = level * factor;
                    let allowed = 3.0e-5 + 5.0e-3 * want.abs();
                    report.push(format!(
                        "{:?} ch{channel}: want {want:.6}, got {mean:.6}",
                        case.kind
                    ));
                    assert!(
                        (mean - want).abs() <= allowed,
                        "{:?} ch{channel}: want {want:.6} (x{factor:.4}), got {mean:.6}",
                        case.kind
                    );
                    assert_eq!(samples.len(), FRAMES);
                }
                held += 1;
            }
        }
    }
    println!("effects: {held} tools held to a stated effect, {named} named with a reason");
    assert_eq!((held, named), (EFFECT_HELD, EFFECT_NAMED), "{report:#?}");
}

pub const EFFECT_HELD: usize = 11;
pub const EFFECT_NAMED: usize = 11;

/// The fewest quanta that hold a whole number of periods of `hz`: 3 for
/// 1 kHz (8 periods), 15 for 50 Hz (2 periods).
fn whole_periods(hz: f32) -> usize {
    (1..=crate::harness::BURST_QUANTA)
        .find(|quanta| {
            let periods = (*quanta * FRAMES) as f64 * f64::from(hz) / 48_000.0;
            (periods - periods.round()).abs() < 1.0e-6
        })
        .expect("a window of whole periods fits in the run")
}

/// One layout for the off/bypass check: the tool `x` between source `m` and
/// the rest, and the same layout without the tool.
struct Layout {
    name: &'static str,
    nodes: &'static [(&'static str, NodeKind)],
    with_tool: &'static [(&'static str, &'static str)],
    without_tool: &'static [(&'static str, &'static str)],
    single_chain: bool,
}

use NodeKind::{Mixer, PhysicalInput as Mic2};

const LAYOUTS: [Layout; 3] = [
    Layout {
        name: "single chain",
        nodes: &[("x", NodeKind::Gain), ("m", Mic), ("o", Out)],
        with_tool: &[("m", "x"), ("x", "o")],
        without_tool: &[("m", "o")],
        single_chain: true,
    },
    Layout {
        name: "one Mixer",
        nodes: &[
            ("x", NodeKind::Gain),
            ("m", Mic),
            ("p", Mic2),
            ("a", Mixer),
            ("o", Out),
        ],
        with_tool: &[("m", "x"), ("x", "a"), ("p", "a"), ("a", "o")],
        without_tool: &[("m", "a"), ("p", "a"), ("a", "o")],
        single_chain: false,
    },
    Layout {
        name: "connected Mixers",
        nodes: &[
            ("x", NodeKind::Gain),
            ("m", Mic),
            ("p", Mic2),
            ("q", Mic2),
            ("a", Mixer),
            ("b", Mixer),
            ("o", Out),
        ],
        with_tool: &[
            ("m", "x"),
            ("x", "a"),
            ("p", "a"),
            ("a", "b"),
            ("q", "b"),
            ("b", "o"),
        ],
        without_tool: &[("m", "a"), ("p", "a"), ("a", "b"), ("q", "b"), ("b", "o")],
        single_chain: false,
    },
];

/// A tool with an audible, non-neutral setting that is switched off or
/// bypassed passes its input unchanged (Q1 to Q4 in the oracle: off and
/// bypass are dry). Layers a to c only run tools at neutral settings, so a
/// tool that kept acting while off would pass them; here each tool that has a
/// stated effect above is set to it, then switched off, bypassed and both, in
/// the single-chain, one-Mixer and connected-Mixer compilers, and the output
/// must equal the same route with the tool removed.
#[test]
fn an_off_or_bypassed_tool_with_an_audible_setting_is_dry_in_every_compiler() {
    let mut checked = 0;
    for case in cases() {
        let tone = match &case.how {
            How::Level { .. } => None,
            How::Tone { hz, .. } => Some(*hz),
            How::Elsewhere(_) => continue,
        };
        for layout in &LAYOUTS {
            let mut nodes = layout.nodes.to_vec();
            nodes[0].1 = case.kind;
            let make = |links: &[(&str, &str)], keep_tool: bool| {
                let kept: Vec<_> = nodes
                    .iter()
                    .copied()
                    .filter(|(id, _)| keep_tool || *id != "x")
                    .collect();
                let mut session = build(&kept, links, &[]);
                if let (true, Value::Object(map)) = (keep_tool, &case.settings) {
                    let node = find_mut(&mut session, "x");
                    for (name, value) in map {
                        node.parameters.insert(name.clone(), value.clone());
                    }
                }
                // The single-chain compiler needs a device input, so it keeps
                // the Mic and a voiced burst there.
                if let (Some(hz), false) = (tone, layout.single_chain) {
                    let source = find_mut(&mut session, "m");
                    source.kind = NodeKind::TestSignal;
                    source.parameters.insert("frequencyHz".into(), json!(hz));
                    source.parameters.insert("levelDb".into(), json!(-20.0));
                    source
                        .parameters
                        .insert("durationMs".into(), json!(600_000.0));
                }
                session
            };
            let reference = make(layout.without_tool, false);
            let drive_for = |session: &Session| match (&case.how, tone) {
                (How::Level { level, .. }, _) => Drive {
                    values: vec![*level; columns(session).len()],
                    signal: Signal::Constant,
                },
                _ => Drive {
                    signal: Signal::Burst,
                    ..crate::harness::drive_all(session)
                },
            };
            let drive = drive_for(&reference);
            let play = |session: &Session| -> Result<Run, _> {
                if layout.single_chain {
                    play_single(session, &drive)
                } else {
                    play_multi(session, &drive)
                }
            };
            let dry = play(&reference).unwrap_or_else(|e| {
                panic!(
                    "{:?} in {}: the route without the tool: {e}",
                    case.kind, layout.name
                )
            });
            let dry_stream = dry.stream("o").expect("the output plays");
            for (enabled, bypass, label) in [
                (false, false, "off"),
                (true, true, "bypassed"),
                (false, true, "off and bypassed"),
            ] {
                let mut session = make(layout.with_tool, true);
                set_flags(&mut session, "x", enabled, bypass);
                let run = play(&session)
                    .unwrap_or_else(|e| panic!("{:?} {label} in {}: {e}", case.kind, layout.name));
                let stream = run.stream("o").expect("the output plays");
                assert_eq!(stream.len(), dry_stream.len());
                let mut worst = 0.0f32;
                let mut energy = 0.0f32;
                for (got, want) in stream.iter().zip(&dry_stream) {
                    assert_eq!(got.len(), want.len());
                    for (a, b) in got.iter().zip(want) {
                        worst = worst.max((a - b).abs());
                        energy = energy.max(b.abs());
                    }
                }
                assert!(
                    energy > 1.0e-4,
                    "{:?} {label} in {}: the dry route is silent, nothing is shown",
                    case.kind,
                    layout.name
                );
                assert!(
                    worst <= 1.0e-5 + 1.0e-4 * energy,
                    "{:?} {label} in {}: differs from dry by {worst} (dry peak {energy})",
                    case.kind,
                    layout.name
                );
                checked += 1;
            }
        }
    }
    println!("effects: {checked} off/bypass runs equal dry");
    assert_eq!(checked, OFF_BYPASS_RUNS);
}

pub const OFF_BYPASS_RUNS: usize = 99;

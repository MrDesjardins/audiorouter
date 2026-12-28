//! Layer (g): GRAPH-10, where does each source's sound arrive?
//!
//! A burst of noise is sent through one source and the outputs are recorded for
//! [`QUANTA`] quanta. Where the burst's cross-correlation peaks says how long
//! that source's path takes. GRAPH-10 says the paths of one Mixer
//! are aligned before they converge, so every source of a Mixer must peak at
//! the same frame. The expected frame is measured, not read from the engine's
//! latency table: it is where the tool's own response peaks when it is alone
//! on the route, so a wrong declared latency shows as a misalignment.
//!
//! Tools whose response is a smear rather than a delta (a pitch shifter, a
//! spectral denoiser) are compared with [`SMEAR_TOLERANCE`] frames.
use audiorouter_domain::{NodeKind, Session};
use audiorouter_engine::AudioBlock;
use std::collections::BTreeMap;

use crate::graph::{find, role, Role};
use crate::harness::{compile_choosing, drive_all, FRAMES};

pub const QUANTA: usize = 48;
/// How far, in frames, the peak of a smeared response may sit from the delta
/// of the aligned dry path.
pub const SMEAR_TOLERANCE: usize = 96;

/// What each output carried while an impulse went in: per sink, per channel,
/// `QUANTA * FRAMES` samples.
pub type Recording = BTreeMap<String, Vec<Vec<f32>>>;

/// What is sent into the source at the start of the run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stimulus {
    /// [`NOISE_FRAMES`] of deterministic white noise: its cross-correlation
    /// with the output gives the delay of a tool that smears an impulse.
    Noise,
}

/// Frames of [`Stimulus::Noise`].
pub const NOISE_FRAMES: usize = 128;
/// The longest delay [`lag`] looks for.
pub const MAX_LAG: usize = 2_048;

/// The noise burst, the same in every run: a 32-bit LCG scaled to +-0.25.
pub fn noise() -> Vec<f32> {
    let mut state = 0x1234_5678_u32;
    (0..NOISE_FRAMES)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((state >> 8) as f32 / (1 << 24) as f32 - 0.5) * 0.5
        })
        .collect()
}

/// The delay, in frames, at which `output` best matches the noise burst that
/// went in: the maximum of the cross-correlation over 0 to [`MAX_LAG`] frames.
/// `None` when the output carries nothing correlated with it.
pub fn lag(output: &[f32]) -> Option<usize> {
    let (correlation, energy) = correlations(output);
    let mut best: Option<(usize, f32)> = None;
    for (lag, sum) in correlation.iter().enumerate() {
        if best.is_none_or(|(_, top)| *sum > top) {
            best = Some((lag, *sum));
        }
    }
    best.filter(|(_, top)| *top > 0.05 * energy)
        .map(|(lag, _)| lag)
}

/// The size of the cross-correlation with the noise burst at every delay from
/// 0 to [`MAX_LAG`] frames, and the burst's own energy.
pub fn correlations(output: &[f32]) -> (Vec<f32>, f32) {
    let stimulus = noise();
    let energy: f32 = stimulus.iter().map(|s| s * s).sum();
    let correlation = (0..=MAX_LAG.min(output.len().saturating_sub(NOISE_FRAMES)))
        .map(|lag| {
            stimulus
                .iter()
                .zip(&output[lag..])
                .map(|(a, b)| a * b)
                .sum::<f32>()
                .abs()
        })
        .collect();
    (correlation, energy)
}

/// Whether the one sound that went in arrives as **one** copy at `expected`
/// frames (within `tolerance`): the check for a Mixer fed by the same input
/// dry and through a tool (GRAPH-10). It fails on silence, on an arrival at
/// the wrong frame, and on a second copy elsewhere in the output (a dry copy
/// at 0 beside a processed one at 240, however the peak is picked).
/// `allowed_ratio` is the largest correlation, outside the window around the
/// main arrival, that is no fault, as a share of the main one: a tool that
/// smears or echoes has some of its own.
pub fn one_copy_arrives(
    output: &[f32],
    expected: usize,
    tolerance: usize,
    allowed_ratio: f32,
) -> Result<(), String> {
    let (correlation, energy) = correlations(output);
    let Some((main, top)) =
        correlation
            .iter()
            .copied()
            .enumerate()
            .fold(None::<(usize, f32)>, |best, (lag, sum)| match best {
                Some((_, top)) if top >= sum => best,
                _ => Some((lag, sum)),
            })
    else {
        return Err("the output is empty".to_owned());
    };
    if top <= 0.05 * energy {
        return Err("silence: nothing correlates with the sound that went in".to_owned());
    }
    if main.abs_diff(expected) > tolerance {
        return Err(format!("arrives at {main}, expected {expected}"));
    }
    let second = correlation
        .iter()
        .enumerate()
        .filter(|(lag, _)| lag.abs_diff(main) > tolerance + 1)
        .fold(
            (0, 0.0f32),
            |best, (lag, sum)| {
                if *sum > best.1 {
                    (lag, *sum)
                } else {
                    best
                }
            },
        );
    if second.1 > allowed_ratio * top {
        return Err(format!(
            "a second copy arrives at {} ({:.2} of the main one at {main})",
            second.0,
            second.1 / top
        ));
    }
    Ok(())
}

/// The largest correlation outside `tolerance` of the main arrival, as a share
/// of the main one: what a tool does to the sound by itself.
pub fn echo_ratio(output: &[f32], tolerance: usize) -> f32 {
    let (correlation, _) = correlations(output);
    let (main, top) =
        correlation
            .iter()
            .copied()
            .enumerate()
            .fold(
                (0, 0.0f32),
                |best, (lag, sum)| {
                    if sum > best.1 {
                        (lag, sum)
                    } else {
                        best
                    }
                },
            );
    if top <= 0.0 {
        return 0.0;
    }
    correlation
        .iter()
        .enumerate()
        .filter(|(lag, _)| lag.abs_diff(main) > tolerance + 1)
        .map(|(_, sum)| *sum)
        .fold(0.0f32, f32::max)
        / top
}

pub fn send(
    session: &Session,
    source: &str,
    channel: usize,
    stimulus: Stimulus,
) -> Result<Recording, String> {
    send_with(session, source, channel, stimulus, false)
}

/// As [`send`], with every path given to the connected-Mixer compiler when
/// `connected` is set (under the alignment rule of [`crate::harness::with_alignment_rule`]).
pub fn send_with(
    session: &Session,
    source: &str,
    channel: usize,
    stimulus: Stimulus,
    connected: bool,
) -> Result<Recording, String> {
    let drive = drive_all(session);
    let set = compile_choosing(session, &drive, connected, false)
        .map_err(|error| error.to_string())?
        .set;
    let mut recording = Recording::new();
    for quantum in 0..QUANTA {
        for path in set.paths() {
            let inputs = path
                .input_node_ids()
                .iter()
                .map(|id| {
                    let width = find(session, id.as_str())
                        .ports
                        .iter()
                        .find(|port| port.name == "out")
                        .map_or(2, |port| usize::from(port.channels));
                    let mut block = AudioBlock::new(width, FRAMES).unwrap();
                    if quantum == 0 && id.as_str() == source {
                        match stimulus {
                            Stimulus::Noise => block.channel_mut(channel).unwrap()[..NOISE_FRAMES]
                                .copy_from_slice(&noise()),
                        }
                    }
                    block
                })
                .collect::<Vec<_>>();
            let mut scratch = AudioBlock::new(path.mixer_channels(), FRAMES).unwrap();
            let mut outputs = path
                .output_node_ids()
                .iter()
                .map(|id| {
                    let width = find(session, id.as_str())
                        .ports
                        .iter()
                        .find(|port| port.name == "in")
                        .map_or(2, |port| usize::from(port.channels));
                    AudioBlock::new(width, FRAMES).unwrap()
                })
                .collect::<Vec<_>>();
            path.process(
                &inputs,
                &mut scratch,
                &mut outputs.iter_mut().collect::<Vec<_>>(),
            )
            .map_err(|error| format!("process: {error:?}"))?;
            for (id, block) in path.output_node_ids().iter().zip(&outputs) {
                let channels = recording
                    .entry(id.as_str().to_owned())
                    .or_insert_with(|| vec![Vec::new(); block.channels()]);
                for (index, samples) in channels.iter_mut().enumerate() {
                    samples.extend_from_slice(block.channel(index).unwrap());
                }
            }
        }
    }
    Ok(recording)
}

/// Tools that delay the signal or smear it; the rest are the identity or a
/// gain on an impulse. Exhaustive: a new tool kind must say which it is.
pub fn is_latency_tool(kind: NodeKind) -> bool {
    match kind {
        NodeKind::Pitch
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::SpectralGate
        | NodeKind::FirFilter
        | NodeKind::FunVoiceChanger
        | NodeKind::TimeShift => true,
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::TestSignal
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::GraphicEq
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::AudioFile
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Duck
        | NodeKind::Soundboard
        | NodeKind::Instrument => false,
    }
}

pub fn latency_tools() -> Vec<NodeKind> {
    NodeKind::ALL
        .iter()
        .copied()
        .filter(|kind| role(*kind) == Role::Tool && is_latency_tool(*kind))
        .collect()
}

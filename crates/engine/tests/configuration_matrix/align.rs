//! Layer (g): GRAPH-10, where does each source's sound arrive?
//!
//! An impulse (0.25 on one channel at frame 0) is sent through one source and
//! the outputs are recorded for [`QUANTA`] quanta. Where the impulse peaks says
//! how long that source's path takes. GRAPH-10 says the paths of one Mixer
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
use crate::harness::{compile_multi, drive_all, FRAMES};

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
    /// 0.25 on one sample: shows a pure delay as a peak.
    Impulse,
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
    let stimulus = noise();
    let energy: f32 = stimulus.iter().map(|s| s * s).sum();
    let mut best: Option<(usize, f32)> = None;
    for lag in 0..=MAX_LAG.min(output.len().saturating_sub(NOISE_FRAMES)) {
        let sum: f32 = stimulus
            .iter()
            .zip(&output[lag..])
            .map(|(a, b)| a * b)
            .sum();
        if best.is_none_or(|(_, top)| sum.abs() > top) {
            best = Some((lag, sum.abs()));
        }
    }
    best.filter(|(_, top)| *top > 0.05 * energy)
        .map(|(lag, _)| lag)
}

pub fn impulse(session: &Session, source: &str, channel: usize) -> Result<Recording, String> {
    send(session, source, channel, Stimulus::Impulse)
}

pub fn send(
    session: &Session,
    source: &str,
    channel: usize,
    stimulus: Stimulus,
) -> Result<Recording, String> {
    let drive = drive_all(session);
    let set = compile_multi(session, &drive).map_err(|error| error.to_string())?;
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
                            Stimulus::Impulse => block.channel_mut(channel).unwrap()[0] = 0.25,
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

/// The first frame whose level is within 1 % of the loudest sample of an
/// output (all channels), or `None` if it stayed silent.
pub fn peak_frame(channels: &[Vec<f32>]) -> Option<usize> {
    let top = channels
        .iter()
        .flatten()
        .fold(0.0f32, |top, sample| top.max(sample.abs()));
    if top <= 1.0e-5 {
        return None;
    }
    channels
        .iter()
        .filter_map(|samples| samples.iter().position(|sample| sample.abs() >= top * 0.99))
        .min()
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

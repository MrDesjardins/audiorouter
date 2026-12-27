//! Allocation-free built-in DSP primitives for M04.

pub mod binaural;
// Generated measurement data keeps the source digits.
#[allow(clippy::excessive_precision)]
mod kemar_hrir;
mod pitch_shift;
pub mod restoration;
pub mod spectral;
pub mod timeshift;
pub mod voice_changer;

#[cfg(test)]
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PitchShiftParams {
    pub semitones: f32,
    pub cents: f32,
    pub sample_rate: f32,
    pub channels: usize,
    pub bypass: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PitchShiftError {
    InvalidSampleRate,
    InvalidChannels,
    NonFiniteParameter,
    SemitoneOutOfRange,
    CentOutOfRange,
    InvalidInput,
}

/// Offline, bounded granular pitch shifting. Resampling establishes the pitch
/// ratio and overlap-add time stretching restores the input duration. The
/// fixed grain size is also the declared algorithmic warmup/latency boundary.
#[derive(Clone, Debug)]
pub struct PitchShifter {
    params: PitchShiftParams,
    grain_frames: usize,
}

/// Prepared block-streaming pitch shifter. The state is allocated at
/// construction and each call accepts exactly one 128-frame interleaved block,
/// making the processing boundary suitable for a future realtime graph stage.
///
/// ```
/// use audiorouter_dsp::{PitchShiftParams, StreamingPitchShifter};
/// let mut shifter = StreamingPitchShifter::new(PitchShiftParams {
///     semitones: 7.0, cents: 0.0, sample_rate: 48_000.0,
///     channels: 1, bypass: false,
/// }).unwrap();
/// let mut output = [0.0; 128];
/// shifter.process_block(&[0.0; 128], &mut output).unwrap();
/// assert!(output.iter().all(|sample| sample.is_finite()));
/// ```
pub struct StreamingPitchShifter {
    params: PitchShiftParams,
    shifters: Vec<pitch_shift::Shifter<Box<[f32; pitch_shift::TOTAL_F32]>>>,
}

impl std::fmt::Debug for StreamingPitchShifter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StreamingPitchShifter")
            .field("params", &self.params)
            .field("channel_count", &self.shifters.len())
            .finish()
    }
}

impl StreamingPitchShifter {
    pub const BLOCK_FRAMES: usize = 128;
    /// How far the output lags the input at a neutral setting (see
    /// `pitch_shift::LATENCY_FRAMES`); a route aligns by it.
    pub const LATENCY_FRAMES: usize = pitch_shift::LATENCY_FRAMES;

    pub fn new(params: PitchShiftParams) -> Result<Self, PitchShiftError> {
        let validated = PitchShifter::new(params)?;
        let shifters = (0..params.channels)
            .map(|_| {
                let state: Box<[f32; pitch_shift::TOTAL_F32]> =
                    vec![0.0_f32; pitch_shift::TOTAL_F32]
                        .try_into()
                        .expect("pitch shifter state has a fixed size");
                pitch_shift::Shifter::new(state)
            })
            .collect();
        Ok(Self {
            params: validated.params,
            shifters,
        })
    }

    pub fn params(&self) -> PitchShiftParams {
        self.params
    }

    /// Resets stream history for a reconnect or graph replacement. This is a
    /// control-plane operation: callers must invoke it outside the processing
    /// callback because rebuilding the fixed algorithm state may allocate.
    pub fn reset(&mut self) {
        self.shifters = (0..self.params.channels)
            .map(|_| {
                let state: Box<[f32; pitch_shift::TOTAL_F32]> =
                    vec![0.0_f32; pitch_shift::TOTAL_F32]
                        .try_into()
                        .expect("pitch shifter state has a fixed size");
                pitch_shift::Shifter::new(state)
            })
            .collect();
    }

    /// Processes one fixed-size interleaved block into caller-owned storage.
    /// Non-finite input is repaired to silence and output is always finite.
    pub fn process_block(
        &mut self,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), PitchShiftError> {
        if input.len() != Self::BLOCK_FRAMES * self.params.channels || output.len() != input.len() {
            return Err(PitchShiftError::InvalidInput);
        }
        if self.params.bypass {
            for (destination, source) in output.iter_mut().zip(input) {
                *destination = finite_or_zero(*source);
            }
            return Ok(());
        }
        let shift = self.params.semitones + self.params.cents / 100.0;
        for channel in 0..self.params.channels {
            let mut input_block = [0.0_f32; Self::BLOCK_FRAMES];
            for frame in 0..Self::BLOCK_FRAMES {
                input_block[frame] = finite_or_zero(input[frame * self.params.channels + channel]);
            }
            let shifted = self.shifters[channel].shift(
                &input_block,
                shift,
                Self::BLOCK_FRAMES,
                self.params.sample_rate,
            );
            for frame in 0..Self::BLOCK_FRAMES {
                output[frame * self.params.channels + channel] = finite_or_zero(shifted[frame]);
            }
        }
        Ok(())
    }
}

impl PitchShifter {
    pub const GRAIN_FRAMES: usize = 1_024;

    pub fn new(params: PitchShiftParams) -> Result<Self, PitchShiftError> {
        if !params.sample_rate.is_finite() || !(8_000.0..=192_000.0).contains(&params.sample_rate) {
            return Err(PitchShiftError::InvalidSampleRate);
        }
        if !matches!(params.channels, 1 | 2) {
            return Err(PitchShiftError::InvalidChannels);
        }
        if !params.semitones.is_finite() || !params.cents.is_finite() {
            return Err(PitchShiftError::NonFiniteParameter);
        }
        if !(-12.0..=12.0).contains(&params.semitones) {
            return Err(PitchShiftError::SemitoneOutOfRange);
        }
        if !(-100.0..=100.0).contains(&params.cents) {
            return Err(PitchShiftError::CentOutOfRange);
        }
        Ok(Self {
            params,
            grain_frames: Self::GRAIN_FRAMES,
        })
    }

    pub fn params(&self) -> PitchShiftParams {
        self.params
    }

    pub fn latency_frames(&self) -> usize {
        self.grain_frames
    }

    pub fn ratio(&self) -> f32 {
        2.0_f32.powf((self.params.semitones + self.params.cents / 100.0) / 12.0)
    }

    /// Processes a finite offline segment and preserves its frame count.
    /// This method allocates its result and is intentionally not a realtime
    /// callback API until a prepared streaming state is added and measured.
    pub fn process_offline(&self, input: &[f32]) -> Result<Vec<f32>, PitchShiftError> {
        if input.is_empty() || input.len() % self.params.channels != 0 {
            return Err(PitchShiftError::InvalidInput);
        }
        if self.params.bypass {
            return Ok(input.iter().copied().map(finite_or_zero).collect());
        }
        let channels = self.params.channels;
        let input_frames = input.len() / channels;
        let shift = self.params.semitones + self.params.cents / 100.0;
        let block_count = input_frames.div_ceil(128);
        let mut channel_outputs = Vec::with_capacity(channels);
        for channel in 0..channels {
            let state: Box<[f32; pitch_shift::TOTAL_F32]> = vec![0.0_f32; pitch_shift::TOTAL_F32]
                .try_into()
                .expect("pitch shifter state has a fixed size");
            let mut shifter = pitch_shift::Shifter::new(state);
            let mut channel_output = Vec::with_capacity(block_count * 128);
            for block in 0..block_count {
                let start = block * 128;
                let mut input_block = [0.0_f32; 128];
                for (offset, sample) in input_block.iter_mut().enumerate() {
                    let frame = start + offset;
                    if frame < input_frames {
                        *sample = finite_or_zero(input[frame * channels + channel]);
                    }
                }
                channel_output.extend_from_slice(shifter.shift(
                    &input_block,
                    shift,
                    128,
                    self.params.sample_rate,
                ));
            }
            channel_output.truncate(input_frames);
            channel_outputs.push(channel_output);
        }
        let mut output = vec![0.0; input.len()];
        for frame in 0..input_frames {
            for channel in 0..channels {
                output[frame * channels + channel] =
                    finite_or_zero(channel_outputs[channel][frame]);
            }
        }
        Ok(output)
    }
}

/// A display peak level for dynamics telemetry: it rises at once to a
/// block's sample peak and falls at a fixed rate. It is updated once per
/// processed block, so a reader polling at 20 Hz still sees recent peaks
/// without resetting state on read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelFollower {
    db: f32,
}

impl LevelFollower {
    pub const FLOOR_DB: f32 = -120.0;
    pub const FALL_DB_PER_SECOND: f32 = 40.0;

    pub const fn new() -> Self {
        Self { db: Self::FLOOR_DB }
    }

    pub fn db(&self) -> f32 {
        self.db
    }

    pub fn reset(&mut self) {
        self.db = Self::FLOOR_DB;
    }

    pub fn observe(&mut self, peak: f32, frames: usize, sample_rate: f32) {
        let block_db = if peak.is_finite() && peak > 1.0e-6 {
            20.0 * peak.log10()
        } else {
            Self::FLOOR_DB
        };
        let fallen = self.db - Self::FALL_DB_PER_SECOND * frames as f32 / sample_rate.max(1.0);
        self.db = block_db.max(fallen).max(Self::FLOOR_DB);
    }
}

impl Default for LevelFollower {
    fn default() -> Self {
        Self::new()
    }
}

/// Bounds of a compressor's smoothed detector level. A finite sample cannot
/// leave this range, and the clamp keeps the envelope finite even if a future
/// detector change lets a bad value through.
const ENVELOPE_FLOOR_DB: f32 = -120.0;
const ENVELOPE_CEILING_DB: f32 = 120.0;

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterKind {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    BandPass,
    AllPass,
    Notch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EqPresetId {
    VoiceNeutral,
    Hum50Hz,
    Hum60Hz,
}

impl EqPresetId {
    pub const ALL: [Self; 3] = [Self::VoiceNeutral, Self::Hum50Hz, Self::Hum60Hz];

    pub const fn version(self) -> u32 {
        1
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::VoiceNeutral => "voiceNeutral",
            Self::Hum50Hz => "hum50Hz",
            Self::Hum60Hz => "hum60Hz",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::VoiceNeutral => "Voice neutral",
            Self::Hum50Hz => "50 Hz hum notch",
            Self::Hum60Hz => "60 Hz hum notch",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::VoiceNeutral => "Flat EQ starting point with all bands disabled.",
            Self::Hum50Hz => "Narrow 50 Hz notch starting point for mains hum.",
            Self::Hum60Hz => "Narrow 60 Hz notch starting point for mains hum.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqPreset {
    pub id: EqPresetId,
    pub version: u32,
    pub bands: [Option<BiquadParams>; PARAMETRIC_EQ_BANDS],
}

/// Returns the versioned, explainable starting points used by the built-in EQ.
/// Disabled bands are `None`; callers still validate and instantiate each band
/// through `Biquad::new` before adding it to a prepared graph.
pub fn eq_preset(id: EqPresetId, sample_rate: f32) -> Result<EqPreset, BiquadError> {
    if !sample_rate.is_finite() || sample_rate <= 0.0 {
        return Err(BiquadError::InvalidSampleRate);
    }
    let empty = [None; PARAMETRIC_EQ_BANDS];
    let band = |frequency_hz, q| {
        Some(BiquadParams {
            kind: FilterKind::Notch,
            frequency_hz,
            q,
            gain_db: 0.0,
            sample_rate,
        })
    };
    let bands = match id {
        EqPresetId::VoiceNeutral => empty,
        EqPresetId::Hum50Hz => {
            let mut bands = empty;
            bands[0] = band(50.0, 8.0);
            bands
        }
        EqPresetId::Hum60Hz => {
            let mut bands = empty;
            bands[0] = band(60.0, 8.0);
            bands
        }
    };
    if bands
        .iter()
        .flatten()
        .any(|params| params.frequency_hz >= sample_rate * 0.5)
    {
        return Err(BiquadError::InvalidFrequency);
    }
    Ok(EqPreset {
        id,
        version: id.version(),
        bands,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BiquadParams {
    pub kind: FilterKind,
    pub frequency_hz: f32,
    pub q: f32,
    pub gain_db: f32,
    pub sample_rate: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BiquadError {
    InvalidSampleRate,
    InvalidFrequency,
    InvalidQ,
    InvalidChannels,
    InvalidBand,
    NonFiniteParameter,
    InvalidPresetVersion,
}

#[derive(Clone, Copy, Debug)]
struct Coefficients {
    // Deep narrow cuts near DC suffer cancellation in single precision.
    // Keep coefficients and recursive state double precision; audio stays f32.
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Coefficients {
    const fn zero() -> Self {
        Self {
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

impl std::ops::Sub for Coefficients {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        Self {
            b0: self.b0 - rhs.b0,
            b1: self.b1 - rhs.b1,
            b2: self.b2 - rhs.b2,
            a1: self.a1 - rhs.a1,
            a2: self.a2 - rhs.a2,
        }
    }
}

impl std::ops::Add for Coefficients {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        Self {
            b0: self.b0 + rhs.b0,
            b1: self.b1 + rhs.b1,
            b2: self.b2 + rhs.b2,
            a1: self.a1 + rhs.a1,
            a2: self.a2 + rhs.a2,
        }
    }
}

impl std::ops::Div<f64> for Coefficients {
    type Output = Self;

    fn div(self, rhs: f64) -> Self::Output {
        Self {
            b0: self.b0 / rhs,
            b1: self.b1 / rhs,
            b2: self.b2 / rhs,
            a1: self.a1 / rhs,
            a2: self.a2 / rhs,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Biquad {
    params: BiquadParams,
    coefficients: Coefficients,
    target_coefficients: Coefficients,
    ramp_step: Coefficients,
    ramp_remaining: usize,
    channels: usize,
    z1: [f64; 2],
    z2: [f64; 2],
}

pub const PARAMETRIC_EQ_BANDS: usize = 16;

/// Fixed-capacity sixteen-band parametric EQ. Band state is constructed before
/// processing; the audio method only visits enabled filters and allocates
/// nothing.
#[derive(Clone, Debug)]
pub struct ParametricEq {
    bands: [Option<Biquad>; PARAMETRIC_EQ_BANDS],
    channels: usize,
}

pub const GRAPHIC_EQ_FREQUENCIES_HZ: [f32; 10] = [
    31.5, 63.0, 125.0, 250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0,
];

/// Fixed ten-band graphic EQ using the same biquad coefficient path as the
/// parametric EQ. Gains are constrained to the M04 +/-18 dB contract.
#[derive(Clone, Debug)]
pub struct GraphicEq {
    bands: [Option<Biquad>; 10],
    gains_db: [f32; 10],
    sample_rate: f32,
    channels: usize,
}

impl GraphicEq {
    pub fn new(
        gains_db: [f32; 10],
        sample_rate: f32,
        channels: usize,
    ) -> Result<Self, BiquadError> {
        if !sample_rate.is_finite() || sample_rate <= 0.0 {
            return Err(BiquadError::InvalidSampleRate);
        }
        if channels == 0 || channels > 2 {
            return Err(BiquadError::InvalidChannels);
        }
        let mut bands = [None, None, None, None, None, None, None, None, None, None];
        for (index, gain_db) in gains_db.into_iter().enumerate() {
            if !gain_db.is_finite() || !(-18.0..=18.0).contains(&gain_db) {
                return Err(BiquadError::InvalidQ);
            }
            if GRAPHIC_EQ_FREQUENCIES_HZ[index] >= sample_rate * 0.5 {
                return Err(BiquadError::InvalidFrequency);
            }
            bands[index] = Some(Biquad::new(
                BiquadParams {
                    kind: FilterKind::Peaking,
                    frequency_hz: GRAPHIC_EQ_FREQUENCIES_HZ[index],
                    q: 1.4,
                    gain_db,
                    sample_rate,
                },
                channels,
            )?);
        }
        Ok(Self {
            bands,
            gains_db,
            sample_rate,
            channels,
        })
    }

    pub fn gains_db(&self) -> &[f32; 10] {
        &self.gains_db
    }

    pub fn set_gain_db(&mut self, index: usize, gain_db: f32) -> Result<(), BiquadError> {
        if !gain_db.is_finite() || !(-18.0..=18.0).contains(&gain_db) {
            return Err(BiquadError::InvalidQ);
        }
        let band = self.bands.get_mut(index).ok_or(BiquadError::InvalidBand)?;
        *band = Some(Biquad::new(
            BiquadParams {
                kind: FilterKind::Peaking,
                frequency_hz: GRAPHIC_EQ_FREQUENCIES_HZ[index],
                q: 1.4,
                gain_db,
                sample_rate: self.sample_rate,
            },
            self.channels,
        )?);
        self.gains_db[index] = gain_db;
        Ok(())
    }

    pub fn set_gain_db_ramped(
        &mut self,
        index: usize,
        gain_db: f32,
        frames: usize,
    ) -> Result<(), BiquadError> {
        if !gain_db.is_finite() || !(-18.0..=18.0).contains(&gain_db) {
            return Err(BiquadError::InvalidQ);
        }
        let band = self.bands.get_mut(index).ok_or(BiquadError::InvalidBand)?;
        let band = band.as_mut().ok_or(BiquadError::InvalidBand)?;
        let params = BiquadParams {
            kind: FilterKind::Peaking,
            frequency_hz: GRAPHIC_EQ_FREQUENCIES_HZ[index],
            q: 1.4,
            gain_db,
            sample_rate: self.sample_rate,
        };
        band.set_params_ramped(params, frames)?;
        self.gains_db[index] = gain_db;
        Ok(())
    }

    pub fn magnitude_db_at(&self, frequency_hz: f32) -> Result<f32, BiquadError> {
        let mut magnitude_db = 0.0;
        for band in self.bands.iter().flatten() {
            magnitude_db += band.magnitude_db_at(frequency_hz)?;
        }
        Ok(magnitude_db)
    }

    pub fn reset(&mut self) {
        for band in self.bands.iter_mut().flatten() {
            band.reset();
        }
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        for band in self.bands.iter_mut().flatten() {
            band.process_interleaved(samples);
        }
    }
}

impl ParametricEq {
    /// Finite-depth hum notches with fixed absolute bandwidth: Q=20*h.
    /// Amount controls center attenuation, not pole bandwidth. Prepared here
    /// off the callback; the existing fixed-capacity biquad path processes it.
    pub fn new_dehum(
        sample_rate: f32,
        fundamental_hz: f32,
        amount_percent: f32,
        harmonics: usize,
        channels: usize,
    ) -> Result<Self, BiquadError> {
        if !fundamental_hz.is_finite() || !(45.0..=65.0).contains(&fundamental_hz) {
            return Err(BiquadError::InvalidFrequency);
        }
        if !amount_percent.is_finite() || !(0.0..=100.0).contains(&amount_percent) {
            return Err(BiquadError::NonFiniteParameter);
        }
        if !(1..=8).contains(&harmonics) {
            return Err(BiquadError::InvalidBand);
        }
        let mut result = Self::new([None; PARAMETRIC_EQ_BANDS], channels)?;
        // Validate rate/channels even for a zero-amount neutral preparation.
        let base = BiquadParams {
            kind: FilterKind::Notch,
            frequency_hz: fundamental_hz,
            q: 20.0,
            gain_db: 0.0,
            sample_rate,
        };
        validate(base, channels)?;
        if amount_percent == 0.0 {
            return Ok(result);
        }
        let center_gain = 10.0_f64.powf(-0.36 * f64::from(amount_percent) / 20.0);
        for harmonic in 1..=harmonics {
            let frequency_hz = fundamental_hz * harmonic as f32;
            if frequency_hz >= sample_rate * 0.45 {
                break;
            }
            // Initialize validated state with the public EQ's Q20 limit.
            // Dedicated coefficients below implement harmonic Q=20*h;
            // these private bands are not exposed as editable EQ parameters.
            let mut band = Biquad::new(
                BiquadParams {
                    frequency_hz,
                    ..base
                },
                channels,
            )?;
            let omega = std::f64::consts::TAU * f64::from(frequency_hz) / f64::from(sample_rate);
            let alpha = omega.sin() / (40.0 * harmonic as f64);
            let a0 = 1.0 + alpha;
            // g*unity + (1-g)*notch, evaluated in one recursive filter.
            // Poles stay fixed as g changes, unlike deep peaking EQ cuts.
            band.coefficients = Coefficients {
                b0: (1.0 + center_gain * alpha) / a0,
                b1: -2.0 * omega.cos() / a0,
                b2: (1.0 - center_gain * alpha) / a0,
                a1: -2.0 * omega.cos() / a0,
                a2: (1.0 - alpha) / a0,
            };
            band.target_coefficients = band.coefficients;
            result.bands[harmonic - 1] = Some(band);
        }
        Ok(result)
    }

    pub fn new(
        band_params: [Option<BiquadParams>; PARAMETRIC_EQ_BANDS],
        channels: usize,
    ) -> Result<Self, BiquadError> {
        if channels == 0 || channels > 2 {
            return Err(BiquadError::InvalidChannels);
        }
        let mut bands = std::array::from_fn(|_| None);
        for (index, params) in band_params.into_iter().enumerate() {
            bands[index] = params
                .map(|params| Biquad::new(params, channels))
                .transpose()?;
        }
        Ok(Self { bands, channels })
    }

    pub fn from_preset(preset: EqPreset, channels: usize) -> Result<Self, BiquadError> {
        if preset.version != preset.id.version() {
            return Err(BiquadError::InvalidPresetVersion);
        }
        Self::new(preset.bands, channels)
    }

    pub fn active_bands(&self) -> usize {
        self.bands.iter().filter(|band| band.is_some()).count()
    }

    pub fn set_band(
        &mut self,
        index: usize,
        params: Option<BiquadParams>,
    ) -> Result<(), BiquadError> {
        let band = params
            .map(|params| Biquad::new(params, self.channels))
            .transpose()?;
        let slot = self.bands.get_mut(index).ok_or(BiquadError::InvalidBand)?;
        *slot = band;
        Ok(())
    }

    pub fn reset(&mut self) {
        for band in self.bands.iter_mut().flatten() {
            band.reset();
        }
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        for band in self.bands.iter_mut().flatten() {
            band.process_interleaved(samples);
        }
    }

    /// Returns the combined magnitude response of all enabled bands using the
    /// same coefficient implementation as audio processing.
    pub fn magnitude_db_at(&self, frequency_hz: f32) -> Result<f32, BiquadError> {
        self.bands
            .iter()
            .flatten()
            .try_fold(0.0, |magnitude, band| {
                band.magnitude_db_at(frequency_hz)
                    .map(|value| magnitude + value)
            })
    }
}

impl Biquad {
    pub fn new(params: BiquadParams, channels: usize) -> Result<Self, BiquadError> {
        validate(params, channels)?;
        Ok(Self {
            coefficients: coefficients(params),
            target_coefficients: coefficients(params),
            ramp_step: Coefficients::zero(),
            ramp_remaining: 0,
            params,
            channels,
            z1: [0.0; 2],
            z2: [0.0; 2],
        })
    }

    pub fn params(&self) -> BiquadParams {
        self.params
    }

    pub fn set_params(&mut self, params: BiquadParams) -> Result<(), BiquadError> {
        validate(params, self.channels)?;
        self.params = params;
        self.coefficients = coefficients(params);
        self.target_coefficients = self.coefficients;
        self.ramp_step = Coefficients::zero();
        self.ramp_remaining = 0;
        Ok(())
    }

    /// Schedules a coefficient transition over a fixed number of frames.
    /// The transition is prepared on the control thread and applied without
    /// allocation during processing.
    pub fn set_params_ramped(
        &mut self,
        params: BiquadParams,
        frames: usize,
    ) -> Result<(), BiquadError> {
        validate(params, self.channels)?;
        self.params = params;
        self.target_coefficients = coefficients(params);
        if frames == 0 {
            self.coefficients = self.target_coefficients;
            self.ramp_step = Coefficients::zero();
            self.ramp_remaining = 0;
        } else {
            self.ramp_step = (self.target_coefficients - self.coefficients) / frames as f64;
            self.ramp_remaining = frames;
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }

    /// Returns the magnitude response in dB from the exact coefficients used
    /// by `process_interleaved`. This is a control-plane calculation and does
    /// not inspect or mutate filter state.
    pub fn magnitude_db_at(&self, frequency_hz: f32) -> Result<f32, BiquadError> {
        if !frequency_hz.is_finite() {
            return Err(BiquadError::NonFiniteParameter);
        }
        if !(0.0..=self.params.sample_rate * 0.5).contains(&frequency_hz) {
            return Err(BiquadError::InvalidFrequency);
        }
        let omega = 2.0 * std::f64::consts::PI * f64::from(frequency_hz)
            / f64::from(self.params.sample_rate);
        let cos = omega.cos();
        let sin = omega.sin();
        let cos2 = (2.0 * omega).cos();
        let sin2 = (2.0 * omega).sin();
        let numerator_real =
            self.coefficients.b0 + self.coefficients.b1 * cos + self.coefficients.b2 * cos2;
        let numerator_imag = -self.coefficients.b1 * sin - self.coefficients.b2 * sin2;
        let denominator_real = 1.0 + self.coefficients.a1 * cos + self.coefficients.a2 * cos2;
        let denominator_imag = -self.coefficients.a1 * sin - self.coefficients.a2 * sin2;
        let numerator = numerator_real.hypot(numerator_imag);
        let denominator = denominator_real.hypot(denominator_imag);
        if denominator <= f64::EPSILON {
            return Err(BiquadError::InvalidFrequency);
        }
        Ok((20.0 * (numerator / denominator).max(f64::MIN_POSITIVE).log10()) as f32)
    }

    /// Processes interleaved mono/stereo samples in place without allocation.
    /// Non-finite input is repaired to silence and output is kept finite.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        for (index, sample) in samples.iter_mut().enumerate() {
            let channel = index % self.channels;
            // The ramp is counted in frames: advance on the first channel of
            // each frame so every channel of a frame shares coefficients.
            if channel == 0 {
                self.advance_ramp();
            }
            let input = if sample.is_finite() {
                f64::from(*sample)
            } else {
                0.0
            };
            let output = self.coefficients.b0 * input + self.z1[channel];
            self.z1[channel] =
                self.coefficients.b1 * input - self.coefficients.a1 * output + self.z2[channel];
            self.z2[channel] = self.coefficients.b2 * input - self.coefficients.a2 * output;
            let output_sample = output as f32;
            *sample = if output_sample.is_finite() {
                output_sample
            } else {
                0.0
            };
        }
    }

    fn advance_ramp(&mut self) {
        if self.ramp_remaining != 0 {
            self.coefficients = self.coefficients + self.ramp_step;
            self.ramp_remaining -= 1;
            if self.ramp_remaining == 0 {
                self.coefficients = self.target_coefficients;
                self.ramp_step = Coefficients::zero();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorParams {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub knee_db: f32,
    pub makeup_db: f32,
    pub sample_rate: f32,
}

/// A stereo-linked feed-forward compressor. Its state is scalar by design so
/// a stereo image receives the same gain reduction on both channels.
#[derive(Clone, Debug)]
pub struct Compressor {
    params: CompressorParams,
    channels: usize,
    envelope_db: f32,
    gain_reduction_db: f32,
    input_level: [LevelFollower; 2],
    output_level: [LevelFollower; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateParams {
    pub threshold_db: f32,
    pub hysteresis_db: f32,
    pub ratio: f32,
    pub range_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    pub sample_rate: f32,
}

/// A stereo-linked downward gate/expander with explicit hold and hysteresis.
#[derive(Clone, Debug)]
pub struct Gate {
    params: GateParams,
    channels: usize,
    gain_db: f32,
    open: bool,
    hold_frames: usize,
    input_level: [LevelFollower; 2],
    output_level: [LevelFollower; 2],
}

impl Gate {
    pub fn new(params: GateParams, channels: usize) -> Result<Self, BiquadError> {
        validate_gate(params, channels)?;
        Ok(Self {
            params,
            channels,
            gain_db: -params.range_db,
            open: false,
            hold_frames: 0,
            input_level: [LevelFollower::new(); 2],
            output_level: [LevelFollower::new(); 2],
        })
    }

    pub fn params(&self) -> GateParams {
        self.params
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Current attenuation reported as a positive dB reduction value.
    pub fn gain_reduction_db(&self) -> f32 {
        (-self.gain_db).max(0.0)
    }

    /// Display peak level entering `channel` (dBFS, falling hold).
    pub fn input_level_db(&self, channel: usize) -> f32 {
        self.input_level
            .get(channel)
            .map_or(LevelFollower::FLOOR_DB, LevelFollower::db)
    }

    /// Display peak level leaving `channel` (dBFS, falling hold).
    pub fn output_level_db(&self, channel: usize) -> f32 {
        self.output_level
            .get(channel)
            .map_or(LevelFollower::FLOOR_DB, LevelFollower::db)
    }

    pub fn reset(&mut self) {
        self.gain_db = -self.params.range_db;
        self.open = false;
        self.hold_frames = 0;
        self.input_level = [LevelFollower::new(); 2];
        self.output_level = [LevelFollower::new(); 2];
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        let attack = (-1.0 / (self.params.attack_ms * 0.001 * self.params.sample_rate)).exp();
        let release = (-1.0 / (self.params.release_ms * 0.001 * self.params.sample_rate)).exp();
        let hold = (self.params.hold_ms * 0.001 * self.params.sample_rate) as usize;
        let mut input_peaks = [0.0_f32; 2];
        let mut output_peaks = [0.0_f32; 2];
        for frame in samples.chunks_exact_mut(self.channels) {
            // A non-finite sample is repaired to silence below, so it must
            // not reach the detector either: an infinite peak would latch the
            // envelope (DSP-3).
            let peak = frame
                .iter()
                .map(|sample| finite_or_zero(*sample).abs())
                .fold(0.0_f32, f32::max);
            let level_db = 20.0 * peak.max(1.0e-6).log10();
            if self.open {
                if level_db < self.params.threshold_db - self.params.hysteresis_db {
                    if self.hold_frames > 0 {
                        self.hold_frames -= 1;
                    } else {
                        self.open = false;
                    }
                } else {
                    // Reload only while the signal holds the gate open.
                    // Reloading an expired countdown below threshold would
                    // restart it forever and prevent a nonzero hold closing.
                    self.hold_frames = hold;
                }
            } else if level_db >= self.params.threshold_db {
                self.open = true;
                self.hold_frames = hold;
            }
            let target_db = gate_target_gain_db(level_db, self.params, self.open);
            let coefficient = if target_db > self.gain_db {
                attack
            } else {
                release
            };
            self.gain_db = coefficient * self.gain_db + (1.0 - coefficient) * target_db;
            let gain = 10.0_f32.powf(self.gain_db / 20.0);
            for (channel, sample) in frame.iter_mut().enumerate() {
                let input = if sample.is_finite() { *sample } else { 0.0 };
                let output = input * gain;
                *sample = if output.is_finite() { output } else { 0.0 };
                if let (Some(input_peak), Some(output_peak)) =
                    (input_peaks.get_mut(channel), output_peaks.get_mut(channel))
                {
                    *input_peak = input_peak.max(input.abs());
                    *output_peak = output_peak.max(sample.abs());
                }
            }
        }
        let frames = samples.len() / self.channels.max(1);
        observe_levels(
            &mut self.input_level,
            &mut self.output_level,
            input_peaks,
            output_peaks,
            frames,
            self.params.sample_rate,
        );
    }

    /// Process planar stereo with one shared detector and gain envelope.
    /// Keeping the detector state in one instance prevents image movement
    /// when only one channel crosses the threshold.
    pub fn process_planar_linked(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.channels != 2 || left.len() != right.len() {
            return;
        }
        let attack = (-1.0 / (self.params.attack_ms * 0.001 * self.params.sample_rate)).exp();
        let release = (-1.0 / (self.params.release_ms * 0.001 * self.params.sample_rate)).exp();
        let hold = (self.params.hold_ms * 0.001 * self.params.sample_rate) as usize;
        let mut input_peaks = [0.0_f32; 2];
        let mut output_peaks = [0.0_f32; 2];
        for (left_sample, right_sample) in left.iter_mut().zip(right.iter_mut()) {
            let left_input = if left_sample.is_finite() {
                *left_sample
            } else {
                0.0
            };
            let right_input = if right_sample.is_finite() {
                *right_sample
            } else {
                0.0
            };
            let peak = left_input.abs().max(right_input.abs());
            let level_db = 20.0 * peak.max(1.0e-6).log10();
            if self.open {
                if level_db < self.params.threshold_db - self.params.hysteresis_db {
                    if self.hold_frames > 0 {
                        self.hold_frames -= 1;
                    } else {
                        self.open = false;
                    }
                } else {
                    self.hold_frames = hold;
                }
            } else if level_db >= self.params.threshold_db {
                self.open = true;
                self.hold_frames = hold;
            }
            let target_db = gate_target_gain_db(level_db, self.params, self.open);
            let coefficient = if target_db > self.gain_db {
                attack
            } else {
                release
            };
            self.gain_db = coefficient * self.gain_db + (1.0 - coefficient) * target_db;
            let gain = 10.0_f32.powf(self.gain_db / 20.0);
            *left_sample = finite_or_zero(left_input * gain);
            *right_sample = finite_or_zero(right_input * gain);
            track_stereo_peaks(
                &mut input_peaks,
                &mut output_peaks,
                left_input,
                right_input,
                *left_sample,
                *right_sample,
            );
        }
        observe_levels(
            &mut self.input_level,
            &mut self.output_level,
            input_peaks,
            output_peaks,
            left.len(),
            self.params.sample_rate,
        );
    }
}

fn track_stereo_peaks(
    input: &mut [f32; 2],
    output: &mut [f32; 2],
    left_in: f32,
    right_in: f32,
    left_out: f32,
    right_out: f32,
) {
    input[0] = input[0].max(left_in.abs());
    input[1] = input[1].max(right_in.abs());
    output[0] = output[0].max(left_out.abs());
    output[1] = output[1].max(right_out.abs());
}

fn observe_levels(
    input: &mut [LevelFollower; 2],
    output: &mut [LevelFollower; 2],
    input_peaks: [f32; 2],
    output_peaks: [f32; 2],
    frames: usize,
    sample_rate: f32,
) {
    if frames == 0 {
        return;
    }
    for channel in 0..2 {
        input[channel].observe(input_peaks[channel], frames, sample_rate);
        output[channel].observe(output_peaks[channel], frames, sample_rate);
    }
}

fn validate_gate(params: GateParams, channels: usize) -> Result<(), BiquadError> {
    if channels == 0 || channels > 2 {
        return Err(BiquadError::InvalidChannels);
    }
    if !params.threshold_db.is_finite()
        || !params.hysteresis_db.is_finite()
        || !params.ratio.is_finite()
        || !params.range_db.is_finite()
        || !params.attack_ms.is_finite()
        || !params.hold_ms.is_finite()
        || !params.release_ms.is_finite()
        || !params.sample_rate.is_finite()
    {
        return Err(BiquadError::NonFiniteParameter);
    }
    if !(44_100.0..=192_000.0).contains(&params.sample_rate) {
        return Err(BiquadError::InvalidSampleRate);
    }
    if !(-80.0..=0.0).contains(&params.threshold_db)
        || !(0.0..=12.0).contains(&params.hysteresis_db)
        || !(1.0..=20.0).contains(&params.ratio)
        || !(0.0..=80.0).contains(&params.range_db)
        || !(0.1..=100.0).contains(&params.attack_ms)
        || !(0.0..=1_000.0).contains(&params.hold_ms)
        || !(10.0..=2_000.0).contains(&params.release_ms)
    {
        return Err(BiquadError::InvalidQ);
    }
    Ok(())
}

fn gate_target_gain_db(level_db: f32, params: GateParams, open: bool) -> f32 {
    if open {
        0.0
    } else {
        -((params.threshold_db - level_db) * (params.ratio - 1.0)).clamp(0.0, params.range_db)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimiterParams {
    pub ceiling_db: f32,
    pub lookahead_ms: f32,
    pub release_ms: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeterSnapshot {
    pub peak: [f32; 2],
    pub rms: [f32; 2],
    pub peak_db: [f32; 2],
    pub rms_db: [f32; 2],
    pub clipping: u64,
}

/// A bounded rolling telemetry meter. Audio processing only overwrites
/// preallocated ring slots; RMS is computed over the configured recent window
/// and peak is held over its own recent window.
#[derive(Clone, Debug)]
pub struct WindowedSignalMeter {
    channels: usize,
    rms_window_frames: usize,
    peak_hold_frames: usize,
    rms_cursor: usize,
    peak_cursor: usize,
    rms_filled: usize,
    peak_filled: usize,
    rms_values: Vec<[f32; 2]>,
    peak_values: Vec<[f32; 2]>,
    sum_squares: [f64; 2],
    /// Per channel, how many slots of the RMS window hold a non-zero square.
    /// The running sum is exactly zero when this is zero (DSP-4).
    nonzero_squares: [usize; 2],
    clipping: u64,
}

impl WindowedSignalMeter {
    pub const DEFAULT_RMS_WINDOW_MS: f32 = 300.0;
    pub const DEFAULT_PEAK_HOLD_MS: f32 = 1_000.0;

    pub fn new_default(channels: usize, sample_rate: f32) -> Result<Self, BiquadError> {
        Self::with_windows(
            channels,
            sample_rate,
            Self::DEFAULT_RMS_WINDOW_MS,
            Self::DEFAULT_PEAK_HOLD_MS,
        )
    }

    pub fn with_windows(
        channels: usize,
        sample_rate: f32,
        rms_window_ms: f32,
        peak_hold_ms: f32,
    ) -> Result<Self, BiquadError> {
        if channels == 0 || channels > 2 {
            return Err(BiquadError::InvalidChannels);
        }
        if !sample_rate.is_finite()
            || !(44_100.0..=192_000.0).contains(&sample_rate)
            || !rms_window_ms.is_finite()
            || !peak_hold_ms.is_finite()
            || !(0.0..=10_000.0).contains(&rms_window_ms)
            || !(0.0..=10_000.0).contains(&peak_hold_ms)
            || rms_window_ms == 0.0
            || peak_hold_ms == 0.0
        {
            return Err(BiquadError::InvalidQ);
        }
        let frames =
            |milliseconds: f32| (milliseconds * 0.001 * sample_rate).ceil().max(1.0) as usize;
        let rms_window_frames = frames(rms_window_ms);
        let peak_hold_frames = frames(peak_hold_ms);
        Ok(Self {
            channels,
            rms_window_frames,
            peak_hold_frames,
            rms_cursor: 0,
            peak_cursor: 0,
            rms_filled: 0,
            peak_filled: 0,
            rms_values: vec![[0.0; 2]; rms_window_frames],
            peak_values: vec![[0.0; 2]; peak_hold_frames],
            sum_squares: [0.0; 2],
            nonzero_squares: [0; 2],
            clipping: 0,
        })
    }

    pub fn window_frames(&self) -> usize {
        self.rms_window_frames
    }

    pub fn peak_hold_frames(&self) -> usize {
        self.peak_hold_frames
    }

    pub fn reset(&mut self) {
        self.rms_cursor = 0;
        self.peak_cursor = 0;
        self.rms_filled = 0;
        self.peak_filled = 0;
        self.rms_values.fill([0.0; 2]);
        self.peak_values.fill([0.0; 2]);
        self.sum_squares = [0.0; 2];
        self.nonzero_squares = [0; 2];
        self.clipping = 0;
    }

    pub fn process_interleaved(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.channels) {
            if self.rms_filled == self.rms_window_frames {
                for channel in 0..self.channels {
                    let old = self.rms_values[self.rms_cursor][channel];
                    self.sum_squares[channel] -= f64::from(old);
                    if old != 0.0 {
                        self.nonzero_squares[channel] -= 1;
                    }
                }
            } else {
                self.rms_filled += 1;
            }
            let mut rms_slot = [0.0; 2];
            let mut peak_slot = [0.0; 2];
            for (channel, sample) in frame.iter().enumerate() {
                let value = if sample.is_finite() { *sample } else { 0.0 };
                let magnitude = value.abs();
                rms_slot[channel] = value * value;
                peak_slot[channel] = magnitude;
                self.sum_squares[channel] += f64::from(rms_slot[channel]);
                if rms_slot[channel] != 0.0 {
                    self.nonzero_squares[channel] += 1;
                }
                if magnitude >= 1.0 {
                    self.clipping = self.clipping.saturating_add(1);
                }
            }
            // Subtracting the oldest square leaves a rounding residue of either
            // sign. A window with no energy has exactly zero sum, whatever the
            // residue says (a negative one made `sqrt` return NaN).
            for channel in 0..self.channels {
                if self.nonzero_squares[channel] == 0 {
                    self.sum_squares[channel] = 0.0;
                }
            }
            self.rms_values[self.rms_cursor] = rms_slot;
            self.rms_cursor = (self.rms_cursor + 1) % self.rms_window_frames;
            self.peak_values[self.peak_cursor] = peak_slot;
            self.peak_cursor = (self.peak_cursor + 1) % self.peak_hold_frames;
            self.peak_filled = self
                .peak_filled
                .saturating_add(1)
                .min(self.peak_hold_frames);
        }
    }

    pub fn snapshot(&self) -> MeterSnapshot {
        let mut peak = [0.0_f32; 2];
        for slot in self.peak_values.iter().take(self.peak_filled) {
            for channel in 0..self.channels {
                peak[channel] = peak[channel].max(slot[channel]);
            }
        }
        let mut rms = [0.0_f32; 2];
        if self.rms_filled > 0 {
            for (channel, value) in rms.iter_mut().enumerate().take(self.channels) {
                *value =
                    (self.sum_squares[channel].max(0.0) / self.rms_filled as f64).sqrt() as f32;
            }
        }
        MeterSnapshot {
            peak,
            rms,
            peak_db: [db_floor(peak[0]), db_floor(peak[1])],
            rms_db: [db_floor(rms[0]), db_floor(rms[1])],
            clipping: self.clipping,
        }
    }
}

/// Per-channel block meter. Peak/RMS values are linear and dB values use a
/// -120 dBFS floor for silence rather than representing negative infinity.
#[derive(Clone, Copy, Debug)]
pub struct SignalMeter {
    channels: usize,
    peak: [f32; 2],
    sum_squares: [f64; 2],
    samples: u64,
    clipping: u64,
}

impl SignalMeter {
    pub fn new(channels: usize) -> Result<Self, BiquadError> {
        if channels == 0 || channels > 2 {
            return Err(BiquadError::InvalidChannels);
        }
        Ok(Self {
            channels,
            peak: [0.0; 2],
            sum_squares: [0.0; 2],
            samples: 0,
            clipping: 0,
        })
    }

    pub fn reset(&mut self) {
        self.peak = [0.0; 2];
        self.sum_squares = [0.0; 2];
        self.samples = 0;
        self.clipping = 0;
    }

    pub fn process_interleaved(&mut self, samples: &[f32]) {
        for frame in samples.chunks_exact(self.channels) {
            for (channel, sample) in frame.iter().enumerate() {
                let value = if sample.is_finite() { *sample } else { 0.0 };
                let magnitude = value.abs();
                self.peak[channel] = self.peak[channel].max(magnitude);
                self.sum_squares[channel] += f64::from(value) * f64::from(value);
                if magnitude >= 1.0 {
                    self.clipping = self.clipping.saturating_add(1);
                }
            }
            self.samples = self.samples.saturating_add(1);
        }
    }

    pub fn snapshot(&self) -> MeterSnapshot {
        let mut rms = [0.0; 2];
        if self.samples != 0 {
            let count = self.samples as f64;
            for (channel, value) in rms.iter_mut().enumerate().take(self.channels) {
                *value = (self.sum_squares[channel] / count).sqrt() as f32;
            }
        }
        MeterSnapshot {
            peak: self.peak,
            rms,
            peak_db: [db_floor(self.peak[0]), db_floor(self.peak[1])],
            rms_db: [db_floor(rms[0]), db_floor(rms[1])],
            clipping: self.clipping,
        }
    }
}

fn db_floor(value: f32) -> f32 {
    20.0 * value.max(1.0e-6).log10()
}

/// How many frames a limiter with `lookahead_ms` of lookahead delays its output
/// at `sample_rate`. The limiter and everything that counts its delay (route
/// alignment, GRAPH-10) use this one formula, so they cannot differ by a frame.
pub fn limiter_lookahead_frames(lookahead_ms: f32, sample_rate: f32) -> usize {
    (lookahead_ms * 0.001 * sample_rate).round() as usize
}

/// A bounded sample-peak limiter with construction-time lookahead storage.
/// Attack is immediate; release follows a finite exponential envelope. It
/// makes no true-peak/inter-sample claim.
#[derive(Clone, Debug)]
pub struct PeakLimiter {
    ceiling_linear: f32,
    lookahead_frames: usize,
    release_coefficient: f32,
    sample_rate: f32,
    channels: usize,
    delay: Vec<Vec<f32>>,
    cursor: Vec<usize>,
    gain: f32,
    /// Monotonic deque of gain constraints for the inclusive lookahead
    /// window. Storage is prepared once; callback pushes/pops never allocate.
    gain_window: Vec<LimiterGainConstraint>,
    gain_window_head: usize,
    gain_window_len: usize,
    frame: u64,
    input_level: [LevelFollower; 2],
    output_level: [LevelFollower; 2],
}

#[derive(Clone, Copy, Debug)]
struct LimiterGainConstraint {
    frame: u64,
    gain: f32,
}

impl PeakLimiter {
    pub fn new(params: LimiterParams) -> Result<Self, BiquadError> {
        Self::new_at_sample_rate(params, 48_000.0, 1)
    }

    pub fn new_at_sample_rate(
        params: LimiterParams,
        sample_rate: f32,
        channels: usize,
    ) -> Result<Self, BiquadError> {
        if !params.ceiling_db.is_finite() {
            return Err(BiquadError::NonFiniteParameter);
        }
        if !(-12.0..=0.0).contains(&params.ceiling_db) {
            return Err(BiquadError::InvalidQ);
        }
        if !sample_rate.is_finite()
            || !(8_000.0..=192_000.0).contains(&sample_rate)
            || channels == 0
            || channels > 2
            || !params.lookahead_ms.is_finite()
            || !params.release_ms.is_finite()
            || !(0.0..=10.0).contains(&params.lookahead_ms)
            || !(10.0..=1_000.0).contains(&params.release_ms)
        {
            return Err(BiquadError::InvalidQ);
        }
        let lookahead_frames = limiter_lookahead_frames(params.lookahead_ms, sample_rate);
        let release_coefficient = (-1.0 / (params.release_ms * 0.001 * sample_rate)).exp();
        Ok(Self {
            ceiling_linear: 10.0_f32.powf(params.ceiling_db / 20.0),
            lookahead_frames,
            release_coefficient,
            sample_rate,
            channels,
            // Read-before-write advances once per sample: N slots produce
            // exactly N frames of delay. Zero lookahead bypasses this ring.
            delay: vec![vec![0.0; lookahead_frames.max(1)]; channels],
            cursor: vec![0; channels],
            gain: 1.0,
            gain_window: vec![
                LimiterGainConstraint {
                    frame: 0,
                    gain: 1.0
                };
                lookahead_frames + 1
            ],
            gain_window_head: 0,
            gain_window_len: 0,
            frame: 0,
            input_level: [LevelFollower::new(); 2],
            output_level: [LevelFollower::new(); 2],
        })
    }

    pub fn ceiling_db(&self) -> f32 {
        20.0 * self.ceiling_linear.log10()
    }

    pub fn lookahead_frames(&self) -> usize {
        self.lookahead_frames
    }

    pub fn release_ms(&self) -> f32 {
        -1.0 / self.release_coefficient.ln() / self.sample_rate * 1_000.0
    }

    /// Current sample-peak gain reduction, reported as a positive dB value.
    pub fn gain_reduction_db(&self) -> f32 {
        (-20.0 * self.gain.max(1.0e-6).log10()).max(0.0)
    }

    pub fn reset(&mut self) {
        for delay in &mut self.delay {
            delay.fill(0.0);
        }
        self.cursor.fill(0);
        self.gain = 1.0;
        self.gain_window_head = 0;
        self.gain_window_len = 0;
        self.frame = 0;
        self.input_level = [LevelFollower::new(); 2];
        self.output_level = [LevelFollower::new(); 2];
    }

    /// Display peak level entering `channel` (dBFS, falling hold).
    pub fn input_level_db(&self, channel: usize) -> f32 {
        self.input_level
            .get(channel)
            .map_or(LevelFollower::FLOOR_DB, LevelFollower::db)
    }

    /// Display peak level leaving `channel` (dBFS, falling hold).
    pub fn output_level_db(&self, channel: usize) -> f32 {
        self.output_level
            .get(channel)
            .map_or(LevelFollower::FLOOR_DB, LevelFollower::db)
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if self.channels == 0 {
            return;
        }
        let mut input_peaks = [0.0_f32; 2];
        let mut output_peaks = [0.0_f32; 2];
        for values in samples.chunks_exact_mut(self.channels) {
            let peak = values
                .iter()
                .map(|sample| finite_or_zero(*sample).abs())
                .fold(0.0, f32::max);
            self.update_gain(peak);
            for (channel, sample) in values.iter_mut().enumerate() {
                let input = *sample;
                *sample = self.process_delayed(channel, input);
                if let (Some(input_peak), Some(output_peak)) =
                    (input_peaks.get_mut(channel), output_peaks.get_mut(channel))
                {
                    *input_peak = input_peak.max(finite_or_zero(input).abs());
                    *output_peak = output_peak.max(sample.abs());
                }
            }
        }
        let frames = samples.len() / self.channels;
        observe_levels(
            &mut self.input_level,
            &mut self.output_level,
            input_peaks,
            output_peaks,
            frames,
            self.sample_rate,
        );
    }

    /// Linked stereo: detect both inputs and advance the shared envelope once
    /// per frame. Delay and gain remain identical across channel planes.
    pub fn process_planar_linked(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.channels != 2 || left.len() != right.len() {
            left.fill(0.0);
            right.fill(0.0);
            return;
        }
        let frames = left.len();
        let mut input_peaks = [0.0_f32; 2];
        let mut output_peaks = [0.0_f32; 2];
        for (left, right) in left.iter_mut().zip(right.iter_mut()) {
            let inputs = [finite_or_zero(*left), finite_or_zero(*right)];
            self.update_gain(inputs[0].abs().max(inputs[1].abs()));
            *left = self.process_delayed(0, inputs[0]);
            *right = self.process_delayed(1, inputs[1]);
            input_peaks[0] = input_peaks[0].max(inputs[0].abs());
            input_peaks[1] = input_peaks[1].max(inputs[1].abs());
            output_peaks[0] = output_peaks[0].max(left.abs());
            output_peaks[1] = output_peaks[1].max(right.abs());
        }
        observe_levels(
            &mut self.input_level,
            &mut self.output_level,
            input_peaks,
            output_peaks,
            frames,
            self.sample_rate,
        );
    }

    /// Mono only; use a frame-major entry point for a stereo limiter.
    pub fn process_channel(&mut self, channel: usize, samples: &mut [f32]) {
        if self.channels != 1 || channel != 0 {
            samples.fill(0.0);
            return;
        }
        let mut input_peak = 0.0_f32;
        let mut output_peak = 0.0_f32;
        for sample in samples.iter_mut() {
            let input = *sample;
            *sample = self.process_one(channel, input);
            input_peak = input_peak.max(finite_or_zero(input).abs());
            output_peak = output_peak.max(sample.abs());
        }
        if let (Some(input), Some(output)) = (
            self.input_level.get_mut(channel),
            self.output_level.get_mut(channel),
        ) {
            if !samples.is_empty() {
                input.observe(input_peak, samples.len(), self.sample_rate);
                output.observe(output_peak, samples.len(), self.sample_rate);
            }
        }
    }

    fn process_one(&mut self, channel: usize, sample: f32) -> f32 {
        self.update_gain(finite_or_zero(sample).abs());
        self.process_delayed(channel, sample)
    }

    fn update_gain(&mut self, peak: f32) {
        let desired_gain = if peak > self.ceiling_linear {
            self.ceiling_linear / peak
        } else {
            1.0
        };
        let capacity = self.gain_window.len();
        // Include the sample leaving this frame, not just future samples:
        // a peak remains constrained through its actual output boundary.
        while self.gain_window_len > 0
            && self
                .frame
                .wrapping_sub(self.gain_window[self.gain_window_head].frame)
                > self.lookahead_frames as u64
        {
            self.gain_window_head = (self.gain_window_head + 1) % capacity;
            self.gain_window_len -= 1;
        }
        while self.gain_window_len > 0 {
            let back = (self.gain_window_head + self.gain_window_len - 1) % capacity;
            if self.gain_window[back].gain < desired_gain {
                break;
            }
            self.gain_window_len -= 1;
        }
        let next = (self.gain_window_head + self.gain_window_len) % capacity;
        self.gain_window[next] = LimiterGainConstraint {
            frame: self.frame,
            gain: desired_gain,
        };
        self.gain_window_len += 1;
        let required = self.gain_window[self.gain_window_head].gain;
        self.gain =
            (self.gain + (1.0 - self.gain) * (1.0 - self.release_coefficient)).min(required);
        self.frame = self.frame.wrapping_add(1);
    }

    fn process_delayed(&mut self, channel: usize, sample: f32) -> f32 {
        let Some(delay) = self.delay.get_mut(channel) else {
            return 0.0;
        };
        let cursor = &mut self.cursor[channel];
        let input = if sample.is_finite() { sample } else { 0.0 };
        let output = if self.lookahead_frames == 0 {
            input
        } else {
            let output = delay[*cursor];
            delay[*cursor] = input;
            output
        };
        let output = (output * self.gain).clamp(-self.ceiling_linear, self.ceiling_linear);
        if self.lookahead_frames != 0 {
            *cursor = (*cursor + 1) % delay.len();
        }
        output
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DelayError {
    InvalidSampleRate,
    InvalidChannels,
    InvalidMaximum,
    InvalidDelay,
    NonFiniteParameter,
}

/// A bounded interleaved delay line. The ring is allocated once at
/// construction; parameter changes alter read positions through a bounded
/// crossfade so a running stream does not jump between unrelated taps.
#[derive(Clone, Debug)]
pub struct DelayLine {
    sample_rate: f32,
    channels: usize,
    capacity_frames: usize,
    delay_frames: usize,
    transition_from_frames: usize,
    transition_remaining: usize,
    transition_total: usize,
    pending_delay_frames: Option<usize>,
    has_processed: bool,
    buffer: Vec<f32>,
    write_frame: usize,
}

const DELAY_TRANSITION_FRAMES: usize = 64;

#[derive(Clone, Debug)]
pub struct VoiceChainConfig {
    pub sample_rate: f32,
    pub version: u32,
    pub eq: Option<EqPresetId>,
    pub gate: Option<GateParams>,
    pub compressor: Option<CompressorParams>,
    pub delay_max_ms: Option<f32>,
    pub delay_ms: f32,
    pub limiter: LimiterParams,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceChainPresetId {
    VoiceNeutral,
    VoiceGateAndCompression,
}

impl VoiceChainPresetId {
    pub const ALL: [Self; 2] = [Self::VoiceNeutral, Self::VoiceGateAndCompression];

    pub const fn version(self) -> u32 {
        1
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::VoiceNeutral => "Voice neutral",
            Self::VoiceGateAndCompression => "Voice gate and compression",
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::VoiceNeutral => "voiceNeutral",
            Self::VoiceGateAndCompression => "voiceGateAndCompression",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::VoiceNeutral => {
                "Flat voice chain with a conservative -1 dBFS sample peak ceiling."
            }
            Self::VoiceGateAndCompression => {
                "Voice neutral with a -45 dBFS gate and moderate 3:1 compression."
            }
        }
    }
}

/// Return one of the documented conservative voice-chain starting points.
/// Presets only prepare processor configuration; they never arm recording,
/// enable monitoring, or alter a caller's active graph.
pub fn voice_chain_preset(id: VoiceChainPresetId, sample_rate: f32) -> VoiceChainConfig {
    let gate = (id == VoiceChainPresetId::VoiceGateAndCompression).then_some(GateParams {
        threshold_db: -45.0,
        hysteresis_db: 3.0,
        ratio: 4.0,
        range_db: 60.0,
        attack_ms: 5.0,
        hold_ms: 50.0,
        release_ms: 150.0,
        sample_rate,
    });
    let compressor =
        (id == VoiceChainPresetId::VoiceGateAndCompression).then_some(CompressorParams {
            threshold_db: -18.0,
            ratio: 3.0,
            attack_ms: 10.0,
            release_ms: 150.0,
            knee_db: 6.0,
            makeup_db: 0.0,
            sample_rate,
        });
    VoiceChainConfig {
        sample_rate,
        version: id.version(),
        eq: Some(EqPresetId::VoiceNeutral),
        gate,
        compressor,
        delay_max_ms: None,
        delay_ms: 0.0,
        limiter: LimiterParams {
            ceiling_db: -1.0,
            lookahead_ms: 5.0,
            release_ms: 100.0,
        },
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VoiceChainError {
    Biquad(BiquadError),
    Delay(DelayError),
    InvalidPresetVersion,
}

impl From<BiquadError> for VoiceChainError {
    fn from(error: BiquadError) -> Self {
        Self::Biquad(error)
    }
}

impl From<DelayError> for VoiceChainError {
    fn from(error: DelayError) -> Self {
        Self::Delay(error)
    }
}

/// Prepared built-in processing order for a worker-side voice branch:
/// EQ, gate, compressor, delay, limiter, and telemetry. All optional state is
/// constructed before processing and the process method allocates nothing.
#[derive(Clone, Debug)]
pub struct VoiceChain {
    eq: Option<ParametricEq>,
    gate: Option<Gate>,
    compressor: Option<Compressor>,
    delay: Option<DelayLine>,
    limiter: PeakLimiter,
    meter: WindowedSignalMeter,
}

impl VoiceChain {
    pub fn new(config: VoiceChainConfig, channels: usize) -> Result<Self, VoiceChainError> {
        if config.version != 1 {
            return Err(VoiceChainError::InvalidPresetVersion);
        }
        let eq = config
            .eq
            .map(|id| eq_preset(id, config.sample_rate))
            .transpose()?
            .map(|preset| ParametricEq::from_preset(preset, channels))
            .transpose()?;
        let gate = config
            .gate
            .map(|params| Gate::new(params, channels))
            .transpose()?;
        let compressor = config
            .compressor
            .map(|params| Compressor::new(params, channels))
            .transpose()?;
        let delay = config
            .delay_max_ms
            .map(|max_ms| {
                let mut delay = DelayLine::new(max_ms, config.sample_rate, channels)?;
                delay.set_delay_ms(config.delay_ms)?;
                Ok::<_, DelayError>(delay)
            })
            .transpose()?;
        Ok(Self {
            eq,
            gate,
            compressor,
            delay,
            limiter: PeakLimiter::new_at_sample_rate(config.limiter, config.sample_rate, channels)?,
            meter: WindowedSignalMeter::new_default(channels, config.sample_rate)?,
        })
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if let Some(eq) = &mut self.eq {
            eq.process_interleaved(samples);
        }
        if let Some(gate) = &mut self.gate {
            gate.process_interleaved(samples);
        }
        if let Some(compressor) = &mut self.compressor {
            compressor.process_interleaved(samples);
        }
        if let Some(delay) = &mut self.delay {
            delay.process_interleaved(samples);
        }
        self.limiter.process_interleaved(samples);
        self.meter.process_interleaved(samples);
    }

    pub fn meter(&self) -> MeterSnapshot {
        self.meter.snapshot()
    }

    pub fn reset(&mut self) {
        if let Some(eq) = &mut self.eq {
            eq.reset();
        }
        if let Some(gate) = &mut self.gate {
            gate.reset();
        }
        if let Some(compressor) = &mut self.compressor {
            compressor.reset();
        }
        if let Some(delay) = &mut self.delay {
            delay.reset();
        }
        self.limiter.reset();
        self.meter.reset();
    }
}

impl DelayLine {
    pub fn new(max_delay_ms: f32, sample_rate: f32, channels: usize) -> Result<Self, DelayError> {
        if !max_delay_ms.is_finite() || max_delay_ms < 0.0 {
            return Err(DelayError::NonFiniteParameter);
        }
        if !sample_rate.is_finite() || !(1.0..=192_000.0).contains(&sample_rate) {
            return Err(DelayError::InvalidSampleRate);
        }
        if channels == 0 || channels > 2 {
            return Err(DelayError::InvalidChannels);
        }
        if max_delay_ms > 1_000.0 {
            return Err(DelayError::InvalidMaximum);
        }
        let max_frames = (max_delay_ms * 0.001 * sample_rate).ceil() as usize;
        let capacity_frames = max_frames.saturating_add(1);
        Ok(Self {
            sample_rate,
            channels,
            capacity_frames,
            delay_frames: 0,
            transition_from_frames: 0,
            transition_remaining: 0,
            transition_total: 0,
            pending_delay_frames: None,
            has_processed: false,
            buffer: vec![0.0; capacity_frames * channels],
            write_frame: 0,
        })
    }

    pub fn delay_ms(&self) -> f32 {
        self.delay_frames as f32 * 1_000.0 / self.sample_rate
    }

    pub fn set_delay_ms(&mut self, delay_ms: f32) -> Result<(), DelayError> {
        if !delay_ms.is_finite() {
            return Err(DelayError::NonFiniteParameter);
        }
        if delay_ms < 0.0 {
            return Err(DelayError::InvalidDelay);
        }
        let frames = (delay_ms * 0.001 * self.sample_rate).round() as usize;
        if frames >= self.capacity_frames {
            return Err(DelayError::InvalidDelay);
        }
        if !self.has_processed || self.delay_frames == frames {
            self.delay_frames = frames;
            self.transition_from_frames = frames;
            self.transition_remaining = 0;
            self.transition_total = 0;
            self.pending_delay_frames = None;
        } else if self.transition_remaining != 0 {
            // Coalesce rapid control updates and apply the latest request only
            // after the current crossfade. This keeps the audio path bounded
            // while preventing a new transition from starting at a tap that
            // is not the currently audible blend.
            self.pending_delay_frames = Some(frames);
        } else {
            self.transition_from_frames = self.delay_frames;
            self.transition_remaining = DELAY_TRANSITION_FRAMES;
            self.transition_total = DELAY_TRANSITION_FRAMES;
            self.delay_frames = frames;
            self.pending_delay_frames = None;
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.write_frame = 0;
        self.transition_from_frames = self.delay_frames;
        self.transition_remaining = 0;
        self.transition_total = 0;
        self.pending_delay_frames = None;
        self.has_processed = false;
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        for frame in samples.chunks_exact_mut(self.channels) {
            let read_frame = (self.write_frame + self.capacity_frames - self.delay_frames)
                % self.capacity_frames;
            let old_read_frame = (self.write_frame + self.capacity_frames
                - self.transition_from_frames)
                % self.capacity_frames;
            let crossfade = self.transition_remaining != 0;
            let mix = if crossfade {
                1.0 - (self.transition_remaining as f32 / self.transition_total as f32)
            } else {
                1.0
            };
            for (channel, sample) in frame.iter_mut().enumerate() {
                let input = if sample.is_finite() { *sample } else { 0.0 };
                let index = self.write_frame * self.channels + channel;
                let delayed = self.buffer[read_frame * self.channels + channel];
                self.buffer[index] = input;
                let new_output = if self.delay_frames == 0 {
                    input
                } else if delayed.is_finite() {
                    delayed
                } else {
                    0.0
                };
                *sample = if !crossfade {
                    new_output
                } else {
                    let old_delayed = self.buffer[old_read_frame * self.channels + channel];
                    let old_output = if self.transition_from_frames == 0 {
                        input
                    } else if old_delayed.is_finite() {
                        old_delayed
                    } else {
                        0.0
                    };
                    old_output.mul_add(1.0 - mix, new_output * mix)
                };
            }
            self.write_frame = (self.write_frame + 1) % self.capacity_frames;
            if self.transition_remaining != 0 {
                self.transition_remaining -= 1;
                if self.transition_remaining == 0 {
                    if let Some(pending) = self.pending_delay_frames.take() {
                        if pending != self.delay_frames {
                            self.transition_from_frames = self.delay_frames;
                            self.delay_frames = pending;
                            self.transition_remaining = DELAY_TRANSITION_FRAMES;
                            self.transition_total = DELAY_TRANSITION_FRAMES;
                        }
                    }
                }
            }
        }
        self.has_processed = true;
    }
}

impl Compressor {
    pub fn new(params: CompressorParams, channels: usize) -> Result<Self, BiquadError> {
        validate_compressor(params, channels)?;
        Ok(Self {
            params,
            channels,
            envelope_db: -120.0,
            gain_reduction_db: 0.0,
            input_level: [LevelFollower::new(); 2],
            output_level: [LevelFollower::new(); 2],
        })
    }

    pub fn params(&self) -> CompressorParams {
        self.params
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn reset(&mut self) {
        self.envelope_db = -120.0;
        self.gain_reduction_db = 0.0;
        self.input_level = [LevelFollower::new(); 2];
        self.output_level = [LevelFollower::new(); 2];
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    /// Display peak level entering `channel` (dBFS, falling hold).
    pub fn input_level_db(&self, channel: usize) -> f32 {
        self.input_level
            .get(channel)
            .map_or(LevelFollower::FLOOR_DB, LevelFollower::db)
    }

    /// Display peak level leaving `channel` (dBFS, falling hold).
    pub fn output_level_db(&self, channel: usize) -> f32 {
        self.output_level
            .get(channel)
            .map_or(LevelFollower::FLOOR_DB, LevelFollower::db)
    }

    /// Applies linked detection and compression in place without allocation.
    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        let attack = (-1.0 / (self.params.attack_ms * 0.001 * self.params.sample_rate)).exp();
        let release = (-1.0 / (self.params.release_ms * 0.001 * self.params.sample_rate)).exp();
        let mut input_peaks = [0.0_f32; 2];
        let mut output_peaks = [0.0_f32; 2];
        for frame in samples.chunks_exact_mut(self.channels) {
            // A non-finite sample is repaired to silence below, so it must
            // not reach the detector either: an infinite peak would latch the
            // envelope (DSP-3).
            let peak = frame
                .iter()
                .map(|sample| finite_or_zero(*sample).abs())
                .fold(0.0_f32, f32::max);
            let level_db = 20.0 * peak.max(1.0e-6).log10();
            let coefficient = if level_db > self.envelope_db {
                attack
            } else {
                release
            };
            self.envelope_db = (coefficient * self.envelope_db + (1.0 - coefficient) * level_db)
                .clamp(ENVELOPE_FLOOR_DB, ENVELOPE_CEILING_DB);
            let reduction_db = compression_reduction(
                self.envelope_db,
                self.params.threshold_db,
                self.params.ratio,
                self.params.knee_db,
            );
            self.gain_reduction_db = reduction_db;
            let gain = 10.0_f32.powf((self.params.makeup_db - reduction_db) / 20.0);
            for (channel, sample) in frame.iter_mut().enumerate() {
                let input = if sample.is_finite() { *sample } else { 0.0 };
                let output = input * gain;
                *sample = if output.is_finite() { output } else { 0.0 };
                if let (Some(input_peak), Some(output_peak)) =
                    (input_peaks.get_mut(channel), output_peaks.get_mut(channel))
                {
                    *input_peak = input_peak.max(input.abs());
                    *output_peak = output_peak.max(sample.abs());
                }
            }
        }
        let frames = samples.len() / self.channels.max(1);
        observe_levels(
            &mut self.input_level,
            &mut self.output_level,
            input_peaks,
            output_peaks,
            frames,
            self.params.sample_rate,
        );
    }

    /// Process planar stereo with one shared detector and gain envelope.
    /// The same gain is applied to both channels for stable stereo imaging.
    pub fn process_planar_linked(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.channels != 2 || left.len() != right.len() {
            return;
        }
        let attack = (-1.0 / (self.params.attack_ms * 0.001 * self.params.sample_rate)).exp();
        let release = (-1.0 / (self.params.release_ms * 0.001 * self.params.sample_rate)).exp();
        let mut input_peaks = [0.0_f32; 2];
        let mut output_peaks = [0.0_f32; 2];
        for (left_sample, right_sample) in left.iter_mut().zip(right.iter_mut()) {
            let left_input = if left_sample.is_finite() {
                *left_sample
            } else {
                0.0
            };
            let right_input = if right_sample.is_finite() {
                *right_sample
            } else {
                0.0
            };
            let peak = left_input.abs().max(right_input.abs());
            let level_db = 20.0 * peak.max(1.0e-6).log10();
            let coefficient = if level_db > self.envelope_db {
                attack
            } else {
                release
            };
            self.envelope_db = coefficient * self.envelope_db + (1.0 - coefficient) * level_db;
            let reduction_db = compression_reduction(
                self.envelope_db,
                self.params.threshold_db,
                self.params.ratio,
                self.params.knee_db,
            );
            self.gain_reduction_db = reduction_db;
            let gain = 10.0_f32.powf((self.params.makeup_db - reduction_db) / 20.0);
            *left_sample = finite_or_zero(left_input * gain);
            *right_sample = finite_or_zero(right_input * gain);
            track_stereo_peaks(
                &mut input_peaks,
                &mut output_peaks,
                left_input,
                right_input,
                *left_sample,
                *right_sample,
            );
        }
        observe_levels(
            &mut self.input_level,
            &mut self.output_level,
            input_peaks,
            output_peaks,
            left.len(),
            self.params.sample_rate,
        );
    }
}

fn validate_compressor(params: CompressorParams, channels: usize) -> Result<(), BiquadError> {
    if channels == 0 || channels > 2 {
        return Err(BiquadError::InvalidChannels);
    }
    if !params.threshold_db.is_finite()
        || !params.ratio.is_finite()
        || !params.attack_ms.is_finite()
        || !params.release_ms.is_finite()
        || !params.knee_db.is_finite()
        || !params.makeup_db.is_finite()
        || !params.sample_rate.is_finite()
    {
        return Err(BiquadError::NonFiniteParameter);
    }
    if !(44_100.0..=192_000.0).contains(&params.sample_rate) {
        return Err(BiquadError::InvalidSampleRate);
    }
    if !(-60.0..=0.0).contains(&params.threshold_db)
        || !(1.0..=20.0).contains(&params.ratio)
        || !(0.1..=200.0).contains(&params.attack_ms)
        || !(10.0..=2_000.0).contains(&params.release_ms)
        || !(0.0..=24.0).contains(&params.knee_db)
        || !(0.0..=24.0).contains(&params.makeup_db)
    {
        return Err(BiquadError::InvalidQ);
    }
    Ok(())
}

fn compression_reduction(level_db: f32, threshold_db: f32, ratio: f32, knee_db: f32) -> f32 {
    let over = level_db - threshold_db;
    if knee_db > 0.0 && over > -knee_db * 0.5 && over < knee_db * 0.5 {
        let distance = over + knee_db * 0.5;
        distance * distance * (1.0 - 1.0 / ratio) / (2.0 * knee_db)
    } else if over > 0.0 {
        over * (1.0 - 1.0 / ratio)
    } else {
        0.0
    }
}

fn validate(params: BiquadParams, channels: usize) -> Result<(), BiquadError> {
    if channels == 0 || channels > 2 {
        return Err(BiquadError::InvalidChannels);
    }
    if !params.sample_rate.is_finite()
        || !params.frequency_hz.is_finite()
        || !params.q.is_finite()
        || !params.gain_db.is_finite()
    {
        return Err(BiquadError::NonFiniteParameter);
    }
    if params.sample_rate <= 0.0 {
        return Err(BiquadError::InvalidSampleRate);
    }
    if !(0.0..params.sample_rate * 0.5).contains(&params.frequency_hz) {
        return Err(BiquadError::InvalidFrequency);
    }
    if !(0.1..=20.0).contains(&params.q) {
        return Err(BiquadError::InvalidQ);
    }
    Ok(())
}

fn coefficients(params: BiquadParams) -> Coefficients {
    let omega =
        2.0 * std::f64::consts::PI * f64::from(params.frequency_hz) / f64::from(params.sample_rate);
    let sin = omega.sin();
    let cos = omega.cos();
    let alpha = sin / (2.0 * f64::from(params.q));
    let amplitude = 10.0_f64.powf(f64::from(params.gain_db) / 40.0);
    let (b0, b1, b2, a0, a1, a2) = match params.kind {
        FilterKind::Peaking => (
            1.0 + alpha * amplitude,
            -2.0 * cos,
            1.0 - alpha * amplitude,
            1.0 + alpha / amplitude,
            -2.0 * cos,
            1.0 - alpha / amplitude,
        ),
        FilterKind::Notch => (1.0, -2.0 * cos, 1.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        FilterKind::BandPass => (alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha),
        FilterKind::AllPass => (
            1.0 - alpha,
            -2.0 * cos,
            1.0 + alpha,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        FilterKind::LowPass => (
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        FilterKind::HighPass => (
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        ),
        FilterKind::LowShelf | FilterKind::HighShelf => {
            let two_sqrt = 2.0 * amplitude.sqrt() * alpha;
            let sign = if params.kind == FilterKind::LowShelf {
                1.0
            } else {
                -1.0
            };
            let beta = 2.0 * amplitude.sqrt() * alpha;
            if sign > 0.0 {
                (
                    amplitude * ((amplitude + 1.0) - (amplitude - 1.0) * cos + beta),
                    2.0 * amplitude * ((amplitude - 1.0) - (amplitude + 1.0) * cos),
                    amplitude * ((amplitude + 1.0) - (amplitude - 1.0) * cos - beta),
                    (amplitude + 1.0) + (amplitude - 1.0) * cos + two_sqrt,
                    -2.0 * ((amplitude - 1.0) + (amplitude + 1.0) * cos),
                    (amplitude + 1.0) + (amplitude - 1.0) * cos - two_sqrt,
                )
            } else {
                (
                    amplitude * ((amplitude + 1.0) + (amplitude - 1.0) * cos + beta),
                    -2.0 * amplitude * ((amplitude - 1.0) + (amplitude + 1.0) * cos),
                    amplitude * ((amplitude + 1.0) + (amplitude - 1.0) * cos - beta),
                    (amplitude + 1.0) - (amplitude - 1.0) * cos + two_sqrt,
                    2.0 * ((amplitude - 1.0) - (amplitude + 1.0) * cos),
                    (amplitude + 1.0) - (amplitude - 1.0) * cos - two_sqrt,
                )
            }
        }
    };
    Coefficients {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(kind: FilterKind) -> BiquadParams {
        BiquadParams {
            kind,
            frequency_hz: 1_000.0,
            q: 0.707,
            gain_db: 6.0,
            sample_rate: 48_000.0,
        }
    }

    #[test]
    fn rejects_unsafe_parameters() {
        assert!(matches!(
            Biquad::new(params(FilterKind::Peaking), 3),
            Err(BiquadError::InvalidChannels)
        ));
        assert!(matches!(
            Biquad::new(
                BiquadParams {
                    frequency_hz: 30_000.0,
                    ..params(FilterKind::Notch)
                },
                1
            ),
            Err(BiquadError::InvalidFrequency)
        ));
    }

    #[test]
    fn flat_peaking_filter_is_neutral_and_repairs_nonfinite() {
        let mut filter = Biquad::new(
            BiquadParams {
                gain_db: 0.0,
                ..params(FilterKind::Peaking)
            },
            2,
        )
        .unwrap();
        let mut samples = [0.1, -0.2, f32::NAN, f32::INFINITY];
        filter.process_interleaved(&mut samples);
        assert!((samples[0] - 0.1).abs() < 1e-6);
        assert!((samples[1] + 0.2).abs() < 1e-6);
        assert_eq!(samples[2], 0.0);
        assert_eq!(samples[3], 0.0);
    }

    #[test]
    fn all_shapes_remain_finite_and_reset_clears_state() {
        for kind in [
            FilterKind::Peaking,
            FilterKind::LowShelf,
            FilterKind::HighShelf,
            FilterKind::LowPass,
            FilterKind::HighPass,
            FilterKind::Notch,
        ] {
            let mut filter = Biquad::new(params(kind), 2).unwrap();
            let mut samples = [1.0; 128];
            filter.process_interleaved(&mut samples);
            assert!(samples.iter().all(|sample| sample.is_finite()));
            filter.reset();
            let mut impulse = [0.0; 2];
            filter.process_interleaved(&mut impulse);
            assert_eq!(impulse, [0.0; 2]);
        }
    }

    #[test]
    fn parameter_update_changes_response_without_reallocation_api() {
        let mut filter = Biquad::new(params(FilterKind::Peaking), 1).unwrap();
        let mut boosted = [1.0; 8];
        filter.process_interleaved(&mut boosted);
        filter
            .set_params(BiquadParams {
                gain_db: -6.0,
                ..params(FilterKind::Peaking)
            })
            .unwrap();
        filter.reset();
        let mut cut = [1.0; 8];
        filter.process_interleaved(&mut cut);
        assert_ne!(boosted, cut);
    }

    #[test]
    fn response_curve_uses_processing_coefficients() {
        let flat = Biquad::new(
            BiquadParams {
                gain_db: 0.0,
                ..params(FilterKind::Peaking)
            },
            1,
        )
        .unwrap();
        assert!(flat.magnitude_db_at(1_000.0).unwrap().abs() < 1e-4);

        let boosted = Biquad::new(params(FilterKind::Peaking), 1).unwrap();
        assert!((boosted.magnitude_db_at(1_000.0).unwrap() - 6.0).abs() < 0.02);

        let notch = Biquad::new(
            BiquadParams {
                kind: FilterKind::Notch,
                gain_db: 0.0,
                ..params(FilterKind::Notch)
            },
            1,
        )
        .unwrap();
        assert!(notch.magnitude_db_at(1_000.0).unwrap() < -60.0);
        assert!(matches!(
            notch.magnitude_db_at(30_000.0),
            Err(BiquadError::InvalidFrequency)
        ));
    }

    #[test]
    fn compressor_transfer_curve_reference_vectors_are_deterministic() {
        let threshold = -18.0;
        let ratio = 3.0;
        let knee = 6.0;
        assert_eq!(compression_reduction(-30.0, threshold, ratio, knee), 0.0);
        assert!((compression_reduction(-18.0, threshold, ratio, knee) - 0.5).abs() < 1e-6);
        assert!((compression_reduction(-19.5, threshold, ratio, knee) - 0.125).abs() < 1e-6);
        assert!((compression_reduction(-12.0, threshold, ratio, knee) - 4.0).abs() < 1e-6);
        assert!((compression_reduction(0.0, threshold, ratio, knee) - 12.0).abs() < 1e-6);
    }

    #[test]
    fn gate_transfer_curve_reference_vectors_are_deterministic() {
        let params = GateParams {
            threshold_db: -45.0,
            hysteresis_db: 3.0,
            ratio: 4.0,
            range_db: 60.0,
            attack_ms: 5.0,
            hold_ms: 50.0,
            release_ms: 150.0,
            sample_rate: 48_000.0,
        };
        assert_eq!(gate_target_gain_db(-45.0, params, false), 0.0);
        assert!((gate_target_gain_db(-50.0, params, false) + 15.0).abs() < 1e-6);
        assert_eq!(gate_target_gain_db(-100.0, params, false), -60.0);
        assert_eq!(gate_target_gain_db(-60.0, params, true), 0.0);
    }

    #[test]
    fn biquad_parameter_ramp_reaches_target_without_discontinuity_api() {
        let mut filter = Biquad::new(
            BiquadParams {
                gain_db: 0.0,
                ..params(FilterKind::Peaking)
            },
            1,
        )
        .unwrap();
        let initial = filter.magnitude_db_at(1_000.0).unwrap();
        filter
            .set_params_ramped(params(FilterKind::Peaking), 8)
            .unwrap();
        let mut samples = [1.0; 8];
        filter.process_interleaved(&mut samples);
        assert!(samples.iter().all(|sample| sample.is_finite()));
        assert!((filter.magnitude_db_at(1_000.0).unwrap() - 6.0).abs() < 0.02);
        assert!(samples
            .windows(2)
            .all(|pair| (pair[1] - pair[0]).abs() < 0.5));
        assert!((initial - 0.0).abs() < 1e-4);
    }

    #[test]
    fn eq_presets_are_bounded_and_explainable() {
        let neutral = eq_preset(EqPresetId::VoiceNeutral, 48_000.0).unwrap();
        assert_eq!(neutral.id, EqPresetId::VoiceNeutral);
        assert_eq!(neutral.version, 1);
        let mut invalid = neutral;
        invalid.version = 2;
        assert!(matches!(
            ParametricEq::from_preset(invalid, 1),
            Err(BiquadError::InvalidPresetVersion)
        ));
        assert!(neutral.bands.iter().all(Option::is_none));

        for (id, frequency) in [(EqPresetId::Hum50Hz, 50.0), (EqPresetId::Hum60Hz, 60.0)] {
            let preset = eq_preset(id, 48_000.0).unwrap();
            let band = preset.bands[0].unwrap();
            assert_eq!(band.kind, FilterKind::Notch);
            assert_eq!(band.frequency_hz, frequency);
            let filter = Biquad::new(band, 1).unwrap();
            assert!(filter.magnitude_db_at(frequency).unwrap() < -40.0);
        }
        assert!(matches!(
            eq_preset(EqPresetId::Hum50Hz, f32::NAN),
            Err(BiquadError::InvalidSampleRate)
        ));
    }

    #[test]
    fn parametric_eq_prebuilds_sixteen_bands_and_processes_without_growth() {
        let preset = eq_preset(EqPresetId::Hum50Hz, 48_000.0).unwrap();
        let mut eq = ParametricEq::from_preset(preset, 2).unwrap();
        assert_eq!(eq.active_bands(), 1);
        let mut samples = [0.25, -0.25, f32::NAN, f32::INFINITY];
        eq.process_interleaved(&mut samples);
        assert!(samples.iter().all(|sample| sample.is_finite()));
        eq.set_band(15, Some(params(FilterKind::Peaking))).unwrap();
        assert_eq!(eq.active_bands(), 2);
        eq.set_band(0, None).unwrap();
        assert_eq!(eq.active_bands(), 1);
        assert!(matches!(
            eq.set_band(16, None),
            Err(BiquadError::InvalidBand)
        ));
        eq.reset();
    }

    #[test]
    fn parametric_eq_response_vector_accumulates_all_enabled_filter_shapes() {
        let mut bands = [None; PARAMETRIC_EQ_BANDS];
        for (index, kind) in [
            FilterKind::Peaking,
            FilterKind::LowShelf,
            FilterKind::HighShelf,
            FilterKind::LowPass,
            FilterKind::HighPass,
            FilterKind::Notch,
        ]
        .into_iter()
        .enumerate()
        {
            bands[index] = Some(BiquadParams {
                kind,
                frequency_hz: 100.0 + index as f32 * 900.0,
                q: 1.0,
                gain_db: if matches!(
                    kind,
                    FilterKind::LowPass | FilterKind::HighPass | FilterKind::Notch
                ) {
                    0.0
                } else {
                    3.0
                },
                sample_rate: 48_000.0,
            });
        }
        let eq = ParametricEq::new(bands, 1).unwrap();
        assert_eq!(eq.active_bands(), 6);
        let response = eq.magnitude_db_at(1_000.0).unwrap();
        assert!(response.is_finite());
        assert!(
            (response + 21.155151).abs() < 0.001,
            "response was {response}"
        );
        assert!(eq.magnitude_db_at(20_000.0).unwrap().is_finite());
    }

    #[test]
    fn band_pass_and_all_pass_have_their_declared_signal_responses() {
        for rate in [8_000.0, 44_100.0, 48_000.0, 192_000.0] {
            for q in [0.1, 1.0, 20.0] {
                let band = Biquad::new(
                    BiquadParams {
                        kind: FilterKind::BandPass,
                        sample_rate: rate,
                        q,
                        ..params(FilterKind::BandPass)
                    },
                    1,
                )
                .unwrap();
                assert!(band.magnitude_db_at(1_000.0).unwrap().abs() < 0.02);
                assert!(band.magnitude_db_at(100.0).unwrap() < -2.0);
                assert!(band.magnitude_db_at(rate * 0.49).unwrap() < -2.0);
                let mut all = Biquad::new(
                    BiquadParams {
                        kind: FilterKind::AllPass,
                        sample_rate: rate,
                        q,
                        ..params(FilterKind::AllPass)
                    },
                    1,
                )
                .unwrap();
                for frequency in [20.0, 1000.0, rate * 0.49] {
                    assert!(all.magnitude_db_at(frequency).unwrap().abs() < 0.02);
                }
                let mut impulse = vec![0.0; 8192];
                impulse[0] = 1.0;
                all.process_interleaved(&mut impulse);
                assert!(impulse.iter().all(|value| value.is_finite()));
                assert!((impulse[0] - 1.0).abs() > 0.001);
                assert!(impulse[1..].iter().any(|value| value.abs() > 0.001));
                let energy: f32 = impulse.iter().map(|value| value * value).sum();
                assert!(
                    (energy - 1.0).abs() < 0.01,
                    "rate={rate}, q={q}, energy={energy}"
                );
                for kind in [FilterKind::BandPass, FilterKind::AllPass] {
                    for frequency_hz in [20.0, rate * 0.49] {
                        let mut filter = Biquad::new(
                            BiquadParams {
                                kind,
                                frequency_hz,
                                sample_rate: rate,
                                q,
                                gain_db: 24.0,
                            },
                            1,
                        )
                        .unwrap();
                        let mut silence = [0.0; 128];
                        filter.process_interleaved(&mut silence);
                        assert_eq!(silence, [0.0; 128]);
                        silence[0] = 1.0;
                        filter.process_interleaved(&mut silence);
                        assert!(silence.iter().all(|value| value.is_finite()));
                    }
                }
            }
        }
    }

    #[test]
    fn graphic_eq_has_ten_bounded_bands_and_flat_default() {
        let mut gains = [0.0; 10];
        let mut eq = GraphicEq::new(gains, 48_000.0, 1).unwrap();
        assert_eq!(eq.gains_db(), &gains);
        let mut flat = [0.25, -0.25];
        eq.process_interleaved(&mut flat);
        assert!((flat[0] - 0.25).abs() < 1e-4);
        assert!((flat[1] + 0.25).abs() < 1e-4);
        assert!(eq.magnitude_db_at(1_000.0).unwrap().abs() < 1e-3);
        eq.set_gain_db(9, 18.0).unwrap();
        gains[9] = 18.0;
        assert_eq!(eq.gains_db(), &gains);
        assert!((eq.magnitude_db_at(16_000.0).unwrap() - 18.0).abs() < 0.1);
        eq.set_gain_db_ramped(9, -18.0, 16).unwrap();
        gains[9] = -18.0;
        let mut ramped = [0.25; 32];
        eq.process_interleaved(&mut ramped);
        assert!(ramped.iter().all(|sample| sample.is_finite()));
        assert_eq!(eq.gains_db(), &gains);
        assert!(matches!(
            eq.set_gain_db(10, 0.0),
            Err(BiquadError::InvalidBand)
        ));
        assert!(matches!(
            GraphicEq::new([19.0; 10], 48_000.0, 1),
            Err(BiquadError::InvalidQ)
        ));
    }

    #[test]
    fn compressor_is_neutral_below_threshold_and_reduces_linked_peak() {
        let base = CompressorParams {
            threshold_db: -18.0,
            ratio: 3.0,
            attack_ms: 0.1,
            release_ms: 10.0,
            knee_db: 0.0,
            makeup_db: 0.0,
            sample_rate: 48_000.0,
        };
        let mut quiet = Compressor::new(base, 2).unwrap();
        let mut quiet_samples = [0.1, 0.1, 0.1, 0.1];
        quiet.process_interleaved(&mut quiet_samples);
        assert!(quiet_samples
            .iter()
            .all(|sample| (*sample - 0.1).abs() < 1e-4));
        assert_eq!(quiet.gain_reduction_db(), 0.0);

        let mut loud = Compressor::new(base, 2).unwrap();
        let mut loud_samples = [0.0; 128];
        for frame in loud_samples.chunks_exact_mut(2) {
            frame[0] = 1.0;
            frame[1] = 0.25;
        }
        loud.process_interleaved(&mut loud_samples);
        assert!(loud_samples[126] < 1.0);
        assert!((loud_samples[126] / 1.0 - loud_samples[127] / 0.25).abs() < 1e-5);
        assert!(loud.gain_reduction_db() > 0.0);
        loud.reset();
        assert_eq!(loud.gain_reduction_db(), 0.0);
    }

    #[test]
    fn planar_compressor_links_detector_across_channels() {
        let mut compressor = Compressor::new(
            CompressorParams {
                threshold_db: -18.0,
                ratio: 4.0,
                attack_ms: 0.1,
                release_ms: 100.0,
                knee_db: 0.0,
                makeup_db: 0.0,
                sample_rate: 48_000.0,
            },
            2,
        )
        .unwrap();
        let mut left = [1.0; 128];
        let mut right = [0.25; 128];
        compressor.process_planar_linked(&mut left, &mut right);
        assert!(left[127] < 1.0);
        assert!((left[127] / right[127] - 4.0).abs() < 1.0e-4);
        assert!(compressor.gain_reduction_db() > 0.0);
        // Display levels: input is the raw channel peak, output the processed one.
        assert!(compressor.input_level_db(0).abs() < 1.0e-4);
        assert!((compressor.input_level_db(1) - 20.0 * 0.25_f32.log10()).abs() < 1.0e-3);
        assert!(
            (compressor.output_level_db(0)
                - 20.0 * left.iter().fold(0.0_f32, |a, b| a.max(b.abs())).log10())
            .abs()
                < 1.0e-3
        );
    }

    #[test]
    fn dynamics_display_levels_rise_at_once_and_fall_at_a_fixed_rate() {
        let mut gate = Gate::new(
            GateParams {
                threshold_db: -40.0,
                hysteresis_db: 3.0,
                ratio: 10.0,
                range_db: 60.0,
                attack_ms: 0.1,
                hold_ms: 0.0,
                release_ms: 10.0,
                sample_rate: 48_000.0,
            },
            1,
        )
        .unwrap();
        let mut loud = [0.5_f32; 128];
        gate.process_interleaved(&mut loud);
        let start = gate.input_level_db(0);
        assert!((start - 20.0 * 0.5_f32.log10()).abs() < 1.0e-3);
        assert!(gate.output_level_db(0) <= start + 1.0e-3);
        // 0.5 s of silence falls by FALL_DB_PER_SECOND / 2 without resetting.
        for _ in 0..(24_000 / 128) {
            let mut silence = [0.0_f32; 128];
            gate.process_interleaved(&mut silence);
        }
        let fallen = start - gate.input_level_db(0);
        let expected = LevelFollower::FALL_DB_PER_SECOND * (24_000 / 128 * 128) as f32 / 48_000.0;
        assert!(
            (fallen - expected).abs() < 0.05,
            "fell {fallen} dB, expected {expected}"
        );
        gate.reset();
        assert_eq!(gate.input_level_db(0), LevelFollower::FLOOR_DB);

        let mut limiter = PeakLimiter::new_at_sample_rate(
            LimiterParams {
                ceiling_db: -6.0,
                lookahead_ms: 0.0,
                release_ms: 50.0,
            },
            48_000.0,
            2,
        )
        .unwrap();
        let mut left = [1.0_f32; 128];
        let mut right = [0.1_f32; 128];
        limiter.process_planar_linked(&mut left, &mut right);
        assert!(limiter.input_level_db(0).abs() < 1.0e-4);
        assert!(limiter.output_level_db(0) <= -6.0 + 1.0e-3);
        assert!((limiter.input_level_db(1) + 20.0).abs() < 1.0e-3);
    }

    #[test]
    fn compressor_rejects_out_of_contract_values_and_repairs_nonfinite() {
        let params = CompressorParams {
            threshold_db: -18.0,
            ratio: 21.0,
            attack_ms: 10.0,
            release_ms: 150.0,
            knee_db: 6.0,
            makeup_db: 0.0,
            sample_rate: 48_000.0,
        };
        assert!(matches!(
            Compressor::new(params, 1),
            Err(BiquadError::InvalidQ)
        ));
        let mut compressor = Compressor::new(
            CompressorParams {
                ratio: 1.0,
                ..params
            },
            1,
        )
        .unwrap();
        let mut samples = [f32::NAN, f32::INFINITY];
        compressor.process_interleaved(&mut samples);
        assert_eq!(samples, [0.0, 0.0]);
    }

    #[test]
    fn gate_attenuates_quiet_signal_and_opens_for_linked_loud_signal() {
        let params = GateParams {
            threshold_db: -30.0,
            hysteresis_db: 3.0,
            ratio: 4.0,
            range_db: 60.0,
            attack_ms: 0.1,
            hold_ms: 0.0,
            release_ms: 10.0,
            sample_rate: 48_000.0,
        };
        let mut gate = Gate::new(params, 2).unwrap();
        let mut quiet = [0.01, 0.01];
        gate.process_interleaved(&mut quiet);
        assert!(quiet[0] < 0.01);
        assert!(!gate.is_open());
        let mut loud = [0.0; 128];
        for frame in loud.chunks_exact_mut(2) {
            frame[0] = 1.0;
            frame[1] = 0.25;
        }
        gate.process_interleaved(&mut loud);
        assert!(gate.is_open());
        assert!((loud[126] / 1.0 - loud[127] / 0.25).abs() < 1e-5);
    }

    #[test]
    fn planar_gate_links_detector_and_gain_across_channels() {
        let mut gate = Gate::new(
            GateParams {
                threshold_db: -30.0,
                hysteresis_db: 3.0,
                ratio: 4.0,
                range_db: 60.0,
                attack_ms: 0.1,
                hold_ms: 0.0,
                release_ms: 10.0,
                sample_rate: 48_000.0,
            },
            2,
        )
        .unwrap();
        let mut left = [1.0; 128];
        let mut right = [0.25; 128];
        gate.process_planar_linked(&mut left, &mut right);
        assert!(gate.is_open());
        assert!((left[127] / right[127] - 4.0).abs() < 1.0e-4);
    }

    #[test]
    fn gate_hysteresis_holds_open_below_threshold_until_release_condition() {
        let params = GateParams {
            threshold_db: -20.0,
            hysteresis_db: 6.0,
            ratio: 2.0,
            range_db: 40.0,
            attack_ms: 0.1,
            hold_ms: 0.0,
            release_ms: 10.0,
            sample_rate: 48_000.0,
        };
        let mut gate = Gate::new(params, 1).unwrap();
        let mut loud = [1.0];
        gate.process_interleaved(&mut loud);
        assert!(gate.is_open());
        let mut just_below = [0.11];
        gate.process_interleaved(&mut just_below);
        assert!(gate.is_open());
        let mut quiet = [0.01];
        gate.process_interleaved(&mut quiet);
        assert!(!gate.is_open());
    }

    #[test]
    fn limiter_linked_stereo_has_one_gain_and_the_mono_release_time() {
        let params = LimiterParams {
            ceiling_db: -6.0,
            lookahead_ms: 0.0,
            release_ms: 100.0,
        };
        let mut mono = PeakLimiter::new_at_sample_rate(params, 48_000.0, 1).unwrap();
        let mut stereo = PeakLimiter::new_at_sample_rate(params, 48_000.0, 2).unwrap();
        mono.process_interleaved(&mut [1.0]);
        stereo.process_interleaved(&mut [1.0, 1.0]);
        let initial = mono.gain;
        for _ in 0..4800 {
            let mut left_right = [0.2, 0.2];
            let mut one = [0.2];
            stereo.process_interleaved(&mut left_right);
            mono.process_interleaved(&mut one);
            assert_eq!(left_right[0], left_right[1], "stereo image must not move");
            assert_eq!(
                left_right[0], one[0],
                "release is measured in frames, not channel samples"
            );
        }
        let recovered = (mono.gain - initial) / (1.0 - initial);
        assert!((recovered - (1.0 - (-1.0_f32).exp())).abs() < 0.02);
    }

    #[test]
    fn limiter_lookahead_preserves_peak_gain_until_the_peak_is_output() {
        for rate in [8_000.0, 48_000.0, 192_000.0] {
            for lookahead_ms in [0.0, 5.0, 10.0] {
                let mut limiter = PeakLimiter::new_at_sample_rate(
                    LimiterParams {
                        ceiling_db: -6.0,
                        lookahead_ms,
                        release_ms: 10.0,
                    },
                    rate,
                    2,
                )
                .unwrap();
                let delay = limiter.lookahead_frames();
                for frame in 0..=delay {
                    let mut stereo = [0.1, if frame == 0 { 1.0 } else { 0.2 }];
                    limiter.process_interleaved(&mut stereo);
                    if frame == delay {
                        // The quiet channel measures applied gain without the
                        // ceiling clamp being able to disguise early release.
                        assert!(
                            (stereo[0] / 0.1 - limiter.ceiling_linear).abs() < 1.0e-6,
                            "rate={rate} lookahead={lookahead_ms} gain={}",
                            stereo[0] / 0.1
                        );
                        assert!((stereo[1] - limiter.ceiling_linear).abs() < 1.0e-6);
                    }
                }
                limiter.process_interleaved(&mut [0.1, 0.2]);
                assert!(
                    limiter.gain > limiter.ceiling_linear,
                    "release resumes after the peak leaves"
                );
            }
        }
    }

    #[test]
    fn limiter_gain_matches_the_minimum_constraint_of_all_pending_samples() {
        let mut limiter = PeakLimiter::new_at_sample_rate(
            LimiterParams {
                ceiling_db: -6.0,
                lookahead_ms: 10.0,
                release_ms: 10.0,
            },
            8_000.0,
            1,
        )
        .unwrap();
        let delay = limiter.lookahead_frames();
        let mut inputs = vec![0.2_f32; delay * 3 + 20];
        inputs[0] = 1.0;
        inputs[delay - 1] = 0.99;
        inputs[delay * 2 + 5] = -0.9;
        // Increasing required gains fill the entire monotonic queue before
        // expiry; periodic larger peaks then exercise popping from the back.
        inputs.extend((0..delay * 3).map(|frame| 1.2 - (frame % (delay + 1)) as f32 * 0.003));
        let buffer = limiter.gain_window.as_ptr();
        let mut gain = 1.0;
        for (frame, input) in inputs.iter().enumerate() {
            // Deliberately slow reference: the constraint includes every
            // input still pending and the one leaving the delay this frame.
            let peak = inputs[frame.saturating_sub(delay)..=frame]
                .iter()
                .map(|value| value.abs())
                .fold(0.0, f32::max);
            let required = if peak > limiter.ceiling_linear {
                limiter.ceiling_linear / peak
            } else {
                1.0
            };
            gain = (gain + (1.0 - gain) * (1.0 - limiter.release_coefficient)).min(required);
            let mut actual = [*input];
            limiter.process_channel(0, &mut actual);
            assert_eq!(limiter.gain, gain, "frame {frame}");
            let delayed = if frame < delay {
                0.0
            } else {
                inputs[frame - delay]
            };
            assert!(
                (actual[0] - delayed * gain).abs() < 1.0e-6,
                "the clamp must only be a numeric guard"
            );
            assert!(limiter.gain_window_len <= limiter.gain_window.len());
        }
        assert_eq!(limiter.gain_window.as_ptr(), buffer);
        limiter.reset();
        assert_eq!(limiter.gain_window.as_ptr(), buffer);
        assert_eq!(limiter.gain_window_len, 0);
        assert_eq!(limiter.gain, 1.0);
    }

    #[test]
    fn peak_limiter_enforces_declared_sample_ceiling_and_repairs_nonfinite() {
        let mut limiter = PeakLimiter::new(LimiterParams {
            ceiling_db: -1.0,
            lookahead_ms: 0.0,
            release_ms: 100.0,
        })
        .unwrap();
        let mut samples = [2.0, -2.0, f32::NAN, f32::INFINITY];
        limiter.process_interleaved(&mut samples);
        let ceiling = 10.0_f32.powf(-1.0 / 20.0);
        assert_eq!(samples, [ceiling, -ceiling, 0.0, 0.0]);
        assert!((limiter.ceiling_db() + 1.0).abs() < 1e-5);
    }

    #[test]
    fn peak_limiter_applies_bounded_lookahead_and_release_without_allocating() {
        let mut limiter = PeakLimiter::new_at_sample_rate(
            LimiterParams {
                ceiling_db: -1.0,
                lookahead_ms: 5.0,
                release_ms: 100.0,
            },
            48_000.0,
            2,
        )
        .unwrap();
        assert_eq!(limiter.lookahead_frames(), 240);
        assert!((limiter.release_ms() - 100.0).abs() < 0.01);
        let mut first = vec![2.0; 240];
        limiter.process_channel(0, &mut first);
        assert!(first.iter().all(|sample| *sample == 0.0));
        let mut tail = vec![0.0; 241];
        limiter.process_channel(0, &mut tail);
        let ceiling = 10.0_f32.powf(-1.0 / 20.0);
        assert!(tail[0].abs() <= ceiling);
        assert!(tail.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn signal_meter_reports_separate_finite_peak_rms_and_clipping() {
        let mut meter = SignalMeter::new(2).unwrap();
        meter.process_interleaved(&[1.0, 0.5, -1.0, f32::NAN]);
        let snapshot = meter.snapshot();
        assert_eq!(snapshot.peak, [1.0, 0.5]);
        assert!((snapshot.rms[0] - 1.0).abs() < 1e-6);
        assert!((snapshot.rms[1] - 0.35355338).abs() < 1e-5);
        assert!(snapshot.peak_db[0].abs() < 1e-5);
        assert!(snapshot.rms_db[1] < -8.0);
        assert_eq!(snapshot.clipping, 2);
        meter.reset();
        let silence = meter.snapshot();
        assert_eq!(silence.peak, [0.0, 0.0]);
        assert_eq!(silence.rms_db, [-120.0, -120.0]);
    }

    #[test]
    fn windowed_meter_expires_rms_and_peak_history() {
        let mut meter = WindowedSignalMeter::with_windows(1, 44_100.0, 1.0, 1.0).unwrap();
        assert_eq!(meter.window_frames(), 45);
        assert_eq!(meter.peak_hold_frames(), 45);
        meter.process_interleaved(&[1.0; 45]);
        let loud = meter.snapshot();
        assert_eq!(loud.peak, [1.0, 0.0]);
        assert!((loud.rms[0] - 1.0).abs() < 1e-6);
        assert_eq!(loud.clipping, 45);
        meter.process_interleaved(&[0.0; 45]);
        let quiet = meter.snapshot();
        assert_eq!(quiet.peak, [0.0, 0.0]);
        assert_eq!(quiet.rms, [0.0, 0.0]);
        meter.reset();
        assert_eq!(meter.snapshot().clipping, 0);
    }

    /// DSP-4: the running sum of squares keeps a rounding residue of either sign
    /// after signal followed by a full window of exact zeros; a negative residue
    /// made `sqrt` return NaN for the linear RMS.
    #[test]
    fn windowed_meter_rms_stays_finite_and_zero_after_signal_then_silence() {
        for seed in 0..50_u64 {
            let mut state = seed.wrapping_mul(6_364_136_223_846_793_005) ^ 0x9E37_79B9_7F4A_7C15;
            let mut next_noise = move || {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((state >> 40) as f32 / (1_u64 << 24) as f32 - 0.5) * 0.2
            };
            let mut meter = WindowedSignalMeter::new_default(2, 48_000.0).unwrap();
            let window = meter.window_frames();
            let mut signal = Vec::with_capacity(48_000 * 2);
            for frame in 0..48_000 {
                let tone = (frame as f32 * 0.0731 + seed as f32).sin() * 0.4;
                signal.push(tone + next_noise());
                signal.push(tone * 0.5 + next_noise());
            }
            meter.process_interleaved(&signal);
            meter.process_interleaved(&vec![0.0; window * 2]);
            let quiet = meter.snapshot();
            assert!(
                quiet.rms.iter().all(|value| value.is_finite()),
                "seed {seed}: rms {:?}",
                quiet.rms
            );
            assert_eq!(quiet.rms, [0.0, 0.0], "seed {seed}");
            assert_eq!(quiet.rms_db, [-120.0, -120.0], "seed {seed}");
        }
    }

    #[test]
    fn windowed_meter_rejects_unbounded_or_empty_windows() {
        assert!(matches!(
            WindowedSignalMeter::with_windows(1, 48_000.0, 0.0, 1.0),
            Err(BiquadError::InvalidQ)
        ));
        assert!(matches!(
            WindowedSignalMeter::with_windows(1, 48_000.0, 1.0, 10_001.0),
            Err(BiquadError::InvalidQ)
        ));
    }

    #[test]
    fn voice_chain_prepares_optional_stages_and_reports_finite_output() {
        let mut chain = VoiceChain::new(
            VoiceChainConfig {
                sample_rate: 48_000.0,
                version: VoiceChainPresetId::VoiceGateAndCompression.version(),
                eq: Some(EqPresetId::Hum50Hz),
                gate: Some(GateParams {
                    threshold_db: -45.0,
                    hysteresis_db: 3.0,
                    ratio: 4.0,
                    range_db: 60.0,
                    attack_ms: 5.0,
                    hold_ms: 50.0,
                    release_ms: 150.0,
                    sample_rate: 48_000.0,
                }),
                compressor: Some(CompressorParams {
                    threshold_db: -18.0,
                    ratio: 3.0,
                    attack_ms: 10.0,
                    release_ms: 150.0,
                    knee_db: 6.0,
                    makeup_db: 0.0,
                    sample_rate: 48_000.0,
                }),
                delay_max_ms: Some(5.0),
                delay_ms: 0.0,
                limiter: LimiterParams {
                    ceiling_db: -1.0,
                    lookahead_ms: 5.0,
                    release_ms: 100.0,
                },
            },
            1,
        )
        .unwrap();
        let mut samples = [0.0, 0.5, -0.5, f32::NAN];
        chain.process_interleaved(&mut samples);
        assert!(samples.iter().all(|sample| sample.is_finite()));
        assert!(chain.meter().peak[0] <= 10.0_f32.powf(-1.0 / 20.0));
        chain.reset();
        assert_eq!(chain.meter().peak, [0.0, 0.0]);
    }

    #[test]
    fn voice_chain_presets_match_documented_conservative_defaults() {
        assert_eq!(VoiceChainPresetId::ALL.len(), 2);
        assert_eq!(VoiceChainPresetId::VoiceNeutral.name(), "Voice neutral");
        assert!(!VoiceChainPresetId::VoiceGateAndCompression
            .description()
            .is_empty());
        let neutral = voice_chain_preset(VoiceChainPresetId::VoiceNeutral, 48_000.0);
        assert_eq!(neutral.version, 1);
        assert_eq!(neutral.eq, Some(EqPresetId::VoiceNeutral));
        assert!(neutral.gate.is_none());
        assert!(neutral.compressor.is_none());
        assert_eq!(neutral.limiter.ceiling_db, -1.0);
        let mut invalid = neutral.clone();
        assert!(VoiceChain::new(neutral, 1).is_ok());

        let processed = voice_chain_preset(VoiceChainPresetId::VoiceGateAndCompression, 48_000.0);
        assert_eq!(processed.version, 1);
        assert_eq!(processed.gate.as_ref().unwrap().threshold_db, -45.0);
        assert_eq!(processed.gate.as_ref().unwrap().range_db, 60.0);
        assert_eq!(processed.compressor.as_ref().unwrap().threshold_db, -18.0);
        assert_eq!(processed.compressor.as_ref().unwrap().ratio, 3.0);
        assert!(VoiceChain::new(processed, 2).is_ok());
        invalid.version = 2;
        assert!(matches!(
            VoiceChain::new(invalid, 1),
            Err(VoiceChainError::InvalidPresetVersion)
        ));
    }

    #[test]
    fn delay_line_is_bounded_and_preserves_channel_order() {
        let mut delay = DelayLine::new(10.0, 1_000.0, 2).unwrap();
        delay.set_delay_ms(2.0).unwrap();
        let mut samples = [1.0, 10.0, 2.0, 20.0, 3.0, 30.0];
        delay.process_interleaved(&mut samples);
        assert_eq!(samples, [0.0, 0.0, 0.0, 0.0, 1.0, 10.0]);
        assert!(matches!(
            delay.set_delay_ms(12.0),
            Err(DelayError::InvalidDelay)
        ));
        delay.reset();
        let mut zero_delay = [4.0, 5.0];
        delay.set_delay_ms(0.0).unwrap();
        delay.process_interleaved(&mut zero_delay);
        assert_eq!(zero_delay, [4.0, 5.0]);
    }

    #[test]
    fn running_delay_changes_crossfade_without_allocating_or_jumping() {
        let mut delay = DelayLine::new(100.0, 1_000.0, 1).unwrap();
        let mut warmup = (0..10).map(|value| value as f32).collect::<Vec<_>>();
        delay.process_interleaved(&mut warmup);
        delay.set_delay_ms(4.0).unwrap();

        let mut transition = (10..74).map(|value| value as f32).collect::<Vec<_>>();
        delay.process_interleaved(&mut transition);

        // The old zero-delay tap is still fully present at the transition
        // boundary, and the new tap is reached gradually over 64 frames.
        assert!((transition[0] - 10.0).abs() < f32::EPSILON);
        assert!(transition
            .windows(2)
            .all(|pair| (pair[1] - pair[0]).abs() <= 1.1));
        assert!((transition[63] - 69.0).abs() < 0.1);
    }

    #[test]
    fn rapid_delay_updates_are_coalesced_after_current_transition() {
        let mut delay = DelayLine::new(100.0, 1_000.0, 1).unwrap();
        let mut warmup = (0..10).map(|value| value as f32).collect::<Vec<_>>();
        delay.process_interleaved(&mut warmup);
        delay.set_delay_ms(4.0).unwrap();

        let mut first = (10..20).map(|value| value as f32).collect::<Vec<_>>();
        delay.process_interleaved(&mut first);
        delay.set_delay_ms(8.0).unwrap();
        let mut second = (20..100).map(|value| value as f32).collect::<Vec<_>>();
        delay.process_interleaved(&mut second);

        assert!(first
            .windows(2)
            .chain(second.windows(2))
            .all(|pair| { (pair[1] - pair[0]).abs() <= 1.1 }));
    }

    #[test]
    fn delay_line_rejects_sample_rates_that_could_overflow_storage() {
        assert!(matches!(
            DelayLine::new(1_000.0, f32::MAX, 1),
            Err(DelayError::InvalidSampleRate)
        ));
    }

    #[test]
    fn pitch_shifter_preserves_duration_and_shifts_a_steady_tone() {
        let shifter = PitchShifter::new(PitchShiftParams {
            semitones: 12.0,
            cents: 0.0,
            sample_rate: 48_000.0,
            channels: 1,
            bypass: false,
        })
        .unwrap();
        let input = (0..48_000)
            .map(|index| (2.0 * PI * 440.0 * index as f32 / 48_000.0).sin())
            .collect::<Vec<_>>();
        let output = shifter.process_offline(&input).unwrap();
        assert_eq!(output.len(), input.len());
        let crossings = output[4_096..44_000]
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count();
        assert!((700..=760).contains(&crossings), "crossings={crossings}");
        assert!(output.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn pitch_shifter_validates_ranges_and_bypass_sanitizes() {
        assert!(matches!(
            PitchShifter::new(PitchShiftParams {
                semitones: 12.1,
                cents: 0.0,
                sample_rate: 48_000.0,
                channels: 1,
                bypass: false,
            }),
            Err(PitchShiftError::SemitoneOutOfRange)
        ));
        assert!(matches!(
            PitchShifter::new(PitchShiftParams {
                semitones: 0.0,
                cents: 100.1,
                sample_rate: 48_000.0,
                channels: 1,
                bypass: false,
            }),
            Err(PitchShiftError::CentOutOfRange)
        ));
        let shifter = PitchShifter::new(PitchShiftParams {
            semitones: 0.0,
            cents: 0.0,
            sample_rate: 48_000.0,
            channels: 1,
            bypass: true,
        })
        .unwrap();
        assert_eq!(
            shifter.process_offline(&[f32::NAN, 0.25]).unwrap(),
            vec![0.0, 0.25]
        );
    }

    #[test]
    fn streaming_pitch_shifter_uses_caller_owned_fixed_blocks() {
        let mut shifter = StreamingPitchShifter::new(PitchShiftParams {
            semitones: 0.0,
            cents: 0.0,
            sample_rate: 48_000.0,
            channels: 2,
            bypass: true,
        })
        .unwrap();
        let input = vec![f32::NAN; StreamingPitchShifter::BLOCK_FRAMES * 2];
        let mut output = vec![1.0; input.len()];
        shifter.process_block(&input, &mut output).unwrap();
        assert!(output.iter().all(|sample| *sample == 0.0));
        assert!(matches!(
            shifter.process_block(&input[..input.len() - 1], &mut output),
            Err(PitchShiftError::InvalidInput)
        ));
    }

    #[test]
    fn streaming_pitch_shifter_retains_state_across_blocks() {
        let mut shifter = StreamingPitchShifter::new(PitchShiftParams {
            semitones: 7.0,
            cents: 0.0,
            sample_rate: 48_000.0,
            channels: 1,
            bypass: false,
        })
        .unwrap();
        let input = (0..StreamingPitchShifter::BLOCK_FRAMES)
            .map(|index| (2.0 * PI * 440.0 * index as f32 / 48_000.0).sin())
            .collect::<Vec<_>>();
        let mut output = vec![0.0; input.len()];
        let mut nonzero_blocks = 0;
        for _ in 0..8 {
            shifter.process_block(&input, &mut output).unwrap();
            assert!(output.iter().all(|sample| sample.is_finite()));
            if output.iter().any(|sample| sample.abs() > 0.0001) {
                nonzero_blocks += 1;
            }
        }
        assert!(nonzero_blocks > 0);
        shifter.reset();
        let mut reset_output = vec![0.0; input.len()];
        shifter.process_block(&input, &mut reset_output).unwrap();
        let mut fresh = StreamingPitchShifter::new(PitchShiftParams {
            semitones: 7.0,
            cents: 0.0,
            sample_rate: 48_000.0,
            channels: 1,
            bypass: false,
        })
        .unwrap();
        let mut fresh_output = vec![0.0; input.len()];
        fresh.process_block(&input, &mut fresh_output).unwrap();
        assert_eq!(reset_output, fresh_output);
    }

    #[test]
    fn streaming_pitch_survives_silence_and_sustained_tones_at_every_shift_extreme() {
        for semitones in [-12.0, 0.0, 7.0, 12.0] {
            let mut shifter = StreamingPitchShifter::new(PitchShiftParams {
                semitones,
                cents: 0.0,
                sample_rate: 48_000.0,
                channels: 2,
                bypass: false,
            })
            .unwrap();
            let mut input = [0.0; StreamingPitchShifter::BLOCK_FRAMES * 2];
            let mut output = [0.0; StreamingPitchShifter::BLOCK_FRAMES * 2];
            for quantum in 0..512 {
                let silent = quantum < 16 || (160..192).contains(&quantum);
                for frame in 0..StreamingPitchShifter::BLOCK_FRAMES {
                    input[frame * 2] = if silent {
                        0.0
                    } else {
                        0.1 * (2.0 * PI * 440.0 * (quantum * 128 + frame) as f32 / 48_000.0).sin()
                    };
                    input[frame * 2 + 1] = 0.0;
                }
                shifter.process_block(&input, &mut output).unwrap();
                assert!(
                    output.iter().all(|sample| sample.is_finite()),
                    "shift {semitones}, quantum {quantum}"
                );
                assert!(
                    output
                        .iter()
                        .skip(1)
                        .step_by(2)
                        .all(|sample| *sample == 0.0),
                    "silent channel isolation"
                );
                if (32..160).contains(&quantum) || quantum >= 208 {
                    assert!(
                        output.iter().step_by(2).any(|sample| sample.abs() > 0.001),
                        "shift {semitones}: audio lost at quantum {quantum}"
                    );
                }
            }
        }
    }

    #[test]
    fn pitch_shifter_preserves_sixty_second_duration_at_both_extremes() {
        let frames = 48_000 * 60;
        let input = (0..frames)
            .map(|index| (2.0 * PI * 220.0 * index as f32 / 48_000.0).sin())
            .collect::<Vec<_>>();
        for semitones in [-12.0, 12.0] {
            let shifter = PitchShifter::new(PitchShiftParams {
                semitones,
                cents: 0.0,
                sample_rate: 48_000.0,
                channels: 1,
                bypass: false,
            })
            .unwrap();
            let output = shifter.process_offline(&input).unwrap();
            assert_eq!(output.len(), input.len());
            assert!(output
                .iter()
                .step_by(4_096)
                .all(|sample| sample.is_finite()));
        }
    }

    fn sine_block(frequency_hz: f32, amplitude: f32, frames: usize, channels: usize) -> Vec<f32> {
        let mut block = Vec::with_capacity(frames * channels);
        for frame in 0..frames {
            let value = amplitude
                * (2.0 * std::f32::consts::PI * frequency_hz * frame as f32 / 48_000.0).sin();
            for _ in 0..channels {
                block.push(value);
            }
        }
        block
    }

    // DSP-3: one infinite sample must not latch the interleaved compressor.
    #[test]
    fn interleaved_compressor_recovers_after_infinite_samples() {
        let params = CompressorParams {
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 150.0,
            knee_db: 6.0,
            makeup_db: 0.0,
            sample_rate: 48_000.0,
        };
        for poison in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            for channels in [1, 2] {
                let mut compressor = Compressor::new(params, channels).unwrap();
                let mut bad = vec![poison; channels];
                compressor.process_interleaved(&mut bad);
                assert!(bad.iter().all(|sample| *sample == 0.0));
                // -20 dBFS sine, which is below the threshold: the gain must
                // be close to unity again straight away.
                let mut block = sine_block(1_000.0, 0.1, 1_000, channels);
                let reference = block.clone();
                compressor.process_interleaved(&mut block);
                let energy: f32 = block.iter().map(|sample| sample * sample).sum();
                let reference_energy: f32 = reference.iter().map(|sample| sample * sample).sum();
                assert!(
                    energy > reference_energy * 0.5,
                    "compressor stayed silent after {poison} ({channels} ch): {energy} vs {reference_energy}"
                );
                assert!(compressor.gain_reduction_db().is_finite());
                assert!(compressor.gain_reduction_db() < 1.0);
            }
        }
    }

    // DSP-3: the same pattern in the gate; an infinite sample is not signal.
    #[test]
    fn interleaved_gate_treats_infinite_samples_as_silence() {
        let params = GateParams {
            threshold_db: -30.0,
            hysteresis_db: 3.0,
            ratio: 4.0,
            range_db: 60.0,
            attack_ms: 0.1,
            hold_ms: 100.0,
            release_ms: 10.0,
            sample_rate: 48_000.0,
        };
        for poison in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            let mut gate = Gate::new(params, 1).unwrap();
            let mut bad = [poison];
            gate.process_interleaved(&mut bad);
            assert_eq!(bad, [0.0]);
            assert!(
                !gate.is_open(),
                "{poison} must not open the gate as if it were loud signal"
            );
            let mut loud = sine_block(1_000.0, 0.5, 512, 1);
            gate.process_interleaved(&mut loud);
            assert!(gate.is_open());
            assert!(gate.gain_reduction_db().is_finite());
        }
    }

    // DSP-5: a stereo biquad ramp is counted in frames and both channels of a
    // frame share the same coefficients.
    #[test]
    fn stereo_biquad_ramp_counts_frames_and_keeps_channels_identical() {
        let start = params(FilterKind::Peaking);
        let target = BiquadParams {
            gain_db: -6.0,
            frequency_hz: 3_000.0,
            ..start
        };
        let mut stereo = Biquad::new(start, 2).unwrap();
        let mut mono = Biquad::new(start, 1).unwrap();
        stereo.set_params_ramped(target, 64).unwrap();
        mono.set_params_ramped(target, 64).unwrap();
        let mono_input = sine_block(2_000.0, 0.5, 64, 1);
        let mut stereo_block = sine_block(2_000.0, 0.5, 64, 2);
        let mut mono_block = mono_input.clone();
        stereo.process_interleaved(&mut stereo_block);
        mono.process_interleaved(&mut mono_block);
        for (frame, mono_sample) in stereo_block.chunks_exact(2).zip(mono_block.iter()) {
            assert_eq!(frame[0], frame[1], "channels diverged inside the ramp");
            assert!(
                (frame[0] - mono_sample).abs() < 1.0e-6,
                "stereo ramp does not match the mono ramp"
            );
        }
        // After exactly 64 frames the ramp is finished.
        assert_eq!(stereo.ramp_remaining, 0);
        let (now, goal) = (stereo.coefficients, stereo.target_coefficients);
        assert_eq!(
            (now.b0, now.b1, now.b2, now.a1, now.a2),
            (goal.b0, goal.b1, goal.b2, goal.a1, goal.a2)
        );
    }
}

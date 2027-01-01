//! Portable AudioRouter domain contracts and graph validation.
//!
//! This crate deliberately contains no Windows, audio, IPC, filesystem, or
//! realtime code. It is the authority for the in-memory graph shape used by
//! later control-plane adapters.

pub mod voice_changer;

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

pub const MAX_NODES_PER_SESSION: usize = 256;
pub const MAX_EDGES_PER_SESSION: usize = 512;
pub const CURRENT_SESSION_SCHEMA_VERSION: u32 = 1;
pub const MAX_NODES_GLOBAL: usize = 2048;
pub const MAX_EDGES_GLOBAL: usize = 4096;
/// Maximum number of persisted/in-memory session records in one backend.
/// This prevents empty sessions from bypassing the aggregate node/edge budget.
pub const MAX_SESSIONS_GLOBAL: usize = 128;
pub const GRAPH_PLAN_TTL: std::time::Duration = std::time::Duration::from_secs(300);
pub const MAX_PENDING_GRAPH_PLANS: usize = 100;
/// Maximum number of in-memory graph commit results retained for idempotent
/// replay when the durable control-plane journal is not available.
pub const MAX_GRAPH_IDEMPOTENCY_RESULTS: usize = 100;
/// Maximum number of graph revisions retained for undo and recovery.
pub const MAX_GRAPH_HISTORY_ENTRIES: usize = 100;
pub const MAX_ACTIVE_SESSIONS: usize = 2;
pub const MAX_ROUTE_PATHS: usize = 500;
pub const MAX_VIRTUAL_BUSES: usize = 8;
/// Most AudioRouter cables the app can address (`cable-a` to `cable-p`).
/// The limit for one PC is the installed driver's QUERY `MaxCables`, never
/// this value: see [`LEGACY_DRIVER_MAX_CABLES`] and the driver helper's
/// `cable_capacity`. A test pins it against `AR_BRIDGE_MAX_CABLES`.
pub const MAX_CABLES: u8 = 16;
/// Capacity assumed when the driver does not report one (0.2.5 and earlier,
/// or a driver that is not answering). Unknown means 8, never more: the
/// 0.2.5 driver reads an out-of-range `CableCount` as the default of 2.
pub const LEGACY_DRIVER_MAX_CABLES: u8 = 8;
const _: () = assert!(LEGACY_DRIVER_MAX_CABLES <= MAX_CABLES && MAX_CABLES <= 26);

/// Cable index of a canonical bus ID (`cable-a` is 0), within [`MAX_CABLES`].
pub fn cable_bus_index(bus_id: &str) -> Option<u8> {
    let suffix = bus_id.strip_prefix("cable-")?.as_bytes();
    match suffix {
        [letter @ b'a'..=b'z'] if *letter - b'a' < MAX_CABLES => Some(*letter - b'a'),
        _ => None,
    }
}

/// Canonical bus ID of cable `index` (0 is `cable-a`).
pub fn cable_bus_id(index: u8) -> String {
    format!("cable-{}", char::from(b'a' + index))
}

pub const MAX_VIRTUAL_BUS_ROUTES: usize = MAX_VIRTUAL_BUSES * MAX_VIRTUAL_BUSES;
pub const MAX_VIRTUAL_BUS_NAME_CHARS: usize = 120;
pub const MAX_VIRTUAL_BUS_DRIVER_INSTANCE_ID_CHARS: usize = 256;
pub const MAX_RETAINED_EVENTS: usize = 10_000;
pub const MAX_ENTITY_ID_BYTES: usize = 128;
pub const MAX_DISPLAY_NAME_BYTES: usize = 256;
pub const MAX_PORT_NAME_BYTES: usize = 128;
pub const MAX_PORTS_PER_NODE: usize = 16;
/// Largest edge matrix: 8 × 8, a direct multichannel cable route (WP-09).
pub const MAX_CHANNEL_MATRIX_COEFFICIENTS: usize = 64;
/// Channels a port may carry: cable nodes (`VirtualRenderSource`,
/// `VirtualCaptureSink`) up to the driver's 8; every other node is mono or
/// stereo (the engine's processing width).
pub const MAX_CABLE_CHANNELS: u8 = 8;
pub const MAX_PROCESSING_CHANNELS: u8 = 2;
pub const MAX_EVENT_CATEGORY_BYTES: usize = 128;
pub const MAX_EVENT_OPERATION_ID_BYTES: usize = 128;
pub const MAX_PARAMETERS_PER_NODE: usize = 96;
pub const MAX_PARAMETER_NAME_BYTES: usize = 128;
/// Mixer parameter prefix for a per-input volume in percent (0–100), keyed by
/// the id of the node feeding that input: `inputVolume:<nodeId>`.
pub const MIXER_INPUT_VOLUME_PREFIX: &str = "inputVolume:";
/// Declick lookahead: a detected click is repaired from samples on both
/// sides, so output is delayed by this many samples (disclosed latency).
pub const DECLICK_LATENCY_SAMPLES: u32 = 64;
/// Denoise and Speech Denoise analyze 1024-sample frames; output is delayed
/// by one frame.
pub const SPECTRAL_LATENCY_SAMPLES: u32 = 1024;
/// The FIR filter convolves in 512-sample blocks; output lags by one block.
pub const FIR_LATENCY_SAMPLES: u32 = 512;
/// Fun Voice Changer delay (DSP-20), fixed whatever the preset; it must
/// equal `audiorouter_dsp::voice_changer::VOICE_CHANGER_LATENCY_SAMPLES`.
pub const VOICE_CHANGER_LATENCY_SAMPLES: u32 = 1_024;
/// Pitch shifts through a 1024-frame window with a 128-frame hop; the output
/// lags by the window less one hop. Measured by the configuration matrix
/// (layer g, 896 at a neutral setting; about 100 frames less at the extremes of
/// the range). It must equal `audiorouter_dsp::StreamingPitchShifter::LATENCY_FRAMES`.
/// It was 1024, the window, which is the "declared algorithmic" size and not the
/// delay (F22).
pub const PITCH_LATENCY_SAMPLES: u32 = 896;
/// Default Limiter lookahead (`lookaheadMs`), which delays its output.
pub const LIMITER_DEFAULT_LOOKAHEAD_MS: f64 = 5.0;
/// The rate every route runs at inside the engine
/// (`audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ` is this value).
pub const GRAPH_SAMPLE_RATE_HZ: u32 = 48_000;

/// The delay one node adds on a route, in samples at
/// [`GRAPH_SAMPLE_RATE_HZ`], read from `parameter` (a node's saved values;
/// `None` gives the default). Every kind is listed, with no catch-all, so a
/// new processor must state its delay (owner rule, 2026-10-29). Plugin
/// delay is only known once a worker runs, so a saved route counts it as 0.
fn latency_samples_with(kind: NodeKind, parameter: impl Fn(&str) -> Option<f64>) -> u32 {
    let milliseconds = |name: &str, default: f64| {
        let ms = parameter(name)
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .unwrap_or(default);
        (ms * f64::from(GRAPH_SAMPLE_RATE_HZ) / 1_000.0).round() as u32
    };
    match kind {
        NodeKind::Pitch => PITCH_LATENCY_SAMPLES,
        // The same formula, in the same precision, as the limiter itself
        // (`audiorouter_dsp::limiter_lookahead_frames`); a test in the engine
        // holds the two together.
        NodeKind::Limiter => {
            let ms = parameter("lookaheadMs")
                .filter(|ms| ms.is_finite() && *ms >= 0.0)
                .unwrap_or(LIMITER_DEFAULT_LOOKAHEAD_MS) as f32;
            (ms * 0.001 * GRAPH_SAMPLE_RATE_HZ as f32).round() as u32
        }
        NodeKind::Delay => milliseconds("delayMs", 0.0),
        NodeKind::Declick => DECLICK_LATENCY_SAMPLES,
        NodeKind::Denoise | NodeKind::SpeechDenoise | NodeKind::SpectralGate => {
            SPECTRAL_LATENCY_SAMPLES
        }
        NodeKind::FirFilter => FIR_LATENCY_SAMPLES,
        NodeKind::FunVoiceChanger => VOICE_CHANGER_LATENCY_SAMPLES,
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
        | NodeKind::TimeShift
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Duck
        | NodeKind::Soundboard
        | NodeKind::Instrument => 0,
    }
}

/// The delay `node` adds with its saved parameters (Delay's `delayMs`,
/// Limiter's `lookaheadMs`), in samples at [`GRAPH_SAMPLE_RATE_HZ`]. Route
/// inspection sums it along each path.
pub fn node_latency_samples(node: &Node) -> u32 {
    latency_samples_with(node.kind, |name| {
        node.parameters.get(name).and_then(|value| value.as_f64())
    })
}

/// Linear gain for a Mixer input; absent or invalid values are unity.
pub fn mixer_input_volume(mixer: &Node, upstream: &EntityId) -> f32 {
    mixer
        .parameters
        .get(&format!("{MIXER_INPUT_VOLUME_PREFIX}{}", upstream.as_str()))
        .and_then(serde_json::Value::as_f64)
        .filter(|percent| percent.is_finite() && (0.0..=100.0).contains(percent))
        .map_or(1.0, |percent| (percent / 100.0) as f32)
}

pub const MAX_PLUGIN_PATH_BYTES: usize = 512;
pub const MAX_PLUGIN_FINGERPRINT_BYTES: usize = 64;
pub const MAX_PLUGIN_CLASS_ID_BYTES: usize = 64;
pub const MAX_MIDI_INPUT_NAME_BYTES: usize = 256;
pub const MAX_APPLICATION_EXECUTABLE_BYTES: usize = 256;
pub const MAX_APPLICATION_PATH_BYTES: usize = 512;
const EVENT_RETENTION: Duration = Duration::from_secs(15 * 60);
pub const RECOVERY_CRASH_WINDOW_SECONDS: u64 = 10 * 60;
pub const RECOVERY_SAFE_MODE_CRASHES: usize = 3;

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntityId(String);

impl EntityId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    PhysicalInput,
    ApplicationCapture,
    EndpointLoopback,
    PhysicalOutput,
    VirtualRenderSource,
    VirtualCaptureSink,
    TestSignal,
    Mixer,
    Gain,
    Mute,
    Meter,
    ParametricEq,
    Compressor,
    Gate,
    Limiter,
    Delay,
    GraphicEq,
    Pitch,
    Recorder,
    Plugin,
    AudioFile,
    Volume,
    BassTreble,
    Dehum,
    Declick,
    InputSwitch,
    OutputSwitch,
    Denoise,
    SpeechDenoise,
    FirFilter,
    /// Per-frequency noise gate with a learned threshold ("Spectral Gate").
    SpectralGate,
    TimeShift,
    /// Streams its input to another computer over UDP (LAN).
    NetworkSend,
    /// Plays audio streamed by a Network Send node on another computer.
    NetworkReceive,
    /// Lowers its `in` audio while the `key` input (for example a voice)
    /// is above a threshold. Only `in` is heard; `key` is a trigger.
    Duck,
    /// Playful voice effects with tweakable presets (DSP-20).
    FunVoiceChanger,
    /// Plays up to nine short sounds on demand (SND-01); a source with no input.
    Soundboard,
    /// Plays a VST2 or VST3 instrument from MIDI (notes from a keyboard, the
    /// on-screen keyboard or the API); a source with no input.
    Instrument,
}

impl NodeKind {
    pub const ALL: [Self; 38] = [
        Self::PhysicalInput,
        Self::ApplicationCapture,
        Self::EndpointLoopback,
        Self::PhysicalOutput,
        Self::VirtualRenderSource,
        Self::VirtualCaptureSink,
        Self::TestSignal,
        Self::Mixer,
        Self::Gain,
        Self::Mute,
        Self::Meter,
        Self::ParametricEq,
        Self::Compressor,
        Self::Gate,
        Self::Limiter,
        Self::Delay,
        Self::GraphicEq,
        Self::Pitch,
        Self::Recorder,
        Self::Plugin,
        Self::AudioFile,
        Self::Volume,
        Self::BassTreble,
        Self::Dehum,
        Self::Declick,
        Self::InputSwitch,
        Self::OutputSwitch,
        Self::Denoise,
        Self::SpeechDenoise,
        Self::FirFilter,
        Self::SpectralGate,
        Self::TimeShift,
        Self::NetworkSend,
        Self::NetworkReceive,
        Self::Duck,
        Self::FunVoiceChanger,
        Self::Soundboard,
        Self::Instrument,
    ];

    pub fn type_name(self) -> &'static str {
        match self {
            Self::PhysicalInput => "physical-input",
            Self::ApplicationCapture => "application-capture",
            Self::EndpointLoopback => "endpoint-loopback",
            Self::PhysicalOutput => "physical-output",
            Self::VirtualRenderSource => "virtual-render-source",
            Self::VirtualCaptureSink => "virtual-capture-sink",
            Self::TestSignal => "test-signal",
            Self::Mixer => "mixer",
            Self::Gain => "gain",
            Self::Mute => "mute",
            Self::Meter => "meter",
            Self::ParametricEq => "parametric-eq",
            Self::Compressor => "compressor",
            Self::Gate => "gate",
            Self::Limiter => "limiter",
            Self::Delay => "delay",
            Self::GraphicEq => "graphic-eq",
            Self::Pitch => "pitch",
            Self::Recorder => "recorder",
            Self::Plugin => "plugin",
            Self::AudioFile => "audio-file",
            Self::Volume => "volume",
            Self::BassTreble => "bass-treble",
            Self::Dehum => "dehum",
            Self::Declick => "declick",
            Self::InputSwitch => "input-switch",
            Self::OutputSwitch => "output-switch",
            Self::Denoise => "denoise",
            Self::SpeechDenoise => "speech-denoise",
            Self::FirFilter => "fir-filter",
            Self::SpectralGate => "spectral-gate",
            Self::TimeShift => "time-shift",
            Self::NetworkSend => "network-send",
            Self::NetworkReceive => "network-receive",
            Self::Duck => "duck",
            Self::FunVoiceChanger => "fun-voice-changer",
            Self::Soundboard => "soundboard",
            Self::Instrument => "instrument",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CapabilityAvailability {
    Available,
    Unavailable(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeTypeSpec {
    pub kind: NodeKind,
    pub version: u32,
    pub availability: CapabilityAvailability,
    pub realtime_cost_class: &'static str,
    pub latency_samples: u32,
}

fn valid_parametric_band_parameter(name: &str, value: &serde_json::Value) -> bool {
    let Some(suffix) = name.strip_prefix("band") else {
        return false;
    };
    let Some(parameter_start) = suffix.find(|character: char| !character.is_ascii_digit()) else {
        return false;
    };
    let (index, parameter) = suffix.split_at(parameter_start);
    let Ok(index) = index.parse::<usize>() else {
        return false;
    };
    if index >= 16 {
        return false;
    }
    match parameter {
        "Enabled" => value.is_boolean(),
        "Type" => value.as_str().is_some_and(|kind| {
            matches!(
                kind,
                "peaking"
                    | "lowShelf"
                    | "highShelf"
                    | "lowPass"
                    | "highPass"
                    | "bandPass"
                    | "allPass"
                    | "notch"
            )
        }),
        "FrequencyHz" => value.as_f64().is_some_and(|frequency| {
            frequency.is_finite() && (20.0..=20_000.0).contains(&frequency)
        }),
        "Q" => value
            .as_f64()
            .is_some_and(|q| q.is_finite() && (0.1..=20.0).contains(&q)),
        "GainDb" => value
            .as_f64()
            .is_some_and(|gain| gain.is_finite() && (-24.0..=24.0).contains(&gain)),
        _ => false,
    }
}

/// Default UDP port of the Network Send/Receive tools.
pub const DEFAULT_NETWORK_AUDIO_PORT: u16 = 47_800;
/// Jitter-buffer bounds of a Network Receive node, in milliseconds.
pub const MIN_NETWORK_BUFFER_MS: f64 = 10.0;
pub const MAX_NETWORK_BUFFER_MS: f64 = 500.0;
pub const DEFAULT_NETWORK_BUFFER_MS: f64 = 40.0;

/// A network node address is an IPv4 or IPv6 literal. Names are not
/// resolved, so a route never depends on DNS and a typo cannot silently
/// reach an unexpected host.
pub fn valid_network_address(text: &str) -> bool {
    text.len() <= 64 && text.trim() == text && text.parse::<std::net::IpAddr>().is_ok()
}

/// Shortest and longest pairing key of a Network Send/Receive node, in
/// characters. A blank key means the node is not paired.
pub const MIN_NETWORK_PAIRING_KEY_CHARS: usize = 16;
pub const MAX_NETWORK_PAIRING_KEY_CHARS: usize = 128;

/// A network pairing key is blank (not paired) or 16-128 printable ASCII
/// characters without leading or trailing spaces, so it can be typed or
/// pasted identically on both computers (SEC-13).
pub fn valid_network_pairing_key(text: &str) -> bool {
    text.is_empty()
        || ((MIN_NETWORK_PAIRING_KEY_CHARS..=MAX_NETWORK_PAIRING_KEY_CHARS).contains(&text.len())
            && text
                .bytes()
                .all(|byte| byte == b' ' || byte.is_ascii_graphic())
            && text.trim() == text)
}

fn valid_bounded_string(value: &serde_json::Value, maximum: usize) -> bool {
    value
        .as_str()
        .is_some_and(|text| !text.is_empty() && text.len() <= maximum)
}

/// Number of sound slots on a Soundboard (SND-01).
pub const SOUNDBOARD_SLOTS: usize = 9;
/// Longest slot caption in bytes (SND-03).
pub const MAX_SOUNDBOARD_CAPTION_BYTES: usize = 64;
/// Most sounds a random-set slot may list (SND-17).
pub const MAX_SOUNDBOARD_SET_SOUNDS: usize = 8;
/// Prefix of a reference to a sound in the bundled library (SND-08).
pub const SOUND_LIBRARY_PREFIX: &str = "lib:";

/// Splits `slot<N><Field>` (N is 1 to 9) into the slot number and the field.
pub fn soundboard_slot_parameter(name: &str) -> Option<(usize, &str)> {
    let rest = name.strip_prefix("slot")?;
    let digit = rest.chars().next()?.to_digit(10)? as usize;
    (1..=SOUNDBOARD_SLOTS)
        .contains(&digit)
        .then(|| (digit, &rest[1..]))
}

fn valid_soundboard_parameter(name: &str, value: &serde_json::Value) -> bool {
    let Some((_, field)) = soundboard_slot_parameter(name) else {
        return false;
    };
    match field {
        "MediaId" => valid_bounded_string(value, MAX_ENTITY_ID_BYTES),
        "FileName" => value.as_str().is_some_and(|name| {
            !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
        }),
        // An empty caption means "use the file name".
        "Caption" => value.as_str().is_some_and(|caption| {
            caption.len() <= MAX_SOUNDBOARD_CAPTION_BYTES && !caption.chars().any(char::is_control)
        }),
        "GainDb" => value
            .as_f64()
            .is_some_and(|gain| gain.is_finite() && (-24.0..=6.0).contains(&gain)),
        "Mode" => value
            .as_str()
            .is_some_and(|mode| matches!(mode, "once" | "loop" | "toggle" | "hold")),
        // A library category id, or up to eight sound references.
        "Set" => match value {
            serde_json::Value::String(_) => valid_bounded_string(value, MAX_ENTITY_ID_BYTES),
            serde_json::Value::Array(items) => {
                !items.is_empty()
                    && items.len() <= MAX_SOUNDBOARD_SET_SOUNDS
                    && items
                        .iter()
                        .all(|item| valid_bounded_string(item, MAX_ENTITY_ID_BYTES))
            }
            _ => false,
        },
        _ => false,
    }
}

fn valid_process_id(value: &serde_json::Value) -> bool {
    value
        .as_u64()
        .is_some_and(|process_id| (1..=u64::from(u32::MAX)).contains(&process_id))
}

fn valid_creation_time(value: &serde_json::Value) -> bool {
    value.as_str().is_some_and(|text| {
        !text.is_empty()
            && text.len() <= 20
            && text.bytes().all(|byte| byte.is_ascii_digit())
            && text.parse::<u64>().is_ok()
    })
}

pub fn node_registry() -> [NodeTypeSpec; 38] {
    NodeKind::ALL.map(|kind| NodeTypeSpec {
        kind,
        version: 1,
        availability: match kind {
            NodeKind::Mixer
            | NodeKind::Gain
            | NodeKind::Volume
            | NodeKind::Mute
            | NodeKind::Meter
            | NodeKind::TestSignal
            | NodeKind::ParametricEq => CapabilityAvailability::Available,
            NodeKind::Compressor => CapabilityAvailability::Available,
            NodeKind::Gate => CapabilityAvailability::Available,
            NodeKind::Limiter => CapabilityAvailability::Available,
            NodeKind::Delay => CapabilityAvailability::Available,
            NodeKind::BassTreble
            | NodeKind::Dehum
            | NodeKind::Declick
            | NodeKind::InputSwitch
            | NodeKind::OutputSwitch
            | NodeKind::Duck
            | NodeKind::FunVoiceChanger
            | NodeKind::Denoise
            | NodeKind::SpeechDenoise
            | NodeKind::FirFilter
            | NodeKind::SpectralGate
            | NodeKind::TimeShift => CapabilityAvailability::Available,
            NodeKind::GraphicEq => CapabilityAvailability::Available,
            NodeKind::Pitch => CapabilityAvailability::Available,
            NodeKind::NetworkSend | NodeKind::NetworkReceive => CapabilityAvailability::Available,
            NodeKind::Recorder => CapabilityAvailability::Available,
            NodeKind::AudioFile | NodeKind::Soundboard => CapabilityAvailability::Available,
            // M02 user-mode Windows adapters are implemented in the current
            // VB-Cable-first track. Endpoint/process presence and exact
            // identity are runtime binding checks, not capability absence.
            NodeKind::PhysicalInput
            | NodeKind::ApplicationCapture
            | NodeKind::EndpointLoopback
            | NodeKind::PhysicalOutput => CapabilityAvailability::Available,
            NodeKind::VirtualRenderSource | NodeKind::VirtualCaptureSink => {
                CapabilityAvailability::Unavailable("requires M03 managed virtual driver")
            }
            NodeKind::Plugin | NodeKind::Instrument => {
                CapabilityAvailability::Unavailable("requires a bound isolated plugin worker")
            }
        },
        realtime_cost_class: match kind {
            NodeKind::Mixer
            | NodeKind::Gain
            | NodeKind::Volume
            | NodeKind::Mute
            | NodeKind::Meter
            | NodeKind::TestSignal
            | NodeKind::InputSwitch
            | NodeKind::OutputSwitch
            | NodeKind::Duck => "low",
            NodeKind::AudioFile | NodeKind::Soundboard => "low",
            NodeKind::ParametricEq => "medium",
            NodeKind::Compressor => "medium",
            NodeKind::Gate => "medium",
            NodeKind::Limiter => "low",
            NodeKind::Delay => "medium",
            NodeKind::BassTreble | NodeKind::Dehum | NodeKind::Declick | NodeKind::TimeShift => {
                "medium"
            }
            NodeKind::GraphicEq => "medium",
            NodeKind::Pitch
            | NodeKind::Denoise
            | NodeKind::SpeechDenoise
            | NodeKind::FirFilter
            | NodeKind::SpectralGate
            | NodeKind::FunVoiceChanger => "high",
            NodeKind::Plugin | NodeKind::Instrument => "worker-bound",
            NodeKind::PhysicalInput
            | NodeKind::ApplicationCapture
            | NodeKind::EndpointLoopback
            | NodeKind::PhysicalOutput
            | NodeKind::VirtualRenderSource
            | NodeKind::VirtualCaptureSink
            | NodeKind::Recorder
            | NodeKind::NetworkSend
            | NodeKind::NetworkReceive => "device-bound",
        },
        // The delay with default parameters.
        latency_samples: latency_samples_with(kind, |_| None),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VirtualBusLeaseError {
    EmptyOwner,
    OwnerTooLong,
    AlreadyOwned,
    NotOwner,
    StaleLease,
}

/// Portable ownership state for one future managed virtual bus. This is a
/// control-plane lease only: it contains no audio buffer and is not consulted
/// from the realtime callback. A monotonically increasing generation prevents
/// a delayed release from clearing a newer owner's lease.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VirtualBusLease {
    owner: Option<EntityId>,
    generation: u64,
}

impl VirtualBusLease {
    pub fn owner(&self) -> Option<&EntityId> {
        self.owner.as_ref()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn acquire(&mut self, owner: EntityId) -> Result<u64, VirtualBusLeaseError> {
        if owner.as_str().is_empty() {
            return Err(VirtualBusLeaseError::EmptyOwner);
        }
        if owner.as_str().len() > MAX_ENTITY_ID_BYTES {
            return Err(VirtualBusLeaseError::OwnerTooLong);
        }
        if self.owner.is_some() {
            return Err(VirtualBusLeaseError::AlreadyOwned);
        }
        self.generation = self.generation.saturating_add(1).max(1);
        self.owner = Some(owner);
        Ok(self.generation)
    }

    pub fn release(
        &mut self,
        owner: &EntityId,
        generation: u64,
    ) -> Result<(), VirtualBusLeaseError> {
        if self.owner.as_ref() != Some(owner) {
            return Err(VirtualBusLeaseError::NotOwner);
        }
        if self.generation != generation {
            return Err(VirtualBusLeaseError::StaleLease);
        }
        self.owner = None;
        Ok(())
    }

    pub fn force_release(&mut self) {
        self.owner = None;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VirtualBusError {
    EmptyId,
    IdTooLong,
    EmptyName,
    NameTooLong,
    DuplicateId,
    DuplicateName,
    LimitReached,
    NotFound,
    MustBeDisabled,
    Owned,
    EmptyOwner,
    OwnerTooLong,
    AlreadyOwned,
    NotOwner,
    StaleLease,
    DriverInstanceIdInvalid,
    DriverInstanceIdTooLong,
}

/// Desired-state descriptor for one stereo virtual bus. Endpoint identities
/// and driver handles are intentionally absent until M03 native integration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VirtualBus {
    id: EntityId,
    name: String,
    enabled: bool,
    driver_instance_id: Option<String>,
    lease: VirtualBusLease,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualBusSnapshot {
    pub id: EntityId,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub driver_instance_id: Option<String>,
}

impl VirtualBus {
    pub fn id(&self) -> &EntityId {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn channels(&self) -> u16 {
        2
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn driver_instance_id(&self) -> Option<&str> {
        self.driver_instance_id.as_deref()
    }

    pub fn lease(&self) -> &VirtualBusLease {
        &self.lease
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VirtualBusRegistry {
    buses: Vec<VirtualBus>,
}

impl VirtualBusRegistry {
    pub fn list(&self) -> &[VirtualBus] {
        &self.buses
    }

    pub fn snapshots(&self) -> Vec<VirtualBusSnapshot> {
        self.buses
            .iter()
            .map(|bus| VirtualBusSnapshot {
                id: bus.id.clone(),
                name: bus.name.clone(),
                enabled: bus.enabled,
                driver_instance_id: bus.driver_instance_id.clone(),
            })
            .collect()
    }

    pub fn from_snapshots(
        snapshots: impl IntoIterator<Item = VirtualBusSnapshot>,
    ) -> Result<Self, VirtualBusError> {
        let mut registry = Self::default();
        for snapshot in snapshots {
            let id = snapshot.id;
            registry.create(id.clone(), snapshot.name)?;
            if let Some(instance_id) = snapshot.driver_instance_id {
                registry.set_driver_instance_id(&id, instance_id)?;
            }
            if !snapshot.enabled {
                registry.set_enabled(&id, false)?;
            }
        }
        Ok(registry)
    }

    pub fn create(&mut self, id: EntityId, name: impl Into<String>) -> Result<(), VirtualBusError> {
        let name = validate_virtual_bus_name(name.into())?;
        if id.as_str().is_empty() {
            return Err(VirtualBusError::EmptyId);
        }
        if id.as_str().len() > MAX_ENTITY_ID_BYTES {
            return Err(VirtualBusError::IdTooLong);
        }
        if self.buses.iter().any(|bus| bus.id == id) {
            return Err(VirtualBusError::DuplicateId);
        }
        if self
            .buses
            .iter()
            .any(|bus| bus.name.eq_ignore_ascii_case(&name))
        {
            return Err(VirtualBusError::DuplicateName);
        }
        if self.buses.len() >= MAX_VIRTUAL_BUSES {
            return Err(VirtualBusError::LimitReached);
        }
        self.buses.push(VirtualBus {
            id,
            name,
            enabled: true,
            driver_instance_id: None,
            lease: VirtualBusLease::default(),
        });
        self.buses
            .sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        Ok(())
    }

    pub fn rename(
        &mut self,
        id: &EntityId,
        name: impl Into<String>,
    ) -> Result<(), VirtualBusError> {
        let name = validate_virtual_bus_name(name.into())?;
        if self
            .buses
            .iter()
            .any(|bus| bus.id != *id && bus.name.eq_ignore_ascii_case(&name))
        {
            return Err(VirtualBusError::DuplicateName);
        }
        let bus = self
            .buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?;
        bus.name = name;
        Ok(())
    }

    pub fn set_enabled(&mut self, id: &EntityId, enabled: bool) -> Result<(), VirtualBusError> {
        let bus = self
            .buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?;
        if !enabled && bus.lease.owner().is_some() {
            return Err(VirtualBusError::Owned);
        }
        bus.enabled = enabled;
        Ok(())
    }

    /// Retain the PnP instance identity returned by the native software-device
    /// provider. This is control-plane metadata only; it does not imply that
    /// the driver is installed, loaded, or currently available.
    pub fn set_driver_instance_id(
        &mut self,
        id: &EntityId,
        instance_id: impl Into<String>,
    ) -> Result<(), VirtualBusError> {
        let instance_id = instance_id.into();
        if instance_id.is_empty() {
            return Err(VirtualBusError::DriverInstanceIdInvalid);
        }
        if instance_id.chars().count() > MAX_VIRTUAL_BUS_DRIVER_INSTANCE_ID_CHARS {
            return Err(VirtualBusError::DriverInstanceIdTooLong);
        }
        let bus = self
            .buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?;
        bus.driver_instance_id = Some(instance_id);
        Ok(())
    }

    pub fn clear_driver_instance_id(&mut self, id: &EntityId) -> Result<(), VirtualBusError> {
        let bus = self
            .buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?;
        bus.driver_instance_id = None;
        Ok(())
    }

    pub fn delete(&mut self, id: &EntityId) -> Result<(), VirtualBusError> {
        let index = self
            .buses
            .iter()
            .position(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?;
        let bus = &self.buses[index];
        if bus.enabled {
            return Err(VirtualBusError::MustBeDisabled);
        }
        if bus.lease.owner().is_some() {
            return Err(VirtualBusError::Owned);
        }
        self.buses.remove(index);
        Ok(())
    }

    pub fn acquire_lease(
        &mut self,
        id: &EntityId,
        owner: EntityId,
    ) -> Result<u64, VirtualBusError> {
        self.buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?
            .lease
            .acquire(owner)
            .map_err(|error| match error {
                VirtualBusLeaseError::EmptyOwner => VirtualBusError::EmptyOwner,
                VirtualBusLeaseError::OwnerTooLong => VirtualBusError::OwnerTooLong,
                VirtualBusLeaseError::AlreadyOwned => VirtualBusError::AlreadyOwned,
                VirtualBusLeaseError::NotOwner => VirtualBusError::NotOwner,
                VirtualBusLeaseError::StaleLease => VirtualBusError::StaleLease,
            })
    }

    pub fn release_lease(
        &mut self,
        id: &EntityId,
        owner: &EntityId,
        generation: u64,
    ) -> Result<(), VirtualBusError> {
        self.buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?
            .lease
            .release(owner, generation)
            .map_err(|error| match error {
                VirtualBusLeaseError::EmptyOwner => VirtualBusError::EmptyOwner,
                VirtualBusLeaseError::OwnerTooLong => VirtualBusError::OwnerTooLong,
                VirtualBusLeaseError::AlreadyOwned => VirtualBusError::AlreadyOwned,
                VirtualBusLeaseError::NotOwner => VirtualBusError::NotOwner,
                VirtualBusLeaseError::StaleLease => VirtualBusError::StaleLease,
            })
    }

    /// Clear a crashed owner's lease while retaining the monotonic lease
    /// generation, so delayed cleanup cannot release a future owner.
    pub fn force_release_lease(&mut self, id: &EntityId) -> Result<(), VirtualBusError> {
        self.buses
            .iter_mut()
            .find(|bus| bus.id == *id)
            .ok_or(VirtualBusError::NotFound)?
            .lease
            .force_release();
        Ok(())
    }
}

fn validate_virtual_bus_name(name: String) -> Result<String, VirtualBusError> {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err(VirtualBusError::EmptyName);
    }
    if name.chars().count() > MAX_VIRTUAL_BUS_NAME_CHARS {
        return Err(VirtualBusError::NameTooLong);
    }
    Ok(name)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionScope {
    Read,
    GraphWrite,
    SessionControl,
    Capture,
    Record,
    PluginScan,
    StartupWrite,
    DeviceAdministration,
    /// Change another application's settings, after a preview the user
    /// confirmed (DEC-22: OBS sources). Held by the desktop shell only.
    IntegrationWrite,
    /// Export a session bundle to a destination explicitly chosen in the
    /// desktop Save dialog. Never implied by graph editing or recording.
    FileExport,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SideEffectClass {
    ReadOnly,
    PlanOnly,
    Mutating,
    ExternalOperation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiMethodSpec {
    pub name: &'static str,
    pub permission: PermissionScope,
    pub side_effect: SideEffectClass,
}

pub const API_METHODS: [ApiMethodSpec; 159] = [
    ApiMethodSpec {
        name: "meters.reset",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    // Task-shaped methods for StreamDeck, scripts and LLM assistants.
    // Play prepares devices, so it needs the same grant as nativePaths.prepare.
    ApiMethodSpec {
        name: "sessions.play",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "sessions.togglePlay",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "sessions.summary",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "safety.togglePrivacyMute",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "nodes.catalog",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "nodes.set",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "nodes.toggle",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "nodes.add",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "nodes.remove",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "connections.add",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "connections.remove",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "meters.levels",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "system.describe",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "system.handshake",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "status.get",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "system.osTransition",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "system.diagnostics",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    // UI-27: saved sessions judged against the active devices.
    ApiMethodSpec {
        name: "system.checkSetup",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    // Opt-in verbose logging for a support case (P2-3): one hour at most,
    // still without parameters, paths or audio. Changing it is a session
    // control, not a read, so observers cannot fill the user's logs.
    ApiMethodSpec {
        name: "diagnostics.getVerbose",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "diagnostics.setVerbose",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "system.quit",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "clients.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "clients.authorize",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "clients.revoke",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "operations.get",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "operations.cancel",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recordings.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "audioMedia.beginUpload",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "audioMedia.uploadChunk",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "audioMedia.finishUpload",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "audioMedia.importTemporaryRecording",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "audioMedia.delete",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "audioSources.transport",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "soundLibrary.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "soundLibrary.read",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "midi.devices",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "midi.sendEvents",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "soundboard.trigger",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "soundboard.stop",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "soundboard.status",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "timeShift.transport",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "recorders.create",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.arm",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.start",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.pause",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.resume",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.split",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.stop",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.startRecording",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recorders.stopRecording",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    // The approved folder for every recording (REC-07). Setting it is the
    // user's explicit approval of a new file root; the localhost HTTP
    // adapter and MCP do not offer it.
    // One-time consent for the desktop app to open audio devices on Play.
    // Only the desktop window's grant may set it (enforced in dispatch);
    // the localhost HTTP adapter and MCP do not offer it.
    ApiMethodSpec {
        name: "devices.getAccess",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "devices.setAccess",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recordings.getRoot",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "recordings.setRoot",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recordings.get",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "recordings.recovery",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "recordings.reveal",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "recordings.preview",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "recordings.setMetadata",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recordings.rename",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "safety.setPrivacyMute",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recovery.clearSafeMode",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "startup.get",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "startup.plan",
        permission: PermissionScope::StartupWrite,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "startup.apply",
        permission: PermissionScope::StartupWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recordings.removeEntry",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "recordings.recycle",
        permission: PermissionScope::Record,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "virtualCable.status",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "virtualCable.beginMaintenance",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "virtualCable.endMaintenance",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "devices.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "nativeEndpoints.prepare",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeOutputs.prepare",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeMultiInputs.prepare",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativePaths.prepare",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeBridges.prepare",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeBridges.detach",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeBridges.heartbeat",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeEndpoints.rebind",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeEndpoints.detach",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeDuplex.detach",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeApplications.prepare",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeEndpoints.pump",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeDuplex.pump",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeRenderSources.pump",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeMultiInputs.pump",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nativeMultiInputs.bindBranches",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "plugins.scan",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "plugins.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "plugins.inventory",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "plugins.retry",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.inspect",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "plugins.parameters",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "plugins.saveState",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.prepareUpdate",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.openEditor",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "plugins.closeEditor",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ExternalOperation,
    },
    // Retry after a plugin was silenced for passing a recording device's
    // audio through unchanged (U6); running-audio control, like Soundboard.
    ApiMethodSpec {
        name: "plugins.resume",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.buses",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "plugins.removeSidechainPort",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.addSidechainPort",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.programs",
        permission: PermissionScope::PluginScan,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "plugins.selectProgram",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "plugins.applyPreset",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "virtualDevices.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "virtualDevices.plan",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "virtualDevices.apply",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "virtualDevices.provision",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "virtualDevices.remove",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "virtualRoutes.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "virtualRoutes.replace",
        permission: PermissionScope::DeviceAdministration,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "apps.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "applications.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    // OBS Studio (DEC-22). Reading is ordinary; connecting reads OBS's
    // password and changing a source goes through preview, apply, restore.
    ApiMethodSpec {
        name: "obs.status",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "obs.refresh",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "obs.connect",
        permission: PermissionScope::IntegrationWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "obs.disconnect",
        permission: PermissionScope::IntegrationWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "obs.preview",
        permission: PermissionScope::IntegrationWrite,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "obs.apply",
        permission: PermissionScope::IntegrationWrite,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "obs.restore",
        permission: PermissionScope::IntegrationWrite,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "nodes.types",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "routes.inspect",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "graph.history",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "graph.undoPlan",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "events.subscribe",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "nodes.describe",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "presets.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "processors.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "processors.response",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "sessions.get",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "sessions.export",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "sessions.approveExport",
        permission: PermissionScope::FileExport,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "sessions.exportFile",
        permission: PermissionScope::FileExport,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "sessions.importFile",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.importPlan",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "sessions.importCommit",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "sessions.active.get",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "sessions.active.set",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.create",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "graph.versions",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "graph.restorePlan",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "nodes.compare",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "toolPresets.list",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "toolPresets.save",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "toolPresets.delete",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.goals",
        permission: PermissionScope::Read,
        side_effect: SideEffectClass::ReadOnly,
    },
    ApiMethodSpec {
        name: "sessions.createFromGoal",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.duplicate",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.delete",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "sessions.rename",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "graph.plan",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::PlanOnly,
    },
    ApiMethodSpec {
        name: "graph.commit",
        permission: PermissionScope::GraphWrite,
        side_effect: SideEffectClass::Mutating,
    },
    ApiMethodSpec {
        name: "session.start",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "sessions.start",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "session.stop",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
    ApiMethodSpec {
        name: "sessions.stop",
        permission: PermissionScope::SessionControl,
        side_effect: SideEffectClass::ExternalOperation,
    },
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortDirection {
    Input,
    Output,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Port {
    pub name: String,
    pub direction: PortDirection,
    pub channels: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: EntityId,
    pub kind: NodeKind,
    /// Version of the node-type contract used by this node instance.
    #[serde(default = "current_node_type_version")]
    pub type_version: u32,
    pub name: String,
    pub enabled: bool,
    pub bypass: bool,
    #[serde(default)]
    pub parameters: serde_json::Map<String, serde_json::Value>,
    pub ports: Vec<Port>,
}

impl Node {
    /// Saved sidechain topology uses an ordinary named port, not a second
    /// boolean/channel parameter that can disagree with it. This is desired
    /// topology only; the backend must verify the plugin's discovered buses
    /// before binding a worker. Missing ports preserve old-session behavior.
    pub fn plugin_sidechain_port(&self) -> Option<&Port> {
        (self.kind == NodeKind::Plugin)
            .then(|| self.ports.iter().find(|port| port.name == "sidechain"))
            .flatten()
    }

    /// Stored audio owned by this node, including disabled/bypassed settings.
    /// Library references and category names refer to installed files rather
    /// than database rows. Keep this exhaustive when adding a node kind.
    pub fn audio_media_ids(&self) -> Vec<&str> {
        let mut ids = Vec::new();
        match self.kind {
            NodeKind::AudioFile | NodeKind::FirFilter => {
                if let Some(id) = self
                    .parameters
                    .get("mediaId")
                    .and_then(serde_json::Value::as_str)
                {
                    ids.push(id);
                }
            }
            NodeKind::Soundboard => {
                for slot in 1..=SOUNDBOARD_SLOTS {
                    if let Some(id) = self
                        .parameters
                        .get(&format!("slot{slot}MediaId"))
                        .and_then(serde_json::Value::as_str)
                    {
                        ids.push(id);
                    }
                    if let Some(set) = self
                        .parameters
                        .get(&format!("slot{slot}Set"))
                        .and_then(serde_json::Value::as_array)
                    {
                        ids.extend(set.iter().filter_map(serde_json::Value::as_str));
                    }
                }
            }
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
            | NodeKind::Limiter
            | NodeKind::Delay
            | NodeKind::GraphicEq
            | NodeKind::Pitch
            | NodeKind::Recorder
            | NodeKind::Plugin
            | NodeKind::Instrument
            | NodeKind::Volume
            | NodeKind::BassTreble
            | NodeKind::Dehum
            | NodeKind::Declick
            | NodeKind::InputSwitch
            | NodeKind::OutputSwitch
            | NodeKind::Denoise
            | NodeKind::SpeechDenoise
            | NodeKind::SpectralGate
            | NodeKind::TimeShift
            | NodeKind::NetworkSend
            | NodeKind::NetworkReceive
            | NodeKind::Duck
            | NodeKind::FunVoiceChanger => {}
        }
        ids.retain(|id| !id.is_empty() && !id.starts_with(SOUND_LIBRARY_PREFIX));
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

fn current_node_type_version() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub id: EntityId,
    pub source_node: EntityId,
    pub source_port: String,
    pub destination_node: EntityId,
    pub destination_port: String,
    pub matrix: Vec<f32>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: EntityId,
    pub name: String,
    pub schema_version: u32,
    pub revision: u64,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Session {
    /// Unique stored audio references for retention, bundles and deletion.
    pub fn audio_media_ids(&self) -> Vec<&str> {
        let mut ids: Vec<_> = self.nodes.iter().flat_map(Node::audio_media_ids).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

/// A known virtual-bus boundary between two sessions. The producer is the
/// session rendering into the bus and the consumer is the session capturing
/// from it. This is a control-plane description; it does not contain a driver
/// handle or audio buffer.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualBusRoute {
    pub bus_id: EntityId,
    pub producer_session_id: EntityId,
    pub consumer_session_id: EntityId,
}

/// Bounded ownership of explicit cross-session virtual-bus routes. Session
/// existence and cycle rules are checked by [`validate_global_graph`]; this
/// collection only prevents duplicate route records and unbounded growth at
/// the control/storage boundary.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VirtualBusRouteRegistry {
    routes: Vec<VirtualBusRoute>,
}

impl VirtualBusRouteRegistry {
    pub fn new(routes: Vec<VirtualBusRoute>) -> Result<Self, &'static str> {
        if routes.len() > MAX_VIRTUAL_BUS_ROUTES {
            return Err("virtual-bus route limit exceeded");
        }
        let mut registry = Self::default();
        for route in routes {
            registry.add(route)?;
        }
        Ok(registry)
    }

    pub fn list(&self) -> &[VirtualBusRoute] {
        &self.routes
    }

    pub fn add(&mut self, route: VirtualBusRoute) -> Result<(), &'static str> {
        if self.routes.len() >= MAX_VIRTUAL_BUS_ROUTES {
            return Err("virtual-bus route limit exceeded");
        }
        if self.routes.iter().any(|existing| existing == &route) {
            return Err("duplicate virtual-bus route");
        }
        self.routes.push(route);
        Ok(())
    }

    pub fn remove(&mut self, route: &VirtualBusRoute) -> bool {
        let Some(index) = self.routes.iter().position(|existing| existing == route) else {
            return false;
        };
        self.routes.remove(index);
        true
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ValidationError {
    EmptyId {
        path: String,
    },
    DuplicateId {
        path: String,
        id: String,
    },
    LimitExceeded {
        path: String,
        requested: usize,
        maximum: usize,
    },
    MissingNode {
        path: String,
        id: String,
    },
    MissingPort {
        path: String,
        node: String,
        port: String,
    },
    WrongDirection {
        path: String,
    },
    InvalidPortLayout {
        path: String,
    },
    InvalidChannels {
        path: String,
        channels: u8,
    },
    InvalidParameter {
        path: String,
    },
    InvalidMatrix {
        path: String,
    },
    DuplicateEdge {
        path: String,
    },
    MultipleInputEdges {
        path: String,
    },
    Cycle {
        path: String,
    },
    MissingSession {
        path: String,
        id: String,
    },
    DuplicateVirtualBusWriter {
        path: String,
        bus_id: String,
    },
    DuplicateVirtualBusRoute {
        path: String,
    },
    UnsupportedSchemaVersion {
        path: String,
        version: u32,
        supported: u32,
    },
    UnsupportedNodeTypeVersion {
        path: String,
        kind: NodeKind,
        version: u32,
        supported: u32,
    },
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyId { path } => write!(f, "{path}: value must not be empty"),
            Self::DuplicateId { path, id } => write!(f, "{path}: duplicate id '{id}'"),
            Self::LimitExceeded {
                path,
                requested,
                maximum,
            } => {
                write!(f, "{path}: {requested} exceeds maximum {maximum}")
            }
            Self::MissingNode { path, id } => write!(f, "{path}: node '{id}' was not found"),
            Self::MissingPort { path, node, port } => {
                write!(f, "{path}: port '{port}' was not found on node '{node}'")
            }
            Self::WrongDirection { path } => {
                write!(
                    f,
                    "{path}: source must be output and destination must be input"
                )
            }
            Self::InvalidPortLayout { path } => {
                write!(f, "{path}: ports do not match this node's required layout")
            }
            Self::InvalidChannels { path, channels } => {
                write!(
                    f,
                    "{path}: channel count {channels} is outside the supported range"
                )
            }
            Self::InvalidParameter { path } => write!(f, "{path}: parameter is invalid"),
            Self::InvalidMatrix { path } => write!(f, "{path}: channel matrix is invalid"),
            Self::DuplicateEdge { path } => write!(f, "{path}: duplicate edge"),
            Self::MultipleInputEdges { path } => {
                write!(f, "{path}: destination accepts only one input edge")
            }
            Self::Cycle { path } => write!(f, "{path}: graph contains a cycle"),
            Self::MissingSession { path, id } => write!(f, "{path}: session '{id}' was not found"),
            Self::DuplicateVirtualBusWriter { path, bus_id } => {
                write!(f, "{path}: virtual bus '{bus_id}' has multiple writers")
            }
            Self::DuplicateVirtualBusRoute { path } => {
                write!(f, "{path}: duplicate virtual-bus route")
            }
            Self::UnsupportedSchemaVersion {
                path,
                version,
                supported,
            } => write!(
                f,
                "{path}: schema version {version} is unsupported; expected {supported}"
            ),
            Self::UnsupportedNodeTypeVersion {
                path,
                kind,
                version,
                supported,
            } => write!(
                f,
                "{path}: node type '{}' version {version} is unsupported; expected {supported}",
                kind.type_name()
            ),
        }
    }
}

/// Format validation failures without exposing Rust debug syntax to API
/// clients. The order is the validator's deterministic traversal order.
pub fn format_validation_errors(errors: &[ValidationError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

fn validate_entity_id(id: &EntityId, path: String, errors: &mut Vec<ValidationError>) {
    if id.as_str().is_empty() {
        errors.push(ValidationError::EmptyId { path });
    } else if id.as_str().len() > MAX_ENTITY_ID_BYTES {
        errors.push(ValidationError::LimitExceeded {
            path,
            requested: id.as_str().len(),
            maximum: MAX_ENTITY_ID_BYTES,
        });
    }
}

pub fn validate_session(session: &Session) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    validate_entity_id(&session.id, "id".into(), &mut errors);
    if session.name.len() > MAX_DISPLAY_NAME_BYTES {
        errors.push(ValidationError::LimitExceeded {
            path: "name".into(),
            requested: session.name.len(),
            maximum: MAX_DISPLAY_NAME_BYTES,
        });
    }
    if session.schema_version != CURRENT_SESSION_SCHEMA_VERSION {
        errors.push(ValidationError::UnsupportedSchemaVersion {
            path: "schemaVersion".into(),
            version: session.schema_version,
            supported: CURRENT_SESSION_SCHEMA_VERSION,
        });
    }
    if session.nodes.len() > MAX_NODES_PER_SESSION {
        errors.push(ValidationError::LimitExceeded {
            path: "nodes".into(),
            requested: session.nodes.len(),
            maximum: MAX_NODES_PER_SESSION,
        });
    }
    if session.edges.len() > MAX_EDGES_PER_SESSION {
        errors.push(ValidationError::LimitExceeded {
            path: "edges".into(),
            requested: session.edges.len(),
            maximum: MAX_EDGES_PER_SESSION,
        });
    }
    let mut nodes = HashMap::new();
    for (index, node) in session.nodes.iter().enumerate() {
        let path = format!("nodes[{index}]");
        validate_entity_id(&node.id, format!("{path}.id"), &mut errors);
        if nodes.insert(node.id.clone(), node).is_some() {
            errors.push(ValidationError::DuplicateId {
                path: format!("{path}.id"),
                id: node.id.as_str().into(),
            });
        }
        let supported_type_version = node_registry()
            .into_iter()
            .find(|spec| spec.kind == node.kind)
            .map_or(CURRENT_SESSION_SCHEMA_VERSION, |spec| spec.version);
        if node.type_version != supported_type_version {
            errors.push(ValidationError::UnsupportedNodeTypeVersion {
                path: format!("{path}.typeVersion"),
                kind: node.kind,
                version: node.type_version,
                supported: supported_type_version,
            });
        }
        if node.name.len() > MAX_DISPLAY_NAME_BYTES {
            errors.push(ValidationError::LimitExceeded {
                path: format!("{path}.name"),
                requested: node.name.len(),
                maximum: MAX_DISPLAY_NAME_BYTES,
            });
        }
        if node.ports.len() > MAX_PORTS_PER_NODE {
            errors.push(ValidationError::LimitExceeded {
                path: format!("{path}.ports"),
                requested: node.ports.len(),
                maximum: MAX_PORTS_PER_NODE,
            });
        }
        let mut port_names = HashSet::new();
        for (port_index, port) in node.ports.iter().take(MAX_PORTS_PER_NODE).enumerate() {
            if port.name.len() > MAX_PORT_NAME_BYTES {
                errors.push(ValidationError::LimitExceeded {
                    path: format!("{path}.ports[{port_index}].name"),
                    requested: port.name.len(),
                    maximum: MAX_PORT_NAME_BYTES,
                });
                continue;
            }
            if !port_names.insert(port.name.as_str()) {
                errors.push(ValidationError::DuplicateId {
                    path: format!("{path}.ports[{port_index}].name"),
                    id: port.name.clone(),
                });
            }
            let max_channels = if matches!(
                node.kind,
                NodeKind::VirtualRenderSource | NodeKind::VirtualCaptureSink
            ) {
                MAX_CABLE_CHANNELS
            } else {
                MAX_PROCESSING_CHANNELS
            };
            if !(1..=max_channels).contains(&port.channels) {
                errors.push(ValidationError::InvalidChannels {
                    path: format!("{path}.ports[{port_index}].channels"),
                    channels: port.channels,
                });
            }
        }
        if node.ports.iter().any(|port| port.name == "sidechain") {
            let sidechain = node.plugin_sidechain_port();
            let mut main_inputs = node
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Input && port.name != "sidechain");
            let mut outputs = node
                .ports
                .iter()
                .filter(|port| port.direction == PortDirection::Output);
            let main_input = main_inputs.next();
            let main_output = outputs.next();
            if node.ports.len() != 3
                || !sidechain.is_some_and(|port| {
                    port.direction == PortDirection::Input && (1..=2).contains(&port.channels)
                })
                || main_inputs.next().is_some()
                || outputs.next().is_some()
                || main_input
                    .zip(main_output)
                    .is_none_or(|(input, output)| input.channels != output.channels)
            {
                errors.push(ValidationError::InvalidPortLayout {
                    path: format!("{path}.ports"),
                });
            }
        }
        if node.kind == NodeKind::OutputSwitch {
            let input = node
                .ports
                .iter()
                .find(|port| port.name == "in" && port.direction == PortDirection::Input);
            let output_a = node
                .ports
                .iter()
                .find(|port| port.name == "a" && port.direction == PortDirection::Output);
            let output_b = node
                .ports
                .iter()
                .find(|port| port.name == "b" && port.direction == PortDirection::Output);
            let valid = node.ports.len() == 3
                && input.is_some()
                && output_a.is_some()
                && output_b.is_some()
                && input.is_some_and(|input| {
                    (input.channels == 1 || input.channels == 2)
                        && output_a.is_some_and(|port| port.channels == input.channels)
                        && output_b.is_some_and(|port| port.channels == input.channels)
                });
            if !valid {
                errors.push(ValidationError::InvalidPortLayout {
                    path: format!("{path}.ports"),
                });
            }
        }
        if node.parameters.len() > MAX_PARAMETERS_PER_NODE {
            errors.push(ValidationError::LimitExceeded {
                path: format!("{path}.parameters"),
                requested: node.parameters.len(),
                maximum: MAX_PARAMETERS_PER_NODE,
            });
        }
        for (index, (name, value)) in node.parameters.iter().enumerate() {
            if name.len() > MAX_PARAMETER_NAME_BYTES {
                errors.push(ValidationError::LimitExceeded {
                    path: format!("{path}.parameters[{index}].name"),
                    requested: name.len(),
                    maximum: MAX_PARAMETER_NAME_BYTES,
                });
                continue;
            }
            let valid = match (node.kind, name.as_str()) {
                (NodeKind::Gain, "gainDb") => value
                    .as_f64()
                    .is_some_and(|gain| gain.is_finite() && (-60.0..=24.0).contains(&gain)),
                (NodeKind::BassTreble, "bassDb" | "trebleDb") => value
                    .as_f64()
                    .is_some_and(|gain| gain.is_finite() && (-12.0..=12.0).contains(&gain)),
                (NodeKind::BassTreble, "bassFrequencyHz") => {
                    value.as_f64().is_some_and(|frequency| {
                        frequency.is_finite() && (80.0..=1_000.0).contains(&frequency)
                    })
                }
                (NodeKind::BassTreble, "trebleFrequencyHz") => {
                    value.as_f64().is_some_and(|frequency| {
                        frequency.is_finite() && (800.0..=12_000.0).contains(&frequency)
                    })
                }
                (NodeKind::Dehum, "frequencyHz") => value.as_f64().is_some_and(|frequency| {
                    frequency.is_finite() && (45.0..=65.0).contains(&frequency)
                }),
                (NodeKind::Dehum, "amountPercent") => value
                    .as_f64()
                    .is_some_and(|amount| amount.is_finite() && (0.0..=100.0).contains(&amount)),
                (NodeKind::Dehum, "harmonics") => value
                    .as_u64()
                    .is_some_and(|harmonics| (1..=8).contains(&harmonics)),
                (NodeKind::Denoise, "reductionPercent" | "floorPercent")
                | (NodeKind::SpeechDenoise, "strengthPercent") => value
                    .as_f64()
                    .is_some_and(|percent| percent.is_finite() && (0.0..=100.0).contains(&percent)),
                (NodeKind::Denoise, "learning") => value.is_boolean(),
                (NodeKind::TimeShift, "bufferSeconds") => value
                    .as_u64()
                    .is_some_and(|seconds| (10..=120).contains(&seconds)),
                (NodeKind::FirFilter, "mediaId") => {
                    valid_bounded_string(value, MAX_ENTITY_ID_BYTES)
                }
                (NodeKind::FirFilter, "fileName") => value.as_str().is_some_and(|name| {
                    !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
                }),
                (NodeKind::FirFilter, "wetPercent") => value
                    .as_f64()
                    .is_some_and(|percent| percent.is_finite() && (0.0..=100.0).contains(&percent)),
                (NodeKind::FirFilter, "gainDb") => value
                    .as_f64()
                    .is_some_and(|gain| gain.is_finite() && (-24.0..=12.0).contains(&gain)),
                (NodeKind::SpectralGate, "thresholdDb") => value
                    .as_f64()
                    .is_some_and(|db| db.is_finite() && (-20.0..=20.0).contains(&db)),
                (NodeKind::SpectralGate, "reductionDb") => value
                    .as_f64()
                    .is_some_and(|db| db.is_finite() && (0.0..=80.0).contains(&db)),
                (NodeKind::SpectralGate, "learning") => value.is_boolean(),
                // 64 bands, two hex digits each (see the DSP noise profile).
                (NodeKind::Denoise | NodeKind::SpectralGate, "noiseProfile") => {
                    value.as_str().is_some_and(|profile| {
                        profile.len() == 128 && profile.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                }
                (NodeKind::InputSwitch, "selected") => {
                    value.as_str().is_some_and(|side| matches!(side, "a" | "b"))
                }
                (NodeKind::OutputSwitch, "selected") => {
                    value.as_str().is_some_and(|side| matches!(side, "a" | "b"))
                }
                (NodeKind::InputSwitch, "fade") => value
                    .as_str()
                    .is_some_and(|fade| matches!(fade, "normal" | "slow")),
                // The trigger node; empty means none (the audio passes unchanged).
                // One-click recording settings of a Recorder node.
                (NodeKind::Recorder, "format") => value.as_str().is_some_and(|format| {
                    matches!(
                        format,
                        "wavPcm16" | "wavPcm24" | "wavFloat32" | "flac16" | "flac24" | "mp3"
                    )
                }),
                (NodeKind::Recorder, "autoRecord") => value.is_boolean(),
                (NodeKind::Recorder, "splitMinutes") => value
                    .as_f64()
                    .is_some_and(|minutes| minutes.is_finite() && (0.0..=240.0).contains(&minutes)),
                (NodeKind::Duck, "keyNodeId") => value.as_str().is_some_and(|key| {
                    key.len() <= MAX_ENTITY_ID_BYTES && !key.chars().any(char::is_control)
                }),
                // `level` follows keyNodeId; `siegeRound` follows the game phase (Stats.cc).
                (NodeKind::Duck, "trigger") => value
                    .as_str()
                    .is_some_and(|trigger| matches!(trigger, "level" | "siegeRound")),
                (NodeKind::Duck, "duckMenu" | "duckPrep" | "duckBetweenRounds" | "duckAction") => {
                    value.is_boolean()
                }
                (NodeKind::Duck, name) => {
                    let range = match name {
                        "thresholdDb" => Some(-80.0..=0.0),
                        "amountDb" => Some(0.0..=40.0),
                        "attackMs" => Some(1.0..=500.0),
                        "holdMs" => Some(0.0..=2_000.0),
                        "releaseMs" => Some(20.0..=5_000.0),
                        _ => None,
                    };
                    range.is_some_and(|range| {
                        value
                            .as_f64()
                            .is_some_and(|number| number.is_finite() && range.contains(&number))
                    })
                }
                (NodeKind::FunVoiceChanger, name) => {
                    voice_changer::valid_voice_parameter(name, value)
                }
                (NodeKind::Declick, "thresholdPercent") => {
                    value.as_f64().is_some_and(|threshold| {
                        threshold.is_finite() && (0.0..=100.0).contains(&threshold)
                    })
                }
                (NodeKind::Volume, "percent") => value
                    .as_f64()
                    .is_some_and(|percent| percent.is_finite() && (0.0..=200.0).contains(&percent)),
                // Per-input Mixer volume, keyed by the node feeding that input
                // (GRAPH-04). Keys for inputs that are no longer connected are
                // inert and ignored by compilation.
                (NodeKind::Mixer, name) if name.starts_with(MIXER_INPUT_VOLUME_PREFIX) => {
                    let upstream = &name[MIXER_INPUT_VOLUME_PREFIX.len()..];
                    !upstream.is_empty()
                        && upstream.len() <= MAX_ENTITY_ID_BYTES
                        && !upstream.chars().any(char::is_control)
                        && value.as_f64().is_some_and(|percent| {
                            percent.is_finite() && (0.0..=100.0).contains(&percent)
                        })
                }
                (NodeKind::Mute, "muted") => value.is_boolean(),
                (NodeKind::ParametricEq, "frequencyHz") => {
                    value.as_f64().is_some_and(|frequency| {
                        frequency.is_finite() && (20.0..=20_000.0).contains(&frequency)
                    })
                }
                (NodeKind::ParametricEq, "q") => value
                    .as_f64()
                    .is_some_and(|q| q.is_finite() && (0.1..=20.0).contains(&q)),
                (NodeKind::ParametricEq, "gainDb") => value
                    .as_f64()
                    .is_some_and(|gain| gain.is_finite() && (-24.0..=24.0).contains(&gain)),
                (NodeKind::ParametricEq, name) if name.starts_with("band") => {
                    valid_parametric_band_parameter(name, value)
                }
                (NodeKind::Compressor, "thresholdDb") => value.as_f64().is_some_and(|threshold| {
                    threshold.is_finite() && (-60.0..=0.0).contains(&threshold)
                }),
                (NodeKind::Compressor, "ratio") => value
                    .as_f64()
                    .is_some_and(|ratio| ratio.is_finite() && (1.0..=20.0).contains(&ratio)),
                (NodeKind::Compressor, "attackMs") => value
                    .as_f64()
                    .is_some_and(|attack| attack.is_finite() && (0.1..=200.0).contains(&attack)),
                (NodeKind::Compressor, "releaseMs") => value.as_f64().is_some_and(|release| {
                    release.is_finite() && (10.0..=2_000.0).contains(&release)
                }),
                (NodeKind::Compressor, "kneeDb") => value
                    .as_f64()
                    .is_some_and(|knee| knee.is_finite() && (0.0..=24.0).contains(&knee)),
                (NodeKind::Compressor, "makeupDb") => value
                    .as_f64()
                    .is_some_and(|makeup| makeup.is_finite() && (0.0..=24.0).contains(&makeup)),
                (NodeKind::Gate, "thresholdDb") => value.as_f64().is_some_and(|threshold| {
                    threshold.is_finite() && (-80.0..=0.0).contains(&threshold)
                }),
                (NodeKind::Gate, "rangeDb") => value
                    .as_f64()
                    .is_some_and(|range| range.is_finite() && (0.0..=80.0).contains(&range)),
                (NodeKind::Gate, "hysteresisDb") => value.as_f64().is_some_and(|hysteresis| {
                    hysteresis.is_finite() && (0.0..=12.0).contains(&hysteresis)
                }),
                (NodeKind::Gate, "ratio") => value
                    .as_f64()
                    .is_some_and(|ratio| ratio.is_finite() && (1.0..=20.0).contains(&ratio)),
                (NodeKind::Gate, "attackMs") => value
                    .as_f64()
                    .is_some_and(|attack| attack.is_finite() && (0.1..=100.0).contains(&attack)),
                (NodeKind::Gate, "holdMs") => value
                    .as_f64()
                    .is_some_and(|hold| hold.is_finite() && (0.0..=1_000.0).contains(&hold)),
                (NodeKind::Gate, "releaseMs") => value.as_f64().is_some_and(|release| {
                    release.is_finite() && (10.0..=2_000.0).contains(&release)
                }),
                (NodeKind::Limiter, "ceilingDb") => value
                    .as_f64()
                    .is_some_and(|ceiling| ceiling.is_finite() && (-12.0..=0.0).contains(&ceiling)),
                (NodeKind::Limiter, "lookaheadMs") => value.as_f64().is_some_and(|lookahead| {
                    lookahead.is_finite() && (0.0..=10.0).contains(&lookahead)
                }),
                (NodeKind::Limiter, "releaseMs") => value.as_f64().is_some_and(|release| {
                    release.is_finite() && (10.0..=1_000.0).contains(&release)
                }),
                (NodeKind::Delay, "delayMs") => value
                    .as_f64()
                    .is_some_and(|delay| delay.is_finite() && (0.0..=1_000.0).contains(&delay)),
                (NodeKind::GraphicEq, name)
                    if name
                        .strip_prefix("band")
                        .and_then(|suffix| suffix.strip_suffix("Db"))
                        .and_then(|index| index.parse::<usize>().ok())
                        .is_some_and(|index| index < 10) =>
                {
                    value
                        .as_f64()
                        .is_some_and(|gain| gain.is_finite() && (-18.0..=18.0).contains(&gain))
                }
                (NodeKind::Pitch, "semitones") => value
                    .as_f64()
                    .is_some_and(|shift| shift.is_finite() && (-12.0..=12.0).contains(&shift)),
                (NodeKind::Pitch, "cents") => value
                    .as_f64()
                    .is_some_and(|cents| cents.is_finite() && (-100.0..=100.0).contains(&cents)),
                (NodeKind::NetworkSend, "host") | (NodeKind::NetworkReceive, "sender") => {
                    value.as_str().is_some_and(valid_network_address)
                }
                (NodeKind::NetworkSend | NodeKind::NetworkReceive, "port") => value
                    .as_u64()
                    .is_some_and(|port| (1..=u64::from(u16::MAX)).contains(&port)),
                (NodeKind::NetworkSend | NodeKind::NetworkReceive, "pairingKey") => {
                    value.as_str().is_some_and(valid_network_pairing_key)
                }
                (NodeKind::NetworkReceive, "bufferMs") => value.as_f64().is_some_and(|buffer| {
                    buffer.is_finite()
                        && (MIN_NETWORK_BUFFER_MS..=MAX_NETWORK_BUFFER_MS).contains(&buffer)
                }),
                (NodeKind::TestSignal, "frequencyHz") => value.as_f64().is_some_and(|frequency| {
                    frequency.is_finite() && (20.0..=20_000.0).contains(&frequency)
                }),
                (NodeKind::TestSignal, "levelDb") => value
                    .as_f64()
                    .is_some_and(|level| level.is_finite() && (-60.0..=0.0).contains(&level)),
                (NodeKind::TestSignal, "durationMs") => value.as_f64().is_some_and(|duration| {
                    duration.is_finite() && (1.0..=600_000.0).contains(&duration)
                }),
                (NodeKind::AudioFile, "mediaId") => {
                    valid_bounded_string(value, MAX_ENTITY_ID_BYTES)
                }
                (NodeKind::AudioFile, "loop") => value.is_boolean(),
                (NodeKind::AudioFile, "fileName") => value.as_str().is_some_and(|name| {
                    !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control)
                }),
                (NodeKind::Soundboard, name) => valid_soundboard_parameter(name, value),
                (NodeKind::Plugin | NodeKind::Instrument, "path") => value
                    .as_str()
                    .is_some_and(|path| !path.is_empty() && path.len() <= MAX_PLUGIN_PATH_BYTES),
                (NodeKind::Plugin | NodeKind::Instrument, "format") => value
                    .as_str()
                    .is_some_and(|format| matches!(format, "vst2" | "vst3")),
                (NodeKind::Plugin | NodeKind::Instrument, "fingerprint") => {
                    value.as_str().is_some_and(|fingerprint| {
                        fingerprint.len() == MAX_PLUGIN_FINGERPRINT_BYTES
                            && fingerprint.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                }
                // Stored plugin state (an entity id), restored before the worker runs.
                (NodeKind::Plugin | NodeKind::Instrument, "stateId") => {
                    valid_bounded_string(value, MAX_ENTITY_ID_BYTES)
                }
                (NodeKind::Plugin | NodeKind::Instrument, "classId") => {
                    value.as_str().is_some_and(|class_id| {
                        !class_id.is_empty() && class_id.len() <= MAX_PLUGIN_CLASS_ID_BYTES
                    })
                }
                // Where an Instrument takes its notes from: "keyboard" (the
                // on-screen keyboard and the API only), "all" (every MIDI
                // input), or one MIDI input device by name.
                (NodeKind::Instrument, "midiInput") => value.as_str().is_some_and(|input| {
                    !input.is_empty()
                        && input.len() <= MAX_MIDI_INPUT_NAME_BYTES
                        && !input.chars().any(char::is_control)
                }),
                // 0 plays every MIDI channel; 1-16 plays one.
                (NodeKind::Instrument, "midiChannel") => value
                    .as_u64()
                    .is_some_and(|channel| (0..=16).contains(&channel)),
                // The user says this plugin is meant to leave audio unchanged,
                // so it is not silenced as unlicensed on a microphone path.
                (NodeKind::Plugin, "passThroughAllowed") => value.is_boolean(),
                (NodeKind::ApplicationCapture, "executable") => {
                    valid_bounded_string(value, MAX_APPLICATION_EXECUTABLE_BYTES)
                }
                (NodeKind::ApplicationCapture, "executablePath") => {
                    valid_bounded_string(value, MAX_APPLICATION_PATH_BYTES)
                }
                (NodeKind::ApplicationCapture, "processPolicy") => {
                    value.as_str().is_some_and(|policy| {
                        matches!(policy, "selectedInstance" | "allVerifiedInstances")
                    })
                }
                (NodeKind::ApplicationCapture, "processId") => valid_process_id(value),
                (NodeKind::ApplicationCapture, "creationTime100ns") => valid_creation_time(value),
                (NodeKind::EndpointLoopback, "endpointId") => {
                    valid_bounded_string(value, MAX_ENTITY_ID_BYTES)
                }
                // CAP-02: the exact Windows endpoint a device node binds to.
                (NodeKind::PhysicalInput | NodeKind::PhysicalOutput, "endpointId") => {
                    valid_bounded_string(value, MAX_ENTITY_ID_BYTES)
                }
                // Render a 5.1/7.1 capture endpoint to two ears for headphones
                // or, with crosstalk cancellation, for two speakers.
                (NodeKind::PhysicalInput, "spatialMode") => value
                    .as_str()
                    .is_some_and(|mode| matches!(mode, "off" | "headphones" | "speakers")),
                // CAP-03: send a stereo device as one mono signal to both
                // channels (both mixed, or one interface input only).
                (NodeKind::PhysicalInput, "channelMode") => value
                    .as_str()
                    .is_some_and(|mode| matches!(mode, "stereo" | "mono" | "left" | "right")),
                // Room blend around the virtual speakers (CAP-14).
                (NodeKind::PhysicalInput, "spatialRoomPercent") => value
                    .as_f64()
                    .is_some_and(|percent| percent.is_finite() && (0.0..=100.0).contains(&percent)),
                (NodeKind::EndpointLoopback, "defaultRole") => value.as_str().is_some_and(|role| {
                    matches!(role, "console" | "multimedia" | "communications")
                }),
                (NodeKind::VirtualRenderSource | NodeKind::VirtualCaptureSink, "busId") => {
                    value.as_str().is_some_and(|bus_id| {
                        !bus_id.is_empty() && bus_id.len() <= MAX_ENTITY_ID_BYTES
                    })
                }
                (NodeKind::Plugin | NodeKind::Instrument, name)
                    if name
                        .strip_prefix("pluginParameter:")
                        .and_then(|id| id.parse::<u32>().ok())
                        .is_some() =>
                {
                    value
                        .as_f64()
                        .is_some_and(|value| value.is_finite() && (0.0..=1.0).contains(&value))
                }
                _ => false,
            };
            if !valid {
                errors.push(ValidationError::InvalidParameter {
                    path: format!("{path}.parameters.{name}"),
                });
            }
        }
        if matches!(
            node.kind,
            NodeKind::VirtualRenderSource | NodeKind::VirtualCaptureSink
        ) {
            let valid_bus_id = node
                .parameters
                .get("busId")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|bus_id| !bus_id.is_empty() && bus_id.len() <= MAX_ENTITY_ID_BYTES);
            if !valid_bus_id {
                errors.push(ValidationError::InvalidParameter {
                    path: format!("{path}.parameters.busId"),
                });
            }
        }
        if node.kind == NodeKind::ApplicationCapture {
            let executable = node.parameters.get("executable");
            if !executable
                .is_some_and(|value| valid_bounded_string(value, MAX_APPLICATION_EXECUTABLE_BYTES))
            {
                errors.push(ValidationError::InvalidParameter {
                    path: format!("{path}.parameters.executable"),
                });
            }
            let policy = node.parameters.get("processPolicy");
            if !policy.is_some_and(|value| {
                value.as_str().is_some_and(|policy| {
                    matches!(policy, "selectedInstance" | "allVerifiedInstances")
                })
            }) {
                errors.push(ValidationError::InvalidParameter {
                    path: format!("{path}.parameters.processPolicy"),
                });
            }
            let selected = policy.and_then(serde_json::Value::as_str) == Some("selectedInstance");
            let has_process_id = node.parameters.contains_key("processId");
            let has_creation_time = node.parameters.contains_key("creationTime100ns");
            if (selected && (!has_process_id || !has_creation_time))
                || (!selected && (has_process_id || has_creation_time))
            {
                for (name, present) in [
                    ("processId", has_process_id),
                    ("creationTime100ns", has_creation_time),
                ] {
                    if selected != present {
                        errors.push(ValidationError::InvalidParameter {
                            path: format!("{path}.parameters.{name}"),
                        });
                    }
                }
            }
        }
        if node.kind == NodeKind::EndpointLoopback {
            let has_endpoint = node.parameters.contains_key("endpointId");
            let has_default = node.parameters.contains_key("defaultRole");
            if has_endpoint == has_default {
                errors.push(ValidationError::InvalidParameter {
                    path: format!("{path}.parameters.endpointId"),
                });
                errors.push(ValidationError::InvalidParameter {
                    path: format!("{path}.parameters.defaultRole"),
                });
            }
        }
    }
    let mut edge_keys = HashSet::new();
    let mut edge_ids = HashSet::new();
    let mut input_counts = HashMap::<(EntityId, String), usize>::new();
    let mut adjacency = HashMap::<EntityId, Vec<EntityId>>::new();
    for (index, edge) in session.edges.iter().enumerate() {
        let path = format!("edges[{index}]");
        validate_entity_id(&edge.id, format!("{path}.id"), &mut errors);
        if !edge_ids.insert(edge.id.clone()) {
            errors.push(ValidationError::DuplicateId {
                path: format!("{path}.id"),
                id: edge.id.as_str().into(),
            });
        }
        validate_entity_id(&edge.source_node, format!("{path}.sourceNode"), &mut errors);
        validate_entity_id(
            &edge.destination_node,
            format!("{path}.destinationNode"),
            &mut errors,
        );
        if edge.matrix.len() > MAX_CHANNEL_MATRIX_COEFFICIENTS {
            errors.push(ValidationError::LimitExceeded {
                path: format!("{path}.matrix"),
                requested: edge.matrix.len(),
                maximum: MAX_CHANNEL_MATRIX_COEFFICIENTS,
            });
            continue;
        }
        let source_port_valid = edge.source_port.len() <= MAX_PORT_NAME_BYTES;
        if !source_port_valid {
            errors.push(ValidationError::LimitExceeded {
                path: format!("{path}.sourcePort"),
                requested: edge.source_port.len(),
                maximum: MAX_PORT_NAME_BYTES,
            });
        }
        let destination_port_valid = edge.destination_port.len() <= MAX_PORT_NAME_BYTES;
        if !destination_port_valid {
            errors.push(ValidationError::LimitExceeded {
                path: format!("{path}.destinationPort"),
                requested: edge.destination_port.len(),
                maximum: MAX_PORT_NAME_BYTES,
            });
        }
        if !source_port_valid || !destination_port_valid {
            continue;
        }
        let source = nodes.get(&edge.source_node);
        let destination = nodes.get(&edge.destination_node);
        let (Some(source), Some(destination)) = (source, destination) else {
            if source.is_none() {
                errors.push(ValidationError::MissingNode {
                    path: format!("{path}.sourceNode"),
                    id: edge.source_node.as_str().into(),
                });
            }
            if destination.is_none() {
                errors.push(ValidationError::MissingNode {
                    path: format!("{path}.destinationNode"),
                    id: edge.destination_node.as_str().into(),
                });
            }
            continue;
        };
        let source_port = source.ports.iter().find(|p| p.name == edge.source_port);
        let destination_port = destination
            .ports
            .iter()
            .find(|p| p.name == edge.destination_port);
        if source_port.is_none() {
            errors.push(ValidationError::MissingPort {
                path: format!("{path}.sourcePort"),
                node: edge.source_node.as_str().into(),
                port: edge.source_port.clone(),
            });
        }
        if destination_port.is_none() {
            errors.push(ValidationError::MissingPort {
                path: format!("{path}.destinationPort"),
                node: edge.destination_node.as_str().into(),
                port: edge.destination_port.clone(),
            });
        }
        if let (Some(source_port), Some(destination_port)) = (source_port, destination_port) {
            if source_port.direction != PortDirection::Output
                || destination_port.direction != PortDirection::Input
            {
                errors.push(ValidationError::WrongDirection { path: path.clone() });
            }
            let expected = destination_port.channels as usize * source_port.channels as usize;
            if edge.matrix.len() != expected
                || edge
                    .matrix
                    .iter()
                    .any(|value| !value.is_finite() || !(-2.0..=2.0).contains(value))
            {
                errors.push(ValidationError::InvalidMatrix {
                    path: format!("{path}.matrix"),
                });
            }
        }
        let key = (
            edge.source_node.clone(),
            edge.source_port.clone(),
            edge.destination_node.clone(),
            edge.destination_port.clone(),
        );
        if !edge_keys.insert(key) {
            errors.push(ValidationError::DuplicateEdge { path: path.clone() });
        }
        let input_key = (edge.destination_node.clone(), edge.destination_port.clone());
        let count = input_counts.entry(input_key).or_default();
        *count += 1;
        if *count > 1 && destination.kind != NodeKind::Mixer {
            errors.push(ValidationError::MultipleInputEdges { path });
        }
        adjacency
            .entry(edge.source_node.clone())
            .or_default()
            .push(edge.destination_node.clone());
    }
    if has_cycle(&adjacency) {
        errors.push(ValidationError::Cycle {
            path: "edges".into(),
        });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Validate the known topology spanning all sessions and managed virtual
/// buses. External application selections and acoustic feedback are
/// intentionally outside this proof boundary and must remain explicitly
/// described as unknown risk by higher layers.
pub fn validate_global_graph(
    sessions: &[Session],
    virtual_bus_routes: &[VirtualBusRoute],
) -> Result<(), Vec<ValidationError>> {
    let mut errors = Vec::new();
    let mut session_ids = HashSet::new();
    let total_nodes = sessions.iter().map(|session| session.nodes.len()).sum();
    let total_edges = sessions.iter().map(|session| session.edges.len()).sum();
    if total_nodes > MAX_NODES_GLOBAL {
        errors.push(ValidationError::LimitExceeded {
            path: "global.nodes".into(),
            requested: total_nodes,
            maximum: MAX_NODES_GLOBAL,
        });
    }
    if total_edges > MAX_EDGES_GLOBAL {
        errors.push(ValidationError::LimitExceeded {
            path: "global.edges".into(),
            requested: total_edges,
            maximum: MAX_EDGES_GLOBAL,
        });
    }
    for (index, session) in sessions.iter().enumerate() {
        if !session_ids.insert(session.id.clone()) {
            errors.push(ValidationError::DuplicateId {
                path: format!("sessions[{index}].id"),
                id: session.id.as_str().into(),
            });
        }
        if let Err(session_errors) = validate_session(session) {
            errors.extend(session_errors);
        }
    }

    let mut adjacency = HashMap::<EntityId, Vec<EntityId>>::new();
    for session_id in &session_ids {
        adjacency.entry(session_id.clone()).or_default();
    }
    let mut writers = HashMap::<EntityId, EntityId>::new();
    let mut routes = HashSet::new();
    for (index, route) in virtual_bus_routes.iter().enumerate() {
        let path = format!("virtualBusRoutes[{index}]");
        validate_entity_id(&route.bus_id, format!("{path}.busId"), &mut errors);
        validate_entity_id(
            &route.producer_session_id,
            format!("{path}.producerSessionId"),
            &mut errors,
        );
        validate_entity_id(
            &route.consumer_session_id,
            format!("{path}.consumerSessionId"),
            &mut errors,
        );
        if !session_ids.contains(&route.producer_session_id) {
            errors.push(ValidationError::MissingSession {
                path: format!("{path}.producerSessionId"),
                id: route.producer_session_id.as_str().into(),
            });
        }
        if !session_ids.contains(&route.consumer_session_id) {
            errors.push(ValidationError::MissingSession {
                path: format!("{path}.consumerSessionId"),
                id: route.consumer_session_id.as_str().into(),
            });
        }
        if !routes.insert(route.clone()) {
            errors.push(ValidationError::DuplicateVirtualBusRoute { path: path.clone() });
        }
        let previous = writers.insert(route.bus_id.clone(), route.producer_session_id.clone());
        if let Some(previous) = previous {
            if previous != route.producer_session_id {
                errors.push(ValidationError::DuplicateVirtualBusWriter {
                    path: format!("{path}.producerSessionId"),
                    bus_id: route.bus_id.as_str().into(),
                });
            }
        }
        adjacency
            .entry(route.producer_session_id.clone())
            .or_default()
            .push(route.consumer_session_id.clone());
    }
    if has_cycle(&adjacency) {
        errors.push(ValidationError::Cycle {
            path: "virtualBusRoutes".into(),
        });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutePath {
    pub nodes: Vec<EntityId>,
    pub edges: Vec<EntityId>,
    pub channel_maps: Vec<Vec<f32>>,
    pub latency_samples: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteInspection {
    pub destination_node: EntityId,
    pub reachable: bool,
    pub paths: Vec<RoutePath>,
    pub complete: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StateEvent {
    pub sequence: u64,
    pub backend_epoch: u64,
    pub resource_revision: u64,
    pub operation_id: Option<String>,
    pub category: String,
    pub session_id: Option<EntityId>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EventReplayError {
    InvalidLimit,
    ResyncRequired,
}

/// Bounded state-event history for reconnecting clients. Meter data is not
/// stored here; callers append only durable/control state transitions.
#[derive(Clone, Debug)]
pub struct EventLog {
    backend_epoch: u64,
    next_sequence: u64,
    events: VecDeque<RetainedEvent>,
}

#[derive(Clone, Debug)]
struct RetainedEvent {
    event: StateEvent,
    retained_at: Instant,
}

impl EventLog {
    pub fn new(backend_epoch: u64) -> Self {
        Self {
            backend_epoch,
            next_sequence: 1,
            events: VecDeque::new(),
        }
    }

    pub fn backend_epoch(&self) -> u64 {
        self.backend_epoch
    }

    pub fn latest_sequence(&self) -> u64 {
        self.next_sequence.saturating_sub(1)
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn append(
        &mut self,
        resource_revision: u64,
        operation_id: Option<String>,
        category: impl Into<String>,
        session_id: Option<EntityId>,
    ) -> u64 {
        self.append_at(
            resource_revision,
            operation_id,
            category,
            session_id,
            Instant::now(),
        )
    }

    fn append_at(
        &mut self,
        resource_revision: u64,
        operation_id: Option<String>,
        category: impl Into<String>,
        session_id: Option<EntityId>,
        retained_at: Instant,
    ) -> u64 {
        let category = category.into();
        if category == "meter"
            || category.starts_with("meter.")
            || category.len() > MAX_EVENT_CATEGORY_BYTES
            || operation_id
                .as_ref()
                .is_some_and(|value| value.len() > MAX_EVENT_OPERATION_ID_BYTES)
            || session_id
                .as_ref()
                .is_some_and(|value| value.as_str().len() > MAX_ENTITY_ID_BYTES)
        {
            return self.latest_sequence();
        }
        self.prune_expired(retained_at);
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.events.push_back(RetainedEvent {
            event: StateEvent {
                sequence,
                backend_epoch: self.backend_epoch,
                resource_revision,
                operation_id,
                category,
                session_id,
            },
            retained_at,
        });
        while self.events.len() > MAX_RETAINED_EVENTS {
            self.events.pop_front();
        }
        sequence
    }

    fn prune_expired(&mut self, now: Instant) {
        while self
            .events
            .front()
            .map(|event| now.saturating_duration_since(event.retained_at) >= EVENT_RETENTION)
            .unwrap_or(false)
        {
            self.events.pop_front();
        }
    }

    pub fn since(
        &mut self,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<StateEvent>, EventReplayError> {
        self.since_page(after_sequence, limit)
            .map(|(events, _)| events)
    }

    /// Replay one bounded page and return the sequence cursor for the events
    /// inspected by this call. When the page is full, the cursor is the last
    /// inspected event rather than the current log tail, so a caller can
    /// continue without skipping events that remain in the retained log.
    pub fn since_page(
        &mut self,
        after_sequence: u64,
        limit: usize,
    ) -> Result<(Vec<StateEvent>, u64), EventReplayError> {
        if !(1..=500).contains(&limit) {
            return Err(EventReplayError::InvalidLimit);
        }
        self.prune_expired(Instant::now());
        if let Some(first) = self.events.front() {
            if after_sequence.saturating_add(1) < first.event.sequence {
                return Err(EventReplayError::ResyncRequired);
            }
        }
        let events = self
            .events
            .iter()
            .filter(|event| event.event.sequence > after_sequence)
            .take(limit)
            .map(|event| event.event.clone())
            .collect::<Vec<_>>();
        let next_sequence = if events.len() == limit {
            events
                .last()
                .map(|event| event.sequence)
                .unwrap_or(after_sequence)
        } else {
            self.latest_sequence()
        };
        Ok((events, next_sequence))
    }
}

/// Inspect desired upstream provenance for one destination without opening or
/// activating any runtime resource. Disabled edges are excluded, while
/// disabled nodes remain visible in the returned desired path.
pub fn inspect_routes(
    session: &Session,
    destination_node: &EntityId,
) -> Result<RouteInspection, Vec<ValidationError>> {
    validate_session(session)?;
    if !session
        .nodes
        .iter()
        .any(|node| node.id == *destination_node)
    {
        return Err(vec![ValidationError::MissingNode {
            path: "destinationNode".into(),
            id: destination_node.as_str().into(),
        }]);
    }
    let mut incoming = HashMap::<EntityId, Vec<&Edge>>::new();
    let nodes_by_id = session
        .nodes
        .iter()
        .map(|node| (node.id.clone(), node))
        .collect::<HashMap<_, _>>();
    for edge in session.edges.iter().filter(|edge| edge.enabled) {
        incoming
            .entry(edge.destination_node.clone())
            .or_default()
            .push(edge);
    }
    // The recursive traversal keeps graph indexes and mutable path state
    // explicit; the truncation flag is deliberately separate so reaching the
    // response ceiling cannot be mistaken for a complete traversal.
    #[allow(clippy::too_many_arguments)]
    fn walk(
        node: &EntityId,
        incoming: &HashMap<EntityId, Vec<&Edge>>,
        nodes: &mut Vec<EntityId>,
        edges: &mut Vec<EntityId>,
        channel_maps: &mut Vec<Vec<f32>>,
        paths: &mut Vec<RoutePath>,
        truncated: &mut bool,
        nodes_by_id: &HashMap<EntityId, &Node>,
    ) {
        if *truncated {
            return;
        }
        let Some(parents) = incoming.get(node) else {
            let path_nodes = nodes.iter().rev().cloned().collect::<Vec<_>>();
            let latency_samples = path_nodes
                .iter()
                .filter_map(|node_id| nodes_by_id.get(node_id))
                .map(|node| node_latency_samples(node))
                .fold(0_u32, u32::saturating_add);
            paths.push(RoutePath {
                nodes: path_nodes,
                edges: edges.iter().rev().cloned().collect(),
                channel_maps: channel_maps.iter().rev().cloned().collect(),
                latency_samples,
            });
            if paths.len() > MAX_ROUTE_PATHS {
                *truncated = true;
            }
            return;
        };
        for edge in parents {
            nodes.push(edge.source_node.clone());
            edges.push(edge.id.clone());
            channel_maps.push(edge.matrix.clone());
            walk(
                &edge.source_node,
                incoming,
                nodes,
                edges,
                channel_maps,
                paths,
                truncated,
                nodes_by_id,
            );
            nodes.pop();
            edges.pop();
            channel_maps.pop();
        }
    }
    let mut nodes = vec![destination_node.clone()];
    let mut edges = Vec::new();
    let mut channel_maps = Vec::new();
    let mut paths = Vec::new();
    let mut truncated = false;
    walk(
        destination_node,
        &incoming,
        &mut nodes,
        &mut edges,
        &mut channel_maps,
        &mut paths,
        &mut truncated,
        &nodes_by_id,
    );
    if truncated {
        paths.truncate(MAX_ROUTE_PATHS);
    }
    Ok(RouteInspection {
        destination_node: destination_node.clone(),
        reachable: paths.iter().any(|path| path.nodes.len() > 1),
        paths,
        complete: !truncated,
    })
}

fn has_cycle(adjacency: &HashMap<EntityId, Vec<EntityId>>) -> bool {
    fn visit(
        node: &EntityId,
        graph: &HashMap<EntityId, Vec<EntityId>>,
        visiting: &mut HashSet<EntityId>,
        visited: &mut HashSet<EntityId>,
    ) -> bool {
        if visiting.contains(node) {
            return true;
        }
        if !visited.insert(node.clone()) {
            return false;
        }
        visiting.insert(node.clone());
        let cycle = graph
            .get(node)
            .into_iter()
            .flatten()
            .any(|child| visit(child, graph, visiting, visited));
        visiting.remove(node);
        cycle
    }
    let mut visiting = HashSet::new();
    let mut visited = HashSet::new();
    adjacency
        .keys()
        .any(|node| visit(node, adjacency, &mut visiting, &mut visited))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RuntimeState {
    #[default]
    Stopped,
    Preparing,
    Running,
    Failed,
}

#[derive(Debug, Eq, PartialEq)]
pub enum RuntimeError {
    InvalidGraph(Vec<ValidationError>),
    NotPrepared,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoverySession {
    pub id: EntityId,
    pub was_running: bool,
    pub recording: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryMode {
    RestoreEligible,
    SafeMode,
}

/// The supervisor-facing result of one crash-recovery evaluation. The mode
/// and session list are computed from the same bounded snapshot so callers do
/// not accidentally restore routes after observing a separate safe-mode read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryDecision {
    pub mode: RecoveryMode,
    pub session_ids: Vec<EntityId>,
}

/// Bounded, deterministic crash-loop policy for a future process supervisor.
/// Timestamps are supplied by the supervisor so policy tests do not depend on
/// wall-clock behavior. Recording sessions are never eligible for automatic
/// restart, and the tracker does not itself start audio or mutate storage.
#[derive(Clone, Debug, Default)]
pub struct CrashRecoveryTracker {
    crash_times: VecDeque<u64>,
    safe_mode: bool,
}

impl CrashRecoveryTracker {
    pub fn record_crash(&mut self, timestamp_seconds: u64) -> RecoveryMode {
        self.prune(timestamp_seconds);
        self.crash_times.push_back(timestamp_seconds);
        while self.crash_times.len() > RECOVERY_SAFE_MODE_CRASHES {
            self.crash_times.pop_front();
        }
        if self.crash_times.len() >= RECOVERY_SAFE_MODE_CRASHES {
            self.safe_mode = true;
        }
        self.mode()
    }

    pub fn mode(&self) -> RecoveryMode {
        if self.safe_mode {
            RecoveryMode::SafeMode
        } else {
            RecoveryMode::RestoreEligible
        }
    }

    pub fn eligible_sessions(
        &mut self,
        timestamp_seconds: u64,
        sessions: &[RecoverySession],
    ) -> Vec<EntityId> {
        self.decide_recovery(timestamp_seconds, sessions)
            .session_ids
    }

    /// Evaluate safe-mode and automatic-restore policy as one decision.
    /// Recording sessions are never returned for automatic restart.
    pub fn decide_recovery(
        &mut self,
        timestamp_seconds: u64,
        sessions: &[RecoverySession],
    ) -> RecoveryDecision {
        self.prune(timestamp_seconds);
        let mode = self.mode();
        let session_ids = if mode == RecoveryMode::SafeMode || self.crash_times.is_empty() {
            Vec::new()
        } else {
            sessions
                .iter()
                .filter(|session| session.was_running && !session.recording)
                .map(|session| session.id.clone())
                .collect()
        };
        RecoveryDecision { mode, session_ids }
    }

    pub fn clear_after_stable_run(&mut self) {
        self.crash_times.clear();
        self.safe_mode = false;
    }

    pub fn crash_count(&mut self, timestamp_seconds: u64) -> usize {
        self.prune(timestamp_seconds);
        self.crash_times.len()
    }

    fn prune(&mut self, timestamp_seconds: u64) {
        self.crash_times.retain(|crash| {
            timestamp_seconds < *crash
                || timestamp_seconds.saturating_sub(*crash) <= RECOVERY_CRASH_WINDOW_SECONDS
        });
    }
}

/// Deterministic control-plane runtime used by M01 tests. It never opens an
/// endpoint and has no audio callback; M02 owns the real adapter.
#[derive(Debug, Default)]
pub struct FakeRuntime {
    state: RuntimeState,
    generation: u64,
    prepared_revision: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoreError {
    SessionNotFound,
    PlanNotFound,
    PlanExpired,
    PlanLimitReached,
    InvalidGraph(Vec<ValidationError>),
    RevisionConflict { expected: u64, actual: u64 },
    EmptyIdempotencyKey,
    IdempotencyKeyTooLong,
    NoUndoAvailable,
    IdempotencyConflict,
}

/// Plain sentences for API, script and assistant callers. The machine code
/// (`notFound`, `revisionConflict`, ...) travels separately in `error.data`.
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionNotFound => write!(f, "No saved session has that ID; list the sessions to find it."),
            Self::PlanNotFound => write!(f, "That plan does not exist or was already used; create a new plan."),
            Self::PlanExpired => write!(f, "That plan expired; create a new plan from the current session revision."),
            Self::PlanLimitReached => write!(f, "Too many plans are waiting; wait for one to expire, then plan again."),
            Self::InvalidGraph(errors) => {
                // The first few problems, so one bad candidate cannot flood
                // a script's log or an assistant's context.
                const SHOWN: usize = 5;
                write!(f, "The route is not valid: ")?;
                for (index, error) in errors.iter().take(SHOWN).enumerate() {
                    if index > 0 {
                        write!(f, "; ")?;
                    }
                    write!(f, "{error}")?;
                }
                if errors.len() > SHOWN {
                    write!(f, "; and {} more", errors.len() - SHOWN)?;
                }
                Ok(())
            }
            Self::RevisionConflict { expected, actual } => write!(
                f,
                "The session changed: the change was based on revision {expected}, but the session is now at revision {actual}. Read it again and redo the change."
            ),
            Self::EmptyIdempotencyKey => write!(f, "The idempotency key must not be empty."),
            Self::IdempotencyKeyTooLong => write!(f, "The idempotency key is too long."),
            Self::NoUndoAvailable => write!(f, "There is no earlier saved change to undo."),
            Self::IdempotencyConflict => write!(
                f,
                "This idempotency key was already used for a different request; use a new key for a new request."
            ),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitResult {
    pub session_id: EntityId,
    pub revision: u64,
    pub idempotent_replay: bool,
}

#[derive(Clone, Debug)]
struct GraphPlan {
    session_id: EntityId,
    base_revision: u64,
    candidate: Session,
    expires_at: std::time::Instant,
    /// Creation order, oldest first, to pick the plan to drop at the cap.
    sequence: u64,
}

/// In-memory revision store used to prove M01 transaction semantics before
/// SQLite and the named-pipe control process are introduced.
#[derive(Clone, Debug, Default)]
pub struct GraphStore {
    sessions: HashMap<EntityId, Session>,
    history: HashMap<EntityId, Vec<Session>>,
    plans: HashMap<EntityId, GraphPlan>,
    committed_keys: HashMap<String, (CommitResult, EntityId)>,
    committed_key_order: VecDeque<String>,
    next_plan: u64,
    /// Creation order of the pending plans (see `make_room_for_plan`).
    plan_sequence: u64,
}

impl GraphStore {
    /// Advance the generated plan-ID counter past identifiers restored from
    /// durable storage. Callers must supply only a validated numeric suffix.
    pub fn advance_plan_counter(&mut self, counter: u64) {
        self.next_plan = self.next_plan.max(counter);
    }

    pub fn remove_session(&mut self, id: &EntityId) -> Result<Session, StoreError> {
        let session = self
            .sessions
            .remove(id)
            .ok_or(StoreError::SessionNotFound)?;
        self.history.remove(id);
        self.plans.retain(|_, plan| plan.session_id != *id);
        self.committed_keys
            .retain(|_, (result, _)| result.session_id != *id);
        self.committed_key_order
            .retain(|key| self.committed_keys.contains_key(key));
        Ok(session)
    }

    pub fn insert_session(&mut self, session: Session) -> Result<(), StoreError> {
        validate_session(&session).map_err(StoreError::InvalidGraph)?;
        if !self.sessions.contains_key(&session.id) && self.sessions.len() >= MAX_SESSIONS_GLOBAL {
            return Err(StoreError::InvalidGraph(vec![
                ValidationError::LimitExceeded {
                    path: "global.sessions".into(),
                    requested: self.sessions.len() + 1,
                    maximum: MAX_SESSIONS_GLOBAL,
                },
            ]));
        }
        let (nodes, edges) = self
            .sessions
            .values()
            .filter(|existing| existing.id != session.id)
            .fold((0usize, 0usize), |(nodes, edges), existing| {
                (nodes + existing.nodes.len(), edges + existing.edges.len())
            });
        if nodes + session.nodes.len() > MAX_NODES_GLOBAL {
            return Err(StoreError::InvalidGraph(vec![
                ValidationError::LimitExceeded {
                    path: "global.nodes".into(),
                    requested: nodes + session.nodes.len(),
                    maximum: MAX_NODES_GLOBAL,
                },
            ]));
        }
        if edges + session.edges.len() > MAX_EDGES_GLOBAL {
            return Err(StoreError::InvalidGraph(vec![
                ValidationError::LimitExceeded {
                    path: "global.edges".into(),
                    requested: edges + session.edges.len(),
                    maximum: MAX_EDGES_GLOBAL,
                },
            ]));
        }
        self.history
            .entry(session.id.clone())
            .or_default()
            .push(session.clone());
        if let Some(entries) = self.history.get_mut(&session.id) {
            if entries.len() > MAX_GRAPH_HISTORY_ENTRIES {
                entries.remove(0);
            }
        }
        self.sessions.insert(session.id.clone(), session);
        Ok(())
    }

    pub fn session(&self, id: &EntityId) -> Option<&Session> {
        self.sessions.get(id)
    }

    pub fn sessions(&self, limit: usize) -> Vec<Session> {
        self.sessions_after(None, limit)
    }

    pub fn sessions_after(&self, cursor: Option<&str>, limit: usize) -> Vec<Session> {
        let mut sessions = self.sessions.values().cloned().collect::<Vec<_>>();
        sessions.sort_by(|left, right| left.id.as_str().cmp(right.id.as_str()));
        if let Some(cursor) = cursor {
            sessions.retain(|session| session.id.as_str() > cursor);
        }
        sessions.truncate(limit.min(500));
        sessions
    }

    /// Validate the currently stored sessions together with known virtual-bus
    /// boundaries before a cross-session route is activated.
    pub fn validate_global_graph(
        &self,
        virtual_bus_routes: &[VirtualBusRoute],
    ) -> Result<(), Vec<ValidationError>> {
        let sessions = self.sessions.values().cloned().collect::<Vec<_>>();
        validate_global_graph(&sessions, virtual_bus_routes)
    }

    pub fn history(&self, id: &EntityId, limit: usize) -> Vec<Session> {
        self.history_before(id, None, limit)
    }

    pub fn history_before(
        &self,
        id: &EntityId,
        before_revision: Option<u64>,
        limit: usize,
    ) -> Vec<Session> {
        self.history
            .get(id)
            .into_iter()
            .flatten()
            .rev()
            .filter(|session| {
                before_revision
                    .map(|revision| session.revision < revision)
                    .unwrap_or(true)
            })
            .take(limit.min(MAX_GRAPH_HISTORY_ENTRIES))
            .cloned()
            .collect()
    }

    pub fn restore_history(&mut self, entries: Vec<Session>) -> Result<(), StoreError> {
        let checkpoint = self.clone();
        for session in entries.into_iter().rev() {
            validate_session(&session).map_err(StoreError::InvalidGraph)?;
            let history = self.history.entry(session.id.clone()).or_default();
            if history
                .iter()
                .all(|existing| existing.revision != session.revision)
            {
                history.push(session.clone());
                if history.len() > MAX_GRAPH_HISTORY_ENTRIES {
                    history.remove(0);
                }
            }
            let replace = self
                .sessions
                .get(&session.id)
                .map(|current| current.revision <= session.revision)
                .unwrap_or(true);
            if replace {
                self.sessions.insert(session.id.clone(), session);
            }
        }
        let (nodes, edges) = self
            .sessions
            .values()
            .fold((0usize, 0usize), |(nodes, edges), session| {
                (nodes + session.nodes.len(), edges + session.edges.len())
            });
        if nodes > MAX_NODES_GLOBAL {
            *self = checkpoint;
            return Err(StoreError::InvalidGraph(vec![
                ValidationError::LimitExceeded {
                    path: "global.nodes".into(),
                    requested: nodes,
                    maximum: MAX_NODES_GLOBAL,
                },
            ]));
        }
        if edges > MAX_EDGES_GLOBAL {
            *self = checkpoint;
            return Err(StoreError::InvalidGraph(vec![
                ValidationError::LimitExceeded {
                    path: "global.edges".into(),
                    requested: edges,
                    maximum: MAX_EDGES_GLOBAL,
                },
            ]));
        }
        Ok(())
    }

    pub fn undo_plan(
        &mut self,
        session_id: &EntityId,
        base_revision: u64,
    ) -> Result<EntityId, StoreError> {
        let candidate = self
            .history
            .get(session_id)
            .and_then(|entries| entries.iter().rev().nth(1))
            .cloned()
            .ok_or(StoreError::NoUndoAvailable)?;
        self.plan_graph(session_id, base_revision, candidate)
    }

    /// A creation order for plans: plan IDs are text and restored plans keep
    /// their stored IDs, so neither orders them reliably.
    fn next_plan_sequence(&mut self) -> u64 {
        self.plan_sequence = self.plan_sequence.wrapping_add(1);
        self.plan_sequence
    }

    /// Drop expired plans; if the cap is still reached, drop the plans whose
    /// session has moved past their base revision, then the oldest plans,
    /// until one more fits. The cap is shared by every session and client,
    /// and a plan that is only previewed is never committed, so refusing the
    /// newest plan let one script that previews in a loop block every save
    /// for the plan lifetime (PLAN-1). A stale plan can only fail with
    /// `RevisionConflict`, so it goes first; it stays until then so that a
    /// late commit still gets that "plan again" answer. After that the oldest
    /// plan is the one least likely to be committed.
    fn make_room_for_plan(&mut self) {
        let now = std::time::Instant::now();
        self.plans.retain(|_, plan| plan.expires_at > now);
        if self.plans.len() >= MAX_PENDING_GRAPH_PLANS {
            let sessions = &self.sessions;
            self.plans.retain(|_, plan| {
                sessions
                    .get(&plan.session_id)
                    .is_some_and(|session| session.revision == plan.base_revision)
            });
        }
        while self.plans.len() >= MAX_PENDING_GRAPH_PLANS {
            let oldest = self
                .plans
                .iter()
                .min_by_key(|(_, plan)| plan.sequence)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => {
                    self.plans.remove(&id);
                }
                None => break,
            }
        }
    }

    pub fn plan_graph(
        &mut self,
        session_id: &EntityId,
        base_revision: u64,
        candidate: Session,
    ) -> Result<EntityId, StoreError> {
        self.plan_graph_with_ttl(session_id, base_revision, candidate, GRAPH_PLAN_TTL)
    }

    pub fn plan_graph_with_ttl(
        &mut self,
        session_id: &EntityId,
        base_revision: u64,
        candidate: Session,
        ttl: std::time::Duration,
    ) -> Result<EntityId, StoreError> {
        let current = self
            .sessions
            .get(session_id)
            .ok_or(StoreError::SessionNotFound)?;
        if current.revision != base_revision {
            return Err(StoreError::RevisionConflict {
                expected: base_revision,
                actual: current.revision,
            });
        }
        if candidate.id != *session_id {
            return Err(StoreError::SessionNotFound);
        }
        validate_session(&candidate).map_err(StoreError::InvalidGraph)?;
        if self.next_plan == u64::MAX {
            return Err(StoreError::PlanLimitReached);
        }
        self.make_room_for_plan();
        self.next_plan += 1;
        let plan_id = EntityId::new(format!("plan-{}", self.next_plan));
        let sequence = self.next_plan_sequence();
        self.plans.insert(
            plan_id.clone(),
            GraphPlan {
                session_id: session_id.clone(),
                base_revision,
                candidate,
                expires_at: std::time::Instant::now() + ttl,
                sequence,
            },
        );
        Ok(plan_id)
    }

    /// Restore a plan retained by a durable control plane after a restart.
    /// The caller supplies the remaining lifetime; validation is repeated so
    /// persisted plans cannot bypass current session/revision checks.
    pub fn restore_plan_with_ttl(
        &mut self,
        plan_id: EntityId,
        session_id: &EntityId,
        base_revision: u64,
        candidate: Session,
        ttl: std::time::Duration,
    ) -> Result<(), StoreError> {
        let current = self
            .sessions
            .get(session_id)
            .ok_or(StoreError::SessionNotFound)?;
        if current.revision != base_revision {
            return Err(StoreError::RevisionConflict {
                expected: base_revision,
                actual: current.revision,
            });
        }
        if candidate.id != *session_id {
            return Err(StoreError::SessionNotFound);
        }
        validate_session(&candidate).map_err(StoreError::InvalidGraph)?;
        if !self.plans.contains_key(&plan_id) {
            self.make_room_for_plan();
        }
        let sequence = self.next_plan_sequence();
        self.plans.insert(
            plan_id,
            GraphPlan {
                session_id: session_id.clone(),
                base_revision,
                candidate,
                expires_at: std::time::Instant::now() + ttl,
                sequence,
            },
        );
        Ok(())
    }

    /// Inspect the exact validated candidate for warning review before commit.
    pub fn plan_candidate(&self, id: &EntityId) -> Option<&Session> {
        self.plans.get(id).map(|plan| &plan.candidate)
    }

    pub fn commit_graph(
        &mut self,
        plan_id: &EntityId,
        base_revision: u64,
        idempotency_key: &str,
    ) -> Result<CommitResult, StoreError> {
        if idempotency_key.is_empty() {
            return Err(StoreError::EmptyIdempotencyKey);
        }
        if idempotency_key.len() > MAX_ENTITY_ID_BYTES {
            return Err(StoreError::IdempotencyKeyTooLong);
        }
        if let Some((result, committed_plan_id)) = self.committed_keys.get(idempotency_key) {
            if committed_plan_id.as_str() != plan_id.as_str() {
                return Err(StoreError::IdempotencyConflict);
            }
            let mut replay = result.clone();
            replay.idempotent_replay = true;
            return Ok(replay);
        }
        let expires_at = self
            .plans
            .get(plan_id)
            .ok_or(StoreError::PlanNotFound)?
            .expires_at;
        if expires_at <= std::time::Instant::now() {
            return Err(StoreError::PlanExpired);
        }
        let plan = self.plans.remove(plan_id).ok_or(StoreError::PlanNotFound)?;
        let current = self
            .sessions
            .get(&plan.session_id)
            .ok_or(StoreError::SessionNotFound)?;
        if plan.base_revision != base_revision || current.revision != base_revision {
            return Err(StoreError::RevisionConflict {
                expected: base_revision,
                actual: current.revision,
            });
        }
        let mut committed = plan.candidate;
        committed.revision = base_revision + 1;
        let result = CommitResult {
            session_id: plan.session_id,
            revision: committed.revision,
            idempotent_replay: false,
        };
        self.history
            .entry(committed.id.clone())
            .or_default()
            .push(committed.clone());
        if let Some(entries) = self.history.get_mut(&committed.id) {
            if entries.len() > MAX_GRAPH_HISTORY_ENTRIES {
                entries.remove(0);
            }
        }
        self.sessions.insert(committed.id.clone(), committed);
        self.committed_keys
            .insert(idempotency_key.into(), (result.clone(), plan_id.clone()));
        self.committed_key_order.push_back(idempotency_key.into());
        while self.committed_key_order.len() > MAX_GRAPH_IDEMPOTENCY_RESULTS {
            if let Some(oldest) = self.committed_key_order.pop_front() {
                self.committed_keys.remove(&oldest);
            }
        }
        Ok(result)
    }
}

impl FakeRuntime {
    pub fn state(&self) -> RuntimeState {
        self.state
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn prepare(&mut self, session: &Session) -> Result<u64, RuntimeError> {
        if let Err(errors) = validate_session(session) {
            self.state = RuntimeState::Failed;
            self.prepared_revision = None;
            return Err(RuntimeError::InvalidGraph(errors));
        }
        self.state = RuntimeState::Preparing;
        self.prepared_revision = Some(session.revision);
        Ok(session.revision)
    }

    pub fn start(&mut self) -> Result<u64, RuntimeError> {
        if self.state == RuntimeState::Running {
            return Ok(self.generation);
        }
        if self.prepared_revision.is_none() {
            return Err(RuntimeError::NotPrepared);
        }
        self.generation += 1;
        self.state = RuntimeState::Running;
        Ok(self.generation)
    }

    pub fn stop(&mut self) {
        self.state = RuntimeState::Stopped;
        self.prepared_revision = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cable_bus_ids_cover_exactly_the_app_maximum() {
        assert_eq!(cable_bus_index("cable-a"), Some(0));
        assert_eq!(cable_bus_index("cable-h"), Some(7));
        assert_eq!(cable_bus_index("cable-i"), Some(8));
        assert_eq!(cable_bus_index("cable-p"), Some(15));
        for refused in [
            "cable-q",
            "cable-z",
            "cable-",
            "cable-ab",
            "cable-A",
            "Cable-a",
            "cable-\u{e9}",
            "",
        ] {
            assert_eq!(cable_bus_index(refused), None, "{refused}");
        }
        for index in 0..MAX_CABLES {
            assert_eq!(cable_bus_index(&cable_bus_id(index)), Some(index));
        }
    }

    /// The app maximum is the driver's own (16, cables A-P). An older driver
    /// reports fewer through QUERY and the app follows it at run time.
    #[test]
    fn app_cable_maximum_matches_the_driver_header() {
        let header = include_str!("../../../drivers/audiorouter-virtual/Source/Inc/bridgeio.h");
        let value: u8 = header
            .lines()
            .find_map(|line| line.trim().strip_prefix("#define AR_BRIDGE_MAX_CABLES "))
            .and_then(|value| value.trim().parse().ok())
            .expect("AR_BRIDGE_MAX_CABLES in bridgeio.h");
        assert_eq!(value, MAX_CABLES, "header says {value}");
    }

    #[test]
    fn an_invalid_graph_message_names_the_first_five_problems_and_counts_the_rest() {
        let errors = (0..8)
            .map(|index| ValidationError::EmptyId {
                path: format!("nodes[{index}].id"),
            })
            .collect();
        let message = StoreError::InvalidGraph(errors).to_string();
        assert!(
            message.starts_with("The route is not valid: nodes[0].id"),
            "{message}"
        );
        assert!(
            message.contains("nodes[4].id") && !message.contains("nodes[5].id"),
            "{message}"
        );
        assert!(message.ends_with("; and 3 more"), "{message}");
    }

    fn node(id: &str, kind: NodeKind, direction: PortDirection) -> Node {
        Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![Port {
                name: "main".into(),
                direction,
                channels: 1,
            }],
        }
    }
    fn edge(id: &str, source: &str, destination: &str) -> Edge {
        Edge {
            id: EntityId::new(id),
            source_node: EntityId::new(source),
            source_port: "main".into(),
            destination_node: EntityId::new(destination),
            destination_port: "main".into(),
            matrix: vec![1.0],
            enabled: true,
        }
    }
    fn session(nodes: Vec<Node>, edges: Vec<Edge>) -> Session {
        Session {
            id: EntityId::new("session"),
            name: "test".into(),
            schema_version: 1,
            revision: 0,
            nodes,
            edges,
        }
    }

    #[test]
    fn duplicate_edge_ids_are_rejected_for_distinct_connections() {
        let nodes = vec![
            node("a", NodeKind::PhysicalInput, PortDirection::Output),
            node("b", NodeKind::PhysicalOutput, PortDirection::Input),
            node("c", NodeKind::PhysicalOutput, PortDirection::Input),
        ];
        let edges = vec![edge("same", "a", "b"), edge("same", "a", "c")];
        let errors = validate_session(&session(nodes, edges)).expect_err("duplicate edge ID");
        assert!(
            errors.iter().any(|error| matches!(
                error,
                ValidationError::DuplicateId { path, id }
                    if path == "edges[1].id" && id == "same"
            )),
            "{errors:?}"
        );
    }

    #[test]
    fn output_switch_requires_one_input_and_two_same_width_named_outputs() {
        let mut switch = node("switch", NodeKind::OutputSwitch, PortDirection::Input);
        switch.ports = vec![
            Port {
                name: "in".into(),
                direction: PortDirection::Input,
                channels: 2,
            },
            Port {
                name: "a".into(),
                direction: PortDirection::Output,
                channels: 2,
            },
            Port {
                name: "b".into(),
                direction: PortDirection::Output,
                channels: 2,
            },
        ];
        switch
            .parameters
            .insert("selected".into(), serde_json::json!("a"));
        assert!(validate_session(&session(vec![switch.clone()], vec![])).is_ok());

        switch.ports[2].channels = 1;
        assert!(validate_session(&session(vec![switch.clone()], vec![]))
            .unwrap_err()
            .iter()
            .any(|error| matches!(error, ValidationError::InvalidPortLayout { .. })));

        switch.ports[2].channels = 2;
        switch.ports[1].direction = PortDirection::Input;
        assert!(validate_session(&session(vec![switch], vec![]))
            .unwrap_err()
            .iter()
            .any(|error| matches!(error, ValidationError::InvalidPortLayout { .. })));
    }

    #[test]
    fn accepts_valid_directed_graph() {
        assert!(validate_session(&session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input)
            ],
            vec![edge("e", "in", "out")]
        ))
        .is_ok());
    }

    #[test]
    fn validates_volume_percent_and_mixer_input_volume() {
        let mut volume = node("volume", NodeKind::Volume, PortDirection::Input);
        volume
            .parameters
            .insert("percent".into(), serde_json::json!(110.0));
        assert!(validate_session(&session(vec![volume.clone()], vec![])).is_ok());
        for invalid in [
            serde_json::json!(-1.0),
            serde_json::json!(200.5),
            serde_json::json!("50"),
        ] {
            volume.parameters.insert("percent".into(), invalid);
            assert!(validate_session(&session(vec![volume.clone()], vec![])).is_err());
        }

        let mut mixer = node("mixer", NodeKind::Mixer, PortDirection::Input);
        mixer
            .parameters
            .insert("inputVolume:discord".into(), serde_json::json!(50.0));
        mixer
            .parameters
            .insert("inputVolume:mic".into(), serde_json::json!(80.0));
        assert!(validate_session(&session(vec![mixer.clone()], vec![])).is_ok());
        assert_eq!(mixer_input_volume(&mixer, &EntityId::new("discord")), 0.5);
        assert_eq!(mixer_input_volume(&mixer, &EntityId::new("unset")), 1.0);
        for (name, value) in [
            ("inputVolume:mic", serde_json::json!(101.0)),
            ("inputVolume:", serde_json::json!(50.0)),
            ("inputVolume:bad\u{7}", serde_json::json!(50.0)),
            ("outputVolume:mic", serde_json::json!(50.0)),
        ] {
            let mut invalid = mixer.clone();
            invalid.parameters.insert(name.into(), value);
            assert!(
                validate_session(&session(vec![invalid], vec![])).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn validates_processor_parameters_and_rejects_unknown_values() {
        let mut gain = node("gain", NodeKind::Gain, PortDirection::Input);
        gain.parameters
            .insert("gainDb".into(), serde_json::json!(25.0));
        let errors = validate_session(&session(vec![gain], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::InvalidParameter { path } if path == "nodes[0].parameters.gainDb"
        )));

        let mut mute = node("mute", NodeKind::Mute, PortDirection::Input);
        mute.parameters
            .insert("gainDb".into(), serde_json::json!(0.0));
        assert!(validate_session(&session(vec![mute], vec![]))
            .unwrap_err()
            .iter()
            .any(|error| matches!(error, ValidationError::InvalidParameter { .. })));
    }

    #[test]
    fn validates_plugin_placeholder_identity_parameters() {
        let mut plugin = node("plugin", NodeKind::Plugin, PortDirection::Input);
        plugin.ports.push(Port {
            name: "out".into(),
            direction: PortDirection::Output,
            channels: 1,
        });
        plugin.parameters = [
            ("path".into(), serde_json::json!("C:\\Plugins\\effect.dll")),
            ("format".into(), serde_json::json!("vst2")),
            (
                "fingerprint".into(),
                serde_json::json!(
                    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                ),
            ),
            ("classId".into(), serde_json::json!("effect-class")),
        ]
        .into_iter()
        .collect();
        assert!(validate_session(&session(vec![plugin.clone()], vec![])).is_ok());

        plugin
            .parameters
            .insert("format".into(), serde_json::json!("vst1"));
        let errors = validate_session(&session(vec![plugin], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::InvalidParameter { path }
                if path == "nodes[0].parameters.format"
        )));
    }

    fn sidechain_plugin() -> Node {
        let mut plugin = node("plugin", NodeKind::Plugin, PortDirection::Input);
        plugin.ports.extend([
            Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels: 1,
            },
            Port {
                name: "sidechain".into(),
                direction: PortDirection::Input,
                channels: 1,
            },
        ]);
        plugin
    }

    #[test]
    fn sidechain_ports_and_edges_survive_saved_session_roundtrip() {
        let mut key_edge = edge("key-edge", "key", "plugin");
        key_edge.destination_port = "sidechain".into();
        let saved = session(
            vec![
                node("source", NodeKind::TestSignal, PortDirection::Output),
                node("key", NodeKind::TestSignal, PortDirection::Output),
                sidechain_plugin(),
            ],
            vec![edge("main-edge", "source", "plugin"), key_edge],
        );
        validate_session(&saved).unwrap();
        let encoded = serde_json::to_vec(&saved).unwrap();
        let restored: Session = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(restored, saved);
        validate_session(&restored).unwrap();
        // The single-edge rule applies per port, so the key is not summed
        // into the occupied ordinary input.
        let mut wrong_port = restored;
        wrong_port.edges[1].destination_port = "main".into();
        assert!(validate_session(&wrong_port)
            .unwrap_err()
            .iter()
            .any(|error| matches!(error, ValidationError::MultipleInputEdges { .. })));
    }

    #[test]
    fn legacy_plugin_sessions_do_not_gain_a_sidechain_when_loaded() {
        let mut plugin = sidechain_plugin();
        plugin.ports.retain(|port| port.name != "sidechain");
        let saved = session(vec![plugin], vec![]);
        let bytes = serde_json::to_vec(&saved).unwrap();
        let restored: Session = serde_json::from_slice(&bytes).unwrap();
        validate_session(&restored).unwrap();
        assert!(restored.nodes[0].plugin_sidechain_port().is_none());
        assert_eq!(serde_json::to_vec(&restored).unwrap(), bytes);
    }

    #[test]
    fn malformed_or_non_plugin_sidechain_ports_are_rejected() {
        let good = sidechain_plugin();
        for variant in 0..6 {
            let mut plugin = good.clone();
            match variant {
                0 => plugin.ports.push(plugin.ports[2].clone()),
                1 => plugin.ports[2].direction = PortDirection::Output,
                2 => plugin.ports[2].channels = 3,
                3 => plugin.kind = NodeKind::Gain,
                4 => plugin.ports[1].channels = 2,
                5 => {
                    plugin.ports.remove(0);
                }
                _ => unreachable!(),
            }
            assert!(
                validate_session(&session(vec![plugin], vec![])).is_err(),
                "variant {variant}"
            );
        }
        assert!(validate_session(&session(vec![good], vec![])).is_ok());
    }

    #[test]
    fn validates_dynamics_controls_exposed_by_the_dsp_contract() {
        let mut compressor = node("compressor", NodeKind::Compressor, PortDirection::Input);
        compressor
            .parameters
            .insert("kneeDb".into(), serde_json::json!(6.0));
        assert!(validate_session(&session(vec![compressor], vec![])).is_ok());

        let mut gate = node("gate", NodeKind::Gate, PortDirection::Input);
        gate.parameters
            .insert("hysteresisDb".into(), serde_json::json!(3.0));
        gate.parameters
            .insert("ratio".into(), serde_json::json!(4.0));
        gate.parameters
            .insert("holdMs".into(), serde_json::json!(50.0));
        assert!(validate_session(&session(vec![gate.clone()], vec![])).is_ok());

        gate.parameters
            .insert("holdMs".into(), serde_json::json!(1000.1));
        assert!(validate_session(&session(vec![gate], vec![]))
            .unwrap_err()
            .iter()
            .any(|error| matches!(error, ValidationError::InvalidParameter { path } if path == "nodes[0].parameters.holdMs")));

        let mut eq = node("eq", NodeKind::ParametricEq, PortDirection::Input);
        eq.parameters
            .insert("band15Type".into(), serde_json::json!("notch"));
        eq.parameters
            .insert("band15Enabled".into(), serde_json::json!(true));
        assert!(
            validate_session(&session(vec![eq.clone()], vec![])).is_ok(),
            "valid EQ parameters rejected: {:?}",
            validate_session(&session(vec![eq.clone()], vec![]))
        );
        for kind in ["bandPass", "allPass"] {
            eq.parameters
                .insert("band15Type".into(), serde_json::json!(kind));
            assert!(validate_session(&session(vec![eq.clone()], vec![])).is_ok());
            let encoded = serde_json::to_string(&eq).unwrap();
            let decoded: Node = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded.parameters["band15Type"], kind);
        }
        eq.parameters
            .insert("band15Type".into(), serde_json::json!("unsupported"));
        assert!(validate_session(&session(vec![eq], vec![]))
            .unwrap_err()
            .iter()
            .any(|error| matches!(error, ValidationError::InvalidParameter { path } if path == "nodes[0].parameters.band15Type")));
    }

    #[test]
    fn removing_session_clears_current_history_and_plans() {
        let mut store = GraphStore::default();
        let graph = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        store.insert_session(graph.clone()).unwrap();
        assert_eq!(store.remove_session(&graph.id).unwrap(), graph);
        assert!(store.session(&EntityId::new("session")).is_none());
        assert_eq!(store.sessions(10), Vec::new());
        assert_eq!(store.history(&EntityId::new("session"), 10), Vec::new());
        assert_eq!(
            store.remove_session(&EntityId::new("session")),
            Err(StoreError::SessionNotFound)
        );
    }

    #[test]
    fn virtual_nodes_require_an_explicit_bus_identity() {
        let sink = node("sink", NodeKind::VirtualCaptureSink, PortDirection::Input);
        let errors = validate_session(&session(vec![sink], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::InvalidParameter { path }
                if path == "nodes[0].parameters.busId"
        )));

        let mut identified = node("sink", NodeKind::VirtualCaptureSink, PortDirection::Input);
        identified
            .parameters
            .insert("busId".into(), serde_json::json!("voice-chat"));
        assert!(validate_session(&session(vec![identified], vec![])).is_ok());
    }

    #[test]
    fn application_capture_requires_verified_process_identity_policy() {
        let mut application = node("app", NodeKind::ApplicationCapture, PortDirection::Output);
        application.parameters = [
            ("executable".into(), serde_json::json!("game.exe")),
            (
                "processPolicy".into(),
                serde_json::json!("selectedInstance"),
            ),
            ("processId".into(), serde_json::json!(42)),
            ("creationTime100ns".into(), serde_json::json!("123456789")),
        ]
        .into_iter()
        .collect();
        assert!(validate_session(&session(vec![application.clone()], vec![])).is_ok());

        application.parameters.remove("creationTime100ns");
        let errors = validate_session(&session(vec![application], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::InvalidParameter { path }
                if path == "nodes[0].parameters.creationTime100ns"
        )));

        let mut all_instances = node("all", NodeKind::ApplicationCapture, PortDirection::Output);
        all_instances.parameters = [
            ("executable".into(), serde_json::json!("game.exe")),
            (
                "processPolicy".into(),
                serde_json::json!("allVerifiedInstances"),
            ),
        ]
        .into_iter()
        .collect();
        assert!(validate_session(&session(vec![all_instances.clone()], vec![])).is_ok());
        all_instances
            .parameters
            .insert("processId".into(), serde_json::json!(42));
        assert!(validate_session(&session(vec![all_instances], vec![])).is_err());
    }

    #[test]
    fn device_nodes_may_persist_an_exact_endpoint_binding() {
        let mut input = node("in", NodeKind::PhysicalInput, PortDirection::Output);
        let mut output = node("out", NodeKind::PhysicalOutput, PortDirection::Input);
        input.parameters.insert(
            "endpointId".into(),
            serde_json::json!("{0.0.1.00000000}.{2c388352-6baa-4a19-beb0-330bd18d0672}"),
        );
        output.parameters.insert(
            "endpointId".into(),
            serde_json::json!("{0.0.0.00000000}.{829bab15-21b8-47d1-964a-f843aa3b37d6}"),
        );
        assert!(validate_session(&session(vec![input.clone(), output.clone()], vec![])).is_ok());
        input
            .parameters
            .insert("endpointId".into(), serde_json::json!(""));
        assert!(validate_session(&session(vec![input.clone()], vec![])).is_err());
        input.parameters.insert(
            "endpointId".into(),
            serde_json::json!("x".repeat(MAX_ENTITY_ID_BYTES + 1)),
        );
        assert!(validate_session(&session(vec![input], vec![])).is_err());
    }

    #[test]
    fn physical_inputs_accept_only_known_spatial_modes() {
        let mut input = node("in", NodeKind::PhysicalInput, PortDirection::Output);
        for mode in ["off", "headphones", "speakers"] {
            input
                .parameters
                .insert("spatialMode".into(), serde_json::json!(mode));
            assert!(validate_session(&session(vec![input.clone()], vec![])).is_ok());
        }
        input
            .parameters
            .insert("spatialMode".into(), serde_json::json!("ambisonic"));
        assert!(validate_session(&session(vec![input.clone()], vec![])).is_err());
        input
            .parameters
            .insert("spatialMode".into(), serde_json::json!("speakers"));
        for (room, valid) in [(0.0, true), (100.0, true), (100.5, false), (-1.0, false)] {
            input
                .parameters
                .insert("spatialRoomPercent".into(), serde_json::json!(room));
            assert_eq!(
                validate_session(&session(vec![input.clone()], vec![])).is_ok(),
                valid,
                "room {room}"
            );
        }
        let mut output = node("out", NodeKind::PhysicalOutput, PortDirection::Input);
        output
            .parameters
            .insert("spatialMode".into(), serde_json::json!("headphones"));
        assert!(validate_session(&session(vec![output], vec![])).is_err());
    }

    #[test]
    fn physical_inputs_accept_only_known_channel_modes() {
        let mut input = node("in", NodeKind::PhysicalInput, PortDirection::Output);
        for mode in ["stereo", "mono", "left", "right"] {
            input
                .parameters
                .insert("channelMode".into(), serde_json::json!(mode));
            assert!(
                validate_session(&session(vec![input.clone()], vec![])).is_ok(),
                "{mode}"
            );
        }
        for invalid in [serde_json::json!("swap"), serde_json::json!(1)] {
            input.parameters.insert("channelMode".into(), invalid);
            assert!(validate_session(&session(vec![input.clone()], vec![])).is_err());
        }
        let mut output = node("out", NodeKind::PhysicalOutput, PortDirection::Input);
        output
            .parameters
            .insert("channelMode".into(), serde_json::json!("mono"));
        assert!(validate_session(&session(vec![output], vec![])).is_err());
    }

    #[test]
    fn endpoint_loopback_requires_one_explicit_binding_mode() {
        let mut loopback = node(
            "loopback",
            NodeKind::EndpointLoopback,
            PortDirection::Output,
        );
        loopback
            .parameters
            .insert("endpointId".into(), serde_json::json!("endpoint-1"));
        assert!(validate_session(&session(vec![loopback.clone()], vec![])).is_ok());

        loopback
            .parameters
            .insert("defaultRole".into(), serde_json::json!("console"));
        assert!(validate_session(&session(vec![loopback.clone()], vec![])).is_err());
        loopback.parameters.remove("endpointId");
        assert!(validate_session(&session(vec![loopback], vec![])).is_ok());
    }

    #[test]
    fn route_inspection_reports_enabled_upstream_provenance() {
        let graph = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("in-out", "in", "out")],
        );
        let inspection = inspect_routes(&graph, &EntityId::new("out")).unwrap();
        assert!(inspection.reachable);
        assert!(inspection.complete);
        assert_eq!(inspection.paths.len(), 1);
        assert_eq!(
            inspection.paths[0].nodes,
            vec![EntityId::new("in"), EntityId::new("out")]
        );
        assert_eq!(inspection.paths[0].edges, vec![EntityId::new("in-out")]);
        assert_eq!(inspection.paths[0].channel_maps, vec![vec![1.0]]);
        assert_eq!(inspection.paths[0].latency_samples, 0);
    }

    #[test]
    fn route_inspection_accumulates_declared_pitch_and_delay_latency() {
        let mut pitch = node("pitch", NodeKind::Pitch, PortDirection::Input);
        pitch
            .parameters
            .insert("semitones".into(), serde_json::json!(7.0));
        pitch
            .parameters
            .insert("cents".into(), serde_json::json!(0.0));
        pitch.ports = vec![
            Port {
                name: "main".into(),
                direction: PortDirection::Input,
                channels: 1,
            },
            Port {
                name: "main-out".into(),
                direction: PortDirection::Output,
                channels: 1,
            },
        ];
        let mut delay = node("delay", NodeKind::Delay, PortDirection::Input);
        delay
            .parameters
            .insert("delayMs".into(), serde_json::json!(10.0));
        delay.ports = pitch.ports.clone();
        let graph = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                pitch,
                delay,
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![
                Edge {
                    id: EntityId::new("in-pitch"),
                    source_node: EntityId::new("in"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("pitch"),
                    destination_port: "main".into(),
                    enabled: true,
                    matrix: vec![1.0],
                },
                Edge {
                    id: EntityId::new("pitch-delay"),
                    source_node: EntityId::new("pitch"),
                    source_port: "main-out".into(),
                    destination_node: EntityId::new("delay"),
                    destination_port: "main".into(),
                    enabled: true,
                    matrix: vec![1.0],
                },
                Edge {
                    id: EntityId::new("delay-out"),
                    source_node: EntityId::new("delay"),
                    source_port: "main-out".into(),
                    destination_node: EntityId::new("out"),
                    destination_port: "main".into(),
                    enabled: true,
                    matrix: vec![1.0],
                },
            ],
        );
        let inspection = inspect_routes(&graph, &EntityId::new("out")).unwrap();
        assert_eq!(inspection.paths[0].latency_samples, 896 + 480);
    }

    /// Route inspection and the tool catalog use one latency per node
    /// (review 2026-11-01, P2-4): a path through a Limiter, Denoise and FIR
    /// filter reports their delays, which `inspect_routes` used to omit.
    #[test]
    fn route_latency_counts_every_processor_and_matches_the_catalog() {
        for kind in NodeKind::ALL {
            let defaults = node("x", kind, PortDirection::Input);
            assert_eq!(
                node_latency_samples(&defaults),
                node_registry()
                    .into_iter()
                    .find(|spec| spec.kind == kind)
                    .unwrap()
                    .latency_samples,
                "{kind:?}"
            );
        }
        let processor = |id: &str, kind: NodeKind| {
            let mut processor = node(id, kind, PortDirection::Input);
            processor.ports = vec![
                Port {
                    name: "main".into(),
                    direction: PortDirection::Input,
                    channels: 1,
                },
                Port {
                    name: "main-out".into(),
                    direction: PortDirection::Output,
                    channels: 1,
                },
            ];
            processor
        };
        let mut limiter = processor("limiter", NodeKind::Limiter);
        limiter
            .parameters
            .insert("lookaheadMs".into(), serde_json::json!(2.0));
        let nodes = vec![
            node("in", NodeKind::PhysicalInput, PortDirection::Output),
            limiter,
            processor("denoise", NodeKind::Denoise),
            processor("fir", NodeKind::FirFilter),
            node("out", NodeKind::PhysicalOutput, PortDirection::Input),
        ];
        let ids = ["in", "limiter", "denoise", "fir", "out"];
        let edges = ids
            .windows(2)
            .map(|pair| Edge {
                id: EntityId::new(format!("{}-{}", pair[0], pair[1])),
                source_node: EntityId::new(pair[0]),
                source_port: if pair[0] == "in" { "main" } else { "main-out" }.into(),
                destination_node: EntityId::new(pair[1]),
                destination_port: "main".into(),
                enabled: true,
                matrix: vec![1.0],
            })
            .collect();
        let inspection = inspect_routes(&session(nodes, edges), &EntityId::new("out")).unwrap();
        assert_eq!(
            inspection.paths[0].latency_samples,
            96 + SPECTRAL_LATENCY_SAMPLES + FIR_LATENCY_SAMPLES
        );
    }

    #[test]
    fn route_inspection_reports_incomplete_when_path_limit_is_reached() {
        let mut nodes = vec![node("in", NodeKind::PhysicalInput, PortDirection::Output)];
        let mut edges = Vec::new();
        let mut previous = vec!["in".to_owned()];
        for level in 0..9 {
            let current = (0..2)
                .map(|branch| format!("l{level}-{branch}"))
                .collect::<Vec<_>>();
            for id in &current {
                let mut branch = node(id, NodeKind::Mixer, PortDirection::Input);
                branch.ports.push(Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 1,
                });
                nodes.push(branch);
            }
            for source in &previous {
                for destination in &current {
                    let mut route_edge =
                        edge(&format!("{source}-{destination}"), source, destination);
                    route_edge.source_port = if source == "in" { "main" } else { "out" }.into();
                    edges.push(route_edge);
                }
            }
            previous = current;
        }
        nodes.push(node("out", NodeKind::Mixer, PortDirection::Input));
        for source in previous {
            let mut route_edge = edge(&format!("{source}-out"), &source, "out");
            route_edge.source_port = "out".into();
            edges.push(route_edge);
        }
        let inspection = inspect_routes(&session(nodes, edges), &EntityId::new("out")).unwrap();
        assert_eq!(inspection.paths.len(), MAX_ROUTE_PATHS);
        assert!(!inspection.complete);
    }

    #[test]
    fn route_inspection_excludes_disabled_edges_and_rejects_unknown_destinations() {
        let mut disabled = edge("e", "in", "out");
        disabled.enabled = false;
        let graph = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![disabled],
        );
        let inspection = inspect_routes(&graph, &EntityId::new("out")).unwrap();
        assert!(!inspection.reachable);
        assert!(inspection.complete);
        assert_eq!(inspection.paths[0].nodes, vec![EntityId::new("out")]);
        assert!(matches!(
            inspect_routes(&graph, &EntityId::new("missing")),
            Err(errors) if matches!(errors.as_slice(), [ValidationError::MissingNode { .. }])
        ));
    }

    #[test]
    fn event_log_replays_ordered_state_and_reports_retention_loss() {
        let mut log = EventLog::new(42);
        assert_eq!(
            log.append(3, Some("op-1".into()), "graph.committed", None),
            1
        );
        assert_eq!(log.append(3, None, "runtime.activated", None), 2);
        let events = log.since(0, 10).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].backend_epoch, 42);
        assert_eq!(events[0].operation_id.as_deref(), Some("op-1"));
        assert_eq!(events[1].sequence, 2);

        for _ in 0..MAX_RETAINED_EVENTS {
            log.append(4, None, "state.changed", None);
        }
        assert_eq!(log.len(), MAX_RETAINED_EVENTS);
        assert!(matches!(
            log.since(1, 10),
            Err(EventReplayError::ResyncRequired)
        ));
        assert_eq!(log.since(log.latest_sequence(), 10).unwrap(), Vec::new());
    }

    #[test]
    fn event_log_page_cursor_does_not_skip_events_after_a_full_page() {
        let mut log = EventLog::new(1);
        for index in 0..=500 {
            log.append(index, None, "state.changed", None);
        }
        let (first, cursor) = log.since_page(0, 500).unwrap();
        assert_eq!(first.len(), 500);
        assert_eq!(cursor, 500);
        let (second, next_cursor) = log.since_page(cursor, 500).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].sequence, 501);
        assert_eq!(next_cursor, 501);
    }

    #[test]
    fn event_log_expires_entries_after_fifteen_minutes() {
        let mut log = EventLog::new(1);
        let old = Instant::now();
        let now = old + EVENT_RETENTION + Duration::from_secs(1);
        log.append_at(1, None, "old", None, old);
        log.append_at(2, None, "current", None, now);
        assert_eq!(log.len(), 1);
        assert_eq!(log.since(0, 10), Err(EventReplayError::ResyncRequired));
        assert_eq!(log.since(1, 10).unwrap()[0].category, "current");
    }

    #[test]
    fn event_log_rejects_unbounded_replay_requests() {
        let mut log = EventLog::new(1);
        assert_eq!(log.since(0, 0), Err(EventReplayError::InvalidLimit));
        assert_eq!(log.since(0, 501), Err(EventReplayError::InvalidLimit));
    }

    #[test]
    fn event_log_drops_meter_events_without_retaining_or_sequencing_them() {
        let mut log = EventLog::new(1);
        assert_eq!(log.append(0, None, "meter.updated", None), 0);
        assert_eq!(log.append(0, None, "meter", None), 0);
        assert!(log.is_empty());
        assert_eq!(log.append(1, None, "state.changed", None), 1);
        assert_eq!(log.since(0, 10).unwrap().len(), 1);
        assert_eq!(log.since(0, 10).unwrap()[0].category, "state.changed");
    }

    #[test]
    fn event_log_drops_oversized_metadata_without_advancing_sequence() {
        let mut log = EventLog::new(1);
        assert_eq!(
            log.append(0, None, "c".repeat(MAX_EVENT_CATEGORY_BYTES + 1), None),
            0
        );
        assert_eq!(
            log.append(
                0,
                Some("o".repeat(MAX_EVENT_OPERATION_ID_BYTES + 1)),
                "state.changed",
                None
            ),
            0
        );
        assert_eq!(
            log.append(
                0,
                None,
                "state.changed",
                Some(EntityId::new("s".repeat(MAX_ENTITY_ID_BYTES + 1)))
            ),
            0
        );
        assert!(log.is_empty());
        assert_eq!(log.append(1, None, "state.changed", None), 1);
    }

    #[test]
    fn rejects_dangling_edge_and_cycle() {
        let result = validate_session(&session(
            vec![
                node("a", NodeKind::Gain, PortDirection::Output),
                node("b", NodeKind::Gain, PortDirection::Input),
            ],
            vec![
                edge("e1", "a", "b"),
                edge("e2", "b", "a"),
                edge("e3", "missing", "b"),
            ],
        ));
        let errors = result.unwrap_err();
        assert!(errors
            .iter()
            .any(|error| matches!(error, ValidationError::MissingNode { .. })));
        assert!(errors
            .iter()
            .any(|error| matches!(error, ValidationError::Cycle { .. })));
    }
    #[test]
    fn rejects_multiple_edges_to_non_mixer() {
        assert!(validate_session(&session(
            vec![
                node("a", NodeKind::Gain, PortDirection::Output),
                node("b", NodeKind::Gain, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input)
            ],
            vec![edge("e1", "a", "out"), edge("e2", "b", "out")]
        ))
        .is_err());
    }
    #[test]
    fn rejects_bad_matrix() {
        let mut e = edge("e", "in", "out");
        e.matrix = vec![f32::NAN];
        assert!(validate_session(&session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input)
            ],
            vec![e]
        ))
        .is_err());
    }

    #[test]
    fn fake_runtime_is_idempotent_and_generation_bound() {
        let graph = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let mut runtime = FakeRuntime::default();
        assert_eq!(runtime.start(), Err(RuntimeError::NotPrepared));
        assert_eq!(runtime.prepare(&graph), Ok(0));
        assert_eq!(runtime.start(), Ok(1));
        assert_eq!(runtime.start(), Ok(1));
        assert_eq!(runtime.state(), RuntimeState::Running);
        runtime.stop();
        assert_eq!(runtime.state(), RuntimeState::Stopped);
        assert_eq!(runtime.start(), Err(RuntimeError::NotPrepared));
    }

    #[test]
    fn failed_prepare_does_not_leave_a_running_generation() {
        let mut graph = session(
            vec![node("in", NodeKind::PhysicalInput, PortDirection::Output)],
            vec![],
        );
        let mut runtime = FakeRuntime::default();
        assert!(matches!(runtime.prepare(&graph), Ok(0)));
        assert_eq!(runtime.start(), Ok(1));
        graph.edges.push(edge("bad", "in", "missing"));
        assert!(matches!(
            runtime.prepare(&graph),
            Err(RuntimeError::InvalidGraph(_))
        ));
        assert_eq!(runtime.state(), RuntimeState::Failed);
        assert_eq!(runtime.generation(), 1);
    }

    #[test]
    fn crash_recovery_restores_only_non_recording_sessions() {
        let mut tracker = CrashRecoveryTracker::default();
        assert_eq!(tracker.record_crash(100), RecoveryMode::RestoreEligible);
        let sessions = vec![
            RecoverySession {
                id: EntityId::new("live"),
                was_running: true,
                recording: false,
            },
            RecoverySession {
                id: EntityId::new("recording"),
                was_running: true,
                recording: true,
            },
            RecoverySession {
                id: EntityId::new("stopped"),
                was_running: false,
                recording: false,
            },
        ];
        assert_eq!(
            tracker.eligible_sessions(100, &sessions),
            vec![EntityId::new("live")]
        );
    }

    #[test]
    fn crash_recovery_decision_keeps_mode_and_restore_set_consistent() {
        let sessions = vec![RecoverySession {
            id: EntityId::new("live"),
            was_running: true,
            recording: false,
        }];
        let mut tracker = CrashRecoveryTracker::default();
        tracker.record_crash(100);
        assert_eq!(
            tracker.decide_recovery(100, &sessions),
            RecoveryDecision {
                mode: RecoveryMode::RestoreEligible,
                session_ids: vec![EntityId::new("live")],
            }
        );
        tracker.record_crash(101);
        tracker.record_crash(102);
        let decision = tracker.decide_recovery(103, &sessions);
        assert_eq!(decision.mode, RecoveryMode::SafeMode);
        assert!(decision.session_ids.is_empty());
    }

    #[test]
    fn crash_recovery_enters_safe_mode_on_three_recent_crashes() {
        let mut tracker = CrashRecoveryTracker::default();
        assert_eq!(tracker.record_crash(100), RecoveryMode::RestoreEligible);
        assert_eq!(tracker.record_crash(200), RecoveryMode::RestoreEligible);
        assert_eq!(tracker.record_crash(300), RecoveryMode::SafeMode);
        assert_eq!(tracker.crash_count(300), 3);
        assert!(tracker.eligible_sessions(300, &[]).is_empty());
        tracker.clear_after_stable_run();
        assert_eq!(tracker.crash_count(300), 0);
        assert_eq!(tracker.mode(), RecoveryMode::RestoreEligible);
    }

    #[test]
    fn crash_recovery_safe_mode_stays_latched_until_stable_clear() {
        let mut tracker = CrashRecoveryTracker::default();
        tracker.record_crash(100);
        tracker.record_crash(101);
        assert_eq!(tracker.record_crash(102), RecoveryMode::SafeMode);
        assert_eq!(
            tracker.crash_count(102 + RECOVERY_CRASH_WINDOW_SECONDS + 1),
            0
        );
        assert_eq!(tracker.mode(), RecoveryMode::SafeMode);
        tracker.clear_after_stable_run();
        assert_eq!(tracker.mode(), RecoveryMode::RestoreEligible);
    }

    #[test]
    fn crash_recovery_retains_only_the_bounded_recent_markers() {
        let mut tracker = CrashRecoveryTracker::default();
        for timestamp in 100..110 {
            tracker.record_crash(timestamp);
        }
        assert_eq!(tracker.crash_count(109), RECOVERY_SAFE_MODE_CRASHES);
        assert_eq!(tracker.mode(), RecoveryMode::SafeMode);
    }

    #[test]
    fn crash_recovery_expires_old_crashes_before_counting() {
        let mut tracker = CrashRecoveryTracker::default();
        assert_eq!(tracker.record_crash(100), RecoveryMode::RestoreEligible);
        assert_eq!(
            tracker.crash_count(100 + RECOVERY_CRASH_WINDOW_SECONDS + 1),
            0
        );
        assert_eq!(tracker.mode(), RecoveryMode::RestoreEligible);
    }

    #[test]
    fn network_node_parameters_accept_only_ip_literals_ports_and_bounded_buffers() {
        let valid = |kind, name: &str, value: serde_json::Value| {
            let direction = if kind == NodeKind::NetworkSend {
                PortDirection::Input
            } else {
                PortDirection::Output
            };
            let mut network = node("net", kind, direction);
            network.parameters.insert(name.into(), value);
            validate_session(&session(vec![network], vec![])).is_ok()
        };
        assert!(valid(
            NodeKind::NetworkSend,
            "host",
            serde_json::json!("192.168.1.20")
        ));
        assert!(valid(
            NodeKind::NetworkSend,
            "host",
            serde_json::json!("fe80::1")
        ));
        // Names are never resolved; whitespace and garbage are rejected.
        assert!(!valid(
            NodeKind::NetworkSend,
            "host",
            serde_json::json!("streaming-pc")
        ));
        assert!(!valid(
            NodeKind::NetworkSend,
            "host",
            serde_json::json!(" 192.168.1.20")
        ));
        assert!(!valid(NodeKind::NetworkSend, "host", serde_json::json!("")));
        assert!(valid(
            NodeKind::NetworkSend,
            "port",
            serde_json::json!(47_800)
        ));
        assert!(!valid(NodeKind::NetworkSend, "port", serde_json::json!(0)));
        assert!(!valid(
            NodeKind::NetworkSend,
            "port",
            serde_json::json!(70_000)
        ));
        assert!(valid(
            NodeKind::NetworkReceive,
            "sender",
            serde_json::json!("10.0.0.5")
        ));
        assert!(!valid(
            NodeKind::NetworkReceive,
            "sender",
            serde_json::json!("any")
        ));
        assert!(valid(
            NodeKind::NetworkReceive,
            "bufferMs",
            serde_json::json!(40.0)
        ));
        assert!(!valid(
            NodeKind::NetworkReceive,
            "bufferMs",
            serde_json::json!(5.0)
        ));
        assert!(!valid(
            NodeKind::NetworkReceive,
            "bufferMs",
            serde_json::json!(900.0)
        ));
        // Pairing keys: blank (not paired) or 16-128 printable characters.
        for kind in [NodeKind::NetworkSend, NodeKind::NetworkReceive] {
            assert!(valid(kind, "pairingKey", serde_json::json!("")));
            assert!(valid(
                kind,
                "pairingKey",
                serde_json::json!("K7QW-PAIR-2X9M-STUDIO")
            ));
            assert!(valid(
                kind,
                "pairingKey",
                serde_json::json!("k".repeat(128))
            ));
            assert!(!valid(kind, "pairingKey", serde_json::json!("too short")));
            assert!(!valid(
                kind,
                "pairingKey",
                serde_json::json!("k".repeat(129))
            ));
            assert!(!valid(
                kind,
                "pairingKey",
                serde_json::json!(" padded pairing key ")
            ));
            assert!(!valid(
                kind,
                "pairingKey",
                serde_json::json!("line\nbreak in the key")
            ));
            assert!(!valid(
                kind,
                "pairingKey",
                serde_json::json!("clé réseau du studio")
            ));
            assert!(!valid(kind, "pairingKey", serde_json::json!(1234)));
        }
        // A receive-only parameter is not accepted on a send node.
        assert!(!valid(
            NodeKind::NetworkSend,
            "sender",
            serde_json::json!("10.0.0.5")
        ));
    }

    #[test]
    fn test_signal_parameters_are_bounded_and_typed() {
        let mut signal = node("signal", NodeKind::TestSignal, PortDirection::Output);
        signal
            .parameters
            .insert("frequencyHz".into(), serde_json::json!(440.0));
        signal
            .parameters
            .insert("levelDb".into(), serde_json::json!(-18.0));
        signal
            .parameters
            .insert("durationMs".into(), serde_json::json!(1000.0));
        assert!(validate_session(&session(vec![signal.clone()], vec![])).is_ok());

        signal
            .parameters
            .insert("frequencyHz".into(), serde_json::json!(1.0));
        assert!(validate_session(&session(vec![signal], vec![])).is_err());
    }

    #[test]
    fn fun_voice_changer_accepts_every_preset_and_rejects_bad_values() {
        for preset in &voice_changer::VOICE_PRESETS {
            let mut changer = node("voice", NodeKind::FunVoiceChanger, PortDirection::Output);
            changer.parameters = voice_changer::voice_preset_parameters(preset)
                .into_iter()
                .collect();
            assert!(
                validate_session(&session(vec![changer], vec![])).is_ok(),
                "{}",
                preset.id
            );
        }
        for (name, value) in [
            ("pitchSemitones", serde_json::json!(24)),
            ("crushBits", serde_json::json!(6.5)),
            ("scale", serde_json::json!("lydian")),
            ("preset", serde_json::json!("spooky")),
            ("volume", serde_json::json!(1)),
        ] {
            let mut changer = node("voice", NodeKind::FunVoiceChanger, PortDirection::Output);
            changer.parameters.insert(name.into(), value);
            assert!(
                validate_session(&session(vec![changer], vec![])).is_err(),
                "{name} accepted"
            );
        }
    }

    #[test]
    fn registry_reports_audio_and_processor_capabilities_explicitly() {
        let registry = node_registry();
        assert_eq!(registry.len(), 38);
        let voice = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::FunVoiceChanger)
            .unwrap();
        assert_eq!(voice.kind.type_name(), "fun-voice-changer");
        assert_eq!(voice.latency_samples, VOICE_CHANGER_LATENCY_SAMPLES);
        assert_eq!(voice.realtime_cost_class, "high");
        let physical = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::PhysicalInput)
            .unwrap();
        assert_eq!(physical.kind.type_name(), "physical-input");
        assert_eq!(physical.version, 1);
        assert_eq!(physical.availability, CapabilityAvailability::Available);
        let gain = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::Gain)
            .unwrap();
        assert_eq!(gain.availability, CapabilityAvailability::Available);
        let recorder = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::Recorder)
            .unwrap();
        assert_eq!(recorder.kind.type_name(), "recorder");
        assert_eq!(recorder.availability, CapabilityAvailability::Available);
        let test_signal = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::TestSignal)
            .unwrap();
        assert_eq!(test_signal.kind.type_name(), "test-signal");
        assert_eq!(test_signal.availability, CapabilityAvailability::Available);
        let audio_file = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::AudioFile)
            .unwrap();
        assert_eq!(audio_file.kind.type_name(), "audio-file");
        assert_eq!(audio_file.availability, CapabilityAvailability::Available);
        let virtual_source = registry
            .iter()
            .find(|spec| spec.kind == NodeKind::VirtualRenderSource)
            .unwrap();
        assert_eq!(
            virtual_source.availability,
            CapabilityAvailability::Unavailable("requires M03 managed virtual driver")
        );
    }

    #[test]
    fn soundboard_slot_parameters_are_bounded() {
        use serde_json::json;
        let valid = |name: &str, value: serde_json::Value| valid_soundboard_parameter(name, &value);
        assert!(valid("slot1MediaId", json!("lib:fart-01")));
        assert!(valid("slot9FileName", json!("Fart 01")));
        assert!(valid("slot3Caption", json!("")));
        assert!(!valid(
            "slot3Caption",
            json!("x".repeat(MAX_SOUNDBOARD_CAPTION_BYTES + 1))
        ));
        assert!(!valid("slot3Caption", json!("bad\u{7}")));
        assert!(valid("slot2GainDb", json!(-24.0)));
        assert!(!valid("slot2GainDb", json!(6.5)));
        assert!(valid("slot4Mode", json!("toggle")));
        assert!(!valid("slot4Mode", json!("repeat")));
        assert!(valid("slot5Set", json!("bodily-humor")));
        assert!(valid("slot5Set", json!(["lib:a", "lib:b"])));
        assert!(!valid("slot5Set", json!([])));
        assert!(!valid(
            "slot5Set",
            json!(vec!["lib:a"; MAX_SOUNDBOARD_SET_SOUNDS + 1])
        ));
        // Only slots 1 to 9 and known fields exist.
        assert!(!valid("slot0MediaId", json!("lib:a")));
        assert!(!valid("slot10MediaId", json!("lib:a")));
        assert!(!valid("slot1Volume", json!(1)));
        assert!(!valid("mediaId", json!("lib:a")));
    }

    #[test]
    fn virtual_bus_lease_rejects_stale_and_competing_owners() {
        let mut lease = VirtualBusLease::default();
        let first = EntityId::new("client-a");
        let second = EntityId::new("client-b");
        let generation = lease.acquire(first.clone()).unwrap();
        assert_eq!(generation, 1);
        assert_eq!(lease.owner(), Some(&first));
        assert_eq!(
            lease.acquire(second.clone()),
            Err(VirtualBusLeaseError::AlreadyOwned)
        );
        assert_eq!(
            lease.release(&second, generation),
            Err(VirtualBusLeaseError::NotOwner)
        );
        assert_eq!(
            lease.release(&first, generation + 1),
            Err(VirtualBusLeaseError::StaleLease)
        );
        lease.release(&first, generation).unwrap();
        let next_generation = lease.acquire(second.clone()).unwrap();
        assert_eq!(next_generation, 2);
        assert_eq!(
            lease.release(&first, next_generation),
            Err(VirtualBusLeaseError::NotOwner)
        );
    }

    #[test]
    fn virtual_bus_lease_force_release_requires_a_new_generation() {
        let mut lease = VirtualBusLease::default();
        assert_eq!(
            lease.acquire(EntityId::new("")),
            Err(VirtualBusLeaseError::EmptyOwner)
        );
        assert_eq!(
            lease.acquire(EntityId::new("o".repeat(MAX_ENTITY_ID_BYTES + 1))),
            Err(VirtualBusLeaseError::OwnerTooLong)
        );
        let owner = EntityId::new("client");
        let first_generation = lease.acquire(owner.clone()).unwrap();
        lease.force_release();
        let second_generation = lease.acquire(owner.clone()).unwrap();
        assert!(second_generation > first_generation);
        assert_eq!(
            lease.release(&owner, first_generation),
            Err(VirtualBusLeaseError::StaleLease)
        );
    }

    #[test]
    fn virtual_bus_registry_enforces_names_capacity_and_delete_safety() {
        let mut registry = VirtualBusRegistry::default();
        let first = EntityId::new("bus-1");
        let second = EntityId::new("bus-2");
        registry.create(first.clone(), "  Voice  ").unwrap();
        assert_eq!(registry.list()[0].name(), "Voice");
        assert_eq!(registry.list()[0].channels(), 2);
        assert_eq!(
            registry.create(second.clone(), "voice"),
            Err(VirtualBusError::DuplicateName)
        );
        assert_eq!(
            registry.delete(&first),
            Err(VirtualBusError::MustBeDisabled)
        );
        let generation = registry
            .acquire_lease(&first, EntityId::new("client"))
            .unwrap();
        assert_eq!(
            registry.set_enabled(&first, false),
            Err(VirtualBusError::Owned)
        );
        assert_eq!(
            registry.delete(&first),
            Err(VirtualBusError::MustBeDisabled)
        );
        registry
            .release_lease(&first, &EntityId::new("client"), generation)
            .unwrap();
        registry.set_enabled(&first, false).unwrap();
        registry.delete(&first).unwrap();
        assert!(registry.list().is_empty());
    }

    #[test]
    fn virtual_bus_registry_caps_at_eight_and_rejects_bad_names() {
        let mut registry = VirtualBusRegistry::default();
        assert_eq!(
            registry.create(EntityId::new(""), "bus"),
            Err(VirtualBusError::EmptyId)
        );
        assert_eq!(
            registry.create(EntityId::new("b".repeat(MAX_ENTITY_ID_BYTES + 1)), "bus"),
            Err(VirtualBusError::IdTooLong)
        );
        assert_eq!(
            registry.create(EntityId::new("bus"), "  "),
            Err(VirtualBusError::EmptyName)
        );
        assert_eq!(
            registry.create(
                EntityId::new("bus"),
                "x".repeat(MAX_VIRTUAL_BUS_NAME_CHARS + 1),
            ),
            Err(VirtualBusError::NameTooLong)
        );
        for index in 0..MAX_VIRTUAL_BUSES {
            registry
                .create(
                    EntityId::new(format!("bus-{index}")),
                    format!("Bus {index}"),
                )
                .unwrap();
        }
        assert_eq!(
            registry.create(EntityId::new("bus-overflow"), "Overflow"),
            Err(VirtualBusError::LimitReached)
        );
    }

    #[test]
    fn virtual_bus_registry_retains_bounded_driver_instance_identity() {
        let mut registry = VirtualBusRegistry::default();
        let id = EntityId::new("bus");
        registry.create(id.clone(), "Bus").unwrap();
        assert_eq!(
            registry.set_driver_instance_id(&id, "SWD\\AudioRouterVirtual\\bus"),
            Ok(())
        );
        assert_eq!(
            registry.list()[0].driver_instance_id(),
            Some("SWD\\AudioRouterVirtual\\bus")
        );

        let restored = VirtualBusRegistry::from_snapshots(registry.snapshots()).unwrap();
        assert_eq!(
            restored.list()[0].driver_instance_id(),
            Some("SWD\\AudioRouterVirtual\\bus")
        );
        assert_eq!(
            registry.set_driver_instance_id(&id, ""),
            Err(VirtualBusError::DriverInstanceIdInvalid)
        );
        assert_eq!(
            registry.set_driver_instance_id(
                &id,
                "x".repeat(MAX_VIRTUAL_BUS_DRIVER_INSTANCE_ID_CHARS + 1)
            ),
            Err(VirtualBusError::DriverInstanceIdTooLong)
        );
    }

    #[test]
    fn virtual_bus_route_registry_is_bounded_and_duplicate_safe() {
        let route = VirtualBusRoute {
            bus_id: EntityId::new("bus"),
            producer_session_id: EntityId::new("producer"),
            consumer_session_id: EntityId::new("consumer"),
        };
        let mut registry = VirtualBusRouteRegistry::new(vec![route.clone()]).unwrap();
        assert_eq!(registry.list(), std::slice::from_ref(&route));
        assert_eq!(
            registry.add(route.clone()),
            Err("duplicate virtual-bus route")
        );
        assert!(registry.remove(&route));
        assert!(!registry.remove(&route));
        assert!(VirtualBusRouteRegistry::new(
            (0..=MAX_VIRTUAL_BUS_ROUTES)
                .map(|index| VirtualBusRoute {
                    bus_id: EntityId::new(format!("bus-{index}")),
                    producer_session_id: EntityId::new("producer"),
                    consumer_session_id: EntityId::new("consumer"),
                })
                .collect(),
        )
        .is_err());
    }

    #[test]
    fn global_graph_accepts_one_writer_with_multiple_consumers() {
        let mut producer = session(vec![], vec![]);
        producer.id = EntityId::new("producer");
        let mut first_consumer = session(vec![], vec![]);
        first_consumer.id = EntityId::new("consumer-1");
        let mut second_consumer = session(vec![], vec![]);
        second_consumer.id = EntityId::new("consumer-2");
        let routes = vec![
            VirtualBusRoute {
                bus_id: EntityId::new("bus"),
                producer_session_id: EntityId::new("producer"),
                consumer_session_id: EntityId::new("consumer-1"),
            },
            VirtualBusRoute {
                bus_id: EntityId::new("bus"),
                producer_session_id: EntityId::new("producer"),
                consumer_session_id: EntityId::new("consumer-2"),
            },
        ];
        assert!(
            validate_global_graph(&[producer, first_consumer, second_consumer], &routes).is_ok()
        );
    }

    #[test]
    fn global_graph_rejects_conflicting_writers_and_known_cycles() {
        let mut first = session(vec![], vec![]);
        first.id = EntityId::new("first");
        let mut second = session(vec![], vec![]);
        second.id = EntityId::new("second");
        let routes = vec![
            VirtualBusRoute {
                bus_id: EntityId::new("bus"),
                producer_session_id: EntityId::new("first"),
                consumer_session_id: EntityId::new("second"),
            },
            VirtualBusRoute {
                bus_id: EntityId::new("bus"),
                producer_session_id: EntityId::new("second"),
                consumer_session_id: EntityId::new("first"),
            },
        ];
        let errors = validate_global_graph(&[first, second], &routes).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::DuplicateVirtualBusWriter { bus_id, .. } if bus_id == "bus"
        )));
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::Cycle { path } if path == "virtualBusRoutes"
        )));
    }

    #[test]
    fn rejects_oversized_entity_ids_before_graph_indexing() {
        let mut oversized_node = node(
            &"n".repeat(MAX_ENTITY_ID_BYTES + 1),
            NodeKind::Gain,
            PortDirection::Input,
        );
        oversized_node.id = EntityId::new("n".repeat(MAX_ENTITY_ID_BYTES + 1));
        let errors = validate_session(&session(vec![oversized_node], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "nodes[0].id"
                    && *requested == MAX_ENTITY_ID_BYTES + 1
                    && *maximum == MAX_ENTITY_ID_BYTES
        )));

        let mut oversized_session = session(vec![], vec![]);
        oversized_session.id = EntityId::new("s".repeat(MAX_ENTITY_ID_BYTES + 1));
        let errors = validate_global_graph(&[oversized_session], &[]).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, .. } if path == "id"
        )));
    }

    #[test]
    fn rejects_oversized_node_parameter_maps() {
        let mut gain = node("gain", NodeKind::Gain, PortDirection::Input);
        for index in 0..=MAX_PARAMETERS_PER_NODE {
            gain.parameters
                .insert(format!("parameter-{index}"), serde_json::json!(0));
        }
        let errors = validate_session(&session(vec![gain], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "nodes[0].parameters"
                    && *requested == MAX_PARAMETERS_PER_NODE + 1
                    && *maximum == MAX_PARAMETERS_PER_NODE
        )));
    }

    #[test]
    fn accepts_fully_populated_sixteen_band_eq_parameter_map() {
        let mut eq = node("eq", NodeKind::ParametricEq, PortDirection::Input);
        eq.parameters
            .insert("frequencyHz".into(), serde_json::json!(1000));
        eq.parameters.insert("q".into(), serde_json::json!(1));
        eq.parameters.insert("gainDb".into(), serde_json::json!(0));
        for index in 0..16 {
            eq.parameters
                .insert(format!("band{index}Enabled"), serde_json::json!(true));
            eq.parameters
                .insert(format!("band{index}Type"), serde_json::json!("peaking"));
            eq.parameters
                .insert(format!("band{index}FrequencyHz"), serde_json::json!(1000));
            eq.parameters
                .insert(format!("band{index}Q"), serde_json::json!(1));
            eq.parameters
                .insert(format!("band{index}GainDb"), serde_json::json!(0));
        }
        assert_eq!(eq.parameters.len(), 83);
        assert!(validate_session(&session(vec![eq], vec![])).is_ok());
    }

    #[test]
    fn rejects_oversized_node_parameter_names_without_echoing_them() {
        let mut gain = node("gain", NodeKind::Gain, PortDirection::Input);
        gain.parameters.insert(
            "p".repeat(MAX_PARAMETER_NAME_BYTES + 1),
            serde_json::json!(0),
        );
        let errors = validate_session(&session(vec![gain], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "nodes[0].parameters[0].name"
                    && *requested == MAX_PARAMETER_NAME_BYTES + 1
                    && *maximum == MAX_PARAMETER_NAME_BYTES
        )));
        assert!(format_validation_errors(&errors).len() < 256);
    }

    #[test]
    fn rejects_oversized_graph_labels_and_port_references_before_lookup() {
        let mut source = node("source", NodeKind::Gain, PortDirection::Input);
        source.name = "n".repeat(MAX_DISPLAY_NAME_BYTES + 1);
        source.ports[0].name = "p".repeat(MAX_PORT_NAME_BYTES + 1);
        let mut sink = node("sink", NodeKind::Mute, PortDirection::Output);
        sink.ports[0].name = "main".into();
        let mut edge = edge("edge", "source", "sink");
        edge.source_port = "r".repeat(MAX_PORT_NAME_BYTES + 1);
        let errors = validate_session(&session(vec![source, sink], vec![edge])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "nodes[0].name"
                    && *requested == MAX_DISPLAY_NAME_BYTES + 1
                    && *maximum == MAX_DISPLAY_NAME_BYTES
        )));
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "nodes[0].ports[0].name"
                    && *requested == MAX_PORT_NAME_BYTES + 1
                    && *maximum == MAX_PORT_NAME_BYTES
        )));
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "edges[0].sourcePort"
                    && *requested == MAX_PORT_NAME_BYTES + 1
                    && *maximum == MAX_PORT_NAME_BYTES
        )));
        assert!(format_validation_errors(&errors).len() < 512);
    }

    #[test]
    fn rejects_oversized_and_ambiguous_port_definitions() {
        let mut gain = node("gain", NodeKind::Gain, PortDirection::Input);
        gain.ports = (0..=MAX_PORTS_PER_NODE)
            .map(|index| Port {
                name: if index < 2 {
                    "duplicate".into()
                } else {
                    format!("port-{index}")
                },
                direction: PortDirection::Input,
                channels: 1,
            })
            .collect();
        let errors = validate_session(&session(vec![gain], vec![])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "nodes[0].ports"
                    && *requested == MAX_PORTS_PER_NODE + 1
                    && *maximum == MAX_PORTS_PER_NODE
        )));
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::DuplicateId { path, id }
                if path == "nodes[0].ports[1].name" && id == "duplicate"
        )));
    }

    #[test]
    fn rejects_oversized_edge_matrices_before_dangling_node_lookup() {
        let mut oversized = edge("edge", "missing-source", "missing-destination");
        oversized.matrix = vec![1.0; MAX_CHANNEL_MATRIX_COEFFICIENTS + 1];
        let errors = validate_session(&session(vec![], vec![oversized])).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "edges[0].matrix"
                    && *requested == MAX_CHANNEL_MATRIX_COEFFICIENTS + 1
                    && *maximum == MAX_CHANNEL_MATRIX_COEFFICIENTS
        )));
    }

    #[test]
    fn rejects_oversized_session_display_names() {
        let mut imported = session(vec![], vec![]);
        imported.name = "s".repeat(MAX_DISPLAY_NAME_BYTES + 1);
        let errors = validate_session(&imported).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum }
                if path == "name"
                    && *requested == MAX_DISPLAY_NAME_BYTES + 1
                    && *maximum == MAX_DISPLAY_NAME_BYTES
        )));
    }

    #[test]
    fn graph_store_global_validation_rejects_unknown_session() {
        let mut store = GraphStore::default();
        let mut known = session(vec![], vec![]);
        known.id = EntityId::new("known");
        store.insert_session(known).unwrap();
        let routes = [VirtualBusRoute {
            bus_id: EntityId::new("bus"),
            producer_session_id: EntityId::new("known"),
            consumer_session_id: EntityId::new("missing"),
        }];
        let errors = store.validate_global_graph(&routes).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::MissingSession { id, .. } if id == "missing"
        )));
    }

    #[test]
    fn global_graph_rejects_empty_bus_ids_and_aggregate_budget_overflow() {
        let full = |id: &str| {
            let mut value = session(
                (0..MAX_NODES_PER_SESSION)
                    .map(|index| {
                        node(
                            &format!("{id}-{index}"),
                            NodeKind::Gain,
                            PortDirection::Input,
                        )
                    })
                    .collect(),
                vec![],
            );
            value.id = EntityId::new(id);
            value
        };
        let mut sessions = vec![full("first"), full("second")];
        for index in 2..MAX_NODES_GLOBAL / MAX_NODES_PER_SESSION {
            sessions.push(full(&format!("full-{index}")));
        }
        let mut third = session(
            vec![node("third", NodeKind::Gain, PortDirection::Input)],
            vec![],
        );
        third.id = EntityId::new("third");
        sessions.push(third);
        let route = VirtualBusRoute {
            bus_id: EntityId::new(""),
            producer_session_id: EntityId::new("first"),
            consumer_session_id: EntityId::new("second"),
        };
        let errors = validate_global_graph(&sessions, &[route]).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::LimitExceeded { path, requested, maximum: MAX_NODES_GLOBAL }
                if path == "global.nodes" && *requested == MAX_NODES_GLOBAL + 1
        )));
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::EmptyId { path } if path == "virtualBusRoutes[0].busId"
        )));
    }

    #[test]
    fn virtual_bus_registry_force_release_preserves_generation_safety() {
        let mut registry = VirtualBusRegistry::default();
        let id = EntityId::new("bus-1");
        let owner = EntityId::new("session-a");
        let replacement = EntityId::new("session-b");
        registry.create(id.clone(), "Desktop").unwrap();
        let generation = registry.acquire_lease(&id, owner.clone()).unwrap();
        registry.force_release_lease(&id).unwrap();
        let replacement_generation = registry.acquire_lease(&id, replacement.clone()).unwrap();
        assert!(replacement_generation > generation);
        assert_eq!(
            registry.release_lease(&id, &owner, generation),
            Err(VirtualBusError::NotOwner)
        );
        registry
            .release_lease(&id, &replacement, replacement_generation)
            .unwrap();
    }

    #[test]
    fn graph_store_rejects_stale_commit_and_replays_idempotently() {
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let mut store = GraphStore::default();
        store.insert_session(original.clone()).unwrap();
        let mut candidate = original.clone();
        candidate.name = "updated".into();
        let plan = store.plan_graph(&original.id, 0, candidate).unwrap();
        assert_eq!(
            store.commit_graph(&plan, 0, &"k".repeat(MAX_ENTITY_ID_BYTES + 1)),
            Err(StoreError::IdempotencyKeyTooLong)
        );
        let committed = store.commit_graph(&plan, 0, "operation-1").unwrap();
        assert_eq!(committed.revision, 1);
        assert!(!committed.idempotent_replay);
        assert_eq!(
            store.commit_graph(&plan, 0, "operation-1"),
            Ok(CommitResult {
                session_id: original.id.clone(),
                revision: 1,
                idempotent_replay: true
            })
        );
        let mut second = store.session(&original.id).unwrap().clone();
        second.name = "second".into();
        let second_plan = store.plan_graph(&original.id, 1, second).unwrap();
        assert_eq!(
            store.commit_graph(&second_plan, 0, "operation-2"),
            Err(StoreError::RevisionConflict {
                expected: 0,
                actual: 1
            })
        );
    }

    #[test]
    fn graph_store_bounds_in_memory_idempotency_results_fifo() {
        let mut store = GraphStore::default();
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        store.insert_session(original.clone()).unwrap();

        let mut newest_plan = None;
        for revision in 0..=MAX_GRAPH_IDEMPOTENCY_RESULTS {
            let mut candidate = store.session(&original.id).unwrap().clone();
            candidate.name = format!("revision-{revision}");
            let plan = store
                .plan_graph(&original.id, revision as u64, candidate)
                .unwrap();
            store
                .commit_graph(&plan, revision as u64, &format!("operation-{revision}"))
                .unwrap();
            newest_plan = Some(plan);
        }

        assert_eq!(
            store.commit_graph(&EntityId::new("missing-plan"), 0, "operation-0"),
            Err(StoreError::PlanNotFound)
        );

        let replay = store
            .commit_graph(
                &newest_plan.unwrap(),
                MAX_GRAPH_IDEMPOTENCY_RESULTS as u64,
                &format!("operation-{}", MAX_GRAPH_IDEMPOTENCY_RESULTS),
            )
            .unwrap();
        assert!(replay.idempotent_replay);
    }

    #[test]
    fn graph_store_enforces_global_node_budget_with_replacement_accounting() {
        let make_session = |id: &str, count: usize| {
            let mut value = session(
                (0..count)
                    .map(|index| {
                        node(
                            &format!("{id}-{index}"),
                            NodeKind::Gain,
                            PortDirection::Output,
                        )
                    })
                    .collect(),
                vec![],
            );
            value.id = EntityId::new(id);
            value
        };
        let mut store = GraphStore::default();
        store
            .insert_session(make_session("one", MAX_NODES_PER_SESSION))
            .unwrap();
        for index in 1..MAX_NODES_GLOBAL / MAX_NODES_PER_SESSION {
            let id = format!("full-{index}");
            store
                .insert_session(make_session(&id, MAX_NODES_PER_SESSION))
                .unwrap();
        }
        let error = store.insert_session(make_session("three", 1)).unwrap_err();
        assert!(matches!(
            error,
            StoreError::InvalidGraph(errors)
                if matches!(errors.as_slice(), [ValidationError::LimitExceeded { path, maximum: MAX_NODES_GLOBAL, .. }] if path == "global.nodes")
        ));
        store.insert_session(make_session("one", 1)).unwrap();
        assert_eq!(
            store.sessions(100).len(),
            MAX_NODES_GLOBAL / MAX_NODES_PER_SESSION
        );
    }

    #[test]
    fn graph_store_bounds_total_sessions_and_allows_replacement() {
        let mut store = GraphStore::default();
        for index in 0..MAX_SESSIONS_GLOBAL {
            let mut value = session(vec![], vec![]);
            value.id = EntityId::new(format!("empty-{index}"));
            store.insert_session(value).unwrap();
        }
        let mut overflow = session(vec![], vec![]);
        overflow.id = EntityId::new("overflow");
        assert!(matches!(
            store.insert_session(overflow),
            Err(StoreError::InvalidGraph(errors))
                if matches!(errors.as_slice(), [ValidationError::LimitExceeded { path, requested, maximum }]
                    if path == "global.sessions"
                        && *requested == MAX_SESSIONS_GLOBAL + 1
                        && *maximum == MAX_SESSIONS_GLOBAL)
        ));

        let mut replacement = session(vec![], vec![]);
        replacement.id = EntityId::new("empty-0");
        store.insert_session(replacement).unwrap();
        assert_eq!(store.sessions(500).len(), MAX_SESSIONS_GLOBAL);
    }

    #[test]
    fn restoring_history_applies_global_budget_transactionally() {
        let make_session = |id: &str, count: usize| {
            let mut value = session(
                (0..count)
                    .map(|index| {
                        node(
                            &format!("{id}-{index}"),
                            NodeKind::Gain,
                            PortDirection::Output,
                        )
                    })
                    .collect(),
                vec![],
            );
            value.id = EntityId::new(id);
            value
        };
        let mut store = GraphStore::default();
        store
            .insert_session(make_session("existing", MAX_NODES_PER_SESSION))
            .unwrap();
        for index in 1..MAX_NODES_GLOBAL / MAX_NODES_PER_SESSION {
            let id = format!("full-{index}");
            store
                .insert_session(make_session(&id, MAX_NODES_PER_SESSION))
                .unwrap();
        }
        let error = store
            .restore_history(vec![make_session("restored", 1)])
            .unwrap_err();
        assert!(matches!(
            error,
            StoreError::InvalidGraph(errors)
                if matches!(errors.as_slice(), [ValidationError::LimitExceeded { path, maximum: MAX_NODES_GLOBAL, .. }] if path == "global.nodes")
        ));
        assert!(store.session(&EntityId::new("restored")).is_none());
        assert_eq!(
            store
                .session(&EntityId::new("existing"))
                .unwrap()
                .nodes
                .len(),
            MAX_NODES_PER_SESSION
        );
    }

    #[test]
    fn graph_store_rejects_idempotency_key_reuse_for_another_plan() {
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let mut store = GraphStore::default();
        store.insert_session(original.clone()).unwrap();
        let mut first_candidate = original.clone();
        first_candidate.name = "first".into();
        let first_plan = store.plan_graph(&original.id, 0, first_candidate).unwrap();
        store.commit_graph(&first_plan, 0, "same-key").unwrap();
        let mut second_candidate = store.session(&original.id).unwrap().clone();
        second_candidate.name = "second".into();
        let second_plan = store.plan_graph(&original.id, 1, second_candidate).unwrap();
        assert_eq!(
            store.commit_graph(&second_plan, 1, "same-key"),
            Err(StoreError::IdempotencyConflict)
        );
    }

    #[test]
    fn graph_store_returns_newest_bounded_revision_history() {
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let mut store = GraphStore::default();
        store.insert_session(original.clone()).unwrap();
        let mut candidate = original.clone();
        candidate.name = "updated".into();
        let plan = store.plan_graph(&original.id, 0, candidate).unwrap();
        store.commit_graph(&plan, 0, "history-1").unwrap();
        let history = store.history(&original.id, 1);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].revision, 1);
        assert_eq!(history[0].name, "updated");
    }

    #[test]
    fn graph_store_bounds_pending_plans_and_prunes_expired_entries() {
        let mut store = GraphStore::default();
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        store.insert_session(original.clone()).unwrap();
        let mut first = None;
        for _ in 0..MAX_PENDING_GRAPH_PLANS {
            let id = store
                .plan_graph_with_ttl(
                    &original.id,
                    0,
                    original.clone(),
                    std::time::Duration::from_secs(60),
                )
                .unwrap();
            first.get_or_insert(id);
        }
        // PLAN-1: a full inventory drops its oldest plan, not the new one.
        let newest = store.plan_graph(&original.id, 0, original.clone()).unwrap();
        assert_eq!(store.plans.len(), MAX_PENDING_GRAPH_PLANS);
        assert!(store.plan_candidate(&first.unwrap()).is_none());
        assert!(store.plan_candidate(&newest).is_some());

        let mut expired_store = GraphStore::default();
        expired_store.insert_session(original.clone()).unwrap();
        expired_store
            .plan_graph_with_ttl(&original.id, 0, original.clone(), std::time::Duration::ZERO)
            .unwrap();
        let original_id = original.id.clone();
        assert!(expired_store.plan_graph(&original_id, 0, original).is_ok());
    }

    #[test]
    fn a_full_inventory_drops_stale_plans_before_live_ones_and_a_late_commit_still_conflicts() {
        let mut store = GraphStore::default();
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let mut other = original.clone();
        other.id = EntityId::new("other-session");
        store.insert_session(original.clone()).unwrap();
        store.insert_session(other.clone()).unwrap();
        // Older live plans of one session, then newer plans of another that
        // a commit makes stale.
        let live: Vec<_> = (0..50)
            .map(|_| store.plan_graph(&other.id, 0, other.clone()).unwrap())
            .collect();
        let later: Vec<_> = (0..50)
            .map(|_| store.plan_graph(&original.id, 0, original.clone()).unwrap())
            .collect();
        store.commit_graph(&later[0], 0, "key").unwrap();
        // A client holding another old plan still hears "revision conflict".
        assert!(matches!(
            store.commit_graph(&later[1], 0, "late-key"),
            Err(StoreError::RevisionConflict { .. })
        ));
        // The commit and the conflicting commit each consumed their plan; the
        // 48 other stale plans stay until room is needed.
        assert_eq!(store.plans.len(), 98);
        assert!(store.plan_candidate(&later[2]).is_some());
        let mut newest = None;
        for _ in 0..3 {
            newest = Some(store.plan_graph(&other.id, 0, other.clone()).unwrap());
        }
        for id in &live {
            assert!(store.plan_candidate(id).is_some(), "older live plans stay");
        }
        assert!(store.plan_candidate(&newest.unwrap()).is_some());
        assert!(
            store.plan_candidate(&later[2]).is_none(),
            "stale plans were dropped to make room"
        );
        assert_eq!(store.plans.len(), 53, "50 older + 3 new live plans");
    }

    #[test]
    fn graph_store_rejects_plan_id_counter_exhaustion_without_mutation() {
        let mut store = GraphStore::default();
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        store.insert_session(original.clone()).unwrap();
        store.next_plan = u64::MAX;
        let original_id = original.id.clone();

        assert_eq!(
            store.plan_graph(&original_id, 0, original),
            Err(StoreError::PlanLimitReached)
        );
        assert_eq!(store.next_plan, u64::MAX);
        assert!(store.plans.is_empty());
    }

    #[test]
    fn graph_store_drops_oldest_snapshots_past_retention_bound() {
        let mut store = GraphStore::default();
        for revision in 0..=100 {
            let mut snapshot = session(
                vec![
                    node("in", NodeKind::PhysicalInput, PortDirection::Output),
                    node("out", NodeKind::PhysicalOutput, PortDirection::Input),
                ],
                vec![edge("e", "in", "out")],
            );
            snapshot.revision = revision;
            snapshot.name = format!("revision-{revision}");
            store.insert_session(snapshot).unwrap();
        }
        let history = store.history(&EntityId::new("session"), 500);
        assert_eq!(history.len(), 100);
        assert_eq!(history.first().unwrap().revision, 100);
        assert_eq!(history.last().unwrap().revision, 1);
    }

    #[test]
    fn expired_plan_cannot_mutate_session() {
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let mut store = GraphStore::default();
        store.insert_session(original.clone()).unwrap();
        let plan = store
            .plan_graph_with_ttl(&original.id, 0, original.clone(), std::time::Duration::ZERO)
            .unwrap();
        assert_eq!(
            store.commit_graph(&plan, 0, "expired"),
            Err(StoreError::PlanExpired)
        );
        assert_eq!(store.session(&original.id).unwrap().revision, 0);
    }

    #[test]
    fn session_json_round_trip_preserves_contract_shape() {
        let original = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        let encoded = serde_json::to_string_pretty(&original).unwrap();
        assert!(encoded.contains("physicalInput"));
        assert!(encoded.contains("sourceNode"));
        let decoded: Session = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn checked_fixture_deserializes_and_validates() {
        let fixture: Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        assert_eq!(fixture.id.as_str(), "session-fixture");
        assert!(validate_session(&fixture).is_ok());
    }

    #[test]
    fn rejects_unknown_session_schema_versions_before_graph_validation() {
        let mut session = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        session.schema_version = CURRENT_SESSION_SCHEMA_VERSION + 1;

        let errors = validate_session(&session).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::UnsupportedSchemaVersion {
                path,
                version: 2,
                supported: 1
            } if path == "schemaVersion"
        )));
    }

    #[test]
    fn rejects_unknown_node_type_versions_against_registry() {
        let mut session = session(
            vec![
                node("in", NodeKind::PhysicalInput, PortDirection::Output),
                node("out", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            vec![edge("e", "in", "out")],
        );
        session.nodes[0].type_version = 2;

        let errors = validate_session(&session).unwrap_err();
        assert!(errors.iter().any(|error| matches!(
            error,
            ValidationError::UnsupportedNodeTypeVersion {
                path,
                kind: NodeKind::PhysicalInput,
                version: 2,
                supported: 1
            } if path == "nodes[0].typeVersion"
        )));
    }

    #[test]
    fn validation_errors_are_readable_and_include_field_paths() {
        let error = ValidationError::InvalidParameter {
            path: "nodes[0].parameters.gainDb".into(),
        };
        assert_eq!(
            error.to_string(),
            "nodes[0].parameters.gainDb: parameter is invalid"
        );
        assert_eq!(
            format_validation_errors(&[
                error,
                ValidationError::Cycle {
                    path: "edges".into(),
                },
            ]),
            "nodes[0].parameters.gainDb: parameter is invalid; edges: graph contains a cycle"
        );
    }

    #[test]
    fn method_discovery_classifies_permissions_and_side_effects() {
        let plan = API_METHODS
            .iter()
            .find(|method| method.name == "graph.plan")
            .unwrap();
        assert_eq!(plan.permission, PermissionScope::GraphWrite);
        assert_eq!(plan.side_effect, SideEffectClass::PlanOnly);
        let describe = API_METHODS
            .iter()
            .find(|method| method.name == "system.describe")
            .unwrap();
        assert_eq!(describe.side_effect, SideEffectClass::ReadOnly);
        let start = API_METHODS
            .iter()
            .find(|method| method.name == "session.start")
            .unwrap();
        assert_eq!(start.side_effect, SideEffectClass::ExternalOperation);
    }

    /// Cable nodes carry up to 8 channels (a direct multichannel cable
    /// route); every other node stays mono or stereo.
    #[test]
    fn cable_ports_allow_eight_channels_and_full_matrices() {
        let cable = |id: &str, kind, direction, channels| {
            let mut node = node(id, kind, direction);
            node.ports[0].channels = channels;
            if kind != NodeKind::Gain {
                let bus = if direction == PortDirection::Output {
                    "cable-a"
                } else {
                    "cable-b"
                };
                node.parameters
                    .insert("busId".into(), serde_json::json!(bus));
            }
            node
        };
        let route = |source_channels: u8, sink_channels: u8| {
            let mut link = edge("e", "in", "out");
            link.matrix = vec![0.0; usize::from(source_channels) * usize::from(sink_channels)];
            session(
                vec![
                    cable(
                        "in",
                        NodeKind::VirtualRenderSource,
                        PortDirection::Output,
                        source_channels,
                    ),
                    cable(
                        "out",
                        NodeKind::VirtualCaptureSink,
                        PortDirection::Input,
                        sink_channels,
                    ),
                ],
                vec![link],
            )
        };
        assert_eq!(
            validate_session(&route(8, 8)).err(),
            None,
            "8 × 8 identity-sized matrix"
        );
        assert!(validate_session(&route(8, 2)).is_ok(), "7.1 down to stereo");
        assert!(validate_session(&route(2, 8)).is_ok(), "stereo up to 8");
        assert!(
            validate_session(&route(9, 2)).is_err(),
            "more than the driver's 8"
        );
        let mut wrong = route(8, 8);
        wrong.edges[0].matrix.pop();
        assert!(
            validate_session(&wrong).is_err(),
            "matrix must be destination × source"
        );
        // A processing node stays at most stereo.
        let gain = cable("gain", NodeKind::Gain, PortDirection::Input, 3);
        assert!(matches!(
            validate_session(&session(vec![gain], vec![]))
                .unwrap_err()
                .as_slice(),
            [ValidationError::InvalidChannels { channels: 3, .. }]
        ));
    }
}

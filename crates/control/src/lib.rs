//! Portable control-plane façade for M01.
//!
//! Transport, authorization, and durable storage are deliberately separate
//! follow-up layers. This façade proves that all adapters can share one domain
//! authority and that unsupported audio capabilities are discoverable.

// The discovery document's JSON schemas are large `json!` literals.
#![recursion_limit = "256"]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use audiorouter_domain::{
    format_validation_errors, inspect_routes, node_registry, validate_session, ApiMethodSpec,
    CrashRecoveryTracker, EntityId, EventLog, EventReplayError, FakeRuntime, GraphStore, NodeKind,
    PermissionScope, PortDirection, RecoveryDecision, RecoveryMode, RuntimeError, RuntimeState,
    Session, VirtualBusRegistry, VirtualBusRouteRegistry, API_METHODS,
};
use audiorouter_engine::{
    AudioBlock, AudioTap, AudioTapSet, DecodedAudio, RealtimePluginProcessor, RecorderTapBindings,
    RuntimeGeneration, VirtualBusBridgeSet, VirtualBusBridgeSetError,
};
use audiorouter_protocol::{
    decode_rpc_frame, encode_frame, FrameError, JsonRpcRequest, JsonRpcResponse, RpcMessage,
    MAX_METHOD_NAME_BYTES, MAX_REQUEST_ID_BYTES,
};
use audiorouter_recording::{
    BufferedFlacRecorder, Mp3Recorder, PathPolicyError, RecorderController, RecorderState,
    RecordingChunk, RecordingError, RecordingPathPolicy, RecordingQueue, SegmentedWavRecorder,
    StreamingFlacRecorder, StreamingFlacWriter, WavFormat, WavRecorder, WavWriter,
};
use audiorouter_storage::{
    GraphPlanRecord, RecordingRecord, Storage, StorageError, GRAPH_PLAN_RETENTION_SECONDS,
    MAX_PENDING_PLAN_RECORDS, MAX_RECORDING_ID_BYTES, MAX_RECORDING_LIST_ITEMS,
};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod compare;
mod goals;
mod network_log;
mod obs;
pub mod os_transition;
mod saved_versions;
mod siege_round;
mod simple;
mod threaded_recorder;
mod tool_presets;

// Control-plane domains. Each module adds its own `impl ControlPlane` block.
// The globs re-export public items at the crate root and let sibling
// modules reach crate-internal helpers through their `use super::*`.
mod api_output_schema;
mod api_schema;
mod app_inventory;
mod audio_media;
mod audio_service;
#[cfg(windows)]
mod audio_thread;
mod authorization;
#[cfg(test)]
mod bounded_fuzz_tests;
#[cfg(all(test, windows))]
mod bypassed_cards_tests;
mod cable_maintenance;
mod cable_routes;
mod catalog;
#[cfg(all(test, windows))]
mod configuration_review_tests;
#[cfg(test)]
mod contract_cases;
#[cfg(test)]
mod contract_tests;
#[cfg(all(test, windows))]
mod device_recovery_tests;
#[cfg(test)]
mod device_table_tests;
mod dispatch_methods;
#[cfg(test)]
mod edit_sequence_tests;
#[cfg(test)]
mod edit_soak_tests;
#[cfg(test)]
mod fake_devices;
mod graph;
#[cfg(test)]
mod graph_scale_tests;
mod input_silence;
#[cfg(all(test, windows))]
mod live_save_worker_tests;
mod mcp_verification;
mod midi;
mod native_application;
mod native_bindings;
mod native_dispatch;
mod native_paths;
mod native_workers;
mod network;
mod network_paths;
mod persistence;
mod pipeline_watch;
mod pipeline_watch_service;
mod plugin_depth;
mod plugins;
#[cfg(test)]
mod prepare_answer_tests;
#[cfg(test)]
mod recorder_play_tests;
mod recorder_workers;
mod recording;
mod recording_library;
mod refusals;
#[cfg(test)]
mod refusals_tests;
mod safety;
#[cfg(test)]
mod service_timing_tests;
mod sessions;
#[cfg(test)]
mod settings_matrix_tests;
mod setup_check;
mod sound_library;
mod soundboard;
mod status;
#[cfg(test)]
mod test_support;
mod virtual_cable;
mod virtual_devices;
mod worker_choice;

use api_output_schema::*;
pub use api_schema::*;

/// Process start-up step for a process that hosts a control plane and so
/// serves audio: keep the 1 ms timer request effective while the process is
/// hidden. Returns the outcome's label (`applied`, `refused`, `notWindows`);
/// a refusal is not fatal.
pub fn opt_out_of_timer_throttling() -> &'static str {
    #[cfg(windows)]
    return audiorouter_windows_audio::opt_out_of_timer_throttling().label();
    #[cfg(not(windows))]
    "notWindows"
}
use audio_media::*;
pub use audio_service::*;
pub use authorization::*;
use cable_routes::*;
use catalog::*;
use graph::*;
pub use mcp_verification::{McpVerificationReply, McpVerificationStatus};
pub use native_application::*;
pub use native_paths::*;
use network::*;
pub use network_paths::{is_network_path, network_location_parameter};
use persistence::*;
pub use recorder_workers::*;
use recording::*;
use sessions::*;
use virtual_devices::*;

use os_transition::{plan_os_transition, OsTransition};

/// Pause between audio service passes while a long handler's work runs on a
/// helper thread (see `ControlPlane::while_servicing_audio`). Matches the
/// backend loop's 1 ms interval, well below a 10 ms WASAPI period.
const AUDIO_SERVICE_PASS_DURING_WORK: std::time::Duration = std::time::Duration::from_millis(1);

const MUTATION_RATE_PER_SECOND: f64 = 20.0;
const MUTATION_BURST: f64 = 40.0;
const MAX_MUTATION_BUCKETS: usize = 256;
const MUTATION_BUCKET_RETENTION: Duration = Duration::from_secs(10 * 60);
const MAX_CONTROL_VALUE_DEPTH: usize = 32;
/// State IDs of plugin states captured automatically (editor close, Stop);
/// only these are replaced by the next capture of the same node.
const AUTOMATIC_PLUGIN_STATE_PREFIX: &str = "plugin-autostate-";
pub const MAX_CONTROL_STRING_BYTES: usize = 4096;

/// Methods only the desktop window may call, whatever scopes a grant holds:
/// device consent, and the cable maintenance window the shell opens around
/// its own elevated driver helper (decision 6).
pub const WINDOW_ONLY_METHODS: &[&str] = &[
    "devices.setAccess",
    "virtualCable.beginMaintenance",
    "virtualCable.endMaintenance",
];
const MAX_CONTROL_VALUE_COUNT: usize = 65_536;
const MAX_EVENT_SUBSCRIPTION_ITEMS: usize = 500;
const MAX_SESSION_LIST_ITEMS: usize = 500;
const MAX_GRAPH_HISTORY_ITEMS: usize = 100;
const MAX_REVISION_CURSOR_BYTES: usize = 20;
const MAX_GRAPH_DIFF_ITEMS: usize = 3;
const MAX_GRAPH_AFFECTED_DESTINATIONS: usize = audiorouter_domain::MAX_NODES_PER_SESSION;
const MAX_DEVICE_LIST_ITEMS: usize = 500;
const APPLICATION_CAPTURE_LIVENESS_POLL: Duration = Duration::from_secs(1);
const APPLICATION_CAPTURE_RETRY_MIN: Duration = Duration::from_secs(1);
const APPLICATION_CAPTURE_RETRY_MAX: Duration = Duration::from_secs(5);
const MAX_VIRTUAL_DEVICE_LIST_ITEMS: usize = 500;
const MAX_PROCESSOR_CATALOG_ITEMS: usize = 32;

/// Maximum simultaneously armed/active recorder controllers across sessions.
const MAX_ACTIVE_RECORDERS: usize = audiorouter_engine::MAX_AUDIO_TAPS;
/// Maximum number of bounded queue-drain passes a recorder finalization may
/// perform. A producer that keeps refilling a queue must not make a stop
/// operation loop forever; the caller receives a recoverable finalization
/// error and the recorder remains owned by the worker.
const MAX_RECORDER_FINALIZATION_PASSES: usize = 4096;
/// Two seconds of 128-frame quanta at 48 kHz (REC-08 default queue depth).
const ONE_CLICK_RECORDER_QUEUE_CHUNKS: usize = {
    let chunks = 2 * 48_000 / audiorouter_engine::PROCESSING_QUANTUM_FRAMES;
    if chunks > audiorouter_recording::MAX_RECORDING_QUEUE_CHUNKS {
        audiorouter_recording::MAX_RECORDING_QUEUE_CHUNKS
    } else {
        chunks
    }
};
/// Maximum number of queued recorder chunks drained per native pump and per
/// attached worker. This keeps recording I/O bounded per control request.
const MAX_RECORDER_PUMP_CHUNKS: usize = 4;
const MAX_RESPONSE_BANDS: usize = audiorouter_dsp::PARAMETRIC_EQ_BANDS;
const MAX_RESPONSE_FREQUENCIES: usize = 256;
const MAX_MEMORY_OPERATION_OUTCOMES: usize = 100;
/// Maximum number of distinct plugin scan roots retained for `plugins.list`.
const MAX_PLUGIN_INVENTORY_ROOTS: usize = 64;
const MAX_PLAN_REQUIRED_SCOPES: usize = 1;
const MAX_PLAN_WARNINGS: usize = 1;
const AUDIO_UPLOAD_CHUNK_BYTES: usize = 192 * 1024;
const AUDIO_UPLOAD_TTL: Duration = Duration::from_secs(30 * 60);
const STATE_CATEGORIES: [&str; 26] = [
    "session.created",
    "session.deleted",
    "session.selectionChanged",
    "graph.committed",
    "runtime.crashed",
    "runtime.started",
    "runtime.activated",
    "runtime.stopped",
    "devices.changed",
    "devices.bindingInvalidated",
    "recovery.safeModeCleared",
    "privacy.muteEnabled",
    "privacy.muteDisabled",
    "virtualDevice.changed",
    "virtualBridge.failed",
    "virtualBridge.expired",
    "recorder.changed",
    "recording.metadataChanged",
    "recording.renamed",
    "recording.entryRemoved",
    "recording.recycled",
    "application.captureStateChanged",
    "runtime.recovered",
    "runtime.recoveryFailed",
    "runtime.previewStopped",
    "comparison.restoreFailed",
];
const APPLICATION_SNAPSHOT_TTL: std::time::Duration = std::time::Duration::from_millis(100);
#[allow(
    clippy::expect_used,
    reason = "Fixed nonzero capacities and the engine quantum are constructor constants, never request data; exercised by every control-plane construction test."
)]
fn default_virtual_bridges() -> VirtualBusBridgeSet {
    VirtualBusBridgeSet::new(8, 2, audiorouter_engine::PROCESSING_QUANTUM_FRAMES)
        .expect("valid default virtual bridge collection")
}
const VIRTUAL_DEVICE_PLAN_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ControlError {
    /// A named backend invariant failed; never includes request data.
    Internal(&'static str),
    InvalidRequest(String),
    Audio {
        code: &'static str,
        operation: Option<&'static str>,
        hresult: u32,
        retryable: bool,
        remediation: &'static str,
        message: String,
        /// Exact endpoint IDs the failed operation was opening, reported as
        /// `resourceIds` so clients can name the device (never logged).
        resource_ids: Vec<String>,
    },
    PluginScan(audiorouter_plugin_host::ScanError),
    /// One node cannot play as configured (for example its audio file is
    /// gone). Reported with `fieldPath` `nodes/<id>` and the node in
    /// `resourceIds`, so clients can point at it on the canvas.
    NodeNotReady {
        node_id: String,
        message: String,
    },
    /// The session cannot play, for reasons that name the cards at fault
    /// (`refusals.rs`). `message` is the sentence a script or assistant reads;
    /// the reasons travel in `error.data.reasons`. Reported like an invalid
    /// request, with the existing `invalidRequest` code.
    Refused {
        reasons: Vec<audiorouter_engine::refusal_reason::RefusalReason>,
        message: String,
    },
    /// The saved change cannot be applied to the playing graph without a
    /// Stop and Play. The old route is still playing and intact; distinct
    /// from a failed preparation, which must never stop it.
    RestartRequired(String),
    /// A commit that requires its session stopped met a running one. The
    /// stable code lets an adapter retry after the user stops it, without
    /// reading the sentence.
    SessionNotStopped,
    EnrollmentVersionConflict,
    IdempotencyConflict,
    /// The same-key request was recorded by an earlier backend lifetime, and
    /// its outcome claims a runtime state this process cannot honour (a route
    /// that played, a recording that ran). The side effect is not repeated and
    /// the recorded result is not returned; the caller sends a new request.
    IdempotencyExpired(&'static str),
    Store(audiorouter_domain::StoreError),
    Json(String),
    Storage(String),
    CorruptDatabase(String),
}

/// Plain sentences for every caller (REST scripts, assistants, the window).
/// The stable machine code is `error.data.code`; never branch on this text.
impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(invariant) => write!(
                f,
                "AudioRouter hit an internal error ({invariant}); try again, and restart AudioRouter if it repeats."
            ),
            Self::InvalidRequest(message)
            | Self::RestartRequired(message)
            | Self::Audio { message, .. }
            | Self::NodeNotReady { message, .. }
            | Self::Refused { message, .. } => write!(f, "{message}"),
            Self::SessionNotStopped => {
                write!(f, "This graph commit requires its session to be stopped.")
            }
            Self::EnrollmentVersionConflict => write!(
                f,
                "These client permissions changed after they were loaded; reload them before authorizing."
            ),
            Self::PluginScan(error) => match error {
                audiorouter_plugin_host::ScanError::InvalidRoot => {
                    write!(f, "The plugin folder does not exist or is not a folder.")
                }
                audiorouter_plugin_host::ScanError::TooManyCandidates => {
                    write!(f, "The plugin folder holds too many files to scan; choose a narrower folder.")
                }
                audiorouter_plugin_host::ScanError::TooManyDirectories => {
                    write!(f, "The plugin folder has too many subfolders to scan; choose a narrower folder.")
                }
                audiorouter_plugin_host::ScanError::Cancelled => write!(f, "The plugin scan was cancelled."),
                audiorouter_plugin_host::ScanError::DeadlineExceeded => {
                    write!(f, "The plugin scan took too long and was stopped; retry it.")
                }
                audiorouter_plugin_host::ScanError::Io(message) => {
                    write!(f, "The plugin folder could not be read: {message}")
                }
            },
            Self::IdempotencyConflict => write!(
                f,
                "This idempotency key was already used for a different request; use a new key for a new request."
            ),
            Self::IdempotencyExpired(reason) => write!(
                f,
                "AudioRouter restarted since this request, so {reason}"
            ),
            Self::Store(error) => write!(f, "{error}"),
            Self::Json(message) => write!(f, "AudioRouter could not read or write JSON: {message}"),
            Self::Storage(message) => {
                write!(f, "The AudioRouter database could not be read or written: {message}")
            }
            Self::CorruptDatabase(message) => write!(
                f,
                "The AudioRouter database is damaged ({message}); open a backup or restore into a new database."
            ),
        }
    }
}

fn audio_control_error(error: audiorouter_windows_audio::AudioError) -> ControlError {
    ControlError::Audio {
        code: error.kind().code(),
        operation: error.operation(),
        hresult: error.hresult(),
        retryable: error.is_retryable(),
        remediation: error.remediation(),
        message: error.to_string(),
        resource_ids: Vec::new(),
    }
}

/// Device rates the multi-path engine accepts. Its graph runs at
/// `INTERNAL_SAMPLE_RATE_HZ`; other rates are opened at that rate and
/// resampled by the Windows audio engine (CAP-14, 44.1/96 kHz devices).
fn multi_path_rate_supported(sample_rate_hz: u32) -> bool {
    (8_000..=192_000).contains(&sample_rate_hz)
}

/// The most channels an output device may have. A stereo route plays on its
/// first two (front left/right) and the rest stay silent (decision A4). One
/// value for every worker: the render client owns it.
pub(crate) const MAX_OUTPUT_DEVICE_CHANNELS: u16 = audiorouter_windows_audio::MAX_RENDER_CHANNELS;

/// Shared output eligibility for native preparation and setup checks (UI-27).
/// Whether Play can send a stereo route to an output device: IEEE float32,
/// stereo or wider (the render client widens each frame, owner decision A4,
/// 2026-11-27), at a supported rate. Mono output devices stay refused.
fn output_format_supported(is_float32: bool, channels: u16, sample_rate_hz: u32) -> bool {
    is_float32
        && (2..=MAX_OUTPUT_DEVICE_CHANNELS).contains(&channels)
        && multi_path_rate_supported(sample_rate_hz)
}

/// Refuse unsupported format/layout before preparing surround capture.
fn surround_capture_refusal(
    is_float32: bool,
    channels: u16,
    channel_mask: u32,
    sample_rate_hz: u32,
) -> Option<SurroundRefusal> {
    if !is_float32 || !multi_path_rate_supported(sample_rate_hz) {
        return Some(SurroundRefusal::Format);
    }
    if !matches!(channels, 6 | 8)
        || audiorouter_dsp::binaural::BinauralRenderer::new(usize::from(channels), channel_mask)
            .is_err()
    {
        return Some(SurroundRefusal::Layout);
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SurroundRefusal {
    Format,
    Layout,
}

/// An audio failure while opening one exact endpoint, identified so the
/// client can say which device was refused (for example held exclusively).
fn endpoint_audio_control_error(
    error: audiorouter_windows_audio::AudioError,
    endpoint_id: &str,
) -> ControlError {
    match audio_control_error(error) {
        ControlError::Audio {
            code,
            operation,
            hresult,
            retryable,
            remediation,
            message,
            ..
        } => ControlError::Audio {
            code,
            operation,
            hresult,
            retryable,
            remediation,
            message,
            resource_ids: vec![endpoint_id.to_owned()],
        },
        other => other,
    }
}

impl From<audiorouter_domain::StoreError> for ControlError {
    fn from(error: audiorouter_domain::StoreError) -> Self {
        Self::Store(error)
    }
}

/// Device buffer requested for multi-input physical outputs (100 ns units).
pub const MULTI_INPUT_RENDER_HEADROOM_100NS: i64 = 500_000;

/// Service gaps longer than this can empty a minimal shared-mode render
/// buffer (one 10 ms engine period plus margin) and are counted as late.
pub const AUDIO_SERVICE_LATE_GAP: std::time::Duration = std::time::Duration::from_millis(8);
/// Keep MIDI device-loss recovery independent of UI/client status requests
/// without enumerating Windows devices on every audio service pass.
pub(crate) const MIDI_DEVICE_POLL_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(250);

/// Identity of a Recorder node. Node IDs are only unique within a session, and
/// `sessions.duplicate` keeps every node ID, so recorder ownership must be
/// keyed by the owning session as well; keying by node alone let a duplicated
/// session share (and contaminate) the original's recorder inlet and worker.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct RecorderNodeKey {
    pub(crate) session: EntityId,
    pub(crate) node: EntityId,
}

impl RecorderNodeKey {
    pub(crate) fn new(session: &EntityId, node: &EntityId) -> Self {
        Self {
            session: session.clone(),
            node: node.clone(),
        }
    }
}

pub struct ControlPlane {
    store: GraphStore,
    quarantined_sessions: Vec<audiorouter_storage::QuarantinedSession>,
    /// Opt-in verbose logging window (`diagnostics.setVerbose`). Read by the
    /// transport's logger; never touches audio.
    verbose_diagnostics: audiorouter_protocol::diagnostics::VerboseDiagnostics,
    active_session_id: Option<EntityId>,
    build: String,
    runtimes: HashMap<EntityId, FakeRuntime>,
    recorders: HashMap<EntityId, RecorderController>,
    recorder_workers: HashMap<EntityId, Box<dyn RecorderWorker>>,
    #[cfg(test)]
    recorder_shutdown_budget: Option<Duration>,
    #[cfg(test)]
    fail_next_session_activation: bool,
    /// Test only: the endpoint list `nativePaths.prepare` sees.
    #[cfg(all(test, windows))]
    test_endpoint_inventory: Option<Vec<audiorouter_windows_audio::EndpointInfo>>,
    recorder_node_workers: HashMap<RecorderNodeKey, Box<dyn RecorderWorker>>,
    /// Stable realtime inlet per Recorder node. Playback binds the inlet, so
    /// a route with a Recorder always plays; Record attaches a file worker
    /// behind it at any time. Control thread only (never the audio callback).
    recorder_inlets:
        std::sync::Mutex<HashMap<RecorderNodeKey, Arc<audiorouter_engine::SwitchableAudioTap>>>,
    recorder_node_states: HashMap<RecorderNodeKey, RecorderController>,
    /// The recorder identity attached to each node take. A Stop may carry the
    /// identity it intended to stop, so a stale deadline cannot cut a newer
    /// take on the same node.
    recorder_node_take_ids: HashMap<RecorderNodeKey, String>,
    /// One-click recordings: per Recorder node, the automatic split interval
    /// and the frame the current file began.
    recording_splits: HashMap<RecorderNodeKey, RecordingSplit>,
    recording_sequence: u64,
    recording_maintained_at: Option<std::time::Instant>,
    /// Why a one-click recording stopped saving (first failure per node);
    /// reported as soon as it happens and again at Stop (REC-08: mark the gap
    /// and its cause).
    recorder_node_failures: HashMap<RecorderNodeKey, String>,
    recording_policy: Option<RecordingPathPolicy>,
    storage: Option<Storage>,
    audio_upload: Option<AudioMediaUpload>,
    next_audio_upload: u64,
    next_audio_media: u64,
    audio_file_sources:
        HashMap<(EntityId, EntityId), std::sync::Arc<audiorouter_engine::AudioFileSource>>,
    /// Decoded Audio File/FIR media reused by live commits instead of being
    /// decoded again for every parameter change. Bounded by the media a
    /// session currently references.
    audio_media_cache: HashMap<(EntityId, String, u32), Arc<DecodedAudio>>,
    /// Sessions whose last committed change could not be applied live. The
    /// graph still playing is the previous one, so the next commit must not
    /// reuse its plugins or compare against the saved session as if they
    /// matched; a full preparation is attempted first.
    live_graph_stale: std::collections::HashSet<EntityId>,
    /// A control update that a reused plugin rejected after the new graph had
    /// already swapped in. The commit is still applied, but the next one must
    /// prepare that plugin again instead of trusting the stale template.
    live_publication_warnings: HashMap<EntityId, String>,
    test_signal_sources:
        HashMap<(EntityId, EntityId), std::sync::Arc<audiorouter_engine::TestSignalSource>>,
    soundboard_sources:
        HashMap<(EntityId, EntityId), std::sync::Arc<audiorouter_engine::SoundboardSource>>,

    enrollments: HashMap<String, authorization::MemoryEnrollment>,
    mcp_verification: Option<mcp_verification::McpVerification>,
    events: EventLog,
    mutation_limiter: MutationRateLimiter,
    operation_outcomes: HashMap<String, Value>,
    /// Every idempotency key journaled by this backend lifetime, even after
    /// its result leaves the bounded in-memory replay cache. A storage row
    /// whose key is absent here came from an earlier lifetime. Bounded like the
    /// durable journal; an evicted key is treated as earlier, so it is refused.
    lifetime_operations: std::collections::HashSet<String>,
    lifetime_operation_order: VecDeque<String>,
    operation_names: HashMap<String, String>,
    operation_order: VecDeque<String>,
    idempotency_hashes: HashMap<String, String>,
    application_snapshot: Option<(Instant, Value)>,
    /// Builds `apps.list` off this thread once the backend service runs;
    /// without it (CLI, tests) the list is built inline.
    application_inventory: Option<app_inventory::AppInventory>,
    application_capture_runtime: Option<ApplicationCaptureRuntime>,
    /// A held comparison (DEC-UI-21b); memory only, never saved.
    comparison: HashMap<EntityId, compare::Comparison>,
    #[cfg(test)]
    comparison_test_publications: Option<Vec<Session>>,
    /// One-shot fault: the next comparison republication fails, so a timeout
    /// restore can be shown to stay pending and retry.
    #[cfg(test)]
    comparison_test_publication_fails: bool,
    /// One-shot fault: the next live graph publication is refused, so a save
    /// that cannot replace the playing graph can be exercised.
    #[cfg(test)]
    live_publication_refused: bool,
    #[cfg(test)]
    panic_on_method: Option<&'static str>,
    /// Who saved each revision and when, by session; written through to storage.
    revision_notes: HashMap<EntityId, Vec<Value>>,
    /// Named tool presets when there is no database.
    tool_presets: Vec<Value>,
    plugin_inventories: HashMap<String, Value>,
    /// The pipeline of each session's prepared route (source packet and the
    /// least depth its pacing allows), which fixes its plugin bridges' depth.
    /// Set when the worker is prepared, read by every plugin start of the
    /// route, cleared when the worker detaches (see `plugin_depth`).
    plugin_routes: HashMap<EntityId, crate::plugin_depth::RoutePipeline>,
    /// What watching each playing route's plugin pipelines decided: the
    /// quanta added above its packet's depth, and a verdict when it stopped
    /// adding them (see `pipeline_watch`). Kept while the route plays.
    pipeline_watches: HashMap<EntityId, crate::pipeline_watch::PipelineWatch>,
    pipeline_watch_sampled_at: Option<Instant>,
    /// More than 0 while a service pass runs inside a request handler
    /// (`while_servicing_audio`): the watch only looks there, never acts.
    audio_service_nesting: u32,
    /// Live plugin runtime bridges by (session, node), for state capture and
    /// the native editor. Weak: a bridge lives only as long as its graph.
    plugin_bridges: std::sync::Mutex<
        HashMap<
            (EntityId, EntityId),
            std::sync::Weak<audiorouter_plugin_host::PluginRuntimeBridge>,
        >,
    >,
    /// Live sidechain (multi-bus) bridges by (session, node). Weak: a bridge
    /// lives only as long as its graph, and this map only serves state,
    /// editor and recovery control, never audio.
    #[cfg(windows)]
    sidechain_bridges: std::sync::Mutex<
        HashMap<
            (EntityId, EntityId),
            std::sync::Weak<audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge>,
        >,
    >,
    /// MIDI devices feeding running instruments, by (session, node). Closed
    /// when the instrument's bridge is gone.
    instrument_midi: std::sync::Mutex<HashMap<(EntityId, EntityId), midi::InstrumentMidiInputs>>,
    /// Last service-owned MIDI device inventory check.
    last_midi_inventory_check: Option<std::time::Instant>,
    /// Device enumeration runs off the audio-service thread; completed
    /// inventories are applied on a later service pass.
    midi_inventory_worker: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    /// Plugin workers started only so an editor can open while the session is
    /// stopped; they hold the bridge alive until the editor closes.
    editor_only_plugins: std::sync::Mutex<
        HashMap<(EntityId, EntityId), Arc<dyn audiorouter_engine::RealtimePluginProcessor>>,
    >,
    plugin_inventory_order: VecDeque<String>,
    privacy_muted: bool,
    /// Test only: one-source workers without a device. Each is a slot, the
    /// session it plays and a real processor to publish graphs into.
    #[cfg(test)]
    test_single_workers: Vec<(
        input_silence::Slot,
        EntityId,
        std::sync::Arc<audiorouter_engine::RuntimeProcessor>,
    )>,
    /// Test only: a cable route without the driver (session, its Cable input)
    /// and the latch the control plane set on it.
    #[cfg(test)]
    test_cable_route: Option<(EntityId, EntityId)>,
    #[cfg(test)]
    test_cable_latch: std::sync::atomic::AtomicBool,
    /// Test only: fake audio devices, so Play, prepare and Setup check run
    /// through `dispatch` without opening Windows endpoints.
    #[cfg(test)]
    fake_devices: Option<std::sync::Arc<fake_devices::FakeDevices>>,
    startup_enabled: bool,
    /// The user's persisted consent for the desktop app to open audio
    /// devices on Play (see `ClientGrant::accepts_device_consent`).
    device_access_allowed: bool,
    recovery_tracker: CrashRecoveryTracker,
    os_suspended_sessions: Vec<EntityId>,
    os_suspended_native_sessions: Vec<EntityId>,
    #[cfg(windows)]
    /// Pending automatic restarts, one per session (device loss or sleep).
    route_recoveries: Vec<safety::SleepRouteRecovery>,
    /// Sessions playing an unsaved edit (a preview), with the saved revision
    /// it was started against. Cleared by Stop, and void once the revision moves.
    preview_sessions: HashMap<EntityId, u64>,
    /// Lost-device Start is refused until Stop retires the interrupted runtime.
    #[cfg(windows)]
    device_lost_sessions: Vec<EntityId>,
    /// When device-loss recoveries were armed, to stop a flapping device
    /// from restarting the route without end.
    #[cfg(windows)]
    device_recovery_arms: VecDeque<Instant>,
    /// Shared with the shell's backend supervisor: the sessions playing
    /// without a recording, so a restarted backend can restore them (RES-2).
    running_witness: Option<std::sync::Arc<std::sync::Mutex<Vec<EntityId>>>>,
    virtual_buses: VirtualBusRegistry,
    virtual_bus_routes: VirtualBusRouteRegistry,
    virtual_bus_route_revision: u64,
    virtual_bridges: VirtualBusBridgeSet,
    virtual_bus_plans: HashMap<EntityId, VirtualBusPlan>,
    next_virtual_bus_plan: u64,
    startup_plans: HashMap<EntityId, (bool, Instant)>,
    next_startup_plan: u64,
    session_import_plans: HashMap<EntityId, (Session, Instant)>,
    next_session_import_plan: u64,
    session_export_approvals: HashMap<std::path::PathBuf, sessions::ExportApproval>,
    active_idempotency_scope: Option<String>,
    /// Authority for nested device preparation in a graph edit. None denotes
    /// a trusted internal call; adapter dispatch always supplies the grant.
    active_device_restart_allowed: Option<bool>,
    endpoint_monitor: Option<audiorouter_windows_audio::EndpointMonitor>,
    /// Changes observed by read-only inventory but not yet handled at a
    /// mutating native lifecycle boundary. Keeping these pending prevents a
    /// `devices.list` call from consuming the invalidation signal before the
    /// audio pump can fail closed.
    pending_endpoint_changes: Vec<audiorouter_windows_audio::EndpointChange>,
    /// Continuity statistics for the backend-owned native audio service.
    audio_service: AudioServiceStats,
    /// Category of the latest failed multi-input service pass, for the
    /// periodic audio health record (never a raw message).
    last_audio_pump_error: Option<String>,
    native_endpoint_worker: Option<audiorouter_windows_audio::NativeAudioWorker>,
    native_endpoint_session: Option<EntityId>,
    native_endpoint_worker_secondary: Option<audiorouter_windows_audio::NativeAudioWorker>,
    native_endpoint_session_secondary: Option<EntityId>,
    #[cfg(windows)]
    native_multi_input_worker: Option<audio_thread::MultiInputWorkerHandle>,
    /// The slot the multi-input worker shares with the dedicated audio
    /// thread (see `audio_thread`). Declared after the worker handle, so the
    /// handle drops the worker before the thread is joined.
    #[cfg(windows)]
    audio_thread_shared: std::sync::Arc<audio_thread::AudioThreadShared>,
    /// The audio thread, once a backend service started it; `None` pumps
    /// the multi-input worker inline on the control thread.
    #[cfg(windows)]
    audio_thread: Option<audio_thread::AudioThread>,
    #[cfg(windows)]
    native_multi_input_worker_session: Option<EntityId>,
    #[cfg(windows)]
    native_multi_input_worker_generation: Option<u64>,
    /// Runtime generation a live graph update (flag/parameter commit while
    /// playing) was applied to. The running worker keeps its prepared
    /// generation, so it serves both until it is replaced or detached.
    #[cfg(windows)]
    native_multi_input_applied_generation: Option<u64>,
    #[cfg(windows)]
    multi_input_application_sources: Vec<MultiInputApplicationSource>,
    /// Device nodes whose port channel count differs from the mono or
    /// stereo endpoint the prepared multi-input worker reads, with that
    /// endpoint's channel count (see `native_paths_session`).
    #[cfg(windows)]
    native_multi_input_device_channels: Vec<(EntityId, u8)>,
    /// Paces `network.jsonl` summaries of playing network nodes.
    network_log: network_log::Sampler,
    /// Stats.cc client for Ducks following the Siege round (started on demand).
    siege_round_feed: siege_round::SiegeRoundFeed,
    /// OBS Studio client (DEC-22); its thread starts on first use.
    obs: obs::ObsIntegration,
    native_endpoint_taps: Option<AudioTapSet>,
    native_endpoint_taps_secondary: Option<AudioTapSet>,
    native_endpoint_rejections: u64,
    #[cfg(windows)]
    native_output_fanout: Option<audiorouter_windows_audio::WasapiOutputFanout>,
    #[cfg(windows)]
    native_output_fanout_session: Option<EntityId>,
    #[cfg(windows)]
    native_output_fanout_generation: Option<u64>,
    #[cfg(windows)]
    native_capture_sink_bindings:
        HashMap<EntityId, audiorouter_windows_audio::NativeBridgeCaptureSinkBinding>,
    #[cfg(windows)]
    native_render_source_bindings:
        HashMap<EntityId, audiorouter_windows_audio::NativeBridgeRenderSourceBinding>,
    #[cfg(windows)]
    native_duplex_bindings: HashMap<EntityId, audiorouter_windows_audio::NativeBridgeDuplexBinding>,
    #[cfg(windows)]
    native_duplex_worker: Option<audiorouter_windows_audio::NativeBridgeDuplexWorker>,
    #[cfg(windows)]
    native_duplex_worker_session: Option<EntityId>,
    #[cfg(windows)]
    native_duplex_worker_generation: Option<u64>,
    #[cfg(windows)]
    native_render_source_worker: Option<audiorouter_windows_audio::NativeBridgeInputWorker>,
    #[cfg(windows)]
    native_render_source_worker_session: Option<EntityId>,
    #[cfg(windows)]
    native_render_source_worker_generation: Option<u64>,
    #[cfg(windows)]
    native_render_source_taps: Option<AudioTapSet>,
    /// Cable-only route recorded by `nativePaths.prepare` (session, generation).
    #[cfg(windows)]
    cable_route_prepared: Option<(EntityId, u64)>,
    #[cfg(windows)]
    cable_route: Option<cable_routes::ActiveCableRoute>,
    #[cfg(windows)]
    managed_software_devices: audiorouter_windows_audio::ManagedSoftwareDeviceInventory,
    /// Last `virtualCable.status` result and when it was read.
    virtual_cable_status_cache: Option<(Instant, Value)>,
    /// Open while the shell's elevated helper changes the cable driver.
    cable_maintenance: Option<cable_maintenance::CableMaintenance>,
    /// Endpoint notifications that invalidate that cache (started lazily).
    #[cfg(windows)]
    virtual_cable_endpoint_watch:
        Option<audiorouter_windows_audio::EndpointNotificationSubscription>,
}

impl Default for ControlPlane {
    fn default() -> Self {
        Self::new("dev")
    }
}

/// A short, bounded human-readable reason for a control error.
fn control_error_message(error: &ControlError) -> String {
    error.to_string().chars().take(240).collect()
}

impl ControlPlane {
    pub fn new(build: impl Into<String>) -> Self {
        Self {
            store: GraphStore::default(),
            quarantined_sessions: Vec::new(),
            verbose_diagnostics: Default::default(),
            active_session_id: None,
            build: build.into(),
            runtimes: HashMap::new(),
            recorders: HashMap::new(),
            recorder_workers: HashMap::new(),
            #[cfg(test)]
            recorder_shutdown_budget: None,
            #[cfg(test)]
            fail_next_session_activation: false,
            #[cfg(all(test, windows))]
            test_endpoint_inventory: None,
            recorder_node_workers: HashMap::new(),
            recorder_inlets: Default::default(),
            recorder_node_states: HashMap::new(),
            recorder_node_take_ids: HashMap::new(),
            recording_splits: HashMap::new(),
            recording_sequence: 0,
            recording_maintained_at: None,
            recorder_node_failures: HashMap::new(),
            recording_policy: None,
            storage: None,
            audio_upload: None,
            next_audio_upload: 1,
            next_audio_media: 1,
            audio_file_sources: HashMap::new(),
            audio_media_cache: HashMap::new(),
            live_graph_stale: std::collections::HashSet::new(),
            live_publication_warnings: HashMap::new(),
            #[cfg(test)]
            test_single_workers: Vec::new(),
            #[cfg(test)]
            test_cable_route: None,
            #[cfg(test)]
            test_cable_latch: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fake_devices: None,
            test_signal_sources: HashMap::new(),
            soundboard_sources: HashMap::new(),
            enrollments: HashMap::new(),
            mcp_verification: None,
            events: EventLog::new(1),
            mutation_limiter: MutationRateLimiter::default(),
            operation_outcomes: HashMap::new(),
            lifetime_operations: std::collections::HashSet::new(),
            lifetime_operation_order: VecDeque::new(),
            operation_names: HashMap::new(),
            operation_order: VecDeque::new(),
            idempotency_hashes: HashMap::new(),
            application_snapshot: None,
            application_inventory: None,
            application_capture_runtime: None,
            comparison: HashMap::new(),
            #[cfg(test)]
            comparison_test_publications: None,
            #[cfg(test)]
            comparison_test_publication_fails: false,
            #[cfg(test)]
            live_publication_refused: false,
            #[cfg(test)]
            panic_on_method: None,
            revision_notes: HashMap::new(),
            tool_presets: Vec::new(),
            plugin_inventories: HashMap::new(),
            plugin_routes: HashMap::new(),
            pipeline_watches: HashMap::new(),
            pipeline_watch_sampled_at: None,
            audio_service_nesting: 0,
            plugin_bridges: Default::default(),
            #[cfg(windows)]
            sidechain_bridges: Default::default(),
            instrument_midi: Default::default(),
            last_midi_inventory_check: None,
            midi_inventory_worker: None,
            editor_only_plugins: Default::default(),
            plugin_inventory_order: VecDeque::new(),
            privacy_muted: false,
            startup_enabled: false,
            device_access_allowed: false,
            recovery_tracker: CrashRecoveryTracker::default(),
            os_suspended_sessions: Vec::new(),
            os_suspended_native_sessions: Vec::new(),
            #[cfg(windows)]
            route_recoveries: Vec::new(),
            preview_sessions: HashMap::new(),
            #[cfg(windows)]
            device_lost_sessions: Vec::new(),
            #[cfg(windows)]
            device_recovery_arms: VecDeque::new(),
            running_witness: None,
            virtual_buses: VirtualBusRegistry::default(),
            virtual_bus_routes: VirtualBusRouteRegistry::default(),
            virtual_bus_route_revision: 0,
            virtual_bridges: default_virtual_bridges(),
            virtual_bus_plans: HashMap::new(),
            next_virtual_bus_plan: 1,
            startup_plans: HashMap::new(),
            next_startup_plan: 1,
            session_import_plans: HashMap::new(),
            next_session_import_plan: 1,
            session_export_approvals: HashMap::new(),
            active_idempotency_scope: None,
            active_device_restart_allowed: None,
            endpoint_monitor: None,
            pending_endpoint_changes: Vec::new(),
            audio_service: AudioServiceStats::default(),
            last_audio_pump_error: None,
            native_endpoint_worker: None,
            native_endpoint_session: None,
            native_endpoint_worker_secondary: None,
            native_endpoint_session_secondary: None,
            #[cfg(windows)]
            native_multi_input_worker: None,
            #[cfg(windows)]
            audio_thread_shared: std::sync::Arc::default(),
            #[cfg(windows)]
            audio_thread: None,
            #[cfg(windows)]
            native_multi_input_worker_session: None,
            #[cfg(windows)]
            native_multi_input_worker_generation: None,
            native_multi_input_applied_generation: None,
            #[cfg(windows)]
            multi_input_application_sources: Vec::new(),
            #[cfg(windows)]
            native_multi_input_device_channels: Vec::new(),
            network_log: network_log::Sampler::default(),
            siege_round_feed: Default::default(),
            obs: Default::default(),
            native_endpoint_taps: None,
            native_endpoint_taps_secondary: None,
            native_endpoint_rejections: 0,
            #[cfg(windows)]
            native_output_fanout: None,
            #[cfg(windows)]
            native_output_fanout_session: None,
            #[cfg(windows)]
            native_output_fanout_generation: None,
            #[cfg(windows)]
            native_capture_sink_bindings: HashMap::new(),
            #[cfg(windows)]
            native_render_source_bindings: HashMap::new(),
            #[cfg(windows)]
            native_duplex_bindings: HashMap::new(),
            #[cfg(windows)]
            native_duplex_worker: None,
            #[cfg(windows)]
            native_duplex_worker_session: None,
            #[cfg(windows)]
            native_duplex_worker_generation: None,
            #[cfg(windows)]
            native_render_source_worker: None,
            #[cfg(windows)]
            native_render_source_worker_session: None,
            #[cfg(windows)]
            native_render_source_worker_generation: None,
            #[cfg(windows)]
            native_render_source_taps: None,
            #[cfg(windows)]
            cable_route_prepared: None,
            #[cfg(windows)]
            cable_route: None,
            #[cfg(windows)]
            managed_software_devices:
                audiorouter_windows_audio::ManagedSoftwareDeviceInventory::default(),
            virtual_cable_status_cache: None,
            cable_maintenance: None,
            #[cfg(windows)]
            virtual_cable_endpoint_watch: None,
        }
    }

    pub fn dispatch(&mut self, request: JsonRpcRequest) -> JsonRpcResponse {
        let id = request.id.clone();
        if request.validate().is_err() {
            return JsonRpcResponse::failure(id, -32600, "invalid request");
        }
        let mutating = is_mutating_method(&request.method);
        if request.is_notification() && mutating {
            return JsonRpcResponse::failure(
                None,
                -32600,
                "mutating notifications are not supported",
            );
        }
        let read_only = API_METHODS.iter().any(|spec| {
            spec.name == request.method
                && spec.side_effect == audiorouter_domain::SideEffectClass::ReadOnly
        });
        let dispatch = || {
            validate_method_params(&request.method, request.params.as_ref())?;
            #[cfg(test)]
            if self.panic_on_method == Some(request.method.as_str()) {
                self.panic_on_method = None;
                panic!("injected request failure");
            }
            dispatch_methods::dispatch_method(self, &request.method, request.params)
        };
        // Read-only handlers cannot partially commit graph or lifecycle changes.
        // Keep their failures local to this request so unrelated audio survives.
        // Mutating handlers still unwind to the supervisor: their state may be
        // inconsistent and must never be reused after an unexpected panic.
        let result = if read_only {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(dispatch))
                .unwrap_or(Err(ControlError::Internal("read-only request panicked")))
        } else {
            dispatch()
        };
        if mutating {
            self.refresh_siege_round_feed();
            self.publish_running_witness();
        }
        match result {
            Ok(value) => JsonRpcResponse::success(id, value),
            Err(ControlError::InvalidRequest(message)) if message == "method not found" => {
                JsonRpcResponse::failure(id, -32601, message)
            }
            Err(ControlError::InvalidRequest(message)) => {
                JsonRpcResponse::failure(id, -32602, message)
            }
            Err(error) => application_error_response(id, error),
        }
    }

    pub fn dispatch_authorized(
        &mut self,
        request: JsonRpcRequest,
        grant: &ClientGrant,
    ) -> JsonRpcResponse {
        self.dispatch_authorized_with_client(request, grant, None)
    }

    /// Dispatch an authenticated request with a stable client identity for
    /// mutation rate limiting. The identity is intentionally supplied by the
    /// transport after it has authenticated the caller.
    pub fn dispatch_authorized_for_client(
        &mut self,
        request: JsonRpcRequest,
        client_id: &str,
        grant: &ClientGrant,
    ) -> JsonRpcResponse {
        self.dispatch_authorized_with_client(request, grant, Some(client_id))
    }

    fn dispatch_authorized_with_client(
        &mut self,
        request: JsonRpcRequest,
        grant: &ClientGrant,
        client_id: Option<&str>,
    ) -> JsonRpcResponse {
        if request.validate().is_err() {
            return self.dispatch(request);
        }
        let id = request.id.clone();
        let Some(spec) = API_METHODS.iter().find(|spec| spec.name == request.method) else {
            return self.dispatch(request);
        };
        let consented = spec.permission == PermissionScope::DeviceAdministration
            && grant.accepts_device_consent()
            && self.device_access_allowed;
        // Only the desktop window may give or withdraw that consent, or pause
        // the cable route around its own elevated driver change.
        let consent_method_refused =
            WINDOW_ONLY_METHODS.contains(&spec.name) && !grant.accepts_device_consent();
        if (!grant.allows(spec.permission) && !consented) || consent_method_refused {
            let mut response = JsonRpcResponse::failure(
                id,
                -32001,
                format!("permission denied: {:?}", spec.permission),
            );
            if let Some(error) = response.error.as_mut() {
                error.data = Some(permission_denied_data(spec.permission));
            }
            return response;
        }
        // Only the person at the window may name a network location: opening
        // one connects to that host and offers the user's credentials before
        // any later check runs (UNC presets, plugin folders, imports).
        if !grant.accepts_device_consent() {
            if let Some(pointer) = request
                .params
                .as_ref()
                .and_then(|params| self.new_network_location(params))
            {
                let mut response = JsonRpcResponse::failure(
                    id,
                    -32001,
                    format!(
                        "The parameter {pointer} names a network location (or a drive this PC does not have). Choose a file or folder on this PC; network folders can be chosen in the AudioRouter window."
                    ),
                );
                if let Some(error) = response.error.as_mut() {
                    let mut data = permission_denied_data(PermissionScope::DeviceAdministration);
                    data["fieldPath"] = json!(pointer);
                    error.data = Some(data);
                }
                return response;
            }
        }
        // A client must never cut off its own access: that would lock the
        // owner's window out at the next launch.
        if request.method == "clients.revoke"
            && client_id.is_some_and(|caller| {
                request
                    .params
                    .as_ref()
                    .and_then(|params| params.get("clientId"))
                    .and_then(Value::as_str)
                    == Some(caller)
            })
        {
            let mut response = JsonRpcResponse::failure(
                id,
                -32001,
                "A client cannot revoke its own access. Remove it from another client or the AudioRouter window.",
            );
            if let Some(error) = response.error.as_mut() {
                let mut data = permission_denied_data(PermissionScope::DeviceAdministration);
                data["fieldPath"] = json!("/clientId");
                error.data = Some(data);
            }
            return response;
        }
        if matches!(request.method.as_str(), "session.start" | "sessions.start")
            && request
                .params
                .as_ref()
                .is_some_and(|params| params.get("candidate").is_some())
            && !grant.allows(PermissionScope::GraphWrite)
        {
            let mut response = JsonRpcResponse::failure(
                id,
                -32001,
                "permission denied: GraphWrite is required to preview an edited route",
            );
            if let Some(error) = response.error.as_mut() {
                error.data = Some(permission_denied_data(PermissionScope::GraphWrite));
            }
            return response;
        }
        // Native endpoint pumping is a scheduler tick, not a user mutation;
        // applying the ordinary 20/sec mutation bucket would stop a running
        // stream after its initial burst. It remains permission-gated and
        // generation-bound, but is intentionally outside mutation throttling.
        if rate_limit_method(&request.method) {
            if let Some(client_id) = client_id {
                if let Err(retry_after_ms) = self.mutation_limiter.allow(client_id) {
                    let mut response = JsonRpcResponse::failure(id, -32000, "rate limited");
                    if let Some(error) = response.error.as_mut() {
                        error.data = Some(json!({
                            "code": "rateLimited",
                            "fieldPath": Value::Null,
                            "resourceIds": [],
                            "retryable": true,
                            "remediation": "wait for the retry hint before sending another mutation",
                            "retryAfterMs": retry_after_ms
                        }));
                    }
                    return response;
                }
            }
        }
        let previous_scope = std::mem::replace(
            &mut self.active_idempotency_scope,
            client_id
                .filter(|client| !client.is_empty())
                .map(str::to_owned),
        );
        let previous_restart =
            self.active_device_restart_allowed
                .replace(caller_can_restart_devices(
                    grant,
                    self.device_access_allowed,
                ));
        let response = self.dispatch(request);
        self.active_device_restart_allowed = previous_restart;
        self.active_idempotency_scope = previous_scope;
        response
    }

    pub fn dispatch_message(&mut self, message: RpcMessage) -> Vec<JsonRpcResponse> {
        match message {
            RpcMessage::Single(request) => {
                let omit = request.is_notification() && !is_mutating_method(&request.method);
                let response = self.dispatch(request);
                if omit {
                    Vec::new()
                } else {
                    vec![response]
                }
            }
            RpcMessage::Batch(requests) => requests
                .into_iter()
                .filter_map(|request| {
                    let omit = request.is_notification() && !is_mutating_method(&request.method);
                    let response = self.dispatch(request);
                    if omit {
                        None
                    } else {
                        Some(response)
                    }
                })
                .collect(),
        }
    }

    /// Dispatch a parsed message through the caller's explicit permission grant.
    /// Authorization runs before method parameters are interpreted or state is
    /// mutated, including for batched messages and notifications.
    pub fn dispatch_message_authorized(
        &mut self,
        message: RpcMessage,
        grant: &ClientGrant,
    ) -> Vec<JsonRpcResponse> {
        self.dispatch_message_authorized_with_client(message, grant, None)
    }

    pub fn dispatch_message_authorized_for_client(
        &mut self,
        message: RpcMessage,
        client_id: &str,
        grant: &ClientGrant,
    ) -> Vec<JsonRpcResponse> {
        self.dispatch_message_authorized_with_client(message, grant, Some(client_id))
    }

    fn dispatch_message_authorized_with_client(
        &mut self,
        message: RpcMessage,
        grant: &ClientGrant,
        client_id: Option<&str>,
    ) -> Vec<JsonRpcResponse> {
        match message {
            RpcMessage::Single(request) => {
                let omit = request.is_notification()
                    && !matches!(
                        request.method.as_str(),
                        "graph.plan"
                            | "graph.undoPlan"
                            | "graph.commit"
                            | "session.start"
                            | "sessions.start"
                            | "session.stop"
                            | "sessions.stop"
                    );
                let response = self.dispatch_authorized_with_client(request, grant, client_id);
                if omit {
                    Vec::new()
                } else {
                    vec![response]
                }
            }
            RpcMessage::Batch(requests) => requests
                .into_iter()
                .filter_map(|request| {
                    let omit = request.is_notification()
                        && !matches!(
                            request.method.as_str(),
                            "graph.plan"
                                | "graph.undoPlan"
                                | "graph.commit"
                                | "session.start"
                                | "sessions.start"
                                | "session.stop"
                                | "sessions.stop"
                        );
                    let response = self.dispatch_authorized_with_client(request, grant, client_id);
                    if omit {
                        None
                    } else {
                        Some(response)
                    }
                })
                .collect(),
        }
    }

    pub fn dispatch_frame(&mut self, frame: &[u8]) -> Result<Vec<Vec<u8>>, FrameError> {
        let message = decode_rpc_frame(frame)?;
        self.dispatch_message(message)
            .into_iter()
            .map(|response| encode_frame(&response))
            .collect()
    }

    pub fn dispatch_frame_authorized(
        &mut self,
        frame: &[u8],
        grant: &ClientGrant,
    ) -> Result<Vec<Vec<u8>>, FrameError> {
        let message = decode_rpc_frame(frame)?;
        self.dispatch_message_authorized(message, grant)
            .into_iter()
            .map(|response| encode_frame(&response))
            .collect()
    }

    pub fn dispatch_frame_authorized_for_client(
        &mut self,
        frame: &[u8],
        client_id: &str,
        grant: &ClientGrant,
    ) -> Result<Vec<Vec<u8>>, FrameError> {
        let message = decode_rpc_frame(frame)?;
        self.dispatch_message_authorized_for_client(message, client_id, grant)
            .into_iter()
            .map(|response| encode_frame(&response))
            .collect()
    }

    fn dispatch_handshake(&self, params: Option<Value>) -> Result<Value, ControlError> {
        let params = params
            .ok_or_else(|| ControlError::InvalidRequest("protocolVersion is required".into()))?;
        let version = params
            .get("protocolVersion")
            .and_then(Value::as_object)
            .ok_or_else(|| ControlError::InvalidRequest("protocolVersion is required".into()))?;
        let major = version
            .get("major")
            .and_then(Value::as_u64)
            .ok_or_else(|| ControlError::InvalidRequest("protocol major is required".into()))?;
        let minor = version
            .get("minor")
            .and_then(Value::as_u64)
            .ok_or_else(|| ControlError::InvalidRequest("protocol minor is required".into()))?;
        if major != 1 {
            return Err(ControlError::InvalidRequest(format!(
                "unsupported protocol major: {major}"
            )));
        }
        Ok(json!({
            "compatible": true,
            "requested": { "major": major, "minor": minor },
            "negotiated": { "major": 1, "minor": 0 },
            "schemaVersion": 1
        }))
    }
}

fn application_error_response(id: Option<Value>, error: ControlError) -> JsonRpcResponse {
    let code = match &error {
        ControlError::Internal(_) => "internalError",
        ControlError::Store(error) => match error {
            audiorouter_domain::StoreError::SessionNotFound => "notFound",
            audiorouter_domain::StoreError::PlanNotFound => "notFound",
            audiorouter_domain::StoreError::PlanExpired => "planExpired",
            audiorouter_domain::StoreError::PlanLimitReached => "planLimitReached",
            audiorouter_domain::StoreError::InvalidGraph(_) => "invalidGraph",
            audiorouter_domain::StoreError::RevisionConflict { .. } => "revisionConflict",
            audiorouter_domain::StoreError::EmptyIdempotencyKey => "invalidRequest",
            audiorouter_domain::StoreError::IdempotencyKeyTooLong => "invalidRequest",
            audiorouter_domain::StoreError::NoUndoAvailable => "noUndoAvailable",
            audiorouter_domain::StoreError::IdempotencyConflict => "idempotencyConflict",
        },
        ControlError::Storage(_) => "storageFailure",
        ControlError::CorruptDatabase(_) => "corruptDatabase",
        ControlError::Json(_) => "internalError",
        ControlError::IdempotencyConflict => "idempotencyConflict",
        ControlError::EnrollmentVersionConflict => "revisionConflict",
        ControlError::IdempotencyExpired(_) => "idempotencyConflict",
        ControlError::InvalidRequest(_) => "invalidRequest",
        ControlError::RestartRequired(_) => "invalidRequest",
        ControlError::SessionNotStopped => "sessionNotStopped",
        ControlError::Audio { code, .. } => code,
        ControlError::PluginScan(error) => error.code(),
        ControlError::NodeNotReady { .. } => "nodeNotReady",
        ControlError::Refused { .. } => "invalidRequest",
    };
    // Plain text, never Rust debug syntax such as
    // `Store(RevisionConflict { .. })`: REST scripts and assistants read it.
    let message = error.to_string();
    let audio_details = match &error {
        ControlError::Audio {
            hresult,
            retryable,
            remediation,
            operation,
            resource_ids,
            ..
        } => Some((
            *hresult,
            *retryable,
            *remediation,
            *operation,
            resource_ids.clone(),
        )),
        _ => None,
    };
    let failed_node = match &error {
        ControlError::NodeNotReady { node_id, .. } => Some(node_id.clone()),
        _ => None,
    };
    let refusal_reasons = match &error {
        ControlError::Refused { reasons, .. } => Some(reasons.clone()),
        _ => None,
    };
    let enrollment_conflict = matches!(error, ControlError::EnrollmentVersionConflict);
    let mut response = JsonRpcResponse::failure(id, -32000, message);
    if matches!(
        error,
        ControlError::SessionNotStopped | ControlError::Refused { .. }
    ) {
        // Invalid input, as this refusal was before it gained a stable code.
        if let Some(error) = response.error.as_mut() {
            error.code = -32602;
        }
    }
    if let Some(error) = response.error.as_mut() {
        let mut data = application_error_data(code);
        if enrollment_conflict {
            data["remediation"] =
                json!("reload clients.list and review the current permissions before authorizing");
        }
        if let Some((hresult, retryable, remediation, operation, resource_ids)) = audio_details {
            data["hresult"] = json!(hresult);
            data["retryable"] = json!(retryable);
            data["remediation"] = json!(remediation);
            data["operation"] = json!(operation);
            data["resourceIds"] = json!(resource_ids);
        }
        if let Some(node_id) = &failed_node {
            data["fieldPath"] = json!(format!("nodes/{node_id}"));
            data["resourceIds"] = json!([node_id]);
        }
        if let Some(reasons) = &refusal_reasons {
            refusals::add_to_error_data(&mut data, reasons);
        }
        error.data = Some(data);
    }
    response
}

fn application_error_data(code: &str) -> Value {
    let (retryable, remediation) = match code {
        "revisionConflict" => (
            true,
            "read the latest session revision and create a new plan",
        ),
        "planExpired" => (true, "create a new plan from the current session revision"),
        "planLimitReached" => (
            true,
            "wait for an existing plan to expire, then retry planning",
        ),
        "storageFailure" => (
            true,
            "inspect backend health and retry after the failure is resolved",
        ),
        "corruptDatabase" => (
            false,
            "open a validated backup or restore into a new database destination",
        ),
        "deviceUnavailable" => (
            true,
            "inspect device availability and rebind the affected resource",
        ),
        "permissionDenied" => (
            false,
            "request the required permission scope for the target operation",
        ),
        "sessionNotStopped" => (false, "stop the named session, then commit the graph again"),
        "invalidRoot" | "tooManyCandidates" | "tooManyDirectories" | "cancelled" => (
            false,
            "choose a valid configured directory or explicitly retry the scan",
        ),
        "deadlineExceeded" | "io" => (
            true,
            "retry the bounded scan after checking directory availability",
        ),
        "nodeNotReady" => (
            false,
            "open the named node's Properties, fix it, then press Play again",
        ),
        "invalidRequest" | "invalidGraph" => {
            (false, "correct the request using the discovered schema")
        }
        _ => (
            false,
            "inspect the error code and correct or explicitly retry the operation",
        ),
    };
    json!({
        "code": code,
        "fieldPath": Value::Null,
        "resourceIds": [],
        "retryable": retryable,
        "remediation": remediation
    })
}

/// A `permissionDenied` refusal with the exact scope it required, so an
/// adapter can decide what to offer without reading the English message.
fn permission_denied_data(scope: PermissionScope) -> Value {
    let mut data = application_error_data("permissionDenied");
    data["permissionScope"] = json!(scope);
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    #[test]
    fn read_request_panic_returns_internal_error_without_stopping_runtime() {
        let mut plane = ControlPlane::default();
        let session = session();
        plane.insert_session(session.clone()).unwrap();
        plane.session_start(&session.id).unwrap();
        let generation = plane.runtimes[&session.id].generation();
        plane.panic_on_method = Some("status.get");
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!("panic-read")),
            method: "status.get".into(),
            params: None,
        };
        let response = plane.dispatch_authorized_for_client(
            request.clone(),
            "observer",
            &ClientGrant::read_only(),
        );
        assert_eq!(
            response.error.unwrap().data.unwrap()["code"],
            "internalError"
        );
        assert_eq!(plane.runtimes[&session.id].generation(), generation);
        assert_eq!(plane.runtimes[&session.id].state(), RuntimeState::Running);
        assert!(plane.active_idempotency_scope.is_none());
        assert!(plane.dispatch(request).error.is_none());
    }

    #[test]
    fn mutating_request_panic_still_unwinds_to_supervisor() {
        let mut plane = ControlPlane {
            panic_on_method: Some("session.stop"),
            ..ControlPlane::default()
        };
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!("panic-write")),
            method: "session.stop".into(),
            params: Some(json!({"sessionId":"session", "idempotencyKey":"stop-panic"})),
        };
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| plane.dispatch(request)));
        assert!(result.is_err());
    }

    #[test]
    fn application_errors_include_stable_codes() {
        let mut plane = ControlPlane::default();
        let original = session();
        plane.insert_session(original.clone()).unwrap();
        let mut candidate = original.clone();
        candidate.name = "changed".into();
        let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "graph.commit".into(),
            params: Some(json!({
                "planId": plan,
                "baseRevision": 1,
                "idempotencyKey": "conflict"
            })),
        });
        assert_eq!(response.error.as_ref().unwrap().code, -32000);
        let data = response.error.as_ref().unwrap().data.as_ref().unwrap();
        assert_eq!(data["code"], "revisionConflict");
        assert_eq!(data["retryable"], true);
        assert!(data["remediation"].as_str().unwrap().contains("new plan"));
    }

    #[test]
    fn handshake_negotiates_minor_versions_and_rejects_unknown_major() {
        let mut plane = ControlPlane::default();
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(3)),
            method: "system.handshake".into(),
            params: Some(json!({ "protocolVersion": { "major": 1, "minor": 99 } })),
        });
        let result = response.result.unwrap();
        assert_eq!(result["compatible"], true);
        assert_eq!(result["negotiated"], json!({ "major": 1, "minor": 0 }));

        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(4)),
            method: "system.handshake".into(),
            params: Some(json!({ "protocolVersion": { "major": 2, "minor": 0 } })),
        });
        assert_eq!(response.error.unwrap().code, -32602);
    }

    #[test]
    fn handshake_golden_fixture_matches_dispatch_response() {
        let request: JsonRpcRequest = serde_json::from_str(include_str!(
            "../../../tests/fixtures/system-handshake-request.json"
        ))
        .unwrap();
        let expected: JsonRpcResponse = serde_json::from_str(include_str!(
            "../../../tests/fixtures/system-handshake-response.json"
        ))
        .unwrap();
        assert_eq!(ControlPlane::default().dispatch(request), expected);
    }

    #[test]
    fn control_plane_uses_shared_plan_commit_authority() {
        let mut plane = ControlPlane::default();
        let original = session();
        plane.insert_session(original.clone()).unwrap();
        let mut candidate = original.clone();
        candidate.name = "changed".into();
        let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
        let result = plane.commit_graph(&plan, 0, "op-1").unwrap();
        assert_eq!(result["revision"], 1);
        assert_eq!(plane.get_session(&original.id).unwrap().name, "changed");
    }

    #[test]
    fn framed_request_round_trips_through_dispatch() {
        let mut plane = ControlPlane::default();
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(9)),
            method: "system.describe".into(),
            params: None,
        };
        let frame = audiorouter_protocol::encode_frame(&request).unwrap();
        let responses = plane.dispatch_frame(&frame).unwrap();
        let response: JsonRpcResponse = audiorouter_protocol::decode_frame(&responses[0]).unwrap();
        assert_eq!(response.id, Some(json!(9)));
        assert!(response.result.unwrap()["methods"].is_array());
    }

    #[test]
    fn null_id_receives_a_response() {
        let mut plane = ControlPlane::default();
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(Value::Null),
            method: "status.get".into(),
            params: None,
        };
        let frame = audiorouter_protocol::encode_frame(&request).unwrap();
        let responses = plane.dispatch_frame(&frame).unwrap();
        assert_eq!(
            responses.len(),
            1,
            "a present null id is not a notification"
        );
        let response: JsonRpcResponse = audiorouter_protocol::decode_frame(&responses[0]).unwrap();
        assert_eq!(response.id, Some(Value::Null));
        assert!(response.result.is_some());

        let notification = JsonRpcRequest {
            id: None,
            ..request
        };
        let frame = audiorouter_protocol::encode_frame(&notification).unwrap();
        assert!(
            plane.dispatch_frame(&frame).unwrap().is_empty(),
            "an omitted id still follows the read-only notification path"
        );
    }

    #[test]
    fn endpoint_audio_errors_name_the_endpoint_being_opened() {
        let plain = audio_control_error(audiorouter_windows_audio::AudioError::InvalidUtf16);
        let named = endpoint_audio_control_error(
            audiorouter_windows_audio::AudioError::InvalidUtf16,
            "{0.0.0.00000000}.{cable-input}",
        );
        let data = |error| {
            application_error_response(Some(json!(1)), error)
                .error
                .unwrap()
                .data
                .unwrap()
        };
        let (plain, named) = (data(plain), data(named));
        assert_eq!(plain["resourceIds"], json!([]));
        assert_eq!(
            named["resourceIds"],
            json!(["{0.0.0.00000000}.{cable-input}"])
        );
        assert_eq!(named["code"], plain["code"]);
        assert_eq!(named["hresult"], plain["hresult"]);
    }

    /// A UNC preset reached `canonicalize()` (an SMB connection offering the
    /// user's credentials) for any Operator client; only the HTTP adapter
    /// refused it. The backend now refuses it for every non-window client.
    #[test]
    fn network_locations_are_refused_for_clients_other_than_the_window() {
        let mut plane = ControlPlane::new("network-paths");
        let request = |method: &str, params: Value| JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        };
        let operator = ClientGrant::for_role(ClientRole::Operator);
        for (method, params, field) in [
            (
                "plugins.applyPreset",
                json!({ "nodeId": "fx", "presetPath": r"\\attacker\share\x.fxp" }),
                "/presetPath",
            ),
            (
                "plugins.applyPreset",
                json!({ "nodeId": "fx", "presetPath": "//attacker/share/x.fxp" }),
                "/presetPath",
            ),
            (
                "graph.plan",
                json!({ "sessionId": "s", "baseRevision": 0, "candidate": { "nodes": [ { "parameters": { "path": r"\\h\s\a.wav" } } ] } }),
                "/candidate/nodes/0/parameters/path",
            ),
        ] {
            let error = plane
                .dispatch_authorized_for_client(
                    request(method, params.clone()),
                    "mcp-client",
                    &operator,
                )
                .error
                .unwrap_or_else(|| panic!("{method} accepted a network path"));
            let data = error.data.unwrap();
            assert_eq!(data["code"], "permissionDenied", "{method}");
            assert_eq!(data["fieldPath"], field, "{method}");
            assert!(
                error.message.contains("network location"),
                "{}",
                error.message
            );
        }
        // The window keeps its own choice of a network folder; any later
        // failure here is the method's own, not this refusal. The missing
        // session fails the request before any path is opened.
        let desktop = ClientGrant::for_desktop_shell();
        let response = plane.dispatch_authorized_for_client(
            request(
                "plugins.applyPreset",
                json!({ "sessionId": "missing", "nodeId": "fx", "presetPath": r"\\attacker\share\x.fxp" }),
            ),
            "desktop",
            &desktop,
        );
        assert!(!response
            .error
            .is_some_and(|error| error.message.contains("network location")));

        // A network location the person already saved in the session may be
        // sent back unchanged in a whole-session candidate; a new one may not.
        let stored: audiorouter_domain::Session = serde_json::from_value(json!({
            "id": "shared", "name": "Shared", "schemaVersion": 1, "revision": 0,
            "nodes": [{
                "id": "tone", "kind": "plugin", "typeVersion": 1, "name": "Tone",
                "enabled": true, "bypass": false,
                "parameters": { "path": r"\\nas\presets\warm.fxp" },
                "ports": [{ "name": "out", "direction": "output", "channels": 1 }]
            }],
            "edges": []
        }))
        .unwrap();
        plane.store.insert_session(stored.clone()).unwrap();
        let mut candidate = serde_json::to_value(&stored).unwrap();
        let unchanged =
            json!({ "sessionId": "shared", "baseRevision": 0, "candidate": candidate.clone() });
        assert_eq!(plane.new_network_location(&unchanged), None);
        candidate["nodes"][0]["parameters"]["path"] = json!(r"\\attacker\share\x.fxp");
        let changed = json!({ "sessionId": "shared", "baseRevision": 0, "candidate": candidate });
        assert_eq!(
            plane.new_network_location(&changed).as_deref(),
            Some("/candidate/nodes/0/parameters/path")
        );
        // Outside a candidate the saved location is no pass: an assistant
        // must not open (inspect, load a preset from) the session's share.
        let direct = json!({ "sessionId": "shared", "nodeId": "tone", "presetPath": r"\\nas\presets\warm.fxp" });
        assert_eq!(
            plane.new_network_location(&direct).as_deref(),
            Some("/presetPath")
        );
    }

    /// REST scripts and assistants read `error.message`; it used to be Rust
    /// debug text such as `Store(RevisionConflict { expected: 1, actual: 2 })`.
    #[test]
    fn every_application_error_message_is_plain_text_with_its_code_in_data() {
        use audiorouter_domain::StoreError;
        let cases = [
            (ControlError::Internal("plan cache"), "internalError"),
            (ControlError::Store(StoreError::SessionNotFound), "notFound"),
            (ControlError::Store(StoreError::PlanNotFound), "notFound"),
            (ControlError::Store(StoreError::PlanExpired), "planExpired"),
            (
                ControlError::Store(StoreError::PlanLimitReached),
                "planLimitReached",
            ),
            (
                ControlError::Store(StoreError::InvalidGraph(vec![
                    audiorouter_domain::ValidationError::EmptyId {
                        path: "nodes[0].id".into(),
                    },
                ])),
                "invalidGraph",
            ),
            (
                ControlError::Store(StoreError::RevisionConflict {
                    expected: 112,
                    actual: 113,
                }),
                "revisionConflict",
            ),
            (
                ControlError::Store(StoreError::EmptyIdempotencyKey),
                "invalidRequest",
            ),
            (
                ControlError::Store(StoreError::NoUndoAvailable),
                "noUndoAvailable",
            ),
            (
                ControlError::Store(StoreError::IdempotencyConflict),
                "idempotencyConflict",
            ),
            (ControlError::IdempotencyConflict, "idempotencyConflict"),
            (ControlError::SessionNotStopped, "sessionNotStopped"),
            (ControlError::Storage("disk full".into()), "storageFailure"),
            (
                ControlError::CorruptDatabase("page checksum".into()),
                "corruptDatabase",
            ),
            (ControlError::Json("trailing comma".into()), "internalError"),
            (
                ControlError::PluginScan(audiorouter_plugin_host::ScanError::InvalidRoot),
                "invalidRoot",
            ),
        ];
        for (error, code) in cases {
            let error = application_error_response(Some(json!(1)), error)
                .error
                .unwrap();
            let message = &error.message;
            for debug in [
                "Store",
                "{ ",
                "(\"",
                "\")",
                "InvalidRequest",
                "IdempotencyConflict",
                "SessionNotStopped",
                "SessionNotFound",
                "PluginScan",
                "InvalidRoot",
            ] {
                assert!(!message.contains(debug), "{debug} in {message}");
            }
            assert!(
                message.starts_with(|first: char| first.is_ascii_uppercase()),
                "{message}"
            );
            assert_eq!(error.data.unwrap()["code"], code, "{message}");
        }
        let conflict = application_error_response(
            None,
            ControlError::Store(audiorouter_domain::StoreError::RevisionConflict {
                expected: 112,
                actual: 113,
            }),
        );
        assert!(conflict
            .error
            .unwrap()
            .message
            .contains("revision 112, but the session is now at revision 113"));
    }

    #[test]
    fn audio_error_response_preserves_hresult_and_contention_guidance() {
        let response = application_error_response(
            Some(json!(1)),
            ControlError::Audio {
                code: "deviceInUse",
                operation: Some("IAudioClient::Initialize(render)"),
                hresult: 0x8889_000A,
                retryable: true,
                remediation:
                    "identify the owning stream, select another endpoint, or close it and retry",
                message: "audio endpoint is busy".into(),
                resource_ids: vec!["{0.0.0.00000000}.{busy-render}".into()],
            },
        );
        let error = response.error.unwrap();
        assert_eq!(error.message, "audio endpoint is busy");
        let data = error.data.unwrap();
        assert_eq!(data["code"], "deviceInUse");
        assert_eq!(
            data["resourceIds"],
            json!(["{0.0.0.00000000}.{busy-render}"])
        );
        assert_eq!(data["hresult"], 0x8889_000A_u32);
        assert_eq!(data["operation"], "IAudioClient::Initialize(render)");
        assert_eq!(data["retryable"], true);
        assert_eq!(
            data["remediation"],
            "identify the owning stream, select another endpoint, or close it and retry"
        );
    }
}

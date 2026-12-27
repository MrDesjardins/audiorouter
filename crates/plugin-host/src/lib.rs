//! Portable plugin inspection and failure policy.
//!
//! This crate intentionally does not load or execute plugin code. Discovery
//! produces identity evidence for a later disposable worker boundary.

use memmap2::{MmapOptions, MmapRaw};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufReader, BufWriter, Read, Write};
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering},
    mpsc::{self, Receiver},
    Arc, Mutex,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod bus_discovery;
mod pipeline;
pub mod sidechain_bridge;
pub mod vst2;
pub mod vst2_preset;

use pipeline::PluginPipeline;
mod idle_wait;
pub use pipeline::{PipelineDepth, PipelineError, PipelineHealth, LEARN_CALLS};

pub const MAX_PLUGIN_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_PLUGIN_METADATA_BYTES: u64 = 1024 * 1024;
pub const MAX_FAILURES_BEFORE_QUARANTINE: u32 = 3;
pub const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const MAX_WORKER_FRAMES: usize = 2048;
pub const MAX_WORKER_AUDIO_BUSES: usize = 4;
pub const MAX_WORKER_AUDIO_CHANNELS: usize = 8;
pub const MAX_SCAN_CANDIDATES: usize = 8192;
pub const MAX_SCAN_DIRECTORIES: usize = 65536;
/// Linked folders a scan lists as skipped before it stops listing them.
pub const MAX_SKIPPED_SCAN_LINKS: usize = 256;
pub const DEFAULT_SCAN_DEADLINE: Duration = Duration::from_secs(10);
/// Whole-directory scan budget; each plugin still gets `DEFAULT_SCAN_DEADLINE`.
pub const LIBRARY_SCAN_DEADLINE: Duration = Duration::from_secs(45);
pub const MAX_PLUGIN_STATE_BYTES: usize = 16 * 1024 * 1024;
pub const WORKER_HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(100);
pub const MAX_PARAMETER_EVENTS: usize = 4096;
pub const MAX_AUTOMATIC_WORKER_RESTARTS: u32 = 2;
pub const MAX_PARAMETER_DESCRIPTORS: usize = 4096;
pub const MAX_PARAMETER_TITLE_BYTES: usize = 128;
// JSON encodes each opaque byte as up to four characters (255 plus comma).
// Keep the advertised binary-state bound usable at its worst-case wire size.
pub const MAX_WORKER_MESSAGE_BYTES: usize = 4 * MAX_PLUGIN_STATE_BYTES + 1024 * 1024;
pub const MAX_WORKER_FAILURE_CODE_BYTES: usize = 128;
pub const MAX_WORKER_DIAGNOSTIC_BYTES: usize = 8 * 1024;
pub const MAX_WORKER_STATE_BYTES: usize = MAX_PLUGIN_STATE_BYTES;
pub const WORKER_PROTOCOL_VERSION: u16 = 1;
pub const MAX_WORKER_LATENCY_MS: u32 = 10_000;
pub const WORKER_RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);
pub const WORKER_CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
pub const MIN_WORKER_SAMPLE_RATE_HZ: u32 = 8_000;
pub const MAX_WORKER_SAMPLE_RATE_HZ: u32 = 192_000;
pub const DEFAULT_WORKER_SAMPLE_RATE_HZ: u32 = 48_000;

/// Registers the calling thread with the MMCSS "Pro Audio" task while alive.
///
/// Plugin audio crosses two ordinary threads: the host bridge thread and the
/// worker process loop. At normal priority either can be descheduled for
/// several milliseconds under desktop load, and a block that returns late is
/// played as silence (an audible click). Registration is best effort: without
/// it processing continues at normal priority. Must be dropped on the
/// registering thread, which `!Send` enforces.
pub struct ProAudioThread {
    #[cfg(windows)]
    handle: isize,
    _not_send: std::marker::PhantomData<*const ()>,
}

#[cfg(windows)]
#[link(name = "avrt")]
unsafe extern "system" {
    fn AvSetMmThreadCharacteristicsW(task_name: *const u16, task_index: *mut u32) -> isize;
    fn AvRevertMmThreadCharacteristics(handle: isize) -> i32;
    fn AvSetMmThreadPriority(handle: isize, priority: i32) -> i32;
}

/// `AVRT_PRIORITY_LOW`: one step below the audio callback's own relative
/// priority (`AVRT_PRIORITY_NORMAL`, which the audio service thread keeps).
#[cfg(windows)]
const AVRT_PRIORITY_LOW: i32 = -1;

/// Whether the bridge threads sit below the audio thread inside the MMCSS
/// task. On by default; the switch exists so a measurement can compare.
static BRIDGE_BELOW_AUDIO: AtomicBool = AtomicBool::new(true);

/// The wake override: 0 follows the rule (`wake_wanted`), 1 never wakes,
/// 2 always wakes. Only a measurement sets it.
static WAKE_MODE: AtomicU8 = AtomicU8::new(0);

/// A fixed pipeline of more quanta than this is not woken: its result is not
/// due for at least two quanta (5 ms) and the bridge thread's own
/// high-resolution timer polls every half millisecond, so the wake buys
/// nothing, and under desktop load a woken thread was seen to preempt the
/// audio callback for 0.3-2 ms. A one-quantum pipeline (a device that hands
/// over a quantum at a time) has 2.7 ms for a round trip and still needs it
/// (measured: without the wake, depth 1 at a 1.5 ms plugin lost 4% to 36%).
const WAKE_UP_TO_DEPTH: u32 = 1;

/// Whether the callback wakes the bridge thread after handing it an input:
/// for a one-quantum or a still-learned depth, and at every depth where the
/// system has no high-resolution timer for the thread to poll with.
fn wake_wanted(fixed_depth: Option<u32>) -> bool {
    match WAKE_MODE.load(Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            WAKE_WORKER_FROM_CALLBACK
                && (idle_wait::callback_wake_needed()
                    || fixed_depth.is_none_or(|depth| depth <= WAKE_UP_TO_DEPTH))
        }
    }
}

/// Measurement hook: force the wake on or off (`None` follows the rule) and
/// choose whether bridge threads started afterwards rank below the audio
/// thread.
#[doc(hidden)]
pub fn set_measurement_scheduling(wake: Option<bool>, bridge_below_audio: bool) {
    WAKE_MODE.store(
        match wake {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Ordering::Relaxed,
    );
    BRIDGE_BELOW_AUDIO.store(bridge_below_audio, Ordering::Relaxed);
}

impl ProAudioThread {
    pub fn enter() -> Self {
        #[cfg(windows)]
        {
            let task: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
            let mut index = 0_u32;
            // SAFETY: `task` is a NUL-terminated UTF-16 string that outlives
            // the call and `index` is a valid out pointer. The API affects
            // only the calling thread; a zero handle means registration
            // failed and nothing needs to be released.
            let handle = unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) };
            Self {
                handle,
                _not_send: std::marker::PhantomData,
            }
        }
        #[cfg(not(windows))]
        Self {
            _not_send: std::marker::PhantomData,
        }
    }

    /// Register as Pro Audio, then rank this thread below the audio callback
    /// thread (which keeps the normal relative priority). The audio thread
    /// hands this thread work and must never be preempted by it: with equal
    /// ranks a woken bridge thread could take the core the callback is on.
    pub fn enter_below_audio() -> Self {
        let guard = Self::enter();
        #[cfg(windows)]
        if guard.handle != 0 && BRIDGE_BELOW_AUDIO.load(Ordering::Relaxed) {
            // SAFETY: the handle came from the successful registration above
            // on this thread; the call only changes this thread's rank, and
            // a failure leaves the normal rank.
            unsafe {
                AvSetMmThreadPriority(guard.handle, AVRT_PRIORITY_LOW);
            }
        }
        guard
    }

    pub fn registered(&self) -> bool {
        #[cfg(windows)]
        return self.handle != 0;
        #[cfg(not(windows))]
        false
    }
}

impl Drop for ProAudioThread {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.handle != 0 {
            // SAFETY: the handle came from a successful registration on this
            // same thread (the guard is `!Send`) and is released once.
            unsafe {
                AvRevertMmThreadCharacteristics(self.handle);
            }
        }
    }
}

/// Milliseconds since the Unix epoch used for cross-process frame deadlines.
pub fn worker_clock_tick() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginFormat {
    Vst3,
    Vst2,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginCompatibility {
    SupportedVst3X64,
    SupportedVst2X64Gated,
    /// A 32-bit plugin, hosted by the 32-bit worker process.
    SupportedVst3X86,
    SupportedVst2X86,
    UnsupportedFormat,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeArchitecture {
    X64,
    X86,
    Arm64,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InspectionError {
    OutsideConfiguredRoot,
    UnsupportedExtension,
    Missing,
    TooLarge,
    NotPe,
    UnsupportedArchitecture,
    Cancelled,
    DeadlineExceeded,
    Io(String),
}

impl InspectionError {
    /// Stable machine-readable diagnostic for API/CLI consumers.
    pub fn code(&self) -> &'static str {
        match self {
            Self::OutsideConfiguredRoot => "outsideConfiguredRoot",
            Self::UnsupportedExtension => "unsupportedExtension",
            Self::Missing => "missing",
            Self::TooLarge => "tooLarge",
            Self::NotPe => "notPe",
            Self::UnsupportedArchitecture => "unsupportedArchitecture",
            Self::Cancelled => "cancelled",
            Self::DeadlineExceeded => "deadlineExceeded",
            Self::Io(_) => "io",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IdentityVerificationError {
    Inspection(InspectionError),
    Changed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StateError {
    Empty,
    InvalidVersion,
    TooLarge,
    VersionMismatch,
    IntegrityMismatch,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StateFileError {
    InvalidRoot,
    InvalidAssetId,
    OutsideRoot,
    Exists,
    TooLarge,
    Io(String),
    InvalidState(StateError),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PluginStateAsset {
    pub version: u32,
    pub bytes: Vec<u8>,
    pub sha256: String,
}

impl PluginStateAsset {
    pub fn new(version: u32, bytes: Vec<u8>) -> Result<Self, StateError> {
        if version == 0 {
            return Err(StateError::InvalidVersion);
        }
        if bytes.is_empty() {
            return Err(StateError::Empty);
        }
        if bytes.len() > MAX_PLUGIN_STATE_BYTES {
            return Err(StateError::TooLarge);
        }
        let sha256 = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Self {
            version,
            bytes,
            sha256,
        })
    }

    pub fn verify_for_restore(&self, expected_version: u32) -> Result<&[u8], StateError> {
        if self.version == 0 || expected_version == 0 {
            return Err(StateError::InvalidVersion);
        }
        if self.bytes.is_empty() {
            return Err(StateError::Empty);
        }
        if self.bytes.len() > MAX_PLUGIN_STATE_BYTES {
            return Err(StateError::TooLarge);
        }
        if self.version != expected_version {
            return Err(StateError::VersionMismatch);
        }
        let digest: String = Sha256::digest(&self.bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if digest != self.sha256 {
            return Err(StateError::IntegrityMismatch);
        }
        Ok(&self.bytes)
    }
}

pub fn write_state_asset(
    root: &Path,
    asset_id: &str,
    asset: &PluginStateAsset,
) -> Result<PathBuf, StateFileError> {
    asset
        .verify_for_restore(asset.version)
        .map_err(StateFileError::InvalidState)?;
    let root_metadata = fs::symlink_metadata(root).map_err(|_| StateFileError::InvalidRoot)?;
    if !root_metadata.is_dir() || is_reparse_point(&root_metadata) {
        return Err(StateFileError::InvalidRoot);
    }
    let canonical_root = fs::canonicalize(root).map_err(|_| StateFileError::InvalidRoot)?;
    if !canonical_root.is_dir() {
        return Err(StateFileError::InvalidRoot);
    }
    if !is_safe_asset_id(asset_id) {
        return Err(StateFileError::InvalidAssetId);
    }
    let path = canonical_root.join(format!("{asset_id}.bin"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                StateFileError::Exists
            } else {
                StateFileError::Io(error.to_string())
            }
        })?;
    file.write_all(&asset.bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| StateFileError::Io(error.to_string()))?;
    Ok(path)
}

pub fn read_state_asset(
    root: &Path,
    path: &Path,
    version: u32,
    expected_sha256: &str,
) -> Result<PluginStateAsset, StateFileError> {
    let root_metadata = fs::symlink_metadata(root).map_err(|_| StateFileError::InvalidRoot)?;
    if !root_metadata.is_dir() || is_reparse_point(&root_metadata) {
        return Err(StateFileError::InvalidRoot);
    }
    let canonical_root = fs::canonicalize(root).map_err(|_| StateFileError::InvalidRoot)?;
    let path_metadata =
        fs::symlink_metadata(path).map_err(|error| StateFileError::Io(error.to_string()))?;
    if path_has_reparse_component(path, &canonical_root)
        .map_err(|error| StateFileError::Io(error.to_string()))?
        || is_reparse_point(&path_metadata)
    {
        return Err(StateFileError::OutsideRoot);
    }
    let canonical_path =
        fs::canonicalize(path).map_err(|error| StateFileError::Io(error.to_string()))?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(StateFileError::OutsideRoot);
    }
    if canonical_path.parent() != Some(canonical_root.as_path()) {
        return Err(StateFileError::OutsideRoot);
    }
    let metadata =
        fs::metadata(&canonical_path).map_err(|error| StateFileError::Io(error.to_string()))?;
    if metadata.len() > MAX_PLUGIN_STATE_BYTES as u64 {
        return Err(StateFileError::TooLarge);
    }
    let file =
        fs::File::open(canonical_path).map_err(|error| StateFileError::Io(error.to_string()))?;
    let mut bytes = Vec::with_capacity(metadata.len().min(MAX_PLUGIN_STATE_BYTES as u64) as usize);
    file.take(MAX_PLUGIN_STATE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| StateFileError::Io(error.to_string()))?;
    if bytes.len() > MAX_PLUGIN_STATE_BYTES {
        return Err(StateFileError::TooLarge);
    }
    let asset = PluginStateAsset::new(version, bytes).map_err(StateFileError::InvalidState)?;
    if !is_sha256(expected_sha256) || asset.sha256 != expected_sha256 {
        return Err(StateFileError::InvalidState(StateError::IntegrityMismatch));
    }
    asset
        .verify_for_restore(version)
        .map_err(StateFileError::InvalidState)?;
    Ok(asset)
}

fn is_safe_asset_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn path_has_reparse_component(path: &Path, root: &Path) -> std::io::Result<bool> {
    let mut current = path.to_path_buf();
    loop {
        if current == root {
            return Ok(false);
        }
        if current.exists() && is_reparse_point(&fs::symlink_metadata(&current)?) {
            return Ok(true);
        }
        if !current.pop() {
            return Ok(false);
        }
    }
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PluginMetadata {
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub class_ids: Vec<String>,
    /// The bundle declares itself an instrument (synth) in its metadata.
    pub instrument: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginIdentity {
    pub path: PathBuf,
    pub binary_path: PathBuf,
    pub format: PluginFormat,
    pub architecture: PeArchitecture,
    pub file_bytes: u64,
    pub sha256: String,
    pub metadata: PluginMetadata,
}

impl PluginIdentity {
    /// Passive metadata hint for inspection only. Explicit scans obtain the
    /// exact role from the isolated worker, not the binary or sidecar hints.
    pub fn is_instrument(&self) -> bool {
        self.metadata.instrument
            && matches!(self.architecture, PeArchitecture::X64 | PeArchitecture::X86)
            && self.format != PluginFormat::Unknown
    }

    /// Whether the plugin can be hosted at all. Instruments and effects share
    /// the same rules; the Instrument tool and the effect tool each check the
    /// kind where they add the plugin.
    pub fn compatibility(&self) -> PluginCompatibility {
        match (self.format, self.architecture) {
            (PluginFormat::Vst3, PeArchitecture::X64) => PluginCompatibility::SupportedVst3X64,
            (PluginFormat::Vst3, PeArchitecture::X86) => PluginCompatibility::SupportedVst3X86,
            (PluginFormat::Vst2, PeArchitecture::X64) if cfg!(windows) => {
                PluginCompatibility::SupportedVst2X64Gated
            }
            (PluginFormat::Vst2, PeArchitecture::X86) if cfg!(windows) => {
                PluginCompatibility::SupportedVst2X86
            }
            _ => PluginCompatibility::UnsupportedFormat,
        }
    }

    /// Reinspect the exact selected path before a worker is launched. This
    /// prevents a discovery result from authorizing a replacement binary or
    /// reparse-point path. Optional module metadata is intentionally excluded:
    /// execution authorization is bound to the canonical binary fingerprint.
    pub fn verify_current(
        &self,
        configured_roots: &[PathBuf],
    ) -> Result<(), IdentityVerificationError> {
        self.verify_current_with_control(configured_roots, None, false)
    }

    fn verify_current_with_control(
        &self,
        configured_roots: &[PathBuf],
        control: Option<&ScanControl>,
        discovery: bool,
    ) -> Result<(), IdentityVerificationError> {
        let current = inspect_binary_with_control(&self.path, configured_roots, control, discovery)
            .map_err(IdentityVerificationError::Inspection)?;
        if current.path != self.path
            || current.binary_path != self.binary_path
            || current.format != self.format
            || current.architecture != self.architecture
            || current.file_bytes != self.file_bytes
            || current.sha256 != self.sha256
        {
            return Err(IdentityVerificationError::Changed);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScanEntry {
    pub path: PathBuf,
    pub identity: Option<PluginIdentity>,
    pub error: Option<InspectionError>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScanError {
    InvalidRoot,
    TooManyCandidates,
    TooManyDirectories,
    Cancelled,
    DeadlineExceeded,
    Io(String),
}

impl ScanError {
    /// Stable machine-readable diagnostic for a directory scan failure.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRoot => "invalidRoot",
            Self::TooManyCandidates => "tooManyCandidates",
            Self::TooManyDirectories => "tooManyDirectories",
            Self::Cancelled => "cancelled",
            Self::DeadlineExceeded => "deadlineExceeded",
            Self::Io(_) => "io",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScanControl {
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

impl ScanControl {
    pub fn with_deadline(deadline: Instant) -> Self {
        Self {
            deadline,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn default_deadline() -> Self {
        Self::with_deadline(Instant::now() + DEFAULT_SCAN_DEADLINE)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn for_candidate(&self) -> Self {
        let candidate_deadline = Instant::now()
            .checked_add(DEFAULT_SCAN_DEADLINE)
            .unwrap_or(self.deadline);
        Self {
            deadline: self.deadline.min(candidate_deadline),
            cancelled: Arc::clone(&self.cancelled),
        }
    }

    fn check(&self) -> Result<(), ScanError> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(ScanError::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(ScanError::DeadlineExceeded);
        }
        Ok(())
    }
}

pub fn inspect_binary(
    path: &Path,
    configured_roots: &[PathBuf],
) -> Result<PluginIdentity, InspectionError> {
    inspect_binary_with_control(path, configured_roots, None, false)
}

fn inspect_binary_with_control(
    path: &Path,
    configured_roots: &[PathBuf],
    control: Option<&ScanControl>,
    discovery: bool,
) -> Result<PluginIdentity, InspectionError> {
    let canonical = fs::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            InspectionError::Missing
        } else {
            InspectionError::Io(error.to_string())
        }
    })?;
    if !configured_roots
        .iter()
        .any(|root| root_contains(root, &canonical))
    {
        return Err(InspectionError::OutsideConfiguredRoot);
    }
    let mut format = match canonical
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        Some("vst3") => PluginFormat::Vst3,
        // The PE export is checked below before a DLL is classified as VST2.
        Some("dll") => PluginFormat::Unknown,
        _ => return Err(InspectionError::UnsupportedExtension),
    };
    let binary_path = resolve_binary_path(&canonical)?;
    if !configured_roots
        .iter()
        .any(|root| root_contains(root, &binary_path))
    {
        return Err(InspectionError::OutsideConfiguredRoot);
    }
    let metadata =
        fs::metadata(&binary_path).map_err(|error| InspectionError::Io(error.to_string()))?;
    if metadata.len() > MAX_PLUGIN_BYTES {
        return Err(InspectionError::TooLarge);
    }
    let mut file =
        fs::File::open(&binary_path).map_err(|error| InspectionError::Io(error.to_string()))?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        if let Some(control) = control {
            match control.check() {
                Ok(()) => {}
                Err(ScanError::Cancelled) => return Err(InspectionError::Cancelled),
                Err(ScanError::DeadlineExceeded) => return Err(InspectionError::DeadlineExceeded),
                Err(error) => {
                    return Err(InspectionError::Io(format!(
                        "scan control failed: {error:?}"
                    )))
                }
            }
        }
        let read = file
            .read(&mut chunk)
            .map_err(|error| InspectionError::Io(error.to_string()))?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if bytes.len() as u64 > MAX_PLUGIN_BYTES {
            return Err(InspectionError::TooLarge);
        }
    }
    let architecture = parse_pe_architecture(&bytes).ok_or(InspectionError::NotPe)?;
    if !matches!(architecture, PeArchitecture::X64 | PeArchitecture::X86) {
        return Err(InspectionError::UnsupportedArchitecture);
    }
    let has_export = |names: &[&[u8]]| -> Result<bool, InspectionError> {
        let found = pe_export_exists(&bytes, names, control).unwrap_or(false);
        match control.map(ScanControl::check) {
            Some(Err(ScanError::Cancelled)) => Err(InspectionError::Cancelled),
            Some(Err(ScanError::DeadlineExceeded)) => Err(InspectionError::DeadlineExceeded),
            _ => Ok(found),
        }
    };
    if format == PluginFormat::Unknown && has_export(&[b"VSTPluginMain", b"main"])? {
        format = PluginFormat::Vst2;
    }
    if discovery && format == PluginFormat::Vst3 && !has_export(&[b"GetPluginFactory"])? {
        // A .vst3 suffix alone must not authorize running an arbitrary DLL.
        return Err(InspectionError::NotPe);
    }
    let digest = Sha256::digest(&bytes);
    let (mut plugin_metadata, classes_listed) =
        if format == PluginFormat::Vst3 && canonical.is_dir() {
            read_plugin_metadata(&canonical)
        } else {
            (PluginMetadata::default(), false)
        };
    // No class list in the metadata (many JUCE builds ship without
    // `moduleinfo.json`): read the class category from the binary's own bytes.
    if format == PluginFormat::Vst3 && !plugin_metadata.instrument && !classes_listed {
        plugin_metadata.instrument = binary_declares_vst3_instrument(&bytes);
    }
    Ok(PluginIdentity {
        path: canonical,
        binary_path,
        format,
        architecture,
        file_bytes: metadata.len(),
        sha256: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        metadata: plugin_metadata,
    })
}

/// Whether a VST3 binary holds an instrument class category such as
/// `Instrument|Synth`. A VST3 class declares its sub-categories as one plain
/// string in the module, so this needs no plugin code to run. The bare word
/// "Instrument" is not enough (frameworks embed it in effects too), and
/// `Fx|Instrument` is an effect, so the match must start a string and be
/// followed by a sub-category. Measured on 2026-11-14: Surge XT, RipplerX and
/// PolyMAX match; 30 effects (Dragonfly, Zam, Surge XT Effects, tiagolr, UADx)
/// do not. A module with both an effect and an instrument class is listed as an
/// instrument.
fn binary_declares_vst3_instrument(bytes: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"Instrument|";
    // A module that carries the whole category table (JUCE does, for example
    // TDR Nova) lists instrument and effect categories side by side, so the
    // strings say nothing about this plugin. Do not guess an instrument from
    // them; explicit discovery ignores all passive hints anyway.
    const TABLE: [&[u8]; 5] = [
        b"Instrument|Drum",
        b"Instrument|Piano",
        b"Instrument|Sampler",
        b"Fx|Reverb",
        b"Fx|Delay",
    ];
    if TABLE
        .iter()
        .all(|category| contains_whole_string(bytes, category))
    {
        return false;
    }
    // DPF plugins (Kars, Nekobi) declare the bare category `Instrument` as a
    // string of its own. Accept it only when the module declares no effect
    // category, so a framework's embedded word cannot turn an effect into one.
    // Measured 2026-11-14: Kars and Nekobi match; no effect in the corpus does.
    if contains_whole_string(bytes, b"Instrument")
        && !contains_whole_string(bytes, b"Fx")
        && !bytes.windows(3).any(|window| window == b"Fx|")
    {
        return true;
    }
    let mut from = 0;
    while let Some(offset) = bytes[from..]
        .windows(NEEDLE.len())
        .position(|window| window == NEEDLE)
    {
        let at = from + offset;
        let starts_string = at == 0 || bytes[at - 1] == 0;
        let has_sub_category = bytes
            .get(at + NEEDLE.len())
            .is_some_and(u8::is_ascii_alphabetic);
        if starts_string && has_sub_category {
            return true;
        }
        from = at + 1;
    }
    false
}

/// Whether `needle` appears as a complete NUL-delimited string.
fn contains_whole_string(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len() + 2).any(|window| {
        window[0] == 0 && window[needle.len() + 1] == 0 && &window[1..=needle.len()] == needle
    })
}

/// The bundle's metadata, and whether it listed its audio classes (when it
/// did, their categories are trusted and the binary is not searched).
fn read_plugin_metadata(bundle: &Path) -> (PluginMetadata, bool) {
    let (mut metadata, classes_listed) = read_module_info(bundle);
    metadata.instrument = metadata.instrument || bundle_manifest_declares_synth(bundle);
    (metadata, classes_listed)
}

/// Read a bounded JSON metadata file from `Contents/Resources` of a bundle.
fn read_bundle_json(bundle: &Path, name: &str) -> Option<serde_json::Value> {
    let file = fs::File::open(bundle.join("Contents").join("Resources").join(name)).ok()?;
    let mut bytes = Vec::new();
    if file
        .take(MAX_PLUGIN_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_PLUGIN_METADATA_BYTES
    {
        return None;
    }
    serde_json::from_slice(&strip_json_trailing_commas(&bytes)).ok()
}

/// Universal Audio bundles carry no `moduleinfo.json`; their own
/// `manifest.json` declares synths (`"is_synth": true`). Metadata only: the
/// scan never runs plugin code.
fn bundle_manifest_declares_synth(bundle: &Path) -> bool {
    read_bundle_json(bundle, "manifest.json")
        .and_then(|value| value.get("is_synth").and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

fn read_module_info(bundle: &Path) -> (PluginMetadata, bool) {
    let path = bundle
        .join("Contents")
        .join("Resources")
        .join("moduleinfo.json");
    let Ok(file) = fs::File::open(path) else {
        return (PluginMetadata::default(), false);
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_PLUGIN_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_PLUGIN_METADATA_BYTES
    {
        return (PluginMetadata::default(), false);
    }
    let normalized = strip_json_trailing_commas(&bytes);
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&normalized) else {
        return (PluginMetadata::default(), false);
    };
    let vendor = value
        .get("Factory Info")
        .and_then(|info| info.get("Vendor"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 128)
        .map(str::to_owned);
    let version = value
        .get("Version")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 128)
        .map(str::to_owned);
    let mut class_ids = Vec::new();
    if let Some(entries) = value
        .get("Compatibility")
        .and_then(serde_json::Value::as_array)
    {
        for entry in entries {
            let Some(id) = entry.get("New").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if id.len() <= 32
                && class_ids.len() < 256
                && !class_ids.iter().any(|existing| existing == id)
            {
                class_ids.push(id.to_owned());
            }
        }
    }
    // VST3 compatibility entries are not guaranteed to put the audio module
    // before its controller. Prefer the declared audio-module CID so a later
    // worker binding cannot accidentally select a controller class.
    if let Some(classes) = value.get("Classes").and_then(serde_json::Value::as_array) {
        let audio_class_ids = classes
            .iter()
            .filter(|class| {
                class.get("Category").and_then(serde_json::Value::as_str)
                    == Some("Audio Module Class")
            })
            .filter_map(|class| class.get("CID").and_then(serde_json::Value::as_str))
            .filter(|id| id.len() <= 32 && class_ids.iter().any(|existing| existing == id))
            .take(256)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if !audio_class_ids.is_empty() {
            class_ids = audio_class_ids;
        }
    }
    // An instrument module declares only audio classes whose VST3
    // sub-categories include "Instrument" (an array or a "|" list).
    let audio_sub_categories = value
        .get("Classes")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter(|class| {
            class.get("Category").and_then(serde_json::Value::as_str) == Some("Audio Module Class")
        })
        .map(|class| match class.get("Sub Categories") {
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .any(|item| item == "Instrument"),
            Some(serde_json::Value::String(list)) => {
                list.split('|').any(|item| item == "Instrument")
            }
            _ => false,
        })
        .collect::<Vec<_>>();
    let instrument = !audio_sub_categories.is_empty()
        && audio_sub_categories.iter().all(|instrument| *instrument);
    (
        PluginMetadata {
            instrument,
            vendor,
            version,
            class_ids,
        },
        !audio_sub_categories.is_empty(),
    )
}

fn strip_json_trailing_commas(bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(bytes.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            result.push(byte);
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if byte == b'"' {
            in_string = true;
            result.push(byte);
            index += 1;
            continue;
        }
        if byte == b',' {
            let mut next = index + 1;
            while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                next += 1;
            }
            if next < bytes.len() && matches!(bytes[next], b'}' | b']') {
                index += 1;
                continue;
            }
        }
        result.push(byte);
        index += 1;
    }
    result
}

fn resolve_binary_path(path: &Path) -> Result<PathBuf, InspectionError> {
    if !path.is_dir() {
        return Ok(path.to_path_buf());
    }
    // 64-bit bundles keep their binary in `x86_64-win`, 32-bit ones in
    // `x86-win` (VST3 bundle layout). Prefer the 64-bit folder.
    let contents = [
        path.join("Contents").join("x86_64-win"),
        path.join("Contents").join("x86-win"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_dir())
    .unwrap_or_else(|| path.join("Contents").join("x86_64-win"));
    let entries = fs::read_dir(&contents).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            InspectionError::Missing
        } else {
            InspectionError::Io(error.to_string())
        }
    })?;
    let mut binaries = Vec::with_capacity(2);
    for entry in entries {
        let path = entry
            .map_err(|error| InspectionError::Io(error.to_string()))?
            .path();
        if path.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vst3"))
        {
            binaries.push(path);
            if binaries.len() > 1 {
                return Err(InspectionError::NotPe);
            }
        }
    }
    binaries.sort();
    if binaries.len() != 1 {
        return Err(InspectionError::NotPe);
    }
    fs::canonicalize(&binaries[0]).map_err(|error| InspectionError::Io(error.to_string()))
}

/// Enumerates one explicitly selected directory without executing its files.
/// Every candidate is returned, including unsupported/error entries.
pub fn scan_directory(root: &Path) -> Result<Vec<ScanEntry>, ScanError> {
    // One plugin gets `DEFAULT_SCAN_DEADLINE`; a whole library gets longer,
    // still below the UI's 60 s request bound.
    scan_directory_with_control(
        root,
        &ScanControl::with_deadline(Instant::now() + LIBRARY_SCAN_DEADLINE),
    )
}

pub fn scan_directory_with_control(
    root: &Path,
    control: &ScanControl,
) -> Result<Vec<ScanEntry>, ScanError> {
    scan_directory_with_probe(root, control, |_, _, _| {})
}

/// Visit each inspected candidate within the same deadline as its inspection.
/// Only an explicit, authorized scan supplies a probe; passive callers never
/// load a plugin. The callback gets the resolved configured root.
pub fn scan_directory_with_probe(
    root: &Path,
    control: &ScanControl,
    mut probe: impl FnMut(&ScanEntry, &Path, &ScanControl),
) -> Result<Vec<ScanEntry>, ScanError> {
    // A user may explicitly choose a junction to an external plugin drive.
    // Grant its resolved root, not arbitrary links encountered underneath it.
    let canonical_root = resolve_scan_root(root)?;
    let root = canonical_root.as_path();
    let root_metadata = fs::symlink_metadata(root).map_err(|_| ScanError::InvalidRoot)?;
    if !root_metadata.is_dir() || is_reparse_point(&root_metadata) {
        return Err(ScanError::InvalidRoot);
    }
    control.check()?;
    let mut candidates = Vec::new();
    let mut skipped = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    let mut directories_seen = 1;
    while let Some(directory) = directories.pop() {
        control.check()?;
        // Only an unreadable root fails the scan. One protected or vanished
        // subfolder must not hide every other plugin in the library.
        let listing = match fs::read_dir(&directory) {
            Ok(listing) => listing,
            Err(error) if directory == root => return Err(ScanError::Io(error.to_string())),
            Err(_) => continue,
        };
        for entry in listing {
            control.check()?;
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .map(|value| value.to_ascii_lowercase());
            if matches!(extension.as_deref(), Some("vst3") | Some("dll")) {
                candidates.push(path);
                if candidates.len() > MAX_SCAN_CANDIDATES {
                    return Err(ScanError::TooManyCandidates);
                }
            } else if is_reparse_point(&metadata) {
                // Report skipped linked folders, bounded. Linked files that
                // are not plugins (cloud placeholders) are not worth listing.
                if !path.is_dir() || skipped.len() >= MAX_SKIPPED_SCAN_LINKS {
                    continue;
                }
                skipped.push(ScanEntry {
                    path,
                    identity: None,
                    error: Some(InspectionError::OutsideConfiguredRoot),
                });
            } else if metadata.is_dir() {
                directories_seen += 1;
                if directories_seen > MAX_SCAN_DIRECTORIES {
                    return Err(ScanError::TooManyDirectories);
                }
                directories.push(path);
            }
        }
    }
    candidates.sort();
    let mut entries = inspect_scan_candidates(root, candidates, control, &mut probe)?;
    entries.extend(skipped);
    Ok(entries)
}

/// Inspect the plugin candidates a directory walk found. Cancellation fails
/// the scan; running out of time keeps every result verified so far.
fn inspect_scan_candidates(
    root: &Path,
    candidates: Vec<PathBuf>,
    control: &ScanControl,
    mut probe: impl FnMut(&ScanEntry, &Path, &ScanControl),
) -> Result<Vec<ScanEntry>, ScanError> {
    let mut entries = Vec::with_capacity(candidates.len());
    for path in candidates {
        // Out of time: keep what was verified and list the rest as not
        // inspected, instead of discarding the whole library's result.
        match control.check() {
            Ok(()) => {}
            Err(ScanError::DeadlineExceeded) => {
                entries.push(ScanEntry {
                    path,
                    identity: None,
                    error: Some(InspectionError::DeadlineExceeded),
                });
                continue;
            }
            Err(error) => return Err(error),
        }
        let candidate_control = control.for_candidate();
        let entry = match inspect_binary_with_control(
            &path,
            &[root.to_path_buf()],
            Some(&candidate_control),
            false,
        ) {
            Ok(identity) => ScanEntry {
                path,
                identity: Some(identity),
                error: None,
            },
            Err(InspectionError::Cancelled) => return Err(ScanError::Cancelled),
            Err(error) => ScanEntry {
                path,
                identity: None,
                error: Some(error),
            },
        };
        if entry.identity.is_some() {
            probe(&entry, root, &candidate_control);
            if let Err(ScanError::Cancelled) = control.check() {
                return Err(ScanError::Cancelled);
            }
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn root_contains(root: &Path, candidate: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(root) else {
        return false;
    };
    if !metadata.is_dir() || path_has_reparse_ancestor(root) {
        return false;
    }
    fs::canonicalize(root)
        .map(|root| candidate.starts_with(root))
        .unwrap_or(false)
}

/// The folder a scan reads and grants. The caller's own spelling is kept (so
/// saved routes and the UI keep matching) unless it passes through a junction
/// or symbolic link, for example a plugin folder on another drive. Only then
/// is it resolved, in the ordinary drive form, so the granted root is a real
/// directory and links found underneath it stay refused.
pub fn resolve_scan_root(root: &Path) -> Result<PathBuf, ScanError> {
    fs::symlink_metadata(root).map_err(|_| ScanError::InvalidRoot)?;
    if !path_has_reparse_ancestor(root) {
        return Ok(root.to_path_buf());
    }
    Ok(loadable_plugin_path(
        &fs::canonicalize(root).map_err(|_| ScanError::InvalidRoot)?,
    ))
}

fn path_has_reparse_ancestor(path: &Path) -> bool {
    let mut current = Some(path);
    while let Some(component) = current {
        if let Ok(metadata) = fs::symlink_metadata(component) {
            if is_reparse_point(&metadata) {
                return true;
            }
        }
        current = component.parent();
    }
    false
}

fn parse_pe_architecture(bytes: &[u8]) -> Option<PeArchitecture> {
    if bytes.len() < 0x40 || bytes.get(0..2) != Some(b"MZ") {
        return None;
    }
    let pe_offset = u32::from_le_bytes(bytes.get(0x3c..0x40)?.try_into().ok()?) as usize;
    let signature_end = pe_offset.checked_add(4)?;
    if bytes.get(pe_offset..signature_end)? != b"PE\0\0" {
        return None;
    }
    match u16::from_le_bytes(bytes.get(pe_offset + 4..pe_offset + 6)?.try_into().ok()?) {
        0x8664 => Some(PeArchitecture::X64),
        0x014c => Some(PeArchitecture::X86),
        0xaa64 => Some(PeArchitecture::Arm64),
        _ => Some(PeArchitecture::Unknown),
    }
}

fn pe_export_exists(bytes: &[u8], wanted: &[&[u8]], control: Option<&ScanControl>) -> Option<bool> {
    let Some(pe_offset) = bytes
        .get(0x3c..0x40)
        .and_then(|value| value.try_into().ok())
        .map(u32::from_le_bytes)
        .map(|value| value as usize)
    else {
        return Some(false);
    };
    let Some(number_of_sections) = read_u16(bytes, pe_offset.checked_add(6)?) else {
        return Some(false);
    };
    // The Windows loader caps PE images at 96 sections. Export ordinals
    // are 16-bit; bound the name walk as well, even for an invalid image.
    if number_of_sections > 96 {
        return None;
    }
    let Some(optional_size) = read_u16(bytes, pe_offset.checked_add(20)?) else {
        return Some(false);
    };
    let optional = pe_offset.checked_add(24)?;
    // PE32+ (x64) keeps the export directory 112 bytes into the optional
    // header, PE32 (x86) 96 bytes in.
    let directory_offset = match read_u16(bytes, optional)? {
        0x20b => 112,
        0x10b => 96,
        _ => return Some(false),
    };
    let export_rva = read_u32(bytes, optional.checked_add(directory_offset)?)?;
    if export_rva == 0 {
        return Some(false);
    }
    let sections = optional.checked_add(optional_size as usize)?;
    let export_offset = rva_to_offset(bytes, export_rva, sections, number_of_sections)?;
    let number_of_names = read_u32(bytes, export_offset.checked_add(24)?)? as usize;
    if number_of_names > 65_536 {
        return None;
    }
    let names_rva = read_u32(bytes, export_offset.checked_add(32)?)?;
    let names_offset = rva_to_offset(bytes, names_rva, sections, number_of_sections)?;
    for index in 0..number_of_names {
        if index % 128 == 0 && control.is_some_and(|control| control.check().is_err()) {
            return None;
        }
        let entry = names_offset.checked_add(index.checked_mul(4)?)?;
        let name_rva = read_u32(bytes, entry)?;
        let name_offset = rva_to_offset(bytes, name_rva, sections, number_of_sections)?;
        let name = &bytes[name_offset..];
        if wanted
            .iter()
            .any(|wanted| name.starts_with(wanted) && name.get(wanted.len()) == Some(&0))
        {
            return Some(true);
        }
    }
    Some(false)
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn rva_to_offset(
    bytes: &[u8],
    rva: u32,
    sections: usize,
    number_of_sections: u16,
) -> Option<usize> {
    for index in 0..usize::from(number_of_sections) {
        let section = sections.checked_add(index.checked_mul(40)?)?;
        let virtual_size = read_u32(bytes, section.checked_add(8)?)?;
        let virtual_address = read_u32(bytes, section.checked_add(12)?)?;
        let raw_size = read_u32(bytes, section.checked_add(16)?)?;
        let size = virtual_size.max(raw_size);
        if rva >= virtual_address && rva - virtual_address < size {
            let raw_offset = read_u32(bytes, section.checked_add(20)?)?;
            return raw_offset
                .checked_add(rva - virtual_address)
                .map(|offset| offset as usize)
                .filter(|offset| *offset < bytes.len());
        }
    }
    None
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailureLedger {
    failures: u32,
    quarantined: bool,
    window_started: Option<Instant>,
}

impl FailureLedger {
    pub fn new() -> Self {
        Self {
            failures: 0,
            quarantined: false,
            window_started: None,
        }
    }
    pub fn failures(&self) -> u32 {
        self.failures
    }
    pub fn quarantined(&self) -> bool {
        self.quarantined
    }
    pub fn record_failure(&mut self) {
        self.record_failure_at(Instant::now());
    }

    pub fn record_failure_at(&mut self, now: Instant) {
        if self
            .window_started
            .is_some_and(|started| now.saturating_duration_since(started) > FAILURE_WINDOW)
        {
            self.failures = 0;
            self.quarantined = false;
            self.window_started = None;
        }
        if self.window_started.is_none() {
            self.window_started = Some(now);
        }
        self.failures = self.failures.saturating_add(1);
        if self.failures >= MAX_FAILURES_BEFORE_QUARANTINE {
            self.quarantined = true;
        }
    }
    pub fn deliberate_retry(&mut self) {
        self.failures = 0;
        self.quarantined = false;
        self.window_started = None;
    }
}

impl Default for FailureLedger {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerFrameError {
    InvalidChannels,
    InvalidFrameCount,
    WrongSampleCount,
    NonFiniteSample,
    SequenceRegression,
    DeadlineExpired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkerMessageError {
    TooShort,
    TooLarge { length: usize, maximum: usize },
    LengthMismatch { declared: usize, actual: usize },
    Json(String),
    InvalidFrame(WorkerFrameError),
    InvalidBusLayout(WorkerAudioBusLayoutError),
    InvalidBusFrames(WorkerAudioBusFramesError),
    InvalidBusDiscovery(bus_discovery::BusDiscoveryError),
    InvalidParameter(ParameterEventError),
    InvalidParameterDescriptor(ParameterDescriptorError),
    InvalidProgram,
    InvalidMidi(MidiEventError),
    InvalidEditor,
    InvalidProtocolVersion,
    InvalidPluginHash,
    InvalidFailureCode,
    InvalidState,
    InvalidLatency,
    Io(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerSessionState {
    AwaitingHello,
    AwaitingReady,
    Active,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerSessionError {
    InvalidExpectedHash,
    InvalidChannels,
    UnexpectedMessage,
    IdentityMismatch,
    Frame(WorkerFrameError),
    InvalidLatency,
    InvalidState,
    InvalidParameterDescriptor(ParameterDescriptorError),
    InvalidParameter(ParameterEventError),
    InvalidEditor,
    InvalidBusLayout(WorkerAudioBusLayoutError),
    InvalidBusFrames(WorkerAudioBusFramesError),
    BusLayoutMismatch,
    NoPendingBusResult,
    BusResultMismatch,
    BusResultExpired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerFailureAction {
    Silence,
    DryFallback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorkerFailurePolicy {
    protected_path: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerState {
    Stopped,
    Running,
    Failed,
    Quarantined,
}

/// Control-plane state for an optional worker-owned native editor. The editor
/// lifecycle is deliberately separate from processing generation ownership:
/// opening, closing, or failing an editor must not restart audio processing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorState {
    Closed,
    Open,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorError {
    AlreadyOpen,
    AlreadyClosed,
    NotOpen,
    RetryRequired,
}

/// A control-plane-issued authorization for attaching a native plugin editor
/// to a caller-owned window. The token is intentionally opaque to the worker;
/// the authenticated control transport is responsible for issuing it, while
/// the worker additionally verifies that the HWND still belongs to the bound
/// owner process before invoking native plugin code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditorParentAuthorization {
    parent_window: u64,
    owner_process_id: u32,
    token: String,
}

/// Trusted owner for native-editor parent capabilities. The key must be held
/// by the authenticated control plane/native shell; it is never sent to the
/// worker or included in diagnostics. A caller can persist the key in its
/// OS-protected credential store and issue UI capabilities from it once a
/// native shell owns an HWND.
pub struct EditorParentAuthorizationIssuer {
    key: [u8; 32],
}

impl EditorParentAuthorizationIssuer {
    pub fn from_key(key: [u8; 32]) -> Self {
        Self { key }
    }

    pub fn issue(
        &self,
        parent_window: u64,
        owner_process_id: u32,
    ) -> Result<EditorParentAuthorization, WorkerMessageError> {
        let mut digest = Sha256::new();
        digest.update(b"audiorouter/editor-parent/v1");
        digest.update(self.key);
        digest.update(parent_window.to_le_bytes());
        digest.update(owner_process_id.to_le_bytes());
        let digest = digest.finalize();
        let token = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        EditorParentAuthorization::from_parts(parent_window, owner_process_id, token)
    }
}

impl EditorParentAuthorization {
    fn from_parts(
        parent_window: u64,
        owner_process_id: u32,
        token: String,
    ) -> Result<Self, WorkerMessageError> {
        if parent_window == 0
            || usize::try_from(parent_window).is_err()
            || owner_process_id == 0
            || token.is_empty()
            || token.len() > MAX_WORKER_FAILURE_CODE_BYTES
        {
            return Err(WorkerMessageError::InvalidEditor);
        }
        Ok(Self {
            parent_window,
            owner_process_id,
            token,
        })
    }

    pub fn parent_window(&self) -> u64 {
        self.parent_window
    }

    pub fn owner_process_id(&self) -> u32 {
        self.owner_process_id
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EditorLifecycle {
    state: EditorState,
    processing_generation: u64,
}

impl EditorLifecycle {
    pub fn new(processing_generation: u64) -> Self {
        Self {
            state: EditorState::Closed,
            processing_generation,
        }
    }

    pub fn state(self) -> EditorState {
        self.state
    }

    pub fn processing_generation(self) -> u64 {
        self.processing_generation
    }

    pub fn open(&mut self) -> Result<(), EditorError> {
        match self.state {
            EditorState::Closed => {
                self.state = EditorState::Open;
                Ok(())
            }
            EditorState::Open => Err(EditorError::AlreadyOpen),
            EditorState::Failed => Err(EditorError::RetryRequired),
        }
    }

    pub fn close(&mut self) -> Result<(), EditorError> {
        if self.state == EditorState::Closed {
            return Err(EditorError::AlreadyClosed);
        }
        self.state = EditorState::Closed;
        Ok(())
    }

    pub fn fail(&mut self) -> Result<(), EditorError> {
        if self.state != EditorState::Open {
            return Err(EditorError::NotOpen);
        }
        self.state = EditorState::Failed;
        Ok(())
    }

    pub fn retry(&mut self) -> Result<(), EditorError> {
        if self.state != EditorState::Failed {
            return Err(EditorError::NotOpen);
        }
        self.state = EditorState::Closed;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerStartError {
    UnsupportedPlugin,
    Vst2AdapterUnavailable,
    Quarantined,
    AlreadyRunning,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerFailureReason {
    Immediate,
    HeartbeatTimeout,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerSupervisor {
    state: WorkerState,
    last_heartbeat: Option<Instant>,
    failures: FailureLedger,
    identity: Option<Box<PluginIdentity>>,
    last_failure: Option<WorkerFailureReason>,
}

/// Stable per-binary failure context exposed to the owning control plane.
/// Keeping the verified identity beside the quarantine ledger prevents a
/// replacement or diagnostic consumer from attributing a failure to a path
/// that has since been replaced by another binary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerFailureDiagnostic {
    pub identity: PluginIdentity,
    pub failure_count: u32,
    pub quarantined: bool,
    pub last_failure: Option<WorkerFailureReason>,
}

impl WorkerSupervisor {
    pub fn new() -> Self {
        Self {
            state: WorkerState::Stopped,
            last_heartbeat: None,
            failures: FailureLedger::new(),
            identity: None,
            last_failure: None,
        }
    }

    pub fn state(&self) -> WorkerState {
        self.state
    }

    pub fn failure_count(&self) -> u32 {
        self.failures.failures()
    }

    pub fn failure_diagnostic(&self) -> Option<WorkerFailureDiagnostic> {
        self.identity
            .as_deref()
            .cloned()
            .map(|identity| WorkerFailureDiagnostic {
                identity,
                failure_count: self.failures.failures(),
                quarantined: self.failures.quarantined(),
                last_failure: self.last_failure,
            })
    }

    /// Records lifecycle policy only; process creation belongs to the native worker adapter.
    pub fn start(
        &mut self,
        identity: &PluginIdentity,
        now: Instant,
    ) -> Result<(), WorkerStartError> {
        if self.state == WorkerState::Running {
            return Err(WorkerStartError::AlreadyRunning);
        }
        if self.failures.quarantined() {
            self.state = WorkerState::Quarantined;
            return Err(WorkerStartError::Quarantined);
        }
        if identity.format == PluginFormat::Vst2 {
            #[cfg(windows)]
            {
                if !matches!(
                    identity.architecture,
                    PeArchitecture::X64 | PeArchitecture::X86
                ) {
                    return Err(WorkerStartError::UnsupportedPlugin);
                }
            }
            #[cfg(not(windows))]
            {
                let _ = identity;
                return Err(WorkerStartError::Vst2AdapterUnavailable);
            }
        }
        if !matches!(identity.format, PluginFormat::Vst3 | PluginFormat::Vst2)
            || !matches!(
                identity.architecture,
                PeArchitecture::X64 | PeArchitecture::X86
            )
        {
            return Err(WorkerStartError::UnsupportedPlugin);
        }
        self.identity = Some(Box::new(identity.clone()));
        self.state = WorkerState::Running;
        self.last_heartbeat = Some(now);
        Ok(())
    }

    pub fn heartbeat(&mut self, now: Instant) -> bool {
        if self.state != WorkerState::Running {
            return false;
        }
        self.last_heartbeat = Some(now);
        true
    }

    /// Record an immediate worker failure reported by the process adapter.
    /// This shares the heartbeat timeout's bounded quarantine policy and
    /// never starts or restarts a process by itself.
    pub fn record_failure(&mut self, now: Instant) -> WorkerState {
        if self.state == WorkerState::Running {
            self.failures.record_failure_at(now);
            self.last_failure = Some(WorkerFailureReason::Immediate);
            self.state = if self.failures.quarantined() {
                WorkerState::Quarantined
            } else {
                WorkerState::Failed
            };
            self.last_heartbeat = None;
        }
        self.state
    }

    pub fn poll(&mut self, now: Instant) -> WorkerState {
        if self.state == WorkerState::Running
            && self
                .last_heartbeat
                .is_some_and(|last| now.saturating_duration_since(last) > WORKER_HEARTBEAT_TIMEOUT)
        {
            self.failures.record_failure_at(now);
            self.last_failure = Some(WorkerFailureReason::HeartbeatTimeout);
            self.state = if self.failures.quarantined() {
                WorkerState::Quarantined
            } else {
                WorkerState::Failed
            };
        }
        self.state
    }

    pub fn deliberate_retry(&mut self) {
        self.failures.deliberate_retry();
        self.state = WorkerState::Stopped;
        self.last_heartbeat = None;
    }
}

impl Default for WorkerSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerFailurePolicy {
    pub fn new(protected_path: bool) -> Self {
        Self { protected_path }
    }

    pub fn on_failure(self) -> WorkerFailureAction {
        if self.protected_path {
            WorkerFailureAction::Silence
        } else {
            WorkerFailureAction::DryFallback
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerFrame {
    pub sequence: u64,
    pub deadline_tick: u64,
    pub channels: u16,
    pub samples: Vec<f32>,
}

/// Bounded control-plane description of an effect's audio bus topology.
///
/// Bus zero on each side is the main bus; later input buses are auxiliary
/// inputs such as side-chains. Single-stream workers continue to use the
/// `WorkerFrame` protocol, while multi-bus workers use the separately
/// negotiated `WorkerAudioBusFrames` protocol. Auxiliary layouts must never be
/// flattened into the legacy single-stream format.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkerAudioBusLayout {
    input_channels: Vec<u16>,
    output_channels: Vec<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerAudioBusLayoutError {
    MissingMainInput,
    MissingMainOutput,
    TooManyInputBuses,
    TooManyOutputBuses,
    InvalidInputChannels,
    InvalidOutputChannels,
    TooManyInputChannels,
    TooManyOutputChannels,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerAudioBusFramesError {
    InvalidFrame(WorkerFrameError),
    WrongBusCount,
    ChannelMismatch,
    FrameCountMismatch,
    IdentityMismatch,
}

impl WorkerAudioBusLayout {
    pub fn new(
        input_channels: &[u16],
        output_channels: &[u16],
    ) -> Result<Self, WorkerAudioBusLayoutError> {
        validate_audio_buses(
            input_channels,
            WorkerAudioBusLayoutError::MissingMainInput,
            WorkerAudioBusLayoutError::TooManyInputBuses,
            WorkerAudioBusLayoutError::InvalidInputChannels,
            WorkerAudioBusLayoutError::TooManyInputChannels,
        )?;
        validate_audio_buses(
            output_channels,
            WorkerAudioBusLayoutError::MissingMainOutput,
            WorkerAudioBusLayoutError::TooManyOutputBuses,
            WorkerAudioBusLayoutError::InvalidOutputChannels,
            WorkerAudioBusLayoutError::TooManyOutputChannels,
        )?;
        Ok(Self {
            input_channels: input_channels.to_vec(),
            output_channels: output_channels.to_vec(),
        })
    }

    pub fn input_buses(&self) -> &[u16] {
        &self.input_channels
    }

    pub fn output_buses(&self) -> &[u16] {
        &self.output_channels
    }

    pub fn has_sidechain(&self) -> bool {
        self.input_channels.len() > 1
    }

    pub fn total_input_channels(&self) -> usize {
        self.input_channels
            .iter()
            .map(|channels| *channels as usize)
            .sum()
    }

    pub fn total_output_channels(&self) -> usize {
        self.output_channels
            .iter()
            .map(|channels| *channels as usize)
            .sum()
    }

    pub fn input_frames(
        &self,
        frames: Vec<WorkerFrame>,
    ) -> Result<WorkerAudioBusFrames, WorkerAudioBusFramesError> {
        WorkerAudioBusFrames::new(&self.input_channels, frames)
    }

    pub fn output_frames(
        &self,
        frames: Vec<WorkerFrame>,
    ) -> Result<WorkerAudioBusFrames, WorkerAudioBusFramesError> {
        WorkerAudioBusFrames::new(&self.output_channels, frames)
    }
}

/// A validated set of one processing quantum for all buses on one side of a
/// plugin. Every bus shares the same sequence, deadline, and frame count;
/// this prevents an auxiliary input from being paired with a different
/// realtime quantum. Construction is control/worker-boundary work and is not
/// intended for the audio callback.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerAudioBusFrames {
    frames: Vec<WorkerFrame>,
}

impl WorkerAudioBusFrames {
    fn new(
        expected_channels: &[u16],
        frames: Vec<WorkerFrame>,
    ) -> Result<Self, WorkerAudioBusFramesError> {
        if frames.len() != expected_channels.len() {
            return Err(WorkerAudioBusFramesError::WrongBusCount);
        }
        let Some(first) = frames.first() else {
            return Err(WorkerAudioBusFramesError::WrongBusCount);
        };
        for (index, frame) in frames.iter().enumerate() {
            WorkerFrame::new(
                frame.sequence,
                frame.deadline_tick,
                frame.channels,
                frame.samples.clone(),
            )
            .map_err(WorkerAudioBusFramesError::InvalidFrame)?;
            if frame.channels != expected_channels[index] {
                return Err(WorkerAudioBusFramesError::ChannelMismatch);
            }
            if frame.frame_count() != first.frame_count() {
                return Err(WorkerAudioBusFramesError::FrameCountMismatch);
            }
            if frame.sequence != first.sequence || frame.deadline_tick != first.deadline_tick {
                return Err(WorkerAudioBusFramesError::IdentityMismatch);
            }
        }
        Ok(Self { frames })
    }

    pub fn frames(&self) -> &[WorkerFrame] {
        &self.frames
    }

    pub fn frame_count(&self) -> usize {
        self.frames[0].frame_count()
    }

    pub fn sequence(&self) -> u64 {
        self.frames[0].sequence
    }

    pub fn deadline_tick(&self) -> u64 {
        self.frames[0].deadline_tick
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineBusAdapterError {
    StorageBusCount,
    ReferenceBusCount,
    InvalidIdentity,
    Block(audiorouter_engine::BlockError),
}

/// Copy a validated worker result into caller-prepared engine blocks and
/// return an engine-owned result envelope. This adapter is intended for the
/// worker/control boundary: all storage and reference arrays are supplied by
/// the caller, and no allocation is performed here or by the resulting engine
/// generation handoff.
pub fn stage_engine_worker_result<'a>(
    frames: &WorkerAudioBusFrames,
    storage: &'a mut [audiorouter_engine::AudioBlock],
    references: &'a mut [Option<&'a audiorouter_engine::AudioBlock>],
) -> Result<audiorouter_engine::RuntimeBusWorkerResult<'a>, EngineBusAdapterError> {
    if storage.len() != frames.frames.len() {
        return Err(EngineBusAdapterError::StorageBusCount);
    }
    if references.len() != frames.frames.len() {
        return Err(EngineBusAdapterError::ReferenceBusCount);
    }
    let first = &frames.frames[0];
    let identity = audiorouter_engine::RuntimeBusQuantumIdentity::new(
        first.sequence,
        first.deadline_tick,
        first.frame_count(),
    )
    .map_err(|_| EngineBusAdapterError::InvalidIdentity)?;
    for (destination, source) in storage.iter_mut().zip(&frames.frames) {
        destination
            .copy_from_interleaved(&source.samples)
            .map_err(EngineBusAdapterError::Block)?;
    }
    for (reference, block) in references.iter_mut().zip(storage.iter()) {
        *reference = Some(block);
    }
    Ok(audiorouter_engine::RuntimeBusWorkerResult::new(
        identity, references,
    ))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerLoopError {
    InvalidLayout,
    ThreadStart,
    InvalidParameters,
    InvalidRestartPolicy,
}

/// Owns one supervised multi-bus worker on a non-callback thread and bridges
/// it to preallocated engine staging slots. The callback-facing scheduler
/// methods remain nonblocking; all VST serialization, IPC, conversion
/// allocation, and worker shutdown happen on this owner thread.
pub struct SupervisedBusWorkerLoop {
    scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    quarantined: Arc<AtomicBool>,
    failure_reason: Arc<Mutex<Option<String>>>,
    requests: Arc<Mutex<std::collections::VecDeque<BridgeRequest>>>,
    unchanged_audio: Arc<AtomicBool>,
    silence_unchanged: Arc<AtomicBool>,
    silenced_unchanged: Arc<AtomicBool>,
    plugin_latency: Arc<AtomicU32>,
    output_misses: Arc<AtomicU32>,
    input_drops: Arc<AtomicU32>,
    quantum_frames: usize,
    signal: Arc<idle_wait::WakeSignal>,
    /// Mean time the worker takes for one quantum, in microseconds.
    round_trip_micros: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
}

impl SupervisedBusWorkerLoop {
    pub fn spawn(
        worker: SupervisedWorkerProcess,
        scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
    ) -> Result<Self, WorkerLoopError> {
        Self::spawn_with_restart_policy(worker, scheduler, Vec::new(), 0)
    }

    /// Spawn the owner with a bounded control-plane parameter template. The
    /// template is cloned only on the owner thread for each quantum; callback
    /// callers still submit audio through the preallocated scheduler alone.
    pub fn spawn_with_parameters(
        worker: SupervisedWorkerProcess,
        scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
        parameters: Vec<ParameterEvent>,
        sample_rate_hz: u32,
        initial_latency_samples: u32,
    ) -> Result<Self, WorkerLoopError> {
        Self::spawn_with_restart_policy_and_rate(
            worker,
            scheduler,
            parameters,
            0,
            sample_rate_hz,
            initial_latency_samples,
        )
    }

    /// Spawn the owner with an explicit bounded automatic replacement budget.
    /// A zero budget preserves fail-closed behavior without replacement. Any
    /// replacement is attempted only after the worker has entered its
    /// supervised failed state; quarantine and the failure ledger remain
    /// authoritative, and retries never occur on the callback-facing side.
    pub fn spawn_with_restart_policy(
        worker: SupervisedWorkerProcess,
        scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
        parameters: Vec<ParameterEvent>,
        max_restarts: u32,
    ) -> Result<Self, WorkerLoopError> {
        Self::spawn_with_restart_policy_and_rate(
            worker,
            scheduler,
            parameters,
            max_restarts,
            48_000,
            0,
        )
    }

    /// The rate-aware form used by a real bridge; the unchanged-audio watch
    /// needs it to measure its two-second window in frames.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_with_restart_policy_and_rate(
        worker: SupervisedWorkerProcess,
        scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
        parameters: Vec<ParameterEvent>,
        max_restarts: u32,
        sample_rate_hz: u32,
        initial_latency_samples: u32,
    ) -> Result<Self, WorkerLoopError> {
        if max_restarts > MAX_AUTOMATIC_WORKER_RESTARTS {
            return Err(WorkerLoopError::InvalidRestartPolicy);
        }
        if parameters.len() > MAX_PARAMETER_EVENTS
            || parameters.iter().any(|event| {
                !event.normalized_value.is_finite()
                    || !(0.0..=1.0).contains(&event.normalized_value)
                    || event.sample_offset >= MAX_WORKER_FRAMES
            })
        {
            return Err(WorkerLoopError::InvalidParameters);
        }
        let input_layout = WorkerAudioBusLayout::new(
            &scheduler
                .input_layout()
                .input_channels()
                .iter()
                .map(|channels| *channels as u16)
                .collect::<Vec<_>>(),
            &scheduler
                .output_layout()
                .output_channels()
                .iter()
                .map(|channels| *channels as u16)
                .collect::<Vec<_>>(),
        )
        .map_err(|_| WorkerLoopError::ThreadStart)?;
        let output_layout = input_layout.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let quarantined = Arc::new(AtomicBool::new(false));
        let failure_reason = Arc::new(Mutex::new(None::<String>));
        let requests = Arc::new(Mutex::new(
            std::collections::VecDeque::<BridgeRequest>::new(),
        ));
        let unchanged_audio = Arc::new(AtomicBool::new(false));
        let silence_unchanged = Arc::new(AtomicBool::new(false));
        let silenced_unchanged = Arc::new(AtomicBool::new(false));
        let plugin_latency = Arc::new(AtomicU32::new(initial_latency_samples));
        let output_misses = Arc::new(AtomicU32::new(0));
        let input_drops = Arc::new(AtomicU32::new(0));
        let thread_stop = Arc::clone(&stop);
        let thread_failed = Arc::clone(&failed);
        let thread_quarantined = Arc::clone(&quarantined);
        let thread_failure_reason = Arc::clone(&failure_reason);
        let thread_requests = Arc::clone(&requests);
        let thread_unchanged_audio = Arc::clone(&unchanged_audio);
        let thread_silence_unchanged = Arc::clone(&silence_unchanged);
        let thread_silenced_unchanged = Arc::clone(&silenced_unchanged);
        let thread_plugin_latency = Arc::clone(&plugin_latency);
        let thread_output_misses = Arc::clone(&output_misses);
        let thread_input_drops = Arc::clone(&input_drops);
        let thread_scheduler = Arc::clone(&scheduler);
        let quantum_frames = scheduler.frames();
        let signal = idle_wait::WakeSignal::new();
        let thread_signal = Arc::clone(&signal);
        let round_trip_micros = Arc::new(AtomicU32::new(0));
        let thread_round_trip = Arc::clone(&round_trip_micros);
        let join = std::thread::Builder::new()
            .name("audiorouter-vst3-bus-worker".into())
            .spawn(move || {
                // Like the ordinary bridge thread: a side-chain plugin's
                // answers cannot wait behind desktop load, and the audio
                // thread that wakes this one must never be preempted by it.
                let _scheduling = ProAudioThread::enter_below_audio();
                run_supervised_bus_worker(
                    worker,
                    thread_scheduler,
                    input_layout,
                    output_layout,
                    thread_stop,
                    thread_failed,
                    thread_quarantined,
                    thread_failure_reason,
                    thread_requests,
                    thread_unchanged_audio,
                    thread_silence_unchanged,
                    thread_silenced_unchanged,
                    thread_plugin_latency,
                    thread_output_misses,
                    thread_input_drops,
                    parameters,
                    max_restarts,
                    sample_rate_hz,
                    thread_signal,
                    thread_round_trip,
                );
            })
            .map_err(|_| WorkerLoopError::ThreadStart)?;
        Ok(Self {
            scheduler,
            stop,
            failed,
            quarantined,
            failure_reason,
            requests,
            unchanged_audio,
            silence_unchanged,
            silenced_unchanged,
            plugin_latency,
            output_misses,
            input_drops,
            quantum_frames,
            signal,
            round_trip_micros,
            join: Some(join),
        })
    }

    pub fn scheduler(&self) -> &Arc<audiorouter_engine::RuntimeBusScheduler> {
        &self.scheduler
    }

    /// Wake the owner thread after the callback submitted an input, so it
    /// does not wait out its poll (a coarse Windows timer stretches the poll
    /// to a whole tick, which a one-quantum side-chain pipeline cannot
    /// absorb). Never blocks.
    pub fn wake(&self) {
        if !WAKE_WORKER_FROM_CALLBACK || WAKE_MODE.load(Ordering::Relaxed) == 1 {
            return;
        }
        if let Some(join) = &self.join {
            join.thread().unpark();
        }
        self.signal.set();
    }

    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub fn is_quarantined(&self) -> bool {
        self.quarantined.load(Ordering::Acquire)
    }

    /// Why the worker stopped, if it has (control plane only).
    pub fn failure_reason(&self) -> Option<String> {
        self.failure_reason
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// True when this plugin returned clearly audible input unchanged since it
    /// started. The caller decides whether that is a warning or a fault.
    pub fn passes_audio_unchanged(&self) -> bool {
        self.unchanged_audio.load(Ordering::Acquire)
    }

    /// Protected-path policy: when set, an unchanged verdict silences the
    /// plugin until the user deliberately resumes it.
    pub fn set_silence_if_unchanged(&self, silence: bool) {
        self.silence_unchanged.store(silence, Ordering::Release);
        if !silence {
            self.silenced_unchanged.store(false, Ordering::Release);
        }
    }

    pub fn silenced_for_unchanged_audio(&self) -> bool {
        self.silenced_unchanged.load(Ordering::Acquire)
    }

    /// Deliberate recovery (Retry). Lets audio through again only when the
    /// plugin has changed loud audio since it was silenced.
    pub fn resume_after_unchanged(&self) -> bool {
        if !self.silenced_unchanged.load(Ordering::Acquire) {
            return true;
        }
        if self.unchanged_audio.load(Ordering::Acquire) {
            return false;
        }
        self.silenced_unchanged.store(false, Ordering::Release);
        true
    }

    /// The delay the plugin reports for itself, in samples.
    pub fn reported_latency_samples(&self) -> u32 {
        self.plugin_latency.load(Ordering::Acquire)
    }

    /// Bounded callback counters; output misses include startup warm-up.
    pub fn continuity_counts(&self) -> (u32, u32) {
        (
            self.output_misses.load(Ordering::Relaxed),
            self.input_drops.load(Ordering::Relaxed),
        )
    }

    /// Mean time the worker takes for one quantum (microseconds; zero before
    /// the first).
    pub fn round_trip_micros(&self) -> u32 {
        self.round_trip_micros.load(Ordering::Relaxed)
    }

    fn request<T>(
        &self,
        make: impl FnOnce(std::sync::mpsc::Sender<Result<T, String>>) -> BridgeRequest,
    ) -> Result<T, String> {
        let (reply, receiver) = std::sync::mpsc::channel();
        let mut requests = self
            .requests
            .lock()
            .map_err(|_| "plugin runtime is unavailable".to_string())?;
        if requests.len() >= 32 || self.has_failed() {
            return Err("plugin runtime is unavailable or busy".into());
        }
        requests.push_back(make(reply));
        drop(requests);
        receiver
            .recv_timeout(BRIDGE_REQUEST_TIMEOUT)
            .map_err(|_| "plugin runtime did not respond".to_string())?
    }

    /// Capture the processing instance's opaque state (control thread).
    pub fn save_state(&self) -> Result<PluginStateAsset, String> {
        self.request(BridgeRequest::SaveState)
    }

    /// Open the plugin's own editor inside an authorized parent window.
    pub fn open_editor(&self, authorization: EditorParentAuthorization) -> Result<(), String> {
        self.request(|reply| BridgeRequest::OpenEditor(authorization, reply))
    }

    /// Close the editor; the worker applies its edits to the processing instance.
    pub fn close_editor(&self) -> Result<(), String> {
        self.request(BridgeRequest::CloseEditor)
    }

    /// Replace the bounded control-plane parameter template.
    pub fn set_parameters(
        &self,
        parameters: Vec<ParameterEvent>,
    ) -> Result<(), PluginRuntimeBridgeError> {
        if parameters.len() > MAX_PARAMETER_EVENTS
            || parameters.iter().any(|event| {
                !event.normalized_value.is_finite()
                    || !(0.0..=1.0).contains(&event.normalized_value)
                    || event.sample_offset >= self.quantum_frames
            })
        {
            return Err(PluginRuntimeBridgeError::InvalidParameters);
        }
        // The owner thread reads the scheduler; the template is part of the
        // owner's spawn arguments, so a live change is carried by a request
        // slot instead of shared mutable state.
        self.request(|reply| BridgeRequest::SetParameters(parameters.clone(), reply))
            .map_err(|_| PluginRuntimeBridgeError::InvalidParameters)
    }

    /// Request termination and join the owner thread. This is a control-plane
    /// operation; it may wait for the worker's bounded IPC deadline.
    pub fn stop(mut self) -> bool {
        self.stop.store(true, Ordering::Release);
        self.join.take().is_none_or(|join| join.join().is_ok())
    }
}

impl Drop for SupervisedBusWorkerLoop {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_supervised_bus_worker(
    mut worker: SupervisedWorkerProcess,
    scheduler: Arc<audiorouter_engine::RuntimeBusScheduler>,
    input_layout: WorkerAudioBusLayout,
    output_layout: WorkerAudioBusLayout,
    stop: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    quarantined: Arc<AtomicBool>,
    failure_reason: Arc<Mutex<Option<String>>>,
    requests: Arc<Mutex<std::collections::VecDeque<BridgeRequest>>>,
    unchanged_audio: Arc<AtomicBool>,
    silence_unchanged: Arc<AtomicBool>,
    silenced_unchanged: Arc<AtomicBool>,
    plugin_latency: Arc<AtomicU32>,
    output_misses: Arc<AtomicU32>,
    input_drops: Arc<AtomicU32>,
    mut parameters: Vec<ParameterEvent>,
    max_restarts: u32,
    sample_rate_hz: u32,
    signal: Arc<idle_wait::WakeSignal>,
    round_trip_micros: Arc<AtomicU32>,
) {
    let note_failure = move |reason: String| {
        if let Ok(mut slot) = failure_reason.lock() {
            if slot.is_none() {
                *slot = Some(bounded_failure_reason(reason));
            }
        }
    };
    let idle = idle_wait::IdleWait::new(signal);
    let mut restart_count = 0;
    let mut unchanged_watch = UnchangedAudioWatch::new(scheduler.frames(), sample_rate_hz);
    let latency_poll_frames = plugin_latency_poll_frames(sample_rate_hz);
    let mut frames_since_latency = 0_usize;
    // The last parameter template this worker generation accepted. Re-sending
    // the saved template every quantum reasserts host-controlled values and
    // fights an open editor. A replacement worker starts with no history.
    let mut sent_parameters: Option<Vec<ParameterEvent>> = None;
    macro_rules! recover {
        ($reason:expr) => {{
            note_failure($reason);
            match recover_supervised_bus_worker(
                worker,
                &mut restart_count,
                max_restarts,
                &failed,
                &quarantined,
            ) {
                Some(replacement) => {
                    worker = replacement;
                    sent_parameters = None;
                    continue;
                }
                None => break,
            }
        }};
    }
    while !stop.load(Ordering::Acquire) {
        // Serve control requests between complete quanta; the worker protocol
        // is request/response, so a frame is never in flight here.
        let pending = requests
            .try_lock()
            .ok()
            .and_then(|mut queue| queue.pop_front());
        if let Some(request) = pending {
            let now = Instant::now();
            let action = match &request {
                BridgeRequest::SaveState(_) => "saving settings",
                BridgeRequest::OpenEditor(..) => "opening the plugin window",
                BridgeRequest::CloseEditor(_) => "closing the plugin window",
                BridgeRequest::SetParameters(..) => "updating plugin parameters",
                BridgeRequest::Programs(_) => "listing plugin programs",
                BridgeRequest::SelectProgram(..) => "selecting a plugin program",
                BridgeRequest::ApplyPreset(..) => "applying a plugin preset",
            };
            match request {
                BridgeRequest::SaveState(reply) => {
                    let _ =
                        reply.send(worker.save_state(now).map_err(|error| format!("{error:?}")));
                }
                BridgeRequest::OpenEditor(authorization, reply) => {
                    let opened = worker
                        .open_editor(&authorization, now)
                        .map_err(|error| format!("{error:?}"));
                    if let Err(error) = &opened {
                        note_failure(format!("{action}: {error}"));
                    }
                    let _ = reply.send(opened);
                }
                BridgeRequest::CloseEditor(reply) => {
                    let closed = worker
                        .close_editor(now)
                        .map_err(|error| format!("{error:?}"));
                    // Settings changed in the editor can change the delay.
                    if closed.is_ok() {
                        if let Ok(samples) = worker.plugin_latency_samples(now) {
                            plugin_latency.store(samples, Ordering::Release);
                        }
                    }
                    let _ = reply.send(closed);
                }
                BridgeRequest::SetParameters(next, reply) => {
                    let valid = next.len() <= MAX_PARAMETER_EVENTS
                        && next.iter().all(|event| {
                            event.normalized_value.is_finite()
                                && (0.0..=1.0).contains(&event.normalized_value)
                                && event.sample_offset < scheduler.frames()
                        });
                    if valid {
                        parameters = next;
                        let _ = reply.send(Ok(()));
                    } else {
                        let _ = reply.send(Err("invalid parameter template".into()));
                    }
                }
                // Multi-bus workers are VST3 only; programs and VST2 presets
                // do not apply here.
                BridgeRequest::Programs(reply) => {
                    let _ = reply.send(Err("programs are only available for VST2 plugins".into()));
                }
                BridgeRequest::SelectProgram(_, reply) => {
                    let _ = reply.send(Err("programs are only available for VST2 plugins".into()));
                }
                BridgeRequest::ApplyPreset(_, reply) => {
                    let _ = reply.send(Err(
                        "preset import is only available for VST2 plugins".into()
                    ));
                }
            }
            if worker.state() != WorkerState::Running {
                note_failure(format!("the worker stopped while {action}"));
                failed.store(true, Ordering::Release);
                break;
            }
            continue;
        }
        let Some(handle) = scheduler.try_take_input() else {
            idle.wait();
            continue;
        };
        let taken_at = Instant::now();
        let generation = handle.generation();
        let identity = handle.identity();
        let mut input_frames = Vec::with_capacity(handle.blocks().len());
        let mut conversion_failed = false;
        for block in handle.blocks() {
            let mut samples = vec![0.0; block.channels() * block.frames()];
            if block.copy_to_interleaved(&mut samples).is_err() {
                conversion_failed = true;
                break;
            }
            match WorkerFrame::new(
                identity.sequence,
                identity.deadline_tick,
                block.channels() as u16,
                samples,
            ) {
                Ok(frame) => input_frames.push(frame),
                Err(_) => {
                    conversion_failed = true;
                    break;
                }
            }
        }
        scheduler.recycle_input(handle);
        if conversion_failed {
            input_drops.fetch_add(1, Ordering::Relaxed);
            worker.record_failure(Instant::now());
            recover!("could not convert an input bus for the plugin worker".into());
        }
        // Keep the main input for the unchanged-audio watch before the bus
        // layout consumes the frames.
        let main_input = input_frames.first().map(|frame| frame.samples.clone());
        let Ok(input_frames) = input_layout.input_frames(input_frames) else {
            worker.record_failure(Instant::now());
            recover!("the plugin worker input buses did not match its layout".into());
        };
        // Send the initial or changed parameter template once, then an empty
        // list while it is unchanged so a loaded editor's knob edits survive.
        let send_parameters = sent_parameters.as_ref() != Some(&parameters);
        let next_parameters = if send_parameters {
            parameters.clone()
        } else {
            Vec::new()
        };
        let processed = match worker.process_buses(input_frames, next_parameters, Instant::now()) {
            Ok(processed) => {
                if send_parameters {
                    sent_parameters = Some(parameters.clone());
                }
                processed
            }
            Err(error) => {
                recover!(format!(
                    "processing audio through the plugin failed: {error:?}"
                ));
            }
        };
        let mut output_blocks = Vec::with_capacity(processed.frames().len());
        let mut output_conversion_failed = false;
        for frame in processed.frames() {
            let Ok(mut block) =
                audiorouter_engine::AudioBlock::new(frame.channels as usize, frame.frame_count())
            else {
                output_conversion_failed = true;
                break;
            };
            if block.copy_from_interleaved(&frame.samples).is_err() {
                output_conversion_failed = true;
                break;
            }
            output_blocks.push(block);
        }
        if output_conversion_failed || output_blocks.len() != processed.frames().len() {
            output_misses.fetch_add(1, Ordering::Relaxed);
            worker.record_failure(Instant::now());
            recover!("the plugin worker returned an unreadable output bus".into());
        }
        if output_layout.output_buses().len() != processed.frames().len()
            || output_layout
                .output_buses()
                .iter()
                .zip(processed.frames())
                .any(|(channels, frame)| *channels != frame.channels)
        {
            worker.record_failure(Instant::now());
            recover!("the plugin worker output buses did not match its layout".into());
        }
        // Protected-path policy: an unlicensed plugin that returns the dry
        // voice unchanged must never send it on. The watch keeps observing
        // the real output so a later Retry can see whether it recovered.
        if let (Some(input), Some(output_block)) =
            (main_input.as_deref(), output_blocks.first_mut())
        {
            let mut output = vec![0.0_f32; output_block.channels() * output_block.frames()];
            if output_block.copy_to_interleaved(&mut output).is_ok() {
                if let Some(unchanged) = unchanged_watch.observe(input, &output) {
                    unchanged_audio.store(unchanged, Ordering::Release);
                    if unchanged && silence_unchanged.load(Ordering::Acquire) {
                        silenced_unchanged.store(true, Ordering::Release);
                    }
                }
            }
            if silenced_unchanged.load(Ordering::Acquire) {
                output_block.clear();
            }
        }
        let output_refs = output_blocks.iter().collect::<Vec<_>>();
        if scheduler
            .try_submit_outputs(generation, identity, &output_refs)
            .is_err()
        {
            output_misses.fetch_add(1, Ordering::Relaxed);
            worker.record_failure(Instant::now());
            recover!("the plugin worker output could not be published without waiting".into());
        }
        round_trip_micros.store(
            pipeline::mean_round_trip(
                round_trip_micros.load(Ordering::Relaxed),
                taken_at.elapsed(),
            ),
            Ordering::Relaxed,
        );
        // A plugin may change its delay while it runs (lookahead or
        // oversampling switched in its window). Re-read it between frames.
        frames_since_latency = frames_since_latency.saturating_add(identity.frame_count);
        if latency_poll_due(
            frames_since_latency,
            latency_poll_frames,
            scheduler.input_ready(),
        ) {
            frames_since_latency = 0;
            let now = Instant::now();
            if let Ok(samples) = worker.plugin_latency_samples(now) {
                plugin_latency.store(samples, Ordering::Release);
            }
        }
    }
    // Dropping the active worker performs the bounded child termination on
    // this owner thread. Recovery branches consume the old worker when they
    // either replace it or reach a terminal policy state.
}

fn recover_supervised_bus_worker(
    worker: SupervisedWorkerProcess,
    restart_count: &mut u32,
    max_restarts: u32,
    failed: &AtomicBool,
    quarantined: &AtomicBool,
) -> Option<SupervisedWorkerProcess> {
    if *restart_count >= max_restarts {
        if worker.state() == WorkerState::Quarantined {
            quarantined.store(true, Ordering::Release);
        }
        failed.store(true, Ordering::Release);
        let _ = worker.shutdown();
        return None;
    }
    match worker.restart(Instant::now()) {
        Ok(replacement) => {
            *restart_count = restart_count.saturating_add(1);
            Some(replacement)
        }
        Err((_error, supervisor)) => {
            if supervisor.state() == WorkerState::Quarantined {
                quarantined.store(true, Ordering::Release);
            }
            failed.store(true, Ordering::Release);
            None
        }
    }
}

fn validate_audio_buses(
    channels: &[u16],
    missing_main: WorkerAudioBusLayoutError,
    too_many_buses: WorkerAudioBusLayoutError,
    invalid_channels: WorkerAudioBusLayoutError,
    too_many_channels: WorkerAudioBusLayoutError,
) -> Result<(), WorkerAudioBusLayoutError> {
    if channels.is_empty() {
        return Err(missing_main);
    }
    if channels.len() > MAX_WORKER_AUDIO_BUSES {
        return Err(too_many_buses);
    }
    if channels.iter().any(|channels| !matches!(channels, 1 | 2)) {
        return Err(invalid_channels);
    }
    if channels
        .iter()
        .map(|channels| *channels as usize)
        .sum::<usize>()
        > MAX_WORKER_AUDIO_CHANNELS
    {
        return Err(too_many_channels);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoundedFrameQueue {
    frames: VecDeque<WorkerFrame>,
    capacity: usize,
    overflow_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParameterEvent {
    pub parameter_id: u32,
    pub normalized_value: f32,
    pub sample_offset: usize,
}

/// Most MIDI events one audio block may carry to a worker.
pub const MAX_MIDI_EVENTS_PER_BLOCK: usize = 256;

/// One MIDI channel-voice message for an instrument worker, placed at a
/// sample offset inside the block it travels with.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MidiEvent {
    pub sample_offset: u32,
    /// Status byte: `0x80..=0xEF` (note off/on, aftertouch, control change,
    /// program change, channel pressure, pitch bend), channel in the low nibble.
    pub status: u8,
    pub data1: u8,
    pub data2: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MidiEventError {
    /// Only channel-voice messages are carried; system messages are not.
    NotChannelVoice,
    /// A data byte has its high bit set.
    DataByteOutOfRange,
    OffsetOutOfRange,
    TooMany,
}

impl MidiEvent {
    pub fn new(
        sample_offset: u32,
        status: u8,
        data1: u8,
        data2: u8,
    ) -> Result<Self, MidiEventError> {
        if !(0x80..=0xEF).contains(&status) {
            return Err(MidiEventError::NotChannelVoice);
        }
        if data1 > 0x7F || data2 > 0x7F {
            return Err(MidiEventError::DataByteOutOfRange);
        }
        if sample_offset as usize >= MAX_WORKER_FRAMES {
            return Err(MidiEventError::OffsetOutOfRange);
        }
        Ok(Self {
            sample_offset,
            status,
            data1,
            data2,
        })
    }
}

/// Validates the events of one block against its frame count.
pub fn validate_midi_events_for_frame(
    events: &[MidiEvent],
    frame_count: usize,
) -> Result<(), WorkerMessageError> {
    if events.len() > MAX_MIDI_EVENTS_PER_BLOCK {
        return Err(WorkerMessageError::InvalidMidi(MidiEventError::TooMany));
    }
    for event in events {
        MidiEvent::new(event.sample_offset, event.status, event.data1, event.data2)
            .map_err(WorkerMessageError::InvalidMidi)?;
        if event.sample_offset as usize >= frame_count {
            return Err(WorkerMessageError::InvalidMidi(
                MidiEventError::OffsetOutOfRange,
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParameterDescriptor {
    pub parameter_id: u32,
    pub title: String,
    pub default_value: f32,
    pub minimum: f32,
    pub maximum: f32,
}

/// One selectable effect inside a VST2 shell DLL.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ShellPluginDescriptor {
    pub id: u32,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellPluginDescriptorError {
    EmptyName,
    NameTooLong,
}

impl ShellPluginDescriptor {
    pub const MAX_NAME_CHARS: usize = 128;

    pub fn new(id: u32, name: impl Into<String>) -> Result<Self, ShellPluginDescriptorError> {
        let name = name.into();
        let name = name.trim();
        if name.is_empty() {
            return Err(ShellPluginDescriptorError::EmptyName);
        }
        if name.chars().count() > Self::MAX_NAME_CHARS || name.chars().any(char::is_control) {
            return Err(ShellPluginDescriptorError::NameTooLong);
        }
        Ok(Self {
            id,
            name: name.to_owned(),
        })
    }
}

/// Most VST2 programs one plugin may report; banks are bounded separately.
pub const MAX_PROGRAMS: usize = 256;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ProgramDescriptor {
    pub id: u32,
    pub name: String,
}

/// Bounded read-only VST3 unit metadata returned with a program list.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Vst3UnitDescriptor {
    pub id: i32,
    pub parent_id: i32,
    pub name: String,
    pub program_list_id: Option<i32>,
    pub program_count: u32,
    #[serde(default)]
    pub programs: Vec<ProgramDescriptor>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PluginProgramList {
    pub programs: Vec<ProgramDescriptor>,
    #[serde(default)]
    pub units: Vec<Vst3UnitDescriptor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProgramDescriptorError {
    EmptyName,
    NameTooLong,
}

impl ProgramDescriptor {
    /// Longest program name kept; a plugin's display name is not routing data.
    pub const MAX_NAME_CHARS: usize = 128;

    pub fn new(id: u32, name: impl Into<String>) -> Result<Self, ProgramDescriptorError> {
        let name = name.into();
        let name = name.trim();
        if name.is_empty() {
            return Err(ProgramDescriptorError::EmptyName);
        }
        if name.chars().count() > Self::MAX_NAME_CHARS || name.chars().any(char::is_control) {
            return Err(ProgramDescriptorError::NameTooLong);
        }
        Ok(Self {
            id,
            name: name.to_owned(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EditorDescriptor {
    pub has_editor: bool,
    pub width: u16,
    pub height: u16,
}

impl EditorDescriptor {
    pub fn new(has_editor: bool, width: u16, height: u16) -> Result<Self, WorkerMessageError> {
        if width > 4096 || height > 4096 || (!has_editor && (width != 0 || height != 0)) {
            return Err(WorkerMessageError::InvalidEditor);
        }
        Ok(Self {
            has_editor,
            width,
            height,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParameterDescriptorError {
    TooMany,
    EmptyTitle,
    TitleTooLong,
    NonFiniteValue,
    InvalidRange,
    DuplicateId,
}

impl ParameterDescriptor {
    pub fn new(
        parameter_id: u32,
        title: impl Into<String>,
        default_value: f32,
        minimum: f32,
        maximum: f32,
    ) -> Result<Self, ParameterDescriptorError> {
        let title = title.into();
        if title.is_empty() {
            return Err(ParameterDescriptorError::EmptyTitle);
        }
        if title.len() > MAX_PARAMETER_TITLE_BYTES {
            return Err(ParameterDescriptorError::TitleTooLong);
        }
        if !default_value.is_finite() || !minimum.is_finite() || !maximum.is_finite() {
            return Err(ParameterDescriptorError::NonFiniteValue);
        }
        if !(0.0..=1.0).contains(&minimum)
            || !(0.0..=1.0).contains(&maximum)
            || minimum >= maximum
            || !(minimum..=maximum).contains(&default_value)
        {
            return Err(ParameterDescriptorError::InvalidRange);
        }
        Ok(Self {
            parameter_id,
            title,
            default_value,
            minimum,
            maximum,
        })
    }
}

/// An individually verified member of a bounded, isolated VST2 chain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerChainPlugin {
    pub path: PathBuf,
    pub sha256: String,
    pub configured_roots: Vec<PathBuf>,
}

pub const MAX_PLUGIN_CHAIN_MEMBERS: usize = 8;

pub const MAX_VST3_AUDIO_CLASSES: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginRole {
    Effect,
    Instrument,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Vst3AudioClass {
    pub id: String,
    pub name: String,
    pub role: PluginRole,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "camelCase")]
pub enum PluginRoleDiscovery {
    Vst3 { classes: Vec<Vst3AudioClass> },
    Vst2 { role: PluginRole },
    Vst2Shell { plugins: Vec<ShellPluginDescriptor> },
}

/// Bounded control/audio messages shared by isolated worker transports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum WorkerMessage {
    ConfigureChain {
        plugins: Vec<WorkerChainPlugin>,
    },
    ChainReady {
        fingerprints: Vec<String>,
    },
    SelectInstance {
        index: usize,
    },
    InstanceSelected {
        index: usize,
    },
    ProcessChain {
        frame: WorkerFrame,
        parameters: Vec<Vec<ParameterEvent>>,
        #[serde(default)]
        active: Vec<bool>,
    },
    Hello {
        protocol_version: u16,
        plugin_sha256: String,
        channels: u16,
    },
    HelloBuses {
        protocol_version: u16,
        plugin_sha256: String,
        layout: WorkerAudioBusLayout,
    },
    Ready,
    DiscoverPlugin {
        enumerate_shell: bool,
    },
    DiscoveredPlugin(PluginRoleDiscovery),
    DescribeBuses,
    Buses(bus_discovery::DiscoveredAudioBuses),
    DescribeShell,
    ShellPlugins(Vec<ShellPluginDescriptor>),
    DescribeParameters,
    DescribePrograms,
    Programs {
        programs: Vec<ProgramDescriptor>,
        #[serde(default)]
        units: Vec<Vst3UnitDescriptor>,
    },
    SelectProgram {
        index: u32,
    },
    ProgramSelected {
        index: u32,
    },
    ApplyPreset {
        bytes: Vec<u8>,
    },
    PresetApplied,
    DescribeEditor,
    EditorOpen {
        parent_window: u64,
        parent_process_id: u32,
        authorization_token: String,
    },
    EditorClose,
    Parameters {
        descriptors: Vec<ParameterDescriptor>,
    },
    Editor(EditorDescriptor),
    EditorOpened {
        parent_window: u64,
    },
    EditorClosed,
    Process {
        frame: WorkerFrame,
        parameters: Vec<ParameterEvent>,
    },
    ProcessBuses {
        layout: WorkerAudioBusLayout,
        frames: Vec<WorkerFrame>,
        parameters: Vec<ParameterEvent>,
    },
    ProcessShared {
        sequence: u64,
        deadline_tick: u64,
        channels: u16,
        frames: u32,
        parameters: Vec<ParameterEvent>,
    },
    /// One-way: MIDI events for the next process message of an instrument
    /// worker. Sent only when there are events, so effects never see it; the
    /// worker keeps them until that block is processed. No response.
    Midi {
        events: Vec<MidiEvent>,
    },
    Processed {
        frame: WorkerFrame,
    },
    ProcessedBuses {
        layout: WorkerAudioBusLayout,
        frames: Vec<WorkerFrame>,
    },
    ProcessedShared {
        sequence: u64,
        deadline_tick: u64,
        channels: u16,
        frames: u32,
    },
    Latency(WorkerLatency),
    StateSave,
    StateRestore {
        asset: PluginStateAsset,
    },
    State {
        asset: PluginStateAsset,
    },
    Shutdown,
    Failure {
        code: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkerLatency {
    pub samples: u32,
    pub sample_rate_hz: u32,
}

impl WorkerLatency {
    pub fn new(samples: u32, sample_rate_hz: u32) -> Result<Self, WorkerMessageError> {
        if !(MIN_WORKER_SAMPLE_RATE_HZ..=MAX_WORKER_SAMPLE_RATE_HZ).contains(&sample_rate_hz)
            || samples > sample_rate_hz.saturating_mul(MAX_WORKER_LATENCY_MS) / 1_000
        {
            return Err(WorkerMessageError::InvalidLatency);
        }
        Ok(Self {
            samples,
            sample_rate_hz,
        })
    }

    pub fn milliseconds(self) -> f32 {
        self.samples as f32 * 1_000.0 / self.sample_rate_hz as f32
    }

    /// Return the total path latency after adding a caller-owned worker
    /// pipeline delay. The worker delay is deliberately supplied by the graph
    /// scheduler because it depends on its fixed queue/ring topology; this
    /// method only applies the same bounded latency contract as a plugin
    /// report and never guesses a hardware or physical delay.
    pub fn total_samples_with_pipeline(
        self,
        pipeline_samples: u32,
    ) -> Result<u32, WorkerMessageError> {
        let total = self
            .samples
            .checked_add(pipeline_samples)
            .ok_or(WorkerMessageError::InvalidLatency)?;
        Self::new(total, self.sample_rate_hz).map(|latency| latency.samples)
    }
}

/// Stateful handshake and frame gate for one disposable worker instance.
/// Process creation and OS-level isolation are provided by `WorkerProcess`;
/// this portable state machine remains independent of the operating system.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerSession {
    expected_plugin_sha256: String,
    channels: u16,
    state: WorkerSessionState,
    frame_guard: WorkerFrameGuard,
    latency: Option<(u32, u32)>,
}

impl WorkerSession {
    pub fn new(
        expected_plugin_sha256: impl Into<String>,
        channels: u16,
    ) -> Result<Self, WorkerSessionError> {
        let expected_plugin_sha256 = expected_plugin_sha256.into();
        if !is_sha256(&expected_plugin_sha256) {
            return Err(WorkerSessionError::InvalidExpectedHash);
        }
        if !matches!(channels, 1 | 2) {
            return Err(WorkerSessionError::InvalidChannels);
        }
        Ok(Self {
            expected_plugin_sha256,
            channels,
            state: WorkerSessionState::AwaitingHello,
            frame_guard: WorkerFrameGuard::new(),
            latency: None,
        })
    }

    pub fn state(&self) -> WorkerSessionState {
        self.state
    }

    /// Return the most recent worker-reported latency. The sample rate is
    /// fixed for a session; plugins may change their sample count dynamically
    /// but may not change the graph's negotiated rate underneath it.
    pub fn latency(&self) -> Option<WorkerLatency> {
        self.latency.map(|(samples, sample_rate_hz)| WorkerLatency {
            samples,
            sample_rate_hz,
        })
    }

    pub fn hello_sent(&mut self) -> Result<(), WorkerSessionError> {
        if self.state != WorkerSessionState::AwaitingHello {
            return Err(WorkerSessionError::UnexpectedMessage);
        }
        self.state = WorkerSessionState::AwaitingReady;
        Ok(())
    }

    pub fn accept(
        &mut self,
        message: &WorkerMessage,
        now_tick: u64,
    ) -> Result<Option<WorkerFrame>, WorkerSessionError> {
        validate_worker_message(message).map_err(|error| match error {
            WorkerMessageError::InvalidFrame(error) => WorkerSessionError::Frame(error),
            WorkerMessageError::InvalidLatency => WorkerSessionError::InvalidLatency,
            WorkerMessageError::InvalidState => WorkerSessionError::InvalidState,
            WorkerMessageError::InvalidParameterDescriptor(error) => {
                WorkerSessionError::InvalidParameterDescriptor(error)
            }
            WorkerMessageError::InvalidEditor => WorkerSessionError::InvalidEditor,
            _ => WorkerSessionError::UnexpectedMessage,
        })?;
        match (&self.state, message) {
            (
                WorkerSessionState::AwaitingHello,
                WorkerMessage::Hello {
                    protocol_version: _,
                    plugin_sha256,
                    channels,
                },
            ) if plugin_sha256 == &self.expected_plugin_sha256 && *channels == self.channels => {
                self.state = WorkerSessionState::AwaitingReady;
                Ok(None)
            }
            (WorkerSessionState::AwaitingHello, WorkerMessage::Hello { .. }) => {
                Err(WorkerSessionError::IdentityMismatch)
            }
            (WorkerSessionState::AwaitingReady, WorkerMessage::Ready) => {
                self.state = WorkerSessionState::Active;
                Ok(None)
            }
            (
                WorkerSessionState::Active,
                WorkerMessage::Process { frame, .. } | WorkerMessage::ProcessChain { frame, .. },
            ) => {
                if frame.channels != self.channels {
                    return Err(WorkerSessionError::Frame(WorkerFrameError::InvalidChannels));
                }
                self.frame_guard
                    .accept(frame, now_tick)
                    .map_err(WorkerSessionError::Frame)?;
                Ok(Some(frame.clone()))
            }
            (
                WorkerSessionState::Active,
                WorkerMessage::ProcessShared {
                    sequence,
                    deadline_tick,
                    channels,
                    frames: _,
                    parameters: _,
                },
            ) => {
                if *channels != self.channels {
                    return Err(WorkerSessionError::Frame(WorkerFrameError::InvalidChannels));
                }
                self.frame_guard
                    .accept_metadata(*sequence, *deadline_tick, now_tick)
                    .map_err(WorkerSessionError::Frame)?;
                Ok(None)
            }
            (WorkerSessionState::Active, WorkerMessage::Latency(latency)) => {
                if self
                    .latency
                    .is_some_and(|(_, sample_rate_hz)| sample_rate_hz != latency.sample_rate_hz)
                {
                    return Err(WorkerSessionError::InvalidLatency);
                }
                self.latency = Some((latency.samples, latency.sample_rate_hz));
                Ok(None)
            }
            (
                WorkerSessionState::Active,
                WorkerMessage::ProcessedShared { .. }
                | WorkerMessage::Midi { .. }
                | WorkerMessage::StateSave
                | WorkerMessage::StateRestore { .. },
            ) => Ok(None),
            (
                WorkerSessionState::Active,
                WorkerMessage::DescribeBuses
                | WorkerMessage::DescribeShell
                | WorkerMessage::DescribeParameters
                | WorkerMessage::DescribePrograms
                | WorkerMessage::SelectProgram { .. }
                | WorkerMessage::ApplyPreset { .. }
                | WorkerMessage::DescribeEditor
                | WorkerMessage::ConfigureChain { .. }
                | WorkerMessage::SelectInstance { .. },
            ) => Ok(None),
            (
                WorkerSessionState::Active,
                WorkerMessage::EditorOpen { .. } | WorkerMessage::EditorClose,
            ) => Ok(None),
            (
                WorkerSessionState::Active,
                WorkerMessage::Shutdown | WorkerMessage::Failure { .. },
            ) => {
                self.state = WorkerSessionState::Closed;
                Ok(None)
            }
            (WorkerSessionState::Closed, _) => Err(WorkerSessionError::UnexpectedMessage),
            _ => Err(WorkerSessionError::UnexpectedMessage),
        }
    }
}

pub fn encode_worker_message(message: &WorkerMessage) -> Result<Vec<u8>, WorkerMessageError> {
    validate_worker_message(message)?;
    let payload =
        serde_json::to_vec(message).map_err(|error| WorkerMessageError::Json(error.to_string()))?;
    if payload.len() > MAX_WORKER_MESSAGE_BYTES {
        return Err(WorkerMessageError::TooLarge {
            length: payload.len(),
            maximum: MAX_WORKER_MESSAGE_BYTES,
        });
    }
    let length = u32::try_from(payload.len()).map_err(|_| WorkerMessageError::TooLarge {
        length: payload.len(),
        maximum: MAX_WORKER_MESSAGE_BYTES,
    })?;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

pub fn decode_worker_message(frame: &[u8]) -> Result<WorkerMessage, WorkerMessageError> {
    if frame.len() < 4 {
        return Err(WorkerMessageError::TooShort);
    }
    let declared = u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize;
    if declared > MAX_WORKER_MESSAGE_BYTES {
        return Err(WorkerMessageError::TooLarge {
            length: declared,
            maximum: MAX_WORKER_MESSAGE_BYTES,
        });
    }
    let actual = frame.len() - 4;
    if declared != actual {
        return Err(WorkerMessageError::LengthMismatch { declared, actual });
    }
    decode_worker_payload(&frame[4..])
}

/// Most bytes `read_worker_message_into` asks the stream for in one read, and
/// the most payload it reserves before any data has arrived.
const WORKER_READ_STEP_BYTES: usize = 64 * 1024;

/// A scratch buffer that grew past this many bytes (a plugin-state frame can
/// legitimately reach `MAX_WORKER_MESSAGE_BYTES`) is released after the frame is
/// decoded, so one large message does not pin tens of megabytes in the reader
/// thread. Ordinary audio and control frames stay far below it and reuse the
/// same allocation for every message.
pub const WORKER_SCRATCH_RETAIN_BYTES: usize = 1024 * 1024;

fn decode_worker_payload(payload: &[u8]) -> Result<WorkerMessage, WorkerMessageError> {
    let message: WorkerMessage = serde_json::from_slice(payload)
        .map_err(|error| WorkerMessageError::Json(error.to_string()))?;
    validate_worker_message(&message)?;
    Ok(message)
}

/// Reads one worker frame from a stream, handling partial pipe reads and
/// rejecting its declared size before reading the payload. Allocates a fresh
/// buffer per call; a reader that handles many frames should keep one buffer
/// and call [`read_worker_message_into`].
pub fn read_worker_message<R: Read>(reader: &mut R) -> Result<WorkerMessage, WorkerMessageError> {
    read_worker_message_into(reader, &mut Vec::new())
}

/// Like [`read_worker_message`], decoding through a caller-owned scratch buffer
/// that is reused from frame to frame, so a stream of ordinary frames makes no
/// per-frame payload allocation.
///
/// The declared length is untrusted: the peer may be a hostile plugin worker.
/// The buffer therefore grows with the bytes that have actually arrived (at
/// most doubling, never past the declared length) instead of being reserved from
/// the header, so a header that claims `MAX_WORKER_MESSAGE_BYTES` and then sends
/// nothing costs one `WORKER_READ_STEP_BYTES` buffer. The maximum frame size,
/// the wire format and every decoding rule are unchanged. This is control-plane
/// code on a reader thread; the audio callback never calls it.
pub fn read_worker_message_into<R: Read>(
    reader: &mut R,
    scratch: &mut Vec<u8>,
) -> Result<WorkerMessage, WorkerMessageError> {
    read_worker_message_bounded(reader, scratch, MAX_WORKER_MESSAGE_BYTES)
}

fn read_worker_message_bounded<R: Read>(
    reader: &mut R,
    scratch: &mut Vec<u8>,
    maximum: usize,
) -> Result<WorkerMessage, WorkerMessageError> {
    let mut header = [0u8; 4];
    reader
        .read_exact(&mut header)
        .map_err(|error| WorkerMessageError::Io(error.to_string()))?;
    let declared = u32::from_le_bytes(header) as usize;
    if declared > maximum {
        return Err(WorkerMessageError::TooLarge {
            length: declared,
            maximum,
        });
    }
    scratch.clear();
    let result = read_worker_payload(reader, declared, scratch)
        .and_then(|()| decode_worker_payload(scratch));
    if scratch.capacity() > WORKER_SCRATCH_RETAIN_BYTES {
        *scratch = Vec::new();
    }
    result
}

fn read_worker_payload<R: Read>(
    reader: &mut R,
    declared: usize,
    payload: &mut Vec<u8>,
) -> Result<(), WorkerMessageError> {
    let mut filled = 0;
    while filled < declared {
        // Extend (and zero) the buffer only once the previous step is full, so
        // a peer that trickles one byte at a time cannot make every read
        // re-zero a whole step.
        if filled == payload.len() {
            let step = (declared - filled).min(WORKER_READ_STEP_BYTES);
            let needed = filled + step;
            if payload.capacity() < needed {
                // Double (so a large frame takes few reallocations) but never
                // reserve beyond what the header declared.
                let target = payload
                    .capacity()
                    .saturating_mul(2)
                    .max(needed)
                    .min(declared);
                payload.reserve_exact(target - payload.len());
            }
            payload.resize(needed, 0);
        }
        match reader.read(&mut payload[filled..]) {
            Ok(0) => {
                return Err(WorkerMessageError::Io(
                    "failed to fill whole buffer".to_owned(),
                ))
            }
            Ok(count) => filled += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(WorkerMessageError::Io(error.to_string())),
        }
    }
    Ok(())
}

/// Writes one complete worker frame to a stream. This is a control-plane
/// operation; realtime audio never waits on this helper.
pub fn write_worker_message<W: Write>(
    writer: &mut W,
    message: &WorkerMessage,
) -> Result<(), WorkerMessageError> {
    let frame = encode_worker_message(message)?;
    writer
        .write_all(&frame)
        .and_then(|_| writer.flush())
        .map_err(|error| WorkerMessageError::Io(error.to_string()))
}

#[derive(Debug)]
pub enum WorkerProcessError {
    Spawn(String),
    Message(WorkerMessageError),
    Protocol(String),
    UnsupportedFeature(String),
    PluginIdentity(IdentityVerificationError),
    State(StateError),
    /// The bounded failure policy has latched quarantine; replacement is not
    /// permitted until an explicit operator retry clears that policy.
    Quarantined,
    Exited,
    Timeout,
}

impl std::fmt::Display for WorkerProcessError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(reason) => write!(formatter, "The isolated plugin worker could not start: {reason}. Check that the complete app and the plugin's required runtimes are installed."),
            Self::Message(WorkerMessageError::Io(reason)) => write!(formatter, "The plugin worker stopped responding: {reason}. Check its licence app or any open plugin dialog, then deliberately press Stop and Play."),
            Self::Message(_) => formatter.write_str("The plugin returned an invalid or oversized response. Its output stays silent; update the plugin or report this error."),
            Self::Protocol(reason) => write!(formatter, "The plugin could not complete the request: {reason}. Its output stays silent after a processing failure."),
            Self::UnsupportedFeature(reason) => write!(formatter, "The plugin declined this operation ({reason}). Audio processing can continue; the previous saved settings are kept."),
            Self::PluginIdentity(_) => formatter.write_str("The plugin file changed or is outside its scanned folder. Scan the folder again and use the scanned version in Properties."),
            Self::State(_) => formatter.write_str("The saved plugin settings failed integrity or version checks. Restore a backup or deliberately choose Start from defaults in Properties."),
            Self::Quarantined => formatter.write_str("The plugin failed repeatedly and is quarantined. Fix its installation or licence, then deliberately retry."),
            Self::Exited => formatter.write_str("The isolated plugin worker exited. Check the plugin's installation and licence, then press Stop and Play."),
            Self::Timeout => formatter.write_str("The plugin did not answer before its deadline. Check for a licence dialog, then press Stop and Play."),
        }
    }
}

#[cfg(windows)]
struct WorkerSandbox {
    handle: *mut std::ffi::c_void,
}

// SAFETY: the job handle is owned exclusively by the worker-process value and
// is only closed when that value is dropped. Moving that ownership to the
// dedicated worker-loop thread does not permit concurrent access to the
// handle or any borrowed data.
#[cfg(windows)]
unsafe impl Send for WorkerSandbox {}

#[cfg(not(windows))]
struct WorkerSandbox;

#[cfg(windows)]
impl WorkerSandbox {
    fn attach(child: &Child) -> Result<Self, String> {
        // SAFETY: CreateJobObjectW is called with null attributes and a null name
        // (an unnamed, non-inheritable job). A null result is checked below; a
        // non-null handle is owned by `Self` or closed on the failure path.
        let handle = unsafe { create_job_object() };
        if handle.is_null() {
            return Err("CreateJobObjectW failed".into());
        }
        let mut limits = JobObjectExtendedLimitInformation::default();
        limits.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.basic.active_process_limit = WORKER_MAX_ACTIVE_PROCESSES;
        limits.process_memory_limit = WORKER_MAX_PROCESS_MEMORY_BYTES;
        // SAFETY: `handle` is the valid job created above. `limits` is a live
        // `#[repr(C)]` value laid out as JOBOBJECT_EXTENDED_LIMIT_INFORMATION, and
        // the length passed is exactly its size; Windows only reads it.
        let configured = unsafe {
            set_information_job_object(
                handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &limits as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        // SAFETY: `handle` is the valid job and `child.as_raw_handle()` is the live
        // process handle `Child` owns for the duration of this borrow.
        let assigned =
            configured && unsafe { assign_process_to_job_object(handle, child.as_raw_handle()) };
        if !assigned {
            // SAFETY: the job handle is owned only by this function on this failure path
            // and is closed exactly once.
            unsafe { close_handle(handle) };
            return Err("could not assign worker to a kill-on-close job".into());
        }
        Ok(Self { handle })
    }

    /// Change how many processes the job may hold. Opening a plugin's own
    /// editor raises it (WebView2-based editors start helper processes,
    /// which stay in the job and die with it); closing the editor restores
    /// the single-process limit. Lowering it never ends a running process.
    fn set_active_process_limit(&self, limit: u32) -> Result<(), String> {
        let mut limits = JobObjectExtendedLimitInformation::default();
        limits.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.basic.active_process_limit = limit;
        limits.process_memory_limit = WORKER_MAX_PROCESS_MEMORY_BYTES;
        // SAFETY: `self.handle` is the live job this value owns. `limits` is
        // a live `#[repr(C)]` JOBOBJECT_EXTENDED_LIMIT_INFORMATION of exactly
        // the length passed; Windows only reads it. Every other limit is
        // restated unchanged, so only the process count differs.
        let configured = unsafe {
            set_information_job_object(
                self.handle,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &limits as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        if configured {
            Ok(())
        } else {
            Err("could not change the worker job's process limit".into())
        }
    }
}

#[cfg(not(windows))]
impl WorkerSandbox {
    fn attach(_: &Child) -> Result<Self, String> {
        Ok(Self)
    }

    fn set_active_process_limit(&self, _: u32) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for WorkerSandbox {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is the non-null job handle created in `attach` and
        // owned only by this value; closing it once also kills the worker
        // (KILL_ON_JOB_CLOSE).
        unsafe { close_handle(self.handle) };
    }
}

#[cfg(windows)]
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
const WORKER_MAX_ACTIVE_PROCESSES: u32 = 16;
/// The job's process limit while a plugin's own editor is open: the worker
/// plus WebView2's browser, GPU, renderer and utility processes, with room.
/// Decision record: docs/plans/active/current.md, 2026-10-22 editor sandbox.
const WORKER_EDITOR_MAX_ACTIVE_PROCESSES: u32 = 16;
#[cfg(windows)]
const WORKER_MAX_PROCESS_MEMORY_BYTES: usize = 2 * 1024 * 1024 * 1024;

/// Windows system and user-profile variables a plugin worker inherits. No
/// AudioRouter, credential or developer variable is on this list.
const PLUGIN_WORKER_ENVIRONMENT: [&str; 22] = [
    "PATH",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "PUBLIC",
];

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct JobObjectExtendedLimitInformation {
    basic: JobObjectBasicLimitInformation,
    io: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[cfg(windows)]
unsafe extern "system" {
    fn CreateJobObjectW(
        attributes: *const std::ffi::c_void,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn SetInformationJobObject(
        job: *mut std::ffi::c_void,
        class: u32,
        information: *const std::ffi::c_void,
        length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(job: *mut std::ffi::c_void, process: *mut std::ffi::c_void) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[cfg(windows)]
unsafe fn create_job_object() -> *mut std::ffi::c_void {
    CreateJobObjectW(std::ptr::null(), std::ptr::null())
}

#[cfg(windows)]
unsafe fn set_information_job_object(
    job: *mut std::ffi::c_void,
    class: u32,
    information: *const std::ffi::c_void,
    length: u32,
) -> bool {
    SetInformationJobObject(job, class, information, length) != 0
}

#[cfg(windows)]
unsafe fn assign_process_to_job_object(
    job: *mut std::ffi::c_void,
    process: *mut std::ffi::c_void,
) -> bool {
    AssignProcessToJobObject(job, process) != 0
}

#[cfg(windows)]
unsafe fn close_handle(handle: *mut std::ffi::c_void) {
    let _ = CloseHandle(handle);
}

/// Stateful handshake for the multi-bus protocol. It is deliberately
/// separate from `WorkerSession`: existing workers negotiate one stream, and
/// cannot be upgraded by merely sending a different message. The session
/// validates one complete input quantum per declared bus before handing it to
/// a future worker implementation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerBusSession {
    expected_plugin_sha256: String,
    layout: WorkerAudioBusLayout,
    state: WorkerSessionState,
    frame_guard: WorkerFrameGuard,
    pending_result: Option<(u64, u64, usize)>,
}

impl WorkerBusSession {
    pub fn new(
        expected_plugin_sha256: impl Into<String>,
        layout: WorkerAudioBusLayout,
    ) -> Result<Self, WorkerSessionError> {
        let expected_plugin_sha256 = expected_plugin_sha256.into();
        if !is_sha256(&expected_plugin_sha256) {
            return Err(WorkerSessionError::InvalidExpectedHash);
        }
        Ok(Self {
            expected_plugin_sha256,
            layout,
            state: WorkerSessionState::AwaitingHello,
            frame_guard: WorkerFrameGuard::new(),
            pending_result: None,
        })
    }

    pub fn state(&self) -> WorkerSessionState {
        self.state
    }

    pub fn layout(&self) -> &WorkerAudioBusLayout {
        &self.layout
    }

    pub fn accept(
        &mut self,
        message: &WorkerMessage,
        now_tick: u64,
    ) -> Result<Option<WorkerAudioBusFrames>, WorkerSessionError> {
        validate_worker_message(message).map_err(|error| match error {
            WorkerMessageError::InvalidBusLayout(error) => {
                WorkerSessionError::InvalidBusLayout(error)
            }
            WorkerMessageError::InvalidBusFrames(error) => {
                WorkerSessionError::InvalidBusFrames(error)
            }
            WorkerMessageError::InvalidParameter(error) => {
                WorkerSessionError::InvalidParameter(error)
            }
            WorkerMessageError::InvalidFrame(error) => WorkerSessionError::Frame(error),
            _ => WorkerSessionError::UnexpectedMessage,
        })?;
        match (&self.state, message) {
            (
                WorkerSessionState::AwaitingHello,
                WorkerMessage::HelloBuses {
                    plugin_sha256,
                    layout,
                    ..
                },
            ) if plugin_sha256 == &self.expected_plugin_sha256 && layout == &self.layout => {
                self.state = WorkerSessionState::AwaitingReady;
                Ok(None)
            }
            (WorkerSessionState::AwaitingHello, WorkerMessage::HelloBuses { .. }) => {
                Err(WorkerSessionError::IdentityMismatch)
            }
            (WorkerSessionState::AwaitingReady, WorkerMessage::Ready) => {
                self.state = WorkerSessionState::Active;
                Ok(None)
            }
            (WorkerSessionState::Active, WorkerMessage::ProcessBuses { layout, frames, .. })
                if layout == &self.layout =>
            {
                let frames = self
                    .layout
                    .input_frames(frames.clone())
                    .map_err(WorkerSessionError::InvalidBusFrames)?;
                self.frame_guard
                    .accept(
                        frames
                            .frames()
                            .first()
                            .expect("layout requires a main input bus"),
                        now_tick,
                    )
                    .map_err(WorkerSessionError::Frame)?;
                self.pending_result = Some((
                    frames.sequence(),
                    frames.deadline_tick(),
                    frames.frame_count(),
                ));
                Ok(Some(frames))
            }
            (WorkerSessionState::Active, WorkerMessage::ProcessBuses { .. }) => {
                Err(WorkerSessionError::BusLayoutMismatch)
            }
            _ => Err(WorkerSessionError::UnexpectedMessage),
        }
    }

    /// Accept the one result corresponding to the outstanding multi-bus
    /// quantum. A response with no pending request, a different bus layout,
    /// or a different sequence/deadline/frame identity is rejected before it
    /// can reach graph-owned output storage. Callers must treat the error as
    /// a worker failure and fail closed.
    pub fn accept_result(
        &mut self,
        message: &WorkerMessage,
    ) -> Result<WorkerAudioBusFrames, WorkerSessionError> {
        validate_worker_message(message).map_err(|error| match error {
            WorkerMessageError::InvalidBusLayout(error) => {
                WorkerSessionError::InvalidBusLayout(error)
            }
            WorkerMessageError::InvalidBusFrames(error) => {
                WorkerSessionError::InvalidBusFrames(error)
            }
            _ => WorkerSessionError::UnexpectedMessage,
        })?;
        let WorkerMessage::ProcessedBuses { layout, frames } = message else {
            return Err(WorkerSessionError::UnexpectedMessage);
        };
        if self.state != WorkerSessionState::Active {
            return Err(WorkerSessionError::UnexpectedMessage);
        }
        let Some((sequence, deadline_tick, frame_count)) = self.pending_result.take() else {
            return Err(WorkerSessionError::NoPendingBusResult);
        };
        if layout != &self.layout {
            return Err(WorkerSessionError::BusLayoutMismatch);
        }
        let frames = self
            .layout
            .output_frames(frames.clone())
            .map_err(WorkerSessionError::InvalidBusFrames)?;
        if frames.sequence() != sequence
            || frames.deadline_tick() != deadline_tick
            || frames.frame_count() != frame_count
        {
            return Err(WorkerSessionError::BusResultMismatch);
        }
        Ok(frames)
    }

    /// Expire a missing result once its declared deadline has passed. The
    /// pending identity is discarded so a late result cannot be paired with
    /// a newer quantum. Returns `true` when a pending result was expired.
    pub fn expire_pending_result(&mut self, now_tick: u64) -> bool {
        let Some((_, deadline_tick, _)) = self.pending_result else {
            return false;
        };
        if deadline_tick >= now_tick {
            return false;
        }
        self.pending_result = None;
        true
    }
}

/// Control-plane client for one disposable worker process. This owns the
/// process and pipes; realtime callers must exchange frames through a
/// preallocated transport rather than calling these blocking methods.
pub struct WorkerProcess {
    child: Child,
    sandbox: WorkerSandbox,
    writer: BufWriter<ChildStdin>,
    reader: Receiver<Result<WorkerMessage, WorkerMessageError>>,
    channels: u16,
    shared: Option<SharedAudioTransport>,
    bus_layout: Option<WorkerAudioBusLayout>,
    diagnostic: Arc<Mutex<String>>,
    chain_members: usize,
}

/// A worker process coupled to the bounded lifecycle policy. Successful
/// protocol exchanges refresh the heartbeat; spawn, processing, and latency
/// failures are recorded immediately. This wrapper deliberately does not
/// restart a process or open an audio device: an outer runtime supervisor
/// still owns restart and route-recovery decisions.
pub struct SupervisedWorkerProcess {
    process: WorkerProcess,
    supervisor: WorkerSupervisor,
    executable: PathBuf,
    identity: PluginIdentity,
    channels: u16,
    sample_rate_hz: u32,
    shared_transport: bool,
    bus_layout: Option<WorkerAudioBusLayout>,
    plugin_path: Option<PathBuf>,
    /// An instrument played with MIDI (see `spawn_instrument_verified`).
    instrument: bool,
    #[cfg(feature = "test-fixtures")]
    fixture_mode: Option<String>,
}

impl SupervisedWorkerProcess {
    pub fn spawn(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        let supervisor = WorkerSupervisor::new();
        Self::spawn_with_supervisor_at_sample_rate(
            executable,
            identity,
            channels,
            supervisor,
            now,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            None,
        )
        .map_err(|(error, _)| error)
    }

    pub fn spawn_with_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        let supervisor = WorkerSupervisor::new();
        Self::spawn_with_supervisor_at_sample_rate(
            executable,
            identity,
            channels,
            supervisor,
            now,
            sample_rate_hz,
            None,
        )
        .map_err(|(error, _)| error)
    }

    /// Spawn only after revalidating the exact scanned plugin identity against
    /// the caller's configured roots. This is the safe discovery-to-worker
    /// launch path; it never substitutes a different plugin path.
    pub fn spawn_verified(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        channels: u16,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        identity
            .verify_current(configured_roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        Self::spawn(executable, identity, channels, now)
    }

    pub fn spawn_verified_with_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        channels: u16,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        identity
            .verify_current(configured_roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        Self::spawn_with_sample_rate(executable, identity, channels, sample_rate_hz, now)
    }

    /// Verify every member before loading a shared VST2 worker. The worker
    /// repeats inspection before loading DLLs; no member is authorized by the
    /// first member's identity alone. A chain has no automatic replacement.
    pub fn spawn_verified_chain(
        executable: impl AsRef<Path>,
        plugins: &[WorkerChainPlugin],
        channels: u16,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        validate_chain_plugins(plugins).map_err(WorkerProcessError::Message)?;
        let mut identities = Vec::new();
        for plugin in plugins {
            let identity =
                inspect_binary(&plugin.path, &plugin.configured_roots).map_err(|error| {
                    WorkerProcessError::PluginIdentity(IdentityVerificationError::Inspection(error))
                })?;
            if identity.sha256 != plugin.sha256 || identity.format != PluginFormat::Vst2 {
                return Err(WorkerProcessError::Protocol(
                    "chain member identity mismatch".into(),
                ));
            }
            identities.push(identity);
        }
        let executable =
            validate_worker_executable(executable.as_ref()).map_err(WorkerProcessError::Spawn)?;
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(&identities[0], now).map_err(|error| {
            WorkerProcessError::Protocol(format!("chain start rejected: {error:?}"))
        })?;
        let mut process = WorkerProcess::spawn_with_sample_rate(
            &executable,
            &identities[0].sha256,
            channels,
            sample_rate_hz,
        )?;
        process
            .write(&WorkerMessage::ConfigureChain {
                plugins: plugins.to_vec(),
            })
            .map_err(WorkerProcessError::Message)?;
        match process.read().map_err(WorkerProcessError::Message)? {
            WorkerMessage::ChainReady { fingerprints }
                if fingerprints
                    == plugins
                        .iter()
                        .map(|plugin| plugin.sha256.clone())
                        .collect::<Vec<_>>() => {}
            _ => {
                return Err(WorkerProcessError::Protocol(
                    "chain identity acknowledgement mismatch".into(),
                ))
            }
        }
        process.chain_members = plugins.len();
        Ok(Self {
            process,
            supervisor,
            executable,
            identity: identities.remove(0),
            channels,
            sample_rate_hz,
            shared_transport: false,
            instrument: false,
            bus_layout: None,
            plugin_path: None,
            #[cfg(feature = "test-fixtures")]
            fixture_mode: None,
        })
    }

    pub fn select_instance(
        &mut self,
        index: usize,
        now: Instant,
    ) -> Result<(), WorkerProcessError> {
        self.ensure_running()?;
        let result = (|| {
            self.process
                .write(&WorkerMessage::SelectInstance { index })
                .map_err(WorkerProcessError::Message)?;
            match self.process.read().map_err(WorkerProcessError::Message)? {
                WorkerMessage::InstanceSelected { index: selected } if selected == index => Ok(()),
                _ => Err(WorkerProcessError::Protocol(
                    "chain instance selection rejected".into(),
                )),
            }
        })();
        if result.is_err() {
            self.record_failure(now);
        }
        result
    }

    pub fn process_chain(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<Vec<ParameterEvent>>,
        now: Instant,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        self.process_chain_with_active(frame, parameters, Vec::new(), now)
    }

    fn process_chain_with_active(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<Vec<ParameterEvent>>,
        active: Vec<bool>,
        now: Instant,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        self.ensure_running()?;
        let result = self.process.exchange_chain_frame(frame, parameters, active);
        match result {
            Ok(frame) => {
                self.supervisor.heartbeat(now);
                Ok(frame)
            }
            Err(error) => {
                self.record_failure(now);
                Err(error)
            }
        }
    }

    /// Spawn the native single-stream VST3 worker after revalidating the
    /// scanned bundle. This explicit constructor keeps generic protocol
    /// workers from receiving an unexpected plugin path.
    #[cfg(windows)]
    pub fn spawn_verified_native_vst3_with_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        channels: u16,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        identity
            .verify_current(configured_roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        Self::spawn_with_supervisor_at_sample_rate(
            executable,
            identity,
            channels,
            WorkerSupervisor::new(),
            now,
            sample_rate_hz,
            Some(&identity.binary_path),
        )
        .map_err(|(error, _)| error)
    }

    #[cfg(feature = "test-fixtures")]
    pub fn spawn_fixture(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        mode: &str,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        let executable =
            validate_worker_executable(executable.as_ref()).map_err(WorkerProcessError::Spawn)?;
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(identity, now).map_err(|error| {
            WorkerProcessError::Protocol(format!("worker start rejected: {error:?}"))
        })?;
        let process = WorkerProcess::spawn_fixture(&executable, &identity.sha256, channels, mode)?;
        Ok(Self {
            process,
            supervisor,
            executable,
            identity: identity.clone(),
            channels,
            sample_rate_hz: DEFAULT_WORKER_SAMPLE_RATE_HZ,
            shared_transport: false,
            instrument: false,
            bus_layout: None,
            plugin_path: None,
            fixture_mode: Some(mode.to_owned()),
        })
    }

    #[cfg(feature = "test-fixtures")]
    fn spawn_fixture_with_supervisor(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        layout: Option<&WorkerAudioBusLayout>,
        mode: &str,
        mut supervisor: WorkerSupervisor,
        now: Instant,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        let executable = match validate_worker_executable(executable.as_ref()) {
            Ok(path) => path,
            Err(error) => {
                supervisor.record_failure(now);
                return Err((WorkerProcessError::Spawn(error), supervisor));
            }
        };
        if let Err(error) = supervisor.start(identity, now) {
            return Err((
                WorkerProcessError::Protocol(format!("worker start rejected: {error:?}")),
                supervisor,
            ));
        }
        let process = match layout {
            Some(layout) => WorkerProcess::spawn_multi_bus_fixture_mode(
                &executable,
                &identity.sha256,
                layout,
                Some(mode),
            ),
            None => WorkerProcess::spawn_fixture(&executable, &identity.sha256, channels, mode),
        };
        match process {
            Ok(process) => Ok(Self {
                process,
                supervisor,
                executable,
                identity: identity.clone(),
                channels: layout
                    .and_then(|layout| layout.input_buses().first().copied())
                    .unwrap_or(channels),
                sample_rate_hz: DEFAULT_WORKER_SAMPLE_RATE_HZ,
                shared_transport: false,
                instrument: false,
                bus_layout: layout.cloned(),
                plugin_path: None,
                fixture_mode: Some(mode.to_owned()),
            }),
            Err(error) => {
                supervisor.record_failure(now);
                Err((error, supervisor))
            }
        }
    }

    /// Spawn a separately negotiated multi-bus worker under the same bounded
    /// identity, heartbeat, and quarantine ledger as the single-stream
    /// worker. The executable owns the native effect implementation; this
    /// constructor only establishes the process and bus contract.
    pub fn spawn_multi_bus(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        layout: &WorkerAudioBusLayout,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_multi_bus_with_supervisor(
            executable,
            identity,
            layout,
            WorkerSupervisor::new(),
            now,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            None,
        )
        .map_err(|(error, _)| error)
    }

    /// Spawn the native VST3 auxiliary-bus worker after revalidating the
    /// bundle. The plugin path is explicit so generic multi-bus fixtures keep
    /// their existing echo-worker contract.
    #[cfg(windows)]
    pub fn spawn_verified_native_vst3_multi_bus(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        layout: &WorkerAudioBusLayout,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_verified_native_vst3_multi_bus_with_sample_rate(
            executable,
            identity,
            configured_roots,
            layout,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            now,
        )
    }

    /// Spawn the native VST3 auxiliary-bus worker at an explicitly bounded
    /// graph sample rate after revalidating the bundle.
    #[cfg(windows)]
    pub fn spawn_verified_native_vst3_multi_bus_with_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        layout: &WorkerAudioBusLayout,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        if identity.format != PluginFormat::Vst3 {
            return Err(WorkerProcessError::Protocol(
                "expected VST3 identity".into(),
            ));
        }
        identity
            .verify_current(configured_roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        Self::spawn_multi_bus_with_supervisor(
            executable,
            identity,
            layout,
            WorkerSupervisor::new(),
            now,
            sample_rate_hz,
            Some(&identity.binary_path),
        )
        .map_err(|(error, _)| error)
    }

    #[cfg(windows)]
    pub fn spawn_verified_bound_vst2(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        roots: &[PathBuf],
        binding: &bus_discovery::VerifiedSidechainBinding,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        if identity.format != PluginFormat::Vst2
            || identity.sha256 != binding.fingerprint()
            || binding.class_id().is_some()
            || binding.native_index() != binding.layout().input_buses()[0]
        {
            return Err(WorkerProcessError::Protocol(
                "VST2 pin binding mismatch".into(),
            ));
        }
        identity
            .verify_current(roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        let mut worker = Self::spawn_multi_bus_with_supervisor(
            executable,
            identity,
            binding.layout(),
            WorkerSupervisor::new(),
            now,
            sample_rate_hz,
            Some(&identity.binary_path),
        )
        .map_err(|(error, _)| error)?;
        let buses = worker.describe_buses(now)?;
        if buses.processing_layout().ok().as_ref() != Some(binding.layout())
            || buses.inputs.get(1).map(|bus| bus.native_index) != Some(binding.native_index())
        {
            return Err(WorkerProcessError::Protocol(
                "VST2 labelled pins changed since discovery".into(),
            ));
        }
        Ok(worker)
    }

    /// Prepare the exact multi-bus class verified by discovery. No graph is
    /// published here; all failures leave the caller's candidate untouched.
    #[cfg(windows)]
    pub fn spawn_verified_bound_vst3(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        binding: &bus_discovery::VerifiedSidechainBinding,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        if identity.format != PluginFormat::Vst3
            || identity.sha256 != binding.fingerprint()
            || identity.metadata.class_ids.first().map(String::as_str) != binding.class_id()
            || binding.native_index() != 1
        {
            return Err(WorkerProcessError::Protocol(
                "sidechain runtime identity or native bus index does not match discovery".into(),
            ));
        }
        let mut worker = Self::spawn_verified_native_vst3_multi_bus_with_sample_rate(
            executable,
            identity,
            configured_roots,
            binding.layout(),
            sample_rate_hz,
            now,
        )?;
        let buses = worker.describe_buses(now)?;
        if buses.processing_layout().ok().as_ref() != Some(binding.layout())
            || buses.inputs.get(1).map(|bus| bus.native_index) != Some(binding.native_index())
        {
            terminate_child(&mut worker.process.child);
            worker.supervisor.record_failure(now);
            return Err(WorkerProcessError::Protocol(
                "plugin bus layout changed since sidechain discovery".into(),
            ));
        }
        Ok(worker)
    }

    #[cfg(feature = "test-fixtures")]
    pub fn spawn_multi_bus_fixture(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        layout: &WorkerAudioBusLayout,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_multi_bus(executable, identity, layout, now)
    }

    /// Spawn the controlled hanging multi-bus fixture under supervision. This
    /// exists only for bounded failure/recovery tests and is not a production
    /// worker mode.
    #[cfg(feature = "test-fixtures")]
    pub fn spawn_multi_bus_fixture_mode(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        layout: &WorkerAudioBusLayout,
        mode: Option<&str>,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        let executable =
            validate_worker_executable(executable.as_ref()).map_err(WorkerProcessError::Spawn)?;
        let mut supervisor = WorkerSupervisor::new();
        supervisor.start(identity, now).map_err(|error| {
            WorkerProcessError::Protocol(format!("worker start rejected: {error:?}"))
        })?;
        let process = WorkerProcess::spawn_multi_bus_fixture_mode(
            &executable,
            &identity.sha256,
            layout,
            mode,
        )?;
        Ok(Self {
            process,
            supervisor,
            executable,
            identity: identity.clone(),
            channels: layout.input_buses().first().copied().unwrap_or(0),
            sample_rate_hz: DEFAULT_WORKER_SAMPLE_RATE_HZ,
            shared_transport: false,
            instrument: false,
            bus_layout: Some(layout.clone()),
            plugin_path: None,
            fixture_mode: Some(mode.unwrap_or("echo").to_owned()),
        })
    }

    fn spawn_multi_bus_with_supervisor(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        layout: &WorkerAudioBusLayout,
        mut supervisor: WorkerSupervisor,
        now: Instant,
        sample_rate_hz: u32,
        plugin_path: Option<&Path>,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        if identity.format == PluginFormat::Vst2 && plugin_path.is_none() {
            return Err((
                WorkerProcessError::Protocol(
                    "VST2 workers support only the single-stream protocol".into(),
                ),
                supervisor,
            ));
        }
        let executable = match validate_worker_executable(executable.as_ref()) {
            Ok(path) => path,
            Err(error) => {
                supervisor.record_failure(now);
                return Err((WorkerProcessError::Spawn(error), supervisor));
            }
        };
        if let Err(error) = supervisor.start(identity, now) {
            return Err((
                WorkerProcessError::Protocol(format!("worker start rejected: {error:?}")),
                supervisor,
            ));
        }
        let process = if let Some(plugin_path) = plugin_path {
            WorkerProcess::spawn_inner_with_class(
                &executable,
                &identity.sha256,
                layout.input_buses()[0],
                sample_rate_hz,
                None,
                None,
                Some(plugin_path),
                Some(layout),
                identity.metadata.class_ids.first().map(String::as_str),
                false,
            )
        } else {
            WorkerProcess::spawn_multi_bus(&executable, &identity.sha256, layout)
        };
        match process {
            Ok(process) => Ok(Self {
                process,
                supervisor,
                executable,
                identity: identity.clone(),
                channels: layout.input_buses()[0],
                sample_rate_hz,
                shared_transport: false,
                instrument: false,
                bus_layout: Some(layout.clone()),
                plugin_path: plugin_path.map(Path::to_path_buf),
                #[cfg(feature = "test-fixtures")]
                fixture_mode: None,
            }),
            Err(error) => {
                supervisor.record_failure(now);
                Err((error, supervisor))
            }
        }
    }

    /// Spawn a replacement while preserving the caller-owned failure ledger.
    /// The ledger is returned with an error so an outer supervisor cannot lose
    /// quarantine history when a replacement fails to launch.
    pub fn spawn_with_supervisor(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        supervisor: WorkerSupervisor,
        now: Instant,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        Self::spawn_with_supervisor_at_sample_rate(
            executable,
            identity,
            channels,
            supervisor,
            now,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            None,
        )
    }

    fn spawn_with_supervisor_at_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        mut supervisor: WorkerSupervisor,
        now: Instant,
        sample_rate_hz: u32,
        plugin_path: Option<&Path>,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        let executable = match validate_worker_executable(executable.as_ref()) {
            Ok(path) => path,
            Err(error) => {
                supervisor.record_failure(now);
                return Err((WorkerProcessError::Spawn(error), supervisor));
            }
        };
        if let Err(error) = supervisor.start(identity, now) {
            if error == WorkerStartError::Quarantined {
                return Err((WorkerProcessError::Quarantined, supervisor));
            }
            return Err((
                WorkerProcessError::Protocol(format!("worker start rejected: {error:?}")),
                supervisor,
            ));
        }
        let shell_class = (identity.format == PluginFormat::Vst2)
            .then(|| identity.metadata.class_ids.first().map(String::as_str))
            .flatten();
        let process_result = if let Some(shell_class) = shell_class {
            if shell_class.len() != 8
                || !shell_class.bytes().all(|byte| byte.is_ascii_hexdigit())
                || shell_class == "00000000"
            {
                return Err((
                    WorkerProcessError::Protocol("invalid VST2 shell sub-ID".into()),
                    supervisor,
                ));
            }
            WorkerProcess::spawn_inner_with_class(
                &executable,
                &identity.sha256,
                channels,
                sample_rate_hz,
                None,
                None,
                Some(plugin_path.unwrap_or(&identity.binary_path)),
                None,
                Some(shell_class),
                false,
            )
        } else if identity.format == PluginFormat::Vst3 && plugin_path.is_some() {
            WorkerProcess::spawn_inner_with_class(
                &executable,
                &identity.sha256,
                channels,
                sample_rate_hz,
                None,
                None,
                plugin_path,
                None,
                identity.metadata.class_ids.first().map(String::as_str),
                false,
            )
        } else if identity.format == PluginFormat::Vst2 || plugin_path.is_some() {
            WorkerProcess::spawn_for_plugin_with_sample_rate(
                &executable,
                plugin_path.unwrap_or(&identity.binary_path),
                &identity.sha256,
                channels,
                sample_rate_hz,
            )
        } else {
            WorkerProcess::spawn_with_sample_rate(
                &executable,
                &identity.sha256,
                channels,
                sample_rate_hz,
            )
        };
        match process_result {
            Ok(process) => Ok(Self {
                process,
                supervisor,
                executable,
                identity: identity.clone(),
                channels,
                sample_rate_hz,
                shared_transport: false,
                instrument: false,
                bus_layout: None,
                plugin_path: plugin_path.map(Path::to_path_buf),
                #[cfg(feature = "test-fixtures")]
                fixture_mode: None,
            }),
            Err(error) => {
                supervisor.record_failure(now);
                Err((error, supervisor))
            }
        }
    }

    /// Spawn a worker that hosts a VST2 or VST3 *instrument* after
    /// revalidating the scanned plugin. The worker is played with
    /// `send_midi`; its audio input is ignored.
    pub fn spawn_instrument_verified(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        configured_roots: &[PathBuf],
        channels: u16,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        identity
            .verify_current(configured_roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        Self::spawn_instrument_with_supervisor(
            executable.as_ref().to_path_buf(),
            identity,
            channels,
            sample_rate_hz,
            WorkerSupervisor::new(),
            now,
        )
        .map_err(|(error, _)| error)
    }

    fn spawn_instrument_with_supervisor(
        executable: PathBuf,
        identity: &PluginIdentity,
        channels: u16,
        sample_rate_hz: u32,
        mut supervisor: WorkerSupervisor,
        now: Instant,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        let executable = match validate_worker_executable(&executable) {
            Ok(path) => path,
            Err(error) => {
                supervisor.record_failure(now);
                return Err((WorkerProcessError::Spawn(error), supervisor));
            }
        };
        if let Err(error) = supervisor.start(identity, now) {
            if error == WorkerStartError::Quarantined {
                return Err((WorkerProcessError::Quarantined, supervisor));
            }
            return Err((
                WorkerProcessError::Protocol(format!("worker start rejected: {error:?}")),
                supervisor,
            ));
        }
        let process_result = match identity.format {
            PluginFormat::Vst2 => WorkerProcess::spawn_vst2_instrument(
                &executable,
                &identity.binary_path,
                &identity.sha256,
                channels,
                sample_rate_hz,
            ),
            PluginFormat::Vst3 => WorkerProcess::spawn_vst3_instrument(
                &executable,
                &identity.binary_path,
                &identity.sha256,
                identity.metadata.class_ids.first().map(String::as_str),
                channels,
                sample_rate_hz,
            ),
            PluginFormat::Unknown => Err(WorkerProcessError::Protocol(
                "plugin format is unknown".into(),
            )),
        };
        match process_result {
            Ok(process) => Ok(Self {
                process,
                supervisor,
                executable,
                identity: identity.clone(),
                channels,
                sample_rate_hz,
                shared_transport: false,
                instrument: true,
                bus_layout: None,
                plugin_path: Some(identity.binary_path.clone()),
                #[cfg(feature = "test-fixtures")]
                fixture_mode: None,
            }),
            Err(error) => {
                supervisor.record_failure(now);
                Err((error, supervisor))
            }
        }
    }

    pub fn spawn_shared(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        transport: SharedAudioTransport,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_shared_with_sample_rate(
            executable,
            identity,
            channels,
            transport,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            now,
        )
    }

    pub fn spawn_shared_with_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        transport: SharedAudioTransport,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_shared_with_supervisor_at_sample_rate(
            executable,
            identity,
            channels,
            transport,
            WorkerSupervisor::new(),
            sample_rate_hz,
            now,
        )
        .map_err(|(error, _)| error)
    }

    fn spawn_shared_with_supervisor_at_sample_rate(
        executable: impl AsRef<Path>,
        identity: &PluginIdentity,
        channels: u16,
        transport: SharedAudioTransport,
        mut supervisor: WorkerSupervisor,
        sample_rate_hz: u32,
        now: Instant,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        let executable = match validate_worker_executable(executable.as_ref()) {
            Ok(path) => path,
            Err(error) => {
                supervisor.record_failure(now);
                return Err((WorkerProcessError::Spawn(error), supervisor));
            }
        };
        if let Err(error) = supervisor.start(identity, now) {
            if error == WorkerStartError::Quarantined {
                return Err((WorkerProcessError::Quarantined, supervisor));
            }
            return Err((
                WorkerProcessError::Protocol(format!("worker start rejected: {error:?}")),
                supervisor,
            ));
        }
        let process_result = if identity.format == PluginFormat::Vst2 {
            WorkerProcess::spawn_shared_for_plugin_with_sample_rate(
                &executable,
                &identity.binary_path,
                &identity.sha256,
                channels,
                transport,
                sample_rate_hz,
            )
        } else {
            WorkerProcess::spawn_shared_with_sample_rate(
                &executable,
                &identity.sha256,
                channels,
                transport,
                sample_rate_hz,
            )
        };
        match process_result {
            Ok(process) => Ok(Self {
                process,
                supervisor,
                executable,
                identity: identity.clone(),
                channels,
                sample_rate_hz,
                shared_transport: true,
                instrument: false,
                bus_layout: None,
                plugin_path: None,
                #[cfg(feature = "test-fixtures")]
                fixture_mode: None,
            }),
            Err(error) => {
                supervisor.record_failure(now);
                Err((error, supervisor))
            }
        }
    }

    pub fn state(&self) -> WorkerState {
        self.supervisor.state()
    }

    pub fn poll(&mut self, now: Instant) -> WorkerState {
        if self.supervisor.state() == WorkerState::Running {
            match self.process.child.try_wait() {
                Ok(Some(_)) | Err(_) => {
                    self.supervisor.record_failure(now);
                }
                Ok(None) => {}
            }
        }
        let state = self.supervisor.poll(now);
        if matches!(state, WorkerState::Failed | WorkerState::Quarantined) {
            terminate_child(&mut self.process.child);
        }
        state
    }

    /// Poll the worker once and perform at most one replacement when the
    /// bounded supervisor marks it failed. Quarantine is never bypassed, and
    /// this method does not loop or silently restore a route; the owning
    /// runtime decides when to call the next recovery attempt.
    pub fn poll_and_restart(
        mut self,
        now: Instant,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        if self.poll(now) == WorkerState::Running {
            return Ok(self);
        }
        self.restart(now)
    }

    /// Record a process exit or other failure observed by an outer runtime
    /// adapter. The process is not restarted here; callers must discard this
    /// wrapper and deliberately construct a replacement after policy allows.
    pub fn record_failure(&mut self, now: Instant) -> WorkerState {
        let state = self.supervisor.record_failure(now);
        if matches!(state, WorkerState::Failed | WorkerState::Quarantined) {
            terminate_child(&mut self.process.child);
        }
        state
    }

    pub fn process(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<ParameterEvent>,
        now: Instant,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.process(frame, parameters) {
            Ok(frame) => {
                self.supervisor.heartbeat(now);
                Ok(frame)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    /// MIDI for the next block of an instrument worker (see
    /// `WorkerProcess::send_midi`). A failed write ends the worker like any
    /// other protocol failure.
    pub fn send_midi(
        &mut self,
        events: Vec<MidiEvent>,
        now: Instant,
    ) -> Result<(), WorkerProcessError> {
        self.ensure_running()?;
        self.process.send_midi(events).inspect_err(|_| {
            terminate_child(&mut self.process.child);
            self.supervisor.record_failure(now);
        })
    }

    /// Process one multi-bus quantum while refreshing supervision only after
    /// a fully validated result is returned. Any protocol or deadline error
    /// terminates the worker and records an immediate failure.
    pub fn process_buses(
        &mut self,
        frames: WorkerAudioBusFrames,
        parameters: Vec<ParameterEvent>,
        now: Instant,
    ) -> Result<WorkerAudioBusFrames, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.process_buses(frames, parameters) {
            Ok(frames) => {
                self.supervisor.heartbeat(now);
                Ok(frames)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn process_shared(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<ParameterEvent>,
        now: Instant,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.process_shared(frame, parameters) {
            Ok(frame) => {
                self.supervisor.heartbeat(now);
                Ok(frame)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    /// The delay the (selected) plugin reports for itself, in samples at the
    /// worker's sample rate (VST3 `getLatencySamples`, VST2 `initialDelay`).
    pub fn plugin_latency_samples(&mut self, now: Instant) -> Result<u32, WorkerProcessError> {
        let request =
            WorkerLatency::new(0, self.sample_rate_hz).map_err(WorkerProcessError::Message)?;
        self.ensure_running()?;
        self.process
            .write(&WorkerMessage::Latency(request))
            .and_then(|()| self.process.read())
            .map_err(WorkerProcessError::Message)
            .and_then(|message| match message {
                WorkerMessage::Latency(actual) => Ok(actual.samples),
                // The plugin could not say; the worker is fine and the
                // stage runs with no reported delay.
                WorkerMessage::Failure { .. } => Ok(0),
                _ => Err(WorkerProcessError::Protocol(
                    "unexpected latency response".into(),
                )),
            })
            .inspect(|_| {
                self.supervisor.heartbeat(now);
            })
            .inspect_err(|_| {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
            })
    }

    pub fn report_latency(
        &mut self,
        latency: WorkerLatency,
        now: Instant,
    ) -> Result<WorkerLatency, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.report_latency(latency) {
            Ok(latency) => {
                self.supervisor.heartbeat(now);
                Ok(latency)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn restore_state(
        &mut self,
        asset: PluginStateAsset,
        now: Instant,
    ) -> Result<(), WorkerProcessError> {
        self.ensure_running()?;
        match self.process.restore_state(asset) {
            Ok(()) => {
                self.supervisor.heartbeat(now);
                Ok(())
            }
            Err(error) => {
                if matches!(error, WorkerProcessError::UnsupportedFeature(_)) {
                    return Err(error);
                }
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    /// Bind a candidate graph port to a live worker's actual discovered input.
    /// This control-plane operation never changes graph topology. Only the
    /// explicitly selected single-stream discovery worker is eligible; legacy
    /// multi-bus constructors can select a class implicitly and are excluded.
    pub fn verify_sidechain_binding(
        &mut self,
        configured_roots: &[PathBuf],
        expected_fingerprint: &str,
        expected_class_id: Option<&str>,
        channels: (u16, u16),
        now: Instant,
    ) -> Result<bus_discovery::VerifiedSidechainBinding, WorkerProcessError> {
        if self.instrument
            || self.bus_layout.is_some()
            || expected_fingerprint != self.identity.sha256
        {
            return Err(WorkerProcessError::Protocol(
                "sidechain discovery worker identity mismatch".into(),
            ));
        }
        self.identity
            .verify_current(configured_roots)
            .map_err(WorkerProcessError::PluginIdentity)?;
        let class_id = self.identity.metadata.class_ids.first().cloned();
        match self.identity.format {
            PluginFormat::Vst3
                if class_id.is_none() || class_id.as_deref() != expected_class_id =>
            {
                return Err(WorkerProcessError::Protocol(
                    "sidechain discovery requires the explicitly selected VST3 class".into(),
                ));
            }
            PluginFormat::Vst2 if expected_class_id.is_some() => {
                return Err(WorkerProcessError::Protocol(
                    "VST2 class selection is not supported by sidechain discovery".into(),
                ));
            }
            PluginFormat::Unknown => {
                return Err(WorkerProcessError::Protocol(
                    "unsupported sidechain plugin format".into(),
                ));
            }
            PluginFormat::Vst2 | PluginFormat::Vst3 => {}
        }
        let buses = self.describe_buses(now)?;
        let layout = buses.processing_layout().map_err(|error| {
            WorkerProcessError::Message(WorkerMessageError::InvalidBusDiscovery(error))
        })?;
        // The first graph version has one key port. Never merge several aux
        // buses or infer which one the user intended from their widths.
        if layout.input_buses() != [channels.0, channels.1]
            || layout.output_buses() != [channels.0]
            || self.channels != channels.0
        {
            return Err(WorkerProcessError::Protocol(
                "discovered sidechain buses do not match the requested graph ports".into(),
            ));
        }
        Ok(bus_discovery::VerifiedSidechainBinding {
            fingerprint: self.identity.sha256.clone(),
            class_id: if self.identity.format == PluginFormat::Vst3 {
                class_id
            } else {
                None
            },
            native_index: buses.inputs[1].native_index,
            layout,
        })
    }

    pub fn describe_buses(
        &mut self,
        now: Instant,
    ) -> Result<bus_discovery::DiscoveredAudioBuses, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.describe_buses() {
            Ok(buses) => {
                self.supervisor.heartbeat(now);
                Ok(buses)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn describe_parameters(
        &mut self,
        now: Instant,
    ) -> Result<Vec<ParameterDescriptor>, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.describe_parameters() {
            Ok(descriptors) => {
                self.supervisor.heartbeat(now);
                Ok(descriptors)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn describe_shell(
        &mut self,
        now: Instant,
    ) -> Result<Vec<ShellPluginDescriptor>, WorkerProcessError> {
        self.ensure_running()?;
        let result = self.process.describe_shell();
        match result {
            Ok(plugins) => {
                self.supervisor.heartbeat(now);
                Ok(plugins)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn programs(&mut self, now: Instant) -> Result<PluginProgramList, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.programs() {
            Ok(programs) => {
                self.supervisor.heartbeat(now);
                Ok(programs)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn select_program(&mut self, index: u32, now: Instant) -> Result<(), WorkerProcessError> {
        // A caller error must not be treated as a worker failure and kill the
        // supervised process.
        if index as usize >= MAX_PROGRAMS {
            return Err(WorkerProcessError::Protocol(
                "program index out of range".into(),
            ));
        }
        self.ensure_running()?;
        match self.process.select_program(index) {
            Ok(()) => {
                self.supervisor.heartbeat(now);
                Ok(())
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn apply_preset(&mut self, bytes: &[u8], now: Instant) -> Result<(), WorkerProcessError> {
        if bytes.is_empty() || bytes.len() > vst2_preset::MAX_VST2_PRESET_BYTES {
            return Err(WorkerProcessError::Protocol("invalid preset size".into()));
        }
        self.ensure_running()?;
        match self.process.apply_preset(bytes) {
            Ok(()) => {
                self.supervisor.heartbeat(now);
                Ok(())
            }
            // A refused preset is the caller's file, not a worker fault.
            Err(error @ WorkerProcessError::UnsupportedFeature(_)) => {
                self.supervisor.heartbeat(now);
                Err(error)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn describe_editor(
        &mut self,
        now: Instant,
    ) -> Result<EditorDescriptor, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.describe_editor() {
            Ok(descriptor) => {
                self.supervisor.heartbeat(now);
                Ok(descriptor)
            }
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn open_editor(
        &mut self,
        authorization: &EditorParentAuthorization,
        now: Instant,
    ) -> Result<(), WorkerProcessError> {
        self.ensure_running()?;
        match self.process.open_editor(authorization) {
            Ok(()) => {
                self.supervisor.heartbeat(now);
                Ok(())
            }
            Err(error) if matches!(error, WorkerProcessError::UnsupportedFeature(_)) => Err(error),
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn close_editor(&mut self, now: Instant) -> Result<(), WorkerProcessError> {
        self.ensure_running()?;
        match self.process.close_editor() {
            Ok(()) => {
                self.supervisor.heartbeat(now);
                Ok(())
            }
            Err(error) if matches!(error, WorkerProcessError::UnsupportedFeature(_)) => Err(error),
            Err(error) => {
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn restore_state_for_version(
        &mut self,
        asset: PluginStateAsset,
        expected_version: u32,
        now: Instant,
    ) -> Result<(), WorkerProcessError> {
        asset
            .verify_for_restore(expected_version)
            .map_err(WorkerProcessError::State)?;
        self.restore_state(asset, now)
    }

    pub fn save_state(&mut self, now: Instant) -> Result<PluginStateAsset, WorkerProcessError> {
        self.ensure_running()?;
        match self.process.save_state() {
            Ok(asset) => {
                self.supervisor.heartbeat(now);
                Ok(asset)
            }
            Err(error) => {
                if matches!(error, WorkerProcessError::UnsupportedFeature(_)) {
                    return Err(error);
                }
                terminate_child(&mut self.process.child);
                self.supervisor.record_failure(now);
                Err(error)
            }
        }
    }

    pub fn shutdown(self) -> Result<ExitStatus, WorkerProcessError> {
        self.process.shutdown()
    }

    /// Return a bounded, per-binary diagnostic snapshot for the owning
    /// control plane without exposing worker audio or retaining process paths
    /// beyond the verified identity already held by the supervisor.
    pub fn failure_diagnostic(&self) -> Option<WorkerFailureDiagnostic> {
        self.supervisor.failure_diagnostic()
    }

    pub fn shutdown_with_timeout(
        self,
        timeout: Duration,
    ) -> Result<ExitStatus, WorkerProcessError> {
        self.process.shutdown_with_timeout(timeout)
    }

    /// Consume the wrapper and return its policy state for a deliberate
    /// replacement. Dropping the process closes the current worker; the
    /// returned ledger remains available for the next spawn attempt.
    pub fn into_supervisor(self) -> WorkerSupervisor {
        let Self {
            process: _process,
            supervisor,
            executable: _executable,
            identity: _identity,
            channels: _channels,
            sample_rate_hz: _sample_rate_hz,
            shared_transport: _shared_transport,
            bus_layout: _bus_layout,
            plugin_path: _plugin_path,
            instrument: _instrument,
            #[cfg(feature = "test-fixtures")]
                fixture_mode: _fixture_mode,
        } = self;
        supervisor
    }

    /// Deliberately replace a failed worker while retaining its failure ledger.
    /// Shared-memory workers carry their caller-owned transport into the
    /// replacement. The current process is dropped before the replacement is
    /// attempted, so this operation never leaves two workers for one slot.
    pub fn restart(self, now: Instant) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        if self.process.chain_members > 0 {
            return Err((
                WorkerProcessError::Protocol(
                    "a chain requires deliberate full-chain preparation".into(),
                ),
                self.into_supervisor(),
            ));
        }
        let Self {
            mut process,
            supervisor,
            executable,
            identity,
            channels,
            sample_rate_hz,
            shared_transport,
            bus_layout,
            plugin_path,
            instrument,
            #[cfg(feature = "test-fixtures")]
            fixture_mode,
        } = self;
        let state = supervisor.state();
        if state == WorkerState::Running {
            return Err((
                WorkerProcessError::Protocol(
                    "worker restart requires a failed or stopped worker".into(),
                ),
                supervisor,
            ));
        }
        let transport = process.take_shared_transport();
        drop(process);
        #[cfg(feature = "test-fixtures")]
        if let Some(mode) = fixture_mode.as_deref() {
            return Self::spawn_fixture_with_supervisor(
                executable,
                &identity,
                channels,
                bus_layout.as_ref(),
                mode,
                supervisor,
                now,
            );
        }
        if instrument {
            return Self::spawn_instrument_with_supervisor(
                executable,
                &identity,
                channels,
                sample_rate_hz,
                supervisor,
                now,
            );
        }
        if let Some(layout) = bus_layout {
            return Self::spawn_multi_bus_with_supervisor(
                executable,
                &identity,
                &layout,
                supervisor,
                now,
                sample_rate_hz,
                plugin_path.as_deref(),
            );
        }
        if shared_transport {
            let Some(transport) = transport else {
                return Err((
                    WorkerProcessError::Protocol(
                        "shared worker transport was unavailable for restart".into(),
                    ),
                    supervisor,
                ));
            };
            Self::spawn_shared_with_supervisor_at_sample_rate(
                executable,
                &identity,
                channels,
                transport,
                supervisor,
                sample_rate_hz,
                now,
            )
        } else {
            Self::spawn_with_supervisor_at_sample_rate(
                executable,
                &identity,
                channels,
                supervisor,
                now,
                sample_rate_hz,
                plugin_path.as_deref(),
            )
        }
    }

    /// Replace a failed worker and restore a caller-owned, integrity-checked
    /// state asset before returning it to the control plane. State validation
    /// occurs before the replacement receives the asset; a restore failure is
    /// returned with the replacement supervisor so callers can apply the same
    /// failure/quarantine policy without silently dropping the ledger.
    pub fn restart_with_state(
        self,
        asset: PluginStateAsset,
        expected_version: u32,
        now: Instant,
    ) -> Result<Self, (WorkerProcessError, WorkerSupervisor)> {
        if let Err(error) = asset.verify_for_restore(expected_version) {
            return Err((WorkerProcessError::State(error), self.into_supervisor()));
        }
        let mut replacement = self.restart(now)?;
        match replacement.restore_state(asset, now) {
            Ok(()) => Ok(replacement),
            Err(error) => {
                let supervisor = replacement.into_supervisor();
                Err((error, supervisor))
            }
        }
    }

    fn ensure_running(&self) -> Result<(), WorkerProcessError> {
        if self.supervisor.state() == WorkerState::Running {
            Ok(())
        } else {
            Err(WorkerProcessError::Protocol(format!(
                "worker is not running under supervision: {:?}",
                self.supervisor.state()
            )))
        }
    }
}

/// The most quanta a bridge preallocates: a fixed depth of up to 12 (a 32 ms
/// packet) plus room for a catch-up pass.
pub const MAX_PLUGIN_PIPELINE_SLOTS: usize = 16;

/// Whether the audio callback wakes a bridge's worker thread (`Thread::unpark`)
/// after handing it an input. The thread otherwise polls every 100 us, which
/// the Windows timer tick stretches to about 1 ms (15.6 ms at the default
/// resolution): with the wake a quantum is back within tens of microseconds
/// and a one-quantum pipeline holds; without it the same pipeline drops
/// quanta far more often (see the evidence record, "Wake or no wake"). The
/// price is about 2.5 us per call and, on a loaded machine, an occasional
/// callback of a millisecond or two when the woken thread preempts it.
/// The owner's decision: set this to `false` to take the syscall out of the
/// callback altogether.
const WAKE_WORKER_FROM_CALLBACK: bool = true;

/// Whether the runtime thread reads the plugins' delay now. The read is one
/// more worker round trip. Made while a quantum waits for the worker, it
/// would make that quantum late (a tight pipeline has no room for it), so it
/// waits for a gap with no input queued; after sixteen poll periods (eight
/// seconds of audio) without a gap it is made anyway.
fn latency_poll_due(frames_since: usize, poll_frames: usize, queued_inputs: usize) -> bool {
    frames_since >= poll_frames
        && (queued_inputs == 0 || frames_since >= poll_frames.saturating_mul(16))
}

/// How often the runtime thread re-reads each plugin's delay: every half
/// second of audio at the worker's rate. One short worker exchange between
/// frames; the VST3 worker answers it without waiting for its UI thread.
fn plugin_latency_poll_frames(sample_rate_hz: u32) -> usize {
    usize::try_from(sample_rate_hz / 2)
        .unwrap_or(usize::MAX)
        .max(1)
}

/// Nonblocking realtime handoff for one isolated plugin worker.
///
/// The engine callback only copies into or out of preallocated slots and
/// touches bounded lock-free queues (`pipeline::PluginPipeline`). A dedicated
/// thread owns the blocking `SupervisedWorkerProcess` exchange. The pipeline
/// has a constant depth and is fail-closed: a late result, full queue, or
/// worker failure produces silence for that callback and never waits for
/// recovery.
/// MIDI waiting for an instrument's next block. The producers are the control
/// plane and MIDI input threads; the consumer is the bridge's own runtime
/// thread, never the audio callback, so a short lock is fine. Overflow discards
/// the queued burst and prioritizes note-offs for every held note rather than
/// risking a note-off being evicted and leaving a plugin sounding indefinitely.
#[derive(Default)]
struct MidiQueueState {
    pending: std::collections::VecDeque<MidiEvent>,
    /// Notes requested by producers, including queued note-ons.
    held: [u128; 16],
    /// Notes whose note-on has been delivered to the worker and not released.
    sounding: [u128; 16],
    /// Sustain (bit 0) and sostenuto (bit 1) state for each channel.
    pedal_held: [u8; 16],
    /// Bounded note-off set drained before ordinary events.
    release_pending: [u128; 16],
    /// Channels needing sustain/all-notes-off reset before explicit note-offs.
    panic_channels: u16,
    /// Invalidates delayed events when a panic, overflow, or CC panic occurs.
    schedule_generation: u64,
}

pub struct MidiQueue {
    state: Mutex<MidiQueueState>,
}

impl Default for MidiQueue {
    fn default() -> Self {
        Self {
            state: Mutex::new(MidiQueueState::default()),
        }
    }
}

impl MidiQueue {
    /// Maximum number of ordinary events retained while waiting for a block.
    pub const CAPACITY: usize = 1024;

    fn push_locked(state: &mut MidiQueueState, events: &[MidiEvent]) -> usize {
        let valid_count = events
            .iter()
            .filter(|event| MidiEvent::new(0, event.status, event.data1, event.data2).is_ok())
            .count();
        if valid_count > Self::CAPACITY.saturating_sub(state.pending.len()) {
            state.pending.clear();
            state.schedule_generation = state.schedule_generation.wrapping_add(1);
            for channel in 0..16 {
                if state.held[channel] != 0
                    || state.sounding[channel] != 0
                    || state.pedal_held[channel] != 0
                {
                    state.panic_channels |= 1 << channel;
                }
                state.release_pending[channel] |= state.held[channel] | state.sounding[channel];
                state.held[channel] = 0;
                state.pedal_held[channel] = 0;
            }
            return 0;
        }

        let mut accepted = 0;
        for event in events {
            let Ok(event) = MidiEvent::new(0, event.status, event.data1, event.data2) else {
                continue;
            };
            let channel = usize::from(event.status & 0x0F);
            let kind = event.status & 0xF0;
            let bit = 1_u128 << event.data1;
            if kind == 0x90 && event.data2 > 0 {
                state.held[channel] |= bit;
            } else if kind == 0x80 || kind == 0x90 {
                state.held[channel] &= !bit;
            } else if kind == 0xB0 && matches!(event.data1, 64 | 66) {
                let pedal = if event.data1 == 64 { 1 } else { 2 };
                if event.data2 >= 64 {
                    state.pedal_held[channel] |= pedal;
                } else {
                    state.pedal_held[channel] &= !pedal;
                }
            } else if kind == 0xB0 && matches!(event.data1, 120 | 123) {
                state.schedule_generation = state.schedule_generation.wrapping_add(1);
                state.pending.retain(|queued| {
                    let queued_channel = usize::from(queued.status & 0x0F);
                    let queued_kind = queued.status & 0xF0;
                    queued_channel != channel || !matches!(queued_kind, 0x80 | 0x90)
                });
                state.panic_channels |= 1 << channel;
                state.release_pending[channel] |= state.held[channel] | state.sounding[channel];
                state.held[channel] = 0;
                state.pedal_held[channel] = 0;
                state.panic_channels |= 1 << channel;
            }
            state.pending.push_back(event);
            accepted += 1;
        }
        accepted
    }

    /// Queues channel-voice messages (their sample offsets are ignored: they
    /// take effect at the start of the next block). Returns how many were
    /// accepted; malformed messages are skipped. If a valid batch would exceed
    /// capacity, the pending burst is discarded and already-held notes are
    /// explicitly released before future events are delivered.
    pub fn push(&self, events: &[MidiEvent]) -> usize {
        let Ok(mut state) = self.state.lock() else {
            return 0;
        };
        Self::push_locked(&mut state, events)
    }

    /// Releases every held note on every channel (a panic button, a route
    /// stop, an unplugged keyboard). Returns how many notes were released.
    pub fn release_all_notes(&self) -> usize {
        let Ok(mut state) = self.state.lock() else {
            return 0;
        };
        state.schedule_generation = state.schedule_generation.wrapping_add(1);
        state.pending.clear();
        let mut newly_released = 0;
        for channel in 0..16 {
            let requested = state.held[channel] | state.sounding[channel];
            if requested != 0 || state.pedal_held[channel] != 0 {
                state.panic_channels |= 1 << channel;
            }
            newly_released += (requested & !state.release_pending[channel]).count_ones() as usize;
            state.release_pending[channel] |= requested;
            state.held[channel] = 0;
        }
        state.pedal_held = [0; 16];
        newly_released
    }

    /// Snapshot used by one delayed sequence. It becomes invalid after panic,
    /// route stop, queue overflow, or device-loss cleanup.
    pub fn schedule_generation(&self) -> Option<u64> {
        self.state
            .lock()
            .ok()
            .map(|state| state.schedule_generation)
    }

    /// Push a timed event only if no panic/release has invalidated its sequence.
    pub fn push_scheduled(&self, generation: u64, events: &[MidiEvent]) -> usize {
        let Ok(mut state) = self.state.lock() else {
            return 0;
        };
        if state.schedule_generation != generation {
            return 0;
        }
        Self::push_locked(&mut state, events)
    }

    /// Push a batch only if no panic, overflow, or other queue-wide recovery
    /// happened since the caller captured the generation.
    pub fn push_for_generation(&self, generation: u64, events: &[MidiEvent]) -> usize {
        let Ok(mut state) = self.state.lock() else {
            return 0;
        };
        if state.schedule_generation != generation {
            return 0;
        }
        Self::push_locked(&mut state, events)
    }

    /// Number of notes currently held.
    pub fn held_notes(&self) -> usize {
        self.state.lock().map_or(0, |state| {
            state
                .held
                .iter()
                .map(|bits| bits.count_ones() as usize)
                .sum()
        })
    }

    /// Events waiting for the next block (runtime thread). At most one
    /// block's worth leaves per call; the rest wait for the following block.
    fn take_block(&self) -> Vec<MidiEvent> {
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        let mut block = Vec::with_capacity(MAX_MIDI_EVENTS_PER_BLOCK);
        for channel in 0..16 {
            if state.panic_channels & (1 << channel) != 0 {
                // Release sustain before note-offs so the pedal cannot defeat
                // a panic or queue-overflow recovery.
                block.push(MidiEvent {
                    sample_offset: 0,
                    status: 0xB0 | channel as u8,
                    data1: 64,
                    data2: 0,
                });
                block.push(MidiEvent {
                    sample_offset: 0,
                    status: 0xB0 | channel as u8,
                    data1: 123,
                    data2: 0,
                });
                block.push(MidiEvent {
                    sample_offset: 0,
                    status: 0xB0 | channel as u8,
                    data1: 66,
                    data2: 0,
                });
                state.panic_channels &= !(1 << channel);
            }
        }
        for channel in 0..16 {
            while state.release_pending[channel] != 0 && block.len() < MAX_MIDI_EVENTS_PER_BLOCK {
                let note = state.release_pending[channel].trailing_zeros() as u8;
                let bit = 1_u128 << note;
                state.release_pending[channel] &= !bit;
                state.sounding[channel] &= !bit;
                block.push(MidiEvent {
                    sample_offset: 0,
                    status: 0x80 | channel as u8,
                    data1: note,
                    data2: 0,
                });
            }
        }
        if block.len() == MAX_MIDI_EVENTS_PER_BLOCK
            || state.release_pending.iter().any(|notes| *notes != 0)
        {
            return block;
        }
        let count = state
            .pending
            .len()
            .min(MAX_MIDI_EVENTS_PER_BLOCK - block.len());
        let queued = state.pending.drain(..count).collect::<Vec<_>>();
        for event in queued {
            let channel = usize::from(event.status & 0x0F);
            let kind = event.status & 0xF0;
            let bit = 1_u128 << event.data1;
            if kind == 0x90 && event.data2 > 0 {
                state.sounding[channel] |= bit;
            } else if kind == 0x80 || kind == 0x90 {
                state.sounding[channel] &= !bit;
            } else if kind == 0xB0 && matches!(event.data1, 120 | 123) {
                state.sounding[channel] = 0;
            }
            block.push(event);
        }
        block
    }
}

#[cfg(test)]
mod midi_queue_tests {
    use super::{MidiEvent, MidiQueue};

    #[test]
    fn a_full_queue_does_not_lose_a_note_off_or_leave_a_note_sounding() {
        let queue = MidiQueue::default();
        queue.push(&[MidiEvent::new(0, 0x90, 60, 100).unwrap()]);
        assert_eq!(queue.take_block()[0].status, 0x90);
        assert_eq!(queue.held_notes(), 1);

        let control_change = MidiEvent::new(0, 0xB0, 1, 10).unwrap();
        let backlog = vec![control_change; MidiQueue::CAPACITY];
        assert_eq!(queue.push(&backlog), MidiQueue::CAPACITY);

        // The old implementation dropped the oldest event and could evict
        // this note-off while clearing held-note bookkeeping.
        assert_eq!(queue.push(&[MidiEvent::new(0, 0x80, 60, 0).unwrap()]), 0);
        assert_eq!(queue.held_notes(), 0);
        let releases = queue.take_block();
        assert_eq!(releases.len(), 4);
        assert_eq!((releases[0].status, releases[0].data1), (0xB0, 64));
        assert_eq!((releases[1].status, releases[1].data1), (0xB0, 123));
        assert_eq!((releases[2].status, releases[2].data1), (0xB0, 66));
        assert_eq!((releases[3].status, releases[3].data1), (0x80, 60));
        assert!(queue.take_block().is_empty());
    }

    #[test]
    fn panic_discards_queued_note_ons_and_prioritizes_releases() {
        let queue = MidiQueue::default();
        queue.push(&[
            MidiEvent::new(0, 0x90, 60, 100).unwrap(),
            MidiEvent::new(0, 0x90, 64, 100).unwrap(),
        ]);
        assert_eq!(queue.release_all_notes(), 2);
        assert_eq!(queue.held_notes(), 0);
        let events = queue.take_block();
        assert_eq!(events.len(), 5);
        assert_eq!((events[0].status, events[0].data1), (0xB0, 64));
        assert_eq!((events[1].status, events[1].data1), (0xB0, 123));
        assert_eq!((events[2].status, events[2].data1), (0xB0, 66));
        assert_eq!((events[3].status, events[3].data1), (0x80, 60));
        assert_eq!((events[4].status, events[4].data1), (0x80, 64));
        assert!(queue.take_block().is_empty());
    }

    #[test]
    fn panic_cancels_old_scheduled_messages_and_releases_queued_notes() {
        let queue = MidiQueue::default();
        let generation = queue.schedule_generation().unwrap();
        assert_eq!(
            queue.push_scheduled(generation, &[MidiEvent::new(0, 0x90, 60, 100).unwrap()]),
            1
        );
        assert_eq!(queue.held_notes(), 1);

        queue.release_all_notes();
        assert_eq!(
            queue.push_scheduled(generation, &[MidiEvent::new(0, 0x90, 62, 100).unwrap()]),
            0
        );
        let release = queue.take_block();
        assert_eq!(release.len(), 4);
        assert_eq!((release[0].status, release[0].data1), (0xB0, 64));
        assert_eq!((release[1].status, release[1].data1), (0xB0, 123));
        assert_eq!((release[2].status, release[2].data1), (0xB0, 66));
        assert_eq!((release[3].status, release[3].data1), (0x80, 60));
        assert_eq!(queue.held_notes(), 0);
    }

    #[test]
    fn all_sound_off_controller_invalidates_delayed_notes() {
        let queue = MidiQueue::default();
        let generation = queue.schedule_generation().unwrap();
        queue.push_scheduled(generation, &[MidiEvent::new(0, 0x90, 60, 100).unwrap()]);
        queue.take_block();
        assert_eq!(queue.held_notes(), 1);

        queue.push(&[MidiEvent::new(0, 0xB0, 123, 0).unwrap()]);
        assert_eq!(
            queue.push_scheduled(generation, &[MidiEvent::new(0, 0x90, 62, 100).unwrap()]),
            0
        );
        let events = queue.take_block();
        assert_eq!((events[0].status, events[0].data1), (0xB0, 64));
        assert_eq!((events[1].status, events[1].data1), (0xB0, 123));
        assert_eq!((events[2].status, events[2].data1), (0xB0, 66));
        assert_eq!((events[3].status, events[3].data1), (0x80, 60));
        assert!(events
            .iter()
            .any(|event| event.status == 0xB0 && event.data1 == 123));
    }

    #[test]
    fn panic_lifts_sustain_even_when_no_note_is_currently_held() {
        let queue = MidiQueue::default();
        queue.push(&[MidiEvent::new(0, 0xB0, 64, 127).unwrap()]);
        let pedal = queue.take_block();
        assert_eq!(pedal.len(), 1);
        assert_eq!(
            (pedal[0].status, pedal[0].data1, pedal[0].data2),
            (0xB0, 64, 127)
        );

        queue.release_all_notes();
        let reset = queue.take_block();
        assert_eq!(reset.len(), 3);
        assert_eq!(
            (reset[0].status, reset[0].data1, reset[0].data2),
            (0xB0, 64, 0)
        );
        assert_eq!(
            (reset[1].status, reset[1].data1, reset[1].data2),
            (0xB0, 123, 0)
        );
        assert_eq!(
            (reset[2].status, reset[2].data1, reset[2].data2),
            (0xB0, 66, 0)
        );
    }
}

pub struct PluginRuntimeBridge {
    /// The callback's handoff to the runtime thread, shared by the members of
    /// a VST2 chain (only the first performs it).
    pipeline: Arc<PluginPipeline>,
    /// Wakes the runtime thread when the callback hands it an input, so it
    /// does not wait out its poll (which a coarse Windows timer stretches to
    /// a whole tick, a few quanta). Waking never blocks.
    wake: std::thread::Thread,
    /// The same wake for a thread that waits on a timer (see `idle_wait`).
    signal: Arc<idle_wait::WakeSignal>,
    running: Arc<AtomicBool>,
    failed: Arc<AtomicBool>,
    health_state: Arc<AtomicU8>,
    health_failure_count: Arc<AtomicU32>,
    /// Why the worker stopped, kept from the first failure so the control
    /// plane can show and log it (owner report 2026-11-12: a plugin failed
    /// as its window opened and nothing said why). Written only by the
    /// runtime thread, never by the audio callback.
    failure_reason: Arc<Mutex<Option<String>>>,
    parameters: Arc<Mutex<Vec<Vec<ParameterEvent>>>>,
    active: Arc<Vec<AtomicBool>>,
    requests: Arc<Mutex<std::collections::VecDeque<(usize, BridgeRequest)>>>,
    /// Each member plugin's own reported delay, in samples, read when the
    /// bridge starts and again after its editor closes.
    plugin_latency: Arc<Vec<AtomicU32>>,
    /// Set once the plugin, or a shared VST2 chain as a whole (its input
    /// against its final output), has returned loud input unchanged for a
    /// couple of seconds and has never changed it (see [`UnchangedAudioWatch`]).
    unchanged_audio: Arc<AtomicBool>,
    /// Control-plane policy, one flag per member: on a protected path
    /// (recording device upstream, pass-through not allowed by the user) the
    /// unchanged verdict silences the plugin instead of only flagging it. A
    /// chain is silenced as a whole when any member asks for it.
    silence_unchanged: Arc<Vec<AtomicBool>>,
    /// Latched by the runtime thread when that policy fires; cleared only by
    /// [`PluginRuntimeBridge::resume_after_unchanged`] or by lifting the policy.
    silenced_unchanged: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    /// MIDI for an instrument bridge (always present; empty for effects).
    midi: Arc<MidiQueue>,
    /// Frames per pipeline quantum, for reporting pipeline delay.
    quantum_frames: usize,
    instance_index: usize,
    /// Identity of the worker this bridge runs on, shared by every member of a
    /// VST2 chain. Diagnostics use it to identify a restart between samples.
    worker_id: u64,
    /// Programs and preset import exist only for the VST2 worker protocol.
    vst2: bool,
    /// Member handles keep the queue owner alive; only the owner joins it.
    owner: Option<Arc<PluginRuntimeBridge>>,
}

/// Each started worker gets the next identity. Never reused within a process,
/// so a diagnostics reader can compare two reads safely.
static NEXT_WORKER_ID: AtomicU64 = AtomicU64::new(1);

fn next_worker_id() -> u64 {
    NEXT_WORKER_ID.fetch_add(1, Ordering::Relaxed)
}

/// Longest worker failure reason kept for telemetry and the backend log.
const MAX_FAILURE_REASON_CHARS: usize = 300;

/// One line, bounded: a worker's error text can include plugin output.
fn bounded_failure_reason(reason: String) -> String {
    let line: String = reason
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.trim();
    if line.chars().count() <= MAX_FAILURE_REASON_CHARS {
        line.to_owned()
    } else {
        let mut cut: String = line.chars().take(MAX_FAILURE_REASON_CHARS - 1).collect();
        cut.push('…');
        cut
    }
}

#[cfg(test)]
mod failure_reason_tests {
    use super::*;

    #[test]
    fn a_worker_failure_reason_is_one_bounded_line() {
        assert_eq!(
            bounded_failure_reason(" worker\nexited\r\twith code 5 ".into()),
            "worker exited  with code 5"
        );
        let long = bounded_failure_reason("x".repeat(1_000));
        assert_eq!(long.chars().count(), MAX_FAILURE_REASON_CHARS);
        assert!(long.ends_with('…'));
    }
}

/// The slider events to send with the next quantum: each member's list only
/// when it differs from the one last delivered, otherwise nothing, so knobs
/// turned in the plugin's own window keep their value until a slider moves.
/// A bypassed member is not processed, so its list stays pending.
fn changed_parameters(
    template: &[Vec<ParameterEvent>],
    sent: &mut [Vec<ParameterEvent>],
    active: &[bool],
) -> Vec<Vec<ParameterEvent>> {
    template
        .iter()
        .enumerate()
        .map(|(index, events)| {
            if sent.get(index) == Some(events) {
                return Vec::new();
            }
            if active.get(index).copied().unwrap_or(false) {
                if let Some(slot) = sent.get_mut(index) {
                    slot.clone_from(events);
                }
            }
            events.clone()
        })
        .collect()
}

/// Watches whether a plugin ever changes the audio it is given. Quanta
/// quieter than [`UnchangedAudioWatch::LOUD`] say nothing (many effects leave
/// silence alone). Once a loud quantum comes back changed the watch stops for
/// good; after about two seconds of loud quanta all returned unchanged it
/// reports the plugin as passing audio through.
#[derive(Debug)]
struct UnchangedAudioWatch {
    unchanged_loud_quanta: u32,
    required_quanta: u32,
    done: bool,
}

impl UnchangedAudioWatch {
    /// About -46 dBFS.
    const LOUD: f32 = 0.005;
    /// Below the smallest change a real effect makes, above float noise.
    const SAME: f32 = 1.0e-6;
    /// Seconds of loud, unchanged audio before the verdict.
    const WINDOW_SECONDS: u32 = 2;

    fn new(quantum_frames: usize, sample_rate_hz: u32) -> Self {
        let quantum_frames = u32::try_from(quantum_frames.max(1)).unwrap_or(u32::MAX);
        let window_frames = sample_rate_hz.saturating_mul(Self::WINDOW_SECONDS);
        Self {
            unchanged_loud_quanta: 0,
            required_quanta: (window_frames / quantum_frames).max(1),
            done: false,
        }
    }

    /// Record one processed quantum. Returns the new verdict when it changes.
    fn observe(&mut self, input: &[f32], output: &[f32]) -> Option<bool> {
        if self.done || input.len() != output.len() {
            return None;
        }
        if !input.iter().any(|sample| sample.abs() >= Self::LOUD) {
            return None;
        }
        let unchanged = input
            .iter()
            .zip(output)
            .all(|(input, output)| (input - output).abs() <= Self::SAME);
        if !unchanged {
            self.done = true;
            return Some(false);
        }
        self.unchanged_loud_quanta = self.unchanged_loud_quanta.saturating_add(1);
        (self.unchanged_loud_quanta == self.required_quanta).then_some(true)
    }
}

/// Control request served by the plugin runtime thread between audio frames
/// (it owns the worker process). Never used from the audio callback.
enum BridgeRequest {
    SaveState(std::sync::mpsc::Sender<Result<PluginStateAsset, String>>),
    OpenEditor(
        EditorParentAuthorization,
        std::sync::mpsc::Sender<Result<(), String>>,
    ),
    CloseEditor(std::sync::mpsc::Sender<Result<(), String>>),
    /// Replace the bounded parameter template on the owner thread.
    SetParameters(
        Vec<ParameterEvent>,
        std::sync::mpsc::Sender<Result<(), String>>,
    ),
    Programs(std::sync::mpsc::Sender<Result<PluginProgramList, String>>),
    SelectProgram(u32, std::sync::mpsc::Sender<Result<(), String>>),
    ApplyPreset(Vec<u8>, std::sync::mpsc::Sender<Result<(), String>>),
}

/// How long a control request waits for the runtime thread.
const BRIDGE_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(35);

const WORKER_STATE_STOPPED: u8 = 0;
const WORKER_STATE_RUNNING: u8 = 1;
const WORKER_STATE_FAILED: u8 = 2;
const WORKER_STATE_QUARANTINED: u8 = 3;

fn encode_worker_state(state: WorkerState) -> u8 {
    match state {
        WorkerState::Stopped => WORKER_STATE_STOPPED,
        WorkerState::Running => WORKER_STATE_RUNNING,
        WorkerState::Failed => WORKER_STATE_FAILED,
        WorkerState::Quarantined => WORKER_STATE_QUARANTINED,
    }
}

fn decode_worker_state(value: u8) -> WorkerState {
    match value {
        WORKER_STATE_RUNNING => WorkerState::Running,
        WORKER_STATE_FAILED => WorkerState::Failed,
        WORKER_STATE_QUARANTINED => WorkerState::Quarantined,
        _ => WorkerState::Stopped,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginRuntimeBridgeError {
    InvalidChannels,
    InvalidFrames,
    InvalidDepth,
    ThreadStart,
    InvalidParameters,
}

impl std::fmt::Debug for PluginRuntimeBridge {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PluginRuntimeBridge")
            .field("failed", &self.failed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl PluginRuntimeBridge {
    /// Start a worker-owned bridge with a bounded number of preallocated
    /// quanta. The worker is already verified and prepared by the caller.
    pub fn start(
        worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        depth: usize,
    ) -> Result<Arc<Self>, PluginRuntimeBridgeError> {
        Self::start_with_pipeline(worker, channels, frames, depth, PipelineDepth::Learn)
    }

    /// [`PluginRuntimeBridge::start`] with the pipeline depth stated: how
    /// many quanta the route's device hands over per pass (a 10 ms packet at
    /// 48 kHz is four). A fixed depth is what the route is lined up by from
    /// the first call; `Learn` finds it during the first calls and then keeps
    /// it. `slots` is the number of preallocated quanta and must be at least
    /// the depth (one more keeps a miss from also dropping an input).
    pub fn start_with_pipeline(
        worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        slots: usize,
        pipeline: PipelineDepth,
    ) -> Result<Arc<Self>, PluginRuntimeBridgeError> {
        if worker.process.chain_members > 0 {
            return Err(PluginRuntimeBridgeError::InvalidDepth);
        }
        Self::start_internal(worker, channels, frames, slots, 1, pipeline)
    }

    /// Start the bridge for an instrument worker (spawned with
    /// `SupervisedWorkerProcess::spawn_instrument_verified`). Notes pushed to
    /// `midi_queue()` reach the plugin at the start of its next block; the
    /// audio handed to `process` is ignored and replaced by the instrument's.
    pub fn start_instrument(
        worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        depth: usize,
    ) -> Result<Arc<Self>, PluginRuntimeBridgeError> {
        Self::start_instrument_with_pipeline(worker, channels, frames, depth, PipelineDepth::Learn)
    }

    /// [`PluginRuntimeBridge::start_instrument`] with the pipeline depth
    /// stated (see [`PluginRuntimeBridge::start_with_pipeline`]).
    pub fn start_instrument_with_pipeline(
        worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        slots: usize,
        pipeline: PipelineDepth,
    ) -> Result<Arc<Self>, PluginRuntimeBridgeError> {
        if worker.process.chain_members > 0 || !worker.instrument {
            return Err(PluginRuntimeBridgeError::InvalidDepth);
        }
        Self::start_internal(worker, channels, frames, slots, 1, pipeline)
    }

    /// The MIDI queue of this bridge (used by instruments).
    pub fn midi_queue(&self) -> Arc<MidiQueue> {
        Arc::clone(&self.midi)
    }

    pub fn start_chain(
        worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        depth: usize,
        members: usize,
    ) -> Result<Vec<Arc<Self>>, PluginRuntimeBridgeError> {
        Self::start_chain_with_pipeline(
            worker,
            channels,
            frames,
            depth,
            members,
            PipelineDepth::Learn,
        )
    }

    /// [`PluginRuntimeBridge::start_chain`] with the pipeline depth stated
    /// (see [`PluginRuntimeBridge::start_with_pipeline`]). The chain's
    /// members share one pipeline, so the depth is the chain's, not each
    /// member's.
    pub fn start_chain_with_pipeline(
        worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        slots: usize,
        members: usize,
        pipeline: PipelineDepth,
    ) -> Result<Vec<Arc<Self>>, PluginRuntimeBridgeError> {
        if !(2..=MAX_PLUGIN_CHAIN_MEMBERS).contains(&members)
            || worker.process.chain_members != members
        {
            return Err(PluginRuntimeBridgeError::InvalidDepth);
        }
        let depth = slots;
        let head = Self::start_internal(worker, channels, frames, depth, members, pipeline)?;
        let mut bridges = vec![Arc::clone(&head)];
        for instance_index in 1..members {
            bridges.push(Arc::new(Self {
                pipeline: Arc::clone(&head.pipeline),
                wake: head.wake.clone(),
                signal: Arc::clone(&head.signal),
                running: Arc::clone(&head.running),
                failed: Arc::clone(&head.failed),
                health_state: Arc::clone(&head.health_state),
                health_failure_count: Arc::clone(&head.health_failure_count),
                failure_reason: Arc::clone(&head.failure_reason),
                parameters: Arc::clone(&head.parameters),
                active: Arc::clone(&head.active),
                requests: Arc::clone(&head.requests),
                plugin_latency: Arc::clone(&head.plugin_latency),
                unchanged_audio: Arc::clone(&head.unchanged_audio),
                silence_unchanged: Arc::clone(&head.silence_unchanged),
                silenced_unchanged: Arc::clone(&head.silenced_unchanged),
                worker: None,
                midi: Arc::clone(&head.midi),
                quantum_frames: frames,
                instance_index,
                worker_id: head.worker_id,
                vst2: head.vst2,
                owner: Some(Arc::clone(&head)),
            }));
        }
        Ok(bridges)
    }

    fn start_internal(
        mut worker: SupervisedWorkerProcess,
        channels: usize,
        frames: usize,
        depth: usize,
        members: usize,
        pipeline_depth: PipelineDepth,
    ) -> Result<Arc<Self>, PluginRuntimeBridgeError> {
        if !matches!(channels, 1 | 2) {
            return Err(PluginRuntimeBridgeError::InvalidChannels);
        }
        if !(1..=MAX_WORKER_FRAMES).contains(&frames) {
            return Err(PluginRuntimeBridgeError::InvalidFrames);
        }
        if !(1..=MAX_PLUGIN_PIPELINE_SLOTS).contains(&depth) {
            return Err(PluginRuntimeBridgeError::InvalidDepth);
        }
        let pipeline = Arc::new(
            PluginPipeline::new(depth, channels, frames, pipeline_depth).map_err(|error| {
                match error {
                    PipelineError::InvalidShape => PluginRuntimeBridgeError::InvalidFrames,
                    PipelineError::InvalidSlots | PipelineError::InvalidDepth => {
                        PluginRuntimeBridgeError::InvalidDepth
                    }
                }
            })?,
        );
        let running = Arc::new(AtomicBool::new(true));
        let failed = Arc::new(AtomicBool::new(false));
        let health_state = Arc::new(AtomicU8::new(encode_worker_state(worker.state())));
        let health_failure_count = Arc::new(AtomicU32::new(0));
        let parameters = Arc::new(Mutex::new(vec![Vec::new(); members]));
        let active = Arc::new(
            (0..members)
                .map(|_| AtomicBool::new(true))
                .collect::<Vec<_>>(),
        );
        let thread_active = Arc::clone(&active);
        // A failed query counts as no delay; a worker it ended is reported
        // by the runtime thread's first frame.
        let plugin_latency = Arc::new(
            (0..members)
                .map(|index| {
                    let now = Instant::now();
                    if members > 1 && worker.select_instance(index, now).is_err() {
                        return AtomicU32::new(0);
                    }
                    AtomicU32::new(worker.plugin_latency_samples(now).unwrap_or(0))
                })
                .collect::<Vec<_>>(),
        );
        let thread_plugin_latency = Arc::clone(&plugin_latency);
        let unchanged_audio = Arc::new(AtomicBool::new(false));
        let thread_unchanged_audio = Arc::clone(&unchanged_audio);
        let silence_unchanged = Arc::new(
            (0..members)
                .map(|_| AtomicBool::new(false))
                .collect::<Vec<_>>(),
        );
        let thread_silence_unchanged = Arc::clone(&silence_unchanged);
        let sample_rate_hz = worker.sample_rate_hz;
        let silenced_unchanged = Arc::new(AtomicBool::new(false));
        let thread_silenced_unchanged = Arc::clone(&silenced_unchanged);
        let requests = Arc::new(Mutex::new(std::collections::VecDeque::<(
            usize,
            BridgeRequest,
        )>::new()));
        let thread_requests = Arc::clone(&requests);
        let thread_running = Arc::clone(&running);
        let thread_failed = Arc::clone(&failed);
        let thread_health_state = Arc::clone(&health_state);
        let thread_health_failure_count = Arc::clone(&health_failure_count);
        let failure_reason = Arc::new(Mutex::new(None::<String>));
        let thread_failure_reason = Arc::clone(&failure_reason);
        // Keeps the first reason only: later failures follow from it.
        let note_failure = move |reason: String| {
            if let Ok(mut slot) = thread_failure_reason.lock() {
                if slot.is_none() {
                    *slot = Some(bounded_failure_reason(reason));
                }
            }
        };
        let thread_pipeline = Arc::clone(&pipeline);
        let signal = idle_wait::WakeSignal::new();
        let thread_signal = Arc::clone(&signal);
        let thread_parameters = Arc::clone(&parameters);
        let instrument = worker.instrument;
        let vst2 = worker.identity.format == PluginFormat::Vst2;
        let midi = Arc::new(MidiQueue::default());
        let thread_midi = Arc::clone(&midi);
        let worker_thread = std::thread::Builder::new()
            .name("audiorouter-plugin-runtime".into())
            .spawn(move || {
                let _scheduling = ProAudioThread::enter_below_audio();
                let idle = idle_wait::IdleWait::new(thread_signal);
                let mut sequence = 1_u64;
                let mut samples = vec![0.0_f32; channels * frames];
                // A chain is watched as one unit, its input against its final
                // output: its members cannot be told apart, and an unlicensed
                // member that passes audio through must not send the dry voice
                // on behind a working one (review 2026-11-01, P2-1).
                let mut unchanged_watch = UnchangedAudioWatch::new(frames, sample_rate_hz);
                let latency_poll_frames = plugin_latency_poll_frames(sample_rate_hz);
                let mut input_copy = vec![0.0_f32; channels * frames];
                // Slider values last delivered to each member. Sending them
                // again every quantum would undo edits made in the plugin's
                // own window, so only a changed slider list is sent.
                let mut sent_parameters: Vec<Vec<ParameterEvent>> = vec![Vec::new(); members];
                // Frames processed since the plugins' delay was last read.
                let mut frames_since_latency = 0_usize;
                while thread_running.load(Ordering::Acquire) {
                    // Serve control requests between frames; the worker
                    // protocol is strictly request/response, so they cannot
                    // interleave with a frame in flight.
                    let pending = thread_requests
                        .try_lock()
                        .ok()
                        .and_then(|mut queue| queue.pop_front());
                    if let Some((index, request)) = pending {
                        let now = Instant::now();
                        if members > 1 {
                            if let Err(error) = worker.select_instance(index, now) {
                                let error = format!("{error:?}");
                                note_failure(format!("selecting plugin {index} failed: {error}"));
                                match request {
                                    BridgeRequest::SaveState(reply) => {
                                        let _ = reply.send(Err(error));
                                    }
                                    BridgeRequest::OpenEditor(_, reply)
                                    | BridgeRequest::CloseEditor(reply)
                                    | BridgeRequest::SetParameters(_, reply)
                                    | BridgeRequest::SelectProgram(_, reply)
                                    | BridgeRequest::ApplyPreset(_, reply) => {
                                        let _ = reply.send(Err(error.clone()));
                                    }
                                    BridgeRequest::Programs(reply) => {
                                        let _ = reply.send(Err(error));
                                    }
                                }
                                thread_failed.store(true, Ordering::Release);
                                thread_health_state
                                    .store(encode_worker_state(worker.state()), Ordering::Release);
                                thread_health_failure_count.store(
                                    worker.failure_diagnostic().map_or(1, |d| d.failure_count),
                                    Ordering::Release,
                                );
                                break;
                            }
                        }
                        let action = match &request {
                            BridgeRequest::SaveState(_) => "saving settings",
                            BridgeRequest::OpenEditor(..) => "opening the plugin window",
                            BridgeRequest::CloseEditor(_) => "closing the plugin window",
                            BridgeRequest::SetParameters(..) => "updating plugin parameters",
                            BridgeRequest::Programs(_) => "listing plugin programs",
                            BridgeRequest::SelectProgram(..) => "selecting a plugin program",
                            BridgeRequest::ApplyPreset(..) => "applying a plugin preset",
                        };
                        match request {
                            BridgeRequest::SaveState(reply) => {
                                let _ = reply.send(
                                    worker.save_state(now).map_err(|error| format!("{error:?}")),
                                );
                            }
                            BridgeRequest::OpenEditor(authorization, reply) => {
                                let opened = worker
                                    .open_editor(&authorization, now)
                                    .map_err(|error| format!("{error:?}"));
                                if let Err(error) = &opened {
                                    note_failure(format!("{action}: {error}"));
                                }
                                let _ = reply.send(opened);
                            }
                            BridgeRequest::CloseEditor(reply) => {
                                let closed = worker
                                    .close_editor(now)
                                    .map_err(|error| format!("{error:?}"));
                                // Settings changed in the editor can change
                                // the plugin's delay (lookahead, oversampling).
                                if closed.is_ok() {
                                    if let (Ok(samples), Some(slot)) = (
                                        worker.plugin_latency_samples(now),
                                        thread_plugin_latency.get(index),
                                    ) {
                                        slot.store(samples, Ordering::Release);
                                    }
                                }
                                let _ = reply.send(closed);
                            }
                            BridgeRequest::SetParameters(_, reply) => {
                                // The legacy bridge owns its template directly;
                                // this request belongs to the bus owner.
                                let _ = reply.send(Err(
                                    "parameter templates are set directly on a plugin bridge"
                                        .into(),
                                ));
                            }
                            BridgeRequest::Programs(reply) => {
                                // VST3 lists its program names read-only through
                                // IUnitInfo; choosing one stays VST2-only.
                                let result =
                                    worker.programs(now).map_err(|error| format!("{error:?}"));
                                let _ = reply.send(result);
                            }
                            BridgeRequest::SelectProgram(program, reply) => {
                                let result = if vst2 {
                                    worker.select_program(program, now).map_err(|error| format!("{error:?}"))
                                } else {
                                    Err("choosing a program is only available for VST2 plugins; VST3 programs are listed read-only".into())
                                };
                                let _ = reply.send(result);
                            }
                            BridgeRequest::ApplyPreset(bytes, reply) => {
                                let result = if vst2 {
                                    worker.apply_preset(&bytes, now).map_err(|error| match error {
                                        // Shown to the user: the worker refused the
                                        // preset and kept the previous settings.
                                        WorkerProcessError::UnsupportedFeature(code) => format!(
                                            "{}; the plugin keeps its previous settings",
                                            code.strip_prefix("presetRejected: ").unwrap_or(&code)
                                        ),
                                        other => format!("{other:?}"),
                                    })
                                } else {
                                    Err("preset import is only available for VST2 plugins".into())
                                };
                                let _ = reply.send(result);
                            }
                        }
                        thread_health_state
                            .store(encode_worker_state(worker.state()), Ordering::Release);
                        thread_health_failure_count.store(
                            worker.failure_diagnostic().map_or(0, |d| d.failure_count),
                            Ordering::Release,
                        );
                        if worker.state() != WorkerState::Running {
                            note_failure(format!(
                                "the worker stopped while {action}{}",
                                worker
                                    .failure_diagnostic()
                                    .map(|d| format!(": {d:?}"))
                                    .unwrap_or_default()
                            ));
                            thread_failed.store(true, Ordering::Release);
                            break;
                        }
                        continue;
                    }
                    let Some(mut quantum) = thread_pipeline.take_input() else {
                        // This is the background owner, not the callback.
                        // Avoid burning a CPU core while no graph is feeding it.
                        idle.wait();
                        continue;
                    };
                    let taken_at = Instant::now();
                    if quantum.block.copy_to_interleaved(&mut samples).is_err() {
                        quantum.block.clear();
                        thread_failed.store(true, Ordering::Release);
                        thread_pipeline.complete(quantum);
                        continue;
                    }
                    for sample in &mut samples {
                        if !sample.is_finite() {
                            *sample = 0.0;
                        }
                    }
                    input_copy.copy_from_slice(&samples);
                    let deadline_tick = worker_clock_tick().saturating_add(1_000_000);
                    let frame =
                        match WorkerFrame::new(sequence, deadline_tick, channels as u16, samples) {
                            Ok(frame) => frame,
                            Err(_) => {
                                quantum.block.clear();
                                thread_failed.store(true, Ordering::Release);
                                thread_pipeline.complete(quantum);
                                samples = vec![0.0; channels * frames];
                                continue;
                            }
                        };
                    sequence = sequence.saturating_add(1);
                    let template = thread_parameters
                        .lock()
                        .map(|value| value.clone())
                        .unwrap_or_default();
                    let active_now: Vec<bool> = thread_active
                        .iter()
                        .map(|flag| flag.load(Ordering::Acquire))
                        .collect();
                    let parameters =
                        changed_parameters(&template, &mut sent_parameters, &active_now);
                    // A bypassed plugin passes audio unchanged on purpose; a
                    // chain is processing while any member is.
                    let processing = active_now.iter().any(|active| *active);
                    let mut should_stop = false;
                    let result = if members > 1 {
                        worker.process_chain_with_active(
                            frame,
                            parameters,
                            active_now,
                            Instant::now(),
                        )
                    } else if !active_now[0] {
                        Ok(frame)
                    } else {
                        let now = Instant::now();
                        // An instrument gets its MIDI first; a failed hand-off
                        // ends the worker like any protocol failure.
                        let sent = if instrument {
                            worker.send_midi(thread_midi.take_block(), now)
                        } else {
                            Ok(())
                        };
                        sent.and_then(|()| {
                            worker.process(
                                frame,
                                parameters.into_iter().next().unwrap_or_default(),
                                now,
                            )
                        })
                    };
                    match result {
                        Ok(result)
                            if result.channels == channels as u16
                                && result.frame_count() == frames
                                && quantum.block.copy_from_interleaved(&result.samples).is_ok() =>
                        {
                            if processing && !instrument {
                                if let Some(unchanged) =
                                    unchanged_watch.observe(&input_copy, &result.samples)
                                {
                                    thread_unchanged_audio.store(unchanged, Ordering::Release);
                                    // Protected path: an unlicensed plugin
                                    // would send the dry voice on. The watch
                                    // keeps observing the real output, so a
                                    // later Retry can see whether it recovered.
                                    if unchanged
                                        && thread_silence_unchanged
                                            .iter()
                                            .any(|flag| flag.load(Ordering::Acquire))
                                    {
                                        thread_silenced_unchanged.store(true, Ordering::Release);
                                    }
                                }
                            }
                            if processing && thread_silenced_unchanged.load(Ordering::Acquire) {
                                quantum.block.clear();
                            }
                            thread_pipeline.note_round_trip(taken_at.elapsed());
                            thread_pipeline.complete(quantum);
                            samples = result.samples;
                        }
                        Ok(result) => {
                            note_failure(format!(
                                "the plugin returned {} channel(s) and {} frames; expected {channels} and {frames}",
                                result.channels,
                                result.frame_count()
                            ));
                            quantum.block.clear();
                            thread_failed.store(true, Ordering::Release);
                            thread_pipeline.complete(quantum);
                            samples = result.samples;
                        }
                        Err(error) => {
                            note_failure(format!("processing audio failed: {error:?}"));
                            quantum.block.clear();
                            thread_failed.store(true, Ordering::Release);
                            thread_pipeline.complete(quantum);
                            samples = vec![0.0; channels * frames];
                            should_stop = true;
                        }
                    }
                    thread_health_state
                        .store(encode_worker_state(worker.state()), Ordering::Release);
                    if let Some(diagnostic) = worker.failure_diagnostic() {
                        thread_health_failure_count
                            .store(diagnostic.failure_count, Ordering::Release);
                    }
                    if should_stop {
                        break;
                    }
                    // A plugin may change its delay while it runs (lookahead
                    // or oversampling switched in its window). Re-read it
                    // between frames; the engine reads the atomics, so the
                    // shown stage and path delay follow (PLUG-05).
                    frames_since_latency = frames_since_latency.saturating_add(frames);
                    if latency_poll_due(
                        frames_since_latency,
                        latency_poll_frames,
                        thread_pipeline.queued_input(),
                    ) {
                        frames_since_latency = 0;
                        let now = Instant::now();
                        for (index, slot) in thread_plugin_latency.iter().enumerate() {
                            if members > 1 && worker.select_instance(index, now).is_err() {
                                break;
                            }
                            if let Ok(samples) = worker.plugin_latency_samples(now) {
                                slot.store(samples, Ordering::Release);
                            }
                        }
                        thread_health_state
                            .store(encode_worker_state(worker.state()), Ordering::Release);
                        if worker.state() != WorkerState::Running {
                            note_failure(format!(
                                "the worker stopped while reading the plugin's delay{}",
                                worker
                                    .failure_diagnostic()
                                    .map(|d| format!(": {d:?}"))
                                    .unwrap_or_default()
                            ));
                            thread_failed.store(true, Ordering::Release);
                            if let Some(diagnostic) = worker.failure_diagnostic() {
                                thread_health_failure_count
                                    .store(diagnostic.failure_count, Ordering::Release);
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(|_| PluginRuntimeBridgeError::ThreadStart)?;
        let wake = worker_thread.thread().clone();
        Ok(Arc::new(Self {
            pipeline,
            wake,
            signal,
            running,
            failed,
            health_state,
            health_failure_count,
            failure_reason,
            parameters,
            active,
            requests,
            plugin_latency,
            unchanged_audio,
            silence_unchanged,
            silenced_unchanged,
            worker: Some(worker_thread),
            midi,
            quantum_frames: frames,
            instance_index: 0,
            worker_id: next_worker_id(),
            vst2,
            owner: None,
        }))
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Why the worker stopped, if it has (control plane only).
    pub fn failure_reason(&self) -> Option<String> {
        self.failure_reason
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }

    /// Control-plane change; the queue owner reads it between complete frames.
    pub fn set_processing_active(&self, active: bool) {
        self.active[self.instance_index].store(active, Ordering::Release);
    }

    /// True when this plugin has returned clearly audible input unchanged
    /// since it started. A licensed effect at neutral settings can do that,
    /// but so does an unlicensed or unactivated plugin that bypasses itself
    /// without reporting an error, so the UI only suggests checking.
    pub fn passes_audio_unchanged(&self) -> bool {
        self.unchanged_audio.load(Ordering::Acquire)
    }

    /// Protected-path policy (control plane), for this member: when set, the
    /// unchanged verdict silences the plugin (a shared chain as a whole)
    /// until a deliberate resume. Lifting it on the last member that asked
    /// for it (the user allowed pass-through) also lifts a latched silence.
    pub fn set_silence_if_unchanged(&self, silence: bool) {
        if let Some(flag) = self.silence_unchanged.get(self.instance_index) {
            flag.store(silence, Ordering::Release);
        }
        if !self
            .silence_unchanged
            .iter()
            .any(|flag| flag.load(Ordering::Acquire))
        {
            self.silenced_unchanged.store(false, Ordering::Release);
        }
    }

    /// True while this plugin's output is silenced because it passed
    /// protected audio through unchanged.
    pub fn silenced_for_unchanged_audio(&self) -> bool {
        self.silenced_unchanged.load(Ordering::Acquire)
    }

    /// Deliberate recovery (Retry). Lets audio through again only when the
    /// plugin has changed loud audio since it was silenced, so a plugin that
    /// is still unlicensed never sends the dry voice on. Returns whether the
    /// plugin now plays.
    pub fn resume_after_unchanged(&self) -> bool {
        if !self.silenced_unchanged.load(Ordering::Acquire) {
            return true;
        }
        if self.unchanged_audio.load(Ordering::Acquire) {
            return false;
        }
        self.silenced_unchanged.store(false, Ordering::Release);
        true
    }

    /// The delay the plugin itself reports, in samples, without the
    /// pipeline quanta the engine-facing `latency_samples` adds.
    pub fn reported_latency_samples(&self) -> u32 {
        self.plugin_latency
            .get(self.instance_index)
            .map_or(0, |samples| samples.load(Ordering::Acquire))
    }

    /// Bounded callback counters; output misses include startup warm-up.
    pub fn continuity_counts(&self) -> (u32, u32) {
        let (output_misses, input_drops, _) = self.pipeline.counts();
        (output_misses, input_drops)
    }

    /// Calls with a result due and the ones that played silence for want of
    /// it, and the worker's mean time per quantum: what decides whether a
    /// route needs a deeper pipeline (see [`PipelineHealth`]).
    pub fn pipeline_health(&self) -> PipelineHealth {
        self.pipeline.health()
    }

    /// Results that came back after their turn and were dropped unplayed
    /// (the audio they would have carried was already silence).
    pub fn late_results(&self) -> u32 {
        self.pipeline.counts().2
    }

    /// Quanta between a quantum entering this stage and leaving it: constant
    /// once the route runs (see [`PipelineDepth`]).
    pub fn pipeline_depth_quanta(&self) -> u32 {
        self.pipeline.depth()
    }

    /// Control-plane identity of the shared queue/process, without IPC.
    pub fn shares_worker_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.running, &other.running)
    }

    fn request<T>(
        &self,
        make: impl FnOnce(std::sync::mpsc::Sender<Result<T, String>>) -> BridgeRequest,
    ) -> Result<T, String> {
        let (reply, receiver) = std::sync::mpsc::channel();
        let mut requests = self
            .requests
            .lock()
            .map_err(|_| "plugin runtime is unavailable".to_string())?;
        if requests.len() >= 32 || self.failed() {
            return Err("plugin runtime is unavailable or busy".into());
        }
        requests.push_back((self.instance_index, make(reply)));
        drop(requests);
        receiver
            .recv_timeout(BRIDGE_REQUEST_TIMEOUT)
            .map_err(|_| "plugin runtime did not respond".to_string())?
    }

    /// Capture the processing instance's opaque state (control thread).
    pub fn save_state(&self) -> Result<PluginStateAsset, String> {
        self.request(BridgeRequest::SaveState)
    }

    /// Open the plugin's own editor inside an authorized parent window.
    pub fn open_editor(&self, authorization: EditorParentAuthorization) -> Result<(), String> {
        self.request(|reply| BridgeRequest::OpenEditor(authorization, reply))
    }

    /// Close the editor; the worker applies its edits to the processing instance.
    pub fn close_editor(&self) -> Result<(), String> {
        self.request(BridgeRequest::CloseEditor)
    }

    /// Bounded VST2 programs of the playing instance (control thread).
    pub fn programs(&self) -> Result<PluginProgramList, String> {
        self.request(BridgeRequest::Programs)
    }

    /// Select one VST2 program by its bounded index.
    pub fn select_program(&self, index: u32) -> Result<(), String> {
        if index as usize >= MAX_PROGRAMS {
            return Err("program index out of range".into());
        }
        self.request(|reply| BridgeRequest::SelectProgram(index, reply))
    }

    /// Apply a bounded VST2 `.fxp`/`.fxb` file body to the playing instance.
    pub fn apply_preset(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() || bytes.len() > vst2_preset::MAX_VST2_PRESET_BYTES {
            return Err("invalid preset size".into());
        }
        self.request(|reply| BridgeRequest::ApplyPreset(bytes.to_vec(), reply))
    }

    /// The isolated worker's last-observed supervisor state. Published by the
    /// runtime thread after every processed quantum; a caller never blocks or
    /// crosses into plugin IPC to read it.
    pub fn health_state(&self) -> WorkerState {
        decode_worker_state(self.health_state.load(Ordering::Acquire))
    }

    /// The isolated worker's cumulative bounded-window failure count, from
    /// the same supervisor ledger that drives quarantine.
    pub fn health_failure_count(&self) -> u32 {
        self.health_failure_count.load(Ordering::Acquire)
    }

    pub fn queued_input(&self) -> usize {
        self.pipeline.queued_input()
    }

    pub fn queued_output(&self) -> usize {
        self.pipeline.queued_output()
    }

    /// Replace the bounded control-plane parameter template. This is never
    /// called from the realtime callback; the worker thread clones it before
    /// each supervised exchange.
    pub fn set_parameters(
        &self,
        parameters: Vec<ParameterEvent>,
    ) -> Result<(), PluginRuntimeBridgeError> {
        if parameters.len() > MAX_PARAMETER_EVENTS
            || parameters.iter().any(|event| {
                !event.normalized_value.is_finite()
                    || !(0.0..=1.0).contains(&event.normalized_value)
                    || event.sample_offset >= self.quantum_frames
            })
        {
            return Err(PluginRuntimeBridgeError::InvalidParameters);
        }
        self.parameters
            .lock()
            .map_err(|_| PluginRuntimeBridgeError::InvalidParameters)?[self.instance_index] =
            parameters;
        Ok(())
    }
}

impl audiorouter_engine::RealtimePluginProcessor for PluginRuntimeBridge {
    /// The delay of this stage: the pipeline's constant depth in quanta (the
    /// audio leaving it is that many quanta older than the audio entering
    /// it), plus the delay the plugin reports for itself. It is what the
    /// stage really delays by, from the first call on, and it does not move
    /// after a late answer (see [`PipelineDepth`]).
    fn latency_samples(&self) -> u32 {
        let own = self
            .plugin_latency
            .get(self.instance_index)
            .map_or(0, |samples| samples.load(Ordering::Acquire));
        if self.instance_index != 0 {
            return own;
        }
        self.alignment_pipeline_samples().saturating_add(own)
    }

    /// What the route is lined up by. The same figure as `latency_samples`,
    /// because the depth no longer drifts: a fixed depth from the start, or a
    /// learned one that is frozen after the first [`LEARN_CALLS`] calls.
    fn alignment_latency_samples(&self) -> u32 {
        self.latency_samples()
    }

    /// A plugin that is off or bypassed still runs in the graph, passing the
    /// audio dry through the same queue: the first instance of a run is
    /// `depth` quanta late, the plugin's own latency is not added, later
    /// instances add nothing.
    fn alignment_pipeline_samples(&self) -> u32 {
        if self.instance_index != 0 {
            return 0;
        }
        self.pipeline
            .depth()
            .saturating_mul(u32::try_from(self.quantum_frames).unwrap_or(u32::MAX))
    }

    fn process(&self, block: &mut audiorouter_engine::AudioBlock) {
        if self.failed.load(Ordering::Acquire) {
            block.clear();
            return;
        }
        // The first graph stage performs the whole chain's handoff. Later
        // members retain their node health/control identity with no new queue.
        if self.instance_index != 0 {
            return;
        }
        // Plays the result due now (silence when it is not back) and hands
        // this input over; never waits. Waking the runtime thread is an
        // unpark: no lock, no allocation, no wait (and no OS call at all
        // when the thread is not parked).
        if self.pipeline.exchange(block) && wake_wanted(self.pipeline.fixed_depth()) {
            self.wake.unpark();
            self.signal.set();
        }
        if self.failed.load(Ordering::Acquire) {
            block.clear();
        }
    }

    /// A stream boundary: nothing handed to the worker before it is played
    /// after it (the next `depth` quanta are silent).
    fn reset(&self) -> bool {
        if self.failed() {
            return false;
        }
        self.pipeline.invalidate();
        true
    }

    fn health(&self) -> audiorouter_engine::PluginWorkerHealth {
        let state = match self.health_state() {
            WorkerState::Stopped => audiorouter_engine::PluginWorkerState::Stopped,
            WorkerState::Running => audiorouter_engine::PluginWorkerState::Running,
            WorkerState::Failed => audiorouter_engine::PluginWorkerState::Failed,
            WorkerState::Quarantined => audiorouter_engine::PluginWorkerState::Quarantined,
        };
        audiorouter_engine::PluginWorkerHealth {
            state,
            failure_count: self.health_failure_count(),
            worker_id: self.worker_id,
        }
    }
}

impl Drop for PluginRuntimeBridge {
    fn drop(&mut self) {
        if self.owner.is_some() {
            return;
        }
        self.running.store(false, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl WorkerProcess {
    fn exchange_chain_frame(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<Vec<ParameterEvent>>,
        active: Vec<bool>,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        if frame.channels != self.channels {
            return Err(WorkerProcessError::Protocol(
                "chain channel mismatch".into(),
            ));
        }
        self.write(&WorkerMessage::ProcessChain {
            frame: frame.clone(),
            parameters,
            active,
        })
        .map_err(WorkerProcessError::Message)?;
        match self.read().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Processed { frame: processed }
                if processed_frame_matches(&frame, &processed) =>
            {
                Ok(processed)
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected chain response".into(),
            )),
        }
    }

    pub fn spawn(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_with_sample_rate(
            executable,
            plugin_sha256,
            channels,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
        )
    }

    pub fn spawn_with_sample_rate(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            None,
            None,
            None,
            None,
        )
    }

    #[cfg(windows)]
    pub fn spawn_for_plugin(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_for_plugin_with_sample_rate(
            executable,
            plugin_path,
            plugin_sha256,
            channels,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
        )
    }

    #[cfg(windows)]
    pub fn spawn_for_plugin_with_sample_rate(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            None,
            None,
            Some(plugin_path.as_ref()),
            None,
        )
    }

    #[cfg(not(windows))]
    pub fn spawn_for_plugin(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: u16,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST2 loading requires Windows".into(),
        ))
    }

    #[cfg(not(windows))]
    pub fn spawn_for_plugin_with_sample_rate(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: u16,
        _: u32,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST2 loading requires Windows".into(),
        ))
    }

    #[cfg(feature = "test-fixtures")]
    pub fn spawn_fixture(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        mode: &str,
    ) -> Result<Self, WorkerProcessError> {
        if !matches!(
            mode,
            "crash"
                | "hang"
                | "invalid-output"
                | "descriptors"
                | "latency"
                | "latency-steps"
                | "slow-load"
                | "state-refused"
        ) && !is_fixture_cost_mode(mode)
        {
            return Err(WorkerProcessError::Protocol(
                "invalid worker fixture mode".into(),
            ));
        }
        Self::spawn_inner(
            executable,
            plugin_sha256,
            channels,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            None,
            Some(mode),
            None,
            None,
        )
    }

    /// Spawn the separately negotiated multi-bus worker. The executable is
    /// responsible for loading the selected native effect; this client
    /// validates only the process and exact bus-layout handshake.
    pub fn spawn_multi_bus(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        layout: &WorkerAudioBusLayout,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner(
            executable,
            plugin_sha256,
            layout.input_buses().first().copied().unwrap_or(0),
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            None,
            None,
            None,
            Some(layout),
        )
    }

    /// Spawn the separately negotiated multi-bus worker with an explicit
    /// native plugin path. Generic echo workers intentionally use the sibling
    /// constructor without a plugin path.
    #[cfg(windows)]
    pub fn spawn_multi_bus_for_plugin(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        layout: &WorkerAudioBusLayout,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_multi_bus_for_plugin_with_sample_rate(
            executable,
            plugin_path,
            plugin_sha256,
            layout,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
        )
    }

    /// Spawn the native multi-bus worker with an explicit bounded sample
    /// rate. The rate is passed to the worker before its first process call.
    #[cfg(windows)]
    pub fn spawn_multi_bus_for_plugin_with_sample_rate(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        layout: &WorkerAudioBusLayout,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner(
            executable,
            plugin_sha256,
            layout.input_buses().first().copied().unwrap_or(0),
            sample_rate_hz,
            None,
            None,
            Some(plugin_path.as_ref()),
            Some(layout),
        )
    }

    /// Spawn a controlled multi-bus fixture mode. The only supported mode is
    /// the deliberate `hang`, used to verify bounded missing-result handling.
    #[cfg(feature = "test-fixtures")]
    pub fn spawn_multi_bus_fixture_mode(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        layout: &WorkerAudioBusLayout,
        mode: Option<&str>,
    ) -> Result<Self, WorkerProcessError> {
        if let Some(mode) = mode {
            if !matches!(mode, "hang" | "echo-parameters" | "stale-identity")
                && !is_fixture_cost_mode(mode)
            {
                return Err(WorkerProcessError::Protocol(
                    "invalid multi-bus worker fixture mode".into(),
                ));
            }
        }
        Self::spawn_inner(
            executable,
            plugin_sha256,
            layout.input_buses().first().copied().unwrap_or(0),
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
            None,
            mode,
            None,
            Some(layout),
        )
    }

    #[cfg(feature = "test-fixtures")]
    pub fn spawn_multi_bus_fixture(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        layout: &WorkerAudioBusLayout,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_multi_bus_fixture_mode(executable, plugin_sha256, layout, None)
    }

    pub fn spawn_shared(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        transport: SharedAudioTransport,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_shared_with_sample_rate(
            executable,
            plugin_sha256,
            channels,
            transport,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
        )
    }

    pub fn spawn_shared_with_sample_rate(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        transport: SharedAudioTransport,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            Some(transport),
            None,
            None,
            None,
        )
    }

    #[cfg(windows)]
    pub fn spawn_shared_for_plugin(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        transport: SharedAudioTransport,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_shared_for_plugin_with_sample_rate(
            executable,
            plugin_path,
            plugin_sha256,
            channels,
            transport,
            DEFAULT_WORKER_SAMPLE_RATE_HZ,
        )
    }

    #[cfg(windows)]
    pub fn spawn_shared_for_plugin_with_sample_rate(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        transport: SharedAudioTransport,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            Some(transport),
            None,
            Some(plugin_path.as_ref()),
            None,
        )
    }

    #[cfg(not(windows))]
    pub fn spawn_shared_for_plugin(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: u16,
        _: SharedAudioTransport,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST2 loading requires Windows".into(),
        ))
    }

    #[cfg(not(windows))]
    pub fn spawn_shared_for_plugin_with_sample_rate(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: u16,
        _: SharedAudioTransport,
        _: u32,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST2 loading requires Windows".into(),
        ))
    }

    #[cfg(not(windows))]
    pub fn spawn_multi_bus_for_plugin_with_sample_rate(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: &WorkerAudioBusLayout,
        _: u32,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST2 loading requires Windows".into(),
        ))
    }

    // The arguments are deliberately kept explicit because each optional
    // launch capability is independently constrained and forwarded to the
    // worker; this private constructor is not part of the public API.
    #[allow(clippy::too_many_arguments)]
    fn spawn_inner(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        sample_rate_hz: u32,
        shared: Option<SharedAudioTransport>,
        fixture_mode: Option<&str>,
        plugin_path: Option<&Path>,
        bus_layout: Option<&WorkerAudioBusLayout>,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner_with_class(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            shared,
            fixture_mode,
            plugin_path,
            bus_layout,
            None,
            false,
        )
    }

    /// Spawn a worker that hosts a VST2 *instrument*: it is played with
    /// `send_midi` and needs no audio input. The graph block handed to
    /// `process` is ignored and replaced by the instrument's output.
    #[cfg(windows)]
    pub fn spawn_vst2_instrument(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner_with_class(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            None,
            None,
            Some(plugin_path.as_ref()),
            None,
            None,
            true,
        )
    }

    /// Spawn the native VST3 worker for an *instrument* (see
    /// `spawn_vst2_instrument`). `class_id` is the 32-digit class to load, or
    /// the first instrument class of the module when `None`.
    #[cfg(windows)]
    pub fn spawn_vst3_instrument(
        executable: impl AsRef<Path>,
        plugin_path: impl AsRef<Path>,
        plugin_sha256: &str,
        class_id: Option<&str>,
        channels: u16,
        sample_rate_hz: u32,
    ) -> Result<Self, WorkerProcessError> {
        Self::spawn_inner_with_class(
            executable,
            plugin_sha256,
            channels,
            sample_rate_hz,
            None,
            None,
            Some(plugin_path.as_ref()),
            None,
            class_id,
            true,
        )
    }

    #[cfg(not(windows))]
    pub fn spawn_vst2_instrument(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: u16,
        _: u32,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST2 loading requires Windows".into(),
        ))
    }

    #[cfg(not(windows))]
    pub fn spawn_vst3_instrument(
        _: impl AsRef<Path>,
        _: impl AsRef<Path>,
        _: &str,
        _: Option<&str>,
        _: u16,
        _: u32,
    ) -> Result<Self, WorkerProcessError> {
        Err(WorkerProcessError::Protocol(
            "VST3 loading requires Windows".into(),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_inner_with_class(
        executable: impl AsRef<Path>,
        plugin_sha256: &str,
        channels: u16,
        sample_rate_hz: u32,
        mut shared: Option<SharedAudioTransport>,
        fixture_mode: Option<&str>,
        plugin_path: Option<&Path>,
        bus_layout: Option<&WorkerAudioBusLayout>,
        class_id: Option<&str>,
        instrument: bool,
    ) -> Result<Self, WorkerProcessError> {
        let executable =
            validate_worker_executable(executable.as_ref()).map_err(WorkerProcessError::Spawn)?;
        if !is_sha256(plugin_sha256) {
            return Err(WorkerProcessError::Protocol("invalid plugin hash".into()));
        }
        if !matches!(channels, 1 | 2) {
            return Err(WorkerProcessError::Protocol("invalid channel count".into()));
        }
        if !(MIN_WORKER_SAMPLE_RATE_HZ..=MAX_WORKER_SAMPLE_RATE_HZ).contains(&sample_rate_hz) {
            return Err(WorkerProcessError::Protocol("invalid sample rate".into()));
        }
        let mut command = plugin_worker_command(&executable);
        command.args([
            "--plugin-sha256",
            plugin_sha256,
            "--channels",
            &channels.to_string(),
            "--sample-rate",
            &sample_rate_hz.to_string(),
        ]);
        if let Some(plugin_path) = plugin_path {
            command.args([
                "--plugin-path",
                &loadable_plugin_path(plugin_path).to_string_lossy(),
            ]);
        }
        if instrument {
            command.arg("--instrument");
        }
        if let Some(class_id) = class_id {
            if !matches!(class_id.len(), 8 | 32)
                || !class_id.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(WorkerProcessError::Protocol(
                    "plugin class ID must have 8 (VST2) or 32 (VST3) hexadecimal characters".into(),
                ));
            }
            let flag = if class_id.len() == 8 {
                "--vst2-shell-id"
            } else {
                "--class-id"
            };
            command.args([flag, class_id]);
        }
        let input_buses = bus_layout.map(|layout| {
            layout
                .input_buses()
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",")
        });
        let output_buses = bus_layout.map(|layout| {
            layout
                .output_buses()
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",")
        });
        if let (Some(input_buses), Some(output_buses)) =
            (input_buses.as_deref(), output_buses.as_deref())
        {
            command.args(["--input-buses", input_buses, "--output-buses", output_buses]);
        }
        if let Some(mode) = fixture_mode {
            command.args(["--fixture-mode", mode]);
        }
        if let Some(transport) = shared.as_ref() {
            command.args([
                "--input-path",
                &transport.input_path().to_string_lossy(),
                "--output-path",
                &transport.output_path().to_string_lossy(),
            ]);
        }
        let mut process = Self::start(command, channels, shared.take(), bus_layout, None)?;
        let hello = process
            .read_control()
            .map_err(WorkerProcessError::Message)?;
        match (process.bus_layout.as_ref(), hello) {
            (
                Some(expected),
                WorkerMessage::HelloBuses {
                    protocol_version,
                    plugin_sha256: actual,
                    layout,
                },
            ) if protocol_version == WORKER_PROTOCOL_VERSION
                && actual == plugin_sha256
                && layout == *expected => {}
            (
                None,
                WorkerMessage::Hello {
                    protocol_version,
                    plugin_sha256: actual,
                    channels: actual_channels,
                },
            ) if protocol_version == WORKER_PROTOCOL_VERSION
                && actual == plugin_sha256
                && actual_channels == channels => {}
            _ => {
                return Err(WorkerProcessError::Protocol(
                    "worker identity negotiation failed".into(),
                ))
            }
        }
        process
            .write(&WorkerMessage::Ready)
            .map_err(WorkerProcessError::Message)?;
        Ok(process)
    }

    fn start(
        mut command: Command,
        channels: u16,
        shared: Option<SharedAudioTransport>,
        bus_layout: Option<&WorkerAudioBusLayout>,
        frame_limit: Option<usize>,
    ) -> Result<Self, WorkerProcessError> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| WorkerProcessError::Spawn(error.to_string()))?;
        let sandbox = match WorkerSandbox::attach(&child) {
            Ok(sandbox) => sandbox,
            Err(error) => {
                terminate_child(&mut child);
                return Err(WorkerProcessError::Spawn(error));
            }
        };
        let stdin = match child.stdin.take() {
            Some(stdin) => stdin,
            None => {
                terminate_child(&mut child);
                return Err(WorkerProcessError::Exited);
            }
        };
        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                terminate_child(&mut child);
                return Err(WorkerProcessError::Exited);
            }
        };
        let diagnostic = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let diagnostic_target = Arc::clone(&diagnostic);
            std::thread::spawn(move || {
                let mut bounded = stderr.take(MAX_WORKER_DIAGNOSTIC_BYTES as u64);
                let mut bytes = Vec::new();
                let _ = bounded.read_to_end(&mut bytes);
                if bytes.is_empty() {
                    return;
                }
                let value = String::from_utf8_lossy(&bytes).trim().to_owned();
                if let Ok(mut target) = diagnostic_target.lock() {
                    *target = value;
                }
            });
        }
        let (reader_sender, reader) = mpsc::sync_channel(4);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut scratch = Vec::new();
            loop {
                let result = read_worker_message_bounded(
                    &mut reader,
                    &mut scratch,
                    frame_limit.unwrap_or(MAX_WORKER_MESSAGE_BYTES),
                );
                let finished = result.is_err();
                if reader_sender.send(result).is_err() || finished {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            sandbox,
            writer: BufWriter::new(stdin),
            reader,
            channels,
            shared,
            bus_layout: bus_layout.cloned(),
            diagnostic,
            chain_members: 0,
        })
    }

    pub fn process_shared(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<ParameterEvent>,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        if frame.channels != self.channels {
            return Err(WorkerProcessError::Protocol(
                "frame channel count mismatch".into(),
            ));
        }
        {
            let transport = self.shared.as_mut().ok_or_else(|| {
                WorkerProcessError::Protocol("shared transport was not configured".into())
            })?;
            transport.write_input(&frame).map_err(|error| {
                WorkerProcessError::Protocol(format!("input write failed: {error:?}"))
            })?;
        }
        self.write(&WorkerMessage::ProcessShared {
            sequence: frame.sequence,
            deadline_tick: frame.deadline_tick,
            channels: frame.channels,
            frames: frame.frame_count() as u32,
            parameters,
        })
        .map_err(WorkerProcessError::Message)?;
        let response = self.read().map_err(WorkerProcessError::Message)?;
        match response {
            WorkerMessage::ProcessedShared {
                sequence,
                deadline_tick,
                channels,
                frames,
            } if sequence == frame.sequence
                && deadline_tick == frame.deadline_tick
                && channels == frame.channels
                && frames == frame.frame_count() as u32 =>
            {
                self.shared
                    .as_ref()
                    .expect("shared transport was checked before sending")
                    .read_output()
                    .map_err(|error| {
                        WorkerProcessError::Protocol(format!("output read failed: {error:?}"))
                    })
            }
            WorkerMessage::Failure { code } if code.contains("StateUnsupported") => {
                Err(WorkerProcessError::UnsupportedFeature(code))
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected shared process response".into(),
            )),
        }
    }

    pub fn restore_state(&mut self, asset: PluginStateAsset) -> Result<(), WorkerProcessError> {
        self.write(&WorkerMessage::StateRestore {
            asset: asset.clone(),
        })
        .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::State { asset: actual } if actual == asset => Ok(()),
            WorkerMessage::Failure { code } if code.contains("StateUnsupported") => {
                Err(WorkerProcessError::UnsupportedFeature(code))
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected state restore response".into(),
            )),
        }
    }

    pub fn describe_buses(
        &mut self,
    ) -> Result<bus_discovery::DiscoveredAudioBuses, WorkerProcessError> {
        self.write(&WorkerMessage::DescribeBuses)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Buses(buses) => Ok(buses),
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected bus description response".into(),
            )),
        }
    }

    fn describe_shell(&mut self) -> Result<Vec<ShellPluginDescriptor>, WorkerProcessError> {
        self.write(&WorkerMessage::DescribeShell)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::ShellPlugins(plugins) => Ok(plugins),
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected shell inventory response".into(),
            )),
        }
    }

    pub fn describe_parameters(&mut self) -> Result<Vec<ParameterDescriptor>, WorkerProcessError> {
        self.write(&WorkerMessage::DescribeParameters)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Parameters { descriptors } => Ok(descriptors),
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected parameter description response".into(),
            )),
        }
    }

    pub fn programs(&mut self) -> Result<PluginProgramList, WorkerProcessError> {
        self.write(&WorkerMessage::DescribePrograms)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Programs { programs, units } => {
                Ok(PluginProgramList { programs, units })
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected program description response".into(),
            )),
        }
    }

    pub fn select_program(&mut self, index: u32) -> Result<(), WorkerProcessError> {
        if index as usize >= MAX_PROGRAMS {
            return Err(WorkerProcessError::Protocol(
                "program index out of range".into(),
            ));
        }
        self.write(&WorkerMessage::SelectProgram { index })
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::ProgramSelected { index: selected } if selected == index => Ok(()),
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected program selection response".into(),
            )),
        }
    }

    pub fn apply_preset(&mut self, bytes: &[u8]) -> Result<(), WorkerProcessError> {
        if bytes.is_empty() || bytes.len() > vst2_preset::MAX_VST2_PRESET_BYTES {
            return Err(WorkerProcessError::Protocol("invalid preset size".into()));
        }
        self.write(&WorkerMessage::ApplyPreset {
            bytes: bytes.to_vec(),
        })
        .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::PresetApplied => Ok(()),
            // Refused and rolled back by the worker, which keeps running.
            WorkerMessage::Failure { code } if code.starts_with("presetRejected") => {
                Err(WorkerProcessError::UnsupportedFeature(code))
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected preset application response".into(),
            )),
        }
    }

    pub fn describe_editor(&mut self) -> Result<EditorDescriptor, WorkerProcessError> {
        self.write(&WorkerMessage::DescribeEditor)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Editor(descriptor) => Ok(descriptor),
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected editor description response".into(),
            )),
        }
    }

    pub fn open_editor(
        &mut self,
        authorization: &EditorParentAuthorization,
    ) -> Result<(), WorkerProcessError> {
        self.sandbox
            .set_active_process_limit(WORKER_EDITOR_MAX_ACTIVE_PROCESSES)
            .map_err(WorkerProcessError::Spawn)?;
        let opened = self.request_editor_open(authorization);
        if opened.is_err() {
            let _ = self
                .sandbox
                .set_active_process_limit(WORKER_MAX_ACTIVE_PROCESSES);
        }
        opened
    }

    fn request_editor_open(
        &mut self,
        authorization: &EditorParentAuthorization,
    ) -> Result<(), WorkerProcessError> {
        self.write(&WorkerMessage::EditorOpen {
            parent_window: authorization.parent_window,
            parent_process_id: authorization.owner_process_id,
            authorization_token: authorization.token.clone(),
        })
        .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::EditorOpened {
                parent_window: actual,
            } if actual == authorization.parent_window => Ok(()),
            WorkerMessage::Failure { code } if code == "editorUnavailable" => {
                Err(WorkerProcessError::UnsupportedFeature(code))
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected editor open response".into(),
            )),
        }
    }

    pub fn close_editor(&mut self) -> Result<(), WorkerProcessError> {
        // Back to one process whatever the answer; helpers already running
        // keep going until the editor lets them go or the job closes.
        let _ = self
            .sandbox
            .set_active_process_limit(WORKER_MAX_ACTIVE_PROCESSES);
        self.write(&WorkerMessage::EditorClose)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::EditorClosed => Ok(()),
            WorkerMessage::Failure { code } if code == "editorUnavailable" => {
                Err(WorkerProcessError::UnsupportedFeature(code))
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected editor close response".into(),
            )),
        }
    }

    pub fn restore_state_for_version(
        &mut self,
        asset: PluginStateAsset,
        expected_version: u32,
    ) -> Result<(), WorkerProcessError> {
        asset
            .verify_for_restore(expected_version)
            .map_err(WorkerProcessError::State)?;
        self.restore_state(asset)
    }

    pub fn save_state(&mut self) -> Result<PluginStateAsset, WorkerProcessError> {
        self.write(&WorkerMessage::StateSave)
            .map_err(WorkerProcessError::Message)?;
        match self.read_control().map_err(WorkerProcessError::Message)? {
            WorkerMessage::State { asset } => Ok(asset),
            // A completed state request can be refused without invalidating
            // the processing instance. Framing, timeout and pipe errors still fault it.
            WorkerMessage::Failure { code } => Err(WorkerProcessError::UnsupportedFeature(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected state save response".into(),
            )),
        }
    }

    pub fn process(
        &mut self,
        frame: WorkerFrame,
        parameters: Vec<ParameterEvent>,
    ) -> Result<WorkerFrame, WorkerProcessError> {
        if frame.channels != self.channels {
            return Err(WorkerProcessError::Protocol(
                "frame channel count mismatch".into(),
            ));
        }
        self.write(&WorkerMessage::Process {
            frame: frame.clone(),
            parameters,
        })
        .map_err(WorkerProcessError::Message)?;
        match self.read().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Processed { frame: processed }
                if processed_frame_matches(&frame, &processed) =>
            {
                Ok(processed)
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected process response".into(),
            )),
        }
    }

    /// Exchange one complete multi-bus quantum with the fixture worker. The
    /// caller owns the frame set and receives validated output frames; a
    /// single-stream worker cannot enter this method accidentally.
    pub fn process_buses(
        &mut self,
        frames: WorkerAudioBusFrames,
        parameters: Vec<ParameterEvent>,
    ) -> Result<WorkerAudioBusFrames, WorkerProcessError> {
        let layout = self.bus_layout.clone().ok_or_else(|| {
            WorkerProcessError::Protocol("multi-bus transport was not configured".into())
        })?;
        let deadline_tick = frames.deadline_tick();
        let submitted_sequence = frames.sequence();
        let submitted_frames = frames.frame_count();
        let inputs = layout
            .input_frames(frames.frames().to_vec())
            .map_err(|error| {
                WorkerProcessError::Protocol(format!("input buses rejected: {error:?}"))
            })?;
        self.write(&WorkerMessage::ProcessBuses {
            layout: layout.clone(),
            frames: inputs.frames().to_vec(),
            parameters,
        })
        .map_err(WorkerProcessError::Message)?;
        match self
            .read_until_deadline(deadline_tick)
            .map_err(WorkerProcessError::Message)?
        {
            WorkerMessage::ProcessedBuses {
                layout: actual_layout,
                frames,
            } if actual_layout == layout => {
                let result = layout.output_frames(frames).map_err(|error| {
                    WorkerProcessError::Protocol(format!("output buses rejected: {error:?}"))
                })?;
                if result.sequence() != submitted_sequence
                    || result.deadline_tick() != deadline_tick
                    || result.frame_count() != submitted_frames
                {
                    return Err(WorkerProcessError::Protocol(
                        "multi-bus result identity did not match the submitted quantum".into(),
                    ));
                }
                Ok(result)
            }
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected multi-bus process response".into(),
            )),
        }
    }

    pub fn report_latency(
        &mut self,
        latency: WorkerLatency,
    ) -> Result<WorkerLatency, WorkerProcessError> {
        self.write(&WorkerMessage::Latency(latency))
            .map_err(WorkerProcessError::Message)?;
        match self.read().map_err(WorkerProcessError::Message)? {
            WorkerMessage::Latency(actual) => Ok(actual),
            WorkerMessage::Failure { code } => Err(WorkerProcessError::Protocol(code)),
            _ => Err(WorkerProcessError::Protocol(
                "unexpected latency response".into(),
            )),
        }
    }

    pub fn shutdown(self) -> Result<ExitStatus, WorkerProcessError> {
        self.shutdown_with_timeout(Duration::from_secs(5))
    }

    pub fn shutdown_with_timeout(
        mut self,
        timeout: Duration,
    ) -> Result<ExitStatus, WorkerProcessError> {
        if let Some(status) = self
            .child
            .try_wait()
            .map_err(|error| WorkerProcessError::Spawn(error.to_string()))?
        {
            return Ok(status);
        }
        self.write(&WorkerMessage::Shutdown)
            .map_err(WorkerProcessError::Message)?;
        self.wait_for_exit(timeout)
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> Result<ExitStatus, WorkerProcessError> {
        let started = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) if started.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Ok(None) => {
                    self.child
                        .kill()
                        .map_err(|error| WorkerProcessError::Spawn(error.to_string()))?;
                    let _ = self.child.wait();
                    return Err(WorkerProcessError::Timeout);
                }
                Err(error) => return Err(WorkerProcessError::Spawn(error.to_string())),
            }
        }
    }

    fn read_control(&mut self) -> Result<WorkerMessage, WorkerMessageError> {
        receive_worker_message(&self.reader, WORKER_CONTROL_TIMEOUT)
            .map_err(|error| self.with_diagnostic(error))
    }

    fn read(&mut self) -> Result<WorkerMessage, WorkerMessageError> {
        receive_worker_message(&self.reader, WORKER_RESPONSE_TIMEOUT)
            .map_err(|error| self.with_diagnostic(error))
    }

    fn read_until_deadline(
        &mut self,
        deadline_tick: u64,
    ) -> Result<WorkerMessage, WorkerMessageError> {
        let now_tick = worker_clock_tick();
        if deadline_tick <= now_tick {
            return Err(WorkerMessageError::Io(
                "worker response deadline expired".into(),
            ));
        }
        let remaining = Duration::from_millis(deadline_tick - now_tick);
        receive_worker_message(&self.reader, remaining.min(WORKER_RESPONSE_TIMEOUT))
            .map_err(|error| self.with_diagnostic(error))
    }

    fn with_diagnostic(&mut self, error: WorkerMessageError) -> WorkerMessageError {
        let mut exit_status = self.child.try_wait().ok().flatten();
        if exit_status.is_none() && matches!(error, WorkerMessageError::Io(_)) {
            // A worker can close stdout immediately before Windows publishes
            // its exit status. Poll only this control-plane diagnostic seam;
            // never add a wait to the realtime worker handoff.
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(1));
                exit_status = self.child.try_wait().ok().flatten();
                if exit_status.is_some() {
                    break;
                }
            }
        }
        // The stderr reader publishes the worker's reason (for example "is
        // an instrument") only once the pipe closes, just after the exit.
        let read_diagnostic = |diagnostic: &Mutex<String>| {
            diagnostic
                .try_lock()
                .ok()
                .filter(|value| !value.is_empty())
                .map(|value| value.clone())
        };
        let mut diagnostic = read_diagnostic(&self.diagnostic);
        if diagnostic.is_none() && exit_status.is_some() {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(1));
                diagnostic = read_diagnostic(&self.diagnostic);
                if diagnostic.is_some() {
                    break;
                }
            }
        }
        let exit = exit_status.map(|status| match status.code() {
            Some(code) => format!("native worker exited with code {code}"),
            None => "native worker exited without a code".to_owned(),
        });
        match (error, diagnostic, exit) {
            (WorkerMessageError::Io(message), Some(diagnostic), Some(exit)) => {
                WorkerMessageError::Io(format!(
                    "{message}; {exit}; native worker diagnostic: {diagnostic}"
                ))
            }
            (WorkerMessageError::Io(message), Some(diagnostic), None) => {
                WorkerMessageError::Io(format!("{message}; native worker diagnostic: {diagnostic}"))
            }
            (WorkerMessageError::Io(message), None, Some(exit)) => {
                WorkerMessageError::Io(format!("{message}; {exit}"))
            }
            (other, _, _) => other,
        }
    }

    fn take_shared_transport(&mut self) -> Option<SharedAudioTransport> {
        self.shared.take()
    }
    fn write(&mut self, message: &WorkerMessage) -> Result<(), WorkerMessageError> {
        write_worker_message(&mut self.writer, message)
    }

    /// Hands MIDI events to an instrument worker for the block sent next. A
    /// block without events sends nothing, so effect workers never see MIDI.
    pub fn send_midi(&mut self, events: Vec<MidiEvent>) -> Result<(), WorkerProcessError> {
        if events.is_empty() {
            return Ok(());
        }
        self.write(&WorkerMessage::Midi { events })
            .map_err(WorkerProcessError::Message)
    }
}

fn receive_worker_message(
    reader: &Receiver<Result<WorkerMessage, WorkerMessageError>>,
    timeout: Duration,
) -> Result<WorkerMessage, WorkerMessageError> {
    reader
        .recv_timeout(timeout)
        .map_err(|error| WorkerMessageError::Io(error.to_string()))?
}

fn plugin_worker_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    // Strip backend credentials; system/profile paths are needed for Windows
    // libraries and vendor licensing and are explicitly allowlisted.
    command.env_clear();
    for name in PLUGIN_WORKER_ENVIRONMENT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A windowless shell launching a new console can fail with 0x800700E8.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Ask a disposable worker for a candidate's role. This is for explicit scans
/// only: its first request unlocks third-party code *after* job assignment.
#[cfg(windows)]
pub fn discover_plugin_role(
    executable: &Path,
    identity: &PluginIdentity,
    root: &Path,
    enumerate_shell: bool,
    control: &ScanControl,
) -> Result<PluginRoleDiscovery, WorkerProcessError> {
    if identity.compatibility() == PluginCompatibility::UnsupportedFormat {
        return Err(WorkerProcessError::UnsupportedFeature(
            "this plugin format cannot be scanned".into(),
        ));
    }
    let executable = validate_worker_executable(executable).map_err(WorkerProcessError::Spawn)?;
    identity
        .verify_current_with_control(&[root.to_path_buf()], Some(control), true)
        .map_err(WorkerProcessError::PluginIdentity)?;
    control.check().map_err(|_| WorkerProcessError::Timeout)?;
    let mut command = plugin_worker_command(&executable);
    command
        .arg("--discover-plugin")
        .arg(loadable_plugin_path(&identity.binary_path));
    let mut process = WorkerProcess::start(command, 0, None, None, Some(256 * 1024))?;
    control.check().map_err(|_| WorkerProcessError::Timeout)?;
    process
        .write(&WorkerMessage::DiscoverPlugin { enumerate_shell })
        .map_err(WorkerProcessError::Message)?;
    let response = loop {
        control.check().map_err(|_| WorkerProcessError::Timeout)?;
        match process.reader.recv_timeout(
            control
                .deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(25)),
        ) {
            Ok(result) => {
                break result.map_err(|err| {
                    let diagnostic = process.with_diagnostic(err);
                    // Clean loader errors exit 1. A fault or an unexpected
                    // exit is quarantinable, not evidence of either role.
                    if process
                        .child
                        .try_wait()
                        .ok()
                        .flatten()
                        .and_then(|status| status.code())
                        .is_some_and(|code| code != 1)
                    {
                        WorkerProcessError::Exited
                    } else {
                        WorkerProcessError::Message(diagnostic)
                    }
                })?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(WorkerProcessError::Exited),
        }
    };
    // The worker releases the plugin before replying. Require a clean exit as
    // well, so a dying worker cannot publish its partial verdict.
    let status =
        process.wait_for_exit(control.deadline.saturating_duration_since(Instant::now()))?;
    control.check().map_err(|_| WorkerProcessError::Timeout)?;
    if !status.success() {
        return Err(WorkerProcessError::Exited);
    }
    match (identity.format, response) {
        (
            PluginFormat::Vst3,
            WorkerMessage::DiscoveredPlugin(result @ PluginRoleDiscovery::Vst3 { .. }),
        )
        | (
            PluginFormat::Vst2,
            WorkerMessage::DiscoveredPlugin(
                result @ (PluginRoleDiscovery::Vst2 { .. } | PluginRoleDiscovery::Vst2Shell { .. }),
            ),
        ) => Ok(result),
        _ => Err(WorkerProcessError::Protocol(
            "unexpected plugin discovery response".into(),
        )),
    }
}

fn processed_frame_matches(expected: &WorkerFrame, actual: &WorkerFrame) -> bool {
    actual.sequence == expected.sequence
        && actual.deadline_tick == expected.deadline_tick
        && actual.channels == expected.channels
        && actual.samples.len() == expected.samples.len()
}

/// The path a worker loads a verified plugin from. Canonical Windows paths
/// are verbatim (`\\?\C:\...`); a module loaded through one reports that
/// form as its own file name, and copy-protected plugins (PACE/iLok, used
/// by UADx) then fail their signature check and pass audio through
/// unprocessed. Use the ordinary drive or UNC form whenever it fits within
/// `MAX_PATH`; longer paths keep the verbatim form.
pub fn loadable_plugin_path(path: &Path) -> PathBuf {
    const MAX_ORDINARY_PATH: usize = 259;
    let text = path.to_string_lossy();
    let ordinary = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(drive) = text
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
    {
        drive.to_owned()
    } else {
        return path.to_path_buf();
    };
    if ordinary.len() <= MAX_ORDINARY_PATH {
        PathBuf::from(ordinary)
    } else {
        path.to_path_buf()
    }
}

/// The fixture mode `cost-<n>us` (the worker spends `n` microseconds of CPU on
/// every quantum, at most 5000).
#[cfg(feature = "test-fixtures")]
fn is_fixture_cost_mode(mode: &str) -> bool {
    mode.strip_prefix("cost-")
        .and_then(|rest| rest.strip_suffix("us"))
        .and_then(|micros| micros.parse::<u64>().ok())
        .is_some_and(|micros| micros <= 5_000)
}

fn validate_worker_executable(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("worker executable path must be absolute".into());
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("worker executable metadata failed: {error}"))?;
    if is_reparse_point(&metadata) || !metadata.is_file() {
        return Err("worker executable must be a regular non-reparse file".into());
    }
    if path_has_reparse_ancestor(path) {
        return Err("worker executable path must not have a reparse-point ancestor".into());
    }
    fs::canonicalize(path)
        .map_err(|error| format!("worker executable canonicalization failed: {error}"))
}

fn same_file_identity(left: &Path, right: &Path) -> Result<bool, SharedAudioError> {
    #[cfg(windows)]
    {
        windows_file_identity(left, right)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let left = fs::metadata(left).map_err(|error| SharedAudioError::Io(error.to_string()))?;
        let right = fs::metadata(right).map_err(|error| SharedAudioError::Io(error.to_string()))?;
        Ok(left.dev() == right.dev() && left.ino() == right.ino())
    }
    #[cfg(not(any(windows, unix)))]
    {
        Ok(false)
    }
}

#[cfg(windows)]
#[repr(C)]
struct NativeFileInformation {
    attributes: u32,
    creation_time_low: u32,
    creation_time_high: u32,
    last_access_time_low: u32,
    last_access_time_high: u32,
    last_write_time_low: u32,
    last_write_time_high: u32,
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

#[cfg(windows)]
unsafe extern "system" {
    fn GetFileInformationByHandle(
        handle: *mut std::ffi::c_void,
        information: *mut NativeFileInformation,
    ) -> i32;
}

#[cfg(windows)]
fn windows_file_identity(left: &Path, right: &Path) -> Result<bool, SharedAudioError> {
    use std::os::windows::io::AsRawHandle;

    fn read(path: &Path) -> Result<(u32, u64), SharedAudioError> {
        let file = fs::File::open(path).map_err(|error| SharedAudioError::Io(error.to_string()))?;
        let mut information = NativeFileInformation {
            attributes: 0,
            creation_time_low: 0,
            creation_time_high: 0,
            last_access_time_low: 0,
            last_access_time_high: 0,
            last_write_time_low: 0,
            last_write_time_high: 0,
            volume_serial_number: 0,
            file_size_high: 0,
            file_size_low: 0,
            number_of_links: 0,
            file_index_high: 0,
            file_index_low: 0,
        };
        // SAFETY: `file` is open for the whole call, so its raw handle is valid, and
        // `information` is a live `#[repr(C)]` value laid out as
        // BY_HANDLE_FILE_INFORMATION that Windows fills.
        let succeeded =
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
        if succeeded == 0 {
            return Err(SharedAudioError::Io(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        Ok((
            information.volume_serial_number,
            (u64::from(information.file_index_high) << 32) | u64::from(information.file_index_low),
        ))
    }

    Ok(read(left)? == read(right)?)
}

fn terminate_child(child: &mut Child) {
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        terminate_child(&mut self.child);
    }
}

fn validate_worker_message(message: &WorkerMessage) -> Result<(), WorkerMessageError> {
    match message {
        WorkerMessage::ConfigureChain { plugins } => {
            validate_chain_plugins(plugins)?;
        }
        WorkerMessage::ChainReady { fingerprints } => {
            if !(2..=MAX_PLUGIN_CHAIN_MEMBERS).contains(&fingerprints.len())
                || fingerprints.iter().any(|hash| !is_sha256(hash))
            {
                return Err(WorkerMessageError::InvalidPluginHash);
            }
        }
        WorkerMessage::SelectInstance { index } | WorkerMessage::InstanceSelected { index } => {
            if *index >= MAX_PLUGIN_CHAIN_MEMBERS {
                return Err(WorkerMessageError::InvalidState);
            }
        }
        WorkerMessage::ProcessChain {
            frame,
            parameters,
            active,
        } => {
            WorkerFrame::new(
                frame.sequence,
                frame.deadline_tick,
                frame.channels,
                frame.samples.clone(),
            )
            .map_err(WorkerMessageError::InvalidFrame)?;
            if !(2..=MAX_PLUGIN_CHAIN_MEMBERS).contains(&parameters.len()) {
                return Err(WorkerMessageError::InvalidState);
            }
            if !active.is_empty() && active.len() != parameters.len() {
                return Err(WorkerMessageError::InvalidState);
            }
            for events in parameters {
                validate_parameter_events_for_frame(events, frame.frame_count())?;
            }
        }
        WorkerMessage::Hello {
            protocol_version,
            plugin_sha256,
            channels,
        } => {
            if *protocol_version != WORKER_PROTOCOL_VERSION {
                return Err(WorkerMessageError::InvalidProtocolVersion);
            }
            if !is_sha256(plugin_sha256) {
                return Err(WorkerMessageError::InvalidPluginHash);
            }
            if !matches!(channels, 1 | 2) {
                return Err(WorkerMessageError::InvalidFrame(
                    WorkerFrameError::InvalidChannels,
                ));
            }
        }
        WorkerMessage::HelloBuses {
            protocol_version,
            plugin_sha256,
            layout,
        } => {
            if *protocol_version != WORKER_PROTOCOL_VERSION {
                return Err(WorkerMessageError::InvalidProtocolVersion);
            }
            if !is_sha256(plugin_sha256) {
                return Err(WorkerMessageError::InvalidPluginHash);
            }
            WorkerAudioBusLayout::new(layout.input_buses(), layout.output_buses())
                .map_err(WorkerMessageError::InvalidBusLayout)?;
        }
        WorkerMessage::Process { frame, parameters } => {
            WorkerFrame::new(
                frame.sequence,
                frame.deadline_tick,
                frame.channels,
                frame.samples.clone(),
            )
            .map_err(WorkerMessageError::InvalidFrame)?;
            if parameters.len() > MAX_PARAMETER_EVENTS {
                return Err(WorkerMessageError::InvalidParameter(
                    ParameterEventError::OffsetOutOfRange,
                ));
            }
            validate_parameter_events_for_frame(parameters, frame.frame_count())?;
        }
        WorkerMessage::ProcessBuses {
            layout,
            frames,
            parameters,
        } => {
            let layout = WorkerAudioBusLayout::new(layout.input_buses(), layout.output_buses())
                .map_err(WorkerMessageError::InvalidBusLayout)?;
            let frames = layout
                .input_frames(frames.clone())
                .map_err(WorkerMessageError::InvalidBusFrames)?;
            if parameters.len() > MAX_PARAMETER_EVENTS {
                return Err(WorkerMessageError::InvalidParameter(
                    ParameterEventError::OffsetOutOfRange,
                ));
            }
            validate_parameter_events_for_frame(parameters, frames.frame_count())?;
        }
        WorkerMessage::ProcessShared {
            sequence,
            deadline_tick,
            channels,
            frames,
            parameters,
        } => {
            validate_shared_frame_shape(*sequence, *deadline_tick, *channels, *frames)?;
            validate_parameter_events_for_frame(parameters, *frames as usize)?;
        }
        WorkerMessage::Midi { events } => {
            // Offsets are checked against the block length by the worker when
            // it applies them; here only the protocol-wide bounds.
            validate_midi_events_for_frame(events, MAX_WORKER_FRAMES)?;
        }
        WorkerMessage::Processed { frame } => {
            WorkerFrame::new(
                frame.sequence,
                frame.deadline_tick,
                frame.channels,
                frame.samples.clone(),
            )
            .map_err(WorkerMessageError::InvalidFrame)?;
        }
        WorkerMessage::ProcessedBuses { layout, frames } => {
            let layout = WorkerAudioBusLayout::new(layout.input_buses(), layout.output_buses())
                .map_err(WorkerMessageError::InvalidBusLayout)?;
            layout
                .output_frames(frames.clone())
                .map_err(WorkerMessageError::InvalidBusFrames)?;
        }
        WorkerMessage::ProcessedShared {
            sequence,
            deadline_tick,
            channels,
            frames,
        } => validate_shared_frame_shape(*sequence, *deadline_tick, *channels, *frames)?,
        WorkerMessage::Latency(latency) => {
            WorkerLatency::new(latency.samples, latency.sample_rate_hz)?;
        }
        WorkerMessage::Failure { code }
            if code.is_empty() || code.len() > MAX_WORKER_FAILURE_CODE_BYTES =>
        {
            return Err(WorkerMessageError::InvalidFailureCode);
        }
        WorkerMessage::StateSave => {}
        WorkerMessage::StateRestore { asset } | WorkerMessage::State { asset } => {
            validate_worker_state(asset)?;
        }
        WorkerMessage::Buses(buses) => {
            buses
                .processing_layout()
                .map_err(WorkerMessageError::InvalidBusDiscovery)?;
        }
        WorkerMessage::ShellPlugins(plugins)
        | WorkerMessage::DiscoveredPlugin(PluginRoleDiscovery::Vst2Shell { plugins }) => {
            let mut ids = std::collections::HashSet::new();
            if plugins.len() > 64
                || plugins.iter().any(|plugin| {
                    plugin.id == 0
                        || !ids.insert(plugin.id)
                        || ShellPluginDescriptor::new(plugin.id, &plugin.name).is_err()
                })
            {
                return Err(WorkerMessageError::InvalidProgram);
            }
        }
        WorkerMessage::DiscoveredPlugin(PluginRoleDiscovery::Vst3 { classes }) => {
            let mut ids = std::collections::HashSet::new();
            if classes.is_empty()
                || classes.len() > MAX_VST3_AUDIO_CLASSES
                || classes.iter().any(|class| {
                    class.id.len() != 32
                        || !class.id.bytes().all(|byte| byte.is_ascii_hexdigit())
                        || !ids.insert(class.id.to_ascii_uppercase())
                        || class.name.is_empty()
                        || class.name.chars().count() > 64
                        || class.name.chars().any(char::is_control)
                })
            {
                return Err(WorkerMessageError::InvalidState);
            }
        }
        WorkerMessage::Parameters { descriptors } => {
            validate_parameter_descriptors(descriptors)?;
        }
        WorkerMessage::Programs { programs, units } => {
            if programs.len() > MAX_PROGRAMS {
                return Err(WorkerMessageError::InvalidProgram);
            }
            let mut ids = std::collections::HashSet::new();
            for program in programs {
                if program.name.is_empty()
                    || program.name.chars().count() > ProgramDescriptor::MAX_NAME_CHARS
                    || program.name.chars().any(char::is_control)
                    || !ids.insert(program.id)
                {
                    return Err(WorkerMessageError::InvalidProgram);
                }
            }
            if units.len() > 256 {
                return Err(WorkerMessageError::InvalidProgram);
            }
            let mut unit_ids = std::collections::HashSet::new();
            for unit in units {
                if unit.name.chars().count() > ProgramDescriptor::MAX_NAME_CHARS
                    || unit.name.chars().any(char::is_control)
                    || !unit_ids.insert(unit.id)
                    || unit.program_count as usize > MAX_PROGRAMS
                    || unit.program_list_id.is_some_and(|id| id < 0)
                    || unit.programs.len() > MAX_PROGRAMS
                    || unit.programs.iter().any(|program| {
                        program.name.is_empty()
                            || program.name.chars().count() > ProgramDescriptor::MAX_NAME_CHARS
                            || program.name.chars().any(char::is_control)
                    })
                {
                    return Err(WorkerMessageError::InvalidProgram);
                }
            }
        }
        WorkerMessage::SelectProgram { index } | WorkerMessage::ProgramSelected { index }
            if *index as usize >= MAX_PROGRAMS =>
        {
            return Err(WorkerMessageError::InvalidProgram);
        }
        WorkerMessage::ApplyPreset { bytes }
            if bytes.is_empty() || bytes.len() > vst2_preset::MAX_VST2_PRESET_BYTES =>
        {
            return Err(WorkerMessageError::InvalidProgram);
        }
        WorkerMessage::Editor(descriptor) => {
            EditorDescriptor::new(descriptor.has_editor, descriptor.width, descriptor.height)?;
        }
        WorkerMessage::EditorOpen {
            parent_window,
            parent_process_id,
            authorization_token,
        } if *parent_window == 0
            || usize::try_from(*parent_window).is_err()
            || *parent_process_id == 0
            || authorization_token.is_empty()
            || authorization_token.len() > MAX_WORKER_FAILURE_CODE_BYTES =>
        {
            return Err(WorkerMessageError::InvalidEditor);
        }
        WorkerMessage::EditorOpened { parent_window }
            if *parent_window == 0 || usize::try_from(*parent_window).is_err() =>
        {
            return Err(WorkerMessageError::InvalidEditor);
        }
        _ => {}
    }
    Ok(())
}

fn validate_chain_plugins(plugins: &[WorkerChainPlugin]) -> Result<(), WorkerMessageError> {
    if !(2..=MAX_PLUGIN_CHAIN_MEMBERS).contains(&plugins.len())
        || plugins.iter().any(|plugin| {
            !is_sha256(&plugin.sha256)
                || !plugin.path.is_absolute()
                || plugin.path.as_os_str().len() > 4096
                || plugin.configured_roots.is_empty()
                || plugin.configured_roots.len() > 16
                || plugin
                    .configured_roots
                    .iter()
                    .any(|root| !root.is_absolute() || root.as_os_str().len() > 4096)
        })
    {
        return Err(WorkerMessageError::InvalidState);
    }
    Ok(())
}

fn validate_worker_state(asset: &PluginStateAsset) -> Result<(), WorkerMessageError> {
    if asset.version == 0
        || asset.bytes.is_empty()
        || asset.bytes.len() > MAX_WORKER_STATE_BYTES
        || !is_sha256(&asset.sha256)
    {
        return Err(WorkerMessageError::InvalidState);
    }
    let digest = Sha256::digest(&asset.bytes);
    if asset.sha256
        != digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    {
        return Err(WorkerMessageError::InvalidState);
    }
    Ok(())
}

fn validate_parameter_descriptors(
    descriptors: &[ParameterDescriptor],
) -> Result<(), WorkerMessageError> {
    if descriptors.len() > MAX_PARAMETER_DESCRIPTORS {
        return Err(WorkerMessageError::InvalidParameterDescriptor(
            ParameterDescriptorError::TooMany,
        ));
    }
    for (index, descriptor) in descriptors.iter().enumerate() {
        ParameterDescriptor::new(
            descriptor.parameter_id,
            descriptor.title.clone(),
            descriptor.default_value,
            descriptor.minimum,
            descriptor.maximum,
        )
        .map_err(WorkerMessageError::InvalidParameterDescriptor)?;
        if descriptors[..index]
            .iter()
            .any(|previous| previous.parameter_id == descriptor.parameter_id)
        {
            return Err(WorkerMessageError::InvalidParameterDescriptor(
                ParameterDescriptorError::DuplicateId,
            ));
        }
    }
    Ok(())
}

fn validate_parameters(parameters: &[ParameterEvent]) -> Result<(), WorkerMessageError> {
    if parameters.len() > MAX_PARAMETER_EVENTS {
        return Err(WorkerMessageError::InvalidParameter(
            ParameterEventError::OffsetOutOfRange,
        ));
    }
    for parameter in parameters {
        ParameterEvent::new(
            parameter.parameter_id,
            parameter.normalized_value,
            parameter.sample_offset,
        )
        .map_err(WorkerMessageError::InvalidParameter)?;
    }
    Ok(())
}

pub fn validate_parameter_events_for_frame(
    parameters: &[ParameterEvent],
    frame_count: usize,
) -> Result<(), WorkerMessageError> {
    validate_parameters(parameters)?;
    if parameters
        .iter()
        .any(|parameter| parameter.sample_offset >= frame_count)
    {
        return Err(WorkerMessageError::InvalidParameter(
            ParameterEventError::OffsetOutOfRange,
        ));
    }
    Ok(())
}

fn validate_shared_frame_shape(
    sequence: u64,
    deadline_tick: u64,
    channels: u16,
    frames: u32,
) -> Result<(), WorkerMessageError> {
    if !matches!(channels, 1 | 2) {
        return Err(WorkerMessageError::InvalidFrame(
            WorkerFrameError::InvalidChannels,
        ));
    }
    if frames == 0 || frames as usize > MAX_WORKER_FRAMES {
        return Err(WorkerMessageError::InvalidFrame(
            WorkerFrameError::InvalidFrameCount,
        ));
    }
    let _ = (sequence, deadline_tick);
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParameterEventError {
    NonFiniteValue,
    ValueOutOfRange,
    OffsetOutOfRange,
}

impl ParameterEvent {
    pub fn new(
        parameter_id: u32,
        normalized_value: f32,
        sample_offset: usize,
    ) -> Result<Self, ParameterEventError> {
        if !normalized_value.is_finite() {
            return Err(ParameterEventError::NonFiniteValue);
        }
        if !(0.0..=1.0).contains(&normalized_value) {
            return Err(ParameterEventError::ValueOutOfRange);
        }
        if sample_offset >= MAX_WORKER_FRAMES {
            return Err(ParameterEventError::OffsetOutOfRange);
        }
        Ok(Self {
            parameter_id,
            normalized_value,
            sample_offset,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoundedParameterQueue {
    events: VecDeque<ParameterEvent>,
    capacity: usize,
    overflow_count: u64,
}

impl BoundedParameterQueue {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "parameter queue capacity must be positive");
        let capacity = capacity.min(MAX_PARAMETER_EVENTS);
        Self {
            events: VecDeque::with_capacity(capacity),
            capacity,
            overflow_count: 0,
        }
    }

    pub fn push(&mut self, event: ParameterEvent) -> Result<(), ParameterEvent> {
        if self.events.len() >= self.capacity {
            self.overflow_count = self.overflow_count.saturating_add(1);
            return Err(event);
        }
        self.events.push_back(event);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<ParameterEvent> {
        self.events.pop_front()
    }
    pub fn overflow_count(&self) -> u64 {
        self.overflow_count
    }
}

impl BoundedFrameQueue {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "worker frame queue capacity must be positive");
        let capacity = capacity.min(MAX_WORKER_FRAMES);
        Self {
            frames: VecDeque::with_capacity(capacity),
            capacity,
            overflow_count: 0,
        }
    }

    pub fn push(&mut self, frame: WorkerFrame) -> Result<(), WorkerFrame> {
        if self.frames.len() >= self.capacity {
            self.overflow_count = self.overflow_count.saturating_add(1);
            return Err(frame);
        }
        self.frames.push_back(frame);
        Ok(())
    }

    pub fn pop(&mut self) -> Option<WorkerFrame> {
        self.frames.pop_front()
    }
    pub fn len(&self) -> usize {
        self.frames.len()
    }
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
    pub fn overflow_count(&self) -> u64 {
        self.overflow_count
    }
}

impl WorkerFrame {
    pub fn new(
        sequence: u64,
        deadline_tick: u64,
        channels: u16,
        samples: Vec<f32>,
    ) -> Result<Self, WorkerFrameError> {
        if !matches!(channels, 1 | 2) {
            return Err(WorkerFrameError::InvalidChannels);
        }
        if samples.is_empty() || samples.len() > MAX_WORKER_FRAMES * channels as usize {
            return Err(WorkerFrameError::InvalidFrameCount);
        }
        if samples.len() % channels as usize != 0 {
            return Err(WorkerFrameError::WrongSampleCount);
        }
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err(WorkerFrameError::NonFiniteSample);
        }
        Ok(Self {
            sequence,
            deadline_tick,
            channels,
            samples,
        })
    }

    pub fn frame_count(&self) -> usize {
        self.samples.len() / self.channels as usize
    }
}

pub const SHARED_AUDIO_HEADER_BYTES: usize = 40;
const SHARED_AUDIO_STATE_OFFSET: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SharedAudioError {
    InvalidChannels,
    AliasedPaths,
    BufferTooSmall,
    InvalidMagic,
    InvalidVersion,
    InvalidFrameCount,
    InvalidFrame(WorkerFrameError),
    InvalidPath,
    Exists,
    Empty,
    Busy,
    TornRead,
    SequenceRegression,
    Io(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SharedAudioMetadata {
    pub sequence: u64,
    pub deadline_tick: u64,
    pub channels: u16,
    pub frames: usize,
}

/// File-backed shared memory for one bounded audio slot. The file is an
/// explicit caller-owned IPC endpoint; this type never chooses a machine-wide
/// name and never touches audio or plugin state.
///
/// The paired process writes the same bytes while this one reads them, so
/// the mapping is never borrowed as a Rust slice (review 2026-11-01, P2-3):
/// it is an [`MmapRaw`] reached only through raw pointers. The state word is
/// atomic; header and samples are copied in atomic, aligned 4-byte words
/// inside a seqlock. The writer makes the state odd, fences (`Release`),
/// writes and publishes the next even value (`Release`); the reader loads
/// the state (`Acquire`), copies, fences (`Acquire`) and compares the state
/// again, so a copy that overlapped a write is reported as `TornRead`.
pub struct SharedAudioRegion {
    file: fs::File,
    map: MmapRaw,
    layout: SharedAudioLayout,
}

/// Stores the 4 little-endian `bytes` at `base + offset`.
///
/// # Safety
/// `base + offset .. base + offset + 4` must lie inside a live mapping and
/// `offset` must be a multiple of 4 (the mapping is page-aligned).
unsafe fn store_shared_word(base: *mut u8, offset: usize, bytes: [u8; 4]) {
    // SAFETY: in bounds and 4-byte aligned per this function's contract.
    // All concurrent payload accesses use AtomicU32; the reference cannot
    // outlive this call or the caller-owned mapping.
    unsafe {
        std::sync::atomic::AtomicU32::from_ptr(base.add(offset).cast()).store(
            u32::from_ne_bytes(bytes),
            std::sync::atomic::Ordering::Relaxed,
        )
    }
}

/// Loads the 4 bytes at `base + offset`, as stored by [`store_shared_word`].
///
/// # Safety
/// As for [`store_shared_word`].
unsafe fn load_shared_word(base: *const u8, offset: usize) -> [u8; 4] {
    // SAFETY: in bounds and 4-byte aligned per this function's contract; the
    // atomic load may observe a concurrent write, which the seqlock check
    // then reports as a torn read. All writers use the same atomic width.
    unsafe {
        std::sync::atomic::AtomicU32::from_ptr(base.add(offset).cast_mut().cast())
            .load(std::sync::atomic::Ordering::Relaxed)
            .to_ne_bytes()
    }
}

impl SharedAudioRegion {
    pub fn create(
        path: impl AsRef<Path>,
        layout: SharedAudioLayout,
    ) -> Result<Self, SharedAudioError> {
        let path = path.as_ref();
        if !path.is_absolute() || path_has_reparse_ancestor(path) {
            return Err(SharedAudioError::InvalidPath);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    SharedAudioError::Exists
                } else {
                    SharedAudioError::Io(error.to_string())
                }
            })?;
        file.set_len(layout.buffer_len() as u64)
            .map_err(|error| SharedAudioError::Io(error.to_string()))?;
        // SAFETY: memmap2 requires that the file is not truncated or resized while
        // mapped. The file was just created exclusively (`create_new`) at an
        // absolute, non-reparse path and sized to exactly `buffer_len()`; it is a
        // caller-owned IPC endpoint whose only other user is the paired worker,
        // which maps the same length and never resizes it. `Self` keeps `file`
        // alive with the map.
        let map = MmapOptions::new()
            .len(layout.buffer_len())
            .map_raw(&file)
            .map_err(|error| SharedAudioError::Io(error.to_string()))?;
        Ok(Self { file, map, layout })
    }

    pub fn open(
        path: impl AsRef<Path>,
        layout: SharedAudioLayout,
    ) -> Result<Self, SharedAudioError> {
        let path = path.as_ref();
        if !path.is_absolute() || path_has_reparse_ancestor(path) {
            return Err(SharedAudioError::InvalidPath);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| SharedAudioError::Io(error.to_string()))?;
        if file
            .metadata()
            .map_err(|error| SharedAudioError::Io(error.to_string()))?
            .len()
            < layout.buffer_len() as u64
        {
            return Err(SharedAudioError::BufferTooSmall);
        }
        // SAFETY: as in `create`: the existing file was checked to be at least
        // `buffer_len()` bytes, only that length is mapped, and the IPC protocol
        // never truncates or resizes the slot while either side maps it.
        let map = MmapOptions::new()
            .len(layout.buffer_len())
            .map_raw(&file)
            .map_err(|error| SharedAudioError::Io(error.to_string()))?;
        Ok(Self { file, map, layout })
    }

    pub fn write(&mut self, frame: &WorkerFrame) -> Result<(), SharedAudioError> {
        use std::sync::atomic::{fence, Ordering};
        // Checked before the state word changes, so a bad frame never makes
        // readers see a write in progress.
        let frame_count = self.layout.validate(frame)?;
        let state = self.state();
        let current = state.load(Ordering::Acquire);
        if current & 1 != 0 {
            return Err(SharedAudioError::Busy);
        }
        state
            .compare_exchange(
                current,
                current.saturating_add(1),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .map_err(|_| SharedAudioError::Busy)?;
        // Keeps every payload store after the odd state becomes visible.
        fence(Ordering::Release);
        let base = self.map.as_mut_ptr();
        if current != 0 {
            // SAFETY: offsets 12 and 16 are 4-byte aligned and inside the header
            // of this live mapping of `buffer_len()` bytes.
            let previous = unsafe {
                let low = load_shared_word(base, 12);
                let high = load_shared_word(base, 16);
                u64::from_le_bytes([
                    low[0], low[1], low[2], low[3], high[0], high[1], high[2], high[3],
                ])
            };
            if frame.sequence <= previous {
                // Restores the value this writer replaced, so readers see the
                // previous frame again.
                state.store(current, Ordering::Release);
                return Err(SharedAudioError::SequenceRegression);
            }
        }
        let version_channels = {
            let version = 1u16.to_le_bytes();
            let channels = self.layout.channels.to_le_bytes();
            [version[0], version[1], channels[0], channels[1]]
        };
        let sequence = frame.sequence.to_le_bytes();
        let deadline = frame.deadline_tick.to_le_bytes();
        let header: [[u8; 4]; SHARED_AUDIO_STATE_OFFSET / 4] = [
            *b"ARSH",
            version_channels,
            (frame_count as u32).to_le_bytes(),
            sequence[..4].try_into().unwrap(),
            sequence[4..].try_into().unwrap(),
            deadline[..4].try_into().unwrap(),
            deadline[4..].try_into().unwrap(),
            [0; 4],
        ];
        let payload_words = (self.layout.buffer_len() - SHARED_AUDIO_HEADER_BYTES) / 4;
        // SAFETY: every offset below is a multiple of 4 inside the header
        // (0..32) or the payload (40..buffer_len()) of this live mapping, which
        // is exactly `buffer_len()` bytes; the state word (32..40) is not
        // touched. `validate` bounded the sample count by the payload size.
        unsafe {
            for (index, word) in header.into_iter().enumerate() {
                store_shared_word(base, index * 4, word);
            }
            for index in 0..payload_words {
                let word = frame
                    .samples
                    .get(index)
                    .map_or([0; 4], |sample| sample.to_le_bytes());
                store_shared_word(base, SHARED_AUDIO_HEADER_BYTES + index * 4, word);
            }
        }
        // The even value publishes the frame.
        state.store(current.saturating_add(2), Ordering::Release);
        Ok(())
    }

    pub fn read(&self) -> Result<WorkerFrame, SharedAudioError> {
        let mut samples = vec![0.0; MAX_WORKER_FRAMES * self.layout.channels as usize];
        let metadata = self.read_into(&mut samples)?;
        samples.truncate(metadata.frames * self.layout.channels as usize);
        WorkerFrame::new(
            metadata.sequence,
            metadata.deadline_tick,
            self.layout.channels,
            samples,
        )
        .map_err(SharedAudioError::InvalidFrame)
    }

    pub fn read_into(&self, samples: &mut [f32]) -> Result<SharedAudioMetadata, SharedAudioError> {
        use std::sync::atomic::{fence, Ordering};
        let state = self.state();
        let before = state.load(Ordering::Acquire);
        if before == 0 {
            return Err(SharedAudioError::Empty);
        }
        if before & 1 != 0 {
            return Err(SharedAudioError::Busy);
        }
        // A copy that overlapped a write is torn, whatever else it shows.
        let unchanged = || {
            fence(Ordering::Acquire);
            state.load(Ordering::Relaxed) == before
        };
        let base = self.map.as_ptr();
        let mut header = [0u8; SHARED_AUDIO_STATE_OFFSET];
        for (index, word) in header.chunks_exact_mut(4).enumerate() {
            // SAFETY: offsets 0..32 in steps of 4 are aligned and inside the
            // header of this live mapping of `buffer_len()` bytes.
            word.copy_from_slice(&unsafe { load_shared_word(base, index * 4) });
        }
        let metadata = match self.layout.header_metadata(&header) {
            Ok(metadata) => metadata,
            Err(_) if !unchanged() => return Err(SharedAudioError::TornRead),
            Err(error) => return Err(error),
        };
        let sample_count = metadata.frames * self.layout.channels as usize;
        if samples.len() < sample_count {
            return Err(SharedAudioError::BufferTooSmall);
        }
        for (index, destination) in samples[..sample_count].iter_mut().enumerate() {
            // SAFETY: `header_metadata` bounded `frames` by MAX_WORKER_FRAMES, so
            // every sample offset is 4-byte aligned and inside the payload of
            // this live mapping.
            let word = unsafe { load_shared_word(base, SHARED_AUDIO_HEADER_BYTES + index * 4) };
            *destination = f32::from_le_bytes(word);
        }
        if !unchanged() {
            return Err(SharedAudioError::TornRead);
        }
        check_finite(&samples[..sample_count])?;
        Ok(metadata)
    }

    pub fn flush(&mut self) -> Result<(), SharedAudioError> {
        self.map
            .flush()
            .map_err(|error| SharedAudioError::Io(error.to_string()))
    }

    pub fn layout(&self) -> SharedAudioLayout {
        self.layout
    }

    pub fn file(&self) -> &fs::File {
        &self.file
    }

    fn state(&self) -> &std::sync::atomic::AtomicU64 {
        // SAFETY: the mapping is page-aligned and exactly `buffer_len()` bytes,
        // at least SHARED_AUDIO_HEADER_BYTES (40), so offset 32..40 is in bounds
        // and 8-byte aligned for an AtomicU64. The returned reference borrows
        // `self`, so it cannot outlive the mapping, and these bytes are never
        // reached through a non-atomic access: the payload copies skip them
        // and the other process uses the word only atomically.
        unsafe {
            std::sync::atomic::AtomicU64::from_ptr(
                self.map.as_mut_ptr().add(SHARED_AUDIO_STATE_OFFSET).cast(),
            )
        }
    }
}

/// A caller-owned pair of mapped audio slots for a host/worker exchange.
/// `input_path` is written by the host and read by the worker; the output
/// direction is the reverse. The paths and lifecycle remain explicit so this
/// transport never creates a machine-wide IPC name or accesses audio devices.
pub struct SharedAudioTransport {
    input: SharedAudioRegion,
    output: SharedAudioRegion,
    input_path: PathBuf,
    output_path: PathBuf,
}

impl SharedAudioTransport {
    pub fn create(
        input_path: impl AsRef<Path>,
        output_path: impl AsRef<Path>,
        layout: SharedAudioLayout,
    ) -> Result<Self, SharedAudioError> {
        let input_path = input_path.as_ref();
        let output_path = output_path.as_ref();
        if input_path == output_path {
            return Err(SharedAudioError::AliasedPaths);
        }
        let input = SharedAudioRegion::create(input_path, layout)?;
        match SharedAudioRegion::create(output_path, layout) {
            Ok(output) => Ok(Self {
                input,
                output,
                input_path: input_path.to_path_buf(),
                output_path: output_path.to_path_buf(),
            }),
            Err(error) => {
                drop(input);
                let _ = fs::remove_file(input_path);
                Err(error)
            }
        }
    }

    pub fn open(
        input_path: impl AsRef<Path>,
        output_path: impl AsRef<Path>,
        layout: SharedAudioLayout,
    ) -> Result<Self, SharedAudioError> {
        let input_path = input_path.as_ref();
        let output_path = output_path.as_ref();
        if input_path == output_path {
            return Err(SharedAudioError::AliasedPaths);
        }
        let input_canonical = fs::canonicalize(input_path)
            .map_err(|error| SharedAudioError::Io(error.to_string()))?;
        let output_canonical = fs::canonicalize(output_path)
            .map_err(|error| SharedAudioError::Io(error.to_string()))?;
        if input_canonical == output_canonical || same_file_identity(input_path, output_path)? {
            return Err(SharedAudioError::AliasedPaths);
        }
        Ok(Self {
            input: SharedAudioRegion::open(input_path, layout)?,
            output: SharedAudioRegion::open(output_path, layout)?,
            input_path: input_path.to_path_buf(),
            output_path: output_path.to_path_buf(),
        })
    }

    pub fn write_input(&mut self, frame: &WorkerFrame) -> Result<(), SharedAudioError> {
        self.input.write(frame)
    }

    pub fn read_input(&self) -> Result<WorkerFrame, SharedAudioError> {
        self.input.read()
    }

    pub fn read_input_into(
        &self,
        samples: &mut [f32],
    ) -> Result<SharedAudioMetadata, SharedAudioError> {
        self.input.read_into(samples)
    }

    pub fn write_output(&mut self, frame: &WorkerFrame) -> Result<(), SharedAudioError> {
        self.output.write(frame)
    }

    pub fn read_output(&self) -> Result<WorkerFrame, SharedAudioError> {
        self.output.read()
    }

    pub fn read_output_into(
        &self,
        samples: &mut [f32],
    ) -> Result<SharedAudioMetadata, SharedAudioError> {
        self.output.read_into(samples)
    }

    pub fn flush(&mut self) -> Result<(), SharedAudioError> {
        self.input.flush()?;
        self.output.flush()
    }

    pub fn input_path(&self) -> &Path {
        &self.input_path
    }

    pub fn output_path(&self) -> &Path {
        &self.output_path
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SharedAudioBusError {
    InvalidLayout(WorkerAudioBusLayoutError),
    InvalidFrames(WorkerAudioBusFramesError),
    MissingBus,
    Incoherent(WorkerAudioBusFramesError),
    Shared(SharedAudioError),
    AliasedPaths,
}

/// Caller-owned fixed shared-memory slots for every bus on each side of a
/// multi-bus worker. Each slot is independently acquire/release protected by
/// `SharedAudioRegion`; a read is promoted to a bus-frame set only after all
/// slots agree on sequence, deadline, and quantum size.
pub struct SharedAudioBusTransport {
    layout: WorkerAudioBusLayout,
    inputs: Vec<SharedAudioRegion>,
    outputs: Vec<SharedAudioRegion>,
}

impl SharedAudioBusTransport {
    pub fn create(
        input_paths: &[PathBuf],
        output_paths: &[PathBuf],
        layout: WorkerAudioBusLayout,
    ) -> Result<Self, SharedAudioBusError> {
        validate_bus_paths(input_paths, output_paths)?;
        if input_paths.len() != layout.input_buses().len() {
            return Err(SharedAudioBusError::InvalidLayout(
                WorkerAudioBusLayoutError::MissingMainInput,
            ));
        }
        if output_paths.len() != layout.output_buses().len() {
            return Err(SharedAudioBusError::InvalidLayout(
                WorkerAudioBusLayoutError::MissingMainOutput,
            ));
        }
        let mut created = Vec::new();
        let result = (|| {
            let mut inputs = Vec::with_capacity(input_paths.len());
            for (path, channels) in input_paths.iter().zip(layout.input_buses()) {
                let region = SharedAudioRegion::create(
                    path,
                    SharedAudioLayout::new(*channels).map_err(SharedAudioBusError::Shared)?,
                )
                .map_err(SharedAudioBusError::Shared)?;
                created.push(path.clone());
                inputs.push(region);
            }
            let mut outputs = Vec::with_capacity(output_paths.len());
            for (path, channels) in output_paths.iter().zip(layout.output_buses()) {
                let region = SharedAudioRegion::create(
                    path,
                    SharedAudioLayout::new(*channels).map_err(SharedAudioBusError::Shared)?,
                )
                .map_err(SharedAudioBusError::Shared)?;
                created.push(path.clone());
                outputs.push(region);
            }
            Ok(Self {
                layout,
                inputs,
                outputs,
            })
        })();
        if result.is_err() {
            for path in created {
                let _ = fs::remove_file(path);
            }
        }
        result
    }

    pub fn open(
        input_paths: &[PathBuf],
        output_paths: &[PathBuf],
        layout: WorkerAudioBusLayout,
    ) -> Result<Self, SharedAudioBusError> {
        validate_bus_paths(input_paths, output_paths)?;
        validate_existing_bus_aliases(input_paths, output_paths)?;
        if input_paths.len() != layout.input_buses().len() {
            return Err(SharedAudioBusError::InvalidLayout(
                WorkerAudioBusLayoutError::MissingMainInput,
            ));
        }
        if output_paths.len() != layout.output_buses().len() {
            return Err(SharedAudioBusError::InvalidLayout(
                WorkerAudioBusLayoutError::MissingMainOutput,
            ));
        }
        let mut inputs = Vec::with_capacity(input_paths.len());
        for (path, channels) in input_paths.iter().zip(layout.input_buses()) {
            inputs.push(
                SharedAudioRegion::open(
                    path,
                    SharedAudioLayout::new(*channels).map_err(SharedAudioBusError::Shared)?,
                )
                .map_err(SharedAudioBusError::Shared)?,
            );
        }
        let mut outputs = Vec::with_capacity(output_paths.len());
        for (path, channels) in output_paths.iter().zip(layout.output_buses()) {
            outputs.push(
                SharedAudioRegion::open(
                    path,
                    SharedAudioLayout::new(*channels).map_err(SharedAudioBusError::Shared)?,
                )
                .map_err(SharedAudioBusError::Shared)?,
            );
        }
        Ok(Self {
            layout,
            inputs,
            outputs,
        })
    }

    pub fn layout(&self) -> &WorkerAudioBusLayout {
        &self.layout
    }

    pub fn write_input(
        &mut self,
        frames: &WorkerAudioBusFrames,
    ) -> Result<(), SharedAudioBusError> {
        let validated = self
            .layout
            .input_frames(frames.frames().to_vec())
            .map_err(SharedAudioBusError::InvalidFrames)?;
        for (region, frame) in self.inputs.iter_mut().zip(validated.frames()) {
            region.write(frame).map_err(SharedAudioBusError::Shared)?;
        }
        Ok(())
    }

    pub fn read_input(&self) -> Result<WorkerAudioBusFrames, SharedAudioBusError> {
        read_bus_regions(&self.inputs, self.layout.input_buses())
    }

    pub fn write_output(
        &mut self,
        frames: &WorkerAudioBusFrames,
    ) -> Result<(), SharedAudioBusError> {
        let validated = self
            .layout
            .output_frames(frames.frames().to_vec())
            .map_err(SharedAudioBusError::InvalidFrames)?;
        for (region, frame) in self.outputs.iter_mut().zip(validated.frames()) {
            region.write(frame).map_err(SharedAudioBusError::Shared)?;
        }
        Ok(())
    }

    pub fn read_output(&self) -> Result<WorkerAudioBusFrames, SharedAudioBusError> {
        read_bus_regions(&self.outputs, self.layout.output_buses())
    }

    pub fn flush(&mut self) -> Result<(), SharedAudioBusError> {
        for region in self.inputs.iter_mut().chain(self.outputs.iter_mut()) {
            region.flush().map_err(SharedAudioBusError::Shared)?;
        }
        Ok(())
    }
}

fn validate_bus_paths(
    input_paths: &[PathBuf],
    output_paths: &[PathBuf],
) -> Result<(), SharedAudioBusError> {
    let all_paths = input_paths.iter().chain(output_paths.iter());
    let paths: Vec<&Path> = all_paths.map(PathBuf::as_path).collect();
    if paths.len() > MAX_WORKER_AUDIO_BUSES * 2
        || paths.iter().enumerate().any(|(index, path)| {
            !path.is_absolute() || path_has_reparse_ancestor(path) || paths[..index].contains(path)
        })
    {
        return Err(SharedAudioBusError::AliasedPaths);
    }
    Ok(())
}

fn validate_existing_bus_aliases(
    input_paths: &[PathBuf],
    output_paths: &[PathBuf],
) -> Result<(), SharedAudioBusError> {
    let paths: Vec<&Path> = input_paths
        .iter()
        .chain(output_paths.iter())
        .map(PathBuf::as_path)
        .collect();
    for (index, left) in paths.iter().enumerate() {
        for right in paths.iter().skip(index + 1) {
            if !left.exists() || !right.exists() {
                continue;
            }
            let left_canonical = fs::canonicalize(left).map_err(|error| {
                SharedAudioBusError::Shared(SharedAudioError::Io(error.to_string()))
            })?;
            let right_canonical = fs::canonicalize(right).map_err(|error| {
                SharedAudioBusError::Shared(SharedAudioError::Io(error.to_string()))
            })?;
            if left_canonical == right_canonical
                || same_file_identity(left, right).map_err(SharedAudioBusError::Shared)?
            {
                return Err(SharedAudioBusError::AliasedPaths);
            }
        }
    }
    Ok(())
}

fn read_bus_regions(
    regions: &[SharedAudioRegion],
    channels: &[u16],
) -> Result<WorkerAudioBusFrames, SharedAudioBusError> {
    let mut frames = Vec::with_capacity(regions.len());
    for region in regions {
        match region.read() {
            Ok(frame) => frames.push(frame),
            Err(SharedAudioError::Empty) => return Err(SharedAudioBusError::MissingBus),
            Err(error) => return Err(SharedAudioBusError::Shared(error)),
        }
    }
    WorkerAudioBusFrames::new(channels, frames).map_err(SharedAudioBusError::Incoherent)
}

/// Describes one fixed-capacity audio slot for a future OS shared mapping.
/// The slot itself is fixed-size and endian-stable; decoding returns an owned
/// validated frame for the control boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SharedAudioLayout {
    channels: u16,
}

impl SharedAudioLayout {
    pub fn new(channels: u16) -> Result<Self, SharedAudioError> {
        if !matches!(channels, 1 | 2) {
            return Err(SharedAudioError::InvalidChannels);
        }
        Ok(Self { channels })
    }

    pub fn channels(self) -> u16 {
        self.channels
    }

    pub fn buffer_len(self) -> usize {
        SHARED_AUDIO_HEADER_BYTES + MAX_WORKER_FRAMES * self.channels as usize * 4
    }

    pub fn write(
        &self,
        destination: &mut [u8],
        frame: &WorkerFrame,
    ) -> Result<(), SharedAudioError> {
        if destination.len() < self.buffer_len() {
            return Err(SharedAudioError::BufferTooSmall);
        }
        let frame_count = self.validate(frame)?;
        destination[..SHARED_AUDIO_STATE_OFFSET].fill(0);
        destination[SHARED_AUDIO_HEADER_BYTES..self.buffer_len()].fill(0);
        destination[..4].copy_from_slice(b"ARSH");
        destination[4..6].copy_from_slice(&1u16.to_le_bytes());
        destination[6..8].copy_from_slice(&self.channels.to_le_bytes());
        destination[8..12].copy_from_slice(&(frame_count as u32).to_le_bytes());
        destination[12..20].copy_from_slice(&frame.sequence.to_le_bytes());
        destination[20..28].copy_from_slice(&frame.deadline_tick.to_le_bytes());
        for (index, sample) in frame.samples.iter().enumerate() {
            let offset = SHARED_AUDIO_HEADER_BYTES + index * 4;
            destination[offset..offset + 4].copy_from_slice(&sample.to_le_bytes());
        }
        Ok(())
    }

    /// The frame count of `frame` once it is a valid frame for this layout
    /// (its fields are public, so it may not have come from
    /// [`WorkerFrame::new`]). Checks without copying the samples.
    fn validate(&self, frame: &WorkerFrame) -> Result<usize, SharedAudioError> {
        let invalid = SharedAudioError::InvalidFrame;
        if !matches!(frame.channels, 1 | 2) {
            return Err(invalid(WorkerFrameError::InvalidChannels));
        }
        let channels = frame.channels as usize;
        if frame.samples.is_empty() || frame.samples.len() > MAX_WORKER_FRAMES * channels {
            return Err(invalid(WorkerFrameError::InvalidFrameCount));
        }
        if frame.samples.len() % channels != 0 {
            return Err(invalid(WorkerFrameError::WrongSampleCount));
        }
        check_finite(&frame.samples)?;
        if frame.channels != self.channels {
            return Err(SharedAudioError::InvalidChannels);
        }
        Ok(frame.frame_count())
    }

    /// The frame described by a slot's header (its first
    /// `SHARED_AUDIO_STATE_OFFSET` bytes), validated against this layout.
    fn header_metadata(&self, header: &[u8]) -> Result<SharedAudioMetadata, SharedAudioError> {
        if header.len() < SHARED_AUDIO_STATE_OFFSET {
            return Err(SharedAudioError::BufferTooSmall);
        }
        if &header[..4] != b"ARSH" {
            return Err(SharedAudioError::InvalidMagic);
        }
        if u16::from_le_bytes(header[4..6].try_into().unwrap()) != 1 {
            return Err(SharedAudioError::InvalidVersion);
        }
        if u16::from_le_bytes(header[6..8].try_into().unwrap()) != self.channels {
            return Err(SharedAudioError::InvalidChannels);
        }
        let frames = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        if frames == 0 || frames > MAX_WORKER_FRAMES {
            return Err(SharedAudioError::InvalidFrameCount);
        }
        Ok(SharedAudioMetadata {
            sequence: u64::from_le_bytes(header[12..20].try_into().unwrap()),
            deadline_tick: u64::from_le_bytes(header[20..28].try_into().unwrap()),
            channels: self.channels,
            frames,
        })
    }

    pub fn read(&self, source: &[u8]) -> Result<WorkerFrame, SharedAudioError> {
        if source.len() < self.buffer_len() {
            return Err(SharedAudioError::BufferTooSmall);
        }
        let metadata = self.header_metadata(source)?;
        let mut samples = vec![0.0; metadata.frames * self.channels as usize];
        self.read_into(source, &mut samples)?;
        WorkerFrame::new(
            metadata.sequence,
            metadata.deadline_tick,
            self.channels,
            samples,
        )
        .map_err(SharedAudioError::InvalidFrame)
    }

    pub fn read_into(
        &self,
        source: &[u8],
        samples: &mut [f32],
    ) -> Result<SharedAudioMetadata, SharedAudioError> {
        if source.len() < self.buffer_len() {
            return Err(SharedAudioError::BufferTooSmall);
        }
        let metadata = self.header_metadata(source)?;
        let sample_count = metadata.frames * self.channels as usize;
        if samples.len() < sample_count {
            return Err(SharedAudioError::BufferTooSmall);
        }
        for (index, destination) in samples[..sample_count].iter_mut().enumerate() {
            let offset = SHARED_AUDIO_HEADER_BYTES + index * 4;
            *destination = f32::from_le_bytes(source[offset..offset + 4].try_into().unwrap());
        }
        check_finite(&samples[..sample_count])?;
        Ok(metadata)
    }
}

fn check_finite(samples: &[f32]) -> Result<(), SharedAudioError> {
    if samples.iter().all(|sample| sample.is_finite()) {
        Ok(())
    } else {
        Err(SharedAudioError::InvalidFrame(
            WorkerFrameError::NonFiniteSample,
        ))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerFrameGuard {
    last_sequence: Option<u64>,
}

impl WorkerFrameGuard {
    pub fn new() -> Self {
        Self {
            last_sequence: None,
        }
    }

    pub fn accept(&mut self, frame: &WorkerFrame, now_tick: u64) -> Result<(), WorkerFrameError> {
        self.accept_metadata(frame.sequence, frame.deadline_tick, now_tick)
    }

    pub fn accept_metadata(
        &mut self,
        sequence: u64,
        deadline_tick: u64,
        now_tick: u64,
    ) -> Result<(), WorkerFrameError> {
        if self.last_sequence.is_some_and(|last| sequence <= last) {
            return Err(WorkerFrameError::SequenceRegression);
        }
        if deadline_tick < now_tick {
            return Err(WorkerFrameError::DeadlineExpired);
        }
        self.last_sequence = Some(sequence);
        Ok(())
    }
}

impl Default for WorkerFrameGuard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_latency_read_waits_for_a_gap_between_quanta() {
        let poll = 24_000;
        // Not yet time.
        assert!(!latency_poll_due(poll - 1, poll, 0));
        // Time, and nothing is waiting for the worker.
        assert!(latency_poll_due(poll, poll, 0));
        // Time, but a quantum is queued: its round trip must not wait behind
        // this one.
        assert!(!latency_poll_due(poll, poll, 1));
        assert!(!latency_poll_due(poll * 15, poll, 3));
        // Never starved for good: after sixteen periods it is read anyway.
        assert!(latency_poll_due(poll * 16, poll, 3));
    }
    use super::*;

    /// The VST3 worker (C++) must give up on a stuck plugin UI thread before
    /// this host gives up on the worker, and it must answer the 0.5 s latency
    /// poll without waiting for that thread (review 2026-11-01, P2-2).
    #[test]
    fn vst3_worker_ui_timeout_is_shorter_than_the_host_timeout() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/m06-vst3-worker/main.cpp"
        ))
        .unwrap();
        let ui_timeout_ms: u64 = source
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("constexpr UINT kUiRequestTimeoutMs = ")
            })
            .and_then(|value| value.trim_end_matches(';').trim().parse().ok())
            .expect("kUiRequestTimeoutMs is declared as a literal");
        assert!(
            u128::from(ui_timeout_ms) < WORKER_CONTROL_TIMEOUT.as_millis(),
            "worker UI timeout {ui_timeout_ms} ms must be below the host's {:?}",
            WORKER_CONTROL_TIMEOUT
        );
        // A latency restart is posted to the UI thread, and no request
        // invalidates the cache the poll is answered from.
        assert!(source.contains("PostMessageW(g_ui_window, kLatencyRestartMessage"));
        assert!(!source.contains("g_latency_cached.store(false"));
    }

    #[test]
    fn chain_protocol_bounds_members_parameters_and_instance_selection() {
        let frame = WorkerFrame::new(1, 100, 1, vec![0.2; 128]).unwrap();
        let message = WorkerMessage::ProcessChain {
            frame: frame.clone(),
            parameters: vec![vec![], vec![]],
            active: vec![],
        };
        assert_eq!(
            decode_worker_message(&encode_worker_message(&message).unwrap()).unwrap(),
            message
        );
        for count in [0, 1, MAX_PLUGIN_CHAIN_MEMBERS + 1] {
            assert!(encode_worker_message(&WorkerMessage::ProcessChain {
                frame: frame.clone(),
                parameters: vec![vec![]; count],
                active: vec![],
            })
            .is_err());
        }
        let invalid = ParameterEvent {
            parameter_id: 0,
            normalized_value: 0.5,
            sample_offset: 128,
        };
        assert!(encode_worker_message(&WorkerMessage::ProcessChain {
            frame,
            parameters: vec![vec![], vec![invalid]],
            active: vec![],
        })
        .is_err());
        assert!(encode_worker_message(&WorkerMessage::SelectInstance {
            index: MAX_PLUGIN_CHAIN_MEMBERS
        })
        .is_err());
        let plugin = WorkerChainPlugin {
            path: std::env::current_dir().unwrap().join("effect.dll"),
            sha256: "a".repeat(64),
            configured_roots: vec![std::env::current_dir().unwrap()],
        };
        assert!(encode_worker_message(&WorkerMessage::ConfigureChain {
            plugins: vec![plugin.clone(); 2]
        })
        .is_ok());
        let mut relative = plugin.clone();
        relative.path = PathBuf::from("effect.dll");
        assert!(encode_worker_message(&WorkerMessage::ConfigureChain {
            plugins: vec![plugin, relative]
        })
        .is_err());
    }

    #[test]
    fn chain_active_masks_roundtrip_and_reject_mismatched_members() {
        let unchecked_frame = |value: serde_json::Value| {
            let payload = serde_json::to_vec(&value).unwrap();
            let mut bytes = (payload.len() as u32).to_le_bytes().to_vec();
            bytes.extend(payload);
            bytes
        };
        let frame = WorkerFrame::new(1, 100, 2, vec![0.2; 256]).unwrap();
        for active in [
            vec![],
            vec![true, true],
            vec![false, true],
            vec![false, false],
        ] {
            let message = WorkerMessage::ProcessChain {
                frame: frame.clone(),
                parameters: vec![vec![], vec![]],
                active,
            };
            assert_eq!(
                decode_worker_message(&encode_worker_message(&message).unwrap()).unwrap(),
                message
            );
        }
        for active in [vec![true], vec![true; MAX_PLUGIN_CHAIN_MEMBERS + 1]] {
            let message = WorkerMessage::ProcessChain {
                frame: frame.clone(),
                parameters: vec![vec![], vec![]],
                active,
            };
            assert!(encode_worker_message(&message).is_err());
            assert!(matches!(
                decode_worker_message(&unchecked_frame(serde_json::to_value(&message).unwrap())),
                Err(WorkerMessageError::InvalidState)
            ));
        }
        let message = WorkerMessage::ProcessChain {
            frame,
            parameters: vec![vec![], vec![]],
            active: vec![],
        };
        let mut old_message = serde_json::to_value(&message).unwrap();
        old_message.as_object_mut().unwrap().remove("active");
        assert_eq!(
            decode_worker_message(&unchecked_frame(old_message)).unwrap(),
            message
        );
    }
    use std::io::{Cursor, Read};
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct ChunkedReader {
        bytes: Vec<u8>,
        offset: usize,
        chunk_size: usize,
    }

    impl Read for ChunkedReader {
        fn read(&mut self, destination: &mut [u8]) -> std::io::Result<usize> {
            if self.offset == self.bytes.len() {
                return Ok(0);
            }
            let count = self
                .chunk_size
                .min(destination.len())
                .min(self.bytes.len() - self.offset);
            destination[..count].copy_from_slice(&self.bytes[self.offset..self.offset + count]);
            self.offset += count;
            Ok(count)
        }
    }

    /// Remove a directory symlink made by a test: Windows removes it as a
    /// directory, Unix as a file.
    fn remove_directory_link(link: &Path) {
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
        #[cfg(not(windows))]
        fs::remove_file(link).unwrap();
    }

    fn temp_root() -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        loop {
            let suffix = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "audiorouter-plugin-{}-{timestamp}-{suffix}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return path,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create unique plugin test root: {error}"),
            }
        }
    }

    fn pe_x64() -> Vec<u8> {
        let mut bytes = vec![0; 0x100];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&(0x80u32).to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes
    }

    fn pe_x64_with_export(name: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 0x600];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&(0x80u32).to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x94..0x96].copy_from_slice(&0xf0u16.to_le_bytes());
        bytes[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[0x108..0x10c].copy_from_slice(&0x1000u32.to_le_bytes());
        let section = 0x188;
        bytes[section + 8..section + 12].copy_from_slice(&0x200u32.to_le_bytes());
        bytes[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        bytes[section + 16..section + 20].copy_from_slice(&0x200u32.to_le_bytes());
        bytes[section + 20..section + 24].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[0x400 + 24..0x400 + 28].copy_from_slice(&1u32.to_le_bytes());
        bytes[0x400 + 32..0x400 + 36].copy_from_slice(&0x1040u32.to_le_bytes());
        bytes[0x440..0x444].copy_from_slice(&0x1050u32.to_le_bytes());
        bytes[0x450..0x450 + name.len()].copy_from_slice(name);
        bytes[0x450 + name.len()] = 0;
        bytes
    }

    /// A 32-bit (PE32) DLL exporting `name`: its optional header is smaller
    /// and its export directory sits at a different offset than in PE32+.
    fn pe_x86_with_export(name: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; 0x600];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&(0x80u32).to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        bytes[0x84..0x86].copy_from_slice(&0x014cu16.to_le_bytes());
        bytes[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
        bytes[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes());
        bytes[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        bytes[0x98 + 96..0x98 + 100].copy_from_slice(&0x1000u32.to_le_bytes());
        let section = 0x98 + 0xe0;
        bytes[section + 8..section + 12].copy_from_slice(&0x200u32.to_le_bytes());
        bytes[section + 12..section + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        bytes[section + 16..section + 20].copy_from_slice(&0x200u32.to_le_bytes());
        bytes[section + 20..section + 24].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[0x400 + 24..0x400 + 28].copy_from_slice(&1u32.to_le_bytes());
        bytes[0x400 + 32..0x400 + 36].copy_from_slice(&0x1040u32.to_le_bytes());
        bytes[0x440..0x444].copy_from_slice(&0x1050u32.to_le_bytes());
        bytes[0x450..0x450 + name.len()].copy_from_slice(name);
        bytes[0x450 + name.len()] = 0;
        bytes
    }

    #[test]
    fn discovery_export_gate_obeys_scan_control_and_bounds_declared_tables() {
        let names: &[&[u8]] = &[b"GetPluginFactory"];
        let mut bytes = pe_x64_with_export(names[0]);
        let active = ScanControl::default_deadline();
        assert_eq!(pe_export_exists(&bytes, names, Some(&active)), Some(true));
        active.cancel();
        assert_eq!(pe_export_exists(&bytes, names, Some(&active)), None);

        bytes[0x418..0x41c].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(pe_export_exists(&bytes, names, None), None);
        bytes[0x418..0x41c].copy_from_slice(&1_u32.to_le_bytes());
        bytes[0x86..0x88].copy_from_slice(&97_u16.to_le_bytes());
        assert_eq!(pe_export_exists(&bytes, names, None), None);
    }

    /// Regression (2026-11-13): a 32-bit VST2 DLL was classified `Unknown`
    /// because the export walk only understood PE32+ headers, so every x86
    /// plugin showed as unsupported even after the 32-bit worker existed.
    #[test]
    fn classifies_a_32_bit_vst2_dll_from_its_pe32_exports() {
        let root = temp_root();
        for export in [&b"VSTPluginMain"[..], &b"main"[..]] {
            let path = root.join("x86-effect.dll");
            fs::write(&path, pe_x86_with_export(export)).unwrap();
            let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
            assert_eq!(identity.format, PluginFormat::Vst2);
            assert_eq!(identity.architecture, PeArchitecture::X86);
            #[cfg(windows)]
            assert_eq!(
                identity.compatibility(),
                PluginCompatibility::SupportedVst2X86
            );
        }
        // A 32-bit DLL without a VST entry point stays unrecognized.
        let path = root.join("x86-plain.dll");
        fs::write(&path, pe_x86_with_export(b"DllMain")).unwrap();
        let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.format, PluginFormat::Unknown);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inspects_x64_vst3_and_fingerprints_it() {
        let root = temp_root();
        let path = root.join("effect.vst3");
        fs::write(&path, pe_x64()).unwrap();
        let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.format, PluginFormat::Vst3);
        assert_eq!(identity.architecture, PeArchitecture::X64);
        assert_eq!(identity.sha256.len(), 64);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_identity_revalidation_rejects_changed_binary_bytes() {
        let root = temp_root();
        let path = root.join("effect.vst3");
        fs::write(&path, pe_x64()).unwrap();
        let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.verify_current(std::slice::from_ref(&root)), Ok(()));

        let mut changed = pe_x64();
        changed[0x90] = 1;
        fs::write(&path, changed).unwrap();
        assert_eq!(
            identity.verify_current(std::slice::from_ref(&root)),
            Err(IdentityVerificationError::Changed)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plugin_identity_revalidation_keeps_root_containment_fail_closed() {
        let root = temp_root();
        let outside = temp_root();
        let path = outside.join("effect.vst3");
        fs::write(&path, pe_x64()).unwrap();
        let identity = inspect_binary(&path, std::slice::from_ref(&outside)).unwrap();
        assert_eq!(
            identity.verify_current(std::slice::from_ref(&root)),
            Err(IdentityVerificationError::Inspection(
                InspectionError::OutsideConfiguredRoot
            ))
        );
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[test]
    fn rejects_escape_legacy_and_non_x64_binaries() {
        let root = temp_root();
        let outside = temp_root().join("legacy.dll");
        fs::write(&outside, pe_x64()).unwrap();
        assert_eq!(
            inspect_binary(&outside, std::slice::from_ref(&root)),
            Err(InspectionError::OutsideConfiguredRoot)
        );
        let vst2 = root.join("legacy.dll");
        fs::write(&vst2, pe_x64()).unwrap();
        assert_eq!(
            inspect_binary(&vst2, std::slice::from_ref(&root))
                .unwrap()
                .format,
            PluginFormat::Unknown
        );
        let invalid = root.join("bad.vst3");
        fs::write(invalid, b"not a pe").unwrap();
        assert_eq!(
            inspect_binary(&root.join("bad.vst3"), std::slice::from_ref(&root)),
            Err(InspectionError::NotPe)
        );
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside.parent().unwrap()).unwrap();
    }

    #[test]
    fn classifies_legacy_main_export_as_vst2() {
        let root = temp_root();
        let path = root.join("legacy-main.dll");
        fs::write(&path, pe_x64_with_export(b"main")).unwrap();
        let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.format, PluginFormat::Vst2);
        assert_eq!(identity.architecture, PeArchitecture::X64);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn quarantines_after_three_failures_until_deliberate_retry() {
        let mut ledger = FailureLedger::new();
        ledger.record_failure();
        ledger.record_failure();
        assert!(!ledger.quarantined());
        ledger.record_failure();
        assert!(ledger.quarantined());
        ledger.deliberate_retry();
        assert_eq!(ledger, FailureLedger::new());
    }

    #[test]
    fn validates_bounded_worker_frames_and_deadlines() {
        let mut guard = WorkerFrameGuard::new();
        let frame = WorkerFrame::new(1, 10, 2, vec![0.25, -0.25, 0.0, 0.1]).unwrap();
        assert_eq!(frame.frame_count(), 2);
        assert!(guard.accept(&frame, 9).is_ok());
        assert_eq!(
            guard.accept(&frame, 9),
            Err(WorkerFrameError::SequenceRegression)
        );
        let late = WorkerFrame::new(2, 10, 1, vec![0.0]).unwrap();
        assert_eq!(
            guard.accept(&late, 11),
            Err(WorkerFrameError::DeadlineExpired)
        );
        assert_eq!(
            WorkerFrame::new(3, 20, 2, vec![f32::NAN, 0.0]),
            Err(WorkerFrameError::NonFiniteSample)
        );
    }

    #[test]
    fn processed_frames_must_preserve_transport_identity_and_shape() {
        let expected = WorkerFrame::new(7, 20, 2, vec![0.0; 4]).unwrap();
        assert!(processed_frame_matches(&expected, &expected));
        for actual in [
            WorkerFrame::new(8, 20, 2, vec![0.0; 4]).unwrap(),
            WorkerFrame::new(7, 21, 2, vec![0.0; 4]).unwrap(),
            WorkerFrame::new(7, 20, 1, vec![0.0; 4]).unwrap(),
            WorkerFrame::new(7, 20, 2, vec![0.0; 2]).unwrap(),
        ] {
            assert!(!processed_frame_matches(&expected, &actual));
        }
    }

    #[test]
    fn scans_explicit_root_and_keeps_invalid_entries_visible() {
        let root = temp_root();
        fs::write(root.join("good.vst3"), pe_x64()).unwrap();
        fs::write(root.join("bad.vst3"), b"not a pe").unwrap();
        fs::write(root.join("notes.txt"), b"ignored").unwrap();
        let entries = scan_directory(&root).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|entry| entry.identity.is_some()));
        assert!(entries
            .iter()
            .any(|entry| entry.error == Some(InspectionError::NotPe)));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scans_nested_directories_but_treats_vst3_bundles_as_one_candidate() {
        let root = temp_root();
        let nested = root.join("vendor").join("effects");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("effect.dll"), pe_x64()).unwrap();
        let bundle = root.join("vendor").join("bundle.vst3");
        let binary_dir = bundle.join("Contents").join("x86_64-win");
        fs::create_dir_all(&binary_dir).unwrap();
        fs::write(binary_dir.join("bundle.vst3"), pe_x64()).unwrap();

        let entries = scan_directory(&root).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries
            .iter()
            .any(|entry| entry.path.ends_with("effect.dll")));
        assert!(entries
            .iter()
            .any(|entry| entry.path.ends_with("bundle.vst3")));
        fs::remove_dir_all(root).unwrap();
    }

    /// Regression (2026-11-13): a 32-bit VST3 bundle keeps its binary in
    /// `Contents/x86-win`, which inspection did not look in ("Missing").
    #[test]
    fn inspects_a_32_bit_vst3_bundle_under_x86_win_contents() {
        let root = temp_root();
        let bundle = root.join("effect32.vst3");
        let binary_dir = bundle.join("Contents").join("x86-win");
        fs::create_dir_all(&binary_dir).unwrap();
        fs::write(
            binary_dir.join("effect32.vst3"),
            pe_x86_with_export(b"GetPluginFactory"),
        )
        .unwrap();
        let identity = inspect_binary(&bundle, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.format, PluginFormat::Vst3);
        assert_eq!(identity.architecture, PeArchitecture::X86);
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::SupportedVst3X86
        );
        // A bundle with both keeps using the 64-bit binary.
        let both = root.join("both.vst3");
        for (folder, bytes) in [
            ("x86-win", pe_x86_with_export(b"GetPluginFactory")),
            ("x86_64-win", pe_x64()),
        ] {
            let directory = both.join("Contents").join(folder);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join("both.vst3"), bytes).unwrap();
        }
        let identity = inspect_binary(&both, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.architecture, PeArchitecture::X64);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inspects_a_vst3_bundle_binary_under_x64_contents() {
        let root = temp_root();
        let bundle = root.join("effect.vst3");
        let binary_dir = bundle.join("Contents").join("x86_64-win");
        fs::create_dir_all(&binary_dir).unwrap();
        let binary = binary_dir.join("effect.vst3");
        fs::write(&binary, pe_x64()).unwrap();
        let resources = bundle.join("Contents").join("Resources");
        fs::create_dir_all(&resources).unwrap();
        fs::write(
            resources.join("moduleinfo.json"),
            br#"{
                "Name": "fixture",
                "Version": "1.2.3",
                "Factory Info": { "Vendor": "Example Vendor", },
                "Compatibility": [
                    { "New": "ABCDEF0123456789ABCDEF0123456789", },
                    { "New": "ABCDEF0123456789ABCDEF0123456789", },
                ],
            }"#,
        )
        .unwrap();
        let identity = inspect_binary(&bundle, std::slice::from_ref(&root)).unwrap();
        assert_eq!(identity.path, fs::canonicalize(bundle).unwrap());
        assert_eq!(identity.binary_path, fs::canonicalize(binary).unwrap());
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::SupportedVst3X64
        );
        assert_eq!(identity.metadata.vendor.as_deref(), Some("Example Vendor"));
        assert_eq!(identity.metadata.version.as_deref(), Some("1.2.3"));
        assert_eq!(identity.metadata.class_ids.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn slider_events_are_sent_once_per_change_so_editor_edits_survive() {
        let event = |value| ParameterEvent {
            parameter_id: 5,
            normalized_value: value,
            sample_offset: 0,
        };
        let mut sent = vec![Vec::new(), Vec::new()];
        let template = vec![vec![event(0.3)], vec![event(0.7)]];
        // First quantum: both lists go out; the bypassed member stays pending.
        assert_eq!(
            changed_parameters(&template, &mut sent, &[true, false]),
            template
        );
        // Later quanta: nothing for the delivered member, so a knob turned in
        // its window is not reset; the bypassed member is retried.
        assert_eq!(
            changed_parameters(&template, &mut sent, &[true, true]),
            vec![Vec::new(), vec![event(0.7)]]
        );
        assert_eq!(
            changed_parameters(&template, &mut sent, &[true, true]),
            vec![Vec::<ParameterEvent>::new(), Vec::new()]
        );
        // A moved slider is sent once.
        let moved = vec![vec![event(0.4)], vec![event(0.7)]];
        assert_eq!(
            changed_parameters(&moved, &mut sent, &[true, true]),
            vec![vec![event(0.4)], Vec::new()]
        );
        assert_eq!(
            changed_parameters(&moved, &mut sent, &[true, true]),
            vec![Vec::<ParameterEvent>::new(), Vec::new()]
        );
    }

    #[test]
    fn unchanged_audio_watch_flags_only_a_plugin_that_never_changes_loud_audio() {
        let loud = vec![0.25_f32, -0.25, 0.1, -0.1];
        let quiet = vec![0.001_f32; 4];
        let changed = vec![0.2_f32, -0.2, 0.08, -0.08];

        // Two seconds at 48 kHz in 32 000-frame quanta: three loud quanta.
        let mut passthrough = UnchangedAudioWatch::new(32_000, 48_000);
        assert_eq!(passthrough.observe(&quiet, &quiet), None);
        assert_eq!(passthrough.observe(&loud, &loud), None);
        assert_eq!(passthrough.observe(&loud, &loud), None);
        assert_eq!(passthrough.observe(&loud, &loud), Some(true));
        assert_eq!(passthrough.observe(&loud, &loud), None);
        // A later change clears the verdict for good.
        assert_eq!(passthrough.observe(&loud, &changed), Some(false));
        assert_eq!(passthrough.observe(&loud, &loud), None);

        // Silence alone never counts, and an effect that changes the audio
        // once is trusted from then on.
        let mut effect = UnchangedAudioWatch::new(32_000, 48_000);
        for _ in 0..10 {
            assert_eq!(effect.observe(&quiet, &quiet), None);
        }
        assert_eq!(effect.observe(&loud, &changed), Some(false));
        for _ in 0..10 {
            assert_eq!(effect.observe(&loud, &loud), None);
        }
    }

    /// The watch window and the latency poll are times, not 48 kHz frame
    /// counts (review 2026-11-01, P3).
    #[test]
    fn guard_window_and_latency_poll_follow_the_sample_rate() {
        for rate in [44_100_u32, 48_000, 96_000] {
            let watch = UnchangedAudioWatch::new(128, rate);
            assert_eq!(watch.required_quanta, rate * 2 / 128);
            assert_eq!(plugin_latency_poll_frames(rate), rate as usize / 2);
        }
    }

    #[test]
    fn instrument_bundles_are_recognized_from_their_metadata() {
        let bundle_with = |name: &str, file: &str, json: &[u8]| {
            let root = temp_root();
            let bundle = root.join(name);
            let binary_dir = bundle.join("Contents").join("x86_64-win");
            fs::create_dir_all(&binary_dir).unwrap();
            fs::write(binary_dir.join(name), pe_x64()).unwrap();
            let resources = bundle.join("Contents").join("Resources");
            fs::create_dir_all(&resources).unwrap();
            fs::write(resources.join(file), json).unwrap();
            let identity = inspect_binary(&bundle, std::slice::from_ref(&root)).unwrap();
            // An instrument is hostable like an effect; only its kind differs.
            assert_eq!(
                identity.compatibility(),
                PluginCompatibility::SupportedVst3X64
            );
            let instrument = identity.is_instrument();
            fs::remove_dir_all(root).unwrap();
            instrument
        };
        // Standard VST3 module info: every audio class is an instrument.
        let synth_classes = br#"{ "Classes": [
            { "CID": "A", "Category": "Audio Module Class", "Sub Categories": ["Instrument", "Synth"] }
        ] }"#;
        assert!(bundle_with("synth.vst3", "moduleinfo.json", synth_classes));
        let effect_classes = br#"{ "Classes": [
            { "CID": "A", "Category": "Audio Module Class", "Sub Categories": "Fx|Dynamics" }
        ] }"#;
        assert!(!bundle_with(
            "effect.vst3",
            "moduleinfo.json",
            effect_classes
        ));
        // Universal Audio's own bundle manifest.
        assert!(bundle_with(
            "uaudio_synth.vst3",
            "manifest.json",
            br#"{ "is_synth": true }"#
        ));
        assert!(!bundle_with(
            "uaudio_effect.vst3",
            "manifest.json",
            br#"{ "is_synth": false }"#
        ));
    }

    /// Regression (2026-11-18): JUCE modules such as TDR Nova embed the whole
    /// category table (`Fx|Reverb` ... `Instrument|Piano`) next to the one
    /// category the plugin declares, so an effect scanned as an instrument and
    /// could not be added as an effect.
    #[test]
    fn an_embedded_category_table_does_not_make_an_effect_an_instrument() {
        let mut table = Vec::new();
        for category in [
            "Fx",
            "Fx|EQ",
            "Fx|Delay",
            "Fx|Reverb",
            "Instrument",
            "Instrument|Drum",
            "Instrument|Piano",
            "Instrument|Sampler",
            "Instrument|Synth",
        ] {
            table.push(0);
            table.extend_from_slice(category.as_bytes());
            table.push(0);
        }
        assert!(!binary_declares_vst3_instrument(&table));
    }

    #[test]
    fn a_vst3_without_metadata_is_classified_from_its_category_string() {
        assert!(binary_declares_vst3_instrument(b"\0Instrument|Synth\0"));
        assert!(binary_declares_vst3_instrument(b"Instrument|Sampler\0"));
        // DPF declares the bare category alone; with an effect category in the
        // module the bare word is not trusted.
        assert!(binary_declares_vst3_instrument(b"\0Instrument\0"));
        assert!(!binary_declares_vst3_instrument(
            b"\0Instrument\0\0Fx|Reverb\0"
        ));
        assert!(!binary_declares_vst3_instrument(b"\0Instrument\0\0Fx\0"));
        assert!(!binary_declares_vst3_instrument(b"an Instrument here"));
        assert!(!binary_declares_vst3_instrument(
            b"\0Fx|Instrument|External\0"
        ));
        assert!(!binary_declares_vst3_instrument(b"\0Instrument|\0"));
        assert!(!binary_declares_vst3_instrument(
            b"an Instrument|Synth label"
        ));
        assert!(!binary_declares_vst3_instrument(b""));

        let inspect = |name: &str, tail: &[u8], module_info: Option<&[u8]>| {
            let root = temp_root();
            let bundle = root.join(name);
            let binary_dir = bundle.join("Contents").join("x86_64-win");
            fs::create_dir_all(&binary_dir).unwrap();
            let mut binary = pe_x64();
            binary.extend_from_slice(tail);
            fs::write(binary_dir.join(name), binary).unwrap();
            if let Some(json) = module_info {
                let resources = bundle.join("Contents").join("Resources");
                fs::create_dir_all(&resources).unwrap();
                fs::write(resources.join("moduleinfo.json"), json).unwrap();
            }
            let identity = inspect_binary(&bundle, std::slice::from_ref(&root)).unwrap();
            let instrument = identity.is_instrument();
            fs::remove_dir_all(root).unwrap();
            instrument
        };
        assert!(inspect("synth.vst3", b"\0Instrument|Synth\0", None));
        assert!(!inspect("effect.vst3", b"\0Fx|Reverb\0", None));
        // A class list in the metadata is trusted over the byte search.
        let effect_classes = br#"{ "Classes": [
            { "CID": "0123456789ABCDEF0123456789ABCDEF", "Category": "Audio Module Class", "Sub Categories": "Fx|Dynamics" }
        ] }"#;
        assert!(!inspect(
            "listed.vst3",
            b"\0Instrument|Synth\0",
            Some(effect_classes)
        ));
    }

    #[test]
    fn prefers_declared_audio_module_class_for_vst3_binding_identity() {
        let root = temp_root();
        let bundle = root.join("effect.vst3");
        let binary_dir = bundle.join("Contents").join("x86_64-win");
        fs::create_dir_all(&binary_dir).unwrap();
        fs::write(binary_dir.join("effect.vst3"), pe_x64()).unwrap();
        let resources = bundle.join("Contents").join("Resources");
        fs::create_dir_all(&resources).unwrap();
        fs::write(
            resources.join("moduleinfo.json"),
            br#"{
                "Compatibility": [
                    { "New": "11111111111111111111111111111111" },
                    { "New": "22222222222222222222222222222222" }
                ],
                "Classes": [
                    { "CID": "11111111111111111111111111111111", "Category": "Component Controller Class" },
                    { "CID": "22222222222222222222222222222222", "Category": "Audio Module Class" }
                ]
            }"#,
        )
        .unwrap();

        let identity = inspect_binary(&bundle, std::slice::from_ref(&root)).unwrap();
        assert_eq!(
            identity.metadata.class_ids[0],
            "22222222222222222222222222222222"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_a_vst3_bundle_after_finding_a_second_binary() {
        let root = temp_root();
        let bundle = root.join("effect.vst3");
        let binary_dir = bundle.join("Contents").join("x86_64-win");
        fs::create_dir_all(&binary_dir).unwrap();
        fs::write(binary_dir.join("first.vst3"), pe_x64()).unwrap();
        fs::write(binary_dir.join("second.vst3"), pe_x64()).unwrap();

        assert_eq!(
            inspect_binary(&bundle, std::slice::from_ref(&root)),
            Err(InspectionError::NotPe)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_scan_that_runs_out_of_time_keeps_its_candidates_listed() {
        let root = temp_root();
        fs::write(root.join("effect.vst3"), pe_x64()).unwrap();
        let expired = ScanControl::with_deadline(Instant::now());
        let entries = inspect_scan_candidates(
            &root,
            vec![root.join("effect.vst3")],
            &expired,
            |_, _, _| {},
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].error, Some(InspectionError::DeadlineExceeded));
        let cancelled = ScanControl::default_deadline();
        cancelled.cancel();
        assert_eq!(
            inspect_scan_candidates(
                &root,
                vec![root.join("effect.vst3")],
                &cancelled,
                |_, _, _| {}
            ),
            Err(ScanError::Cancelled)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scanned_paths_use_the_ordinary_drive_form() {
        let root = temp_root();
        fs::write(root.join("effect.vst3"), pe_x64()).unwrap();
        let entries = scan_directory(&root).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].path.to_string_lossy().starts_with(r"\\?\"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn controlled_scan_honors_cancel_and_deadline() {
        let root = temp_root();
        let cancelled = ScanControl::default_deadline();
        cancelled.cancel();
        assert_eq!(
            scan_directory_with_control(&root, &cancelled),
            Err(ScanError::Cancelled)
        );
        let expired = ScanControl::with_deadline(Instant::now());
        assert_eq!(
            scan_directory_with_control(&root, &expired),
            Err(ScanError::DeadlineExceeded)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolves_an_explicit_reparse_point_scan_root() {
        let root = temp_root();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        let link = root.join("scan-link");
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_dir(&target, &link);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&target, &link);

        if link_result.is_ok() {
            fs::write(target.join("effect.vst3"), pe_x64()).unwrap();
            // The folder behind the link is granted, listed in its ordinary
            // drive form, and its plugins are verified under that real folder.
            let entries = scan_directory(&link).unwrap();
            assert_eq!(entries.len(), 1);
            assert!(entries[0].identity.is_some(), "{:?}", entries[0].error);
            assert!(!entries[0].path.starts_with(&link));
            assert!(!entries[0].path.to_string_lossy().starts_with(r"\\?\"));
            remove_directory_link(&link);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_ordinary_scan_root_keeps_the_callers_spelling() {
        let root = temp_root();
        assert_eq!(resolve_scan_root(&root).unwrap(), root);
        assert_eq!(
            resolve_scan_root(&root.join("missing")),
            Err(ScanError::InvalidRoot)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scanning_a_large_library_does_not_drop_every_plugin() {
        let root = temp_root();
        for index in 0..300 {
            let directory = root.join(format!("vendor-{index}"));
            fs::create_dir(&directory).unwrap();
            fs::write(directory.join("effect.vst3"), pe_x64()).unwrap();
        }
        let entries = scan_directory(&root).unwrap();
        assert_eq!(entries.len(), 300);
        assert!(entries.iter().all(|entry| entry.identity.is_some()));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn half_megabyte_state_survives_worst_case_json_encoding() {
        let asset = PluginStateAsset::new(1, vec![255; 512 * 1024]).unwrap();
        let message = WorkerMessage::State { asset };
        let frame = encode_worker_message(&message).unwrap();
        assert_eq!(decode_worker_message(&frame).unwrap(), message);
        const { assert!(MAX_WORKER_MESSAGE_BYTES >= MAX_WORKER_STATE_BYTES * 4 + 1024) };
    }

    #[test]
    fn inspection_rejects_a_reparse_configured_root() {
        let root = temp_root();
        let target = root.join("target");
        let link = root.join("configured-link");
        fs::create_dir(&target).unwrap();
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&target, &link);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_dir(&target, &link);
        if link_result.is_ok() {
            let candidate = target.join("effect.vst3");
            fs::write(&candidate, pe_x64()).unwrap();
            assert_eq!(
                inspect_binary(&candidate, std::slice::from_ref(&link)),
                Err(InspectionError::OutsideConfiguredRoot)
            );
            remove_directory_link(&link);
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inspection_rejects_a_root_under_a_reparse_parent() {
        let root = temp_root();
        let target = root.join("target");
        let link = root.join("redirected-parent");
        let configured = link.join("allowed");
        fs::create_dir(&target).unwrap();
        fs::create_dir(target.join("allowed")).unwrap();
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&target, &link);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_dir(&target, &link);

        if link_result.is_ok() {
            let candidate = configured.join("effect.vst3");
            fs::write(&candidate, pe_x64()).unwrap();
            assert_eq!(
                inspect_binary(&candidate, std::slice::from_ref(&configured)),
                Err(InspectionError::OutsideConfiguredRoot)
            );
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn controlled_binary_inspection_propagates_cancel_during_read() {
        let root = temp_root();
        let candidate = root.join("effect.vst3");
        fs::write(&candidate, pe_x64()).unwrap();
        let cancelled = ScanControl::default_deadline();
        cancelled.cancel();
        assert_eq!(
            inspect_binary_with_control(
                &candidate,
                std::slice::from_ref(&root),
                Some(&cancelled),
                false
            ),
            Err(InspectionError::Cancelled)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_more_than_the_candidate_budget() {
        let root = temp_root();
        for index in 0..=MAX_SCAN_CANDIDATES {
            fs::write(root.join(format!("effect-{index}.vst3")), b"not inspected").unwrap();
        }
        assert_eq!(scan_directory(&root), Err(ScanError::TooManyCandidates));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn protected_worker_failures_never_choose_dry_fallback() {
        assert_eq!(
            WorkerFailurePolicy::new(true).on_failure(),
            WorkerFailureAction::Silence
        );
        assert_eq!(
            WorkerFailurePolicy::new(false).on_failure(),
            WorkerFailureAction::DryFallback
        );
    }

    #[test]
    fn plugin_state_is_versioned_and_integrity_checked() {
        let asset = PluginStateAsset::new(2, vec![1, 2, 3]).unwrap();
        assert_eq!(asset.verify_for_restore(2), Ok(&[1, 2, 3][..]));
        assert_eq!(
            asset.verify_for_restore(1),
            Err(StateError::VersionMismatch)
        );
        let mut corrupt = asset.clone();
        corrupt.bytes[0] = 9;
        assert_eq!(
            corrupt.verify_for_restore(2),
            Err(StateError::IntegrityMismatch)
        );
        assert_eq!(asset.verify_for_restore(0), Err(StateError::InvalidVersion));
        assert_eq!(PluginStateAsset::new(1, Vec::new()), Err(StateError::Empty));
        assert_eq!(
            PluginStateAsset::new(0, vec![1]),
            Err(StateError::InvalidVersion)
        );
    }

    #[test]
    fn state_restore_rejects_oversized_files() {
        let root = temp_root();
        let path = root.join("oversized.bin");
        fs::write(&path, vec![0u8; MAX_PLUGIN_STATE_BYTES + 1]).unwrap();
        assert_eq!(
            read_state_asset(&root, &path, 1, &"0".repeat(64)),
            Err(StateFileError::TooLarge)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn state_restore_verification_rejects_directly_constructed_oversized_assets() {
        let bytes = vec![0u8; MAX_PLUGIN_STATE_BYTES + 1];
        let sha256 = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let asset = PluginStateAsset {
            version: 1,
            bytes,
            sha256,
        };
        assert_eq!(asset.verify_for_restore(1), Err(StateError::TooLarge));
    }

    #[test]
    fn quarantine_failures_expire_after_the_ten_minute_window() {
        let start = Instant::now();
        let mut ledger = FailureLedger::new();
        ledger.record_failure_at(start);
        ledger.record_failure_at(start + Duration::from_secs(1));
        ledger.record_failure_at(start + Duration::from_secs(FAILURE_WINDOW.as_secs() + 1));
        assert_eq!(ledger.failures(), 1);
        assert!(!ledger.quarantined());
    }

    #[test]
    fn worker_supervisor_requires_vst3_x64_and_expires_heartbeats() {
        let identity = PluginIdentity {
            path: PathBuf::from("effect.vst3"),
            binary_path: PathBuf::from("effect.vst3"),
            format: PluginFormat::Vst3,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "0".repeat(64),
            metadata: Default::default(),
        };
        let now = Instant::now();
        let mut supervisor = WorkerSupervisor::new();
        assert_eq!(supervisor.start(&identity, now), Ok(()));
        assert_eq!(
            supervisor.start(&identity, now + Duration::from_secs(1)),
            Err(WorkerStartError::AlreadyRunning)
        );
        assert_eq!(
            supervisor.poll(now + WORKER_HEARTBEAT_TIMEOUT + Duration::from_millis(1)),
            WorkerState::Failed
        );
        assert_eq!(
            supervisor.failure_diagnostic().unwrap().last_failure,
            Some(WorkerFailureReason::HeartbeatTimeout)
        );
        assert!(!supervisor.heartbeat(now));
        supervisor.deliberate_retry();
        assert_eq!(supervisor.state(), WorkerState::Stopped);
    }

    #[test]
    fn worker_supervisor_uses_the_platform_vst2_boundary() {
        let identity = PluginIdentity {
            path: PathBuf::from("legacy.dll"),
            binary_path: PathBuf::from("legacy.dll"),
            format: PluginFormat::Vst2,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "0".repeat(64),
            metadata: Default::default(),
        };
        let mut supervisor = WorkerSupervisor::new();
        #[cfg(windows)]
        {
            assert_eq!(supervisor.start(&identity, Instant::now()), Ok(()));
            assert_eq!(supervisor.state(), WorkerState::Running);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(
                supervisor.start(&identity, Instant::now()),
                Err(WorkerStartError::Vst2AdapterUnavailable)
            );
            assert_eq!(supervisor.state(), WorkerState::Stopped);
        }
    }

    #[test]
    fn multi_bus_owner_rejects_the_legacy_vst2_boundary() {
        let identity = PluginIdentity {
            path: PathBuf::from("legacy.dll"),
            binary_path: PathBuf::from("legacy.dll"),
            format: PluginFormat::Vst2,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "0".repeat(64),
            metadata: Default::default(),
        };
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2, 1]).unwrap();
        let result = SupervisedWorkerProcess::spawn_multi_bus(
            std::env::current_exe().unwrap(),
            &identity,
            &layout,
            Instant::now(),
        );
        let error = match result {
            Ok(_) => panic!("VST2 must remain single-stream"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            WorkerProcessError::Protocol(message)
                if message == "VST2 workers support only the single-stream protocol"
        ));
    }

    #[test]
    fn editor_lifecycle_is_independent_of_processing_generation() {
        let mut editor = EditorLifecycle::new(42);
        assert_eq!(editor.state(), EditorState::Closed);
        assert_eq!(editor.processing_generation(), 42);
        assert_eq!(editor.close(), Err(EditorError::AlreadyClosed));

        editor.open().unwrap();
        assert_eq!(editor.open(), Err(EditorError::AlreadyOpen));
        editor.fail().unwrap();
        assert_eq!(editor.state(), EditorState::Failed);
        assert_eq!(editor.processing_generation(), 42);
        assert_eq!(editor.open(), Err(EditorError::RetryRequired));

        editor.retry().unwrap();
        editor.open().unwrap();
        editor.close().unwrap();
        assert_eq!(editor.state(), EditorState::Closed);
        assert_eq!(editor.processing_generation(), 42);
    }

    #[test]
    fn editor_failure_and_retry_are_deliberate_transitions() {
        let mut editor = EditorLifecycle::new(7);
        assert_eq!(editor.fail(), Err(EditorError::NotOpen));
        assert_eq!(editor.retry(), Err(EditorError::NotOpen));
        editor.open().unwrap();
        editor.fail().unwrap();
        editor.close().unwrap();
        assert_eq!(editor.retry(), Err(EditorError::NotOpen));
    }

    #[test]
    fn worker_supervisor_accepts_immediate_failures_and_quarantines_repeated_faults() {
        let identity = PluginIdentity {
            path: PathBuf::from("effect.vst3"),
            binary_path: PathBuf::from("effect.vst3"),
            format: PluginFormat::Vst3,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "0".repeat(64),
            metadata: Default::default(),
        };
        let start = Instant::now();
        let mut supervisor = WorkerSupervisor::new();
        for expected in [WorkerState::Failed, WorkerState::Failed] {
            assert_eq!(supervisor.start(&identity, start), Ok(()));
            assert_eq!(supervisor.record_failure(start), expected);
        }
        assert_eq!(supervisor.start(&identity, start), Ok(()));
        assert_eq!(supervisor.record_failure(start), WorkerState::Quarantined);
        assert_eq!(supervisor.record_failure(start), WorkerState::Quarantined);
        supervisor.deliberate_retry();
        assert_eq!(supervisor.state(), WorkerState::Stopped);
    }

    #[cfg(windows)]
    #[test]
    fn realtime_plugin_bridge_hands_off_without_callback_ipc() {
        use audiorouter_engine::RealtimePluginProcessor;
        let identity = PluginIdentity {
            path: PathBuf::from("fixture.vst3"),
            binary_path: PathBuf::from("fixture.vst3"),
            format: PluginFormat::Vst3,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "0".repeat(64),
            metadata: Default::default(),
        };
        let worker_executable = std::env::var_os("CARGO_BIN_EXE_audiorouter_plugin_worker")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("audiorouter-plugin-worker.exe")
            });
        let worker =
            SupervisedWorkerProcess::spawn(worker_executable, &identity, 1, Instant::now())
                .unwrap();
        let bridge = PluginRuntimeBridge::start(worker, 1, 128, 2).unwrap();
        let mut first = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
        first.channel_mut(0).unwrap().fill(0.25);
        bridge.process(&mut first);
        assert_eq!(first.channel(0).unwrap(), &[0.0; 128]);
        let mut received = false;
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(2));
            let mut next = audiorouter_engine::AudioBlock::new(1, 128).unwrap();
            next.channel_mut(0).unwrap().fill(0.5);
            bridge.process(&mut next);
            // The first answer plays when it is back before the call it is
            // due at; a late one is never played (it would break the constant
            // delay), so on a loaded machine the next answer, 0.5, is the
            // first one heard. Either proves the hand-off.
            let heard = next.channel(0).unwrap();
            if heard == [0.25; 128] || heard == [0.5; 128] {
                received = true;
                break;
            }
        }
        assert!(received, "worker result did not reach the realtime bridge");
        assert!(!bridge.failed());
        assert_eq!(bridge.health_state(), WorkerState::Running);
        assert_eq!(bridge.health_failure_count(), 0);
        let health = RealtimePluginProcessor::health(bridge.as_ref());
        assert_eq!(health.state, audiorouter_engine::PluginWorkerState::Running);
        assert_eq!(health.failure_count, 0);
    }

    #[test]
    fn worker_state_encoding_round_trips_every_variant() {
        for state in [
            WorkerState::Stopped,
            WorkerState::Running,
            WorkerState::Failed,
            WorkerState::Quarantined,
        ] {
            assert_eq!(decode_worker_state(encode_worker_state(state)), state);
        }
    }

    #[test]
    fn worker_failure_diagnostic_retains_the_verified_binary_identity() {
        let identity = PluginIdentity {
            path: PathBuf::from("C:/plugins/effect.vst3"),
            binary_path: PathBuf::from("C:/plugins/effect.vst3"),
            format: PluginFormat::Vst3,
            architecture: PeArchitecture::X64,
            file_bytes: 17,
            sha256: "a".repeat(64),
            metadata: Default::default(),
        };
        let now = Instant::now();
        let mut supervisor = WorkerSupervisor::new();
        assert_eq!(supervisor.failure_diagnostic(), None);
        supervisor.start(&identity, now).unwrap();
        supervisor.record_failure(now);
        let diagnostic = supervisor.failure_diagnostic().unwrap();
        assert_eq!(diagnostic.identity, identity);
        assert_eq!(diagnostic.failure_count, 1);
        assert!(!diagnostic.quarantined);
        assert_eq!(
            diagnostic.last_failure,
            Some(WorkerFailureReason::Immediate)
        );
    }

    #[test]
    fn bounded_frame_queue_returns_overflow_ownership_without_waiting() {
        let first = WorkerFrame::new(1, 10, 1, vec![0.0]).unwrap();
        let second = WorkerFrame::new(2, 10, 1, vec![0.1]).unwrap();
        let mut queue = BoundedFrameQueue::new(1);
        assert!(queue.push(first.clone()).is_ok());
        assert_eq!(queue.push(second.clone()), Err(second));
        assert_eq!(queue.overflow_count(), 1);
        assert_eq!(queue.pop(), Some(first));
        assert!(queue.is_empty());
    }

    #[test]
    fn state_assets_use_exclusive_safe_paths_and_verify_on_read() {
        let root = temp_root();
        let asset = PluginStateAsset::new(4, vec![7, 8, 9]).unwrap();
        let path = write_state_asset(&root, "plugin_state-1", &asset).unwrap();
        assert_eq!(
            read_state_asset(&root, &path, 4, &asset.sha256).unwrap(),
            asset
        );
        assert_eq!(
            read_state_asset(&root, &path, 4, &"00".repeat(32)),
            Err(StateFileError::InvalidState(StateError::IntegrityMismatch))
        );
        assert_eq!(
            write_state_asset(&root, "plugin_state-1", &asset),
            Err(StateFileError::Exists)
        );
        assert_eq!(
            write_state_asset(&root, "..\\escape", &asset),
            Err(StateFileError::InvalidAssetId)
        );

        let mut corrupted = asset.clone();
        corrupted.bytes[0] = 0;
        assert_eq!(
            write_state_asset(&root, "corrupted", &corrupted),
            Err(StateFileError::InvalidState(StateError::IntegrityMismatch))
        );

        fs::write(&path, [9_u8, 8, 7]).unwrap();
        assert_eq!(
            read_state_asset(&root, &path, 4, &asset.sha256),
            Err(StateFileError::InvalidState(StateError::IntegrityMismatch))
        );
        let link = root.join("state-link.bin");
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(&path, &link);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&path, &link);
        if link_result.is_ok() {
            assert_eq!(
                read_state_asset(&root, &link, 4, &asset.sha256),
                Err(StateFileError::OutsideRoot)
            );
            fs::remove_file(&link).unwrap();
        }
        let target_dir = root.join("state-target");
        fs::create_dir(&target_dir).unwrap();
        let nested_target = target_dir.join("nested.bin");
        fs::write(&nested_target, &asset.bytes).unwrap();
        let nested_link = root.join("state-directory-link");
        #[cfg(windows)]
        let nested_link_result = std::os::windows::fs::symlink_dir(&target_dir, &nested_link);
        #[cfg(unix)]
        let nested_link_result = std::os::unix::fs::symlink(&target_dir, &nested_link);
        if nested_link_result.is_ok() {
            let nested_path = nested_link.join("nested.bin");
            assert_eq!(
                read_state_asset(&root, &nested_path, 4, &asset.sha256),
                Err(StateFileError::OutsideRoot)
            );
            remove_directory_link(&nested_link);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn worker_executable_requires_an_absolute_regular_path() {
        assert!(validate_worker_executable(Path::new("worker.exe"))
            .unwrap_err()
            .contains("must be absolute"));
        let root = temp_root();
        let executable = root.join("worker.exe");
        fs::write(&executable, b"fixture").unwrap();
        assert_eq!(
            validate_worker_executable(&executable).unwrap(),
            executable.canonicalize().unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn worker_executable_rejects_a_reparse_point_ancestor() {
        let root = temp_root();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        let executable = target.join("worker.exe");
        fs::write(&executable, b"fixture").unwrap();
        let link = root.join("redirected");
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_dir(&target, &link);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&target, &link);
        if link_result.is_ok() {
            let redirected_executable = link.join("worker.exe");
            assert!(validate_worker_executable(&redirected_executable)
                .unwrap_err()
                .contains("reparse-point ancestor"));
            remove_directory_link(&link);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compatibility_requires_vst3_x64_identity() {
        let mut identity = PluginIdentity {
            path: PathBuf::from("effect.vst3"),
            binary_path: PathBuf::from("effect.vst3"),
            format: PluginFormat::Vst3,
            architecture: PeArchitecture::X64,
            file_bytes: 1,
            sha256: "0".repeat(64),
            metadata: Default::default(),
        };
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::SupportedVst3X64
        );
        identity.format = PluginFormat::Vst2;
        #[cfg(windows)]
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::SupportedVst2X64Gated
        );
        #[cfg(not(windows))]
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::UnsupportedFormat
        );
        // 32-bit plugins are supported since 2026-11-13 (own 32-bit worker).
        identity.architecture = PeArchitecture::X86;
        #[cfg(windows)]
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::SupportedVst2X86
        );
        identity.format = PluginFormat::Vst3;
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::SupportedVst3X86
        );
        identity.architecture = PeArchitecture::Arm64;
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::UnsupportedFormat
        );
        identity.format = PluginFormat::Unknown;
        assert_eq!(
            identity.compatibility(),
            PluginCompatibility::UnsupportedFormat
        );
    }

    #[test]
    fn parameter_events_are_bounded_finite_and_nonblocking() {
        let event = ParameterEvent::new(4, 0.5, 127).unwrap();
        assert_eq!(
            ParameterEvent::new(4, f32::NAN, 0),
            Err(ParameterEventError::NonFiniteValue)
        );
        assert_eq!(
            ParameterEvent::new(4, 1.1, 0),
            Err(ParameterEventError::ValueOutOfRange)
        );
        assert_eq!(
            ParameterEvent::new(4, 0.5, MAX_WORKER_FRAMES),
            Err(ParameterEventError::OffsetOutOfRange)
        );
        let mut queue = BoundedParameterQueue::new(1);
        assert!(queue.push(event).is_ok());
        assert_eq!(queue.push(event), Err(event));
        assert_eq!(queue.overflow_count(), 1);
        assert_eq!(queue.pop(), Some(event));
    }

    #[test]
    fn parameter_descriptors_are_bounded_and_normalized() {
        let descriptor = ParameterDescriptor::new(4, "Mix", 0.5, 0.0, 1.0).unwrap();
        let message = WorkerMessage::Parameters {
            descriptors: vec![descriptor.clone()],
        };
        assert_eq!(
            decode_worker_message(&encode_worker_message(&message).unwrap()).unwrap(),
            message
        );
        assert_eq!(
            ParameterDescriptor::new(4, "", 0.5, 0.0, 1.0),
            Err(ParameterDescriptorError::EmptyTitle)
        );
        assert_eq!(
            ParameterDescriptor::new(4, "Mix", 1.1, 0.0, 1.0),
            Err(ParameterDescriptorError::InvalidRange)
        );
        let duplicate = WorkerMessage::Parameters {
            descriptors: vec![descriptor.clone(), descriptor],
        };
        assert_eq!(
            encode_worker_message(&duplicate),
            Err(WorkerMessageError::InvalidParameterDescriptor(
                ParameterDescriptorError::DuplicateId
            ))
        );
    }

    #[test]
    fn queue_constructors_cap_requested_capacity_before_allocation() {
        assert_eq!(
            BoundedFrameQueue::new(usize::MAX).capacity,
            MAX_WORKER_FRAMES
        );
        assert_eq!(
            BoundedParameterQueue::new(usize::MAX).capacity,
            MAX_PARAMETER_EVENTS
        );
    }

    #[test]
    fn worker_messages_round_trip_and_revalidate_audio_payloads() {
        let message = WorkerMessage::Process {
            frame: WorkerFrame::new(7, 100, 2, vec![0.25, -0.25, 0.0, 0.1]).unwrap(),
            parameters: vec![ParameterEvent::new(3, 0.75, 1).unwrap()],
        };
        let encoded = encode_worker_message(&message).unwrap();
        assert_eq!(decode_worker_message(&encoded).unwrap(), message);

        let mut invalid = Vec::new();
        let payload = serde_json::to_vec(&WorkerMessage::Process {
            frame: WorkerFrame {
                sequence: 7,
                deadline_tick: 100,
                channels: 3,
                samples: vec![0.0, 0.0, 0.0],
            },
            parameters: Vec::new(),
        })
        .unwrap();
        invalid.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        invalid.extend_from_slice(&payload);
        assert!(matches!(
            decode_worker_message(&invalid),
            Err(WorkerMessageError::InvalidFrame(
                WorkerFrameError::InvalidChannels
            ))
        ));
    }

    #[test]
    fn vst3_unit_metadata_round_trips_and_rejects_duplicate_or_unbounded_units() {
        let message = WorkerMessage::Programs {
            programs: vec![ProgramDescriptor::new(0, "Init").unwrap()],
            units: vec![Vst3UnitDescriptor {
                id: 0,
                parent_id: -1,
                name: "Root".into(),
                program_list_id: Some(1),
                program_count: 1,
                programs: vec![ProgramDescriptor::new(0, "Init").unwrap()],
            }],
        };
        let encoded = encode_worker_message(&message).unwrap();
        assert_eq!(decode_worker_message(&encoded).unwrap(), message);

        let duplicate = WorkerMessage::Programs {
            programs: Vec::new(),
            units: vec![
                Vst3UnitDescriptor {
                    id: 0,
                    parent_id: -1,
                    name: "Root".into(),
                    program_list_id: None,
                    program_count: 0,
                    programs: Vec::new(),
                },
                Vst3UnitDescriptor {
                    id: 0,
                    parent_id: -1,
                    name: "Duplicate".into(),
                    program_list_id: None,
                    program_count: 0,
                    programs: Vec::new(),
                },
            ],
        };
        assert_eq!(
            encode_worker_message(&duplicate),
            Err(WorkerMessageError::InvalidProgram)
        );

        let too_many_programs = WorkerMessage::Programs {
            programs: Vec::new(),
            units: vec![Vst3UnitDescriptor {
                id: 0,
                parent_id: -1,
                name: "Root".into(),
                program_list_id: Some(1),
                program_count: (MAX_PROGRAMS + 1) as u32,
                programs: Vec::new(),
            }],
        };
        assert_eq!(
            encode_worker_message(&too_many_programs),
            Err(WorkerMessageError::InvalidProgram)
        );
    }

    #[test]
    fn multi_bus_worker_messages_round_trip_and_reject_misaligned_buses() {
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
        let message = WorkerMessage::ProcessBuses {
            layout: layout.clone(),
            frames: vec![
                WorkerFrame::new(7, 100, 2, vec![0.25, -0.25, 0.0, 0.1]).unwrap(),
                WorkerFrame::new(7, 100, 1, vec![0.5, 0.6]).unwrap(),
            ],
            parameters: vec![ParameterEvent::new(3, 0.75, 1).unwrap()],
        };
        let encoded = encode_worker_message(&message).unwrap();
        assert_eq!(decode_worker_message(&encoded).unwrap(), message);

        let processed = WorkerMessage::ProcessedBuses {
            layout,
            frames: vec![WorkerFrame::new(7, 100, 2, vec![0.1, 0.2, 0.3, 0.4]).unwrap()],
        };
        assert_eq!(
            decode_worker_message(&encode_worker_message(&processed).unwrap()).unwrap(),
            processed
        );

        let misaligned = WorkerMessage::ProcessBuses {
            layout: WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap(),
            frames: vec![
                WorkerFrame::new(7, 100, 2, vec![0.0, 0.0, 0.0, 0.0]).unwrap(),
                WorkerFrame::new(8, 100, 1, vec![0.0, 0.0]).unwrap(),
            ],
            parameters: Vec::new(),
        };
        assert_eq!(
            encode_worker_message(&misaligned),
            Err(WorkerMessageError::InvalidBusFrames(
                WorkerAudioBusFramesError::IdentityMismatch
            ))
        );
    }

    #[test]
    fn multi_bus_session_binds_layout_and_accepts_one_coherent_quantum() {
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
        let mut session = WorkerBusSession::new("a".repeat(64), layout.clone()).unwrap();
        let hello = WorkerMessage::HelloBuses {
            protocol_version: WORKER_PROTOCOL_VERSION,
            plugin_sha256: "a".repeat(64),
            layout: layout.clone(),
        };
        assert_eq!(session.accept(&hello, 0).unwrap(), None);
        assert_eq!(session.state(), WorkerSessionState::AwaitingReady);
        assert_eq!(session.accept(&WorkerMessage::Ready, 0).unwrap(), None);
        let frames = session
            .accept(
                &WorkerMessage::ProcessBuses {
                    layout,
                    frames: vec![
                        WorkerFrame::new(1, 100, 2, vec![0.0, 0.1]).unwrap(),
                        WorkerFrame::new(1, 100, 1, vec![0.2]).unwrap(),
                    ],
                    parameters: Vec::new(),
                },
                0,
            )
            .unwrap()
            .unwrap();
        assert_eq!(frames.sequence(), 1);
        assert_eq!(frames.frame_count(), 1);
        assert_eq!(session.state(), WorkerSessionState::Active);
    }

    #[test]
    fn multi_bus_session_requires_matching_result_and_expires_missing_work() {
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
        let mut session = WorkerBusSession::new("a".repeat(64), layout.clone()).unwrap();
        session
            .accept(
                &WorkerMessage::HelloBuses {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                    plugin_sha256: "a".repeat(64),
                    layout: layout.clone(),
                },
                0,
            )
            .unwrap();
        session.accept(&WorkerMessage::Ready, 0).unwrap();
        session
            .accept(
                &WorkerMessage::ProcessBuses {
                    layout: layout.clone(),
                    frames: vec![
                        WorkerFrame::new(4, 100, 2, vec![0.0, 0.1]).unwrap(),
                        WorkerFrame::new(4, 100, 1, vec![0.2]).unwrap(),
                    ],
                    parameters: Vec::new(),
                },
                0,
            )
            .unwrap();

        let wrong_identity = WorkerMessage::ProcessedBuses {
            layout: layout.clone(),
            frames: vec![WorkerFrame::new(5, 100, 2, vec![0.3, 0.4]).unwrap()],
        };
        assert_eq!(
            session.accept_result(&wrong_identity),
            Err(WorkerSessionError::BusResultMismatch)
        );
        assert_eq!(
            session.accept_result(&wrong_identity),
            Err(WorkerSessionError::NoPendingBusResult)
        );

        session
            .accept(
                &WorkerMessage::ProcessBuses {
                    layout: layout.clone(),
                    frames: vec![
                        WorkerFrame::new(6, 200, 2, vec![0.0, 0.1]).unwrap(),
                        WorkerFrame::new(6, 200, 1, vec![0.2]).unwrap(),
                    ],
                    parameters: Vec::new(),
                },
                0,
            )
            .unwrap();
        assert!(!session.expire_pending_result(200));
        assert!(session.expire_pending_result(201));
        assert_eq!(
            session.accept_result(&WorkerMessage::ProcessedBuses {
                layout,
                frames: vec![WorkerFrame::new(6, 200, 2, vec![0.3, 0.4]).unwrap()],
            }),
            Err(WorkerSessionError::NoPendingBusResult)
        );
    }

    #[test]
    fn editor_parent_authorization_is_bounded_and_bound_to_owner() {
        let issuer = EditorParentAuthorizationIssuer::from_key([9; 32]);
        let authorization = issuer.issue(0x1234, 42).unwrap();
        assert_eq!(authorization.parent_window(), 0x1234);
        assert_eq!(authorization.owner_process_id(), 42);
        assert_ne!(
            authorization.token,
            EditorParentAuthorizationIssuer::from_key([8; 32])
                .issue(0x1234, 42)
                .unwrap()
                .token
        );

        assert!(matches!(
            issuer.issue(0, 42),
            Err(WorkerMessageError::InvalidEditor)
        ));
        assert!(matches!(
            issuer.issue(0x1234, 0),
            Err(WorkerMessageError::InvalidEditor)
        ));

        let message = WorkerMessage::EditorOpen {
            parent_window: authorization.parent_window,
            parent_process_id: authorization.owner_process_id,
            authorization_token: authorization.token,
        };
        let encoded = encode_worker_message(&message).unwrap();
        assert_eq!(decode_worker_message(&encoded).unwrap(), message);
    }

    #[test]
    fn worker_parameter_offsets_cannot_escape_the_current_frame() {
        let inline = WorkerMessage::Process {
            frame: WorkerFrame::new(1, 100, 1, vec![0.0; 4]).unwrap(),
            parameters: vec![ParameterEvent::new(1, 0.5, 4).unwrap()],
        };
        assert!(matches!(
            validate_worker_message(&inline),
            Err(WorkerMessageError::InvalidParameter(
                ParameterEventError::OffsetOutOfRange
            ))
        ));
        let shared = WorkerMessage::ProcessShared {
            sequence: 1,
            deadline_tick: 100,
            channels: 1,
            frames: 4,
            parameters: vec![ParameterEvent::new(1, 0.5, 4).unwrap()],
        };
        assert!(matches!(
            validate_worker_message(&shared),
            Err(WorkerMessageError::InvalidParameter(
                ParameterEventError::OffsetOutOfRange
            ))
        ));
    }

    #[test]
    fn midi_events_are_bounded_channel_voice_messages_inside_the_block() {
        assert_eq!(
            MidiEvent::new(0, 0x90, 60, 100),
            Ok(MidiEvent {
                sample_offset: 0,
                status: 0x90,
                data1: 60,
                data2: 100
            })
        );
        assert_eq!(
            MidiEvent::new(0, 0xF8, 0, 0),
            Err(MidiEventError::NotChannelVoice)
        );
        assert_eq!(
            MidiEvent::new(0, 0x7F, 0, 0),
            Err(MidiEventError::NotChannelVoice)
        );
        assert_eq!(
            MidiEvent::new(0, 0x90, 128, 0),
            Err(MidiEventError::DataByteOutOfRange)
        );
        assert_eq!(
            MidiEvent::new(MAX_WORKER_FRAMES as u32, 0x90, 60, 1),
            Err(MidiEventError::OffsetOutOfRange)
        );
        let message = |events: Vec<MidiEvent>| WorkerMessage::Midi { events };
        assert!(
            validate_worker_message(&message(vec![MidiEvent::new(3, 0x90, 60, 90).unwrap()]))
                .is_ok()
        );
        // A forged event past the protocol-wide block bound is refused.
        let forged = MidiEvent {
            sample_offset: MAX_WORKER_FRAMES as u32,
            status: 0x90,
            data1: 60,
            data2: 90,
        };
        assert_eq!(
            validate_worker_message(&message(vec![forged])),
            Err(WorkerMessageError::InvalidMidi(
                MidiEventError::OffsetOutOfRange
            ))
        );
        let crowd = vec![MidiEvent::new(0, 0x90, 60, 90).unwrap(); MAX_MIDI_EVENTS_PER_BLOCK + 1];
        assert_eq!(
            validate_worker_message(&message(crowd)),
            Err(WorkerMessageError::InvalidMidi(MidiEventError::TooMany))
        );
        // The check a worker applies against the real length of its block.
        let late = [MidiEvent::new(4, 0x90, 60, 90).unwrap()];
        assert_eq!(
            validate_midi_events_for_frame(&late, 4),
            Err(WorkerMessageError::InvalidMidi(
                MidiEventError::OffsetOutOfRange
            ))
        );
    }

    #[test]
    fn midi_message_round_trips_and_a_session_accepts_it_while_active() {
        let message = WorkerMessage::Midi {
            events: vec![
                MidiEvent::new(10, 0x90, 64, 80).unwrap(),
                MidiEvent::new(90, 0x80, 64, 0).unwrap(),
            ],
        };
        let decoded = decode_worker_message(&encode_worker_message(&message).unwrap()).unwrap();
        assert_eq!(decoded, message);
        let mut session = WorkerSession::new("0".repeat(64), 2).unwrap();
        session.hello_sent().unwrap();
        session.accept(&WorkerMessage::Ready, 0).unwrap();
        assert_eq!(session.accept(&message, 0), Ok(None));
    }

    #[test]
    fn worker_messages_reject_truncated_and_oversized_frames() {
        assert_eq!(
            decode_worker_message(&[]),
            Err(WorkerMessageError::TooShort)
        );
        let mut oversized = Vec::new();
        oversized.extend_from_slice(&((MAX_WORKER_MESSAGE_BYTES as u32) + 1).to_le_bytes());
        assert!(matches!(
            decode_worker_message(&oversized),
            Err(WorkerMessageError::TooLarge { .. })
        ));
        assert_eq!(
            encode_worker_message(&WorkerMessage::Failure {
                code: "x".repeat(MAX_WORKER_FAILURE_CODE_BYTES + 1),
            }),
            Err(WorkerMessageError::InvalidFailureCode)
        );
    }

    #[test]
    fn worker_state_messages_require_bounded_integrity_checked_assets() {
        let asset = PluginStateAsset::new(4, vec![7, 8, 9]).unwrap();
        let message = WorkerMessage::StateRestore {
            asset: asset.clone(),
        };
        assert_eq!(
            decode_worker_message(&encode_worker_message(&message).unwrap()).unwrap(),
            message
        );
        let oversized = PluginStateAsset {
            version: 4,
            bytes: vec![0; MAX_WORKER_STATE_BYTES + 1],
            sha256: "0".repeat(64),
        };
        assert_eq!(
            encode_worker_message(&WorkerMessage::StateRestore { asset: oversized }),
            Err(WorkerMessageError::InvalidState)
        );
        let invalid_version = PluginStateAsset {
            version: 0,
            bytes: vec![1],
            sha256: Sha256::digest([1u8])
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        };
        assert_eq!(
            encode_worker_message(&WorkerMessage::StateRestore {
                asset: invalid_version,
            }),
            Err(WorkerMessageError::InvalidState)
        );
        let mut corrupt = asset;
        corrupt.sha256 = "0".repeat(64);
        assert_eq!(
            encode_worker_message(&WorkerMessage::State { asset: corrupt }),
            Err(WorkerMessageError::InvalidState)
        );
    }

    #[test]
    fn worker_stream_helpers_handle_fragmented_reads_and_flush_writes() {
        let message = WorkerMessage::Ready;
        let mut encoded = Cursor::new(Vec::new());
        write_worker_message(&mut encoded, &message).unwrap();
        let mut reader = ChunkedReader {
            bytes: encoded.into_inner(),
            offset: 0,
            chunk_size: 1,
        };
        assert_eq!(read_worker_message(&mut reader).unwrap(), message);
    }

    #[test]
    fn worker_frames_larger_than_one_read_step_survive_short_reads() {
        // 300 KiB of state: several read steps, so the buffer is extended
        // between reads. Chunk sizes straddle the 64 KiB step boundary.
        let bytes: Vec<u8> = (0..300 * 1024)
            .map(|index| (index * 7 % 251) as u8)
            .collect();
        let message = WorkerMessage::StateRestore {
            asset: PluginStateAsset::new(1, bytes).unwrap(),
        };
        let frame = encode_worker_message(&message).unwrap();
        assert!(frame.len() > 2 * WORKER_READ_STEP_BYTES);
        for chunk_size in [
            1_usize << 12,
            WORKER_READ_STEP_BYTES - 1,
            WORKER_READ_STEP_BYTES + 1,
        ] {
            let mut reader = ChunkedReader {
                bytes: frame.clone(),
                offset: 0,
                chunk_size,
            };
            assert_eq!(
                read_worker_message(&mut reader).unwrap(),
                message,
                "chunk size {chunk_size}"
            );
        }
        // A stream that ends inside a later step is a clean error, not a
        // truncated decode.
        let mut reader = ChunkedReader {
            bytes: frame[..frame.len() - 1].to_vec(),
            offset: 0,
            chunk_size: 10_000,
        };
        assert!(matches!(
            read_worker_message(&mut reader),
            Err(WorkerMessageError::Io(message)) if message.contains("fill whole buffer")
        ));
    }

    #[test]
    fn the_largest_process_frame_fits_the_retained_scratch_buffer() {
        // Eight channels (the bus-layout maximum) of 2048 frames, each sample
        // the longest shortest-form f32 text, plus the most parameter events.
        // If this ever exceeds the retained size the reader would free and
        // reallocate its buffer on every block.
        let sample = -f32::MIN_POSITIVE;
        let layout = WorkerAudioBusLayout::new(&[2, 2, 2, 2], &[2, 2, 2, 2]).unwrap();
        let frames: Vec<WorkerFrame> = (0..4)
            .map(|_| WorkerFrame::new(u64::MAX, u64::MAX, 2, vec![sample; 2 * MAX_WORKER_FRAMES]))
            .collect::<Result<_, _>>()
            .unwrap();
        let parameters: Vec<ParameterEvent> = (0..MAX_PARAMETER_EVENTS)
            .map(|index| ParameterEvent {
                parameter_id: u32::MAX,
                normalized_value: 0.123_456_79,
                sample_offset: index % MAX_WORKER_FRAMES,
            })
            .collect();
        let message = WorkerMessage::ProcessBuses {
            layout,
            frames,
            parameters,
        };
        let frame = encode_worker_message(&message).unwrap();
        assert!(
            frame.len() - 4 <= WORKER_SCRATCH_RETAIN_BYTES,
            "a legitimate process frame of {} bytes exceeds the {}-byte retained scratch buffer",
            frame.len() - 4,
            WORKER_SCRATCH_RETAIN_BYTES
        );
        let mut stream = frame.clone();
        stream.extend_from_slice(&frame);
        let mut cursor = Cursor::new(stream);
        let mut scratch = Vec::new();
        assert_eq!(
            read_worker_message_into(&mut cursor, &mut scratch).unwrap(),
            message
        );
        let pointer = scratch.as_ptr();
        assert_eq!(
            read_worker_message_into(&mut cursor, &mut scratch).unwrap(),
            message
        );
        assert_eq!(scratch.as_ptr(), pointer, "the buffer was reallocated");
    }

    #[test]
    fn worker_response_reader_has_a_bounded_wait() {
        let (_sender, receiver) = mpsc::sync_channel(1);
        let started = Instant::now();
        let result = receive_worker_message(&receiver, Duration::from_millis(5));
        assert!(
            matches!(result, Err(WorkerMessageError::Io(message)) if message.contains("timed out"))
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn worker_hello_validates_negotiated_capabilities() {
        let valid = WorkerMessage::Hello {
            protocol_version: WORKER_PROTOCOL_VERSION,
            plugin_sha256: "a".repeat(64),
            channels: 2,
        };
        assert_eq!(
            decode_worker_message(&encode_worker_message(&valid).unwrap()),
            Ok(valid)
        );

        for message in [
            WorkerMessage::Hello {
                protocol_version: WORKER_PROTOCOL_VERSION + 1,
                plugin_sha256: "a".repeat(64),
                channels: 2,
            },
            WorkerMessage::Hello {
                protocol_version: WORKER_PROTOCOL_VERSION,
                plugin_sha256: "not-a-hash".into(),
                channels: 2,
            },
            WorkerMessage::Hello {
                protocol_version: WORKER_PROTOCOL_VERSION,
                plugin_sha256: "a".repeat(64),
                channels: 4,
            },
        ] {
            assert!(encode_worker_message(&message).is_err());
        }
        let failure = WorkerMessage::Failure {
            code: String::new(),
        };
        assert!(encode_worker_message(&failure).is_err());
    }

    #[test]
    fn worker_session_requires_handshake_identity_and_monotonic_frames() {
        let hash = "b".repeat(64);
        let frame = WorkerFrame::new(1, 20, 2, vec![0.0, 0.1]).unwrap();
        let mut session = WorkerSession::new(&hash, 2).unwrap();
        assert_eq!(session.state(), WorkerSessionState::AwaitingHello);
        assert_eq!(
            session.accept(
                &WorkerMessage::Hello {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                    plugin_sha256: "c".repeat(64),
                    channels: 2,
                },
                0,
            ),
            Err(WorkerSessionError::IdentityMismatch)
        );
        assert_eq!(
            session.accept(
                &WorkerMessage::Hello {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                    plugin_sha256: hash,
                    channels: 2,
                },
                0,
            ),
            Ok(None)
        );
        assert_eq!(session.accept(&WorkerMessage::Ready, 0), Ok(None));
        assert_eq!(session.state(), WorkerSessionState::Active);
        assert_eq!(
            session.accept(
                &WorkerMessage::Process {
                    frame: frame.clone(),
                    parameters: Vec::new(),
                },
                10,
            ),
            Ok(Some(frame.clone()))
        );
        assert_eq!(
            session.accept(
                &WorkerMessage::Process {
                    frame,
                    parameters: Vec::new(),
                },
                10,
            ),
            Err(WorkerSessionError::Frame(
                WorkerFrameError::SequenceRegression
            ))
        );
        assert_eq!(session.accept(&WorkerMessage::Shutdown, 10), Ok(None));
        assert_eq!(session.state(), WorkerSessionState::Closed);
    }

    #[test]
    fn worker_session_retains_dynamic_latency_at_one_sample_rate() {
        let hash = "d".repeat(64);
        let mut session = WorkerSession::new(hash.clone(), 2).unwrap();
        session
            .accept(
                &WorkerMessage::Hello {
                    protocol_version: WORKER_PROTOCOL_VERSION,
                    plugin_sha256: hash,
                    channels: 2,
                },
                0,
            )
            .unwrap();
        session.accept(&WorkerMessage::Ready, 0).unwrap();

        let first = WorkerLatency::new(128, 48_000).unwrap();
        let updated = WorkerLatency::new(256, 48_000).unwrap();
        session.accept(&WorkerMessage::Latency(first), 1).unwrap();
        assert_eq!(session.latency(), Some(first));
        session.accept(&WorkerMessage::Latency(updated), 2).unwrap();
        assert_eq!(session.latency(), Some(updated));
        assert_eq!(
            session.accept(
                &WorkerMessage::Latency(WorkerLatency::new(256, 44_100).unwrap()),
                3,
            ),
            Err(WorkerSessionError::InvalidLatency)
        );
        assert_eq!(session.latency(), Some(updated));
    }

    #[test]
    fn worker_latency_reports_bounded_sample_rate_and_dynamic_updates() {
        let first = WorkerLatency::new(240, 48_000).unwrap();
        assert!((first.milliseconds() - 5.0).abs() < f32::EPSILON);
        assert_eq!(first.total_samples_with_pipeline(480), Ok(720));
        assert_eq!(
            first.total_samples_with_pipeline(480_000),
            Err(WorkerMessageError::InvalidLatency)
        );
        assert_eq!(
            first.total_samples_with_pipeline(u32::MAX),
            Err(WorkerMessageError::InvalidLatency)
        );
        let encoded = encode_worker_message(&WorkerMessage::Latency(first)).unwrap();
        assert_eq!(
            decode_worker_message(&encoded).unwrap(),
            WorkerMessage::Latency(first)
        );

        assert_eq!(
            WorkerLatency::new(0, 7_999),
            Err(WorkerMessageError::InvalidLatency)
        );
        assert_eq!(
            WorkerLatency::new(480_001, 48_000),
            Err(WorkerMessageError::InvalidLatency)
        );
        assert!(WorkerLatency::new(1, MIN_WORKER_SAMPLE_RATE_HZ).is_ok());
        assert!(WorkerLatency::new(1, MAX_WORKER_SAMPLE_RATE_HZ).is_ok());
        assert_eq!(
            WorkerLatency::new(1, MIN_WORKER_SAMPLE_RATE_HZ - 1),
            Err(WorkerMessageError::InvalidLatency)
        );
        assert_eq!(
            WorkerLatency::new(1, MAX_WORKER_SAMPLE_RATE_HZ + 1),
            Err(WorkerMessageError::InvalidLatency)
        );
    }

    #[test]
    fn shared_audio_layout_round_trips_and_rejects_corruption() {
        let layout = SharedAudioLayout::new(2).unwrap();
        let frame = WorkerFrame::new(9, 100, 2, vec![0.25, -0.5, 1.0, 0.0]).unwrap();
        let mut slot = vec![0u8; layout.buffer_len()];
        layout.write(&mut slot, &frame).unwrap();
        assert_eq!(layout.read(&slot).unwrap(), frame);
        let mut samples = [0.0; 4];
        assert_eq!(
            layout.read_into(&slot, &mut samples).unwrap(),
            SharedAudioMetadata {
                sequence: 9,
                deadline_tick: 100,
                channels: 2,
                frames: 2
            }
        );
        assert_eq!(&samples, &frame.samples[..]);
        slot[0] = b'X';
        assert_eq!(layout.read(&slot), Err(SharedAudioError::InvalidMagic));
        assert_eq!(
            layout.write(&mut slot[..31], &frame),
            Err(SharedAudioError::BufferTooSmall)
        );
    }

    #[test]
    fn shared_audio_region_is_reopenable_and_refuses_relative_paths() {
        let layout = SharedAudioLayout::new(1).unwrap();
        let path =
            std::env::temp_dir().join(format!("audiorouter-shared-audio-{}", std::process::id()));
        let _ = fs::remove_file(&path);
        let frame = WorkerFrame::new(4, 90, 1, vec![0.125, -0.25]).unwrap();
        let mut writer = SharedAudioRegion::create(&path, layout).unwrap();
        assert!(matches!(writer.read(), Err(SharedAudioError::Empty)));
        writer.write(&frame).unwrap();
        writer.flush().unwrap();
        assert_eq!(
            writer.write(&frame),
            Err(SharedAudioError::SequenceRegression)
        );
        drop(writer);
        let reader = SharedAudioRegion::open(&path, layout).unwrap();
        assert_eq!(reader.read().unwrap(), frame);
        let mut samples = [0.0; 2];
        assert_eq!(reader.read_into(&mut samples).unwrap().frames, 2);
        assert_eq!(&samples, &frame.samples[..]);
        assert!(matches!(
            SharedAudioRegion::open("relative-slot", layout),
            Err(SharedAudioError::InvalidPath)
        ));
        drop(reader);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn shared_audio_region_keeps_the_previous_frame_after_invalid_write() {
        let layout = SharedAudioLayout::new(1).unwrap();
        let path = temp_root().join("invalid-write-slot");
        let mut writer = SharedAudioRegion::create(&path, layout).unwrap();
        let frame = WorkerFrame::new(1, 90, 1, vec![0.125; 128]).unwrap();
        writer.write(&frame).unwrap();
        let mut invalid = frame.clone();
        invalid.sequence = 2;
        invalid.samples[0] = f32::NAN;
        assert!(matches!(
            writer.write(&invalid),
            Err(SharedAudioError::InvalidFrame(_))
        ));
        assert_eq!(writer.read().unwrap(), frame);
        drop(writer);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn shared_audio_region_concurrent_reads_never_accept_mixed_frames() {
        let layout = SharedAudioLayout::new(2).unwrap();
        let path = temp_root().join("concurrent-slot");
        let mut writer = SharedAudioRegion::create(&path, layout).unwrap();
        let reader = SharedAudioRegion::open(&path, layout).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let writer_barrier = barrier.clone();
        let thread = std::thread::spawn(move || {
            writer_barrier.wait();
            for sequence in 1..=10_000 {
                let frame = WorkerFrame::new(
                    sequence,
                    sequence * 2,
                    2,
                    vec![sequence as f32; MAX_WORKER_FRAMES * 2],
                )
                .unwrap();
                writer.write(&frame).unwrap();
            }
        });
        barrier.wait();
        let mut samples = vec![0.0; MAX_WORKER_FRAMES * 2];
        for _ in 0..10_000 {
            match reader.read_into(&mut samples) {
                Ok(metadata) => {
                    assert_eq!(metadata.deadline_tick, metadata.sequence * 2);
                    assert_eq!(metadata.frames, MAX_WORKER_FRAMES);
                    assert!(samples
                        .iter()
                        .all(|sample| *sample == metadata.sequence as f32));
                }
                Err(
                    SharedAudioError::Empty | SharedAudioError::Busy | SharedAudioError::TornRead,
                ) => {}
                Err(error) => panic!("unexpected shared slot error: {error:?}"),
            }
        }
        thread.join().unwrap();
        assert_eq!(reader.read().unwrap().sequence, 10_000);
        drop(reader);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn shared_audio_region_rejects_a_reparse_point_parent() {
        let layout = SharedAudioLayout::new(1).unwrap();
        let root = temp_root();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        let link = root.join("redirected");
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_dir(&target, &link);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&target, &link);
        if link_result.is_ok() {
            let path = link.join("slot");
            assert!(matches!(
                SharedAudioRegion::create(&path, layout),
                Err(SharedAudioError::InvalidPath)
            ));
            remove_directory_link(&link);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_audio_transport_exchanges_input_and_output_slots() {
        let layout = SharedAudioLayout::new(2).unwrap();
        let stem = format!("audiorouter-shared-transport-{}", std::process::id());
        let input_path = std::env::temp_dir().join(format!("{}-input", stem));
        let output_path = std::env::temp_dir().join(format!("{}-output", stem));
        let _ = fs::remove_file(&input_path);
        let _ = fs::remove_file(&output_path);

        fs::write(&output_path, b"occupied").unwrap();
        assert!(matches!(
            SharedAudioTransport::create(&input_path, &output_path, layout),
            Err(SharedAudioError::Exists)
        ));
        assert!(!input_path.exists());
        fs::remove_file(&output_path).unwrap();

        let mut host = SharedAudioTransport::create(&input_path, &output_path, layout).unwrap();
        let mut worker = SharedAudioTransport::open(&input_path, &output_path, layout).unwrap();
        let input = WorkerFrame::new(1, 100, 2, vec![0.25, -0.25, 0.0, 0.1]).unwrap();
        host.write_input(&input).unwrap();

        let mut input_samples = [0.0; 4];
        let input_metadata = worker.read_input_into(&mut input_samples).unwrap();
        assert_eq!(input_metadata.sequence, input.sequence);
        assert_eq!(&input_samples, &input.samples[..]);

        let output = WorkerFrame::new(1, 100, 2, vec![0.5, -0.5, 0.0, 0.2]).unwrap();
        worker.write_output(&output).unwrap();
        let mut output_samples = [0.0; 4];
        let output_metadata = host.read_output_into(&mut output_samples).unwrap();
        assert_eq!(output_metadata.sequence, output.sequence);
        assert_eq!(&output_samples, &output.samples[..]);

        assert!(matches!(
            SharedAudioTransport::create(&input_path, &input_path, layout),
            Err(SharedAudioError::AliasedPaths)
        ));
        let hard_link = std::env::temp_dir().join(format!("{}-alias", stem));
        let _ = fs::remove_file(&hard_link);
        if fs::hard_link(&input_path, &hard_link).is_ok() {
            assert!(matches!(
                SharedAudioTransport::open(&input_path, &hard_link, layout),
                Err(SharedAudioError::AliasedPaths)
            ));
            fs::remove_file(&hard_link).unwrap();
        }
        drop(worker);
        drop(host);
        fs::remove_file(input_path).unwrap();
        fs::remove_file(output_path).unwrap();
    }

    #[test]
    fn shared_audio_bus_transport_requires_all_slots_and_round_trips_buses() {
        let root = temp_root();
        let input_paths = vec![root.join("input-main"), root.join("input-sidechain")];
        let output_paths = vec![root.join("output-main")];
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
        let mut host =
            SharedAudioBusTransport::create(&input_paths, &output_paths, layout.clone()).unwrap();
        let mut worker =
            SharedAudioBusTransport::open(&input_paths, &output_paths, layout.clone()).unwrap();

        assert_eq!(worker.read_input(), Err(SharedAudioBusError::MissingBus));
        let input_frames = layout
            .input_frames(vec![
                WorkerFrame::new(1, 100, 2, vec![0.1, 0.2]).unwrap(),
                WorkerFrame::new(1, 100, 1, vec![0.3]).unwrap(),
            ])
            .unwrap();
        host.write_input(&input_frames).unwrap();
        assert_eq!(worker.read_input().unwrap(), input_frames);

        let output_frames = layout
            .output_frames(vec![WorkerFrame::new(1, 100, 2, vec![0.4, 0.5]).unwrap()])
            .unwrap();
        worker.write_output(&output_frames).unwrap();
        assert_eq!(host.read_output().unwrap(), output_frames);

        let aliased = vec![root.join("alias")];
        assert!(matches!(
            SharedAudioBusTransport::create(&aliased, &aliased, layout.clone()),
            Err(SharedAudioBusError::AliasedPaths)
        ));
        let hard_link = root.join("input-alias");
        fs::hard_link(&input_paths[0], &hard_link).unwrap();
        let aliased_inputs = vec![input_paths[0].clone(), hard_link.clone()];
        assert!(matches!(
            SharedAudioBusTransport::open(&aliased_inputs, &output_paths, layout.clone()),
            Err(SharedAudioBusError::AliasedPaths)
        ));
        fs::remove_file(hard_link).unwrap();
        drop(worker);
        drop(host);
        for path in input_paths.iter().chain(output_paths.iter()) {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn worker_audio_bus_layout_accepts_bounded_main_and_sidechain_buses() {
        let layout = WorkerAudioBusLayout::new(&[2, 1, 2], &[2]).unwrap();
        assert_eq!(layout.input_buses(), &[2, 1, 2]);
        assert_eq!(layout.output_buses(), &[2]);
        assert!(layout.has_sidechain());
        assert_eq!(layout.total_input_channels(), 5);
        assert_eq!(layout.total_output_channels(), 2);
    }

    #[test]
    fn engine_adapter_stages_validated_bus_result_without_allocating_storage() {
        let layout = WorkerAudioBusLayout::new(&[2], &[2, 1]).unwrap();
        let frames = layout
            .output_frames(vec![
                WorkerFrame::new(4, 100, 2, vec![0.1; 8]).unwrap(),
                WorkerFrame::new(4, 100, 1, vec![0.2; 4]).unwrap(),
            ])
            .unwrap();
        let mut storage = [
            audiorouter_engine::AudioBlock::new(2, 4).unwrap(),
            audiorouter_engine::AudioBlock::new(1, 4).unwrap(),
        ];
        let engine_layout = audiorouter_engine::RuntimeBusLayout::new(vec![2], vec![2, 1]).unwrap();
        let generation = audiorouter_engine::RuntimeBusGeneration::prepare(
            audiorouter_engine::RuntimeGeneration::new(2),
            engine_layout,
        )
        .unwrap();
        {
            let mut references = [None, None];
            let result =
                stage_engine_worker_result(&frames, &mut storage, &mut references).unwrap();
            assert_eq!(result.identity().sequence, 4);
            assert_eq!(result.identity().deadline_tick, 100);
            assert_eq!(result.identity().frame_count, 4);
            let identity = result.identity();
            let mut destination_main = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
            let mut destination_side = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
            let mut destinations = [&mut destination_main, &mut destination_side];
            assert_eq!(
                generation
                    .accept_worker_result(identity, &result, &mut destinations)
                    .unwrap(),
                audiorouter_engine::RuntimeBusProcessOutcome::Processed
            );
            assert_eq!(destination_main.channel(0).unwrap()[0], 0.1);
            assert_eq!(destination_side.channel(0).unwrap()[0], 0.2);
        }
        assert_eq!(storage[0].channel(0).unwrap()[0], 0.1);
        assert_eq!(storage[1].channel(0).unwrap()[0], 0.2);
    }

    #[test]
    fn worker_audio_bus_layout_rejects_unbounded_or_invalid_shapes() {
        assert_eq!(
            WorkerAudioBusLayout::new(&[], &[2]),
            Err(WorkerAudioBusLayoutError::MissingMainInput)
        );
        assert_eq!(
            WorkerAudioBusLayout::new(&[2], &[]),
            Err(WorkerAudioBusLayoutError::MissingMainOutput)
        );
        assert_eq!(
            WorkerAudioBusLayout::new(&[2, 2, 2, 2, 1], &[2]),
            Err(WorkerAudioBusLayoutError::TooManyInputBuses)
        );
        assert_eq!(
            WorkerAudioBusLayout::new(&[3], &[2]),
            Err(WorkerAudioBusLayoutError::InvalidInputChannels)
        );
        assert_eq!(
            WorkerAudioBusLayout::new(&[2, 2, 2, 2], &[2, 2, 2, 2, 1]),
            Err(WorkerAudioBusLayoutError::TooManyOutputBuses)
        );
    }

    #[test]
    fn worker_audio_bus_layout_preserves_single_stream_boundary() {
        let layout = WorkerAudioBusLayout::new(&[2], &[2]).unwrap();
        assert!(!layout.has_sidechain());
        let frame = WorkerFrame::new(1, 2, 2, vec![0.0, 0.25]).unwrap();
        assert_eq!(frame.channels, layout.input_buses()[0]);
    }

    #[test]
    fn worker_audio_bus_frames_require_matching_quantum_identity_and_shape() {
        let layout = WorkerAudioBusLayout::new(&[2, 1], &[2]).unwrap();
        let frames = layout
            .input_frames(vec![
                WorkerFrame::new(7, 99, 2, vec![0.0, 0.25, 0.5, 0.75]).unwrap(),
                WorkerFrame::new(7, 99, 1, vec![0.1, 0.2]).unwrap(),
            ])
            .unwrap();
        assert_eq!(frames.sequence(), 7);
        assert_eq!(frames.deadline_tick(), 99);
        assert_eq!(frames.frame_count(), 2);
        assert_eq!(frames.frames().len(), 2);

        assert_eq!(
            layout.input_frames(vec![WorkerFrame::new(7, 99, 2, vec![0.0, 0.25]).unwrap()]),
            Err(WorkerAudioBusFramesError::WrongBusCount)
        );
        assert_eq!(
            layout.input_frames(vec![
                WorkerFrame::new(7, 99, 2, vec![0.0, 0.25, 0.5, 0.75]).unwrap(),
                WorkerFrame::new(7, 99, 1, vec![0.1]).unwrap(),
            ]),
            Err(WorkerAudioBusFramesError::FrameCountMismatch)
        );
        assert_eq!(
            layout.input_frames(vec![
                WorkerFrame::new(7, 99, 2, vec![0.0, 0.25, 0.5, 0.75]).unwrap(),
                WorkerFrame::new(8, 99, 1, vec![0.1, 0.2]).unwrap(),
            ]),
            Err(WorkerAudioBusFramesError::IdentityMismatch)
        );
    }
}

#[cfg(test)]
mod loadable_plugin_path_tests {
    use super::loadable_plugin_path;
    use std::path::{Path, PathBuf};

    /// UADx (PACE) plugins loaded through a verbatim path fail their
    /// signature check with `mixer.plugin.invalid_host_signature` and pass
    /// audio through unprocessed; workers must get the ordinary form.
    #[test]
    fn verbatim_drive_and_unc_paths_become_ordinary_paths() {
        assert_eq!(
            loadable_plugin_path(Path::new(
                r"\\?\C:\Program Files\Common Files\VST3\uaudio_ua_1176.vst3\Contents\x86_64-win\uaudio_ua_1176.vst3"
            )),
            PathBuf::from(
                r"C:\Program Files\Common Files\VST3\uaudio_ua_1176.vst3\Contents\x86_64-win\uaudio_ua_1176.vst3"
            )
        );
        assert_eq!(
            loadable_plugin_path(Path::new(r"\\?\UNC\server\share\fx.dll")),
            PathBuf::from(r"\\server\share\fx.dll")
        );
        assert_eq!(
            loadable_plugin_path(Path::new(r"C:\Plugins\fx.dll")),
            PathBuf::from(r"C:\Plugins\fx.dll")
        );
    }

    #[test]
    fn paths_too_long_for_the_ordinary_form_stay_verbatim() {
        let long = format!(r"\\?\C:\{}\fx.dll", "a".repeat(300));
        assert_eq!(loadable_plugin_path(Path::new(&long)), PathBuf::from(&long));
        let device = r"\\?\GLOBALROOT\Device\fx.dll";
        assert_eq!(
            loadable_plugin_path(Path::new(device)),
            PathBuf::from(device)
        );
    }
}

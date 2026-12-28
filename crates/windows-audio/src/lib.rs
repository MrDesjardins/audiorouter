//! Windows audio device metadata boundary for M02.
//!
//! The adapter keeps endpoint enumeration and process/session discovery
//! read-only, while its explicit `SharedCapture` and `SharedRender` clients
//! provide bounded, caller-owned shared-mode stream I/O for the native audio
//! milestone. Streams are never opened implicitly by metadata discovery; a
//! caller must explicitly select an endpoint and invoke the stream methods.
// A panic here stops the user's audio and restarts the backend (RES-9).
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use windows_core::Interface;

mod cable_route;
pub use cable_route::{
    cable_route_session, reblock_delay_frames, CableMatrixRoute, CableRouteError,
    CableRouteProcessor, StandingDelayTrim, MAX_CABLE_ROUTE_CHANNELS, STANDING_DELAY_WINDOW_BLOCKS,
};
mod cable_route_worker;
pub use cable_route_worker::{
    CableRouteCounters, CableRouteStage, CableRouteWorker, CableRouteWorkerConfig,
    CableRouteWorkerError, CABLE_ROUTE_RELAY_BLOCKS,
};
mod network_audio;
mod packet_codec;
pub use network_audio::*;
pub use packet_codec::{decode_interleaved_float32, encode_interleaved_float32};
mod drift;
#[cfg(all(test, windows))]
mod drift_sim_tests;
#[cfg(test)]
mod format_table_tests;
#[cfg(windows)]
mod midi_input;
#[cfg(windows)]
pub use midi_input::{
    list_midi_input_devices, unpack_short_message, MidiInputConnection, MidiInputDevice,
    MidiInputError,
};
mod process_timer;
pub use process_timer::{opt_out_of_timer_throttling, TimerThrottleOutcome};
mod service_thread;
pub use service_thread::{AudioServiceThreadCapabilities, AudioServiceThreadGuard};
#[cfg(windows)]
mod software_device;
#[cfg(windows)]
pub use software_device::{
    ManagedSoftwareDeviceInventory, SoftwareDeviceError, SoftwareDeviceHandle,
    SoftwareDeviceProvisioner, MAX_MANAGED_SOFTWARE_DEVICES,
};

/// Maximum number of OS-provided audio-session names retained per process.
pub const MAX_APPLICATION_AUDIO_DISPLAY_NAMES: usize = 64;
/// Maximum UTF-8 byte length of one retained OS-provided session name.
pub const MAX_APPLICATION_AUDIO_DISPLAY_NAME_BYTES: usize = 256;
/// Maximum number of distinct endpoints retained per process.
pub const MAX_APPLICATION_AUDIO_ENDPOINTS: usize = 64;
/// Maximum UTF-8 byte length of one retained endpoint ID.
pub const MAX_APPLICATION_AUDIO_ENDPOINT_ID_BYTES: usize = 512;
/// Maximum number of process identities retained by application discovery.
pub const MAX_APPLICATIONS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndpointDirection {
    Capture,
    Render,
}

/// Windows default-device roles that can be selected by an explicit
/// follow-default binding. The role is kept separate from the endpoint ID so
/// a default-device change can be observed without silently replacing a
/// pinned endpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DefaultEndpointRole {
    Console,
    Multimedia,
    Communications,
}

impl DefaultEndpointRole {
    pub const ALL: [Self; 3] = [Self::Console, Self::Multimedia, Self::Communications];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Multimedia => "multimedia",
            Self::Communications => "communications",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DefaultEndpointBinding {
    pub direction: EndpointDirection,
    pub role: DefaultEndpointRole,
    pub endpoint_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointDisplayInfo {
    pub id: String,
    pub direction: EndpointDirection,
    pub name: String,
    /// Driver-provided description and INF section, used only to recognize
    /// known virtual cable returns. Friendly names are never binding identity.
    pub device_description: String,
    pub driver_inf_section: String,
    /// Lowercase reference string of the KS filter the endpoint's connector
    /// connects to (for example `topologycablebcapture`), or empty. It is the
    /// driver's fixed filter name, so a rename in Windows Sound settings, which
    /// rewrites the description, cannot change it.
    pub filter_reference: String,
}

/// Reference string of the KS filter connected to an endpoint, read through
/// the documented DeviceTopology API; empty when unavailable.
///
/// # Safety
/// COM is initialized on this thread.
unsafe fn connected_filter_reference(device: &windows::Win32::Media::Audio::IMMDevice) -> String {
    use windows::Win32::Media::Audio::IDeviceTopology;
    use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
    // SAFETY: COM is initialized (caller contract); every interface is owned
    // and released on drop; the CoTaskMem device ID is copied, then freed once.
    unsafe {
        let Ok(topology) = device.Activate::<IDeviceTopology>(CLSCTX_ALL, None) else {
            return String::new();
        };
        let Ok(connector) = topology.GetConnector(0) else {
            return String::new();
        };
        let Ok(id) = connector.GetDeviceIdConnectedTo() else {
            return String::new();
        };
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const core::ffi::c_void));
        filter_reference_of(&text)
    }
}

/// The last `\` component of a KS device interface ID, lowercased.
pub fn filter_reference_of(device_id: &str) -> String {
    device_id
        .rsplit('\\')
        .next()
        .filter(|reference| reference.len() <= 64)
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Known VB-Cable transport key, classified from driver properties rather
/// than a user-editable display name. Unknown drivers remain unclassified.
pub fn known_virtual_cable_key(description: &str, inf_section: &str) -> Option<String> {
    if !inf_section.starts_with("VBCableInst.") {
        return None;
    }
    let description = description.to_ascii_uppercase();
    for (prefix, key) in [
        ("CABLE-A ", "a"),
        ("CABLE-B ", "b"),
        ("CABLE-C ", "c"),
        ("CABLE-D ", "d"),
        ("CABLE ", "base"),
    ] {
        if let Some(port) = description.strip_prefix(prefix) {
            if matches!(port, "INPUT" | "OUTPUT" | "IN 16CH" | "OUT 16CH") {
                return Some(key.into());
            }
        }
    }
    None
}

#[test]
fn cable_classification_requires_driver_evidence_and_distinguishes_buses() {
    assert_eq!(
        known_virtual_cable_key("CABLE-B Input", "VBCableInst.NTamd64"),
        Some("b".into())
    );
    assert_eq!(
        known_virtual_cable_key("CABLE-B Out 16ch", "VBCableInst.NTamd64"),
        Some("b".into())
    );
    assert_eq!(
        known_virtual_cable_key("CABLE-A Output", "VBCableInst.NTamd64"),
        Some("a".into())
    );
    assert_eq!(
        known_virtual_cable_key("CABLE-B Input", "PhysicalDriver.NTamd64"),
        None
    );
    assert_eq!(
        known_virtual_cable_key("Speakers", "VBCableInst.NTamd64"),
        None
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EndpointState {
    Active,
    Disabled,
    Unplugged,
    NotPresent,
    Unknown(u32),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointStateInfo {
    pub id: String,
    pub direction: EndpointDirection,
    pub state: EndpointState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndpointStateChange {
    Added(EndpointStateInfo),
    Removed(EndpointStateInfo),
    Changed {
        before: EndpointStateInfo,
        after: EndpointStateInfo,
    },
}

fn endpoint_state_from_raw(raw_state: u32) -> EndpointState {
    match raw_state {
        1 => EndpointState::Active,
        2 => EndpointState::Disabled,
        8 => EndpointState::Unplugged,
        4 => EndpointState::NotPresent,
        value => EndpointState::Unknown(value),
    }
}

/// `CTL_CODE(FILE_DEVICE_UNKNOWN, function, METHOD_BUFFERED, access)`. The
/// driver dispatches on the exact code, so the transfer method is ABI.
#[cfg(windows)]
const fn native_bridge_ctl_code(function: u32, access: u32) -> u32 {
    const FILE_DEVICE_UNKNOWN: u32 = 0x22;
    const METHOD_BUFFERED: u32 = 0;
    (FILE_DEVICE_UNKNOWN << 16) | (access << 14) | (function << 2) | METHOD_BUFFERED
}
#[cfg(windows)]
const IOCTL_AUDIOROUTER_BRIDGE_OPEN: u32 = native_bridge_ctl_code(0x800, 3);
#[cfg(windows)]
const IOCTL_AUDIOROUTER_BRIDGE_CLOSE: u32 = native_bridge_ctl_code(0x801, 3);
#[cfg(windows)]
const IOCTL_AUDIOROUTER_BRIDGE_HEARTBEAT: u32 = native_bridge_ctl_code(0x802, 3);
#[cfg(windows)]
const IOCTL_AUDIOROUTER_BRIDGE_QUERY: u32 = native_bridge_ctl_code(0x803, 1);
#[cfg(windows)]
const NATIVE_DRIVER_BRIDGE_PROTOCOL_MAJOR: u16 = 1;
#[cfg(windows)]
const NATIVE_DRIVER_BRIDGE_PROTOCOL_MINOR: u16 = 1;
#[cfg(windows)]
const NATIVE_DRIVER_OPEN_EXTENSION_BYTES: u32 = 64;
#[cfg(windows)]
const NATIVE_DRIVER_OPEN_FLAG_FLOAT64: u32 = 0x1;

/// QUERY capability bits (`AR_BRIDGE_CAP_*` in bridgeio.h).
pub const NATIVE_DRIVER_CAP_MULTICHANNEL: u32 = 0x01;
pub const NATIVE_DRIVER_CAP_RATES_44_48_96: u32 = 0x02;
pub const NATIVE_DRIVER_CAP_LOW_LATENCY_PERIODS: u32 = 0x04;
pub const NATIVE_DRIVER_CAP_STREAM_COUNTERS: u32 = 0x08;
pub const NATIVE_DRIVER_CAP_CONFIG_FROM_REGISTRY: u32 = 0x10;
pub const NATIVE_DRIVER_CAP_SAMPLE_FLOAT64: u32 = 0x20;
/// `AR_BRIDGE_CAP_PACKET_COUNTERS`: the render-source header carries
/// `SetWritePacket` outcome counters (offsets 104..128). Older drivers leave
/// those bytes zero, so read them only when QUERY reports this bit.
pub const NATIVE_DRIVER_CAP_PACKET_COUNTERS: u32 = 0x40;
/// Protocol 1.2 supports the 256-byte shared header.
pub const NATIVE_DRIVER_CAP_HEADER_256: u32 = 0x80;

/// Decoded `AR_BRIDGE_DRIVER_INFO` from the QUERY IOCTL.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeBridgeDriverInfo {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub driver_version: [u16; 4],
    pub cable_count: u32,
    pub max_cables: u32,
    pub max_channels: u32,
    pub capabilities: u32,
    pub supported_rates: u32,
    /// Configured minimum / default shared-mode period, frames at 48 kHz
    /// (registry `MinPeriodFrames` / `DefaultPeriodFrames`, 17 §5.5).
    pub min_period_frames: u32,
    pub default_period_frames: u32,
}

impl NativeBridgeDriverInfo {
    pub fn has(&self, capability: u32) -> bool {
        self.capabilities & capability == capability
    }

    fn payload_offset(&self) -> usize {
        if self.protocol_major == 1
            && self.protocol_minor >= 2
            && self.has(NATIVE_DRIVER_CAP_HEADER_256)
        {
            BRIDGE_PAYLOAD_OFFSET_V2
        } else {
            BRIDGE_PAYLOAD_OFFSET
        }
    }

    /// Decide whether this client can use the installed driver. A missing
    /// float64 transport is refused: there is no silent float32 fallback for
    /// the precision-preserving cable path (VCAB-10/21).
    pub fn check_compatible(&self) -> Result<(), NativeBridgeDriverError> {
        if self.protocol_major != 1 || self.protocol_minor < 1 {
            return Err(NativeBridgeDriverError::VersionMismatch);
        }
        if !self.has(NATIVE_DRIVER_CAP_SAMPLE_FLOAT64) {
            return Err(NativeBridgeDriverError::MissingCapability);
        }
        Ok(())
    }
}

/// Distinct, user-explainable driver bridge failures (VDEV-07, VDEV-12).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeBridgeDriverError {
    /// Protocol major/minor not accepted by the installed driver.
    VersionMismatch,
    /// The driver lacks a capability this client requires.
    MissingCapability,
    /// The driver refused an option (unknown extension flag or transport).
    NotSupported,
    /// Another AudioRouter handle in this session holds the lease.
    LeaseHeld,
    /// Another Windows session owns the lease, or the handle is not the owner.
    AccessDenied,
    /// The cable exists but is not among the enabled first N cables.
    CableNotEnabled,
    /// The lease expired, was replaced, or the identity does not match.
    LeaseNotActive,
    /// The bridge control device is absent: the driver is not installed or
    /// not started.
    DriverUnavailable,
    Other,
}

impl NativeBridgeDriverError {
    pub fn user_message(self) -> &'static str {
        match self {
            Self::VersionMismatch | Self::MissingCapability | Self::NotSupported => {
                "The AudioRouter cable driver is too old or too new for this app; repair it from Setup."
            }
            Self::LeaseHeld => "This cable is already in use by another AudioRouter route.",
            Self::AccessDenied => "This cable is in use by another Windows user.",
            Self::CableNotEnabled => "This cable is not enabled; raise the number of cables in Setup.",
            Self::LeaseNotActive => "The cable connection was lost; the route will reconnect.",
            Self::DriverUnavailable => "The AudioRouter cable driver is not installed or not running.",
            Self::Other => "The AudioRouter cable driver reported an error.",
        }
    }
}

/// Map a `DeviceIoControl`/`CreateFileW` failure to a driver error. The I/O
/// manager converts the driver's NTSTATUS to a Win32 error, which the
/// `windows` crate wraps as `HRESULT_FROM_WIN32`.
#[cfg(windows)]
pub fn classify_native_bridge_error(error: &windows::core::Error) -> NativeBridgeDriverError {
    const fn win32(code: u32) -> i32 {
        (0x8007_0000 | code) as i32
    }
    match error.code().0 {
        code if code == win32(1306) => NativeBridgeDriverError::VersionMismatch, // STATUS_REVISION_MISMATCH
        code if code == win32(50) => NativeBridgeDriverError::NotSupported, // STATUS_NOT_SUPPORTED
        code if code == win32(32) => NativeBridgeDriverError::LeaseHeld, // STATUS_SHARING_VIOLATION
        code if code == win32(5) => NativeBridgeDriverError::AccessDenied, // STATUS_ACCESS_DENIED
        code if code == win32(1167) => NativeBridgeDriverError::CableNotEnabled, // STATUS_DEVICE_NOT_CONNECTED
        code if code == win32(22) => NativeBridgeDriverError::LeaseNotActive, // STATUS_INVALID_DEVICE_STATE
        // CreateFileW on a missing \\.\AudioRouterVirtualBridge link. The
        // driver's unknown-cable status also maps to 2: the client rejects IDs
        // beyond cable-p, and the route compiler refuses a cable beyond the
        // driver's enabled count (QUERY) before any OPEN is sent.
        code if code == win32(2) || code == win32(3) => NativeBridgeDriverError::DriverUnavailable,
        _ => NativeBridgeDriverError::Other,
    }
}

#[cfg(windows)]
fn native_bridge_cable_index(bus_id: &str) -> Option<u16> {
    // Any app cable; the driver refuses a bus beyond its own MaxCables.
    audiorouter_domain::cable_bus_index(bus_id).map(u16::from)
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct NativeBridgeOpenRequest {
    protocol_major: u16,
    protocol_minor: u16,
    bus_id_bytes: u16,
    channels: u16,
    frames_per_quantum: u16,
    direction: u16,
    sample_rate_hz: u32,
    lease_ms: u32,
    generation: u64,
    section_handle: u64,
    mapping_bytes: u32,
    reserved2: u32,
    bus_id: [u16; 64],
}

/// `AR_BRIDGE_OPEN_EXTENSION`: negotiates float64 samples (17 §5.2).
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct NativeBridgeOpenExtension {
    extension_bytes: u32,
    flags: u32,
    reserved: [u32; 14],
}

/// The 240-byte request every control IOCTL sends: the fixed 176-byte
/// prefix followed by the extension. OPEN requires the extension.
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct NativeBridgeOpenRequestEx {
    request: NativeBridgeOpenRequest,
    extension: NativeBridgeOpenExtension,
}

/// `AR_BRIDGE_DRIVER_INFO` as returned by QUERY (104 bytes).
#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct NativeBridgeDriverInfoRaw {
    protocol_major: u16,
    protocol_minor: u16,
    driver_version: [u16; 4],
    cable_count: u32,
    max_cables: u32,
    max_channels: u32,
    capabilities: u32,
    supported_rates: u32,
    min_period_frames: u32,
    default_period_frames: u32,
    reserved: [u32; 16],
}

#[cfg(windows)]
impl From<NativeBridgeDriverInfoRaw> for NativeBridgeDriverInfo {
    fn from(raw: NativeBridgeDriverInfoRaw) -> Self {
        Self {
            protocol_major: raw.protocol_major,
            protocol_minor: raw.protocol_minor,
            driver_version: raw.driver_version,
            cable_count: raw.cable_count,
            max_cables: raw.max_cables,
            max_channels: raw.max_channels,
            capabilities: raw.capabilities,
            supported_rates: raw.supported_rates,
            min_period_frames: raw.min_period_frames,
            default_period_frames: raw.default_period_frames,
        }
    }
}

#[cfg(windows)]
pub struct NativeBridgeControlClient {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
pub struct NativeBridgeSectionHandle {
    file: windows::Win32::Foundation::HANDLE,
    section: windows::Win32::Foundation::HANDLE,
    mapping_bytes: u32,
}

#[cfg(windows)]
impl NativeBridgeSectionHandle {
    /// Creates a temporary-section handle over an already-sized bridge file.
    /// The caller must keep this handle alive while the driver lease is active.
    pub fn for_file(
        path: impl AsRef<std::path::Path>,
        mapping_bytes: u32,
    ) -> Result<Self, windows::core::Error> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        use windows::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};
        if mapping_bytes == 0 {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "invalid mapping size",
            ));
        }
        // Do not let this public handle constructor follow a leaf symlink,
        // junction, or other reparse object. The normal session path creates
        // its own regular file first, but callers using this lower-level
        // helper must receive the same containment guarantee.
        let path_ref = path.as_ref();
        let metadata = std::fs::symlink_metadata(path_ref).map_err(|error| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80070003u32 as i32),
                format!("mapping path metadata unavailable: {error}"),
            )
        })?;
        if !metadata.is_file() || bridge_path_is_reparse_point(&metadata) {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "mapping path must be a regular non-reparse file",
            ));
        }
        if metadata.len() < u64::from(mapping_bytes) {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x8007007au32 as i32),
                "mapping file is smaller than the requested section",
            ));
        }
        let path = path_ref.to_string_lossy();
        let mut wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 copy of the path that outlives
        // this synchronous call; no security attributes or template handle are
        // passed. On success the returned file handle is owned here and is closed
        // on every error path below or by `Drop` once moved into `Self`.
        let file = unsafe {
            CreateFileW(
                PCWSTR(wide.as_mut_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )?
        };
        let mut file_size = 0_i64;
        // SAFETY: `file` is the valid handle opened above and `file_size` is a live
        // local the call writes exactly one i64 into.
        let size_result = unsafe { GetFileSizeEx(file, &mut file_size) };
        if let Err(error) = size_result {
            // SAFETY: `file` is owned by this function and not yet stored anywhere;
            // closing it once on this error path ends that ownership.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(file);
            }
            return Err(error);
        }
        if file_size < 0 || (file_size as u64) < u64::from(mapping_bytes) {
            // SAFETY: as above, the owned `file` is closed exactly once before returning.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(file);
            }
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x8007007au32 as i32),
                "mapping file is smaller than the requested section",
            ));
        }
        let size_high = 0;
        // SAFETY: `file` is a valid read/write handle and was checked above to be at
        // least `mapping_bytes` long, so the section never extends the file; no
        // security attributes or name are passed. On failure the owned `file` is
        // closed once; on success both handles move into `Self` and `Drop`.
        let section = unsafe {
            match CreateFileMappingW(
                file,
                None,
                PAGE_READWRITE,
                size_high,
                mapping_bytes,
                PCWSTR::null(),
            ) {
                Ok(section) => section,
                Err(error) => {
                    let _ = windows::Win32::Foundation::CloseHandle(file);
                    return Err(error);
                }
            }
        };
        Ok(Self {
            file,
            section,
            mapping_bytes,
        })
    }

    pub fn raw_handle(&self) -> u64 {
        self.section.0 as usize as u64
    }

    pub fn mapping_bytes(&self) -> u32 {
        self.mapping_bytes
    }

    pub fn read_bytes(&self, offset: u32, length: u32) -> Result<Vec<u8>, windows::core::Error> {
        use windows::Win32::System::Memory::{MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ};
        let end = offset.checked_add(length).ok_or_else(|| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "mapping range overflow",
            )
        })?;
        if end > self.mapping_bytes {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "mapping range outside section",
            ));
        }
        // SAFETY: `self.section` is the live section handle owned by `self` and was
        // created for exactly `mapping_bytes`; the read-only view of that length is
        // unmapped below before this function returns.
        let view = unsafe {
            MapViewOfFile(
                self.section,
                FILE_MAP_READ,
                0,
                0,
                self.mapping_bytes as usize,
            )
        };
        if view.Value.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let mut output = vec![0_u8; length as usize];
        // SAFETY: the view is mapped for `mapping_bytes`, and the checked
        // range is within that view. The destination owns `length` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(
                (view.Value as *const u8).add(offset as usize),
                output.as_mut_ptr(),
                length as usize,
            );
            let _ = UnmapViewOfFile(view);
        }
        Ok(output)
    }
}

#[cfg(windows)]
impl Drop for NativeBridgeSectionHandle {
    fn drop(&mut self) {
        // SAFETY: both handles were created by `create`/`open` and are owned only by
        // this value; each is closed exactly once here. Unmapped views never outlive
        // `read_bytes`, so no view still references the section.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.section);
            let _ = windows::Win32::Foundation::CloseHandle(self.file);
        }
    }
}

#[cfg(windows)]
#[derive(Debug)]
pub enum NativeBridgeControllerError {
    InvalidDuplex,
    Windows(windows::core::Error),
    Session(NativeBridgeSessionError),
}

#[cfg(windows)]
#[derive(Debug)]
pub enum NativeBridgeOutputWorkerError {
    Bridge(NativeBridgeControllerError),
    Audio(AudioError),
}

#[cfg(windows)]
#[derive(Debug)]
pub enum NativeBridgeInputWorkerError {
    Bridge(NativeBridgeControllerError),
    Audio(AudioError),
}

#[cfg(windows)]
#[derive(Debug)]
enum NativeBridgeInputPumpError {
    Bridge(NativeBridgeControllerError),
    Audio(AudioError),
}

#[cfg(windows)]
fn native_bridge_input_error_is_silence(error: &NativeBridgeControllerError) -> bool {
    matches!(
        error,
        NativeBridgeControllerError::Session(NativeBridgeSessionError::Region(
            NativeBridgeRegionError::Empty
                | NativeBridgeRegionError::Busy
                | NativeBridgeRegionError::TornRead
                | NativeBridgeRegionError::SequenceRegression
                | NativeBridgeRegionError::StaleGeneration,
        ))
    )
}

#[cfg(windows)]
/// Consumes the negotiated virtual render-source bridge and renders its
/// processed output to one explicitly selected physical endpoint.
pub struct NativeBridgeInputWorker {
    source: NativeBridgeController,
    render: SharedRender,
    bridge: WasapiSchedulerBridge,
    last_sequence: u64,
    running: bool,
}

#[cfg(windows)]
impl NativeBridgeInputWorker {
    /// Consume a control-plane render-source binding after its bus and graph
    /// generation have been validated. The worker then owns the bridge lease
    /// and releases it on teardown.
    pub fn from_render_source_binding(
        binding: NativeBridgeRenderSourceBinding,
        render: SharedRender,
        bridge: WasapiSchedulerBridge,
    ) -> Self {
        Self::new(binding.into_controller(), render, bridge)
    }

    pub fn new(
        source: NativeBridgeController,
        render: SharedRender,
        bridge: WasapiSchedulerBridge,
    ) -> Self {
        Self {
            source,
            render,
            bridge,
            last_sequence: 0,
            running: false,
        }
    }

    pub fn start(&mut self) -> Result<(), NativeBridgeInputWorkerError> {
        if self.running {
            return Ok(());
        }
        self.render
            .start()
            .map_err(NativeBridgeInputWorkerError::Audio)?;
        self.running = true;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), NativeBridgeInputWorkerError> {
        self.running = false;
        stop_endpoint_and_reset(&mut self.render, || self.bridge.reset_stream().map(|_| ()))
            .map_err(NativeBridgeInputWorkerError::Audio)
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.bridge.set_privacy_muted(muted);
    }

    pub fn bus_id(&self) -> audiorouter_domain::EntityId {
        self.source.bus_id()
    }

    pub fn generation(&self) -> u64 {
        self.source.generation()
    }

    pub fn bridge(&self) -> &WasapiSchedulerBridge {
        &self.bridge
    }

    /// Publish a fully prepared graph into this worker before its endpoint is
    /// started. Preparation stays on the control thread; the render-source
    /// pump only observes the immutable scheduler publication.
    pub fn publish_graph(&mut self, graph: audiorouter_engine::RuntimeGraph) {
        self.bridge.scheduler_mut().publish(graph);
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeInputWorkerError> {
        if let Err(error) = self.source.heartbeat() {
            // A lost render-source lease must not leave the physical render
            // client running with an invalid bridge. Stop/reset on this
            // control/worker thread and preserve the bridge error for the
            // supervisor; the realtime pump never performs this recovery.
            self.running = false;
            let _ = stop_endpoint_and_reset(&mut self.render, || {
                self.bridge.reset_stream().map(|_| ())
            });
            return Err(NativeBridgeInputWorkerError::Bridge(error));
        }
        Ok(())
    }

    /// Pump one bridge block without waiting. Empty, busy, torn, stale, or
    /// repeated bridge slots are rendered as a fresh silent quantum; no old
    /// bridge payload is replayed after a reconnect or owner handoff.
    pub fn pump(&mut self) -> Result<WasapiSchedulerPump, NativeBridgeInputWorkerError> {
        if !self.running {
            return Err(NativeBridgeInputWorkerError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        self.bridge
            .pump_from_native_render_source(
                &self.source,
                &self.render,
                &mut self.last_sequence,
                None,
            )
            .map_err(|error| match error {
                NativeBridgeInputPumpError::Bridge(error) => {
                    NativeBridgeInputWorkerError::Bridge(error)
                }
                NativeBridgeInputPumpError::Audio(error) => {
                    NativeBridgeInputWorkerError::Audio(error)
                }
            })
    }

    /// Pump one bridge block while forwarding the processed graph output to
    /// a prebuilt tap set. Tap membership is established on the control
    /// thread and is never changed in this path.
    pub fn pump_with_taps(
        &mut self,
        taps: &audiorouter_engine::AudioTapSet,
    ) -> Result<WasapiSchedulerPump, NativeBridgeInputWorkerError> {
        if !self.running {
            return Err(NativeBridgeInputWorkerError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        self.bridge
            .pump_from_native_render_source(
                &self.source,
                &self.render,
                &mut self.last_sequence,
                Some(taps),
            )
            .map_err(|error| match error {
                NativeBridgeInputPumpError::Bridge(error) => {
                    NativeBridgeInputWorkerError::Bridge(error)
                }
                NativeBridgeInputPumpError::Audio(error) => {
                    NativeBridgeInputWorkerError::Audio(error)
                }
            })
    }

    /// Consume a bounded number of render-source quanta for one endpoint
    /// wake. The source is a single negotiated bridge slot, so each iteration
    /// performs exactly one nonblocking read/process/submit step; this helper
    /// only bounds scheduler work and never waits for a new bridge block.
    pub fn pump_available(
        &mut self,
        max_quanta: u32,
    ) -> Result<WasapiSchedulerPump, NativeBridgeInputWorkerError> {
        if !self.running {
            return Err(NativeBridgeInputWorkerError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        bounded_pump(max_quanta, false, || self.pump())
    }

    pub fn pump_available_with_taps(
        &mut self,
        max_quanta: u32,
        taps: &audiorouter_engine::AudioTapSet,
    ) -> Result<WasapiSchedulerPump, NativeBridgeInputWorkerError> {
        if !self.running {
            return Err(NativeBridgeInputWorkerError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        bounded_pump(max_quanta, false, || self.pump_with_taps(taps))
    }
}

#[cfg(windows)]
/// Couples an already-prepared endpoint worker to one negotiated virtual
/// capture sink. Construction is deliberately stopped-by-default: endpoint
/// activation, driver installation, and default-device changes remain outside
/// this type. The bridge writer is an independent mapped view, so heartbeat
/// and lease ownership stay with the controller while the audio callback only
/// copies into its preallocated slot.
pub struct NativeBridgeOutputWorker {
    endpoint: WasapiEndpointWorker,
    controller: NativeBridgeController,
    writer: std::sync::Arc<NativeBridgeRealtimeWriter>,
}

#[cfg(windows)]
impl NativeBridgeOutputWorker {
    pub fn new(
        endpoint: WasapiEndpointWorker,
        controller: NativeBridgeController,
    ) -> Result<Self, NativeBridgeOutputWorkerError> {
        let writer = controller
            .realtime_writer()
            .map_err(NativeBridgeOutputWorkerError::Bridge)?;
        Ok(Self {
            endpoint,
            controller,
            writer: std::sync::Arc::new(writer),
        })
    }

    fn from_parts(
        endpoint: WasapiEndpointWorker,
        controller: NativeBridgeController,
        writer: std::sync::Arc<NativeBridgeRealtimeWriter>,
    ) -> Self {
        Self {
            endpoint,
            controller,
            writer,
        }
    }

    pub fn is_running(&self) -> bool {
        self.endpoint.is_running()
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.endpoint.set_privacy_muted(muted);
    }

    pub fn published_blocks(&self) -> u64 {
        self.writer.published_blocks()
    }

    pub fn start(&mut self) -> Result<(), NativeBridgeOutputWorkerError> {
        self.endpoint
            .start()
            .map_err(NativeBridgeOutputWorkerError::Audio)
    }

    pub fn stop(&mut self) -> Result<(), NativeBridgeOutputWorkerError> {
        self.endpoint
            .stop()
            .map_err(NativeBridgeOutputWorkerError::Audio)
    }

    /// Refresh the kernel lease from the control/worker thread. This is not
    /// called from the realtime callback.
    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeOutputWorkerError> {
        if let Err(error) = self.controller.heartbeat() {
            // Do not keep a physical render client alive after its capture
            // sink lease expires. Endpoint stop/reset is bounded cleanup on
            // the worker thread and leaves the original bridge failure
            // visible to the caller.
            let _ = self.endpoint.stop();
            return Err(NativeBridgeOutputWorkerError::Bridge(error));
        }
        Ok(())
    }

    pub fn pump_available(
        &mut self,
        max_packets: u32,
    ) -> Result<WasapiSchedulerPump, NativeBridgeOutputWorkerError> {
        self.endpoint
            .pump_available_with_tap(max_packets, &*self.writer)
            .map_err(NativeBridgeOutputWorkerError::Audio)
    }

    pub fn endpoint(&self) -> &WasapiEndpointWorker {
        &self.endpoint
    }
}

#[cfg(windows)]
#[derive(Debug)]
pub enum NativeBridgeDuplexWorkerError {
    Input(NativeBridgeInputWorkerError),
    Output(NativeBridgeOutputWorkerError),
}

#[cfg(windows)]
/// Owns both directions of one virtual bus without hiding either endpoint's
/// lifecycle. Construction is stopped-by-default; start is transactional, and
/// a failed second start rolls back the direction that started successfully.
/// Heartbeats and packet pumps remain control/worker-thread operations.
pub struct NativeBridgeDuplexWorker {
    input: NativeBridgeInputWorker,
    output: NativeBridgeOutputWorker,
    last_heartbeat: std::time::Instant,
    heartbeat_interval: std::time::Duration,
}

#[cfg(windows)]
impl NativeBridgeDuplexWorker {
    pub fn new(input: NativeBridgeInputWorker, output: NativeBridgeOutputWorker) -> Self {
        let lease_ms = input.source.lease_ms();
        let heartbeat_interval = std::time::Duration::from_millis(u64::from(lease_ms / 2).max(1));
        Self {
            input,
            output,
            last_heartbeat: std::time::Instant::now(),
            heartbeat_interval,
        }
    }

    /// Build both worker directions from one negotiated duplex binding. The
    /// binding is consumed exactly once, so each directional lease and its
    /// mapped writer have one clear owner after construction.
    pub fn from_binding(
        binding: NativeBridgeDuplexBinding,
        input_render: SharedRender,
        input_bridge: WasapiSchedulerBridge,
        output_endpoint: WasapiEndpointWorker,
    ) -> Self {
        let (render_controller, capture_controller, capture_writer) = binding.into_worker_parts();
        Self::new(
            NativeBridgeInputWorker::new(render_controller, input_render, input_bridge),
            NativeBridgeOutputWorker::from_parts(
                output_endpoint,
                capture_controller,
                capture_writer,
            ),
        )
    }

    pub fn is_running(&self) -> bool {
        self.input.is_running() && self.output.is_running()
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.input.set_privacy_muted(muted);
        self.output.set_privacy_muted(muted);
    }

    pub fn start(&mut self) -> Result<(), NativeBridgeDuplexWorkerError> {
        let input_was_running = self.input.is_running();
        self.input
            .start()
            .map_err(NativeBridgeDuplexWorkerError::Input)?;
        if let Err(error) = self.output.start() {
            if !input_was_running {
                let _ = self.input.stop();
            }
            return Err(NativeBridgeDuplexWorkerError::Output(error));
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), NativeBridgeDuplexWorkerError> {
        let input_result = self.input.stop();
        let output_result = self.output.stop();
        if let Err(error) = input_result {
            return Err(NativeBridgeDuplexWorkerError::Input(error));
        }
        output_result.map_err(NativeBridgeDuplexWorkerError::Output)
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeDuplexWorkerError> {
        let input_result = self.input.heartbeat();
        let output_result = self.output.heartbeat();
        if let Err(error) = input_result {
            let _ = self.input.stop();
            let _ = self.output.stop();
            return Err(NativeBridgeDuplexWorkerError::Input(error));
        }
        if let Err(error) = output_result {
            let _ = self.input.stop();
            let _ = self.output.stop();
            return Err(NativeBridgeDuplexWorkerError::Output(error));
        }
        Ok(())
    }

    /// Refresh both directional leases only when the control/worker pump is
    /// due. The realtime audio callback never enters this method.
    pub fn heartbeat_if_due(&mut self) -> Result<(), NativeBridgeDuplexWorkerError> {
        let now = std::time::Instant::now();
        if now.duration_since(self.last_heartbeat) < self.heartbeat_interval {
            return Ok(());
        }
        self.heartbeat()?;
        self.last_heartbeat = now;
        Ok(())
    }

    pub fn bus_id(&self) -> audiorouter_domain::EntityId {
        self.input.source.bus_id()
    }

    pub fn pump_available(
        &mut self,
        max_input_quanta: u32,
        max_output_packets: u32,
    ) -> Result<(WasapiSchedulerPump, WasapiSchedulerPump), NativeBridgeDuplexWorkerError> {
        let input = self
            .input
            .pump_available(max_input_quanta)
            .map_err(NativeBridgeDuplexWorkerError::Input)?;
        let output = self
            .output
            .pump_available(max_output_packets)
            .map_err(NativeBridgeDuplexWorkerError::Output)?;
        Ok((input, output))
    }

    pub fn input(&self) -> &NativeBridgeInputWorker {
        &self.input
    }

    pub fn output(&self) -> &NativeBridgeOutputWorker {
        &self.output
    }
}

#[cfg(windows)]
impl Drop for NativeBridgeDuplexWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(windows)]
/// Explicit owner of the driver lease and its broker-side mapped session.
///
/// Construction pins the mapped section through the broker OPEN. The primed
/// capture constructor publishes its first block before making the lease active.
pub struct NativeBridgeController {
    client: NativeBridgeControlClient,
    session: Option<NativeBridgeSession>,
    section: Option<NativeBridgeSectionHandle>,
    closed: bool,
}

#[cfg(windows)]
/// Owns the two directional bridge leases for one virtual bus.
///
/// The render-source side is read by the driver-facing consumer and the
/// capture-sink side is written by an engine `AudioTap`. They use separate
/// mappings and lease slots, so a bus cannot accidentally overwrite its own
/// opposite direction.
pub struct NativeBridgeDuplexController {
    render: NativeBridgeController,
    capture: NativeBridgeController,
}

#[cfg(windows)]
fn run_duplex_operation<E, F, G>(first: F, second: G) -> Result<(), E>
where
    F: FnOnce() -> Result<(), E>,
    G: FnOnce() -> Result<(), E>,
{
    let first_result = first();
    let second_result = second();
    first_result.and(second_result)
}

#[cfg(windows)]
impl NativeBridgeDuplexController {
    fn validate_hellos(
        render_hello: &audiorouter_protocol::AudioBridgeHello,
        capture_hello: &audiorouter_protocol::AudioBridgeHello,
    ) -> Result<(), NativeBridgeControllerError> {
        if render_hello.direction != audiorouter_protocol::AudioBridgeDirection::RenderSource
            || capture_hello.direction != audiorouter_protocol::AudioBridgeDirection::CaptureSink
            || render_hello.bus_id != capture_hello.bus_id
            || render_hello.protocol_major != capture_hello.protocol_major
            || render_hello.protocol_minor != capture_hello.protocol_minor
            || render_hello.generation != capture_hello.generation
            || render_hello.sample_rate_hz != capture_hello.sample_rate_hz
            || render_hello.channels != capture_hello.channels
            || render_hello.frames_per_quantum != capture_hello.frames_per_quantum
            || render_hello.lease_ms != capture_hello.lease_ms
        {
            return Err(NativeBridgeControllerError::InvalidDuplex);
        }
        Ok(())
    }

    pub fn create(
        device_path: &str,
        render_mapping_path: impl AsRef<std::path::Path>,
        capture_mapping_path: impl AsRef<std::path::Path>,
        render_hello: audiorouter_protocol::AudioBridgeHello,
        capture_hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        Self::validate_hellos(&render_hello, &capture_hello)?;
        let render =
            NativeBridgeController::create(device_path, render_mapping_path, render_hello)?;
        match NativeBridgeController::create(device_path, capture_mapping_path, capture_hello) {
            Ok(capture) => Ok(Self { render, capture }),
            Err(error) => {
                drop(render);
                Err(error)
            }
        }
    }

    /// Claim both directional leases with broker-created sections. The child
    /// controllers retain their section handles through heartbeat and close.
    pub fn create_with_sections(
        device_path: &str,
        render_mapping_path: impl AsRef<std::path::Path>,
        capture_mapping_path: impl AsRef<std::path::Path>,
        render_hello: audiorouter_protocol::AudioBridgeHello,
        capture_hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        Self::validate_hellos(&render_hello, &capture_hello)?;
        let render = NativeBridgeController::create_with_section(
            device_path,
            render_mapping_path,
            render_hello,
        )?;
        match NativeBridgeController::create_with_section(
            device_path,
            capture_mapping_path,
            capture_hello,
        ) {
            Ok(capture) => Ok(Self { render, capture }),
            Err(error) => {
                drop(render);
                Err(error)
            }
        }
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeControllerError> {
        // Refresh both directional leases even when one side has already
        // failed. The surviving direction must not be left to expire merely
        // because its sibling reported an error first.
        run_duplex_operation(|| self.render.heartbeat(), || self.capture.heartbeat())
    }

    pub fn render_read_into(
        &self,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        self.render.read_into(samples)
    }

    pub fn render_read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        self.render.read_into_after(minimum_sequence, samples)
    }

    pub fn capture_writer(
        &self,
    ) -> Result<NativeBridgeRealtimeWriter, NativeBridgeControllerError> {
        self.capture.realtime_writer()
    }

    pub fn close(self) -> Result<(), NativeBridgeControllerError> {
        let NativeBridgeDuplexController { render, capture } = self;
        // Release both kernel leases on every close path. Evaluate the
        // results separately so a failure on one direction cannot skip the
        // other; retain the existing capture-first error precedence.
        run_duplex_operation(|| capture.close(), || render.close())
    }
}

#[cfg(windows)]
/// Owns both directional leases for one virtual bus and exposes the two
/// bounded realtime views needed by the endpoint workers. The controller
/// remains the sole owner of heartbeat/close; the capture writer is safe to
/// share with the engine tap and the render side is read by the input worker.
pub struct NativeBridgeDuplexBinding {
    bus_id: audiorouter_domain::EntityId,
    generation: u64,
    controller: NativeBridgeDuplexController,
    capture_writer: std::sync::Arc<NativeBridgeRealtimeWriter>,
}

#[cfg(windows)]
impl NativeBridgeDuplexBinding {
    pub fn create(
        device_path: &str,
        render_mapping_path: impl AsRef<std::path::Path>,
        capture_mapping_path: impl AsRef<std::path::Path>,
        render_hello: audiorouter_protocol::AudioBridgeHello,
        capture_hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        if render_hello.generation != capture_hello.generation {
            return Err(NativeBridgeControllerError::InvalidDuplex);
        }
        let bus_id = audiorouter_domain::EntityId::new(render_hello.bus_id.clone());
        let generation = render_hello.generation;
        let controller = NativeBridgeDuplexController::create(
            device_path,
            render_mapping_path,
            capture_mapping_path,
            render_hello,
            capture_hello,
        )?;
        let capture_writer = std::sync::Arc::new(controller.capture_writer()?);
        Ok(Self {
            bus_id,
            generation,
            controller,
            capture_writer,
        })
    }

    pub fn bus_id(&self) -> &audiorouter_domain::EntityId {
        &self.bus_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn capture_writer(&self) -> std::sync::Arc<NativeBridgeRealtimeWriter> {
        std::sync::Arc::clone(&self.capture_writer)
    }

    pub fn render_read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        self.controller
            .render_read_into_after(minimum_sequence, samples)
    }

    /// Split the paired lease for attachment to the two stopped endpoint
    /// workers. Each returned controller owns one directional lease.
    pub fn into_worker_parts(
        self,
    ) -> (
        NativeBridgeController,
        NativeBridgeController,
        std::sync::Arc<NativeBridgeRealtimeWriter>,
    ) {
        let Self {
            controller,
            capture_writer,
            ..
        } = self;
        let NativeBridgeDuplexController { render, capture } = controller;
        (render, capture, capture_writer)
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeControllerError> {
        self.controller.heartbeat()
    }

    pub fn close(self) -> Result<(), NativeBridgeControllerError> {
        self.controller.close()
    }
}

#[cfg(windows)]
impl NativeBridgeController {
    pub fn create(
        device_path: &str,
        mapping_path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        // The secured broker requires an actual section for OPEN. Keep this
        // constructor as the compatibility entry point, but use the same
        // mapped-file ownership path as the explicit constructor so it cannot
        // create a user-mode session that the native driver must reject.
        Self::create_with_section(device_path, mapping_path, hello)
    }

    pub fn create_with_section(
        device_path: &str,
        mapping_path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        Self::create_with_section_initial(device_path, mapping_path, hello, None)
    }

    /// Publish a validated first capture block before broker OPEN makes the
    /// lease visible to an already-running recording endpoint.
    pub fn create_with_section_primed(
        device_path: &str,
        mapping_path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
        initial_samples: &[f64],
    ) -> Result<Self, NativeBridgeControllerError> {
        Self::create_with_section_initial(device_path, mapping_path, hello, Some(initial_samples))
    }

    fn create_with_section_initial(
        device_path: &str,
        mapping_path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
        initial_samples: Option<&[f64]>,
    ) -> Result<Self, NativeBridgeControllerError> {
        let client = NativeBridgeControlClient::open(device_path)
            .map_err(NativeBridgeControllerError::Windows)?;
        let info = client
            .query()
            .map_err(NativeBridgeControllerError::Windows)?;
        let session =
            NativeBridgeSession::create_for_driver(mapping_path, hello, &info, initial_samples)
                .map_err(NativeBridgeControllerError::Session)?;
        Self::claim_prepared_section(client, session)
    }

    /// Claim a fully prepared mapping after its audio workers are ready.
    /// The caller owns the session exclusively; this consumes it and preserves
    /// the primed sequence. Failure removes the session's owned mapping.
    pub fn activate_prepared_section(
        device_path: &str,
        session: NativeBridgeSession,
    ) -> Result<Self, NativeBridgeControllerError> {
        let client = match NativeBridgeControlClient::open(device_path) {
            Ok(client) => client,
            Err(error) => {
                let _ = session.remove_owned_mapping();
                return Err(NativeBridgeControllerError::Windows(error));
            }
        };
        Self::claim_prepared_section(client, session)
    }

    fn claim_prepared_section(
        client: NativeBridgeControlClient,
        session: NativeBridgeSession,
    ) -> Result<Self, NativeBridgeControllerError> {
        let hello = session.hello().clone();
        let section = match NativeBridgeSectionHandle::for_file(
            &session.mapping_path,
            session.mapping_bytes() as u32,
        ) {
            Ok(section) => section,
            Err(error) => {
                let _ = session.remove_owned_mapping();
                return Err(NativeBridgeControllerError::Windows(error));
            }
        };
        if let Err(error) =
            client.open_bridge_with_mapping(&hello, section.raw_handle(), section.mapping_bytes())
        {
            drop(section);
            let _ = session.remove_owned_mapping();
            return Err(NativeBridgeControllerError::Windows(error));
        }
        // The driver owns the lease from here; its HEARTBEAT result is the
        // only liveness decision (a stalled owner may renew, spec 17 §5).
        let mut session = session;
        session.defer_lease_to_driver();
        Ok(Self {
            client,
            session: Some(session),
            section: Some(section),
            closed: false,
        })
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeControllerError> {
        let session = self.live();
        if let Some(section) = &self.section {
            self.client
                .heartbeat_with_mapping(
                    session.hello(),
                    section.raw_handle(),
                    section.mapping_bytes(),
                )
                .map_err(NativeBridgeControllerError::Windows)?;
        } else {
            self.client
                .heartbeat(session.hello())
                .map_err(NativeBridgeControllerError::Windows)?;
        }
        self.live_mut()
            .heartbeat()
            .map_err(NativeBridgeControllerError::Session)
    }

    fn lease_ms(&self) -> u32 {
        self.live().hello().lease_ms
    }

    pub fn generation(&self) -> u64 {
        self.live().hello().generation
    }

    fn bus_id(&self) -> audiorouter_domain::EntityId {
        audiorouter_domain::EntityId::new(self.live().hello().bus_id.clone())
    }

    /// The bridge session. It is `None` only inside `close` (which consumes
    /// the controller) and `Drop`, so every other method can rely on it;
    /// those two paths read the `Option` directly and never call this.
    #[allow(clippy::expect_used)]
    fn live(&self) -> &NativeBridgeSession {
        self.session
            .as_ref()
            .expect("native bridge session remains owned until close")
    }

    /// Mutable form of [`Self::live`], with the same invariant.
    #[allow(clippy::expect_used)]
    fn live_mut(&mut self) -> &mut NativeBridgeSession {
        self.session
            .as_mut()
            .expect("native bridge session remains owned until close")
    }

    pub fn write(&mut self, samples: &[f32]) -> Result<u64, NativeBridgeControllerError> {
        self.live_mut()
            .write(samples)
            .map_err(NativeBridgeControllerError::Session)
    }

    pub fn read_into(
        &self,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        self.live()
            .read_into(samples)
            .map_err(NativeBridgeControllerError::Session)
    }

    pub fn read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        self.live()
            .read_into_after(minimum_sequence, samples)
            .map_err(NativeBridgeControllerError::Session)
    }

    /// Publish float64 samples without narrowing (capture-sink leases).
    pub fn write_f64(&mut self, samples: &[f64]) -> Result<u64, NativeBridgeControllerError> {
        self.live_mut()
            .write_f64(samples)
            .map_err(NativeBridgeControllerError::Session)
    }

    /// Read a float64 block newer than `minimum_sequence` (render-source leases).
    pub fn read_into_f64_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f64],
    ) -> Result<NativeBridgeFloat64BlockHeader, NativeBridgeControllerError> {
        self.live()
            .read_into_f64_after(minimum_sequence, samples)
            .map_err(NativeBridgeControllerError::Session)
    }

    /// Driver-written stream counters for this lease (17 §5.2).
    pub fn counters(&self) -> NativeBridgeStreamCounters {
        self.live().counters()
    }

    /// Driver-written `SetWritePacket` outcomes for this lease (17 §5.2).
    pub fn packet_counters(&self) -> NativeBridgePacketCounters {
        self.live().packet_counters()
    }

    /// Last block sequence the driver consumed (capture-sink flow control).
    pub fn consumer_sequence(&self) -> u64 {
        self.live().consumer_sequence()
    }

    /// The driver's capability report, read over this controller's handle.
    pub fn query_driver(&self) -> Result<NativeBridgeDriverInfo, NativeBridgeControllerError> {
        self.client
            .query()
            .map_err(NativeBridgeControllerError::Windows)
    }

    /// Create the realtime producer view for this negotiated bridge. The
    /// returned writer owns an independent file mapping and may be shared as
    /// an `AudioTap`; lease heartbeat and close remain owned by this
    /// controller.
    pub fn realtime_writer(
        &self,
    ) -> Result<NativeBridgeRealtimeWriter, NativeBridgeControllerError> {
        self.live()
            .realtime_writer()
            .map_err(NativeBridgeControllerError::Session)
    }

    /// Release the broker lease without flushing or deleting its mapping.
    /// Audio workers may retain independent views until final counters have
    /// been read. Call `close` afterwards to finish owned-file cleanup.
    pub fn deactivate(&mut self) -> Result<(), NativeBridgeControllerError> {
        if self.closed {
            return Ok(());
        }
        let hello = self.live().hello();
        let close_result = if let Some(section) = self.section.as_ref() {
            self.client
                .close_with_mapping(hello, section.raw_handle(), section.mapping_bytes())
                .map_err(NativeBridgeControllerError::Windows)
        } else {
            self.client
                .close(hello)
                .map_err(NativeBridgeControllerError::Windows)
        };
        close_result?;
        // Mark the broker lease closed before any later cleanup can run. If
        // the request above fails, this assignment is not reached and Drop
        // retains its best-effort retry path.
        self.closed = true;
        Ok(())
    }

    pub fn close(mut self) -> Result<(), NativeBridgeControllerError> {
        self.deactivate()?;
        self.section.take();
        // Only `close` (which consumes `self`) and `Drop` take the session.
        let Some(mut session) = self.session.take() else {
            return Ok(());
        };
        let flush_result = session
            .flush()
            .map_err(NativeBridgeControllerError::Session);
        let mapping_result = session
            .remove_owned_mapping()
            .map_err(NativeBridgeControllerError::Session);
        flush_result.and(mapping_result)
    }
}

#[cfg(windows)]
impl Drop for NativeBridgeController {
    fn drop(&mut self) {
        // Best-effort release for panic/error paths. The kernel lease timeout
        // remains the final recovery boundary when close cannot be delivered.
        if self.closed {
            self.section.take();
            if let Some(session) = self.session.take() {
                let _ = session.remove_owned_mapping();
            }
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if let Some(section) = &self.section {
            let _ = self.client.close_with_mapping(
                session.hello(),
                section.raw_handle(),
                section.mapping_bytes(),
            );
        } else {
            let _ = self.client.close(session.hello());
        }
    }
}

#[cfg(windows)]
/// Owns one project-owned capture-sink lease and the realtime tap that
/// publishes processed graph blocks into it. The controller remains the sole
/// owner of heartbeat/close operations; the tap only performs its bounded
/// callback handoff.
pub struct NativeBridgeCaptureSinkBinding {
    bus_id: audiorouter_domain::EntityId,
    generation: u64,
    controller: NativeBridgeController,
    writer: std::sync::Arc<NativeBridgeRealtimeWriter>,
    last_heartbeat: std::time::Instant,
    heartbeat_interval: std::time::Duration,
}

#[cfg(windows)]
/// Owns one project-owned render-source lease. The control thread owns the
/// controller and its heartbeat/close lifecycle; an endpoint worker may use
/// the read-only bridge view after the binding has been validated.
pub struct NativeBridgeRenderSourceBinding {
    bus_id: audiorouter_domain::EntityId,
    generation: u64,
    frames_per_quantum: u16,
    controller: NativeBridgeController,
    last_heartbeat: std::time::Instant,
    heartbeat_interval: std::time::Duration,
}

#[cfg(windows)]
impl NativeBridgeRenderSourceBinding {
    pub fn create(
        device_path: &str,
        mapping_path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        if hello.direction != audiorouter_protocol::AudioBridgeDirection::RenderSource {
            return Err(NativeBridgeControllerError::InvalidDuplex);
        }
        let bus_id = audiorouter_domain::EntityId::new(hello.bus_id.clone());
        let generation = hello.generation;
        let frames_per_quantum = hello.frames_per_quantum;
        let heartbeat_interval =
            std::time::Duration::from_millis(u64::from(hello.lease_ms / 2).max(1));
        let controller = NativeBridgeController::create(device_path, mapping_path, hello)?;
        Ok(Self {
            bus_id,
            generation,
            frames_per_quantum,
            controller,
            last_heartbeat: std::time::Instant::now(),
            heartbeat_interval,
        })
    }

    pub fn bus_id(&self) -> &audiorouter_domain::EntityId {
        &self.bus_id
    }

    /// Frames of one block read from this lease: what a worker pass gets from
    /// the bridge at a time.
    pub fn frames_per_quantum(&self) -> u16 {
        self.frames_per_quantum
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeControllerError> {
        self.controller.heartbeat()
    }

    /// Refresh the prepared render-source lease only when its negotiated
    /// cadence is due. The endpoint worker owns the controller after transfer.
    pub fn heartbeat_if_due(&mut self) -> Result<(), NativeBridgeControllerError> {
        let now = std::time::Instant::now();
        if now.duration_since(self.last_heartbeat) < self.heartbeat_interval {
            return Ok(());
        }
        self.heartbeat()?;
        self.last_heartbeat = now;
        Ok(())
    }

    pub fn read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        self.controller.read_into_after(minimum_sequence, samples)
    }

    /// Transfer the negotiated controller to a stopped input worker. The
    /// caller must preserve the binding's bus and generation checks before
    /// consuming this value; after transfer the worker owns heartbeat/close.
    pub fn into_controller(self) -> NativeBridgeController {
        self.controller
    }

    pub fn close(self) -> Result<(), NativeBridgeControllerError> {
        self.controller.close()
    }
}

#[cfg(windows)]
impl NativeBridgeCaptureSinkBinding {
    /// Half the driver lease: how often the control thread must renew it.
    pub fn heartbeat_interval(&self) -> std::time::Duration {
        self.heartbeat_interval
    }

    pub fn create(
        device_path: &str,
        mapping_path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeControllerError> {
        if hello.direction != audiorouter_protocol::AudioBridgeDirection::CaptureSink {
            return Err(NativeBridgeControllerError::InvalidDuplex);
        }
        let bus_id = audiorouter_domain::EntityId::new(hello.bus_id.clone());
        let generation = hello.generation;
        let heartbeat_interval =
            std::time::Duration::from_millis(u64::from(hello.lease_ms / 2).max(1));
        let controller = NativeBridgeController::create(device_path, mapping_path, hello)?;
        let writer = controller.realtime_writer()?;
        Ok(Self {
            bus_id,
            generation,
            controller,
            writer: std::sync::Arc::new(writer),
            last_heartbeat: std::time::Instant::now(),
            heartbeat_interval,
        })
    }

    pub fn bus_id(&self) -> &audiorouter_domain::EntityId {
        &self.bus_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeControllerError> {
        self.controller.heartbeat()
    }

    /// Refresh the capture-sink lease only when its negotiated cadence is
    /// due. This is called from the control/lifecycle thread, never the tap.
    pub fn heartbeat_if_due(&mut self) -> Result<(), NativeBridgeControllerError> {
        let now = std::time::Instant::now();
        if now.duration_since(self.last_heartbeat) < self.heartbeat_interval {
            return Ok(());
        }
        self.heartbeat()?;
        self.last_heartbeat = now;
        Ok(())
    }

    pub fn published_blocks(&self) -> u64 {
        self.writer.published_blocks()
    }

    pub fn writer(&self) -> std::sync::Arc<NativeBridgeRealtimeWriter> {
        std::sync::Arc::clone(&self.writer)
    }

    pub fn close(self) -> Result<(), NativeBridgeControllerError> {
        self.controller.close()
    }
}

#[cfg(windows)]
trait NativeRenderSource {
    fn read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError>;
}

#[cfg(windows)]
impl NativeRenderSource for NativeBridgeController {
    fn read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError> {
        NativeBridgeController::read_into_after(self, minimum_sequence, samples)
    }
}

#[cfg(windows)]
impl NativeBridgeControlClient {
    /// Opens the secured driver endpoint explicitly; discovery never opens it.
    pub fn open(path: &str) -> Result<Self, windows::core::Error> {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE, OPEN_EXISTING,
        };
        let mut wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 copy of `path` alive for the
        // call; no security attributes or template are passed. The returned handle
        // is owned by `Self` and closed exactly once by `Drop`.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_mut_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )?
        };
        Ok(Self { handle })
    }

    pub fn open_bridge(
        &self,
        hello: &audiorouter_protocol::AudioBridgeHello,
    ) -> Result<(), windows::core::Error> {
        let request = native_bridge_open_request_ex(hello, 0, 0).map_err(|_| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "invalid hello",
            )
        })?;
        self.ioctl(IOCTL_AUDIOROUTER_BRIDGE_OPEN, &request)
    }

    pub fn open_bridge_with_mapping(
        &self,
        hello: &audiorouter_protocol::AudioBridgeHello,
        section_handle: u64,
        mapping_bytes: u32,
    ) -> Result<(), windows::core::Error> {
        let request =
            native_bridge_open_request_ex(hello, section_handle, mapping_bytes).map_err(|_| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "invalid hello or mapping",
                )
            })?;
        self.ioctl(IOCTL_AUDIOROUTER_BRIDGE_OPEN, &request)
    }

    pub fn heartbeat(
        &self,
        hello: &audiorouter_protocol::AudioBridgeHello,
    ) -> Result<(), windows::core::Error> {
        let request = native_bridge_open_request_ex(hello, 0, 0).map_err(|_| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "invalid hello",
            )
        })?;
        self.ioctl(IOCTL_AUDIOROUTER_BRIDGE_HEARTBEAT, &request)
    }

    pub fn heartbeat_with_mapping(
        &self,
        hello: &audiorouter_protocol::AudioBridgeHello,
        section_handle: u64,
        mapping_bytes: u32,
    ) -> Result<(), windows::core::Error> {
        let request =
            native_bridge_open_request_ex(hello, section_handle, mapping_bytes).map_err(|_| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "invalid hello or mapping",
                )
            })?;
        self.ioctl(IOCTL_AUDIOROUTER_BRIDGE_HEARTBEAT, &request)
    }

    pub fn close(
        &self,
        hello: &audiorouter_protocol::AudioBridgeHello,
    ) -> Result<(), windows::core::Error> {
        let request = native_bridge_open_request_ex(hello, 0, 0).map_err(|_| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "invalid hello",
            )
        })?;
        self.ioctl(IOCTL_AUDIOROUTER_BRIDGE_CLOSE, &request)
    }

    pub fn close_with_mapping(
        &self,
        hello: &audiorouter_protocol::AudioBridgeHello,
        section_handle: u64,
        mapping_bytes: u32,
    ) -> Result<(), windows::core::Error> {
        let request =
            native_bridge_open_request_ex(hello, section_handle, mapping_bytes).map_err(|_| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "invalid hello or mapping",
                )
            })?;
        self.ioctl(IOCTL_AUDIOROUTER_BRIDGE_CLOSE, &request)
    }

    /// Reads the driver's protocol, version, limits and capabilities. Call
    /// `check_compatible` before opening a lease.
    pub fn query(&self) -> Result<NativeBridgeDriverInfo, windows::core::Error> {
        use windows::Win32::System::IO::DeviceIoControl;
        let mut raw = NativeBridgeDriverInfoRaw::default();
        let mut returned = 0_u32;
        // SAFETY: `raw` is a live, writable #[repr(C)] buffer of exactly the
        // size passed; METHOD_BUFFERED copies at most that many bytes back.
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_AUDIOROUTER_BRIDGE_QUERY,
                None,
                0,
                Some(&mut raw as *mut NativeBridgeDriverInfoRaw as *mut std::ffi::c_void),
                std::mem::size_of::<NativeBridgeDriverInfoRaw>() as u32,
                Some(&mut returned),
                None,
            )?
        };
        if returned as usize != std::mem::size_of::<NativeBridgeDriverInfoRaw>() {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x8007_000Du32 as i32),
                "driver returned a short capability report",
            ));
        }
        Ok(raw.into())
    }

    fn ioctl<T>(&self, code: u32, request: &T) -> Result<(), windows::core::Error> {
        use windows::Win32::System::IO::DeviceIoControl;
        let mut returned = 0;
        // SAFETY: `self.handle` is the device handle owned by this client. Every
        // caller passes a `#[repr(C)]` request struct (`NativeBridgeOpenRequest` or
        // `NativeBridgeOpenRequestEx`) by reference, so the input pointer is valid
        // for `size_of::<T>()` readable bytes during this synchronous
        // (non-overlapped) call; no output buffer is supplied and `returned` is a
        // live local.
        unsafe {
            DeviceIoControl(
                self.handle,
                code,
                Some(request as *const T as *const std::ffi::c_void),
                std::mem::size_of::<T>() as u32,
                None,
                0,
                Some(&mut returned),
                None,
            )?
        };
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for NativeBridgeControlClient {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was returned by `CreateFileW` in `open`, is owned only
        // by this client, and is closed exactly once here.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

#[cfg(windows)]
fn native_bridge_open_request(
    hello: &audiorouter_protocol::AudioBridgeHello,
    section_handle: u64,
    mapping_bytes: u32,
) -> Result<NativeBridgeOpenRequest, ()> {
    hello
        .validate_with_max_channels(NATIVE_DRIVER_MAX_CHANNELS)
        .map_err(|_| ())?;
    native_bridge_cable_index(&hello.bus_id).ok_or(())?;
    let encoded: Vec<u16> = hello.bus_id.encode_utf16().collect();
    if encoded.len() > 64 || encoded.len() * std::mem::size_of::<u16>() > 128 {
        return Err(());
    }
    let mut bus_id = [0; 64];
    bus_id[..encoded.len()].copy_from_slice(&encoded);
    let payload_bytes = usize::from(hello.channels) * usize::from(hello.frames_per_quantum) * 8;
    let protocol_minor = match (section_handle, mapping_bytes as usize) {
        (0, 0) => NATIVE_DRIVER_BRIDGE_PROTOCOL_MINOR,
        (0, _) => return Err(()),
        (_, bytes) if bytes == BRIDGE_PAYLOAD_OFFSET + payload_bytes => {
            NATIVE_DRIVER_BRIDGE_PROTOCOL_MINOR
        }
        (_, bytes) if bytes == BRIDGE_PAYLOAD_OFFSET_V2 + payload_bytes => 2,
        _ => return Err(()),
    };
    Ok(NativeBridgeOpenRequest {
        protocol_major: NATIVE_DRIVER_BRIDGE_PROTOCOL_MAJOR,
        protocol_minor,
        bus_id_bytes: (encoded.len() * 2) as u16,
        channels: hello.channels,
        frames_per_quantum: hello.frames_per_quantum,
        sample_rate_hz: hello.sample_rate_hz,
        lease_ms: hello.lease_ms,
        generation: hello.generation,
        section_handle,
        mapping_bytes,
        reserved2: 0,
        bus_id,
        direction: match hello.direction {
            audiorouter_protocol::AudioBridgeDirection::RenderSource => 1,
            audiorouter_protocol::AudioBridgeDirection::CaptureSink => 2,
        },
    })
}

#[cfg(windows)]
fn native_bridge_open_request_ex(
    hello: &audiorouter_protocol::AudioBridgeHello,
    section_handle: u64,
    mapping_bytes: u32,
) -> Result<NativeBridgeOpenRequestEx, ()> {
    Ok(NativeBridgeOpenRequestEx {
        request: native_bridge_open_request(hello, section_handle, mapping_bytes)?,
        extension: NativeBridgeOpenExtension {
            extension_bytes: NATIVE_DRIVER_OPEN_EXTENSION_BYTES,
            flags: NATIVE_DRIVER_OPEN_FLAG_FLOAT64,
            reserved: [0; 14],
        },
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EndpointInfo {
    pub id: String,
    pub direction: EndpointDirection,
    pub default_period_100ns: i64,
    pub minimum_period_100ns: i64,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub format_tag: u16,
    pub channel_mask: u32,
    pub subformat_guid: String,
}

impl EndpointInfo {
    /// Whether this metadata describes interleaved IEEE float32 samples.
    /// Extensible formats are accepted only when their preserved subformat
    /// identity identifies IEEE float; a generic 32-bit container is not
    /// sufficient for callers that decode samples as `f32`.
    pub fn is_ieee_float32(&self) -> bool {
        self.bits_per_sample == 32
            && (self.format_tag == 3
                || (self.format_tag == 0xfffe
                    && self
                        .subformat_guid
                        .to_ascii_lowercase()
                        .contains("00000003")))
    }

    /// Return the interleaved byte stride implied by the endpoint's mix
    /// format. This is a checked metadata helper for packet-copy callers; it
    /// does not open or initialize the endpoint.
    pub fn bytes_per_frame(&self) -> Result<usize, AudioError> {
        if self.channels == 0 || self.bits_per_sample == 0 || self.bits_per_sample % 8 != 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        (usize::from(self.channels))
            .checked_mul(usize::from(self.bits_per_sample / 8))
            .ok_or(AudioError::InvalidFrameSize)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndpointChange {
    Added(EndpointInfo),
    Removed(EndpointInfo),
    Changed {
        before: EndpointInfo,
        after: EndpointInfo,
    },
}

/// Result of resolving a previously persisted endpoint binding against a
/// fresh read-only snapshot. Missing and direction-changed bindings are
/// explicit so a reconnect path cannot silently substitute another device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndpointBindingResolution {
    Available(EndpointInfo),
    Missing {
        id: String,
        direction: EndpointDirection,
    },
    DirectionChanged {
        id: String,
        expected: EndpointDirection,
        actual: EndpointDirection,
    },
    FormatChanged {
        expected: EndpointInfo,
        actual: EndpointInfo,
    },
}

/// Resolve one exact opaque endpoint ID without opening or initializing it.
/// A caller may decide how to present `Missing` or `DirectionChanged`, but the
/// adapter deliberately does not choose a replacement endpoint.
pub fn resolve_endpoint_binding(
    snapshot: &[EndpointInfo],
    id: &str,
    direction: EndpointDirection,
) -> EndpointBindingResolution {
    match snapshot.iter().find(|endpoint| endpoint.id == id) {
        Some(endpoint) if endpoint.direction == direction => {
            EndpointBindingResolution::Available(endpoint.clone())
        }
        Some(endpoint) => EndpointBindingResolution::DirectionChanged {
            id: id.to_owned(),
            expected: direction,
            actual: endpoint.direction,
        },
        None => EndpointBindingResolution::Missing {
            id: id.to_owned(),
            direction,
        },
    }
}

/// Resolve a persisted binding while requiring its previously negotiated mix
/// format to remain unchanged. Format changes are surfaced for deliberate
/// renegotiation; this helper never opens a stream or silently resamples.
pub fn resolve_endpoint_binding_with_format(
    snapshot: &[EndpointInfo],
    expected: &EndpointInfo,
) -> EndpointBindingResolution {
    match resolve_endpoint_binding(snapshot, &expected.id, expected.direction) {
        EndpointBindingResolution::Available(actual)
            if actual.sample_rate_hz == expected.sample_rate_hz
                && actual.channels == expected.channels
                && actual.bits_per_sample == expected.bits_per_sample
                && actual.format_tag == expected.format_tag
                && actual.channel_mask == expected.channel_mask
                && actual.subformat_guid == expected.subformat_guid =>
        {
            EndpointBindingResolution::Available(actual)
        }
        EndpointBindingResolution::Available(actual) => EndpointBindingResolution::FormatChanged {
            expected: expected.clone(),
            actual,
        },
        other => other,
    }
}

/// Diff two metadata snapshots by opaque endpoint ID. This is a control-plane
/// polling helper; it never rebinding a missing endpoint or opens a stream.
pub fn diff_endpoint_snapshots(
    previous: &[EndpointInfo],
    current: &[EndpointInfo],
) -> Vec<EndpointChange> {
    // Windows does not promise a stable enumeration order. Sort private
    // clones so reconnect/event consumers receive reproducible change order
    // without mutating either caller-owned snapshot.
    let mut previous = previous.to_vec();
    let mut current = current.to_vec();
    previous.sort_by(|left, right| left.id.cmp(&right.id));
    current.sort_by(|left, right| left.id.cmp(&right.id));
    let mut changes = Vec::new();
    for before in &previous {
        match current.iter().find(|after| after.id == before.id) {
            Some(after) if after != before => changes.push(EndpointChange::Changed {
                before: before.clone(),
                after: after.clone(),
            }),
            Some(_) => {}
            None => changes.push(EndpointChange::Removed(before.clone())),
        }
    }
    for after in &current {
        if !previous.iter().any(|before| before.id == after.id) {
            changes.push(EndpointChange::Added(after.clone()));
        }
    }
    changes
}

/// Diff identity/state-only snapshots without requiring endpoint activation.
/// This seam is used for deterministic transition tests and for unavailable
/// devices whose format metadata cannot be queried.
pub fn diff_endpoint_state_snapshots(
    previous: &[EndpointStateInfo],
    current: &[EndpointStateInfo],
) -> Vec<EndpointStateChange> {
    let mut previous = previous.to_vec();
    let mut current = current.to_vec();
    previous.sort_by(|left, right| left.id.cmp(&right.id));
    current.sort_by(|left, right| left.id.cmp(&right.id));
    let mut changes = Vec::new();
    for before in &previous {
        match current.iter().find(|after| after.id == before.id) {
            Some(after) if after != before => changes.push(EndpointStateChange::Changed {
                before: before.clone(),
                after: after.clone(),
            }),
            Some(_) => {}
            None => changes.push(EndpointStateChange::Removed(before.clone())),
        }
    }
    for after in &current {
        if !previous.iter().any(|before| before.id == after.id) {
            changes.push(EndpointStateChange::Added(after.clone()));
        }
    }
    changes
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapturePacket {
    pub frames: u32,
    pub flags: u32,
    pub device_position: u64,
    pub qpc_position: u64,
}

/// A capture source that copies one bounded packet into caller-owned
/// interleaved float32 storage. Implementations must not wait or allocate.
pub trait AudioCaptureSource {
    fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError>;

    /// Whether another packet is already waiting after the one just read.
    /// Lets the feeder skip stale packets after a stall without ever
    /// dropping the newest one. Sources that cannot tell report `false`.
    fn has_queued_packet(&self) -> bool {
        false
    }
}

/// Maximum packet storage a native adapter may reserve for quantum
/// accumulation. A caller chooses a smaller bound when the endpoint permits
/// it; this ceiling prevents a device-reported period from causing an
/// unbounded preparation allocation.
pub const MAX_FLOAT32_ACCUMULATOR_FRAMES: usize = 4_096;
const RENDER_CARRY_QUANTA: usize = 64;

/// Fixed-capacity interleaved float32 packet accumulator for the engine's
/// fixed quantum. WASAPI packets may be shorter, longer, or split at an
/// unrelated period boundary. The accumulator accepts only complete frames,
/// returns the number of source bytes consumed, and yields complete quanta
/// through [`Self::pop_into`]. All storage is allocated by `new`; `push` and
/// `pop_into` never allocate, wait, or access Windows.
pub struct Float32PacketAccumulator {
    channels: usize,
    quantum_frames: usize,
    pending_frames: usize,
    bytes: Vec<u8>,
}

impl Float32PacketAccumulator {
    pub fn new(
        channels: usize,
        quantum_frames: usize,
        capacity_frames: usize,
    ) -> Result<Self, AudioError> {
        if channels == 0
            || quantum_frames == 0
            || capacity_frames < quantum_frames
            || capacity_frames > MAX_FLOAT32_ACCUMULATOR_FRAMES
        {
            return Err(AudioError::InvalidFrameSize);
        }
        let bytes = capacity_frames
            .checked_mul(channels)
            .and_then(|samples| samples.checked_mul(std::mem::size_of::<f32>()))
            .ok_or(AudioError::InvalidFrameSize)?;
        Ok(Self {
            channels,
            quantum_frames,
            pending_frames: 0,
            bytes: vec![0; bytes],
        })
    }

    pub fn pending_frames(&self) -> usize {
        self.pending_frames
    }

    /// Discard a partial packet during endpoint invalidation or stream
    /// replacement. Old samples must not be completed or replayed after a
    /// recovery boundary.
    pub fn reset(&mut self) {
        self.pending_frames = 0;
    }

    /// Copy as many complete interleaved frames as fit and return the number
    /// of source bytes consumed. The caller can submit the remainder on the
    /// next nonblocking iteration; no source memory is retained.
    pub fn push(&mut self, source: &[u8]) -> Result<usize, AudioError> {
        let bytes_per_frame = self.channels * std::mem::size_of::<f32>();
        if source.len() % bytes_per_frame != 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        let capacity_frames = self.bytes.len() / bytes_per_frame;
        let writable_frames = capacity_frames.saturating_sub(self.pending_frames);
        let frames = writable_frames.min(source.len() / bytes_per_frame);
        let bytes = frames * bytes_per_frame;
        let start = self.pending_frames * bytes_per_frame;
        self.bytes[start..start + bytes].copy_from_slice(&source[..bytes]);
        self.pending_frames += frames;
        Ok(bytes)
    }

    /// Append mono float32 input to a stereo graph quantum by copying each
    /// sample into both output channels. Returns the number of mono source
    /// bytes consumed so callers can retain any bounded remainder.
    pub fn push_mono_as_stereo(&mut self, source: &[u8]) -> Result<usize, AudioError> {
        if self.channels != 2 || source.len() % std::mem::size_of::<f32>() != 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        let capacity_frames = self.bytes.len() / (2 * std::mem::size_of::<f32>());
        let writable_frames = capacity_frames.saturating_sub(self.pending_frames);
        let frames = writable_frames.min(source.len() / std::mem::size_of::<f32>());
        let destination_start = self.pending_frames * 2 * std::mem::size_of::<f32>();
        for frame in 0..frames {
            let source_start = frame * std::mem::size_of::<f32>();
            let destination_frame = destination_start + frame * 2 * std::mem::size_of::<f32>();
            let sample = &source[source_start..source_start + std::mem::size_of::<f32>()];
            self.bytes[destination_frame..destination_frame + 4].copy_from_slice(sample);
            self.bytes[destination_frame + 4..destination_frame + 8].copy_from_slice(sample);
        }
        self.pending_frames += frames;
        Ok(frames * std::mem::size_of::<f32>())
    }

    /// Decode one complete quantum into a caller-owned engine block. Returns
    /// `false` when fewer than one quantum is pending; the pending bytes stay
    /// intact for the next packet.
    pub fn pop_into(
        &mut self,
        destination: &mut audiorouter_engine::AudioBlock,
    ) -> Result<bool, AudioError> {
        if destination.channels() != self.channels || destination.frames() != self.quantum_frames {
            return Err(AudioError::InvalidFrameSize);
        }
        if self.pending_frames < self.quantum_frames {
            return Ok(false);
        }
        let quantum_bytes = self.quantum_frames * self.channels * std::mem::size_of::<f32>();
        decode_interleaved_float32(&self.bytes[..quantum_bytes], self.channels, destination)?;
        let remaining_frames = self.pending_frames - self.quantum_frames;
        let remaining_bytes = remaining_frames * self.channels * std::mem::size_of::<f32>();
        self.bytes
            .copy_within(quantum_bytes..quantum_bytes + remaining_bytes, 0);
        self.pending_frames = remaining_frames;
        Ok(true)
    }
}

/// Fixed-capacity interleaved linear resampler for an adapter boundary whose
/// source and destination clocks use different rates. The FIFO and phase are
/// retained across calls, so packet and quantum boundaries cannot reset the
/// interpolation state. Construction is control-plane work; `push` and
/// `pop_into` are bounded and allocation-free.
pub struct InterleavedStreamingResampler {
    channels: usize,
    capacity_frames: usize,
    source_rate_hz: u32,
    destination_rate_hz: u32,
    fifo: Vec<f32>,
    read_frame: usize,
    queued_frames: usize,
    phase: f64,
}

impl InterleavedStreamingResampler {
    pub fn new(
        channels: usize,
        capacity_frames: usize,
        source_rate_hz: u32,
        destination_rate_hz: u32,
    ) -> Result<Self, AudioError> {
        if channels == 0
            || !(1..=MAX_FLOAT32_ACCUMULATOR_FRAMES).contains(&capacity_frames)
            || !(8_000..=192_000).contains(&source_rate_hz)
            || !(8_000..=192_000).contains(&destination_rate_hz)
        {
            return Err(AudioError::InvalidFrameSize);
        }
        let samples = capacity_frames
            .checked_mul(channels)
            .ok_or(AudioError::InvalidFrameSize)?;
        Ok(Self {
            channels,
            capacity_frames,
            source_rate_hz,
            destination_rate_hz,
            fifo: vec![0.0; samples],
            read_frame: 0,
            queued_frames: 0,
            phase: 0.0,
        })
    }

    pub fn queued_frames(&self) -> usize {
        self.queued_frames
    }

    pub fn source_rate_hz(&self) -> u32 {
        self.source_rate_hz
    }

    pub fn destination_rate_hz(&self) -> u32 {
        self.destination_rate_hz
    }

    /// Return the maximum number of complete destination frames that can be
    /// produced without underflow. The interpolation look-ahead sample is
    /// included in the bound.
    pub fn available_output_frames(&self) -> usize {
        if self.queued_frames < 2 {
            return 0;
        }
        let ratio = f64::from(self.source_rate_hz) / f64::from(self.destination_rate_hz);
        (((self.queued_frames - 1) as f64 - self.phase) / ratio)
            .ceil()
            .max(0.0) as usize
    }

    pub fn reset(&mut self) {
        self.read_frame = 0;
        self.queued_frames = 0;
        self.phase = 0.0;
    }

    /// Append complete interleaved float32 frames. The whole input is
    /// admitted or rejected; partial admission would make packet ownership
    /// ambiguous for the realtime caller.
    pub fn push(&mut self, source: &[f32]) -> Result<usize, AudioError> {
        if source.len() % self.channels != 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        let frames = source.len() / self.channels;
        if frames > self.capacity_frames.saturating_sub(self.queued_frames) {
            return Ok(0);
        }
        for frame in 0..frames {
            let destination = (self.read_frame + self.queued_frames + frame) % self.capacity_frames;
            let destination_start = destination * self.channels;
            let source_start = frame * self.channels;
            for channel in 0..self.channels {
                let sample = source[source_start + channel];
                self.fifo[destination_start + channel] =
                    if sample.is_finite() { sample } else { 0.0 };
            }
        }
        self.queued_frames += frames;
        Ok(frames)
    }

    /// Produce exactly `destination.len() / channels` frames, or clear the
    /// destination and return zero when interpolation needs more source data.
    pub fn pop_into(&mut self, destination: &mut [f32]) -> Result<usize, AudioError> {
        if destination.len() % self.channels != 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        destination.fill(0.0);
        let frames = destination.len() / self.channels;
        let ratio = f64::from(self.source_rate_hz) / f64::from(self.destination_rate_hz);
        for frame in 0..frames {
            let position = self.phase + frame as f64 * ratio;
            let lower = position.floor() as usize;
            if lower + 1 >= self.queued_frames {
                return Ok(0);
            }
        }
        for frame in 0..frames {
            let position = self.phase + frame as f64 * ratio;
            let lower = position.floor() as usize;
            let fraction = (position - lower as f64) as f32;
            let first_frame = (self.read_frame + lower) % self.capacity_frames;
            let second_frame = (self.read_frame + lower + 1) % self.capacity_frames;
            for channel in 0..self.channels {
                let first = self.fifo[first_frame * self.channels + channel];
                let second = self.fifo[second_frame * self.channels + channel];
                destination[frame * self.channels + channel] = first + (second - first) * fraction;
            }
        }
        self.phase += frames as f64 * ratio;
        let consumed = (self.phase.floor() as usize).min(self.queued_frames.saturating_sub(1));
        self.read_frame = (self.read_frame + consumed) % self.capacity_frames;
        self.queued_frames -= consumed;
        self.phase -= consumed as f64;
        Ok(frames)
    }
}

/// Result of one nonblocking endpoint pump. Counts are control/diagnostic
/// data; the pump itself does not log or allocate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WasapiSchedulerPump {
    pub packets: u32,
    pub captured_frames: u32,
    pub processed_quanta: u32,
    pub rendered_frames: u32,
    pub dropped_render_frames: u32,
    /// Number of bounded pump attempts that found render carry pending but
    /// no device capacity. The carry remains queued; this is not a drop.
    pub render_backpressure_events: u32,
}

fn bounded_pump<E, F>(
    max_packets: u32,
    stop_when_empty: bool,
    mut pump: F,
) -> Result<WasapiSchedulerPump, E>
where
    F: FnMut() -> Result<WasapiSchedulerPump, E>,
{
    let mut total = WasapiSchedulerPump::default();
    let budget = max_packets.min(MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE);
    for _ in 0..budget {
        let result = pump()?;
        let packetless = result.packets == 0;
        total.accumulate(result);
        if stop_when_empty && packetless {
            break;
        }
    }
    Ok(total)
}

impl WasapiSchedulerPump {
    fn accumulate(&mut self, other: Self) {
        self.packets = self.packets.saturating_add(other.packets);
        self.captured_frames = self.captured_frames.saturating_add(other.captured_frames);
        self.processed_quanta = self.processed_quanta.saturating_add(other.processed_quanta);
        self.rendered_frames = self.rendered_frames.saturating_add(other.rendered_frames);
        self.dropped_render_frames = self
            .dropped_render_frames
            .saturating_add(other.dropped_render_frames);
        self.render_backpressure_events = self
            .render_backpressure_events
            .saturating_add(other.render_backpressure_events);
    }
}

/// Endpoint-owned composition boundary for the portable realtime scheduler.
/// The caller owns client activation, event waits, start/stop, graph
/// publication, and any tap. `pump` only performs bounded packet copying,
/// accumulation, graph steps, and render submission using storage allocated by
/// `new`; it never starts a client, waits, allocates, or changes endpoint
/// configuration.
pub struct WasapiSchedulerBridge {
    scheduler: audiorouter_engine::RealtimeScheduler,
    accumulator: Float32PacketAccumulator,
    capture_resampler: Option<InterleavedStreamingResampler>,
    render_resampler: Option<InterleavedStreamingResampler>,
    capture_samples: Vec<f32>,
    render_samples: Vec<f32>,
    capture_bytes: Vec<u8>,
    render_bytes: Vec<u8>,
    render_pending: Vec<u8>,
    bridge_samples: Vec<f32>,
    render_pending_bytes: usize,
    capture_channels: usize,
    capture_bytes_per_frame: usize,
    bytes_per_frame: usize,
    quantum_frames: usize,
    sample_rate_hz: u32,
    timeline_frame: u64,
}

impl WasapiSchedulerBridge {
    /// Construct a bridge only for two already-validated endpoint descriptors
    /// with the same IEEE float32 mix format. This check is intentionally
    /// metadata-only; callers still activate the exact bindings separately.
    pub fn new_for_endpoints(
        ring_capacity: usize,
        capture: &EndpointInfo,
        render: &EndpointInfo,
        quantum_frames: usize,
        max_packet_frames: usize,
    ) -> Result<Self, AudioError> {
        if capture.direction != EndpointDirection::Capture
            || render.direction != EndpointDirection::Render
            || !capture.is_ieee_float32()
            || !render_channels_supported(render)
            || !(1..=2).contains(&capture.channels)
        {
            return Err(AudioError::InvalidFrameSize);
        }
        Self::new_for_endpoints_at_graph_rate(
            ring_capacity,
            capture,
            render,
            quantum_frames,
            max_packet_frames,
            render.sample_rate_hz,
        )
    }

    /// Construct a bridge with an explicit internal graph rate. Endpoint
    /// capture is converted into that rate before scheduling, and processed
    /// graph output is converted back to the render endpoint rate. Both
    /// conversions retain phase across packets and use only storage prepared
    /// during construction.
    pub fn new_for_endpoints_at_graph_rate(
        ring_capacity: usize,
        capture: &EndpointInfo,
        render: &EndpointInfo,
        quantum_frames: usize,
        max_packet_frames: usize,
        graph_sample_rate_hz: u32,
    ) -> Result<Self, AudioError> {
        if capture.direction != EndpointDirection::Capture
            || render.direction != EndpointDirection::Render
            || !capture.is_ieee_float32()
            || !render_channels_supported(render)
            || !(1..=2).contains(&capture.channels)
        {
            return Err(AudioError::InvalidFrameSize);
        }
        // The graph and both resamplers are stereo whatever the render
        // device's width: SharedRender widens each stereo frame into a wider
        // device frame, silent beyond front left/right (A4).
        let mut bridge = Self::new_at_sample_rate(
            ring_capacity,
            STEREO_CHANNELS,
            quantum_frames,
            max_packet_frames,
            graph_sample_rate_hz,
        )?;
        bridge.capture_channels = usize::from(capture.channels);
        bridge.capture_bytes_per_frame = capture.bytes_per_frame()?;
        bridge.capture_bytes = vec![
            0;
            max_packet_frames
                .checked_mul(bridge.capture_bytes_per_frame)
                .ok_or(AudioError::InvalidFrameSize)?
        ];
        bridge.capture_samples = vec![0.0; max_packet_frames * bridge.capture_channels];
        if capture.sample_rate_hz != graph_sample_rate_hz {
            bridge.capture_resampler = Some(InterleavedStreamingResampler::new(
                STEREO_CHANNELS,
                max_packet_frames.max(quantum_frames),
                capture.sample_rate_hz,
                graph_sample_rate_hz,
            )?);
        }
        if graph_sample_rate_hz != render.sample_rate_hz {
            bridge.render_resampler = Some(InterleavedStreamingResampler::new(
                STEREO_CHANNELS,
                max_packet_frames.max(quantum_frames),
                graph_sample_rate_hz,
                render.sample_rate_hz,
            )?);
        }
        Ok(bridge)
    }

    pub fn new(
        ring_capacity: usize,
        channels: usize,
        quantum_frames: usize,
        max_packet_frames: usize,
    ) -> Result<Self, AudioError> {
        Self::new_at_sample_rate(
            ring_capacity,
            channels,
            quantum_frames,
            max_packet_frames,
            48_000,
        )
    }

    /// Construct a bridge for an already-negotiated graph sample rate.
    pub fn new_at_sample_rate(
        ring_capacity: usize,
        channels: usize,
        quantum_frames: usize,
        max_packet_frames: usize,
        sample_rate_hz: u32,
    ) -> Result<Self, AudioError> {
        if !(8_000..=192_000).contains(&sample_rate_hz) {
            return Err(AudioError::InvalidFrameSize);
        }
        if max_packet_frames == 0 || max_packet_frames > MAX_FLOAT32_ACCUMULATOR_FRAMES {
            return Err(AudioError::InvalidFrameSize);
        }
        let bytes_per_frame = channels
            .checked_mul(std::mem::size_of::<f32>())
            .ok_or(AudioError::InvalidFrameSize)?;
        let capture_bytes = max_packet_frames
            .checked_mul(bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        let render_capacity_frames = max_packet_frames.max(quantum_frames);
        let render_bytes = render_capacity_frames
            .checked_mul(bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        let render_pending = render_bytes
            .checked_mul(RENDER_CARRY_QUANTA)
            .ok_or(AudioError::InvalidFrameSize)?;
        let scheduler =
            audiorouter_engine::RealtimeScheduler::new(ring_capacity, channels, quantum_frames)
                .map_err(|_| AudioError::InvalidFrameSize)?;
        let accumulator = Float32PacketAccumulator::new(
            channels,
            quantum_frames,
            max_packet_frames.max(quantum_frames),
        )?;
        Ok(Self {
            scheduler,
            accumulator,
            capture_resampler: None,
            render_resampler: None,
            capture_samples: vec![0.0; max_packet_frames * channels],
            render_samples: vec![0.0; max_packet_frames * channels],
            capture_bytes: vec![0; capture_bytes],
            render_bytes: vec![0; render_bytes],
            render_pending: vec![0; render_pending],
            bridge_samples: vec![0.0; max_packet_frames * channels],
            render_pending_bytes: 0,
            capture_channels: channels,
            capture_bytes_per_frame: bytes_per_frame,
            bytes_per_frame,
            quantum_frames,
            sample_rate_hz,
            timeline_frame: 0,
        })
    }

    pub fn scheduler(&self) -> &audiorouter_engine::RealtimeScheduler {
        &self.scheduler
    }

    pub fn scheduler_mut(&mut self) -> &mut audiorouter_engine::RealtimeScheduler {
        &mut self.scheduler
    }

    /// Update the allocation-free process-local privacy latch used by the
    /// published graph. This is an atomic control-plane handoff; the pump
    /// remains responsible for applying silence on the realtime boundary.
    pub fn set_privacy_muted(&self, muted: bool) {
        self.scheduler.processor().set_privacy_muted(muted);
    }

    pub fn timeline_frame(&self) -> u64 {
        self.timeline_frame
    }

    pub fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    /// Clear all audio staged by the adapter at an endpoint lifecycle
    /// boundary. The prepared graph remains published, but partial capture,
    /// pending render, queued scheduler blocks, and the timeline are reset so
    /// a reopened client cannot replay audio from the invalidated stream.
    ///
    /// This is a control/recovery operation and must be called only after the
    /// endpoint clients have stopped; `pump` never invokes it.
    pub fn reset_stream(&mut self) -> Result<usize, AudioError> {
        self.accumulator.reset();
        if let Some(resampler) = self.capture_resampler.as_mut() {
            resampler.reset();
        }
        if let Some(resampler) = self.render_resampler.as_mut() {
            resampler.reset();
        }
        self.render_pending_bytes = 0;
        self.timeline_frame = 0;
        let state_reset = self.scheduler.reset_processing_state();
        let recycled = self.scheduler.reset_io();
        if !state_reset {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        Ok(recycled)
    }

    /// Copy and process at most the currently available capture packet. A
    /// render buffer with insufficient device capacity is explicitly dropped
    /// and counted rather than blocking the graph or retaining unbounded data.
    pub fn pump(
        &mut self,
        capture: &SharedCapture,
        render: &SharedRender,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        self.pump_internal(capture, render, None, None)
    }

    /// Pump capture/render data while forwarding each processed quantum to an
    /// allocation-free tap. The tap is borrowed only for this call and must
    /// obey the engine's realtime callback contract.
    pub fn pump_with_tap(
        &mut self,
        capture: &SharedCapture,
        render: &SharedRender,
        tap: &dyn audiorouter_engine::AudioTap,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        self.pump_internal(capture, render, Some(tap), None)
    }

    #[cfg(windows)]
    fn pump_from_native_render_source(
        &mut self,
        source: &impl NativeRenderSource,
        render: &dyn RenderSink,
        last_sequence: &mut u64,
        taps: Option<&audiorouter_engine::AudioTapSet>,
    ) -> Result<WasapiSchedulerPump, NativeBridgeInputPumpError> {
        let mut result = WasapiSchedulerPump::default();
        self.drain_render_pending(render, &mut result)
            .map_err(NativeBridgeInputPumpError::Audio)?;
        let mut input = self
            .scheduler
            .acquire_input()
            .ok_or(NativeBridgeInputPumpError::Audio(
                AudioError::BufferTooSmall {
                    required: self.quantum_frames * self.bytes_per_frame,
                    available: 0,
                },
            ))?;
        let source_result = source.read_into_after(*last_sequence, &mut self.bridge_samples);
        match source_result {
            Ok(header) => {
                if usize::from(header.channels) != input.channels()
                    || usize::from(header.frames) != input.frames()
                {
                    input.clear();
                    let _ = self.scheduler.input().try_recycle(input);
                    return Err(NativeBridgeInputPumpError::Audio(
                        AudioError::InvalidFrameSize,
                    ));
                }
                if input
                    .copy_from_interleaved(
                        &self.bridge_samples[..input.channels() * input.frames()],
                    )
                    .is_err()
                {
                    let _ = self.scheduler.input().try_recycle(input);
                    return Err(NativeBridgeInputPumpError::Audio(
                        AudioError::InvalidFrameSize,
                    ));
                }
                *last_sequence = header.sequence;
            }
            Err(error) if native_bridge_input_error_is_silence(&error) => input.clear(),
            Err(error) => {
                input.clear();
                let _ = self.scheduler.input().try_recycle(input);
                return Err(NativeBridgeInputPumpError::Bridge(error));
            }
        }
        if let Err(input) = self.scheduler.submit_input(input) {
            let _ = self.scheduler.input().try_recycle(input);
            return Err(NativeBridgeInputPumpError::Audio(
                AudioError::BufferTooSmall {
                    required: self.quantum_frames * self.bytes_per_frame,
                    available: 0,
                },
            ));
        }
        result.packets = 1;
        let generation = match taps {
            Some(taps) => self
                .scheduler
                .process_once_with_tap_set(self.timeline_frame, taps),
            None => self.scheduler.process_once(),
        }
        .map_err(|_| NativeBridgeInputPumpError::Audio(AudioError::InvalidFrameSize))?;
        self.timeline_frame = self
            .timeline_frame
            .saturating_add(self.quantum_frames as u64);
        result.processed_quanta = 1;
        if let Some(generation) = generation {
            if let Some(output) = self.scheduler.receive_output_for_generation(generation) {
                self.append_render_output(&output)
                    .map_err(NativeBridgeInputPumpError::Audio)?;
                self.scheduler.output().try_recycle(output).ok();
                self.drain_render_pending(render, &mut result)
                    .map_err(NativeBridgeInputPumpError::Audio)?;
            }
        }
        Ok(result)
    }

    /// Pump with both a caller-owned processed-audio tap and one deadline
    /// observation for every complete quantum in this bounded pump.
    pub fn pump_with_tap_and_deadline(
        &mut self,
        capture: &SharedCapture,
        render: &SharedRender,
        tap: &dyn audiorouter_engine::AudioTap,
        deadline: std::time::Instant,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        self.pump_internal(
            capture,
            render,
            Some(tap),
            Some(DeadlineSchedule {
                timeline_frame: self.timeline_frame,
                first_deadline: deadline,
                quantum_duration: std::time::Duration::ZERO,
                quantum_frames: self.quantum_frames,
            }),
        )
    }

    /// Pump with a tap and a deadline schedule whose timestamps advance once
    /// per engine quantum. `first_deadline` describes the first quantum made
    /// ready by this call; subsequent quanta use `quantum_duration` offsets.
    /// The schedule is only an observation passed to the engine and never
    /// makes the audio path wait.
    pub fn pump_with_tap_and_quantum_deadline(
        &mut self,
        capture: &SharedCapture,
        render: &SharedRender,
        tap: &dyn audiorouter_engine::AudioTap,
        first_deadline: std::time::Instant,
        quantum_duration: std::time::Duration,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        let anchor = DeadlineSchedule {
            timeline_frame: self.timeline_frame,
            first_deadline,
            quantum_duration,
            quantum_frames: self.quantum_frames,
        };
        self.pump_internal(capture, render, Some(tap), Some(anchor))
    }

    fn pump_internal<C: AudioCaptureSource + ?Sized>(
        &mut self,
        capture: &C,
        render: &dyn RenderSink,
        tap: Option<&dyn audiorouter_engine::AudioTap>,
        deadline: Option<DeadlineSchedule>,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        let mut result = WasapiSchedulerPump::default();
        self.drain_render_pending(render, &mut result)?;
        let Some((packet, packet_bytes)) =
            capture.next_packet_into(&mut self.capture_bytes, self.capture_bytes_per_frame)?
        else {
            return Ok(result);
        };
        result.packets = 1;
        result.captured_frames = packet.frames;
        if let Some(resampler) = self.capture_resampler.as_mut() {
            let samples = usize::try_from(packet.frames)
                .ok()
                .and_then(|frames| frames.checked_mul(self.capture_channels))
                .ok_or(AudioError::InvalidFrameSize)?;
            if samples > self.capture_samples.len() {
                return Err(AudioError::BufferTooSmall {
                    required: samples * std::mem::size_of::<f32>(),
                    available: self.capture_samples.len() * std::mem::size_of::<f32>(),
                });
            }
            for (destination, source) in self.capture_samples[..samples]
                .iter_mut()
                .zip(self.capture_bytes[..packet_bytes].chunks_exact(4))
            {
                *destination = f32::from_ne_bytes([source[0], source[1], source[2], source[3]]);
            }
            let frames = samples / self.capture_channels;
            if self.capture_channels == 1 {
                for frame in 0..frames {
                    let sample = self.capture_samples[frame];
                    self.bridge_samples[frame * 2] = sample;
                    self.bridge_samples[frame * 2 + 1] = sample;
                }
            } else {
                self.bridge_samples[..samples].copy_from_slice(&self.capture_samples[..samples]);
            }
            let graph_channels = self.bytes_per_frame / std::mem::size_of::<f32>();
            let graph_samples = frames * graph_channels;
            let accepted = resampler.push(&self.bridge_samples[..graph_samples])?;
            if accepted != frames {
                return Err(AudioError::BufferTooSmall {
                    required: packet_bytes,
                    available: 0,
                });
            }
            self.process_ready(render, &mut result, tap, deadline)?;
            return Ok(result);
        }
        let mut offset = 0;
        while offset < packet_bytes {
            let consumed = if self.capture_channels == 1 {
                self.accumulator
                    .push_mono_as_stereo(&self.capture_bytes[offset..packet_bytes])?
            } else {
                self.accumulator
                    .push(&self.capture_bytes[offset..packet_bytes])?
            };
            offset += consumed;
            self.process_ready(render, &mut result, tap, deadline)?;
            if consumed == 0 {
                return Err(AudioError::BufferTooSmall {
                    required: self.capture_bytes_per_frame,
                    available: 0,
                });
            }
        }
        self.process_ready(render, &mut result, tap, deadline)?;
        Ok(result)
    }

    /// Pump a process-loopback packet after its PCM16 payload has been
    /// expanded to the bridge's float32 boundary. The process source is
    /// otherwise scheduled identically to an endpoint capture source.
    pub fn pump_process_loopback(
        &mut self,
        capture: &ProcessLoopbackCapture,
        render: &SharedRender,
        tap: Option<&dyn audiorouter_engine::AudioTap>,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        self.pump_internal(capture, render, tap, None)
    }

    fn process_ready(
        &mut self,
        render: &dyn RenderSink,
        result: &mut WasapiSchedulerPump,
        tap: Option<&dyn audiorouter_engine::AudioTap>,
        deadline: Option<DeadlineSchedule>,
    ) -> Result<(), AudioError> {
        while self.capture_resampler.as_ref().map_or(
            self.accumulator.pending_frames() >= self.quantum_frames,
            |resampler| resampler.available_output_frames() >= self.quantum_frames,
        ) {
            self.drain_render_pending(render, result)?;
            let Some(mut input) = self.scheduler.acquire_input() else {
                return Err(AudioError::BufferTooSmall {
                    required: self.quantum_frames * self.bytes_per_frame,
                    available: 0,
                });
            };
            if let Some(resampler) = self.capture_resampler.as_mut() {
                let samples = self.quantum_frames * input.channels();
                if resampler.pop_into(&mut self.bridge_samples[..samples])? == 0 {
                    let _ = self.scheduler.input().try_recycle(input);
                    return Ok(());
                }
                input
                    .copy_from_interleaved(&self.bridge_samples[..samples])
                    .map_err(|_| AudioError::InvalidFrameSize)?;
            } else if !self.accumulator.pop_into(&mut input)? {
                return Ok(());
            }
            self.scheduler
                .submit_input(input)
                .map_err(|_| AudioError::BufferTooSmall {
                    required: self.quantum_frames * self.bytes_per_frame,
                    available: 0,
                })?;
            let generation = match (tap, deadline) {
                (Some(tap), Some(schedule)) => self.scheduler.process_once_with_tap_and_deadline(
                    self.timeline_frame,
                    tap,
                    schedule.deadline_for(self.timeline_frame),
                ),
                (Some(tap), None) => self
                    .scheduler
                    .process_once_with_tap(self.timeline_frame, tap),
                (None, Some(schedule)) => self
                    .scheduler
                    .process_once_with_deadline(schedule.deadline_for(self.timeline_frame)),
                (None, None) => self.scheduler.process_once(),
            }
            .map_err(|_| AudioError::InvalidFrameSize)?;
            self.timeline_frame = self
                .timeline_frame
                .saturating_add(self.quantum_frames as u64);
            result.processed_quanta = result.processed_quanta.saturating_add(1);
            let Some(generation) = generation else {
                continue;
            };
            let Some(output) = self.scheduler.receive_output_for_generation(generation) else {
                continue;
            };
            self.append_render_output(&output)?;
            self.scheduler
                .output()
                .try_recycle(output)
                .map_err(|_| AudioError::InvalidFrameSize)?;
            self.drain_render_pending(render, result)?;
        }
        Ok(())
    }

    fn append_render_output(
        &mut self,
        output: &audiorouter_engine::AudioBlock,
    ) -> Result<(), AudioError> {
        if let Some(resampler) = self.render_resampler.as_mut() {
            let samples = output
                .frames()
                .checked_mul(output.channels())
                .ok_or(AudioError::InvalidFrameSize)?;
            if samples > self.bridge_samples.len() {
                return Err(AudioError::BufferTooSmall {
                    required: samples * std::mem::size_of::<f32>(),
                    available: self.bridge_samples.len() * std::mem::size_of::<f32>(),
                });
            }
            for frame in 0..output.frames() {
                for channel in 0..output.channels() {
                    self.bridge_samples[frame * output.channels() + channel] = output
                        .channel(channel)
                        .ok_or(AudioError::InvalidFrameSize)?[frame];
                }
            }
            if resampler.push(&self.bridge_samples[..samples])? != output.frames() {
                return Err(AudioError::BufferTooSmall {
                    required: samples * std::mem::size_of::<f32>(),
                    available: 0,
                });
            }
            while resampler.available_output_frames() > 0 {
                let capacity_frames = self.render_samples.len() / output.channels();
                let frames = resampler.available_output_frames().min(capacity_frames);
                if frames == 0 {
                    return Err(AudioError::InvalidFrameSize);
                }
                let samples = frames * output.channels();
                let produced = resampler.pop_into(&mut self.render_samples[..samples])?;
                if produced == 0 {
                    break;
                }
                let bytes = produced * self.bytes_per_frame;
                if bytes > self.render_bytes.len()
                    || self.render_pending_bytes + bytes > self.render_pending.len()
                {
                    return Err(AudioError::BufferTooSmall {
                        required: self.render_pending_bytes + bytes,
                        available: self.render_pending.len(),
                    });
                }
                for (destination, sample) in self.render_bytes[..bytes]
                    .chunks_exact_mut(std::mem::size_of::<f32>())
                    .zip(self.render_samples[..produced * output.channels()].iter())
                {
                    destination.copy_from_slice(&sample.to_ne_bytes());
                }
                self.render_pending[self.render_pending_bytes..self.render_pending_bytes + bytes]
                    .copy_from_slice(&self.render_bytes[..bytes]);
                self.render_pending_bytes += bytes;
            }
            return Ok(());
        }
        let bytes = output
            .frames()
            .checked_mul(self.bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        encode_interleaved_float32(output, &mut self.render_bytes[..bytes])?;
        if self.render_pending_bytes + bytes > self.render_pending.len() {
            return Err(AudioError::BufferTooSmall {
                required: self.render_pending_bytes + bytes,
                available: self.render_pending.len(),
            });
        }
        self.render_pending[self.render_pending_bytes..self.render_pending_bytes + bytes]
            .copy_from_slice(&self.render_bytes[..bytes]);
        self.render_pending_bytes += bytes;
        Ok(())
    }

    fn drain_render_pending(
        &mut self,
        render: &dyn RenderSink,
        result: &mut WasapiSchedulerPump,
    ) -> Result<(), AudioError> {
        while self.render_pending_bytes > 0 {
            let submitted = render.submit_bytes(
                &self.render_pending[..self.render_pending_bytes],
                self.bytes_per_frame,
            )?;
            if submitted == 0 {
                result.render_backpressure_events =
                    result.render_backpressure_events.saturating_add(1);
                break;
            }
            let submitted_bytes = (submitted as usize)
                .checked_mul(self.bytes_per_frame)
                .ok_or(AudioError::InvalidFrameSize)?;
            if submitted_bytes > self.render_pending_bytes {
                return Err(AudioError::InvalidFrameSize);
            }
            self.render_pending
                .copy_within(submitted_bytes..self.render_pending_bytes, 0);
            self.render_pending_bytes -= submitted_bytes;
            result.rendered_frames = result.rendered_frames.saturating_add(submitted);
        }
        Ok(())
    }
}

/// Owns the two explicitly selected endpoint clients and the bounded graph
/// bridge that connects them. Construction does not activate either client;
/// `start` is the only activation transition, and a render-start failure
/// stops the capture client before returning the error. `stop` always attempts
/// both endpoint stops and clears staged audio before reporting the first
/// failure. No endpoint is replaced automatically after invalidation.
pub struct WasapiEndpointWorker {
    capture: Option<SharedCapture>,
    render: Option<SharedRender>,
    bridge: WasapiSchedulerBridge,
    running: bool,
    telemetry: WasapiEndpointWorkerTelemetry,
    /// A fake microphone and a fake speaker in place of the two WASAPI clients,
    /// so the control plane's endpoint-worker path can be driven without a
    /// sound card. Compiled only with the `test-fakes` feature (the control
    /// crate's tests); the product has neither the field nor the branches.
    #[cfg(feature = "test-fakes")]
    fake: Option<FakeEndpointIo>,
}

/// What a fake speaker is given: the bytes of one submitted packet.
#[cfg(feature = "test-fakes")]
#[doc(hidden)]
pub trait FakeRender: Send + Sync {
    fn submit(&self, source: &[u8], bytes_per_frame: usize);
}

#[cfg(feature = "test-fakes")]
struct FakeEndpointIo {
    capture: SilentCapture,
    capture_id: String,
    render_id: String,
    render: FakeRenderSink,
}

#[cfg(feature = "test-fakes")]
struct FakeRenderSink(Arc<dyn FakeRender>);

#[cfg(feature = "test-fakes")]
impl RenderSink for FakeRenderSink {
    fn submit_bytes(&self, source: &[u8], bytes_per_frame: usize) -> Result<u32, AudioError> {
        self.0.submit(source, bytes_per_frame);
        Ok(u32::try_from(source.len() / bytes_per_frame.max(1)).unwrap_or(u32::MAX))
    }
}

/// Bounded control-thread lifecycle counters for one endpoint worker. These
/// counters describe ownership operations; they are not realtime callback
/// telemetry and never participate in audio processing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WasapiEndpointWorkerTelemetry {
    pub start_attempts: u64,
    pub successful_starts: u64,
    pub stop_attempts: u64,
    pub successful_stops: u64,
    pub reset_successes: u64,
}

/// Maximum number of already-available packets drained by one worker wake.
/// Waiting for the next event remains outside the pump loop.
pub const MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE: u32 = 64;

fn endpoint_changes_affect_bindings(
    changes: &[EndpointChange],
    capture_id: &str,
    render_id: &str,
) -> bool {
    changes.iter().any(|change| {
        endpoint_change_affects_id(change, capture_id)
            || endpoint_change_affects_id(change, render_id)
    })
}

fn endpoint_change_affects_id(change: &EndpointChange, endpoint_id: &str) -> bool {
    match change {
        EndpointChange::Added(_) => false,
        EndpointChange::Removed(endpoint) => endpoint.id == endpoint_id,
        EndpointChange::Changed { before, after } => before != after && before.id == endpoint_id,
    }
}

trait EndpointLifecycle {
    fn start(&mut self) -> Result<(), AudioError>;
    fn stop(&mut self) -> Result<(), AudioError>;
}

impl EndpointLifecycle for SharedCapture {
    fn start(&mut self) -> Result<(), AudioError> {
        SharedCapture::start(self)
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        SharedCapture::stop(self)
    }
}

impl EndpointLifecycle for SharedRender {
    fn start(&mut self) -> Result<(), AudioError> {
        SharedRender::start(self)
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        SharedRender::stop(self)
    }
}

impl EndpointLifecycle for ProcessLoopbackCapture {
    fn start(&mut self) -> Result<(), AudioError> {
        ProcessLoopbackCapture::start(self)
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        ProcessLoopbackCapture::stop(self)
    }
}

fn start_endpoint_pair<C: EndpointLifecycle, R: EndpointLifecycle>(
    capture: &mut C,
    render: &mut R,
) -> Result<(), AudioError> {
    capture.start()?;
    if let Err(error) = render.start() {
        let _ = capture.stop();
        return Err(error);
    }
    Ok(())
}

fn stop_endpoint_pair<C: EndpointLifecycle, R: EndpointLifecycle>(
    capture: &mut C,
    render: &mut R,
) -> Result<(), AudioError> {
    let render_result = render.stop();
    let capture_result = capture.stop();
    render_result.and(capture_result)
}

fn stop_endpoint_pair_and_reset<C, R, F>(
    capture: &mut C,
    render: &mut R,
    reset: F,
) -> Result<(), AudioError>
where
    C: EndpointLifecycle,
    R: EndpointLifecycle,
    F: FnOnce() -> Result<(), AudioError>,
{
    let endpoint_result = stop_endpoint_pair(capture, render);
    let reset_result = reset();
    endpoint_result.and(reset_result)
}

/// Stop one endpoint and always run its associated staged-audio reset. The
/// endpoint error wins, but reset is attempted even when stop fails.
fn stop_endpoint_and_reset<E, F>(endpoint: &mut E, reset: F) -> Result<(), AudioError>
where
    E: EndpointLifecycle,
    F: FnOnce() -> Result<(), AudioError>,
{
    let stop_result = endpoint.stop();
    let reset_result = reset();
    stop_result.and(reset_result)
}

impl WasapiEndpointWorker {
    /// Compose stopped, already-validated endpoint clients with their bridge.
    /// The clients must have matching shape validated by the bridge
    /// constructor; this method performs no activation or waiting.
    pub fn new(
        capture: SharedCapture,
        render: SharedRender,
        bridge: WasapiSchedulerBridge,
    ) -> Self {
        Self {
            capture: Some(capture),
            render: Some(render),
            bridge,
            running: false,
            telemetry: WasapiEndpointWorkerTelemetry::default(),
            #[cfg(feature = "test-fakes")]
            fake: None,
        }
    }

    /// A worker over a fake microphone and speaker (test builds of the control
    /// crate only). The bridge is the real one, built from the real endpoint
    /// descriptions, so its format checks and conversions run unchanged.
    #[cfg(feature = "test-fakes")]
    #[doc(hidden)]
    pub fn new_with_fakes(
        capture: SilentCapture,
        capture_id: &str,
        render: Arc<dyn FakeRender>,
        render_id: &str,
        bridge: WasapiSchedulerBridge,
    ) -> Self {
        Self {
            capture: None,
            render: None,
            bridge,
            running: false,
            telemetry: WasapiEndpointWorkerTelemetry::default(),
            fake: Some(FakeEndpointIo {
                capture,
                capture_id: capture_id.to_owned(),
                render_id: render_id.to_owned(),
                render: FakeRenderSink(render),
            }),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn bridge(&self) -> &WasapiSchedulerBridge {
        &self.bridge
    }

    pub fn bridge_mut(&mut self) -> &mut WasapiSchedulerBridge {
        &mut self.bridge
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.bridge.set_privacy_muted(muted);
    }

    pub fn telemetry(&self) -> WasapiEndpointWorkerTelemetry {
        self.telemetry
    }

    /// Return whether a refreshed endpoint snapshot invalidates either exact
    /// binding owned by this worker. A changed or removed endpoint is treated
    /// as invalid even when its opaque ID is unchanged: callers must stop and
    /// deliberately rebind after validating the new format.
    pub fn bindings_affected_by(&self, changes: &[EndpointChange]) -> bool {
        #[cfg(feature = "test-fakes")]
        if let Some(fake) = self.fake.as_ref() {
            return endpoint_changes_affect_bindings(changes, &fake.capture_id, &fake.render_id);
        }
        let Some(capture) = self.capture.as_ref() else {
            return true;
        };
        let Some(render) = self.render.as_ref() else {
            return true;
        };
        endpoint_changes_affect_bindings(changes, &capture.endpoint_id, &render.endpoint_id)
    }

    /// Start capture first, then render. If render activation fails, capture
    /// is synchronously stopped before the failure is returned.
    pub fn start(&mut self) -> Result<(), AudioError> {
        self.telemetry.start_attempts = self.telemetry.start_attempts.saturating_add(1);
        if self.running {
            return Ok(());
        }
        #[cfg(feature = "test-fakes")]
        if self.fake.is_some() {
            self.running = true;
            self.telemetry.successful_starts = self.telemetry.successful_starts.saturating_add(1);
            return Ok(());
        }
        let capture = self
            .capture
            .as_mut()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        let render = self
            .render
            .as_mut()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        start_endpoint_pair(capture, render)?;
        self.running = true;
        self.telemetry.successful_starts = self.telemetry.successful_starts.saturating_add(1);
        Ok(())
    }

    /// Stop both clients and reset all staged graph audio. Both stop calls are
    /// attempted even when the first one fails; the first endpoint/reset error
    /// is then returned to the control plane.
    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.telemetry.stop_attempts = self.telemetry.stop_attempts.saturating_add(1);
        if !self.running {
            let result = self.bridge.reset_stream().map(|_| ());
            if result.is_ok() {
                self.telemetry.reset_successes = self.telemetry.reset_successes.saturating_add(1);
            }
            return result;
        }
        self.running = false;
        #[cfg(feature = "test-fakes")]
        if self.fake.is_some() {
            let result = self.bridge.reset_stream().map(|_| ());
            if result.is_ok() {
                self.telemetry.successful_stops = self.telemetry.successful_stops.saturating_add(1);
                self.telemetry.reset_successes = self.telemetry.reset_successes.saturating_add(1);
            }
            return result;
        }
        let capture = self
            .capture
            .as_mut()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        let render = self
            .render
            .as_mut()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        let result = stop_endpoint_pair_and_reset(capture, render, || {
            self.bridge.reset_stream().map(|_| ())
        });
        if result.is_ok() {
            self.telemetry.successful_stops = self.telemetry.successful_stops.saturating_add(1);
            self.telemetry.reset_successes = self.telemetry.reset_successes.saturating_add(1);
        }
        result
    }

    /// Stop and discard both old clients, refresh the monitor, and open only
    /// the exact persisted capture/render bindings. The worker remains
    /// stopped after a successful rebind; the caller must deliberately call
    /// `start`. Any open failure leaves the worker without clients so a stale
    /// endpoint cannot continue processing or be replaced implicitly.
    pub fn rebind_with_refreshed_bound_with_retry(
        &mut self,
        monitor: &mut EndpointMonitor,
        expected_capture: &EndpointInfo,
        expected_render: &EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<(), AudioError> {
        let stop_result = self.stop();
        drop(self.capture.take());
        drop(self.render.take());
        stop_result?;

        let capture = SharedCapture::open_refreshed_bound_with_retry(
            monitor,
            expected_capture,
            buffer_duration_100ns,
            max_attempts,
            retry_delay_ms,
        )?;
        let render = match SharedRender::open_refreshed_bound_with_retry(
            monitor,
            expected_render,
            buffer_duration_100ns,
            max_attempts,
            retry_delay_ms,
        ) {
            Ok(render) => render,
            Err(error) => {
                drop(capture);
                return Err(error);
            }
        };
        self.capture = Some(capture);
        self.render = Some(render);
        Ok(())
    }

    /// Pump one bounded capture packet through the graph and into render.
    /// Endpoint activation and event waiting remain the caller's responsibility.
    pub fn pump(&mut self) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        #[cfg(feature = "test-fakes")]
        if let Some(fake) = &self.fake {
            return self
                .bridge
                .pump_internal(&fake.capture, &fake.render, None, None);
        }
        let capture = self
            .capture
            .as_ref()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        let render = self
            .render
            .as_ref()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        self.bridge.pump(capture, render)
    }

    /// Drain at most the caller-selected bounded number of currently
    /// available packets. A packet-less pump ends the loop; this method never
    /// waits for a future packet or retries an invalidated endpoint.
    pub fn pump_available(&mut self, max_packets: u32) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        bounded_pump(max_packets, true, || self.pump())
    }

    /// Tap variant of [`Self::pump_available`] without imposing a deadline
    /// policy. The caller supplies scheduling policy when it owns the wakeup;
    /// this method retains the same bounded, non-waiting packet drain.
    pub fn pump_available_with_tap(
        &mut self,
        max_packets: u32,
        tap: &dyn audiorouter_engine::AudioTap,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        bounded_pump(max_packets, true, || {
            #[cfg(feature = "test-fakes")]
            if let Some(fake) = &self.fake {
                return self
                    .bridge
                    .pump_internal(&fake.capture, &fake.render, Some(tap), None);
            }
            let capture = self
                .capture
                .as_ref()
                .ok_or(AudioError::ProcessingStateUnavailable)?;
            let render = self
                .render
                .as_ref()
                .ok_or(AudioError::ProcessingStateUnavailable)?;
            self.bridge.pump_with_tap(capture, render, tap)
        })
    }

    /// Pump one bounded packet with the allocation-free graph tap and the
    /// rate-aware deadline observation used by the live adapter acceptance.
    pub fn pump_with_tap_and_quantum_deadline(
        &mut self,
        tap: &dyn audiorouter_engine::AudioTap,
        first_deadline: std::time::Instant,
        quantum_duration: std::time::Duration,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        #[cfg(feature = "test-fakes")]
        if let Some(fake) = &self.fake {
            let anchor = DeadlineSchedule {
                timeline_frame: self.bridge.timeline_frame,
                first_deadline,
                quantum_duration,
                quantum_frames: self.bridge.quantum_frames,
            };
            return self
                .bridge
                .pump_internal(&fake.capture, &fake.render, Some(tap), Some(anchor));
        }
        let capture = self
            .capture
            .as_ref()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        let render = self
            .render
            .as_ref()
            .ok_or(AudioError::ProcessingStateUnavailable)?;
        self.bridge.pump_with_tap_and_quantum_deadline(
            capture,
            render,
            tap,
            first_deadline,
            quantum_duration,
        )
    }

    /// Tap/deadline variant of [`Self::pump_available`], with the same hard
    /// packet budget and no wait or implicit recovery.
    pub fn pump_available_with_tap_and_quantum_deadline(
        &mut self,
        max_packets: u32,
        tap: &dyn audiorouter_engine::AudioTap,
        first_deadline: std::time::Instant,
        quantum_duration: std::time::Duration,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        bounded_pump(max_packets, true, || {
            self.pump_with_tap_and_quantum_deadline(tap, first_deadline, quantum_duration)
        })
    }
}

impl Drop for WasapiEndpointWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Owns a verified process-loopback capture client and an explicitly selected
/// render client. The worker is stopped on construction and only the control
/// plane may transition it to running. Process-loopback PCM16 is expanded at
/// the capture boundary, so the scheduler and graph use the same float32
/// contract as endpoint capture.
pub struct ProcessLoopbackWorker {
    capture: ProcessLoopbackCapture,
    render: SharedRender,
    bridge: WasapiSchedulerBridge,
    running: bool,
}

impl ProcessLoopbackWorker {
    pub fn new(
        capture: ProcessLoopbackCapture,
        render: SharedRender,
        bridge: WasapiSchedulerBridge,
    ) -> Self {
        Self {
            capture,
            render,
            bridge,
            running: false,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn bridge(&self) -> &WasapiSchedulerBridge {
        &self.bridge
    }

    pub fn bridge_mut(&mut self) -> &mut WasapiSchedulerBridge {
        &mut self.bridge
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.bridge.set_privacy_muted(muted);
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        if self.running {
            return Ok(());
        }
        start_endpoint_pair(&mut self.capture, &mut self.render)?;
        self.running = true;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        if !self.running {
            return self.bridge.reset_stream().map(|_| ());
        }
        self.running = false;
        stop_endpoint_pair_and_reset(&mut self.capture, &mut self.render, || {
            self.bridge.reset_stream().map(|_| ())
        })
    }

    /// Replace only the process capture client while retaining the prepared
    /// graph scheduler and exact render endpoint. This supports a verified
    /// application restart without recompiling or restarting unrelated graph
    /// state. The replacement client is already identity-checked by the
    /// control plane and must be stopped when supplied.
    pub fn replace_capture(&mut self, capture: ProcessLoopbackCapture) -> Result<(), AudioError> {
        let was_running = self.running;
        self.stop()?;
        self.capture = capture;
        if was_running {
            self.start()?;
        }
        Ok(())
    }

    pub fn wait_for_data(&self, timeout_ms: u32) -> Result<bool, AudioError> {
        self.capture.wait_for_data(timeout_ms)
    }

    pub fn pump(&mut self) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        self.bridge
            .pump_process_loopback(&self.capture, &self.render, None)
    }

    pub fn pump_with_tap(
        &mut self,
        tap: &dyn audiorouter_engine::AudioTap,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        self.bridge
            .pump_process_loopback(&self.capture, &self.render, Some(tap))
    }

    pub fn pump_available(&mut self, max_packets: u32) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        bounded_pump(max_packets, true, || self.pump())
    }
}

impl Drop for ProcessLoopbackWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Native graph worker variants sharing the same control-plane lifecycle
/// surface. This keeps session ownership explicit while allowing a graph's
/// source to be an endpoint capture or a verified process tree.
pub enum NativeAudioWorker {
    Endpoint(WasapiEndpointWorker),
    ProcessLoopback(ProcessLoopbackWorker),
}

impl NativeAudioWorker {
    /// Replace an application process capture while keeping its graph and
    /// render endpoint binding. Endpoint workers reject this operation.
    pub fn replace_process_capture(
        &mut self,
        capture: ProcessLoopbackCapture,
    ) -> Result<(), AudioError> {
        match self {
            Self::Endpoint(_) => Err(AudioError::ProcessingStateUnavailable),
            Self::ProcessLoopback(worker) => worker.replace_capture(capture),
        }
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        match self {
            Self::Endpoint(worker) => worker.set_privacy_muted(muted),
            Self::ProcessLoopback(worker) => worker.set_privacy_muted(muted),
        }
    }

    /// Rebind an endpoint worker using a refreshed exact monitor snapshot.
    /// Process-loopback workers have a separate identity-based lifecycle.
    pub fn rebind_with_refreshed_bound_with_retry(
        &mut self,
        monitor: &mut EndpointMonitor,
        expected_capture: &EndpointInfo,
        expected_render: &EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<(), AudioError> {
        match self {
            Self::Endpoint(worker) => worker.rebind_with_refreshed_bound_with_retry(
                monitor,
                expected_capture,
                expected_render,
                buffer_duration_100ns,
                max_attempts,
                retry_delay_ms,
            ),
            Self::ProcessLoopback(_) => Err(AudioError::ProcessingStateUnavailable),
        }
    }

    pub fn is_running(&self) -> bool {
        match self {
            Self::Endpoint(worker) => worker.is_running(),
            Self::ProcessLoopback(worker) => worker.is_running(),
        }
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        match self {
            Self::Endpoint(worker) => worker.start(),
            Self::ProcessLoopback(worker) => worker.start(),
        }
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        match self {
            Self::Endpoint(worker) => worker.stop(),
            Self::ProcessLoopback(worker) => worker.stop(),
        }
    }

    pub fn bridge(&self) -> &WasapiSchedulerBridge {
        match self {
            Self::Endpoint(worker) => worker.bridge(),
            Self::ProcessLoopback(worker) => worker.bridge(),
        }
    }

    pub fn bridge_mut(&mut self) -> &mut WasapiSchedulerBridge {
        match self {
            Self::Endpoint(worker) => worker.bridge_mut(),
            Self::ProcessLoopback(worker) => worker.bridge_mut(),
        }
    }

    pub fn pump_available_with_tap(
        &mut self,
        max_packets: u32,
        tap: &dyn audiorouter_engine::AudioTap,
    ) -> Result<WasapiSchedulerPump, AudioError> {
        match self {
            Self::Endpoint(worker) => worker.pump_available_with_tap(max_packets, tap),
            Self::ProcessLoopback(worker) => {
                bounded_pump(max_packets, true, || worker.pump_with_tap(tap))
            }
        }
    }

    pub fn telemetry(&self) -> WasapiEndpointWorkerTelemetry {
        match self {
            Self::Endpoint(worker) => worker.telemetry(),
            Self::ProcessLoopback(_) => WasapiEndpointWorkerTelemetry::default(),
        }
    }

    /// Whether endpoint metadata changes invalidate an attached endpoint
    /// worker. Process-loopback bindings are intentionally unaffected.
    pub fn endpoint_bindings_affected_by(&self, changes: &[EndpointChange]) -> bool {
        match self {
            Self::Endpoint(worker) => worker.bindings_affected_by(changes),
            Self::ProcessLoopback(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct DeadlineSchedule {
    timeline_frame: u64,
    first_deadline: std::time::Instant,
    quantum_duration: std::time::Duration,
    quantum_frames: usize,
}

impl DeadlineSchedule {
    fn deadline_for(self, timeline_frame: u64) -> std::time::Instant {
        let quantum_index =
            timeline_frame.saturating_sub(self.timeline_frame) / self.quantum_frames as u64;
        let quantum_index = u32::try_from(quantum_index).unwrap_or(u32::MAX);
        self.first_deadline
            .checked_add(self.quantum_duration.saturating_mul(quantum_index))
            .unwrap_or(self.first_deadline)
    }
}

/// Maximum packet period accepted by the process-loopback adapter before a
/// packet can be split into the fixed 128-frame engine quantum. Larger device
/// periods are rejected rather than creating an unbounded staging request.
pub const MAX_PROCESS_LOOPBACK_PACKET_FRAMES: u32 = 4_096;

fn validate_process_loopback_packet_frames(frames: u32) -> Result<(), AudioError> {
    (frames > 0 && frames <= MAX_PROCESS_LOOPBACK_PACKET_FRAMES)
        .then_some(())
        .ok_or(AudioError::InvalidFrameSize)
}

fn expand_pcm16_stereo_to_float32(
    destination: &mut [u8],
    frames: usize,
) -> Result<usize, AudioError> {
    let raw_bytes = frames
        .checked_mul(2 * std::mem::size_of::<i16>())
        .ok_or(AudioError::InvalidFrameSize)?;
    let expanded_bytes = frames
        .checked_mul(2 * std::mem::size_of::<f32>())
        .ok_or(AudioError::InvalidFrameSize)?;
    if expanded_bytes > destination.len() || raw_bytes > destination.len() {
        return Err(AudioError::BufferTooSmall {
            required: expanded_bytes,
            available: destination.len(),
        });
    }
    for sample in (0..frames * 2).rev() {
        let source_offset = sample * std::mem::size_of::<i16>();
        let destination_offset = sample * std::mem::size_of::<f32>();
        let pcm = i16::from_le_bytes([destination[source_offset], destination[source_offset + 1]]);
        let value = f32::from(pcm) / f32::from(i16::MAX);
        destination[destination_offset..destination_offset + 4]
            .copy_from_slice(&value.to_ne_bytes());
    }
    Ok(expanded_bytes)
}

/// Bounded process-loopback delivery counters. Values are snapshots of the
/// adapter lifetime and are intended for control-plane diagnostics, not audio
/// callback logging or timing claims.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProcessLoopbackTelemetry {
    pub wait_calls: u64,
    pub wait_timeouts: u64,
    pub packets: u64,
    pub frames: u64,
    pub minimum_packet_frames: u32,
    pub maximum_packet_frames: u32,
    pub silent_packets: u64,
    pub rejected_packets: u64,
}

#[derive(Debug, Default)]
struct ProcessLoopbackTelemetryCounters {
    wait_calls: AtomicU64,
    wait_timeouts: AtomicU64,
    packets: AtomicU64,
    frames: AtomicU64,
    minimum_packet_frames: AtomicU64,
    maximum_packet_frames: AtomicU64,
    silent_packets: AtomicU64,
    rejected_packets: AtomicU64,
}

fn saturating_increment(counter: &AtomicU64) {
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_add(1))
    });
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationInfo {
    pub process_id: u32,
    /// Parent process identity from the same Toolhelp snapshot. Used only to
    /// collapse verified same-image helper processes into their app root.
    pub parent_process_id: u32,
    pub executable: String,
    /// Verified full executable path when Windows permits limited process
    /// inspection. This distinguishes same-named binaries in different
    /// locations without exposing command lines or arbitrary process data.
    pub executable_path: Option<String>,
    /// Windows process creation time in 100-ns intervals since 1601 UTC.
    /// Combined with PID, this prevents rebinding a reused process ID.
    pub creation_time_100ns: Option<u64>,
}

/// Read-only audio-session facts associated with a process. These facts are
/// observed from Windows session managers; they are not a promise that a
/// future process-loopback binding will succeed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationAudioInfo {
    pub process_id: u32,
    pub active_session_count: u32,
    pub total_session_count: u32,
    pub capture_session_count: u32,
    pub render_session_count: u32,
    pub display_names: Vec<String>,
    /// The endpoints this process has a session on. A loopback recorder of
    /// an endpoint also holds a render session there, so `Render` means
    /// "plays to, or records the output of".
    pub endpoints: Vec<ApplicationAudioEndpoint>,
}

/// One endpoint a process has an audio session on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationAudioEndpoint {
    pub endpoint_id: String,
    pub direction: EndpointDirection,
    /// At least one of the process's sessions on this endpoint is active.
    pub active: bool,
}

fn sort_application_inventory(applications: &mut [ApplicationInfo]) {
    applications.sort_by(|left, right| {
        left.executable
            .to_ascii_lowercase()
            .cmp(&right.executable.to_ascii_lowercase())
            .then_with(|| left.process_id.cmp(&right.process_id))
    });
}

fn sort_application_audio_inventory(inventory: &mut [ApplicationAudioInfo]) {
    inventory.sort_by_key(|item| item.process_id);
    for item in inventory {
        item.display_names.sort_unstable();
        item.display_names.dedup();
        item.endpoints.sort_by(|left, right| {
            (
                &left.endpoint_id,
                left.direction == EndpointDirection::Render,
            )
                .cmp(&(
                    &right.endpoint_id,
                    right.direction == EndpointDirection::Render,
                ))
        });
    }
}

/// Record one session's endpoint, merging repeats and keeping the bounds.
fn retain_audio_endpoint(
    endpoints: &mut Vec<ApplicationAudioEndpoint>,
    endpoint_id: &str,
    direction: EndpointDirection,
    active: bool,
) {
    if endpoint_id.is_empty() || endpoint_id.len() > MAX_APPLICATION_AUDIO_ENDPOINT_ID_BYTES {
        return;
    }
    if let Some(existing) = endpoints
        .iter_mut()
        .find(|item| item.endpoint_id == endpoint_id && item.direction == direction)
    {
        existing.active |= active;
        return;
    }
    if endpoints.len() < MAX_APPLICATION_AUDIO_ENDPOINTS {
        endpoints.push(ApplicationAudioEndpoint {
            endpoint_id: endpoint_id.to_owned(),
            direction,
            active,
        });
    }
}

fn retain_audio_display_name(display_names: &mut Vec<String>, name: String) {
    if name.is_empty()
        || name.len() > MAX_APPLICATION_AUDIO_DISPLAY_NAME_BYTES
        || display_names.len() >= MAX_APPLICATION_AUDIO_DISPLAY_NAMES
        || display_names.iter().any(|existing| existing == &name)
    {
        return;
    }
    display_names.push(name);
}

#[derive(Debug)]
pub enum AudioError {
    Windows(windows::core::Error),
    WindowsOperation {
        operation: &'static str,
        error: windows::core::Error,
    },
    InvalidUtf16,
    BufferTooSmall {
        required: usize,
        available: usize,
    },
    InvalidFrameSize,
    ProcessingStateUnavailable,
    ApplicationNotFound {
        process_id: u32,
    },
    ApplicationIdentityChanged {
        process_id: u32,
    },
    ApplicationIdentityUnavailable {
        process_id: u32,
    },
    ApplicationRestartNotFound {
        executable: String,
    },
    ApplicationRestartAmbiguous {
        executable: String,
    },
    ApplicationRestartIdentityUnavailable {
        executable: String,
    },
    EndpointBinding {
        resolution: Box<EndpointBindingResolution>,
    },
    /// A Network Send/Receive socket could not be opened (for example the
    /// port is already in use).
    Network(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioFailureKind {
    InvalidArgument,
    AccessDenied,
    DeviceInUse,
    ExclusiveModeOnly,
    DeviceInvalidated,
    UnsupportedFormat,
    ServiceUnavailable,
    BufferConstraint,
    Other,
}

impl AudioFailureKind {
    /// Stable machine-readable category for control-plane and CLI consumers.
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidArgument => "invalidArgument",
            Self::AccessDenied => "accessDenied",
            Self::DeviceInUse => "deviceInUse",
            Self::ExclusiveModeOnly => "exclusiveModeOnly",
            Self::DeviceInvalidated => "deviceInvalidated",
            Self::UnsupportedFormat => "unsupportedFormat",
            Self::ServiceUnavailable => "serviceUnavailable",
            Self::BufferConstraint => "bufferConstraint",
            Self::Other => "other",
        }
    }

    /// Whether retrying after a transient system change is meaningful.
    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::DeviceInUse | Self::DeviceInvalidated | Self::ServiceUnavailable
        )
    }

    /// Stable, user-facing guidance for control-plane error responses.
    pub fn remediation(self) -> &'static str {
        match self {
            Self::InvalidArgument => "correct the endpoint format or stream request",
            Self::AccessDenied => "grant the required Windows audio permission",
            Self::DeviceInUse => {
                "identify the owning stream, select another endpoint, or close it and retry"
            }
            Self::ExclusiveModeOnly => "use a compatible shared-mode endpoint or exclusive stream",
            Self::DeviceInvalidated => "refresh endpoint inventory and retry the verified endpoint",
            Self::UnsupportedFormat => "select an endpoint with a supported shared format",
            Self::ServiceUnavailable => "wait for the Windows audio service and retry",
            Self::BufferConstraint => {
                "reduce the requested packet size or provide more buffer space"
            }
            Self::Other => "inspect the HRESULT and correct the reported Windows audio failure",
        }
    }
}

impl AudioError {
    /// Fixed operation label supplied by native code, never an endpoint name/path.
    pub fn operation(&self) -> Option<&'static str> {
        match self {
            Self::WindowsOperation { operation, .. } => Some(operation),
            _ => None,
        }
    }

    /// Return the structured endpoint-binding decision, when this error was
    /// produced by a bound stream-open operation. Callers can use this to
    /// distinguish disappearance, direction changes, and format renegotiation
    /// without parsing diagnostic text.
    pub fn binding_resolution(&self) -> Option<&EndpointBindingResolution> {
        match self {
            Self::EndpointBinding { resolution } => Some(resolution),
            _ => None,
        }
    }

    /// Return the stable unsigned HRESULT represented by this error. Local
    /// validation failures use the corresponding Win32 HRESULT so callers can
    /// emit one machine-readable diagnostic without parsing display text.
    pub fn hresult(&self) -> u32 {
        match self {
            Self::Windows(error) => error.code().0 as u32,
            Self::WindowsOperation { error, .. } => error.code().0 as u32,
            Self::InvalidUtf16
            | Self::InvalidFrameSize
            | Self::ApplicationNotFound { .. }
            | Self::ApplicationIdentityChanged { .. }
            | Self::ApplicationRestartNotFound { .. }
            | Self::ApplicationRestartAmbiguous { .. }
            | Self::BufferTooSmall { .. }
            | Self::EndpointBinding { .. } => 0x80070057,
            Self::ProcessingStateUnavailable | Self::Network(_) => 0x80004005,
            Self::ApplicationIdentityUnavailable { .. }
            | Self::ApplicationRestartIdentityUnavailable { .. } => 0x80070005,
        }
    }

    /// Classify errors for stable control-plane behavior while retaining the
    /// original HRESULT for diagnostics.
    pub fn kind(&self) -> AudioFailureKind {
        if matches!(self, Self::BufferTooSmall { .. }) {
            return AudioFailureKind::BufferConstraint;
        }
        let code = self.hresult();
        match code {
            0x80070057 => AudioFailureKind::InvalidArgument,
            0x80070005 => AudioFailureKind::AccessDenied,
            0x8889000A => AudioFailureKind::DeviceInUse,
            0x88890012 => AudioFailureKind::ExclusiveModeOnly,
            0x88890004 | 0xE000020B | 0x800F020B => AudioFailureKind::DeviceInvalidated,
            0x88890008 => AudioFailureKind::UnsupportedFormat,
            0x88890010 => AudioFailureKind::ServiceUnavailable,
            _ => AudioFailureKind::Other,
        }
    }

    pub fn is_retryable(&self) -> bool {
        self.kind().is_retryable()
    }

    pub fn remediation(&self) -> &'static str {
        self.kind().remediation()
    }
}

impl fmt::Display for AudioError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Windows(error) => write!(
                formatter,
                "Windows audio error 0x{:08X}: {error}",
                error.code().0 as u32
            ),
            Self::WindowsOperation { operation, error } => write!(
                formatter,
                "{operation} failed with Windows audio HRESULT 0x{:08X}: {error}",
                error.code().0 as u32
            ),
            Self::InvalidUtf16 => formatter.write_str("endpoint ID was not valid UTF-16"),
            Self::Network(error) => write!(formatter, "network audio socket failed: {error}"),
            Self::BufferTooSmall {
                required,
                available,
            } => {
                write!(
                    formatter,
                    "capture buffer too small: need {required} bytes, have {available}"
                )
            }
            Self::InvalidFrameSize => formatter.write_str("audio frame size was invalid"),
            Self::ProcessingStateUnavailable => {
                formatter.write_str("audio processor state could not be reset safely")
            }
            Self::ApplicationNotFound { process_id } => {
                write!(formatter, "application process {process_id} was not found")
            }
            Self::ApplicationIdentityChanged { process_id } => {
                write!(
                    formatter,
                    "application process {process_id} identity changed"
                )
            }
            Self::ApplicationIdentityUnavailable { process_id } => {
                write!(
                    formatter,
                    "application process {process_id} identity unavailable"
                )
            }
            Self::ApplicationRestartNotFound { executable } => {
                write!(
                    formatter,
                    "no restart candidate matched executable {executable}"
                )
            }
            Self::ApplicationRestartAmbiguous { executable } => {
                write!(
                    formatter,
                    "multiple restart candidates matched executable {executable}"
                )
            }
            Self::ApplicationRestartIdentityUnavailable { executable } => write!(
                formatter,
                "restart candidate for executable {executable} has no creation identity"
            ),
            Self::EndpointBinding { resolution } => {
                write!(
                    formatter,
                    "audio endpoint binding is not available: {resolution:?}"
                )
            }
        }
    }
}

impl std::error::Error for AudioError {}

impl From<windows::core::Error> for AudioError {
    fn from(error: windows::core::Error) -> Self {
        Self::Windows(error)
    }
}

struct ComApartment;

struct EventHandle(windows::Win32::Foundation::HANDLE);

fn should_retry_capture_initialization(error: &windows::core::Error) -> bool {
    error.code() == windows::core::HRESULT(0x80070057u32 as i32)
}

const DEFAULT_CAPTURE_POLLING_BUFFER_100NS: i64 = 1_000_000;

fn capture_initialize_operation(event_driven: bool) -> &'static str {
    if event_driven {
        "IAudioClient::Initialize(capture,event-callback)"
    } else {
        "IAudioClient::Initialize(capture,polling)"
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        // SAFETY: the event handle was returned by a successful `CreateEventW` and is
        // owned only by this wrapper; it is closed exactly once here.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

impl ComApartment {
    fn initialize() -> Result<Self, AudioError> {
        // SAFETY: CoInitializeEx takes no pointers (the reserved argument is None).
        // `Self` is constructed only when it succeeds (S_OK or S_FALSE), so every
        // `ComApartment` owes exactly one balancing `CoUninitialize` on this thread.
        unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            )
            .ok()?;
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: this value exists only after a successful `CoInitializeEx` on this
        // thread. It is always the last field of a `!Send` owner (COM interface
        // wrappers are `!Send`), so it drops on the initializing thread after the
        // owner's interfaces have been released.
        unsafe { windows::Win32::System::Com::CoUninitialize() }
    }
}

/// A shared-mode capture client whose packet API never exposes a borrowed
/// device buffer. Callers must copy/process data inside their own bounded
/// realtime design; this adapter only returns packet metadata in M02's first
/// lifecycle slice.
pub struct SharedCapture {
    client: windows::Win32::Media::Audio::IAudioClient,
    capture: windows::Win32::Media::Audio::IAudioCaptureClient,
    endpoint_id: String,
    /// `nBlockAlign` of the format the stream was initialized with: the
    /// largest per-frame stride a packet copy may read from WASAPI memory.
    stream_bytes_per_frame: usize,
    started: bool,
    event: Option<EventHandle>,
    _com: ComApartment,
}

/// A shared-mode render client. `submit_silence` is the safe baseline API for
/// exercising the render queue without requiring a caller to provide audio
/// samples or accidentally emit uninitialized memory.
pub struct SharedRender {
    client: windows::Win32::Media::Audio::IAudioClient,
    render: windows::Win32::Media::Audio::IAudioRenderClient,
    endpoint_id: String,
    buffer_size: u32,
    /// `nBlockAlign` of the format the stream was initialized with: the
    /// largest per-frame stride a submit may write into WASAPI memory.
    stream_bytes_per_frame: usize,
    /// Whether the stream's samples are IEEE float32, so a narrower float32
    /// source frame may be widened into it (see [`widen_float32_frames`]).
    stream_float32: bool,
    started: bool,
    event: EventHandle,
    _com: ComApartment,
}

/// Channels of AudioRouter's graph output to a render device.
const STEREO_CHANNELS: usize = 2;

/// The most channels a render (output) device may have. A stereo route plays
/// on its first two and the rest stay silent (owner decision A4, 2026-11-27).
pub const MAX_RENDER_CHANNELS: u16 = 32;

/// Whether a stereo route can play to `render`: a float32 device with 2 to
/// [`MAX_RENDER_CHANNELS`] channels (wider frames are filled by
/// [`SharedRender::submit_bytes`]). Mono render devices are refused.
pub fn render_channels_supported(render: &EndpointInfo) -> bool {
    render.is_ieee_float32() && (2..=MAX_RENDER_CHANNELS).contains(&render.channels)
}

/// Copy whole float32 frames of `source_bytes_per_frame` into wider float32
/// device frames of `dest_bytes_per_frame`: each source frame fills the first
/// channels of its device frame and every other channel is 0.0 (all-zero
/// bytes). A stereo source thus plays on channels 0 and 1. WAVEFORMATEXTENSIBLE
/// orders channels by speaker-mask bit and front left/right are bits 0 and 1,
/// so whenever a layout has them they are channels 0 and 1; a layout without
/// a mask uses its first two channels (owner decision A4, 2026-11-27).
///
/// The frame count is `source.len() / source_bytes_per_frame`; `dest` must hold
/// that many device frames. Never allocates.
fn widen_float32_frames(
    source: &[u8],
    source_bytes_per_frame: usize,
    dest: &mut [u8],
    dest_bytes_per_frame: usize,
) -> Result<(), AudioError> {
    if source_bytes_per_frame == 0
        || source_bytes_per_frame % 4 != 0
        || dest_bytes_per_frame % 4 != 0
        || source_bytes_per_frame > dest_bytes_per_frame
        || source.len() % source_bytes_per_frame != 0
    {
        return Err(AudioError::InvalidFrameSize);
    }
    let frames = source.len() / source_bytes_per_frame;
    if frames
        .checked_mul(dest_bytes_per_frame)
        .is_none_or(|needed| needed > dest.len())
    {
        return Err(AudioError::InvalidFrameSize);
    }
    for (from, to) in source
        .chunks_exact(source_bytes_per_frame)
        .zip(dest.chunks_exact_mut(dest_bytes_per_frame))
    {
        let (used, silent) = to.split_at_mut(source_bytes_per_frame);
        used.copy_from_slice(from);
        silent.fill(0);
    }
    Ok(())
}

/// Whether a mix format describes interleaved IEEE float32 samples, read the
/// same way as [`EndpointInfo::is_ieee_float32`].
///
/// # Safety
/// `format` must point to a valid WAVEFORMATEX (extended to
/// WAVEFORMATEXTENSIBLE when its tag says so and `cbSize >= 22`).
unsafe fn mix_format_is_float32(format: *const windows::Win32::Media::Audio::WAVEFORMATEX) -> bool {
    // SAFETY: the caller guarantees `format` is valid for reads.
    let header = unsafe { std::ptr::read_unaligned(format) };
    if header.wBitsPerSample != 32 {
        return false;
    }
    match header.wFormatTag {
        3 => true,
        0xfffe if header.cbSize >= 22 => {
            // SAFETY: the tag and size say the allocation is a full
            // WAVEFORMATEXTENSIBLE; it is read unaligned and not retained.
            let extensible = unsafe {
                std::ptr::read_unaligned(
                    format.cast::<windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE>(),
                )
            };
            // SAFETY: as above; the field lies within the extensible structure.
            let guid =
                unsafe { std::ptr::read_unaligned(std::ptr::addr_of!(extensible.SubFormat)) };
            // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT is 00000003-0000-0010-8000-00aa00389b71.
            guid.data1 == 3
                && guid.data2 == 0
                && guid.data3 == 0x0010
                && guid.data4 == [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]
        }
        _ => false,
    }
}

/// The process tree selection supported by Windows process-loopback capture.
/// The selection is explicit because Windows supports one target tree, not an
/// arbitrary exclusion list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessLoopbackMode {
    IncludeTargetTree,
    ExcludeTargetTree,
}

/// A bounded process-loopback capture client. Windows activates this client
/// asynchronously through the process-loopback virtual device; the caller
/// still owns packet copying and must not retain WASAPI's borrowed buffer.
pub struct ProcessLoopbackCapture {
    client: windows::Win32::Media::Audio::IAudioClient,
    capture: windows::Win32::Media::Audio::IAudioCaptureClient,
    bytes_per_frame: usize,
    started: bool,
    event: EventHandle,
    telemetry: ProcessLoopbackTelemetryCounters,
    _com: ComApartment,
}

struct ProcessLoopbackCompletion {
    // A COM interface cannot be Send/Sync. The callback transfers its one
    // owned reference as an integer address; the activating thread rebuilds
    // the IUnknown immediately after the wait and owns the release thereafter.
    result: Option<Result<usize, windows::core::HRESULT>>,
}

#[cfg(windows)]
struct CoTaskMemBlob(*mut std::ffi::c_void);

#[cfg(windows)]
impl Drop for CoTaskMemBlob {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the pointer is returned by CoTaskMemAlloc and remains
            // owned by this guard until async activation has completed.
            unsafe {
                windows::Win32::System::Com::CoTaskMemFree(Some(self.0.cast()));
            }
        }
    }
}

#[cfg(windows)]
struct ProcessLoopbackActivationLifetime {
    _operation: Option<windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation>,
    _handler: windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler,
    _property: windows::Win32::System::Com::StructuredStorage::PROPVARIANT,
    _blob: CoTaskMemBlob,
}

#[windows::core::implement(windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler)]
struct ProcessLoopbackCompletionHandler {
    completion: Arc<(
        std::sync::Mutex<ProcessLoopbackCompletion>,
        std::sync::Condvar,
    )>,
}

impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl
    for ProcessLoopbackCompletionHandler_Impl
{
    fn ActivateCompleted(
        &self,
        operation: windows::core::Ref<
            windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation,
        >,
    ) -> windows::core::Result<()> {
        let mut activation_result = windows::core::HRESULT(0);
        let mut activated_interface = None;
        // SAFETY: `operation` is the async operation Windows passes for the duration
        // of this callback; `activation_result` and `activated_interface` are live
        // locals it writes. On success `into_raw` transfers the single owned
        // reference to the waiting thread, which rebuilds it with `from_raw` exactly
        // once. The handler is agile (`#[implement]` objects are free-threaded), so
        // running on a Windows MTA worker thread is permitted.
        let result = unsafe {
            match operation.ok().and_then(|operation| {
                operation.GetActivateResult(&mut activation_result, &mut activated_interface)
            }) {
                Ok(()) if activation_result.is_ok() => match activated_interface {
                    Some(interface) => Ok(interface.into_raw() as usize),
                    None => Err(windows::core::HRESULT(0x80004002u32 as i32)),
                },
                Ok(()) => Err(activation_result),
                Err(error) => Err(error.code()),
            }
        };
        let (lock, wake) = &*self.completion;
        if let Ok(mut state) = lock.lock() {
            state.result = Some(result);
            wake.notify_one();
        }
        Ok(())
    }
}

/// Ask for `sample_rate_hz` instead of a mix format's own rate, keeping its
/// channel layout and sample format, so a shared-mode stream initialized with
/// `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` is resampled by the Windows audio
/// engine. Returns whether the rate changed (and so needs the SRC flag).
/// `None`, an unchanged rate, or a rate outside 8–192 kHz leaves the format as is.
///
/// # Safety
/// `format` must point to a valid, writable `WAVEFORMATEX` (or the header of a
/// `WAVEFORMATEXTENSIBLE`) that no other code accesses during the call, such as
/// the allocation `IAudioClient::GetMixFormat` returns before it is freed.
unsafe fn request_sample_rate(
    format: *mut windows::Win32::Media::Audio::WAVEFORMATEX,
    sample_rate_hz: Option<u32>,
) -> bool {
    let Some(rate) = sample_rate_hz.filter(|rate| (8_000..=192_000).contains(rate)) else {
        return false;
    };
    // SAFETY: the caller guarantees `format` is valid and exclusively ours.
    let header = unsafe { &mut *format };
    if header.nSamplesPerSec == rate || header.nBlockAlign == 0 {
        return false;
    }
    header.nSamplesPerSec = rate;
    header.nAvgBytesPerSec = rate * u32::from(header.nBlockAlign);
    true
}

fn process_loopback_format() -> windows::Win32::Media::Audio::WAVEFORMATEX {
    windows::Win32::Media::Audio::WAVEFORMATEX {
        wFormatTag: windows::Win32::Media::Audio::WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
        nAvgBytesPerSec: audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ * 4,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

impl ProcessLoopbackCapture {
    /// Activate one process tree using the supported asynchronous Windows
    /// process-loopback path. The process ID is only used as the activation
    /// target; callers that persist bindings must separately verify process
    /// creation identity before calling this method.
    pub fn open(process_id: u32, mode: ProcessLoopbackMode) -> Result<Self, AudioError> {
        use windows::Win32::Media::Audio::{
            ActivateAudioInterfaceAsync, IAudioClient, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
            AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        };
        use windows::Win32::System::Com::StructuredStorage::{
            PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
        };
        use windows::Win32::System::Com::{CoTaskMemAlloc, BLOB};
        use windows::Win32::System::Variant::VT_BLOB;

        if process_id == 0 {
            return Err(AudioError::ApplicationNotFound { process_id });
        }
        let com = ComApartment::initialize()?;
        let process_params = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
            TargetProcessId: process_id,
            ProcessLoopbackMode: match mode {
                ProcessLoopbackMode::IncludeTargetTree => {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                }
                ProcessLoopbackMode::ExcludeTargetTree => {
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                }
            },
        };
        let activation_params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: process_params,
            },
        };
        let blob_size = std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>();
        // SAFETY: CoTaskMemAlloc has no preconditions; a null result is checked
        // before use and a non-null block is owned by `CoTaskMemBlob` below.
        let blob_data = unsafe { CoTaskMemAlloc(blob_size) };
        if blob_data.is_null() {
            return Err(AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x8007000Eu32 as i32),
                "process-loopback activation allocation failed",
            )));
        }
        let blob_owner = CoTaskMemBlob(blob_data);
        // SAFETY: `blob_data` is a non-null CoTaskMemAlloc block of exactly
        // `blob_size` bytes, the source is the live local `activation_params` of the
        // same size, and the fresh allocation cannot overlap a stack value.
        unsafe {
            std::ptr::copy_nonoverlapping(
                std::ptr::addr_of!(activation_params).cast::<u8>(),
                blob_data.cast::<u8>(),
                blob_size,
            );
        }
        let property = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: blob_size as u32,
                            pBlobData: blob_data.cast::<u8>(),
                        },
                    },
                }),
            },
        };
        let completion = Arc::new((
            std::sync::Mutex::new(ProcessLoopbackCompletion { result: None }),
            std::sync::Condvar::new(),
        ));
        let handler: windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler =
            ProcessLoopbackCompletionHandler {
                completion: Arc::clone(&completion),
            }
            .into();
        // The asynchronous API may retain the activation-parameter pointer
        // until completion. Construct the owner before the call and pass the
        // address of its stable field; passing a stack-local PROPVARIANT and
        // moving it into this owner afterward creates a use-after-scope.
        let mut activation_lifetime = ProcessLoopbackActivationLifetime {
            _operation: None,
            _handler: handler,
            _property: property,
            _blob: blob_owner,
        };
        // SAFETY: the PROPVARIANT, its blob, the handler and (after this call) the
        // operation all live in `activation_lifetime`, whose address is stable here.
        // Every exit before the completion callback has run leaks that owner with
        // `mem::forget`, so Windows can still read the activation parameters and
        // call the handler. COM is initialized for this thread by `com`.
        let operation = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(std::ptr::addr_of!(activation_lifetime._property)),
                &activation_lifetime._handler,
            )
        }
        .map_err(|error| AudioError::WindowsOperation {
            operation: "ActivateAudioInterfaceAsync(process-loopback)",
            error,
        })?;
        activation_lifetime._operation = Some(operation);
        let (lock, wake) = &*completion;
        let state = match lock.lock() {
            Ok(state) => state,
            Err(_) => {
                // The callback may still be in flight if its state lock was
                // poisoned. Keep every async-owned value alive indefinitely.
                std::mem::forget(activation_lifetime);
                return Err(AudioError::Windows(windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    "process-loopback activation state was poisoned",
                )));
            }
        };
        let timeout = std::time::Duration::from_secs(5);
        let (mut state, timed_out) =
            match wake.wait_timeout_while(state, timeout, |state| state.result.is_none()) {
                Ok(result) => result,
                Err(_) => {
                    std::mem::forget(activation_lifetime);
                    return Err(AudioError::Windows(windows::core::Error::new(
                        windows::core::HRESULT(0x80004005u32 as i32),
                        "process-loopback activation wait was poisoned",
                    )));
                }
            };
        if timed_out.timed_out() && state.result.is_none() {
            // Windows may still invoke the callback and read the PROPVARIANT.
            // Leak the operation, handler, completion, and blob together on
            // this exceptional timeout rather than creating a use-after-free.
            std::mem::forget(activation_lifetime);
            return Err(AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x800705B4u32 as i32),
                "process-loopback activation timed out",
            )));
        }
        let client_address = state
            .result
            .take()
            .ok_or_else(|| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    "process-loopback activation returned no client",
                )
            })
            .and_then(|result| result.map_err(windows::core::Error::from))
            .map_err(|error| AudioError::WindowsOperation {
                operation: "ActivateAudioInterfaceAsync(process-loopback)",
                error,
            })?;
        drop(state);
        // SAFETY: `client_address` is the non-null pointer the completion callback
        // obtained with `into_raw`; it carries one owned reference that is taken over
        // here exactly once (the callback stores it only once and `take` removed it).
        let client_unknown =
            unsafe { windows::core::IUnknown::from_raw(client_address as *mut std::ffi::c_void) };
        let client: IAudioClient =
            client_unknown
                .cast()
                .map_err(|error| AudioError::WindowsOperation {
                    operation: "ActivateAudioInterfaceAsync(process-loopback)/QueryInterface",
                    error,
                })?;
        // The process-loopback virtual device does not expose a reliable
        // endpoint mix format. Microsoft’s activation sample uses this
        // caller-owned PCM shape and lets shared mode convert it.
        // The feeder consumes graph-rate frames directly. A 44.1 kHz
        // request here starves a 48 kHz Mixer even with silent app audio.
        let format = process_loopback_format();
        let bytes_per_frame = usize::from(format.nBlockAlign);
        // SAFETY: no security attributes or name are passed; the returned handle is
        // owned by `EventHandle` and closed by its `Drop`.
        let event = EventHandle(unsafe {
            windows::Win32::System::Threading::CreateEventW(None, false, false, None)?
        });
        // SAFETY: `client` is the activated, not yet initialized audio client and
        // `format` is a live local PCM `WAVEFORMATEX` (cbSize 0) that the call only
        // reads; no session GUID is passed. COM is initialized on this thread.
        let initialized = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                0,
                0,
                &format,
                None,
            )
        };
        initialized.map_err(|error| AudioError::WindowsOperation {
            operation: "IAudioClient::Initialize(process-loopback)",
            error,
        })?;
        // SAFETY: `event.0` is a live event handle owned by `event`, which is stored
        // in `Self` and therefore outlives the client that signals it.
        unsafe { client.SetEventHandle(event.0)? };
        // SAFETY: the client was initialized above; GetService returns a new owned
        // interface reference.
        let capture: windows::Win32::Media::Audio::IAudioCaptureClient =
            unsafe { client.GetService()? };
        let ProcessLoopbackActivationLifetime {
            _operation: operation,
            _handler: handler,
            _property: mut property,
            _blob: blob,
        } = activation_lifetime;
        std::mem::forget(blob);
        // SAFETY: the completion callback has run, so Windows no longer reads the
        // PROPVARIANT. PropVariantClear frees the VT_BLOB data with CoTaskMemFree,
        // which is why `blob` was forgotten first (one free, not two). `property` is
        // a live local the call may write.
        unsafe {
            windows::Win32::System::Com::StructuredStorage::PropVariantClear(
                std::ptr::addr_of_mut!(property),
            )
            .ok();
        }
        drop(handler);
        drop(operation);
        Ok(Self {
            client,
            capture,
            bytes_per_frame,
            started: false,
            event,
            telemetry: ProcessLoopbackTelemetryCounters::default(),
            _com: com,
        })
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        // SAFETY: `self.client` is the initialized client owned by `self`; this
        // `!Send` value is used on the thread whose MTA `_com` keeps initialized.
        unsafe { self.client.Start()? };
        self.started = true;
        Ok(())
    }

    /// Bytes in one interleaved frame of the activated process-loopback mix
    /// format. The value is fixed by the supported caller-owned PCM request
    /// and is safe to use when sizing caller-owned packet storage.
    pub fn bytes_per_frame(&self) -> usize {
        self.bytes_per_frame
    }

    /// Wait for the process-loopback event callback to signal available data.
    /// The timeout is bounded by the caller; a timeout returns `false` and
    /// does not inspect or alter endpoint state.
    pub fn wait_for_data(&self, timeout_ms: u32) -> Result<bool, AudioError> {
        saturating_increment(&self.telemetry.wait_calls);
        // SAFETY: `self.event.0` is the live event handle owned by `self`; the wait
        // is bounded by the caller's timeout and touches no memory.
        let result = unsafe {
            windows::Win32::System::Threading::WaitForSingleObject(self.event.0, timeout_ms)
        };
        if result == windows::Win32::Foundation::WAIT_OBJECT_0 {
            Ok(true)
        } else if result == windows::Win32::Foundation::WAIT_TIMEOUT {
            saturating_increment(&self.telemetry.wait_timeouts);
            Ok(false)
        } else {
            Err(AudioError::Windows(windows::core::Error::from_thread()))
        }
    }

    /// Read a point-in-time delivery snapshot without waiting or allocating.
    pub fn telemetry(&self) -> ProcessLoopbackTelemetry {
        let packets = self.telemetry.packets.load(Ordering::Relaxed);
        ProcessLoopbackTelemetry {
            wait_calls: self.telemetry.wait_calls.load(Ordering::Relaxed),
            wait_timeouts: self.telemetry.wait_timeouts.load(Ordering::Relaxed),
            packets,
            frames: self.telemetry.frames.load(Ordering::Relaxed),
            minimum_packet_frames: if packets == 0 {
                0
            } else {
                self.telemetry.minimum_packet_frames.load(Ordering::Relaxed) as u32
            },
            maximum_packet_frames: self.telemetry.maximum_packet_frames.load(Ordering::Relaxed)
                as u32,
            silent_packets: self.telemetry.silent_packets.load(Ordering::Relaxed),
            rejected_packets: self.telemetry.rejected_packets.load(Ordering::Relaxed),
        }
    }

    /// Copy one available packet into a caller-owned byte buffer. No borrowed
    /// WASAPI pointer escapes this method, and silent packets are represented
    /// by zero-filled caller storage.
    pub fn read_packet(&self, destination: &mut [u8]) -> Result<Option<CapturePacket>, AudioError> {
        // SAFETY: `self.capture` is the capture service of the initialized client
        // owned by `self`, used on its COM-initialized thread; the call only writes
        // the returned packet size.
        let frames = unsafe { self.capture.GetNextPacketSize()? };
        if frames == 0 {
            return Ok(None);
        }
        let mut data = std::ptr::null_mut();
        let mut packet_frames = frames;
        let mut flags = 0;
        let mut device_position = 0;
        let mut qpc_position = 0;
        // SAFETY: every out pointer refers to a live local. On success Windows lends
        // `data` until the matching ReleaseBuffer, which every path below issues.
        unsafe {
            self.capture.GetBuffer(
                &mut data,
                &mut packet_frames,
                &mut flags,
                Some(&mut device_position),
                Some(&mut qpc_position),
            )?;
        }
        if validate_process_loopback_packet_frames(packet_frames).is_err() {
            // SAFETY: returns the packet acquired by the successful GetBuffer above.
            unsafe { self.capture.ReleaseBuffer(packet_frames)? };
            saturating_increment(&self.telemetry.rejected_packets);
            return Err(AudioError::InvalidFrameSize);
        }
        let required = (packet_frames as usize)
            .checked_mul(self.bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        if required > destination.len() {
            // SAFETY: returns the packet acquired by the successful GetBuffer above.
            unsafe { self.capture.ReleaseBuffer(packet_frames)? };
            return Err(AudioError::BufferTooSmall {
                required,
                available: destination.len(),
            });
        }
        if flags & windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
            destination[..required].fill(0);
        } else {
            // SAFETY: `data` is the borrowed packet from GetBuffer, holding
            // `packet_frames` frames of the requested PCM format, whose block size is
            // `self.bytes_per_frame`, so it has `required` readable bytes. `required`
            // was checked against `destination.len()` above, and device memory cannot
            // overlap the caller's slice.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    data.cast::<u8>(),
                    destination.as_mut_ptr(),
                    required,
                );
            }
        }
        // SAFETY: returns the packet acquired by GetBuffer; `data` is not used after
        // this call.
        unsafe { self.capture.ReleaseBuffer(packet_frames)? };
        saturating_increment(&self.telemetry.packets);
        let _ = self
            .telemetry
            .frames
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                Some(value.saturating_add(u64::from(packet_frames)))
            });
        let _ = self.telemetry.minimum_packet_frames.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| {
                Some(if value == 0 {
                    u64::from(packet_frames)
                } else {
                    value.min(u64::from(packet_frames))
                })
            },
        );
        let _ = self.telemetry.maximum_packet_frames.fetch_update(
            Ordering::Relaxed,
            Ordering::Relaxed,
            |value| Some(value.max(u64::from(packet_frames))),
        );
        if flags & windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
            saturating_increment(&self.telemetry.silent_packets);
        }
        Ok(Some(CapturePacket {
            frames: packet_frames,
            flags,
            device_position,
            qpc_position,
        }))
    }

    /// Copy one PCM16 stereo packet into caller-owned interleaved float32
    /// storage in place. The destination must have room for the expanded
    /// representation; reverse traversal preserves unread PCM16 samples.
    pub fn read_packet_as_float32(
        &self,
        destination: &mut [u8],
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        let Some(packet) = self.read_packet(destination)? else {
            return Ok(None);
        };
        let frames = usize::try_from(packet.frames)
            .ok()
            .ok_or(AudioError::InvalidFrameSize)?;
        let expanded_bytes = expand_pcm16_stereo_to_float32(destination, frames)?;
        Ok(Some((packet, expanded_bytes)))
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        // Reset is a required cleanup attempt even when Stop reports a
        // device/service failure. Clear local state first so Drop and a
        // caller's retry cannot issue a second Stop against a lost client.
        let stop_result = if self.started {
            self.started = false;
            // SAFETY: `self.client` is the initialized client owned by `self`, used on
            // its COM-initialized thread.
            unsafe { self.client.Stop() }.map_err(AudioError::from)
        } else {
            Ok(())
        };
        // SAFETY: as above; Reset is valid on a stopped (or never started) client.
        let reset_result = unsafe { self.client.Reset() }.map_err(AudioError::from);
        stop_result.and(reset_result)
    }
}

impl Drop for ProcessLoopbackCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl AudioCaptureSource for ProcessLoopbackCapture {
    fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        if bytes_per_frame != 2 * std::mem::size_of::<f32>() {
            return Err(AudioError::InvalidFrameSize);
        }
        self.read_packet_as_float32(destination)
    }

    fn has_queued_packet(&self) -> bool {
        // SAFETY: `self.capture` is the live capture service owned by `self`;
        // GetNextPacketSize only reads the stream's queue state.
        unsafe { self.capture.GetNextPacketSize() }.is_ok_and(|frames| frames != 0)
    }
}

impl SharedCapture {
    pub fn endpoint_id(&self) -> &str {
        &self.endpoint_id
    }

    /// Stop, release, refresh, and reopen the exact capture binding with a
    /// bounded retry policy for transient device/service failures. The old
    /// client is released before any retry, and no substitute endpoint is
    /// ever selected.
    pub fn replace_with_refreshed_bound_with_retry(
        mut self,
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Self, AudioError> {
        let stop_result = self.stop();
        drop(self);
        stop_result?;
        Self::open_refreshed_bound_with_retry(
            monitor,
            expected,
            buffer_duration_100ns,
            max_attempts,
            retry_delay_ms,
        )
    }

    /// Refresh and reopen the exact capture binding with a bounded retry
    /// policy for transient device/service failures. This helper is intended
    /// for the control/recovery thread; it never sleeps on an audio callback
    /// and never selects a substitute endpoint.
    pub fn open_refreshed_bound_with_retry(
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Self, AudioError> {
        retry_transient_audio_operation(max_attempts, retry_delay_ms, || {
            Self::open_refreshed_bound(monitor, expected, buffer_duration_100ns)
        })
    }

    /// Stop and release this capture client, refresh endpoint metadata, and
    /// open the same verified binding as a new client. The old client is
    /// always dropped before activation; missing/direction-changed/format-
    /// changed bindings fail closed without selecting a substitute.
    pub fn replace_with_refreshed_bound(
        mut self,
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        let stop_result = self.stop();
        drop(self);
        stop_result?;
        Self::open_refreshed_bound(monitor, expected, buffer_duration_100ns)
    }

    /// Refresh endpoint metadata and then open only the exact persisted
    /// capture binding. This is the preferred recovery entry point because a
    /// coalesced notification cannot leave validation against an old snapshot.
    pub fn open_refreshed_bound(
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        monitor.refresh_changes()?;
        Self::open_bound(monitor, expected, buffer_duration_100ns)
    }

    /// Open an endpoint only when the monitor still reports the exact
    /// persisted ID, direction, and mix format. A stale binding fails before
    /// COM activation; the caller must deliberately renegotiate or select a
    /// replacement. Endpoint changes between this check and activation remain
    /// visible as the underlying WASAPI error.
    pub fn open_bound(
        monitor: &EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        let endpoint_id = bound_endpoint_id(monitor, expected, EndpointDirection::Capture)?;
        Self::open(&endpoint_id, buffer_duration_100ns)
    }

    /// Open an exact active capture endpoint using its opaque endpoint ID.
    /// The stream is initialized but remains stopped until `start` is called.
    /// The duration argument is retained for API compatibility; event-driven
    /// shared-mode WASAPI requires `Initialize` to receive zero here.
    pub fn open(endpoint_id: &str, _buffer_duration_100ns: i64) -> Result<Self, AudioError> {
        match Self::open_internal(endpoint_id, true, 0, false, None) {
            Err(AudioError::WindowsOperation { error, .. })
                if should_retry_capture_initialization(&error) =>
            {
                // The native M00 probe qualifies this exact fallback request.
                // Retry only E_INVALIDARG: AUDCLNT_E_DEVICE_IN_USE,
                // permission failures, and endpoint disappearance must remain
                // visible to the caller instead of being relabeled as a mode
                // compatibility issue.
                Self::open_internal(
                    endpoint_id,
                    false,
                    DEFAULT_CAPTURE_POLLING_BUFFER_100NS,
                    false,
                    None,
                )
            }
            result => result,
        }
    }

    /// Open a shared capture endpoint with timer/polling delivery.
    ///
    /// Some endpoint drivers accept the exact mix format for ordinary shared
    /// initialization but reject the additional event-callback request with
    /// `E_INVALIDARG`. The native M00 reference path qualifies this mode with
    /// a bounded buffer duration. The normal `open` path retries this mode only
    /// for the exact `E_INVALIDARG` event-callback incompatibility.
    pub fn open_polling(endpoint_id: &str, buffer_duration_100ns: i64) -> Result<Self, AudioError> {
        let duration = if buffer_duration_100ns > 0 {
            buffer_duration_100ns
        } else {
            DEFAULT_CAPTURE_POLLING_BUFFER_100NS
        };
        Self::open_internal(endpoint_id, false, duration, false, None)
    }

    /// Open a shared loopback capture of an exact active render endpoint: the
    /// stream carries what other applications play to that endpoint, in its
    /// mix format (for example 8 channels when it is configured as 7.1).
    /// Delivery is polled; the worker services sources every millisecond.
    pub fn open_loopback(render_endpoint_id: &str) -> Result<Self, AudioError> {
        Self::open_internal(
            render_endpoint_id,
            false,
            DEFAULT_CAPTURE_POLLING_BUFFER_100NS,
            true,
            None,
        )
    }

    /// Loopback-capture a render endpoint, delivering `sample_rate_hz` frames
    /// whatever the endpoint's mix rate: the Windows audio engine resamples
    /// (`AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`). Channel layout and sample
    /// format stay the endpoint's own.
    pub fn open_loopback_at_rate(
        render_endpoint_id: &str,
        sample_rate_hz: u32,
    ) -> Result<Self, AudioError> {
        Self::open_internal(
            render_endpoint_id,
            false,
            DEFAULT_CAPTURE_POLLING_BUFFER_100NS,
            true,
            Some(sample_rate_hz),
        )
    }

    /// Like [`Self::open_refreshed_bound_with_retry`], but delivering
    /// `sample_rate_hz` frames; the Windows audio engine resamples when the
    /// endpoint's mix rate differs. Channel layout and format stay the
    /// endpoint's own.
    pub fn open_bound_at_rate_with_retry(
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        sample_rate_hz: u32,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Self, AudioError> {
        retry_transient_audio_operation(max_attempts, retry_delay_ms, || {
            monitor.refresh_changes()?;
            let endpoint_id = bound_endpoint_id(monitor, expected, EndpointDirection::Capture)?;
            match Self::open_internal(&endpoint_id, true, 0, false, Some(sample_rate_hz)) {
                Err(AudioError::WindowsOperation { error, .. })
                    if should_retry_capture_initialization(&error) =>
                {
                    Self::open_internal(
                        &endpoint_id,
                        false,
                        DEFAULT_CAPTURE_POLLING_BUFFER_100NS,
                        false,
                        Some(sample_rate_hz),
                    )
                }
                result => result,
            }
        })
    }

    fn open_internal(
        endpoint_id: &str,
        event_driven: bool,
        buffer_duration_100ns: i64,
        loopback: bool,
        sample_rate_hz: Option<u32>,
    ) -> Result<Self, AudioError> {
        use windows::Win32::Media::Audio::{
            eCapture, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMFLAGS_NOPERSIST, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            DEVICE_STATE_ACTIVE,
        };
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

        let com = ComApartment::initialize()?;
        // SAFETY: COM is initialized on this thread by `com`, which outlives every
        // interface created below because it is stored last in `Self` (or dropped
        // last on an error path). The call writes a new owned interface reference.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let flow = if loopback { eRender } else { eCapture };
        // SAFETY: `enumerator` is a live interface on this COM-initialized thread.
        let devices = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)? };
        // SAFETY: `devices` is the live collection returned above.
        let count = unsafe { devices.GetCount()? };
        let mut selected = None;
        for index in 0..count {
            // SAFETY: `index` is below the collection's own count.
            let device = unsafe { devices.Item(index)? };
            // SAFETY: `device` is a live endpoint; `GetId` returns an owned
            // CoTaskMem PWSTR, which `take_endpoint_id` copies and frees.
            let id = unsafe { take_endpoint_id(device.GetId()?)? };
            if id == endpoint_id {
                selected = Some(device);
                break;
            }
        }
        let device = selected.ok_or_else(|| {
            AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80070490u32 as i32),
                "capture endpoint not found",
            ))
        })?;
        // SAFETY: `device` is a live endpoint on this COM-initialized thread; no
        // activation parameters are passed.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
        let event = if event_driven {
            // SAFETY: no security attributes or name are passed; the handle is owned by
            // `EventHandle`.
            Some(EventHandle(unsafe {
                windows::Win32::System::Threading::CreateEventW(None, false, false, None)?
            }))
        } else {
            None
        };
        // Create the event before requesting the COM-allocated format so an
        // event-creation failure cannot leak the format buffer.
        // SAFETY: the client is activated; on success the returned WAVEFORMATEX is a
        // CoTaskMem allocation owned here and freed once below.
        let format = unsafe { client.GetMixFormat()? };
        // SAFETY: `format` is the non-null COM allocation GetMixFormat just
        // returned; it is exclusively ours until the CoTaskMemFree below.
        let resampled = unsafe { request_sample_rate(format, sample_rate_hz) };
        // SAFETY: `format` is the same live, non-null mix-format allocation;
        // reading one field does not retain it. The stream is initialized with
        // this format, so its block size bounds every packet copy.
        let stream_bytes_per_frame = usize::from(unsafe { (*format).nBlockAlign });
        let stream_flags = if event_driven {
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_NOPERSIST
        } else {
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_NOPERSIST
        } | if loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            0
        } | if resampled {
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
        } else {
            0
        };
        // SAFETY: `format` is the live mix-format allocation (possibly with its rate
        // changed in place) and is freed only after both Initialize attempts; no
        // session GUID is passed.
        let initialized = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                // GetMixFormat remains the requested shared-mode format. The
                // conversion flag is retained because some virtual endpoints
                // reject otherwise identical initialization without explicit
                // PCM conversion permission.
                stream_flags,
                buffer_duration_100ns,
                0,
                format,
                None,
            )
        };
        // Some shared-mode capture clients reject an explicit polling buffer
        // duration even though the same mix format is valid with the
        // engine-selected period. Retry only that precise incompatibility;
        // ownership, access, and other HRESULTs must remain visible to the
        // caller instead of being reclassified as a format fallback.
        let initialized = if !event_driven
            && initialized
                .as_ref()
                .err()
                .is_some_and(|error| error.code().0 == 0x80070057u32 as i32)
        {
            // SAFETY: same client and live `format` allocation as the first attempt.
            unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, stream_flags, 0, 0, format, None) }
        } else {
            initialized
        };
        // SAFETY: `format` came from GetMixFormat, is not used after this point, and
        // is freed exactly once here.
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(format.cast())) };
        initialized.map_err(|error| AudioError::WindowsOperation {
            operation: capture_initialize_operation(event_driven),
            error,
        })?;
        if let Some(event) = &event {
            // SAFETY: the event handle is owned by `event`, which is stored in `Self`
            // alongside the client and so outlives every signal.
            unsafe { client.SetEventHandle(event.0)? };
        }
        // SAFETY: the client was initialized above; the call returns a new owned
        // interface reference.
        let capture: IAudioCaptureClient = unsafe { client.GetService()? };
        Ok(Self {
            client,
            capture,
            endpoint_id: endpoint_id.to_owned(),
            stream_bytes_per_frame,
            started: false,
            event,
            _com: com,
        })
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        // SAFETY: `self.client` is the initialized client owned by `self`, used on
        // its COM-initialized thread.
        unsafe { self.client.Start()? };
        self.started = true;
        Ok(())
    }

    pub fn next_packet(&self) -> Result<Option<CapturePacket>, AudioError> {
        // SAFETY: `self.capture` is the live capture service owned by `self`.
        let frames = unsafe { self.capture.GetNextPacketSize()? };
        if frames == 0 {
            return Ok(None);
        }
        let mut data = std::ptr::null_mut();
        let mut packet_frames = frames;
        let mut flags = 0;
        let mut device_position = 0;
        let mut qpc_position = 0;
        // SAFETY: every out pointer refers to a live local; the packet is returned at
        // once without reading `data`.
        unsafe {
            self.capture.GetBuffer(
                &mut data,
                &mut packet_frames,
                &mut flags,
                Some(&mut device_position),
                Some(&mut qpc_position),
            )?;
            self.capture.ReleaseBuffer(packet_frames)?;
        }
        Ok(Some(CapturePacket {
            frames: packet_frames,
            flags,
            device_position,
            qpc_position,
        }))
    }

    /// Copy one packet into caller-owned storage and release the WASAPI
    /// buffer before returning. `bytes_per_frame` must describe the endpoint's
    /// mix format; the destination must be sized for the largest packet the
    /// caller permits. No allocation or borrowed device memory escapes.
    pub fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        use windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT;

        // A stride above the stream's own block size would copy past the end
        // of the borrowed WASAPI packet.
        if bytes_per_frame == 0 || bytes_per_frame > self.stream_bytes_per_frame {
            return Err(AudioError::InvalidFrameSize);
        }
        // SAFETY: `self.capture` is the live capture service owned by `self`.
        let frames = unsafe { self.capture.GetNextPacketSize()? } as usize;
        if frames == 0 {
            return Ok(None);
        }
        let required = frames
            .checked_mul(bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        if destination.len() < required {
            return Err(AudioError::BufferTooSmall {
                required,
                available: destination.len(),
            });
        }
        let mut data = std::ptr::null_mut();
        let mut packet_frames = frames as u32;
        let mut flags = 0;
        let mut device_position = 0;
        let mut qpc_position = 0;
        // SAFETY: the out pointers refer to live locals. The borrowed packet is
        // released on every path. The copy reads `packet_bytes` from `data`, which
        // holds `packet_frames` frames of the stream format: `bytes_per_frame` was
        // checked above to be at most that format's block size, and `packet_bytes`
        // was checked against `destination.len()`. Device memory cannot overlap the
        // caller's slice.
        unsafe {
            self.capture.GetBuffer(
                &mut data,
                &mut packet_frames,
                &mut flags,
                Some(&mut device_position),
                Some(&mut qpc_position),
            )?;
            let packet_bytes = match (packet_frames as usize).checked_mul(bytes_per_frame) {
                Some(bytes) => bytes,
                None => {
                    // GetBuffer has transferred ownership of the packet
                    // until ReleaseBuffer, including when post-acquisition
                    // validation fails.
                    if let Err(error) = self.capture.ReleaseBuffer(packet_frames) {
                        return Err(AudioError::from(error));
                    }
                    return Err(AudioError::InvalidFrameSize);
                }
            };
            if packet_bytes > destination.len() {
                if let Err(error) = self.capture.ReleaseBuffer(packet_frames) {
                    return Err(AudioError::from(error));
                }
                return Err(AudioError::BufferTooSmall {
                    required: packet_bytes,
                    available: destination.len(),
                });
            }
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                destination[..packet_bytes].fill(0);
            } else {
                std::ptr::copy_nonoverlapping(
                    data.cast::<u8>(),
                    destination.as_mut_ptr(),
                    packet_bytes,
                );
            }
            self.capture.ReleaseBuffer(packet_frames)?;
            Ok(Some((
                CapturePacket {
                    frames: packet_frames,
                    flags,
                    device_position,
                    qpc_position,
                },
                packet_bytes,
            )))
        }
    }

    /// Wait for available data. Event-driven clients wait on their callback
    /// handle; polling clients use bounded packet-size polling. Packet reads
    /// remain explicit and bounded; a timeout is reported as `false`.
    pub fn wait_for_data(&self, timeout_ms: u32) -> Result<bool, AudioError> {
        let Some(event) = &self.event else {
            let deadline = std::time::Instant::now()
                .checked_add(std::time::Duration::from_millis(u64::from(timeout_ms)))
                .unwrap_or_else(std::time::Instant::now);
            loop {
                // SAFETY: `self.capture` is the live capture service owned by `self`.
                if unsafe { self.capture.GetNextPacketSize()? } != 0 {
                    return Ok(true);
                }
                if std::time::Instant::now() >= deadline {
                    return Ok(false);
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        // SAFETY: `event.0` is the live event handle owned by `self`; the wait is
        // bounded by the caller's timeout.
        let result =
            unsafe { windows::Win32::System::Threading::WaitForSingleObject(event.0, timeout_ms) };
        if result == windows::Win32::Foundation::WAIT_OBJECT_0 {
            Ok(true)
        } else if result == windows::Win32::Foundation::WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(AudioError::Windows(windows::core::Error::from_thread()))
        }
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        // Reset is attempted after Stop regardless of Stop's result so a
        // partial device failure cannot leave the client's queued state
        // unreleased. The local flag is cleared before the COM call.
        let stop_result = if self.started {
            self.started = false;
            // SAFETY: `self.client` is the initialized client owned by `self`, used on
            // its COM-initialized thread.
            unsafe { self.client.Stop() }.map_err(AudioError::from)
        } else {
            Ok(())
        };
        // SAFETY: as above; Reset is valid on a stopped (or never started) client.
        let reset_result = unsafe { self.client.Reset() }.map_err(AudioError::from);
        stop_result.and(reset_result)
    }
}

impl Drop for SharedCapture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

impl AudioCaptureSource for SharedCapture {
    fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        SharedCapture::next_packet_into(self, destination, bytes_per_frame)
    }

    fn has_queued_packet(&self) -> bool {
        // SAFETY: `self.capture` is the live capture service owned by `self`;
        // GetNextPacketSize only reads the stream's queue state.
        unsafe { self.capture.GetNextPacketSize() }.is_ok_and(|frames| frames != 0)
    }
}

impl SharedRender {
    pub fn endpoint_id(&self) -> &str {
        &self.endpoint_id
    }

    /// Stop, release, refresh, and reopen the exact render binding with a
    /// bounded retry policy for transient device/service failures. The old
    /// client is released before any retry, and no substitute endpoint is
    /// ever selected.
    pub fn replace_with_refreshed_bound_with_retry(
        mut self,
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Self, AudioError> {
        let stop_result = self.stop();
        drop(self);
        stop_result?;
        Self::open_refreshed_bound_with_retry(
            monitor,
            expected,
            buffer_duration_100ns,
            max_attempts,
            retry_delay_ms,
        )
    }

    /// Refresh and reopen the exact render binding with a bounded retry
    /// policy for transient device/service failures. This helper is intended
    /// for the control/recovery thread; it never sleeps on an audio callback
    /// and never selects a substitute endpoint.
    pub fn open_refreshed_bound_with_retry(
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Self, AudioError> {
        retry_transient_audio_operation(max_attempts, retry_delay_ms, || {
            Self::open_refreshed_bound(monitor, expected, buffer_duration_100ns)
        })
    }

    /// Stop and release this render client, refresh endpoint metadata, and
    /// open the same verified binding as a new client. The old client is
    /// always dropped before activation; endpoint changes fail closed.
    pub fn replace_with_refreshed_bound(
        mut self,
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        let stop_result = self.stop();
        drop(self);
        stop_result?;
        Self::open_refreshed_bound(monitor, expected, buffer_duration_100ns)
    }

    /// Refresh endpoint metadata and then open only the exact persisted render
    /// binding. This is the preferred recovery entry point; a topology race
    /// after validation remains visible through the underlying WASAPI error.
    pub fn open_refreshed_bound(
        monitor: &mut EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        monitor.refresh_changes()?;
        Self::open_bound(monitor, expected, buffer_duration_100ns)
    }

    /// Open an endpoint only when the monitor still reports the exact
    /// persisted ID, direction, and mix format. A stale binding fails before
    /// COM activation; endpoint changes after validation remain visible as
    /// the underlying WASAPI error.
    pub fn open_bound(
        monitor: &EndpointMonitor,
        expected: &EndpointInfo,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        let endpoint_id = bound_endpoint_id(monitor, expected, EndpointDirection::Render)?;
        Self::open(&endpoint_id, buffer_duration_100ns)
    }

    /// Open an exact active render endpoint using its opaque endpoint ID.
    /// The stream is initialized but remains stopped until `start` is called.
    /// The duration argument is retained for API compatibility; event-driven
    /// shared-mode WASAPI requires `Initialize` to receive zero here.
    pub fn open(endpoint_id: &str, _buffer_duration_100ns: i64) -> Result<Self, AudioError> {
        Self::open_internal(endpoint_id, 0, None)
    }

    /// Open with a device buffer of at least `buffer_duration_100ns`. In
    /// shared mode the buffer is capacity, not latency: latency is how much
    /// the caller keeps queued. A pump that writes only processed audio (plus
    /// its bounded jitter cushion) gains headroom for capture bursts and late
    /// blocks without adding delay. `open` keeps the minimal buffer.
    pub fn open_with_headroom(
        endpoint_id: &str,
        buffer_duration_100ns: i64,
    ) -> Result<Self, AudioError> {
        Self::open_internal(endpoint_id, buffer_duration_100ns.clamp(0, 2_000_000), None)
    }

    /// Like [`Self::open_with_headroom`], but accepting `sample_rate_hz`
    /// frames whatever the endpoint's mix rate: the Windows audio engine
    /// resamples (`AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`). Channel layout and
    /// sample format stay the endpoint's own.
    pub fn open_with_headroom_at_rate(
        endpoint_id: &str,
        buffer_duration_100ns: i64,
        sample_rate_hz: u32,
    ) -> Result<Self, AudioError> {
        Self::open_internal(
            endpoint_id,
            buffer_duration_100ns.clamp(0, 2_000_000),
            Some(sample_rate_hz),
        )
    }

    fn open_internal(
        endpoint_id: &str,
        buffer_duration_100ns: i64,
        sample_rate_hz: Option<u32>,
    ) -> Result<Self, AudioError> {
        use windows::Win32::Media::Audio::{
            eRender, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_NOPERSIST,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE,
        };
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

        let com = ComApartment::initialize()?;
        // SAFETY: COM is initialized on this thread by `com`, which outlives every
        // interface created below because it is stored last in `Self` (or dropped
        // last on an error path). The call writes a new owned interface reference.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        // SAFETY: `enumerator` is a live interface on this COM-initialized thread.
        let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
        // SAFETY: `devices` is the live collection returned above.
        let count = unsafe { devices.GetCount()? };
        let mut selected = None;
        for index in 0..count {
            // SAFETY: `index` is below the collection's own count.
            let device = unsafe { devices.Item(index)? };
            // SAFETY: `device` is a live endpoint; `GetId` returns an owned
            // CoTaskMem PWSTR, which `take_endpoint_id` copies and frees.
            let id = unsafe { take_endpoint_id(device.GetId()?)? };
            if id == endpoint_id {
                selected = Some(device);
                break;
            }
        }
        let device = selected.ok_or_else(|| {
            AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80070490u32 as i32),
                "render endpoint not found",
            ))
        })?;
        // SAFETY: `device` is a live endpoint on this COM-initialized thread; no
        // activation parameters are passed.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
        // SAFETY: no security attributes or name are passed; the handle is owned by
        // `EventHandle`.
        let event = EventHandle(unsafe {
            windows::Win32::System::Threading::CreateEventW(None, false, false, None)?
        });
        // Create the event before requesting the COM-allocated format so an
        // event-creation failure cannot leak the format buffer.
        // SAFETY: the client is activated; on success the returned WAVEFORMATEX is a
        // CoTaskMem allocation owned here and freed once below.
        let format = unsafe { client.GetMixFormat()? };
        // SAFETY: `format` is the non-null COM allocation GetMixFormat just
        // returned; it is exclusively ours until the CoTaskMemFree below.
        let resampled = unsafe { request_sample_rate(format, sample_rate_hz) };
        // SAFETY: `format` is the same live, non-null mix-format allocation;
        // reading one field does not retain it. The stream is initialized with
        // this format, so its block size bounds every packet copy.
        let stream_bytes_per_frame = usize::from(unsafe { (*format).nBlockAlign });
        // SAFETY: `format` is the same live mix-format allocation, which
        // GetMixFormat sizes for its own tag (extensible when tagged so).
        let stream_float32 = unsafe { mix_format_is_float32(format) };
        // SAFETY: `format` is the live mix-format allocation (possibly with its rate
        // changed in place) and is freed only after this call; no session GUID is
        // passed.
        let initialized = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_NOPERSIST
                    | if resampled {
                        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                    } else {
                        0
                    },
                buffer_duration_100ns,
                0,
                format,
                None,
            )
        };
        // SAFETY: `format` came from GetMixFormat, is not used after this point, and
        // is freed exactly once here.
        unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(format.cast())) };
        initialized.map_err(|error| AudioError::WindowsOperation {
            operation: "IAudioClient::Initialize(render)",
            error,
        })?;
        // SAFETY: the event handle is owned by `event`, which is stored in `Self`
        // alongside the client and so outlives every signal.
        unsafe { client.SetEventHandle(event.0)? };
        // SAFETY: the client was initialized above; the call only returns a count.
        let buffer_size = unsafe { client.GetBufferSize()? };
        // SAFETY: the client was initialized above; the call returns a new owned
        // interface reference.
        let render: IAudioRenderClient = unsafe { client.GetService()? };
        Ok(Self {
            client,
            render,
            endpoint_id: endpoint_id.to_owned(),
            buffer_size,
            stream_bytes_per_frame,
            stream_float32,
            started: false,
            event,
            _com: com,
        })
    }

    /// Device buffer capacity in frames, as granted by `Initialize`.
    pub fn buffer_frames(&self) -> u32 {
        self.buffer_size
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        // SAFETY: `self.client` is the initialized client owned by `self`, used on
        // its COM-initialized thread.
        unsafe { self.client.Start()? };
        self.started = true;
        Ok(())
    }

    /// Submit all currently available frames as silence and return that count.
    pub fn submit_silence(&self) -> Result<u32, AudioError> {
        // SAFETY: `self.client` is the initialized client owned by `self`.
        let padding = unsafe { self.client.GetCurrentPadding()? };
        let available = self.buffer_size.saturating_sub(padding);
        if available == 0 {
            return Ok(0);
        }
        // SAFETY: `available` frames fit in the device buffer (capacity minus
        // padding). The borrowed buffer is not touched and is released at once with
        // the SILENT flag, so no uninitialized memory is ever played.
        unsafe {
            let _data = self.render.GetBuffer(available)?;
            self.render.ReleaseBuffer(
                available,
                windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
            )?;
        }
        Ok(available)
    }

    /// Copy caller-owned interleaved bytes into the currently available
    /// render frames and release the WASAPI buffer. `bytes_per_frame` is the
    /// source stride: either the stream's own frame size (copied as is), or,
    /// for a float32 stream, a narrower float32 frame that is widened with
    /// silent extra channels, so a stereo route plays on the front left/right
    /// of a multichannel device (A4). Partial frames are rejected. This method
    /// never allocates and never submits more than the available device
    /// capacity.
    pub fn submit_bytes(&self, source: &[u8], bytes_per_frame: usize) -> Result<u32, AudioError> {
        let exact = bytes_per_frame == self.stream_bytes_per_frame;
        // A stride above the stream's own block size would write past the
        // end of the borrowed WASAPI buffer; a narrower one is only meaningful
        // as whole float32 samples into a float32 stream.
        let widens = self.stream_float32
            && bytes_per_frame % 4 == 0
            && bytes_per_frame < self.stream_bytes_per_frame;
        if bytes_per_frame == 0 || source.len() % bytes_per_frame != 0 || !(exact || widens) {
            return Err(AudioError::InvalidFrameSize);
        }
        // SAFETY: `self.client` is the initialized client owned by `self`.
        let padding = unsafe { self.client.GetCurrentPadding()? };
        let available = self.buffer_size.saturating_sub(padding);
        let source_frames = u32::try_from(source.len() / bytes_per_frame)
            .map_err(|_| AudioError::InvalidFrameSize)?;
        let frames = available.min(source_frames);
        if frames == 0 {
            return Ok(0);
        }
        let bytes = frames as usize * bytes_per_frame;
        // SAFETY: GetBuffer lends `frames` frames of the stream format, that is
        // `frames * stream_bytes_per_frame` writable bytes, where `frames` is at
        // most the free capacity. `source` holds at least `bytes` bytes. An exact
        // copy writes `bytes` (equal stride); a widening write is bounded by the
        // device slice built from that same length and checked again by
        // `widen_float32_frames`. WASAPI memory cannot overlap `source`, the slice
        // is dropped before ReleaseBuffer, and the buffer is released on every
        // path after GetBuffer succeeds (silent if widening refused, which the
        // checks above already exclude).
        unsafe {
            let data = self.render.GetBuffer(frames)?;
            if exact {
                std::ptr::copy_nonoverlapping(source.as_ptr(), data.cast::<u8>(), bytes);
            } else {
                let device = std::slice::from_raw_parts_mut(
                    data.cast::<u8>(),
                    frames as usize * self.stream_bytes_per_frame,
                );
                if let Err(error) = widen_float32_frames(
                    &source[..bytes],
                    bytes_per_frame,
                    device,
                    self.stream_bytes_per_frame,
                ) {
                    self.render.ReleaseBuffer(
                        frames,
                        windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
                    )?;
                    return Err(error);
                }
            }
            self.render.ReleaseBuffer(frames, 0)?;
        }
        Ok(frames)
    }

    pub fn wait_for_data(&self, timeout_ms: u32) -> Result<bool, AudioError> {
        // SAFETY: `self.event.0` is the live event handle owned by `self`; the wait
        // is bounded by the caller's timeout.
        let result = unsafe {
            windows::Win32::System::Threading::WaitForSingleObject(self.event.0, timeout_ms)
        };
        if result == windows::Win32::Foundation::WAIT_OBJECT_0 {
            Ok(true)
        } else if result == windows::Win32::Foundation::WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(AudioError::Windows(windows::core::Error::from_thread()))
        }
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        // Preserve best-effort reset semantics during teardown and avoid
        // retaining a stale started flag after any Stop failure.
        let stop_result = if self.started {
            self.started = false;
            // SAFETY: `self.client` is the initialized client owned by `self`, used on
            // its COM-initialized thread.
            unsafe { self.client.Stop() }.map_err(AudioError::from)
        } else {
            Ok(())
        };
        // SAFETY: as above; Reset is valid on a stopped (or never started) client.
        let reset_result = unsafe { self.client.Reset() }.map_err(AudioError::from);
        stop_result.and(reset_result)
    }
}

impl Drop for SharedRender {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Minimal output seam used by the bounded scheduler. The production
/// implementation is `SharedRender`; tests and a future driver harness may
/// provide a disposable sink without changing the scheduler's ownership or
/// realtime rules.
trait RenderSink {
    fn submit_bytes(&self, source: &[u8], bytes_per_frame: usize) -> Result<u32, AudioError>;

    /// Frames already queued in the device buffer, waiting to be played.
    fn queued_frames(&self) -> Option<u32> {
        None
    }

    /// The monotonic clock in 100 ns units. Tests supply a simulated clock.
    fn clock_100ns(&self) -> Option<u64> {
        qpc_now_100ns()
    }
}

impl RenderSink for SharedRender {
    fn submit_bytes(&self, source: &[u8], bytes_per_frame: usize) -> Result<u32, AudioError> {
        SharedRender::submit_bytes(self, source, bytes_per_frame)
    }

    fn queued_frames(&self) -> Option<u32> {
        // SAFETY: the audio client is owned by this render sink and remains
        // initialized for its lifetime; GetCurrentPadding only reads state.
        unsafe { self.client.GetCurrentPadding() }.ok()
    }
}

/// A smoothed delay observed on the control/pump thread (never the audio
/// processing path): the first observation, then an exponential average.
#[derive(Clone, Copy, Debug, Default)]
pub struct DelayEstimate {
    average: f64,
    observations: u64,
}

impl DelayEstimate {
    fn observe(&mut self, value: f64) {
        self.observations = self.observations.saturating_add(1);
        if self.observations == 1 {
            self.average = value;
        } else {
            self.average += (value - self.average) / 32.0;
        }
    }

    /// The smoothed value, or `None` before the first observation.
    pub fn average(&self) -> Option<f64> {
        (self.observations > 0).then_some(self.average)
    }
}

/// The performance counter in the 100 ns units WASAPI uses for capture
/// packet timestamps.
fn qpc_now_100ns() -> Option<u64> {
    let mut counter = 0_i64;
    let mut frequency = 0_i64;
    // SAFETY: both pointers refer to live stack integers; the calls only
    // write one i64 each and have no other preconditions.
    unsafe {
        windows::Win32::System::Performance::QueryPerformanceCounter(&mut counter).ok()?;
        windows::Win32::System::Performance::QueryPerformanceFrequency(&mut frequency).ok()?;
    }
    if counter < 0 || frequency <= 0 {
        return None;
    }
    u64::try_from(u128::from(counter as u64) * 10_000_000 / u128::from(frequency as u64)).ok()
}

/// Silence queued ahead of the next block whenever the device buffer is
/// found empty (startup or an underrun). Shared-mode capture delivers 10 ms
/// packets with scheduling jitter, and plugin workers occasionally return
/// blocks late. Without a margin, each such event empties the device buffer
/// and is heard as a click. The margin persists, so it is steady latency.
pub const RENDER_JITTER_CUSHION_FRAMES: usize = 480;
/// Each underrun after startup deepens the cushion by this much (5 ms), up
/// to [`MAX_RENDER_JITTER_CUSHION_FRAMES`]. A quiet system keeps the small
/// default; a jittery one settles after one or two gaps instead of clicking
/// again at the same depth.
pub const RENDER_JITTER_CUSHION_STEP_FRAMES: usize = 240;
pub const MAX_RENDER_JITTER_CUSHION_FRAMES: usize = 1_920;
/// A block that would join a queue this far (20 ms) above its highest
/// ordinary depth is discarded instead. Only a backlog delivered after a
/// stall reaches it; keeping that backlog would be heard as lasting delay.
/// Two packets arriving in one late pass stay below it.
pub const OUTPUT_LATENCY_TRIM_EXCESS_FRAMES: u64 = 960;
/// An underrun after this long (50 ms, 100 ns units) without a block is a
/// stalled source, which no cushion covers, so the cushion is not deepened.
pub const OUTPUT_STALL_100NS: u64 = 500_000;
/// Length of one queue-depth window of an output (250 ms, 100 ns units).
const OUTPUT_DEPTH_WINDOW_100NS: u64 = 2_500_000;
/// Blocks over which an output corrects a depth error (about two seconds).
const OUTPUT_SLIP_TIME_CONSTANT_BLOCKS: f64 = 750.0;
/// Depth windows (about five minutes) without an underrun after which a
/// deepened cushion gives back one step it did not use.
const OUTPUT_CUSHION_DECAY_WINDOWS: u32 = 1_200;

/// Control/worker-thread pump that drains one prebuilt engine output ring
/// into one render sink. The ring and all byte storage are created before the
/// pump is started; draining never waits or allocates. A partially accepted
/// render block remains in the bounded carry buffer for the next wake.
///
/// The pump holds the queue ahead of the device at its cushion. The path
/// that fills the ring and the device that empties it run on different
/// clocks, so without correction the queue fills to capacity (lasting delay,
/// then dropped blocks) or drains (underruns). The pump watches the lowest
/// depth of each window and plays single blocks one frame shorter or longer
/// until the depth is back at the cushion (see [`drift`]).
struct RingOutputPump<S: RenderSink> {
    sink: S,
    ring: Arc<audiorouter_engine::AudioBlockRing>,
    generation: u64,
    channels: usize,
    bytes_per_frame: usize,
    /// Cushion silence (when armed) followed by one encoded block.
    pending: Vec<u8>,
    pending_bytes: usize,
    cushion_bytes: usize,
    /// A block has reached the device at least once since start.
    started: bool,
    /// Device buffer found empty after startup (each one a heard gap).
    underruns: u64,
    /// Mean queue depth ahead of the device per window of time.
    depth: drift::MeanDepth,
    slips: drift::SlipController,
    /// Last frame of the previous block, for interpolating a slipped block.
    previous_frame: [f32; audiorouter_engine::MAX_CHANNELS],
    /// Frames removed or added to hold the cushion, since start.
    slipped_frames: u64,
    /// Blocks discarded above the trim depth, since start.
    latency_trims: u64,
    /// When the last block was taken from the ring.
    last_block_100ns: Option<u64>,
    /// Lowest window depth and window count since the cushion last changed.
    quiet_lowest: u64,
    quiet_windows: u32,
    /// How far the queue dips below its mean within a period.
    swing: drift::QueueSwing,
}

impl<S: RenderSink> RingOutputPump<S> {
    fn new(
        sink: S,
        ring: Arc<audiorouter_engine::AudioBlockRing>,
        generation: u64,
        channels: usize,
        quantum_frames: usize,
    ) -> Result<Self, AudioError> {
        if generation == 0
            || !(1..=audiorouter_engine::MAX_CHANNELS).contains(&channels)
            || quantum_frames == 0
        {
            return Err(AudioError::InvalidFrameSize);
        }
        let bytes_per_frame = channels
            .checked_mul(std::mem::size_of::<f32>())
            .ok_or(AudioError::InvalidFrameSize)?;
        let cushion_bytes = RENDER_JITTER_CUSHION_FRAMES
            .checked_mul(bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        let max_cushion_bytes = MAX_RENDER_JITTER_CUSHION_FRAMES
            .checked_mul(bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        // One frame more than a quantum: a lengthened block.
        let pending_bytes = quantum_frames
            .checked_add(1)
            .and_then(|frames| frames.checked_mul(bytes_per_frame))
            .and_then(|bytes| bytes.checked_add(max_cushion_bytes))
            .ok_or(AudioError::InvalidFrameSize)?;
        Ok(Self {
            sink,
            ring,
            generation,
            channels,
            bytes_per_frame,
            pending: vec![0; pending_bytes],
            pending_bytes: 0,
            cushion_bytes,
            started: false,
            underruns: 0,
            depth: drift::MeanDepth::new(OUTPUT_DEPTH_WINDOW_100NS),
            slips: drift::SlipController::new(OUTPUT_SLIP_TIME_CONSTANT_BLOCKS, true),
            previous_frame: [0.0; audiorouter_engine::MAX_CHANNELS],
            slipped_frames: 0,
            latency_trims: 0,
            last_block_100ns: None,
            quiet_lowest: u64::MAX,
            quiet_windows: 0,
            swing: drift::QueueSwing::default(),
        })
    }

    fn is_drained(&self) -> bool {
        self.pending_bytes == 0
    }

    /// Forget the stream's state when it stops: the next start primes the
    /// default cushion again. Counters keep their totals.
    fn reset_stream(&mut self) {
        self.pending_bytes = 0;
        self.started = false;
        self.cushion_bytes = RENDER_JITTER_CUSHION_FRAMES * self.bytes_per_frame;
        self.previous_frame = [0.0; audiorouter_engine::MAX_CHANNELS];
        self.last_block_100ns = None;
        self.swing = drift::QueueSwing::default();
        self.restart_depth_tracking();
    }

    /// Start measuring the queue afresh after its target or contents jumped.
    fn restart_depth_tracking(&mut self) {
        self.depth.reset();
        self.slips.reset();
        self.quiet_lowest = u64::MAX;
        self.quiet_windows = 0;
    }

    /// The depth this pump holds ahead of the device, in frames.
    fn target_frames(&self) -> u64 {
        (self.cushion_bytes / self.bytes_per_frame.max(1)) as u64
    }

    /// One finished depth window: steer the slips toward the cushion plus
    /// one device period (the mean of a queue whose low points sit at the
    /// cushion), and give back a cushion step that five quiet minutes never
    /// used.
    fn observe_window(&mut self, window: drift::DepthWindow) {
        self.swing.observe(window);
        self.slips
            .update(window.mean.round() as u64, self.target_mean_frames());
        self.quiet_lowest = self.quiet_lowest.min(window.lowest);
        self.quiet_windows = self.quiet_windows.saturating_add(1);
        if self.quiet_windows < OUTPUT_CUSHION_DECAY_WINDOWS {
            return;
        }
        let step = RENDER_JITTER_CUSHION_STEP_FRAMES;
        let cushion = self.cushion_bytes / self.bytes_per_frame.max(1);
        // The queue would have stayed half a default cushion above empty
        // with one step less.
        let spare = self.quiet_lowest >= (step + RENDER_JITTER_CUSHION_FRAMES / 2) as u64;
        self.quiet_lowest = u64::MAX;
        self.quiet_windows = 0;
        if spare && cushion >= RENDER_JITTER_CUSHION_FRAMES + step {
            self.cushion_bytes = (cushion - step) * self.bytes_per_frame;
        }
    }

    /// The mean depth that keeps the queue's low points at the cushion: the
    /// cushion plus how far the queue dips below its mean within a period
    /// (one 10 ms device period, or more for a device or source that moves
    /// audio in larger steps).
    fn target_mean_frames(&self) -> u64 {
        self.target_frames() + self.swing.frames()
    }

    /// Frames waiting between this pump and the speaker: queued blocks,
    /// the partly submitted block, and the device buffer.
    fn queued_frames(&self) -> u64 {
        let ring = self.ring.ready().saturating_mul(self.ring.frames()) as u64;
        let pending = (self.pending_bytes / self.bytes_per_frame.max(1)) as u64;
        ring + pending + u64::from(self.sink.queued_frames().unwrap_or(0))
    }

    fn drain_pending(&mut self, result: &mut WasapiSchedulerPump) -> Result<(), AudioError> {
        while self.pending_bytes != 0 {
            let submitted = self
                .sink
                .submit_bytes(&self.pending[..self.pending_bytes], self.bytes_per_frame)?;
            if submitted == 0 {
                result.render_backpressure_events =
                    result.render_backpressure_events.saturating_add(1);
                return Ok(());
            }
            let submitted_bytes = usize::try_from(submitted)
                .ok()
                .and_then(|frames| frames.checked_mul(self.bytes_per_frame))
                .ok_or(AudioError::InvalidFrameSize)?;
            if submitted_bytes > self.pending_bytes {
                return Err(AudioError::InvalidFrameSize);
            }
            self.pending
                .copy_within(submitted_bytes..self.pending_bytes, 0);
            self.pending_bytes -= submitted_bytes;
            result.rendered_frames = result.rendered_frames.saturating_add(submitted);
        }
        Ok(())
    }

    fn pump_one(&mut self) -> Result<WasapiSchedulerPump, AudioError> {
        let mut result = WasapiSchedulerPump::default();
        self.drain_pending(&mut result)?;
        // Measure the queue on every call, with or without a block to move:
        // the depth is averaged over time, not over blocks.
        let device_frames = self.sink.queued_frames();
        let now = self.sink.clock_100ns();
        let depth = device_frames.map(|device_frames| {
            u64::from(device_frames)
                + self.ring.ready().saturating_mul(self.ring.frames()) as u64
                + (self.pending_bytes / self.bytes_per_frame.max(1)) as u64
        });
        if self.started {
            if let Some(window) = now
                .zip(depth)
                .and_then(|(now, depth)| self.depth.observe(now, depth))
            {
                self.observe_window(window);
            }
        }
        if !self.is_drained() {
            return Ok(result);
        }
        let Some(block) = self.ring.try_receive_generation(self.generation) else {
            return Ok(result);
        };
        result.packets = 1;
        if block.channels() != self.channels {
            let _ = self.ring.try_recycle(block);
            return Err(AudioError::InvalidFrameSize);
        }
        let frames = block.frames();
        let mut slip = drift::SlipDirection::None;
        // An empty device buffer means startup or a gap that was just heard.
        // Queue the cushion ahead of this block so ordinary jitter does not
        // empty the device again. Sinks without padding never arm it.
        let cushion = match device_frames {
            Some(0) => {
                if self.started {
                    self.underruns = self.underruns.saturating_add(1);
                    let stalled = now
                        .zip(self.last_block_100ns)
                        .is_some_and(|(now, last)| now.saturating_sub(last) > OUTPUT_STALL_100NS);
                    if !stalled {
                        self.cushion_bytes = (self.cushion_bytes
                            + RENDER_JITTER_CUSHION_STEP_FRAMES * self.bytes_per_frame)
                            .min(MAX_RENDER_JITTER_CUSHION_FRAMES * self.bytes_per_frame);
                    }
                    self.restart_depth_tracking();
                }
                self.cushion_bytes
            }
            Some(_) => {
                // The queue peaks one swing above its mean in ordinary use.
                let highest_ordinary = self.target_mean_frames() + self.swing.frames();
                if depth.is_some_and(|depth| {
                    depth > highest_ordinary + OUTPUT_LATENCY_TRIM_EXCESS_FRAMES
                }) {
                    // A backlog arrived behind an already deep queue: keep
                    // the queue and discard this block.
                    self.latency_trims = self.latency_trims.saturating_add(1);
                    self.last_block_100ns = now;
                    self.ring
                        .try_recycle(block)
                        .map_err(|_| AudioError::InvalidFrameSize)?;
                    self.restart_depth_tracking();
                    return Ok(result);
                }
                if frames >= 2 {
                    slip = self.slips.next_block();
                }
                0
            }
            None => 0,
        };
        self.started = true;
        self.last_block_100ns = now;
        let frames_out = match slip {
            drift::SlipDirection::None => frames,
            drift::SlipDirection::Shorten => frames - 1,
            drift::SlipDirection::Lengthen => frames + 1,
        };
        let bytes = frames_out
            .checked_mul(self.bytes_per_frame)
            .ok_or(AudioError::InvalidFrameSize)?;
        if cushion + bytes > self.pending.len() {
            let _ = self.ring.try_recycle(block);
            return Err(AudioError::BufferTooSmall {
                required: cushion + bytes,
                available: self.pending.len(),
            });
        }
        self.pending[..cushion].fill(0);
        let encode_result = if slip == drift::SlipDirection::None {
            encode_interleaved_float32(&block, &mut self.pending[cushion..cushion + bytes])
        } else {
            self.slipped_frames = self.slipped_frames.saturating_add(1);
            let destination = &mut self.pending[cushion..cushion + bytes];
            let stride = self.bytes_per_frame;
            for channel in 0..self.channels {
                let Some(samples) = block.channel(channel) else {
                    continue;
                };
                drift::slip_frames(
                    frames,
                    frames_out,
                    self.previous_frame[channel],
                    |frame| samples[frame],
                    |frame, value| {
                        let start = frame * stride + channel * 4;
                        destination[start..start + 4].copy_from_slice(&value.to_ne_bytes());
                    },
                );
            }
            Ok(())
        };
        for channel in 0..self.channels {
            if let Some(&last) = block.channel(channel).and_then(<[f32]>::last) {
                self.previous_frame[channel] = last;
            }
        }
        self.pending_bytes = cushion + bytes;
        self.ring
            .try_recycle(block)
            .map_err(|_| AudioError::InvalidFrameSize)?;
        if let Err(error) = encode_result {
            self.pending_bytes = 0;
            return Err(error);
        }
        // The block only moved within the queue; a slip or a cushion
        // changed how much the queue holds.
        if let Some(depth) = depth {
            self.depth.hold(
                (depth + (cushion / self.bytes_per_frame.max(1)) as u64 + frames_out as u64)
                    .saturating_sub(frames as u64),
            );
        }
        self.drain_pending(&mut result)?;
        Ok(result)
    }

    fn pump_available(&mut self, max_blocks: u32) -> Result<WasapiSchedulerPump, AudioError> {
        let mut result = WasapiSchedulerPump::default();
        for _ in 0..max_blocks {
            let one = self.pump_one()?;
            let made_progress =
                one.packets != 0 || one.rendered_frames != 0 || one.render_backpressure_events != 0;
            result.accumulate(one);
            if !made_progress || !self.is_drained() {
                break;
            }
        }
        Ok(result)
    }
}

#[cfg(windows)]
#[derive(Debug)]
pub enum WasapiOutputFanoutError {
    Capacity,
    InvalidGeneration,
    Mixer(audiorouter_engine::MixerFanoutError),
    Audio(AudioError),
}

#[cfg(windows)]
/// Owns several exact physical render workers fed by independent bounded
/// taps from one already-published graph. Construction is stopped-by-default;
/// start/stop are transactional control operations and `pump_available` is a
/// bounded worker-thread drain. One slow render endpoint only accumulates its
/// own carry/backpressure; it cannot block sibling output workers or the
/// realtime graph callback.
pub struct WasapiOutputFanout {
    workers: Vec<RingOutputPump<SharedRender>>,
    /// Network Send branches' senders; dropped (socket closed, thread
    /// joined) with the fan-out.
    network_senders: Vec<(usize, crate::NetworkSender)>,
    output_rings: Vec<Arc<audiorouter_engine::AudioBlockRing>>,
    branch_tap_sets: Vec<audiorouter_engine::AudioTapSet>,
    taps: audiorouter_engine::AudioTapSet,
    /// Frames queued ahead of each physical output when it was last fed.
    output_delays: Vec<DelayEstimate>,
    generation: u64,
    quantum_frames: usize,
    timeline_frame: u64,
    running: bool,
}

#[cfg(windows)]
impl WasapiOutputFanout {
    /// Construct a stopped fan-out that owns only virtual/recording/tool
    /// branches. It has no physical render workers; callers append the
    /// prebuilt branch tap sets before activation.
    pub fn new_tap_only(
        generation: u64,
        channels: usize,
        quantum_frames: usize,
    ) -> Result<Self, WasapiOutputFanoutError> {
        if generation == 0
            || !(1..=audiorouter_engine::MAX_CHANNELS).contains(&channels)
            || quantum_frames == 0
        {
            return Err(WasapiOutputFanoutError::Capacity);
        }
        Ok(Self {
            workers: Vec::new(),
            network_senders: Vec::new(),
            output_rings: Vec::new(),
            branch_tap_sets: Vec::new(),
            taps: audiorouter_engine::AudioTapSet::new(),
            output_delays: Vec::new(),
            generation,
            quantum_frames,
            timeline_frame: 0,
            running: false,
        })
    }

    pub fn new(
        outputs: Vec<(SharedRender, Arc<audiorouter_engine::AudioBlockRing>)>,
        generation: u64,
        channels: usize,
        quantum_frames: usize,
    ) -> Result<Self, WasapiOutputFanoutError> {
        if generation == 0 {
            return Err(WasapiOutputFanoutError::InvalidGeneration);
        }
        if outputs.is_empty() || outputs.len() > audiorouter_engine::MAX_AUDIO_TAPS {
            return Err(WasapiOutputFanoutError::Capacity);
        }
        let mut workers = Vec::with_capacity(outputs.len());
        let mut output_rings = Vec::with_capacity(outputs.len());
        let mut branch_tap_sets = Vec::with_capacity(outputs.len());
        let mut taps = audiorouter_engine::AudioTapSet::new();
        for (render, ring) in outputs {
            let tap_ring = Arc::clone(&ring);
            let worker = RingOutputPump::new(render, ring, generation, channels, quantum_frames)
                .map_err(WasapiOutputFanoutError::Audio)?;
            output_rings.push(tap_ring.clone());
            // `taps` feeds the ring when an endpoint scheduler graph drives
            // this fan-out. The branch tap sets serve `process_fanout_once`,
            // which already writes each quantum into this ring directly; a
            // ring tap there enqueued every quantum twice (repeated and then
            // skipped blocks: audible crackling). Branch sets hold only
            // observers attached later.
            taps.add(audiorouter_engine::AudioBlockRingTap::new(tap_ring))
                .map_err(|_| WasapiOutputFanoutError::Capacity)?;
            branch_tap_sets.push(audiorouter_engine::AudioTapSet::new());
            workers.push(worker);
        }
        Ok(Self {
            workers,
            network_senders: Vec::new(),
            output_rings,
            output_delays: vec![DelayEstimate::default(); branch_tap_sets.len()],
            branch_tap_sets,
            taps,
            generation,
            quantum_frames,
            timeline_frame: 0,
            running: false,
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn output_count(&self) -> usize {
        self.workers.len()
    }

    /// Return whether a refreshed endpoint snapshot invalidates any exact
    /// physical render binding owned by this fan-out. Tap-only branches have
    /// no endpoint binding and therefore cannot be invalidated here.
    pub fn bindings_affected_by(&self, changes: &[EndpointChange]) -> bool {
        self.workers.iter().any(|worker| {
            changes
                .iter()
                .any(|change| endpoint_change_affects_id(change, worker.sink.endpoint_id()))
        })
    }

    pub fn tap_set(&self) -> &audiorouter_engine::AudioTapSet {
        &self.taps
    }

    /// Add prebuilt observers to the corresponding physical output branches.
    /// Membership is copied off the realtime path and remains branch-local.
    pub fn with_branch_tap_sets(
        mut self,
        tap_sets: Vec<audiorouter_engine::AudioTapSet>,
    ) -> Result<Self, WasapiOutputFanoutError> {
        self.attach_branch_tap_sets(&tap_sets)?;
        Ok(self)
    }

    /// Attach branch-local observers before startup without replacing the
    /// output owner. Membership is copied while the control thread owns the
    /// stopped fan-out.
    pub fn attach_branch_tap_sets(
        &mut self,
        tap_sets: &[audiorouter_engine::AudioTapSet],
    ) -> Result<(), WasapiOutputFanoutError> {
        if tap_sets.len() != self.branch_tap_sets.len() {
            return Err(WasapiOutputFanoutError::Capacity);
        }
        if self.running {
            return Err(WasapiOutputFanoutError::Capacity);
        }
        for (branch, tap_set) in self.branch_tap_sets.iter_mut().zip(tap_sets.iter()) {
            branch
                .append(tap_set)
                .map_err(|_| WasapiOutputFanoutError::Capacity)?;
            self.taps
                .append(tap_set)
                .map_err(|_| WasapiOutputFanoutError::Capacity)?;
        }
        Ok(())
    }

    /// Append a virtual/tool-only output branch. The branch receives a
    /// preallocated ring tap for downstream bridge consumers but has no
    /// physical render worker. Callers must append branches in the exact
    /// validated graph destination order before activation.
    pub fn append_tap_branch(
        &mut self,
        tap_set: audiorouter_engine::AudioTapSet,
        channels: usize,
        quantum_frames: usize,
    ) -> Result<Arc<audiorouter_engine::AudioBlockRing>, WasapiOutputFanoutError> {
        if self.running
            || self.output_rings.len() >= audiorouter_engine::MAX_AUDIO_TAPS
            || !(1..=audiorouter_engine::MAX_CHANNELS).contains(&channels)
            || quantum_frames == 0
        {
            return Err(WasapiOutputFanoutError::Capacity);
        }
        let ring = Arc::new(
            audiorouter_engine::AudioBlockRing::new(2, channels, quantum_frames)
                .map_err(|_| WasapiOutputFanoutError::Capacity)?,
        );
        // `process_fanout_once` writes this branch's ring directly and then
        // recycles it; the ring only carries the processed shape to the
        // branch observers. No ring tap: that would enqueue twice.
        let mut branch_taps = audiorouter_engine::AudioTapSet::new();
        branch_taps
            .append(&tap_set)
            .map_err(|_| WasapiOutputFanoutError::Capacity)?;
        self.taps
            .append(&tap_set)
            .map_err(|_| WasapiOutputFanoutError::Capacity)?;
        self.branch_tap_sets.push(branch_taps);
        self.output_rings.push(ring.clone());
        Ok(ring)
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        if self.running {
            return Ok(());
        }
        for started in 0..self.workers.len() {
            if let Err(error) = self.workers[started].sink.start() {
                for rollback in self.workers[..started].iter_mut().rev() {
                    let _ = rollback.sink.stop();
                }
                return Err(error);
            }
        }
        self.running = true;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.running = false;
        let mut first_error = None;
        for worker in &mut self.workers {
            if let Err(error) = worker.sink.stop() {
                first_error.get_or_insert(error);
            }
            worker.reset_stream();
            worker.ring.recycle_all();
        }
        for ring in &self.output_rings {
            ring.recycle_all();
        }
        self.output_delays.fill(DelayEstimate::default());
        self.timeline_frame = 0;
        first_error.map_or(Ok(()), Err)
    }

    pub fn pump_available(&mut self, max_blocks: u32) -> Result<WasapiSchedulerPump, AudioError> {
        if !self.running {
            return Err(AudioError::ProcessingStateUnavailable);
        }
        let mut result = WasapiSchedulerPump::default();
        for worker in &mut self.workers {
            result.accumulate(worker.pump_available(max_blocks)?);
        }
        Ok(result)
    }

    /// Process one already-decoded coherent multi-input quantum into this
    /// fanout's independent physical output rings, then give each render
    /// worker one bounded drain opportunity. The mixer owns graph validation;
    /// this adapter owns endpoint rings and render lifecycle. The fixed array
    /// of ring references avoids rebuilding a heap-backed destination list on
    /// the worker path.
    pub fn process_fanout_once(
        &mut self,
        mixer: &mut audiorouter_engine::RealtimeMixerFanout,
    ) -> Result<(usize, WasapiSchedulerPump), WasapiOutputFanoutError> {
        if !self.running {
            return Err(WasapiOutputFanoutError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        if mixer.generation().value() != self.generation {
            return Err(WasapiOutputFanoutError::InvalidGeneration);
        }
        if mixer.branch_count() != self.output_rings.len()
            || self.output_rings.len() > audiorouter_engine::MAX_AUDIO_TAPS
        {
            return Err(WasapiOutputFanoutError::Capacity);
        }
        if self.output_rings.is_empty() {
            mixer
                .process_once_to_rings_with_tap_sets(self.timeline_frame, &[], &[])
                .map_err(WasapiOutputFanoutError::Mixer)?;
            return Ok((0, WasapiSchedulerPump::default()));
        }
        let destinations: [&audiorouter_engine::AudioBlockRing;
            audiorouter_engine::MAX_AUDIO_TAPS] = std::array::from_fn(|index| {
            self.output_rings
                .get(index)
                .map(Arc::as_ref)
                .unwrap_or_else(|| self.output_rings[0].as_ref())
        });
        let branch_count = self.output_rings.len();
        let start_frame = self.timeline_frame;
        let tap_sets: [&audiorouter_engine::AudioTapSet; audiorouter_engine::MAX_AUDIO_TAPS] =
            std::array::from_fn(|index| {
                self.branch_tap_sets
                    .get(index)
                    .unwrap_or_else(|| &self.branch_tap_sets[0])
            });
        let delivered = mixer
            .process_once_to_rings_with_tap_sets(
                start_frame,
                &destinations[..branch_count],
                &tap_sets[..branch_count],
            )
            .map_err(WasapiOutputFanoutError::Mixer)?;
        if delivered != 0 {
            self.timeline_frame = self
                .timeline_frame
                .saturating_add(self.quantum_frames as u64);
        }
        // Tap-only branches have no render worker. Their observers were
        // notified during processing; free the ring so the next quantum can
        // be mapped instead of skipping the branch and its observers.
        for ring in &self.output_rings[self.workers.len()..] {
            ring.recycle_all();
        }
        let mut pump = WasapiSchedulerPump::default();
        for (worker, delay) in self.workers.iter_mut().zip(&mut self.output_delays) {
            let drained = worker
                .pump_available(1)
                .map_err(WasapiOutputFanoutError::Audio)?;
            if drained.packets != 0 || drained.rendered_frames != 0 {
                delay.observe(worker.queued_frames() as f64);
            }
            pump.accumulate(drained);
        }
        Ok((delivered, pump))
    }

    /// Keep the sender of the branch appended next alive for this fan-out's
    /// lifetime. Call immediately before `append_tap_branch`.
    pub fn keep_network_sender(&mut self, sender: crate::NetworkSender) {
        self.network_senders.push((self.output_rings.len(), sender));
    }

    /// The Network Send sender of output branch `branch`.
    pub fn network_sender(&self, branch: usize) -> Option<&crate::NetworkSender> {
        self.network_senders
            .iter()
            .find(|(index, _)| *index == branch)
            .map(|(_, sender)| sender)
    }

    /// Counters of the Network Send feeding output branch `branch`.
    pub fn network_send_stats(&self, branch: usize) -> Option<crate::NetworkSendStats> {
        self.network_senders
            .iter()
            .find(|(index, _)| *index == branch)
            .map(|(_, sender)| sender.stats())
    }

    /// Device-buffer underruns per physical output since start (each one an
    /// audible gap), in physical output order.
    pub fn output_underruns(&self) -> Vec<u64> {
        self.workers.iter().map(|worker| worker.underruns).collect()
    }

    /// Blocks dropped per physical output because its ring was full (the
    /// graph produced faster than the device played), since start.
    pub fn output_full_drops(&self) -> Vec<u64> {
        self.workers
            .iter()
            .map(|worker| worker.ring.full_drops())
            .collect()
    }

    /// Frames removed or added per physical output to hold its queue at the
    /// cushion against clock drift, since start. Each is one block played
    /// one frame short or long, not a gap.
    pub fn output_slipped_frames(&self) -> Vec<u64> {
        self.workers
            .iter()
            .map(|worker| worker.slipped_frames)
            .collect()
    }

    /// Blocks discarded per physical output because a backlog arrived
    /// behind an already deep queue (after a stall), since start.
    pub fn output_latency_trims(&self) -> Vec<u64> {
        self.workers
            .iter()
            .map(|worker| worker.latency_trims)
            .collect()
    }

    /// The queue depth each physical output currently holds (its cushion),
    /// in frames.
    pub fn output_target_frames(&self) -> Vec<u64> {
        self.workers
            .iter()
            .map(RingOutputPump::target_frames)
            .collect()
    }

    /// Smoothed frames queued ahead of each physical output (render ring,
    /// partial block and device buffer), in physical output order.
    pub fn output_queue_frames(&self) -> Vec<Option<f64>> {
        self.output_delays
            .iter()
            .map(DelayEstimate::average)
            .collect()
    }
}

#[cfg(windows)]
impl Drop for WasapiOutputFanout {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// A capture packet older than this at pickup (40 ms, 100 ns units) while a
/// newer packet is already queued is backlog from a stall, not jitter:
/// healthy inputs are picked up within about 20 ms.
pub const INPUT_BACKLOG_TRIM_AGE_100NS: u64 = 400_000;
/// Length of one backlog window of an input (250 ms, 100 ns units).
const INPUT_DEPTH_WINDOW_100NS: u64 = 2_500_000;
/// Packets over which an input corrects a backlog (about two seconds).
const INPUT_SLIP_TIME_CONSTANT_PACKETS: f64 = 200.0;
/// A shorter packet is never slipped.
const INPUT_SLIP_MIN_PACKET_FRAMES: usize = 64;
/// An input whose queue here fell below this (5 ms) within a window has no
/// backlog to remove.
const INPUT_BACKLOG_FLOOR_FRAMES: u64 = 240;
/// An input whose queue here never fell below this (30 ms) within a window
/// loses whole packets until it does.
const INPUT_BACKLOG_TRIM_FLOOR_FRAMES: u64 = 1_440;

#[derive(Debug)]
pub enum WasapiMultiInputFanoutError {
    Capacity,
    InputCount,
    Audio(AudioError),
    Mixer(audiorouter_engine::MixerFanoutError),
}

/// Bounded capture-side feeder for a multi-input mixer. Each source owns a
/// fixed packet accumulator and reusable planar block; packet conversion and
/// ring submission never allocate, wait, or access another endpoint. A full
/// source ring leaves its decoded quantum staged for a later pump instead of
/// overwriting an earlier quantum.
pub struct WasapiMultiInputFanout {
    mixer: audiorouter_engine::RealtimeMixerFanout,
    accumulators: Vec<Float32PacketAccumulator>,
    capture_bytes: Vec<Vec<u8>>,
    pending_packet_bytes: Vec<usize>,
    pending_packet_offsets: Vec<usize>,
    /// Age of captured audio when it is picked up, per source (100 ns).
    input_waits: Vec<DelayEstimate>,
    /// Packets Windows flagged as following lost capture data, per source.
    input_discontinuities: Vec<u64>,
    /// Stale packets skipped to drain a backlog, per source.
    input_trimmed_packets: Vec<u64>,
    /// A source is skipping stale packets until it reaches the newest one.
    input_catching_up: Vec<bool>,
    /// Mean frames of each source waiting here for the path, per window.
    input_depths: Vec<drift::MeanDepth>,
    /// Removes a source's backlog one frame per packet. A source is never
    /// slowed down, so the slowest source still sets the path's pace.
    input_slips: Vec<drift::SlipController>,
    /// Last frame of each source's previous packet, for a slipped packet.
    input_previous_frames: Vec<[f32; audiorouter_engine::MAX_CHANNELS]>,
    /// Second packet buffer per source; a slipped packet is written here.
    slip_bytes: Vec<Vec<u8>>,
    /// Frames removed per source to keep it current, since construction.
    input_slipped_frames: Vec<u64>,
    /// Lowest queue depth of each source in its last finished window.
    input_backlog_floors: Vec<u64>,
    input_last_packet_100ns: Vec<Option<u64>>,
    /// Longest time between two packets of a source since it was last read
    /// (100 ns). Atomic so a diagnostics read can clear it through `&self`.
    input_max_packet_gaps_100ns: Vec<std::sync::atomic::AtomicU64>,
    source_blocks: Vec<audiorouter_engine::AudioBlock>,
    channels: Vec<usize>,
    quantum_frames: usize,
}

impl WasapiMultiInputFanout {
    pub fn new(
        mixer: audiorouter_engine::RealtimeMixerFanout,
        source_channels: &[usize],
        quantum_frames: usize,
        max_packet_frames: usize,
    ) -> Result<Self, WasapiMultiInputFanoutError> {
        if source_channels.len() != mixer.input_count() || quantum_frames == 0 {
            return Err(WasapiMultiInputFanoutError::InputCount);
        }
        if max_packet_frames == 0 || max_packet_frames > MAX_FLOAT32_ACCUMULATOR_FRAMES {
            return Err(WasapiMultiInputFanoutError::Capacity);
        }
        let mut accumulators = Vec::with_capacity(source_channels.len());
        let mut capture_bytes = Vec::with_capacity(source_channels.len());
        let mut pending_packet_bytes = Vec::with_capacity(source_channels.len());
        let mut pending_packet_offsets = Vec::with_capacity(source_channels.len());
        let mut source_blocks = Vec::with_capacity(source_channels.len());
        let mut channels = Vec::with_capacity(source_channels.len());
        for &channel_count in source_channels {
            if !(1..=audiorouter_engine::MAX_CHANNELS).contains(&channel_count) {
                return Err(WasapiMultiInputFanoutError::Capacity);
            }
            accumulators.push(
                Float32PacketAccumulator::new(channel_count, quantum_frames, max_packet_frames)
                    .map_err(WasapiMultiInputFanoutError::Audio)?,
            );
            let bytes = max_packet_frames
                .checked_mul(channel_count)
                .and_then(|samples| samples.checked_mul(std::mem::size_of::<f32>()))
                .ok_or(WasapiMultiInputFanoutError::Capacity)?;
            capture_bytes.push(vec![0; bytes]);
            pending_packet_bytes.push(0);
            pending_packet_offsets.push(0);
            source_blocks.push(
                audiorouter_engine::AudioBlock::new(channel_count, quantum_frames)
                    .map_err(|_| WasapiMultiInputFanoutError::Capacity)?,
            );
            channels.push(channel_count);
        }
        Ok(Self {
            mixer,
            accumulators,
            slip_bytes: capture_bytes.clone(),
            capture_bytes,
            pending_packet_bytes,
            input_waits: vec![DelayEstimate::default(); source_channels.len()],
            input_discontinuities: vec![0; source_channels.len()],
            input_trimmed_packets: vec![0; source_channels.len()],
            input_catching_up: vec![false; source_channels.len()],
            input_depths: vec![
                drift::MeanDepth::new(INPUT_DEPTH_WINDOW_100NS);
                source_channels.len()
            ],
            input_slips: vec![
                drift::SlipController::new(INPUT_SLIP_TIME_CONSTANT_PACKETS, false);
                source_channels.len()
            ],
            input_previous_frames: vec![
                [0.0; audiorouter_engine::MAX_CHANNELS];
                source_channels.len()
            ],
            input_slipped_frames: vec![0; source_channels.len()],
            input_backlog_floors: vec![0; source_channels.len()],
            input_last_packet_100ns: vec![None; source_channels.len()],
            input_max_packet_gaps_100ns: source_channels
                .iter()
                .map(|_| std::sync::atomic::AtomicU64::new(0))
                .collect(),
            pending_packet_offsets,
            source_blocks,
            channels,
            quantum_frames,
        })
    }

    pub fn mixer(&self) -> &audiorouter_engine::RealtimeMixerFanout {
        &self.mixer
    }

    /// Smoothed age of each source's audio when it is picked up, in ms.
    pub fn input_wait_ms(&self) -> Vec<Option<f64>> {
        self.input_waits
            .iter()
            .map(|wait| wait.average().map(|value| value / 10_000.0))
            .collect()
    }

    pub fn input_count(&self) -> usize {
        self.channels.len()
    }

    /// Packets flagged `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY` per source
    /// since start (the first packet of a stream usually carries it).
    pub fn input_discontinuities(&self) -> &[u64] {
        &self.input_discontinuities
    }

    /// Stale packets skipped per source since start to drain a backlog left
    /// by a stall (see [`INPUT_BACKLOG_TRIM_AGE_100NS`]).
    pub fn input_trimmed_packets(&self) -> &[u64] {
        &self.input_trimmed_packets
    }

    pub fn mixer_mut(&mut self) -> &mut audiorouter_engine::RealtimeMixerFanout {
        &mut self.mixer
    }

    pub fn reset(&mut self) -> usize {
        for accumulator in &mut self.accumulators {
            accumulator.reset();
        }
        self.pending_packet_bytes.fill(0);
        self.pending_packet_offsets.fill(0);
        self.input_waits.fill(DelayEstimate::default());
        self.input_catching_up.fill(false);
        for index in 0..self.channels.len() {
            self.reset_input_drift(index);
        }
        self.mixer.reset_inputs()
    }

    /// Forget one input's backlog measurement and slip state.
    fn reset_input_drift(&mut self, index: usize) {
        self.input_depths[index].reset();
        self.input_slips[index].reset();
        self.input_backlog_floors[index] = 0;
        self.input_previous_frames[index] = [0.0; audiorouter_engine::MAX_CHANNELS];
        self.input_last_packet_100ns[index] = None;
    }

    /// Frames removed per source to keep it at the path's pace, since
    /// construction. Each is one packet played one frame short, not a gap.
    pub fn input_slipped_frames(&self) -> &[u64] {
        &self.input_slipped_frames
    }

    /// Longest time between two packets of each source since the previous
    /// call, in ms. A stalled source shows here; the call clears it.
    pub fn take_input_max_packet_gap_ms(&self) -> Vec<f64> {
        self.input_max_packet_gaps_100ns
            .iter()
            .map(|gap| gap.swap(0, Ordering::Relaxed) as f64 / 10_000.0)
            .collect()
    }

    /// Discard one input's partial packet and accumulated frames when its
    /// capture source is replaced, without disturbing the other inputs.
    pub fn reset_input(&mut self, index: usize) {
        if let Some(accumulator) = self.accumulators.get_mut(index) {
            accumulator.reset();
        }
        if let Some(bytes) = self.pending_packet_bytes.get_mut(index) {
            *bytes = 0;
        }
        if let Some(offset) = self.pending_packet_offsets.get_mut(index) {
            *offset = 0;
        }
        if let Some(catching_up) = self.input_catching_up.get_mut(index) {
            *catching_up = false;
        }
        if index < self.channels.len() {
            self.reset_input_drift(index);
        }
    }

    /// Pump at most one currently available packet from each capture source.
    /// Complete quanta are copied through the engine-owned generation and
    /// shape boundary. If a source ring is full, its accumulator remains
    /// intact and the caller can retry after processing/output drain.
    pub fn pump_inputs(
        &mut self,
        captures: &[&dyn AudioCaptureSource],
    ) -> Result<WasapiSchedulerPump, WasapiMultiInputFanoutError> {
        self.pump_inputs_at(captures, qpc_now_100ns())
    }

    /// [`Self::pump_inputs`] with the caller's reading of the capture
    /// timestamp clock (100 ns units), so tests can run on a simulated clock.
    fn pump_inputs_at(
        &mut self,
        captures: &[&dyn AudioCaptureSource],
        now_100ns: Option<u64>,
    ) -> Result<WasapiSchedulerPump, WasapiMultiInputFanoutError> {
        if captures.len() != self.channels.len() {
            return Err(WasapiMultiInputFanoutError::InputCount);
        }
        let mut result = WasapiSchedulerPump::default();
        for (index, capture) in captures.iter().enumerate() {
            let bytes_per_frame = self.channels[index] * std::mem::size_of::<f32>();
            // Measure how much of this input waits for the path. An input
            // whose device clock runs faster than the path's pace builds a
            // backlog here; the slips below remove it.
            if let Some(now) = now_100ns {
                let depth = self.input_depth_frames(index);
                if let Some(window) = self.input_depths[index].observe(now, depth) {
                    self.input_backlog_floors[index] = window.lowest;
                    // An input that emptied during the window has no
                    // backlog, whatever its mean: it only waits within each
                    // period for the input that paces the path.
                    let backlog = if window.lowest < INPUT_BACKLOG_FLOOR_FRAMES {
                        0
                    } else {
                        window.mean.round() as u64
                    };
                    self.input_slips[index].update(backlog, drift::DEVICE_PERIOD_FRAMES);
                }
            }
            // Audio already accumulated goes to the ring whenever there is
            // room, not only when a packet arrives. Otherwise a pass that
            // reads no packet, or skips a stale one, leaves the path without
            // this input although its audio is here.
            self.submit_accumulated(index, &mut result)?;
            if self.pending_packet_offsets[index] >= self.pending_packet_bytes[index] {
                let Some((packet, packet_bytes)) = capture
                    .next_packet_into(&mut self.capture_bytes[index], bytes_per_frame)
                    .map_err(WasapiMultiInputFanoutError::Audio)?
                else {
                    continue;
                };
                if let Some(now) = now_100ns {
                    if let Some(last) = self.input_last_packet_100ns[index].replace(now) {
                        self.input_max_packet_gaps_100ns[index]
                            .fetch_max(now.saturating_sub(last), Ordering::Relaxed);
                    }
                }
                if packet_bytes > self.capture_bytes[index].len() {
                    return Err(WasapiMultiInputFanoutError::Audio(
                        AudioError::BufferTooSmall {
                            required: packet_bytes,
                            available: self.capture_bytes[index].len(),
                        },
                    ));
                }
                let packet_frame_count = packet_bytes / bytes_per_frame;
                if packet_bytes % bytes_per_frame != 0
                    || usize::try_from(packet.frames).ok() != Some(packet_frame_count)
                {
                    return Err(WasapiMultiInputFanoutError::Audio(
                        AudioError::InvalidFrameSize,
                    ));
                }
                let mut age = None;
                if packet.qpc_position != 0 {
                    if let Some(now) = now_100ns {
                        let wait = now.saturating_sub(packet.qpc_position);
                        self.input_waits[index].observe(wait as f64);
                        age = Some(wait);
                    }
                }
                if packet.flags
                    & windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32
                    != 0
                {
                    self.input_discontinuities[index] =
                        self.input_discontinuities[index].saturating_add(1);
                }
                // The graph consumes every input at the output clock rate, so
                // packets a stall left in the capture buffer would otherwise
                // stay queued as lasting delay. Skip stale packets while a
                // newer one waits; the newest is always kept.
                if capture.has_queued_packet()
                    && (self.input_catching_up[index]
                        || age.is_some_and(|age| age > INPUT_BACKLOG_TRIM_AGE_100NS))
                {
                    self.input_catching_up[index] = true;
                    self.input_trimmed_packets[index] =
                        self.input_trimmed_packets[index].saturating_add(1);
                    result.packets = result.packets.saturating_add(1);
                    continue;
                }
                self.input_catching_up[index] = false;
                // The path stopped taking this input for a while (another
                // input stalled) and 30 ms or more of it never drained.
                // Discard whole packets until it is near current; the slips
                // remove the rest.
                if self.input_backlog_floors[index] >= INPUT_BACKLOG_TRIM_FLOOR_FRAMES
                    && self.input_depth_frames(index) >= INPUT_BACKLOG_TRIM_FLOOR_FRAMES
                {
                    self.input_backlog_floors[index] =
                        self.input_backlog_floors[index].saturating_sub(packet_frame_count as u64);
                    self.input_trimmed_packets[index] =
                        self.input_trimmed_packets[index].saturating_add(1);
                    result.packets = result.packets.saturating_add(1);
                    continue;
                }
                let packet_bytes = self.slip_packet(index, packet_bytes, bytes_per_frame);
                self.pending_packet_bytes[index] = packet_bytes;
                self.pending_packet_offsets[index] = 0;
                result.packets = result.packets.saturating_add(1);
                result.captured_frames = result.captured_frames.saturating_add(packet.frames);
            }
            let packet_bytes = self.pending_packet_bytes[index];
            let mut offset = self.pending_packet_offsets[index];
            while offset < packet_bytes {
                let consumed = self.accumulators[index]
                    .push(&self.capture_bytes[index][offset..packet_bytes])
                    .map_err(WasapiMultiInputFanoutError::Audio)?;
                if consumed == 0 {
                    // A device packet may be larger than the bounded
                    // accumulator. Drain one quantum before retrying the
                    // remainder; otherwise a perfectly valid large WASAPI
                    // packet is reported as a buffer failure once the
                    // accumulator reaches capacity.
                    let Some(ring) = self.mixer.input_ring(index) else {
                        return Err(WasapiMultiInputFanoutError::InputCount);
                    };
                    if ring.available() == 0
                        || !self.accumulators[index]
                            .pop_into(&mut self.source_blocks[index])
                            .map_err(WasapiMultiInputFanoutError::Audio)?
                    {
                        break;
                    }
                    self.mixer
                        .try_submit_input(
                            index,
                            self.mixer.generation(),
                            &self.source_blocks[index],
                        )
                        .map_err(WasapiMultiInputFanoutError::Mixer)?;
                    result.processed_quanta = result.processed_quanta.saturating_add(1);
                    continue;
                }
                offset += consumed;
                self.pending_packet_offsets[index] = offset;
                self.submit_accumulated(index, &mut result)?;
            }
            self.pending_packet_offsets[index] = offset;
            if offset == packet_bytes {
                self.pending_packet_bytes[index] = 0;
                self.pending_packet_offsets[index] = 0;
            }
            let depth = self.input_depth_frames(index);
            self.input_depths[index].hold(depth);
        }
        Ok(result)
    }

    /// Move the complete quanta one input's accumulator holds into its ring
    /// while the ring has room.
    fn submit_accumulated(
        &mut self,
        index: usize,
        result: &mut WasapiSchedulerPump,
    ) -> Result<(), WasapiMultiInputFanoutError> {
        while self.accumulators[index].pending_frames() >= self.quantum_frames {
            let Some(ring) = self.mixer.input_ring(index) else {
                return Err(WasapiMultiInputFanoutError::InputCount);
            };
            if ring.available() == 0 {
                break;
            }
            if !self.accumulators[index]
                .pop_into(&mut self.source_blocks[index])
                .map_err(WasapiMultiInputFanoutError::Audio)?
            {
                break;
            }
            let submitted = self
                .mixer
                .try_submit_input(index, self.mixer.generation(), &self.source_blocks[index])
                .map_err(WasapiMultiInputFanoutError::Mixer)?;
            if !submitted {
                break;
            }
            result.processed_quanta = result.processed_quanta.saturating_add(1);
        }
        Ok(())
    }

    /// Frames of one input held here: the unread part of its packet, its
    /// accumulator and its ring.
    fn input_depth_frames(&self, index: usize) -> u64 {
        let bytes_per_frame = self.channels[index] * std::mem::size_of::<f32>();
        let packet = self.pending_packet_bytes[index]
            .saturating_sub(self.pending_packet_offsets[index])
            / bytes_per_frame.max(1);
        let ring = self
            .mixer
            .input_ring(index)
            .map_or(0, |ring| ring.ready().saturating_mul(ring.frames()));
        (packet + self.accumulators[index].pending_frames() + ring) as u64
    }

    /// Play a freshly read packet one frame short when this input is being
    /// brought back to the path's pace. Returns the packet's new byte length.
    fn slip_packet(&mut self, index: usize, packet_bytes: usize, bytes_per_frame: usize) -> usize {
        let channels = self.channels[index];
        let frames = packet_bytes / bytes_per_frame.max(1);
        if frames == 0 {
            return packet_bytes;
        }
        let mut last_frame = [0.0_f32; audiorouter_engine::MAX_CHANNELS];
        for (sample, bytes) in last_frame.iter_mut().zip(
            self.capture_bytes[index][packet_bytes - bytes_per_frame..packet_bytes].chunks_exact(4),
        ) {
            *sample = f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        let previous_frame = std::mem::replace(&mut self.input_previous_frames[index], last_frame);
        if frames < INPUT_SLIP_MIN_PACKET_FRAMES
            || self.input_slips[index].next_block() != drift::SlipDirection::Shorten
            || !drift::slip_interleaved(
                &self.capture_bytes[index][..packet_bytes],
                &mut self.slip_bytes[index],
                channels,
                frames,
                frames - 1,
                &previous_frame,
            )
        {
            return packet_bytes;
        }
        std::mem::swap(&mut self.capture_bytes[index], &mut self.slip_bytes[index]);
        self.input_slipped_frames[index] = self.input_slipped_frames[index].saturating_add(1);
        packet_bytes - bytes_per_frame
    }

    /// Pump one bounded packet per source and, when a coherent input quantum
    /// is ready, hand it to the physical output fanout. Capture and render
    /// lifecycle remain explicit to the caller; this helper only composes
    /// their already-constructed worker seams.
    pub fn pump_and_process_outputs(
        &mut self,
        captures: &[&dyn AudioCaptureSource],
        outputs: &mut WasapiOutputFanout,
    ) -> Result<(WasapiSchedulerPump, usize, WasapiSchedulerPump), WasapiMultiInputFanoutError>
    {
        let input_result = self.pump_inputs(captures)?;
        let (delivered, output_result) =
            outputs
                .process_fanout_once(&mut self.mixer)
                .map_err(|error| match error {
                    WasapiOutputFanoutError::Audio(error) => {
                        WasapiMultiInputFanoutError::Audio(error)
                    }
                    WasapiOutputFanoutError::Mixer(error) => {
                        WasapiMultiInputFanoutError::Mixer(error)
                    }
                    WasapiOutputFanoutError::Capacity => WasapiMultiInputFanoutError::Capacity,
                    WasapiOutputFanoutError::InvalidGeneration => {
                        WasapiMultiInputFanoutError::Mixer(
                            audiorouter_engine::MixerFanoutError::StaleGeneration,
                        )
                    }
                })?;
        Ok((input_result, delivered, output_result))
    }

    /// Pump one bounded packet per source and deliver the next coherent
    /// quantum to caller-owned branch blocks and taps. This is the direct
    /// virtual-sink/recorder/tool path; no physical render worker is needed.
    pub fn pump_and_process_taps(
        &mut self,
        captures: &[&dyn AudioCaptureSource],
        start_frame: u64,
        destinations: &mut [&mut audiorouter_engine::AudioBlock],
        taps: &[&dyn audiorouter_engine::AudioTap],
    ) -> Result<(WasapiSchedulerPump, usize), WasapiMultiInputFanoutError> {
        let input_result = self.pump_inputs(captures)?;
        let delivered = self
            .mixer
            .process_once_with_taps(start_frame, destinations, taps)
            .map_err(WasapiMultiInputFanoutError::Mixer)?;
        Ok((input_result, delivered))
    }

    /// Pump one bounded packet per source and deliver each coherent output
    /// branch to its own prebuilt tap set. This preserves branch isolation
    /// while allowing a virtual sink, recorder, and tool observer to share
    /// the same branch.
    pub fn pump_and_process_tap_sets(
        &mut self,
        captures: &[&dyn AudioCaptureSource],
        start_frame: u64,
        destinations: &mut [&mut audiorouter_engine::AudioBlock],
        tap_sets: &[&audiorouter_engine::AudioTapSet],
    ) -> Result<(WasapiSchedulerPump, usize), WasapiMultiInputFanoutError> {
        let input_result = self.pump_inputs(captures)?;
        let delivered = self
            .mixer
            .process_once_with_tap_sets(start_frame, destinations, tap_sets)
            .map_err(WasapiMultiInputFanoutError::Mixer)?;
        Ok((input_result, delivered))
    }
}

#[derive(Debug)]
pub enum NativeMultiInputWorkerError {
    Capacity,
    Audio(AudioError),
    Feeder(WasapiMultiInputFanoutError),
    Output(WasapiOutputFanoutError),
}

/// One mixer input source, opened as either an exact physical capture
/// endpoint or a revalidated process-loopback (application) capture. Both
/// variants already implement `AudioCaptureSource`/`EndpointLifecycle`; this
/// wrapper only unifies their lifecycle so `NativeMultiInputWorker` can mix
/// microphone and application sources in one generation-bound feeder without
/// giving either variant special-cased realtime handling.
// Few sources exist per route and the capture pump reads them every quantum,
// so the variants stay inline rather than behind a Box.
#[allow(clippy::large_enum_variant)]
pub enum MultiInputCaptureSource {
    Physical(SharedCapture),
    /// A 5.1/7.1 capture endpoint rendered to two ears ("surround to
    /// headphones"); it delivers stereo like any other physical input.
    Binaural(BinauralCapture),
    ApplicationLoopback(ProcessLoopbackCapture),
    /// Stand-in for an application that has closed: it offers silent
    /// packets so the Mixer keeps producing the other inputs.
    Silence(SilentCapture),
    /// Audio streamed from another computer by a Network Send node.
    Network(crate::NetworkReceiver),
}

/// Converts packets of an interleaved 5.1/7.1 float32 capture source into
/// interleaved stereo float32 rendered for headphones. All buffers are sized
/// for the largest permitted packet at construction; conversion never
/// allocates, waits or logs.
pub struct BinauralPacketConverter {
    renderer: audiorouter_dsp::binaural::BinauralRenderer,
    raw: Vec<u8>,
    speakers: Vec<f32>,
    ears: Vec<f32>,
}

impl BinauralPacketConverter {
    pub fn new(
        channels: usize,
        channel_mask: u32,
        max_packet_frames: usize,
        options: audiorouter_dsp::binaural::SpatialOptions,
    ) -> Result<Self, audiorouter_dsp::binaural::BinauralError> {
        let renderer = audiorouter_dsp::binaural::BinauralRenderer::with_options(
            channels,
            channel_mask,
            options,
        )?;
        let frames = max_packet_frames.clamp(1, MAX_FLOAT32_ACCUMULATOR_FRAMES);
        Ok(Self {
            renderer,
            raw: vec![0; frames * channels * std::mem::size_of::<f32>()],
            speakers: vec![0.0; frames * channels],
            ears: vec![0.0; frames * 2],
        })
    }

    /// Read one speaker packet from `source` and write it to `destination` as
    /// stereo float32 frames (`bytes_per_frame` must be 8).
    pub fn next_packet_into(
        &mut self,
        source: &dyn AudioCaptureSource,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        const STEREO_BYTES: usize = 2 * std::mem::size_of::<f32>();
        if bytes_per_frame != STEREO_BYTES {
            return Err(AudioError::InvalidFrameSize);
        }
        let channels = self.renderer.input_channels();
        let input_bytes_per_frame = channels * std::mem::size_of::<f32>();
        // Never read more frames than the stereo destination can hold.
        let max_frames = (destination.len() / STEREO_BYTES).min(self.ears.len() / 2);
        let readable = max_frames * input_bytes_per_frame;
        let Some((packet, packet_bytes)) =
            source.next_packet_into(&mut self.raw[..readable], input_bytes_per_frame)?
        else {
            return Ok(None);
        };
        if packet_bytes % input_bytes_per_frame != 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        let frames = packet_bytes / input_bytes_per_frame;
        for (sample, bytes) in self.speakers[..frames * channels]
            .iter_mut()
            .zip(self.raw[..packet_bytes].chunks_exact(4))
        {
            *sample = f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        self.renderer
            .render_interleaved(
                &self.speakers[..frames * channels],
                &mut self.ears[..frames * 2],
            )
            .map_err(|_| AudioError::InvalidFrameSize)?;
        for (bytes, sample) in destination[..frames * STEREO_BYTES]
            .chunks_exact_mut(4)
            .zip(&self.ears[..frames * 2])
        {
            bytes.copy_from_slice(&sample.to_ne_bytes());
        }
        Ok(Some((packet, frames * STEREO_BYTES)))
    }

    pub fn reset(&mut self) {
        self.renderer.reset();
    }
}

/// A multichannel physical capture rendered to stereo for headphones.
pub struct BinauralCapture {
    capture: SharedCapture,
    // `next_packet_into` takes `&self`; the worker pumps one source at a time
    // from its single owning thread, so the borrow is never contended.
    converter: std::cell::RefCell<BinauralPacketConverter>,
    options: audiorouter_dsp::binaural::SpatialOptions,
}

impl BinauralCapture {
    /// Wrap an opened capture whose mix format is `channels` float32 samples
    /// at the internal rate laid out by `channel_mask`, rendered for
    /// headphones or speakers with an optional room (`options`).
    pub fn new(
        capture: SharedCapture,
        channels: usize,
        channel_mask: u32,
        options: audiorouter_dsp::binaural::SpatialOptions,
    ) -> Result<Self, audiorouter_dsp::binaural::BinauralError> {
        Ok(Self {
            capture,
            converter: std::cell::RefCell::new(BinauralPacketConverter::new(
                channels,
                channel_mask,
                MAX_FLOAT32_ACCUMULATOR_FRAMES,
                options,
            )?),
            options,
        })
    }

    pub fn start(&mut self) -> Result<(), AudioError> {
        self.converter.get_mut().reset();
        self.capture.start()
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.capture.stop()
    }
}

impl AudioCaptureSource for BinauralCapture {
    fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        let mut converter = self
            .converter
            .try_borrow_mut()
            .map_err(|_| AudioError::ProcessingStateUnavailable)?;
        converter.next_packet_into(&self.capture, destination, bytes_per_frame)
    }

    fn has_queued_packet(&self) -> bool {
        // The converter turns each device packet into exactly one packet.
        self.capture.has_queued_packet()
    }
}

/// Real-time-paced silent capture. It paces generated sources (Test Signal,
/// Audio File) and stands in for an application that has closed. Packets
/// become available only as wall-clock time passes at the internal rate,
/// like a capture device. Without pacing, a generator path ran ahead of the
/// output device: most quanta were discarded at the full output ring (the
/// signal was chopped) and each service pass did up to 64 quanta of wasted
/// work.
#[derive(Debug)]
pub struct SilentCapture {
    frames_per_packet: usize,
    /// Zero for the real stand-in; a test sets a constant level to hear what
    /// a running graph does with an input (see `constant_level`).
    level: f32,
    /// A test feed whose left and right levels can change while the route
    /// plays (see `with_feed`). `None` in the product.
    feed: Option<Arc<CaptureFeed>>,
    started: std::sync::OnceLock<std::time::Instant>,
    /// The device a test stand-in pretends to be, so an unplug of it is seen
    /// like an unplug of a real capture. `None` in the product.
    pretends_to_be: Option<String>,
    delivered_frames: std::sync::atomic::AtomicU64,
}

/// What a fake microphone delivers: one level per channel pair, changeable
/// while the route plays, so a test can tell a channel swap from a straight
/// copy and can send a marker while an input is muted. Never used by the
/// product.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct CaptureFeed {
    left: std::sync::atomic::AtomicU32,
    right: std::sync::atomic::AtomicU32,
}

impl CaptureFeed {
    pub fn new(left: f32, right: f32) -> Arc<Self> {
        let feed = Self::default();
        feed.set(left, right);
        Arc::new(feed)
    }

    pub fn set(&self, left: f32, right: f32) {
        self.left
            .store(left.to_bits(), std::sync::atomic::Ordering::Relaxed);
        self.right
            .store(right.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    fn levels(&self) -> (f32, f32) {
        (
            f32::from_bits(self.left.load(std::sync::atomic::Ordering::Relaxed)),
            f32::from_bits(self.right.load(std::sync::atomic::Ordering::Relaxed)),
        )
    }
}

/// After a stall, pacing catches up by at most this much audio (100 ms), then
/// resumes from the present instead of bursting the whole backlog.
const SILENT_CAPTURE_MAX_CATCH_UP_FRAMES: u64 = 4_800;

impl SilentCapture {
    pub fn new(frames_per_packet: usize) -> Self {
        Self {
            frames_per_packet: frames_per_packet.clamp(1, 4_096),
            level: 0.0,
            feed: None,
            pretends_to_be: None,
            started: std::sync::OnceLock::new(),
            delivered_frames: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// A stand-in whose channel 0 carries the feed's left level, channel 1 its
    /// right level and any further channel silence. For tests of a running
    /// worker with no device; never used by the product.
    #[doc(hidden)]
    pub fn with_feed(frames_per_packet: usize, feed: Arc<CaptureFeed>) -> Self {
        Self {
            feed: Some(feed),
            ..Self::new(frames_per_packet)
        }
    }

    /// Name the device this stand-in pretends to be (tests only), so an
    /// `EndpointChange` for it invalidates the worker as it would a real one.
    #[doc(hidden)]
    pub fn pretending_to_be(mut self, endpoint_id: &str) -> Self {
        self.pretends_to_be = Some(endpoint_id.to_owned());
        self
    }

    /// A stand-in that delivers a constant sample value on every channel, for
    /// tests of a running worker with no device: the control crate cannot see
    /// this crate's `cfg(test)` items. Never used by the product.
    #[doc(hidden)]
    pub fn constant_level(frames_per_packet: usize, level: f32) -> Self {
        Self {
            level,
            ..Self::new(frames_per_packet)
        }
    }

    /// Frames due since the first packet was requested. One packet is due
    /// at once so a path can start without waiting a whole packet period.
    fn due_frames(&self) -> u64 {
        let started = *self.started.get_or_init(std::time::Instant::now);
        let elapsed = started.elapsed().as_nanos();
        let rate = u128::from(audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ);
        u64::try_from(elapsed * rate / 1_000_000_000)
            .unwrap_or(u64::MAX)
            .saturating_add(self.frames_per_packet as u64)
    }
}

impl Clone for SilentCapture {
    /// A clone restarts pacing, like reopening a capture stream.
    fn clone(&self) -> Self {
        Self {
            feed: self.feed.clone(),
            pretends_to_be: self.pretends_to_be.clone(),
            ..Self::constant_level(self.frames_per_packet, self.level)
        }
    }
}

impl AudioCaptureSource for SilentCapture {
    fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        if bytes_per_frame == 0 {
            return Err(AudioError::InvalidFrameSize);
        }
        let frames = self
            .frames_per_packet
            .min(destination.len() / bytes_per_frame);
        if frames == 0 {
            return Ok(None);
        }
        let due = self.due_frames();
        let mut delivered = self
            .delivered_frames
            .load(std::sync::atomic::Ordering::Relaxed);
        if due.saturating_sub(delivered) > SILENT_CAPTURE_MAX_CATCH_UP_FRAMES {
            delivered = due - SILENT_CAPTURE_MAX_CATCH_UP_FRAMES;
        }
        if due < delivered.saturating_add(frames as u64) {
            return Ok(None);
        }
        self.delivered_frames.store(
            delivered + frames as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        let bytes = frames * bytes_per_frame;
        let flags = if let Some(feed) = &self.feed {
            let (left, right) = feed.levels();
            for frame in destination[..bytes].chunks_exact_mut(bytes_per_frame) {
                for (channel, sample) in frame.chunks_exact_mut(4).enumerate() {
                    let level = match channel {
                        0 => left,
                        1 => right,
                        _ => 0.0,
                    };
                    sample.copy_from_slice(&level.to_le_bytes());
                }
            }
            0
        } else if self.level == 0.0 {
            destination[..bytes].fill(0);
            0x2 // AUDCLNT_BUFFERFLAGS_SILENT
        } else {
            let sample = self.level.to_le_bytes();
            for chunk in destination[..bytes].chunks_exact_mut(sample.len()) {
                chunk.copy_from_slice(&sample);
            }
            0
        };
        Ok(Some((
            CapturePacket {
                frames: frames as u32,
                flags,
                device_position: 0,
                qpc_position: 0,
            },
            bytes,
        )))
    }
}

impl MultiInputCaptureSource {
    /// The bound physical endpoint id, when this source is a physical
    /// capture. An application-loopback source has no device-endpoint
    /// identity and is never invalidated by an `EndpointChange`.
    pub fn physical_endpoint_id(&self) -> Option<&str> {
        match self {
            Self::Physical(capture) => Some(capture.endpoint_id()),
            Self::Binaural(capture) => Some(capture.capture.endpoint_id()),
            Self::Silence(capture) => capture.pretends_to_be.as_deref(),
            Self::ApplicationLoopback(_) | Self::Network(_) => None,
        }
    }
}

impl EndpointLifecycle for MultiInputCaptureSource {
    fn start(&mut self) -> Result<(), AudioError> {
        match self {
            Self::Physical(capture) => capture.start(),
            Self::Binaural(capture) => capture.start(),
            Self::ApplicationLoopback(capture) => capture.start(),
            Self::Silence(_) => Ok(()),
            Self::Network(receiver) => {
                receiver.reset_playout();
                Ok(())
            }
        }
    }

    fn stop(&mut self) -> Result<(), AudioError> {
        match self {
            Self::Physical(capture) => capture.stop(),
            Self::Binaural(capture) => capture.stop(),
            Self::ApplicationLoopback(capture) => capture.stop(),
            Self::Silence(_) => Ok(()),
            Self::Network(_) => Ok(()),
        }
    }
}

impl AudioCaptureSource for MultiInputCaptureSource {
    fn next_packet_into(
        &self,
        destination: &mut [u8],
        bytes_per_frame: usize,
    ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
        match self {
            Self::Physical(capture) => capture.next_packet_into(destination, bytes_per_frame),
            Self::Binaural(capture) => capture.next_packet_into(destination, bytes_per_frame),
            Self::ApplicationLoopback(capture) => {
                capture.next_packet_into(destination, bytes_per_frame)
            }
            Self::Silence(capture) => capture.next_packet_into(destination, bytes_per_frame),
            Self::Network(receiver) => receiver.next_packet_into(destination, bytes_per_frame),
        }
    }

    fn has_queued_packet(&self) -> bool {
        match self {
            Self::Physical(capture) => AudioCaptureSource::has_queued_packet(capture),
            Self::Binaural(capture) => capture.has_queued_packet(),
            Self::ApplicationLoopback(capture) => capture.has_queued_packet(),
            Self::Silence(_) | Self::Network(_) => false,
        }
    }
}

/// Control-owned lifecycle wrapper for several exact capture clients feeding
/// one generation-bound mixer. Construction is stopped-by-default. Starting
/// is transactional: if one capture fails, already-started siblings are
/// stopped before the error is returned. Pumping is bounded and never waits
/// or allocates; teardown clears both device and feeder state.
pub struct NativeMultiInputWorker {
    captures: Vec<MultiInputCaptureSource>,
    feeder: WasapiMultiInputFanout,
    outputs: Option<WasapiOutputFanout>,
    running: bool,
}

impl NativeMultiInputWorker {
    pub fn new(
        captures: Vec<MultiInputCaptureSource>,
        feeder: WasapiMultiInputFanout,
    ) -> Result<Self, NativeMultiInputWorkerError> {
        if captures.is_empty()
            || captures.len() > audiorouter_engine::MAX_AUDIO_TAPS
            || captures.len() != feeder.input_count()
        {
            return Err(NativeMultiInputWorkerError::Capacity);
        }
        Ok(Self {
            captures,
            feeder,
            outputs: None,
            running: false,
        })
    }

    /// Add an explicitly prepared physical output fan-out to this worker.
    /// The output generation must be identical to the feeder generation;
    /// ownership is transferred so capture, graph, and render lifecycle can
    /// be rolled back as one unit.
    pub fn with_outputs(
        mut self,
        outputs: WasapiOutputFanout,
    ) -> Result<Self, NativeMultiInputWorkerError> {
        if outputs.generation() != self.generation() {
            return Err(NativeMultiInputWorkerError::Output(
                WasapiOutputFanoutError::InvalidGeneration,
            ));
        }
        self.outputs = Some(outputs);
        Ok(self)
    }

    /// Attach one stopped physical output owner to this multi-input worker.
    /// Replacement is rejected so a prepared render branch cannot be orphaned
    /// or changed while capture is active.
    pub fn attach_output_fanout(
        &mut self,
        outputs: WasapiOutputFanout,
    ) -> Result<(), NativeMultiInputWorkerError> {
        if self.running || self.outputs.is_some() {
            return Err(NativeMultiInputWorkerError::Capacity);
        }
        if outputs.generation() != self.generation() {
            return Err(NativeMultiInputWorkerError::Output(
                WasapiOutputFanoutError::InvalidGeneration,
            ));
        }
        self.outputs = Some(outputs);
        Ok(())
    }

    /// Create and attach a tap-only owner for virtual/recording/tool branches.
    /// Branch membership is fixed before start and cannot be changed by the
    /// realtime pump.
    pub fn attach_tap_only_branches(
        &mut self,
        tap_sets: Vec<audiorouter_engine::AudioTapSet>,
        channels: usize,
        quantum_frames: usize,
    ) -> Result<(), NativeMultiInputWorkerError> {
        if self.running || self.outputs.is_some() || tap_sets.is_empty() {
            return Err(NativeMultiInputWorkerError::Capacity);
        }
        let mut outputs =
            WasapiOutputFanout::new_tap_only(self.generation(), channels, quantum_frames)
                .map_err(NativeMultiInputWorkerError::Output)?;
        for tap_set in tap_sets {
            outputs
                .append_tap_branch(tap_set, channels, quantum_frames)
                .map_err(NativeMultiInputWorkerError::Output)?;
        }
        self.outputs = Some(outputs);
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn input_count(&self) -> usize {
        self.captures.len()
    }

    pub fn output_count(&self) -> usize {
        self.outputs
            .as_ref()
            .map_or(0, WasapiOutputFanout::output_count)
    }

    pub fn has_output_owner(&self) -> bool {
        self.outputs.is_some()
    }

    /// Return whether any exact capture or physical-render binding was
    /// changed or removed. Virtual/recording tap branches have no endpoint
    /// identity and remain governed by their own bridge/recorder lifecycle.
    pub fn bindings_affected_by(&self, changes: &[EndpointChange]) -> bool {
        self.captures.iter().any(|capture| {
            capture.physical_endpoint_id().is_some_and(|endpoint_id| {
                changes
                    .iter()
                    .any(|change| endpoint_change_affects_id(change, endpoint_id))
            })
        }) || self
            .outputs
            .as_ref()
            .is_some_and(|outputs| outputs.bindings_affected_by(changes))
    }

    pub fn output_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        self.feeder.mixer().output_node_ids()
    }

    /// Source nodes in native input order.
    pub fn input_node_ids(&self) -> &[audiorouter_domain::EntityId] {
        self.feeder.mixer().input_node_ids()
    }

    /// Number of independent paths this worker runs.
    pub fn path_count(&self) -> usize {
        self.feeder.mixer().path_count()
    }

    /// Smoothed age of each source's audio when picked up (ms), in input order.
    pub fn input_wait_ms(&self) -> Vec<Option<f64>> {
        self.feeder.input_wait_ms()
    }

    /// Capture packets flagged as following lost data, in input order.
    pub fn input_discontinuities(&self) -> Vec<u64> {
        self.feeder.input_discontinuities().to_vec()
    }

    /// Stale capture packets skipped to drain a backlog, in input order.
    pub fn input_trimmed_packets(&self) -> Vec<u64> {
        self.feeder.input_trimmed_packets().to_vec()
    }

    /// Frames removed per source to keep it at the path's pace, in input
    /// order (clock-drift correction, not gaps).
    pub fn input_slipped_frames(&self) -> Vec<u64> {
        self.feeder.input_slipped_frames().to_vec()
    }

    /// Longest time between two packets of each source since the previous
    /// call (ms), in input order. The call clears it.
    pub fn take_input_max_packet_gap_ms(&self) -> Vec<f64> {
        self.feeder.take_input_max_packet_gap_ms()
    }

    /// Frames removed or added per physical output to hold its queue at
    /// the cushion, in output order (clock-drift correction, not gaps).
    pub fn output_slipped_frames(&self) -> Vec<u64> {
        self.outputs
            .as_ref()
            .map_or_else(Vec::new, WasapiOutputFanout::output_slipped_frames)
    }

    /// Blocks discarded per physical output when a backlog arrived behind
    /// an already deep queue, in output order.
    pub fn output_latency_trims(&self) -> Vec<u64> {
        self.outputs
            .as_ref()
            .map_or_else(Vec::new, WasapiOutputFanout::output_latency_trims)
    }

    /// The queue depth each physical output holds (its cushion, ms), in
    /// output order.
    pub fn output_target_ms(&self) -> Vec<f64> {
        let rate = f64::from(audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ);
        self.outputs.as_ref().map_or_else(Vec::new, |outputs| {
            outputs
                .output_target_frames()
                .into_iter()
                .map(|frames| frames as f64 * 1_000.0 / rate)
                .collect()
        })
    }

    /// Device-buffer underruns per physical output, in output order.
    pub fn output_underruns_per_output(&self) -> Vec<u64> {
        self.outputs
            .as_ref()
            .map_or_else(Vec::new, WasapiOutputFanout::output_underruns)
    }

    /// Blocks dropped at a full output ring per physical output, in output order.
    pub fn output_full_drops(&self) -> Vec<u64> {
        self.outputs
            .as_ref()
            .map_or_else(Vec::new, WasapiOutputFanout::output_full_drops)
    }

    /// Counters of a Network Receive source, by input index.
    pub fn network_receive_stats(&self, input: usize) -> Option<crate::NetworkReceiveStats> {
        match self.captures.get(input)? {
            MultiInputCaptureSource::Network(receiver) => Some(receiver.stats()),
            _ => None,
        }
    }

    /// Counters of a Network Send branch, by output index.
    pub fn network_send_stats(&self, output: usize) -> Option<crate::NetworkSendStats> {
        self.outputs.as_ref()?.network_send_stats(output)
    }

    /// The running receiver of a Network Receive source, by input index
    /// (for a live address or buffer change).
    pub fn network_receiver(&self, input: usize) -> Option<&crate::NetworkReceiver> {
        match self.captures.get(input)? {
            MultiInputCaptureSource::Network(receiver) => Some(receiver),
            _ => None,
        }
    }

    /// The running sender of a Network Send branch, by output index (for a
    /// live address or port change).
    pub fn network_sender(&self, output: usize) -> Option<&crate::NetworkSender> {
        self.outputs.as_ref()?.network_sender(output)
    }

    /// Device-buffer underruns since start, summed over physical outputs.
    pub fn output_underruns(&self) -> u64 {
        self.outputs
            .as_ref()
            .map_or(0, |outputs| outputs.output_underruns().iter().sum())
    }

    /// Smoothed audio queued ahead of each physical output (ms), in output order.
    pub fn output_queue_ms(&self) -> Vec<Option<f64>> {
        let rate = f64::from(audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ);
        self.outputs.as_ref().map_or_else(Vec::new, |outputs| {
            outputs
                .output_queue_frames()
                .into_iter()
                .map(|frames| frames.map(|frames| frames * 1_000.0 / rate))
                .collect()
        })
    }

    /// Reset all prepared copies of one Meter while leaving audio running.
    pub fn reset_meter_for_node(&self, node_id: &audiorouter_domain::EntityId) -> bool {
        self.feeder.mixer().reset_meter_for_node(node_id)
    }

    /// Lock-free actual level at a prepared source, tool or output boundary.
    pub fn meter_snapshot_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<audiorouter_engine::BlockMeterSnapshot> {
        self.feeder.mixer().meter_snapshot_for_node(node_id)
    }

    /// Measured timing of a tool node in any path.
    pub fn stage_timing_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<audiorouter_engine::StageTiming> {
        self.feeder.mixer().stage_timing_for_node(node_id)
    }

    /// Read processor telemetry by authored node identity from the prepared
    /// mixer/fan-out graph's shared post-mixer chain. Best-effort
    /// diagnostics read; never waits for the realtime callback.
    pub fn processor_telemetry_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<audiorouter_engine::ProcessorTelemetry> {
        self.feeder.mixer().processor_telemetry_for_node(node_id)
    }

    /// Read isolated-worker plugin health by authored node identity from the
    /// prepared mixer/fan-out graph's shared post-mixer chain.
    pub fn plugin_health_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<audiorouter_engine::PluginWorkerHealth> {
        self.feeder.mixer().plugin_health_for_node(node_id)
    }

    /// Fun Voice Changer processor of a node in the Mixer graph.
    pub fn voice_changer_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<std::sync::Arc<audiorouter_engine::VoiceChangerState>> {
        self.feeder.mixer().voice_changer_for_node(node_id)
    }

    /// Learned noise profile of a learning Denoise node in the Mixer graph.
    pub fn noise_profile_for_node(&self, node_id: &audiorouter_domain::EntityId) -> Option<String> {
        self.feeder.mixer().noise_profile_for_node(node_id)
    }

    /// Live band levels of a FIR Filter Hz node in the Mixer graph.
    pub fn spectrum_levels_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<audiorouter_engine::SpectrumLevels> {
        self.feeder.mixer().spectrum_levels_for_node(node_id)
    }

    /// Attach branch-local observers to the owned output fan-out before
    /// startup. Reconfiguration while running is rejected so realtime tap
    /// membership never changes on the audio path.
    pub fn attach_output_branch_tap_sets(
        &mut self,
        tap_sets: Vec<audiorouter_engine::AudioTapSet>,
    ) -> Result<(), NativeMultiInputWorkerError> {
        if self.running {
            return Err(NativeMultiInputWorkerError::Capacity);
        }
        self.outputs
            .as_mut()
            .ok_or(NativeMultiInputWorkerError::Capacity)?
            .attach_branch_tap_sets(&tap_sets)
            .map_err(NativeMultiInputWorkerError::Output)
    }

    pub fn generation(&self) -> u64 {
        self.feeder.mixer().generation().value()
    }

    pub fn set_privacy_muted(&self, muted: bool) {
        self.feeder.mixer().set_privacy_muted(muted);
    }

    /// Silence one input by node ID, whatever the compiled graph does with it
    /// (see `RealtimeMixerFanout::set_input_muted`). `false` for an ID that is
    /// not one of this worker's inputs.
    pub fn set_input_muted(&self, node_id: &audiorouter_domain::EntityId, muted: bool) -> bool {
        self.feeder.mixer().set_input_muted_by_node(node_id, muted)
    }

    /// Whether an input is muted. `None` for an ID that is not an input.
    pub fn input_muted(&self, node_id: &audiorouter_domain::EntityId) -> Option<bool> {
        self.feeder.mixer().input_muted_by_node(node_id)
    }

    pub fn start(&mut self) -> Result<(), NativeMultiInputWorkerError> {
        if self.running {
            return Ok(());
        }
        for index in 0..self.captures.len() {
            if let Err(error) = self.captures[index].start() {
                for capture in self.captures[..index].iter_mut().rev() {
                    let _ = capture.stop();
                }
                self.feeder.reset();
                return Err(NativeMultiInputWorkerError::Audio(error));
            }
        }
        if let Some(outputs) = self.outputs.as_mut() {
            if let Err(error) = outputs.start() {
                for capture in self.captures.iter_mut().rev() {
                    let _ = capture.stop();
                }
                self.feeder.reset();
                return Err(NativeMultiInputWorkerError::Output(
                    WasapiOutputFanoutError::Audio(error),
                ));
            }
        }
        self.running = true;
        Ok(())
    }

    /// Replace one input's capture (for example an exited application with
    /// silence, or silence with the restarted application) while the other
    /// inputs keep running. Called only from the control thread between
    /// pumps; that input's partial packet is discarded so no stale audio is
    /// completed across the boundary. The replacement is started when the
    /// worker is running; on failure the previous capture is kept.
    pub fn replace_capture(
        &mut self,
        index: usize,
        mut capture: MultiInputCaptureSource,
    ) -> Result<(), NativeMultiInputWorkerError> {
        if index >= self.captures.len() {
            return Err(NativeMultiInputWorkerError::Capacity);
        }
        if self.running {
            capture
                .start()
                .map_err(NativeMultiInputWorkerError::Audio)?;
        }
        let mut previous = std::mem::replace(&mut self.captures[index], capture);
        let _ = previous.stop();
        self.feeder.reset_input(index);
        Ok(())
    }

    /// Swap in a recompiled Mixer graph of the same shape while running
    /// (live parameter change). Control thread only, between pumps.
    pub fn replace_mixer_graph(
        &mut self,
        graph: audiorouter_engine::CompiledMixerFanoutGraph,
    ) -> Result<(), audiorouter_engine::MixerFanoutError> {
        self.feeder.mixer_mut().replace_graph(graph)
    }

    /// Swap in a recompiled set of independent paths of the same shape
    /// while running (live parameter change). Control thread only.
    pub fn replace_path_set(
        &mut self,
        set: audiorouter_engine::CompiledPathSet,
    ) -> Result<(), audiorouter_engine::MixerFanoutError> {
        self.feeder.mixer_mut().replace_paths(set)
    }

    /// Transport handle for a Test Signal feeding a Mixer input.
    pub fn test_signal_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<std::sync::Arc<audiorouter_engine::TestSignalSource>> {
        self.feeder.mixer().test_signal_source_for_node(node_id)
    }

    /// Transport handle for an Audio File feeding a Mixer input.
    pub fn audio_file_source_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<std::sync::Arc<audiorouter_engine::AudioFileSource>> {
        self.feeder.mixer().audio_file_source_for_node(node_id)
    }

    /// Trigger handle for a Soundboard feeding a Mixer input.
    pub fn soundboard_for_node(
        &self,
        node_id: &audiorouter_domain::EntityId,
    ) -> Option<std::sync::Arc<audiorouter_engine::SoundboardSource>> {
        self.feeder.mixer().soundboard_for_node(node_id)
    }

    /// Whether an input currently carries the silent stand-in.
    pub fn capture_is_silent(&self, index: usize) -> bool {
        matches!(
            self.captures.get(index),
            Some(MultiInputCaptureSource::Silence(_))
        )
    }

    /// Whether an input renders a surround capture to headphones.
    /// The surround options of the capture at `index`, when it renders surround.
    pub fn capture_spatial_options(
        &self,
        index: usize,
    ) -> Option<audiorouter_dsp::binaural::SpatialOptions> {
        match self.captures.get(index) {
            Some(MultiInputCaptureSource::Binaural(capture)) => Some(capture.options),
            _ => None,
        }
    }

    pub fn capture_is_binaural(&self, index: usize) -> bool {
        matches!(
            self.captures.get(index),
            Some(MultiInputCaptureSource::Binaural(_))
        )
    }

    pub fn stop(&mut self) -> Result<(), NativeMultiInputWorkerError> {
        self.running = false;
        let mut first_error = None;
        if let Some(outputs) = self.outputs.as_mut() {
            if let Err(error) = outputs.stop() {
                first_error = Some(NativeMultiInputWorkerError::Output(
                    WasapiOutputFanoutError::Audio(error),
                ));
            }
        }
        for capture in self.captures.iter_mut().rev() {
            if let Err(error) = capture.stop() {
                if first_error.is_none() {
                    first_error = Some(NativeMultiInputWorkerError::Audio(error));
                }
            }
        }
        self.feeder.reset();
        first_error.map_or(Ok(()), Err)
    }

    pub fn pump_available(
        &mut self,
        max_packets: u32,
    ) -> Result<WasapiSchedulerPump, NativeMultiInputWorkerError> {
        if !self.running {
            return Err(NativeMultiInputWorkerError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        let captures: [&dyn AudioCaptureSource; audiorouter_engine::MAX_AUDIO_TAPS] =
            std::array::from_fn(|index| {
                self.captures
                    .get(index)
                    .map(|capture| capture as &dyn AudioCaptureSource)
                    .unwrap_or_else(|| &self.captures[0] as &dyn AudioCaptureSource)
            });
        bounded_pump(max_packets, true, || {
            self.feeder
                .pump_inputs(&captures[..self.captures.len()])
                .map_err(NativeMultiInputWorkerError::Feeder)
        })
    }

    /// Pump capture packets, compose one coherent quantum, and give every
    /// owned physical output one bounded drain opportunity. This is the
    /// end-to-end native multi-input/many-physical-output seam; virtual
    /// branches remain graph taps prepared by the control boundary.
    pub fn pump_and_process_outputs(
        &mut self,
        max_packets: u32,
    ) -> Result<(WasapiSchedulerPump, usize, WasapiSchedulerPump), NativeMultiInputWorkerError>
    {
        if !self.running {
            return Err(NativeMultiInputWorkerError::Audio(
                AudioError::ProcessingStateUnavailable,
            ));
        }
        if self.outputs.is_none() {
            return Err(NativeMultiInputWorkerError::Capacity);
        }
        let captures: [&dyn AudioCaptureSource; audiorouter_engine::MAX_AUDIO_TAPS] =
            std::array::from_fn(|index| {
                self.captures
                    .get(index)
                    .map(|capture| capture as &dyn AudioCaptureSource)
                    .unwrap_or_else(|| &self.captures[0] as &dyn AudioCaptureSource)
            });
        let mut input_total = WasapiSchedulerPump::default();
        let mut render_total = WasapiSchedulerPump::default();
        let mut delivered_total = 0usize;
        for _ in 0..max_packets {
            let input = self
                .feeder
                .pump_inputs(&captures[..self.captures.len()])
                .map_err(NativeMultiInputWorkerError::Feeder)?;
            let (delivered, render) = self
                .outputs
                .as_mut()
                .ok_or(NativeMultiInputWorkerError::Capacity)?
                .process_fanout_once(self.feeder.mixer_mut())
                .map_err(NativeMultiInputWorkerError::Output)?;
            let made_progress = input.packets != 0
                || input.processed_quanta != 0
                || delivered != 0
                || render.packets != 0
                || render.rendered_frames != 0
                || render.render_backpressure_events != 0;
            input_total.accumulate(input);
            render_total.accumulate(render);
            delivered_total = delivered_total.saturating_add(delivered);
            if !made_progress {
                break;
            }
        }
        Ok((input_total, delivered_total, render_total))
    }
}

impl Drop for NativeMultiInputWorker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn retry_transient_audio_operation<T, F>(
    max_attempts: u32,
    retry_delay_ms: u64,
    mut operation: F,
) -> Result<T, AudioError>
where
    F: FnMut() -> Result<T, AudioError>,
{
    let attempts = max_attempts.clamp(1, 5);
    let delay = retry_delay_ms.min(1_000);
    for attempt in 0..attempts {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error) if attempt + 1 < attempts && error.is_retryable() => {
                if delay != 0 {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                }
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("bounded audio retry loop always returns")
}

fn bound_endpoint_id(
    monitor: &EndpointMonitor,
    expected: &EndpointInfo,
    direction: EndpointDirection,
) -> Result<String, AudioError> {
    if expected.direction != direction {
        return Err(AudioError::EndpointBinding {
            resolution: Box::new(EndpointBindingResolution::DirectionChanged {
                id: expected.id.clone(),
                expected: direction,
                actual: expected.direction,
            }),
        });
    }
    match monitor.resolve_binding(expected) {
        EndpointBindingResolution::Available(actual) => Ok(actual.id),
        resolution => Err(AudioError::EndpointBinding {
            resolution: Box::new(resolution),
        }),
    }
}

/// A control-plane subscription for endpoint topology changes.
///
/// The WASAPI callback only sets an atomic dirty bit. It does not allocate,
/// enumerate devices, acquire locks, or touch an audio stream. The owner must
/// call [`EndpointNotificationSubscription::take_dirty`] and then obtain a
/// fresh read-only snapshot when convenient.
pub struct EndpointNotificationSubscription {
    enumerator: windows::Win32::Media::Audio::IMMDeviceEnumerator,
    callback: windows::Win32::Media::Audio::IMMNotificationClient,
    dirty: Arc<AtomicBool>,
    _com: ComApartment,
}

#[windows_core::implement(windows::Win32::Media::Audio::IMMNotificationClient)]
struct EndpointNotificationCallback {
    dirty: Arc<AtomicBool>,
}

impl windows::Win32::Media::Audio::IMMNotificationClient_Impl
    for EndpointNotificationCallback_Impl
{
    fn OnDeviceStateChanged(
        &self,
        _device_id: &windows::core::PCWSTR,
        _state: windows::Win32::Media::Audio::DEVICE_STATE,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceAdded(&self, _device_id: &windows::core::PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDeviceRemoved(&self, _device_id: &windows::core::PCWSTR) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        _flow: windows::Win32::Media::Audio::EDataFlow,
        _role: windows::Win32::Media::Audio::ERole,
        _device_id: &windows::core::PCWSTR,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _device_id: &windows::core::PCWSTR,
        _key: &windows::Win32::Foundation::PROPERTYKEY,
    ) -> windows::core::Result<()> {
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }
}

impl EndpointNotificationSubscription {
    /// Register a read-only endpoint notification callback on the current
    /// thread's MTA. Registration does not change defaults or open streams.
    pub fn start() -> Result<Self, AudioError> {
        use windows::Win32::Media::Audio::{
            IMMDeviceEnumerator, IMMNotificationClient, MMDeviceEnumerator,
        };
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

        let com = ComApartment::initialize()?;
        // SAFETY: COM is initialized on this thread by `com`, which is stored last in
        // `Self` and so outlives the enumerator and callback. The call writes a new
        // owned interface reference.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let dirty = Arc::new(AtomicBool::new(false));
        let callback: IMMNotificationClient = (EndpointNotificationCallback {
            dirty: Arc::clone(&dirty),
        })
        .into();
        // SAFETY: `callback` is a live COM object; `Self` keeps both it and the
        // enumerator alive until `Drop` unregisters it.
        unsafe { enumerator.RegisterEndpointNotificationCallback(&callback)? };
        Ok(Self {
            enumerator,
            callback,
            dirty,
            _com: com,
        })
    }

    /// Return and clear whether a notification arrived since the last call.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::Acquire)
    }
}

impl Drop for EndpointNotificationSubscription {
    fn drop(&mut self) {
        // SAFETY: the callback was registered on this enumerator in `start`, and both
        // references are still owned by `self`; `_com` has not been dropped yet
        // because fields drop only after this body runs.
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.callback);
        }
    }
}

/// Control-plane endpoint monitor that turns coalesced WASAPI notifications
/// into an explicit snapshot diff. It never opens an audio stream or silently
/// changes a binding.
pub struct EndpointMonitor {
    notifications: EndpointNotificationSubscription,
    snapshot: Vec<EndpointInfo>,
}

impl EndpointMonitor {
    pub fn start() -> Result<Self, AudioError> {
        // Register before taking the initial snapshot. A device/default
        // change between enumeration and callback registration would
        // otherwise be lost, leaving recovery unaware of a changed binding.
        let notifications = EndpointNotificationSubscription::start()?;
        let snapshot = match enumerate_active_endpoints() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                // Drop the subscription before returning so the callback is
                // unregistered even when the initial read-only inventory
                // fails.
                drop(notifications);
                return Err(error);
            }
        };
        Ok(Self {
            notifications,
            snapshot,
        })
    }

    /// Refresh only after a notification and return the explicit metadata
    /// changes. An empty result means no notification was pending or no fields
    /// changed in the refreshed snapshot.
    pub fn poll_changes(&mut self) -> Result<Vec<EndpointChange>, AudioError> {
        if !self.notifications.take_dirty() {
            return Ok(Vec::new());
        }
        self.refresh_changes()
    }

    /// Force a read-only endpoint resnapshot and return metadata changes.
    /// This is useful during recovery when a notification may have been
    /// coalesced or missed; it never opens a stream or selects a replacement.
    pub fn refresh_changes(&mut self) -> Result<Vec<EndpointChange>, AudioError> {
        self.notifications.take_dirty();
        let current = enumerate_active_endpoints()?;
        let changes = diff_endpoint_snapshots(&self.snapshot, &current);
        self.snapshot = current;
        Ok(changes)
    }

    pub fn snapshot(&self) -> &[EndpointInfo] {
        &self.snapshot
    }

    /// Resolve a persisted binding against the monitor's latest snapshot.
    /// This is observational only; callers must deliberately handle a
    /// non-available result before opening a replacement stream.
    pub fn resolve_binding(&self, expected: &EndpointInfo) -> EndpointBindingResolution {
        resolve_endpoint_binding_with_format(&self.snapshot, expected)
    }
}

/// Enumerate active capture and render endpoints without opening streams.
pub fn enumerate_active_endpoints() -> Result<Vec<EndpointInfo>, AudioError> {
    // SAFETY: CoInitializeEx takes no pointers. CoUninitialize runs only after it
    // succeeded, and only after `enumerate_after_com_init` has returned, so every
    // COM interface it created has been released; the result holds Rust data.
    unsafe {
        let initialized = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        initialized.ok()?;
        let result = enumerate_after_com_init();
        windows::Win32::System::Com::CoUninitialize();
        result
    }
}

/// Enumerate the current Windows default endpoint for every supported role.
/// This is metadata-only: it does not activate an audio client, start a
/// stream, change defaults, or reserve an endpoint. A role with no assigned
/// device is omitted while the remaining roles are still reported.
pub fn enumerate_default_endpoint_bindings() -> Result<Vec<DefaultEndpointBinding>, AudioError> {
    // SAFETY: CoInitializeEx takes no pointers. CoUninitialize runs only after it
    // succeeded, and only after the helper has returned and released every COM
    // interface it created.
    unsafe {
        let initialized = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        initialized.ok()?;
        let result = enumerate_defaults_after_com_init();
        windows::Win32::System::Com::CoUninitialize();
        result
    }
}

/// Read bounded friendly names for active and inactive endpoint records. Names
/// are presentation/recovery hints only; exact endpoint IDs remain primary.
pub fn enumerate_active_endpoint_display_info() -> Result<Vec<EndpointDisplayInfo>, AudioError> {
    // SAFETY: CoInitializeEx takes no pointers. CoUninitialize runs only after it
    // succeeded, and only after the helper has returned and released every COM
    // interface it created.
    unsafe {
        let initialized = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        initialized.ok()?;
        let result = enumerate_display_info_after_com_init(true);
        windows::Win32::System::Com::CoUninitialize();
        result
    }
}

/// Read friendly names for all endpoint records, including inactive endpoints
/// whose IDs may still identify a temporarily unplugged device.
pub fn enumerate_endpoint_display_info() -> Result<Vec<EndpointDisplayInfo>, AudioError> {
    // SAFETY: COM initialization is balanced; the helper releases interfaces
    // and copies property strings before returning.
    unsafe {
        let initialized = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        initialized.ok()?;
        let result = enumerate_display_info_after_com_init(false);
        windows::Win32::System::Com::CoUninitialize();
        result
    }
}

/// Enumerate endpoint identities and OS state for all known endpoint records.
/// This metadata-only inventory deliberately does not activate clients or
/// query mix formats, because disabled and unplugged devices may reject both.
pub fn enumerate_endpoint_states() -> Result<Vec<EndpointStateInfo>, AudioError> {
    // SAFETY: CoInitializeEx takes no pointers. CoUninitialize runs only after it
    // succeeded, and only after the helper has returned and released every COM
    // interface it created.
    unsafe {
        let initialized = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
        initialized.ok()?;
        let result = enumerate_states_after_com_init();
        windows::Win32::System::Com::CoUninitialize();
        result
    }
}

/// Enumerate process identities suitable for a later process-loopback binding.
/// PID, executable name, verified executable path when available, and an
/// optional creation timestamp are returned; command lines and other process
/// details are intentionally excluded from this surface.
pub fn enumerate_applications() -> Result<Vec<ApplicationInfo>, AudioError> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_core::PWSTR;

    // SAFETY: `snapshot` is a valid ToolHelp handle owned here and closed below.
    // `entry` has `dwSize` set as Process32FirstW/NextW require and is a live
    // local. Each process handle comes from a successful OpenProcess and is
    // closed in the same closure. `path_buffer` is a live allocation of
    // `path_length` u16 elements, and the call writes at most that many and
    // updates the count, which bounds the slice. The FILETIME out values are
    // live locals.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut applications = Vec::new();
        let first = Process32FirstW(snapshot, &mut entry);
        if first.is_ok() {
            loop {
                let length = entry
                    .szExeFile
                    .iter()
                    .position(|character| *character == 0)
                    .unwrap_or(entry.szExeFile.len());
                let executable = String::from_utf16(&entry.szExeFile[..length])
                    .map_err(|_| AudioError::InvalidUtf16)?;
                if entry.th32ProcessID == 0 {
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                    continue;
                }
                let creation_time_100ns = OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    entry.th32ProcessID,
                )
                .ok()
                .map(|handle| {
                    let mut path_buffer = vec![0u16; 32_768];
                    let mut path_length = path_buffer.len() as u32;
                    let executable_path = QueryFullProcessImageNameW(
                        handle,
                        PROCESS_NAME_FORMAT(0),
                        PWSTR(path_buffer.as_mut_ptr()),
                        &mut path_length,
                    )
                    .ok()
                    .and_then(|_| String::from_utf16(&path_buffer[..path_length as usize]).ok());
                    let mut creation = FILETIME::default();
                    let mut exit = FILETIME::default();
                    let mut kernel = FILETIME::default();
                    let mut user = FILETIME::default();
                    let result =
                        GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
                    let _ = CloseHandle(handle);
                    let creation_time = result.ok().map(|_| {
                        (u64::from(creation.dwHighDateTime) << 32)
                            | u64::from(creation.dwLowDateTime)
                    });
                    (creation_time, executable_path)
                });
                let (creation_time_100ns, executable_path) =
                    creation_time_100ns.map_or((None, None), |(creation, path)| (creation, path));
                applications.push(ApplicationInfo {
                    process_id: entry.th32ProcessID,
                    parent_process_id: entry.th32ParentProcessID,
                    executable,
                    executable_path,
                    creation_time_100ns,
                });
                if applications.len() >= MAX_APPLICATIONS
                    || Process32NextW(snapshot, &mut entry).is_err()
                {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        sort_application_inventory(&mut applications);
        first.map(|_| applications).map_err(AudioError::Windows)
    }
}

/// Enumerate Windows audio sessions without opening or starting an audio
/// client. Render and capture endpoint session managers are both inspected;
/// a process with a capture session is an observed capture, not a guarantee
/// that every protected or future capture can be looped back.
pub fn enumerate_application_audio() -> Result<Vec<ApplicationAudioInfo>, AudioError> {
    use std::collections::BTreeMap;
    use windows::Win32::Media::Audio::{
        eCapture, eRender, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2,
        IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };
    use windows_core::Interface;

    // SAFETY: CoInitializeEx takes no pointers, and CoUninitialize runs only after
    // the closure has returned, so every interface it created has been dropped.
    // Each COM call uses a live interface on this thread. GetDisplayName and
    // GetId return CoTaskMem strings that are read and then freed exactly once
    // (GetId through take_endpoint_id).
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED);
        initialized.ok()?;
        let result = (|| {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let mut by_process = BTreeMap::<u32, ApplicationAudioInfo>::new();
            for (flow, is_capture) in [(eRender, false), (eCapture, true)] {
                let devices = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
                for index in 0..devices.GetCount()? {
                    let device = devices.Item(index)?;
                    let endpoint_id = device
                        .GetId()
                        .ok()
                        .and_then(|id| take_endpoint_id(id).ok())
                        .unwrap_or_default();
                    let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    else {
                        continue;
                    };
                    let Ok(sessions) = manager.GetSessionEnumerator() else {
                        continue;
                    };
                    let Ok(count) = sessions.GetCount() else {
                        continue;
                    };
                    let count = count.max(0);
                    for session_index in 0..count {
                        let Ok(session) = sessions.GetSession(session_index) else {
                            continue;
                        };
                        let Ok(control) = session.cast::<IAudioSessionControl2>() else {
                            continue;
                        };
                        let Ok(process_id) = control.GetProcessId() else {
                            continue;
                        };
                        if process_id == 0 {
                            continue;
                        }
                        let state = session
                            .GetState()
                            .unwrap_or(windows::Win32::Media::Audio::AudioSessionStateInactive);
                        let entry =
                            by_process
                                .entry(process_id)
                                .or_insert_with(|| ApplicationAudioInfo {
                                    process_id,
                                    active_session_count: 0,
                                    total_session_count: 0,
                                    capture_session_count: 0,
                                    render_session_count: 0,
                                    display_names: Vec::new(),
                                    endpoints: Vec::new(),
                                });
                        entry.total_session_count = entry.total_session_count.saturating_add(1);
                        if state == AudioSessionStateActive {
                            entry.active_session_count =
                                entry.active_session_count.saturating_add(1);
                        }
                        retain_audio_endpoint(
                            &mut entry.endpoints,
                            &endpoint_id,
                            if is_capture {
                                EndpointDirection::Capture
                            } else {
                                EndpointDirection::Render
                            },
                            state == AudioSessionStateActive,
                        );
                        if is_capture {
                            entry.capture_session_count =
                                entry.capture_session_count.saturating_add(1);
                        } else {
                            entry.render_session_count =
                                entry.render_session_count.saturating_add(1);
                        }
                        let Ok(display_name) = session.GetDisplayName() else {
                            continue;
                        };
                        if !display_name.is_null() {
                            if let Ok(name) = display_name.to_string() {
                                retain_audio_display_name(&mut entry.display_names, name);
                            }
                            CoTaskMemFree(Some(display_name.0 as *const core::ffi::c_void));
                        }
                    }
                }
            }
            let mut inventory: Vec<_> = by_process.into_values().collect();
            sort_application_audio_inventory(&mut inventory);
            Ok(inventory)
        })();
        CoUninitialize();
        result
    }
}

/// Resolve an application only when its PID, executable name, and creation
/// timestamp still match the previously observed identity. This prevents a
/// restarted process from inheriting a prior process-loopback binding.
pub fn bind_application(
    process_id: u32,
    expected_executable: &str,
    expected_creation_time_100ns: Option<u64>,
) -> Result<ApplicationInfo, AudioError> {
    bind_application_with_path(
        process_id,
        expected_executable,
        None,
        expected_creation_time_100ns,
    )
}

/// Check only the already bound process, without a system-wide inventory.
/// Used by routine capture liveness; an unavailable identity never matches.
#[cfg(windows)]
pub fn application_identity_is_current(
    process_id: u32,
    expected_creation_time_100ns: u64,
    expected_executable_path: &str,
) -> Result<bool, AudioError> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_core::PWSTR;
    // SAFETY: OpenProcess requests query-only access to this explicit PID.
    // The owned handle stays live through synchronous queries and is closed
    // exactly once on both success and error. Path storage is caller-owned,
    // correctly sized, and read only within the returned length. Creation
    // time plus full path reject PID reuse; a nonzero exit time rejects exit.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id)?;
        let outcome = (|| {
            let mut creation = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)?;
            let created =
                (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
            if created != expected_creation_time_100ns
                || exit.dwHighDateTime != 0
                || exit.dwLowDateTime != 0
            {
                return Ok(false);
            }
            let mut buffer = [0u16; 32_768];
            let mut length = buffer.len() as u32;
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )?;
            let path = String::from_utf16(
                buffer
                    .get(..length as usize)
                    .ok_or(AudioError::InvalidUtf16)?,
            )
            .map_err(|_| AudioError::InvalidUtf16)?;
            Ok(path.eq_ignore_ascii_case(expected_executable_path))
        })();
        let _ = CloseHandle(handle);
        outcome
    }
}

/// Resolve an application using the complete observed executable identity.
/// Restart matching requires a verified full path; basename-only selectors
/// are insufficient for automatic rebinding.
pub fn bind_application_with_path(
    process_id: u32,
    expected_executable: &str,
    expected_executable_path: Option<&str>,
    expected_creation_time_100ns: Option<u64>,
) -> Result<ApplicationInfo, AudioError> {
    if expected_creation_time_100ns.is_none() {
        return Err(AudioError::ApplicationIdentityUnavailable { process_id });
    }
    let application = enumerate_applications()?
        .into_iter()
        .find(|application| application.process_id == process_id)
        .ok_or(AudioError::ApplicationNotFound { process_id })?;
    validate_application_binding(
        application,
        expected_executable,
        expected_executable_path,
        expected_creation_time_100ns,
    )
}

fn validate_application_binding(
    application: ApplicationInfo,
    expected_executable: &str,
    expected_executable_path: Option<&str>,
    expected_creation_time_100ns: Option<u64>,
) -> Result<ApplicationInfo, AudioError> {
    let process_id = application.process_id;
    let path_matches = expected_executable_path.is_none_or(|expected| {
        application
            .executable_path
            .as_deref()
            .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
    });
    if !application
        .executable
        .eq_ignore_ascii_case(expected_executable)
        || !path_matches
        || application.creation_time_100ns != expected_creation_time_100ns
    {
        return Err(AudioError::ApplicationIdentityChanged { process_id });
    }
    // Inventory is a snapshot: the process may have exited since discovery,
    // and Windows can retain its object while another handle is still open.
    // Recheck this PID's live creation/path identity before accepting it.
    let current = application
        .creation_time_100ns
        .zip(application.executable_path.as_deref())
        .is_some_and(|(created, path)| {
            application_identity_is_current(process_id, created, path).unwrap_or(false)
        });
    if !current {
        return Err(AudioError::ApplicationIdentityChanged { process_id });
    }
    Ok(application)
}

/// Resolve a persisted executable selector after a backend restart. A PID is
/// deliberately not used here: exactly one case-insensitive executable and
/// full-path match with a creation timestamp is required, otherwise rebinding
/// remains silent.
pub fn resolve_application_restart(
    applications: &[ApplicationInfo],
    expected_executable: &str,
) -> Result<ApplicationInfo, AudioError> {
    resolve_application_restart_with_path(applications, expected_executable, None)
}

/// Resolve a persisted restart selector using basename, full path, and
/// creation identity. The path must be observed exactly (case-insensitively)
/// before a candidate can be returned.
pub fn resolve_application_restart_with_path(
    applications: &[ApplicationInfo],
    expected_executable: &str,
    expected_executable_path: Option<&str>,
) -> Result<ApplicationInfo, AudioError> {
    let Some(expected_executable_path) = expected_executable_path else {
        return Err(AudioError::ApplicationRestartIdentityUnavailable {
            executable: expected_executable.to_owned(),
        });
    };
    let name_matches = applications
        .iter()
        .filter(|application| {
            application
                .executable
                .eq_ignore_ascii_case(expected_executable)
        })
        .collect::<Vec<_>>();
    let path_matches = |same_path: fn(&str, &str) -> bool| {
        applications
            .iter()
            .filter(|application| {
                application
                    .executable
                    .eq_ignore_ascii_case(expected_executable)
                    && application
                        .executable_path
                        .as_deref()
                        .is_some_and(|actual| same_path(expected_executable_path, actual))
            })
            .collect::<Vec<_>>()
    };
    // An exact path always wins. Only when none is running may a self-updating
    // install (for example `...\Discord\app-1.0.9259\Discord.exe`) match the
    // same install root in another version directory.
    let mut matches = path_matches(|expected, actual| actual.eq_ignore_ascii_case(expected));
    if matches.is_empty() {
        matches = path_matches(same_versioned_install);
    }
    let Some(_) = matches.first() else {
        if name_matches
            .iter()
            .any(|application| application.executable_path.is_none())
        {
            return Err(AudioError::ApplicationRestartIdentityUnavailable {
                executable: expected_executable.to_owned(),
            });
        }
        return Err(AudioError::ApplicationRestartNotFound {
            executable: expected_executable.to_owned(),
        });
    };
    // Electron/Chromium applications commonly have several processes with
    // the same executable path. A process-loopback binding to their common
    // root captures that process tree; only independent roots are ambiguous.
    let roots = matches
        .iter()
        .copied()
        .filter(|candidate| {
            !matches.iter().any(|other| {
                other.process_id != candidate.process_id
                    && is_process_ancestor(other, candidate, applications)
            })
        })
        .collect::<Vec<_>>();
    if roots.len() != 1 {
        return Err(AudioError::ApplicationRestartAmbiguous {
            executable: expected_executable.to_owned(),
        });
    }
    let application = roots[0];
    if application.creation_time_100ns.is_none() {
        return Err(AudioError::ApplicationRestartIdentityUnavailable {
            executable: expected_executable.to_owned(),
        });
    }
    Ok((*application).clone())
}

/// Resolve an application for preparation. The saved PID and creation time
/// are tried first; if that exact process has exited, the same unique
/// full-path (or same-install version-directory) restart rule used by a
/// running route selects its replacement. Other identity failures, such as a
/// reused PID belonging to a different executable, still fail closed.
pub fn bind_application_or_restarted(
    process_id: u32,
    expected_executable: &str,
    expected_executable_path: Option<&str>,
    expected_creation_time_100ns: u64,
) -> Result<ApplicationInfo, AudioError> {
    match bind_application_with_path(
        process_id,
        expected_executable,
        expected_executable_path,
        Some(expected_creation_time_100ns),
    ) {
        Err(
            AudioError::ApplicationNotFound { .. } | AudioError::ApplicationIdentityChanged { .. },
        ) => {
            let replacement = resolve_application_restart_with_path(
                &enumerate_applications()?,
                expected_executable,
                expected_executable_path,
            )?;
            bind_application_with_path(
                replacement.process_id,
                &replacement.executable,
                replacement.executable_path.as_deref(),
                replacement.creation_time_100ns,
            )
        }
        result => result,
    }
}

/// True when two executable paths are the same install except for exactly one
/// Squirrel-style `app-<version>` directory (as used by Discord, Slack, and
/// other self-updating Electron apps). The executable file name, every other
/// directory, and the directory depth must match case-insensitively.
fn same_versioned_install(expected: &str, actual: &str) -> bool {
    fn is_version_directory(component: &str) -> bool {
        let Some(version) = component
            .get(..4)
            .filter(|prefix| prefix.eq_ignore_ascii_case("app-"))
            .and_then(|_| component.get(4..))
        else {
            return false;
        };
        !version.is_empty()
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    }
    let expected = expected.split(['\\', '/']).collect::<Vec<_>>();
    let actual = actual.split(['\\', '/']).collect::<Vec<_>>();
    if expected.len() != actual.len() || expected.len() < 3 {
        return false;
    }
    let last = expected.len() - 1;
    let mut version_changes = 0;
    for (index, (left, right)) in expected.iter().zip(&actual).enumerate() {
        if left.eq_ignore_ascii_case(right) {
            continue;
        }
        if index == last || !is_version_directory(left) || !is_version_directory(right) {
            return false;
        }
        version_changes += 1;
    }
    version_changes == 1
}

fn is_process_ancestor(
    possible_ancestor: &ApplicationInfo,
    child: &ApplicationInfo,
    processes: &[ApplicationInfo],
) -> bool {
    let mut parent_id = child.parent_process_id;
    for _ in 0..processes.len() {
        if parent_id == 0 || parent_id == child.process_id {
            return false;
        }
        if parent_id == possible_ancestor.process_id {
            return true;
        }
        let Some(parent) = processes
            .iter()
            .find(|process| process.process_id == parent_id)
        else {
            return false;
        };
        parent_id = parent.parent_process_id;
    }
    false
}

/// An endpoint can disappear between enumerating its index and reading it.
/// Skip only disappearance; permission, service and format errors remain visible.
/// This policy applies to discovery, never to opening a selected microphone.
fn read_inventory_endpoint<T>(
    read: impl FnOnce() -> Result<T, AudioError>,
) -> Result<Option<T>, AudioError> {
    match read() {
        Ok(endpoint) => Ok(Some(endpoint)),
        Err(error) if matches!(error.hresult(), 0xE000020B | 0x800F020B | 0x88890004) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Discovery runs on a control thread. Record failures even when a vanished
/// endpoint is skipped successfully; ordinary healthy enumeration emits nothing.
fn read_inventory_endpoint_logged<T>(
    direction: EndpointDirection,
    index: u32,
    read: impl FnOnce() -> Result<T, AudioError>,
) -> Result<Option<T>, AudioError> {
    let result = read();
    if let Err(error) = &result {
        write_inventory_failure(direction, index, error);
    }
    read_inventory_endpoint(|| result)
}

fn inventory_operation(operation: &'static str) -> impl FnOnce(windows::core::Error) -> AudioError {
    move |error| AudioError::WindowsOperation { operation, error }
}

/// Copy the endpoint ID that `IMMDevice::GetId` returned, then free it.
/// The `windows` crate hands the CoTaskMem string back as a bare `PWSTR`
/// with no destructor; copying it without freeing leaked ~150 bytes per
/// endpoint on every walk (~9 MiB/h while playing, 2026-10-15 app soak).
///
/// # Safety
/// `id` was just returned by a successful `IMMDevice::GetId` and is not
/// freed or used anywhere else.
#[cfg(windows)]
unsafe fn take_endpoint_id(id: windows::core::PWSTR) -> Result<String, AudioError> {
    // SAFETY: caller contract: `id` is a live, NUL-terminated CoTaskMem
    // string owned here. It is read once, then freed exactly once.
    unsafe {
        let text = id.to_string().map_err(|_| AudioError::InvalidUtf16);
        windows::Win32::System::Com::CoTaskMemFree(Some(id.0 as *const core::ffi::c_void));
        text
    }
}

fn write_inventory_failure(direction: EndpointDirection, index: u32, error: &AudioError) {
    use std::io::Write;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_guard) = LOCK.lock() else { return };
    let Some(_process_guard) = acquire_inventory_log_mutex() else {
        return;
    };
    let Some(root) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("TEMP")) else {
        return;
    };
    let directory = std::path::PathBuf::from(root)
        .join("AudioRouter")
        .join("logs");
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let path = directory.join("discovery.jsonl");
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() >= 5 * 1024 * 1024) {
        let previous = directory.join("discovery.previous.jsonl");
        let _ = std::fs::remove_file(&previous);
        let _ = std::fs::rename(&path, previous);
    }
    let entry = inventory_failure_summary(direction, index, error);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = serde_json::to_writer(&mut file, &entry);
        let _ = file.write_all(b"\n");
    }
}

struct InventoryLogMutex(windows::Win32::Foundation::HANDLE);

impl Drop for InventoryLogMutex {
    fn drop(&mut self) {
        // SAFETY: construction owns both this valid handle and the mutex. Drop
        // releases ownership once, then closes the sole owned handle.
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

fn acquire_inventory_log_mutex() -> Option<InventoryLogMutex> {
    use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    // SAFETY: the fixed literal is NUL terminated; default security inherits
    // the current user's ACL. This function runs only on a control thread.
    let handle = unsafe {
        CreateMutexW(
            None,
            false,
            windows::core::w!("Local\\AudioRouter.DiscoveryDiagnostics"),
        )
    }
    .ok()?;
    // SAFETY: handle is valid and owned. A bounded wait prevents logging from
    // indefinitely delaying discovery; abandoned ownership can be released.
    let result = unsafe { WaitForSingleObject(handle, 1000) };
    if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
        Some(InventoryLogMutex(handle))
    } else {
        // SAFETY: no ownership was acquired; close the valid owned handle.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
        None
    }
}

fn inventory_failure_summary(
    direction: EndpointDirection,
    index: u32,
    error: &AudioError,
) -> serde_json::Value {
    serde_json::json!({
        "timeUnixMs": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_millis()).unwrap_or_default(),
        "processId": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "buildId": option_env!("AUDIOROUTER_BUILD_ID").unwrap_or("development"),
        "direction": match direction { EndpointDirection::Capture => "capture", EndpointDirection::Render => "render" },
        "endpointIndex": index,
        "operation": error.operation(),
        "kind": error.kind().code(),
        "hresult": error.hresult(),
        "hresultHex": format!("0x{:08X}", error.hresult()),
        "outcome": if matches!(error.hresult(), 0xE000020B | 0x800F020B | 0x88890004) { "skippedDisappearedEndpoint" } else { "error" },
        "retryable": error.is_retryable(),
    })
}

unsafe fn enumerate_after_com_init() -> Result<Vec<EndpointInfo>, AudioError> {
    use windows::Win32::Media::Audio::{
        eCapture, eRender, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE_ACTIVE, WAVEFORMATEXTENSIBLE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(inventory_operation("inventory.createEnumerator"))?;
    let mut endpoints = Vec::new();
    for (direction, flow) in [
        (EndpointDirection::Capture, eCapture),
        (EndpointDirection::Render, eRender),
    ] {
        let devices = enumerator
            .EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)
            .map_err(inventory_operation("inventory.enumerateActiveEndpoints"))?;
        let count = devices
            .GetCount()
            .map_err(inventory_operation("inventory.getEndpointCount"))?;
        for index in 0..count {
            if let Some(endpoint) = read_inventory_endpoint_logged(direction, index, || {
                let device = devices
                    .Item(index)
                    .map_err(inventory_operation("inventory.getEndpoint"))?;
                let id = take_endpoint_id(
                    device
                        .GetId()
                        .map_err(inventory_operation("inventory.getEndpointId"))?,
                )?;
                let client: IAudioClient = device
                    .Activate(CLSCTX_ALL, None)
                    .map_err(inventory_operation("inventory.activateAudioClient"))?;
                let mut default_period = 0;
                let mut minimum_period = 0;
                client
                    .GetDevicePeriod(Some(&mut default_period), Some(&mut minimum_period))
                    .map_err(inventory_operation("inventory.getDevicePeriod"))?;
                let format = client
                    .GetMixFormat()
                    .map_err(inventory_operation("inventory.getMixFormat"))?;
                let format_value = *format;
                let (channel_mask, subformat_guid) = if format_value.wFormatTag == 0xfffe
                    && format_value.cbSize >= 22
                {
                    let extensible =
                        std::ptr::read_unaligned(format.cast::<WAVEFORMATEXTENSIBLE>());
                    let guid = std::ptr::read_unaligned(std::ptr::addr_of!(extensible.SubFormat));
                    (extensible.dwChannelMask, format!("{guid:?}"))
                } else {
                    (0, String::new())
                };
                let endpoint = EndpointInfo {
                    id,
                    direction,
                    default_period_100ns: default_period,
                    minimum_period_100ns: minimum_period,
                    sample_rate_hz: format_value.nSamplesPerSec,
                    channels: format_value.nChannels,
                    bits_per_sample: format_value.wBitsPerSample,
                    format_tag: format_value.wFormatTag,
                    channel_mask,
                    subformat_guid,
                };
                windows::Win32::System::Com::CoTaskMemFree(Some(format.cast()));
                Ok(endpoint)
            })? {
                endpoints.push(endpoint);
            }
        }
    }
    Ok(endpoints)
}

unsafe fn enumerate_defaults_after_com_init() -> Result<Vec<DefaultEndpointBinding>, AudioError> {
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, IMMDeviceEnumerator,
        MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(inventory_operation("inventory.createEnumerator"))?;
    let mut bindings = Vec::new();
    for (direction, flow) in [
        (EndpointDirection::Capture, eCapture),
        (EndpointDirection::Render, eRender),
    ] {
        for (role, windows_role) in [
            (DefaultEndpointRole::Console, eConsole),
            (DefaultEndpointRole::Multimedia, eMultimedia),
            (DefaultEndpointRole::Communications, eCommunications),
        ] {
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(flow, windows_role) else {
                continue;
            };
            let id = take_endpoint_id(
                device
                    .GetId()
                    .map_err(inventory_operation("inventory.getEndpointId"))?,
            )?;
            bindings.push(DefaultEndpointBinding {
                direction,
                role,
                endpoint_id: id,
            });
        }
    }
    Ok(bindings)
}

unsafe fn enumerate_display_info_after_com_init(
    active_only: bool,
) -> Result<Vec<EndpointDisplayInfo>, AudioError> {
    use windows::Win32::Devices::FunctionDiscovery::{
        PKEY_Device_DeviceDesc, PKEY_Device_DriverInfSection, PKEY_Device_FriendlyName,
    };
    use windows::Win32::Media::Audio::{
        eCapture, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToString};
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, STGM_READ};

    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(inventory_operation("inventory.createEnumerator"))?;
    let mut result = Vec::new();
    for (direction, flow) in [
        (EndpointDirection::Capture, eCapture),
        (EndpointDirection::Render, eRender),
    ] {
        let state_mask = if active_only {
            DEVICE_STATE_ACTIVE
        } else {
            windows::Win32::Media::Audio::DEVICE_STATE(
                windows::Win32::Media::Audio::DEVICE_STATEMASK_ALL,
            )
        };
        let devices = enumerator
            .EnumAudioEndpoints(flow, state_mask)
            .map_err(inventory_operation("inventory.enumerateActiveEndpoints"))?;
        for index in 0..devices
            .GetCount()
            .map_err(inventory_operation("inventory.getEndpointCount"))?
        {
            if let Some(info) = read_inventory_endpoint_logged(direction, index, || {
                let device = devices
                    .Item(index)
                    .map_err(inventory_operation("inventory.getEndpoint"))?;
                let id = take_endpoint_id(
                    device
                        .GetId()
                        .map_err(inventory_operation("inventory.getEndpointId"))?,
                )?;
                let store = device
                    .OpenPropertyStore(STGM_READ)
                    .map_err(inventory_operation("inventory.openPropertyStore"))?;
                let mut value = store
                    .GetValue(&PKEY_Device_FriendlyName)
                    .map_err(inventory_operation("inventory.getFriendlyName"))?;
                let mut buffer = [0_u16; 512];
                let name = PropVariantToString(&value, &mut buffer)
                    .ok()
                    .and_then(|_| {
                        let length = buffer.iter().position(|character| *character == 0)?;
                        String::from_utf16(&buffer[..length]).ok()
                    })
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "Unknown audio endpoint".to_owned());
                PropVariantClear(&mut value).ok();
                // SAFETY: COM is initialized by the inventory wrapper; the store
                // remains owned here. Each owned variant is cleared after copying
                // into a bounded buffer; no borrowed Windows pointer escapes.
                let read_property = |key| -> String {
                    let Ok(mut value) = store.GetValue(key) else {
                        return String::new();
                    };
                    let mut buffer = [0_u16; 512];
                    let text = PropVariantToString(&value, &mut buffer)
                        .ok()
                        .and_then(|_| buffer.iter().position(|c| *c == 0))
                        .and_then(|len| String::from_utf16(&buffer[..len]).ok())
                        .unwrap_or_default();
                    PropVariantClear(&mut value).ok();
                    text
                };
                Ok(EndpointDisplayInfo {
                    id,
                    direction,
                    name,
                    device_description: read_property(&PKEY_Device_DeviceDesc),
                    driver_inf_section: read_property(&PKEY_Device_DriverInfSection),
                    filter_reference: connected_filter_reference(&device),
                })
            })? {
                result.push(info);
            }
        }
    }
    Ok(result)
}

unsafe fn enumerate_states_after_com_init() -> Result<Vec<EndpointStateInfo>, AudioError> {
    use windows::Win32::Media::Audio::{
        eCapture, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATEMASK_ALL,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(inventory_operation("inventory.createEnumerator"))?;
    let mut result = Vec::new();
    for (direction, flow) in [
        (EndpointDirection::Capture, eCapture),
        (EndpointDirection::Render, eRender),
    ] {
        let devices = enumerator
            .EnumAudioEndpoints(
                flow,
                windows::Win32::Media::Audio::DEVICE_STATE(DEVICE_STATEMASK_ALL),
            )
            .map_err(inventory_operation("inventory.enumerateAllEndpoints"))?;
        for index in 0..devices
            .GetCount()
            .map_err(inventory_operation("inventory.getEndpointCount"))?
        {
            if let Some(info) = read_inventory_endpoint_logged(direction, index, || {
                let device = devices
                    .Item(index)
                    .map_err(inventory_operation("inventory.getEndpoint"))?;
                let id = take_endpoint_id(
                    device
                        .GetId()
                        .map_err(inventory_operation("inventory.getEndpointId"))?,
                )?;
                let raw_state = device
                    .GetState()
                    .map_err(inventory_operation("inventory.getEndpointState"))?
                    .0;
                let state = endpoint_state_from_raw(raw_state);
                Ok(EndpointStateInfo {
                    id,
                    direction,
                    state,
                })
            })? {
                result.push(info);
            }
        }
    }
    Ok(result)
}

// Kernel bridge shared-section layout, protocol 1.1. Mirrors
// `AR_BRIDGE_SHARED_HEADER` and its C_ASSERTs in
// drivers/audiorouter-virtual/Source/Inc/bridgeio.h.
const BRIDGE_STATE_OFFSET: usize = 0;
const BRIDGE_HEADER_OFFSET: usize = 8;
const BRIDGE_COUNTERS_OFFSET: usize = 32;
const BRIDGE_SAMPLE_BYTES_OFFSET: usize = 88;
const BRIDGE_READER_SEQUENCE_OFFSET: usize = 96;
const BRIDGE_PACKET_COUNTERS_OFFSET: usize = 104;
const BRIDGE_PAYLOAD_OFFSET: usize = 128;
const BRIDGE_PAYLOAD_OFFSET_V2: usize = 256;

/// Header size of a float64 bridge mapping of `mapping_bytes` for a lease of
/// `channels` × `frames`: 128 (minor 1) or 256 (minor 2), the two sizes the
/// driver accepts at OPEN (spec 17 §5.2). `None` for any other size. VM
/// diagnostics use it to show which layout a running route negotiated.
pub fn native_bridge_header_bytes(
    mapping_bytes: usize,
    channels: u16,
    frames: u16,
) -> Option<usize> {
    let payload = usize::from(channels) * usize::from(frames) * 8;
    [BRIDGE_PAYLOAD_OFFSET, BRIDGE_PAYLOAD_OFFSET_V2]
        .into_iter()
        .find(|header| payload > 0 && mapping_bytes == header + payload)
}

const BRIDGE_SAMPLE_BYTES_FLOAT64: u32 = 8;
/// `AR_BRIDGE_MAX_CHANNELS`: the kernel cable bridge carries up to 7.1. This
/// is separate from the internal 2-channel AudioBridge protocol bound.
pub const NATIVE_DRIVER_MAX_CHANNELS: u16 = 8;
/// `AR_BRIDGE_MAX_PAYLOAD_BYTES`: 8 channels × 4096 frames × 8-byte samples.
pub const NATIVE_DRIVER_MAX_PAYLOAD_BYTES: usize = NATIVE_DRIVER_MAX_CHANNELS as usize
    * audiorouter_protocol::MAX_AUDIO_BRIDGE_FRAMES as usize
    * std::mem::size_of::<f64>();

/// Driver-written stream counters from the shared header (17 §5.2). User
/// mode only reads them; all values are monotonic within one lease.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NativeBridgeStreamCounters {
    pub underrun_frames: u64,
    pub overrun_frames: u64,
    pub sequence_gaps: u64,
    pub non_finite_samples: u64,
    pub format_mismatches: u64,
    pub last_device_position: u64,
    pub last_qpc_time: u64,
}

/// Driver-written `SetWritePacket` outcomes for a render-source lease (17
/// §5.2): how often Windows submitted a packet on time, late (already
/// transferring) or too far ahead. Zero on capture leases and older drivers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NativeBridgePacketCounters {
    pub accepted: u64,
    pub late: u64,
    pub overrun: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeBridgeRegionError {
    InvalidPath,
    Exists,
    BufferTooSmall,
    Busy,
    Empty,
    TornRead,
    StaleGeneration,
    SequenceRegression,
    SequenceExhausted,
    InvalidFrame,
    /// The header does not announce the negotiated float64 sample size, so
    /// the payload must not be interpreted.
    SampleSizeMismatch,
    Io(String),
    Contract(audiorouter_protocol::AudioBridgeContractError),
}

/// The 24-byte v1.1 block header used by the kernel bridge. Payload length is
/// measured in 64-bit samples; the older internal AudioBridge header remains
/// a separate 32-bit contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeBridgeFloat64BlockHeader {
    pub generation: u64,
    pub sequence: u64,
    pub frames: u16,
    pub channels: u16,
    pub payload_bytes: u32,
}

impl NativeBridgeFloat64BlockHeader {
    fn validate(&self) -> Result<(), NativeBridgeRegionError> {
        if self.generation == 0
            || self.sequence == 0
            || !(1..=NATIVE_DRIVER_MAX_CHANNELS).contains(&self.channels)
            || !(1..=audiorouter_protocol::MAX_AUDIO_BRIDGE_FRAMES).contains(&self.frames)
        {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        let expected = usize::from(self.frames)
            .checked_mul(usize::from(self.channels))
            .and_then(|samples| samples.checked_mul(std::mem::size_of::<f64>()))
            .ok_or(NativeBridgeRegionError::InvalidFrame)?;
        if expected > NATIVE_DRIVER_MAX_PAYLOAD_BYTES
            || usize::try_from(self.payload_bytes).ok() != Some(expected)
        {
            return Err(NativeBridgeRegionError::BufferTooSmall);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn bridge_path_is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.file_type().is_symlink()
}

#[cfg(not(windows))]
fn bridge_path_is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// One bounded, file-backed float64 shared-memory slot for the driver broker.
/// The file path is supplied by the authorized broker and is never chosen from
/// a display label. The mapping is control/broker-side; realtime callers should
/// receive a prevalidated handle and use only nonblocking slot operations.
pub struct NativeBridgeRegion {
    // Retained to keep the mapped file alive for the view's lifetime.
    _file: std::fs::File,
    // The driver writes this mapping at any time, so it is a raw map: every
    // access goes through `load`/`store` or an atomic, never through a Rust
    // slice or reference to the bytes (an `MmapMut` slice that another writer
    // changes, or that we write through `as_ptr`, breaks Rust's aliasing
    // rules).
    map: memmap2::MmapRaw,
    channels: u16,
    max_frames: u16,
    payload_offset: usize,
}

impl NativeBridgeRegion {
    pub fn create(
        path: impl AsRef<std::path::Path>,
        channels: u16,
        max_frames: u16,
    ) -> Result<Self, NativeBridgeRegionError> {
        Self::create_with_layout(path, channels, max_frames, BRIDGE_PAYLOAD_OFFSET)
    }

    fn create_with_layout(
        path: impl AsRef<std::path::Path>,
        channels: u16,
        max_frames: u16,
        payload_offset: usize,
    ) -> Result<Self, NativeBridgeRegionError> {
        let path = path.as_ref();
        Self::validate_layout(path, channels, max_frames)?;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    NativeBridgeRegionError::Exists
                } else {
                    NativeBridgeRegionError::Io(error.to_string())
                }
            })?;
        let length = Self::buffer_len(channels, max_frames, payload_offset);
        file.set_len(length as u64)
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))?;
        // The file is resized to the exact mapping length immediately above
        // and stays owned by the region while the view exists.
        let map = memmap2::MmapOptions::new()
            .len(length)
            .map_raw(&file)
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))?;
        let region = Self {
            _file: file,
            map,
            channels,
            max_frames,
            payload_offset,
        };
        // Announce the float64 sample size this client negotiates; the driver
        // rewrites the same value (and resets the counters) at OPEN.
        region.store(
            BRIDGE_SAMPLE_BYTES_OFFSET,
            BRIDGE_SAMPLE_BYTES_FLOAT64.to_le_bytes(),
        );
        Ok(region)
    }

    pub fn open(
        path: impl AsRef<std::path::Path>,
        channels: u16,
        max_frames: u16,
    ) -> Result<Self, NativeBridgeRegionError> {
        Self::open_with_layout(path, channels, max_frames, BRIDGE_PAYLOAD_OFFSET)
    }

    pub fn open_for_driver(
        path: impl AsRef<std::path::Path>,
        channels: u16,
        max_frames: u16,
        driver: &NativeBridgeDriverInfo,
    ) -> Result<Self, NativeBridgeRegionError> {
        Self::open_with_layout(path, channels, max_frames, driver.payload_offset())
    }

    fn open_with_layout(
        path: impl AsRef<std::path::Path>,
        channels: u16,
        max_frames: u16,
        payload_offset: usize,
    ) -> Result<Self, NativeBridgeRegionError> {
        let path = path.as_ref();
        Self::validate_layout(path, channels, max_frames)?;
        // Parent reparse checks do not protect the leaf itself. Refuse a
        // symlink, directory, or other non-regular object before OpenOptions
        // could follow it into an unintended location.
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))?;
        if !metadata.is_file() || bridge_path_is_reparse_point(&metadata) {
            return Err(NativeBridgeRegionError::InvalidPath);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))?;
        let length = Self::buffer_len(channels, max_frames, payload_offset);
        if file
            .metadata()
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))?
            .len()
            < length as u64
        {
            return Err(NativeBridgeRegionError::BufferTooSmall);
        }
        // The existing file was checked to be at least `length` bytes; the
        // file handle remains owned by this region while the view exists.
        let map = memmap2::MmapOptions::new()
            .len(length)
            .map_raw(&file)
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))?;
        Ok(Self {
            _file: file,
            map,
            channels,
            max_frames,
            payload_offset,
        })
    }

    pub fn mapping_bytes(&self) -> usize {
        Self::buffer_len(self.channels, self.max_frames, self.payload_offset)
    }

    /// Bytes before the payload: 128 for protocol minor 1, 256 for minor 2.
    pub fn header_bytes(&self) -> usize {
        self.payload_offset
    }

    /// Count of non-zero bytes in the minor-2 reserved header area (bytes
    /// 128..256, zeroed by the driver at OPEN, spec 17 §5.2). `None` for the
    /// 128-byte layout, which has no such area. Diagnostic only: it reads
    /// the header the driver may write concurrently.
    pub fn nonzero_reserved_header_bytes(&self) -> Option<usize> {
        if self.payload_offset <= BRIDGE_PAYLOAD_OFFSET {
            return None;
        }
        let mut nonzero = 0;
        for offset in (BRIDGE_PAYLOAD_OFFSET..self.payload_offset).step_by(8) {
            let word: [u8; 8] = self.load(offset);
            nonzero += word.iter().filter(|byte| **byte != 0).count();
        }
        Some(nonzero)
    }

    pub fn write(
        &self,
        generation: u64,
        sequence: u64,
        samples: &[f32],
    ) -> Result<(), NativeBridgeRegionError> {
        self.write_with(generation, sequence, samples.len(), |index| {
            f64::from(samples[index])
        })
    }

    /// Publish float64 samples without narrowing them through the legacy
    /// engine's float32 block type.
    pub fn write_f64(
        &self,
        generation: u64,
        sequence: u64,
        samples: &[f64],
    ) -> Result<(), NativeBridgeRegionError> {
        self.write_with(generation, sequence, samples.len(), |index| samples[index])
    }

    fn write_with(
        &self,
        generation: u64,
        sequence: u64,
        sample_count: usize,
        sample_at: impl Fn(usize) -> f64,
    ) -> Result<(), NativeBridgeRegionError> {
        if sample_count == 0 || sample_count % usize::from(self.channels) != 0 {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        let frames = sample_count / usize::from(self.channels);
        if frames > usize::from(self.max_frames) {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        let payload_bytes = sample_count
            .checked_mul(std::mem::size_of::<f64>())
            .and_then(|length| u32::try_from(length).ok())
            .ok_or(NativeBridgeRegionError::InvalidFrame)?;
        let header = NativeBridgeFloat64BlockHeader {
            generation,
            sequence,
            frames: frames as u16,
            channels: self.channels,
            payload_bytes,
        };
        header.validate()?;
        if (0..sample_count).any(|index| !sample_at(index).is_finite()) {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        let state = self.state() as *const std::sync::atomic::AtomicU64;
        // SAFETY: `state` points into this region's live, aligned mapping and
        // remains valid for the duration of the write operation.
        let current = unsafe { (*state).load(std::sync::atomic::Ordering::Acquire) };
        if current & 1 != 0 {
            return Err(NativeBridgeRegionError::Busy);
        }
        // Keep the sequence word representable after both the odd (writer)
        // and even (published) transitions.  Without this check the final
        // release store could saturate at an odd value and permanently make
        // the slot look busy.
        if current > u64::MAX - 2 {
            return Err(NativeBridgeRegionError::SequenceExhausted);
        }
        if current != 0 {
            let previous = u64::from_le_bytes(self.load(BRIDGE_HEADER_OFFSET + 8));
            if sequence <= previous {
                return Err(NativeBridgeRegionError::SequenceRegression);
            }
        }
        // SAFETY: see the state-pointer invariant above; the atomic operation
        // coordinates readers of the same mapped slot.
        unsafe {
            (*state).compare_exchange(
                current,
                current.saturating_add(1),
                std::sync::atomic::Ordering::Acquire,
                std::sync::atomic::Ordering::Relaxed,
            )
        }
        .map_err(|_| NativeBridgeRegionError::Busy)?;
        // The successful state CAS grants this producer the payload until the
        // release store below; `frames <= max_frames` keeps every offset
        // inside the mapping.
        self.store(BRIDGE_HEADER_OFFSET, header.generation.to_le_bytes());
        self.store(BRIDGE_HEADER_OFFSET + 8, header.sequence.to_le_bytes());
        self.store(BRIDGE_HEADER_OFFSET + 16, header.frames.to_le_bytes());
        self.store(BRIDGE_HEADER_OFFSET + 18, header.channels.to_le_bytes());
        self.store(
            BRIDGE_HEADER_OFFSET + 20,
            header.payload_bytes.to_le_bytes(),
        );
        for index in 0..sample_count {
            self.store(
                self.payload_offset + index * 8,
                sample_at(index).to_le_bytes(),
            );
        }
        // SAFETY: the mapping remains owned by `self` until after this store.
        unsafe {
            (*state).store(
                current.saturating_add(2),
                std::sync::atomic::Ordering::Release,
            )
        };
        Ok(())
    }

    pub fn read_into(
        &self,
        expected_generation: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeRegionError> {
        self.read_into_after(expected_generation, 0, samples)
    }

    /// Read only a block newer than the caller's last consumed sequence.
    /// Supplying the floor is required for replay-safe render consumption.
    pub fn read_into_after(
        &self,
        expected_generation: u64,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeRegionError> {
        let header =
            self.read_into_after_with(expected_generation, minimum_sequence, samples, |v| {
                let narrowed = v as f32;
                narrowed.is_finite().then_some(narrowed)
            })?;
        Ok(audiorouter_protocol::AudioBridgeBlockHeader {
            generation: header.generation,
            sequence: header.sequence,
            frames: header.frames,
            channels: header.channels,
            payload_bytes: u32::from(header.frames)
                * u32::from(header.channels)
                * std::mem::size_of::<f32>() as u32,
        })
    }

    pub fn read_into_f64(
        &self,
        expected_generation: u64,
        samples: &mut [f64],
    ) -> Result<NativeBridgeFloat64BlockHeader, NativeBridgeRegionError> {
        self.read_into_f64_after(expected_generation, 0, samples)
    }

    pub fn read_into_f64_after(
        &self,
        expected_generation: u64,
        minimum_sequence: u64,
        samples: &mut [f64],
    ) -> Result<NativeBridgeFloat64BlockHeader, NativeBridgeRegionError> {
        self.read_into_after_with(expected_generation, minimum_sequence, samples, Some)
    }

    fn read_into_after_with<T: Copy + Default>(
        &self,
        expected_generation: u64,
        minimum_sequence: u64,
        samples: &mut [T],
        convert: impl Fn(f64) -> Option<T>,
    ) -> Result<NativeBridgeFloat64BlockHeader, NativeBridgeRegionError> {
        if self.sample_bytes() != BRIDGE_SAMPLE_BYTES_FLOAT64 {
            return Err(NativeBridgeRegionError::SampleSizeMismatch);
        }
        let state = self.state();
        let before = state.load(std::sync::atomic::Ordering::Acquire);
        if before == 0 {
            return Err(NativeBridgeRegionError::Empty);
        }
        if before & 1 != 0 {
            return Err(NativeBridgeRegionError::Busy);
        }
        let header = self.header();
        header.validate()?;
        if header.generation != expected_generation {
            return Err(NativeBridgeRegionError::StaleGeneration);
        }
        if header.sequence <= minimum_sequence {
            return Err(NativeBridgeRegionError::SequenceRegression);
        }
        let sample_count = usize::from(header.frames) * usize::from(header.channels);
        if samples.len() < sample_count {
            return Err(NativeBridgeRegionError::BufferTooSmall);
        }
        // Copy each shared sample once. On malformed or torn input, clear the
        // destination slice so callers cannot accidentally retain a prefix.
        for index in 0..sample_count {
            let value = f64::from_le_bytes(self.load(self.payload_offset + index * 8));
            let Some(converted) = value.is_finite().then(|| convert(value)).flatten() else {
                samples[..sample_count].fill(T::default());
                return Err(NativeBridgeRegionError::InvalidFrame);
            };
            samples[index] = converted;
        }
        if state.load(std::sync::atomic::Ordering::Acquire) != before {
            samples[..sample_count].fill(T::default());
            return Err(NativeBridgeRegionError::TornRead);
        }
        // Acknowledge only after the complete copy is validated. The driver
        // can then publish its next queued render block into this shared slot.
        self.reader_sequence()
            .store(header.sequence, std::sync::atomic::Ordering::Release);
        Ok(header)
    }

    /// Snapshot of the driver-written stream counters. Each field is read
    /// atomically; the set is not a single consistent snapshot.
    pub fn counters(&self) -> NativeBridgeStreamCounters {
        // Counters occupy offsets 32..88, inside the header.
        let field = |index: usize| {
            self.atomic_u64(BRIDGE_COUNTERS_OFFSET + index * 8)
                .load(std::sync::atomic::Ordering::Acquire)
        };
        NativeBridgeStreamCounters {
            underrun_frames: field(0),
            overrun_frames: field(1),
            sequence_gaps: field(2),
            non_finite_samples: field(3),
            format_mismatches: field(4),
            last_device_position: field(5),
            last_qpc_time: field(6),
        }
    }

    /// Snapshot of the driver-written packet outcome counters. Each field is
    /// read atomically; the set is not a single consistent snapshot.
    pub fn packet_counters(&self) -> NativeBridgePacketCounters {
        // Packet counters occupy offsets 104..128, inside the header.
        let field = |index: usize| {
            self.atomic_u64(BRIDGE_PACKET_COUNTERS_OFFSET + index * 8)
                .load(std::sync::atomic::Ordering::Acquire)
        };
        NativeBridgePacketCounters {
            accepted: field(0),
            late: field(1),
            overrun: field(2),
        }
    }

    /// The consumer's last acknowledged sequence: the driver writes it for a
    /// capture-sink lease when it takes a block, so a producer can publish
    /// the next block right away (flow control on the stream's clock).
    pub fn consumer_sequence(&self) -> u64 {
        self.reader_sequence()
            .load(std::sync::atomic::Ordering::Acquire)
    }

    fn sample_bytes(&self) -> u32 {
        const { assert!(BRIDGE_SAMPLE_BYTES_OFFSET % 4 == 0) };
        // SAFETY: offset 88 lies inside the header of the live mapping owned
        // by `self` and is 4-byte aligned from a page-aligned base; the
        // pointer comes from the raw map (no reference covers the bytes) and
        // the reference lives no longer than `self`.
        unsafe {
            &*self
                .map
                .as_ptr()
                .add(BRIDGE_SAMPLE_BYTES_OFFSET)
                .cast::<std::sync::atomic::AtomicU32>()
        }
        .load(std::sync::atomic::Ordering::Acquire)
    }

    fn reader_sequence(&self) -> &std::sync::atomic::AtomicU64 {
        self.atomic_u64(BRIDGE_READER_SEQUENCE_OFFSET)
    }

    /// The 8-byte atomic word at `offset` (a layout constant inside the
    /// header).
    fn atomic_u64(&self, offset: usize) -> &std::sync::atomic::AtomicU64 {
        debug_assert!(offset % 8 == 0 && offset + 8 <= BRIDGE_PAYLOAD_OFFSET);
        // SAFETY: `offset` is a header constant (< `BRIDGE_PAYLOAD_OFFSET`,
        // always mapped) and a multiple of 8 from a page-aligned base, as
        // `AtomicU64` requires. The pointer comes from the raw map, so no Rust
        // reference covers these bytes; concurrent driver writes are atomic
        // operations on the same word. The reference lives no longer than
        // `self`, which owns the mapping.
        unsafe {
            &*self
                .map
                .as_ptr()
                .add(offset)
                .cast::<std::sync::atomic::AtomicU64>()
        }
    }

    /// Copies `N` bytes at `offset` out of the mapping. A torn copy is
    /// possible while a writer runs; the state word decides whether the
    /// copy is used.
    fn load<const N: usize>(&self, offset: usize) -> [u8; N] {
        debug_assert!(offset + N <= self.map.len());
        // SAFETY: callers pass layout-checked offsets (header constants, or
        // payload offsets bounded by `max_frames * channels`), so the range
        // lies inside the live mapping owned by `self`; `[u8; N]` needs no
        // alignment, and the volatile read does not assume the bytes are
        // stable, since the driver may write them.
        unsafe { std::ptr::read_volatile(self.map.as_ptr().add(offset).cast::<[u8; N]>()) }
    }

    /// Writes `bytes` at `offset` into the mapping (the caller holds the
    /// slot through the state word).
    fn store<const N: usize>(&self, offset: usize, bytes: [u8; N]) {
        debug_assert!(offset + N <= self.map.len());
        // SAFETY: as in `load`: the range is layout-checked and inside the
        // live mapping; the raw map hands out a writable pointer without any
        // Rust reference to the bytes, so writing through `&self` aliases
        // nothing.
        unsafe {
            std::ptr::write_volatile(self.map.as_mut_ptr().add(offset).cast::<[u8; N]>(), bytes)
        }
    }

    pub fn flush(&mut self) -> Result<(), NativeBridgeRegionError> {
        self.map
            .flush()
            .map_err(|error| NativeBridgeRegionError::Io(error.to_string()))
    }

    fn validate_layout(
        path: &std::path::Path,
        channels: u16,
        max_frames: u16,
    ) -> Result<(), NativeBridgeRegionError> {
        if !path.is_absolute() || path.as_os_str().is_empty() {
            return Err(NativeBridgeRegionError::InvalidPath);
        }
        let mut current = path.parent();
        while let Some(parent) = current {
            if parent.exists()
                && std::fs::symlink_metadata(parent)
                    .map(|metadata| bridge_path_is_reparse_point(&metadata))
                    .unwrap_or(true)
            {
                return Err(NativeBridgeRegionError::InvalidPath);
            }
            current = parent.parent();
        }
        if !(1..=NATIVE_DRIVER_MAX_CHANNELS).contains(&channels)
            || !(1..=audiorouter_protocol::MAX_AUDIO_BRIDGE_FRAMES).contains(&max_frames)
        {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        Ok(())
    }

    fn buffer_len(channels: u16, max_frames: u16, payload_offset: usize) -> usize {
        payload_offset
            + usize::from(channels) * usize::from(max_frames) * std::mem::size_of::<f64>()
    }

    fn state(&self) -> &std::sync::atomic::AtomicU64 {
        self.atomic_u64(BRIDGE_STATE_OFFSET)
    }

    fn header(&self) -> NativeBridgeFloat64BlockHeader {
        NativeBridgeFloat64BlockHeader {
            generation: u64::from_le_bytes(self.load(BRIDGE_HEADER_OFFSET)),
            sequence: u64::from_le_bytes(self.load(BRIDGE_HEADER_OFFSET + 8)),
            frames: u16::from_le_bytes(self.load(BRIDGE_HEADER_OFFSET + 16)),
            channels: u16::from_le_bytes(self.load(BRIDGE_HEADER_OFFSET + 18)),
            payload_bytes: u32::from_le_bytes(self.load(BRIDGE_HEADER_OFFSET + 20)),
        }
    }

    /// Return the last published sequence while the slot is stable. This is
    /// a control-plane construction helper used when a realtime writer is
    /// recreated over an existing mapping; the callback itself never calls
    /// it.
    fn last_sequence(&self, expected_generation: u64) -> Result<u64, NativeBridgeRegionError> {
        let state = self.state();
        let before = state.load(std::sync::atomic::Ordering::Acquire);
        if before == 0 {
            return Ok(0);
        }
        if before & 1 != 0 {
            return Err(NativeBridgeRegionError::Busy);
        }
        let header = self.header();
        header.validate()?;
        if header.generation != expected_generation {
            return Err(NativeBridgeRegionError::StaleGeneration);
        }
        if header.sequence == 0 {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        if state.load(std::sync::atomic::Ordering::Acquire) != before {
            return Err(NativeBridgeRegionError::TornRead);
        }
        Ok(header.sequence)
    }
}

/// Allocation-free `AudioTap` adapter for the broker's single mapped slot.
///
/// The scratch buffer is allocated at construction. A single engine callback
/// owns a writer in normal operation; the atomic guard makes an accidental
/// concurrent callback fail closed instead of racing the scratch buffer.
pub struct NativeBridgeRealtimeWriter {
    region: std::cell::UnsafeCell<NativeBridgeRegion>,
    generation: u64,
    next_sequence: AtomicU64,
    published_blocks: AtomicU64,
    in_use: AtomicBool,
    scratch: std::cell::UnsafeCell<Vec<f32>>,
}

// The writer's Rust mapping and scratch are exclusively owned by the writer;
// `in_use` admits only one callback at a time. The other mapping participant
// is the external kernel reader, coordinated by the bridge seqlock protocol.
// SAFETY: the region mapping and scratch buffer are owned by the writer and
// reached only through `UnsafeCell`s; every access happens inside the
// `in_use` compare-exchange guard, so at most one thread touches them at a
// time. The mapping stays alive as long as the writer. The other party
// (the kernel reader) coordinates through the bridge seqlock, not through
// Rust references.
unsafe impl Send for NativeBridgeRealtimeWriter {}
// SAFETY: see `Send` above: shared `&self` access is serialized by `in_use`,
// and every other field is atomic or immutable after construction.
unsafe impl Sync for NativeBridgeRealtimeWriter {}

impl NativeBridgeRealtimeWriter {
    pub fn new(
        region: NativeBridgeRegion,
        generation: u64,
    ) -> Result<Self, NativeBridgeRegionError> {
        if generation == 0 {
            return Err(NativeBridgeRegionError::InvalidFrame);
        }
        let sample_count = usize::from(region.channels) * usize::from(region.max_frames);
        let initial_sequence = region.last_sequence(generation)?;
        Ok(Self {
            region: std::cell::UnsafeCell::new(region),
            generation,
            next_sequence: AtomicU64::new(initial_sequence),
            published_blocks: AtomicU64::new(0),
            in_use: AtomicBool::new(false),
            scratch: std::cell::UnsafeCell::new(vec![0.0; sample_count]),
        })
    }

    pub fn published_blocks(&self) -> u64 {
        self.published_blocks.load(Ordering::Relaxed)
    }
}

impl audiorouter_engine::AudioTap for NativeBridgeRealtimeWriter {
    fn on_processed_block(&self, _start_frame: u64, block: &audiorouter_engine::AudioBlock) {
        if self
            .in_use
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        (|| {
            // SAFETY: `in_use` gives this callback exclusive access to the
            // writer-owned mapping until the guard is released.
            let region = unsafe { &*self.region.get() };
            if block.channels() != usize::from(region.channels)
                || block.frames() > usize::from(region.max_frames)
            {
                return;
            }
            // SAFETY: `in_use` gives this callback exclusive access to the
            // preallocated scratch vector until the guard is released.
            let scratch = unsafe { &mut *self.scratch.get() };
            let count = block.channels() * block.frames();
            for frame in 0..block.frames() {
                for channel in 0..block.channels() {
                    let Some(samples) = block.channel(channel) else {
                        return;
                    };
                    scratch[frame * block.channels() + channel] = samples[frame];
                }
            }
            let Some(sequence) = self
                .next_sequence
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                    value.checked_add(1)
                })
                .ok()
                .and_then(|value| value.checked_add(1))
            else {
                return;
            };
            if region
                .write(self.generation, sequence, &scratch[..count])
                .is_ok()
            {
                self.published_blocks.fetch_add(1, Ordering::Relaxed);
            }
        })();
        self.in_use.store(false, Ordering::Release);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeBridgeSessionError {
    InvalidHello(audiorouter_protocol::AudioBridgeContractError),
    Region(NativeBridgeRegionError),
    SequenceExhausted,
    LeaseExpired,
    WrongDirection,
}

/// Negotiated owner of one native bridge slot. The driver mapping carries
/// float64 samples; the legacy f32 methods widen/narrow at this API boundary.
/// Precision-sensitive routes should use the f64 methods and float64 engine.
///
/// The session keeps the protocol identity next to the mapped region so a
/// caller cannot accidentally write a valid block for another bus or graph
/// generation. Construction and opening are control-plane operations;
/// `write` and `read_into` only use caller-owned buffers and the bounded slot.
pub struct NativeBridgeSession {
    hello: audiorouter_protocol::AudioBridgeHello,
    mapping_path: std::path::PathBuf,
    owns_mapping: bool,
    region: NativeBridgeRegion,
    next_sequence: u64,
    last_heartbeat: std::time::Instant,
    /// Set once the kernel accepted OPEN for this mapping. From then on the
    /// driver alone decides whether the lease is alive: its HEARTBEAT renews
    /// an owner's expired lease that no rival reclaimed (spec 17 §5), and its
    /// clock ignores sleep. A local wall-clock deadline would end the route
    /// after any stall longer than `lease_ms` even though the driver kept it.
    driver_authoritative: bool,
}

impl NativeBridgeSession {
    /// Prepare the capture mapping before kernel activation. Invalid samples
    /// or direction remove the newly created file; no broker OPEN has run.
    pub fn create_primed(
        path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
        initial_samples: &[f64],
    ) -> Result<Self, NativeBridgeSessionError> {
        Self::create_prepared(path, hello, BRIDGE_PAYLOAD_OFFSET, Some(initial_samples))
    }

    pub fn create_for_driver(
        path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
        driver: &NativeBridgeDriverInfo,
        initial_samples: Option<&[f64]>,
    ) -> Result<Self, NativeBridgeSessionError> {
        Self::create_prepared(path, hello, driver.payload_offset(), initial_samples)
    }

    fn create_prepared(
        path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
        payload_offset: usize,
        initial_samples: Option<&[f64]>,
    ) -> Result<Self, NativeBridgeSessionError> {
        let mut session = Self::create_with_layout(path, hello, payload_offset)?;
        let Some(initial_samples) = initial_samples else {
            return Ok(session);
        };
        if let Err(error) = session.write_f64(initial_samples) {
            let _ = session.remove_owned_mapping();
            return Err(error);
        }
        Ok(session)
    }

    pub fn create(
        path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeSessionError> {
        Self::create_with_layout(path, hello, BRIDGE_PAYLOAD_OFFSET)
    }

    fn create_with_layout(
        path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
        payload_offset: usize,
    ) -> Result<Self, NativeBridgeSessionError> {
        hello
            .validate_with_max_channels(NATIVE_DRIVER_MAX_CHANNELS)
            .map_err(NativeBridgeSessionError::InvalidHello)?;
        let mapping_path = path.as_ref().to_path_buf();
        let region = NativeBridgeRegion::create_with_layout(
            &mapping_path,
            hello.channels,
            hello.frames_per_quantum,
            payload_offset,
        )
        .map_err(NativeBridgeSessionError::Region)?;
        Ok(Self {
            hello,
            mapping_path,
            owns_mapping: true,
            region,
            next_sequence: 0,
            last_heartbeat: std::time::Instant::now(),
            driver_authoritative: false,
        })
    }

    pub fn open(
        path: impl AsRef<std::path::Path>,
        hello: audiorouter_protocol::AudioBridgeHello,
    ) -> Result<Self, NativeBridgeSessionError> {
        hello
            .validate_with_max_channels(NATIVE_DRIVER_MAX_CHANNELS)
            .map_err(NativeBridgeSessionError::InvalidHello)?;
        let mapping_path = path.as_ref().to_path_buf();
        let region =
            NativeBridgeRegion::open(&mapping_path, hello.channels, hello.frames_per_quantum)
                .map_err(NativeBridgeSessionError::Region)?;
        Ok(Self {
            hello,
            mapping_path,
            owns_mapping: false,
            region,
            next_sequence: 0,
            last_heartbeat: std::time::Instant::now(),
            driver_authoritative: false,
        })
    }

    /// A second view of this session's mapping with the same header layout,
    /// for a worker thread. Opening the path with [`NativeBridgeRegion::open`]
    /// instead would assume the 128-byte layout and, on a protocol 1.2 lease,
    /// read and write PCM 128 bytes early, inside the reserved header area
    /// (VM night 2026-12-01).
    pub fn open_view(&self) -> Result<NativeBridgeRegion, NativeBridgeRegionError> {
        NativeBridgeRegion::open_with_layout(
            &self.mapping_path,
            self.hello.channels,
            self.hello.frames_per_quantum,
            self.region.payload_offset,
        )
    }

    /// Driver-written stream counters from this session's mapped header.
    pub fn counters(&self) -> NativeBridgeStreamCounters {
        self.region.counters()
    }

    /// See [`NativeBridgeRegion::packet_counters`].
    pub fn packet_counters(&self) -> NativeBridgePacketCounters {
        self.region.packet_counters()
    }

    /// See [`NativeBridgeRegion::consumer_sequence`].
    pub fn consumer_sequence(&self) -> u64 {
        self.region.consumer_sequence()
    }

    pub fn hello(&self) -> &audiorouter_protocol::AudioBridgeHello {
        &self.hello
    }

    pub fn mapping_bytes(&self) -> usize {
        self.region.mapping_bytes()
    }

    /// Open a separate producer mapping after negotiation. Preparation may
    /// allocate and map; the returned writer's tap callback is bounded and
    /// nonblocking.
    pub fn realtime_writer(&self) -> Result<NativeBridgeRealtimeWriter, NativeBridgeSessionError> {
        if self.hello.direction != audiorouter_protocol::AudioBridgeDirection::CaptureSink {
            return Err(NativeBridgeSessionError::WrongDirection);
        }
        let region = NativeBridgeRegion::open_with_layout(
            &self.mapping_path,
            self.hello.channels,
            self.hello.frames_per_quantum,
            self.region.payload_offset,
        )
        .map_err(NativeBridgeSessionError::Region)?;
        NativeBridgeRealtimeWriter::new(region, self.hello.generation)
            .map_err(NativeBridgeSessionError::Region)
    }

    pub fn write(&mut self, samples: &[f32]) -> Result<u64, NativeBridgeSessionError> {
        self.write_at(std::time::Instant::now(), samples)
    }

    pub fn write_f64(&mut self, samples: &[f64]) -> Result<u64, NativeBridgeSessionError> {
        if self.hello.direction != audiorouter_protocol::AudioBridgeDirection::CaptureSink {
            return Err(NativeBridgeSessionError::WrongDirection);
        }
        self.ensure_lease_at(std::time::Instant::now())?;
        let sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(NativeBridgeSessionError::SequenceExhausted)?;
        self.region
            .write_f64(self.hello.generation, sequence, samples)
            .map_err(NativeBridgeSessionError::Region)?;
        self.next_sequence = sequence;
        Ok(sequence)
    }

    fn write_at(
        &mut self,
        now: std::time::Instant,
        samples: &[f32],
    ) -> Result<u64, NativeBridgeSessionError> {
        if self.hello.direction != audiorouter_protocol::AudioBridgeDirection::CaptureSink {
            return Err(NativeBridgeSessionError::WrongDirection);
        }
        self.ensure_lease_at(now)?;
        let sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(NativeBridgeSessionError::SequenceExhausted)?;
        self.region
            .write(self.hello.generation, sequence, samples)
            .map_err(NativeBridgeSessionError::Region)?;
        self.next_sequence = sequence;
        Ok(sequence)
    }

    pub fn read_into(
        &self,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeSessionError> {
        self.read_into_after(0, samples)
    }

    /// Read a render-source block newer than the caller's last consumed
    /// sequence. This makes reconnect/polling replay policy explicit.
    pub fn read_into_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeSessionError> {
        self.read_into_at(std::time::Instant::now(), minimum_sequence, samples)
    }

    pub fn read_into_f64(
        &self,
        samples: &mut [f64],
    ) -> Result<NativeBridgeFloat64BlockHeader, NativeBridgeSessionError> {
        self.read_into_f64_after(0, samples)
    }

    pub fn read_into_f64_after(
        &self,
        minimum_sequence: u64,
        samples: &mut [f64],
    ) -> Result<NativeBridgeFloat64BlockHeader, NativeBridgeSessionError> {
        if self.hello.direction != audiorouter_protocol::AudioBridgeDirection::RenderSource {
            return Err(NativeBridgeSessionError::WrongDirection);
        }
        self.ensure_lease_at(std::time::Instant::now())?;
        self.region
            .read_into_f64_after(self.hello.generation, minimum_sequence, samples)
            .map_err(NativeBridgeSessionError::Region)
    }

    fn read_into_at(
        &self,
        now: std::time::Instant,
        minimum_sequence: u64,
        samples: &mut [f32],
    ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeSessionError> {
        if self.hello.direction != audiorouter_protocol::AudioBridgeDirection::RenderSource {
            return Err(NativeBridgeSessionError::WrongDirection);
        }
        self.ensure_lease_at(now)?;
        self.region
            .read_into_after(self.hello.generation, minimum_sequence, samples)
            .map_err(NativeBridgeSessionError::Region)
    }

    pub fn flush(&mut self) -> Result<(), NativeBridgeSessionError> {
        self.region
            .flush()
            .map_err(NativeBridgeSessionError::Region)
    }

    /// Release the mapped view and remove the file only when this session
    /// created it. Opened driver-owned mappings are deliberately retained.
    pub fn remove_owned_mapping(self) -> Result<(), NativeBridgeSessionError> {
        let Self {
            mapping_path,
            owns_mapping,
            region,
            ..
        } = self;
        drop(region);
        if !owns_mapping {
            return Ok(());
        }
        match std::fs::remove_file(mapping_path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(NativeBridgeSessionError::Region(
                NativeBridgeRegionError::Io(error.to_string()),
            )),
        }
    }

    pub fn heartbeat(&mut self) -> Result<(), NativeBridgeSessionError> {
        self.heartbeat_at(std::time::Instant::now())
    }

    pub fn heartbeat_at(
        &mut self,
        now: std::time::Instant,
    ) -> Result<(), NativeBridgeSessionError> {
        self.ensure_lease_at(now)?;
        self.last_heartbeat = now;
        Ok(())
    }

    /// Hand lease validity to the kernel broker. Call only after the driver
    /// accepted OPEN for this session's mapping; the owner must then send
    /// every HEARTBEAT to the driver and treat its refusal as the loss.
    pub fn defer_lease_to_driver(&mut self) {
        self.driver_authoritative = true;
    }

    pub fn is_lease_expired_at(&self, now: std::time::Instant) -> bool {
        if self.driver_authoritative {
            return false;
        }
        self.lease_elapsed_at(now).is_some_and(|elapsed| {
            elapsed > std::time::Duration::from_millis(u64::from(self.hello.lease_ms))
        })
    }

    fn ensure_lease_at(&self, now: std::time::Instant) -> Result<(), NativeBridgeSessionError> {
        if self.is_lease_expired_at(now) {
            Err(NativeBridgeSessionError::LeaseExpired)
        } else {
            Ok(())
        }
    }

    fn lease_elapsed_at(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        now.checked_duration_since(self.last_heartbeat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_engine::AudioTap;

    fn float_bytes(samples: &[f32]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    fn float_samples(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(4)
            .map(|sample| f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]))
            .collect()
    }

    #[test]
    fn stereo_plays_on_the_first_two_channels_of_any_wider_float_device() {
        // Owner decision A4: a stereo route plays into the front left/right of
        // a multichannel output; every other channel is exactly silent.
        let source = float_bytes(&[0.25, -0.5, 0.75, -1.0, 0.125, 0.0625]);
        for channels in [3_usize, 4, 6, 8, 16] {
            // Pre-fill the device buffer with noise: every byte must be written.
            let mut device = vec![0xA5_u8; 3 * channels * 4];
            widen_float32_frames(&source, 8, &mut device, channels * 4).unwrap();
            let samples = float_samples(&device);
            for (frame, expected) in [[0.25, -0.5], [0.75, -1.0], [0.125, 0.0625]]
                .iter()
                .enumerate()
            {
                let row = &samples[frame * channels..(frame + 1) * channels];
                assert_eq!(&row[..2], expected, "{channels} channels, frame {frame}");
                assert!(
                    row[2..].iter().all(|sample| sample.to_bits() == 0),
                    "{channels} channels, frame {frame}: {row:?}"
                );
            }
        }
    }

    #[test]
    fn widening_accepts_an_equal_width_and_refuses_partial_or_oversized_frames() {
        let source = float_bytes(&[0.5, -0.5]);
        let mut same = vec![0_u8; 8];
        widen_float32_frames(&source, 8, &mut same, 8).unwrap();
        assert_eq!(same, source);
        let mut device = vec![0_u8; 32];
        // A partial source frame, a stride that is not whole float32 samples, a
        // source wider than the device frame and a device buffer too short for
        // the frames are all refused without writing past the buffer.
        assert!(widen_float32_frames(&source[..6], 8, &mut device, 32).is_err());
        assert!(widen_float32_frames(&source, 6, &mut device, 32).is_err());
        assert!(widen_float32_frames(&source, 8, &mut device[..4], 4).is_err());
        assert!(widen_float32_frames(&source, 8, &mut device[..16], 32).is_err());
        assert!(widen_float32_frames(&source, 0, &mut device, 32).is_err());
    }

    #[test]
    fn only_ieee_float32_mix_formats_may_be_widened() {
        use windows::Win32::Media::Audio::{WAVEFORMATEX, WAVEFORMATEXTENSIBLE};
        let plain = |tag: u16, bits: u16| WAVEFORMATEX {
            wFormatTag: tag,
            nChannels: 8,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 8 * u32::from(bits / 8),
            nBlockAlign: 8 * (bits / 8),
            wBitsPerSample: bits,
            cbSize: 0,
        };
        let extensible = |data1: u32| {
            let mut format = WAVEFORMATEXTENSIBLE {
                Format: plain(0xFFFE, 32),
                ..Default::default()
            };
            format.Format.cbSize = 22;
            format.dwChannelMask = 0x63F;
            format.SubFormat = windows::core::GUID::from_values(
                data1,
                0,
                0x0010,
                [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71],
            );
            format
        };
        let float_ext = extensible(3);
        let pcm32_ext = extensible(1);
        // SAFETY: each pointer refers to a live local of the matching layout.
        unsafe {
            assert!(mix_format_is_float32(&plain(3, 32)));
            assert!(!mix_format_is_float32(&plain(1, 16)));
            assert!(!mix_format_is_float32(&plain(1, 32)));
            assert!(mix_format_is_float32(std::ptr::addr_of!(float_ext).cast()));
            assert!(!mix_format_is_float32(std::ptr::addr_of!(pcm32_ext).cast()));
        }
    }

    #[test]
    fn requested_rate_keeps_layout_and_updates_the_byte_rate() {
        let mix = |rate: u32| windows::Win32::Media::Audio::WAVEFORMATEX {
            wFormatTag: 0xFFFE,
            nChannels: 8,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 32,
            nBlockAlign: 32,
            wBitsPerSample: 32,
            cbSize: 22,
        };
        // A 96 kHz 7.1 float mix is asked for at 48 kHz: only the rate changes.
        let mut format = mix(96_000);
        // SAFETY: `format` is a live, exclusively borrowed local WAVEFORMATEX.
        assert!(unsafe { request_sample_rate(&mut format, Some(48_000)) });
        let (rate, bytes, channels, align) = (
            format.nSamplesPerSec,
            format.nAvgBytesPerSec,
            format.nChannels,
            format.nBlockAlign,
        );
        assert_eq!((rate, bytes, channels, align), (48_000, 48_000 * 32, 8, 32));
        // Already at the rate, no request, or an implausible rate: unchanged, no SRC flag.
        for request in [Some(48_000), None, Some(7_999), Some(192_001)] {
            let mut format = mix(48_000);
            // SAFETY: `format` is a live, exclusively borrowed local WAVEFORMATEX.
            assert!(!unsafe { request_sample_rate(&mut format, request) });
            let rate = format.nSamplesPerSec;
            assert_eq!(rate, 48_000);
        }
        let mut format = mix(44_100);
        // SAFETY: `format` is a live, exclusively borrowed local WAVEFORMATEX.
        assert!(unsafe { request_sample_rate(&mut format, Some(48_000)) });
    }

    #[test]
    fn multi_input_feeder_submits_coherent_sources_to_both_outputs() {
        const FRAMES: usize = audiorouter_engine::PROCESSING_QUANTUM_FRAMES;
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};

        let node = |id: &str, kind, direction: PortDirection| Node {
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
        };
        let session = Session {
            id: EntityId::new("adapter-fanout"),
            name: "adapter fanout".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![
                node("left", NodeKind::PhysicalInput, PortDirection::Output),
                node("right", NodeKind::PhysicalInput, PortDirection::Output),
                Node {
                    id: EntityId::new("mixer"),
                    kind: NodeKind::Mixer,
                    type_version: 1,
                    name: "mixer".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![
                        Port {
                            name: "main".into(),
                            direction: PortDirection::Input,
                            channels: 1,
                        },
                        Port {
                            name: "out".into(),
                            direction: PortDirection::Output,
                            channels: 1,
                        },
                    ],
                },
                node("first", NodeKind::PhysicalOutput, PortDirection::Input),
                node("second", NodeKind::PhysicalOutput, PortDirection::Input),
            ],
            edges: vec![
                Edge {
                    id: EntityId::new("left-mixer"),
                    source_node: EntityId::new("left"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("mixer"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("right-mixer"),
                    source_node: EntityId::new("right"),
                    source_port: "main".into(),
                    destination_node: EntityId::new("mixer"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("mixer-first"),
                    source_node: EntityId::new("mixer"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("first"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
                Edge {
                    id: EntityId::new("mixer-second"),
                    source_node: EntityId::new("mixer"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("second"),
                    destination_port: "main".into(),
                    matrix: vec![1.0],
                    enabled: true,
                },
            ],
        };
        let graph = audiorouter_engine::compile_mixer_fanout_session(
            &session,
            audiorouter_engine::RuntimeGeneration::new(4),
        )
        .unwrap();
        let channels = graph.mixer_channels();
        let mixer =
            audiorouter_engine::RealtimeMixerFanout::new(graph, 4, &[1, 1], channels, FRAMES)
                .unwrap();
        let mut feeder = WasapiMultiInputFanout::new(mixer, &[1, 1], FRAMES, 4 * FRAMES).unwrap();

        struct Source {
            samples: Vec<f32>,
            reported_frames: u32,
            flags: u32,
        }
        impl AudioCaptureSource for Source {
            fn next_packet_into(
                &self,
                destination: &mut [u8],
                bytes_per_frame: usize,
            ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
                let bytes = self.samples.len() * std::mem::size_of::<f32>();
                assert_eq!(bytes_per_frame, std::mem::size_of::<f32>());
                for (target, sample) in destination[..bytes]
                    .chunks_exact_mut(4)
                    .zip(self.samples.iter().copied())
                {
                    target.copy_from_slice(&sample.to_ne_bytes());
                }
                Ok(Some((
                    CapturePacket {
                        frames: self.reported_frames,
                        flags: self.flags,
                        device_position: 0,
                        qpc_position: 0,
                    },
                    bytes,
                )))
            }
        }
        let left = Source {
            samples: vec![0.25; FRAMES],
            reported_frames: FRAMES as u32,
            flags: 0,
        };
        // Windows reports lost data before this input's packet.
        let right = Source {
            samples: vec![0.5; FRAMES],
            reported_frames: FRAMES as u32,
            flags: windows::Win32::Media::Audio::AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32,
        };
        let captures: [&dyn AudioCaptureSource; 2] = [&left, &right];
        struct CountingTap(std::sync::atomic::AtomicUsize);
        impl audiorouter_engine::AudioTap for CountingTap {
            fn on_processed_block(
                &self,
                _start_frame: u64,
                block: &audiorouter_engine::AudioBlock,
            ) {
                assert_eq!(block.channel(0).unwrap(), &[0.75; FRAMES][..]);
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let first_tap = CountingTap(std::sync::atomic::AtomicUsize::new(0));
        let second_tap = CountingTap(std::sync::atomic::AtomicUsize::new(0));
        let mut first = audiorouter_engine::AudioBlock::new(1, FRAMES).unwrap();
        let mut second = audiorouter_engine::AudioBlock::new(1, FRAMES).unwrap();
        let mut destinations: [&mut audiorouter_engine::AudioBlock; 2] = [&mut first, &mut second];
        let taps: [&dyn audiorouter_engine::AudioTap; 2] = [&first_tap, &second_tap];
        let (result, delivered) = feeder
            .pump_and_process_taps(&captures, 128, &mut destinations, &taps)
            .unwrap();
        assert_eq!(first.channel(0).unwrap(), &[0.75; FRAMES][..]);
        assert_eq!(second.channel(0).unwrap(), &[0.75; FRAMES][..]);
        assert_eq!(result.packets, 2);
        assert_eq!(result.processed_quanta, 2);
        assert_eq!(delivered, 2);
        assert_eq!(feeder.input_discontinuities(), &[0, 1]);
        assert_eq!(first_tap.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(second_tap.0.load(std::sync::atomic::Ordering::Relaxed), 1);
        feeder.reset();
        let branch_one_tap = CountingTap(std::sync::atomic::AtomicUsize::new(0));
        let branch_two_tap = CountingTap(std::sync::atomic::AtomicUsize::new(0));
        let mut first_tap_set = audiorouter_engine::AudioTapSet::new();
        first_tap_set.add(branch_one_tap).unwrap();
        first_tap_set
            .add(CountingTap(std::sync::atomic::AtomicUsize::new(0)))
            .unwrap();
        let mut second_tap_set = audiorouter_engine::AudioTapSet::new();
        second_tap_set.add(branch_two_tap).unwrap();
        second_tap_set
            .add(CountingTap(std::sync::atomic::AtomicUsize::new(0)))
            .unwrap();
        let mut first = audiorouter_engine::AudioBlock::new(1, FRAMES).unwrap();
        let mut second = audiorouter_engine::AudioBlock::new(1, FRAMES).unwrap();
        let mut destinations: [&mut audiorouter_engine::AudioBlock; 2] = [&mut first, &mut second];
        let tap_sets: [&audiorouter_engine::AudioTapSet; 2] = [&first_tap_set, &second_tap_set];
        let (result, delivered) = feeder
            .pump_and_process_tap_sets(&captures, 256, &mut destinations, &tap_sets)
            .unwrap();
        assert_eq!(result.processed_quanta, 2);
        assert_eq!(delivered, 2);
        assert_eq!(first_tap_set.len(), 2);
        assert_eq!(second_tap_set.len(), 2);

        struct LargeSource {
            samples: Vec<f32>,
        }
        impl AudioCaptureSource for LargeSource {
            fn next_packet_into(
                &self,
                destination: &mut [u8],
                bytes_per_frame: usize,
            ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
                assert_eq!(bytes_per_frame, std::mem::size_of::<f32>());
                let bytes = self.samples.len() * std::mem::size_of::<f32>();
                for (target, sample) in destination[..bytes]
                    .chunks_exact_mut(4)
                    .zip(self.samples.iter().copied())
                {
                    target.copy_from_slice(&sample.to_ne_bytes());
                }
                Ok(Some((
                    CapturePacket {
                        frames: self.samples.len() as u32,
                        flags: 0,
                        device_position: 0,
                        qpc_position: 0,
                    },
                    bytes,
                )))
            }
        }
        feeder.reset();
        let large_left = LargeSource {
            samples: vec![0.25; 2 * FRAMES],
        };
        let large_right = LargeSource {
            samples: vec![0.5; 2 * FRAMES],
        };
        let large_captures: [&dyn AudioCaptureSource; 2] = [&large_left, &large_right];
        let large_result = feeder.pump_inputs(&large_captures).unwrap();
        assert_eq!(large_result.packets, 2);
        assert_eq!(large_result.processed_quanta, 4);

        let malformed = Source {
            samples: vec![0.25; FRAMES],
            reported_frames: 1,
            flags: 0,
        };
        let malformed_captures: [&dyn AudioCaptureSource; 2] = [&malformed, &right];
        assert!(matches!(
            feeder.pump_inputs(&malformed_captures),
            Err(WasapiMultiInputFanoutError::Audio(
                AudioError::InvalidFrameSize
            ))
        ));

        // Packets a stall left queued, by age at pickup (100 ns).
        struct Backlog {
            ages: std::cell::RefCell<std::collections::VecDeque<u64>>,
        }
        impl AudioCaptureSource for Backlog {
            fn next_packet_into(
                &self,
                destination: &mut [u8],
                _bytes_per_frame: usize,
            ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
                let Some(age) = self.ages.borrow_mut().pop_front() else {
                    return Ok(None);
                };
                destination[..FRAMES * 4].fill(0);
                Ok(Some((
                    CapturePacket {
                        frames: FRAMES as u32,
                        flags: 0,
                        device_position: 0,
                        qpc_position: qpc_now_100ns().unwrap() - age,
                    },
                    FRAMES * 4,
                )))
            }
            fn has_queued_packet(&self) -> bool {
                !self.ages.borrow().is_empty()
            }
        }
        feeder.reset();
        let backlog = Backlog {
            ages: std::cell::RefCell::new([1_000_000, 900_000, 50_000].into()),
        };
        let backlog_captures: [&dyn AudioCaptureSource; 2] = [&backlog, &right];
        for _ in 0..3 {
            feeder.pump_inputs(&backlog_captures).unwrap();
        }
        // Both stale packets are skipped; the newest one is kept.
        assert_eq!(feeder.input_trimmed_packets(), &[2, 0]);
        assert_eq!(feeder.mixer().input_ring(0).unwrap().ready(), 1);
        // An old packet with nothing newer behind it is never dropped.
        feeder.reset();
        let alone = Backlog {
            ages: std::cell::RefCell::new([1_000_000].into()),
        };
        let alone_captures: [&dyn AudioCaptureSource; 2] = [&alone, &right];
        feeder.pump_inputs(&alone_captures).unwrap();
        assert_eq!(feeder.input_trimmed_packets(), &[2, 0]);
        assert_eq!(feeder.mixer().input_ring(0).unwrap().ready(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn binaural_converter_turns_seven_one_packets_into_stereo_frames() {
        struct Speakers {
            frames: usize,
        }
        impl AudioCaptureSource for Speakers {
            fn next_packet_into(
                &self,
                destination: &mut [u8],
                bytes_per_frame: usize,
            ) -> Result<Option<(CapturePacket, usize)>, AudioError> {
                assert_eq!(bytes_per_frame, 8 * std::mem::size_of::<f32>());
                let bytes = self.frames * bytes_per_frame;
                assert!(
                    destination.len() >= bytes,
                    "converter limits reads to its destination"
                );
                for (frame, chunk) in destination[..bytes]
                    .chunks_exact_mut(bytes_per_frame)
                    .enumerate()
                {
                    // Side-right speaker (channel 7) only: a sparse (broadband) impulse train.
                    for (channel, sample) in chunk.chunks_exact_mut(4).enumerate() {
                        let value = if channel == 7 && frame % 37 == 0 {
                            0.5f32
                        } else {
                            0.0
                        };
                        sample.copy_from_slice(&value.to_ne_bytes());
                    }
                }
                Ok(Some((
                    CapturePacket {
                        frames: self.frames as u32,
                        flags: 0,
                        device_position: 0,
                        qpc_position: 0,
                    },
                    bytes,
                )))
            }
        }
        let mut converter = BinauralPacketConverter::new(8, 0, 480, Default::default()).unwrap();
        let mut destination = vec![0u8; 480 * 8];
        let (packet, bytes) = converter
            .next_packet_into(&Speakers { frames: 480 }, &mut destination, 8)
            .unwrap()
            .unwrap();
        assert_eq!((packet.frames, bytes), (480, 480 * 8));
        let samples = destination
            .chunks_exact(4)
            .map(|bytes| f32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            .collect::<Vec<_>>();
        let energy = |ear: usize| {
            samples
                .iter()
                .skip(ear)
                .step_by(2)
                .map(|v| v * v)
                .sum::<f32>()
        };
        assert!(
            energy(1) > 4.0 * energy(0),
            "side-right source lands in the right ear"
        );
        assert!(matches!(
            converter.next_packet_into(&Speakers { frames: 4 }, &mut destination, 4),
            Err(AudioError::InvalidFrameSize)
        ));
    }

    #[test]
    #[ignore = "opens a live loopback capture of AUDIOROUTER_BINAURAL_LOOPBACK_ENDPOINT; renders nothing"]
    fn live_binaural_loopback_reads_a_surround_render_endpoint() {
        let endpoint_id = std::env::var("AUDIOROUTER_BINAURAL_LOOPBACK_ENDPOINT")
            .expect("explicit render endpoint id");
        let endpoint = enumerate_active_endpoints()
            .unwrap()
            .into_iter()
            .find(|endpoint| {
                endpoint.id == endpoint_id && endpoint.direction == EndpointDirection::Render
            })
            .expect("active render endpoint");
        // Opening and packet delivery only; production also requires 48 kHz.
        assert!(endpoint.is_ieee_float32(), "{endpoint:?}");
        let channels = usize::from(endpoint.channels);
        let capture = SharedCapture::open_loopback(&endpoint_id).unwrap();
        if !matches!(channels, 6 | 8) {
            // A stereo endpoint checks loopback delivery without rendering.
            let mut capture = capture;
            capture.start().unwrap();
            let mut raw = vec![0u8; MAX_FLOAT32_ACCUMULATOR_FRAMES * channels * 4];
            let (mut packets, mut frames) = (0usize, 0usize);
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < deadline {
                while let Some((packet, _)) =
                    capture.next_packet_into(&mut raw, channels * 4).unwrap()
                {
                    packets += 1;
                    frames += packet.frames as usize;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            capture.stop().unwrap();
            eprintln!("loopback {channels} ch (no rendering): {packets} packets, {frames} frames in 500 ms");
            return;
        }
        let mut binaural =
            BinauralCapture::new(capture, channels, endpoint.channel_mask, Default::default())
                .unwrap();
        binaural.start().unwrap();
        let mut destination = vec![0u8; MAX_FLOAT32_ACCUMULATOR_FRAMES * 8];
        let (mut packets, mut frames, mut peak) = (0usize, 0usize, 0.0f32);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while std::time::Instant::now() < deadline {
            while let Some((packet, bytes)) =
                binaural.next_packet_into(&mut destination, 8).unwrap()
            {
                packets += 1;
                frames += packet.frames as usize;
                for sample in destination[..bytes].chunks_exact(4) {
                    peak = peak.max(
                        f32::from_ne_bytes([sample[0], sample[1], sample[2], sample[3]]).abs(),
                    );
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        binaural.stop().unwrap();
        eprintln!(
            "loopback {channels} ch mask {:#x}: {packets} packets, {frames} frames in 500 ms, stereo peak {peak}",
            endpoint.channel_mask
        );
    }

    #[test]
    fn native_render_source_transient_read_failures_fail_closed_to_silence() {
        let transient = [
            NativeBridgeRegionError::Empty,
            NativeBridgeRegionError::Busy,
            NativeBridgeRegionError::TornRead,
            NativeBridgeRegionError::SequenceRegression,
            NativeBridgeRegionError::StaleGeneration,
        ];
        for region_error in transient {
            assert!(native_bridge_input_error_is_silence(
                &NativeBridgeControllerError::Session(NativeBridgeSessionError::Region(
                    region_error,
                ))
            ));
        }
        assert!(!native_bridge_input_error_is_silence(
            &NativeBridgeControllerError::Session(NativeBridgeSessionError::LeaseExpired)
        ));
        assert!(!native_bridge_input_error_is_silence(
            &NativeBridgeControllerError::Session(NativeBridgeSessionError::SequenceExhausted)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_render_source_pump_accepts_injected_blocks_and_rejects_replays() {
        struct Source {
            replay: bool,
        }

        impl NativeRenderSource for Source {
            fn read_into_after(
                &self,
                _minimum_sequence: u64,
                samples: &mut [f32],
            ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError>
            {
                if self.replay {
                    return Err(NativeBridgeControllerError::Session(
                        NativeBridgeSessionError::Region(
                            NativeBridgeRegionError::SequenceRegression,
                        ),
                    ));
                }
                samples[..128].fill(0.25);
                Ok(audiorouter_protocol::AudioBridgeBlockHeader {
                    generation: 1,
                    sequence: 7,
                    frames: 64,
                    channels: 2,
                    payload_bytes: 512,
                })
            }
        }

        struct Sink;
        impl RenderSink for Sink {
            fn submit_bytes(
                &self,
                _source: &[u8],
                _bytes_per_frame: usize,
            ) -> Result<u32, AudioError> {
                Ok(0)
            }
        }

        let mut bridge = WasapiSchedulerBridge::new(2, 2, 64, 64).unwrap();
        let mut last_sequence = 0;
        let result = bridge
            .pump_from_native_render_source(
                &Source { replay: false },
                &Sink,
                &mut last_sequence,
                None,
            )
            .unwrap();
        assert_eq!(result.packets, 1);
        assert_eq!(result.processed_quanta, 1);
        assert_eq!(last_sequence, 7);

        let result = bridge
            .pump_from_native_render_source(
                &Source { replay: true },
                &Sink,
                &mut last_sequence,
                None,
            )
            .unwrap();
        assert_eq!(result.packets, 1);
        assert_eq!(result.processed_quanta, 1);
        assert_eq!(last_sequence, 7);
    }

    #[cfg(windows)]
    #[test]
    fn native_render_source_pump_forwards_processed_quanta_to_tap_set() {
        struct Source;

        impl NativeRenderSource for Source {
            fn read_into_after(
                &self,
                _minimum_sequence: u64,
                samples: &mut [f32],
            ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError>
            {
                samples[..128].fill(0.5);
                Ok(audiorouter_protocol::AudioBridgeBlockHeader {
                    generation: 1,
                    sequence: 1,
                    frames: 64,
                    channels: 2,
                    payload_bytes: 512,
                })
            }
        }

        struct Sink;
        impl RenderSink for Sink {
            fn submit_bytes(
                &self,
                _source: &[u8],
                _bytes_per_frame: usize,
            ) -> Result<u32, AudioError> {
                Ok(0)
            }
        }

        struct CountingTap(std::sync::Arc<std::sync::atomic::AtomicU64>);
        impl AudioTap for CountingTap {
            fn on_processed_block(
                &self,
                _start_frame: u64,
                block: &audiorouter_engine::AudioBlock,
            ) {
                assert_eq!(block.channel(0).unwrap()[0], 0.5);
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }

        let count = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut taps = audiorouter_engine::AudioTapSet::new();
        taps.add(CountingTap(std::sync::Arc::clone(&count)))
            .unwrap();
        let mut bridge = WasapiSchedulerBridge::new(2, 2, 64, 64).unwrap();
        bridge
            .scheduler_mut()
            .publish(audiorouter_engine::RuntimeGraph::prepare(
                audiorouter_engine::RuntimeGeneration::new(1),
                Vec::new(),
            ));
        let mut last_sequence = 0;
        let result = bridge
            .pump_from_native_render_source(&Source, &Sink, &mut last_sequence, Some(&taps))
            .unwrap();
        assert_eq!(result.processed_quanta, 1);
        assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[cfg(windows)]
    #[test]
    fn native_render_source_stale_block_is_submitted_as_silence() {
        struct StaleSource;

        impl NativeRenderSource for StaleSource {
            fn read_into_after(
                &self,
                _minimum_sequence: u64,
                _samples: &mut [f32],
            ) -> Result<audiorouter_protocol::AudioBridgeBlockHeader, NativeBridgeControllerError>
            {
                Err(NativeBridgeControllerError::Session(
                    NativeBridgeSessionError::Region(NativeBridgeRegionError::StaleGeneration),
                ))
            }
        }

        struct CaptureSink(std::sync::Mutex<Vec<u8>>);

        impl RenderSink for CaptureSink {
            fn submit_bytes(
                &self,
                source: &[u8],
                _bytes_per_frame: usize,
            ) -> Result<u32, AudioError> {
                self.0.lock().unwrap().extend_from_slice(source);
                Ok(source.len() as u32 / 8)
            }
        }

        let sink = CaptureSink(std::sync::Mutex::new(Vec::new()));
        let mut bridge = WasapiSchedulerBridge::new(2, 2, 64, 64).unwrap();
        bridge
            .scheduler()
            .publish(audiorouter_engine::RuntimeGraph::prepare(
                audiorouter_engine::RuntimeGeneration::new(1),
                Vec::new(),
            ));
        let mut last_sequence = 4;
        let result = bridge
            .pump_from_native_render_source(&StaleSource, &sink, &mut last_sequence, None)
            .unwrap();

        assert_eq!(result.packets, 1);
        assert_eq!(result.processed_quanta, 1);
        assert_eq!(last_sequence, 4);
        let rendered = sink.0.lock().unwrap();
        assert_eq!(rendered.len(), 64 * 2 * std::mem::size_of::<f32>());
        assert!(rendered.iter().all(|byte| *byte == 0));
    }

    #[cfg(windows)]
    #[test]
    fn render_carry_reports_backpressure_without_counting_a_drop() {
        struct FullSink;

        impl RenderSink for FullSink {
            fn submit_bytes(
                &self,
                _source: &[u8],
                _bytes_per_frame: usize,
            ) -> Result<u32, AudioError> {
                Ok(0)
            }
        }

        let mut bridge = WasapiSchedulerBridge::new(2, 2, 64, 64).unwrap();
        bridge.render_pending_bytes = bridge.bytes_per_frame;
        bridge.render_pending[..bridge.bytes_per_frame].fill(0x5a);
        let mut result = WasapiSchedulerPump::default();

        bridge.drain_render_pending(&FullSink, &mut result).unwrap();

        assert_eq!(result.render_backpressure_events, 1);
        assert_eq!(result.dropped_render_frames, 0);
        assert_eq!(bridge.render_pending_bytes, bridge.bytes_per_frame);
        assert!(bridge.render_pending[..bridge.bytes_per_frame]
            .iter()
            .all(|byte| *byte == 0x5a));
    }

    #[cfg(windows)]
    #[test]
    fn duplex_operation_attempts_both_directions_and_keeps_first_error() {
        let calls = std::cell::RefCell::new(Vec::new());
        let result = run_duplex_operation(
            || {
                calls.borrow_mut().push("render");
                Err::<(), _>("render failed")
            },
            || {
                calls.borrow_mut().push("capture");
                Ok::<(), &str>(())
            },
        );

        assert_eq!(*calls.borrow(), ["render", "capture"]);
        assert_eq!(result, Err("render failed"));

        let calls = std::cell::RefCell::new(Vec::new());
        let result = run_duplex_operation(
            || {
                calls.borrow_mut().push("capture");
                Err::<(), _>("capture failed")
            },
            || {
                calls.borrow_mut().push("render");
                Err::<(), &str>("render failed")
            },
        );

        assert_eq!(*calls.borrow(), ["capture", "render"]);
        assert_eq!(result, Err("capture failed"));
    }

    #[test]
    fn injected_endpoint_lifecycle_rolls_back_and_stops_both_clients() {
        struct Probe {
            starts: u8,
            stops: u8,
            fail_start: bool,
            fail_stop: bool,
        }

        impl EndpointLifecycle for Probe {
            fn start(&mut self) -> Result<(), AudioError> {
                self.starts += 1;
                if self.fail_start {
                    Err(AudioError::ProcessingStateUnavailable)
                } else {
                    Ok(())
                }
            }

            fn stop(&mut self) -> Result<(), AudioError> {
                self.stops += 1;
                if self.fail_stop {
                    Err(AudioError::ProcessingStateUnavailable)
                } else {
                    Ok(())
                }
            }
        }

        let mut capture = Probe {
            starts: 0,
            stops: 0,
            fail_start: false,
            fail_stop: false,
        };
        let mut render = Probe {
            starts: 0,
            stops: 0,
            fail_start: true,
            fail_stop: false,
        };
        assert!(start_endpoint_pair(&mut capture, &mut render).is_err());
        assert_eq!((capture.starts, capture.stops), (1, 1));
        assert_eq!(render.starts, 1);

        render.fail_start = false;
        render.fail_stop = true;
        assert!(start_endpoint_pair(&mut capture, &mut render).is_ok());
        assert_eq!((capture.starts, render.starts), (2, 2));
        let mut reset_called = false;
        let stop_error = stop_endpoint_pair_and_reset(&mut capture, &mut render, || {
            reset_called = true;
            Err(AudioError::InvalidFrameSize)
        })
        .unwrap_err();
        assert!(matches!(stop_error, AudioError::ProcessingStateUnavailable));
        assert!(reset_called);
        assert_eq!((capture.stops, render.stops), (2, 1));
    }

    #[test]
    fn single_endpoint_stop_attempts_reset_after_stop_failure() {
        struct Probe {
            stopped: bool,
        }

        impl EndpointLifecycle for Probe {
            fn start(&mut self) -> Result<(), AudioError> {
                Ok(())
            }

            fn stop(&mut self) -> Result<(), AudioError> {
                self.stopped = true;
                Err(AudioError::ProcessingStateUnavailable)
            }
        }

        let mut endpoint = Probe { stopped: false };
        let mut reset_called = false;
        let result = stop_endpoint_and_reset(&mut endpoint, || {
            reset_called = true;
            Ok(())
        });
        assert!(matches!(
            result,
            Err(AudioError::ProcessingStateUnavailable)
        ));
        assert!(endpoint.stopped);
        assert!(reset_called);
    }

    #[test]
    fn worker_packet_budget_and_telemetry_accumulation_are_bounded() {
        assert_eq!(MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE, 64);
        let mut total = WasapiSchedulerPump {
            packets: u32::MAX,
            captured_frames: u32::MAX,
            processed_quanta: u32::MAX,
            rendered_frames: u32::MAX,
            dropped_render_frames: u32::MAX,
            render_backpressure_events: u32::MAX,
        };
        total.accumulate(WasapiSchedulerPump {
            packets: 1,
            captured_frames: 1,
            processed_quanta: 1,
            rendered_frames: 1,
            dropped_render_frames: 1,
            render_backpressure_events: 1,
        });
        assert_eq!(total.packets, u32::MAX);
        assert_eq!(total.captured_frames, u32::MAX);
        assert_eq!(total.processed_quanta, u32::MAX);
        assert_eq!(total.rendered_frames, u32::MAX);
        assert_eq!(total.dropped_render_frames, u32::MAX);
        assert_eq!(total.render_backpressure_events, u32::MAX);
    }

    #[test]
    fn ring_output_pump_drains_only_its_generation_without_blocking() {
        struct Sink(std::sync::Mutex<Vec<u8>>);

        impl RenderSink for Sink {
            fn submit_bytes(
                &self,
                source: &[u8],
                bytes_per_frame: usize,
            ) -> Result<u32, AudioError> {
                let frames = source.len() / bytes_per_frame;
                self.0.lock().unwrap().extend_from_slice(source);
                Ok(frames as u32)
            }
        }

        let scheduler = audiorouter_engine::RealtimeScheduler::new(2, 2, 2).unwrap();
        let generation = audiorouter_engine::RuntimeGeneration::new(3);
        scheduler.publish(audiorouter_engine::RuntimeGraph::prepare(
            generation,
            Vec::new(),
        ));
        let ring = Arc::new(audiorouter_engine::AudioBlockRing::new(2, 2, 2).unwrap());
        let tap = audiorouter_engine::AudioBlockRingTap::new(Arc::clone(&ring));
        let mut input = scheduler.acquire_input().unwrap();
        input.channel_mut(0).unwrap().copy_from_slice(&[0.25, 0.5]);
        input
            .channel_mut(1)
            .unwrap()
            .copy_from_slice(&[-0.25, -0.5]);
        scheduler.submit_input(input).unwrap();
        assert_eq!(
            scheduler.process_once_with_tap(0, &tap).unwrap(),
            Some(generation)
        );

        let sink = Sink(std::sync::Mutex::new(Vec::new()));
        let mut pump = RingOutputPump::new(sink, ring, 3, 2, 2).unwrap();
        let result = pump.pump_available(4).unwrap();
        assert_eq!(result.packets, 1);
        assert_eq!(result.rendered_frames, 2);
        let bytes = pump.sink.0.lock().unwrap();
        let samples = bytes
            .chunks_exact(4)
            .map(|sample| f32::from_ne_bytes(sample.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(samples, vec![0.25, -0.25, 0.5, -0.5]);

        let stale_ring = Arc::new(audiorouter_engine::AudioBlockRing::new(1, 2, 2).unwrap());
        let stale_tap = audiorouter_engine::AudioBlockRingTap::new(Arc::clone(&stale_ring));
        let mut stale_input = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
        stale_input.channel_mut(0).unwrap().fill(1.0);
        stale_input.channel_mut(1).unwrap().fill(1.0);
        stale_tap.on_processed_block(0, &stale_input);
        let mut stale_pump =
            RingOutputPump::new(Sink(std::sync::Mutex::new(Vec::new())), stale_ring, 4, 2, 2)
                .unwrap();
        assert_eq!(stale_pump.pump_available(1).unwrap().packets, 0);
    }

    #[test]
    fn ring_output_pump_cushions_startup_and_deepens_the_cushion_after_each_underrun() {
        // A device whose buffer is reported empty whenever `empty` is set.
        struct Device {
            empty: std::sync::atomic::AtomicBool,
            submitted_frames: std::sync::Mutex<Vec<u32>>,
        }
        impl RenderSink for Device {
            fn submit_bytes(
                &self,
                source: &[u8],
                bytes_per_frame: usize,
            ) -> Result<u32, AudioError> {
                let frames = (source.len() / bytes_per_frame) as u32;
                self.submitted_frames.lock().unwrap().push(frames);
                Ok(frames)
            }
            fn queued_frames(&self) -> Option<u32> {
                Some(if self.empty.load(Ordering::Relaxed) {
                    0
                } else {
                    960
                })
            }
        }
        let quantum = 128;
        let ring = Arc::new(audiorouter_engine::AudioBlockRing::new(8, 2, quantum).unwrap());
        let device = Device {
            empty: std::sync::atomic::AtomicBool::new(true),
            submitted_frames: std::sync::Mutex::new(Vec::new()),
        };
        let mut pump = RingOutputPump::new(device, Arc::clone(&ring), 5, 2, quantum).unwrap();
        // Blocks reach the ring stamped with generation 5, as in the engine.
        let scheduler = audiorouter_engine::RealtimeScheduler::new(2, 2, quantum).unwrap();
        let generation = audiorouter_engine::RuntimeGeneration::new(5);
        scheduler.publish(audiorouter_engine::RuntimeGraph::prepare(
            generation,
            Vec::new(),
        ));
        let tap = audiorouter_engine::AudioBlockRingTap::new(Arc::clone(&ring));
        let feed = |_ring: &audiorouter_engine::AudioBlockRing| {
            scheduler
                .submit_input(scheduler.acquire_input().unwrap())
                .unwrap();
            assert_eq!(
                scheduler.process_once_with_tap(0, &tap).unwrap(),
                Some(generation)
            );
            let output = scheduler.receive_output().unwrap();
            let _ = scheduler.output().try_recycle(output);
        };
        let next = |pump: &mut RingOutputPump<Device>, empty: bool| {
            pump.sink.empty.store(empty, Ordering::Relaxed);
            feed(&ring);
            pump.pump_available(1).unwrap();
            pump.sink.submitted_frames.lock().unwrap().pop().unwrap()
        };
        // Startup: default cushion ahead of the first block, not an underrun.
        assert_eq!(
            next(&mut pump, true),
            (RENDER_JITTER_CUSHION_FRAMES + quantum) as u32
        );
        assert_eq!(pump.underruns, 0);
        // Device still holds audio: blocks pass without extra silence.
        assert_eq!(next(&mut pump, false), quantum as u32);
        // Each underrun is counted and re-primes 5 ms deeper.
        let step = RENDER_JITTER_CUSHION_STEP_FRAMES;
        assert_eq!(
            next(&mut pump, true),
            (RENDER_JITTER_CUSHION_FRAMES + step + quantum) as u32
        );
        assert_eq!(
            next(&mut pump, true),
            (RENDER_JITTER_CUSHION_FRAMES + 2 * step + quantum) as u32
        );
        assert_eq!(pump.underruns, 2);
        // ...up to the bound.
        for _ in 0..16 {
            next(&mut pump, true);
        }
        assert_eq!(
            next(&mut pump, true),
            (MAX_RENDER_JITTER_CUSHION_FRAMES + quantum) as u32
        );
    }

    #[test]
    fn bounded_pump_caps_work_and_stops_after_packetless_result() {
        let mut calls = 0;
        let result = bounded_pump(usize::MAX as u32, true, || {
            calls += 1;
            Ok::<_, ()>(WasapiSchedulerPump {
                packets: if calls == 3 { 0 } else { 1 },
                processed_quanta: 1,
                ..WasapiSchedulerPump::default()
            })
        })
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(result.packets, 2);
        assert_eq!(result.processed_quanta, 3);

        let mut capped_calls = 0;
        let result = bounded_pump(MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE + 1, false, || {
            capped_calls += 1;
            Ok::<_, ()>(WasapiSchedulerPump {
                packets: 1,
                ..WasapiSchedulerPump::default()
            })
        })
        .unwrap();
        assert_eq!(capped_calls, MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE);
        assert_eq!(result.packets, MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE);
    }

    #[test]
    fn float32_boundary_converts_interleaved_and_planar_without_allocating() {
        let mut block = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
        let source = [0.25_f32, -0.5, 1.0, f32::NAN];
        let bytes: Vec<u8> = source
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        decode_interleaved_float32(&bytes, 2, &mut block).unwrap();
        assert_eq!(block.channel(0).unwrap(), &[0.25, 1.0]);
        assert_eq!(block.channel(1).unwrap(), &[-0.5, 0.0]);

        let mut encoded = vec![0_u8; bytes.len()];
        encode_interleaved_float32(&block, &mut encoded).unwrap();
        let encoded_samples: Vec<f32> = encoded
            .chunks_exact(4)
            .map(|sample| f32::from_ne_bytes(sample.try_into().unwrap()))
            .collect();
        assert_eq!(encoded_samples, vec![0.25, -0.5, 1.0, 0.0]);
    }

    #[test]
    fn float32_boundary_rejects_wrong_shape_before_access() {
        let mut block = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
        assert!(matches!(
            decode_interleaved_float32(&[0; 4], 2, &mut block),
            Err(AudioError::BufferTooSmall { .. })
        ));
        assert!(matches!(
            encode_interleaved_float32(&block, &mut [0; 4]),
            Err(AudioError::BufferTooSmall { .. })
        ));
    }

    #[test]
    fn process_loopback_pcm16_expands_in_place_to_interleaved_float32() {
        let mut bytes = [0_u8; 16];
        for (index, sample) in [0_i16, 16_384, -16_384, i16::MAX].iter().enumerate() {
            bytes[index * 2..index * 2 + 2].copy_from_slice(&sample.to_le_bytes());
        }
        let expanded = expand_pcm16_stereo_to_float32(&mut bytes, 2).unwrap();
        assert_eq!(expanded, 16);
        let samples = bytes
            .chunks_exact(4)
            .map(|sample| f32::from_ne_bytes(sample.try_into().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(samples[0], 0.0);
        assert!((samples[1] - 0.5).abs() < 0.0001);
        assert!((samples[2] + 0.5).abs() < 0.0001);
        assert_eq!(samples[3], 1.0);
    }

    #[test]
    fn default_endpoint_roles_have_stable_contract_names() {
        assert_eq!(
            DefaultEndpointRole::ALL
                .iter()
                .map(|role| role.as_str())
                .collect::<Vec<_>>(),
            vec!["console", "multimedia", "communications"]
        );
    }

    #[test]
    fn endpoint_state_mapping_preserves_unknown_os_values() {
        assert_eq!(endpoint_state_from_raw(1), EndpointState::Active);
        assert_eq!(endpoint_state_from_raw(2), EndpointState::Disabled);
        assert_eq!(endpoint_state_from_raw(4), EndpointState::NotPresent);
        assert_eq!(endpoint_state_from_raw(8), EndpointState::Unplugged);
        assert_eq!(endpoint_state_from_raw(16), EndpointState::Unknown(16));
    }

    #[test]
    fn endpoint_state_diff_covers_inactive_activation_and_removal() {
        let state = |id: &str, value| EndpointStateInfo {
            id: id.into(),
            direction: EndpointDirection::Capture,
            state: value,
        };
        let before = [
            state("reconnect", EndpointState::Unplugged),
            state("gone", EndpointState::Disabled),
        ];
        let current = [
            state("reconnect", EndpointState::Active),
            state("new", EndpointState::Active),
        ];
        assert_eq!(
            diff_endpoint_state_snapshots(&before, &current),
            vec![
                EndpointStateChange::Removed(state("gone", EndpointState::Disabled)),
                EndpointStateChange::Changed {
                    before: state("reconnect", EndpointState::Unplugged),
                    after: state("reconnect", EndpointState::Active),
                },
                EndpointStateChange::Added(state("new", EndpointState::Active)),
            ]
        );
    }

    #[test]
    fn packet_accumulator_splits_and_reassembles_variable_packets() {
        let mut accumulator = Float32PacketAccumulator::new(2, 2, 4).unwrap();
        let mut block = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
        let first = [0.0_f32, 0.1, 1.0, 1.1, 2.0, 2.1];
        let first_bytes: Vec<u8> = first
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        assert_eq!(accumulator.push(&first_bytes).unwrap(), first_bytes.len());
        assert_eq!(accumulator.pending_frames(), 3);
        assert!(accumulator.pop_into(&mut block).unwrap());
        assert_eq!(block.channel(0).unwrap(), &[0.0, 1.0]);
        assert_eq!(block.channel(1).unwrap(), &[0.1, 1.1]);
        assert_eq!(accumulator.pending_frames(), 1);

        let second = [3.0_f32, 3.1];
        let second_bytes: Vec<u8> = second
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        assert_eq!(accumulator.push(&second_bytes).unwrap(), second_bytes.len());
        assert!(accumulator.pop_into(&mut block).unwrap());
        assert_eq!(block.channel(0).unwrap(), &[2.0, 3.0]);
        assert_eq!(block.channel(1).unwrap(), &[2.1, 3.1]);
        assert_eq!(accumulator.pending_frames(), 0);
        assert!(!accumulator.pop_into(&mut block).unwrap());
    }

    #[test]
    fn packet_accumulator_duplicates_mono_frames_into_stereo_graph() {
        let mut accumulator = Float32PacketAccumulator::new(2, 2, 4).unwrap();
        let source = [0.25_f32, -0.5, 0.75];
        let bytes: Vec<u8> = source
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        assert_eq!(accumulator.push_mono_as_stereo(&bytes[..8]).unwrap(), 8);
        assert_eq!(accumulator.pending_frames(), 2);

        let mut block = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
        assert!(accumulator.pop_into(&mut block).unwrap());
        assert_eq!(block.channel(0).unwrap(), &[0.25, -0.5]);
        assert_eq!(block.channel(1).unwrap(), &[0.25, -0.5]);

        assert_eq!(accumulator.push_mono_as_stereo(&bytes[8..]).unwrap(), 4);
        assert_eq!(accumulator.pending_frames(), 1);
        assert!(matches!(
            accumulator.push_mono_as_stereo(&[0, 1, 2]),
            Err(AudioError::InvalidFrameSize)
        ));
    }

    #[test]
    fn packet_accumulator_reports_backpressure_without_dropping_source_shape() {
        let mut accumulator = Float32PacketAccumulator::new(1, 2, 2).unwrap();
        let source = [0.0_f32, 1.0, 2.0, 3.0];
        let bytes: Vec<u8> = source
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        assert_eq!(accumulator.push(&bytes).unwrap(), 8);
        assert_eq!(accumulator.pending_frames(), 2);
        assert_eq!(accumulator.push(&bytes[8..]).unwrap(), 0);
        assert!(matches!(
            accumulator.push(&[0; 3]),
            Err(AudioError::InvalidFrameSize)
        ));
    }

    #[test]
    fn packet_accumulator_reset_discards_partial_endpoint_audio() {
        let mut accumulator = Float32PacketAccumulator::new(1, 4, 8).unwrap();
        let partial = [0.25_f32, 0.5];
        let bytes: Vec<u8> = partial
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        accumulator.push(&bytes).unwrap();
        assert_eq!(accumulator.pending_frames(), 2);
        accumulator.reset();
        assert_eq!(accumulator.pending_frames(), 0);
        let mut block = audiorouter_engine::AudioBlock::new(1, 4).unwrap();
        assert!(!accumulator.pop_into(&mut block).unwrap());
    }

    #[test]
    fn interleaved_resampler_retains_phase_across_source_packets() {
        let mut resampler = InterleavedStreamingResampler::new(1, 8, 8_000, 16_000).unwrap();
        let mut output = [0.0; 4];
        assert_eq!(resampler.push(&[0.0, 1.0, 2.0, 3.0, 4.0]).unwrap(), 5);
        assert_eq!(resampler.pop_into(&mut output).unwrap(), 4);
        assert_eq!(output, [0.0, 0.5, 1.0, 1.5]);
        assert_eq!(resampler.queued_frames(), 3);
        assert_eq!(resampler.push(&[5.0, 6.0]).unwrap(), 2);
        assert_eq!(resampler.pop_into(&mut output).unwrap(), 4);
        assert_eq!(output, [2.0, 2.5, 3.0, 3.5]);
    }

    #[test]
    fn interleaved_resampler_is_bounded_and_repairs_nonfinite_samples() {
        let mut resampler = InterleavedStreamingResampler::new(2, 3, 48_000, 44_100).unwrap();
        assert_eq!(
            resampler
                .push(&[0.0, f32::NAN, 1.0, 2.0, 3.0, 4.0])
                .unwrap(),
            3
        );
        assert_eq!(resampler.push(&[5.0, 6.0]).unwrap(), 0);
        let mut output = [9.0; 6];
        assert_eq!(resampler.pop_into(&mut output).unwrap(), 0);
        assert_eq!(output, [0.0; 6]);
        assert!(matches!(
            resampler.push(&[1.0]),
            Err(AudioError::InvalidFrameSize)
        ));
        resampler.reset();
        assert_eq!(resampler.queued_frames(), 0);
    }

    #[test]
    fn scheduler_bridge_reset_stream_recycles_queued_audio_and_keeps_graph() {
        let mut bridge = WasapiSchedulerBridge::new(2, 1, 2, 4).unwrap();
        let generation = audiorouter_engine::RuntimeGeneration::new(7);
        bridge
            .scheduler_mut()
            .publish(audiorouter_engine::RuntimeGraph::prepare(
                generation,
                vec![],
            ));
        let input = bridge.scheduler().acquire_input().unwrap();
        bridge.scheduler().submit_input(input).unwrap();
        bridge.scheduler().process_once().unwrap();
        assert_eq!(bridge.scheduler().output().ready(), 1);

        assert_eq!(bridge.reset_stream().unwrap(), 1);
        assert_eq!(bridge.scheduler().output().ready(), 0);
        assert_eq!(
            bridge.scheduler().telemetry().active_generation,
            Some(generation)
        );
        assert_eq!(bridge.timeline_frame(), 0);
    }

    #[test]
    fn quantum_deadline_schedule_advances_with_the_bridge_timeline() {
        let first = std::time::Instant::now();
        let schedule = DeadlineSchedule {
            timeline_frame: 10,
            first_deadline: first,
            quantum_duration: std::time::Duration::from_millis(3),
            quantum_frames: 128,
        };
        assert_eq!(schedule.deadline_for(10), first);
        assert_eq!(
            schedule.deadline_for(138),
            first + std::time::Duration::from_millis(3)
        );
        assert_eq!(
            schedule.deadline_for(266),
            first + std::time::Duration::from_millis(6)
        );
        assert_eq!(schedule.deadline_for(137), first);
    }

    #[test]
    fn endpoint_metadata_shape_is_stable() {
        let info = EndpointInfo {
            id: "endpoint".into(),
            direction: EndpointDirection::Capture,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 0xfffe,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        assert_eq!(info.direction, EndpointDirection::Capture);
        assert!(info.minimum_period_100ns <= info.default_period_100ns);
        assert_eq!(info.bytes_per_frame().unwrap(), 8);
    }

    #[test]
    fn endpoint_frame_stride_rejects_invalid_sample_shapes() {
        let mut info = EndpointInfo {
            id: "endpoint".into(),
            direction: EndpointDirection::Render,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 24,
            format_tag: 1,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        assert_eq!(info.bytes_per_frame().unwrap(), 6);
        info.bits_per_sample = 20;
        assert!(matches!(
            info.bytes_per_frame(),
            Err(AudioError::InvalidFrameSize)
        ));
        info.bits_per_sample = 32;
        info.channels = 0;
        assert!(matches!(
            info.bytes_per_frame(),
            Err(AudioError::InvalidFrameSize)
        ));
    }

    #[test]
    fn endpoint_format_predicate_rejects_integer_32_bit_audio() {
        let mut info = EndpointInfo {
            id: "endpoint".into(),
            direction: EndpointDirection::Capture,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 1,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        assert!(!info.is_ieee_float32());
        info.format_tag = 0xfffe;
        info.subformat_guid = "{00000003-0000-0010-8000-00aa00389b71}".into();
        assert!(info.is_ieee_float32());
    }

    #[test]
    fn scheduler_bridge_resamples_mismatched_endpoint_rates_before_activation() {
        let endpoint = |direction| EndpointInfo {
            id: match direction {
                EndpointDirection::Capture => "capture",
                EndpointDirection::Render => "render",
            }
            .into(),
            direction,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 3,
            subformat_guid: "{00000003-0000-0010-8000-00AA00389B71}".into(),
        };
        let capture = endpoint(EndpointDirection::Capture);
        let mut render = endpoint(EndpointDirection::Render);
        let bridge =
            WasapiSchedulerBridge::new_for_endpoints(2, &capture, &render, 128, 256).unwrap();
        assert_eq!(bridge.sample_rate_hz(), 48_000);
        let mut capture = capture;
        capture.sample_rate_hz = 44_100;
        let mut bridge =
            WasapiSchedulerBridge::new_for_endpoints(2, &capture, &render, 128, 256).unwrap();
        let resampler = bridge.capture_resampler.as_ref().unwrap();
        assert_eq!(resampler.source_rate_hz(), 44_100);
        assert_eq!(resampler.destination_rate_hz(), 48_000);
        bridge
            .capture_resampler
            .as_mut()
            .unwrap()
            .push(&[0.25; 4])
            .unwrap();
        bridge.reset_stream().unwrap();
        assert_eq!(
            bridge.capture_resampler.as_ref().unwrap().queued_frames(),
            0
        );
        render.sample_rate_hz = 44_100;
        let bridge =
            WasapiSchedulerBridge::new_for_endpoints(2, &capture, &render, 128, 256).unwrap();
        assert_eq!(bridge.sample_rate_hz(), 44_100);
    }

    #[test]
    fn scheduler_bridge_accepts_mono_capture_into_stereo_render() {
        let capture = EndpointInfo {
            id: "pd200x-mono".into(),
            direction: EndpointDirection::Capture,
            default_period_100ns: 100_000,
            minimum_period_100ns: 30_000,
            sample_rate_hz: 48_000,
            channels: 1,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: "{00000003-0000-0010-8000-00AA00389B71}".into(),
        };
        let render = EndpointInfo {
            id: "cable-a-stereo".into(),
            direction: EndpointDirection::Render,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 0xfffe,
            channel_mask: 3,
            subformat_guid: "{00000003-0000-0010-8000-00AA00389B71}".into(),
        };
        let bridge =
            WasapiSchedulerBridge::new_for_endpoints(2, &capture, &render, 128, 256).unwrap();
        assert_eq!(bridge.capture_channels, 1);
        assert_eq!(bridge.capture_bytes_per_frame, 4);
        assert_eq!(bridge.bytes_per_frame, 8);
        assert!(bridge.capture_resampler.is_none());
    }

    #[test]
    fn scheduler_bridge_keeps_a_stereo_graph_for_a_multichannel_render_device() {
        // A4: the single-endpoint worker (a simple one-input, one-output route)
        // plays to a 7.1 device. The graph, its resamplers and the submitted
        // frames stay stereo; SharedRender widens them into the device frame.
        let endpoint = |direction, channels, sample_rate_hz| EndpointInfo {
            id: format!("{direction:?}-{channels}"),
            direction,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz,
            channels,
            bits_per_sample: 32,
            format_tag: 0xfffe,
            channel_mask: if channels == 8 { 0x63f } else { 3 },
            subformat_guid: "{00000003-0000-0010-8000-00AA00389B71}".into(),
        };
        let capture = endpoint(EndpointDirection::Capture, 2, 48_000);
        for channels in [3, 4, 6, 8, MAX_RENDER_CHANNELS] {
            let render = endpoint(EndpointDirection::Render, channels, 96_000);
            let bridge = WasapiSchedulerBridge::new_for_endpoints_at_graph_rate(
                2, &capture, &render, 128, 256, 48_000,
            )
            .unwrap();
            assert_eq!(bridge.bytes_per_frame, 8, "{channels} channels");
            assert_eq!(bridge.render_resampler.as_ref().unwrap().channels, 2);
            assert!(render_channels_supported(&render));
        }
        for channels in [1, MAX_RENDER_CHANNELS + 1] {
            let render = endpoint(EndpointDirection::Render, channels, 48_000);
            assert!(!render_channels_supported(&render), "{channels} channels");
            assert!(
                WasapiSchedulerBridge::new_for_endpoints(2, &capture, &render, 128, 256).is_err()
            );
        }
        let mut pcm = endpoint(EndpointDirection::Render, 8, 48_000);
        pcm.subformat_guid = "{00000001-0000-0010-8000-00AA00389B71}".into();
        assert!(!render_channels_supported(&pcm));
    }

    #[test]
    fn scheduler_bridge_converts_graph_output_to_a_different_render_rate() {
        let endpoint = |direction, sample_rate_hz| EndpointInfo {
            id: format!("{direction:?}-{sample_rate_hz}"),
            direction,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 3,
            subformat_guid: "{00000003-0000-0010-8000-00AA00389B71}".into(),
        };
        let capture = endpoint(EndpointDirection::Capture, 44_100);
        let render = endpoint(EndpointDirection::Render, 44_100);
        let mut bridge = WasapiSchedulerBridge::new_for_endpoints_at_graph_rate(
            2, &capture, &render, 128, 256, 48_000,
        )
        .unwrap();
        assert_eq!(bridge.sample_rate_hz(), 48_000);
        let capture_resampler = bridge.capture_resampler.as_ref().unwrap();
        assert_eq!(capture_resampler.source_rate_hz(), 44_100);
        assert_eq!(capture_resampler.destination_rate_hz(), 48_000);
        let render_resampler = bridge.render_resampler.as_ref().unwrap();
        assert_eq!(render_resampler.source_rate_hz(), 48_000);
        assert_eq!(render_resampler.destination_rate_hz(), 44_100);

        let mut output = audiorouter_engine::AudioBlock::new(2, 128).unwrap();
        for channel in 0..2 {
            output.channel_mut(channel).unwrap().fill(0.25);
        }
        bridge.append_render_output(&output).unwrap();
        assert!(bridge.render_pending_bytes > 0);
        assert!(bridge.render_pending_bytes < 128 * bridge.bytes_per_frame);
        bridge.reset_stream().unwrap();
        assert_eq!(bridge.render_pending_bytes, 0);
        assert_eq!(bridge.render_resampler.as_ref().unwrap().queued_frames(), 0);
    }

    #[test]
    fn scheduler_bridge_preserves_validated_44100_graph_rate() {
        let endpoint = |direction| EndpointInfo {
            id: format!("{direction:?}"),
            direction,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 44_100,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 3,
            subformat_guid: "{00000003-0000-0010-8000-00AA00389B71}".into(),
        };
        let capture = endpoint(EndpointDirection::Capture);
        let render = endpoint(EndpointDirection::Render);
        let bridge =
            WasapiSchedulerBridge::new_for_endpoints(2, &capture, &render, 128, 256).unwrap();
        assert_eq!(bridge.sample_rate_hz(), 44_100);
    }

    #[test]
    fn endpoint_snapshot_diff_preserves_identity_and_detects_changes() {
        let before = EndpointInfo {
            id: "same".into(),
            direction: EndpointDirection::Capture,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 1,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        let mut after = before.clone();
        after.channels = 2;
        let added = EndpointInfo {
            id: "new".into(),
            ..before.clone()
        };
        let changes = diff_endpoint_snapshots(
            std::slice::from_ref(&before),
            &[after.clone(), added.clone()],
        );
        assert_eq!(changes.len(), 2);
        assert!(changes.contains(&EndpointChange::Changed { before, after }));
        assert!(changes.contains(&EndpointChange::Added(added)));
    }

    #[test]
    fn endpoint_snapshot_diff_is_deterministic_when_enumeration_order_changes() {
        let endpoint = |id: &str| EndpointInfo {
            id: id.into(),
            direction: EndpointDirection::Render,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        let before = [endpoint("zulu"), endpoint("alpha")];
        let current = [endpoint("bravo"), endpoint("alpha")];
        let changes = diff_endpoint_snapshots(&before, &current);
        assert_eq!(
            changes,
            vec![
                EndpointChange::Removed(endpoint("zulu")),
                EndpointChange::Added(endpoint("bravo")),
            ]
        );
    }

    #[test]
    fn endpoint_change_policy_only_invalidates_exact_boundings() {
        let endpoint = |id: &str, rate: u32| EndpointInfo {
            id: id.into(),
            direction: EndpointDirection::Render,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: rate,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        let added = EndpointChange::Added(endpoint("unrelated", 48_000));
        assert!(!endpoint_changes_affect_bindings(
            std::slice::from_ref(&added),
            "capture",
            "render"
        ));
        let changed = EndpointChange::Changed {
            before: endpoint("render", 48_000),
            after: endpoint("render", 44_100),
        };
        assert!(endpoint_changes_affect_bindings(
            std::slice::from_ref(&changed),
            "capture",
            "render"
        ));
        let removed = EndpointChange::Removed(endpoint("capture", 48_000));
        assert!(endpoint_changes_affect_bindings(
            std::slice::from_ref(&removed),
            "capture",
            "render"
        ));
    }

    #[test]
    fn endpoint_binding_requires_exact_id_and_direction() {
        let endpoint = EndpointInfo {
            id: "stable-id".into(),
            direction: EndpointDirection::Capture,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 1,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        assert_eq!(
            resolve_endpoint_binding(
                std::slice::from_ref(&endpoint),
                "stable-id",
                EndpointDirection::Capture
            ),
            EndpointBindingResolution::Available(endpoint.clone())
        );
        assert_eq!(
            resolve_endpoint_binding(
                std::slice::from_ref(&endpoint),
                "stable-id",
                EndpointDirection::Render
            ),
            EndpointBindingResolution::DirectionChanged {
                id: "stable-id".into(),
                expected: EndpointDirection::Render,
                actual: EndpointDirection::Capture,
            }
        );
        assert_eq!(
            resolve_endpoint_binding(&[endpoint], "gone", EndpointDirection::Capture),
            EndpointBindingResolution::Missing {
                id: "gone".into(),
                direction: EndpointDirection::Capture,
            }
        );
    }

    #[test]
    fn endpoint_binding_rejects_a_changed_mix_format() {
        let expected = EndpointInfo {
            id: "stable-id".into(),
            direction: EndpointDirection::Render,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        let mut actual = expected.clone();
        actual.sample_rate_hz = 44_100;
        assert_eq!(
            resolve_endpoint_binding_with_format(std::slice::from_ref(&actual), &expected),
            EndpointBindingResolution::FormatChanged { expected, actual }
        );
    }

    #[test]
    fn endpoint_binding_rejects_changed_extensible_format_details() {
        let expected = EndpointInfo {
            id: "stable-id".into(),
            direction: EndpointDirection::Capture,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 0xfffe,
            channel_mask: 3,
            subformat_guid: "pcm".into(),
        };
        let mut actual = expected.clone();
        actual.channel_mask = 0x33;
        assert!(matches!(
            resolve_endpoint_binding_with_format(std::slice::from_ref(&actual), &expected),
            EndpointBindingResolution::FormatChanged { .. }
        ));
        actual = expected.clone();
        actual.subformat_guid = "float".into();
        assert!(matches!(
            resolve_endpoint_binding_with_format(std::slice::from_ref(&actual), &expected),
            EndpointBindingResolution::FormatChanged { .. }
        ));
    }

    #[test]
    fn endpoint_binding_error_keeps_structured_resolution() {
        let error = AudioError::EndpointBinding {
            resolution: Box::new(EndpointBindingResolution::Missing {
                id: "gone".into(),
                direction: EndpointDirection::Capture,
            }),
        };
        assert!(matches!(
            error.binding_resolution(),
            Some(EndpointBindingResolution::Missing { id, direction })
                if id == "gone" && *direction == EndpointDirection::Capture
        ));
        assert_eq!(error.kind(), AudioFailureKind::InvalidArgument);
    }

    #[test]
    fn discovery_skips_only_disappeared_endpoints_and_preserves_other_errors() {
        let error = |code| {
            AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(code as i32),
                "inventory fixture",
            ))
        };
        let mut found = Vec::new();
        for result in [
            Ok("microphone"),
            Err(error(0xE000020B_u32)),
            Ok("headphones"),
        ] {
            if let Some(endpoint) = read_inventory_endpoint(|| result).unwrap() {
                found.push(endpoint);
            }
        }
        assert_eq!(found, ["microphone", "headphones"]);
        for code in [0xE000020B, 0x800F020B, 0x88890004] {
            assert!(read_inventory_endpoint::<()>(|| Err(error(code)))
                .unwrap()
                .is_none());
            assert_eq!(error(code).kind(), AudioFailureKind::DeviceInvalidated);
            assert_eq!(error(code).hresult(), code);
            assert!(error(code).is_retryable());
        }
        for code in [0x80070005, 0x88890010, 0x88890008, 0x80004005] {
            assert_eq!(
                read_inventory_endpoint::<()>(|| Err(error(code)))
                    .unwrap_err()
                    .hresult(),
                code
            );
        }
    }

    #[test]
    fn discovery_diagnostics_identify_operation_direction_and_skipped_error_without_message() {
        let error = AudioError::WindowsOperation {
            operation: "inventory.openPropertyStore",
            error: windows::core::Error::new(
                windows::core::HRESULT(0xE000020B_u32 as i32),
                "private device name",
            ),
        };
        let summary = inventory_failure_summary(EndpointDirection::Render, 7, &error);
        assert_eq!(summary["operation"], "inventory.openPropertyStore");
        assert_eq!(summary["direction"], "render");
        assert_eq!(summary["endpointIndex"], 7);
        assert_eq!(summary["outcome"], "skippedDisappearedEndpoint");
        assert_eq!(summary["hresultHex"], "0xE000020B");
        assert!(!summary.to_string().contains("private"));
        let failed = AudioError::Windows(windows::core::Error::new(
            windows::core::HRESULT(0x80070005_u32 as i32),
            "private permission",
        ));
        assert_eq!(
            inventory_failure_summary(EndpointDirection::Capture, 0, &failed)["outcome"],
            "error"
        );
    }

    #[test]
    fn audio_failures_have_stable_categories() {
        let error = AudioError::Windows(windows::core::Error::new(
            windows::core::HRESULT(0x8889000A_u32 as i32),
            "busy",
        ));
        assert_eq!(error.kind(), AudioFailureKind::DeviceInUse);
        let error = AudioError::Windows(windows::core::Error::new(
            windows::core::HRESULT(0x88890012_u32 as i32),
            "exclusive",
        ));
        assert_eq!(error.kind(), AudioFailureKind::ExclusiveModeOnly);
        assert!(!error.is_retryable());
        assert_eq!(
            error.remediation(),
            "use a compatible shared-mode endpoint or exclusive stream"
        );
        let busy = AudioError::Windows(windows::core::Error::new(
            windows::core::HRESULT(0x8889000A_u32 as i32),
            "busy",
        ));
        assert!(busy.is_retryable());
        assert_eq!(
            busy.remediation(),
            "identify the owning stream, select another endpoint, or close it and retry"
        );
        assert_eq!(
            AudioError::InvalidFrameSize.kind(),
            AudioFailureKind::InvalidArgument
        );
        assert_eq!(
            AudioError::BufferTooSmall {
                required: 8,
                available: 4
            }
            .kind(),
            AudioFailureKind::BufferConstraint
        );
        assert_eq!(
            AudioError::BufferTooSmall {
                required: 8,
                available: 4
            }
            .hresult(),
            0x80070057
        );
        let invalid_argument = AudioError::Windows(windows::core::Error::new(
            windows::core::HRESULT(0x80070057_u32 as i32),
            "invalid argument",
        ));
        assert_eq!(invalid_argument.kind(), AudioFailureKind::InvalidArgument);
        assert!(invalid_argument.to_string().contains("0x80070057"));
        let initialize_failure = AudioError::WindowsOperation {
            operation: "IAudioClient::Initialize(capture)",
            error: windows::core::Error::new(
                windows::core::HRESULT(0x80070057_u32 as i32),
                "invalid argument",
            ),
        };
        assert_eq!(initialize_failure.kind(), AudioFailureKind::InvalidArgument);
        assert_eq!(initialize_failure.hresult(), 0x80070057);
        assert!(initialize_failure
            .to_string()
            .contains("IAudioClient::Initialize(capture)"));
        assert!(AudioFailureKind::DeviceInUse.is_retryable());
        assert!(AudioFailureKind::DeviceInvalidated.is_retryable());
        assert!(AudioFailureKind::ServiceUnavailable.is_retryable());
        assert!(!AudioFailureKind::AccessDenied.is_retryable());
        assert!(!AudioFailureKind::UnsupportedFormat.is_retryable());
        assert_eq!(
            AudioFailureKind::DeviceInUse.remediation(),
            "identify the owning stream, select another endpoint, or close it and retry"
        );
        assert_eq!(
            AudioError::InvalidFrameSize.remediation(),
            "correct the endpoint format or stream request"
        );
    }

    #[test]
    fn capture_initialization_fallback_is_limited_to_exact_e_invalidarg() {
        let invalid_argument = windows::core::Error::new(
            windows::core::HRESULT(0x80070057_u32 as i32),
            "invalid argument",
        );
        let device_in_use = windows::core::Error::new(
            windows::core::HRESULT(0x8889000A_u32 as i32),
            "device in use",
        );
        let access_denied = windows::core::Error::new(
            windows::core::HRESULT(0x80070005_u32 as i32),
            "access denied",
        );

        assert!(should_retry_capture_initialization(&invalid_argument));
        assert!(!should_retry_capture_initialization(&device_in_use));
        assert!(!should_retry_capture_initialization(&access_denied));
    }

    #[test]
    fn audio_failure_codes_are_stable_and_distinguish_contention() {
        assert_eq!(AudioFailureKind::InvalidArgument.code(), "invalidArgument");
        assert_eq!(AudioFailureKind::DeviceInUse.code(), "deviceInUse");
        assert_ne!(
            AudioFailureKind::InvalidArgument.code(),
            AudioFailureKind::DeviceInUse.code()
        );
    }

    #[test]
    fn process_loopback_rejects_zero_target_before_com_activation() {
        for mode in [
            ProcessLoopbackMode::IncludeTargetTree,
            ProcessLoopbackMode::ExcludeTargetTree,
        ] {
            assert!(matches!(
                ProcessLoopbackCapture::open(0, mode),
                Err(AudioError::ApplicationNotFound { process_id: 0 })
            ));
        }
    }

    #[test]
    fn process_loopback_format_matches_the_mixer_clock() {
        let format = process_loopback_format();
        let rate = format.nSamplesPerSec;
        let bytes_per_second = format.nAvgBytesPerSec;
        let channels = format.nChannels;
        let bits = format.wBitsPerSample;
        let alignment = format.nBlockAlign;
        assert_eq!(rate, audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ);
        assert_eq!((channels, bits, alignment), (2, 16, 4));
        assert_eq!(bytes_per_second, rate * u32::from(alignment));
    }

    #[test]
    fn process_loopback_packet_period_policy_is_bounded() {
        assert!(validate_process_loopback_packet_frames(1).is_ok());
        assert!(
            validate_process_loopback_packet_frames(MAX_PROCESS_LOOPBACK_PACKET_FRAMES).is_ok()
        );
        assert!(matches!(
            validate_process_loopback_packet_frames(0),
            Err(AudioError::InvalidFrameSize)
        ));
        assert!(matches!(
            validate_process_loopback_packet_frames(MAX_PROCESS_LOOPBACK_PACKET_FRAMES + 1),
            Err(AudioError::InvalidFrameSize)
        ));
    }

    #[test]
    fn process_loopback_telemetry_has_zero_state_and_saturating_counters() {
        assert_eq!(
            ProcessLoopbackTelemetry::default(),
            ProcessLoopbackTelemetry {
                wait_calls: 0,
                wait_timeouts: 0,
                packets: 0,
                frames: 0,
                minimum_packet_frames: 0,
                maximum_packet_frames: 0,
                silent_packets: 0,
                rejected_packets: 0,
            }
        );

        let counter = std::sync::atomic::AtomicU64::new(u64::MAX);
        saturating_increment(&counter);
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn silent_capture_offers_bounded_zeroed_packets() {
        let silence = SilentCapture::new(128);
        let mut destination = vec![0xAA_u8; 2 * 4 * 200];
        let (packet, bytes) = silence
            .next_packet_into(&mut destination, 8)
            .unwrap()
            .unwrap();
        assert_eq!(packet.frames, 128);
        assert_eq!(bytes, 128 * 8);
        assert!(destination[..bytes].iter().all(|byte| *byte == 0));
        assert!(destination[bytes..].iter().all(|byte| *byte == 0xAA));
        // Paced like a device: the next packet is due only after its
        // 128 frames of real time (2.7 ms at 48 kHz) have elapsed.
        assert!(silence
            .next_packet_into(&mut destination, 8)
            .unwrap()
            .is_none());
        std::thread::sleep(std::time::Duration::from_millis(6));
        assert!(silence
            .next_packet_into(&mut destination, 8)
            .unwrap()
            .is_some());
        // A smaller caller buffer bounds the packet instead of overflowing.
        let silence = SilentCapture::new(128);
        let mut small = vec![1_u8; 8 * 10];
        let (packet, bytes) = silence.next_packet_into(&mut small, 8).unwrap().unwrap();
        assert_eq!((packet.frames, bytes), (10, 80));
        assert!(silence.next_packet_into(&mut small, 0).is_err());
        let source = MultiInputCaptureSource::Silence(silence);
        assert_eq!(source.physical_endpoint_id(), None);
    }

    #[test]
    fn restart_binding_follows_one_self_updated_version_directory() {
        let process = |process_id, parent_process_id, path: &str, creation| ApplicationInfo {
            process_id,
            parent_process_id,
            executable: "Discord.exe".into(),
            executable_path: Some(path.into()),
            creation_time_100ns: Some(creation),
        };
        let saved = r"C:\Users\u\AppData\Local\Discord\app-1.0.9258\Discord.exe";
        let updated = r"C:\Users\u\AppData\Local\Discord\app-1.0.9259\Discord.exe";
        let root = process(36808, 1, updated, 100);
        let helper = process(26164, 36808, updated, 101);
        assert_eq!(
            resolve_application_restart_with_path(
                &[helper.clone(), root.clone()],
                "discord.exe",
                Some(saved)
            )
            .unwrap()
            .process_id,
            36808
        );
        // An exact path match is preferred over a version-directory match.
        let exact = process(9, 1, saved, 50);
        assert_eq!(
            resolve_application_restart_with_path(
                &[root.clone(), exact.clone()],
                "Discord.exe",
                Some(saved)
            )
            .unwrap()
            .process_id,
            9
        );
        // Another install root, a different executable directory, or a
        // non-version directory change never matches.
        for other in [
            r"C:\Users\other\AppData\Local\Discord\app-1.0.9259\Discord.exe",
            r"C:\Users\u\AppData\Local\Evil\app-1.0.9259\Discord.exe",
            r"C:\Users\u\AppData\Local\Discord\payload\Discord.exe",
            r"C:\Users\u\AppData\Local\Discord\app-1.0.9259\sub\Discord.exe",
            r"C:\Users\u\AppData\Local\Discord\app-\Discord.exe",
            r"C:\Users\u\AppData\Local\Discord\app-1..2\Discord.exe",
        ] {
            assert!(
                matches!(
                    resolve_application_restart_with_path(
                        &[process(5, 1, other, 1)],
                        "Discord.exe",
                        Some(saved)
                    ),
                    Err(AudioError::ApplicationRestartNotFound { .. })
                ),
                "{other}"
            );
        }
        // Two independent updated roots remain ambiguous.
        let second_root = process(77, 1, updated, 300);
        assert!(matches!(
            resolve_application_restart_with_path(&[root, second_root], "Discord.exe", Some(saved)),
            Err(AudioError::ApplicationRestartAmbiguous { .. })
        ));
        assert!(!same_versioned_install(
            r"C:\A\app-1.0\x\app-1.0\Discord.exe",
            r"C:\A\app-2.0\x\app-2.0\Discord.exe"
        ));
    }

    #[test]
    fn restart_binding_requires_one_verified_executable_identity() {
        let candidate = ApplicationInfo {
            process_id: 7,
            parent_process_id: 0,
            executable: "Game.EXE".into(),
            executable_path: Some(r"C:\Games\Game.EXE".into()),
            creation_time_100ns: Some(42),
        };
        assert_eq!(
            resolve_application_restart_with_path(
                std::slice::from_ref(&candidate),
                "game.exe",
                Some(r"c:\games\game.exe"),
            )
            .unwrap(),
            candidate
        );
        assert!(matches!(
            resolve_application_restart_with_path(&[], "game.exe", Some(r"C:\Games\Game.EXE")),
            Err(AudioError::ApplicationRestartNotFound { .. })
        ));
        assert!(matches!(
            resolve_application_restart_with_path(
                &[
                    candidate.clone(),
                    ApplicationInfo {
                        process_id: 8,
                        parent_process_id: 0,
                        ..candidate.clone()
                    }
                ],
                "game.exe",
                Some(r"C:\Games\Game.EXE")
            ),
            Err(AudioError::ApplicationRestartAmbiguous { .. })
        ));
        assert!(matches!(
            resolve_application_restart_with_path(
                &[ApplicationInfo {
                    creation_time_100ns: None,
                    ..candidate
                }],
                "game.exe",
                Some(r"C:\Games\Game.EXE")
            ),
            Err(AudioError::ApplicationRestartIdentityUnavailable { .. })
        ));
        assert!(matches!(
            resolve_application_restart_with_path(
                &[ApplicationInfo {
                    process_id: 8,
                    parent_process_id: 0,
                    executable: "game.exe".into(),
                    executable_path: Some(r"C:\Games\Game.EXE".into()),
                    creation_time_100ns: Some(43),
                }],
                "game.exe",
                None,
            ),
            Err(AudioError::ApplicationRestartIdentityUnavailable { .. })
        ));
    }

    #[test]
    fn restart_binding_can_require_the_full_executable_path() {
        let applications = [
            ApplicationInfo {
                process_id: 7,
                parent_process_id: 0,
                executable: "Game.EXE".into(),
                executable_path: Some(r"C:\Games\Game.EXE".into()),
                creation_time_100ns: Some(42),
            },
            ApplicationInfo {
                process_id: 8,
                parent_process_id: 0,
                executable: "game.exe".into(),
                executable_path: Some(r"C:\Tools\Game.EXE".into()),
                creation_time_100ns: Some(43),
            },
        ];
        let selected = resolve_application_restart_with_path(
            &applications,
            "game.exe",
            Some(r"c:\games\game.exe"),
        )
        .unwrap();
        assert_eq!(selected.process_id, 7);
        assert!(matches!(
            resolve_application_restart_with_path(
                &applications,
                "game.exe",
                Some(r"C:\Unknown\Game.EXE")
            ),
            Err(AudioError::ApplicationRestartNotFound { .. })
        ));
        assert!(matches!(
            resolve_application_restart_with_path(
                &[ApplicationInfo {
                    executable: "game.exe".into(),
                    executable_path: None,
                    creation_time_100ns: Some(44),
                    process_id: 9,
                    parent_process_id: 0,
                }],
                "game.exe",
                Some(r"C:\Games\Game.EXE")
            ),
            Err(AudioError::ApplicationRestartIdentityUnavailable { .. })
        ));
        assert!(matches!(
            resolve_application_restart_with_path(
                &[ApplicationInfo {
                    executable: "game.exe".into(),
                    executable_path: Some(r"C:\Games\Game.EXE".into()),
                    creation_time_100ns: None,
                    process_id: 9,
                    parent_process_id: 0,
                }],
                "game.exe",
                Some(r"C:\Games\Game.EXE")
            ),
            Err(AudioError::ApplicationRestartIdentityUnavailable { .. })
        ));
    }

    #[test]
    fn restart_binding_collapses_same_image_process_tree_to_its_root() {
        let root = ApplicationInfo {
            process_id: 10,
            parent_process_id: 1,
            executable: "Discord.exe".into(),
            executable_path: Some(r"C:\Apps\Discord.exe".into()),
            creation_time_100ns: Some(100),
        };
        let helper = ApplicationInfo {
            process_id: 11,
            parent_process_id: 10,
            creation_time_100ns: Some(110),
            ..root.clone()
        };
        let renderer = ApplicationInfo {
            process_id: 12,
            parent_process_id: 11,
            creation_time_100ns: Some(120),
            ..root.clone()
        };
        assert_eq!(
            resolve_application_restart_with_path(
                &[root.clone(), helper, renderer],
                "discord.exe",
                Some(r"c:\apps\discord.exe"),
            )
            .unwrap(),
            root
        );
    }

    #[cfg(windows)]
    #[test]
    fn application_binding_requires_the_observed_identity() {
        let process_id = std::process::id();
        let application = enumerate_applications()
            .unwrap()
            .into_iter()
            .find(|application| application.process_id == process_id)
            .unwrap();
        assert!(application.executable_path.is_some());
        let bound = bind_application_with_path(
            process_id,
            &application.executable.to_ascii_lowercase(),
            application.executable_path.as_deref(),
            application.creation_time_100ns,
        )
        .unwrap();
        assert_eq!(bound, application);
        let identity_start = std::time::Instant::now();
        for _ in 0..10 {
            assert!(application_identity_is_current(
                process_id,
                application.creation_time_100ns.unwrap(),
                application.executable_path.as_deref().unwrap()
            )
            .unwrap());
        }
        let identity_elapsed = identity_start.elapsed();
        let inventory_start = std::time::Instant::now();
        let _ = enumerate_applications().unwrap();
        println!(
            "application liveness: 10 direct probes {:?}; one full inventory {:?}",
            identity_elapsed,
            inventory_start.elapsed()
        );
        assert!(!application_identity_is_current(
            process_id,
            application.creation_time_100ns.unwrap().wrapping_add(1),
            application.executable_path.as_deref().unwrap()
        )
        .unwrap());
        assert!(!application_identity_is_current(
            process_id,
            application.creation_time_100ns.unwrap(),
            "different-path.exe"
        )
        .unwrap());
        assert!(matches!(
            bind_application(process_id, "different.exe", application.creation_time_100ns),
            Err(AudioError::ApplicationIdentityChanged { .. })
        ));
        assert!(matches!(
            bind_application(process_id, &application.executable, None),
            Err(AudioError::ApplicationIdentityUnavailable { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn restarted_process_cannot_inherit_a_stale_binding() {
        use std::process::Command;
        use std::time::Duration;

        fn launch_helper() -> std::process::Child {
            Command::new("cmd.exe")
                .args(["/C", "ping -n 4 127.0.0.1 > nul"])
                .spawn()
                .expect("launch bounded process identity helper")
        }

        fn observe(child: &std::process::Child) -> ApplicationInfo {
            for _ in 0..100 {
                if let Some(application) = enumerate_applications()
                    .expect("enumerate process identity helper")
                    .into_iter()
                    .find(|application| application.process_id == child.id())
                {
                    return application;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("process identity helper was not observable")
        }

        let mut first_child = launch_helper();
        let first = observe(&first_child);
        assert_eq!(first.executable.to_ascii_lowercase(), "cmd.exe");
        let first_bound = bind_application(
            first.process_id,
            &first.executable,
            first.creation_time_100ns,
        )
        .expect("fresh process identity should bind");
        assert_eq!(first_bound, first);
        assert!(application_identity_is_current(
            first.process_id,
            first.creation_time_100ns.unwrap(),
            first.executable_path.as_deref().unwrap()
        )
        .unwrap());
        first_child.kill().expect("stop first helper");
        first_child.wait().expect("reap first helper");
        // A ToolHelp snapshot can outlive the process it observed. Validate
        // that exact captured entry, without depending on snapshot timing.
        assert!(
            validate_application_binding(
                first.clone(),
                &first.executable,
                first.executable_path.as_deref(),
                first.creation_time_100ns,
            )
            .is_err(),
            "an exited process in a captured inventory must not bind"
        );
        assert!(!application_identity_is_current(
            first.process_id,
            first.creation_time_100ns.unwrap(),
            first.executable_path.as_deref().unwrap()
        )
        .unwrap_or(false));

        let stale = bind_application(
            first.process_id,
            &first.executable,
            first.creation_time_100ns,
        );
        assert!(
            matches!(
                stale,
                Err(AudioError::ApplicationNotFound { .. })
                    | Err(AudioError::ApplicationIdentityChanged { .. })
            ),
            "stale binding result: {stale:?}"
        );

        let mut second_child = launch_helper();
        let second = observe(&second_child);
        assert!(second.creation_time_100ns.is_some());
        if second.process_id == first.process_id {
            assert_ne!(second.creation_time_100ns, first.creation_time_100ns);
            assert!(matches!(
                bind_application(
                    first.process_id,
                    &first.executable,
                    first.creation_time_100ns,
                ),
                Err(AudioError::ApplicationIdentityChanged { .. })
            ));
        }
        second_child.kill().expect("stop second helper");
        second_child.wait().expect("reap second helper");
    }

    #[cfg(windows)]
    #[test]
    fn application_audio_inventory_is_read_only() {
        let inventory = enumerate_application_audio().unwrap();
        assert!(inventory.iter().all(|item| {
            item.process_id != 0
                && item.active_session_count <= item.total_session_count
                && item.capture_session_count <= item.total_session_count
                && item.render_session_count <= item.total_session_count
        }));
    }

    #[cfg(windows)]
    #[test]
    fn application_inventory_is_deterministically_ordered() {
        let applications = enumerate_applications().unwrap();
        assert!(applications.windows(2).all(|pair| {
            pair[0]
                .executable
                .to_ascii_lowercase()
                .cmp(&pair[1].executable.to_ascii_lowercase())
                .then_with(|| pair[0].process_id.cmp(&pair[1].process_id))
                .is_le()
        }));
    }

    #[test]
    fn application_inventory_sort_is_case_insensitive_then_pid() {
        let mut applications = vec![
            ApplicationInfo {
                process_id: 20,
                parent_process_id: 0,
                executable: "zeta.exe".into(),
                executable_path: None,
                creation_time_100ns: Some(2),
            },
            ApplicationInfo {
                process_id: 4,
                parent_process_id: 0,
                executable: "Audio.exe".into(),
                executable_path: None,
                creation_time_100ns: Some(1),
            },
            ApplicationInfo {
                process_id: 3,
                parent_process_id: 0,
                executable: "audio.exe".into(),
                executable_path: None,
                creation_time_100ns: Some(0),
            },
        ];
        sort_application_inventory(&mut applications);
        assert_eq!(
            applications
                .iter()
                .map(|application| (application.executable.as_str(), application.process_id))
                .collect::<Vec<_>>(),
            [("audio.exe", 3), ("Audio.exe", 4), ("zeta.exe", 20)]
        );
    }

    #[test]
    fn application_audio_inventory_sort_is_deterministic_and_deduplicated() {
        let mut inventory = vec![
            ApplicationAudioInfo {
                process_id: 20,
                active_session_count: 1,
                total_session_count: 1,
                capture_session_count: 0,
                render_session_count: 1,
                display_names: vec!["zulu".into(), "alpha".into(), "alpha".into()],
                endpoints: Vec::new(),
            },
            ApplicationAudioInfo {
                process_id: 4,
                active_session_count: 1,
                total_session_count: 2,
                capture_session_count: 1,
                render_session_count: 1,
                display_names: vec!["voice".into()],
                endpoints: vec![
                    ApplicationAudioEndpoint {
                        endpoint_id: "{b}".into(),
                        direction: EndpointDirection::Render,
                        active: true,
                    },
                    ApplicationAudioEndpoint {
                        endpoint_id: "{a}".into(),
                        direction: EndpointDirection::Render,
                        active: false,
                    },
                    ApplicationAudioEndpoint {
                        endpoint_id: "{a}".into(),
                        direction: EndpointDirection::Capture,
                        active: true,
                    },
                ],
            },
        ];
        sort_application_audio_inventory(&mut inventory);
        assert_eq!(
            inventory
                .iter()
                .map(|item| item.process_id)
                .collect::<Vec<_>>(),
            vec![4, 20]
        );
        assert_eq!(inventory[1].display_names, vec!["alpha", "zulu"]);
        assert_eq!(
            inventory[0]
                .endpoints
                .iter()
                .map(|item| (item.endpoint_id.as_str(), item.direction))
                .collect::<Vec<_>>(),
            vec![
                ("{a}", EndpointDirection::Capture),
                ("{a}", EndpointDirection::Render),
                ("{b}", EndpointDirection::Render),
            ]
        );
    }

    #[test]
    fn audio_endpoints_merge_repeats_and_are_bounded() {
        let mut endpoints = Vec::new();
        retain_audio_endpoint(&mut endpoints, "{cable}", EndpointDirection::Render, false);
        // A second session on the same endpoint merges; any active one wins.
        retain_audio_endpoint(&mut endpoints, "{cable}", EndpointDirection::Render, true);
        // The same endpoint ID in the other direction is a separate entry.
        retain_audio_endpoint(&mut endpoints, "{cable}", EndpointDirection::Capture, false);
        // An unreadable or oversized ID is dropped.
        retain_audio_endpoint(&mut endpoints, "", EndpointDirection::Render, true);
        retain_audio_endpoint(
            &mut endpoints,
            &"x".repeat(MAX_APPLICATION_AUDIO_ENDPOINT_ID_BYTES + 1),
            EndpointDirection::Render,
            true,
        );
        assert_eq!(
            endpoints,
            vec![
                ApplicationAudioEndpoint {
                    endpoint_id: "{cable}".into(),
                    direction: EndpointDirection::Render,
                    active: true,
                },
                ApplicationAudioEndpoint {
                    endpoint_id: "{cable}".into(),
                    direction: EndpointDirection::Capture,
                    active: false,
                },
            ]
        );
        for index in 0..MAX_APPLICATION_AUDIO_ENDPOINTS * 2 {
            retain_audio_endpoint(
                &mut endpoints,
                &format!("{{e{index}}}"),
                EndpointDirection::Capture,
                false,
            );
        }
        assert_eq!(endpoints.len(), MAX_APPLICATION_AUDIO_ENDPOINTS);
    }

    #[test]
    fn audio_display_names_are_bounded_before_retention() {
        let mut names = Vec::new();
        retain_audio_display_name(&mut names, "valid".into());
        retain_audio_display_name(&mut names, "valid".into());
        retain_audio_display_name(
            &mut names,
            "x".repeat(MAX_APPLICATION_AUDIO_DISPLAY_NAME_BYTES + 1),
        );
        for index in 1..=MAX_APPLICATION_AUDIO_DISPLAY_NAMES {
            retain_audio_display_name(&mut names, format!("name-{index}"));
        }
        assert_eq!(names.len(), MAX_APPLICATION_AUDIO_DISPLAY_NAMES);
        assert!(names.iter().all(|name| {
            !name.is_empty() && name.len() <= MAX_APPLICATION_AUDIO_DISPLAY_NAME_BYTES
        }));
    }

    #[test]
    fn bounded_recovery_retries_transient_failures_then_succeeds() {
        let mut calls = 0;
        let value = retry_transient_audio_operation(5, 0, || {
            calls += 1;
            if calls < 3 {
                Err(AudioError::Windows(windows::core::Error::new(
                    windows::core::HRESULT(0x88890004_u32 as i32),
                    "device invalidated",
                )))
            } else {
                Ok(42_u32)
            }
        })
        .unwrap();
        assert_eq!(value, 42);
        assert_eq!(calls, 3);
    }

    #[test]
    fn bounded_recovery_does_not_retry_non_transient_failures() {
        let mut calls = 0;
        let result = retry_transient_audio_operation(5, 0, || {
            calls += 1;
            Err::<(), _>(AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80070057_u32 as i32),
                "invalid argument",
            )))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }

    #[test]
    fn bounded_recovery_caps_transient_attempts() {
        let mut calls = 0;
        let result = retry_transient_audio_operation(99, 0, || {
            calls += 1;
            Err::<(), _>(AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x88890010_u32 as i32),
                "service unavailable",
            )))
        });
        assert!(result.is_err());
        assert_eq!(calls, 5);
    }

    #[cfg(windows)]
    #[test]
    fn opening_an_unknown_capture_endpoint_fails_without_starting_audio() {
        let error = SharedCapture::open("audiorouter-missing-endpoint", 1_000_000);
        assert!(matches!(error, Err(AudioError::Windows(_))));
    }

    #[test]
    fn capture_retry_is_limited_to_e_invalidarg() {
        let invalid_argument = windows::core::Error::new(
            windows::core::HRESULT(0x80070057u32 as i32),
            "invalid argument",
        );
        let device_in_use = windows::core::Error::new(
            windows::core::HRESULT(0x8889000Au32 as i32),
            "device in use",
        );
        let other_failure = windows::core::Error::new(
            windows::core::HRESULT(0x80004005u32 as i32),
            "unspecified failure",
        );

        assert!(should_retry_capture_initialization(&invalid_argument));
        assert!(!should_retry_capture_initialization(&device_in_use));
        assert!(!should_retry_capture_initialization(&other_failure));
    }

    #[test]
    fn capture_initialize_errors_identify_delivery_mode() {
        assert_eq!(
            capture_initialize_operation(true),
            "IAudioClient::Initialize(capture,event-callback)"
        );
        assert_eq!(
            capture_initialize_operation(false),
            "IAudioClient::Initialize(capture,polling)"
        );
    }

    #[test]
    fn capture_polling_fallback_keeps_the_qualified_100ms_duration() {
        assert_eq!(DEFAULT_CAPTURE_POLLING_BUFFER_100NS, 1_000_000);
    }

    #[test]
    fn native_bridge_region_round_trips_bounded_blocks_without_audio_access() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-bridge-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let writer = NativeBridgeRegion::create(&path, 2, 128).unwrap();
        let reader = NativeBridgeRegion::open(&path, 2, 128).unwrap();
        let input: Vec<f32> = (0..8).map(|value| value as f32 / 8.0).collect();
        writer.write(4, 1, &input).unwrap();
        let mut output = vec![0.0; input.len()];
        let header = reader.read_into(4, &mut output).unwrap();
        assert_eq!(header.frames, 4);
        assert_eq!(output, input);
        assert!(matches!(
            reader.read_into(5, &mut output),
            Err(NativeBridgeRegionError::StaleGeneration)
        ));
        assert!(matches!(
            reader.read_into_after(4, 1, &mut output),
            Err(NativeBridgeRegionError::SequenceRegression)
        ));
        assert!(matches!(
            writer.write(4, 1, &input),
            Err(NativeBridgeRegionError::SequenceRegression)
        ));
        drop(reader);
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_sessions_enforce_direction_generation_and_lease() {
        let unique = |label: &str| {
            std::env::temp_dir().join(format!(
                "audiorouter-session-{label}-{}-{}.slot",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
        };
        let hello = |direction| audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-session".into(),
            direction,
            generation: 12,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 4,
            lease_ms: 1_000,
        };
        let capture_path = unique("capture");
        let render_path = unique("render");
        let mut capture = NativeBridgeSession::create(
            &capture_path,
            hello(audiorouter_protocol::AudioBridgeDirection::CaptureSink),
        )
        .unwrap();
        let capture_reader = NativeBridgeRegion::open(&capture_path, 2, 4).unwrap();
        let input = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        assert_eq!(capture.write(&input).unwrap(), 1);
        let mut captured = [0.0; 8];
        assert_eq!(
            capture_reader
                .read_into(12, &mut captured)
                .unwrap()
                .sequence,
            1
        );
        assert_eq!(captured, input);
        assert!(matches!(
            capture.read_into(&mut captured),
            Err(NativeBridgeSessionError::WrongDirection)
        ));

        let mut render = NativeBridgeSession::create(
            &render_path,
            hello(audiorouter_protocol::AudioBridgeDirection::RenderSource),
        )
        .unwrap();
        let render_writer = NativeBridgeRegion::open(&render_path, 2, 4).unwrap();
        render_writer.write(12, 9, &input).unwrap();
        assert_eq!(
            render.read_into_after(8, &mut captured).unwrap().sequence,
            9
        );
        assert!(matches!(
            render.read_into_after(9, &mut captured),
            Err(NativeBridgeSessionError::Region(
                NativeBridgeRegionError::SequenceRegression
            ))
        ));
        assert!(matches!(
            render.write(&input),
            Err(NativeBridgeSessionError::WrongDirection)
        ));

        let base = std::time::Instant::now();
        capture.heartbeat_at(base).unwrap();
        assert!(matches!(
            capture.heartbeat_at(base + std::time::Duration::from_millis(1_001)),
            Err(NativeBridgeSessionError::LeaseExpired)
        ));
        assert!(render.is_lease_expired_at(base + std::time::Duration::from_millis(1_001)));
        drop(render_writer);
        drop(capture_reader);
        drop(render);
        drop(capture);
        std::fs::remove_file(capture_path).unwrap();
        std::fs::remove_file(render_path).unwrap();
    }

    #[test]
    fn native_bridge_header_bytes_names_only_the_two_open_layouts() {
        // 2 ch × 480 frames × 8 bytes = 7,680 payload bytes.
        assert_eq!(native_bridge_header_bytes(128 + 7_680, 2, 480), Some(128));
        assert_eq!(native_bridge_header_bytes(256 + 7_680, 2, 480), Some(256));
        assert_eq!(native_bridge_header_bytes(256 + 7_680, 8, 4096), None);
        assert_eq!(native_bridge_header_bytes(7_680, 2, 480), None);
        assert_eq!(native_bridge_header_bytes(192 + 7_680, 2, 480), None);
        assert_eq!(native_bridge_header_bytes(128, 0, 480), None);
    }

    #[test]
    fn native_bridge_realtime_writer_preserves_the_negotiated_layout() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-negotiated-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-a".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 11,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 2,
            lease_ms: 1_000,
        };
        for (minor, header_capability, offset) in [
            (1, 0, 128),
            (2, 0, 128),
            (2, NATIVE_DRIVER_CAP_HEADER_256, 256),
        ] {
            let info = NativeBridgeDriverInfo {
                protocol_major: 1,
                protocol_minor: minor,
                driver_version: [0, 3, 0, 0],
                cable_count: 2,
                max_cables: 16,
                max_channels: 8,
                capabilities: NATIVE_DRIVER_CAP_SAMPLE_FLOAT64 | header_capability,
                supported_rates: 7,
                min_period_frames: 0,
                default_period_frames: 0,
            };
            let session =
                NativeBridgeSession::create_for_driver(&path, hello.clone(), &info, None).unwrap();
            assert_eq!(session.mapping_bytes(), offset + 32);
            assert_eq!(
                native_bridge_header_bytes(session.mapping_bytes(), 2, 2),
                Some(offset)
            );
            let tap = session.realtime_writer().unwrap();
            let reader = NativeBridgeRegion::open_for_driver(&path, 2, 2, &info).unwrap();
            let mut block = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
            block
                .copy_from_interleaved(&[0.125, 0.25, 0.5, 0.75])
                .unwrap();
            <NativeBridgeRealtimeWriter as audiorouter_engine::AudioTap>::on_processed_block(
                &tap, 0, &block,
            );
            let mut output = [0.0; 4];
            reader.read_into(11, &mut output).unwrap();
            assert_eq!(output, [0.125, 0.25, 0.5, 0.75]);
            assert_eq!(f64::from_le_bytes(reader.load(offset)), 0.125);
            assert_eq!(reader.header_bytes(), offset);
            if offset == 256 {
                // Payload writes stay clear of the minor-2 reserved area.
                assert_eq!(reader.nonzero_reserved_header_bytes(), Some(0));
                reader.store(200, [1, 0, 0, 0, 0, 0, 0, 2]);
                assert_eq!(reader.nonzero_reserved_header_bytes(), Some(2));
                reader.store(200, [0; 8]);
            } else {
                assert_eq!(reader.nonzero_reserved_header_bytes(), None);
            }
            // A worker view taken from the session keeps its layout: it reads
            // the same block, and on 256 it sees the reserved area still zero.
            // The cable route used to reopen the path as 128 bytes, which on a
            // 1.2 lease read and wrote PCM inside that area (VM 2026-12-01).
            let view = session.open_view().unwrap();
            assert_eq!(view.header_bytes(), offset);
            let mut through_view = [0.0; 4];
            view.read_into(11, &mut through_view).unwrap();
            assert_eq!(through_view, [0.125, 0.25, 0.5, 0.75]);
            if offset == 256 {
                assert_eq!(view.nonzero_reserved_header_bytes(), Some(0));
                let legacy = NativeBridgeRegion::open(&path, 2, 2).unwrap();
                assert_eq!(legacy.header_bytes(), 128);
                drop(legacy);
            }
            drop(view);
            drop(reader);
            drop(tap);
            session.remove_owned_mapping().unwrap();
        }
    }

    #[test]
    fn native_bridge_realtime_writer_publishes_engine_tap_without_allocation() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-tap-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 2, 128).unwrap();
        let reader = NativeBridgeRegion::open(&path, 2, 128).unwrap();
        let writer = NativeBridgeRealtimeWriter::new(region, 9).unwrap();
        let mut block = audiorouter_engine::AudioBlock::new(2, 4).unwrap();
        block
            .copy_from_interleaved(&[1.0, 10.0, 2.0, 20.0, 3.0, 30.0, 4.0, 40.0])
            .unwrap();
        <NativeBridgeRealtimeWriter as audiorouter_engine::AudioTap>::on_processed_block(
            &writer, 0, &block,
        );
        assert_eq!(writer.published_blocks(), 1);
        let mut output = [0.0; 8];
        reader.read_into(9, &mut output).unwrap();
        assert_eq!(output, [1.0, 10.0, 2.0, 20.0, 3.0, 30.0, 4.0, 40.0]);
        drop(reader);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_realtime_writer_resumes_after_existing_sequence() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-tap-resume-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 1, 128).unwrap();
        region.write(9, 7, &[0.25]).unwrap();
        let reader = NativeBridgeRegion::open(&path, 1, 128).unwrap();
        let writer = NativeBridgeRealtimeWriter::new(region, 9).unwrap();
        let mut block = audiorouter_engine::AudioBlock::new(1, 1).unwrap();
        block.copy_from_interleaved(&[0.75]).unwrap();
        <NativeBridgeRealtimeWriter as audiorouter_engine::AudioTap>::on_processed_block(
            &writer, 0, &block,
        );
        let mut output = [0.0];
        let header = reader.read_into_after(9, 7, &mut output).unwrap();
        assert_eq!(header.sequence, 8);
        assert_eq!(output, [0.75]);
        drop(reader);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_region_rejects_seqlock_counter_overflow() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-overflow-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 1, 1).unwrap();
        region
            .state()
            .store(u64::MAX - 1, std::sync::atomic::Ordering::Release);
        assert!(matches!(
            region.write(9, 1, &[0.0]),
            Err(NativeBridgeRegionError::SequenceExhausted)
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_region_silences_destination_on_nonfinite_payloads() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-nonfinite-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 1, 2).unwrap();
        region.write(9, 1, &[0.25, 0.5]).unwrap();
        region.store(
            BRIDGE_PAYLOAD_OFFSET + std::mem::size_of::<f64>(),
            f64::NAN.to_le_bytes(),
        );
        let mut output = [9.0, 9.0];
        assert!(matches!(
            region.read_into(9, &mut output),
            Err(NativeBridgeRegionError::InvalidFrame)
        ));
        assert_eq!(output, [0.0, 0.0]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_float64_mapping_preserves_pcm32_precision() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-float64-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 2, 128).unwrap();
        assert_eq!(region.mapping_bytes(), BRIDGE_PAYLOAD_OFFSET + 2 * 128 * 8);
        let pcm = [1_073_741_889_i32, -1_234_567_891_i32];
        let input = pcm.map(|sample| f64::from(sample) / 2_147_483_648.0);
        region.write_f64(4, 1, &input).unwrap();
        assert_eq!(
            f64::from_le_bytes(region.load(BRIDGE_PAYLOAD_OFFSET)),
            input[0]
        );
        let mut output = [0.0_f64; 2];
        let header = region.read_into_f64(4, &mut output).unwrap();
        assert_eq!(output, input);
        assert_eq!(header.payload_bytes, 16);
        let recovered = output.map(|sample| (sample * 2_147_483_648.0).round() as i32);
        assert_eq!(recovered, pcm);
        region.write(4, 2, &[0.25_f32, 0.5_f32]).unwrap();
        let widened = f64::from_le_bytes(region.load(BRIDGE_PAYLOAD_OFFSET));
        assert_eq!(widened, f64::from(0.25_f32));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_header_announces_float64_acknowledges_reads_and_exposes_counters() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-header-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 2, 4).unwrap();
        // Layout mirrors AR_BRIDGE_SHARED_HEADER's C_ASSERTs in bridgeio.h.
        assert_eq!(region.mapping_bytes(), 128 + 2 * 4 * 8);
        assert_eq!(
            u32::from_le_bytes(region.load(88)),
            8,
            "a new region announces float64 samples"
        );
        assert_eq!(region.counters(), NativeBridgeStreamCounters::default());
        region.write_f64(9, 3, &[0.5, -0.5]).unwrap();
        let mut output = [0.0_f64; 2];
        region.read_into_f64(9, &mut output).unwrap();
        assert_eq!(
            u64::from_le_bytes(region.load(96)),
            3,
            "the consumer acknowledges the block it read"
        );
        assert_eq!(
            region.consumer_sequence(),
            3,
            "producers see the same acknowledgement"
        );
        // Simulate the driver-written counters and check each field offset.
        for (index, value) in (1_u64..=7).enumerate() {
            region.store(32 + index * 8, value.to_le_bytes());
        }
        assert_eq!(
            region.counters(),
            NativeBridgeStreamCounters {
                underrun_frames: 1,
                overrun_frames: 2,
                sequence_gaps: 3,
                non_finite_samples: 4,
                format_mismatches: 5,
                last_device_position: 6,
                last_qpc_time: 7,
            }
        );
        // Packet outcome counters follow ReaderSequence (bridgeio.h offsets
        // 104/112/120) and do not alias the stream counters.
        assert_eq!(
            region.packet_counters(),
            NativeBridgePacketCounters::default()
        );
        for (index, value) in (11_u64..=13).enumerate() {
            region.store(104 + index * 8, value.to_le_bytes());
        }
        assert_eq!(
            region.packet_counters(),
            NativeBridgePacketCounters {
                accepted: 11,
                late: 12,
                overrun: 13,
            }
        );
        assert_eq!(region.counters().last_qpc_time, 7);
        assert_eq!(region.consumer_sequence(), 3);
        // A header without the negotiated sample size must not be decoded.
        region.store(88, 4_u32.to_le_bytes());
        assert_eq!(
            region.read_into_f64(9, &mut output),
            Err(NativeBridgeRegionError::SampleSizeMismatch)
        );
        drop(region);
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_protocol_1_1_abi_matches_driver_header() {
        // Exact codes from the C_ASSERTs in bridgeio.h (METHOD_BUFFERED).
        assert_eq!(IOCTL_AUDIOROUTER_BRIDGE_OPEN, 0x0022_E000);
        assert_eq!(IOCTL_AUDIOROUTER_BRIDGE_CLOSE, 0x0022_E004);
        assert_eq!(IOCTL_AUDIOROUTER_BRIDGE_HEARTBEAT, 0x0022_E008);
        assert_eq!(IOCTL_AUDIOROUTER_BRIDGE_QUERY, 0x0022_600C);
        // AR_BRIDGE_CAP_PACKET_COUNTERS and AR_BRIDGE_PACKET_COUNTERS_OFFSET.
        assert_eq!(NATIVE_DRIVER_CAP_PACKET_COUNTERS, 0x40);
        assert_eq!(BRIDGE_PACKET_COUNTERS_OFFSET, 104);
        assert_eq!(std::mem::size_of::<NativeBridgeOpenExtension>(), 64);
        assert_eq!(std::mem::offset_of!(NativeBridgeOpenExtension, flags), 4);
        assert_eq!(std::mem::size_of::<NativeBridgeOpenRequestEx>(), 240);
        assert_eq!(
            std::mem::offset_of!(NativeBridgeOpenRequestEx, extension),
            176
        );
        assert_eq!(
            std::mem::offset_of!(NativeBridgeOpenRequest, generation),
            24
        );
        assert_eq!(
            std::mem::offset_of!(NativeBridgeOpenRequest, section_handle),
            32
        );
        assert_eq!(
            std::mem::offset_of!(NativeBridgeOpenRequest, mapping_bytes),
            40
        );
        assert_eq!(std::mem::offset_of!(NativeBridgeOpenRequest, bus_id), 48);
        assert_eq!(std::mem::size_of::<NativeBridgeDriverInfoRaw>(), 104);
        assert_eq!(
            std::mem::offset_of!(NativeBridgeDriverInfoRaw, driver_version),
            4
        );
        assert_eq!(
            std::mem::offset_of!(NativeBridgeDriverInfoRaw, cable_count),
            12
        );
        assert_eq!(
            std::mem::offset_of!(NativeBridgeDriverInfoRaw, capabilities),
            24
        );
        assert_eq!(
            std::mem::offset_of!(NativeBridgeDriverInfoRaw, default_period_frames),
            36
        );

        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-h".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::RenderSource,
            generation: 3,
            sample_rate_hz: 96_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let request = native_bridge_open_request_ex(&hello, 7, 128 + 2 * 128 * 8).unwrap();
        assert_eq!(request.extension.extension_bytes, 64);
        assert_eq!(request.extension.flags, NATIVE_DRIVER_OPEN_FLAG_FLOAT64);
        assert_eq!(request.extension.reserved, [0; 14]);
        assert_eq!(request.request.mapping_bytes, 128 + 2 * 128 * 8);
    }

    #[test]
    fn native_driver_bridge_carries_eight_channels_while_internal_bridge_keeps_two() {
        // AR_BRIDGE_MAX_CHANNELS / AR_BRIDGE_MAX_PAYLOAD_BYTES in bridgeio.h.
        assert_eq!(NATIVE_DRIVER_MAX_CHANNELS, 8);
        assert_eq!(NATIVE_DRIVER_MAX_PAYLOAD_BYTES, 262_144);
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-b".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 5,
            sample_rate_hz: 96_000,
            channels: 8,
            frames_per_quantum: audiorouter_protocol::MAX_AUDIO_BRIDGE_FRAMES,
            lease_ms: 1_000,
        };
        assert_eq!(
            hello.validate(),
            Err(audiorouter_protocol::AudioBridgeContractError::InvalidChannels),
            "the internal AudioBridge protocol stays at 2 channels"
        );
        assert!(hello
            .validate_with_max_channels(NATIVE_DRIVER_MAX_CHANNELS)
            .is_ok());
        let nine = audiorouter_protocol::AudioBridgeHello {
            channels: 9,
            ..hello.clone()
        };
        assert!(nine
            .validate_with_max_channels(NATIVE_DRIVER_MAX_CHANNELS)
            .is_err());

        let path = std::env::temp_dir().join(format!(
            "audiorouter-8ch-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut session = NativeBridgeSession::create(&path, hello.clone()).unwrap();
        assert_eq!(
            session.mapping_bytes(),
            128 + NATIVE_DRIVER_MAX_PAYLOAD_BYTES
        );
        let samples: Vec<f64> = (0..8 * 4096_i32)
            .map(|index| f64::from(index - 16_384) / 2_147_483_648.0)
            .collect();
        session.write_f64(&samples).unwrap();
        let reader = NativeBridgeRegion::open(&path, 8, 4096).unwrap();
        let mut output = vec![0.0_f64; samples.len()];
        let header = reader.read_into_f64(5, &mut output).unwrap();
        assert_eq!(header.channels, 8);
        assert_eq!(
            header.payload_bytes as usize,
            NATIVE_DRIVER_MAX_PAYLOAD_BYTES
        );
        assert_eq!(
            output, samples,
            "a full 7.1 quantum round-trips bit-exactly"
        );
        drop(reader);
        drop(session);
        let _ = std::fs::remove_file(&path);
        assert!(NativeBridgeRegion::create(&path, 9, 128).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(windows)]
    #[test]
    fn native_driver_open_request_accepts_eight_channels() {
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-a".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::RenderSource,
            generation: 2,
            sample_rate_hz: 48_000,
            channels: 8,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let request = native_bridge_open_request_ex(&hello, 1, 128 + 8 * 128 * 8).unwrap();
        assert_eq!(request.request.channels, 8);
        let nine = audiorouter_protocol::AudioBridgeHello {
            channels: 9,
            ..hello
        };
        assert!(native_bridge_open_request_ex(&nine, 1, 128 + 9 * 128 * 8).is_err());
    }

    #[test]
    fn native_bridge_driver_info_requires_float64_and_protocol_1_1() {
        let info = NativeBridgeDriverInfo {
            protocol_major: 1,
            protocol_minor: 1,
            driver_version: [0, 2, 0, 0],
            cable_count: 2,
            max_cables: 8,
            max_channels: 8,
            capabilities: NATIVE_DRIVER_CAP_SAMPLE_FLOAT64 | NATIVE_DRIVER_CAP_STREAM_COUNTERS,
            supported_rates: 7,
            min_period_frames: 0,
            default_period_frames: 0,
        };
        assert_eq!(info.check_compatible(), Ok(()));
        assert!(info.has(NATIVE_DRIVER_CAP_STREAM_COUNTERS));
        assert!(!info.has(NATIVE_DRIVER_CAP_LOW_LATENCY_PERIODS));
        let no_float64 = NativeBridgeDriverInfo {
            capabilities: NATIVE_DRIVER_CAP_STREAM_COUNTERS,
            ..info
        };
        assert_eq!(
            no_float64.check_compatible(),
            Err(NativeBridgeDriverError::MissingCapability),
            "no silent float32 fallback"
        );
        for (major, minor) in [(2, 0), (0, 9), (1, 0)] {
            let other = NativeBridgeDriverInfo {
                protocol_major: major,
                protocol_minor: minor,
                ..info
            };
            assert_eq!(
                other.check_compatible(),
                Err(NativeBridgeDriverError::VersionMismatch)
            );
        }
        assert!(NativeBridgeDriverError::VersionMismatch
            .user_message()
            .contains("repair it from Setup"));
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_driver_statuses_classify_through_the_real_ntstatus_mapping() {
        // The I/O manager converts the driver's NTSTATUS with this routine;
        // use it rather than a hand-copied table so a wrong code fails here.
        #[link(name = "ntdll")]
        extern "system" {
            fn RtlNtStatusToDosError(status: i32) -> u32;
        }
        let cases = [
            (0xC000_0059_u32, NativeBridgeDriverError::VersionMismatch),
            (0xC000_00BB, NativeBridgeDriverError::NotSupported),
            (0xC000_0043, NativeBridgeDriverError::LeaseHeld),
            (0xC000_0022, NativeBridgeDriverError::AccessDenied),
            (0xC000_009D, NativeBridgeDriverError::CableNotEnabled),
            (0xC000_0184, NativeBridgeDriverError::LeaseNotActive),
            (0xC000_000D, NativeBridgeDriverError::Other),
        ];
        for (status, expected) in cases {
            // SAFETY: a pure ntdll lookup with no pointers or side effects.
            let win32 = unsafe { RtlNtStatusToDosError(status as i32) };
            let error =
                windows::core::Error::from(windows::core::HRESULT::from_components(1, 7, win32));
            assert_eq!(
                classify_native_bridge_error(&error),
                expected,
                "NTSTATUS {status:#x}"
            );
        }
        let missing = windows::core::Error::from(windows::core::HRESULT::from_components(1, 7, 2));
        assert_eq!(
            classify_native_bridge_error(&missing),
            NativeBridgeDriverError::DriverUnavailable
        );
    }

    #[test]
    fn native_bridge_float64_session_round_trips_pcm32_without_narrowing() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-float64-session-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let capture = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-a".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 5,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let mut writer = NativeBridgeSession::create(&path, capture.clone()).unwrap();
        assert_eq!(writer.mapping_bytes(), BRIDGE_PAYLOAD_OFFSET + 2 * 128 * 8);
        let pcm = [1_073_741_889_i32, -1_234_567_891_i32];
        let samples = pcm.map(|sample| f64::from(sample) / 2_147_483_648.0);
        assert_eq!(writer.write_f64(&samples).unwrap(), 1);
        let mut render = capture;
        render.direction = audiorouter_protocol::AudioBridgeDirection::RenderSource;
        let reader = NativeBridgeSession::open(&path, render).unwrap();
        let mut output = [0.0_f64; 2];
        let header = reader.read_into_f64(&mut output).unwrap();
        assert_eq!(header.payload_bytes, 16);
        assert_eq!(output, samples);
        assert_eq!(
            output.map(|sample| (sample * 2_147_483_648.0).round() as i32),
            pcm
        );
        drop(reader);
        writer.remove_owned_mapping().unwrap();
    }

    #[test]
    fn native_bridge_primed_session_is_readable_before_open_and_advances_sequence() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-primed-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-b".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 7,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let samples = vec![0.125; 256];
        let mut writer =
            NativeBridgeSession::create_primed(&path, hello.clone(), &samples).unwrap();
        let mut reader_hello = hello.clone();
        reader_hello.direction = audiorouter_protocol::AudioBridgeDirection::RenderSource;
        let reader = NativeBridgeSession::open(&path, reader_hello.clone()).unwrap();
        let mut output = vec![0.0; 256];
        let header = reader.read_into_f64(&mut output).unwrap();
        assert_eq!(
            (header.generation, header.sequence, header.frames),
            (7, 1, 128)
        );
        assert_eq!(output, samples);
        assert_eq!(writer.write_f64(&samples).unwrap(), 2);
        drop(reader);
        writer.remove_owned_mapping().unwrap();

        assert!(matches!(
            NativeBridgeSession::create_primed(&path, reader_hello, &samples),
            Err(NativeBridgeSessionError::WrongDirection)
        ));
        assert!(!path.exists());
        for invalid in [vec![], vec![f64::NAN; 256], vec![0.0; 257]] {
            assert!(NativeBridgeSession::create_primed(&path, hello.clone(), &invalid).is_err());
            assert!(!path.exists(), "failed prime must remove its owned mapping");
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_prepared_activation_failure_removes_owned_file() {
        let path = std::env::temp_dir().join(format!(
            "bridge-activation-failure-{}.slot",
            std::process::id()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-b".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 7,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let prepared = NativeBridgeSession::create_primed(&path, hello, &[0.125; 256]).unwrap();
        let view = NativeBridgeRegion::open(&path, 2, 128).unwrap();
        // Deliberately absent device: this regression never opens a real driver.
        assert!(NativeBridgeController::activate_prepared_section(
            r"\\.\AudioRouterAbsentActivationTest-8352D503-2D64-44EC-BC81-31A5B18C9191",
            prepared
        )
        .is_err());
        assert!(!path.exists());
        drop(view);
    }

    #[test]
    fn native_bridge_region_rejects_invalid_shapes_before_mapping() {
        let path =
            std::env::temp_dir().join(format!("audiorouter-invalid-bridge-{}", std::process::id()));
        assert!(matches!(
            NativeBridgeRegion::create(&path, NATIVE_DRIVER_MAX_CHANNELS + 1, 128),
            Err(NativeBridgeRegionError::InvalidFrame)
        ));
        assert!(matches!(
            NativeBridgeRegion::create(&path, 2, 0),
            Err(NativeBridgeRegionError::InvalidFrame)
        ));
    }

    #[test]
    fn native_bridge_region_open_rejects_a_non_regular_leaf() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-nonregular-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(
            NativeBridgeRegion::open(&path, 1, 2),
            Err(NativeBridgeRegionError::InvalidPath)
        ));
        std::fs::remove_dir(path).unwrap();
    }

    #[test]
    fn native_bridge_session_negotiates_identity_and_assigns_sequences() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-session-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-main".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 9,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 4,
            lease_ms: 1_000,
        };
        let mut writer = NativeBridgeSession::create(&path, hello.clone()).unwrap();
        let mut reader_hello = hello;
        reader_hello.direction = audiorouter_protocol::AudioBridgeDirection::RenderSource;
        let reader = NativeBridgeSession::open(&path, reader_hello).unwrap();
        let input = [0.25_f32, -0.25, 0.5, -0.5];
        assert_eq!(writer.write(&input).unwrap(), 1);
        assert_eq!(writer.write(&input).unwrap(), 2);
        let mut output = [0.0; 4];
        let header = reader.read_into(&mut output).unwrap();
        assert_eq!(header.sequence, 2);
        assert!(matches!(
            reader.read_into_after(2, &mut output),
            Err(NativeBridgeSessionError::Region(
                NativeBridgeRegionError::SequenceRegression
            ))
        ));
        assert_eq!(output, input);
        assert_eq!(reader.hello().bus_id, "bus-main");
        drop(reader);
        drop(writer);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_session_owner_cleanup_removes_created_mapping() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-owned-mapping-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-cleanup".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 1,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let session = NativeBridgeSession::create(&path, hello).unwrap();
        assert!(path.exists());
        session.remove_owned_mapping().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn native_bridge_session_exposes_a_second_realtime_producer_view() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-session-tap-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-tap".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 11,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 4,
            lease_ms: 1_000,
        };
        let session = NativeBridgeSession::create(&path, hello).unwrap();
        let tap = session.realtime_writer().unwrap();
        let reader = NativeBridgeRegion::open(&path, 2, 4).unwrap();
        let mut block = audiorouter_engine::AudioBlock::new(2, 2).unwrap();
        block.copy_from_interleaved(&[0.1, 0.2, 0.3, 0.4]).unwrap();
        <NativeBridgeRealtimeWriter as audiorouter_engine::AudioTap>::on_processed_block(
            &tap, 0, &block,
        );
        let mut output = [0.0; 4];
        reader.read_into(11, &mut output).unwrap();
        assert_eq!(output, [0.1, 0.2, 0.3, 0.4]);
        drop(reader);
        drop(tap);
        drop(session);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_session_enforces_directional_read_write_roles() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-direction-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-direction".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::RenderSource,
            generation: 12,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 4,
            lease_ms: 1_000,
        };
        let mut session = NativeBridgeSession::create(&path, hello).unwrap();
        assert!(matches!(
            session.write(&[0.0, 0.0]),
            Err(NativeBridgeSessionError::WrongDirection)
        ));
        assert!(matches!(
            session.realtime_writer(),
            Err(NativeBridgeSessionError::WrongDirection)
        ));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn native_bridge_session_rejects_invalid_identity_before_file_creation() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-invalid-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: String::new(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 1,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        assert!(matches!(
            NativeBridgeSession::create(&path, hello),
            Err(NativeBridgeSessionError::InvalidHello(
                audiorouter_protocol::AudioBridgeContractError::EmptyBusId
            ))
        ));
        assert!(!path.exists());
    }

    #[test]
    fn native_bridge_session_expires_and_cannot_be_revived_by_a_late_heartbeat() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-expired-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-main".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 10,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 4,
            lease_ms: 1_000,
        };
        let mut session = NativeBridgeSession::create(&path, hello).unwrap();
        let base = std::time::Instant::now();
        session.heartbeat_at(base).unwrap();
        let expired = base + std::time::Duration::from_millis(1_001);
        assert!(session.is_lease_expired_at(expired));
        assert!(matches!(
            session.heartbeat_at(expired),
            Err(NativeBridgeSessionError::LeaseExpired)
        ));
        assert!(matches!(
            session.write_at(expired, &[0.0; 4]),
            Err(NativeBridgeSessionError::LeaseExpired)
        ));
        drop(session);
        std::fs::remove_file(path).unwrap();
    }

    /// Review R1 (2026-11-10): once the driver owns the lease, a stall or
    /// sleep longer than `lease_ms` must not end the route on the client's
    /// own clock. The driver's HEARTBEAT decides (it renews an owner's
    /// expired lease no rival reclaimed); without this, every such stall
    /// forced a 1/2/4 s reconnect even with a 0.2.5 driver.
    #[test]
    fn driver_owned_session_survives_a_stall_longer_than_its_lease() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-driver-owned-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-main".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 10,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 4,
            lease_ms: 1_000,
        };
        let mut session = NativeBridgeSession::create(&path, hello).unwrap();
        session.defer_lease_to_driver();
        let base = std::time::Instant::now();
        session.heartbeat_at(base).unwrap();
        let stalled = base + std::time::Duration::from_secs(30);
        assert!(!session.is_lease_expired_at(stalled));
        session.write_at(stalled, &[0.0; 8]).unwrap();
        session.heartbeat_at(stalled).unwrap();
        drop(session);
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_control_request_matches_bounded_driver_layout() {
        let hello = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "cable-a".to_owned(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 11,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let request = native_bridge_open_request(&hello, 0, 0).unwrap();
        assert_eq!(std::mem::size_of::<NativeBridgeOpenRequest>(), 176);
        assert_eq!(request.protocol_major, NATIVE_DRIVER_BRIDGE_PROTOCOL_MAJOR);
        assert_eq!(request.protocol_minor, NATIVE_DRIVER_BRIDGE_PROTOCOL_MINOR);
        assert_eq!(request.bus_id_bytes, 14);
        assert_eq!(
            &request.bus_id[..7],
            "cable-a".encode_utf16().collect::<Vec<_>>()
        );
        assert_eq!(request.generation, 11);
        assert_eq!(request.direction, 2);
        let mut render_hello = hello.clone();
        render_hello.direction = audiorouter_protocol::AudioBridgeDirection::RenderSource;
        assert_eq!(
            native_bridge_open_request(&render_hello, 0, 0)
                .unwrap()
                .direction,
            1
        );
        assert!(native_bridge_open_request(
            &audiorouter_protocol::AudioBridgeHello {
                bus_id: "cable-q".to_owned(),
                ..hello.clone()
            },
            0,
            0,
        )
        .is_err());
        for (header_bytes, minor) in [(128, 1), (256, 2)] {
            let mapping_bytes = header_bytes + 2 * 128 * 8;
            assert_eq!(
                native_bridge_open_request(&hello, 1, mapping_bytes)
                    .unwrap()
                    .protocol_minor,
                minor
            );
            assert!(native_bridge_open_request(&hello, 1, mapping_bytes - 1).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_duplex_rejects_mismatched_directions_before_device_open() {
        let render = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-duplex".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::CaptureSink,
            generation: 1,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let capture = render.clone();
        assert!(matches!(
            NativeBridgeDuplexController::create(
                "\\\\.\\AudioRouterVirtualBridge",
                "C:\\missing-render.slot",
                "C:\\missing-capture.slot",
                render,
                capture,
            ),
            Err(NativeBridgeControllerError::InvalidDuplex)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_duplex_rejects_mismatched_bus_before_device_open() {
        let render = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-render".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::RenderSource,
            generation: 1,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let mut capture = render.clone();
        capture.bus_id = "bus-capture".into();
        capture.direction = audiorouter_protocol::AudioBridgeDirection::CaptureSink;
        assert!(matches!(
            NativeBridgeDuplexController::create(
                "\\\\.\\AudioRouterVirtualBridge",
                "C:\\missing-render.slot",
                "C:\\missing-capture.slot",
                render,
                capture,
            ),
            Err(NativeBridgeControllerError::InvalidDuplex)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_duplex_binding_rejects_mismatched_generation_before_device_open() {
        let render = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-generation".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::RenderSource,
            generation: 4,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let mut capture = render.clone();
        capture.direction = audiorouter_protocol::AudioBridgeDirection::CaptureSink;
        capture.generation = 5;
        assert!(matches!(
            NativeBridgeDuplexBinding::create(
                "\\\\.\\AudioRouterVirtualBridge",
                "C:\\missing-render.slot",
                "C:\\missing-capture.slot",
                render,
                capture,
            ),
            Err(NativeBridgeControllerError::InvalidDuplex)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_duplex_rejects_mismatched_shape_before_device_open() {
        let render = audiorouter_protocol::AudioBridgeHello {
            protocol_major: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MAJOR,
            protocol_minor: audiorouter_protocol::AUDIO_BRIDGE_PROTOCOL_MINOR,
            bus_id: "bus-shape".into(),
            direction: audiorouter_protocol::AudioBridgeDirection::RenderSource,
            generation: 4,
            sample_rate_hz: 48_000,
            channels: 2,
            frames_per_quantum: 128,
            lease_ms: 1_000,
        };
        let mut capture = render.clone();
        capture.direction = audiorouter_protocol::AudioBridgeDirection::CaptureSink;
        capture.channels = 1;
        assert!(matches!(
            NativeBridgeDuplexController::create(
                "\\\\.\\AudioRouterVirtualBridge",
                "C:\\missing-render.slot",
                "C:\\missing-capture.slot",
                render,
                capture,
            ),
            Err(NativeBridgeControllerError::InvalidDuplex)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_section_handle_uses_only_the_temporary_bridge_file() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-section-{}-{}.slot",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let region = NativeBridgeRegion::create(&path, 2, 128).unwrap();
        let mapping_bytes = region.mapping_bytes();
        let section = NativeBridgeSectionHandle::for_file(&path, mapping_bytes as u32).unwrap();
        assert_ne!(section.raw_handle(), 0);
        assert_eq!(section.mapping_bytes(), mapping_bytes as u32);
        region.write(12, 1, &[0.25, -0.25, 0.5, -0.5]).unwrap();
        let generation = section.read_bytes(8, 8).unwrap();
        assert_eq!(generation, 12_u64.to_le_bytes());
        drop(section);
        drop(region);
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_section_handle_rejects_a_nonregular_leaf_before_opening() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-section-directory-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        let result = NativeBridgeSectionHandle::for_file(&path, 4096);
        assert!(result.is_err());
        std::fs::remove_dir(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_bridge_section_handle_rejects_an_undersized_file_before_mapping() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-section-small-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, [0_u8; 1]).unwrap();
        let result = NativeBridgeSectionHandle::for_file(&path, 4096);
        assert!(result.is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn opening_an_unknown_render_endpoint_fails_without_starting_audio() {
        let error = SharedRender::open("audiorouter-missing-endpoint", 1_000_000);
        assert!(matches!(error, Err(AudioError::Windows(_))));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs audio devices; hosted CI runners have none"]
    fn active_endpoint_enumeration_is_read_only() {
        let endpoints = enumerate_active_endpoints().unwrap();
        assert!(!endpoints.is_empty());
        assert!(endpoints.iter().all(|endpoint| !endpoint.id.is_empty()));
        assert!(endpoints.iter().all(|endpoint| endpoint.sample_rate_hz > 0));
    }

    /// Each walk copied every `GetId` string without freeing it: ~150 bytes
    /// per endpoint per walk, ~9 MiB/h while playing (2026-10-15 app soak).
    #[cfg(windows)]
    #[test]
    #[ignore = "needs audio devices; hosted CI runners have none"]
    fn endpoint_walks_free_every_endpoint_id() {
        use windows::Win32::System::Memory::{GetProcessHeap, HeapSummary, HEAP_SUMMARY};
        fn heap_allocated() -> usize {
            let mut summary = HEAP_SUMMARY {
                cb: std::mem::size_of::<HEAP_SUMMARY>() as u32,
                ..Default::default()
            };
            // SAFETY: the process heap handle is valid for the process
            // lifetime; `summary` is a live local with `cb` set.
            unsafe { HeapSummary(GetProcessHeap().unwrap(), 0, &mut summary).unwrap() };
            summary.cbAllocated
        }
        let walk = || {
            enumerate_active_endpoints().unwrap();
            enumerate_default_endpoint_bindings().unwrap();
            enumerate_active_endpoint_display_info().unwrap();
            enumerate_endpoint_states().unwrap();
        };
        let endpoints = enumerate_endpoint_states().unwrap().len();
        assert!(endpoints > 0);
        for _ in 0..20 {
            walk();
        }
        let walks = 500;
        let before = heap_allocated();
        for _ in 0..walks {
            walk();
        }
        let grown = heap_allocated().saturating_sub(before);
        let per_endpoint = grown / (walks * endpoints);
        assert!(
            per_endpoint < 16,
            "{grown} bytes stayed allocated after {walks} walks of {endpoints} endpoints"
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs audio devices; hosted CI runners have none"]
    fn endpoint_monitor_starts_with_snapshot_and_no_pending_changes() {
        let mut monitor = EndpointMonitor::start().unwrap();
        assert!(!monitor.snapshot().is_empty());
        assert!(monitor.poll_changes().unwrap().is_empty());
    }
}

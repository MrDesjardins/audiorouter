//! Fake audio devices for tests (configuration review WP6).
//!
//! A `ControlPlane` with `fake_devices` set answers every device question from
//! this list instead of Windows: the active endpoints Play binds, the device
//! list Setup check judges, the cable pairs the feedback check reads. Opening
//! a device never reaches WASAPI: a capture opens a `SilentCapture` fed by the
//! test, a render opens a tap-only branch the test listens to. Every open is
//! logged by ID, so a test can prove Play opened only the devices the session
//! names (AGENTS.md: a missing microphone is never replaced by another input).
//!
//! Test only. The product never sees this module.

use super::*;
use crate::setup_check::DeviceFacts;
use audiorouter_windows_audio::{
    CaptureFeed, EndpointDirection, EndpointInfo, MultiInputCaptureSource, SilentCapture,
};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

/// Peak of the latest block on each channel at an output, the highest level
/// since the last reset and the block count: what a listener at the device
/// would hear.
#[derive(Default)]
pub(crate) struct LevelTap {
    pub(crate) peaks: [AtomicU32; 2],
    /// Highest sample level since the last reset, as `f32` bits (levels are
    /// never negative, so the bits order like the values).
    pub(crate) highest: AtomicU32,
    pub(crate) blocks: AtomicU64,
}

impl AudioTap for LevelTap {
    fn on_processed_block(&self, _start_frame: u64, block: &AudioBlock) {
        for (channel, peak) in self.peaks.iter().enumerate() {
            let level = block.channel(channel).map_or(0.0, |samples| {
                samples.iter().fold(0.0_f32, |m, v| m.max(v.abs()))
            });
            peak.store(level.to_bits(), Ordering::Relaxed);
            self.highest.fetch_max(level.to_bits(), Ordering::Relaxed);
        }
        self.blocks.fetch_add(1, Ordering::Relaxed);
    }
}

impl LevelTap {
    pub(crate) fn peak(&self, channel: usize) -> f32 {
        f32::from_bits(self.peaks[channel].load(Ordering::Relaxed))
    }

    pub(crate) fn highest(&self) -> f32 {
        f32::from_bits(self.highest.load(Ordering::Relaxed))
    }

    pub(crate) fn reset_highest(&self) {
        self.highest.store(0, Ordering::Relaxed);
    }

    pub(crate) fn blocks(&self) -> u64 {
        self.blocks.load(Ordering::Relaxed)
    }
}

/// The endpoint worker hands its fake speaker the device's own float32
/// frames, one packet at a time; this reads them like a listener would.
impl audiorouter_windows_audio::FakeRender for LevelTap {
    fn submit(&self, source: &[u8], bytes_per_frame: usize) {
        let channels = bytes_per_frame / 4;
        if channels == 0 {
            return;
        }
        let mut peaks = [0.0_f32; 2];
        for frame in source.chunks_exact(bytes_per_frame) {
            for (channel, peak) in peaks.iter_mut().enumerate().take(channels) {
                let bytes = [
                    frame[channel * 4],
                    frame[channel * 4 + 1],
                    frame[channel * 4 + 2],
                    frame[channel * 4 + 3],
                ];
                *peak = peak.max(f32::from_ne_bytes(bytes).abs());
            }
        }
        for (peak, level) in self.peaks.iter().zip(peaks) {
            peak.store(level.to_bits(), Ordering::Relaxed);
            self.highest.fetch_max(level.to_bits(), Ordering::Relaxed);
        }
        self.blocks.fetch_add(1, Ordering::Relaxed);
    }
}

/// How an open fails, as Windows reports it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpenFailure {
    InUse,
    AccessDenied,
}

#[derive(Clone)]
pub(crate) struct FakeEndpoint {
    pub(crate) info: EndpointInfo,
    pub(crate) name: String,
    pub(crate) active: bool,
    pub(crate) cable_key: Option<String>,
}

#[derive(Default)]
struct Inner {
    endpoints: Vec<FakeEndpoint>,
    failures: HashMap<String, OpenFailure>,
    opened: Vec<String>,
    feeds: HashMap<String, Arc<CaptureFeed>>,
    taps: HashMap<String, Arc<LevelTap>>,
}

#[derive(Default)]
pub(crate) struct FakeDevices {
    inner: Mutex<Inner>,
}

/// A device as the Windows shared-mode mix format reports it.
pub(crate) fn endpoint_info(
    id: &str,
    direction: EndpointDirection,
    channels: u16,
    bits_per_sample: u16,
    float: bool,
    sample_rate_hz: u32,
) -> EndpointInfo {
    EndpointInfo {
        id: id.into(),
        direction,
        default_period_100ns: 100_000,
        minimum_period_100ns: 30_000,
        sample_rate_hz,
        channels,
        bits_per_sample,
        format_tag: if float { 3 } else { 1 },
        channel_mask: match channels {
            1 => 0x4,
            2 => 0x3,
            6 => 0x3f,
            8 => 0x63f,
            _ => 0,
        },
        subformat_guid: String::new(),
    }
}

impl FakeDevices {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("fake devices lock")
    }

    pub(crate) fn add(&self, info: EndpointInfo, name: &str) {
        self.add_endpoint(FakeEndpoint {
            info,
            name: name.into(),
            active: true,
            cable_key: None,
        });
    }

    pub(crate) fn add_cable_end(&self, info: EndpointInfo, name: &str, cable_key: &str) {
        self.add_endpoint(FakeEndpoint {
            info,
            name: name.into(),
            active: true,
            cable_key: Some(cable_key.into()),
        });
    }

    fn add_endpoint(&self, endpoint: FakeEndpoint) {
        let mut inner = self.inner();
        inner.endpoints.retain(|existing| {
            !(existing.info.id == endpoint.info.id
                && existing.info.direction == endpoint.info.direction)
        });
        inner.endpoints.push(endpoint);
    }

    /// Unplug (or turn off): the device stays known but is not active.
    pub(crate) fn set_active(&self, id: &str, active: bool) {
        for endpoint in self
            .inner()
            .endpoints
            .iter_mut()
            .filter(|e| e.info.id == id)
        {
            endpoint.active = active;
        }
    }

    /// The device vanishes (a driver update re-creates it under a new ID).
    pub(crate) fn remove(&self, id: &str) {
        self.inner()
            .endpoints
            .retain(|endpoint| endpoint.info.id != id);
    }

    pub(crate) fn fail_open(&self, id: &str, failure: Option<OpenFailure>) {
        let mut inner = self.inner();
        match failure {
            Some(failure) => inner.failures.insert(id.into(), failure),
            None => inner.failures.remove(id),
        };
    }

    pub(crate) fn active_endpoints(&self) -> Vec<EndpointInfo> {
        self.inner()
            .endpoints
            .iter()
            .filter(|endpoint| endpoint.active)
            .map(|endpoint| endpoint.info.clone())
            .collect()
    }

    /// What Setup check reads: active devices with their format and cable,
    /// then the known but inactive ones (name only), as `setup_devices` does.
    pub(crate) fn facts(&self) -> Vec<DeviceFacts> {
        self.inner()
            .endpoints
            .iter()
            .map(|endpoint| {
                let active = endpoint.active;
                DeviceFacts {
                    id: endpoint.info.id.clone(),
                    active,
                    render: endpoint.info.direction == EndpointDirection::Render,
                    name: endpoint.name.clone(),
                    sample_rate_hz: if active {
                        endpoint.info.sample_rate_hz
                    } else {
                        0
                    },
                    channels: if active { endpoint.info.channels } else { 0 },
                    is_float32: active && endpoint.info.is_ieee_float32(),
                    bits_per_sample: if active {
                        endpoint.info.bits_per_sample
                    } else {
                        0
                    },
                    channel_mask: if active {
                        endpoint.info.channel_mask
                    } else {
                        0
                    },
                    cable_key: if active {
                        endpoint.cable_key.clone()
                    } else {
                        None
                    },
                }
            })
            .collect()
    }

    /// Every ID a capture or render open was attempted on, in order.
    pub(crate) fn opened(&self) -> Vec<String> {
        self.inner().opened.clone()
    }

    /// The feed a capture endpoint delivers; created at 0 level on first use.
    pub(crate) fn feed(&self, id: &str) -> Arc<CaptureFeed> {
        self.inner()
            .feeds
            .entry(id.into())
            .or_insert_with(|| CaptureFeed::new(0.0, 0.0))
            .clone()
    }

    /// The listener at a render endpoint.
    pub(crate) fn tap(&self, id: &str) -> Arc<LevelTap> {
        self.inner()
            .taps
            .entry(id.into())
            .or_insert_with(|| Arc::new(LevelTap::default()))
            .clone()
    }

    fn check_open(&self, id: &str) -> Result<(), ControlError> {
        let mut inner = self.inner();
        inner.opened.push(id.into());
        let (code, hresult, message) = match inner.failures.get(id) {
            None => return Ok(()),
            Some(OpenFailure::InUse) => (
                "deviceInUse",
                0x8889_000A_u32,
                "The audio device is in use by another application.",
            ),
            Some(OpenFailure::AccessDenied) => (
                "accessDenied",
                0x8007_0005_u32,
                "Windows denied access to the audio device.",
            ),
        };
        Err(ControlError::Audio {
            code,
            operation: Some("open"),
            hresult,
            retryable: code == "deviceInUse",
            remediation: "fake device refusal",
            message: message.into(),
            resource_ids: vec![id.into()],
        })
    }

    /// Open a capture endpoint: logged, possibly refused, then a fed silence.
    pub(crate) fn open_capture(&self, id: &str) -> Result<MultiInputCaptureSource, ControlError> {
        self.check_open(id)?;
        Ok(MultiInputCaptureSource::Silence(
            SilentCapture::with_feed(audiorouter_engine::PROCESSING_QUANTUM_FRAMES, self.feed(id))
                .pretending_to_be(id),
        ))
    }

    /// The endpoint worker's microphone: the same feed, as a plain capture.
    pub(crate) fn open_silent_capture(&self, id: &str) -> Result<SilentCapture, ControlError> {
        self.check_open(id)?;
        Ok(SilentCapture::with_feed(
            audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
            self.feed(id),
        ))
    }

    /// Open a render endpoint: logged and possibly refused; the listener
    /// stays at `tap(id)`.
    pub(crate) fn open_render(&self, id: &str) -> Result<Arc<LevelTap>, ControlError> {
        self.check_open(id)?;
        Ok(self.tap(id))
    }
}

//! How many quanta a route's plugin bridges hold in flight.
//!
//! A device hands audio over in packets: a 10 ms packet at 48 kHz is 480
//! frames, so one pass of the worker runs three or four 128-frame quanta back
//! to back, then nothing until the next packet. A plugin runs in another
//! process, so its result for a quantum cannot be back inside the same pass;
//! the bridge therefore plays the result of the call `depth` quanta earlier
//! (see `audiorouter_plugin_host::PipelineDepth`). With `depth` equal to the
//! quanta per pass the whole burst is answered while the next packet is
//! still being waited for, so nothing is silent and the delay never changes.
//!
//! The delay is part of the route's latency figure the engine lines paths up
//! by, so it has to be right before the first block and must stay the same
//! for the life of the route. Control therefore decides it once, when the
//! route's worker is prepared and its sources are known, and every later
//! bridge start (live edit, Hold-to-compare, plugin reload, automatic
//! restart) reads the same figure.

use audiorouter_engine::{INTERNAL_SAMPLE_RATE_HZ, PROCESSING_QUANTUM_FRAMES};

/// The packet assumed when the route's sources cannot say: a 10 ms shared-mode
/// period, the default of nearly every Windows capture device and of the
/// AudioRouter cable driver. It gives a depth of four.
pub(crate) const FALLBACK_PACKET_FRAMES: u32 = 480;

/// The least depth of a route whose quanta are paced by the audio service
/// thread's clock (a generator, a Network Receive): it wakes every 1 to 2 ms
/// and delivers what is due, so passes of zero, one or two quanta reach the
/// plugin, and a result is due one quantum-time (2.67 ms) after its input.
/// A plugin that takes half a quantum, or one that works in blocks, cannot
/// always do that. The simulation in `audiorouter_plugin_host`'s
/// `pipeline.rs` (`generated_sources_need_a_depth_of_three_...`): at depth 1 a
/// 1.5 ms plugin loses 22% of the quanta, a 2 ms one 35%, a block-based one
/// (4 ms every fourth quantum) 28%; at depth 2 a block-based one still loses
/// 3% to 12%; at depth 3 none loses a quantum. The price is 8 ms of delay
/// instead of 2.7 ms, which is also the delay of an Instrument played live.
pub(crate) const SERVICE_PACED_MIN_DEPTH: u32 = 3;

/// The largest depth a route asks for: 12 quanta, a 32 ms packet at 48 kHz.
/// A longer packet is answered late in its last quanta (they play silence
/// for that pass) instead of delaying every plugin further.
pub(crate) const MAX_ROUTE_PIPELINE_DEPTH: u32 = 12;

/// Extra preallocated quanta beyond the depth, so that a pass which has to
/// catch up on two packets after a stall does not drop an input.
const SLOT_HEADROOM: usize = 4;

/// Frames of one 48 kHz packet from a device period in 100 ns units, rounded
/// to the nearest frame (a 128-frame period stored as 26 667 units is 128.0016
/// frames and must not become a second quantum). `None` for a missing period.
pub(crate) fn packet_frames_from_period_100ns(period_100ns: i64) -> Option<u32> {
    if period_100ns <= 0 {
        return None;
    }
    let rate = i128::from(INTERNAL_SAMPLE_RATE_HZ);
    let frames = (i128::from(period_100ns) * rate + 5_000_000) / 10_000_000;
    u32::try_from(frames.max(1)).ok()
}

/// Quanta one packet of `frames` frames produces in its longest pass.
pub(crate) fn depth_for_packet_frames(frames: u32) -> u32 {
    let quantum = PROCESSING_QUANTUM_FRAMES as u32;
    frames
        .max(1)
        .div_ceil(quantum)
        .clamp(1, MAX_ROUTE_PIPELINE_DEPTH)
}

/// Preallocated quanta for a bridge of this depth.
pub(crate) fn slots_for_depth(depth: u32) -> usize {
    (depth as usize + SLOT_HEADROOM).min(audiorouter_plugin_host::MAX_PLUGIN_PIPELINE_SLOTS)
}

/// The depth and slots a bridge of this depth starts with.
pub(crate) fn pipeline_for_depth(depth: u32) -> (usize, audiorouter_plugin_host::PipelineDepth) {
    let depth = depth.clamp(1, MAX_ROUTE_PIPELINE_DEPTH);
    (
        slots_for_depth(depth),
        audiorouter_plugin_host::PipelineDepth::Fixed(depth),
    )
}

/// What decides the depth of a route's plugin bridges: one figure for the
/// whole route, set when its worker is prepared and read by every bridge
/// start after that (live edit, Hold-to-compare, plugin reload, restart).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RoutePipeline {
    /// The largest packet a source hands the worker per pass, in 48 kHz frames.
    pub(crate) packet_frames: u32,
    /// The least depth the sources' pacing allows (see
    /// [`SERVICE_PACED_MIN_DEPTH`]); 1 for a device-paced route.
    pub(crate) floor: u32,
}

impl RoutePipeline {
    /// The fallback of a route whose worker was never prepared (an editor on
    /// a stopped session, a worker attached directly): a 10 ms packet.
    pub(crate) const UNKNOWN: Self = Self {
        packet_frames: FALLBACK_PACKET_FRAMES,
        floor: 1,
    };

    /// Quanta the route's bridges hold in flight.
    pub(crate) fn depth(self) -> u32 {
        depth_for_packet_frames(self.packet_frames)
            .max(self.floor)
            .clamp(1, MAX_ROUTE_PIPELINE_DEPTH)
    }
}

impl crate::ControlPlane {
    /// The pipeline of the route of `session_id` as prepared, or the
    /// documented fallback when none was recorded.
    pub(crate) fn route_pipeline(
        &self,
        session_id: &audiorouter_domain::EntityId,
    ) -> RoutePipeline {
        self.plugin_routes
            .get(session_id)
            .copied()
            .unwrap_or(RoutePipeline::UNKNOWN)
    }

    /// Quanta every plugin bridge of the route holds in flight.
    pub(crate) fn route_depth(&self, session_id: &audiorouter_domain::EntityId) -> u32 {
        // The steps the watch added while the route played (see
        // `pipeline_watch`) are part of the figure every later start reads.
        let extra = self
            .pipeline_watches
            .get(session_id)
            .map_or(0, |watch| watch.extra());
        (self.route_pipeline(session_id).depth() + extra).min(MAX_ROUTE_PIPELINE_DEPTH)
    }

    /// Fix the route's pipeline when its worker is prepared.
    pub(crate) fn set_route_pipeline(
        &mut self,
        session_id: &audiorouter_domain::EntityId,
        pipeline: RoutePipeline,
    ) {
        self.plugin_routes.insert(
            session_id.clone(),
            RoutePipeline {
                packet_frames: pipeline.packet_frames.max(1),
                floor: pipeline.floor.clamp(1, MAX_ROUTE_PIPELINE_DEPTH),
            },
        );
    }

    /// A device-paced route: its packet alone decides the depth.
    pub(crate) fn set_route_packet_frames(
        &mut self,
        session_id: &audiorouter_domain::EntityId,
        frames: u32,
    ) {
        self.set_route_pipeline(
            session_id,
            RoutePipeline {
                packet_frames: frames,
                floor: 1,
            },
        );
    }

    /// Forget a route's pipeline when its worker detaches.
    pub(crate) fn clear_route_packet_frames(&mut self, session_id: &audiorouter_domain::EntityId) {
        self.plugin_routes.remove(session_id);
    }
}

/// The packet one source hands a worker per pass, in 48 kHz frames.
///
/// - A capture or loopback device: its shared-mode period (the engine
///   converts the device rate, so the time is what carries over).
/// - An application capture: process loopback has no period to ask; its
///   packets follow the 10 ms audio engine period, so the fallback applies.
/// - A generated source (Test Signal, Audio File, Soundboard and the like):
///   the worker is paced by a silent stand-in that delivers one quantum.
/// - A Network Receive node: one network packet, at most 256 frames.
#[cfg(windows)]
pub(crate) fn source_packet_frames(
    binding: &crate::native_paths::NativeMultiInputSourceBinding<'_>,
) -> u32 {
    use crate::native_paths::NativeMultiInputSourceBinding as Binding;
    match binding {
        Binding::Physical(endpoint) => {
            packet_frames_from_period_100ns(endpoint.default_period_100ns)
                .unwrap_or(FALLBACK_PACKET_FRAMES)
        }
        Binding::Application { .. } => FALLBACK_PACKET_FRAMES,
        Binding::Generated => PROCESSING_QUANTUM_FRAMES as u32,
        Binding::Network(_) => audiorouter_windows_audio::MAX_NETWORK_PACKET_FRAMES as u32,
    }
}

/// The least depth one source allows: a generator and a network stream are
/// paced by the audio service thread's clock, not by a device.
#[cfg(windows)]
pub(crate) fn source_min_depth(
    binding: &crate::native_paths::NativeMultiInputSourceBinding<'_>,
) -> u32 {
    use crate::native_paths::NativeMultiInputSourceBinding as Binding;
    match binding {
        Binding::Generated | Binding::Network(_) => SERVICE_PACED_MIN_DEPTH,
        Binding::Physical(_) | Binding::Application { .. } => 1,
    }
}

/// A route's pipeline from its sources: the largest packet, and the largest
/// minimum depth.
#[cfg(windows)]
pub(crate) fn route_pipeline_of<'b, 'a: 'b>(
    bindings: impl IntoIterator<Item = &'b crate::native_paths::NativeMultiInputSourceBinding<'a>>
        + Clone,
) -> RoutePipeline {
    RoutePipeline {
        packet_frames: route_packet_frames_of(bindings.clone()),
        floor: bindings
            .into_iter()
            .map(source_min_depth)
            .max()
            .unwrap_or(1),
    }
}

/// The largest packet among a route's sources: one pass of the shared worker
/// reads one packet of each and runs the quanta they make together.
#[cfg(windows)]
pub(crate) fn route_packet_frames_of<'b, 'a: 'b>(
    bindings: impl IntoIterator<Item = &'b crate::native_paths::NativeMultiInputSourceBinding<'a>>,
) -> u32 {
    bindings
        .into_iter()
        .map(source_packet_frames)
        .max()
        .unwrap_or(FALLBACK_PACKET_FRAMES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_is_answered_in_as_many_quanta_as_its_longest_pass() {
        let table = [
            (1, 1),
            (128, 1),
            (129, 2),
            (256, 2),
            // 10 ms: passes of 4, 4, 4, 3 quanta.
            (480, 4),
            // 44.1 kHz device: 441 frames before conversion, 480 after.
            (441, 4),
            (512, 4),
            // 20 ms.
            (960, 8),
            (1_536, 12),
            // Longer than the largest depth is clamped, never refused.
            (4_096, MAX_ROUTE_PIPELINE_DEPTH),
            (0, 1),
        ];
        for (frames, depth) in table {
            assert_eq!(depth_for_packet_frames(frames), depth, "{frames} frames");
        }
    }

    #[test]
    fn a_device_period_is_rounded_to_the_nearest_frame_before_it_counts_quanta() {
        // 10 ms, 5 ms, 2.5 ms, 20 ms.
        assert_eq!(packet_frames_from_period_100ns(100_000), Some(480));
        assert_eq!(packet_frames_from_period_100ns(50_000), Some(240));
        assert_eq!(packet_frames_from_period_100ns(25_000), Some(120));
        assert_eq!(packet_frames_from_period_100ns(200_000), Some(960));
        // 128 frames at 48 kHz is 26 666.67 units; drivers store 26 667.
        let frames = packet_frames_from_period_100ns(26_667).unwrap();
        assert_eq!(frames, 128);
        assert_eq!(depth_for_packet_frames(frames), 1);
        // Missing periods are unknown, not zero frames.
        assert_eq!(packet_frames_from_period_100ns(0), None);
        assert_eq!(packet_frames_from_period_100ns(-5), None);
    }

    #[test]
    fn the_fallback_packet_is_a_ten_millisecond_period() {
        assert_eq!(depth_for_packet_frames(FALLBACK_PACKET_FRAMES), 4);
        assert_eq!(
            packet_frames_from_period_100ns(100_000),
            Some(FALLBACK_PACKET_FRAMES)
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_route_is_lined_up_by_its_largest_source_packet() {
        use crate::native_paths::NativeMultiInputSourceBinding as Binding;
        let endpoint = |period_100ns| audiorouter_windows_audio::EndpointInfo {
            id: "mic".into(),
            direction: audiorouter_windows_audio::EndpointDirection::Capture,
            default_period_100ns: period_100ns,
            minimum_period_100ns: 30_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        let short = endpoint(50_000);
        let long = endpoint(200_000);
        let unknown = endpoint(0);
        let application = Binding::Application {
            process_id: 1,
            expected_executable: "game.exe",
            expected_executable_path: None,
            expected_creation_time_100ns: 1,
            mode: audiorouter_windows_audio::ProcessLoopbackMode::IncludeTargetTree,
        };
        let packet = |bindings: &[Binding<'_>]| route_packet_frames_of(bindings);
        // One device: its own period. 5 ms is two quanta, 10 ms four.
        assert_eq!(packet(&[Binding::Physical(&short)]), 240);
        // Several inputs: the largest.
        assert_eq!(
            packet(&[Binding::Physical(&short), Binding::Physical(&long)]),
            960
        );
        assert_eq!(
            packet(&[Binding::Physical(&long), Binding::Physical(&short)]),
            960
        );
        // A generated source is paced one quantum at a time and never makes
        // the route deeper than its devices.
        assert_eq!(packet(&[Binding::Generated]), 128);
        assert_eq!(
            packet(&[Binding::Generated, Binding::Physical(&short)]),
            240
        );
        // A device that reports no period and an application capture use the
        // documented 10 ms packet.
        assert_eq!(
            packet(&[Binding::Physical(&unknown)]),
            FALLBACK_PACKET_FRAMES
        );
        assert_eq!(packet(&[application]), FALLBACK_PACKET_FRAMES);
        assert_eq!(packet(&[]), FALLBACK_PACKET_FRAMES);
    }

    /// A generated source or a network stream is paced by the audio service
    /// thread's clock, so its route holds at least three quanta; a device
    /// route holds what its packet makes, and the deeper of the two wins.
    #[cfg(windows)]
    #[test]
    fn service_paced_sources_get_at_least_three_quanta() {
        use crate::native_paths::NativeMultiInputSourceBinding as Binding;
        let endpoint = |period_100ns| audiorouter_windows_audio::EndpointInfo {
            id: "mic".into(),
            direction: audiorouter_windows_audio::EndpointDirection::Capture,
            default_period_100ns: period_100ns,
            minimum_period_100ns: 30_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        };
        let short = endpoint(50_000);
        let long = endpoint(200_000);
        let depth = |bindings: &[Binding<'_>]| route_pipeline_of(bindings).depth();
        // Before: a generated route held one quantum.
        assert_eq!(depth(&[Binding::Generated]), SERVICE_PACED_MIN_DEPTH);
        assert_eq!(SERVICE_PACED_MIN_DEPTH, 3);
        // A 5 ms device is two quanta; with a generator beside it, three.
        assert_eq!(depth(&[Binding::Physical(&short)]), 2);
        assert_eq!(depth(&[Binding::Generated, Binding::Physical(&short)]), 3);
        // A 20 ms device is eight, which the generator does not lower.
        assert_eq!(depth(&[Binding::Generated, Binding::Physical(&long)]), 8);
        // A 256-frame network packet is two quanta and gets the margin too.
        assert_eq!(
            audiorouter_windows_audio::MAX_NETWORK_PACKET_FRAMES as u32,
            256
        );
        // A route that never recorded anything keeps the 10 ms fallback.
        assert_eq!(RoutePipeline::UNKNOWN.depth(), 4);
    }

    #[test]
    fn slots_always_leave_room_above_the_depth() {
        for depth in 1..=MAX_ROUTE_PIPELINE_DEPTH {
            let slots = slots_for_depth(depth);
            assert!(slots > depth as usize, "depth {depth} slots {slots}");
            assert!(slots <= audiorouter_plugin_host::MAX_PLUGIN_PIPELINE_SLOTS);
        }
    }
}

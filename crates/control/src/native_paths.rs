//! Native path workers: lookup, attachment and preparation of endpoint and multi-input workers.

use super::*;
#[cfg(windows)]
use std::collections::HashSet;

/// One mixer source binding for `prepare_native_multi_input_worker`. Order
/// must match the compiler's retained source-node order (`input_node_ids`),
/// the same convention already used for the single-kind capture list. An
/// application source re-supplies its full observed identity explicitly,
/// matching `dispatch_native_applications_prepare`'s revalidation contract,
/// rather than silently trusting the node's persisted parameters.
#[derive(Clone, Copy)]
pub enum NativeMultiInputSourceBinding<'a> {
    Physical(&'a audiorouter_windows_audio::EndpointInfo),
    Application {
        process_id: u32,
        expected_executable: &'a str,
        expected_executable_path: Option<&'a str>,
        expected_creation_time_100ns: u64,
        mode: audiorouter_windows_audio::ProcessLoopbackMode,
    },
    /// A Test Signal or Audio File: the Mixer input chain generates the
    /// audio, and the native input only supplies silent pacing packets.
    Generated,
    /// A Network Receive node: its validated sender/port/buffer parameters.
    Network(&'a audiorouter_domain::Node),
}

/// Whether a physical card's exact saved endpoint is available to open.
#[cfg(windows)]
pub(crate) fn physical_endpoint_available(
    node: &audiorouter_domain::Node,
    endpoints: &[audiorouter_windows_audio::EndpointInfo],
) -> bool {
    use audiorouter_windows_audio::EndpointDirection::{Capture, Render};

    let Some(id) = node.parameters.get("endpointId").and_then(Value::as_str) else {
        return false;
    };
    endpoints.iter().any(|endpoint| {
        endpoint.id == id
            && match node.kind {
                NodeKind::PhysicalInput => {
                    endpoint.direction == Capture || node_spatial_headphones(node)
                }
                NodeKind::PhysicalOutput => endpoint.direction == Render,
                _ => false,
            }
    })
}

/// Why a capture endpoint cannot feed an Input Device node whose output port
/// carries `node_channels`, in words a user can act on, or `None` when it
/// can. One combined message hid which condition failed (issue #123).
pub(crate) fn capture_format_problem(
    endpoint: &audiorouter_windows_audio::EndpointInfo,
    node_channels: usize,
) -> Option<String> {
    if endpoint.direction != audiorouter_windows_audio::EndpointDirection::Capture {
        return Some("the chosen device is an output, not an input; choose an input device".into());
    }
    if !endpoint.is_ieee_float32() {
        return Some(format!(
            "Windows shares it as {}-bit integer audio, and AudioRouter needs 32-bit float; choose another input or report this device",
            endpoint.bits_per_sample
        ));
    }
    if !multi_path_rate_supported(endpoint.sample_rate_hz) {
        return Some(format!(
            "its sample rate is {} Hz; set it between 8 kHz and 192 kHz in Windows Sound settings",
            endpoint.sample_rate_hz
        ));
    }
    if usize::from(endpoint.channels) != node_channels {
        return Some(format!(
            "the device has {} channels and the node has {}; set the device to mono or stereo in Windows Sound settings (Properties, Advanced)",
            endpoint.channels, node_channels
        ));
    }
    None
}

/// A root of a prepared route that has nothing to open: it is off, nothing
/// enabled leaves it, or it is not a capture or generator at all (F9, F21).
/// The engine zeroed its connections, so a silent pacing input stands in.
/// Exhaustive on purpose: a new kind must say whether it is a capture.
#[cfg(windows)]
fn is_silent_stand_in(session: &Session, node: &audiorouter_domain::Node) -> bool {
    let captures = match node.kind {
        NodeKind::PhysicalInput
        | NodeKind::NetworkReceive
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource => true,
        NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::NetworkSend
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
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => false,
    };
    !captures
        || !node.enabled
        || (matches!(
            node.kind,
            NodeKind::ApplicationCapture
                | NodeKind::EndpointLoopback
                | NodeKind::VirtualRenderSource
        ) && node.bypass)
        || !session
            .edges
            .iter()
            .any(|edge| edge.enabled && edge.source_node == node.id)
}

/// The format checks Play makes before it opens a device pair for the
/// endpoint worker, in the words the multi-path worker uses for the same
/// device: which card cannot use which device, and why. Without it the bridge's
/// own refusal ("audio frame size was invalid") reaches the user. A mono device
/// behind a stereo card, or a stereo device behind a mono card, is widened and
/// accepted, as on the multi-path worker.
pub(crate) fn endpoint_pair_refusal(
    capture_name: &str,
    capture: &audiorouter_windows_audio::EndpointInfo,
    node_channels: usize,
    render_name: &str,
    render: &audiorouter_windows_audio::EndpointInfo,
) -> Result<(), ControlError> {
    let channels = match (usize::from(capture.channels), node_channels) {
        (1, 2) | (2, 1) => usize::from(capture.channels),
        _ => node_channels,
    };
    if let Some(problem) = capture_format_problem(capture, channels) {
        return Err(ControlError::InvalidRequest(format!(
            "{capture_name} cannot use its device: {problem}"
        )));
    }
    if render.direction != audiorouter_windows_audio::EndpointDirection::Render {
        return Err(ControlError::InvalidRequest(format!(
            "{render_name} cannot play to its device: it is an input, not an output; choose an output device"
        )));
    }
    if !output_format_supported(
        render.is_ieee_float32(),
        render.channels,
        render.sample_rate_hz,
    ) {
        return Err(ControlError::InvalidRequest(format!(
            "{render_name} cannot play to its device: it is set to {} channel(s) at {} Hz{}. AudioRouter plays to float devices with 2 to {} channels at 8-192 kHz; choose another output, or change it in Windows Sound settings (Properties, Advanced).",
            render.channels,
            render.sample_rate_hz,
            if render.is_ieee_float32() { "" } else { " (not float)" },
            MAX_OUTPUT_DEVICE_CHANNELS
        )));
    }
    Ok(())
}

/// How `prepare_native_path_worker` receives source bindings: in the
/// compiled input order, or keyed by source node.
#[cfg(windows)]
pub(crate) enum MultiInputBindings<'s, 'a> {
    Ordered(&'s [NativeMultiInputSourceBinding<'a>]),
    ByNode {
        sources: &'s HashMap<EntityId, NativeMultiInputSourceBinding<'a>>,
        unavailable_bypassed_endpoints: &'s HashSet<EntityId>,
    },
}

impl ControlPlane {
    pub(crate) fn any_native_worker_attached(&self) -> bool {
        self.native_endpoint_worker.is_some()
            || self.native_endpoint_worker_secondary.is_some()
            || {
                #[cfg(windows)]
                {
                    self.native_duplex_worker.is_some() || self.native_multi_input_worker.is_some()
                }
                #[cfg(not(windows))]
                {
                    false
                }
            }
    }

    /// Release this session's own worker when the session is not playing. Stop
    /// leaves a prepared worker attached ("configured-stopped"), and the next
    /// preparation must replace it rather than fail with "already attached".
    #[cfg(windows)]
    pub(crate) fn release_stopped_worker_of(&mut self, id: &EntityId) -> Result<(), ControlError> {
        if self
            .runtimes
            .get(id)
            .is_some_and(|runtime| runtime.state() == RuntimeState::Running)
        {
            return Ok(());
        }
        if self.native_endpoint_session_is_attached(id) {
            self.detach_native_endpoint_worker_for_session(id)?;
        }
        if self.native_multi_input_worker_session.as_ref() == Some(id)
            && self.native_multi_input_worker.is_some()
        {
            self.detach_native_multi_input_worker()?;
        }
        Ok(())
    }

    /// Whether `id` still has a Recorder writing or finishing its file. A
    /// stopped session in that state keeps its worker until the file is done.
    #[cfg(windows)]
    fn session_recorder_unfinished(&self, id: &EntityId) -> bool {
        let writing = |state: RecorderState| {
            matches!(
                state,
                RecorderState::Recording | RecorderState::Paused | RecorderState::Stopping
            )
        };
        self.recorder_node_states
            .iter()
            .any(|(key, controller)| key.session == *id && writing(controller.state()))
            || self
                .recorders
                .get(id)
                .is_some_and(|controller| writing(controller.state()))
    }

    /// Make room for `keep` by releasing the stopped workers of other sessions,
    /// as the desktop's Play always did. `exclusive` is true for the
    /// multi-path and cable workers (nothing else may be attached); an endpoint
    /// preview needs only the multi-path slot and a free endpoint slot. A
    /// worker that is playing, or whose Recorder is still finishing a file, is
    /// never released: the refusal names the session. Nothing is released
    /// unless every blocking worker can be.
    #[cfg(windows)]
    pub(crate) fn release_other_stopped_workers(
        &mut self,
        keep: &EntityId,
        exclusive: bool,
    ) -> Result<(), ControlError> {
        let primary = self
            .native_endpoint_worker
            .as_ref()
            .and(self.native_endpoint_session.clone());
        let secondary = self
            .native_endpoint_worker_secondary
            .as_ref()
            .and(self.native_endpoint_session_secondary.clone());
        let multi = self
            .native_multi_input_worker
            .as_ref()
            .and(self.native_multi_input_worker_session.clone());
        let endpoint_slots_full_of_others = primary.as_ref().is_some_and(|id| id != keep)
            && secondary.as_ref().is_some_and(|id| id != keep);
        let mut blocking: Vec<(EntityId, bool)> = Vec::new();
        let mut add = |id: &Option<EntityId>, is_multi: bool, blocks: bool| {
            if let Some(id) = id.as_ref().filter(|id| *id != keep && blocks) {
                if !blocking.iter().any(|(seen, _)| seen == id) || is_multi {
                    blocking.push((id.clone(), is_multi));
                }
            }
        };
        add(&multi, true, true);
        add(&primary, false, exclusive || endpoint_slots_full_of_others);
        add(
            &secondary,
            false,
            exclusive || endpoint_slots_full_of_others,
        );
        let name_of = |plane: &Self, id: &EntityId| {
            plane
                .get_session(id)
                .map_or_else(|_| id.as_str().to_owned(), |session| session.name.clone())
        };
        for (other, _) in &blocking {
            let running = self
                .runtimes
                .get(other)
                .is_some_and(|runtime| runtime.state() == RuntimeState::Running);
            if running {
                return Err(ControlError::InvalidRequest(format!(
                    "Another session is playing: \"{}\". Stop it first, then press Play.",
                    name_of(self, other)
                )));
            }
            if self.session_recorder_unfinished(other) {
                return Err(ControlError::InvalidRequest(format!(
                    "Another session is still saving its recording: \"{}\". Wait for the recording to finish, then press Play.",
                    name_of(self, other)
                )));
            }
        }
        for (other, is_multi) in blocking {
            if is_multi {
                self.detach_native_multi_input_worker()?;
            } else if self.native_endpoint_session_is_attached(&other) {
                self.detach_native_endpoint_worker_for_session(&other)?;
            }
        }
        // A cable route another session prepared and never started.
        if self
            .cable_route_prepared
            .as_ref()
            .is_some_and(|(prepared, _)| prepared != keep)
            && exclusive
        {
            self.cable_route_prepared = None;
        }
        Ok(())
    }

    /// The active audio endpoints. A test replaces the system's list, so the
    /// gate that picks and binds a worker runs without a sound card.
    #[cfg(windows)]
    pub(crate) fn active_endpoint_inventory(
        &self,
    ) -> Result<Vec<audiorouter_windows_audio::EndpointInfo>, ControlError> {
        #[cfg(test)]
        if let Some(fake) = &self.fake_devices {
            return Ok(fake.active_endpoints());
        }
        #[cfg(test)]
        if let Some(inventory) = &self.test_endpoint_inventory {
            return Ok(inventory.clone());
        }
        audiorouter_windows_audio::enumerate_active_endpoints().map_err(audio_control_error)
    }

    pub(crate) fn native_endpoint_worker_for_session(
        &self,
        session_id: &EntityId,
    ) -> Option<&audiorouter_windows_audio::NativeAudioWorker> {
        if self.native_endpoint_session.as_ref() == Some(session_id) {
            self.native_endpoint_worker.as_ref()
        } else if self.native_endpoint_session_secondary.as_ref() == Some(session_id) {
            self.native_endpoint_worker_secondary.as_ref()
        } else {
            None
        }
    }

    pub(crate) fn native_endpoint_worker_for_session_mut(
        &mut self,
        session_id: &EntityId,
    ) -> Option<&mut audiorouter_windows_audio::NativeAudioWorker> {
        if self.native_endpoint_session.as_ref() == Some(session_id) {
            self.native_endpoint_worker.as_mut()
        } else if self.native_endpoint_session_secondary.as_ref() == Some(session_id) {
            self.native_endpoint_worker_secondary.as_mut()
        } else {
            None
        }
    }

    pub(crate) fn native_endpoint_session_is_attached(&self, session_id: &EntityId) -> bool {
        self.native_endpoint_worker_for_session(session_id)
            .is_some()
    }

    pub(crate) fn native_endpoint_worker_slot_for_session_mut(
        &mut self,
        session_id: &EntityId,
    ) -> Option<&mut Option<audiorouter_windows_audio::NativeAudioWorker>> {
        if self.native_endpoint_session.as_ref() == Some(session_id) {
            Some(&mut self.native_endpoint_worker)
        } else if self.native_endpoint_session_secondary.as_ref() == Some(session_id) {
            Some(&mut self.native_endpoint_worker_secondary)
        } else {
            None
        }
    }

    pub(crate) fn native_endpoint_taps_for_session_mut(
        &mut self,
        session_id: &EntityId,
    ) -> Option<&mut Option<AudioTapSet>> {
        if self.native_endpoint_session.as_ref() == Some(session_id) {
            Some(&mut self.native_endpoint_taps)
        } else if self.native_endpoint_session_secondary.as_ref() == Some(session_id) {
            Some(&mut self.native_endpoint_taps_secondary)
        } else {
            None
        }
    }

    pub(crate) fn native_endpoint_has_capacity(&self) -> bool {
        (self.native_endpoint_worker.is_none() || self.native_endpoint_worker_secondary.is_none())
            && {
                #[cfg(windows)]
                {
                    self.native_multi_input_worker.is_none() && self.native_duplex_worker.is_none()
                }
                #[cfg(not(windows))]
                {
                    true
                }
            }
    }

    pub(crate) fn native_worker_attached_to(&self, session_id: &EntityId) -> bool {
        self.native_endpoint_session.as_ref() == Some(session_id)
            || self.native_endpoint_session_secondary.as_ref() == Some(session_id)
            || self.native_output_fanout_session.as_ref() == Some(session_id)
            || self.cable_route_prepared_for(session_id)
            || {
                #[cfg(windows)]
                {
                    self.native_duplex_worker_session.as_ref() == Some(session_id)
                        || self.native_multi_input_worker_session.as_ref() == Some(session_id)
                        || self.native_render_source_worker_session.as_ref() == Some(session_id)
                }
                #[cfg(not(windows))]
                {
                    false
                }
            }
    }

    /// Attach an already-opened, exact-binding endpoint worker to one known
    /// session. Opening endpoints is outside this method and the worker stays
    /// stopped until an explicit start call is made.
    pub fn attach_native_endpoint_worker(
        &mut self,
        session_id: EntityId,
        worker: audiorouter_windows_audio::WasapiEndpointWorker,
    ) -> Result<(), ControlError> {
        self.get_session(&session_id)?;
        if self.native_endpoint_session_is_attached(&session_id)
            || !self.native_endpoint_has_capacity()
        {
            return Err(ControlError::InvalidRequest(
                "native endpoint workers are at capacity or the session is already attached".into(),
            ));
        }
        if worker.is_running() {
            return Err(ControlError::InvalidRequest(
                "native endpoint worker must be stopped before attachment".into(),
            ));
        }
        worker.set_privacy_muted(self.privacy_muted);
        let worker = audiorouter_windows_audio::NativeAudioWorker::Endpoint(worker);
        if self.native_endpoint_worker.is_none() {
            self.native_endpoint_worker = Some(worker);
            self.native_endpoint_session = Some(session_id);
        } else {
            self.native_endpoint_worker_secondary = Some(worker);
            self.native_endpoint_session_secondary = Some(session_id);
        }
        // What the saved graph silences is muted by source, before any graph.
        self.apply_single_worker_mutes(false);
        Ok(())
    }

    #[cfg(windows)]
    /// Attach a stopped multi-capture worker to one known session. Its
    /// prepared generation must match the session generation; start and pump
    /// remain explicit control operations.
    pub fn attach_native_multi_input_worker(
        &mut self,
        session_id: EntityId,
        generation: u64,
        worker: audiorouter_windows_audio::NativeMultiInputWorker,
    ) -> Result<(), ControlError> {
        self.get_session(&session_id)?;
        if self.any_native_worker_attached() {
            return Err(ControlError::InvalidRequest(
                "native worker is already attached".into(),
            ));
        }
        if generation == 0 || worker.generation() != generation || worker.is_running() {
            return Err(ControlError::InvalidRequest(
                "native multi-input worker must be stopped and match a nonzero generation".into(),
            ));
        }
        worker.set_privacy_muted(self.privacy_muted);
        self.native_multi_input_worker = Some(audio_thread::MultiInputWorkerHandle::attach(
            &self.audio_thread_shared,
            worker,
        ));
        self.native_multi_input_worker_session = Some(session_id.clone());
        self.native_multi_input_worker_generation = Some(generation);
        self.native_multi_input_applied_generation = None;
        // Inputs the saved graph silences start silent (a bypassed one the
        // worker opened, an input without a connection).
        self.sync_silent_inputs(&session_id);
        Ok(())
    }

    #[cfg(windows)]
    /// Prepare a stopped multi-capture worker from exact source bindings and
    /// the session's validated mixer/fan-out topology. Binding order must
    /// match the compiler's retained source-node order; no endpoint or
    /// process is selected by label, default role, or fallback. A physical
    /// binding must match an enabled physical-input node; an application
    /// binding must match an enabled application-capture node's currently
    /// persisted identity, re-verified the same way a single-source
    /// application worker is.
    pub fn prepare_native_multi_input_worker(
        &mut self,
        session_id: EntityId,
        generation: u64,
        bindings: &[NativeMultiInputSourceBinding<'_>],
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Value, ControlError> {
        if generation == 0
            || bindings.len() < 2
            || bindings.len() > audiorouter_engine::MAX_MIXER_INPUTS
        {
            return Err(ControlError::InvalidRequest(
                "multi-input preparation requires 2..8 source bindings and a nonzero generation"
                    .into(),
            ));
        }
        self.native_multi_input_device_channels.clear();
        self.prepare_native_path_worker(
            session_id,
            generation,
            MultiInputBindings::Ordered(bindings),
            buffer_duration_100ns,
            max_attempts,
            retry_delay_ms,
        )
    }

    /// The session copy the multi-input worker compiles: disabled sources
    /// that feed nothing are dropped (only bound sources are opened), and a
    /// device node whose port channel count differs from its endpoint is
    /// adapted: a stereo node on a mono endpoint reads it through `[1,1]`
    /// duplication, and a mono node on a stereo endpoint (an audio
    /// interface) folds the two channels by its `channelMode` (mono mix when
    /// unset), both folded into its outgoing matrices. The saved session is
    /// never changed.
    #[cfg(windows)]
    pub(crate) fn native_paths_session(
        &self,
        session_id: &EntityId,
    ) -> Result<Session, ControlError> {
        self.validate_endpoint_feedback(self.get_session(session_id)?)?;
        self.adapt_native_paths_session(
            audiorouter_engine::prune_inactive_upstream(self.get_session(session_id)?).into_owned(),
        )
    }

    #[cfg(windows)]
    pub(crate) fn adapt_native_paths_session(
        &self,
        mut session: Session,
    ) -> Result<Session, ControlError> {
        for (node_id, endpoint_channels) in &self.native_multi_input_device_channels {
            let Some(node) = session.nodes.iter_mut().find(|node| node.id == *node_id) else {
                continue;
            };
            // A mono node reading a stereo endpoint takes the channels its
            // channelMode names; unset or "stereo" is the GRAPH-03 mono mix.
            let [left, right] = audiorouter_engine::input_channel_mode_weights(node)
                .filter(|_| *endpoint_channels == 2)
                .unwrap_or([0.5, 0.5]);
            let Some(port) = node.ports.iter_mut().find(|port| {
                port.direction == PortDirection::Output
                    && port.channels != *endpoint_channels
                    && matches!(port.channels, 1 | 2)
            }) else {
                continue;
            };
            let widen = port.channels == 1;
            port.channels = *endpoint_channels;
            let port_name = port.name.clone();
            for edge in session
                .edges
                .iter_mut()
                .filter(|edge| edge.source_node == *node_id && edge.source_port == port_name)
            {
                edge.matrix = if widen {
                    edge.matrix
                        .iter()
                        .flat_map(|weight| [weight * left, weight * right])
                        .collect()
                } else {
                    edge.matrix.chunks(2).map(|row| row.iter().sum()).collect()
                };
            }
        }
        // Every worker takes stereo blocks from its output cards, so a card saved
        // with one channel is played at two (engine `output_cards`): one place
        // for the prepare and for every live republish.
        Ok(audiorouter_engine::widen_output_cards(&session).into_owned())
    }

    #[cfg(windows)]
    /// Prepare the stopped multi-input worker for every independent path of
    /// the session (GRAPH-15): one Mixer path through `nativeMultiInputs`, or
    /// any number of paths through `nativePaths`. All paths share one
    /// generation and lifecycle.
    pub(crate) fn prepare_native_path_worker(
        &mut self,
        session_id: EntityId,
        generation: u64,
        bindings: MultiInputBindings<'_, '_>,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<Value, ControlError> {
        if generation == 0 {
            return Err(ControlError::InvalidRequest(
                "multi-input preparation requires a nonzero generation".into(),
            ));
        }
        self.get_session(&session_id)?;
        if self.any_native_worker_attached() {
            return Err(ControlError::InvalidRequest(
                "native worker is already attached".into(),
            ));
        }
        let mut session = self.native_paths_session(&session_id)?;
        let unavailable_bypassed_endpoints = match &bindings {
            MultiInputBindings::ByNode {
                unavailable_bypassed_endpoints,
                ..
            } => Some(*unavailable_bypassed_endpoints),
            MultiInputBindings::Ordered(_) => None,
        };
        if let Some(unavailable_bypassed_endpoints) = unavailable_bypassed_endpoints {
            // Keep the saved device choice. The runtime graph treats an
            // unavailable bypassed endpoint like an endpoint switched off.
            for node in &mut session.nodes {
                if unavailable_bypassed_endpoints.contains(&node.id) {
                    node.enabled = false;
                }
            }
        }
        // The packets this route's sources hand the worker per pass fix how
        // many quanta its plugin bridges hold in flight, from the first
        // block and for the life of the route.
        let pipeline = match &bindings {
            MultiInputBindings::Ordered(list) => crate::plugin_depth::route_pipeline_of(*list),
            MultiInputBindings::ByNode { sources, .. } => {
                crate::plugin_depth::route_pipeline_of(sources.values())
            }
        };
        self.set_route_pipeline(&session_id, pipeline);
        let plugin_stages = self.prepare_plugin_stages(
            &session,
            audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
            None,
        )?;
        // A bypassed plugin still runs in the graph, with its bridge set to
        // pass audio dry. Leaving it out made a later live un-bypass insert a
        // stage whose worker pipeline was empty: a quantum of silence and a
        // latency step. Live flag changes then only flip the bridge flag.
        // The planner is told which plugins the session really has bypassed:
        // the rewrite below hides it, and a bypassed plugin does not add its
        // own latency (it keeps the worker's pipeline only).
        let mut inactive_plugins = std::collections::HashSet::new();
        for node in session.nodes.iter_mut().filter(|node| {
            audiorouter_engine::hosts_plugin_worker(node.kind) && node.enabled && node.bypass
        }) {
            if plugin_stages.deactivate_started_bridge(&node.id) {
                crate::plugins::turn_plugin_on_for_compile(node, &mut inactive_plugins);
            }
        }
        let media =
            self.session_audio_media(&session, audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ)?;
        let compiled = audiorouter_engine::compile_native_paths_with_plugin_flags(
            &session,
            RuntimeGeneration::new(generation),
            &plugin_stages.stages,
            &media,
            &inactive_plugins,
        )
        .map_err(|error| {
            // Explained against the session the user saved, not the pruned copy.
            let saved = self
                .get_session(&session_id)
                .map_or_else(|_| session.clone(), Clone::clone);
            crate::refusals::compile_refusal(
                &saved,
                audiorouter_engine::refusal_reason::RefusalTarget::NativePaths,
                &audiorouter_engine::refusal_reason::RefusalFacts {
                    plugins: Some(&plugin_stages.stages),
                    inactive_plugins: Some(&inactive_plugins),
                    audio_media: Some(&media),
                },
                error,
                |error| {
                    ControlError::InvalidRequest(format!("multi-input graph rejected: {error:?}"))
                },
            )
        })?;
        let source_node_ids = compiled.input_node_ids().to_vec();
        // The paths the compiler left out beside the ones that play, noted in the
        // same words Setup check uses; named from the session the user saved.
        let notes: Vec<serde_json::Value> = audiorouter_engine::refusal_reason::skipped_path_notes(
            self.get_session(&session_id).unwrap_or(&session),
            compiled.skipped_nodes(),
        )
        .iter()
        .map(audiorouter_engine::refusal_reason::RefusalReason::to_json)
        .collect();
        // A route written by node (Play) names every device it can open. A
        // root with none is silent by design, not an error (F9, F21): an
        // input that is off, and a root that is not a capture at all (an
        // unfed Mixer, switch, Recorder or tool, which the engine keeps only
        // when nothing in the session can sound). The caller of
        // `nativeMultiInputs.prepare` lists its sources itself and keeps the
        // old rule that each is a device or an application.
        let by_node = matches!(bindings, MultiInputBindings::ByNode { .. });
        let bindings = match bindings {
            MultiInputBindings::Ordered(list) => {
                if source_node_ids.len() != list.len() {
                    return Err(ControlError::InvalidRequest(
                        "source binding count does not match the prepared graph source count"
                            .into(),
                    ));
                }
                list.iter().collect::<Vec<_>>()
            }
            MultiInputBindings::ByNode { sources, .. } => source_node_ids
                .iter()
                .map(|node_id| {
                    let node = session.nodes.iter().find(|node| node.id == *node_id);
                    sources
                        .get(node_id)
                        .or_else(|| {
                            node.filter(|node| is_silent_stand_in(&session, node))
                                .map(|_| &NativeMultiInputSourceBinding::Generated)
                        })
                        .ok_or_else(|| {
                            crate::refusals::refused(vec![crate::refusals::device_not_chosen(
                                &session, node_id,
                            )])
                        })
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        let mut source_channels = Vec::with_capacity(source_node_ids.len());
        let mut unopened_capture_nodes = HashSet::new();
        // Per source: render a 5.1/7.1 capture to two ears (headphones or speakers).
        let mut binaural_sources = Vec::with_capacity(source_node_ids.len());
        for (node_id, binding) in source_node_ids.iter().zip(bindings.iter().copied()) {
            let node = session
                .nodes
                .iter()
                .find(|node| node.id == *node_id)
                .ok_or_else(|| {
                    ControlError::InvalidRequest("prepared source node is missing".into())
                })?;
            // A bypassed input is still opened and muted at the gate
            // (input_silence), so turning the bypass off needs no restart.
            if !by_node && (!node.enabled || node.bypass) {
                return Err(crate::refusals::refused(vec![crate::refusals::input_off(
                    &session, node_id,
                )]));
            }
            let channels = node
                .ports
                .iter()
                .find(|port| port.direction == PortDirection::Output)
                .map(|port| usize::from(port.channels))
                .ok_or_else(|| {
                    ControlError::InvalidRequest("source node output port is missing".into())
                })?;
            match (node.kind, binding) {
                // The same engine classifier the binding used, not a copy of it.
                (kind, NativeMultiInputSourceBinding::Generated)
                    if audiorouter_engine::renders_own_audio(kind) => {}
                // The silent stand-in of a root that has nothing to open.
                (_, NativeMultiInputSourceBinding::Generated)
                    if by_node && is_silent_stand_in(&session, node) =>
                {
                    if audiorouter_engine::is_audio_source(node.kind) {
                        unopened_capture_nodes.insert(node.id.clone());
                    }
                }
                (NodeKind::NetworkReceive, NativeMultiInputSourceBinding::Network(_)) => {
                    if !(1..=audiorouter_windows_audio::MAX_NETWORK_CHANNELS).contains(&channels) {
                        return Err(ControlError::InvalidRequest(
                            "a Network Receive node plays mono or stereo audio".into(),
                        ));
                    }
                }
                (NodeKind::PhysicalInput, NativeMultiInputSourceBinding::Physical(endpoint))
                    if node_spatial_headphones(node) =>
                {
                    let refusal = surround_capture_refusal(
                        endpoint.is_ieee_float32(),
                        endpoint.channels,
                        endpoint.channel_mask,
                        endpoint.sample_rate_hz,
                    );
                    if refusal == Some(SurroundRefusal::Format) || channels != 2 {
                        return Err(ControlError::InvalidRequest(format!(
                            "{}: surround to headphones needs a float capture device at 8–192 kHz",
                            node.name
                        )));
                    }
                    if refusal == Some(SurroundRefusal::Layout) {
                        return Err(ControlError::InvalidRequest(format!(
                            "{}: surround to headphones needs a 5.1 or 7.1 device, but the selected device has {} channel(s). Set the game's playback device to 7.1 in Windows Sound settings (Configure speakers), or turn surround off for this input",
                            node.name, endpoint.channels
                        )));
                    }
                    binaural_sources.push(node_spatial_options(node));
                    source_channels.push(channels);
                    continue;
                }
                (NodeKind::PhysicalInput, NativeMultiInputSourceBinding::Physical(endpoint)) => {
                    if let Some(problem) = capture_format_problem(endpoint, channels) {
                        return Err(ControlError::InvalidRequest(format!(
                            "{} cannot use its device: {problem}",
                            node.name
                        )));
                    }
                }
                (
                    NodeKind::ApplicationCapture,
                    NativeMultiInputSourceBinding::Application {
                        process_id,
                        expected_executable,
                        expected_executable_path,
                        expected_creation_time_100ns,
                        ..
                    },
                ) => {
                    let process_id_value = Value::from(u64::from(*process_id));
                    let creation_time_value = Value::from(expected_creation_time_100ns.to_string());
                    let executable_matches = node
                        .parameters
                        .get("executable")
                        .and_then(Value::as_str)
                        .is_some_and(|value| value.eq_ignore_ascii_case(expected_executable));
                    // A PID-free node (goal or .exe pick) is bound at Play to the
                    // running app found by name; its saved path, if any, must agree.
                    let all_instances =
                        node.parameters.get("processPolicy").and_then(Value::as_str)
                            == Some("allVerifiedInstances");
                    let matches_identity = if all_instances {
                        executable_matches
                            && match node
                                .parameters
                                .get("executablePath")
                                .and_then(Value::as_str)
                            {
                                Some(saved) => expected_executable_path
                                    .is_some_and(|path| path.eq_ignore_ascii_case(saved)),
                                None => true,
                            }
                    } else {
                        node.parameters
                            .get("processId")
                            .is_some_and(|value| value == &process_id_value)
                            && executable_matches
                            && node
                                .parameters
                                .get("creationTime100ns")
                                .is_some_and(|value| value == &creation_time_value)
                    };
                    if !matches_identity || channels != 2 {
                        return Err(ControlError::InvalidRequest(
                            "application capture binding does not match the enabled node's identity".into(),
                        ));
                    }
                }
                (NodeKind::EndpointLoopback, _) => {
                    return Err(crate::refusals::refused(vec![
                        crate::refusals::unusable_source(&session, node_id),
                    ]));
                }
                _ => {
                    return Err(ControlError::InvalidRequest(
                        "multi-input capture sources must be enabled physical inputs or application captures matching their binding kind".into(),
                    ));
                }
            }
            binaural_sources.push(None);
            source_channels.push(channels);
        }
        let mixer = audiorouter_engine::RealtimeMixerFanout::from_paths(
            compiled,
            4,
            &source_channels,
            audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
        )
        .map_err(|error| {
            ControlError::InvalidRequest(format!(
                "multi-input feeder preparation failed: {error:?}"
            ))
        })?;
        #[cfg(test)]
        let fake_devices = self.fake_devices.clone();
        #[cfg(not(test))]
        let fake_devices: Option<()> = None;
        if self.endpoint_monitor.is_none() && fake_devices.is_none() {
            self.endpoint_monitor = Some(
                audiorouter_windows_audio::EndpointMonitor::start().map_err(audio_control_error)?,
            );
        }
        let mut capture_clients = Vec::with_capacity(bindings.len());
        let mut application_sources = Vec::new();
        for (binding, binaural) in bindings
            .iter()
            .copied()
            .zip(binaural_sources.iter().copied())
        {
            match binding {
                NativeMultiInputSourceBinding::Network(node) => capture_clients.push(
                    audiorouter_windows_audio::MultiInputCaptureSource::Network(
                        start_network_receiver(node)?,
                    ),
                ),
                NativeMultiInputSourceBinding::Generated => capture_clients.push(
                    audiorouter_windows_audio::MultiInputCaptureSource::Silence(
                        audiorouter_windows_audio::SilentCapture::new(
                            audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
                        ),
                    ),
                ),
                NativeMultiInputSourceBinding::Physical(endpoint) => {
                    // A test's fake device opens as a fed silence (no WASAPI).
                    #[cfg(test)]
                    if let Some(fake) = &fake_devices {
                        capture_clients.push(fake.open_capture(&endpoint.id)?);
                        continue;
                    }
                    let monitor = self
                        .endpoint_monitor
                        .as_mut()
                        .ok_or(ControlError::Internal("endpoint monitor missing"))?;
                    // The multi-path graph runs at 48 kHz; a 44.1/96 kHz device
                    // is resampled by the Windows audio engine as it opens.
                    let _ = buffer_duration_100ns;
                    let opened = if endpoint.direction
                        == audiorouter_windows_audio::EndpointDirection::Render
                    {
                        audiorouter_windows_audio::SharedCapture::open_loopback_at_rate(
                            &endpoint.id,
                            audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
                        )
                    } else {
                        audiorouter_windows_audio::SharedCapture::open_bound_at_rate_with_retry(
                            monitor,
                            endpoint,
                            audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
                            max_attempts,
                            retry_delay_ms,
                        )
                    };
                    match opened {
                        Ok(client) if binaural.is_some() => capture_clients.push(
                            audiorouter_windows_audio::MultiInputCaptureSource::Binaural(
                                audiorouter_windows_audio::BinauralCapture::new(
                                    client,
                                    usize::from(endpoint.channels),
                                    endpoint.channel_mask,
                                    binaural.unwrap_or_default(),
                                )
                                .map_err(|error| {
                                    ControlError::InvalidRequest(format!(
                                        "surround to headphones cannot use this device layout: {error:?}"
                                    ))
                                })?,
                            ),
                        ),
                        Ok(client) => capture_clients.push(
                            audiorouter_windows_audio::MultiInputCaptureSource::Physical(client),
                        ),
                        Err(error) => return Err(endpoint_audio_control_error(error, &endpoint.id)),
                    }
                }
                NativeMultiInputSourceBinding::Application {
                    process_id,
                    expected_executable,
                    expected_executable_path,
                    expected_creation_time_100ns,
                    mode,
                } => {
                    // A closed application does not block the Mixer route: its
                    // input starts silent and reconnects when the app starts.
                    let bound = match audiorouter_windows_audio::bind_application_or_restarted(
                        *process_id,
                        expected_executable,
                        *expected_executable_path,
                        *expected_creation_time_100ns,
                    ) {
                        Ok(application) => Some(application),
                        Err(
                            audiorouter_windows_audio::AudioError::ApplicationNotFound { .. }
                            | audiorouter_windows_audio::AudioError::ApplicationIdentityChanged {
                                ..
                            }
                            | audiorouter_windows_audio::AudioError::ApplicationRestartNotFound {
                                ..
                            },
                        ) if expected_executable_path.is_some() => None,
                        Err(error) => return Err(audio_control_error(error)),
                    };
                    let (capture, application) = match bound {
                        Some(application) => (
                            audiorouter_windows_audio::MultiInputCaptureSource::ApplicationLoopback(
                                audiorouter_windows_audio::ProcessLoopbackCapture::open(
                                    application.process_id,
                                    *mode,
                                )
                                .map_err(audio_control_error)?,
                            ),
                            Some(application),
                        ),
                        None => (
                            audiorouter_windows_audio::MultiInputCaptureSource::Silence(
                                audiorouter_windows_audio::SilentCapture::new(
                                    audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
                                ),
                            ),
                            None,
                        ),
                    };
                    application_sources.push(MultiInputApplicationSource {
                        session_id: session_id.clone(),
                        node_id: source_node_ids[capture_clients.len()].clone(),
                        input_index: capture_clients.len(),
                        executable: (*expected_executable).to_owned(),
                        executable_path: expected_executable_path.map(str::to_owned),
                        current_executable_path: application
                            .as_ref()
                            .and_then(|application| application.executable_path.clone()),
                        process_id: application
                            .as_ref()
                            .map_or(0, |application| application.process_id),
                        creation_time_100ns: application
                            .as_ref()
                            .and_then(|application| application.creation_time_100ns)
                            .unwrap_or(*expected_creation_time_100ns),
                        mode: *mode,
                        state: "configured-stopped",
                        detail: "Prepared for this application. Start the route to capture audio.",
                        // A closed application is looked for right away.
                        next_probe_at: if application.is_some() {
                            Instant::now() + APPLICATION_CAPTURE_LIVENESS_POLL
                        } else {
                            Instant::now()
                        },
                        retry_delay: APPLICATION_CAPTURE_RETRY_MIN,
                    });
                    capture_clients.push(capture);
                }
            }
        }
        let feeder = audiorouter_windows_audio::WasapiMultiInputFanout::new(
            mixer,
            &source_channels,
            audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
            audiorouter_windows_audio::MAX_FLOAT32_ACCUMULATOR_FRAMES,
        )
        .map_err(|error| {
            ControlError::InvalidRequest(format!(
                "multi-input feeder preparation failed: {error:?}"
            ))
        })?;
        let worker =
            audiorouter_windows_audio::NativeMultiInputWorker::new(capture_clients, feeder)
                .map_err(|error| {
                    ControlError::InvalidRequest(format!(
                        "multi-input worker preparation failed: {error:?}"
                    ))
                })?;
        self.attach_native_multi_input_worker(session_id.clone(), generation, worker)?;
        if let Some(worker) = self.native_multi_input_worker.as_mut() {
            worker.unopened_capture_nodes = unopened_capture_nodes;
            if let Some(unavailable_bypassed_endpoints) = unavailable_bypassed_endpoints {
                worker
                    .unavailable_bypassed_endpoints
                    .clone_from(unavailable_bypassed_endpoints);
            }
        }
        if let Err(error) = plugin_stages.publish(self, &session_id) {
            let _ = self.detach_native_multi_input_worker();
            return Err(error);
        }
        self.live_graph_stale.remove(&session_id);
        self.live_publication_warnings.remove(&session_id);
        self.multi_input_application_sources = application_sources;
        self.register_multi_input_generators(&session_id);
        self.pending_endpoint_changes.clear();
        let mut answer = json!({
            "sessionId": session_id,
            "generation": generation,
            "state": "configured-stopped",
            "sources": bindings.iter().map(|binding| match binding {
                NativeMultiInputSourceBinding::Physical(endpoint) => json!({ "kind": "physical", "endpointId": endpoint.id }),
                NativeMultiInputSourceBinding::Generated => json!({ "kind": "generated" }),
                NativeMultiInputSourceBinding::Network(node) => json!({ "kind": "network", "nodeId": node.id }),
                NativeMultiInputSourceBinding::Application { process_id, expected_executable, .. } => json!({ "kind": "application", "processId": process_id, "executable": expected_executable }),
            }).collect::<Vec<_>>(),
            "sourceNodeIds": source_node_ids,
            "branchNodeIds": self
                .native_multi_input_worker
                .as_ref()
                .ok_or(ControlError::Internal("attached native worker missing"))?
                .output_node_ids(),
        });
        if !notes.is_empty() {
            answer["notes"] = json!(notes);
        }
        Ok(answer)
    }

    #[cfg(windows)]
    pub fn start_native_multi_input_worker(&mut self) -> Result<(), ControlError> {
        let session_id = self
            .native_multi_input_worker_session
            .clone()
            .ok_or_else(|| {
                ControlError::InvalidRequest("native multi-input worker is not attached".into())
            })?;
        let generation = self.native_multi_input_worker_generation.ok_or_else(|| {
            ControlError::InvalidRequest("native multi-input worker generation is missing".into())
        })?;
        let runtime = self.runtimes.get(&session_id).ok_or_else(|| {
            ControlError::InvalidRequest("native multi-input worker session is unavailable".into())
        })?;
        if runtime.state() != RuntimeState::Running || runtime.generation() != generation {
            return Err(ControlError::InvalidRequest(
                "native multi-input worker requires the matching running session generation".into(),
            ));
        }
        self.native_multi_input_worker
            .as_mut()
            .ok_or_else(|| {
                ControlError::InvalidRequest("native multi-input worker is not attached".into())
            })?
            .start()
            .map_err(|error| {
                ControlError::InvalidRequest(format!("native input start failed: {error:?}"))
            })
    }

    #[cfg(windows)]
    pub fn stop_native_multi_input_worker(&mut self) -> Result<(), ControlError> {
        if let Some(session_id) = self.native_multi_input_worker_session.as_ref() {
            if self
                .runtimes
                .get(session_id)
                .is_some_and(|runtime| runtime.state() == RuntimeState::Running)
            {
                return Err(ControlError::InvalidRequest(
                    "stop the session before stopping its native multi-input worker".into(),
                ));
            }
        }
        self.native_multi_input_worker
            .as_mut()
            .ok_or_else(|| {
                ControlError::InvalidRequest("native multi-input worker is not attached".into())
            })?
            .stop()
            .map_err(|error| {
                ControlError::InvalidRequest(format!("native input stop failed: {error:?}"))
            })
    }

    #[cfg(windows)]
    /// Attach several stopped exact physical render workers to the one
    /// control-owned capture/graph worker. The fan-out taps are merged into
    /// the next matching graph generation; no output stream is started by
    /// attachment.
    pub fn attach_native_output_fanout(
        &mut self,
        session_id: EntityId,
        generation: u64,
        fanout: audiorouter_windows_audio::WasapiOutputFanout,
    ) -> Result<(), ControlError> {
        self.get_session(&session_id)?;
        if !self.native_endpoint_session_is_attached(&session_id) {
            return Err(ControlError::InvalidRequest(
                "native output fan-out requires an attached endpoint worker".into(),
            ));
        }
        if self.native_output_fanout.is_some() {
            return Err(ControlError::InvalidRequest(
                "native output fan-out is already attached".into(),
            ));
        }
        if fanout.is_running() || fanout.generation() != generation || generation == 0 {
            return Err(ControlError::InvalidRequest(
                "native output fan-out must be stopped and match a nonzero generation".into(),
            ));
        }
        self.native_output_fanout = Some(fanout);
        self.native_output_fanout_session = Some(session_id);
        self.native_output_fanout_generation = Some(generation);
        Ok(())
    }

    #[cfg(windows)]
    /// Attach a stopped, already-negotiated duplex bridge worker to one
    /// session. Endpoint opening and bridge negotiation remain outside this
    /// control operation; the session generation is checked again at start.
    pub fn attach_native_duplex_worker(
        &mut self,
        session_id: EntityId,
        generation: u64,
        worker: audiorouter_windows_audio::NativeBridgeDuplexWorker,
    ) -> Result<(), ControlError> {
        self.get_session(&session_id)?;
        if self.any_native_worker_attached() {
            return Err(ControlError::InvalidRequest(
                "native worker is already attached".into(),
            ));
        }
        if self.native_render_source_worker.is_some() {
            return Err(ControlError::InvalidRequest(
                "native render-source worker conflicts with a duplex worker".into(),
            ));
        }
        if worker.is_running() {
            return Err(ControlError::InvalidRequest(
                "native duplex worker must be stopped before attachment".into(),
            ));
        }
        worker.set_privacy_muted(self.privacy_muted);
        self.native_duplex_worker = Some(worker);
        self.native_duplex_worker_session = Some(session_id.clone());
        self.native_duplex_worker_generation = Some(generation);
        self.apply_single_worker_mutes(false);
        Ok(())
    }

    #[cfg(windows)]
    /// Transfer a prepared render-source lease into a stopped worker that
    /// renders the virtual bus to one exact physical output. This worker may
    /// coexist with the session's primary capture/graph worker, but its bus
    /// and generation remain independently bound and its endpoint stays
    /// stopped until session start.
    pub fn attach_prepared_native_render_source_worker(
        &mut self,
        bus_id: &EntityId,
        session_id: EntityId,
        generation: u64,
        render: audiorouter_windows_audio::SharedRender,
        bridge: audiorouter_windows_audio::WasapiSchedulerBridge,
    ) -> Result<(), ControlError> {
        self.get_session(&session_id)?;
        if generation == 0 {
            return Err(ControlError::InvalidRequest(
                "native render-source worker generation must be nonzero".into(),
            ));
        }
        if self.native_render_source_worker.is_some() {
            return Err(ControlError::InvalidRequest(
                "native render-source worker is already attached".into(),
            ));
        }
        if self.native_duplex_worker.is_some() {
            return Err(ControlError::InvalidRequest(
                "native render-source worker conflicts with a duplex worker".into(),
            ));
        }
        let binding = self
            .native_render_source_bindings
            .get(bus_id)
            .ok_or_else(|| {
                ControlError::InvalidRequest("native render-source binding is not prepared".into())
            })?;
        if binding.generation() != generation {
            return Err(ControlError::InvalidRequest(
                "native render-source binding generation is stale".into(),
            ));
        }
        let binding = self
            .native_render_source_bindings
            .remove(bus_id)
            .ok_or(ControlError::Internal("native binding missing"))?;
        self.deactivate_virtual_bridge(bus_id);
        // A cable's blocks are the driver's period; one pass reads one block.
        self.set_route_packet_frames(&session_id, u32::from(binding.frames_per_quantum()));
        let worker = audiorouter_windows_audio::NativeBridgeInputWorker::from_render_source_binding(
            binding, render, bridge,
        );
        worker.set_privacy_muted(self.privacy_muted);
        self.native_render_source_worker = Some(worker);
        self.native_render_source_worker_session = Some(session_id);
        self.native_render_source_worker_generation = Some(generation);
        self.apply_single_worker_mutes(false);
        Ok(())
    }

    /// Open a device and close it again, to learn whether Windows lets it be
    /// used before a playing route is stopped to add it.
    pub(crate) fn probe_endpoint_opens(
        &self,
        endpoint: &audiorouter_windows_audio::EndpointInfo,
    ) -> Result<(), ControlError> {
        let render = endpoint.direction == audiorouter_windows_audio::EndpointDirection::Render;
        #[cfg(test)]
        if let Some(fake) = &self.fake_devices {
            if render {
                fake.open_render(&endpoint.id)?;
            } else {
                fake.open_capture(&endpoint.id)?;
            }
            return Ok(());
        }
        let mut monitor =
            audiorouter_windows_audio::EndpointMonitor::start().map_err(audio_control_error)?;
        let opened = if render {
            audiorouter_windows_audio::SharedRender::open_refreshed_bound_with_retry(
                &mut monitor,
                endpoint,
                0,
                1,
                0,
            )
            .map(drop)
        } else {
            audiorouter_windows_audio::SharedCapture::open_bound_at_rate_with_retry(
                &mut monitor,
                endpoint,
                audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
                1,
                0,
            )
            .map(drop)
        };
        opened.map_err(|error| endpoint_audio_control_error(error, &endpoint.id))
    }

    /// Prepare a stopped native worker from two endpoint descriptors returned
    /// by the authoritative device inventory. This is an explicit control
    /// operation: it refreshes and revalidates the exact persisted identities,
    /// opens clients in stopped state, and never selects a replacement. The
    /// caller must still invoke `start_native_endpoint_worker` (normally via
    /// `session_start`) to begin moving audio.
    pub fn prepare_native_endpoint_worker(
        &mut self,
        session_id: EntityId,
        capture: &audiorouter_windows_audio::EndpointInfo,
        render: &audiorouter_windows_audio::EndpointInfo,
        buffer_duration_100ns: i64,
        max_attempts: u32,
        retry_delay_ms: u64,
    ) -> Result<(), ControlError> {
        self.get_session(&session_id)?;
        if self.native_endpoint_session_is_attached(&session_id)
            || !self.native_endpoint_has_capacity()
        {
            return Err(ControlError::InvalidRequest(
                "native endpoint worker limit reached or session is already attached".into(),
            ));
        }
        // A caller that knows the cards (Play) has already named them; the
        // endpoint methods name the devices' roles.
        endpoint_pair_refusal("the input", capture, 2, "the output", render)?;
        // The capture device's period is the packet this route's plugin
        // bridges are lined up by, from the first block and for the life of
        // the route (see `plugin_depth`).
        let packet_frames =
            crate::plugin_depth::packet_frames_from_period_100ns(capture.default_period_100ns)
                .unwrap_or(crate::plugin_depth::FALLBACK_PACKET_FRAMES);
        self.set_route_packet_frames(&session_id, packet_frames);
        let bridge =
            audiorouter_windows_audio::WasapiSchedulerBridge::new_for_endpoints_at_graph_rate(
                2,
                capture,
                render,
                audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
                audiorouter_windows_audio::MAX_FLOAT32_ACCUMULATOR_FRAMES,
                audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
            )
            .map_err(audio_control_error)?;
        // Tests with fake devices open a fake microphone and speaker in place
        // of the two WASAPI clients; the bridge above is the real one.
        #[cfg(test)]
        if let Some(fake) = self.fake_devices.clone() {
            let microphone = fake.open_silent_capture(&capture.id)?;
            let speaker = fake.open_render(&render.id)?;
            let worker = audiorouter_windows_audio::WasapiEndpointWorker::new_with_fakes(
                microphone,
                &capture.id,
                speaker,
                &render.id,
                bridge,
            );
            return self.attach_native_endpoint_worker(session_id, worker);
        }
        if self.endpoint_monitor.is_none() {
            self.endpoint_monitor = Some(
                audiorouter_windows_audio::EndpointMonitor::start().map_err(audio_control_error)?,
            );
        }
        let monitor = self
            .endpoint_monitor
            .as_mut()
            .ok_or(ControlError::Internal("endpoint monitor missing"))?;
        let capture_client =
            audiorouter_windows_audio::SharedCapture::open_refreshed_bound_with_retry(
                monitor,
                capture,
                buffer_duration_100ns,
                max_attempts,
                retry_delay_ms,
            )
            .map_err(audio_control_error)?;
        let render_client =
            match audiorouter_windows_audio::SharedRender::open_refreshed_bound_with_retry(
                monitor,
                render,
                buffer_duration_100ns,
                max_attempts,
                retry_delay_ms,
            ) {
                Ok(render_client) => render_client,
                Err(error) => {
                    drop(capture_client);
                    return Err(audio_control_error(error));
                }
            };
        let worker = audiorouter_windows_audio::WasapiEndpointWorker::new(
            capture_client,
            render_client,
            bridge,
        );
        let result = self.attach_native_endpoint_worker(session_id, worker);
        if result.is_ok() {
            // Preparation resolved the latest monitor snapshot explicitly;
            // older inventory observations must not invalidate this fresh
            // stopped binding when it is later started.
            self.pending_endpoint_changes.clear();
        }
        result
    }
}

#[cfg(test)]
#[path = "native_paths_tests.rs"]
mod tests;

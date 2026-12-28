//! Runtime status, audio status, generations, event subscriptions and verbose diagnostics.

use super::*;
#[cfg(windows)]
use std::collections::HashSet;

/// Durations and plugin-start count of one live graph publication, reported
/// by `graph.commit` so reuse is measurable rather than assumed (D7).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct LivePublicationTiming {
    pub(crate) prepare_micros: u64,
    pub(crate) swap_micros: u64,
    pub(crate) plugin_starts: usize,
}

/// The result of restarting a playing route for a saved change.
pub(crate) struct MultiInputRestart {
    pub(crate) generation: u64,
    /// Set when the saved change could not be applied because a device did
    /// not open, so the route resumed with its previous stand-in cards left
    /// silent; the error that refused the restart.
    pub(crate) blocked_by: Option<ControlError>,
}

pub(crate) fn elapsed_micros(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

impl ControlPlane {
    pub(crate) fn status_snapshot(&mut self) -> Result<Value, ControlError> {
        let mut active_session_ids = self
            .runtimes
            .iter()
            .filter(|(_, runtime)| runtime.state() == RuntimeState::Running)
            .map(|(id, _)| id.as_str().to_owned())
            .collect::<Vec<_>>();
        active_session_ids.sort();
        let session_count = if let Some(storage) = &self.storage {
            storage.count_sessions().map_err(storage_error)?
        } else {
            self.store.sessions(500).len()
        };
        let (recent_recovery_crashes, recovery_safe_mode) = self.recovery_status()?;
        let (audio, reason) = self.audio_status();
        // Recovery cancellations must remain explainable after Stop removes
        // the live worker (and its periodic audio-health snapshot).
        let reason = self
            .last_audio_pump_error
            .as_deref()
            .filter(|reason| {
                reason.starts_with("recovery cancelled:")
                    || reason.starts_with("resume offer excluded:")
            })
            .unwrap_or(reason);
        Ok(json!({
            "build": self.build,
            "audio": audio,
            "deviceDiscovery": "available",
            "reason": reason,
            "storage": if self.storage.is_some() { "sqlite" } else { "memory" },
            "sessionCount": session_count,
            "quarantinedSessions": self.quarantined_sessions,
            "activeSessionCount": active_session_ids.len(),
            "activeSessionIds": active_session_ids,
            "privacyMute": {
                "muted": self.privacy_muted,
                "persistence": if self.storage.is_some() { "durable" } else { "memory" },
                "audioEffect": "process-local-when-realtime-backend-is-available"
            },
            "recovery": {
                "safeMode": recovery_safe_mode,
                "recentCrashes": recent_recovery_crashes,
                "persistence": if self.storage.is_some() { "durable" } else { "memory" }
            },
            "eventCursor": {
                "backendEpoch": self.events.backend_epoch(),
                "latestSequence": self.events.latest_sequence()
            }
        }))
    }

    pub(crate) fn native_adapter_state(&self) -> &'static str {
        if self
            .native_endpoint_worker
            .as_ref()
            .is_some_and(audiorouter_windows_audio::NativeAudioWorker::is_running)
            || self
                .native_endpoint_worker_secondary
                .as_ref()
                .is_some_and(audiorouter_windows_audio::NativeAudioWorker::is_running)
        {
            return "running";
        }
        #[cfg(windows)]
        if self
            .native_duplex_worker
            .as_ref()
            .is_some_and(|worker| worker.is_running())
        {
            return "running";
        }
        #[cfg(windows)]
        if self
            .native_render_source_worker
            .as_ref()
            .is_some_and(|worker| worker.is_running())
        {
            return "running";
        }
        #[cfg(windows)]
        if self
            .native_multi_input_worker
            .as_ref()
            .is_some_and(|worker| worker.is_running())
        {
            return "running";
        }
        #[cfg(windows)]
        if self.cable_route_running() {
            return "running";
        }
        if self.native_endpoint_worker.is_some() || self.native_endpoint_worker_secondary.is_some()
        {
            return "configured-stopped";
        }
        #[cfg(windows)]
        if self.native_duplex_worker.is_some() {
            return "configured-stopped";
        }
        #[cfg(windows)]
        if self.native_render_source_worker.is_some() {
            return "configured-stopped";
        }
        #[cfg(windows)]
        if self.native_multi_input_worker.is_some() {
            return "configured-stopped";
        }
        #[cfg(windows)]
        if self.cable_route_session().is_some() {
            return "configured-stopped";
        }
        "implemented-not-activated"
    }

    pub(crate) fn native_session_id(&self) -> Option<&EntityId> {
        if self.native_endpoint_worker.is_some() || self.native_endpoint_worker_secondary.is_some()
        {
            return self
                .native_endpoint_session
                .as_ref()
                .or(self.native_endpoint_session_secondary.as_ref());
        }
        #[cfg(windows)]
        if self.native_duplex_worker.is_some() {
            return self.native_duplex_worker_session.as_ref();
        }
        #[cfg(windows)]
        if self.native_render_source_worker.is_some() {
            return self.native_render_source_worker_session.as_ref();
        }
        #[cfg(windows)]
        if self.native_multi_input_worker.is_some() {
            return self.native_multi_input_worker_session.as_ref();
        }
        #[cfg(windows)]
        if let Some(session) = self.cable_route_session() {
            return Some(session);
        }
        None
    }

    /// Whether every enabled plugin node of `session` already has a bridge
    /// this route is playing. A flag-only republish reuses those bridges; a
    /// missing one (a plugin just enabled while playing) must be prepared and
    /// started through the ordinary path instead of failing the commit.
    pub(crate) fn live_plugin_bridges_are_complete(
        &self,
        session_id: &EntityId,
        session: &Session,
    ) -> bool {
        session
            .nodes
            .iter()
            .filter(|node| node.enabled && node.kind == NodeKind::Plugin)
            .all(|node| self.plugin_bridge(session_id, &node.id).is_ok())
    }

    /// Forget a stale-graph marker only after a publication prepared from the
    /// saved session. A flag-only publication, including hold-to-compare,
    /// reuses the playing bridges by node ID and cannot prove that a plugin
    /// identity or saved state the user changed actually took effect.
    pub(crate) fn record_live_publication(&mut self, session_id: &EntityId, live: LiveEdit) {
        if live != LiveEdit::FlagsOnly {
            self.live_graph_stale.remove(session_id);
        }
    }

    /// The saved session as a reuse base for a flag-only publication that has no
    /// committed previous session (hold-to-compare). A comparison only overlays
    /// bypass, so plugin identity and saved state are unchanged; `None` here
    /// makes the preparation start every plugin in the chain.
    pub(crate) fn saved_reuse_base(
        &self,
        session_id: &EntityId,
        previous: Option<&Session>,
        live: LiveEdit,
    ) -> Result<Option<Session>, ControlError> {
        if previous.is_none() && live == LiveEdit::FlagsOnly {
            Ok(Some(self.get_session(session_id)?.clone()))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn republish_running_native_graph(
        &mut self,
        session_id: &EntityId,
        generation: u64,
        live: LiveEdit,
        previous: Option<&Session>,
        candidate: Option<&Session>,
    ) -> Result<Option<(&'static str, LivePublicationTiming)>, ControlError> {
        #[cfg(test)]
        if std::mem::take(&mut self.live_publication_refused) {
            return Err(ControlError::RestartRequired(
                "test: live graph publication refused".into(),
            ));
        }
        if self.native_endpoint_session_is_attached(session_id) {
            // The endpoint worker plays one chain. A saved shape that
            // `choose_native_worker` gives to the multi-path worker (an output
            // added, a second source) cannot be published here: the single-chain
            // compiler would refuse it and leave a route that sounds nothing.
            // Ask for the restart, which prepares the other worker.
            let target = match candidate {
                Some(candidate) => candidate,
                None => self.get_session(session_id)?,
            };
            // Only a change of SHAPE asks for it: an input or output turned
            // off or bypassed also makes `choose_native_worker` answer Paths,
            // but a route keeps its worker until Stop (worker_choice.rs), and
            // the endpoint worker plays that edit, silenced by its gates.
            use crate::worker_choice::PathsReason as Why;
            // Exhaustive on purpose: a new reason must say whether it is a shape.
            let shape_changed = match crate::worker_choice::choose_native_worker(target).reason {
                Some(
                    Why::OtherSource
                    | Why::OtherSink
                    | Why::RecorderOrSwitch
                    | Why::SeveralDevices
                    | Why::ChannelMismatch
                    | Why::MonoBesideMixerSwitchOrPlugin
                    | Why::SeveralPaths
                    | Why::SpareCard,
                ) => true,
                Some(
                    Why::NoCapture | Why::NoRender | Why::DeviceOff | Why::Surround | Why::GateOff,
                )
                | None => false,
            };
            if shape_changed {
                return Err(ControlError::RestartRequired(
                    "the route's sources or outputs changed; stop and press Play to apply".into(),
                ));
            }
            let sample_rate_hz = self
                .native_endpoint_worker_for_session(session_id)
                .ok_or(ControlError::Internal("attached native worker missing"))?
                .bridge()
                .sample_rate_hz();
            let timing = self.activate_native_graph_candidate_with_flags(
                session_id,
                generation,
                sample_rate_hz,
                candidate,
                live,
                previous.or(candidate),
            )?;
            return Ok(Some((
                self.native_adapter_kind().unwrap_or("endpoint"),
                timing,
            )));
        }
        // The cable route compiles its graph once at start; the edit is saved
        // and applies at the next Play.
        #[cfg(windows)]
        if self.cable_route_running() && self.cable_route_session() == Some(session_id) {
            return Err(ControlError::RestartRequired(
                "changes to a cable-to-cable route apply after Stop and Play".into(),
            ));
        }
        #[cfg(windows)]
        if self.native_multi_input_worker_session.as_ref() == Some(session_id)
            && self.native_multi_input_worker.is_some()
        {
            // The surround renderer is chosen when the capture opens.
            let worker = self
                .native_multi_input_worker
                .as_ref()
                .ok_or(ControlError::Internal("attached native worker missing"))?;
            // The graph about to be published, not the saved one: a restore of
            // the old graph (an overlay candidate) is checked against itself.
            let current = match candidate {
                Some(candidate) => candidate,
                None => self.get_session(session_id)?,
            };
            let unopened = current
                .nodes
                .iter()
                .filter(|node| {
                    node.enabled
                        && !node.bypass
                        && (worker.unavailable_bypassed_endpoints.contains(&node.id)
                            || worker.unopened_capture_nodes.contains(&node.id))
                        && current.edges.iter().any(|edge| {
                            edge.enabled
                                && (edge.source_node == node.id || edge.destination_node == node.id)
                        })
                })
                .collect::<Vec<_>>();
            // Devices are opened only once nothing else stands in the way.
            // A card a failed restart left as a stand-in reports that same
            // error here, so later edits do not keep restarting after it.
            let endpoint_change = if unopened.is_empty() {
                None
            } else {
                Some(
                    unopened
                        .iter()
                        .find_map(|node| self.preflight_unopened_source(current, node).err())
                        .or_else(|| {
                            unopened
                                .iter()
                                .find_map(|node| worker.remembered_open_error(&node.id))
                        })
                        .unwrap_or_else(|| {
                            ControlError::RestartRequired(
                                "an audio source or output must be opened; stop and press Play to apply"
                                    .into(),
                            )
                        }),
                )
            };
            for (index, node_id) in worker.input_node_ids().iter().enumerate() {
                if endpoint_change.is_none()
                    && current.nodes.iter().any(|node| {
                        node.id == *node_id
                            && node.kind == NodeKind::PhysicalInput
                            && node_spatial_options(node) != worker.capture_spatial_options(index)
                    })
                {
                    return Err(ControlError::RestartRequired(
                        "surround settings changed; stop and press Play to apply".into(),
                    ));
                }
            }
            let prepare_started = Instant::now();
            let (worker_inputs, worker_outputs) =
                (worker.input_node_ids(), worker.output_node_ids());
            // Silence first, publish second: the mutes follow the saved graph
            // whichever graph this publication carries (a hold-to-compare
            // restore republishes an older one).
            self.mute_silent_inputs(session_id);
            if let Some(error) = endpoint_change {
                return Err(error);
            }
            let (compiled, plugin_stages) = self.prepare_live_native_paths(
                session_id,
                generation,
                live,
                previous,
                candidate,
                &worker_inputs,
                &worker_outputs,
            )?;
            let prepare_micros = elapsed_micros(prepare_started);
            let swap_started = Instant::now();
            self.native_multi_input_worker
                .as_mut()
                .ok_or(ControlError::Internal("attached native worker missing"))?
                .replace_path_set(compiled)
                .map_err(|_| {
                    ControlError::RestartRequired(
                        "the route's sources or outputs changed; stop and press Play to apply"
                            .into(),
                    )
                })?;
            // Open what the saved graph turns on, now that a graph plays it.
            self.sync_silent_inputs(session_id);
            // The swap succeeded: publish new handles and apply the deferred
            // control changes to reused plugins.
            if let Err(error) = plugin_stages.publish(self, session_id) {
                // The saved graph is already playing. A rejected control
                // update must not turn the commit into a reported failure,
                // but the next commit must prepare the plugin again rather
                // than trust a stale template.
                self.live_graph_stale.insert(session_id.clone());
                self.live_publication_warnings.insert(
                    session_id.clone(),
                    format!(
                        "the route is playing, but a plugin control update was rejected: {}",
                        control_error_message(&error)
                    ),
                );
            } else {
                self.record_live_publication(session_id, live);
            }
            let timing = LivePublicationTiming {
                prepare_micros,
                swap_micros: elapsed_micros(swap_started),
                plugin_starts: plugin_stages.started_count(),
            };
            // The commit started a new runtime generation; the worker keeps
            // playing its prepared one and now serves both.
            self.native_multi_input_applied_generation = Some(generation);
            self.register_multi_input_generators(session_id);
            return Ok(Some(("multi-input", timing)));
        }
        Ok(None)
    }

    /// Listed is not the same as usable: a device that is busy or refused
    /// would stop the playing route on restart.
    #[cfg(windows)]
    fn preflight_unopened_source(
        &self,
        session: &Session,
        node: &audiorouter_domain::Node,
    ) -> Result<(), ControlError> {
        use crate::refusals::{
            application_not_running, device_not_chosen, device_not_connected, refused,
            unusable_source,
        };

        match node.kind {
            NodeKind::PhysicalInput | NodeKind::PhysicalOutput => {
                if node
                    .parameters
                    .get("endpointId")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    return Err(refused(vec![device_not_chosen(session, &node.id)]));
                }
                let endpoints = self.active_endpoint_inventory()?;
                if !crate::native_paths::physical_endpoint_available(node, &endpoints) {
                    return Err(refused(vec![device_not_connected(session, &node.id)]));
                }
            }
            NodeKind::ApplicationCapture => {
                let binding = crate::native_dispatch::application_path_binding(session, node)?;
                if !crate::native_dispatch::application_path_is_available(binding) {
                    return Err(refused(vec![application_not_running(session, &node.id)]));
                }
            }
            NodeKind::EndpointLoopback | NodeKind::VirtualRenderSource => {
                return Err(refused(vec![unusable_source(session, &node.id)]));
            }
            _ => {}
        }
        Ok(())
    }

    /// The compiled paths a live publication swaps into the playing multi-path
    /// worker, with the plugin stages they use. `worker_inputs` and
    /// `worker_outputs` are the playing worker's source and output nodes: an
    /// input or output the worker already opened keeps its place in the graph
    /// even when the user turned it off or bypassed it, as silence, so the swap
    /// matches the playing graph by identity and nothing is restarted.
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_live_native_paths(
        &mut self,
        session_id: &EntityId,
        generation: u64,
        live: LiveEdit,
        previous: Option<&Session>,
        candidate: Option<&Session>,
        worker_inputs: &[EntityId],
        worker_outputs: &[EntityId],
    ) -> Result<
        (
            audiorouter_engine::CompiledPathSet,
            crate::plugins::PluginStageSet,
        ),
        ControlError,
    > {
        // Hold-to-compare publishes the saved graph with a bypass overlay
        // and has no committed previous session. The saved session is the
        // right reuse base: a comparison changes no plugin identity or
        // saved state. Without it a missing plugin worker made the
        // preparation start every plugin in the chain. A failed save
        // passes the graph that was playing so the restore does not depend
        // on the save that could not apply.
        let previous = previous.or(candidate);
        let saved_reuse_base = self.saved_reuse_base(session_id, previous, live)?;
        let previous = previous.or(saved_reuse_base.as_ref());
        let mut session = match candidate {
            Some(candidate) => {
                self.adapt_native_paths_session(self.with_comparison((*candidate).clone()))?
            }
            None if live == LiveEdit::FlagsOnly => self.adapt_native_paths_session(
                self.with_comparison(self.get_session(session_id)?.clone()),
            )?,
            // Not pruned yet: an input the worker already opened must reach
            // the normalization below with its flags, whichever edit this is.
            None => {
                self.validate_endpoint_feedback(self.get_session(session_id)?)?;
                self.adapt_native_paths_session(self.get_session(session_id)?.clone())?
            }
        };
        // Every edit class: a slider or a connection edit saved while an input
        // is off or bypassed must not play that input (F1a), and a disabled
        // input the worker opened must keep its place so the swap still
        // matches the playing graph.
        normalize_live_path_flags(&mut session, worker_inputs, worker_outputs);
        session = audiorouter_engine::prune_inactive_upstream(&session).into_owned();
        let mut inactive_plugins = std::collections::HashSet::new();
        let plugin_stages = if live == LiveEdit::FlagsOnly
            && self.live_plugin_bridges_are_complete(session_id, &session)
        {
            let mut stages = crate::plugins::PluginStageSet::empty();
            let guards = crate::plugins::plugin_unchanged_guards(&session);
            for node in session
                .nodes
                .iter_mut()
                .filter(|node| audiorouter_engine::hosts_plugin_worker(node.kind))
            {
                let live =
                    match self.plugin_live_bridge(session_id, &node.id) {
                        Ok(live) => live,
                        Err(_) if !node.enabled => continue,
                        Err(_) => return Err(ControlError::RestartRequired(
                            "a plugin changed while the route was preparing; stop and press Play"
                                .into(),
                        )),
                    };
                live.set_silence_if_unchanged(guards.contains(&node.id));
                let mut compiler_owns_flags = false;
                match live {
                    crate::plugins::LivePluginBridge::Standard(bridge) => {
                        stages.defer_reuse(
                            node.id.clone(),
                            bridge,
                            Vec::new(),
                            guards.contains(&node.id),
                            node.enabled && !node.bypass,
                        );
                    }
                    #[cfg(windows)]
                    crate::plugins::LivePluginBridge::Sidechain(bridge) => {
                        // Multi-bus bypass is compiled from the session
                        // flags; the live flag list only drives the
                        // ordinary bridge's processing switch.
                        stages.stages.insert(node.id.clone(), bridge);
                        compiler_owns_flags = true;
                    }
                }
                if !compiler_owns_flags {
                    crate::plugins::turn_plugin_on_for_compile(node, &mut inactive_plugins);
                }
            }
            stages
        } else {
            self.prepare_plugin_stages(
                &session,
                audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
                previous,
            )?
        };
        let worker_generation = self
            .native_multi_input_worker_generation
            .unwrap_or(generation);
        let media =
            self.session_audio_media(&session, audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ)?;
        let mut compiled = audiorouter_engine::compile_native_paths_with_plugin_flags(
            &session,
            RuntimeGeneration::new(worker_generation),
            &plugin_stages.stages,
            &media,
            &inactive_plugins,
        )
        .map_err(|error| {
            // Explained against the session the user saved, not the pruned copy.
            let saved = candidate
                .map(|candidate| (*candidate).clone())
                .or_else(|| self.get_session(session_id).ok().cloned())
                .unwrap_or_else(|| session.clone());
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
        if let Some(handles) =
            self.reusable_source_transports(&session, source_retention(live, previous))
        {
            compiled.retain_unchanged_source_transports(&handles);
        }
        Ok((compiled, plugin_stages))
    }

    /// A saved change the playing multi-path route could not absorb (new
    /// sources, outputs or path layout). The commit already started a new
    /// runtime generation, which the old worker does not serve: left alone,
    /// the service stops pumping it and the route falls silent. Restart it
    /// with the saved graph (Stop, detach, prepare, Play), as the desktop
    /// Play does. While a recording runs, a restart would split the take, so
    /// the old route keeps playing instead and Stop/Play stays the user's
    /// choice. `None` when no multi-path worker plays this session.
    #[cfg(windows)]
    pub(crate) fn restart_or_keep_multi_input_route(
        &mut self,
        session_id: &EntityId,
        generation: u64,
    ) -> Option<Result<MultiInputRestart, ControlError>> {
        let on_paths = self.native_multi_input_worker_session.as_ref() == Some(session_id)
            && self.native_multi_input_worker.is_some();
        let on_endpoint = self.native_endpoint_session_is_attached(session_id);
        if !on_paths && !on_endpoint {
            return None;
        }
        // Keep the current audio when the take or the caller requires it.
        if self.multi_input_restart_held(session_id) {
            if on_paths {
                self.native_multi_input_applied_generation = Some(generation);
            }
            return None;
        }
        Some((|| {
            // Read the old worker's stand-in cards before detaching it: if the
            // restart fails, the route resumes with exactly these cards left
            // as silence, so nothing else is silenced and no other device is
            // bound in a card's place.
            let stand_in_cards: HashSet<EntityId> = if on_paths {
                self.native_multi_input_worker
                    .as_ref()
                    .map(|worker| {
                        worker
                            .unavailable_bypassed_endpoints
                            .iter()
                            .chain(worker.unopened_capture_nodes.iter())
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                HashSet::new()
            };
            self.session_stop(session_id)?;
            if on_endpoint {
                self.detach_native_endpoint_worker_for_session(session_id)?;
            } else {
                self.detach_native_multi_input_worker()?;
            }
            let attempted = (|| -> Result<u64, ControlError> {
                self.dispatch_native_paths_prepare_excluding(
                    Some(json!({ "sessionId": session_id.as_str() })),
                    &HashSet::new(),
                )?;
                let started = self.session_start(session_id)?;
                Ok(started
                    .get("generation")
                    .and_then(Value::as_u64)
                    .unwrap_or(generation))
            })();
            match attempted {
                Ok(restarted) => Ok(MultiInputRestart {
                    generation: restarted,
                    blocked_by: None,
                }),
                Err(original) if !stand_in_cards.is_empty() && on_paths => {
                    self.release_failed_restart(session_id);
                    let restarted = match self.prepare_and_start_restart(
                        session_id,
                        &stand_in_cards,
                        generation,
                    ) {
                        Ok(restarted) => restarted,
                        Err(_) => {
                            self.release_failed_restart(session_id);
                            return Err(original);
                        }
                    };
                    // Remember which cards still failed to open and why, so
                    // later edits report this instead of restarting again
                    // until Stop and Play.
                    let active_failed: Vec<EntityId> = self
                        .get_session(session_id)
                        .map(|saved| {
                            saved
                                .nodes
                                .iter()
                                .filter(|node| {
                                    node.enabled
                                        && !node.bypass
                                        && stand_in_cards.contains(&node.id)
                                })
                                .map(|node| node.id.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(worker) = self.native_multi_input_worker.as_mut() {
                        for node_id in active_failed {
                            worker
                                .excluded_card_errors
                                .insert(node_id, original.clone());
                        }
                    }
                    Ok(MultiInputRestart {
                        generation: restarted,
                        blocked_by: Some(original),
                    })
                }
                Err(error) => {
                    self.release_failed_restart(session_id);
                    Err(error)
                }
            }
        })())
    }

    /// Prepare and start the session again with `excluded` left as silent
    /// stand-ins. Returns the generation the runtime started.
    #[cfg(windows)]
    fn prepare_and_start_restart(
        &mut self,
        session_id: &EntityId,
        excluded: &HashSet<EntityId>,
        fallback_generation: u64,
    ) -> Result<u64, ControlError> {
        self.dispatch_native_paths_prepare_excluding(
            Some(json!({ "sessionId": session_id.as_str() })),
            excluded,
        )?;
        let started = self.session_start(session_id)?;
        Ok(started
            .get("generation")
            .and_then(Value::as_u64)
            .unwrap_or(fallback_generation))
    }

    /// Release whatever a failed restart attempt left attached, all stopped.
    #[cfg(windows)]
    fn release_failed_restart(&mut self, session_id: &EntityId) {
        let worker_running = self
            .native_multi_input_worker
            .as_ref()
            .is_some_and(|worker| worker.is_running());
        if worker_running {
            let _ = self.stop_session_audio(session_id);
        }
        if self.native_output_fanout_session.as_ref() == Some(session_id)
            && self.native_output_fanout.is_some()
        {
            let _ = self.detach_native_output_fanout();
        }
        if self.native_multi_input_worker_session.as_ref() == Some(session_id)
            && self.native_multi_input_worker.is_some()
        {
            let _ = self.detach_native_multi_input_worker();
        }
        if self.native_endpoint_session_is_attached(session_id) {
            let _ = self.detach_native_endpoint_worker_for_session(session_id);
        }
        if self
            .cable_route_prepared
            .as_ref()
            .is_some_and(|(id, _)| id == session_id)
        {
            self.cable_route_prepared = None;
        }
    }

    /// Whether the route must keep playing as it is instead of restarting:
    /// a recording would be split or the owner forbade opening devices.
    #[cfg(windows)]
    pub(crate) fn multi_input_restart_held(&self, session_id: &EntityId) -> bool {
        self.session_is_recording(session_id) || self.active_device_restart_allowed == Some(false)
    }

    #[cfg(not(windows))]
    pub(crate) fn restart_or_keep_multi_input_route(
        &mut self,
        _session_id: &EntityId,
        _generation: u64,
    ) -> Option<Result<MultiInputRestart, ControlError>> {
        None
    }

    /// Connect the Stats.cc feed only while a playing session has a Duck
    /// following the Siege round.
    pub(crate) fn refresh_siege_round_feed(&mut self) {
        let wanted = self.runtimes.iter().any(|(session_id, runtime)| {
            runtime.state() == RuntimeState::Running
                && self
                    .store
                    .session(session_id)
                    .is_some_and(audiorouter_engine::session_follows_game_round)
        });
        self.siege_round_feed.set_wanted(wanted);
    }

    /// Expose Play/Stop for Test Signal and Audio File nodes that feed the
    /// multi-input Mixer, exactly as the single-route compiler does.
    #[cfg(windows)]
    pub(crate) fn register_multi_input_generators(&mut self, session_id: &EntityId) {
        let Some(session) = self.store.session(session_id).cloned() else {
            return;
        };
        let Some(worker) = self.native_multi_input_worker.as_ref() else {
            return;
        };
        let mut test_signals = Vec::new();
        let mut audio_files = Vec::new();
        let mut soundboards = Vec::new();
        for node in &session.nodes {
            if node.kind == NodeKind::TestSignal {
                if let Some(source) = worker.test_signal_source_for_node(&node.id) {
                    test_signals.push((node.id.clone(), source));
                }
            } else if node.kind == NodeKind::AudioFile {
                if let Some(source) = worker.audio_file_source_for_node(&node.id) {
                    audio_files.push((node.id.clone(), source));
                }
            } else if node.kind == NodeKind::Soundboard {
                if let Some(source) = worker.soundboard_for_node(&node.id) {
                    soundboards.push((node.id.clone(), source));
                }
            }
        }
        self.test_signal_sources
            .retain(|(owner, _), _| owner != session_id);
        self.audio_file_sources
            .retain(|(owner, _), _| owner != session_id);
        self.soundboard_sources
            .retain(|(owner, _), _| owner != session_id);
        for (node_id, source) in soundboards {
            self.soundboard_sources
                .insert((session_id.clone(), node_id), source);
        }
        for (node_id, source) in test_signals {
            self.test_signal_sources
                .insert((session_id.clone(), node_id), source);
        }
        for (node_id, source) in audio_files {
            self.audio_file_sources
                .insert((session_id.clone(), node_id), source);
        }
    }

    /// The generation a native preparation targets: the explicit
    /// `generation` parameter when present, otherwise the generation the
    /// session's next `session.start` will assign. A running session has no
    /// "next" generation for a new worker and must be stopped first.
    pub(crate) fn requested_or_next_generation(
        &self,
        params: &Value,
        session_id: &EntityId,
    ) -> Result<u64, ControlError> {
        match params.get("generation") {
            Some(value) => value.as_u64().filter(|value| *value > 0).ok_or_else(|| {
                ControlError::InvalidRequest("generation must be a positive integer".into())
            }),
            None => match self.runtimes.get(session_id) {
                Some(runtime) if runtime.state() == RuntimeState::Running => {
                    Err(ControlError::InvalidRequest(
                        "stop the session before preparing native audio for its next start".into(),
                    ))
                }
                Some(runtime) => Ok(runtime.generation().saturating_add(1)),
                None => Ok(1),
            },
        }
    }

    pub(crate) fn native_adapter_kind(&self) -> Option<&'static str> {
        if self
            .application_capture_runtime
            .as_ref()
            .is_some_and(|binding| self.native_endpoint_session_is_attached(&binding.session_id))
        {
            return Some("process-loopback");
        }
        if self.native_endpoint_worker.is_some() || self.native_endpoint_worker_secondary.is_some()
        {
            return Some("endpoint");
        }
        #[cfg(windows)]
        if self.native_duplex_worker.is_some() {
            return Some("duplex");
        }
        #[cfg(windows)]
        if self.native_render_source_worker.is_some() {
            return Some("render-source");
        }
        #[cfg(windows)]
        if self.native_multi_input_worker.is_some() {
            return Some("multi-input");
        }
        #[cfg(windows)]
        if self.cable_route_session().is_some() {
            return Some("cable-route");
        }
        None
    }

    pub(crate) fn audio_status(&self) -> (&'static str, &'static str) {
        Self::audio_status_for(self.native_adapter_state(), self.native_adapter_kind())
    }

    pub(crate) fn audio_status_for(
        state: &'static str,
        kind: Option<&'static str>,
    ) -> (&'static str, &'static str) {
        match state {
            "running" => (
                "available",
                match kind {
                    Some("process-loopback") => {
                        "verified application audio is connected to the selected render endpoint"
                    }
                    Some("duplex") => {
                        "native duplex audio is running; managed driver qualification remains open"
                    }
                    Some("render-source") => {
                        "native render-source audio is running; managed driver qualification remains open"
                    }
                    Some("multi-input") => {
                        "native multi-input audio is running"
                    }
                    Some("cable-route") => {
                        "cable-to-cable audio is running"
                    }
                    _ => "native endpoint audio is running",
                },
            ),
            "configured-stopped" => (
                "unavailable",
                match kind {
                    Some("process-loopback") => {
                        "application capture is prepared but stopped; the canvas shows application exit and reconnection status"
                    }
                    Some("duplex") => {
                        "native duplex worker is prepared but stopped; start a session explicitly"
                    }
                    Some("render-source") => {
                        "native render-source worker is prepared but stopped; start a session explicitly"
                    }
                    Some("multi-input") => {
                        "native multi-input worker is prepared but stopped; start a session explicitly"
                    }
                    Some("cable-route") => {
                        "the cable-to-cable route is prepared but stopped; start the session"
                    }
                    _ => "native endpoint worker is prepared but stopped; start a session explicitly",
                },
            ),
            _ => (
                "unavailable",
                match kind {
                    Some("duplex") => {
                        "native duplex audio is not prepared; configure exact endpoints and the managed virtual bridge before starting"
                    }
                    Some("render-source") => {
                        "native render-source audio is not prepared; configure exact endpoints and the managed virtual bridge before starting"
                    }
                    Some("multi-input") => {
                        "multi-input audio is not prepared; select exact sources and outputs in Devices, prepare them, then Start session"
                    }
                    _ => "audio is not prepared; in Devices, select exact capture and render endpoints, then Prepare native endpoints and Start session",
                },
            ),
        }
    }

    pub(crate) fn dispatch_events_subscribe(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.unwrap_or_else(|| json!({}));
        if let Some(requested_epoch) = params.get("backendEpoch").and_then(Value::as_u64) {
            if requested_epoch != self.events.backend_epoch() {
                return Ok(json!({
                    "backendEpoch": self.events.backend_epoch(),
                    "resyncRequired": true,
                    "reason": "backendEpochChanged",
                    "snapshot": { "sessions": self.sessions_list_page(None, 500)? },
                    "events": [],
                    "nextSequence": self.events.latest_sequence()
                }));
            }
        }
        let after_sequence = params
            .get("afterSequence")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(100);
        if !(1..=MAX_EVENT_SUBSCRIPTION_ITEMS as u64).contains(&limit) {
            return Err(ControlError::InvalidRequest(
                "limit must be between 1 and 500".into(),
            ));
        }
        let session_filter = params
            .get("sessionId")
            .map(|value| {
                serde_json::from_value::<EntityId>(value.clone())
                    .map_err(|_| ControlError::InvalidRequest("invalid sessionId".into()))
            })
            .transpose()?;
        let category_filter = params
            .get("categories")
            .map(|value| {
                let categories = value.as_array().ok_or_else(|| {
                    ControlError::InvalidRequest("categories must be an array".into())
                })?;
                if categories.is_empty() || categories.len() > 32 {
                    return Err(ControlError::InvalidRequest(
                        "categories must contain between 1 and 32 items".into(),
                    ));
                }
                categories
                    .iter()
                    .map(|category| {
                        let category = category.as_str().ok_or_else(|| {
                            ControlError::InvalidRequest("event categories must be strings".into())
                        })?;
                        if category.is_empty() || category.chars().count() > 128 {
                            return Err(ControlError::InvalidRequest(
                                "event category must contain 1 to 128 characters".into(),
                            ));
                        }
                        if !STATE_CATEGORIES.contains(&category) {
                            return Err(ControlError::InvalidRequest(
                                "event category is not discoverable".into(),
                            ));
                        }
                        Ok(category.to_owned())
                    })
                    .collect::<Result<Vec<_>, ControlError>>()
            })
            .transpose()?;
        let (events, next_sequence) = match self.events.since_page(after_sequence, limit as usize) {
            Ok(page) => page,
            Err(EventReplayError::InvalidLimit) => {
                return Err(ControlError::InvalidRequest(
                    "limit must be between 1 and 500".into(),
                ));
            }
            Err(EventReplayError::ResyncRequired) => {
                return Ok(json!({
                    "backendEpoch": self.events.backend_epoch(),
                    "resyncRequired": true,
                    "snapshot": { "sessions": self.sessions_list_page(None, 500)? },
                    "events": [],
                    "nextSequence": self.events.latest_sequence()
                }));
            }
        };
        let events = events
            .into_iter()
            .filter(|event| {
                let session_matches = session_filter
                    .as_ref()
                    .map(|id| event.session_id.is_none() || event.session_id.as_ref() == Some(id))
                    .unwrap_or(true);
                let category_matches = category_filter
                    .as_ref()
                    .map(|categories| {
                        categories
                            .iter()
                            .any(|category| category == &event.category)
                    })
                    .unwrap_or(true);
                session_matches && category_matches
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "backendEpoch": self.events.backend_epoch(),
            "events": events,
            "nextSequence": next_sequence,
        }))
    }
}

#[cfg(test)]
mod next_generation_tests {
    use super::*;

    fn session() -> Session {
        Session {
            id: EntityId::new("next-generation"),
            name: "next generation".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![],
            edges: vec![],
        }
    }

    #[test]
    fn native_preparation_defaults_to_the_next_start_generation() {
        let mut plane = ControlPlane::new("next-generation");
        let id = session().id;
        plane.insert_session(session()).unwrap();
        assert_eq!(
            plane.requested_or_next_generation(&json!({}), &id).unwrap(),
            1
        );
        assert_eq!(
            plane
                .requested_or_next_generation(&json!({ "generation": 5 }), &id)
                .unwrap(),
            5
        );
        assert!(plane
            .requested_or_next_generation(&json!({ "generation": 0 }), &id)
            .is_err());
        plane.session_start(&id).unwrap();
        // A running session has no next generation for a new worker.
        assert!(plane.requested_or_next_generation(&json!({}), &id).is_err());
        plane.session_stop(&id).unwrap();
        assert_eq!(
            plane.requested_or_next_generation(&json!({}), &id).unwrap(),
            2
        );
    }
}
#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;

#[cfg(all(test, windows))]
#[path = "live_silence_tests.rs"]
mod live_silence_tests;

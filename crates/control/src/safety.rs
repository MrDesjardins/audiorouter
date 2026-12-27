//! Safety and recovery: crash recovery, OS transitions, privacy mute, startup and quit.

use super::*;

/// A bounded, automatic restart of the exact saved multi-path route after
/// sleep or after one of its devices disappeared (RES-3, STATE-11, CAP-11).
/// Every attempt prepares the saved revision against its saved endpoint
/// IDs, so it never substitutes a device: a device that returns with a new
/// ID (a driver update) exhausts the attempts and reports
/// `runtime.recoveryFailed`. A user Start, Stop or Quit cancels it.
#[cfg(windows)]
pub(crate) struct SleepRouteRecovery {
    pub(crate) session_id: EntityId,
    revision: u64,
    next_attempt: Option<Instant>,
    attempts: u8,
    max_attempts: u8,
    /// Device loss leaves the runtime marked running with a stopped worker;
    /// stop its audio before the first restart.
    stop_first: bool,
}

/// Attempts, one a second, after resume.
#[cfg(windows)]
pub(crate) const SLEEP_RECOVERY_ATTEMPTS: u8 = 20;
/// Attempts, one a second, while a lost device may come back (two minutes).
#[cfg(windows)]
pub(crate) const DEVICE_RECOVERY_ATTEMPTS: u8 = 120;

#[cfg(windows)]
impl SleepRouteRecovery {
    /// Recovery after a bound endpoint of the running route changed.
    pub(crate) fn after_device_loss(session_id: EntityId, revision: u64, now: Instant) -> Self {
        Self {
            session_id,
            revision,
            next_attempt: Some(now),
            attempts: 0,
            max_attempts: DEVICE_RECOVERY_ATTEMPTS,
            stop_first: true,
        }
    }
}

impl ControlPlane {
    /// Share the list of playing, non-recording sessions with a supervisor
    /// that outlives this control plane (RES-2, STATE-10). The list is
    /// rewritten after every mutating request and recovery step; a panic
    /// leaves the last value in place for the supervisor to read.
    pub fn set_running_witness(
        &mut self,
        witness: std::sync::Arc<std::sync::Mutex<Vec<EntityId>>>,
    ) {
        self.running_witness = Some(witness);
        self.publish_running_witness();
    }

    pub(crate) fn publish_running_witness(&self) {
        let Some(witness) = &self.running_witness else {
            return;
        };
        let mut running = self
            .runtimes
            .iter()
            .filter(|(id, runtime)| {
                runtime.state() == RuntimeState::Running
                    && !self.session_is_recording(id)
                    && !self.session_has_failed_plugin(id)
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        running.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        if let Ok(mut slot) = witness.lock() {
            *slot = running;
        }
    }

    pub(crate) fn cancel_sleep_route_recovery(&mut self, id: &EntityId) {
        #[cfg(windows)]
        self.route_recoveries
            .retain(|pending| &pending.session_id != id);
        self.os_suspended_native_sessions
            .retain(|pending| pending != id);
        self.os_suspended_sessions.retain(|pending| pending != id);
    }

    /// Recover the exact saved routes, outside the Windows window procedure
    /// and audio callback, each by its session: a route on any worker kind
    /// (multi-path, endpoint, cable) restarts through the same prepare and
    /// start Play uses, so the worker rule applies again. Never resume a
    /// recording, a preview or a new graph.
    #[cfg(windows)]
    pub(crate) fn service_sleep_route_recovery(&mut self, now: Instant) {
        if self.route_recoveries.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.route_recoveries);
        let mut kept = Vec::new();
        for recovery in pending {
            kept.extend(self.service_one_route_recovery(recovery, now));
        }
        // A recovery armed while another was serviced keeps its place.
        kept.append(&mut self.route_recoveries);
        self.route_recoveries = kept;
    }

    /// One pass for one session's recovery; `Some` keeps it for a later pass.
    #[cfg(windows)]
    fn service_one_route_recovery(
        &mut self,
        mut recovery: SleepRouteRecovery,
        now: Instant,
    ) -> Option<SleepRouteRecovery> {
        let Some(next_attempt) = recovery.next_attempt else {
            return Some(recovery);
        };
        if now < next_attempt {
            return Some(recovery);
        }
        let id = recovery.session_id.clone();
        let id = &id;
        let cancelled_reason = if self
            .get_session(id)
            .map_or(true, |session| session.revision != recovery.revision)
        {
            Some("saved route changed or was removed")
        } else if self.session_is_recording(id) {
            Some("recorder armed or recording")
        } else if self.session_has_failed_plugin(id) {
            Some("plugin failed; deliberate recovery required")
        } else {
            None
        };
        if let Some(reason) = cancelled_reason {
            // Retire audio before bounded recorder finalization. A stale runtime
            // must never remain marked playing after its recovery is cancelled.
            let stopped = self.session_stop(id);
            self.last_audio_pump_error = Some(match stopped {
                Ok(_) => format!("recovery cancelled: {reason}"),
                Err(error) => format!(
                    "recovery cancelled: {reason}; stop: {}",
                    audio_pump_error_category(&error)
                ),
            });
            self.publish_running_witness();
            self.events.append(
                recovery.revision,
                None,
                "runtime.recoveryFailed",
                Some(recovery.session_id),
            );
            return None;
        }
        let running = self
            .runtimes
            .get(id)
            .is_some_and(|runtime| runtime.state() == RuntimeState::Running);
        if running && recovery.stop_first {
            // Silence the interrupted route before restarting it. Stopping
            // cancels a pending recovery, and this one is already taken out.
            recovery.stop_first = false;
            if self.stop_session_audio(id).is_err() {
                recovery.next_attempt = Some(Instant::now() + std::time::Duration::from_secs(1));
                return Some(recovery);
            }
        } else if running {
            // The user started the route meanwhile: it is theirs now.
            return None;
        }
        let result = (|| {
            if self.native_multi_input_worker_session.as_ref() == Some(id) {
                self.detach_native_multi_input_worker()?;
            }
            if self.native_output_fanout_session.as_ref() == Some(id) {
                self.detach_native_output_fanout()?;
            }
            // The prepare below replaces this session's own stopped endpoint
            // or cable worker, and chooses the worker by the one rule.
            self.dispatch_native_paths_prepare(Some(json!({ "sessionId": id })))?;
            self.session_start(id)?;
            Ok::<(), ControlError>(())
        })();
        // Started, or stopped above: either way the playing set changed.
        self.publish_running_witness();
        if let Err(error) = result {
            // A partially started worker must be stopped before the next attempt.
            if self
                .runtimes
                .get(id)
                .is_some_and(|runtime| runtime.state() == RuntimeState::Running)
            {
                let _ = self.session_stop(id);
            }
            recovery.attempts = recovery.attempts.saturating_add(1);
            self.last_audio_pump_error = Some(format!(
                "sleep recovery: {}",
                audio_pump_error_category(&error)
            ));
            if recovery.attempts < recovery.max_attempts {
                recovery.next_attempt = Some(Instant::now() + std::time::Duration::from_secs(1));
                return Some(recovery);
            }
            self.events.append(
                recovery.revision,
                None,
                "runtime.recoveryFailed",
                Some(recovery.session_id),
            );
        } else {
            self.events.append(
                recovery.revision,
                None,
                "runtime.recovered",
                Some(recovery.session_id),
            );
        }
        None
    }

    /// A preview that stopped because its device changed or the PC slept is
    /// not restarted (the saved route is older than what was playing). Say so
    /// in the event log and in the status, in plain words.
    pub(crate) fn announce_stopped_previews(&mut self, previews: &[EntityId]) {
        for id in previews {
            let revision = self.get_session(id).map_or(0, |session| session.revision);
            self.last_audio_pump_error = Some(
                "recovery cancelled: the route was an unsaved preview, so it was stopped and not restarted after its device changed; press Play to start it again"
                    .into(),
            );
            self.events
                .append(revision, None, "runtime.previewStopped", Some(id.clone()));
        }
    }

    pub(crate) fn recovery_status(&mut self) -> Result<(usize, bool), ControlError> {
        let now = unix_epoch_seconds() as u64;
        if let Some(storage) = &self.storage {
            let status = storage.recovery_status(now).map_err(storage_error)?;
            return Ok((status.recent_crashes, status.safe_mode));
        }
        let recent_crashes = self.recovery_tracker.crash_count(now);
        Ok((
            recent_crashes,
            self.recovery_tracker.mode() == RecoveryMode::SafeMode,
        ))
    }

    /// Record one backend/runtime crash and return the bounded recovery
    /// decision that a future process supervisor must apply. This boundary
    /// records policy state only: it never creates a process, starts a session,
    /// resumes a route, or opens an audio stream.
    pub fn record_runtime_crash(
        &mut self,
        timestamp_seconds: u64,
    ) -> Result<RecoveryDecision, ControlError> {
        let (mode, recent_crashes) = if let Some(storage) = &self.storage {
            storage
                .record_recovery_crash(timestamp_seconds)
                .map_err(storage_error)?;
            let status = storage
                .recovery_status(timestamp_seconds)
                .map_err(storage_error)?;
            (
                if status.safe_mode {
                    RecoveryMode::SafeMode
                } else {
                    RecoveryMode::RestoreEligible
                },
                status.recent_crashes,
            )
        } else {
            let mode = self.recovery_tracker.record_crash(timestamp_seconds);
            let recent_crashes = self.recovery_tracker.crash_count(timestamp_seconds);
            (mode, recent_crashes)
        };
        let mut session_ids = if mode == RecoveryMode::SafeMode || recent_crashes == 0 {
            Vec::new()
        } else {
            self.runtimes
                .iter()
                .filter(|(id, runtime)| {
                    runtime.state() == RuntimeState::Running
                        && !self.native_worker_attached_to(id)
                        && !self.session_is_recording(id)
                        && !self.session_has_failed_plugin(id)
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        session_ids.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        Ok(RecoveryDecision { mode, session_ids })
    }

    /// Apply one supervisor recovery decision to the portable runtime model.
    ///
    /// A crashed backend has no usable live runtime, so every currently
    /// running fake runtime is stopped before the policy result is applied.
    /// Only non-recording sessions returned by `record_runtime_crash` are
    /// restarted, and safe mode therefore leaves all sessions stopped. This
    /// method is deliberately limited to the fake runtime boundary: it does
    /// not create a process, open an audio stream, or claim native route
    /// recovery.
    pub fn recover_after_runtime_crash(
        &mut self,
        timestamp_seconds: u64,
    ) -> Result<RecoveryDecision, ControlError> {
        let decision = self.record_runtime_crash(timestamp_seconds)?;
        let crashed_session_ids = self
            .runtimes
            .iter()
            .filter(|(_, runtime)| runtime.state() == RuntimeState::Running)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for session_id in &crashed_session_ids {
            let revision = self.get_session(session_id)?.revision;
            self.events
                .append(revision, None, "runtime.crashed", Some(session_id.clone()));
        }
        for runtime in self.runtimes.values_mut() {
            if runtime.state() == RuntimeState::Running {
                runtime.stop();
            }
        }
        // Recovery is a fail-closed boundary for native ownership too. The
        // in-process supervisor path may retain worker objects while applying
        // the crash policy; stop and drop only workers owned by a crashed
        // session before any portable runtime is restarted. Dropping after a
        // stop attempt also releases the OS handles when a platform stop
        // reports an error, while the first error remains visible to the
        // supervisor.
        let mut native_recovery_error = None;
        for session_id in crashed_session_ids.clone() {
            if self.native_endpoint_session_is_attached(&session_id) {
                if let Some(worker) = self.native_endpoint_worker_for_session_mut(&session_id) {
                    if let Err(error) = worker.stop() {
                        native_recovery_error = Some(audio_control_error(error));
                    }
                }
                let _ = self.detach_native_endpoint_worker_for_session(&session_id);
            }
            if self.native_endpoint_session.as_ref() == Some(&session_id)
                && self.native_endpoint_worker.is_none()
            {
                self.native_endpoint_session = None;
                self.native_endpoint_taps = None;
            }
            if self.native_endpoint_session_secondary.as_ref() == Some(&session_id)
                && self.native_endpoint_worker_secondary.is_none()
            {
                self.native_endpoint_session_secondary = None;
                self.native_endpoint_taps_secondary = None;
            }
            #[cfg(windows)]
            if let Some(error) = self.stop_cable_route(&session_id) {
                native_recovery_error.get_or_insert(error);
            }
        }
        #[cfg(windows)]
        if self
            .native_output_fanout_session
            .as_ref()
            .is_some_and(|session_id| crashed_session_ids.contains(session_id))
        {
            if let Some(fanout) = self.native_output_fanout.as_mut() {
                if let Err(error) = fanout.stop() {
                    if native_recovery_error.is_none() {
                        native_recovery_error = Some(ControlError::InvalidRequest(format!(
                            "native output fan-out recovery stop failed: {error:?}"
                        )));
                    }
                }
            }
            self.native_output_fanout = None;
            self.native_output_fanout_session = None;
            self.native_output_fanout_generation = None;
        }
        #[cfg(windows)]
        if self
            .native_duplex_worker_session
            .as_ref()
            .is_some_and(|session_id| crashed_session_ids.contains(session_id))
        {
            if let Some(worker) = self.native_duplex_worker.as_mut() {
                if let Err(error) = worker.stop() {
                    if native_recovery_error.is_none() {
                        native_recovery_error = Some(ControlError::InvalidRequest(format!(
                            "native duplex recovery stop failed: {error:?}"
                        )));
                    }
                }
            }
            self.native_duplex_worker = None;
            self.native_duplex_worker_session = None;
            self.native_duplex_worker_generation = None;
        }
        #[cfg(windows)]
        if self
            .native_render_source_worker_session
            .as_ref()
            .is_some_and(|session_id| crashed_session_ids.contains(session_id))
        {
            if let Some(worker) = self.native_render_source_worker.as_mut() {
                if let Err(error) = worker.stop() {
                    if native_recovery_error.is_none() {
                        native_recovery_error = Some(ControlError::InvalidRequest(format!(
                            "native render-source recovery stop failed: {error:?}"
                        )));
                    }
                }
            }
            self.native_render_source_worker = None;
            self.native_render_source_worker_session = None;
            self.native_render_source_worker_generation = None;
            self.native_render_source_taps = None;
        }
        #[cfg(windows)]
        if self
            .native_multi_input_worker_session
            .as_ref()
            .is_some_and(|session_id| crashed_session_ids.contains(session_id))
        {
            if let Some(worker) = self.native_multi_input_worker.as_mut() {
                if let Err(error) = worker.stop() {
                    if native_recovery_error.is_none() {
                        native_recovery_error = Some(ControlError::InvalidRequest(format!(
                            "native multi-input recovery stop failed: {error:?}"
                        )));
                    }
                }
            }
            self.native_multi_input_worker = None;
            self.native_multi_input_worker_session = None;
            self.native_multi_input_worker_generation = None;
            self.native_multi_input_applied_generation = None;
            #[cfg(windows)]
            self.multi_input_application_sources.clear();
        }
        for session_id in &crashed_session_ids {
            self.deactivate_virtual_route_bridges(session_id);
        }
        if decision.mode == RecoveryMode::RestoreEligible {
            for session_id in &decision.session_ids {
                self.session_start(session_id)?;
            }
        }
        if let Some(error) = native_recovery_error {
            return Err(error);
        }
        Ok(decision)
    }

    /// Apply the side-effecting portion of an OS transition on the control
    /// thread. Sign-out and sleep stop sessions and release their ownership;
    /// resume only reports the previously running portable sessions that a
    /// platform adapter must re-enumerate and revalidate before calling
    /// `session_start`. On Windows the saved multi-path route is scheduled
    /// for bounded recovery; recording sessions are never resumed here.
    pub fn handle_os_transition(
        &mut self,
        transition: OsTransition,
    ) -> Result<Value, ControlError> {
        let mut running_sessions = self
            .runtimes
            .iter()
            .filter(|(_, runtime)| runtime.state() == RuntimeState::Running)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        running_sessions.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        let native_sessions = running_sessions
            .iter()
            .filter(|id| self.native_worker_attached_to(id))
            .cloned()
            .collect::<Vec<_>>();
        let recording_sessions = running_sessions
            .iter()
            .filter(|id| self.session_is_recording(id))
            .cloned()
            .collect::<Vec<_>>();

        let decision = plan_os_transition(
            transition,
            &running_sessions,
            &native_sessions,
            &recording_sessions,
        );
        match transition {
            OsTransition::Lock => Ok(json!({
                "transition": "lock",
                "action": "keepRunning",
                "endpointInventory": "notStarted",
                "nativeSessionIds": Vec::<EntityId>::new(),
                "sessionIds": decision.session_ids,
            })),
            OsTransition::SignOut | OsTransition::Sleep => {
                if !recording_sessions.is_empty() {
                    return Err(ControlError::InvalidRequest(
                        "OS transition requires explicit recorder finalization".into(),
                    ));
                }
                #[cfg(windows)]
                let sleep_recovery = if transition == OsTransition::Sleep {
                    // Every playing route that is not a recording, a failed
                    // plugin or an unsaved preview is restarted after resume,
                    // whichever worker plays it.
                    let mut recoveries = Vec::new();
                    for id in running_sessions.iter().filter(|id| {
                        self.native_worker_attached_to(id)
                            && !self.session_is_recording(id)
                            && !self.session_has_failed_plugin(id)
                            && !self.session_is_unsaved_preview(id)
                    }) {
                        recoveries.push(SleepRouteRecovery {
                            revision: self.get_session(id)?.revision,
                            session_id: id.clone(),
                            next_attempt: None,
                            attempts: 0,
                            max_attempts: SLEEP_RECOVERY_ATTEMPTS,
                            stop_first: false,
                        });
                    }
                    // A second suspend while waiting for the device must
                    // pause, rather than discard, the earlier recoveries.
                    for mut pending in std::mem::take(&mut self.route_recoveries) {
                        if !recoveries
                            .iter()
                            .any(|recovery| recovery.session_id == pending.session_id)
                        {
                            pending.next_attempt = None;
                            recoveries.push(pending);
                        }
                    }
                    recoveries
                } else {
                    Vec::new()
                };
                // A preview is not saved, so it is stopped and not brought back.
                let previews = running_sessions
                    .iter()
                    .filter(|id| self.session_is_unsaved_preview(id))
                    .cloned()
                    .collect::<Vec<_>>();
                let previous_sessions = self.os_suspended_sessions.clone();
                let previous_native = self.os_suspended_native_sessions.clone();
                let mut resumable = decision
                    .session_ids
                    .iter()
                    .filter(|id| !native_sessions.contains(id))
                    .cloned()
                    .collect::<Vec<_>>();
                let mut stop_error = None;
                for session_id in &decision.session_ids {
                    if let Err(error) = self.session_stop(session_id) {
                        if stop_error.is_none() {
                            stop_error = Some(error);
                        }
                    }
                }
                self.os_suspended_native_sessions = if transition == OsTransition::Sleep {
                    let mut retained = previous_native;
                    retained.extend(native_sessions);
                    retained.sort_by(|left, right| left.as_str().cmp(right.as_str()));
                    retained.dedup();
                    resumable.extend(previous_sessions);
                    resumable.sort_by(|left, right| left.as_str().cmp(right.as_str()));
                    resumable.dedup();
                    retained
                } else {
                    Vec::new()
                };
                #[cfg(windows)]
                {
                    self.route_recoveries = sleep_recovery;
                }
                self.announce_stopped_previews(&previews);
                self.os_suspended_sessions = resumable;
                if let Some(error) = stop_error {
                    return Err(error);
                }
                Ok(json!({
                    "transition": if transition == OsTransition::Sleep { "sleep" } else { "signOut" },
                    "action": "stopAndRelease",
                    "endpointInventory": "notStarted",
                    "nativeSessionIds": Vec::<EntityId>::new(),
                    "sessionIds": decision.session_ids,
                }))
            }
            OsTransition::Resume => {
                #[cfg(windows)]
                for recovery in &mut self.route_recoveries {
                    if recovery.next_attempt.is_none() {
                        recovery.next_attempt = Some(Instant::now());
                    }
                }
                let endpoint_inventory = if let Some(monitor) = self.endpoint_monitor.as_mut() {
                    let endpoint_changes =
                        monitor.refresh_changes().map_err(audio_control_error)?;
                    self.retain_endpoint_changes(&endpoint_changes);
                    "refreshed"
                } else {
                    "notStarted"
                };
                let session_ids = std::mem::take(&mut self.os_suspended_sessions);
                let native_session_ids = std::mem::take(&mut self.os_suspended_native_sessions);
                let eligible = |id: &EntityId| {
                    self.get_session(id).is_ok()
                        && !self.session_is_recording(id)
                        && !self.session_has_failed_plugin(id)
                };
                let excluded = session_ids
                    .iter()
                    .chain(&native_session_ids)
                    .any(|id| !eligible(id));
                let session_ids = session_ids
                    .into_iter()
                    .filter(&eligible)
                    .collect::<Vec<_>>();
                let native_session_ids = native_session_ids
                    .into_iter()
                    .filter(eligible)
                    .collect::<Vec<_>>();
                if excluded {
                    self.last_audio_pump_error = Some("resume offer excluded: route missing, recorder armed or recording, or plugin failed; deliberate recovery required".into());
                }
                let decision = plan_os_transition(transition, &session_ids, &[], &[]);
                Ok(json!({
                    "transition": "resume",
                    "action": if decision.session_ids.is_empty() && native_session_ids.is_empty() { "remainStopped" } else { "revalidateBeforeRestart" },
                    "endpointInventory": endpoint_inventory,
                    "nativeSessionIds": native_session_ids,
                    "sessionIds": decision.session_ids,
                }))
            }
        }
    }

    pub(crate) fn dispatch_system_quit(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let request_hash = Self::request_hash(&json!({"action": "quit"}));
        let scoped_key = self.scoped_idempotency_key("system.quit", idempotency_key);
        if let Some(previous) = self.lookup_idempotent_result(&scoped_key, &request_hash)? {
            return Ok(previous);
        }
        let deadline = self.recorder_shutdown_deadline();
        #[cfg(windows)]
        {
            self.route_recoveries.clear();
        }

        let session_ids = self
            .store
            .sessions(audiorouter_domain::MAX_SESSIONS_GLOBAL)
            .iter()
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        // Silence every route before any recorder can wait on disk. A failed
        // native stop must not skip the remaining sessions either.
        let mut audio_results = Vec::new();
        for session_id in &session_ids {
            self.capture_playing_plugin_states(session_id);
            audio_results.push((session_id.clone(), self.stop_session_audio(session_id)));
        }
        let mut finalized_recorders = Vec::new();
        let mut stopped_sessions = Vec::new();
        for (session_id, audio_result) in audio_results {
            let recorders = self.finalize_session_recorders(&session_id, deadline);
            finalized_recorders.extend(recorders.iter().cloned());
            let mut stopped = audio_result.unwrap_or_else(|error| {
                json!({
                    "sessionId": session_id, "state": "stopped", "runtime": "native",
                    "reason": control_error_message(&error)
                })
            });
            stopped["recorders"] = json!(recorders);
            stopped_sessions.push(stopped);
        }
        let result = json!({
            "state": "stopped",
            "sessions": stopped_sessions,
            "recorders": finalized_recorders,
        });
        self.journal_idempotent_result(&scoped_key, "system.quit", &request_hash, &result)?;
        Ok(result)
    }

    pub(crate) fn dispatch_os_transition(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.ok_or_else(|| {
            ControlError::InvalidRequest("transition and idempotencyKey are required".into())
        })?;
        let transition_name = params
            .get("transition")
            .and_then(Value::as_str)
            .ok_or_else(|| ControlError::InvalidRequest("transition is required".into()))?;
        let transition = match transition_name {
            "lock" => OsTransition::Lock,
            "signOut" => OsTransition::SignOut,
            "sleep" => OsTransition::Sleep,
            "resume" => OsTransition::Resume,
            _ => {
                return Err(ControlError::InvalidRequest(
                    "transition must be lock, signOut, sleep, or resume".into(),
                ))
            }
        };
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let operation = (
            self.scoped_idempotency_key("system.osTransition", idempotency_key),
            Self::request_hash(&json!({ "transition": transition_name })),
        );
        if let Some(previous) = self.lookup_idempotent_result(&operation.0, &operation.1)? {
            return Ok(previous);
        }
        let result = self.handle_os_transition(transition)?;
        self.journal_idempotent_result(&operation.0, "system.osTransition", &operation.1, &result)?;
        Ok(result)
    }

    pub(crate) fn dispatch_privacy_mute(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.ok_or_else(|| {
            ControlError::InvalidRequest("muted and idempotencyKey are required".into())
        })?;
        let muted = params
            .get("muted")
            .and_then(Value::as_bool)
            .ok_or_else(|| ControlError::InvalidRequest("muted is required".into()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let operation = (
            self.scoped_idempotency_key("safety.setPrivacyMute", idempotency_key),
            Self::request_hash(&json!({ "muted": muted })),
        );
        if let Some(previous) = self.replay_runtime_outcome(
            &operation.0,
            &operation.1,
            "safety.setPrivacyMute",
            &params,
        )? {
            return Ok(previous);
        }
        if let Some(storage) = &self.storage {
            storage.save_privacy_mute(muted).map_err(storage_error)?;
        }
        self.privacy_muted = muted;
        // Every worker keeps the user's mute apart from what the saved graph
        // silences; the status reports only the user's part.
        #[cfg(windows)]
        if let Some(worker) = self.native_multi_input_worker.as_ref() {
            worker.set_privacy_muted(muted);
        }
        self.apply_single_worker_mutes(false);
        self.events.append(
            0,
            None,
            if muted {
                "privacy.muteEnabled"
            } else {
                "privacy.muteDisabled"
            },
            None,
        );
        let result = json!({
            "muted": muted,
            "persistence": if self.storage.is_some() { "durable" } else { "memory" },
            "audioEffect": "process-local-when-realtime-backend-is-available"
        });
        self.journal_idempotent_result(
            &operation.0,
            "safety.setPrivacyMute",
            &operation.1,
            &result,
        )?;
        Ok(result)
    }

    pub(crate) fn dispatch_recovery_clear(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let operation = (
            self.scoped_idempotency_key("recovery.clearSafeMode", idempotency_key),
            Self::request_hash(&json!({ "action": "clear" })),
        );
        if let Some(previous) = self.lookup_idempotent_result(&operation.0, &operation.1)? {
            return Ok(previous);
        }
        let result = json!({
            "safeMode": false,
            "recentCrashes": 0,
            "persistence": if self.storage.is_some() { "durable" } else { "memory" }
        });
        if let Some(storage) = &self.storage {
            let encoded = serde_json::to_string(&result)
                .map_err(|error| ControlError::Json(error.to_string()))?;
            storage
                .clear_recovery_crashes_and_journal(
                    &operation.0,
                    "recovery.clearSafeMode",
                    &encoded,
                    &operation.1,
                )
                .map_err(storage_error)?;
            self.remember_operation_outcome(
                &operation.0,
                result.clone(),
                "recovery.clearSafeMode",
                Some(&operation.1),
            );
        } else {
            self.recovery_tracker.clear_after_stable_run();
            self.remember_operation_outcome(
                &operation.0,
                result.clone(),
                "recovery.clearSafeMode",
                Some(&operation.1),
            );
        }
        self.events
            .append(0, None, "recovery.safeModeCleared", None);
        Ok(result)
    }

    pub(crate) fn dispatch_startup_plan(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let enabled = params
            .as_ref()
            .and_then(|value| value.get("enabled"))
            .and_then(Value::as_bool)
            .ok_or_else(|| ControlError::InvalidRequest("enabled is required".into()))?;
        let now = Instant::now();
        self.startup_plans
            .retain(|_, (_, expires_at)| *expires_at > now);
        if self.startup_plans.len() >= MAX_PENDING_PLAN_RECORDS {
            return Err(ControlError::InvalidRequest(
                "too many pending startup plans".into(),
            ));
        }
        let timestamp_millis = unix_epoch_millis();
        let plan_id = allocate_timestamped_plan_id(
            "startup-plan",
            timestamp_millis,
            &mut self.next_startup_plan,
            |id| self.startup_plans.contains_key(id),
            "startup plan ID space is exhausted",
        )?;
        self.startup_plans.insert(
            plan_id.clone(),
            (enabled, Instant::now() + VIRTUAL_DEVICE_PLAN_TTL),
        );
        if let Some(storage) = &self.storage {
            let expires_at = unix_epoch_seconds() + VIRTUAL_DEVICE_PLAN_TTL.as_secs() as i64;
            if let Err(error) = storage.save_startup_plan(&plan_id, enabled, expires_at) {
                self.startup_plans.remove(&plan_id);
                return Err(storage_error(error));
            }
        }
        Ok(json!({
            "planId": plan_id,
            "enabled": enabled,
            "registration": "unavailable",
            "reason": "native sign-in registration is owned by the desktop shell",
            "requiredScopes": ["startupWrite"],
            "warnings": ["planning does not change Windows startup registration"]
        }))
    }

    pub(crate) fn dispatch_startup_apply(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("planId is required".into()))?;
        let plan_id = params
            .get("planId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("planId is required".into()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let plan_id_value = EntityId::new(plan_id);
        let scoped_key = self.scoped_idempotency_key("startup.apply", idempotency_key);
        // The plan is consumed after a journaled attempt, so check the
        // durable idempotency record before looking up the plan. This keeps a
        // retry safe across backend restart without allowing a new key to
        // replay the consumed authorization preview.
        let request_hash = Self::request_hash(&json!({ "planId": plan_id }));
        if let Some(previous) = self.lookup_idempotent_result(&scoped_key, &request_hash)? {
            self.remember_operation_outcome(
                &scoped_key,
                previous.clone(),
                "startup.apply",
                Some(&request_hash),
            );
            return Ok(previous);
        }
        let Some((enabled, expires_at)) = self.startup_plans.get(&plan_id_value).copied() else {
            return Err(ControlError::InvalidRequest(
                "startup plan was not found".into(),
            ));
        };
        if Instant::now() >= expires_at {
            self.startup_plans.remove(&plan_id_value);
            return Err(ControlError::InvalidRequest(
                "startup plan has expired".into(),
            ));
        }
        let result = json!({
            "planId": plan_id,
            "state": "unavailable",
            "registration": "unavailable",
            "reason": "native sign-in registration is owned by the desktop shell"
        });
        if let Some(storage) = self.storage.as_mut() {
            // Keep desired state, idempotency, and one-shot plan consumption
            // in one durable transaction. The in-memory fields are updated
            // only after the durable commit succeeds.
            storage
                .commit_startup_apply(
                    &plan_id_value,
                    enabled,
                    &scoped_key,
                    "startup.apply",
                    &result.to_string(),
                    &request_hash,
                )
                .map_err(storage_error)?;
        }
        self.startup_enabled = enabled;
        self.journal_idempotent_result(&scoped_key, "startup.apply", &request_hash, &result)?;
        // A plan is a short-lived authorization preview, not a durable
        // desired-state record. Consume it after the apply attempt has been
        // journaled, including the fail-closed unavailable result. This keeps
        // a stale plan from being replayed after a backend restart while the
        // idempotency journal still provides the documented retry result.
        self.startup_plans.remove(&plan_id_value);
        Ok(result)
    }
}

#[cfg(test)]
#[path = "safety_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "fault_interleaving_tests.rs"]
mod fault_interleaving_tests;

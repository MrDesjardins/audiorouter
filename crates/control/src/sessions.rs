//! Sessions: create, duplicate, delete, list, start, stop, import and export.

use super::*;

pub(crate) struct ExportApproval {
    pub(super) expires_at: Instant,
    replace: bool,
    existing: Option<(u64, std::time::SystemTime)>,
}

/// Validate before any filesystem access: UNC/device paths must not cause an
/// implicit network connection. Reject traversal and reparse ancestors too.
fn local_export_path(params: Option<&Value>) -> Result<std::path::PathBuf, ControlError> {
    let path = session_file_path(params)?;
    let text = path.to_string_lossy();
    if text.starts_with("\\\\")
        || text.starts_with("//")
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(ControlError::InvalidRequest(
            "Choose a local export file, without links or network paths.".into(),
        ));
    }
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(std::path::Component::Prefix(prefix)) = path.components().next() else {
            return Err(ControlError::InvalidRequest(
                "Choose a local drive for export.".into(),
            ));
        };
        let std::path::Prefix::Disk(letter) = prefix.kind() else {
            return Err(ControlError::InvalidRequest(
                "Choose a local drive for export.".into(),
            ));
        };
        let root = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        // SAFETY: the stack buffer is a NUL-terminated drive root and stays
        // live throughout this metadata-only call; no pointers are retained.
        let drive_type = unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) };
        if !matches!(drive_type, 2 | 3 | 6) {
            return Err(ControlError::InvalidRequest(
                "Export requires a local writable drive, not a mapped network share.".into(),
            ));
        }
    }
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                #[cfg(windows)]
                let redirected = {
                    use std::os::windows::fs::MetadataExt;
                    metadata.file_attributes() & 0x400 != 0
                };
                #[cfg(not(windows))]
                let redirected = metadata.file_type().is_symlink();
                if redirected {
                    return Err(ControlError::InvalidRequest(
                        "Export files cannot use links or redirected folders.".into(),
                    ));
                }
            }
            Err(error) if ancestor == path && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(ControlError::InvalidRequest(
                    "Cannot inspect the export destination.".into(),
                ))
            }
        }
    }
    let parent = path
        .parent()
        .ok_or_else(|| ControlError::InvalidRequest("Export folder is required.".into()))?;
    let canonical = parent
        .canonicalize()
        .map_err(|_| ControlError::InvalidRequest("Export folder is unavailable.".into()))?;
    Ok(canonical.join(
        path.file_name()
            .ok_or_else(|| ControlError::InvalidRequest("Export filename is required.".into()))?,
    ))
}

fn export_fingerprint(
    path: &std::path::Path,
) -> Result<Option<(u64, std::time::SystemTime)>, ControlError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(Some((
            metadata.len(),
            metadata.modified().map_err(|_| {
                ControlError::InvalidRequest("Cannot inspect the export file.".into())
            })?,
        ))),
        Ok(_) => Err(ControlError::InvalidRequest(
            "Only a regular session file can be replaced.".into(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ControlError::InvalidRequest(
            "Cannot inspect the export file.".into(),
        )),
    }
}

/// Node kinds that open a Windows audio endpoint or the virtual cable, so a
/// route holding one plays only after devices are prepared. Exhaustive on
/// purpose: a new `NodeKind` must be classified here (AGENTS.md).
pub(crate) fn node_kind_opens_audio_device(kind: NodeKind) -> bool {
    match kind {
        NodeKind::PhysicalInput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::PhysicalOutput
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink => true,
        NodeKind::TestSignal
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
        | NodeKind::AudioFile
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
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger
        | NodeKind::Soundboard
        | NodeKind::Instrument => false,
    }
}

pub(crate) fn session_runtime_label(native_attached: bool) -> &'static str {
    if native_attached {
        "native"
    } else {
        "fake"
    }
}

pub(crate) fn session_id_from_params(params: Option<Value>) -> Result<EntityId, ControlError> {
    let params =
        params.ok_or_else(|| ControlError::InvalidRequest("sessionId is required".into()))?;
    serde_json::from_value(
        params
            .get("sessionId")
            .cloned()
            .ok_or_else(|| ControlError::InvalidRequest("sessionId is required".into()))?,
    )
    .map_err(|_| ControlError::InvalidRequest("invalid sessionId".into()))
}

/// An absolute path to a `.audiorouter` session file.
pub(crate) fn session_file_path(
    params: Option<&Value>,
) -> Result<std::path::PathBuf, ControlError> {
    let path = params
        .and_then(|params| params.get("path"))
        .and_then(Value::as_str)
        .filter(|path| {
            !path.is_empty() && path.len() <= 1024 && !path.chars().any(char::is_control)
        })
        .map(std::path::PathBuf::from)
        .ok_or_else(|| ControlError::InvalidRequest("path is required".into()))?;
    let extension_ok = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("audiorouter"));
    if !path.is_absolute() || !extension_ok {
        return Err(ControlError::InvalidRequest(
            "path must be an absolute path to a .audiorouter file".into(),
        ));
    }
    Ok(path)
}

impl ControlPlane {
    pub fn insert_session(&mut self, session: Session) -> Result<(), ControlError> {
        if self
            .quarantined_sessions
            .iter()
            .any(|entry| entry.session_id == session.id.as_str())
        {
            return Err(ControlError::InvalidRequest("This ID belongs to an unavailable saved session. Export or delete its original data before reusing the ID.".into()));
        }
        let checkpoint = self.store.clone();
        self.store
            .insert_session(session.clone())
            .map_err(ControlError::from)?;
        if let Some(storage) = &self.storage {
            if let Err(error) = storage.save_session(&session) {
                self.store = checkpoint;
                return Err(storage_error(error));
            }
        }
        if self.active_session_id.is_none() {
            self.active_session_id = Some(session.id.clone());
        }
        self.events.append(
            session.revision,
            None,
            "session.created",
            Some(session.id.clone()),
        );
        Ok(())
    }

    /// Shell bootstrap must never upsert over a quarantined default graph.
    /// Keep its original row and give the empty fallback a distinct ID.
    pub fn ensure_default_session(
        &mut self,
        mut fallback: Session,
    ) -> Result<EntityId, ControlError> {
        if self.store.session(&fallback.id).is_some() {
            return Ok(fallback.id);
        }
        let original_id = fallback.id.clone();
        for suffix in 0..=audiorouter_domain::MAX_SESSIONS_GLOBAL {
            let candidate = if suffix == 0 {
                original_id.clone()
            } else {
                EntityId::new(format!("{}-recovery-{suffix}", original_id.as_str()))
            };
            if self.store.session(&candidate).is_some() {
                return Ok(candidate);
            }
            if !self
                .quarantined_sessions
                .iter()
                .any(|entry| entry.session_id == candidate.as_str())
            {
                fallback.id = candidate.clone();
                if !self.quarantined_sessions.is_empty()
                    && self
                        .storage
                        .as_ref()
                        .map(|storage| storage.count_sessions())
                        .transpose()
                        .map_err(storage_error)?
                        .is_some_and(|count| count >= audiorouter_domain::MAX_SESSIONS_GLOBAL)
                {
                    // A full inventory of preserved bad rows must not prevent
                    // the window from opening recovery. This empty workspace
                    // is temporary until the user frees a durable slot.
                    fallback.name = "Recovery workspace (not saved)".into();
                    self.store
                        .insert_session(fallback)
                        .map_err(ControlError::from)?;
                    if self.active_session_id.is_none() {
                        self.active_session_id = Some(candidate.clone());
                    }
                } else {
                    self.insert_session(fallback)?;
                }
                return Ok(candidate);
            }
        }
        Err(ControlError::InvalidRequest(
            "No unused session ID is available for recovery.".into(),
        ))
    }

    pub fn create_session(&mut self, session: Session) -> Result<Value, ControlError> {
        if session.revision != 0 {
            return Err(ControlError::InvalidRequest(
                "new sessions must start at revision 0".into(),
            ));
        }
        self.insert_session(session.clone())?;
        Ok(json!({ "session": session, "state": "stopped" }))
    }

    pub fn duplicate_session(
        &mut self,
        source_id: &EntityId,
        duplicate_id: EntityId,
        name: Option<String>,
    ) -> Result<Value, ControlError> {
        self.ensure_session_loaded(source_id)?;
        let source = self.get_session(source_id)?.clone();
        if self.store.session(&duplicate_id).is_some() {
            return Err(ControlError::InvalidRequest(
                "duplicate session ID already exists".into(),
            ));
        }
        let duplicate = Session {
            id: duplicate_id,
            name: name.unwrap_or_else(|| format!("{} (copy)", source.name)),
            revision: 0,
            ..source
        };
        let duplicate_id = duplicate.id.clone();
        let result = self.create_session(duplicate)?;
        // The copy keeps the plugins' latest settings. Shared captures are
        // never deleted while any node still restores them.
        if let Some(storage) = &self.storage {
            for (node_id, state_id) in storage
                .plugin_node_states(source_id.as_str())
                .map_err(storage_error)?
            {
                storage
                    .set_plugin_node_state(duplicate_id.as_str(), &node_id, &state_id)
                    .map_err(storage_error)?;
            }
        }
        Ok(result)
    }

    pub fn delete_session(&mut self, id: &EntityId) -> Result<Value, ControlError> {
        if self.store.session(id).is_none()
            && self
                .quarantined_sessions
                .iter()
                .any(|entry| entry.session_id == id.as_str())
        {
            let states = self.session_plugin_state_candidates(id)?;
            let deleted = self
                .storage
                .as_ref()
                .ok_or_else(|| ControlError::Storage("persistent storage is unavailable".into()))?
                .delete_session(id)
                .map_err(storage_error)?;
            self.quarantined_sessions
                .retain(|entry| entry.session_id != id.as_str());
            self.forget_revision_notes(id);
            self.cleanup_automatic_plugin_states(&states);
            self.events
                .append(0, None, "session.deleted", Some(id.clone()));
            return Ok(json!({"sessionId": id, "deleted": deleted}));
        }
        self.ensure_session_loaded(id)?;
        let session = self.get_session(id)?.clone();
        if self
            .runtimes
            .get(id)
            .map(|runtime| runtime.state() == RuntimeState::Running)
            .unwrap_or(false)
        {
            return Err(ControlError::InvalidRequest(
                "stop the session before deleting it".into(),
            ));
        }
        if self
            .native_endpoint_worker_for_session(id)
            .is_some_and(audiorouter_windows_audio::NativeAudioWorker::is_running)
        {
            return Err(ControlError::InvalidRequest(
                "stop the native endpoint worker before deleting the session".into(),
            ));
        }
        #[cfg(windows)]
        if self.native_duplex_worker_session.as_ref() == Some(id)
            && self
                .native_duplex_worker
                .as_ref()
                .is_some_and(|worker| worker.is_running())
        {
            return Err(ControlError::InvalidRequest(
                "stop the native duplex worker before deleting the session".into(),
            ));
        }
        #[cfg(windows)]
        if self.native_render_source_worker_session.as_ref() == Some(id)
            && self
                .native_render_source_worker
                .as_ref()
                .is_some_and(|worker| worker.is_running())
        {
            return Err(ControlError::InvalidRequest(
                "stop the native render-source worker before deleting the session".into(),
            ));
        }
        #[cfg(windows)]
        if self.native_output_fanout_session.as_ref() == Some(id)
            && self
                .native_output_fanout
                .as_ref()
                .is_some_and(|fanout| fanout.is_running())
        {
            return Err(ControlError::InvalidRequest(
                "stop the native output fan-out before deleting the session".into(),
            ));
        }
        let states = self.session_plugin_state_candidates(id)?;
        // SES-4: a one-click recording can run on a stopped session. Finalize
        // its file now, while the session still exists (stopping a recorder
        // reads the session), after every refusal above. A failed delete below
        // then leaves the session intact with its recording already saved.
        let deadline = self.recorder_shutdown_deadline();
        let recorder_outcomes = self.finalize_session_recorders(id, deadline);
        if recorder_outcomes
            .iter()
            .any(|outcome| outcome["recoverable"].as_bool() == Some(true))
        {
            // Finalization wrote a checkpoint that preserves the failed take;
            // deleting the session would erase that recovery evidence. Keep the
            // session until the user recovers or clears the take.
            return Err(ControlError::InvalidRequest(
                "a recording could not be saved and needs recovery; open Recording recovery before deleting this session"
                    .into(),
            ));
        }
        let checkpoint = self.store.clone();
        if let Some(storage) = &self.storage {
            if let Err(error) = storage.delete_session(id) {
                self.store = checkpoint;
                return Err(storage_error(error));
            }
        }
        self.store.remove_session(id).map_err(ControlError::from)?;
        self.audio_media_cache
            .retain(|(owner, _, _), _| owner != id);
        self.live_graph_stale.remove(id);
        // All refusals and the durable delete precede transient cleanup: a
        // failed delete must preserve saved notes and the comparison timeout.
        self.clear_comparison(id);
        self.forget_revision_notes(id);
        self.cleanup_automatic_plugin_states(&states);
        if self.active_session_id.as_ref() == Some(id) {
            // Never leave default node-targeted API/MCP calls aimed at a
            // deleted graph. Selecting a different session is deliberate.
            self.active_session_id = None;
            self.events
                .append(session.revision, None, "session.selectionChanged", None);
        }
        #[cfg(windows)]
        let _ = self.stop_cable_route(id);
        self.deactivate_virtual_route_bridges(id);
        // A stopped worker is part of the deleted session's transient
        // ownership, not durable session state. Retain it through the
        // persistence operation so a failed delete leaves the owner intact;
        // only a successful store mutation may clear the binding and taps.
        if self.native_endpoint_session_is_attached(id) {
            if let Some(worker_slot) = self.native_endpoint_worker_slot_for_session_mut(id) {
                worker_slot.take();
            }
            if self.native_endpoint_session.as_ref() == Some(id) {
                self.native_endpoint_session = None;
                self.native_endpoint_taps = None;
            } else {
                self.native_endpoint_session_secondary = None;
                self.native_endpoint_taps_secondary = None;
            }
        }
        #[cfg(windows)]
        if self.native_duplex_worker_session.as_ref() == Some(id) {
            self.native_duplex_worker.take();
            self.native_duplex_worker_session = None;
            self.native_duplex_worker_generation = None;
        }
        #[cfg(windows)]
        if self.native_render_source_worker_session.as_ref() == Some(id) {
            self.native_render_source_worker.take();
            self.native_render_source_worker_session = None;
            self.native_render_source_worker_generation = None;
            self.native_render_source_taps = None;
        }
        #[cfg(windows)]
        if self.native_output_fanout_session.as_ref() == Some(id) {
            self.native_output_fanout.take();
            self.native_output_fanout_session = None;
            self.native_output_fanout_generation = None;
        }
        #[cfg(windows)]
        if self.native_multi_input_worker_session.as_ref() == Some(id) {
            self.native_multi_input_worker.take();
            self.native_multi_input_worker_session = None;
            self.native_multi_input_worker_generation = None;
            self.native_multi_input_applied_generation = None;
            #[cfg(windows)]
            self.multi_input_application_sources.clear();
        }
        self.runtimes.remove(id);
        #[cfg(windows)]
        self.device_lost_sessions.retain(|lost| lost != id);
        self.forget_session_recorder_nodes(id, &session);
        self.events
            .append(session.revision, None, "session.deleted", Some(id.clone()));
        Ok(json!({ "sessionId": id, "deleted": true }))
    }

    pub fn get_session(&self, id: &EntityId) -> Result<&Session, ControlError> {
        // A real notFound code (REST answers 404), not a generic invalid
        // request whose only signal was its text.
        self.store.session(id).ok_or(ControlError::Store(
            audiorouter_domain::StoreError::SessionNotFound,
        ))
    }

    pub fn sessions_list(&self, limit: usize) -> Result<Value, ControlError> {
        self.sessions_list_page(None, limit)
            .map(|page| page["items"].clone())
    }

    pub fn sessions_list_page(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Value, ControlError> {
        if cursor.is_some_and(|cursor| {
            cursor.is_empty() || cursor.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES
        }) {
            return Err(ControlError::InvalidRequest(
                "invalid session cursor".into(),
            ));
        }
        if !(1..=MAX_SESSION_LIST_ITEMS).contains(&limit) {
            return Err(ControlError::InvalidRequest(
                "limit must be between 1 and 500".into(),
            ));
        }
        // The UI can hold a session in the live graph inventory while the
        // durable index is being repaired or has not yet been refreshed.
        // Merge both views so API inventory matches the sessions this backend
        // can actually open; live graph values win for duplicate IDs.
        let mut by_id = BTreeMap::<String, Session>::new();
        if let Some(storage) = &self.storage {
            for session in storage
                .session_inventory()
                .map_err(storage_error)?
                .sessions
                .into_iter()
                .filter(|session| cursor.is_none_or(|cursor| session.id.as_str() > cursor))
                .take(limit)
            {
                by_id.insert(session.id.as_str().to_owned(), session);
            }
        }
        for session in self.store.sessions_after(cursor, limit) {
            by_id.insert(session.id.as_str().to_owned(), session);
        }
        let sessions = by_id.into_values().take(limit).collect::<Vec<_>>();
        let next_cursor = (sessions.len() == limit)
            .then(|| {
                sessions
                    .last()
                    .map(|session| session.id.as_str().to_owned())
            })
            .flatten();
        Ok(json!({ "items": sessions, "nextCursor": next_cursor }))
    }

    pub fn session_start(&mut self, id: &EntityId) -> Result<Value, ControlError> {
        self.session_start_with_candidate(id, None)
    }

    pub fn session_preview_start(
        &mut self,
        id: &EntityId,
        candidate: &Session,
    ) -> Result<Value, ControlError> {
        self.session_start_with_candidate(id, Some(candidate))
    }

    pub(crate) fn session_start_with_candidate(
        &mut self,
        id: &EntityId,
        candidate: Option<&Session>,
    ) -> Result<Value, ControlError> {
        self.ensure_session_loaded(id)?;
        self.refuse_lost_device_route(id)?;
        self.cancel_sleep_route_recovery(id);
        let saved_session = self.get_session(id)?.clone();
        let saved_revision = saved_session.revision;
        let session = if let Some(candidate) = candidate {
            if candidate.id != *id || candidate.revision != saved_session.revision {
                return Err(ControlError::InvalidRequest(
                    "preview candidate must target the current saved session revision".into(),
                ));
            }
            if !self.native_endpoint_session_is_attached(id)
                || self.native_multi_input_worker_session.as_ref() == Some(id)
            {
                return Err(ControlError::InvalidRequest(
                "temporary draft preview requires a prepared single-endpoint audio route. Multiple capture-source mixes currently require saving the Mixer route and preparing the exact sources and outputs in Devices".into(),
                ));
            }
            self.validate_plugin_placeholders(candidate)?;
            candidate.clone()
        } else {
            saved_session
        };
        if candidate.is_some()
            && self
                .runtimes
                .get(id)
                .is_some_and(|runtime| runtime.state() == RuntimeState::Running)
        {
            return Err(ControlError::InvalidRequest(
                "stop the active session before previewing a changed route".into(),
            ));
        }
        let has_enabled_plugin = session
            .nodes
            .iter()
            .any(|node| node.enabled && audiorouter_engine::hosts_plugin_worker(node.kind));
        let native_endpoint_attached = self.native_endpoint_session_is_attached(id);
        let mut native_graph_attached = native_endpoint_attached;
        let mut native_attached = native_endpoint_attached;
        #[cfg(windows)]
        {
            let native_multi_input_attached = self.native_multi_input_worker_session.as_ref()
                == Some(id)
                && self.native_multi_input_worker.is_some();
            let native_duplex_attached = self.native_duplex_worker_session.as_ref() == Some(id)
                && self.native_duplex_worker.is_some();
            // The multi-input worker binds its plugin stages while it is
            // prepared (`prepare_native_path_worker`), so it can run them.
            native_graph_attached =
                native_graph_attached || native_duplex_attached || native_multi_input_attached;
            native_graph_attached = native_graph_attached
                || (self.native_render_source_worker_session.as_ref() == Some(id)
                    && self.native_render_source_worker.is_some());
            native_attached = native_attached
                || native_multi_input_attached
                || native_duplex_attached
                || (self.native_render_source_worker_session.as_ref() == Some(id)
                    && self.native_render_source_worker.is_some())
                || self.cable_route_prepared_for(id);
        }
        if has_enabled_plugin && !native_graph_attached {
            return Err(ControlError::InvalidRequest(
                "Audio route is not prepared. Before session.start or sessions.start, call nativePaths.prepare with this sessionId (HTTP: POST /api/v1/nativePaths/prepare), then retry Start with a new idempotencyKey. Preparation uses the saved node devices and requires DeviceAdministration permission; desktop Play performs preparation first.".into(),
            ));
        }
        if let Some(runtime) = self.runtimes.get(id) {
            if runtime.state() == RuntimeState::Running {
                return Ok(
                    json!({ "sessionId": id, "state": "running", "generation": runtime.generation(), "runtime": session_runtime_label(native_attached) }),
                );
            }
        }
        if self
            .runtimes
            .values()
            .filter(|runtime| runtime.state() == RuntimeState::Running)
            .count()
            >= audiorouter_domain::MAX_ACTIVE_SESSIONS
        {
            return Err(ControlError::InvalidRequest(
                "active session limit reached".into(),
            ));
        }
        let runtime = self.runtimes.entry(id.clone()).or_default();
        runtime.prepare(&session).map_err(|error| match error {
            RuntimeError::InvalidGraph(errors) => ControlError::InvalidRequest(format!(
                "invalid graph: {}",
                format_validation_errors(&errors)
            )),
            RuntimeError::NotPrepared => {
                ControlError::InvalidRequest("session was not prepared".into())
            }
        })?;
        let generation = runtime
            .start()
            .map_err(|_| ControlError::InvalidRequest("session was not prepared".into()))?;

        // Every fallible activation step must stay inside this boundary.
        // In particular, application maintenance must not bypass rollback.
        let activation = (|| -> Result<(), ControlError> {
            #[cfg(test)]
            if std::mem::take(&mut self.fail_next_session_activation) {
                return Err(ControlError::InvalidRequest(
                    "injected activation failure".into(),
                ));
            }

            // A session with an explicitly attached endpoint pair must cross the
            // native boundary as part of the same start operation.  Previously we
            // left the native worker stopped and reported the fake runtime as
            // running, which made the control plane appear healthy while no
            // samples could reach the endpoint.  Prepare and publish the graph
            // before starting the worker; any failure rolls back the runtime and
            // selected bridge generation so the session cannot be half-started.
            #[cfg(windows)]
            if self.native_multi_input_worker_session.as_ref() == Some(id)
                && self.native_multi_input_worker.is_some()
            {
                let branch_node_ids = self
                    .native_multi_input_worker
                    .as_ref()
                    .ok_or(ControlError::Internal("multi-input worker missing"))?
                    .output_node_ids()
                    .to_vec();
                let capture_bus_ids = session_virtual_capture_bus_ids(&session);
                self.prepare_virtual_route_bridges(id, generation, &capture_bus_ids)?;
                self.bind_native_multi_input_branches(id, generation, &branch_node_ids)?;
                self.start_native_multi_input_worker()?;
            }

            // A cable-to-cable route opens its two leases now; a failure leaves
            // nothing open and the session stopped.
            #[cfg(windows)]
            if self.cable_route_prepared_for(id) {
                self.start_cable_route(id, &session, generation)?;
            }

            if native_endpoint_attached {
                let sample_rate_hz = self
                    .native_endpoint_worker_for_session(id)
                    .ok_or(ControlError::Internal("attached endpoint worker missing"))?
                    .bridge()
                    .sample_rate_hz();
                let activated = if candidate.is_some() {
                    self.activate_native_graph_candidate(
                        id,
                        generation,
                        sample_rate_hz,
                        Some(&session),
                    )
                } else {
                    self.activate_native_graph(id, generation, sample_rate_hz)
                };
                activated?;
                #[cfg(windows)]
                let application_waiting = self
                    .application_capture_runtime
                    .as_ref()
                    .is_some_and(|binding| binding.session_id == *id)
                    && self.maintain_application_capture(id, true)?;
                #[cfg(not(windows))]
                let application_waiting = false;
                if !application_waiting {
                    self.native_endpoint_worker_for_session_mut(id)
                        .ok_or(ControlError::Internal("attached endpoint worker missing"))?
                        .start()
                        .map_err(audio_control_error)?;
                    #[cfg(windows)]
                    if self
                        .application_capture_runtime
                        .as_ref()
                        .is_some_and(|binding| binding.session_id == *id)
                    {
                        self.set_application_capture_state(
                        "connected",
                        "Connected to this application. Audio flow appears when the app produces sound.",
                    );
                    }
                }
                #[cfg(windows)]
                if self.native_output_fanout_session.as_ref() == Some(id)
                    && self.native_output_fanout.is_some()
                {
                    self.start_native_output_fanout()?;
                }
            }
            #[cfg(windows)]
            if !native_endpoint_attached
                && self.native_duplex_worker_session.as_ref() == Some(id)
                && self.native_duplex_worker.is_some()
            {
                self.start_native_duplex_worker()?;
            }
            #[cfg(windows)]
            if self.native_render_source_worker_session.as_ref() == Some(id)
                && self.native_render_source_worker.is_some()
            {
                let sample_rate_hz = self
                    .native_render_source_worker
                    .as_ref()
                    .ok_or(ControlError::Internal(
                        "native render-source worker missing",
                    ))?
                    .bridge()
                    .sample_rate_hz();
                self.activate_native_render_source_graph(id, generation, sample_rate_hz)?;
                self.start_native_render_source_worker()?;
            }
            // Every worker starts with its gates as the graph being played
            // says (the saved one, or the draft being previewed): edits made
            // between Prepare and Start, a refused save before a restart, and
            // a source turned back on while stopped all land here, and so
            // does a route opened above (the cable route has its worker now).
            // The workers are not pumped before this request returns.
            self.sync_silent_inputs_for(id, Some(&session));
            Ok(())
        })();
        if let Err(error) = activation {
            self.rollback_session_start(id);
            return Err(error);
        }
        if self.last_audio_pump_error.as_deref().is_some_and(|reason| {
            reason.starts_with("recovery cancelled:")
                || reason.starts_with("resume offer excluded:")
        }) {
            self.last_audio_pump_error = None;
        }
        if candidate.is_some() {
            self.preview_sessions.insert(id.clone(), saved_revision);
        } else {
            self.preview_sessions.remove(id);
        }
        self.events
            .append(session.revision, None, "runtime.started", Some(id.clone()));
        Ok(json!({
            "sessionId": id,
            "state": "running",
            "generation": generation,
            "runtime": session_runtime_label(native_attached),
            "preview": candidate.is_some(),
            "savedRevision": saved_revision
        }))
    }

    fn rollback_session_start(&mut self, id: &EntityId) {
        // Stop visits every worker even when one stop fails. Preserve the
        // activation error, rather than hiding it behind a cleanup failure.
        let _ = self.stop_session_audio(id);
        if let Some(taps) = self.native_endpoint_taps_for_session_mut(id) {
            *taps = None;
        }
        self.native_render_source_taps = None;
    }

    pub fn session_stop(&mut self, id: &EntityId) -> Result<Value, ControlError> {
        self.ensure_session_loaded(id)?;
        let deadline = self.recorder_shutdown_deadline();
        // Plugins lose their settings when their workers stop; keep them.
        self.capture_playing_plugin_states(id);
        // File work can fail or wait on storage. Retire every audio worker
        // first, then report each recorder independently of that boundary.
        let audio_result = self.stop_session_audio(id);
        // Decoded Audio File/FIR PCM belongs to what was playing. Release it
        // at Stop; a stopped route must not keep up to the full cache budget
        // of decoded audio in memory until another session needs the room.
        self.audio_media_cache
            .retain(|(owner, _, _), _| owner != id);
        let recorder_outcomes = self.finalize_session_recorders(id, deadline);
        let mut result = audio_result?;
        result["recorders"] = json!(recorder_outcomes);
        Ok(result)
    }

    pub(crate) fn recorder_shutdown_deadline(&self) -> Instant {
        let budget = Duration::from_secs(10);
        #[cfg(test)]
        let budget = self.recorder_shutdown_budget.unwrap_or(budget);
        Instant::now() + budget
    }

    pub(crate) fn finalize_session_recorders(
        &mut self,
        id: &EntityId,
        deadline: Instant,
    ) -> Vec<Value> {
        let recorder_node_ids = self
            .recorder_node_states
            .keys()
            .filter(|key| key.session == *id)
            .map(|key| key.node.clone())
            .collect::<Vec<_>>();
        let mut outcomes = Vec::new();
        for node_id in recorder_node_ids {
            let key = RecorderNodeKey::new(id, &node_id);
            if let Some(worker) = self.recorder_node_workers.get_mut(&key) {
                worker.set_shutdown_deadline(deadline);
            }
            match self.stop_node_recording(id, &node_id) {
                Ok(outcome) => {
                    let mut summary = json!({"sessionId": id, "nodeId": node_id,
                        "state": outcome["state"],
                        "fileFinalized": matches!(outcome["state"].as_str(), Some("completed" | "failed")),
                        "recoverable": false});
                    if let Some(reason) = outcome.get("reason") {
                        summary["reason"] = reason.clone();
                    }
                    outcomes.push(summary);
                }
                Err(error) => {
                    // Drop encoder ownership, not its recoverable file or
                    // failed checkpoint. Repeated Stop must remain usable.
                    self.recorder_node_workers.remove(&key);
                    self.recorder_node_take_ids.remove(&key);
                    self.sync_recorder_inlet(&key);
                    if let Some(state) = self.recorder_node_states.get_mut(&key) {
                        state.fail();
                        if let Some(storage) = &self.storage {
                            let _ = storage.save_node_recording_checkpoint(
                                id.as_str(),
                                node_id.as_str(),
                                &state.checkpoint(),
                            );
                        }
                    }
                    outcomes.push(json!({"sessionId": id, "nodeId": node_id,
                        "state": "failed", "fileFinalized": false, "recoverable": true,
                        "reason": control_error_message(&error)}));
                }
            }
        }
        let legacy_result = (|| -> Result<Vec<Value>, ControlError> {
            let mut recorder_outcomes = Vec::new();
            let active_frame = self
                .recorders
                .get(id)
                .filter(|recorder| {
                    matches!(
                        recorder.state(),
                        RecorderState::Recording
                            | RecorderState::Paused
                            | RecorderState::Stopping
                            | RecorderState::Failed
                    )
                })
                .map(|recorder| {
                    let checkpoint = recorder.checkpoint();
                    checkpoint
                        .stop_frame
                        .or(checkpoint.last_frame)
                        .ok_or_else(|| {
                            ControlError::InvalidRequest(
                                "active recorder has no committed frame boundary".into(),
                            )
                        })
                })
                .transpose()?;
            if let Some(frame) = active_frame {
                let mut recorder_candidate = self.recorders.get(id).cloned().ok_or_else(|| {
                    ControlError::InvalidRequest("active recorder disappeared".into())
                })?;
                let boundary_result = if recorder_candidate.state() == RecorderState::Stopping {
                    recorder_candidate.complete()
                } else {
                    recorder_candidate.stop(frame)
                };
                boundary_result.map_err(|error| {
                    ControlError::InvalidRequest(format!(
                        "recorder boundary finalization failed: {error:?}"
                    ))
                })?;
                let worker = self.recorder_workers.get_mut(id).ok_or_else(|| {
                    ControlError::InvalidRequest(
                        "finalize the active recorder before stopping the session".into(),
                    )
                })?;
                worker.set_shutdown_deadline(deadline);
                let outcome = worker.finalize(frame).map_err(|error| {
                    ControlError::InvalidRequest(format!("recorder finalization failed: {error}"))
                })?;
                if outcome.state != "completed" || !outcome.file_finalized || outcome.recoverable {
                    return Err(ControlError::InvalidRequest(
                        "recorder finalization did not produce a completed file".into(),
                    ));
                }
                let finalized_recordings = worker.finalized_recordings();
                self.recorders.insert(id.clone(), recorder_candidate);
                let checkpoint = self
                    .recorders
                    .get(id)
                    .ok_or(ControlError::Internal(
                        "inserted recorder candidate missing",
                    ))?
                    .checkpoint();
                if let Some(storage) = &self.storage {
                    storage
                        .save_recording_checkpoint(id.as_str(), &checkpoint)
                        .map_err(storage_error)?;
                    for recording in &finalized_recordings {
                        storage.save_recording(recording).map_err(storage_error)?;
                    }
                }
                self.events.append(
                    self.get_session(id)?.revision,
                    None,
                    "recorder.changed",
                    Some(id.clone()),
                );
                self.recorder_workers.remove(id);
                recorder_outcomes.push(json!({
                    "sessionId": id,
                    "state": "completed",
                    "fileFinalized": true,
                    "recoverable": false
                }));
            }
            Ok(recorder_outcomes)
        })();
        match legacy_result {
            Ok(legacy) => outcomes.extend(legacy),
            Err(error) => {
                self.recorder_workers.remove(id);
                if let Some(recorder) = self.recorders.get_mut(id) {
                    recorder.fail();
                    if let Some(storage) = &self.storage {
                        let _ =
                            storage.save_recording_checkpoint(id.as_str(), &recorder.checkpoint());
                    }
                }
                outcomes.push(json!({"sessionId": id, "state": "failed",
                    "fileFinalized": false, "recoverable": true, "reason": control_error_message(&error)}));
            }
        }
        outcomes
    }

    /// Stop all audio even when one native stop reports an error. Kept
    /// separate so Quit can silence every session before any file work.
    pub(crate) fn stop_session_audio(&mut self, id: &EntityId) -> Result<Value, ControlError> {
        self.ensure_session_loaded(id)?;
        self.clear_comparison(id);
        #[cfg(windows)]
        self.device_lost_sessions.retain(|lost| lost != id);
        // Nothing is playing now, so the saved session cannot be stale and a
        // publication warning no longer describes a route the user can hear.
        self.live_graph_stale.remove(id);
        self.live_publication_warnings.remove(id);
        self.preview_sessions.remove(id);
        self.cancel_sleep_route_recovery(id);
        let native_attached = self.native_endpoint_session_is_attached(id) || {
            #[cfg(windows)]
            {
                (self.native_multi_input_worker_session.as_ref() == Some(id)
                    && self.native_multi_input_worker.is_some())
                    || self.cable_route_session() == Some(id)
            }
            #[cfg(not(windows))]
            {
                false
            }
        };
        let native_stop_error = if self.native_endpoint_session_is_attached(id) {
            self.native_endpoint_worker_for_session_mut(id)
                .map(audiorouter_windows_audio::NativeAudioWorker::stop)
                .transpose()
                .err()
        } else {
            None
        };
        #[cfg(windows)]
        let native_output_stop_error = if self.native_output_fanout_session.as_ref() == Some(id) {
            self.native_output_fanout
                .as_mut()
                .map(audiorouter_windows_audio::WasapiOutputFanout::stop)
                .transpose()
                .err()
        } else {
            None
        };
        #[cfg(windows)]
        let native_duplex_stop_error = if self.native_duplex_worker_session.as_ref() == Some(id) {
            self.native_duplex_worker
                .as_mut()
                .map(audiorouter_windows_audio::NativeBridgeDuplexWorker::stop)
                .transpose()
                .err()
        } else {
            None
        };
        #[cfg(windows)]
        let cable_route_stop_error = self.stop_cable_route(id);
        self.deactivate_virtual_route_bridges(id);
        let revision = self.get_session(id)?.revision;
        if let Some(runtime) = self.runtimes.get_mut(id) {
            runtime.stop();
        }
        #[cfg(windows)]
        if self
            .application_capture_runtime
            .as_ref()
            .is_some_and(|binding| &binding.session_id == id)
        {
            self.set_application_capture_state(
                "configured-stopped",
                "Prepared for this application. Start the route to capture audio.",
            );
        }
        #[cfg(windows)]
        {
            self.native_render_source_taps = None;
        }
        #[cfg(windows)]
        let native_render_source_stop_error =
            if self.native_render_source_worker_session.as_ref() == Some(id) {
                self.native_render_source_worker
                    .as_mut()
                    .map(audiorouter_windows_audio::NativeBridgeInputWorker::stop)
                    .transpose()
                    .err()
            } else {
                None
            };
        #[cfg(windows)]
        let native_multi_input_stop_error =
            if self.native_multi_input_worker_session.as_ref() == Some(id) {
                self.native_multi_input_worker
                    .as_mut()
                    .map(|worker| worker.stop())
                    .transpose()
                    .err()
            } else {
                None
            };
        self.events
            .append(revision, None, "runtime.stopped", Some(id.clone()));
        if let Some(error) = native_stop_error {
            return Err(audio_control_error(error));
        }
        #[cfg(windows)]
        if let Some(error) = native_output_stop_error {
            return Err(ControlError::InvalidRequest(format!(
                "native output fan-out stop failed: {error:?}"
            )));
        }
        #[cfg(windows)]
        if let Some(error) = native_duplex_stop_error {
            return Err(ControlError::InvalidRequest(format!(
                "native duplex worker stop failed: {error:?}"
            )));
        }
        #[cfg(windows)]
        if let Some(error) = native_render_source_stop_error {
            return Err(ControlError::InvalidRequest(format!(
                "native render-source worker stop failed: {error:?}"
            )));
        }
        #[cfg(windows)]
        if let Some(error) = native_multi_input_stop_error {
            return Err(ControlError::InvalidRequest(format!(
                "native multi-input worker stop failed: {error:?}"
            )));
        }
        #[cfg(windows)]
        if let Some(error) = cable_route_stop_error {
            return Err(error);
        }
        Ok(json!({
            "sessionId": id,
            "state": "stopped",
            "runtime": if native_attached { "native" } else { "fake" },
            "recorders": []
        }))
    }

    pub(crate) fn ensure_session_loaded(&mut self, id: &EntityId) -> Result<(), ControlError> {
        if self.store.session(id).is_some() {
            return Ok(());
        }
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        if let Some(session) = storage.load_session(id).map_err(storage_error)? {
            self.store
                .insert_session(session)
                .map_err(ControlError::from)?;
        }
        Ok(())
    }

    pub(crate) fn dispatch_session_start(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = self.with_open_session(params)?;
        let id = session_id_from_params(Some(params.clone()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let candidate = params
            .get("candidate")
            .cloned()
            .map(serde_json::from_value::<Session>)
            .transpose()
            .map_err(|error| {
                ControlError::InvalidRequest(format!("invalid preview candidate: {error}"))
            })?;
        let operation = (
            self.scoped_idempotency_key("sessions.start", idempotency_key),
            Self::request_hash(
                &json!({ "sessionId": id, "action": "start", "candidate": candidate }),
            ),
        );
        if let Some(previous) =
            self.replay_runtime_outcome(&operation.0, &operation.1, "sessions.start", &params)?
        {
            return Ok(previous);
        }
        if candidate.is_none() {
            self.refuse_unprepared_device_route(&id)?;
        }
        let mut result = if let Some(candidate) = candidate.as_ref() {
            self.session_preview_start(&id, candidate)?
        } else {
            self.session_start(&id)?
        };
        if candidate.is_none() {
            self.start_auto_recordings(&id, &mut result)?;
        }
        self.journal_idempotent_result(&operation.0, "sessions.start", &operation.1, &result)?;
        Ok(result)
    }

    /// Whether a native worker (endpoint, multi-input, duplex, render source
    /// or cable route) is attached to this session, so Start would move audio.
    pub(crate) fn session_has_native_attachment(&self, id: &EntityId) -> bool {
        let attached = self.native_endpoint_session_is_attached(id);
        #[cfg(windows)]
        let attached = attached
            || (self.native_multi_input_worker_session.as_ref() == Some(id)
                && self.native_multi_input_worker.is_some())
            || (self.native_duplex_worker_session.as_ref() == Some(id)
                && self.native_duplex_worker.is_some())
            || (self.native_render_source_worker_session.as_ref() == Some(id)
                && self.native_render_source_worker.is_some())
            || (self.native_output_fanout_session.as_ref() == Some(id)
                && self.native_output_fanout.is_some())
            || self.cable_route_prepared_for(id);
        attached
    }

    /// Whether the audio playing for `id` is an unsaved edit that no saved
    /// revision holds: a preview started with a candidate, not yet saved.
    pub(crate) fn session_is_unsaved_preview(&self, id: &EntityId) -> bool {
        self.preview_sessions
            .get(id)
            .is_some_and(|revision| self.get_session(id).is_ok_and(|s| s.revision == *revision))
    }

    /// All Play/Start entry points share the interrupted-runtime refusal.
    pub(crate) fn refuse_lost_device_route(&self, id: &EntityId) -> Result<(), ControlError> {
        #[cfg(windows)]
        if self.device_lost_sessions.contains(id) {
            let node_id = self
                .get_session(id)?
                .nodes
                .iter()
                .find(|node| node.enabled && node_kind_opens_audio_device(node.kind))
                .map_or_else(
                    || id.as_str().to_owned(),
                    |node| node.id.as_str().to_owned(),
                );
            return Err(ControlError::NodeNotReady {
                node_id,
                message: "An audio device was lost. Stop this route before pressing Play again; automatic recovery of the exact saved devices remains pending when eligible.".into(),
            });
        }
        #[cfg(not(windows))]
        let _ = id;
        Ok(())
    }

    /// API Start must not report running without a prepared device worker.
    /// The one-shot CLI's documented simulated lifecycle stays allowed.
    fn refuse_unprepared_device_route(&self, id: &EntityId) -> Result<(), ControlError> {
        self.refuse_lost_device_route(id)?;
        if self.build == "cli" {
            return Ok(());
        }
        let session = self.get_session(id)?;
        // A plugin route has its own, more specific refusal in session_start.
        if session
            .nodes
            .iter()
            .any(|node| node.enabled && audiorouter_engine::hosts_plugin_worker(node.kind))
        {
            return Ok(());
        }
        let Some(device_node) = session
            .nodes
            .iter()
            .find(|node| node.enabled && node_kind_opens_audio_device(node.kind))
        else {
            return Ok(());
        };
        if self.session_has_native_attachment(id) {
            return Ok(());
        }
        Err(ControlError::NodeNotReady {
            node_id: device_node.id.as_str().to_owned(),
            message: format!(
                "The route is not prepared, so nothing would play: {:?} uses an audio device that is not open yet. Start it with Play (the play tool or sessions.play), or press Play in AudioRouter.",
                device_node.name
            ),
        })
    }

    /// Task-method rule for session-targeted reads and Play/Stop: an omitted
    /// (or null) `sessionId` means the open session. Resolved here in the
    /// backend so REST, MCP and the CLI behave alike; the resolved ID is
    /// written into the parameters, so idempotency hashes and later reads
    /// see one exact session.
    pub(crate) fn with_open_session(&self, params: Option<Value>) -> Result<Value, ControlError> {
        let mut params = params.unwrap_or_else(|| json!({}));
        if !params.is_object() {
            return Err(ControlError::InvalidRequest(
                "parameters must be an object".into(),
            ));
        }
        // Same rule and wording as `simple_session_id`: missing, null or
        // empty means the open session.
        if params
            .get("sessionId")
            .is_none_or(|id| id.is_null() || id.as_str() == Some(""))
        {
            let open = self.active_session_id.clone().ok_or_else(|| {
                ControlError::InvalidRequest("sessionId is required: no session is active".into())
            })?;
            params["sessionId"] = json!(open);
        }
        Ok(params)
    }

    pub(crate) fn dispatch_session_get(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let id = session_id_from_params(Some(self.with_open_session(params)?))?;
        self.ensure_session_loaded(&id)?;
        serde_json::to_value(self.get_session(&id)?)
            .map_err(|error| ControlError::Json(error.to_string()))
    }

    pub(crate) fn dispatch_session_export(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let raw = params
            .as_ref()
            .and_then(|params| params.get("raw"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let id = session_id_from_params(Some(self.with_open_session(params)?))?;
        if raw {
            let document = self
                .storage
                .as_ref()
                .ok_or_else(|| {
                    ControlError::InvalidRequest("raw export requires persistent storage".into())
                })?
                .export_raw_session(&id)
                .map_err(storage_error)?
                .ok_or(ControlError::Store(
                    audiorouter_domain::StoreError::SessionNotFound,
                ))?;
            return Ok(json!({"sessionId": id, "document": document}));
        }
        self.ensure_session_loaded(&id)?;
        serde_json::to_value(self.get_session(&id)?)
            .map_err(|error| ControlError::Json(error.to_string()))
    }

    pub(crate) fn dispatch_session_export_approval(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let path = local_export_path(params.as_ref())?;
        let replace = params
            .as_ref()
            .and_then(|params| params.get("replace"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let existing = export_fingerprint(&path)?;
        if existing.is_some() && !replace {
            return Err(ControlError::InvalidRequest(
                "Confirm replacement in the Save dialog.".into(),
            ));
        }
        let now = Instant::now();
        self.session_export_approvals
            .retain(|_, approval| approval.expires_at > now);
        if self.session_export_approvals.len() >= 16 {
            self.session_export_approvals.clear();
        }
        self.session_export_approvals.insert(
            path,
            ExportApproval {
                expires_at: now + Duration::from_secs(300),
                replace,
                existing,
            },
        );
        Ok(json!({ "approved": true, "expiresInMs": 300000 }))
    }

    /// Write the saved session, with the imported audio and plugin states it
    /// references, to one explicitly approved `.audiorouter` file.
    pub(crate) fn dispatch_session_export_file(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let id = session_id_from_params(params.clone())?;
        let path = local_export_path(params.as_ref())?;
        self.ensure_session_loaded(&id)?;
        let revision = self.get_session(&id)?.revision;
        let replace = params
            .as_ref()
            .and_then(|params| params.get("replace"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let approval = self.session_export_approvals.remove(&path).ok_or_else(|| {
            ControlError::InvalidRequest(
                "Choose this export destination in the Save dialog first.".into(),
            )
        })?;
        if approval.expires_at <= Instant::now()
            || (replace && !approval.replace)
            || export_fingerprint(&path)? != approval.existing
        {
            return Err(ControlError::InvalidRequest(
                "Export approval expired or the destination changed; choose it again.".into(),
            ));
        }
        let existing = std::fs::symlink_metadata(&path).ok();
        if let Some(metadata) = &existing {
            if !replace {
                return Err(ControlError::InvalidRequest(
                    "a file with that name already exists; choose another name".into(),
                ));
            }
            if !metadata.is_file() {
                return Err(ControlError::InvalidRequest(
                    "only an existing regular .audiorouter file can be replaced".into(),
                ));
            }
        }
        // Blob reads, plugin files, hashing and ZIP writing all run while
        // running routes keep being serviced.
        let prepared = self.with_storage_worker(|storage| {
            storage.prepare_bundle_export(&id).map_err(storage_error)
        })?;
        let replacing = existing.is_some();
        let bytes = self.while_servicing_audio(|| -> Result<u64, ControlError> {
            if replacing {
                // Write beside the file first so a failed export keeps the old one.
                let staged = path.with_extension(format!(
                    "audiorouter.{}.{}.tmp",
                    std::process::id(),
                    audiorouter_protocol::diagnostics::new_correlation_id()
                ));
                prepared.write(&staged).map_err(storage_error)?;
                // Recheck after the potentially slow ZIP preparation. An
                // unrelated backup created/changed meanwhile is not consented.
                if !matches!(export_fingerprint(&path), Ok(current) if current == approval.existing)
                {
                    let _ = std::fs::remove_file(&staged);
                    return Err(ControlError::InvalidRequest(
                        "Export destination changed; choose it again.".into(),
                    ));
                }
                std::fs::rename(&staged, &path).map_err(|error| {
                    let _ = std::fs::remove_file(&staged);
                    ControlError::InvalidRequest(format!(
                        "unable to replace the session file: {error}"
                    ))
                })?;
            } else {
                prepared.write(&path).map_err(storage_error)?;
            }
            Ok(std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0))
        })?;
        Ok(
            json!({ "sessionId": id, "path": display_path(&path), "revision": revision, "bytes": bytes }),
        )
    }

    /// Read a `.audiorouter` file into a new stopped session. A session ID
    /// already used here gets a fresh ID and an "(imported)" name, so an
    /// import never replaces an existing session.
    pub(crate) fn dispatch_session_import_file(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let path = session_file_path(params.as_ref())?;
        if !path.is_file() {
            return Err(ControlError::InvalidRequest(
                "the session file does not exist".into(),
            ));
        }
        if self.storage.is_none() {
            return Err(ControlError::InvalidRequest(
                "session storage is unavailable".into(),
            ));
        }
        let staging = std::env::temp_dir().join("audiorouter-session-import");
        // Unpacking, hash checks, asset reads and database restoration run
        // while running routes keep being serviced.
        let staged = self
            .while_servicing_audio(|| Storage::stage_session_bundle(&path, &staging))
            .map_err(storage_error)?;
        let (mut session, report) = self.with_storage_worker(|storage| {
            storage
                .restore_session_bundle(staged)
                .map_err(storage_error)
        })?;
        let mut renamed = false;
        let taken = |plane: &mut Self, id: &EntityId| {
            let _ = plane.ensure_session_loaded(id);
            plane.store.session(id).is_some()
        };
        if taken(self, &session.id) {
            renamed = true;
            let base: String = session.id.as_str().chars().take(40).collect();
            let mut suffix = 1u32;
            let fresh = loop {
                let candidate = EntityId::new(format!("{base}-imported-{suffix}"));
                if !taken(self, &candidate) {
                    break candidate;
                }
                suffix += 1;
                if suffix > 999 {
                    return Err(ControlError::InvalidRequest(
                        "too many imported copies of this session".into(),
                    ));
                }
            };
            session.id = fresh;
            session.name = format!("{} (imported)", session.name);
        }
        session.revision = 0;
        let mut result = self.create_session(session)?;
        result["renamed"] = json!(renamed);
        result["mediaRestored"] = json!(report.media_restored);
        result["pluginStatesRestored"] = json!(report.plugin_states_restored);
        result["missingAssets"] = json!(report.missing_assets);
        Ok(result)
    }

    pub(crate) fn dispatch_session_import_plan(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("session is required".into()))?;
        let session: Session = serde_json::from_value(
            params
                .get("session")
                .cloned()
                .ok_or_else(|| ControlError::InvalidRequest("session is required".into()))?,
        )
        .map_err(|error| ControlError::InvalidRequest(error.to_string()))?;
        validate_session(&session).map_err(|errors| {
            ControlError::InvalidRequest(format!(
                "invalid session import: {}",
                format_validation_errors(&errors)
            ))
        })?;
        self.validate_plugin_placeholders(&session)?;
        if self.store.session(&session.id).is_some() {
            return Err(ControlError::InvalidRequest(
                "session already exists".into(),
            ));
        }
        let now = Instant::now();
        self.session_import_plans
            .retain(|_, (_, expires_at)| *expires_at > now);
        if self.session_import_plans.len() >= MAX_PENDING_PLAN_RECORDS {
            return Err(ControlError::InvalidRequest(
                "too many pending session import plans".into(),
            ));
        }
        let plan_id = allocate_counter_plan_id(
            "session-import",
            &mut self.next_session_import_plan,
            |id| self.session_import_plans.contains_key(id),
            "session import plan ID space is exhausted",
        )?;
        self.session_import_plans.insert(
            plan_id.clone(),
            (session.clone(), Instant::now() + VIRTUAL_DEVICE_PLAN_TTL),
        );
        Ok(json!({ "planId": plan_id, "expiresInMs": 300000, "session": session }))
    }

    pub(crate) fn dispatch_session_import_commit(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.ok_or_else(|| {
            ControlError::InvalidRequest("planId and idempotencyKey are required".into())
        })?;
        let plan_id = params
            .get("planId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("planId is required".into()))?;
        let key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let plan_entity_id = EntityId::new(plan_id);
        let scoped_key = self.scoped_idempotency_key("sessions.importCommit", key);
        let hash = Self::request_hash(&json!({ "planId": plan_id }));
        if let Some(result) = self.lookup_idempotent_result(&scoped_key, &hash)? {
            return Ok(result);
        }
        let Some((session, expires_at)) = self.session_import_plans.get(&plan_entity_id).cloned()
        else {
            return Err(ControlError::InvalidRequest("import plan not found".into()));
        };
        if expires_at <= Instant::now() {
            self.session_import_plans.remove(&plan_entity_id);
            return Err(ControlError::InvalidRequest("import plan expired".into()));
        }
        if self.store.session(&session.id).is_some() {
            return Err(ControlError::InvalidRequest(
                "session already exists".into(),
            ));
        }
        self.insert_session(session.clone())?;
        self.session_import_plans.remove(&plan_entity_id);
        let result = json!({ "session": session, "state": "stopped", "imported": true });
        self.journal_idempotent_result(&scoped_key, "sessions.importCommit", &hash, &result)?;
        Ok(result)
    }

    pub(crate) fn dispatch_session_create(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("session is required".into()))?;
        params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let session: Session = serde_json::from_value(
            params
                .get("session")
                .cloned()
                .ok_or_else(|| ControlError::InvalidRequest("session is required".into()))?,
        )
        .map_err(|error| ControlError::InvalidRequest(error.to_string()))?;
        let operation = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(|key| {
                let request = json!({ "session": session });
                (
                    self.scoped_idempotency_key("sessions.create", key),
                    Self::request_hash(&request),
                )
            });
        if let Some((key, hash)) = &operation {
            if let Some(previous) = self.lookup_idempotent_result(key, hash)? {
                return Ok(previous);
            }
        }
        self.validate_plugin_placeholders(&session)?;
        let result = self.create_session(session)?;
        if let Some((key, hash)) = operation {
            self.journal_idempotent_result(&key, "sessions.create", &hash, &result)?;
        }
        Ok(result)
    }

    pub(crate) fn dispatch_session_duplicate(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.ok_or_else(|| {
            ControlError::InvalidRequest("duplicate parameters are required".into())
        })?;
        params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let source_id: EntityId =
            serde_json::from_value(params.get("sourceSessionId").cloned().ok_or_else(|| {
                ControlError::InvalidRequest("sourceSessionId is required".into())
            })?)
            .map_err(|_| ControlError::InvalidRequest("invalid sourceSessionId".into()))?;
        let duplicate_id: EntityId = serde_json::from_value(
            params
                .get("sessionId")
                .cloned()
                .ok_or_else(|| ControlError::InvalidRequest("sessionId is required".into()))?,
        )
        .map_err(|_| ControlError::InvalidRequest("invalid sessionId".into()))?;
        let name = params
            .get("name")
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| ControlError::InvalidRequest("name must be a string".into()))
            })
            .transpose()?;
        let operation = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(|key| {
                let request = json!({
                    "sourceSessionId": source_id,
                    "sessionId": duplicate_id,
                    "name": name
                });
                (
                    self.scoped_idempotency_key("sessions.duplicate", key),
                    Self::request_hash(&request),
                )
            });
        if let Some((key, hash)) = &operation {
            if let Some(previous) = self.lookup_idempotent_result(key, hash)? {
                return Ok(previous);
            }
        }
        let result = self.duplicate_session(&source_id, duplicate_id, name)?;
        if let Some((key, hash)) = operation {
            self.journal_idempotent_result(&key, "sessions.duplicate", &hash, &result)?;
        }
        Ok(result)
    }

    pub(crate) fn dispatch_session_delete(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.ok_or_else(|| {
            ControlError::InvalidRequest("sessionId and idempotencyKey are required".into())
        })?;
        let id = session_id_from_params(Some(params.clone()))?;
        params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let operation = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(|key| {
                let request = json!({ "sessionId": id });
                (
                    self.scoped_idempotency_key("sessions.delete", key),
                    Self::request_hash(&request),
                )
            });
        if let Some((key, hash)) = &operation {
            if let Some(previous) = self.lookup_idempotent_result(key, hash)? {
                return Ok(previous);
            }
        }
        let result = self.delete_session(&id)?;
        if let Some((key, hash)) = operation {
            self.journal_idempotent_result(&key, "sessions.delete", &hash, &result)?;
        }
        Ok(result)
    }

    pub(crate) fn dispatch_sessions_list(
        &self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let cursor = params
            .as_ref()
            .and_then(|value| value.get("cursor"))
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| ControlError::InvalidRequest("cursor must be a string".into()))
            })
            .transpose()?;
        let limit = params
            .as_ref()
            .and_then(|value| value.get("limit"))
            .and_then(Value::as_u64)
            .unwrap_or(100);
        self.sessions_list_page(cursor, limit as usize)
    }

    pub(crate) fn dispatch_active_session_get(&self) -> Value {
        let session_id = self
            .active_session_id
            .as_ref()
            .filter(|id| self.store.session(id).is_some())
            .map(|id| id.as_str());
        json!({ "sessionId": session_id })
    }

    pub(crate) fn dispatch_active_session_set(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("sessionId is required".into()))?;
        let key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let session_id: EntityId =
            serde_json::from_value(params.get("sessionId").cloned().unwrap_or(Value::Null))
                .map_err(|_| ControlError::InvalidRequest("invalid sessionId".into()))?;
        let request = json!({ "sessionId": session_id });
        let key = self.scoped_idempotency_key("sessions.active.set", key);
        let hash = Self::request_hash(&request);
        if let Some(previous) = self.lookup_idempotent_result(&key, &hash)? {
            return Ok(previous);
        }
        let session = self
            .store
            .session(&session_id)
            .ok_or_else(|| ControlError::from(audiorouter_domain::StoreError::SessionNotFound))?;
        if self.active_session_id.as_ref() != Some(&session_id) {
            if let Some(storage) = self.storage.as_ref() {
                storage
                    .save_active_session_id(&session_id)
                    .map_err(storage_error)?;
            }
            self.active_session_id = Some(session_id.clone());
            self.events
                .append(session.revision, None, "session.selectionChanged", None);
        }
        let result = json!({ "sessionId": session_id.as_str() });
        self.journal_idempotent_result(&key, "sessions.active.set", &hash, &result)?;
        Ok(result)
    }

    pub(crate) fn dispatch_session_stop(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = self.with_open_session(params)?;
        let id = session_id_from_params(Some(params.clone()))?;
        // A comparison belongs to this run; it must not carry over to the next Play.
        self.clear_comparison(&id);
        params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let operation = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(|key| {
                let request = json!({ "sessionId": id, "action": "stop" });
                (
                    self.scoped_idempotency_key("sessions.stop", key),
                    Self::request_hash(&request),
                )
            });
        if let Some((key, hash)) = &operation {
            if let Some(previous) =
                self.replay_runtime_outcome(key, hash, "sessions.stop", &params)?
            {
                return Ok(previous);
            }
        }
        let result = self.session_stop(&id)?;
        if let Some((key, hash)) = operation {
            self.journal_idempotent_result(&key, "sessions.stop", &hash, &result)?;
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;

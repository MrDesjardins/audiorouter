//! Hold-to-compare (DEC-UI-21b): hear a running route without some tools,
//! without saving anything. The comparison lives only in memory and only in
//! the running graph, ends when released, on any save, on Stop, and by itself
//! after `MAX_HOLD`, so a closed window or a crash cannot leave a voice route
//! unprocessed.

use super::simple::resolve_node;
use super::*;

/// The longest one hold lasts when the client never releases it.
const MAX_HOLD: Duration = Duration::from_secs(30);

/// A failed restore is not retried on every 1 ms service pass: the wait grows
/// from this base up to the maximum so a publication that keeps failing cannot
/// consume the control thread while the old bypass stays published.
const RESTORE_BACKOFF_BASE: Duration = Duration::from_millis(250);
const RESTORE_BACKOFF_MAX: Duration = Duration::from_secs(5);

pub(crate) struct Comparison {
    nodes: Vec<EntityId>,
    expires_at: Instant,
    /// The hold has ended and its restore is pending publication. The bypass no
    /// longer applies; the entry stays only so a failed restore is retried on
    /// the next service pass (never left published with no further attempt).
    released: bool,
    /// Earliest time the service may retry a failed restore (backoff).
    retry_at: Instant,
    /// Consecutive failed restores; drives the backoff and the one report.
    restore_failures: u32,
    /// The graph to restore on retry. A plain hold restores the saved session;
    /// a save that could not apply live restores the last playing graph so a
    /// persistent failure in the new save cannot keep the old graph bypassed.
    restore_session: Option<Session>,
}

impl Comparison {
    pub(crate) fn held(nodes: Vec<EntityId>, expires_at: Instant) -> Self {
        Self {
            nodes,
            expires_at,
            released: false,
            retry_at: expires_at,
            restore_failures: 0,
            restore_session: None,
        }
    }
}

/// Tools whose absence can be heard while the route stays connected. A source,
/// output or mixing tool would cut the route instead of comparing it.
fn can_be_compared(kind: NodeKind) -> bool {
    match kind {
        NodeKind::Gain
        | NodeKind::Volume
        | NodeKind::ParametricEq
        | NodeKind::GraphicEq
        | NodeKind::BassTreble
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::Pitch
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::SpectralGate
        | NodeKind::FirFilter
        | NodeKind::FunVoiceChanger
        | NodeKind::Duck
        | NodeKind::Plugin => true,
        NodeKind::PhysicalInput
        | NodeKind::PhysicalOutput
        | NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::TestSignal
        | NodeKind::Soundboard
        | NodeKind::Instrument
        | NodeKind::AudioFile
        | NodeKind::NetworkSend
        | NodeKind::NetworkReceive
        | NodeKind::Mixer
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::Recorder
        | NodeKind::TimeShift => false,
    }
}

impl ControlPlane {
    fn republish_comparison(
        &mut self,
        session: &EntityId,
        generation: u64,
        candidate: Option<&Session>,
    ) -> Result<Option<&'static str>, ControlError> {
        // One-shot failure so a timeout restore can be shown to stay pending.
        #[cfg(test)]
        if self.comparison_test_publication_fails {
            self.comparison_test_publication_fails = false;
            return Err(ControlError::Internal(
                "test: comparison republication failed",
            ));
        }
        // Exercise dispatch/expiry publication independently of endpoint
        // ownership. Production always uses the real native worker below.
        #[cfg(test)]
        if let Some(mut publications) = self.comparison_test_publications.take() {
            let saved = match candidate {
                Some(candidate) => candidate.clone(),
                None => self.get_session(session)?.clone(),
            };
            let published = self.with_comparison(saved);
            publications.push(published);
            self.comparison_test_publications = Some(publications);
            return Ok(Some("test"));
        }
        self.republish_running_native_graph(
            session,
            generation,
            LiveEdit::FlagsOnly,
            None,
            candidate,
        )
        .map(|published| published.map(|(adapter, _timing)| adapter))
    }

    /// The graph to publish: the saved one, with any held comparison applied.
    pub(crate) fn with_comparison(&self, mut session: Session) -> Session {
        if let Some(comparison) = self
            .comparison
            .get(&session.id)
            .filter(|comparison| !comparison.released && comparison.expires_at > Instant::now())
        {
            for node in &mut session.nodes {
                if comparison.nodes.contains(&node.id) {
                    node.bypass = true;
                }
            }
        }
        session
    }

    /// Forget a comparison without republishing, because the caller is about
    /// to replace or stop the graph.
    pub(crate) fn clear_comparison(&mut self, session: &EntityId) {
        self.comparison.remove(session);
    }

    /// End a held comparison for a graph save without publishing it: the bypass
    /// must stop applying at once, but the entry is kept so a failed live
    /// replacement can still be retried by the restore loop. Returns whether a
    /// comparison existed.
    pub(crate) fn mark_comparison_released(&mut self, session: &EntityId) -> bool {
        match self.comparison.get_mut(session) {
            Some(comparison) => {
                comparison.released = true;
                true
            }
            None => false,
        }
    }

    /// Arrange for a released hold to restore a specific graph (the one that
    /// was playing before a save that could not apply live) and retry on the
    /// next service pass. A `None` snapshot keeps the saved-session restore.
    pub(crate) fn set_comparison_restore(
        &mut self,
        session: &EntityId,
        snapshot: Option<Session>,
        now: Instant,
    ) {
        if let Some(comparison) = self.comparison.get_mut(session) {
            comparison.released = true;
            if comparison.restore_session.is_none() {
                comparison.restore_session = snapshot;
                comparison.retry_at = now;
            }
        }
    }

    /// Stop applying a held comparison and publish the saved graph. The entry
    /// is marked released (so the bypass can never reapply) and dropped only
    /// after the restore publishes; a failed restore keeps it and backs off
    /// before the next attempt. Used by both the timeout and the manual release
    /// paths, so neither can leave processing bypassed with no further attempt.
    fn release_comparison(&mut self, session: &EntityId, now: Instant) -> Result<(), ControlError> {
        let Some(comparison) = self.comparison.get_mut(session) else {
            return Ok(());
        };
        comparison.released = true;
        // A save that could not apply restores the graph that was playing;
        // a plain hold restores the saved session.
        let restore_session = comparison.restore_session.clone();
        let generation = self
            .runtimes
            .get(session)
            .filter(|runtime| runtime.state() == RuntimeState::Running)
            .map(FakeRuntime::generation);
        let Some(generation) = generation else {
            // Nothing native is playing, so there is no bypassed graph to
            // restore and the released hold can go.
            self.clear_comparison(session);
            return Ok(());
        };
        match self.republish_comparison(session, generation, restore_session.as_ref()) {
            Ok(_) => {
                self.clear_comparison(session);
                Ok(())
            }
            Err(error) => {
                let first_failure = self
                    .comparison
                    .get(session)
                    .is_some_and(|comparison| comparison.restore_failures == 0);
                if let Some(comparison) = self.comparison.get_mut(session) {
                    comparison.restore_failures = comparison.restore_failures.saturating_add(1);
                    let exponent = comparison.restore_failures.saturating_sub(1).min(10);
                    let backoff = RESTORE_BACKOFF_BASE
                        .saturating_mul(1u32 << exponent)
                        .min(RESTORE_BACKOFF_MAX);
                    comparison.retry_at = now + backoff;
                }
                if first_failure {
                    self.report_restore_failure(session);
                }
                Err(error)
            }
        }
    }

    /// Tell connected clients once that a comparison could not be restored, so
    /// the repeated retries stay diagnostic rather than silent.
    fn report_restore_failure(&mut self, session: &EntityId) {
        let revision = self
            .get_session(session)
            .map(|session| session.revision)
            .unwrap_or_default();
        self.events.append(
            revision,
            None,
            "comparison.restoreFailed",
            Some(session.clone()),
        );
    }

    /// Restore a hold that was never released. Called from the audio service.
    pub(crate) fn expire_comparison(&mut self, now: Instant) {
        if self.comparison.is_empty() {
            return;
        }
        // An empty Vec does not allocate, so ordinary service passes stay free.
        let expired: Vec<_> = self
            .comparison
            .iter()
            .filter(|(_, comparison)| {
                (comparison.released || comparison.expires_at <= now) && comparison.retry_at <= now
            })
            .map(|(session, _)| session.clone())
            .collect();
        for session in expired {
            // A failed restore must never stop the audio service or leave the
            // bypassed graph published with no further attempt: the released
            // entry stays, backs off, and the service pass retries it.
            let _ = self.release_comparison(&session, now);
        }
    }

    pub(crate) fn dispatch_nodes_compare(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.unwrap_or_else(|| json!({}));
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|key| !key.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let session_id = match params.get("sessionId").and_then(Value::as_str) {
            Some(id) => EntityId::new(id),
            None => self.active_session_id.clone().ok_or_else(|| {
                ControlError::InvalidRequest("no session is open; pass sessionId".into())
            })?,
        };
        let references = params
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| ControlError::InvalidRequest("nodes is required".into()))?;
        // API-07: a same-key retry reveals the recorded outcome and never starts
        // a fresh hold or a new timeout, and the same key with different
        // parameters is a conflict. Hash the raw references so a replay needs no
        // session or store work; an expired hold is not resurrected because a
        // replay only returns the recorded result and installs no comparison.
        let request_hash = Self::request_hash(&json!({
            "sessionId": session_id,
            "nodes": references,
        }));
        let scoped_key = self.scoped_idempotency_key("nodes.compare", idempotency_key);
        // Durable outcome (API-07): a retry within this lifetime replays the
        // recorded result; a stored begin from an earlier lifetime is refused
        // because its hold no longer exists here (see `stale_runtime_outcome`).
        if let Some(previous) =
            self.replay_runtime_outcome(&scoped_key, &request_hash, "nodes.compare", &params)?
        {
            return Ok(previous);
        }
        self.ensure_session_loaded(&session_id)?;
        let session = self.get_session(&session_id)?.clone();
        let mut nodes = Vec::with_capacity(references.len());
        for reference in references {
            let reference = reference.as_str().ok_or_else(|| {
                ControlError::InvalidRequest("nodes must list IDs or names".into())
            })?;
            let node = resolve_node(&session, reference)?;
            if !can_be_compared(node.kind) {
                return Err(ControlError::InvalidRequest(format!(
                    "\"{}\" cannot be left out for a comparison",
                    node.name
                )));
            }
            nodes.push(node.id.clone());
        }
        let generation = self
            .runtimes
            .get(&session_id)
            .filter(|runtime| runtime.state() == RuntimeState::Running)
            .map(FakeRuntime::generation);
        let Some(generation) = generation else {
            self.clear_comparison(&session_id);
            if nodes.is_empty() {
                let result = json!({ "comparing": [], "expiresInMs": 0 });
                self.journal_idempotent_result(
                    &scoped_key,
                    "nodes.compare",
                    &request_hash,
                    &result,
                )?;
                return Ok(result);
            }
            return Err(ControlError::InvalidRequest(
                "press Play first; a comparison needs the route to be playing".into(),
            ));
        };
        let releasing = nodes.is_empty();
        if releasing {
            // The same pending-restore path as a timeout: never drop the hold
            // before the saved graph publishes, and keep it for a retry if that
            // publication fails.
            self.release_comparison(&session_id, Instant::now())?;
        } else {
            self.comparison.insert(
                session_id.clone(),
                Comparison::held(nodes.clone(), Instant::now() + MAX_HOLD),
            );
            match self.republish_comparison(&session_id, generation, None) {
                Ok(Some(_)) => {}
                // Nothing is playing through a native worker.
                Ok(None) => {
                    self.clear_comparison(&session_id);
                    return Err(ControlError::InvalidRequest(
                        "this route cannot be compared while it plays".into(),
                    ));
                }
                Err(error) => {
                    // Release the failed hold and retry the restore; a failure
                    // keeps the released entry so the service pass tries again.
                    let _ = self.release_comparison(&session_id, Instant::now());
                    return Err(error);
                }
            }
        }
        let result = json!({
            "comparing": nodes,
            "expiresInMs": if releasing { 0 } else { MAX_HOLD.as_millis() as u64 },
        });
        if let Err(error) =
            self.journal_idempotent_result(&scoped_key, "nodes.compare", &request_hash, &result)
        {
            // The outcome must be durable; if it cannot be recorded, do not
            // leave an unjournaled hold bypassing processing.
            if !releasing {
                let _ = self.release_comparison(&session_id, Instant::now());
            }
            return Err(error);
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "compare_tests.rs"]
mod tests;

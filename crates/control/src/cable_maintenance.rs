//! Cable driver maintenance window (owner decision 6, 2026-12-03).
//!
//! Any open handle on `\\.\AudioRouterVirtualBridge` keeps the old driver
//! image loaded, so a driver update asks Windows for a restart while a cable
//! route plays (VM evidence 2026-12-03). The desktop shell therefore opens
//! this window before it runs the elevated helper and closes it afterwards:
//!
//! - `virtualCable.beginMaintenance` closes the cable route's leases and
//!   handles but keeps its session playing (the route shows as reconnecting);
//!   no route may open, reconnect or read the driver while the window lasts;
//! - `virtualCable.endMaintenance` reopens the paused route (`resume: true`)
//!   or stops its session (`resume: false`, after a removal).
//!
//! The window ends by itself after [`CABLE_MAINTENANCE_LIMIT`], resuming the
//! route, so a shell that never closes it cannot leave audio stopped.

use super::*;

/// Longer than the shell's own wait for the helper (10 minutes).
pub(crate) const CABLE_MAINTENANCE_LIMIT: Duration = Duration::from_secs(15 * 60);

/// What the route shows while it waits.
pub(crate) const CABLE_MAINTENANCE_MESSAGE: &str =
    "Paused while AudioRouter changes its cable driver; it starts again when that finishes.";

/// Refusal for a Play during the window.
pub(crate) const CABLE_MAINTENANCE_REFUSAL: &str =
    "AudioRouter is changing its cable driver. Press Play again when that finishes.";

#[derive(Debug, Clone)]
pub(crate) struct CableMaintenance {
    pub until: Instant,
}

impl ControlPlane {
    /// Whether a cable driver change is under way.
    pub(crate) fn cable_maintenance_active(&self) -> bool {
        self.cable_maintenance.is_some()
    }

    pub(crate) fn dispatch_virtual_cable_begin_maintenance(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let _ = params;
        Ok(self.begin_cable_maintenance(Instant::now()))
    }

    pub(crate) fn dispatch_virtual_cable_end_maintenance(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let resume = params
            .as_ref()
            .and_then(|params| params.get("resume"))
            .and_then(Value::as_bool)
            .ok_or_else(|| ControlError::InvalidRequest("resume is required".into()))?;
        Ok(self.end_cable_maintenance(resume, Instant::now()))
    }

    /// Release every bridge handle the cable route holds and hold it
    /// paused. A second begin only extends the window.
    pub(crate) fn begin_cable_maintenance(&mut self, now: Instant) -> Value {
        self.cable_maintenance = Some(CableMaintenance {
            until: now + CABLE_MAINTENANCE_LIMIT,
        });
        let paused = self.pause_cable_route_for_maintenance();
        json!({
            "pausedSessionId": paused,
            "expiresInMs": u64::try_from(CABLE_MAINTENANCE_LIMIT.as_millis()).unwrap_or(u64::MAX),
        })
    }

    /// Close the window. A second end does nothing.
    pub(crate) fn end_cable_maintenance(&mut self, resume: bool, now: Instant) -> Value {
        let was_active = self.cable_maintenance.take().is_some();
        let (resumed, stopped) = if was_active {
            self.release_paused_cable_route(resume, now)
        } else {
            (None, None)
        };
        // The driver changed: the next status read must not reuse the old one.
        if was_active {
            self.virtual_cable_status_cache = None;
        }
        json!({
            "wasActive": was_active,
            "resumedSessionId": resumed,
            "stoppedSessionId": stopped,
        })
    }

    /// End a window the shell never closed, resuming the route.
    pub(crate) fn expire_cable_maintenance(&mut self, now: Instant) {
        if self
            .cable_maintenance
            .as_ref()
            .is_some_and(|window| now >= window.until)
        {
            let _ = self.end_cable_maintenance(true, now);
        }
    }

    #[cfg(windows)]
    fn pause_cable_route_for_maintenance(&mut self) -> Option<EntityId> {
        self.cable_route
            .as_mut()
            .filter(|route| route.is_active())
            .map(|route| {
                route.pause_for_maintenance(CABLE_MAINTENANCE_MESSAGE);
                route.session_id.clone()
            })
    }

    #[cfg(not(windows))]
    fn pause_cable_route_for_maintenance(&mut self) -> Option<EntityId> {
        None
    }

    /// (resumed, stopped) session of the route paused by the window.
    #[cfg(windows)]
    fn release_paused_cable_route(
        &mut self,
        resume: bool,
        now: Instant,
    ) -> (Option<EntityId>, Option<EntityId>) {
        let Some(route) = self
            .cable_route
            .as_mut()
            .filter(|route| route.is_paused_for_maintenance())
        else {
            return (None, None);
        };
        let session_id = route.session_id.clone();
        if resume {
            // The ordinary reconnect reopens it on the next service pass and
            // retries while the device finishes starting.
            route.resume_after_maintenance(now);
            (Some(session_id), None)
        } else {
            self.fail_cable_route(
                "The AudioRouter cable driver was removed, so the route stopped.".into(),
            );
            (None, Some(session_id))
        }
    }

    #[cfg(not(windows))]
    fn release_paused_cable_route(
        &mut self,
        _: bool,
        _: Instant,
    ) -> (Option<EntityId>, Option<EntityId>) {
        (None, None)
    }
}

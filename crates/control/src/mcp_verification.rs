//! Ephemeral desktop setup evidence. It belongs to the plane that dispatched
//! the read, never to the profile-wide diagnostic log or a database row.

use super::{role_from_name, storage_error, ClientRole, ControlError, ControlPlane};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const VERIFY_WINDOW: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum McpVerificationStatus {
    Armed,
    Verified,
    Timeout,
    Revoked,
    Unauthorized,
    /// Attempt superseded, backend replaced, or enrollment changed.
    Reset,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct McpVerificationReply {
    pub status: McpVerificationStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<String>,
}

pub(crate) struct McpVerification {
    client_id: String,
    attempt: String,
    deadline: Instant,
    role: ClientRole,
    enrollment_generation: Option<String>,
    received: bool,
}

impl ControlPlane {
    /// Desktop-internal request, served on the control thread, with the same
    /// live enrollment store used by authenticated request dispatch.
    pub fn desktop_mcp_verification(
        &mut self,
        client_id: &str,
        attempt: &str,
        arm: bool,
    ) -> Result<McpVerificationReply, ControlError> {
        let status = |status| McpVerificationReply {
            status,
            attempt: None,
        };
        let enrollment = match &self.storage {
            Some(storage) => storage
                .load_versioned_client_enrollment(client_id)
                .map_err(storage_error)?
                .and_then(|(role, revoked, generation)| {
                    role_from_name(&role).map(|role| (role, revoked, generation))
                }),
            None => self
                .client_enrollment(client_id)?
                .map(|(role, revoked)| (role, revoked, None)),
        };
        let (role, enrollment_generation) = match enrollment {
            Some((role, false, generation)) => (role, generation),
            enrollment => {
                self.invalidate_mcp_verification(client_id);
                return Ok(status(if enrollment.is_some() {
                    McpVerificationStatus::Revoked
                } else {
                    McpVerificationStatus::Unauthorized
                }));
            }
        };
        if arm {
            self.mcp_verification = Some(McpVerification {
                client_id: client_id.to_owned(),
                attempt: attempt.to_owned(),
                deadline: Instant::now() + VERIFY_WINDOW,
                role,
                enrollment_generation,
                received: false,
            });
            return Ok(McpVerificationReply {
                status: McpVerificationStatus::Armed,
                attempt: Some(attempt.to_owned()),
            });
        }
        let Some(verification) = self.mcp_verification.as_ref().filter(|verification| {
            verification.client_id == client_id && verification.attempt == attempt
        }) else {
            return Ok(status(McpVerificationStatus::Reset));
        };
        Ok(status(
            if verification.role != role
                || verification.enrollment_generation != enrollment_generation
            {
                self.mcp_verification = None;
                McpVerificationStatus::Reset
            } else if verification.received {
                McpVerificationStatus::Verified
            } else if Instant::now() >= verification.deadline {
                McpVerificationStatus::Timeout
            } else {
                McpVerificationStatus::Armed
            },
        ))
    }

    pub(crate) fn invalidate_mcp_verification(&mut self, client_id: &str) {
        if self
            .mcp_verification
            .as_ref()
            .is_some_and(|check| check.client_id == client_id)
        {
            self.mcp_verification = None;
        }
    }

    /// Avoid examining ordinary read replies when there is no waiting check.
    pub fn awaits_mcp_list_sessions(&self, client_id: &str, now: Instant) -> bool {
        self.mcp_verification.as_ref().is_some_and(|check| {
            check.client_id == client_id && !check.received && now < check.deadline
        })
    }

    /// Called only after the pipe authenticated this client and got a success
    /// reply to the MCP adapter's `list_sessions` request. Uses server time so
    /// a delayed diagnostic write or a clock change cannot create a receipt.
    pub fn note_mcp_list_sessions(&mut self, client_id: &str, now: Instant) {
        if self.awaits_mcp_list_sessions(client_id, now) {
            if let Some(check) = self.mcp_verification.as_mut() {
                check.received = true;
            }
        }
    }
}

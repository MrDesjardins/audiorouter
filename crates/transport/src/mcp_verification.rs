//! Private desktop pipe messages, accepted only from the hosting process (the
//! same PID check used for the desktop grant). These are not JSON-RPC methods.

use super::{round_trip_with_timeout, TransportError};
use audiorouter_control::{ControlPlane, McpVerificationReply};
use audiorouter_protocol::{decode_frame, encode_frame};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request<'a> {
    client_id: &'a str,
    attempt: Option<&'a str>,
}

fn invalid() -> TransportError {
    TransportError::Protocol("invalid desktop MCP verification request".into())
}

/// Arm when `attempt` is absent, otherwise read that exact attempt. The caller
/// uses the shell's own configured control pipe, never a WebView-supplied path.
pub fn desktop_mcp_verification(
    pipe: &str,
    client_id: &str,
    attempt: Option<&str>,
) -> Result<McpVerificationReply, TransportError> {
    let request = Request { client_id, attempt };
    let frame =
        encode_frame(&json!({ "desktopMcpVerification": request })).map_err(|_| invalid())?;
    let reply = round_trip_with_timeout(pipe, &frame, Duration::from_secs(2))?;
    decode_frame(&reply).map_err(|_| invalid())
}

pub(super) fn dispatch(
    plane: &mut ControlPlane,
    client_pid: u32,
    request: &Value,
) -> Result<Vec<u8>, TransportError> {
    if client_pid != std::process::id() {
        return Err(invalid());
    }
    let request = Request::deserialize(request).map_err(|_| invalid())?;
    if request.client_id.trim().is_empty()
        || request.client_id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES
        || request.client_id.chars().any(char::is_control)
    {
        return Err(invalid());
    }
    let attempt = match request.attempt {
        Some(attempt) if attempt.len() == 32 && attempt.bytes().all(|b| b.is_ascii_hexdigit()) => {
            attempt.to_owned()
        }
        Some(_) => return Err(invalid()),
        None => {
            let mut random = [0_u8; 16];
            getrandom::fill(&mut random).map_err(|_| invalid())?;
            random.iter().map(|b| format!("{b:02x}")).collect()
        }
    };
    let reply = plane
        .desktop_mcp_verification(request.client_id, &attempt, request.attempt.is_none())
        .map_err(|_| TransportError::Protocol("client enrollment unavailable".into()))?;
    encode_frame(&reply).map_err(|_| invalid())
}

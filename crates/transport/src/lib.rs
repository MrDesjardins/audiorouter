//! Windows named-pipe transport for the local JSON-RPC boundary.
//!
//! The transport deliberately does not change audio configuration or open an
//! audio endpoint. Native server pipes use an owner-only ACL and validate the
//! connected process SID before reading requests; method-level grants remain a
//! separate authorization boundary in the control plane.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(windows)]
mod client_credentials;
#[cfg(windows)]
mod mcp_verification;
#[cfg(windows)]
pub use mcp_verification::desktop_mcp_verification;

/// Authenticate an enrolled adapter's configured identity. This wrapper is an
/// internal pipe protocol, never a JSON-RPC method or assistant tool argument.
/// The backend strips it before dispatch and diagnostics.
pub fn enrolled_client_frame(client_id: &str, frame: &[u8]) -> Result<Vec<u8>, TransportError> {
    enrolled_adapter_frame(client_id, frame, false)
}

/// Same authentication and grant as any enrolled pipe call. The extra bit
/// identifies the stdio adapter's `list_sessions` tool for the setup receipt;
/// it is not tool input or an authorization credential.
pub fn mcp_list_sessions_frame(client_id: &str, frame: &[u8]) -> Result<Vec<u8>, TransportError> {
    enrolled_adapter_frame(client_id, frame, true)
}

fn enrolled_adapter_frame(
    client_id: &str,
    frame: &[u8],
    mcp_list_sessions: bool,
) -> Result<Vec<u8>, TransportError> {
    #[cfg(windows)]
    {
        let token = client_credentials::load_or_create(client_id)?;
        let payload: serde_json::Value = audiorouter_protocol::decode_frame(frame)
            .map_err(|_| TransportError::Protocol("invalid client request".into()))?;
        let mut envelope = serde_json::json!({
            "pipeClient": { "id": client_id, "token": token }, "payload": payload
        });
        if mcp_list_sessions {
            envelope["mcpListSessions"] = serde_json::Value::Bool(true);
        }
        audiorouter_protocol::encode_frame(&envelope)
            .map_err(|_| TransportError::Protocol("invalid client request".into()))
    }
    #[cfg(not(windows))]
    {
        let _ = (client_id, frame, mcp_list_sessions);
        Err(TransportError::UnsupportedPlatform)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    UnsupportedPlatform,
    InvalidPipeName,
    Windows(String),
    Protocol(String),
    UnexpectedEof,
}

/// What [`probe_pipe`] found at a control pipe name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeProbe {
    /// No server has created the pipe: nothing owns this name.
    Missing,
    /// The pipe exists and a server instance is free to accept a client.
    Available,
    /// The pipe exists but every server instance is serving another client
    /// (for example during a long bundle export). A server owns the name.
    Busy,
}

impl PipeProbe {
    /// True when some server owns the pipe, whether or not it can take
    /// another client right now. Only a missing pipe means "not running".
    pub fn is_owned(self) -> bool {
        match self {
            Self::Missing => false,
            Self::Available | Self::Busy => true,
        }
    }
}

/// Maximum number of requests handled on one persistent local control
/// connection. This keeps subscription/session lifetimes bounded while still
/// matching the control API's maximum page size.
pub const MAX_SESSION_FRAMES: usize = 500;
const BACKEND_DIAGNOSTIC_LIMIT_BYTES: u64 = 5 * 1024 * 1024;

/// Cross-process serialization for bounded diagnostic-file rotation and writes.
/// Names are fixed, same-user, `Local\` objects supplied only by this app.
#[cfg(windows)]
pub struct DiagnosticMutexGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for DiagnosticMutexGuard {
    fn drop(&mut self) {
        // SAFETY: this handle was created by `CreateMutexW` and the successful
        // wait below grants this thread ownership. Drop releases that ownership
        // once, then closes the single owned handle.
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// Longest wait for another process's diagnostic write. A log record is
/// dropped rather than blocking the caller behind a stuck writer.
#[cfg(windows)]
const DIAGNOSTIC_MUTEX_WAIT_MS: u32 = 250;

/// Acquire a named, same-logon-session mutex for a short local file operation.
/// The wait occurs only on a control/logging thread, never in an audio callback,
/// and is bounded: `None` means the record should be skipped.
#[cfg(windows)]
pub fn acquire_diagnostic_mutex(name: &str) -> Option<DiagnosticMutexGuard> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
    if name.is_empty()
        || name.len() > 96
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        return None;
    }
    let wide_name = format!("Local\\{name}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: `wide_name` is NUL-terminated and remains alive for the call;
    // default security gives the mutex the current user's inherited ACL.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide_name.as_ptr())) }.ok()?;
    // SAFETY: `handle` is the valid owned handle returned above. An abandoned
    // mutex is also acquired and must be released by the returned guard.
    let result = unsafe { WaitForSingleObject(handle, DIAGNOSTIC_MUTEX_WAIT_MS) };
    if result == WAIT_OBJECT_0 || result == WAIT_ABANDONED {
        Some(DiagnosticMutexGuard(handle))
    } else {
        // SAFETY: the wait failed, so close the one valid owned handle.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
        }
        None
    }
}

/// One backend request and its responses, queued for the logger thread.
struct BackendLogEntry {
    frame: Vec<u8>,
    responses: Vec<Vec<u8>>,
    now_ms: u128,
    /// Opt-in verbose window (`diagnostics.setVerbose`) was on: also log
    /// routine-read successes and the dispatch duration.
    verbose: bool,
    /// Time the control plane spent dispatching the frame.
    duration_micros: u64,
}

/// One record for the backend logger thread.
enum BackendLogRecord {
    Rpc(BackendLogEntry),
    /// A ready-made `audioHealth` record (see [`AudioHealthInterval`]).
    Health(serde_json::Value),
}

/// Queued records before new ones are dropped. A burst larger than this is
/// lost from the log rather than slowing the control plane.
const BACKEND_LOG_QUEUE: usize = 256;

fn backend_log_directory() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(std::path::PathBuf::from))
        .map(|root| root.join("AudioRouter").join("logs"))
}

/// Start the thread that writes `backend.jsonl` in `directory`. The control
/// plane only enqueues; all parsing and file I/O happen on this thread, so
/// logging never delays the audio service passes that share the control
/// thread. The thread ends when every sender is dropped.
fn spawn_backend_rpc_logger(
    directory: std::path::PathBuf,
) -> Option<(
    std::sync::mpsc::SyncSender<BackendLogRecord>,
    std::thread::JoinHandle<()>,
)> {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<BackendLogRecord>(BACKEND_LOG_QUEUE);
    let handle = std::thread::Builder::new()
        .name("audiorouter-backend-log".into())
        .spawn(move || {
            run_backend_log_records(
                receiver,
                |record| match record {
                    BackendLogRecord::Rpc(entry) => write_backend_rpc_log(&directory, &entry),
                    BackendLogRecord::Health(record) => {
                        append_backend_log_records(&directory, &[record])
                    }
                },
                || {
                    // Best effort: the marker is the only trace that one
                    // record was lost, so it must not end the thread either.
                    let _ = std::panic::catch_unwind(|| {
                        append_backend_log_records(&directory, &[backend_log_panic_record()])
                    });
                },
            )
        })
        .ok()?;
    Some((sender, handle))
}

/// The record that marks one lost backend log record (RES-11). It carries no
/// request data.
fn backend_log_panic_record() -> serde_json::Value {
    serde_json::json!({
        "timeUnixMs": u64::try_from(unix_time_ms()).unwrap_or(u64::MAX),
        "processId": std::process::id(),
        "event": "backendLogWriterPanic",
        "outcome": "error",
    })
}

/// Write each queued record with `write`, surviving a panic while writing
/// one. `backend.jsonl` is the first file read when something fails, and a
/// panic that ended this thread silently dropped every later record for the
/// life of the process (the sender sits in a process-wide `OnceLock`), so a
/// panic is caught per record, reported once through `on_panic`, and the
/// loop goes on with the next record. Returns when every sender is dropped.
fn run_backend_log_records(
    receiver: std::sync::mpsc::Receiver<BackendLogRecord>,
    mut write: impl FnMut(BackendLogRecord),
    mut on_panic: impl FnMut(),
) {
    for record in receiver {
        let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write(record)));
        if written.is_err() {
            on_panic();
        }
    }
}

/// The process-wide queue of the backend logger thread, started on first use.
fn backend_log_sink() -> Option<&'static std::sync::mpsc::SyncSender<BackendLogRecord>> {
    static SINK: std::sync::OnceLock<Option<std::sync::mpsc::SyncSender<BackendLogRecord>>> =
        std::sync::OnceLock::new();
    SINK.get_or_init(|| {
        backend_log_directory()
            .and_then(spawn_backend_rpc_logger)
            .map(|(sender, _detached)| sender)
    })
    .as_ref()
}

fn unix_time_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default()
}

/// Control-plane-side request summaries for attended desktop diagnosis.
/// Parameter values and response payloads are deliberately excluded. This
/// only copies the frames into a bounded queue (dropping the record when it
/// is full); the logger thread does the rest.
fn log_backend_rpc(
    frame: &[u8],
    responses: &[Vec<u8>],
    verbose: bool,
    duration: std::time::Duration,
) {
    let Some(sender) = backend_log_sink() else {
        return;
    };
    let _ = sender.try_send(BackendLogRecord::Rpc(BackendLogEntry {
        frame: frame.to_vec(),
        responses: responses.to_vec(),
        now_ms: unix_time_ms(),
        verbose,
        duration_micros: u64::try_from(duration.as_micros()).unwrap_or(u64::MAX),
    }));
}

/// How often the serve loop writes an `audioHealth` record while audio plays.
pub const AUDIO_HEALTH_LOG_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Control-thread measurements between two `audioHealth` records: the
/// longest gap between audio service passes, the slowest request (the usual
/// reason for a gap) and how many requests held the thread longer than a
/// late gap. Only a slow request's method name allocates.
#[derive(Debug, Default)]
pub struct AudioHealthInterval {
    last_pass: Option<std::time::Instant>,
    max_pass_gap: std::time::Duration,
    max_pass: std::time::Duration,
    slow_requests: u64,
    slowest_request: std::time::Duration,
    slowest_method: Option<String>,
}

impl AudioHealthInterval {
    /// Note one dispatched request. Only a request slower than a late gap is
    /// decoded for its method name, so routine requests cost nothing extra.
    pub fn request(&mut self, frame: &[u8], duration: std::time::Duration) {
        if duration <= audiorouter_control::AUDIO_SERVICE_LATE_GAP {
            return;
        }
        self.slow_requests = self.slow_requests.saturating_add(1);
        if duration > self.slowest_request {
            self.slowest_request = duration;
            self.slowest_method = audiorouter_protocol::decode_frame::<serde_json::Value>(frame)
                .ok()
                .and_then(|value| value.get("method")?.as_str().map(str::to_owned))
                .map(|method| method.chars().take(96).collect());
        }
    }

    /// Note one service pass that started at `start` and took `duration`.
    pub fn pass(
        &mut self,
        start: std::time::Instant,
        duration: std::time::Duration,
        running: bool,
    ) {
        if !running {
            self.last_pass = None;
            return;
        }
        if let Some(previous) = self.last_pass {
            self.max_pass_gap = self
                .max_pass_gap
                .max(start.saturating_duration_since(previous));
        }
        self.max_pass = self.max_pass.max(duration);
        self.last_pass = Some(start);
    }

    /// The `audioHealth` record for this interval with the plane's counters,
    /// then a fresh interval (the pass series continues).
    pub fn take_record(&mut self, plane_health: serde_json::Value) -> serde_json::Value {
        let ms = |duration: std::time::Duration| (duration.as_secs_f64() * 10_000.0).round() / 10.0;
        let record = serde_json::json!({
            "timeUnixMs": unix_time_ms(),
            "processId": std::process::id(),
            "version": env!("CARGO_PKG_VERSION"),
            "buildId": option_env!("AUDIOROUTER_BUILD_ID").unwrap_or("development"),
            "event": "audioHealth",
            "intervalSeconds": AUDIO_HEALTH_LOG_INTERVAL.as_secs(),
            "maxPassGapMs": ms(self.max_pass_gap),
            "maxPassMs": ms(self.max_pass),
            "slowRequests": self.slow_requests,
            "slowestRequestMs": ms(self.slowest_request),
            "slowestRequestMethod": self.slowest_method,
            "plane": plane_health,
        });
        *self = Self {
            last_pass: self.last_pass,
            ..Self::default()
        };
        record
    }
}

/// Queue one `audioHealth` record for the logger thread (dropped if full).
fn log_audio_health(record: serde_json::Value) {
    if let Some(sender) = backend_log_sink() {
        let _ = sender.try_send(BackendLogRecord::Health(record));
    }
}

fn write_backend_rpc_log(directory: &std::path::Path, entry: &BackendLogEntry) {
    let records = backend_rpc_log_records(
        &entry.frame,
        &entry.responses,
        entry.now_ms,
        entry.verbose.then_some(entry.duration_micros),
    );
    append_backend_log_records(directory, &records);
}

/// Append records to `backend.jsonl`, rotating it at the size limit. Runs on
/// the logger thread only.
fn append_backend_log_records(directory: &std::path::Path, records: &[serde_json::Value]) {
    use std::io::Write;
    if records.is_empty() {
        return;
    }
    #[cfg(windows)]
    let Some(_cross_process_guard) = acquire_diagnostic_mutex("AudioRouter.BackendDiagnostics") else {
        return;
    };
    if std::fs::create_dir_all(directory).is_err() {
        return;
    }
    let path = directory.join("backend.jsonl");
    if std::fs::metadata(&path)
        .map(|metadata| metadata.len() >= BACKEND_DIAGNOSTIC_LIMIT_BYTES)
        .unwrap_or(false)
    {
        let previous = directory.join("backend.previous.jsonl");
        let _ = std::fs::remove_file(&previous);
        let _ = std::fs::rename(&path, previous);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        for record in records {
            if serde_json::to_writer(&mut file, record).is_ok() {
                let _ = file.write_all(b"\n");
            }
        }
        let _ = file.flush();
    }
}

/// Privacy-safe commit outcome shared by backend and shell diagnostics. Never
/// include runtime reason strings, which may contain node names or file paths.
pub fn graph_activation_log_summary(result: &serde_json::Value) -> serde_json::Value {
    let state = result
        .pointer("/activation/state")
        .and_then(serde_json::Value::as_str)
        .filter(|state| matches!(*state, "running" | "pending"));
    let native = result
        .pointer("/activation/native/state")
        .and_then(serde_json::Value::as_str)
        .filter(|state| matches!(*state, "applied" | "restarted" | "restartRequired"));
    serde_json::json!({
        "revision": result.get("revision").and_then(serde_json::Value::as_u64),
        "state": state,
        "generation": result.pointer("/activation/generation").and_then(serde_json::Value::as_u64),
        "nativeState": native,
    })
}

/// A backend error code fit for the log: a short camelCase identifier such as
/// `invalidRoot`. Codes are fixed strings chosen by the backend; the shape check
/// keeps any free-form text out of the log without a hand-kept list that new
/// codes miss (plugin scan failures were logged with no kind, 2026-11-07).
pub fn is_stable_error_code(kind: &str) -> bool {
    let mut chars = kind.chars();
    kind.len() <= 48
        && chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_alphanumeric())
}

/// Fixed safe diagnostic fields shared by shell and backend. Raw messages,
/// request values, paths and arbitrary error data must never enter the log.
pub fn rpc_failure_log_summary(error: &serde_json::Value) -> serde_json::Value {
    let kind = error
        .pointer("/data/code")
        .and_then(serde_json::Value::as_str)
        .filter(|kind| is_stable_error_code(kind));
    let operation = error
        .pointer("/data/operation")
        .and_then(serde_json::Value::as_str)
        .filter(|op| {
            matches!(
                *op,
                "inventory.createEnumerator"
                    | "inventory.enumerateActiveEndpoints"
                    | "inventory.enumerateAllEndpoints"
                    | "inventory.getEndpointCount"
                    | "inventory.getEndpoint"
                    | "inventory.getEndpointId"
                    | "inventory.activateAudioClient"
                    | "inventory.getDevicePeriod"
                    | "inventory.getMixFormat"
                    | "inventory.openPropertyStore"
                    | "inventory.getFriendlyName"
                    | "inventory.getEndpointState"
                    | "IAudioClient::Initialize(render)"
                    | "IAudioClient::Initialize(capture,event-callback)"
                    | "IAudioClient::Initialize(capture,polling)"
                    | "IAudioClient::Initialize(process-loopback)"
                    | "ActivateAudioInterfaceAsync(process-loopback)"
                    | "ActivateAudioInterfaceAsync(process-loopback)/QueryInterface"
            )
        });
    let hresult = error
        .pointer("/data/hresult")
        .and_then(serde_json::Value::as_u64)
        .and_then(|value| u32::try_from(value).ok());
    let guidance = match kind {
        Some("deviceInvalidated" | "deviceUnavailable") => {
            Some("Refresh devices and retry the selected endpoint.")
        }
        Some("accessDenied" | "permissionDenied") => {
            Some("Check the required permission and Windows audio privacy settings.")
        }
        Some("deviceInUse") => {
            Some("Check which application owns this endpoint, or choose another endpoint.")
        }
        Some("serviceUnavailable") => Some("Check Windows Audio service availability and retry."),
        Some("unsupportedFormat") => Some("Choose a supported endpoint format."),
        Some("revisionConflict") => {
            Some("Refresh the session and review the retained draft before retrying.")
        }
        Some("sessionNotStopped") => Some("Stop the named session, then commit the graph again."),
        Some("restartRequired") => Some("Stop, prepare the route, and Play again."),
        _ => None,
    };
    let mut summary = serde_json::json!({
        "code": error.get("code").and_then(serde_json::Value::as_i64),
        "kind": kind,
        "operation": operation,
        "hresult": hresult,
        "hresultHex": hresult.map(|value| format!("0x{value:08X}")),
        "retryable": error.pointer("/data/retryable").and_then(serde_json::Value::as_bool),
        "guidance": guidance,
    });
    let refusals = refusal_log_summary(error);
    if !refusals.is_empty() {
        summary["refusals"] = serde_json::Value::Array(refusals);
    }
    summary
}

/// Why a session was refused, as the log may keep it: a stable code and the
/// two numbers, per reason, at most [`MAX_LOGGED_REFUSALS`]. The sentences
/// and card IDs in `data.reasons` carry user text and never enter the log.
fn refusal_log_summary(error: &serde_json::Value) -> Vec<serde_json::Value> {
    let Some(reasons) = error
        .pointer("/data/reasons")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    reasons
        .iter()
        .filter_map(|reason| {
            let code = reason
                .get("code")
                .and_then(serde_json::Value::as_str)
                .filter(|code| is_stable_error_code(code))?;
            let number = |key: &str| {
                reason
                    .get(key)
                    .and_then(serde_json::Value::as_u64)
                    .filter(|value| *value <= 1_000_000)
            };
            Some(serde_json::json!({
                "code": code,
                "limit": number("limit"),
                "actual": number("actual"),
            }))
        })
        .take(MAX_LOGGED_REFUSALS)
        .collect()
}

const MAX_LOGGED_REFUSALS: usize = 8;

#[test]
fn commit_log_distinguishes_saved_from_live_applied_without_exposing_reason() {
    let result = serde_json::json!({"revision":123,"activation":{"state":"running","generation":7,"native":{"state":"restartRequired","reason":"private node and plugin path"}}});
    let summary = graph_activation_log_summary(&result);
    assert_eq!(
        summary,
        serde_json::json!({"revision":123,"state":"running","generation":7,"nativeState":"restartRequired"})
    );
    assert!(!summary.to_string().contains("private"));
    assert_eq!(
        graph_activation_log_summary(
            &serde_json::json!({"activation":{"native":{"state":"private"}}})
        )["nativeState"],
        serde_json::Value::Null
    );
}

/// `verbose_duration_micros` is set while the opt-in verbose window is on:
/// routine-read successes are then logged too, each with `durationMs`.
fn backend_rpc_log_records(
    frame: &[u8],
    responses: &[Vec<u8>],
    now_ms: u128,
    verbose_duration_micros: Option<u64>,
) -> Vec<serde_json::Value> {
    use audiorouter_protocol::{decode_rpc_frame, RpcMessage};
    let Ok(message) = decode_rpc_frame(frame) else {
        return Vec::new();
    };
    let requests = match message {
        RpcMessage::Single(request) => vec![request],
        RpcMessage::Batch(requests) => requests,
    };
    let requests = requests
        .into_iter()
        .enumerate()
        .filter(|(_, request)| !is_high_frequency_rpc(&request.method))
        .collect::<Vec<_>>();
    let verbose = verbose_duration_micros.is_some();
    // Timer-driven routine reads (`system.diagnostics` at 20 Hz) are most of
    // the traffic and their successes are not logged: skip building their
    // response trees and the correlation lookup.
    if requests.is_empty()
        || (!verbose
            && requests
                .iter()
                .all(|(_, request)| is_routine_read_rpc(&request.method))
            && !any_response_error(responses))
    {
        return Vec::new();
    }
    // The optional `requestId` correlation member is not part of the typed
    // request; read it from the same (already validated) payload, in order.
    let correlation_ids = frame
        .get(4..)
        .and_then(|payload| serde_json::from_slice::<serde_json::Value>(payload).ok())
        .map(|payload| audiorouter_protocol::diagnostics::payload_correlation_ids(&payload))
        .unwrap_or_default();
    let requests = requests
        .into_iter()
        .map(|(index, request)| (request, correlation_ids.get(index).cloned().flatten()))
        .collect::<Vec<_>>();
    // A batch shares one dispatch; its duration is reported per frame.
    let duration_ms = verbose_duration_micros.map(|micros| micros as f64 / 1000.0);
    let response_values = responses
        .iter()
        .filter_map(|frame| audiorouter_protocol::decode_frame::<serde_json::Value>(frame).ok())
        .collect::<Vec<_>>();
    requests.into_iter().map(|(request, request_id)| {
        let response = response_values.iter().find(|response| response.get("id") == request.id.as_ref());
        let error_code = response.and_then(|value| value.pointer("/error/code")).cloned();
        let error_kind = response
            .and_then(|value| value.pointer("/error/data/code"))
            .and_then(serde_json::Value::as_str)
            // Any stable camelCase code (invalidRoot, storageFailure…), bounded so
            // free-form text never enters the log. A fixed list dropped most codes.
            .filter(|kind| is_stable_error_code(kind))
            .map(str::to_owned);
        let state = response.and_then(|value| value.get("result")).map(|result| if request.method == "devices.list" { device_inventory_log_summary(result) } else if request.method == "graph.commit" { graph_activation_log_summary(result) } else { serde_json::json!({
            "revision": result.get("revision"),
            "nodes": result.get("nodes").and_then(serde_json::Value::as_array).map(Vec::len),
            "edges": result.get("edges").and_then(serde_json::Value::as_array).map(Vec::len),
            "state": result.get("state"),
            "generation": result.get("generation"),
        }) });
        let method = request.method.chars().take(96).collect::<String>();
        let detail = response.and_then(|value| value.get("error")).map(rpc_failure_log_summary);
        let error_kind = detail.as_ref().and_then(|detail| detail.get("kind")).cloned().or_else(|| error_kind.map(serde_json::Value::String));
        let mut record = serde_json::json!({ "timeUnixMs": now_ms, "processId": std::process::id(), "version": env!("CARGO_PKG_VERSION"), "buildId": option_env!("AUDIOROUTER_BUILD_ID").unwrap_or("development"), "requestId": request_id, "method": method, "outcome": if error_code.is_some() { "error" } else { "ok" }, "errorCode": error_code, "errorKind": error_kind, "detail": detail, "summary": state });
        if let Some(duration_ms) = duration_ms {
            record["durationMs"] = serde_json::json!(duration_ms);
            record["verbose"] = serde_json::json!(true);
        }
        record
    }).filter(|record| verbose || record["outcome"] == "error" || !record["method"].as_str().is_some_and(is_routine_read_rpc)).collect()
}

/// Whether a response frame may carry an error. Reads only the `error`
/// member: the result payload is skipped without allocating a tree. A frame
/// of another shape (a batch array, or undecodable) counts as an error so
/// the caller takes the full path.
fn any_response_error(responses: &[Vec<u8>]) -> bool {
    #[derive(serde::Deserialize)]
    struct Outcome {
        #[serde(default)]
        error: Option<serde::de::IgnoredAny>,
    }
    responses.iter().any(|frame| {
        audiorouter_protocol::decode_frame::<Outcome>(frame)
            .map_or(true, |outcome| outcome.error.is_some())
    })
}

pub fn device_inventory_log_summary(result: &serde_json::Value) -> serde_json::Value {
    let items = result
        .as_array()
        .or_else(|| result.get("items").and_then(serde_json::Value::as_array));
    serde_json::json!({
        "deviceCount": items.map(Vec::len),
        "captureCount": items.map(|items| items.iter().filter(|item| item["direction"] == "capture").count()),
        "renderCount": items.map(|items| items.iter().filter(|item| item["direction"] == "render").count()),
        "inactiveCount": items.map(|items| items.iter().filter(|item| matches!(item["state"].as_str(), Some("disabled" | "unplugged" | "notPresent"))).count()),
        "hasMore": result.get("nextCursor").is_some_and(|cursor| !cursor.is_null()),
    })
}

#[cfg(test)]
fn log_entry_for_test(method: &str) -> BackendLogRecord {
    BackendLogRecord::Rpc(BackendLogEntry {
        frame: audiorouter_protocol::encode_frame(
            &serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}}),
        )
        .unwrap(),
        responses: Vec::new(),
        now_ms: 1,
        verbose: false,
        duration_micros: 0,
    })
}

/// RES-11: one record that panics while it is written must not end the
/// logger thread, because every later record would then be dropped silently
/// for the life of the process.
#[test]
fn a_panic_while_writing_one_record_keeps_later_records_logged() {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<BackendLogRecord>(8);
    for method in ["first.ok", "poison.record", "later.one", "later.two"] {
        sender.send(log_entry_for_test(method)).unwrap();
    }
    drop(sender);
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let panics = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (thread_written, thread_panics) = (written.clone(), panics.clone());
    let thread = std::thread::spawn(move || {
        run_backend_log_records(
            receiver,
            |record| {
                let BackendLogRecord::Rpc(entry) = record else {
                    return;
                };
                let request: serde_json::Value =
                    audiorouter_protocol::decode_frame(&entry.frame).unwrap();
                let method = request["method"].as_str().unwrap().to_owned();
                if method == "poison.record" {
                    panic!("injected writer panic");
                }
                thread_written.lock().unwrap().push(method);
            },
            || {
                thread_panics.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            },
        )
    });
    // The thread must end normally, not by the injected panic.
    thread.join().expect("the log thread survives a panic");
    assert_eq!(
        *written.lock().unwrap(),
        ["first.ok", "later.one", "later.two"]
    );
    assert_eq!(panics.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn the_panic_marker_names_the_event_and_carries_no_request_data() {
    let record = backend_log_panic_record();
    assert_eq!(record["event"], "backendLogWriterPanic");
    assert_eq!(record["outcome"], "error");
    assert!(record["timeUnixMs"].as_u64().is_some());
    assert_eq!(record.as_object().unwrap().len(), 4);
}

#[test]
fn failure_logs_preserve_audio_context_and_reject_unbounded_private_fields() {
    let summary = rpc_failure_log_summary(
        &serde_json::json!({"code":-32000,"message":"private device path","data":{"code":"deviceInvalidated","operation":"inventory.openPropertyStore","hresult":3758096907_u32,"retryable":true,"remediation":"private token"}}),
    );
    assert_eq!(summary["operation"], "inventory.openPropertyStore");
    assert_eq!(summary["hresultHex"], "0xE000020B");
    assert_eq!(summary["kind"], "deviceInvalidated");
    assert!(!summary.to_string().contains("private"));
    assert_eq!(
        rpc_failure_log_summary(&serde_json::json!({
            "code": -32602,
            "data": {"code": "sessionNotStopped"}
        }))["guidance"],
        "Stop the named session, then commit the graph again."
    );
    let hostile = rpc_failure_log_summary(
        &serde_json::json!({"code":{},"data":{"code":"private".repeat(50000),"operation":"private path","hresult":{"audio":"secret"},"retryable":"token"}}),
    );
    assert_eq!(hostile["kind"], serde_json::Value::Null);
    assert_eq!(hostile["operation"], serde_json::Value::Null);
    assert_eq!(hostile["hresult"], serde_json::Value::Null);
    assert!(hostile.to_string().len() < 256);
}

#[test]
fn refusal_logs_keep_codes_and_numbers_but_no_text_or_card_names() {
    let summary = rpc_failure_log_summary(&serde_json::json!({
        "code": -32602,
        "message": "\"My private mic\" has 9 inputs",
        "data": {"code": "invalidRequest", "reasons": [
            {"code": "tooManyMixerInputs", "nodeIds": ["private-card"], "limit": 8, "actual": 9,
             "message": "\"My private mic\" has 9 inputs", "fix": "private fix"},
            {"code": "Not A Code With Spaces private", "limit": 1},
            {"code": "noOutput", "limit": "private", "actual": 99999999999_u64},
        ]}
    }));
    assert_eq!(
        summary["refusals"],
        serde_json::json!([
            {"code": "tooManyMixerInputs", "limit": 8, "actual": 9},
            {"code": "noOutput", "limit": null, "actual": null},
        ])
    );
    assert!(!summary.to_string().contains("private"));
    let many = rpc_failure_log_summary(&serde_json::json!({
        "data": {"reasons": (0..50).map(|_| serde_json::json!({"code": "noOutput"})).collect::<Vec<_>>()}
    }));
    assert_eq!(
        many["refusals"].as_array().unwrap().len(),
        MAX_LOGGED_REFUSALS
    );
    assert!(
        rpc_failure_log_summary(&serde_json::json!({"data": {"code": "x"}}))
            .get("refusals")
            .is_none()
    );
}

#[test]
fn backend_logger_thread_writes_commits_and_skips_routine_read_successes() {
    let directory = std::env::temp_dir().join(format!(
        "audiorouter-backend-log-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let frame = |method: &str| {
        audiorouter_protocol::encode_frame(
            &serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}}),
        )
        .unwrap()
    };
    let ok = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"revision":3,"nodes":[],"edges":[]}}),
    )
    .unwrap();
    let failed = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"private"}}),
    )
    .unwrap();
    let (sender, handle) = spawn_backend_rpc_logger(directory.clone()).unwrap();
    for (method, response) in [
        ("graph.commit", &ok),
        ("system.diagnostics", &ok),
        ("system.diagnostics", &failed),
    ] {
        sender
            .send(BackendLogRecord::Rpc(BackendLogEntry {
                frame: frame(method),
                responses: vec![response.clone()],
                now_ms: 1,
                verbose: false,
                duration_micros: 0,
            }))
            .unwrap();
    }
    // A health record goes through the same thread and file.
    let mut health = AudioHealthInterval::default();
    let slow = frame("devices.list");
    health.request(&slow, std::time::Duration::from_millis(30));
    health.request(
        &frame("system.diagnostics"),
        std::time::Duration::from_millis(1),
    );
    let start = std::time::Instant::now();
    health.pass(start, std::time::Duration::from_millis(2), true);
    health.pass(
        start + std::time::Duration::from_millis(40),
        std::time::Duration::ZERO,
        true,
    );
    sender
        .send(BackendLogRecord::Health(
            health.take_record(serde_json::json!({ "pumpErrors": 0 })),
        ))
        .unwrap();
    drop(sender);
    handle.join().unwrap();
    let log = std::fs::read_to_string(directory.join("backend.jsonl")).unwrap();
    let lines = log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(lines.len(), 3, "{log}");
    assert_eq!(lines[0]["method"], "graph.commit");
    assert_eq!(lines[1]["method"], "system.diagnostics");
    assert_eq!(lines[1]["outcome"], "error");
    assert_eq!(lines[2]["event"], "audioHealth");
    assert_eq!(
        lines[2]["slowRequests"], 1,
        "only requests over a late gap count"
    );
    assert_eq!(lines[2]["slowestRequestMethod"], "devices.list");
    assert_eq!(lines[2]["slowestRequestMs"], 30.0);
    assert_eq!(lines[2]["maxPassGapMs"], 40.0);
    assert_eq!(lines[2]["maxPassMs"], 2.0);
    assert_eq!(lines[2]["plane"]["pumpErrors"], 0);
    assert!(!log.contains("private"));
    // The next interval starts empty.
    assert_eq!(health.take_record(serde_json::json!({}))["slowRequests"], 0);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn backend_log_records_carry_only_valid_correlation_ids() {
    let request = |request_id: serde_json::Value| {
        audiorouter_protocol::encode_frame(&serde_json::json!({
            "jsonrpc": "2.0", "id": 9, "method": "graph.commit", "params": {"path": "C:\\private"},
            "requestId": request_id,
        }))
        .unwrap()
    };
    let ok = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":9,"result":{"revision":4}}),
    )
    .unwrap();
    let records = backend_rpc_log_records(
        &request(serde_json::json!("K7Q2M9XD")),
        std::slice::from_ref(&ok),
        1,
        None,
    );
    assert_eq!(records[0]["requestId"], "K7Q2M9XD");
    assert!(records[0].get("durationMs").is_none());
    for hostile in [
        serde_json::json!("has space"),
        serde_json::json!("x".repeat(33)),
        serde_json::json!({"nested": "C:\\private"}),
    ] {
        let records =
            backend_rpc_log_records(&request(hostile), std::slice::from_ref(&ok), 1, None);
        assert_eq!(records[0]["requestId"], serde_json::Value::Null);
        assert!(!records[0].to_string().contains("private"));
    }
    let batch = audiorouter_protocol::encode_frame(&serde_json::json!([
        {"jsonrpc":"2.0","id":1,"method":"nativeEndpoints.pump","requestId":"PUMP"},
        {"jsonrpc":"2.0","id":2,"method":"graph.commit","requestId":"SECOND"},
    ]))
    .unwrap();
    let response = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":2,"result":{"revision":5}}),
    )
    .unwrap();
    let records = backend_rpc_log_records(&batch, &[response], 1, None);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["requestId"], "SECOND");
}

#[test]
fn verbose_backend_logs_add_routine_reads_and_durations() {
    let request = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":3,"method":"system.diagnostics","requestId":"POLL-1"}),
    )
    .unwrap();
    let ok = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":3,"result":{"state":"running"}}),
    )
    .unwrap();
    assert!(backend_rpc_log_records(&request, std::slice::from_ref(&ok), 1, None).is_empty());
    let records = backend_rpc_log_records(&request, &[ok], 1, Some(1_500));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["method"], "system.diagnostics");
    assert_eq!(records[0]["requestId"], "POLL-1");
    assert_eq!(records[0]["durationMs"], 1.5);
    assert_eq!(records[0]["verbose"], true);
    // Native pumps stay out even in verbose mode.
    let pump = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":4,"method":"nativeEndpoints.pump"}),
    )
    .unwrap();
    assert!(backend_rpc_log_records(&pump, &[], 1, Some(10)).is_empty());
}

#[test]
fn polled_read_successes_stay_out_of_the_backend_log() {
    // 0.0.16 field logs: these polls filled backend.jsonl (5 MB) in 22
    // minutes because only system.diagnostics and events.subscribe were
    // skipped.
    let frame = |method: &str| {
        audiorouter_protocol::encode_frame(
            &serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":{}}),
        )
        .unwrap()
    };
    let ok = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":1,"result":{}}),
    )
    .unwrap();
    let failed = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"denied"}}),
    )
    .unwrap();
    for method in [
        "meters.levels",
        "sessions.summary",
        "recorders.list",
        "virtualCable.status",
        "status.get",
    ] {
        let request = frame(method);
        assert!(
            backend_rpc_log_records(&request, std::slice::from_ref(&ok), 1, None).is_empty(),
            "{method} success was logged"
        );
        assert_eq!(
            backend_rpc_log_records(&request, std::slice::from_ref(&failed), 1, None).len(),
            1,
            "{method} failure was not logged"
        );
        assert_eq!(
            backend_rpc_log_records(&request, std::slice::from_ref(&ok), 1, Some(10)).len(),
            1,
            "{method} success was not logged in verbose mode"
        );
    }
    // State changes, and the reads that follow user actions, are logged.
    for method in [
        "graph.commit",
        "sessions.get",
        "sessions.list",
        "devices.list",
    ] {
        assert_eq!(
            backend_rpc_log_records(&frame(method), std::slice::from_ref(&ok), 1, None).len(),
            1,
            "{method} success was not logged"
        );
    }
}

#[test]
fn device_logs_show_counts_without_names_and_event_errors_remain_visible() {
    let summary = device_inventory_log_summary(
        &serde_json::json!({"items":[{"direction":"capture","state":"active","name":"private mic"},{"direction":"render","state":"unplugged","id":"private id"}],"nextCursor":"private cursor"}),
    );
    assert_eq!(summary["deviceCount"], 2);
    assert_eq!(summary["captureCount"], 1);
    assert_eq!(summary["inactiveCount"], 1);
    assert_eq!(summary["hasMore"], true);
    assert!(!summary.to_string().contains("private"));
    let request = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":4,"method":"events.subscribe","params":{}}),
    )
    .unwrap();
    let ok = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":4,"result":{}}),
    )
    .unwrap();
    assert!(backend_rpc_log_records(&request, &[ok], 1, None).is_empty());
    let error = audiorouter_protocol::encode_frame(&serde_json::json!({"jsonrpc":"2.0","id":4,"error":{"code":-32000,"data":{"code":"resyncRequired"}}})).unwrap();
    assert_eq!(
        backend_rpc_log_records(&request, &[error], 1, None)[0]["errorKind"],
        "resyncRequired"
    );
}

#[test]
fn plugin_scan_failures_log_their_code_but_never_free_text() {
    let request = audiorouter_protocol::encode_frame(
        &serde_json::json!({"jsonrpc":"2.0","id":5,"method":"plugins.scan","params":{"directory":"C:/VST2"}}),
    )
    .unwrap();
    let failure = |code: &str| {
        let frame = audiorouter_protocol::encode_frame(&serde_json::json!({"jsonrpc":"2.0","id":5,"error":{"code":-32000,"message":"InvalidRoot","data":{"code":code}}})).unwrap();
        backend_rpc_log_records(&request, &[frame], 1, None)[0]["errorKind"].clone()
    };
    assert_eq!(failure("invalidRoot"), "invalidRoot");
    assert_eq!(failure("C:/Users/private path"), serde_json::Value::Null);
    assert_eq!(failure(&"a".repeat(49)), serde_json::Value::Null);
    assert_eq!(failure("InvalidRoot"), serde_json::Value::Null);
}

/// Read-only methods are what the window and controllers poll on timers
/// (`meters.levels` about 10 times a second, `sessions.summary`,
/// `recorders.list`, `virtualCable.status`, ...). Their successes would fill
/// a 5 MB log within minutes and rotate out the events a support case needs,
/// so only their failures are logged (verbose mode keeps them). The class
/// comes from the API table, not a list of names: a name list went stale
/// when the window moved to new polls, and 0.0.16 kept only ~30 minutes of
/// backend history. Three reads stay logged: they follow user actions
/// (opening a session, the session list, the device list), not timers, and
/// their records carry the graph and device counts a support case needs.
pub fn is_routine_read_rpc(method: &str) -> bool {
    if matches!(method, "sessions.get" | "sessions.list" | "devices.list") {
        return false;
    }
    audiorouter_domain::API_METHODS.iter().any(|spec| {
        spec.name == method && spec.side_effect == audiorouter_domain::SideEffectClass::ReadOnly
    })
}

fn is_high_frequency_rpc(method: &str) -> bool {
    matches!(
        method,
        "nativeBridges.heartbeat"
            | "nativeEndpoints.pump"
            | "nativeDuplex.pump"
            | "nativeRenderSources.pump"
            | "nativeMultiInputs.pump"
    )
}

fn validate_response_count(responses: usize) -> Result<(), TransportError> {
    if responses == 0 || responses > MAX_SESSION_FRAMES {
        return Err(TransportError::Protocol(
            "response frame count must be between 1 and 500".into(),
        ));
    }
    Ok(())
}

fn checked_io_count(count: u32, remaining: usize) -> Result<usize, TransportError> {
    let count = usize::try_from(count)
        .map_err(|_| TransportError::Protocol("I/O byte count cannot be represented".into()))?;
    if count == 0 {
        return Err(TransportError::UnexpectedEof);
    }
    if count > remaining {
        return Err(TransportError::Protocol(
            "I/O byte count exceeds the remaining buffer".into(),
        ));
    }
    Ok(count)
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for TransportError {}

#[cfg(windows)]
mod windows_pipe {
    use super::{PipeProbe, TransportError, MAX_SESSION_FRAMES};
    use audiorouter_protocol::{decode_frame, encode_frame, MAX_FRAME_BYTES};
    use std::ffi::OsStr;
    use std::iter::once;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_ALREADY_EXISTS, GENERIC_READ, GENERIC_WRITE,
        HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenStatistics, TokenUser, TOKEN_QUERY, TOKEN_STATISTICS, TOKEN_USER,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
        FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
        GetNamedPipeServerProcessId, PeekNamedPipe, SetNamedPipeHandleState, WaitNamedPipeW,
        PIPE_NOWAIT, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::Win32::System::Threading::{
        CreateMutexW, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    fn wide(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(once(0)).collect()
    }

    fn singleton_name(pipe_name: &str, user_sid: &str) -> Vec<u16> {
        let suffix: String = format!("{user_sid}-{pipe_name}")
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() {
                    character
                } else {
                    '_'
                }
            })
            .collect();
        wide(&format!(r"Local\AudioRouter-{suffix}"))
    }

    fn acquire_singleton(pipe_name: &str) -> Result<Handle, TransportError> {
        let name = singleton_name(pipe_name, &current_user_sid()?);
        // SAFETY: `name` is a NUL-terminated UTF-16 buffer alive for the call; no
        // security attributes are passed, so the mutex gets the caller's default
        // ACL. The returned handle is owned by `Handle`.
        let handle =
            unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())) }.map_err(win_error)?;
        // SAFETY: GetLastError only reads this thread's last-error value, which the
        // successful CreateMutexW above set (ERROR_ALREADY_EXISTS for an existing
        // mutex) and nothing has overwritten since.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            drop(Handle(handle));
            return Err(TransportError::Windows(
                "another backend already owns this user pipe".into(),
            ));
        }
        Ok(Handle(handle))
    }

    #[must_use = "the singleton handle must stay alive while serving"]
    pub struct ServerSingleton {
        _connection: Handle,
        _guard: Handle,
        // Drop the mutex last, after every reserved pipe handle is closed.
        _mutex: Handle,
    }

    pub fn acquire_server_singleton(pipe_name: &str) -> Result<ServerSingleton, TransportError> {
        acquire_server_singleton_after_guard(pipe_name, || {})
    }

    /// `after_guard` runs between creating the guard instance and connecting
    /// to it, so a test can place a client there.
    fn acquire_server_singleton_after_guard(
        pipe_name: &str,
        after_guard: impl FnOnce(),
    ) -> Result<ServerSingleton, TransportError> {
        let mutex = acquire_singleton(pipe_name)?;
        // Keep the first instance connected to ourselves for the entire server
        // lifetime. It cannot receive real requests, and prevents a gap between
        // ordinary instances from allowing another process to claim the name.
        let guard = create_pipe(pipe_name, true)?;
        after_guard();
        let connection = claim_guard(&guard, pipe_name)?;
        Ok(ServerSingleton {
            _mutex: mutex,
            _guard: guard,
            _connection: connection,
        })
    }

    /// Connect this process to its own guard instance.
    ///
    /// A client polling for a starting backend can open the guard in the
    /// moment between its creation and this connection. It then holds the
    /// only instance, which never answers, and waiting for a free one would
    /// fail. Disconnect such a client (its one request fails with a pipe
    /// error instead of the whole backend failing to start), listen again
    /// and connect once more. The guard handle stays open throughout, so the
    /// name is never released.
    fn claim_guard(guard: &Handle, pipe_name: &str) -> Result<Handle, TransportError> {
        const ERROR_PIPE_BUSY: i32 = 0x8007_00E7_u32 as i32;
        const ATTEMPTS: usize = 64;
        let name = wide(pipe_name);
        for _ in 0..ATTEMPTS {
            match open_pipe(&name) {
                Ok(handle) => {
                    let mut server_pid = 0;
                    // SAFETY: `handle.0` is the live connected pipe; Windows
                    // writes one process ID into the aligned local.
                    unsafe { GetNamedPipeServerProcessId(handle.0, &mut server_pid) }
                        .map_err(win_error)?;
                    if server_pid != std::process::id() {
                        return Err(TransportError::Windows(
                            "the guard pipe instance belongs to another process".into(),
                        ));
                    }
                    return Ok(handle);
                }
                Err(error) if error.code().0 == ERROR_PIPE_BUSY => {}
                Err(error) => return Err(win_error(error)),
            }
            // SAFETY: `guard.0` is the live server end of the guard instance
            // created by the caller; disconnecting ends only the stray client.
            unsafe { DisconnectNamedPipe(guard.0) }.map_err(win_error)?;
            listen_without_blocking(guard)?;
        }
        Err(TransportError::Windows(
            "other clients kept taking the guard pipe instance".into(),
        ))
    }

    /// Put a disconnected server instance back into the listening state.
    /// `ConnectNamedPipe` blocks in wait mode until a client arrives, so the
    /// call is made in no-wait mode, which returns at once.
    fn listen_without_blocking(instance: &Handle) -> Result<(), TransportError> {
        const ERROR_PIPE_CONNECTED: i32 = 0x8007_0217_u32 as i32;
        const ERROR_PIPE_LISTENING: i32 = 0x8007_0218_u32 as i32;
        let no_wait = PIPE_READMODE_BYTE | PIPE_NOWAIT;
        // SAFETY: `instance.0` is a live server pipe handle; the mode is a
        // live local read during the call.
        unsafe { SetNamedPipeHandleState(instance.0, Some(&no_wait), None, None) }
            .map_err(win_error)?;
        // SAFETY: as above; in no-wait mode the call returns immediately and
        // no OVERLAPPED structure is needed.
        let listened = unsafe { ConnectNamedPipe(instance.0, None) };
        let wait = PIPE_READMODE_BYTE | PIPE_WAIT;
        // SAFETY: as above, restoring the mode the instance was created with.
        unsafe { SetNamedPipeHandleState(instance.0, Some(&wait), None, None) }
            .map_err(win_error)?;
        match listened {
            Ok(()) => Ok(()),
            Err(error) if matches!(error.code().0, ERROR_PIPE_LISTENING | ERROR_PIPE_CONNECTED) => {
                Ok(())
            }
            Err(error) => Err(win_error(error)),
        }
    }

    /// Open one client handle to `name` (NUL-terminated UTF-16), without
    /// waiting for a free instance.
    fn open_pipe(name: &[u16]) -> windows::core::Result<Handle> {
        // SAFETY: `name` is NUL-terminated and outlives the call; the
        // returned handle is owned by the `Handle` wrapper.
        unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
        }
        .map(Handle)
    }

    fn check_name(name: &str) -> Result<(), TransportError> {
        if !name.starts_with(r"\\.\pipe\") || name.len() <= 9 || name.contains('\0') {
            Err(TransportError::InvalidPipeName)
        } else {
            Ok(())
        }
    }

    fn win_error(error: impl std::fmt::Display) -> TransportError {
        TransportError::Windows(error.to_string())
    }

    fn token_user_sid_string(token: HANDLE) -> Result<String, TransportError> {
        let mut required = 0;
        // SAFETY: a size query: no buffer is passed, so the call only writes the
        // required length into the live local `required`. `token` is a valid
        // TOKEN_QUERY handle owned by the caller.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut required) };
        if required == 0 {
            return Err(TransportError::Windows(
                "token user information size was zero".into(),
            ));
        }
        let mut buffer = vec![0u8; required as usize];
        // SAFETY: `buffer` is a live allocation of exactly `buffer.len()` bytes, the
        // length passed, so Windows writes within it; `required` is a live local.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                buffer.len() as u32,
                &mut required,
            )
        }
        .map_err(win_error)?;
        if buffer.len() < std::mem::size_of::<TOKEN_USER>() {
            return Err(TransportError::Windows(
                "token user information was truncated".into(),
            ));
        }
        // SAFETY: the successful call above wrote a TOKEN_USER at the start of
        // `buffer`, which is at least that large. A Vec<u8> is only 1-byte aligned,
        // so the header is copied out unaligned instead of referenced in place. Its
        // SID pointer points into `buffer`, which outlives every use below.
        let user = unsafe { std::ptr::read_unaligned(buffer.as_ptr().cast::<TOKEN_USER>()) };
        let mut string_sid = windows::core::PWSTR::null();
        // SAFETY: `user.User.Sid` points into the live `buffer`; the call writes a
        // LocalAlloc string pointer into the live local `string_sid`, freed below.
        unsafe { ConvertSidToStringSidW(user.User.Sid, &mut string_sid) }.map_err(win_error)?;
        if string_sid.is_null() {
            return Err(TransportError::Windows(
                "Windows returned a null SID string".into(),
            ));
        }
        // SAFETY: `string_sid` is the non-null, NUL-terminated string the successful
        // conversion returned; the scan stops at that terminator and the slice
        // covers only the characters before it. It is freed only after this copy.
        let text = unsafe {
            let mut length = 0;
            while *string_sid.0.add(length) != 0 {
                length += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(string_sid.0, length))
        };
        // SAFETY: `string_sid` was allocated by ConvertSidToStringSidW with
        // LocalAlloc, is no longer referenced, and is freed exactly once.
        unsafe { LocalFree(Some(HLOCAL(string_sid.0.cast()))) };
        Ok(text)
    }

    pub fn client_user_sid(client_process_id: u32) -> Result<String, TransportError> {
        // SAFETY: OpenProcess takes only integer arguments; the returned handle is
        // owned by `Handle` and closed by its `Drop`.
        let process =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, client_process_id) }
                .map_err(win_error)?;
        let process = Handle(process);
        let mut token = INVALID_HANDLE_VALUE;
        // SAFETY: `process.0` is the valid handle opened above; `token` is a live
        // local that receives a new handle, owned by `Handle` below.
        unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.map_err(win_error)?;
        let token = Handle(token);
        token_user_sid_string(token.0)
    }

    pub fn current_user_sid() -> Result<String, TransportError> {
        client_user_sid(std::process::id())
    }

    struct SecurityDescriptor(windows::Win32::Security::PSECURITY_DESCRIPTOR);
    impl Drop for SecurityDescriptor {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                // SAFETY: the descriptor was allocated with LocalAlloc by
                // ConvertStringSecurityDescriptorToSecurityDescriptorW, is owned only by
                // this wrapper, and is freed exactly once.
                unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
            }
        }
    }

    fn owner_only_security() -> Result<SecurityDescriptor, TransportError> {
        let mut descriptor = windows::Win32::Security::PSECURITY_DESCRIPTOR(std::ptr::null_mut());
        // SAFETY: the SDDL literal is a static NUL-terminated wide string and
        // `descriptor` is a live local; the allocated descriptor it receives is
        // owned by `SecurityDescriptor` below.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                windows::core::w!("D:P(A;;GA;;;OW)"),
                1,
                std::ptr::addr_of_mut!(descriptor),
                None,
            )
        }
        .map_err(win_error)?;
        Ok(SecurityDescriptor(descriptor))
    }

    /// Compare the connected client process token's user SID with this process.
    /// This is a same-user check, not a replacement for a restrictive pipe ACL.
    pub fn client_is_same_user(client_process_id: u32) -> Result<bool, TransportError> {
        // SAFETY: OpenProcess takes only integer arguments; the returned handle is
        // owned by `Handle` and closed by its `Drop`.
        let process =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, client_process_id) }
                .map_err(win_error)?;
        let process = Handle(process);
        let mut client_token = INVALID_HANDLE_VALUE;
        // SAFETY: `process.0` is the valid handle opened above; `client_token` is a
        // live local that receives a new handle, owned by `Handle` below.
        unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut client_token) }
            .map_err(win_error)?;
        let client_token = Handle(client_token);

        // SAFETY: OpenProcess takes only integer arguments; the returned handle is
        // owned by `Handle` and closed by its `Drop`.
        let current_process =
            unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, std::process::id()) }
                .map_err(win_error)?;
        let current_process = Handle(current_process);
        let mut current_token = INVALID_HANDLE_VALUE;
        // SAFETY: `current_process.0` is the valid handle opened above;
        // `current_token` is a live local that receives a new handle, owned below.
        unsafe { OpenProcessToken(current_process.0, TOKEN_QUERY, &mut current_token) }
            .map_err(win_error)?;
        let current_token = Handle(current_token);

        Ok(
            token_user_sid_string(client_token.0)? == token_user_sid_string(current_token.0)?
                && token_logon(client_token.0)? == token_logon(current_token.0)?,
        )
    }

    fn token_logon(token: HANDLE) -> Result<(u32, i32), TransportError> {
        let mut statistics = TOKEN_STATISTICS::default();
        let mut required = 0;
        // SAFETY: token is an owned TOKEN_QUERY handle; the live, aligned
        // TOKEN_STATISTICS buffer has exactly the size passed to Windows.
        unsafe {
            GetTokenInformation(
                token,
                TokenStatistics,
                Some(std::ptr::addr_of_mut!(statistics).cast()),
                std::mem::size_of::<TOKEN_STATISTICS>() as u32,
                &mut required,
            )
        }
        .map_err(win_error)?;
        Ok((
            statistics.AuthenticationId.LowPart,
            statistics.AuthenticationId.HighPart,
        ))
    }

    struct Handle(HANDLE);
    // SAFETY: a kernel handle is a process-wide value, valid on any thread. The
    // wrapper owns it exclusively and closes it once, so moving it to another
    // thread (the pipe I/O thread) cannot create shared or double ownership.
    unsafe impl Send for Handle {}
    impl Drop for Handle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && !self.0.is_invalid() {
                // SAFETY: the handle is valid (checked just above) and owned only by this
                // wrapper; it is closed exactly once.
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    fn read_exact(handle: HANDLE, mut output: &mut [u8]) -> Result<(), TransportError> {
        while !output.is_empty() {
            let mut count = 0;
            // SAFETY: `handle` is a valid, synchronous (non-overlapped) pipe handle owned
            // by the caller; `output` is a live writable slice whose length bounds the
            // read, and `count` is a live local.
            unsafe { ReadFile(handle, Some(output), Some(&mut count), None) }.map_err(win_error)?;
            let count = super::checked_io_count(count, output.len())?;
            output = &mut output[count..];
        }
        Ok(())
    }

    fn write_all(handle: HANDLE, mut input: &[u8]) -> Result<(), TransportError> {
        while !input.is_empty() {
            let mut count = 0;
            // SAFETY: `handle` is a valid, synchronous (non-overlapped) pipe handle owned
            // by the caller; `input` is a live slice whose length bounds the write, and
            // `count` is a live local.
            unsafe { WriteFile(handle, Some(input), Some(&mut count), None) }.map_err(win_error)?;
            let count = super::checked_io_count(count, input.len())?;
            input = &input[count..];
        }
        Ok(())
    }

    fn read_frame(handle: HANDLE) -> Result<Vec<u8>, TransportError> {
        read_frame_with(handle, read_exact)
    }

    fn read_frame_with(
        handle: HANDLE,
        mut read: impl FnMut(HANDLE, &mut [u8]) -> Result<(), TransportError>,
    ) -> Result<Vec<u8>, TransportError> {
        let mut header = [0u8; 4];
        read(handle, &mut header)?;
        let length = u32::from_le_bytes(header) as usize;
        if length > MAX_FRAME_BYTES {
            return Err(TransportError::Protocol("frame exceeds maximum".into()));
        }
        let mut frame = Vec::with_capacity(4 + length);
        frame.extend_from_slice(&header);
        frame.resize(4 + length, 0);
        read(handle, &mut frame[4..])?;
        Ok(frame)
    }

    /// Longest a one-request connection may take to deliver its frame.
    /// Clients write the whole frame right after connecting; a stalled
    /// same-user client used to hold its pipe instance (with four of them,
    /// every instance) until it disconnected (review 2026-11-01, P3-1).
    pub(crate) const PIPE_REQUEST_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
    /// How long a reader yields before it sleeps between empty checks, so a
    /// request written just after the connection is read without a sleep's
    /// delay.
    const PIPE_YIELD_WINDOW: std::time::Duration = std::time::Duration::from_millis(2);

    /// [`read_exact`] that fails at `deadline`. Synchronous pipes have no read
    /// timeout, so it reads only bytes the pipe already holds
    /// (`PeekNamedPipe`), never blocking in `ReadFile`.
    fn read_exact_by(
        handle: HANDLE,
        mut output: &mut [u8],
        deadline: std::time::Instant,
    ) -> Result<(), TransportError> {
        let mut empty_since = None;
        while !output.is_empty() {
            if std::time::Instant::now() >= deadline {
                return Err(TransportError::Protocol(
                    "pipe frame deadline exceeded".into(),
                ));
            }
            let mut available = 0_u32;
            // SAFETY: `handle` is a valid connected pipe handle owned by the caller.
            // No buffer is passed, so nothing is copied; the call writes one u32
            // into the live local `available`.
            unsafe { PeekNamedPipe(handle, None, 0, None, Some(&mut available), None) }
                .map_err(win_error)?;
            if available == 0 {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return Err(TransportError::Protocol(
                        "request frame did not arrive in time".into(),
                    ));
                }
                if now.duration_since(*empty_since.get_or_insert(now)) < PIPE_YIELD_WINDOW {
                    std::thread::yield_now();
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                continue;
            }
            empty_since = None;
            let take = output.len().min(available as usize);
            // The pipe holds at least `take` bytes, so this read cannot block.
            read_exact(handle, &mut output[..take])?;
            output = &mut output[take..];
        }
        Ok(())
    }

    /// Pipe instances one server may hold open at once. The production backend
    /// accepts on this many I/O threads so the window, tray, HTTP adapter and
    /// MCP do not queue behind each other's connection; requests are still
    /// dispatched one at a time by the control thread. Every instance of a
    /// name must be created with the same value.
    pub const SERVER_PIPE_INSTANCES: u32 = 4;

    fn create_pipe(name: &str, first: bool) -> Result<Handle, TransportError> {
        check_name(name)?;
        let name = wide(name);
        let security = owner_only_security()?;
        let attributes = windows::Win32::Security::SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<windows::Win32::Security::SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: security.0 .0,
            bInheritHandle: false.into(),
        };
        // SAFETY: `name` is a NUL-terminated UTF-16 buffer and `attributes` points to
        // the live owner-only descriptor in `security`; both outlive this call. The
        // returned handle is checked below and then owned by `Handle`.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX
                    | if first {
                        FILE_FLAG_FIRST_PIPE_INSTANCE
                    } else {
                        Default::default()
                    },
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                SERVER_PIPE_INSTANCES + 1,
                (MAX_FRAME_BYTES + 4) as u32,
                (MAX_FRAME_BYTES + 4) as u32,
                0,
                Some(&attributes),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
            return Err(win_error(windows::core::Error::from_thread()));
        }
        Ok(Handle(handle))
    }

    fn accept_client(name: &str) -> Result<(Handle, u32), TransportError> {
        let handle = create_pipe(name, false)?;
        // SAFETY: `handle.0` is the valid pipe handle created above in synchronous
        // mode, so no OVERLAPPED structure is needed.
        if let Err(error) = unsafe { ConnectNamedPipe(handle.0, None) } {
            if error.code().0 != 0x8007_0217u32 as i32 {
                return Err(win_error(error));
            }
        }
        let mut client_process_id = 0;
        // SAFETY: `handle.0` is the connected pipe handle; the call writes one u32
        // into the live local `client_process_id`.
        unsafe { GetNamedPipeClientProcessId(handle.0, &mut client_process_id) }
            .map_err(win_error)?;
        if client_process_id == 0 {
            return Err(TransportError::Windows(
                "named pipe returned no client process ID".into(),
            ));
        }
        if !client_is_same_user(client_process_id)? {
            return Err(TransportError::Windows(
                "named pipe client is not the server user".into(),
            ));
        }
        Ok((handle, client_process_id))
    }

    /// Serve exactly one framed request, then disconnect and close the pipe.
    /// The pipe is created with an owner-only ACL and the client SID is checked
    /// before its request is read. Production callers should still review the
    /// deployment account/service model and authorization scopes.
    pub fn serve_once<F>(name: &str, handler: F) -> Result<(), TransportError>
    where
        F: FnOnce(&[u8]) -> Result<Vec<u8>, TransportError>,
    {
        serve_once_with_client(name, |_, frame| handler(frame))
    }

    /// Serve one request and provide the connected client's Windows process ID.
    /// The process ID is an identity input, not authentication by itself; callers
    /// must still validate the process token/SID before allowing sensitive methods.
    pub fn serve_once_with_client<F>(name: &str, handler: F) -> Result<(), TransportError>
    where
        F: FnOnce(u32, &[u8]) -> Result<Vec<u8>, TransportError>,
    {
        serve_once_with_client_optional(name, |client_pid, frame| {
            handler(client_pid, frame).map(Some)
        })
    }

    /// Serve one request where `None` means JSON-RPC notification/no response.
    pub fn serve_once_with_client_optional<F>(name: &str, handler: F) -> Result<(), TransportError>
    where
        F: FnOnce(u32, &[u8]) -> Result<Option<Vec<u8>>, TransportError>,
    {
        let (handle, client_process_id) = accept_client(name)?;
        let deadline = std::time::Instant::now() + PIPE_REQUEST_DEADLINE;
        let request = read_frame_with(handle.0, |handle, output| {
            read_exact_by(handle, output, deadline)
        })?;
        if let Some(response) = handler(client_process_id, &request)? {
            write_all(handle.0, &response)?;
            // SAFETY: `handle.0` is the valid connected pipe handle owned by `handle`.
            unsafe { FlushFileBuffers(handle.0) }.map_err(win_error)?;
        }
        // SAFETY: `handle.0` is still owned by `handle`, which closes it afterwards.
        let _ = unsafe { DisconnectNamedPipe(handle.0) };
        Ok(())
    }

    /// Serve a bounded persistent client session. The same authenticated pipe
    /// connection may carry `frames` requests; it is disconnected afterward so
    /// ownership and shutdown remain deterministic for callers and tests.
    pub fn serve_session<F>(name: &str, frames: usize, mut handler: F) -> Result<(), TransportError>
    where
        F: FnMut(u32, &[u8]) -> Result<Option<Vec<u8>>, TransportError>,
    {
        if frames == 0 || frames > MAX_SESSION_FRAMES {
            return Err(TransportError::Protocol(
                "session frame count must be between 1 and 500".into(),
            ));
        }
        let (handle, client_process_id) = accept_client(name)?;
        for _ in 0..frames {
            let request = read_frame(handle.0)?;
            if let Some(response) = handler(client_process_id, &request)? {
                write_all(handle.0, &response)?;
                // SAFETY: `handle.0` is the valid connected pipe handle owned by `handle`.
                unsafe { FlushFileBuffers(handle.0) }.map_err(win_error)?;
            }
        }
        // SAFETY: `handle.0` is still owned by `handle`, which closes it afterwards.
        let _ = unsafe { DisconnectNamedPipe(handle.0) };
        Ok(())
    }

    /// Serve a fixed number of sequential authenticated connections.
    /// A bounded loop makes lifecycle tests deterministic; a production daemon
    /// can own the outer restart/shutdown policy around `serve_once_with_client`.
    pub fn serve_connections<F>(
        name: &str,
        connections: usize,
        mut handler: F,
    ) -> Result<(), TransportError>
    where
        F: FnMut(u32, &[u8]) -> Result<Vec<u8>, TransportError>,
    {
        let _singleton = acquire_server_singleton(name)?;
        for _ in 0..connections {
            serve_once_with_client(name, |client_pid, frame| handler(client_pid, frame))?;
        }
        Ok(())
    }

    /// Longest wait for a busy pipe (every server instance serving another
    /// client) for a caller that gave no timeout of its own. This covers
    /// bursts from the window, tray, HTTP workers and MCP at once. A caller
    /// with a response timeout waits for an instance within that timeout
    /// instead (`round_trip_with_timeout`): the control thread runs one
    /// request at a time and a bundle export or import holds it for seconds,
    /// during which the four instances fill up with waiting clients.
    const PIPE_BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
    /// Longest wait for a pipe that does not exist yet. Kept short so callers
    /// learn quickly that no backend is running.
    const PIPE_MISSING_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

    /// Open a client connection to `name` (NUL-terminated UTF-16), waiting at
    /// most [`PIPE_BUSY_WAIT`] for a free server instance.
    fn connect_client(name: &[u16]) -> Result<Handle, TransportError> {
        connect_client_waiting(name, PIPE_BUSY_WAIT)
    }

    /// Open a client connection, waiting at most `busy_wait` for a free server
    /// instance (a missing pipe still gets only [`PIPE_MISSING_WAIT`]).
    fn connect_client_waiting(
        name: &[u16],
        busy_wait: std::time::Duration,
    ) -> Result<Handle, TransportError> {
        const ERROR_FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
        const ERROR_PIPE_BUSY: i32 = 0x8007_00E7_u32 as i32;
        let started = std::time::Instant::now();
        loop {
            let error = match open_pipe(name) {
                Ok(handle) => {
                    let mut server_pid = 0;
                    // SAFETY: handle is the live connected pipe; Windows writes
                    // one process ID into the aligned local before any payload.
                    unsafe { GetNamedPipeServerProcessId(handle.0, &mut server_pid) }
                        .map_err(win_error)?;
                    if server_pid == 0 || !client_is_same_user(server_pid)? {
                        return Err(TransportError::Windows(
                            "pipe server is not this Windows user and logon".into(),
                        ));
                    }
                    return Ok(handle);
                }
                Err(error) => error,
            };
            let elapsed = started.elapsed();
            match error.code().0 {
                ERROR_PIPE_BUSY if elapsed < busy_wait => {
                    let remaining = (busy_wait - elapsed).as_millis().clamp(1, 50) as u32;
                    // SAFETY: as above; this only waits for a free instance.
                    let _ = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), remaining) };
                }
                ERROR_FILE_NOT_FOUND if elapsed < PIPE_MISSING_WAIT => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                ERROR_PIPE_BUSY | ERROR_FILE_NOT_FOUND => {
                    return Err(TransportError::Windows(
                        "timed out waiting for a free named-pipe instance".into(),
                    ))
                }
                _ => return Err(win_error(error)),
            }
        }
    }

    /// Find out whether a server owns the pipe `name`, without sending a
    /// request and without waiting for a free instance.
    ///
    /// A busy pipe (`ERROR_PIPE_BUSY`: every instance is serving a client)
    /// has an owner and is reported as [`PipeProbe::Busy`]. Only a pipe that
    /// stays missing (`ERROR_FILE_NOT_FOUND`) for [`PIPE_MISSING_WAIT`] is
    /// [`PipeProbe::Missing`]; that short wait covers a backend that is
    /// creating its pipe at this moment. A pipe whose server belongs to
    /// another Windows user is an error, as for every other client call.
    pub fn probe_pipe(name: &str) -> Result<PipeProbe, TransportError> {
        const ERROR_FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
        const ERROR_PIPE_BUSY: i32 = 0x8007_00E7_u32 as i32;
        check_name(name)?;
        let name = wide(name);
        let started = std::time::Instant::now();
        loop {
            match open_pipe(&name) {
                Ok(handle) => {
                    let mut server_pid = 0;
                    // SAFETY: handle is the live connected pipe; Windows writes
                    // one process ID into the aligned local before any payload.
                    unsafe { GetNamedPipeServerProcessId(handle.0, &mut server_pid) }
                        .map_err(win_error)?;
                    if server_pid == 0 || !client_is_same_user(server_pid)? {
                        return Err(TransportError::Windows(
                            "pipe server is not this Windows user and logon".into(),
                        ));
                    }
                    // Dropping the handle closes this connection without a
                    // request; the server's I/O thread sees the client leave.
                    return Ok(PipeProbe::Available);
                }
                Err(error) => match error.code().0 {
                    ERROR_PIPE_BUSY => return Ok(PipeProbe::Busy),
                    ERROR_FILE_NOT_FOUND if started.elapsed() < PIPE_MISSING_WAIT => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    ERROR_FILE_NOT_FOUND => return Ok(PipeProbe::Missing),
                    _ => return Err(win_error(error)),
                },
            }
        }
    }

    /// Connect to a local named pipe and exchange one framed message.
    pub fn round_trip(name: &str, request: &[u8]) -> Result<Vec<u8>, TransportError> {
        round_trip_with_timeout(name, request, std::time::Duration::from_secs(60))
    }

    /// Bound the whole exchange by `timeout`, including a peer that drips
    /// partial bytes. The client owns the only reader of this synchronous pipe
    /// handle. The wait for a free server instance comes out of the same
    /// budget, so a request sent while other clients queue behind a long
    /// request is served when its turn comes instead of failing after a fixed
    /// two seconds, and still never takes longer than `timeout` in all.
    pub fn round_trip_with_timeout(
        name: &str,
        request: &[u8],
        timeout: std::time::Duration,
    ) -> Result<Vec<u8>, TransportError> {
        if timeout.is_zero() || timeout > std::time::Duration::from_secs(300) {
            return Err(TransportError::Protocol(
                "pipe response timeout is out of bounds".into(),
            ));
        }
        check_name(name)?;
        if request.len() < 4 || request.len() > MAX_FRAME_BYTES + 4 {
            return Err(TransportError::Protocol("invalid request frame".into()));
        }
        let name = wide(name);
        let deadline = std::time::Instant::now() + timeout;
        let handle = connect_client_waiting(&name, timeout)?;
        write_all(handle.0, request)?;
        read_frame_with(handle.0, |handle, output| {
            read_exact_by(handle, output, deadline)
        })
    }

    /// Exchange one request frame and read exactly `responses` response frames.
    pub fn round_trip_many(
        name: &str,
        request: &[u8],
        responses: usize,
    ) -> Result<Vec<Vec<u8>>, TransportError> {
        super::validate_response_count(responses)?;
        check_name(name)?;
        if request.len() < 4 || request.len() > MAX_FRAME_BYTES + 4 {
            return Err(TransportError::Protocol("invalid request frame".into()));
        }
        let name = wide(name);
        let handle = connect_client(&name)?;
        write_all(handle.0, request)?;
        (0..responses).map(|_| read_frame(handle.0)).collect()
    }

    /// Exchange the same framed request repeatedly over one authenticated
    /// connection. This is a deterministic transport primitive for exercising
    /// subscription/reconnect lifetimes; callers can encode distinct frames
    /// with `round_trip_many` or a higher-level client protocol.
    pub fn round_trip_session(
        name: &str,
        request: &[u8],
        frames: usize,
    ) -> Result<Vec<Vec<u8>>, TransportError> {
        if frames == 0 || frames > MAX_SESSION_FRAMES {
            return Err(TransportError::Protocol(
                "session frame count must be between 1 and 500".into(),
            ));
        }
        let requests = vec![request; frames];
        round_trip_session_many(name, &requests)
    }

    /// Exchange distinct framed requests over one authenticated connection.
    /// The request count is bounded so a caller cannot hold a pipe forever.
    pub fn round_trip_session_many(
        name: &str,
        requests: &[&[u8]],
    ) -> Result<Vec<Vec<u8>>, TransportError> {
        if requests.is_empty() || requests.len() > MAX_SESSION_FRAMES {
            return Err(TransportError::Protocol(
                "session frame count must be between 1 and 500".into(),
            ));
        }
        check_name(name)?;
        for request in requests {
            if request.len() < 4 || request.len() > MAX_FRAME_BYTES + 4 {
                return Err(TransportError::Protocol("invalid request frame".into()));
            }
        }
        let name = wide(name);
        let handle = connect_client(&name)?;
        let mut responses = Vec::with_capacity(requests.len());
        for request in requests {
            write_all(handle.0, request)?;
            responses.push(read_frame(handle.0)?);
        }
        Ok(responses)
    }

    /// Send a notification frame and close after the server has received it.
    pub fn send_oneway(name: &str, request: &[u8]) -> Result<(), TransportError> {
        check_name(name)?;
        if request.len() < 4 || request.len() > MAX_FRAME_BYTES + 4 {
            return Err(TransportError::Protocol("invalid request frame".into()));
        }
        let name = wide(name);
        let handle = connect_client(&name)?;
        write_all(handle.0, request)
    }

    pub fn echo_handler(frame: &[u8]) -> Result<Vec<u8>, TransportError> {
        decode_frame::<serde_json::Value>(frame)
            .map_err(|e| TransportError::Protocol(e.to_string()))?;
        encode_frame(&serde_json::json!({"ok": true}))
            .map_err(|e| TransportError::Protocol(e.to_string()))
    }

    #[cfg(test)]
    mod security_tests {
        use super::*;

        #[test]
        fn first_instance_refuses_a_squatted_pipe_and_guard_holds_the_name() {
            let name = format!(
                r"\\.\pipe\audiorouter-first-instance-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let squatter = create_pipe(&name, false).unwrap();
            assert!(
                create_pipe(&name, true).is_err(),
                "must not join a pre-existing pipe"
            );
            assert!(acquire_server_singleton(&name).is_err());
            drop(squatter);
            let guard = acquire_server_singleton(&name).unwrap();
            assert!(
                create_pipe(&name, true).is_err(),
                "guard reserves the name between requests"
            );
            drop(guard);
            assert!(
                create_pipe(&name, true).is_ok(),
                "clean shutdown releases the name"
            );
        }

        /// CI run 45122522886: a client polling for a starting backend opened
        /// the guard instance before the server connected to it. The server
        /// then waited for a free instance, gave up after two seconds and
        /// never served, and the client sat on an instance nobody answers.
        #[test]
        fn a_client_that_opens_the_guard_first_is_disconnected_and_the_server_starts() {
            let name = format!(
                r"\\.\pipe\audiorouter-guard-claim-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            );
            let wide_name = wide(&name);
            let mut early_client = None;
            let started = std::time::Instant::now();
            let singleton = acquire_server_singleton_after_guard(&name, || {
                // SAFETY: `wide_name` is NUL-terminated and outlives the call;
                // the returned handle is owned by `Handle`.
                let handle = unsafe {
                    CreateFileW(
                        PCWSTR(wide_name.as_ptr()),
                        (GENERIC_READ | GENERIC_WRITE).0,
                        FILE_SHARE_NONE,
                        None,
                        OPEN_EXISTING,
                        Default::default(),
                        None,
                    )
                }
                .expect("the guard instance accepts a client before it is claimed");
                early_client = Some(Handle(handle));
            })
            .expect("the server must still start");
            assert!(
                started.elapsed() < std::time::Duration::from_secs(1),
                "claiming the guard must not wait for a free instance ({:?})",
                started.elapsed()
            );
            let early_client = early_client.unwrap();
            let mut written = 0;
            // SAFETY: `early_client.0` is a live pipe handle; the buffer and
            // the count are live locals for the duration of the call.
            let write = unsafe { WriteFile(early_client.0, Some(b"x"), Some(&mut written), None) };
            assert!(
                write.is_err(),
                "the early client must be disconnected, not left on a silent instance"
            );
            // The served instances still work beside the claimed guard.
            let server_name = name.clone();
            let server = std::thread::spawn(move || {
                serve_once_with_client(&server_name, |_, frame| echo_handler(frame))
            });
            let request = encode_frame(&serde_json::json!({"ping": true})).unwrap();
            let reply = round_trip(&name, &request).expect("a later client is served");
            assert_eq!(
                decode_frame::<serde_json::Value>(&reply).unwrap(),
                serde_json::json!({"ok": true})
            );
            server.join().unwrap().unwrap();
            drop(singleton);
        }

        #[test]
        fn peer_check_requires_the_same_user_and_logon() {
            assert!(client_is_same_user(std::process::id()).unwrap());
            assert!(
                client_is_same_user(0).is_err(),
                "an unqueryable identity must fail closed"
            );
        }
    }
}

#[cfg(windows)]
pub use windows_pipe::{
    acquire_server_singleton, client_is_same_user, client_user_sid, current_user_sid, echo_handler,
    probe_pipe, round_trip, round_trip_many, round_trip_session, round_trip_session_many,
    round_trip_with_timeout, send_oneway, serve_connections, serve_once, serve_once_with_client,
    serve_once_with_client_optional, serve_session, ServerSingleton, SERVER_PIPE_INSTANCES,
};

#[cfg(windows)]
pub fn serve_control_connections(
    name: &str,
    connections: usize,
    mut plane: audiorouter_control::ControlPlane,
    grant: audiorouter_control::ClientGrant,
) -> Result<(), TransportError> {
    let _singleton = acquire_server_singleton(name)?;
    for _ in 0..connections {
        serve_once_with_client_optional(name, |client_pid, frame| {
            let client_id = client_user_sid(client_pid)?;
            dispatch_control_frame(&mut plane, &grant, client_pid, &client_id, frame)
        })?;
    }
    Ok(())
}

#[cfg(windows)]
/// Serve a bounded number of authenticated persistent sessions. Each session
/// accepts a fixed number of framed requests before disconnecting, preserving
/// control-plane state across reconnects without introducing an unbounded
/// daemon loop.
pub fn serve_control_sessions(
    name: &str,
    sessions: usize,
    frames_per_session: usize,
    mut plane: audiorouter_control::ControlPlane,
    grant: audiorouter_control::ClientGrant,
) -> Result<(), TransportError> {
    let _singleton = acquire_server_singleton(name)?;
    for _ in 0..sessions {
        serve_session(name, frames_per_session, |client_pid, frame| {
            let client_id = client_user_sid(client_pid)?;
            dispatch_control_frame(&mut plane, &grant, client_pid, &client_id, frame)
        })?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn serve_control_connections_as_role(
    name: &str,
    connections: usize,
    plane: audiorouter_control::ControlPlane,
    role: audiorouter_control::ClientRole,
) -> Result<(), TransportError> {
    serve_control_connections(
        name,
        connections,
        plane,
        audiorouter_control::ClientGrant::for_role(role),
    )
}

#[cfg(windows)]
pub fn serve_control_connections_for_current_user(
    name: &str,
    connections: usize,
    plane: audiorouter_control::ControlPlane,
) -> Result<(), TransportError> {
    let sid = current_user_sid()?;
    let grant = plane
        .grant_for_client(&sid)
        .map_err(|error| TransportError::Protocol(format!("enrollment lookup failed: {error:?}")))?
        .ok_or_else(|| TransportError::Windows("current user is not enrolled".into()))?;
    serve_control_connections(name, connections, plane, grant)
}

#[cfg(windows)]
/// Serve authenticated control connections for the lifetime of the hosting
/// process. Unlike the bounded acceptance helper, this is the production
/// backend path; the named-pipe singleton and the control plane remain owned
/// until the process exits or the pipe reports a terminal error.
pub fn serve_control_connections_forever_for_current_user(
    name: &str,
    plane: audiorouter_control::ControlPlane,
) -> Result<(), TransportError> {
    let sid = current_user_sid()?;
    let grant = plane
        .grant_for_client(&sid)
        .map_err(|error| TransportError::Protocol(format!("enrollment lookup failed: {error:?}")))?
        .ok_or_else(|| TransportError::Windows("current user is not enrolled".into()))?;
    serve_control_connections_forever_with_grant(name, plane, grant)
}

/// Interval between backend audio service passes. Well below the common
/// 10 ms WASAPI shared-mode engine period, so a pass is never the reason a
/// render buffer empties; each pass only drains what is already available.
pub const AUDIO_SERVICE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(1);

#[cfg(windows)]
/// One received control frame handed from the pipe I/O thread to the thread
/// that owns the control plane.
struct ControlFrame {
    /// The client's user SID, resolved on the I/O thread so the control
    /// thread does no token lookup per request (review 2026-11-01, P3-1).
    client_id: String,
    client_pid: u32,
    frame: Vec<u8>,
    reply: std::sync::mpsc::SyncSender<Result<Option<Vec<u8>>, TransportError>>,
}

#[cfg(windows)]
/// Serve the current-user pipe with an explicitly selected process grant.
/// The grant is not persisted; callers must perform any durable enrollment
/// checks before entering this lifetime-serving loop.
///
/// The production backend loop. The control plane stays on the calling
/// thread (it owns thread-affine COM objects), while a separate I/O thread
/// accepts pipe clients and forwards each frame here.
///
/// Between requests this thread pumps every running native worker at
/// [`AUDIO_SERVICE_INTERVAL`]. Prepared native workers only advance when
/// pumped; before this loop owned pumping, the UI pumped them with RPCs, so a
/// throttled WebView timer (minimized or occluded window) or a slow request
/// starved the render buffers and produced audible crackling. UI pump
/// requests remain valid and report diagnostics, but continuity no longer
/// depends on them.
pub fn serve_control_connections_forever_with_grant(
    name: &str,
    plane: audiorouter_control::ControlPlane,
    grant: audiorouter_control::ClientGrant,
) -> Result<(), TransportError> {
    serve_control_connections_forever_observed(name, plane, grant, None)
}

/// Numeric phase timings for native continuity qualification. No client data.
#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
pub struct AudioServicePassTiming {
    pub elapsed: std::time::Duration,
    pub wait: std::time::Duration,
    pub dispatch: std::time::Duration,
    pub service: std::time::Duration,
    pub recorder_drain_micros: u64,
    pub running: bool,
}

/// Internal qualification seam; this is not an application API. The observer
/// must use a bounded channel: full or disconnected channels drop samples.
/// Reporting occurs after pumping, never in a DSP callback. Production uses
/// `None`, so no timing probe runs unless explicitly supplied by a harness.
#[cfg(windows)]
pub fn serve_control_connections_forever_observed(
    name: &str,
    mut plane: audiorouter_control::ControlPlane,
    grant: audiorouter_control::ClientGrant,
    observer: Option<std::sync::mpsc::SyncSender<AudioServicePassTiming>>,
) -> Result<(), TransportError> {
    let _singleton = acquire_server_singleton(name)?;
    let (io, received) = spawn_control_io(name)?;
    let (_scheduling, _capabilities) = audiorouter_windows_audio::AudioServiceThreadGuard::enter();
    plane.mark_audio_service_started();
    // A panic in dispatch or in an audio service pass must end this serve call
    // with an error the caller's supervisor can restart, never leave the
    // process alive with no control backend (2026-10-05 resume defect).
    let served = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        serve_control_plane_frames(&mut plane, &grant, &received, observer.as_ref())
    }));
    match served {
        // Every I/O thread has ended (the receiver disconnected).
        Ok(()) => io.join(),
        Err(_) => {
            drop(received);
            stop_control_io(name, io);
            Err(TransportError::Protocol("control plane panicked".into()))
        }
    }
}

/// The pipe I/O threads (one per pipe instance) and their shared stop flag.
#[cfg(windows)]
struct ControlIo {
    threads: Vec<std::thread::JoinHandle<Result<(), TransportError>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(windows)]
impl ControlIo {
    /// Wait for every I/O thread; the first failure is the serve result.
    fn join(self) -> Result<(), TransportError> {
        let mut result = Ok(());
        for thread in self.threads {
            let outcome = thread.join().unwrap_or_else(|_| {
                Err(TransportError::Protocol(
                    "control I/O thread panicked".into(),
                ))
            });
            if result.is_ok() {
                result = outcome;
            }
        }
        result
    }
}

/// Consecutive connection failures after which an I/O thread gives up. Only
/// a persistent fault (the pipe can no longer be created) reaches it; one
/// client that disconnects early or fails the same-user check does not.
#[cfg(windows)]
const MAX_CONSECUTIVE_PIPE_FAILURES: u32 = 50;

/// Start one pipe I/O thread per server instance. Each accepts clients and
/// forwards every frame to the returned receiver, waiting for the control
/// plane's reply, so requests are still handled one at a time. A failed
/// connection is dropped and the thread keeps serving; the threads end when
/// the control plane stops (the stop flag, or a closed receiver).
#[cfg(windows)]
fn spawn_control_io(
    name: &str,
) -> Result<(ControlIo, std::sync::mpsc::Receiver<ControlFrame>), TransportError> {
    use std::sync::atomic::Ordering;
    let (frames, received) = std::sync::mpsc::sync_channel::<ControlFrame>(0);
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut threads = Vec::new();
    for index in 0..SERVER_PIPE_INSTANCES {
        let io_name = name.to_owned();
        let frames = frames.clone();
        let stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name(format!("audiorouter-control-io-{index}"))
            .spawn(move || -> Result<(), TransportError> {
                let mut failures = 0_u32;
                while !stop.load(Ordering::Acquire) {
                    let served = serve_once_with_client_optional(&io_name, |client_pid, frame| {
                        let (reply, response) = std::sync::mpsc::sync_channel(1);
                        let stopped = || {
                            stop.store(true, Ordering::Release);
                            TransportError::Protocol("control plane stopped".into())
                        };
                        let client_id = client_user_sid(client_pid)?;
                        frames
                            .send(ControlFrame {
                                client_id,
                                client_pid,
                                frame: frame.to_vec(),
                                reply,
                            })
                            .map_err(|_| stopped())?;
                        response.recv().map_err(|_| stopped())?
                    });
                    match served {
                        Ok(()) => failures = 0,
                        Err(_) if stop.load(Ordering::Acquire) => break,
                        Err(error) => {
                            failures += 1;
                            if failures >= MAX_CONSECUTIVE_PIPE_FAILURES {
                                return Err(error);
                            }
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                    }
                }
                Ok(())
            })
            .map_err(|error| TransportError::Windows(format!("control I/O thread: {error}")))?;
        threads.push(thread);
    }
    Ok((ControlIo { threads, stop }, received))
}

/// Wake the I/O threads after the control plane stopped, so they release
/// their pipe instances before a restarted server creates new ones. Threads
/// usually block accepting a client; a connection of our own reaches each
/// one. Bounded: an unresponsive thread is left detached rather than hanging
/// the supervisor.
#[cfg(windows)]
fn stop_control_io(name: &str, io: ControlIo) {
    io.stop.store(true, std::sync::atomic::Ordering::Release);
    let mut threads = io.threads;
    for _ in 0..50 {
        let (finished, running): (Vec<_>, Vec<_>) =
            threads.into_iter().partition(|thread| thread.is_finished());
        for thread in finished {
            let _ = thread.join();
        }
        if running.is_empty() {
            return;
        }
        threads = running;
        for _ in 0..threads.len() {
            let _ = send_oneway(name, &0_u32.to_le_bytes());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The control-plane side of [`serve_control_connections_forever_observed`]:
/// dispatch received frames and pump native audio between them. Returns when
/// the I/O thread has stopped.
#[cfg(windows)]
fn serve_control_plane_frames(
    plane: &mut audiorouter_control::ControlPlane,
    grant: &audiorouter_control::ClientGrant,
    received: &std::sync::mpsc::Receiver<ControlFrame>,
    observer: Option<&std::sync::mpsc::SyncSender<AudioServicePassTiming>>,
) {
    let origin = std::time::Instant::now();
    // Periodic `audioHealth` records: where audio was lost on a long run.
    let mut health = AudioHealthInterval::default();
    let mut next_health = origin + AUDIO_HEALTH_LOG_INTERVAL;
    loop {
        let wait_start = observer.as_ref().map(|_| std::time::Instant::now());
        let mut dispatch = std::time::Duration::ZERO;
        let wait;
        match received.recv_timeout(AUDIO_SERVICE_INTERVAL) {
            Ok(request) => {
                wait = wait_start.map(|start| start.elapsed()).unwrap_or_default();
                let dispatch_start = std::time::Instant::now();
                let result = dispatch_control_frame(
                    plane,
                    grant,
                    request.client_pid,
                    &request.client_id,
                    &request.frame,
                );
                let _ = request.reply.send(result);
                dispatch = dispatch_start.elapsed();
                health.request(&request.frame, dispatch);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                wait = wait_start.map(|start| start.elapsed()).unwrap_or_default();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let service_start = std::time::Instant::now();
        let running = plane.service_running_native_audio(service_start) != 0;
        health.pass(service_start, service_start.elapsed(), running);
        if service_start >= next_health {
            next_health = service_start + AUDIO_HEALTH_LOG_INTERVAL;
            match plane.audio_health() {
                Some(plane_health) => log_audio_health(health.take_record(plane_health)),
                None => health = AudioHealthInterval::default(),
            }
        }
        if let Some(observer) = observer {
            let _ = observer.try_send(AudioServicePassTiming {
                elapsed: service_start.saturating_duration_since(origin),
                wait,
                dispatch,
                service: service_start.elapsed(),
                recorder_drain_micros: plane.audio_service_stats().recorder_drain_micros,
                running,
            });
        }
    }
}

/// The identity a forwarded request is budgeted under. Only the hosting
/// process may name an adapter (anything else keeps its own identity), and
/// only known adapter names are accepted, so the suffix cannot be forged or
/// grow without bound.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn adapter_client_id(
    in_process: bool,
    adapter: Option<&str>,
    client_id: &str,
) -> String {
    match adapter {
        Some("http") if in_process => format!("{client_id}/http"),
        _ => client_id.to_owned(),
    }
}

#[cfg(windows)]
fn dispatch_control_frame(
    plane: &mut audiorouter_control::ControlPlane,
    grant: &audiorouter_control::ClientGrant,
    client_pid: u32,
    client_id: &str,
    frame: &[u8],
) -> Result<Option<Vec<u8>>, TransportError> {
    let started = std::time::Instant::now();
    let payload: serde_json::Value = audiorouter_protocol::decode_frame(frame)
        .map_err(|error| TransportError::Protocol(error.to_string()))?;
    if let Some(request) = payload.get("desktopMcpVerification") {
        // A refusal never falls through to public dispatch or tears down
        // the listener. Send a fixed reply so persistent clients can also
        // finish the current request instead of waiting for a notification.
        let reply = match mcp_verification::dispatch(plane, client_pid, request) {
            Ok(reply) => reply,
            Err(_) => audiorouter_protocol::encode_frame(
                &serde_json::json!({"error": "desktop MCP verification unavailable"}),
            )
            .map_err(|error| TransportError::Protocol(error.to_string()))?,
        };
        return Ok(Some(reply));
    }
    let (frame, identity, caller_grant, mcp_list_sessions) =
        if payload.get("pipeClient").is_some() || payload.get("payload").is_some() {
            let client = &payload["pipeClient"];
            let identity = client["id"].as_str().unwrap_or_default();
            let authenticated = client["token"]
                .as_str()
                .is_some_and(|token| client_credentials::verify(identity, token));
            let caller_grant = if authenticated {
                plane
                    .grant_for_client(identity)
                    .map_err(|_| TransportError::Protocol("client enrollment unavailable".into()))?
                    .unwrap_or_default()
            } else {
                audiorouter_control::ClientGrant::default()
            };
            let frame = audiorouter_protocol::encode_frame(&payload["payload"])
                .map_err(|error| TransportError::Protocol(error.to_string()))?;
            let mcp_list_sessions = authenticated
                && payload["mcpListSessions"] == true
                && payload["payload"]["method"] == "sessions.list";
            (frame, identity.to_owned(), caller_grant, mcp_list_sessions)
        } else {
            // Only calls originating in the hosting process may use its desktop
            // grant. An external raw pipe request never inherits that authority.
            let caller_grant = if client_pid == std::process::id() {
                grant.clone()
            } else {
                // OS-user identity is not a third-party client enrollment. Legacy
                // raw callers may discover the backend, but may never mutate it.
                audiorouter_control::ClientGrant::read_only()
            };
            // The shell's HTTP adapter forwards with the window's grant and
            // names itself, so a busy controller gets its own rate budget and
            // idempotency scope instead of consuming the window's.
            let identity = adapter_client_id(
                client_pid == std::process::id(),
                payload.get("adapter").and_then(serde_json::Value::as_str),
                client_id,
            );
            (frame.to_vec(), identity, caller_grant, false)
        };
    let responses = plane
        .dispatch_frame_authorized_for_client(&frame, &identity, &caller_grant)
        .map_err(|error| TransportError::Protocol(error.to_string()))?;
    if mcp_list_sessions && plane.awaits_mcp_list_sessions(&identity, std::time::Instant::now()) {
        if let [response] = &responses[..] {
            if audiorouter_protocol::decode_frame::<audiorouter_protocol::JsonRpcResponse>(response)
                .is_ok_and(|reply| reply.error.is_none() && reply.result.is_some())
            {
                plane.note_mcp_list_sessions(&identity, std::time::Instant::now());
            }
        }
    }
    // Only the window state and a duration are read here; the logger thread
    // does all parsing and file I/O.
    let verbose =
        plane.verbose_diagnostics_active(audiorouter_protocol::diagnostics::unix_time_ms());
    log_backend_rpc(&frame, &responses, verbose, started.elapsed());
    if responses.is_empty() {
        Ok(None)
    } else {
        let total = responses.iter().map(Vec::len).sum();
        let mut combined = Vec::with_capacity(total);
        for response in responses {
            combined.extend_from_slice(&response);
        }
        Ok(Some(combined))
    }
}

#[cfg(not(windows))]
pub fn serve_control_sessions(
    _: &str,
    _: usize,
    _: usize,
    _: audiorouter_control::ControlPlane,
    _: audiorouter_control::ClientGrant,
) -> Result<(), TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn probe_pipe(_: &str) -> Result<PipeProbe, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn round_trip(_: &str, _: &[u8]) -> Result<Vec<u8>, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_once<F>(_: &str, _: F) -> Result<(), TransportError>
where
    F: FnOnce(&[u8]) -> Result<Vec<u8>, TransportError>,
{
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_once_with_client_optional<F>(_: &str, _: F) -> Result<(), TransportError>
where
    F: FnOnce(u32, &[u8]) -> Result<Option<Vec<u8>>, TransportError>,
{
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn send_oneway(_: &str, _: &[u8]) -> Result<(), TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn round_trip_with_timeout(
    _: &str,
    _: &[u8],
    _: std::time::Duration,
) -> Result<Vec<u8>, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn round_trip_many(
    _: &str,
    _: &[u8],
    responses: usize,
) -> Result<Vec<Vec<u8>>, TransportError> {
    validate_response_count(responses)?;
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn round_trip_session(_: &str, _: &[u8], _: usize) -> Result<Vec<Vec<u8>>, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn round_trip_session_many(_: &str, _: &[&[u8]]) -> Result<Vec<Vec<u8>>, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_session<F>(_: &str, _: usize, _: F) -> Result<(), TransportError>
where
    F: FnMut(u32, &[u8]) -> Result<Option<Vec<u8>>, TransportError>,
{
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn client_is_same_user(_: u32) -> Result<bool, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn client_user_sid(_: u32) -> Result<String, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn current_user_sid() -> Result<String, TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_control_connections_for_current_user(
    _: &str,
    _: usize,
    _: audiorouter_control::ControlPlane,
) -> Result<(), TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_control_connections_forever_for_current_user(
    _: &str,
    _: audiorouter_control::ControlPlane,
) -> Result<(), TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_connections<F>(_: &str, _: usize, _: F) -> Result<(), TransportError>
where
    F: FnMut(u32, &[u8]) -> Result<Vec<u8>, TransportError>,
{
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_control_connections(
    _: &str,
    _: usize,
    _: audiorouter_control::ControlPlane,
    _: audiorouter_control::ClientGrant,
) -> Result<(), TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(not(windows))]
pub fn serve_control_connections_as_role(
    _: &str,
    _: usize,
    _: audiorouter_control::ControlPlane,
    _: audiorouter_control::ClientRole,
) -> Result<(), TransportError> {
    Err(TransportError::UnsupportedPlatform)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_hosting_process_can_name_the_http_adapter() {
        use super::adapter_client_id;
        assert_eq!(adapter_client_id(true, Some("http"), "sid"), "sid/http");
        assert_eq!(adapter_client_id(true, None, "sid"), "sid");
        assert_eq!(adapter_client_id(true, Some("other"), "sid"), "sid");
        assert_eq!(adapter_client_id(false, Some("http"), "sid"), "sid");
    }

    use super::*;
    use audiorouter_control::{ClientGrant, ClientRole, ControlPlane};
    use audiorouter_protocol::encode_frame;

    #[test]
    fn backend_diagnostics_keep_method_and_graph_counts_without_rpc_params() {
        let request = encode_frame(&serde_json::json!({
            "jsonrpc":"2.0", "id":7, "method":"sessions.get",
            "params":{"sessionId":"private-session", "secret":"private-value"}
        }))
        .unwrap();
        let response = encode_frame(&serde_json::json!({
            "jsonrpc":"2.0", "id":7,
            "result":{"revision":9, "nodes":[{"id":"one"},{"id":"two"}], "edges":[{"id":"edge"}]}
        }))
        .unwrap();
        let records = backend_rpc_log_records(&request, &[response], 1234, None);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["method"], "sessions.get");
        assert_eq!(records[0]["summary"]["revision"], 9);
        assert_eq!(records[0]["summary"]["nodes"], 2);
        assert_eq!(records[0]["summary"]["edges"], 1);
        assert!(!records[0].to_string().contains("private-value"));
        assert!(!records[0].to_string().contains("private-session"));
    }

    #[test]
    fn backend_diagnostics_keep_safe_error_category_without_error_text() {
        let request = encode_frame(&serde_json::json!({
            "jsonrpc":"2.0", "id":8, "method":"graph.commit",
            "params":{"sessionId":"private-session", "name":"private-name"}
        }))
        .unwrap();
        let response = encode_frame(&serde_json::json!({
            "jsonrpc":"2.0", "id":8,
            "error":{"code":-32001, "message":"permission denied: GraphWrite private-name", "data":{"code":"permissionDenied"}}
        })).unwrap();
        let records = backend_rpc_log_records(&request, &[response], 1234, None);
        assert_eq!(records[0]["outcome"], "error");
        assert_eq!(records[0]["errorCode"], -32001);
        assert_eq!(records[0]["errorKind"], "permissionDenied");
        assert!(!records[0].to_string().contains("private-name"));
        assert!(!records[0].to_string().contains("GraphWrite"));
    }

    #[cfg(windows)]
    #[test]
    fn diagnostic_mutex_serializes_concurrent_log_writers() {
        let name = format!("AudioRouter.TestDiagnostics.{}", std::process::id());
        let first = acquire_diagnostic_mutex(&name).expect("first mutex owner");
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let worker_name = name.clone();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let _second = acquire_diagnostic_mutex(&worker_name).expect("second mutex owner");
            finished_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(finished_rx.try_recv().is_err());
        drop(first);
        finished_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("second writer enters after first releases");
        worker.join().unwrap();
    }

    /// 2026-10-05: a panicking control plane left the I/O thread holding the
    /// only pipe instance, so no restarted server could ever accept again.
    #[cfg(windows)]
    #[test]
    fn stopped_control_plane_releases_the_pipe_for_a_restarted_server() {
        let name = format!(
            r"\\.\pipe\audiorouter-test-io-release-{}",
            std::process::id()
        );
        let (io, received) = spawn_control_io(&name).unwrap();
        // Let the I/O thread block in ConnectNamedPipe, as in production.
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(received);
        stop_control_io(&name, io);
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_once_with_client_optional(&server_name, |_, frame| Ok(Some(frame.to_vec())))
        });
        let request = encode_frame(&serde_json::json!({"ping": true})).unwrap();
        let response = round_trip(&name, &request).expect("restarted server accepts");
        assert_eq!(response, request);
        server.join().unwrap().unwrap();
    }

    /// Answer every forwarded frame with itself after `delay`, as a slow
    /// control plane would, until the I/O threads stop.
    #[cfg(windows)]
    fn echo_control_plane(
        received: std::sync::mpsc::Receiver<ControlFrame>,
        delay: std::time::Duration,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            for request in received {
                std::thread::sleep(delay);
                let _ = request.reply.send(Ok(Some(request.frame)));
            }
        })
    }

    /// 2026-10-07 review P0-2: one pipe instance plus a ~100 ms client budget
    /// made concurrent clients (window, tray, HTTP, MCP) fail at random.
    #[cfg(windows)]
    #[test]
    fn concurrent_clients_all_reach_a_slow_control_plane() {
        let name = format!(
            r"\\.\pipe\audiorouter-test-io-concurrent-{}",
            std::process::id()
        );
        let (io, received) = spawn_control_io(&name).unwrap();
        // Eight clients at 20 ms each is 160 ms of queued work, well past the
        // old 100 ms budget for the last client in line.
        let plane = echo_control_plane(received, std::time::Duration::from_millis(20));
        std::thread::sleep(std::time::Duration::from_millis(100));
        let clients = (0..8)
            .map(|client| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let request = encode_frame(&serde_json::json!({ "client": client })).unwrap();
                    assert_eq!(round_trip(&name, &request).unwrap(), request);
                })
            })
            .collect::<Vec<_>>();
        for client in clients {
            client.join().unwrap();
        }
        stop_control_io(&name, io);
        plane.join().unwrap();
    }

    /// Before 2026-10-07 one bad connection ended the only I/O thread, which
    /// stopped the control plane and restarted the backend.
    #[cfg(windows)]
    #[test]
    fn a_malformed_client_does_not_stop_the_control_io() {
        let name = format!(
            r"\\.\pipe\audiorouter-test-io-malformed-{}",
            std::process::id()
        );
        let (io, received) = spawn_control_io(&name).unwrap();
        let plane = echo_control_plane(received, std::time::Duration::ZERO);
        std::thread::sleep(std::time::Duration::from_millis(100));
        // A length header far beyond the frame limit fails that connection.
        let _ = send_oneway(&name, &[0xff, 0xff, 0xff, 0xff]);
        let request = encode_frame(&serde_json::json!({"after": "malformed"})).unwrap();
        assert_eq!(round_trip(&name, &request).unwrap(), request);
        assert!(io.threads.iter().all(|thread| !thread.is_finished()));
        stop_control_io(&name, io);
        plane.join().unwrap();
    }

    #[test]
    fn checked_io_count_rejects_zero_and_overreported_bytes() {
        assert_eq!(checked_io_count(2, 4).unwrap(), 2);
        assert_eq!(checked_io_count(0, 4), Err(TransportError::UnexpectedEof));
        assert_eq!(
            checked_io_count(5, 4),
            Err(TransportError::Protocol(
                "I/O byte count exceeds the remaining buffer".into()
            ))
        );
    }

    #[test]
    fn rejects_non_pipe_names_without_touching_the_system() {
        let result = round_trip("not-a-pipe", &[]);
        assert_eq!(result, Err(TransportError::InvalidPipeName));
    }

    #[test]
    fn rejects_unbounded_persistent_sessions_before_platform_access() {
        let request = [0, 0, 0, 0];
        assert_eq!(
            round_trip_session("not-a-pipe", &request, MAX_SESSION_FRAMES + 1),
            Err(TransportError::Protocol(
                "session frame count must be between 1 and 500".into()
            ))
        );
        assert_eq!(
            serve_session("not-a-pipe", MAX_SESSION_FRAMES + 1, |_, _| Ok(None)),
            Err(TransportError::Protocol(
                "session frame count must be between 1 and 500".into()
            ))
        );
    }

    #[test]
    fn rejects_unbounded_multi_response_requests_before_platform_access() {
        let request = [0, 0, 0, 0];
        assert_eq!(
            round_trip_many("not-a-pipe", &request, 0),
            Err(TransportError::Protocol(
                "response frame count must be between 1 and 500".into()
            ))
        );
        assert_eq!(
            round_trip_many("not-a-pipe", &request, MAX_SESSION_FRAMES + 1),
            Err(TransportError::Protocol(
                "response frame count must be between 1 and 500".into()
            ))
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_round_trip() {
        let name = format!(r"\\.\pipe\audiorouter-test-{}", std::process::id());
        let request =
            encode_frame(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"system.describe"}))
                .unwrap();
        let server_name = name.clone();
        let server = std::thread::spawn(move || serve_once(&server_name, echo_handler));
        std::thread::sleep(std::time::Duration::from_millis(20));
        let response = match round_trip(&name, &request) {
            Ok(response) => response,
            Err(error) => panic!(
                "client failed: {error:?}; server: {:?}",
                server.join().unwrap()
            ),
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&response[4..]).unwrap()["ok"],
            true
        );
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_dispatches_control_plane_json_rpc() {
        let name = format!(r"\\.\pipe\audiorouter-control-test-{}", std::process::id());
        let request = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "system.describe"
        }))
        .unwrap();
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_control_connections_as_role(
                &server_name,
                1,
                ControlPlane::new("native-test"),
                ClientRole::Observer,
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let response = round_trip(&name, &request).unwrap();
        let response = serde_json::from_slice::<serde_json::Value>(&response[4..]).unwrap();
        assert_eq!(response["id"], 9);
        assert_eq!(response["result"]["protocolVersion"]["major"], 1);
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_applies_grants_before_mutation() {
        let name = format!(r"\\.\pipe\audiorouter-auth-test-{}", std::process::id());
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            let mut plane = ControlPlane::new("native-auth-test");
            serve_once(&server_name, |frame| {
                let responses = plane
                    .dispatch_frame_authorized(frame, &ClientGrant::read_only())
                    .map_err(|error| TransportError::Protocol(error.to_string()))?;
                responses.into_iter().next().ok_or_else(|| {
                    TransportError::Protocol("missing authorization response".into())
                })
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let request = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "graph.commit"
        }))
        .unwrap();
        let response = round_trip(&name, &request).unwrap();
        let response = serde_json::from_slice::<serde_json::Value>(&response[4..]).unwrap();
        assert_eq!(response["error"]["code"], -32001);
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_notification_has_no_response_and_does_not_block() {
        let name = format!(
            r"\\.\pipe\audiorouter-notification-test-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_once_with_client_optional(&server_name, |_, frame| {
                let message = audiorouter_protocol::decode_rpc_frame(frame)
                    .map_err(|error| TransportError::Protocol(error.to_string()))?;
                assert!(
                    matches!(message, audiorouter_protocol::RpcMessage::Single(request) if request.is_notification())
                );
                Ok(None)
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let request = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "system.describe"
        }))
        .unwrap();
        send_oneway(&name, &request).unwrap();
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_preserves_all_batch_responses() {
        let name = format!(r"\\.\pipe\audiorouter-batch-test-{}", std::process::id());
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_control_connections(
                &server_name,
                1,
                ControlPlane::new("native-batch-test"),
                ClientGrant::read_only(),
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let request = encode_frame(&serde_json::json!([
            {"jsonrpc":"2.0","id":21,"method":"system.describe"},
            {"jsonrpc":"2.0","id":22,"method":"graph.commit"}
        ]))
        .unwrap();
        let responses = round_trip_many(&name, &request, 2).unwrap();
        assert_eq!(responses.len(), 2);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&responses[0][4..]).unwrap()["id"],
            21
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&responses[1][4..]).unwrap()["id"],
            22
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&responses[1][4..]).unwrap()["error"]
                ["code"],
            -32001
        );
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_rejects_oversized_frame_before_dispatch() {
        let name = format!(
            r"\\.\pipe\audiorouter-oversized-test-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_control_connections(
                &server_name,
                1,
                ControlPlane::new("native-oversized-test"),
                ClientGrant::read_only(),
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let request = ((audiorouter_protocol::MAX_FRAME_BYTES as u32) + 1)
            .to_le_bytes()
            .to_vec();
        let result = round_trip(&name, &request);
        assert!(result.is_err());
        let server_result = server.join().unwrap();
        assert!(matches!(server_result, Err(TransportError::Protocol(_))));
    }

    /// A frame written in pieces still arrives; a client that stops after
    /// part of a frame is dropped at the deadline instead of holding the pipe
    /// instance until it disconnects (review 2026-11-01, P3-1).
    #[cfg(windows)]
    #[test]
    fn native_pipe_drops_a_stalled_client_at_the_request_deadline() {
        use std::io::Write;
        let name = format!(r"\\.\pipe\audiorouter-stall-test-{}", std::process::id());
        let open = |name: &str| loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(name)
            {
                Ok(pipe) => break pipe,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        };
        let request =
            encode_frame(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"status.get"}))
                .unwrap();
        let server_name = name.clone();
        let server = std::thread::spawn(move || serve_once(&server_name, echo_handler));
        let mut pipe = open(&name);
        for part in request.chunks(5) {
            pipe.write_all(part).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // The server flushes its reply, which waits for this read.
        let mut header = [0u8; 4];
        std::io::Read::read_exact(&mut pipe, &mut header).unwrap();
        let mut reply = vec![0u8; u32::from_le_bytes(header) as usize];
        std::io::Read::read_exact(&mut pipe, &mut reply).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&reply).unwrap(),
            serde_json::json!({"ok": true})
        );
        server.join().unwrap().unwrap();
        drop(pipe);

        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            let started = std::time::Instant::now();
            (serve_once(&server_name, echo_handler), started.elapsed())
        });
        let mut pipe = open(&name);
        pipe.write_all(&request[..6]).unwrap();
        let (result, elapsed) = server.join().unwrap();
        assert!(result.is_err(), "a stalled request fails");
        assert!(
            elapsed >= windows_pipe::PIPE_REQUEST_DEADLINE
                && elapsed
                    < windows_pipe::PIPE_REQUEST_DEADLINE + std::time::Duration::from_secs(2),
            "dropped at the deadline: {elapsed:?}"
        );
        drop(pipe);
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_client_bounds_an_unresponsive_server() {
        let name = format!(
            r"\\.\pipe\audiorouter-response-deadline-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_once(&server_name, |_| {
                std::thread::sleep(std::time::Duration::from_millis(500));
                echo_handler(&[])
            })
        });
        let request = encode_frame(&serde_json::json!({"method": "status.get"})).unwrap();
        let started = std::time::Instant::now();
        let result =
            round_trip_with_timeout(&name, &request, std::time::Duration::from_millis(100));
        assert!(
            matches!(result, Err(TransportError::Protocol(_))),
            "{result:?}"
        );
        assert!(started.elapsed() < std::time::Duration::from_millis(450));
        let _ = server.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_exposes_connected_client_process_id() {
        let name = format!(r"\\.\pipe\audiorouter-peer-test-{}", std::process::id());
        let request =
            encode_frame(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"status.get"}))
                .unwrap();
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_once_with_client(&server_name, |client_pid, frame| {
                assert_eq!(client_pid, std::process::id());
                assert!(client_is_same_user(client_pid).unwrap());
                echo_handler(frame)
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        round_trip(&name, &request).unwrap();
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_binds_current_user_enrollment_to_authenticated_sid() {
        let name = format!(r"\\.\pipe\audiorouter-enrolled-test-{}", std::process::id());
        let sid = current_user_sid().unwrap();
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            let mut plane = ControlPlane::new("native-enrolled-test");
            plane.enroll_client(sid, ClientRole::Observer).unwrap();
            serve_control_connections_for_current_user(&server_name, 1, plane)
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let request = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "system.describe"
        }))
        .unwrap();
        let response = round_trip(&name, &request).unwrap();
        let response = serde_json::from_slice::<serde_json::Value>(&response[4..]).unwrap();
        assert_eq!(response["id"], 31);
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn authenticated_server_accepts_sequential_connections() {
        let name = format!(r"\\.\pipe\audiorouter-loop-test-{}", std::process::id());
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_connections(&server_name, 2, |client_pid, frame| {
                assert!(client_is_same_user(client_pid).unwrap());
                echo_handler(frame)
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        for id in [1, 2] {
            let request = encode_frame(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "status.get"
            }))
            .unwrap();
            round_trip(&name, &request).unwrap();
        }
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_keeps_one_authenticated_session_for_bounded_frames() {
        let name = format!(r"\\.\pipe\audiorouter-session-test-{}", std::process::id());
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_session(&server_name, 2, |client_pid, frame| {
                assert!(client_is_same_user(client_pid).unwrap());
                echo_handler(frame).map(Some)
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let request = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 77,
            "method": "status.get"
        }))
        .unwrap();
        let responses = round_trip_session(&name, &request, 2).unwrap();
        assert_eq!(responses.len(), 2);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&responses[1][4..]).unwrap()["ok"],
            true
        );
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_exchanges_distinct_requests_on_one_authenticated_session() {
        let name = format!(
            r"\\.\pipe\audiorouter-distinct-session-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_session(&server_name, 2, |client_pid, frame| {
                assert!(client_is_same_user(client_pid).unwrap());
                let request = audiorouter_protocol::decode_frame::<serde_json::Value>(frame)
                    .map_err(|error| TransportError::Protocol(error.to_string()))?;
                audiorouter_protocol::encode_frame(&serde_json::json!({
                    "id": request["id"]
                }))
                .map(Some)
                .map_err(|error| TransportError::Protocol(error.to_string()))
            })
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let first = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 101,
            "method": "status.get"
        }))
        .unwrap();
        let second = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 202,
            "method": "system.describe"
        }))
        .unwrap();
        let requests = [first.as_slice(), second.as_slice()];
        let responses = round_trip_session_many(&name, &requests).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&responses[0][4..]).unwrap()["id"],
            101
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&responses[1][4..]).unwrap()["id"],
            202
        );
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_control_session_replays_state_after_a_distinct_mutation_request() {
        let name = format!(
            r"\\.\pipe\audiorouter-control-session-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_control_sessions(
                &server_name,
                1,
                2,
                ControlPlane::new("persistent-control-test"),
                ClientGrant::for_role(ClientRole::Operator),
            )
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let clear = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 301,
            "method": "recovery.clearSafeMode",
            "params": { "idempotencyKey": "transport-clear-1" }
        }))
        .unwrap();
        let subscribe = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 302,
            "method": "events.subscribe",
            "params": { "afterSequence": 0, "categories": ["recovery.safeModeCleared"] }
        }))
        .unwrap();
        let requests = [clear.as_slice(), subscribe.as_slice()];
        let responses = round_trip_session_many(&name, &requests).unwrap();
        let first = serde_json::from_slice::<serde_json::Value>(&responses[0][4..]).unwrap();
        let second = serde_json::from_slice::<serde_json::Value>(&responses[1][4..]).unwrap();
        assert_eq!(first["id"], 301);
        assert_eq!(second["id"], 302);
        assert_eq!(second["result"]["events"].as_array().unwrap().len(), 1);
        assert_eq!(
            second["result"]["events"][0]["category"],
            "recovery.safeModeCleared"
        );
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_backend_is_singleton_per_user_name() {
        let name = format!(
            r"\\.\pipe\audiorouter-singleton-test-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_connections(&server_name, 2, |_, frame| echo_handler(frame))
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let competing = serve_connections(&name, 1, |_, frame| echo_handler(frame));
        assert!(matches!(
            competing,
            Err(TransportError::Windows(message)) if message.contains("already owns")
        ));
        let request = encode_frame(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "status.get"
        }))
        .unwrap();
        round_trip(&name, &request).unwrap();
        round_trip(&name, &request).unwrap();
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_handles_bounded_concurrent_clients() {
        let name = format!(
            r"\\.\pipe\audiorouter-concurrent-test-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_connections(&server_name, 8, |_, frame| echo_handler(frame))
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let clients = (0..8)
            .map(|index| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let request = encode_frame(&serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": index,
                        "method": "status.get"
                    }))
                    .unwrap();
                    let response = round_trip(&name, &request).unwrap();
                    serde_json::from_slice::<serde_json::Value>(&response[4..]).unwrap()
                })
            })
            .collect::<Vec<_>>();
        let responses = clients
            .into_iter()
            .map(|client| client.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(responses.len(), 8);
        assert!(responses.iter().all(|response| response["ok"] == true));
        server.join().unwrap().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn native_pipe_handles_high_volume_concurrent_clients_without_corrupting_frames() {
        const CLIENTS: usize = 32;
        let name = format!(
            r"\\.\pipe\audiorouter-high-volume-test-{}",
            std::process::id()
        );
        let server_name = name.clone();
        let server = std::thread::spawn(move || {
            serve_connections(&server_name, CLIENTS, |_, frame| echo_handler(frame))
        });
        std::thread::sleep(std::time::Duration::from_millis(20));
        let clients = (0..CLIENTS)
            .map(|index| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let request = encode_frame(&serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": index,
                        "method": "system.describe"
                    }))
                    .unwrap();
                    let response = round_trip(&name, &request).unwrap();
                    serde_json::from_slice::<serde_json::Value>(&response[4..]).unwrap()
                })
            })
            .collect::<Vec<_>>();
        let responses = clients
            .into_iter()
            .map(|client| client.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(responses.len(), CLIENTS);
        for response in &responses {
            assert_eq!(response["ok"], true);
        }
        server.join().unwrap().unwrap();
    }
}

#[test]
fn routine_read_successes_skip_the_response_but_errors_still_log() {
    let frame = |value: serde_json::Value| audiorouter_protocol::encode_frame(&value).unwrap();
    let diagnostics = frame(
        serde_json::json!({"jsonrpc":"2.0","id":7,"method":"system.diagnostics","params":{}}),
    );
    let ok = frame(
        serde_json::json!({"jsonrpc":"2.0","id":7,"result":{"nodeTelemetry":[{"nodeId":"n"}]}}),
    );
    let null_error = frame(serde_json::json!({"jsonrpc":"2.0","id":7,"result":{},"error":null}));
    let failed = frame(
        serde_json::json!({"jsonrpc":"2.0","id":7,"error":{"code":-32000,"data":{"code":"unavailable"}}}),
    );
    assert!(any_response_error(std::slice::from_ref(&failed)));
    assert!(!any_response_error(&[ok.clone(), null_error.clone()]));
    assert!(backend_rpc_log_records(&diagnostics, std::slice::from_ref(&ok), 1, None).is_empty());
    assert!(backend_rpc_log_records(&diagnostics, &[null_error], 1, None).is_empty());
    assert_eq!(
        backend_rpc_log_records(&diagnostics, std::slice::from_ref(&failed), 1, None)[0]
            ["errorKind"],
        "unavailable"
    );
    // A batch answers one frame per request: one failure among routine
    // successes takes the full path and logs only that failure.
    let batch = frame(serde_json::json!([
        {"jsonrpc":"2.0","id":1,"method":"system.diagnostics","params":{}},
        {"jsonrpc":"2.0","id":2,"method":"system.diagnostics","params":{}},
    ]));
    let first = frame(serde_json::json!({"jsonrpc":"2.0","id":1,"result":{}}));
    let second = frame(
        serde_json::json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"data":{"code":"unavailable"}}}),
    );
    assert!(backend_rpc_log_records(&batch, std::slice::from_ref(&first), 1, None).is_empty());
    let records = backend_rpc_log_records(&batch, &[first, second], 1, None);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["outcome"], "error");
}

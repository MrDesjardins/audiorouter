#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod tool_guides;

use audiorouter_control::{ClientGrant, ClientRole, ControlPlane};
use audiorouter_domain::{
    Edge, EntityId, Node, NodeKind, PermissionScope, Port, PortDirection, Session,
};
use audiorouter_protocol::{decode_frame, encode_frame, JsonRpcRequest, JsonRpcResponse};
use audiorouter_storage::Storage;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, Runtime, State, WebviewUrl, WebviewWindowBuilder,
};

#[cfg(windows)]
mod api_token;
mod backend_state;
mod backend_supervisor;
mod cowork_plugin;
mod database_recovery;
mod http_accept;
mod http_api;
#[cfg(windows)]
mod instance_windows;
mod keybinds;
mod lan_addresses;
#[cfg(windows)]
mod mcp_tunnel;
#[cfg(windows)]
mod os_transition_windows;
#[cfg(windows)]
mod plugin_editor_windows;
mod process_run;
#[cfg(windows)]
mod session_file_dialog;
mod shell_settings;
mod startup;
mod support_bundle;
mod tray_playback;
mod ui_draft;
mod ui_language;
// In-app MSI update (owner decision 2026-11-30): the Tauri updater plugin
// verifies and installs; `app_update` owns the feed, staging and lifecycle.
mod app_update;
// Inert and superseded: the shipped updater uses the Tauri plugin's manifest
// and minisign verification (`app_update`). Kept only until the owner decides
// whether to delete it; `expect` warns if anything starts calling it.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "superseded inert updater core; the shipped updater is app_update"
    )
)]
mod update_core;
mod virtual_cable_shell;
#[cfg(windows)]
mod webview_keys;

use backend_supervisor::{BackendRestartDecision, BackendSupervisor};

const DEFAULT_PIPE_NAME: &str = r"\\.\pipe\audiorouter-control";
const DEFAULT_DATABASE_DIRECTORY: &str = "AudioRouter";
const DEFAULT_DATABASE_FILE: &str = "state.sqlite";
const DESKTOP_SESSION_ID: &str = "desktop-session";
const DIAGNOSTIC_LOG_LIMIT_BYTES: u64 = 5 * 1024 * 1024;
static PREVIOUS_PROCESS_INTERRUPTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static OWNED_BACKEND_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static RESTORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct BackendLiveness;
impl Drop for BackendLiveness {
    fn drop(&mut self) {
        OWNED_BACKEND_RUNNING.store(false, std::sync::atomic::Ordering::Release);
    }
}
/// WebView2 arguments: wry's defaults (setting any arguments replaces them)
/// plus a 256 MB V8 old-space cap. While audio plays the UI makes short-lived
/// garbage continuously; uncapped, V8 deferred full collection on a PC with
/// free RAM and the page grew to ~770 MB around a 13 MB live heap. Capped,
/// it settled near 420 MB with garbage collection at about 1% of the main
/// thread (2026-10-04 measurement, active plan item 7).
const WEBVIEW_BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --js-flags=--max-old-space-size=256";

/// Append bounded, privacy-conscious control-flow diagnostics for failures
/// that cannot be inspected through the WebView console in an attended shell.
/// Request parameters and audio/media data are never written to this log.
fn log_shell_rpc(request: &JsonRpcRequest, response: &Result<JsonRpcResponse, String>) {
    log_shell_rpc_with(request, response, false, ShellLogContext::default());
}

/// Log one request that carries a correlation ID (P2-3) and its round-trip
/// time, from the window (`source: None`) or an adapter such as HTTP.
fn log_shell_rpc_correlated(
    request: &JsonRpcRequest,
    response: &Result<JsonRpcResponse, String>,
    context: ShellLogContext<'_>,
) {
    log_shell_rpc_with(request, response, false, context);
}

/// Extra, already-bounded fields of one `shell.jsonl` record.
#[derive(Clone, Copy, Debug, Default)]
struct ShellLogContext<'a> {
    /// Correlation ID; written only when it is valid.
    request_id: Option<&'a str>,
    /// Round trip through the control pipe; written only in verbose mode.
    duration: Option<std::time::Duration>,
    /// The adapter that sent the request; `None` is the window or tray.
    source: Option<&'static str>,
    /// The opt-in verbose window is on.
    verbose: bool,
}

/// Expiry (Unix ms, 0 = off) of the backend's verbose window as last seen in
/// a `diagnostics.getVerbose`/`setVerbose` response through this shell.
static SHELL_VERBOSE_UNTIL_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn shell_verbose_window(now_unix_ms: u64) -> audiorouter_protocol::diagnostics::VerboseDiagnostics {
    let until = SHELL_VERBOSE_UNTIL_MS.load(std::sync::atomic::Ordering::Relaxed);
    audiorouter_protocol::diagnostics::VerboseDiagnostics::from_expiry(
        (until != 0).then_some(until),
        now_unix_ms,
    )
}

/// Follow the backend's verbose window from the responses that report it, so
/// the shell's log matches the backend's without another request.
fn observe_verbose_response(request: &JsonRpcRequest, response: &Result<JsonRpcResponse, String>) {
    if !matches!(
        request.method.as_str(),
        "diagnostics.getVerbose" | "diagnostics.setVerbose"
    ) {
        return;
    }
    let Some(result) = response
        .as_ref()
        .ok()
        .and_then(|response| response.result.as_ref())
    else {
        return;
    };
    let now = audiorouter_protocol::diagnostics::unix_time_ms();
    let window = audiorouter_protocol::diagnostics::VerboseDiagnostics::from_expiry(
        result
            .get("expiresAtUnixMs")
            .and_then(serde_json::Value::as_u64),
        now,
    );
    let until = if window.is_active(now) {
        now.saturating_add(window.remaining_ms(now))
    } else {
        0
    };
    SHELL_VERBOSE_UNTIL_MS.store(until, std::sync::atomic::Ordering::Relaxed);
}

/// `from_panic_hook` makes the in-process lock a single try: a panic raised
/// while this thread already holds it would otherwise deadlock.
fn log_shell_rpc_with(
    request: &JsonRpcRequest,
    response: &Result<JsonRpcResponse, String>,
    from_panic_hook: bool,
    mut context: ShellLogContext<'_>,
) {
    if !from_panic_hook {
        observe_verbose_response(request, response);
        let now = audiorouter_protocol::diagnostics::unix_time_ms();
        context.verbose = shell_verbose_window(now).is_active(now);
    }
    if matches!(
        request.method.as_str(),
        "nativeBridges.heartbeat"
            | "nativeEndpoints.pump"
            | "nativeDuplex.pump"
            | "nativeRenderSources.pump"
            | "nativeMultiInputs.pump"
    ) {
        return;
    }
    static LOG_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let Some(root) = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(std::path::PathBuf::from))
    else {
        return;
    };
    let directory = root.join(DEFAULT_DATABASE_DIRECTORY).join("logs");
    let lock = LOG_LOCK.get_or_init(|| std::sync::Mutex::new(()));
    let _guard = if from_panic_hook {
        match lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => return,
        }
    } else {
        let Ok(guard) = lock.lock() else { return };
        guard
    };
    let Some(_cross_process_guard) =
        audiorouter_transport::acquire_diagnostic_mutex("AudioRouter.ShellDiagnostics")
    else {
        return;
    };
    write_shell_rpc_log_with(&directory, request, response, context);
}

#[cfg(test)]
fn write_shell_rpc_log(
    directory: &std::path::Path,
    request: &JsonRpcRequest,
    response: &Result<JsonRpcResponse, String>,
) {
    write_shell_rpc_log_with(directory, request, response, ShellLogContext::default());
}

fn write_shell_rpc_log_with(
    directory: &std::path::Path,
    request: &JsonRpcRequest,
    response: &Result<JsonRpcResponse, String>,
    context: ShellLogContext<'_>,
) {
    use std::io::Write;
    let succeeded = matches!(response, Ok(value) if value.error.is_none());
    // Timer-driven reads (from the window or HTTP controllers such as Stream
    // Deck) succeed many times a second; logging their successes would
    // rotate useful events out of the 5 MB file in minutes. Verbose mode
    // keeps them.
    if succeeded && !context.verbose {
        if audiorouter_transport::is_routine_read_rpc(&request.method) {
            return;
        }
        // Controllers also poll the reads the window logs once per action
        // (Stream Deck lists sessions on a timer), so no HTTP read is logged.
        if context.source == Some("http")
            && audiorouter_domain::API_METHODS.iter().any(|spec| {
                spec.name == request.method
                    && spec.side_effect == audiorouter_domain::SideEffectClass::ReadOnly
            })
        {
            return;
        }
    }
    let path = directory.join("shell.jsonl");
    if std::fs::create_dir_all(directory).is_err() {
        return;
    }
    if std::fs::metadata(&path)
        .map(|metadata| metadata.len() >= DIAGNOSTIC_LOG_LIMIT_BYTES)
        .unwrap_or(false)
    {
        let previous = directory.join("shell.previous.jsonl");
        let _ = std::fs::remove_file(&previous);
        let _ = std::fs::rename(&path, previous);
    }
    let (outcome, detail) = match response {
        Ok(response) => {
            if let Some(error) = response.error.as_ref() {
                ("error", {
                    let mut detail = audiorouter_transport::rpc_failure_log_summary(
                        &serde_json::to_value(error).unwrap_or_default(),
                    );
                    // The first refusal reason's stable code (the summary already
                    // keeps only codes and numbers, never sentences or card names).
                    detail["reason"] = detail["refusals"][0]["code"].clone();
                    detail
                })
            } else {
                let result = response.result.as_ref();
                let summary = match request.method.as_str() {
                    "graph.commit" => result.map(audiorouter_transport::graph_activation_log_summary),
                    "devices.list" => result.map(audiorouter_transport::device_inventory_log_summary),
                    "shell.panic" | "shell.backendState" => result.cloned(),
                    "sessions.get" => result.map(|value| serde_json::json!({
                        "revision": value.get("revision"),
                        "nodes": value.get("nodes").and_then(serde_json::Value::as_array).map(Vec::len),
                        "edges": value.get("edges").and_then(serde_json::Value::as_array).map(Vec::len),
                    })),
                    "sessions.list" => result.map(|value| {
                        let items = value.get("items").and_then(serde_json::Value::as_array);
                        serde_json::json!({
                            "sessionCount": items.map(Vec::len),
                            "graphs": items.map(|items| items.iter().map(|item| serde_json::json!({
                                "revision": item.get("revision"),
                                "nodes": item.get("nodes").and_then(serde_json::Value::as_array).map(Vec::len),
                                "edges": item.get("edges").and_then(serde_json::Value::as_array).map(Vec::len),
                            })).collect::<Vec<_>>()),
                        })
                    }),
                    _ => result.map(|value| serde_json::json!({
                        "state": value.get("state"),
                        "generation": value.get("generation"),
                    })),
                };
                ("ok", summary.unwrap_or(serde_json::Value::Null))
            }
        }
        Err(_) => (
            "transportError",
            serde_json::json!({"kind": "transportError"}),
        ),
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let mut entry = serde_json::json!({
        "timeUnixMs": now_ms,
        "processId": std::process::id(),
        "version": env!("CARGO_PKG_VERSION"),
        "buildId": option_env!("AUDIOROUTER_BUILD_ID").unwrap_or("development"),
        "requestId": audiorouter_protocol::diagnostics::valid_correlation_id(context.request_id),
        "method": request.method.chars().take(96).collect::<String>(),
        "sessionRef": request.params.as_ref().and_then(|params| params.get("sessionId")).and_then(serde_json::Value::as_str).and_then(session_log_reference),
        "outcome": outcome,
        "detail": detail,
    });
    if let Some(source) = context.source {
        entry["source"] = serde_json::json!(source);
    }
    if context.verbose {
        entry["verbose"] = serde_json::json!(true);
        if let Some(duration) = context.duration {
            entry["durationMs"] = serde_json::json!(duration.as_micros() as f64 / 1000.0);
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = serde_json::to_writer(&mut file, &entry);
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

// A secret generated once per process prevents guessing user-chosen IDs from
// a bundle while allowing log records from the same run to be correlated.
// Fail closed if the operating system cannot supply randomness.
fn session_log_reference(id: &str) -> Option<String> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    use std::fmt::Write;
    static KEY: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
    if id.is_empty() || id.len() > 128 {
        return None;
    }
    let key = KEY.get_or_init(|| {
        let mut key = [0_u8; 32];
        getrandom::fill(&mut key).ok().map(|()| key)
    });
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key.as_ref()?).ok()?;
    mac.update(id.as_bytes());
    let tag = mac.finalize().into_bytes();
    let mut result = String::with_capacity(32);
    for byte in &tag[..16] {
        write!(&mut result, "{byte:02x}").ok()?;
    }
    Some(result)
}

fn audio_router_tray_icon(muted: bool) -> Image<'static> {
    // Keep the tray asset local and deterministic: an audio waveform on a
    // dark rounded tile remains legible at the small Windows notification-area
    // sizes without depending on an external file or installer path.
    // Privacy mute is a safety-relevant latch (see safety.setPrivacyMute);
    // toggling it previously had no glanceable feedback beyond a menu-item
    // label the user had to reopen the tray to read. The bar color switches
    // cyan/live -> red/muted so the taskbar icon itself reflects the current
    // state without opening the menu.
    const SIZE: u32 = 32;
    let bar_color: [u8; 4] = if muted {
        [233, 107, 107, 255]
    } else {
        [68, 204, 235, 255]
    };
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let bars = [5_u32, 9, 14, 20, 25, 29];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let edge = x.min(y).min(SIZE - 1 - x).min(SIZE - 1 - y);
            let rounded = edge >= 3
                || ((x.abs_diff(3) + y.abs_diff(3)) <= 3)
                || ((x.abs_diff(28) + y.abs_diff(3)) <= 3)
                || ((x.abs_diff(3) + y.abs_diff(28)) <= 3)
                || ((x.abs_diff(28) + y.abs_diff(28)) <= 3);
            let mut pixel = if rounded {
                [20, 30, 42, 255]
            } else {
                [0, 0, 0, 0]
            };
            if rounded
                && bars
                    .iter()
                    .any(|bar| x.abs_diff(*bar) <= 1 && y.abs_diff(16) <= (x.abs_diff(16) / 3 + 3))
            {
                pixel = bar_color;
            }
            rgba.extend_from_slice(&pixel);
        }
    }
    Image::new_owned(rgba, SIZE, SIZE)
}

fn transition_operation_key(sequence: usize) -> String {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!(
        "shell-os-transition-{}-{timestamp}-{sequence}",
        std::process::id()
    )
}

/// How long the OS-transition thread waits before its one retry. Windows
/// gives a sleeping machine only a couple of seconds, so this is short; it is
/// long enough for a backend that was busy with one request or restarting its
/// pipe to answer.
#[cfg_attr(not(windows), allow(dead_code))]
const OS_TRANSITION_RETRY_PAUSE: std::time::Duration = std::time::Duration::from_millis(300);

/// Send one `system.osTransition` request, retrying once after `pause` when
/// the backend is unreachable or answers with an error, and log the final
/// failure once through `log_failure` (`shell.jsonl` in production). A
/// success logs nothing extra. The request carries an idempotency key, so a
/// retry after a reply that was lost cannot release the streams twice.
/// Returns whether the backend accepted the request.
#[cfg_attr(not(windows), allow(dead_code))]
fn forward_os_transition_with_retry(
    request: &JsonRpcRequest,
    pause: std::time::Duration,
    mut forward: impl FnMut(&JsonRpcRequest) -> Result<JsonRpcResponse, String>,
    mut log_failure: impl FnMut(&JsonRpcRequest, &Result<JsonRpcResponse, String>),
) -> bool {
    let accepted = |response: &Result<JsonRpcResponse, String>| matches!(response, Ok(value) if value.error.is_none());
    let first = forward(request);
    if accepted(&first) {
        return true;
    }
    std::thread::sleep(pause);
    let second = forward(request);
    if accepted(&second) {
        return true;
    }
    log_failure(request, &second);
    false
}

/// The grant the desktop shell's backend serves with, from the current
/// user's enrollment (after first-launch enrollment) and the developer
/// opt-in. An operator gets the desktop grant, which can open audio devices
/// once the user consents in the app (`devices.setAccess`). The
/// `AUDIOROUTER_ALLOW_DEVICE_ADMIN=1` opt-in grants device administration
/// up front. `None` means another role: use its enrolled grant.
fn select_shell_grant(
    device_admin_opt_in: bool,
    enrollment: Option<&(String, bool)>,
) -> Result<Option<ClientGrant>, String> {
    let operator = enrollment.is_some_and(|(role, revoked)| role == "operator" && !revoked);
    if device_admin_opt_in {
        if !operator {
            return Err(
                "device-administration opt-in requires a non-revoked operator enrollment".into(),
            );
        }
        return Ok(Some(ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
            // Explicitly requested recording in approved roots; device
            // capture stays separate.
            PermissionScope::Record,
            // Startup registration, local to this user's control surface.
            PermissionScope::StartupWrite,
            // Metadata scans of chosen plugin folders (authorized 2026-09-25).
            PermissionScope::PluginScan,
            // Connect to OBS and change its sources after a confirmed
            // preview (authorized 2026-10-23, DEC-22).
            PermissionScope::IntegrationWrite,
            PermissionScope::FileExport,
            PermissionScope::DeviceAdministration,
        ])));
    }
    Ok(operator.then(ClientGrant::for_desktop_shell))
}

#[derive(Clone)]
struct ShellState {
    pipe_name: String,
    external_pipe: bool,
    session_id: String,
    probe_file: Option<std::path::PathBuf>,
    database_path: std::path::PathBuf,
}

#[derive(Default)]
struct HttpApiState(std::sync::Mutex<Option<http_api::HttpApi>>);

/// The resolved interface language for shell-owned text (tray, autoplay and
/// recovery messages). Set before the tray is built and updated by the
/// window's presentation-only `set_ui_language` command.
static TRAY_LANGUAGE: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

fn set_tray_language(language: &str) {
    match TRAY_LANGUAGE.write() {
        Ok(mut current) => *current = language.to_owned(),
        Err(poisoned) => *poisoned.into_inner() = language.to_owned(),
    }
}

fn tray_language() -> String {
    match TRAY_LANGUAGE.read() {
        Ok(current) if !current.is_empty() => current.clone(),
        Ok(_) => "en".to_owned(),
        Err(poisoned) if !poisoned.get_ref().is_empty() => poisoned.into_inner().clone(),
        Err(_) => "en".to_owned(),
    }
}

/// The ordered Windows UI languages, best first. Uses the one locale Windows
/// returns for this user; a malformed result is ignored.
#[cfg(windows)]
fn system_languages() -> Vec<String> {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buffer = [0_u16; 85];
    // SAFETY: `buffer` is a writable slice for the call, which writes at most
    // its length in UTF-16 code units including the terminating NUL.
    let length = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    if length > 1 {
        vec![String::from_utf16_lossy(&buffer[..length as usize - 1])]
    } else {
        Vec::new()
    }
}

#[cfg(not(windows))]
fn system_languages() -> Vec<String> {
    Vec::new()
}

/// A saved explicit language, else the Windows language, else English.
fn resolved_saved_language(database_path: &std::path::Path) -> String {
    let saved = shell_settings::load(&shell_settings::path_beside(database_path)).language;
    ui_language::resolve(saved.as_deref(), &system_languages()).to_owned()
}

/// The project release page for one tag (UI-18), opened in the default
/// browser. Only `vMAJOR.MINOR.PATCH` tags of this repository are accepted.
fn release_page_url(tag: &str) -> Option<String> {
    app_update::release_tag_version(tag)
        .map(|_| format!("https://github.com/MrDesjardins/audiorouter/releases/tag/{tag}"))
}

/// Opens the Windows Sound settings page. The address is fixed, so nothing a
/// page sends can choose what opens.
#[tauri::command]
fn open_sound_settings() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::w;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        // SAFETY: both strings are NUL-terminated literals that live for the
        // whole call, and no argument comes from the caller.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("ms-settings:sound"),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            return Err("Cannot open Windows Sound settings.".into());
        }
    }
    Ok(())
}

/// Open one of AudioRouter's own fixed web pages in the default browser.
fn open_fixed_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = url.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        // SAFETY: callers pass only AudioRouter's own fixed or validated https
        // URLs. Both strings are NUL-terminated and stay alive throughout
        // ShellExecuteW; no user-controlled command, path or argument is passed.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            return Err(format!("Cannot open the browser. Visit {url}"));
        }
    }
    #[cfg(not(windows))]
    let _ = url;
    Ok(())
}

#[tauri::command]
fn open_release_page(tag: String) -> Result<(), String> {
    let url = release_page_url(&tag).ok_or("Not an AudioRouter release tag")?;
    open_fixed_url(&url)
}

/// Where donations go: GitHub Sponsors, the channel named in `.github/FUNDING.yml`.
const DONATION_URL: &str = "https://github.com/sponsors/MrDesjardins";

/// Open AudioRouter's donation page in the default browser.
#[tauri::command]
fn open_donation_page() -> Result<(), String> {
    open_fixed_url(DONATION_URL)
}

/// Open one documented tool in the user's default browser.
#[tauri::command]
fn open_tool_guide(kind: String) -> Result<(), String> {
    let destination = tool_guides::destination(&kind).ok_or("Unknown AudioRouter tool")?;
    #[cfg(windows)]
    std::process::Command::new("explorer.exe")
        .arg(destination)
        .spawn()
        .map_err(|error| format!("Cannot open the guide: {error}"))?;
    #[cfg(not(windows))]
    let _ = destination;
    Ok(())
}

/// This PC's private IPv4 addresses the API may also listen on (HTTP-09).
#[tauri::command]
fn http_api_addresses() -> Result<Vec<lan_addresses::LanAddress>, String> {
    lan_addresses::list()
}

/// `network` is one of this PC's private addresses for local-network access,
/// or absent for this PC only. It must be listed by `http_api_addresses`.
fn http_api_network(network: Option<&str>) -> Result<Option<std::net::Ipv4Addr>, String> {
    let Some(network) = network.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let address = network
        .parse::<std::net::Ipv4Addr>()
        .map_err(|_| "Choose a network address from the list")?;
    if !lan_addresses::list()?
        .iter()
        .any(|entry| entry.address == address)
    {
        return Err(format!(
            "This PC no longer has the address {address}. Choose another network."
        ));
    }
    Ok(Some(address))
}

fn start_http_api(
    port: u16,
    lan: Option<std::net::Ipv4Addr>,
    pipe: &str,
) -> Result<http_api::HttpApi, String> {
    let token = api_token::load_or_create(&api_token::default_path()?)?;
    let pipe = pipe.to_owned();
    http_api::HttpApi::start_on(port, token, lan, http_forward(pipe))
}

/// The HTTP adapter's path to the backend: each request carries the adapter's
/// correlation ID, and is logged to `shell.jsonl` with `source: "http"`
/// (successful reads only in verbose mode, so polling controllers do not
/// flood the log).
fn http_forward(pipe: String) -> std::sync::Arc<http_api::Forward> {
    std::sync::Arc::new(move |request: &JsonRpcRequest, request_id: &str| {
        let started = std::time::Instant::now();
        let response = forward_rpc_request_from(request, Some(request_id), Some("http"), &pipe);
        log_shell_rpc_correlated(
            request,
            &response,
            ShellLogContext {
                request_id: Some(request_id),
                duration: Some(started.elapsed()),
                source: Some("http"),
                ..ShellLogContext::default()
            },
        );
        response
    })
}

/// Remember the port and network the API started with, for auto-start.
fn remember_http_api(
    database_path: &std::path::Path,
    api: shell_settings::ApiListener,
) -> Result<(), String> {
    let path = shell_settings::path_beside(database_path);
    let mut settings = shell_settings::load(&path);
    settings.api = Some(api);
    shell_settings::save(&path, &settings)
}

/// API auto-start (Advanced): controllers such as the Stream Deck plugin
/// otherwise go offline after every restart until the user presses Start in
/// the API panel. Uses the last port and network; local-network access
/// resumes only on an address this PC still has, otherwise this PC only.
fn auto_start_http_api(
    database_path: &std::path::Path,
    pipe: &str,
) -> Result<Option<http_api::HttpApi>, String> {
    let settings = shell_settings::load(&shell_settings::path_beside(database_path));
    if !settings.api_auto_start {
        return Ok(None);
    }
    let api = settings.api.unwrap_or(shell_settings::ApiListener {
        port: 17891,
        network: None,
    });
    let lan = http_api_network(api.network.as_deref()).unwrap_or(None);
    start_http_api(api.port, lan, pipe).map(Some)
}

/// Whether the local API starts when AudioRouter starts (Advanced).
#[tauri::command]
fn api_autostart_get(state: State<'_, ShellState>) -> bool {
    shell_settings::load(&shell_settings::path_beside(&state.database_path)).api_auto_start
}

#[tauri::command]
fn api_autostart_set(enabled: bool, state: State<'_, ShellState>) -> Result<bool, String> {
    let path = shell_settings::path_beside(&state.database_path);
    let mut settings = shell_settings::load(&path);
    settings.api_auto_start = enabled;
    shell_settings::save(&path, &settings)?;
    Ok(enabled)
}

#[tauri::command]
fn http_api_control(
    action: String,
    port: Option<u16>,
    network: Option<String>,
    state: State<'_, ShellState>,
    api: State<'_, HttpApiState>,
) -> Result<serde_json::Value, String> {
    let mut listener = api.0.lock().map_err(|_| "API state unavailable")?;
    match action.as_str() {
        "start" => {
            if listener.is_none() {
                let lan = http_api_network(network.as_deref())?;
                let started = start_http_api(port.unwrap_or(17891), lan, &state.pipe_name)?;
                remember_http_api(
                    &state.database_path,
                    shell_settings::ApiListener {
                        port: started.port,
                        network: started.lan.map(|address| address.to_string()),
                    },
                )?;
                *listener = Some(started);
            }
        }
        "stop" => {
            *listener = None;
        }
        "regenerate" => {
            let token = api_token::generate()?;
            api_token::save(&api_token::default_path()?, &token)?;
            if let Some(previous) = listener.take() {
                let (active_port, lan) = (previous.port, previous.lan);
                drop(previous);
                let pipe = state.pipe_name.clone();
                *listener = Some(http_api::HttpApi::start_on(
                    active_port,
                    token,
                    lan,
                    http_forward(pipe),
                )?);
            }
        }
        "openDocs" => {
            let listener = listener
                .as_ref()
                .ok_or("Start the API before opening documentation")?;
            #[cfg(windows)]
            {
                use windows::core::{w, PCWSTR};
                use windows::Win32::UI::Shell::ShellExecuteW;
                use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
                let url = format!("http://127.0.0.1:{}/docs", listener.port)
                    .encode_utf16()
                    .chain(Some(0))
                    .collect::<Vec<_>>();
                // SAFETY: only our active loopback URL is opened. Both strings are
                // NUL-terminated and remain owned/alive throughout ShellExecuteW;
                // no user-controlled command, path or argument is passed.
                let result = unsafe {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        PCWSTR(url.as_ptr()),
                        None,
                        None,
                        SW_SHOWNORMAL,
                    )
                };
                if result.0 as isize <= 32 {
                    return Err(
                        "Cannot open the browser. Copy the API URL and append /docs.".into(),
                    );
                }
            }
        }
        "status" | "reveal" => {}
        _ => return Err("Unknown API action".into()),
    }
    let revealed_token = if action == "reveal" || action == "regenerate" {
        Some(match listener.as_ref() {
            Some(listener) => listener.token.clone(),
            None => api_token::load_or_create(&api_token::default_path()?)?,
        })
    } else {
        None
    };
    Ok(match listener.as_ref() {
        Some(listener) => {
            serde_json::json!({ "running": true, "port": listener.port, "url": format!("http://127.0.0.1:{}", listener.port), "network": listener.lan.map(|address| address.to_string()), "networkUrl": listener.lan.map(|address| format!("http://{address}:{}", listener.port)), "token": revealed_token })
        }
        None => {
            serde_json::json!({ "running": false, "port": port.unwrap_or(17891), "url": null, "network": null, "networkUrl": null, "token": revealed_token })
        }
    })
}

/// The window's JSON-RPC bridge. The page sends a `requestId` correlation ID
/// with each request (P2-3); one is made here when it is missing or invalid,
/// and it is forwarded to the backend and written to `shell.jsonl`.
#[tauri::command(async)]
fn rpc_request(
    request: audiorouter_protocol::diagnostics::IncomingRequest,
    state: State<'_, ShellState>,
) -> Result<JsonRpcResponse, String> {
    let request_id = request
        .correlation_id()
        .map(str::to_owned)
        .unwrap_or_else(audiorouter_protocol::diagnostics::new_correlation_id);
    let request = request.request;
    let started = std::time::Instant::now();
    let response = forward_rpc_request_correlated(&request, Some(&request_id), &state.pipe_name);
    log_shell_rpc_correlated(
        &request,
        &response,
        ShellLogContext {
            request_id: Some(&request_id),
            duration: Some(started.elapsed()),
            ..ShellLogContext::default()
        },
    );
    if request.method == "system.describe" {
        if let Some(path) = &state.probe_file {
            // The probe is diagnostic-only. Preserve the production command's
            // Result contract, but serialize transport failures as JSON-RPC
            // errors so the acceptance can distinguish a reached command from
            // a WebView that never executed the initialization script.
            let marker_response = match &response {
                Ok(response) => response.clone(),
                Err(error) => JsonRpcResponse::failure(
                    request.id.clone(),
                    -32000,
                    format!("shell transport probe failed: {error}"),
                ),
            };
            let contents = serde_json::to_vec(&marker_response)
                .map_err(|error| format!("probe response encoding failed: {error}"))?;
            write_probe_marker(path, &contents)?;
        }
    }
    response.map_err(|error| {
        let status = backend_state::get();
        if status.phase == backend_state::Phase::Stopped {
            status.message.to_owned()
        } else {
            error
        }
    })
}

#[tauri::command]
fn backend_state() -> backend_state::BackendState {
    backend_state::get()
}

fn require_corruption_recovery() -> Result<(), String> {
    let state = backend_state::get();
    if std::env::var_os("AUDIOROUTER_CONTROL_PIPE").is_some()
        || OWNED_BACKEND_RUNNING.load(std::sync::atomic::Ordering::Acquire)
        || state.phase != backend_state::Phase::Stopped
        || state.reason != backend_state::Reason::CorruptDatabase
    {
        return Err("Backup restoration is available only after the owned backend stops for database corruption.".into());
    }
    Ok(())
}

#[tauri::command(async)]
fn recovery_backups(
    state: State<'_, ShellState>,
) -> Result<Vec<database_recovery::BackupChoice>, String> {
    require_corruption_recovery()?;
    database_recovery::choices(&state.database_path)
}

#[tauri::command(async)]
fn restore_recovery_backup(name: String, state: State<'_, ShellState>) -> Result<(), String> {
    let _lock = RESTORE_LOCK
        .try_lock()
        .map_err(|_| "Backup restoration is already in progress.")?;
    require_corruption_recovery()?;
    database_recovery::restore(&state.database_path, &name)?;
    PREVIOUS_PROCESS_INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
    start_owned_backend(&state.pipe_name)?;
    Ok(())
}

fn publish_backend_state(state: backend_state::BackendState) {
    backend_state::set(state.clone());
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: None,
        method: "shell.backendState".into(),
        params: None,
    };
    log_shell_rpc(
        &request,
        &Ok(JsonRpcResponse::success(
            None,
            serde_json::to_value(state).unwrap_or_default(),
        )),
    );
}

/// The window's Quit button: the same backend finalization as the tray's
/// "Quit and stop audio" (stop audio, finish recordings), then exit. A refused
/// quit leaves everything running and returns the reason to the window.
///
/// `force` is the window's "Quit anyway", offered only after the backend did
/// not answer (RES-4): the shell exits without finalization. It is a
/// deliberate quit, so the run marker is removed as on any exit and the next
/// launch does not count a crash; an unfinished recording is found by the
/// usual recording recovery.
#[tauri::command(async)]
fn quit_app(
    app: tauri::AppHandle,
    state: State<'_, ShellState>,
    force: Option<bool>,
) -> Result<(), String> {
    if force == Some(true) {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!("window-quit")),
            method: "shell.quitForced".into(),
            params: None,
        };
        log_shell_rpc(
            &request,
            &Ok(JsonRpcResponse::success(
                request.id.clone(),
                serde_json::json!({"state": "forced"}),
            )),
        );
        app.exit(0);
        return Ok(());
    }
    finalize_for_exit(&state.pipe_name, "window-quit")?;
    app.exit(0);
    Ok(())
}

/// The backend half of Quit: finish recordings and stop every session.
/// `Ok` means the backend answered "stopped" and the shell may exit; a refusal
/// or an unanswered request is returned as the window's error text.
fn finalize_for_exit(pipe_name: &str, origin: &str) -> Result<(), String> {
    finalize_for_exit_with(origin, |request| forward_rpc_request(request, pipe_name))
}

/// The testable half of Quit: format one fresh operation and pass it to the
/// caller's forwarding function. Every deliberate click gets its own key, so a
/// previous session's durable quit result cannot be replayed for a new one.
fn finalize_for_exit_with(
    origin: &str,
    forward: impl FnOnce(&JsonRpcRequest) -> Result<JsonRpcResponse, String>,
) -> Result<(), String> {
    // A fresh key per click: a refused quit must not replay on retry.
    let key = format!(
        "{origin}-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    );
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!(origin)),
        method: "system.quit".into(),
        params: Some(serde_json::json!({ "idempotencyKey": key })),
    };
    let response = forward(&request);
    log_shell_rpc(&request, &response);
    match quit_outcome(response) {
        QuitOutcome::Exit => Ok(()),
        QuitOutcome::Refused(reason) => Err(reason),
        QuitOutcome::Unresponsive(reason) => Err(format!("{QUIT_UNRESPONSIVE_PREFIX}{reason}")),
    }
}

/// "Restart to update": the same finalization as Quit, then the staged,
/// verified MSI installs and the new build starts (`app_update::install`).
/// A refused or unanswered finalization installs nothing; audio keeps
/// playing and the window shows the reason.
#[tauri::command]
async fn update_install(app: tauri::AppHandle, state: State<'_, ShellState>) -> Result<(), String> {
    let pipe_name = state.pipe_name.clone();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("update-restart")),
        method: "shell.updateInstall".into(),
        params: None,
    };
    let result = app_update::install(&app, move || {
        finalize_for_exit(&pipe_name, "update-restart")
    })
    .await;
    // Reached only when nothing was installed; a launched installer exits.
    log_shell_rpc(
        &request,
        &Ok(JsonRpcResponse::success(
            request.id.clone(),
            serde_json::json!({"state": if result.is_ok() { "launched" } else { "notInstalled" }}),
        )),
    );
    result
}

/// Prefix of a Quit error the window answers with "Quit anyway": the
/// backend never answered, as opposed to answering with a refusal.
const QUIT_UNRESPONSIVE_PREFIX: &str = "backendUnresponsive: ";

#[derive(Debug, PartialEq, Eq)]
enum QuitOutcome {
    Exit,
    /// The backend answered and kept running (for example a recording that
    /// cannot be finalized); quitting anyway would lose that answer.
    Refused(String),
    /// No answer: the pipe failed or the deadline passed.
    Unresponsive(String),
}

fn quit_outcome(response: Result<JsonRpcResponse, String>) -> QuitOutcome {
    let response = match response {
        Ok(response) => response,
        Err(reason) => return QuitOutcome::Unresponsive(reason),
    };
    if response
        .result
        .as_ref()
        .and_then(|result| result.get("state"))
        .and_then(serde_json::Value::as_str)
        == Some("stopped")
    {
        return QuitOutcome::Exit;
    }
    QuitOutcome::Refused(
        response
            .error
            .map(|error| error.message)
            .unwrap_or_else(|| "backend finalization failed".into()),
    )
}

#[test]
fn quit_offers_quit_anyway_only_when_the_backend_did_not_answer() {
    assert_eq!(
        quit_outcome(Ok(JsonRpcResponse::success(
            None,
            serde_json::json!({"state": "stopped"})
        ))),
        QuitOutcome::Exit
    );
    assert!(matches!(
        quit_outcome(Ok(JsonRpcResponse::success(
            None,
            serde_json::json!({"state": "running"})
        ))),
        QuitOutcome::Refused(_)
    ));
    assert_eq!(
        quit_outcome(Err("control pipe request failed: timed out".into())),
        QuitOutcome::Unresponsive("control pipe request failed: timed out".into())
    );
}

/// A second tray Quit after reopening the same database must finalize the new
/// state, not replay the durable result of the previous session's quit.
#[test]
fn tray_quit_finalizes_again_after_reopening_same_database() {
    use std::cell::RefCell;

    let database = std::env::temp_dir().join(format!(
        "audiorouter-tray-quit-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    ));
    let grant = ClientGrant::for_role(ClientRole::Operator);
    let keys = RefCell::new(Vec::new());
    let results = RefCell::new(Vec::new());

    let mut first_session = default_desktop_session();
    first_session.id = EntityId::new("tray-quit-first");
    let mut first = ControlPlane::with_storage(
        "tray-quit-test",
        Storage::open(&database).expect("temporary database opens"),
    );
    first.insert_session(first_session.clone()).unwrap();
    first.session_start(&first_session.id).unwrap();
    {
        let mut forward = |request: &JsonRpcRequest| {
            let key = request
                .params
                .as_ref()
                .and_then(|params| params.get("idempotencyKey"))
                .and_then(serde_json::Value::as_str)
                .expect("quit carries an idempotency key")
                .to_owned();
            keys.borrow_mut().push(key);
            let response = first.dispatch_authorized_for_client(request.clone(), "shell", &grant);
            results
                .borrow_mut()
                .push(response.result.clone().unwrap_or_default());
            Ok(response)
        };
        finalize_for_exit_with("tray-quit", &mut forward).expect("first quit finalizes");
    }
    drop(first);

    let mut second_session = default_desktop_session();
    second_session.id = EntityId::new("tray-quit-second");
    let mut second = ControlPlane::with_storage(
        "tray-quit-test",
        Storage::open(&database).expect("the same database reopens"),
    );
    second.insert_session(second_session.clone()).unwrap();
    second.session_start(&second_session.id).unwrap();
    {
        let mut forward = |request: &JsonRpcRequest| {
            let key = request
                .params
                .as_ref()
                .and_then(|params| params.get("idempotencyKey"))
                .and_then(serde_json::Value::as_str)
                .expect("quit carries an idempotency key")
                .to_owned();
            keys.borrow_mut().push(key);
            let response = second.dispatch_authorized_for_client(request.clone(), "shell", &grant);
            results
                .borrow_mut()
                .push(response.result.clone().unwrap_or_default());
            Ok(response)
        };
        finalize_for_exit_with("tray-quit", &mut forward).expect("second quit finalizes");
    }
    drop(second);
    let _ = std::fs::remove_file(&database);

    let keys = keys.borrow();
    assert_eq!(keys.len(), 2);
    assert_ne!(
        keys[0], keys[1],
        "each deliberate tray quit needs its own operation key"
    );
    let results = results.borrow();
    let first_sessions = results[0]["sessions"]
        .as_array()
        .expect("first result sessions");
    assert!(first_sessions
        .iter()
        .any(|session| session["sessionId"] == "tray-quit-first"));
    let second_sessions = results[1]["sessions"]
        .as_array()
        .expect("second result sessions");
    assert!(
        second_sessions
            .iter()
            .any(|session| session["sessionId"] == "tray-quit-second"),
        "the reopened database's active session was finalized instead of replaying"
    );
}

/// Whether the editor page holds route edits that are not saved yet. The
/// page reports every change; a fresh page starts clean.
#[derive(Default)]
struct UiUnsaved(std::sync::atomic::AtomicBool);

#[tauri::command]
fn set_ui_unsaved(unsaved: bool, flag: State<'_, UiUnsaved>) {
    flag.0.store(unsaved, std::sync::atomic::Ordering::Relaxed);
}

/// The unsaved route edits a previous page kept, for this page to offer back.
#[tauri::command]
fn get_ui_draft(state: State<'_, ShellState>) -> Option<serde_json::Value> {
    ui_draft::load(&ui_draft::path_beside(&state.database_path))
}

/// Keep the page's unsaved route edits on disk, or remove them with `null`.
/// Both Quit paths exit without asking the page, so the page writes as it goes.
#[tauri::command]
fn set_ui_draft(
    draft: Option<serde_json::Value>,
    state: State<'_, ShellState>,
) -> Result<(), String> {
    ui_draft::save(&ui_draft::path_beside(&state.database_path), draft.as_ref())
}

/// The page's initialization script, kept to recreate the editor window.
struct MainWindowScript(String);

/// One backend call through the shell's own pipe connection, for the tray
/// and autoplay (no window needed): the `result`, or the error message.
fn backend_call(
    pipe_name: &str,
) -> impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, String> + '_ {
    move |method, params| {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(format!("tray-{method}"))),
            method: method.into(),
            params: Some(params),
        };
        let request_id = audiorouter_protocol::diagnostics::new_correlation_id();
        let started = std::time::Instant::now();
        let response = forward_rpc_request_correlated(&request, Some(&request_id), pipe_name);
        log_shell_rpc_correlated(
            &request,
            &response,
            ShellLogContext {
                request_id: Some(&request_id),
                duration: Some(started.elapsed()),
                source: Some("tray"),
                ..ShellLogContext::default()
            },
        );
        let response = response?;
        match (response.result, response.error) {
            (_, Some(error)) => Err(error.message),
            (Some(result), None) => Ok(result),
            (None, None) => Err("empty backend response".into()),
        }
    }
}

/// Whether the selected session plays when AudioRouter starts (Advanced).
#[tauri::command]
fn autoplay_get(state: State<'_, ShellState>) -> bool {
    shell_settings::load(&shell_settings::path_beside(&state.database_path)).auto_play
}

#[tauri::command]
fn autoplay_set(enabled: bool, state: State<'_, ShellState>) -> Result<bool, String> {
    let path = shell_settings::path_beside(&state.database_path);
    let mut settings = shell_settings::load(&path);
    settings.auto_play = enabled;
    shell_settings::save(&path, &settings)?;
    Ok(enabled)
}

/// The window's presentation-only language choice: save it and update the
/// tray without touching audio, the graph or any backend state.
#[tauri::command]
fn set_ui_language(
    language: Option<String>,
    state: State<'_, ShellState>,
    items: State<'_, TrayItems<tauri::Wry>>,
) -> Result<(), String> {
    let path = shell_settings::path_beside(&state.database_path);
    let mut settings = shell_settings::load(&path);
    settings.language = match language {
        None => None,
        Some(tag) => Some(
            ui_language::canonical(&tag)
                .ok_or_else(|| "unsupported interface language".to_owned())?
                .to_owned(),
        ),
    };
    shell_settings::save(&path, &settings)?;
    set_tray_language(ui_language::resolve(
        settings.language.as_deref(),
        &system_languages(),
    ));
    items.apply_language();
    let pipe = state.pipe_name.clone();
    let items = items.inner().clone();
    std::thread::spawn(move || refresh_tray_status(&items, &pipe));
    Ok(())
}

#[tauri::command]
fn keybinds_list(state: State<'_, ShellState>) -> Vec<keybinds::KeybindRule> {
    shell_settings::load(&shell_settings::path_beside(&state.database_path)).keybinds
}

#[tauri::command]
fn keybinds_save(
    rules: Vec<keybinds::KeybindRule>,
    state: State<'_, ShellState>,
    service: State<'_, keybinds::KeybindService>,
) -> Result<Vec<keybinds::KeybindRule>, String> {
    let path = shell_settings::path_beside(&state.database_path);
    let mut settings = shell_settings::load(&path);
    settings.keybinds = rules;
    // `load` discards a file over 64 KiB, which would also reset autoplay and
    // API startup. Refuse that payload before the live hook or the file changes.
    shell_settings::encoded_within_limit(&settings)?;
    service.engine.update_rules(&settings.keybinds)?;
    shell_settings::save(&path, &settings)?;
    Ok(settings.keybinds)
}

#[tauri::command]
fn keybinds_set_suspended(suspended: bool, service: State<'_, keybinds::KeybindService>) {
    service.engine.set_suspended(suspended);
}

/// `--tray`: started at sign-in; stay in the tray without building a window.
fn starts_in_tray(arguments: impl IntoIterator<Item = String>) -> bool {
    arguments
        .into_iter()
        .skip(1)
        .any(|argument| argument == startup::TRAY_ARGUMENT)
}

#[derive(Debug, PartialEq, Eq)]
enum CloseAction {
    Hide,
    Release,
}

/// Closing the editor to the tray frees the WebView (its page, GPU and
/// browser processes, several hundred MB) unless the page holds unsaved route
/// edits, which only a hidden page keeps. Audio is owned by this process's
/// backend, so it keeps playing either way; tray Open builds a fresh page.
fn close_action(unsaved: bool) -> CloseAction {
    if unsaved {
        CloseAction::Hide
    } else {
        CloseAction::Release
    }
}

/// Only an explicit exit (Quit, which passes a code after finalizing) ends
/// the app; the last window closing leaves the backend running in the tray.
fn allow_exit(code: Option<i32>) -> bool {
    code.is_some()
}

// Hiding a Win32 window need not change document.visibilityState. Mirror the
// actual window state, including taskbar restore. Losing focus alone is not
// enough: meters may still be visible on a second monitor.
fn sync_editor_visibility(editor: &tauri::WebviewWindow) {
    let (Ok(visible), Ok(minimized)) = (editor.is_visible(), editor.is_minimized()) else {
        return;
    };
    let hidden = !visible || minimized;
    let _ = editor.eval(format!(
        "if (window.__audiorouterEditorHidden !== {hidden}) {{
            window.__audiorouterEditorHidden = {hidden};
            window.dispatchEvent(new CustomEvent('audiorouter:editor-hidden', {{ detail: {hidden} }}));
        }}"
    ));
}

/// Show the editor window, building a new one when it was released.
fn open_main_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        sync_editor_visibility(&window);
        return Ok(());
    }
    let script = app.state::<MainWindowScript>().0.clone();
    let _window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title(format!("AudioRouter {}", env!("CARGO_PKG_VERSION")))
        .inner_size(1280.0, 800.0)
        .resizable(true)
        // Keep the editor visible on first launch. The tray's Open
        // action can still hide/show this same window; relying on a
        // framework default here made packaged-shell diagnostics
        // ambiguous when no static window entry existed in the
        // configuration.
        .visible(true)
        // Tauri's native drag-drop handler swallows HTML5 drag events
        // in WebView2, so dragging a tool onto the canvas showed no
        // preview and dropped nothing. The UI has no OS file drops.
        .disable_drag_drop_handler()
        .additional_browser_args(WEBVIEW_BROWSER_ARGS)
        .on_page_load(|editor, _| sync_editor_visibility(&editor))
        .initialization_script(script)
        .build()?;
    #[cfg(windows)]
    webview_keys::configure(&_window)?;
    Ok(())
}

/// Open a playing plugin node's own editor in a native window owned by this
/// shell. The backend authorizes the window for this process and asks the
/// isolated worker to create the editor inside it; closing the window closes
/// the editor and applies its edits to the audio instance.
#[tauri::command]
fn open_plugin_editor(
    session_id: String,
    node_id: String,
    title: String,
    state: State<'_, ShellState>,
) -> Result<JsonRpcResponse, String> {
    #[cfg(windows)]
    {
        let request = |method: &str, extra: serde_json::Value| {
            let mut params = serde_json::json!({ "sessionId": session_id, "nodeId": node_id });
            if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
                params.extend(extra.clone());
            }
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(serde_json::json!(format!("plugin-editor-{method}"))),
                method: method.into(),
                params: Some(params),
            }
        };
        let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let close_request = request("plugins.closeEditor", serde_json::json!({}));
        let close_pipe = state.pipe_name.clone();
        let close_opened = std::sync::Arc::clone(&opened);
        let title = if title.trim().is_empty() {
            "Plugin editor".to_owned()
        } else {
            title.chars().take(120).collect()
        };
        let window = plugin_editor_windows::open_host_window(
            &format!("{title} — AudioRouter"),
            800,
            600,
            std::sync::Arc::new(move || {
                if close_opened.load(std::sync::atomic::Ordering::Acquire) {
                    let response = forward_rpc_request(&close_request, &close_pipe);
                    log_shell_rpc(&close_request, &response);
                    response.is_ok_and(|result| result.error.is_none())
                } else {
                    true
                }
            }),
        )?;
        let open_request = request(
            "plugins.openEditor",
            serde_json::json!({ "parentWindow": window as u64, "ownerProcessId": std::process::id() }),
        );
        let response = forward_rpc_request(&open_request, &state.pipe_name);
        log_shell_rpc(&open_request, &response);
        match &response {
            Ok(result) if result.error.is_none() => {
                opened.store(true, std::sync::atomic::Ordering::Release)
            }
            _ => plugin_editor_windows::close_host_window(window),
        }
        response
    }
    #[cfg(not(windows))]
    {
        let _ = (session_id, node_id, title, state);
        Err("plugin editors are only available on Windows".into())
    }
}

/// Show the native Save (`mode == "save"`) or Open dialog for a
/// `.audiorouter` session file and return the chosen path, or `None` when
/// cancelled. The backend reads and writes the file itself.
#[tauri::command]
async fn choose_session_file(
    window: tauri::WebviewWindow,
    state: State<'_, ShellState>,
    mode: String,
    suggested_name: Option<String>,
) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map(|hwnd| hwnd.0 as isize).unwrap_or(0);
        let suggested: String = suggested_name
            .unwrap_or_default()
            .chars()
            .filter(|c| {
                !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                    && !c.is_control()
            })
            .take(120)
            .collect();
        let suggested = if suggested.trim().is_empty() {
            "AudioRouter session".to_owned()
        } else {
            suggested
        };
        let path = session_file_dialog::choose(
            mode == "save",
            &format!("{suggested}.audiorouter"),
            owner,
        )?;
        if mode == "save" {
            if let Some(path) = &path {
                // The native dialog has just obtained any overwrite consent.
                // Only this desktop-process pipe can grant the exact path.
                approve_export_after_dialog(&state.pipe_name, path)?;
            }
        }
        Ok(path.map(|path| path.to_string_lossy().into_owned()))
    }
    #[cfg(not(windows))]
    {
        let _ = (window, state, mode, suggested_name);
        Err("session file dialogs are only available on Windows".into())
    }
}

#[cfg(windows)]
fn approve_export_after_dialog(pipe_name: &str, path: &std::path::Path) -> Result<(), String> {
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("export-approval")),
        method: "sessions.approveExport".into(),
        params: Some(serde_json::json!({ "path": path, "replace": true })),
    };
    let response = forward_rpc_request(&request, pipe_name)?;
    if let Some(error) = response.error {
        return Err(error.message);
    }
    if response
        .result
        .as_ref()
        .is_some_and(|result| result["approved"] == true)
    {
        Ok(())
    } else {
        Err("The backend did not approve the chosen export destination.".into())
    }
}

/// Show the Windows Open dialog for one existing `.exe` and return its path.
#[tauri::command]
async fn choose_application_executable(
    window: tauri::WebviewWindow,
) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map(|hwnd| hwnd.0 as isize).unwrap_or(0);
        session_file_dialog::choose_executable(owner)
            .map(|path| path.map(|path| path.to_string_lossy().into_owned()))
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Err("application file dialogs are only available on Windows".into())
    }
}

fn write_probe_marker(path: &std::path::Path, contents: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "probe marker has no parent directory".to_owned())?;
    let metadata = std::fs::symlink_metadata(parent)
        .map_err(|error| format!("probe marker parent inspection failed: {error}"))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("probe marker parent must be a regular directory".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("probe marker create failed: {error}"))?;
    use std::io::Write;
    file.write_all(contents)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("probe marker write failed: {error}"))
}

fn forward_rpc_request(
    request: &JsonRpcRequest,
    pipe_name: &str,
) -> Result<JsonRpcResponse, String> {
    forward_rpc_request_correlated(request, None, pipe_name)
}

/// Forward `request` with its optional `requestId` correlation member.
/// Backends that predate it ignore the member.
fn forward_rpc_request_correlated(
    request: &JsonRpcRequest,
    request_id: Option<&str>,
    pipe_name: &str,
) -> Result<JsonRpcResponse, String> {
    forward_rpc_request_from(request, request_id, None, pipe_name)
}

/// Like `forward_rpc_request_correlated`, naming the adapter (`"http"`) so
/// the backend gives it its own rate budget and idempotency scope.
fn forward_rpc_request_from(
    request: &JsonRpcRequest,
    request_id: Option<&str>,
    adapter: Option<&str>,
    pipe_name: &str,
) -> Result<JsonRpcResponse, String> {
    let correlated = audiorouter_protocol::diagnostics::CorrelatedRequest::new(request, request_id);
    let frame = encode_frame(&match adapter {
        Some(adapter) => correlated.from_adapter(adapter),
        None => correlated,
    })
    .map_err(|error| format!("request encoding failed: {error}"))?;

    #[cfg(windows)]
    let response_frame = audiorouter_transport::round_trip_with_timeout(
        pipe_name,
        &frame,
        std::time::Duration::from_secs(match request.method.as_str() {
            "status.get" | "events.subscribe" => 2,
            "system.quit" => 15,
            _ => 60,
        }),
    )
    .map_err(|error| format!("control pipe request failed: {error}"))?;
    #[cfg(not(windows))]
    let response_frame = {
        return Err("native shell transport is only available on Windows".into());
    };

    decode_frame(&response_frame).map_err(|error| format!("response decoding failed: {error}"))
}

#[tauri::command]
fn session_id(state: State<'_, ShellState>) -> String {
    state.session_id.clone()
}

#[tauri::command]
fn mcp_activity_list() -> Result<Vec<serde_json::Value>, String> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(std::path::PathBuf::from))
        .ok_or_else(|| "local application-data directory is unavailable".to_owned())?;
    let directory = root.join(DEFAULT_DATABASE_DIRECTORY).join("logs");
    let mut records = Vec::new();
    for name in ["mcp-activity.previous.jsonl", "mcp-activity.jsonl"] {
        let path = directory.join(name);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 256 * 1024 {
            continue;
        }
        let contents = std::fs::read_to_string(path)
            .map_err(|error| format!("MCP activity log read failed: {error}"))?;
        for line in contents.lines() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                if value.get("tool").is_some() && value.get("outcome").is_some() {
                    records.push(value);
                }
            }
        }
    }
    Ok(records.into_iter().rev().take(100).collect())
}

#[tauri::command]
fn backend_diagnostics_list() -> Result<Vec<serde_json::Value>, String> {
    let root = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(std::path::PathBuf::from))
        .ok_or_else(|| "local application-data directory is unavailable".to_owned())?;
    let directory = root.join(DEFAULT_DATABASE_DIRECTORY).join("logs");
    let mut records = Vec::new();
    for name in ["backend.previous.jsonl", "backend.jsonl"] {
        let path = directory.join(name);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() > DIAGNOSTIC_LOG_LIMIT_BYTES
        {
            continue;
        }
        let contents = std::fs::read_to_string(path)
            .map_err(|error| format!("backend diagnostics read failed: {error}"))?;
        for line in contents.lines() {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                records.push(value);
            }
        }
    }
    Ok(records.into_iter().rev().take(100).collect())
}

fn log_directory() -> Result<std::path::PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("TEMP"))
        .map(|root| {
            std::path::PathBuf::from(root)
                .join(DEFAULT_DATABASE_DIRECTORY)
                .join("logs")
        })
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "The logs folder is unavailable on this PC.".into())
}

#[tauri::command]
fn log_folder_path() -> Result<String, String> {
    Ok(log_directory()?.to_string_lossy().into_owned())
}

#[tauri::command]
fn open_logs_folder() -> Result<(), String> {
    let directory = log_directory()?;
    std::fs::create_dir_all(&directory)
        .map_err(|_| "Could not create the logs folder. Check access to your local app data.")?;
    // Fixed executable and one fixed app-owned directory; no shell expansion or
    // caller-supplied path. Explorer is deliberately visible at the user's click.
    let explorer = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .filter(|root| root.is_absolute())
        .ok_or("Windows Explorer is unavailable.")?
        .join("explorer.exe");
    std::process::Command::new(explorer)
        .arg(directory)
        .spawn()
        .map_err(|_| {
            "Could not open the logs folder. Use Copy folder path and paste it into File Explorer."
        })?;
    Ok(())
}

/// "Copy support bundle" (P2-3): zip the app version, the Windows version,
/// the last lines of the backend, shell and MCP logs, and the window's client
/// diagnostics into a new file in the logs folder, then show it selected in
/// File Explorer. Local only; nothing is sent anywhere. Returns the file name.
#[tauri::command]
fn export_support_bundle(client_diagnostics: Vec<String>) -> Result<String, String> {
    let directory = log_directory()?;
    let created = audiorouter_protocol::diagnostics::unix_time_ms();
    let bundle = support_bundle::collect(
        &directory,
        &client_diagnostics,
        support_bundle::os_version().as_deref(),
        created,
    );
    let path = support_bundle::write_zip(&directory, &bundle, created)?;
    let name = support_bundle::bundle_file_name(created);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let explorer = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .filter(|root| root.is_absolute())
            .map(|root| root.join("explorer.exe"));
        // Fixed executable; the argument is the app-owned bundle path just
        // created (Windows paths cannot contain quotes). Explorer needs the
        // `/select,"path"` form, which `arg` quoting would break.
        let revealed = explorer.is_some_and(|explorer| {
            std::process::Command::new(explorer)
                .raw_arg(format!("/select,\"{}\"", path.display()))
                .spawn()
                .is_ok()
        });
        if !revealed {
            return Err(format!(
                "Saved {name} in the logs folder, but could not open File Explorer. Use Open logs folder."
            ));
        }
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(name)
}

/// File name of the Stream Deck plugin the release installer bundles as a
/// resource (`tauri.release.conf.json`).
const STREAMDECK_PLUGIN_FILE: &str = "com.mrdesjardins.audiorouter.streamDeckPlugin";

/// Hand the bundled Stream Deck plugin to the Stream Deck app, which registers
/// the `.streamDeckPlugin` extension and asks the user to confirm the install.
#[tauri::command]
fn install_streamdeck_plugin(app: tauri::AppHandle) -> Result<(), String> {
    let plugin = app
        .path()
        .resource_dir()
        .map(|directory| directory.join(STREAMDECK_PLUGIN_FILE))
        .ok()
        .filter(|path| path.is_file())
        .ok_or("This copy of AudioRouter does not include the Stream Deck plugin. Download it from the release page.")?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = plugin
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        // SAFETY: the path is the app's own fixed resource file, not caller input.
        // Both strings are NUL-terminated and stay alive throughout
        // ShellExecuteW; the default handler (Stream Deck) opens it.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        // SE_ERR_NOASSOC (31): nothing handles .streamDeckPlugin files.
        if result.0 as isize == 31 {
            return Err(
                "Install the Stream Deck app (version 7.1 or newer) first, then try again.".into(),
            );
        }
        if result.0 as isize <= 32 {
            return Err(
                "Could not open the Stream Deck plugin. Is the Stream Deck app installed?".into(),
            );
        }
    }
    #[cfg(not(windows))]
    let _ = plugin;
    Ok(())
}

/// The packaged CLI beside the running shell, preferring the resource copy
/// that the release installs. Every desktop MCP path resolves it the same way.
fn mcp_cli_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, &'static str> {
    let sibling = std::env::current_exe()
        .map_err(|_| "AudioRouter's local MCP executable is unavailable.")?
        .with_file_name("audiorouter-cli.exe");
    let resource = app
        .path()
        .resource_dir()
        .ok()
        .map(|directory| directory.join("audiorouter-cli.exe"));
    Ok(resource.filter(|path| path.is_file()).unwrap_or(sibling))
}

#[tauri::command]
fn mcp_setup_info(
    app: tauri::AppHandle,
    state: State<'_, ShellState>,
) -> Result<serde_json::Value, String> {
    let cli = mcp_cli_path(&app)?;
    let printable_cli = mcp_config_path(&cli);
    Ok(serde_json::json!({
        "cliPath": printable_cli,
        "cliAvailable": cli.is_file(),
        "coworkPluginAvailable": cfg!(windows),
        "localVerificationAvailable": cfg!(windows) && !state.external_pipe,
        "databasePath": state.database_path.to_string_lossy(),
        "pipeName": state.pipe_name,
        "transport": "local named pipe",
    }))
}

/// Use an ordinary drive path in assistant configs when it fits MAX_PATH.
/// Some launchers treat the Win32 verbatim prefix as configuration syntax.
fn mcp_config_path(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if let Some(plain) = text.strip_prefix(r"\\?\") {
        if plain.as_bytes().get(1..3) == Some(b":\\") && plain.encode_utf16().count() < 260 {
            return plain.to_owned();
        }
    }
    text.into_owned()
}

/// One preflight at a time; a second click is refused rather than queued so a
/// person cannot pile up child processes.
#[derive(Default)]
struct McpLocalCheck(std::sync::Arc<std::sync::Mutex<()>>);

/// Bounded, read-only preflight for one exact local client. The input is only
/// a client ID; the CLI, database and pipe come from the running shell, so a
/// caller cannot choose an executable or another database to probe.
#[cfg(windows)]
#[tauri::command]
async fn mcp_check_local_access(
    app: tauri::AppHandle,
    state: State<'_, ShellState>,
    check: State<'_, McpLocalCheck>,
    client_id: String,
) -> Result<(), String> {
    let client_id = client_id.trim().to_owned();
    if client_id.is_empty()
        || client_id.starts_with('-')
        || client_id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES
        || client_id.chars().any(char::is_control)
    {
        return Err("invalidClient".into());
    }
    let cli = mcp_cli_path(&app).map_err(|_| "missingCli")?;
    if !cli.is_file() {
        return Err("missingCli".into());
    }
    let database = state.database_path.clone();
    let pipe = state.pipe_name.clone();
    let check = check.0.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = check.try_lock().map_err(|_| "busy")?;
        run_local_mcp_access_check(&cli, &database, &pipe, &client_id)
    })
    .await
    .map_err(|_| "unavailable")?
    .map_err(str::to_owned)
}

#[cfg(windows)]
fn run_local_mcp_access_check(
    cli: &std::path::Path,
    database: &std::path::Path,
    pipe: &str,
    client_id: &str,
) -> Result<(), &'static str> {
    // The CLI refuses to start for a client that is not enrolled, so read
    // the enrollment first and give a stable category instead of a
    // misleading "incompatible" answer. This is a read-only backend call.
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("mcp-check-enrollment")),
        method: "clients.list".into(),
        params: None,
    };
    let frame = encode_frame(&request).map_err(|_| "unavailable")?;
    let response = audiorouter_transport::round_trip_with_timeout(
        pipe,
        &frame,
        std::time::Duration::from_secs(2),
    )
    .map_err(|_| "offline")?;
    let response: JsonRpcResponse = decode_frame(&response).map_err(|_| "unavailable")?;
    if response.error.is_some() {
        return Err("offline");
    }
    let enrolled = response
        .result
        .as_ref()
        .and_then(|result| result.as_array())
        .and_then(|clients| {
            clients
                .iter()
                .find(|client| client["clientId"] == client_id)
        });
    match enrolled {
        Some(client) if client["revoked"] == false => {}
        Some(_) => return Err("revoked"),
        None => return Err("unauthorized"),
    }
    mcp_tunnel::check_local_access_for_client(cli, database, pipe, client_id)
}

/// Arms or reads the exact attempt on this window's backend. There is no
/// executable, address or database argument from the WebView.
#[cfg(windows)]
#[tauri::command]
async fn mcp_local_verification(
    state: State<'_, ShellState>,
    client_id: String,
    attempt: Option<String>,
) -> Result<audiorouter_control::McpVerificationReply, String> {
    if state.external_pipe {
        return Err("unavailable".into());
    }
    let pipe = state.pipe_name.clone();
    tauri::async_runtime::spawn_blocking(move || {
        audiorouter_transport::desktop_mcp_verification(&pipe, &client_id, attempt.as_deref())
    })
    .await
    .map_err(|_| "offline")?
    .map_err(|_| "offline".into())
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "Uses the explicitly supplied built CLI and an isolated Windows pipe/database"]
fn local_mcp_access_checks_real_enrollment_and_stdio() {
    use audiorouter_control::{ClientRole, ControlPlane};
    use audiorouter_storage::Storage;

    let cli = std::path::PathBuf::from(std::env::var_os("AUDIOROUTER_COWORK_CLI").unwrap());
    let name = format!("audiorouter-mcp-check-{}", std::process::id());
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir(&folder).unwrap();
    let database = folder.join("fixture.sqlite");
    let pipe = format!(r"\\.\pipe\{name}");
    let mut seed = ControlPlane::with_storage("setup-fixture", Storage::open(&database).unwrap());
    seed.enroll_client("setup-observer", ClientRole::Observer)
        .unwrap();
    seed.enroll_client("setup-revoked", ClientRole::Observer)
        .unwrap();
    assert!(seed.revoke_client("setup-revoked").unwrap());
    drop(seed);
    let observed_storage = Storage::open(&database).unwrap();
    let backend = std::thread::spawn({
        let pipe = pipe.clone();
        let database = database.clone();
        move || {
            let plane =
                ControlPlane::with_storage("setup-fixture", Storage::open(database).unwrap());
            audiorouter_transport::serve_control_connections_as_role(
                &pipe,
                5,
                plane,
                ClientRole::Observer,
            )
            .unwrap();
        }
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status =
        encode_frame(&serde_json::json!({"jsonrpc":"2.0","id":1,"method":"status.get"})).unwrap();
    let live_epoch = loop {
        if let Ok(frame) = audiorouter_transport::round_trip(&pipe, &status) {
            let reply: JsonRpcResponse = decode_frame(&frame).unwrap();
            break reply.result.unwrap()["eventCursor"]["backendEpoch"]
                .as_u64()
                .unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "backend didn't start");
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    // Seed expired crash markers after backend startup, which legitimately
    // prunes them. Another storage startup by the preflight would delete them.
    for (index, time) in [100, 101, 102].into_iter().enumerate() {
        assert_eq!(
            observed_storage.record_recovery_crash(time).unwrap(),
            index + 1
        );
    }
    let recovery_before = observed_storage.recovery_status(102).unwrap();
    assert_eq!(
        run_local_mcp_access_check(&cli, &database, &pipe, "setup-missing"),
        Err("unauthorized")
    );
    assert_eq!(
        run_local_mcp_access_check(&cli, &database, &pipe, "setup-revoked"),
        Err("revoked")
    );
    assert_eq!(
        run_local_mcp_access_check(&cli, &database, &pipe, "setup-observer"),
        Ok(())
    );
    backend.join().unwrap();
    let recovery_after = observed_storage.recovery_status(102).unwrap();
    // The test's explicit claim, after shutdown, must be the next epoch.
    let next_epoch = observed_storage.claim_backend_epoch().unwrap();
    assert_eq!(
        (recovery_after, next_epoch),
        (recovery_before, live_epoch + 1),
        "preflight changed durable recovery or claimed a backend epoch"
    );
    drop(observed_storage);
    std::fs::remove_dir_all(folder).unwrap();
}

#[cfg(windows)]
#[tauri::command]
async fn mcp_export_cowork_plugin(
    app: tauri::AppHandle,
    state: State<'_, ShellState>,
) -> Result<String, String> {
    let cli = mcp_cli_path(&app)?;
    let folder = app
        .path()
        .download_dir()
        .map_err(|_| "Your Downloads folder is unavailable.")?;
    let database = state.database_path.clone();
    let pipe = state.pipe_name.clone();
    tauri::async_runtime::spawn_blocking(move || {
        cowork_plugin::export(&cli, &database, &pipe, &folder)
            .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|_| "Could not export the Cowork plugin.")?
}

#[cfg(windows)]
fn mcp_tunnel_runtime_path(app: &tauri::AppHandle) -> std::path::PathBuf {
    const RUNTIME_FILE: &str = "tunnel-client-runtime.exe";
    app.path()
        .resource_dir()
        .ok()
        .map(|directory| directory.join(RUNTIME_FILE))
        .filter(|path| path.is_file())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|path| path.with_file_name(RUNTIME_FILE))
                .filter(|path| path.is_file())
        })
        .unwrap_or_else(|| std::path::PathBuf::from(RUNTIME_FILE))
}

#[cfg(windows)]
#[tauri::command]
fn mcp_tunnel_status(
    app: tauri::AppHandle,
    service: State<'_, mcp_tunnel::McpTunnelService>,
) -> mcp_tunnel::TunnelStatus {
    mcp_tunnel::current_status(&service, &mcp_tunnel_runtime_path(&app))
}

#[cfg(windows)]
#[tauri::command]
fn mcp_tunnel_configure(
    service: State<'_, mcp_tunnel::McpTunnelService>,
    tunnel_id: String,
    runtime_key: String,
) -> Result<(), String> {
    mcp_tunnel::disconnect(&service)?;
    mcp_tunnel::configure(tunnel_id, runtime_key)
}

#[cfg(windows)]
#[tauri::command]
fn mcp_tunnel_connect(
    app: tauri::AppHandle,
    service: State<'_, mcp_tunnel::McpTunnelService>,
    state: State<'_, ShellState>,
) -> Result<mcp_tunnel::TunnelStatus, String> {
    let runtime = mcp_tunnel_runtime_path(&app);
    let cli = mcp_cli_path(&app)?;
    mcp_tunnel::start(
        &service,
        &runtime,
        &cli,
        &state.database_path,
        &state.pipe_name,
    )
}

#[cfg(windows)]
#[tauri::command]
fn mcp_tunnel_disconnect(service: State<'_, mcp_tunnel::McpTunnelService>) -> Result<(), String> {
    mcp_tunnel::disconnect(&service)
}

#[cfg(windows)]
#[tauri::command]
fn mcp_tunnel_forget(service: State<'_, mcp_tunnel::McpTunnelService>) -> Result<(), String> {
    mcp_tunnel::forget(&service)
}

#[cfg(windows)]
#[tauri::command]
fn mcp_open_setup_page(page: String) -> Result<(), String> {
    let url = match page.as_str() {
        "tunnels" => "https://platform.openai.com/settings/organization/tunnels",
        "apiKeys" => "https://platform.openai.com/settings/organization/api-keys",
        "chatgptConnectors" => "https://chatgpt.com/#settings/Connectors",
        _ => return Err("That setup page is not supported.".into()),
    };
    std::process::Command::new("explorer.exe")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|_| "Windows could not open the setup page in your browser.".into())
}

/// Apply the current user's reversible sign-in registration. This command is
/// deliberately separate from audio/session control and has no elevation
/// path; callers must invoke it explicitly after the startup consent flow.
#[tauri::command]
fn startup_register(enabled: bool) -> Result<String, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("startup executable lookup failed: {error}"))?;
    let command_line = startup::command_line(&executable)?;
    startup::apply(enabled, &executable)?;
    Ok(command_line)
}

#[tauri::command]
fn startup_status() -> Result<&'static str, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("startup executable lookup failed: {error}"))?;
    Ok(if startup::is_registered(&executable)? {
        "registered"
    } else {
        "unregistered"
    })
}

fn session_initialization_script(session_id: &str, frontend_probe: bool) -> String {
    let encoded = serde_json::to_string(session_id).expect("session id is serializable");
    let probe = if frontend_probe {
        "window.__AUDIO_ROUTER_FRONTEND_PROBE__ = true;"
    } else {
        ""
    };
    format!(
        "window.__AUDIO_ROUTER_SESSION_ID__ = {encoded};window.__AUDIO_ROUTER_HOST__ = {{sessionId: {encoded}, transport: {{send: (request) => window.__TAURI_INTERNALS__.invoke('rpc_request', {{request}})}}}};{probe}"
    )
}

fn default_database_path() -> Result<std::path::PathBuf, String> {
    let root = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| "LOCALAPPDATA is unavailable; set AUDIOROUTER_DATABASE".to_owned())?;
    Ok(std::path::PathBuf::from(root)
        .join(DEFAULT_DATABASE_DIRECTORY)
        .join(DEFAULT_DATABASE_FILE))
}

#[cfg(windows)]
fn record_backend_failure(database: &std::path::Path) -> Option<usize> {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Storage::open(database)
        .and_then(|storage| storage.record_recovery_crash(timestamp))
        .inspect_err(|error| log_storage_failure("recordBackendFailure", error))
        .ok()
}

/// `None` when the database cannot be read; the failure is logged, since the
/// caller treats it as "not in safe mode" (review 2026-11-01, P2-9).
#[cfg(windows)]
fn recovery_safe_mode(database: &std::path::Path) -> Option<bool> {
    Storage::open(database)
        .and_then(|storage| storage.recovery_safe_mode())
        .inspect_err(|error| log_storage_failure("recoverySafeMode", error))
        .ok()
}

/// A bounded `shell.jsonl` record of a database read the shell could not
/// make: the operation and the error category only, never paths or SQLite
/// text.
#[cfg(windows)]
fn log_storage_failure(operation: &'static str, error: &audiorouter_storage::StorageError) {
    let category = match error {
        audiorouter_storage::StorageError::NewerSchema { .. } => "newerSchema",
        audiorouter_storage::StorageError::CorruptDatabase(_) => "corruptDatabase",
        audiorouter_storage::StorageError::Sql(_) => "sql",
        audiorouter_storage::StorageError::Io(_) => "io",
        _ => "other",
    };
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("storage")),
        method: "shell.storageFailure".into(),
        params: None,
    };
    log_shell_rpc(
        &request,
        &Ok(JsonRpcResponse::success(
            request.id.clone(),
            serde_json::json!({"state": format!("{operation}:{category}")}),
        )),
    );
}

#[cfg(any(windows, test))]
fn database_open_error(error: audiorouter_storage::StorageError) -> String {
    match error {
        audiorouter_storage::StorageError::NewerSchema { found, supported } => format!(
            "This database was written by a newer AudioRouter (schema {found}; this app supports {supported}). Update AudioRouter to open it."
        ),
        error => format!("backend database open failed: {error:?}"),
    }
}

#[test]
fn newer_database_requests_update_instead_of_corruption_recovery() {
    let message = database_open_error(audiorouter_storage::StorageError::NewerSchema {
        found: 99,
        supported: 4,
    });
    assert!(message.contains("written by a newer AudioRouter"));
    assert!(message.contains("Update AudioRouter"));
    assert!(!message.contains("corrupt"));
}

fn default_desktop_session() -> Session {
    Session {
        id: EntityId::new(DESKTOP_SESSION_ID),
        name: "AudioRouter desktop".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![
            Node {
                id: EntityId::new("desktop-input"),
                kind: NodeKind::PhysicalInput,
                type_version: 1,
                name: "Input device".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![Port {
                    name: "main".into(),
                    direction: PortDirection::Output,
                    channels: 2,
                }],
            },
            Node {
                id: EntityId::new("desktop-gain"),
                kind: NodeKind::Gain,
                type_version: 1,
                name: "Neutral gain".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::Map::from_iter([("gainDb".into(), serde_json::json!(0.0))]),
                ports: vec![
                    Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: 2,
                    },
                    Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: 2,
                    },
                ],
            },
            Node {
                id: EntityId::new("desktop-output"),
                kind: NodeKind::PhysicalOutput,
                type_version: 1,
                name: "Output device".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![Port {
                    name: "main".into(),
                    direction: PortDirection::Input,
                    channels: 2,
                }],
            },
        ],
        edges: vec![
            Edge {
                id: EntityId::new("desktop-input-gain"),
                source_node: EntityId::new("desktop-input"),
                source_port: "main".into(),
                destination_node: EntityId::new("desktop-gain"),
                destination_port: "in".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            },
            Edge {
                id: EntityId::new("desktop-gain-output"),
                source_node: EntityId::new("desktop-gain"),
                source_port: "out".into(),
                destination_node: EntityId::new("desktop-output"),
                destination_port: "main".into(),
                matrix: vec![1.0, 0.0, 0.0, 1.0],
                enabled: true,
            },
        ],
    }
}

#[cfg(windows)]
fn prepare_configured_native_worker(
    plane: &mut ControlPlane,
    session_id: EntityId,
) -> Result<bool, String> {
    let Some(capture_id) = std::env::var_os("AUDIOROUTER_CAPTURE_ENDPOINT_ID") else {
        return Ok(false);
    };
    let Some(render_id) = std::env::var_os("AUDIOROUTER_RENDER_ENDPOINT_ID") else {
        return Err(
            "AUDIOROUTER_CAPTURE_ENDPOINT_ID requires AUDIOROUTER_RENDER_ENDPOINT_ID".into(),
        );
    };
    let capture_id = capture_id
        .to_str()
        .ok_or_else(|| "capture endpoint ID is not valid UTF-8".to_owned())?;
    let render_id = render_id
        .to_str()
        .ok_or_else(|| "render endpoint ID is not valid UTF-8".to_owned())?;
    let endpoints = audiorouter_windows_audio::enumerate_active_endpoints()
        .map_err(|error| format!("endpoint inventory for native worker failed: {error:?}"))?;
    let capture = endpoints
        .iter()
        .find(|endpoint| {
            endpoint.id == capture_id
                && endpoint.direction == audiorouter_windows_audio::EndpointDirection::Capture
        })
        .ok_or_else(|| "configured capture endpoint is not an active exact match".to_owned())?;
    let render = endpoints
        .iter()
        .find(|endpoint| {
            endpoint.id == render_id
                && endpoint.direction == audiorouter_windows_audio::EndpointDirection::Render
        })
        .ok_or_else(|| "configured render endpoint is not an active exact match".to_owned())?;
    plane
        .prepare_native_endpoint_worker(session_id, capture, render, 0, 3, 100)
        .map_err(|error| format!("native endpoint worker preparation failed: {error:?}"))?;
    Ok(true)
}

fn start_owned_backend(pipe_name: &str) -> Result<Option<std::thread::JoinHandle<()>>, String> {
    if std::env::var_os("AUDIOROUTER_CONTROL_PIPE").is_some() {
        return Ok(None);
    }
    #[cfg(not(windows))]
    {
        let _ = pipe_name;
        return Ok(None);
    }
    #[cfg(windows)]
    {
        let database = std::env::var_os("AUDIOROUTER_DATABASE")
            .map(std::path::PathBuf::from)
            .map(Ok)
            .unwrap_or_else(default_database_path)?;
        if !database.is_absolute() {
            return Err("AUDIOROUTER_DATABASE must be an absolute path".into());
        }
        if let Some(parent) = database.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("backend database directory creation failed: {error}"))?;
        }
        let pipe_name = pipe_name.to_owned();
        publish_backend_state(backend_state::BackendState::new(
            backend_state::Phase::Starting,
            backend_state::Reason::None,
            0,
        ));
        let handle = std::thread::Builder::new()
            .name("audiorouter-control".into())
            .spawn(move || {
                OWNED_BACKEND_RUNNING.store(true, std::sync::atomic::Ordering::Release);
                let _liveness = BackendLiveness;
                publish_backend_state(backend_state::BackendState::new(
                    backend_state::Phase::Starting, backend_state::Reason::None, 0));
                let mut supervisor = BackendSupervisor::default();
                // The control plane writes its playing, non-recording sessions
                // here; it survives the plane's panic (RES-2).
                let running_witness =
                    std::sync::Arc::new(std::sync::Mutex::new(Vec::<EntityId>::new()));
                if PREVIOUS_PROCESS_INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = record_backend_failure(&database);
                }
                let mut safe_mode = recovery_safe_mode(&database).unwrap_or(false);
                if safe_mode {
                    eprintln!("AudioRouter control backend starting in durable safe mode; routes remain stopped");
                }
                // The full page scan runs once per app start; a restart after
                // a backend failure reopens without it (review 2026-11-01, P2-9).
                let mut integrity_checked = false;
                let mut backup_helper_started = false;
                loop {
                    // A panic is a backend failure like any other: count it and
                    // restart, never leave the tray running with no backend.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
                    // ControlPlane contains COM-backed endpoint state and is
                    // deliberately constructed on the serving thread.
                    let storage = if integrity_checked {
                        Storage::open(&database)
                    } else {
                        Storage::open_checked(&database)
                    }
                    .inspect_err(|error| {
                        log_storage_failure("backendOpen", error);
                        publish_backend_state(backend_state::BackendState::storage_failure(error));
                    })
                    .map_err(database_open_error)?;
                    integrity_checked = true;
                    if !backup_helper_started {
                        let backup_database = database.clone();
                        std::thread::Builder::new().name("audiorouter-daily-backup".into())
                            .spawn(move || loop {
                                let now = audiorouter_protocol::diagnostics::unix_time_ms() / 1000;
                                if let Err(error) = Storage::ensure_daily_backup(&backup_database, now) {
                                    log_storage_failure("dailyBackup", &error);
                                }
                                std::thread::sleep(std::time::Duration::from_secs(60));
                            }).map_err(|_| "daily backup helper could not start".to_owned())?;
                        backup_helper_started = true;
                    }
                    let sid = audiorouter_transport::current_user_sid().map_err(|error| {
                        format!("current user identity lookup failed: {error:?}")
                    })?;
                    let mut enrollment = storage
                        .load_client_enrollment(&sid)
                        .map_err(|error| format!("backend enrollment lookup failed: {error:?}"))?;
                    if enrollment.as_ref().is_some_and(|(_, revoked)| *revoked) {
                        publish_backend_state(backend_state::BackendState::new(
                            backend_state::Phase::Stopped, backend_state::Reason::EnrollmentRevoked, 0));
                        return Err("the current user enrollment is revoked".into());
                    }
                    let mut plane = ControlPlane::with_storage("desktop-shell", storage);
                    plane.set_running_witness(running_witness.clone());
                    if enrollment.is_none() {
                        // The shell is the user's authenticated local editor:
                        // grant graph/session control on first launch. Device
                        // administration remains outside this built-in role.
                        plane
                            .enroll_client(&sid, ClientRole::Operator)
                            .map_err(|error| {
                                format!("initial operator enrollment failed: {error:?}")
                        })?;
                        // The first launch of a fresh install is now an
                        // operator: it must get the same desktop grant as
                        // every later launch, not a narrower fallback.
                        enrollment = Some(("operator".into(), false));
                    }
                    // Rehydrate only the previously persisted, user-approved
                    // startup policy. A disabled policy is intentionally a
                    // no-op so the shell never deletes a value it did not
                    // create; explicit disable goes through the consent flow.
                    let startup = plane
                        .dispatch(JsonRpcRequest {
                            jsonrpc: "2.0".into(),
                            id: Some(serde_json::json!("startup-rehydrate")),
                            method: "startup.get".into(),
                            params: None,
                        })
                        .result
                        .and_then(|result| result.get("enabled").and_then(serde_json::Value::as_bool))
                        .unwrap_or(false);
                    if startup {
                        match std::env::current_exe()
                            .map_err(|error| format!("startup executable lookup failed: {error}"))
                            .and_then(|executable| startup::apply(true, &executable))
                        {
                            Ok(()) => eprintln!("AudioRouter sign-in startup registration rehydrated"),
                            Err(error) => eprintln!("AudioRouter startup registration unavailable: {error}"),
                        }
                    }
                    let session_id = plane.ensure_default_session(default_desktop_session())
                        .map_err(|error| format!("default desktop session creation failed: {error:?}"))?;
                    if !safe_mode && std::env::var_os("AUDIOROUTER_CAPTURE_ENDPOINT_ID").is_some() {
                        match prepare_configured_native_worker(&mut plane, session_id.clone()) {
                            Ok(true) => eprintln!("AudioRouter native endpoint worker prepared; session start remains explicit"),
                            Ok(false) => unreachable!("configured native worker returned false"),
                            Err(error) => eprintln!("AudioRouter native endpoint worker unavailable: {error}"),
                        }
                    }
                    let device_admin_opt_in = std::env::var_os("AUDIOROUTER_ALLOW_DEVICE_ADMIN")
                        .is_some_and(|value| value == "1");
                    if device_admin_opt_in {
                        eprintln!("AudioRouter device-administration process grant enabled by explicit opt-in");
                    }
                    let grant = match select_shell_grant(device_admin_opt_in, enrollment.as_ref())? {
                        Some(grant) => grant,
                        None => plane
                            .grant_for_client(&sid)
                            .map_err(|error| format!("current user enrollment lookup failed: {error:?}"))?
                            .ok_or_else(|| "current user is not enrolled".to_owned())?,
                    };
                        publish_backend_state(backend_state::BackendState::new(
                            if safe_mode { backend_state::Phase::SafeMode } else { backend_state::Phase::Running },
                            backend_state::Reason::None, supervisor.failure_count(std::time::Instant::now())));
                        audiorouter_transport::serve_control_connections_forever_with_grant(
                            &pipe_name, plane, grant,
                        )
                        .map_err(|error| format!("control backend stopped: {error:?}"))
                    }))
                    .unwrap_or_else(|_| Err("control backend panicked".into()));
                    match result {
                        Ok(()) => {
                            publish_backend_state(backend_state::BackendState::new(
                                backend_state::Phase::Stopped, backend_state::Reason::None, 0));
                            break;
                        },
                        Err(error) => {
                            // Preserve actionable storage failures instead of
                            // hiding them behind repeated connection retries.
                            if backend_state::get().phase == backend_state::Phase::Stopped {
                                break;
                            }
                            if safe_mode {
                                if recovery_safe_mode(&database) != Some(false) {
                                    publish_backend_state(backend_state::BackendState::new(
                                        backend_state::Phase::Stopped, backend_state::Reason::RepeatedFailures,
                                        supervisor.failure_count(std::time::Instant::now())));
                                    eprintln!(
                                        "AudioRouter safe-mode control backend stopped: {error}; backend thread exiting"
                                    );
                                    break;
                                }
                                safe_mode = false;
                                supervisor = BackendSupervisor::default();
                                eprintln!("AudioRouter safe mode was explicitly cleared; bounded backend supervision resumed");
                            }
                            let now = std::time::Instant::now();
                            let durable_failures = record_backend_failure(&database);
                            let decision = supervisor.record_failure(now);
                            let count = durable_failures.unwrap_or_else(|| supervisor.failure_count(now));
                            publish_backend_state(backend_state::BackendState::new(
                                if count >= 3 { backend_state::Phase::SafeMode } else { backend_state::Phase::Restarting },
                                if count >= 3 { backend_state::Reason::RepeatedFailures } else { backend_state::Reason::BackendFailure },
                                count));
                            if durable_failures.is_some_and(|count| count >= 3) {
                                eprintln!(
                                    "AudioRouter control backend stopped: {error}; entering durable safe mode with routes stopped"
                                );
                                safe_mode = true;
                                std::thread::sleep(std::time::Duration::from_millis(500));
                                continue;
                            }
                            match decision {
                                BackendRestartDecision::Restart { delay } => {
                                    eprintln!(
                                        "AudioRouter control backend stopped: {error}; restarting after {} ms ({} recent failures)",
                                        delay.as_millis(),
                                        supervisor.failure_count(now),
                                    );
                                    let witnessed = running_witness
                                        .lock()
                                        .map(|mut slot| std::mem::take(&mut *slot))
                                        .unwrap_or_default()
                                        .into_iter()
                                        .map(|id| id.as_str().to_owned())
                                        .collect();
                                    let restore = backend_supervisor::sessions_to_restore(
                                        safe_mode,
                                        supervisor.failure_count(now),
                                        durable_failures,
                                        witnessed,
                                    );
                                    if !restore.is_empty() {
                                        spawn_route_restore(pipe_name.clone(), restore);
                                    }
                                    std::thread::sleep(delay);
                                }
                                BackendRestartDecision::StopSafeMode => {
                                    eprintln!(
                                        "AudioRouter control backend stopped: {error}; entering safe mode with routes stopped"
                                    );
                                    safe_mode = true;
                                    std::thread::sleep(std::time::Duration::from_millis(500));
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|error| format!("backend thread creation failed: {error}"))?;
        Ok(Some(handle))
    }
}

/// Play the witnessed routes again once the restarted backend answers
/// (RES-2). Runs beside the supervisor, which is about to serve again.
#[cfg(windows)]
fn spawn_route_restore(pipe_name: String, session_ids: Vec<String>) {
    let spawned = std::thread::Builder::new()
        .name("audiorouter-route-restore".into())
        .spawn(move || {
            let language = tray_language();
            let outcome = tray_playback::restore_after_restart(
                &mut backend_call(&pipe_name),
                &session_ids,
                40,
                std::time::Duration::from_millis(250),
                &language,
            );
            let request = JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(serde_json::json!("route-restore")),
                method: "shell.routeRestore".into(),
                params: None,
            };
            let state = if outcome.is_ok() {
                "restored"
            } else {
                "notRestored"
            };
            log_shell_rpc(
                &request,
                &Ok(JsonRpcResponse::success(
                    request.id.clone(),
                    serde_json::json!({"state": state, "routes": session_ids.len()}),
                )),
            );
        });
    if spawned.is_err() {
        eprintln!("AudioRouter route restore thread could not start");
    }
}

fn tray_status_text(response: &JsonRpcResponse, language: &str) -> String {
    let Some(result) = response.result.as_ref() else {
        return ui_language::text(language, "native.statusUnavailable").to_owned();
    };
    let active = result
        .get("activeSessionCount")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let muted = result
        .get("privacyMute")
        .and_then(|value| value.get("muted"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let mic = ui_language::text(
        language,
        if muted {
            "native.micMuted"
        } else {
            "native.micOn"
        },
    );
    match active {
        0 => ui_language::format(language, "native.stoppedStatus", &[("mic", mic)]),
        1 => ui_language::format(language, "native.playingStatus", &[("mic", mic)]),
        count => {
            let count = count.to_string();
            ui_language::format(
                language,
                "native.playingSessionsStatus",
                &[("count", &count), ("mic", mic)],
            )
        }
    }
}

/// The tray Play/Stop item names the action it will take.
fn tray_playback_label(active: Option<u64>, language: &str) -> String {
    match active {
        Some(count) if count > 0 => ui_language::text(language, "native.stopAudio"),
        _ => ui_language::text(language, "native.play"),
    }
    .to_owned()
}

/// Number of playing sessions from `status.get`; `None` when unknown.
fn tray_active_sessions(response: &JsonRpcResponse) -> Option<u64> {
    response
        .result
        .as_ref()?
        .get("activeSessionCount")?
        .as_u64()
}

fn tray_recording_text(response: &JsonRpcResponse, language: &str) -> String {
    let unavailable = || ui_language::text(language, "native.liveRecordersUnavailable").to_owned();
    let Some(result) = response.result.as_ref() else {
        return unavailable();
    };
    let Some(items) = result
        .as_array()
        .or_else(|| result.get("items").and_then(serde_json::Value::as_array))
    else {
        return unavailable();
    };
    let count = |state: &str| {
        items
            .iter()
            .filter(|item| item.get("state").and_then(serde_json::Value::as_str) == Some(state))
            .count()
    };
    // Name only the states that are present, so the usual case reads plainly.
    let parts = [
        ("recording", "native.recorderActive"),
        ("paused", "native.recorderPaused"),
        ("armed", "native.recorderArmed"),
        ("failed", "native.recorderFailed"),
    ]
    .iter()
    .filter_map(|(state, label)| match count(state) {
        0 => None,
        n => Some(format!("{n} {}", ui_language::text(language, label))),
    })
    .collect::<Vec<_>>();
    if parts.is_empty() {
        ui_language::text(language, "native.notRecording").to_owned()
    } else {
        ui_language::format(
            language,
            "native.recorders",
            &[("parts", &parts.join(" · "))],
        )
    }
}

#[cfg(test)]
fn tray_stop_succeeded(response: &JsonRpcResponse) -> bool {
    response
        .result
        .as_ref()
        .and_then(|result| result.get("state"))
        .and_then(serde_json::Value::as_str)
        == Some("stopped")
}

/// Extract the bounded set of currently running sessions from the
/// authoritative status response. A malformed or over-capacity response is
/// rejected so tray quit cannot claim that every session was stopped.
#[cfg(test)]
fn tray_active_session_ids(response: &JsonRpcResponse) -> Option<Vec<String>> {
    let result = response.result.as_ref()?;
    let items = result.get("activeSessionIds")?.as_array()?;
    let count = result.get("activeSessionCount")?.as_u64()?;
    if count > 2 || items.len() != count as usize {
        return None;
    }
    let ids: Vec<String> = items
        .iter()
        .map(|value| {
            let id = value.as_str()?.to_owned();
            (!id.is_empty()).then_some(id)
        })
        .collect::<Option<_>>()?;
    if ids
        .iter()
        .any(|id| ids.iter().filter(|other| *other == id).count() != 1)
    {
        return None;
    }
    Some(ids)
}

#[cfg(test)]
fn tray_recorders_to_finalize_all(
    response: &JsonRpcResponse,
) -> Option<Vec<(String, Option<String>, u64)>> {
    let items = response.result.as_ref()?.as_array()?;
    if items.len() > 8 {
        return None;
    }
    let mut to_finalize = Vec::new();
    for item in items {
        let object = item.as_object()?;
        let session_id = object.get("sessionId")?.as_str()?.to_owned();
        if session_id.is_empty() {
            return None;
        }
        let state = object.get("state")?.as_str()?;
        let last_frame = match object.get("lastFrame")? {
            value if value.is_null() => None,
            value => Some(value.as_u64()?),
        };
        let node_id = match object.get("nodeId") {
            None => None,
            Some(value) if value.is_null() => None,
            Some(value) => Some(value.as_str()?.to_owned()),
        };
        if !matches!(
            state,
            "idle" | "armed" | "recording" | "paused" | "stopping" | "completed" | "failed"
        ) {
            return None;
        }
        if matches!(state, "armed" | "recording" | "paused" | "stopping") {
            to_finalize.push((session_id, node_id, last_frame?));
        }
    }
    Some(to_finalize)
}

fn tray_privacy_muted(response: &JsonRpcResponse) -> Option<bool> {
    response
        .result
        .as_ref()
        .and_then(|result| result.get("privacyMute"))
        .and_then(|mute| mute.get("muted"))
        .and_then(serde_json::Value::as_bool)
}

/// The tray items whose text or availability follows the backend.
struct TrayItems<R: Runtime> {
    status: MenuItem<R>,
    recordings: MenuItem<R>,
    playback: MenuItem<R>,
    open: MenuItem<R>,
    quit: MenuItem<R>,
}

// Manual: derive would require `R: Clone`, which runtimes are not.
impl<R: Runtime> Clone for TrayItems<R> {
    fn clone(&self) -> Self {
        Self {
            status: self.status.clone(),
            recordings: self.recordings.clone(),
            playback: self.playback.clone(),
            open: self.open.clone(),
            quit: self.quit.clone(),
        }
    }
}

impl<R: Runtime> TrayItems<R> {
    /// Refresh the labels that do not come from the backend. Dynamic status
    /// and recording lines refresh separately from `status.get`.
    fn apply_language(&self) {
        let language = tray_language();
        let text = |key: &str| ui_language::text(&language, key);
        let _ = self.open.set_text(text("native.open"));
        let _ = self.playback.set_text(text("native.play"));
        let _ = self.quit.set_text(text("native.quit"));
        let _ = self.status.set_text(text("native.statusUnavailable"));
        let _ = self
            .recordings
            .set_text(text("native.recordingStatusUnavailable"));
    }
}

fn refresh_tray_status<R: Runtime>(items: &TrayItems<R>, pipe_name: &str) {
    let TrayItems {
        status,
        recordings,
        playback,
        ..
    } = items;
    let language = tray_language();
    let status_request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("tray-status")),
        method: "status.get".into(),
        params: None,
    };
    let response = forward_rpc_request(&status_request, pipe_name).ok();
    let text = response
        .as_ref()
        .map(|response| tray_status_text(response, &language))
        .unwrap_or_else(|| ui_language::text(&language, "native.statusUnavailable").to_owned());
    let _ = status.set_text(text);
    // One item that names what it will do: a greyed twin was too subtle to read.
    let active = response.as_ref().and_then(tray_active_sessions);
    let _ = playback.set_text(tray_playback_label(active, &language));

    let recordings_request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("tray-recorders")),
        method: "recorders.list".into(),
        params: None,
    };
    let text = forward_rpc_request(&recordings_request, pipe_name)
        .map(|response| tray_recording_text(&response, &language))
        .unwrap_or_else(|_| {
            ui_language::text(&language, "native.liveRecordersUnavailable").to_owned()
        });
    let _ = recordings.set_text(text);
}

#[cfg(windows)]
fn log_instance_check(state: &'static str) {
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("instance-check")),
        method: "shell.instanceCheck".into(),
        params: None,
    };
    log_shell_rpc(
        &request,
        &Ok(JsonRpcResponse::success(
            request.id.clone(),
            serde_json::json!({"state": state}),
        )),
    );
}

/// Bounded record of where a panic happened. The panic message is omitted
/// (it may carry runtime text); thread name and source location suffice to
/// find the defect. Release builds have no console, so without this a
/// backend panic left no trace at all.
fn panic_log_detail(
    thread: Option<&str>,
    location: Option<&std::panic::Location<'_>>,
) -> serde_json::Value {
    serde_json::json!({
        "thread": thread.map(|name| name.chars().take(64).collect::<String>()),
        "file": location.map(|location| location.file().chars().take(160).collect::<String>()),
        "line": location.map(std::panic::Location::line),
    })
}

fn install_panic_log() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: None,
            method: "shell.panic".into(),
            params: None,
        };
        let detail = panic_log_detail(std::thread::current().name(), info.location());
        log_shell_rpc_with(
            &request,
            &Ok(JsonRpcResponse::success(None, detail)),
            true,
            ShellLogContext::default(),
        );
        default_hook(info);
    }));
}

/// Asks Windows to keep honouring this process's 1 ms timer request while the
/// window is hidden, and logs the answer once (a refusal is not fatal: the
/// plugin bridge does not depend on the timer).
#[cfg(windows)]
fn opt_out_of_timer_throttling_and_log() {
    let outcome = audiorouter_windows_audio::opt_out_of_timer_throttling();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!("timer-throttling")),
        method: "shell.timerThrottling".into(),
        params: None,
    };
    let code = match outcome {
        audiorouter_windows_audio::TimerThrottleOutcome::Refused(code) => Some(code),
        _ => None,
    };
    log_shell_rpc(
        &request,
        &Ok(JsonRpcResponse::success(
            request.id.clone(),
            serde_json::json!({"state": outcome.label(), "code": code}),
        )),
    );
}

fn main() {
    install_panic_log();
    #[cfg(windows)]
    opt_out_of_timer_throttling_and_log();
    let external_pipe = std::env::var_os("AUDIOROUTER_CONTROL_PIPE").is_some();
    let pipe_name =
        std::env::var("AUDIOROUTER_CONTROL_PIPE").unwrap_or_else(|_| DEFAULT_PIPE_NAME.to_owned());
    let database_path = std::env::var_os("AUDIOROUTER_DATABASE")
        .map(std::path::PathBuf::from)
        .map(Ok)
        .unwrap_or_else(default_database_path)
        .unwrap_or_default();
    // Claim the desktop before opening storage, enrolling, forwarding RPCs or
    // starting recovery supervision. Test/external-pipe clients own no backend.
    #[cfg(windows)]
    let startup_language = resolved_saved_language(&database_path);
    #[cfg(windows)]
    let _instance_guard = if !external_pipe {
        // Already running (often in the tray): bring that window forward.
        if instance_windows::show_running_instance(&startup_language) {
            log_instance_check("shown");
            return;
        }
        match instance_windows::claim_or_recover(&startup_language) {
            Ok(Some(guard)) => {
                log_instance_check("ready");
                Some(guard)
            }
            Ok(None) => {
                log_instance_check("cancelled");
                return;
            }
            Err(message) => {
                log_instance_check("unavailable");
                instance_windows::show_error(&message);
                return;
            }
        }
    } else {
        None
    };
    let state = ShellState {
        pipe_name,
        external_pipe,
        session_id: DESKTOP_SESSION_ID.to_owned(),
        probe_file: std::env::var_os("AUDIOROUTER_SHELL_PROBE_FILE").map(std::path::PathBuf::from),
        database_path,
    };
    let process_run = if !external_pipe && state.database_path.is_absolute() {
        match process_run::ProcessRun::begin(&state.database_path) {
            Ok(run) => {
                PREVIOUS_PROCESS_INTERRUPTED
                    .store(run.interrupted, std::sync::atomic::Ordering::Relaxed);
                if run.interrupted {
                    let request = JsonRpcRequest {
                        jsonrpc: "2.0".into(),
                        id: None,
                        method: "shell.previousProcessInterrupted".into(),
                        params: None,
                    };
                    log_shell_rpc(
                        &request,
                        &Ok(JsonRpcResponse::success(
                            None,
                            serde_json::json!({"state": "interrupted", "generation": 1}),
                        )),
                    );
                }
                Some(run)
            }
            Err(_) => {
                // If crash evidence cannot be written, do not risk an autoplay loop.
                PREVIOUS_PROCESS_INTERRUPTED.store(true, std::sync::atomic::Ordering::Relaxed);
                None
            }
        }
    } else {
        None
    };
    // Shared with the update installer, which exits without the Exit event.
    let process_run = std::sync::Arc::new(std::sync::Mutex::new(process_run));
    let app_update = app_update::AppUpdate::new(&state.database_path, process_run.clone());
    let _backend = start_owned_backend(&state.pipe_name).unwrap_or_else(|error| {
        publish_backend_state(backend_state::BackendState::new(
            backend_state::Phase::Stopped,
            backend_state::Reason::StorageUnavailable,
            0,
        ));
        eprintln!("AudioRouter backend unavailable: {error}");
        None
    });
    let session_script =
        session_initialization_script(&state.session_id, state.probe_file.is_some());
    let tray_pipe_name = state.pipe_name.clone();
    let initial_keybinds =
        shell_settings::load(&shell_settings::path_beside(&state.database_path)).keybinds;
    let keybind_service = keybinds::KeybindService::new(&initial_keybinds);
    tauri::Builder::default()
        // While this window is focused, tao's default raw-keyboard registration
        // stops WH_KEYBOARD_LL from seeing keys. `Always` removes that
        // registration. The shell does not consume raw device events.
        .device_event_filter(tauri::DeviceEventFilter::Always)
        .manage(state)
        // Rust-side only: no updater capability is granted to the page, which
        // reaches it solely through the narrow `update_*` commands.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_update)
        .manage(HttpApiState::default())
        .manage(UiUnsaved::default())
        .manage(mcp_tunnel::McpTunnelService::default())
        .manage(McpLocalCheck::default())
        .manage(keybind_service)
        .invoke_handler(tauri::generate_handler![
            backend_state,
            recovery_backups,
            restore_recovery_backup,
            rpc_request,
            quit_app,
            set_ui_unsaved,
            get_ui_draft,
            set_ui_draft,
            autoplay_get,
            autoplay_set,
            keybinds_list,
            keybinds_save,
            keybinds_set_suspended,
            api_autostart_get,
            api_autostart_set,
            http_api_control,
            http_api_addresses,
            open_release_page,
            app_update::update_status,
            app_update::update_prepare,
            app_update::update_cancel,
            update_install,
            open_donation_page,
            open_sound_settings,
            open_tool_guide,
            open_plugin_editor,
            choose_session_file,
            choose_application_executable,
            session_id,
            mcp_activity_list,
            backend_diagnostics_list,
            log_folder_path,
            open_logs_folder,
            export_support_bundle,
            install_streamdeck_plugin,
            mcp_setup_info,
            mcp_check_local_access,
            mcp_local_verification,
            mcp_export_cowork_plugin,
            mcp_tunnel_status,
            mcp_tunnel_configure,
            mcp_tunnel_connect,
            mcp_tunnel_disconnect,
            mcp_tunnel_forget,
            mcp_open_setup_page,
            startup_register,
            startup_status,
            virtual_cable_shell::manage_virtual_cable,
            virtual_cable_shell::virtual_cable_management_available,
            set_ui_language
        ])
        .setup(move |app| {
            app.state::<app_update::AppUpdate>().configure(app.handle());
            let session_script = session_script.clone();
            #[cfg(windows)]
            {
                let (transition_sender, transition_receiver) =
                    std::sync::mpsc::sync_channel(16);
                match os_transition_windows::OsTransitionListener::start(transition_sender) {
                    Ok(listener) => {
                        app.manage(listener);
                        let transition_pipe = tray_pipe_name.clone();
                        std::thread::Builder::new()
                            .name("audiorouter-os-transition-rpc".into())
                            .spawn(move || {
                                for (sequence, transition) in
                                    transition_receiver.into_iter().enumerate()
                                {
                                    let operation_key = transition_operation_key(sequence);
                                    let transition = match transition {
                                        audiorouter_control::os_transition::OsTransition::Lock => "lock",
                                        audiorouter_control::os_transition::OsTransition::SignOut => "signOut",
                                        audiorouter_control::os_transition::OsTransition::Sleep => "sleep",
                                        audiorouter_control::os_transition::OsTransition::Resume => "resume",
                                    };
                                    forward_os_transition_with_retry(
                                        &JsonRpcRequest {
                                            jsonrpc: "2.0".into(),
                                            id: Some(serde_json::json!(format!(
                                                "os-transition-{sequence}"
                                            ))),
                                            method: "system.osTransition".into(),
                                            params: Some(serde_json::json!({
                                                "transition": transition,
                                                "idempotencyKey": operation_key
                                            })),
                                        },
                                        OS_TRANSITION_RETRY_PAUSE,
                                        |request| forward_rpc_request(request, &transition_pipe),
                                        log_shell_rpc,
                                    );
                                }
                            })
                            .map_err(|error| format!("OS transition RPC thread failed: {error}"))?;
                    }
                    Err(error) => {
                        eprintln!("AudioRouter OS transition listener unavailable: {error}");
                    }
                }
            }
            let initial_language =
                resolved_saved_language(&app.state::<ShellState>().database_path);
            set_tray_language(&initial_language);
            let tick = |key: &str| ui_language::text(&initial_language, key);
            let open = MenuItem::with_id(app, "open", tick("native.open"), true, None::<&str>)?;
            let playback = MenuItem::with_id(app, "playback", tick("native.play"), true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", tick("native.quit"), true, None::<&str>)?;
            let status = MenuItem::with_id(
                app,
                "status",
                tick("native.statusUnavailable"),
                false,
                None::<&str>,
            )?;
            let recordings = MenuItem::with_id(
                app,
                "recordings",
                tick("native.recordingStatusUnavailable"),
                false,
                None::<&str>,
            )?;
            // Status first, then Open, Play/Stop, Quit (owner, 2026-11-07: the
            // old nine-line menu had too many options). The window's own X
            // closes it with audio running; the menu refreshes when opened.
            let pipe_name = tray_pipe_name.clone();
            let tray_items = TrayItems {
                status: status.clone(),
                recordings: recordings.clone(),
                playback: playback.clone(),
                open: open.clone(),
                quit: quit.clone(),
            };
            app.manage(tray_items.clone());
            let items_for_handler = tray_items.clone();
            let items_for_icon = tray_items.clone();
            let pipe_for_icon = tray_pipe_name.clone();
            let menu = Menu::with_items(
                app,
                &[
                    &status,
                    &recordings,
                    &PredefinedMenuItem::separator(app)?,
                    &open,
                    &playback,
                    &PredefinedMenuItem::separator(app)?,
                    &quit,
                ],
            )?;
            // Best-effort: reflect the backend's actual current privacy-mute
            // state in the initial icon rather than always assuming unmuted.
            // A prior fix that always started the icon at "unmuted" produced
            // no visible color change on the FIRST toggle whenever the
            // backend's real prior state was already muted (e.g. a restarted
            // shell reattaching to a persistent backend) — the icon and the
            // true state silently disagreed until a second toggle. Falls
            // back to unmuted if the backend isn't reachable yet at startup.
            let _tray = TrayIconBuilder::with_id("audiorouter")
                .icon(audio_router_tray_icon(false))
                .menu(&menu)
                .tooltip("AudioRouter")
                .on_menu_event(move |app, event| {
                    // The editor window may have been released (closed to
                    // the tray); every action works without it.
                    if event.id().as_ref() == "open" {
                        if let Err(error) = open_main_window(app) {
                            eprintln!("AudioRouter window could not open: {error}");
                        }
                        return;
                    }
                    let app = app.clone();
                    let event_id = event.id().as_ref().to_owned();
                    let pipe_name = pipe_name.clone();
                    let items_for_handler = items_for_handler.clone();
                    std::thread::spawn(move || match event_id.as_str() {
                        // Play/stop the selected session without the window.
                        "playback" => {
                            // Ask the backend now: the label may be older than the state.
                            let status_request = JsonRpcRequest {
                                jsonrpc: "2.0".into(),
                                id: Some(serde_json::json!("tray-playback-status")),
                                method: "status.get".into(),
                                params: None,
                            };
                            let playing = forward_rpc_request(&status_request, &pipe_name)
                                .ok()
                                .and_then(|response| tray_active_sessions(&response))
                                .is_some_and(|count| count > 0);
                            let mut call = backend_call(&pipe_name);
                            let language = tray_language();
                            let outcome = if !playing {
                                tray_playback::play_saved_session(&mut call, &language)
                            } else {
                                tray_playback::stop_playing(&mut call, &language)
                            };
                            match outcome {
                                Ok(_) => refresh_tray_status(&items_for_handler, &pipe_name),
                                Err(reason) => {
                                    let _ = items_for_handler.status.set_text(reason);
                                }
                            }
                        }
                        "quit" => {
                            // Route the tray through the same finalization as
                            // the window so every click gets a fresh operation
                            // key; a replayed old answer must not exit while a
                            // new recording is active.
                            match finalize_for_exit(&pipe_name, "tray-quit") {
                                Ok(()) => app.exit(0),
                                Err(_) => {
                                    let language = tray_language();
                                    let _ = items_for_handler
                                        .status
                                        .set_text(ui_language::text(&language, "native.quitRefused"));
                                }
                            }
                        }
                        _ => {}
                    });
                })
                // Refresh just before the menu opens, so it never shows stale state.
                .on_tray_icon_event(move |_tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Right,
                        button_state: MouseButtonState::Down,
                        ..
                    } = event
                    {
                        let items = items_for_icon.clone();
                        let pipe = pipe_for_icon.clone();
                        std::thread::spawn(move || refresh_tray_status(&items, &pipe));
                    }
                })
                .build(app)?;
            let initial_app = app.handle().clone();
            let initial_items = tray_items.clone();
            let initial_pipe = tray_pipe_name.clone();
            std::thread::spawn(move || {
                let request = JsonRpcRequest { jsonrpc: "2.0".into(), id: None,
                    method: "status.get".into(), params: None };
                if let Some(muted) = forward_rpc_request(&request, &initial_pipe).ok()
                    .and_then(|response| tray_privacy_muted(&response)) {
                    if let Some(tray) = initial_app.tray_by_id("audiorouter") {
                        let _ = tray.set_icon(Some(audio_router_tray_icon(muted)));
                    }
                }
                refresh_tray_status(&initial_items, &initial_pipe);
            });
            app.manage(MainWindowScript(session_script.clone()));
            // A second launch of this program shows this window instead.
            #[cfg(windows)]
            {
                let handle = app.handle().clone();
                instance_windows::listen_for_show_requests(move || {
                    let target = handle.clone();
                    let _ = handle.run_on_main_thread(move || {
                        if let Err(error) = open_main_window(&target) {
                            eprintln!("AudioRouter window could not open: {error}");
                        }
                    });
                });
            }
            // Started at sign-in (`--tray`): no window, so no WebView, until
            // the user opens it from the tray.
            if !starts_in_tray(std::env::args()) {
                open_main_window(app.handle())?;
            }
            app.state::<keybinds::KeybindService>()
                .start_listener(tray_pipe_name.clone());
            // Autoplay (Advanced): play the selected session once the
            // backend answers, with or without the window.
            let database_path = app.state::<ShellState>().database_path.clone();
            // API auto-start (Advanced), with or without the window.
            match auto_start_http_api(&database_path, &tray_pipe_name) {
                Ok(Some(listener)) => {
                    if let Ok(mut slot) = app.state::<HttpApiState>().0.lock() {
                        *slot = Some(listener);
                    }
                }
                Ok(None) => {}
                Err(reason) => eprintln!("local API did not start: {reason}"),
            }
            if !PREVIOUS_PROCESS_INTERRUPTED.load(std::sync::atomic::Ordering::Relaxed)
                && shell_settings::load(&shell_settings::path_beside(&database_path)).auto_play {
                let (items, pipe) = (tray_items.clone(), tray_pipe_name.clone());
                std::thread::spawn(move || {
                    let language = tray_language();
                    let outcome = tray_playback::autoplay(
                        &mut backend_call(&pipe),
                        40,
                        std::time::Duration::from_millis(500),
                        &language,
                    );
                    match outcome {
                        Ok(_) => refresh_tray_status(&items, &pipe),
                        Err(reason) => {
                            let _ = items.status.set_text(reason);
                        }
                    }
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(_)
                if window.label() == "main" =>
            {
                if let Some(editor) = window.get_webview_window("main") {
                    sync_editor_visibility(&editor);
                }
            }
            #[cfg(windows)]
            tauri::WindowEvent::ScaleFactorChanged { .. } if window.label() == "main" => {
                let Some(editor) = window.get_webview_window("main") else {
                    return;
                };
                // Wry refreshes its child bounds on WM_SIZE. Windows can change
                // the DPI of a maximized window without a subsequent resize.
                // Post from a worker so the UI thread reads the client size
                // after it finishes handling the native DPI message.
                tauri::async_runtime::spawn(async move {
                    let _ = editor.clone().run_on_main_thread(move || {
                        let Ok(size) = editor.inner_size() else {
                            return;
                        };
                        if size.width > 0 && size.height > 0 {
                            let _ = editor.as_ref().set_bounds(tauri::Rect {
                                position: tauri::PhysicalPosition::new(0, 0).into(),
                                size: size.into(),
                            });
                        }
                    });
                });
            }
            // Closing the editor never tears down the backend or audio; Quit
            // uses an explicit stop/finalize path. A page with unsaved edits
            // is only hidden; otherwise the WebView is released.
            tauri::WindowEvent::CloseRequested { api, .. } => {
                let unsaved = window.state::<UiUnsaved>().0.load(std::sync::atomic::Ordering::Relaxed);
                if close_action(unsaved) == CloseAction::Hide {
                    api.prevent_close();
                    let _ = window.hide();
                    if let Some(editor) = window.get_webview_window("main") {
                        sync_editor_visibility(&editor);
                    }
                }
            }
            // The next page starts clean and reports its own edits.
            tauri::WindowEvent::Destroyed => {
                window.state::<UiUnsaved>().0.store(false, std::sync::atomic::Ordering::Relaxed);
            }
            _ => {}
        })
        .build(tauri::generate_context!())
        .expect("error while building AudioRouter shell")
        .run(move |_app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let run = process_run.lock().ok().and_then(|mut run| run.take());
                if let Some(run) = run {
                    if run.finish().is_err() {
                        let request = JsonRpcRequest { jsonrpc: "2.0".into(), id: None,
                            method: "shell.processMarkerCleanup".into(), params: None };
                        log_shell_rpc(&request, &Err("marker cleanup failed".into()));
                    }
                }
            }
            if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
                if !allow_exit(code) {
                    api.prevent_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_control::ControlPlane;
    use audiorouter_domain::validate_session;

    #[test]
    fn release_page_opens_only_this_repository_for_numeric_tags() {
        assert_eq!(
            release_page_url("v0.0.9").as_deref(),
            Some("https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.9")
        );
        assert_eq!(
            release_page_url("v12.0.100").as_deref(),
            Some("https://github.com/MrDesjardins/audiorouter/releases/tag/v12.0.100")
        );
        for bad in [
            "0.0.9",
            "v0.0",
            "v0.0.9.1",
            "v0.0.9-beta",
            "v0.0.9/../../evil",
            "v0.0.x",
            "v.0.9",
            "v0.0.1234567",
            "https://evil.example/v1.2.3",
            "",
        ] {
            assert_eq!(release_page_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn donation_page_is_the_sponsors_account_named_in_funding_yml() {
        let funding = include_str!("../../.github/FUNDING.yml");
        let account = funding
            .lines()
            .find_map(|line| line.trim().strip_prefix("github: ["))
            .and_then(|rest| rest.strip_suffix(']'))
            .expect("FUNDING.yml names a GitHub Sponsors account");
        assert_eq!(
            DONATION_URL,
            format!("https://github.com/sponsors/{account}")
        );
    }

    /// Only the sign-in registration's own argument starts without a window;
    /// the program name itself never counts.
    #[test]
    fn only_the_tray_argument_starts_without_a_window() {
        let args = |list: &[&str]| {
            list.iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(starts_in_tray(args(&["shell.exe", "--tray"])));
        assert!(!starts_in_tray(args(&["shell.exe"])));
        assert!(!starts_in_tray(args(&["--tray"])), "argv[0] is the program");
        assert!(!starts_in_tray(args(&["shell.exe", "--tray=no", "--traY"])));
    }

    /// Closing to the tray frees the WebView only when nothing would be lost,
    /// and only an explicit Quit (with a code) may end the app.
    #[test]
    fn closing_the_editor_frees_the_webview_unless_edits_are_unsaved() {
        assert_eq!(close_action(false), CloseAction::Release);
        assert_eq!(close_action(true), CloseAction::Hide);
        assert!(
            !allow_exit(None),
            "the last window closing keeps the backend in the tray"
        );
        assert!(allow_exit(Some(0)), "Quit exits after finalizing");
        assert!(
            !UiUnsaved::default()
                .0
                .load(std::sync::atomic::Ordering::Relaxed),
            "a fresh page starts clean"
        );
    }

    /// Setting WebView2 arguments replaces wry's defaults, so they must be
    /// kept beside the heap cap; nothing else (no debugging port) may ship.
    #[test]
    fn webview_arguments_keep_wry_defaults_and_cap_the_js_heap() {
        let arguments = WEBVIEW_BROWSER_ARGS.split_whitespace().collect::<Vec<_>>();
        assert_eq!(
            arguments,
            [
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
                "--js-flags=--max-old-space-size=256"
            ]
        );
    }

    /// The grant of the first launch of a fresh install (enrolled just now)
    /// must equal every later launch's: the desktop grant that can accept
    /// the user's device consent. 0.0.1 served a narrower operator grant on
    /// first launch, and the opt-in variable broke the first launch.
    #[test]
    fn a_fresh_install_gets_the_full_desktop_grant_on_its_first_launch() {
        let operator = ("operator".to_owned(), false);
        let first_launch = select_shell_grant(false, Some(&operator)).unwrap().unwrap();
        assert_eq!(first_launch, ClientGrant::for_desktop_shell());
        assert!(first_launch.accepts_device_consent());
        let opted_in = select_shell_grant(true, Some(&operator)).unwrap().unwrap();
        assert_ne!(
            opted_in, first_launch,
            "the opt-in adds device administration"
        );
        // Other roles keep their enrolled grant; the opt-in needs an operator.
        let editor = ("editor".to_owned(), false);
        assert!(select_shell_grant(false, Some(&editor)).unwrap().is_none());
        assert!(select_shell_grant(true, Some(&editor)).is_err());
        assert!(select_shell_grant(true, Some(&("operator".to_owned(), true))).is_err());
    }
    use serde_json::json;

    #[test]
    fn session_initialization_script_uses_json_string_encoding() {
        let script = session_initialization_script("shell\";window.pwned=true;\\escape", false);
        assert!(script.starts_with(
            r#"window.__AUDIO_ROUTER_SESSION_ID__ = "shell\";window.pwned=true;\\escape";"#
        ));
        assert!(script.contains("window.__AUDIO_ROUTER_HOST__"));
    }

    #[test]
    fn transition_operation_keys_are_unique_across_sequences() {
        let first = transition_operation_key(0);
        let second = transition_operation_key(1);
        assert_ne!(first, second);
        assert!(first.starts_with("shell-os-transition-"));
        assert!(first.len() < 256);
    }

    fn os_transition_request() -> JsonRpcRequest {
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!("os-transition-0")),
            method: "system.osTransition".into(),
            params: Some(serde_json::json!({
                "transition": "sleep",
                "idempotencyKey": "shell-os-transition-test"
            })),
        }
    }

    /// RES-11: the sleep/lock notifier thread used to drop the result of
    /// `system.osTransition`, so a backend that was busy or restarting when
    /// Windows announced sleep left the streams open with no trace.
    #[test]
    fn os_transition_retries_once_and_logs_one_failure() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-os-transition-retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut attempts = 0;
        let accepted = forward_os_transition_with_retry(
            &os_transition_request(),
            std::time::Duration::ZERO,
            |_| {
                attempts += 1;
                Err("control pipe request failed: pipe is busy".into())
            },
            |request, response| write_shell_rpc_log(&directory, request, response),
        );
        assert!(!accepted);
        assert_eq!(attempts, 2, "one try and exactly one retry");
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let lines = log.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 1, "{log}");
        let record: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(record["method"], "system.osTransition");
        assert_eq!(record["outcome"], "transportError");
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn os_transition_recovers_on_the_retry_without_logging() {
        let mut attempts = 0;
        let mut logged = 0;
        let accepted = forward_os_transition_with_retry(
            &os_transition_request(),
            std::time::Duration::ZERO,
            |request| {
                attempts += 1;
                if attempts == 1 {
                    Err("control pipe request failed: pipe is busy".into())
                } else {
                    Ok(JsonRpcResponse::success(
                        request.id.clone(),
                        serde_json::json!({"state": "released"}),
                    ))
                }
            },
            |_, _| logged += 1,
        );
        assert!(accepted);
        assert_eq!(attempts, 2);
        assert_eq!(logged, 0, "a recovered transition is not a failure");
    }

    /// The attended 2026-12-03 wake returned this inventory error before the
    /// existing 300 ms retry succeeded. Its generic audio classification must
    /// not prevent replaying the OS transition with the original identity.
    #[test]
    fn os_transition_resume_retries_inventory_error_even_when_audio_error_is_not_retryable() {
        let mut request = os_transition_request();
        request.params.as_mut().unwrap()["transition"] = serde_json::json!("resume");
        let mut attempts = Vec::new();
        let mut logged = 0;
        let accepted = forward_os_transition_with_retry(
            &request,
            std::time::Duration::ZERO,
            |forwarded| {
                attempts.push(serde_json::to_value(forwarded).unwrap());
                if attempts.len() == 1 {
                    Ok(JsonRpcResponse {
                        jsonrpc: "2.0".into(),
                        id: forwarded.id.clone(),
                        result: None,
                        error: Some(audiorouter_protocol::JsonRpcError {
                            code: -32000,
                            message: "Windows audio operation failed".into(),
                            data: Some(serde_json::json!({
                                "code": "unsupportedFormat",
                                "operation": "inventory.getDevicePeriod",
                                "hresult": 2290679816_u32,
                                "retryable": false
                            })),
                        }),
                    })
                } else {
                    Ok(JsonRpcResponse::success(
                        forwarded.id.clone(),
                        serde_json::json!({
                            "transition": "resume",
                            "action": "revalidateBeforeRestart",
                            "endpointInventory": "refreshed",
                            "nativeSessionIds": ["desktop-session"],
                            "sessionIds": []
                        }),
                    ))
                }
            },
            |_, _| logged += 1,
        );
        assert!(accepted);
        assert_eq!(attempts, vec![serde_json::to_value(&request).unwrap(); 2]);
        assert_eq!(
            logged, 0,
            "the recovered transition has no terminal failure"
        );
        assert_eq!(OS_TRANSITION_RETRY_PAUSE.as_millis(), 300);
    }

    #[test]
    fn os_transition_success_sends_once_and_logs_nothing() {
        let mut attempts = 0;
        let mut logged = 0;
        let accepted = forward_os_transition_with_retry(
            &os_transition_request(),
            std::time::Duration::ZERO,
            |request| {
                attempts += 1;
                Ok(JsonRpcResponse::success(
                    request.id.clone(),
                    serde_json::json!({"state": "released"}),
                ))
            },
            |_, _| logged += 1,
        );
        assert!(accepted);
        assert_eq!(attempts, 1);
        assert_eq!(logged, 0);
    }

    #[test]
    fn os_transition_backend_error_answers_are_retried_and_logged_as_errors() {
        let mut attempts = 0;
        let mut failures = Vec::new();
        let accepted = forward_os_transition_with_retry(
            &os_transition_request(),
            std::time::Duration::ZERO,
            |request| {
                attempts += 1;
                Ok(JsonRpcResponse::failure(
                    request.id.clone(),
                    -32000,
                    "backend restarting",
                ))
            },
            |_, response| failures.push(response.clone()),
        );
        assert!(!accepted);
        assert_eq!(attempts, 2);
        assert_eq!(failures.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn backend_failure_markers_latch_safe_mode_after_storage_reopen() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the Unix epoch")
            .as_nanos();
        let database = std::env::temp_dir().join(format!(
            "audiorouter-shell-recovery-{process}-{suffix}.sqlite",
            process = std::process::id()
        ));
        assert_eq!(record_backend_failure(&database), Some(1));
        assert_eq!(record_backend_failure(&database), Some(2));
        assert_eq!(record_backend_failure(&database), Some(3));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock is after the Unix epoch")
            .as_secs();
        let storage = Storage::open(&database).expect("recovery database reopens");
        let status = storage.recovery_status(now).expect("recovery status");
        assert_eq!(status.recent_crashes, 3);
        assert!(status.safe_mode);
        storage
            .clear_recovery_crashes()
            .expect("safe mode clear persists");
        assert_eq!(recovery_safe_mode(&database), Some(false));
        drop(storage);
        let _ = std::fs::remove_file(&database);
        let _ = std::fs::remove_file(database.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(database.with_extension("sqlite-shm"));
    }

    /// The first route is the first thing a new user reads; a UI-only word check cannot see it.
    #[test]
    fn default_desktop_session_uses_the_plain_device_names() {
        let session = default_desktop_session();
        assert_eq!(session.nodes[0].name, "Input device");
        assert_eq!(session.nodes[2].name, "Output device");
    }

    #[test]
    fn default_desktop_session_is_a_valid_stopped_stereo_graph() {
        let session = default_desktop_session();
        assert_eq!(session.id.as_str(), DESKTOP_SESSION_ID);
        assert_eq!(session.revision, 0);
        assert_eq!(session.nodes.len(), 3);
        assert_eq!(session.edges.len(), 2);
        assert_eq!(session.nodes[1].kind, NodeKind::Gain);
        assert_eq!(
            session.nodes[1].parameters["gainDb"],
            serde_json::json!(0.0)
        );
        assert!(validate_session(&session).is_ok());
    }

    #[test]
    fn default_desktop_session_runs_through_the_neutral_gain_stage() {
        let session = default_desktop_session();
        let graph = audiorouter_engine::compile_session_at_sample_rate(
            &session,
            audiorouter_engine::RuntimeGeneration::new(1),
            48_000,
        )
        .expect("fresh desktop graph should compile");
        let mut block = audiorouter_engine::AudioBlock::new(2, 128).unwrap();
        block.channel_mut(0).unwrap().fill(0.25);
        block.channel_mut(1).unwrap().fill(-0.5);
        graph.process(&mut block);
        assert!(block.all_finite());
        assert!(block
            .channel(0)
            .unwrap()
            .iter()
            .all(|sample| (*sample - 0.25).abs() < 1.0e-6));
        assert!(block
            .channel(1)
            .unwrap()
            .iter()
            .all(|sample| (*sample + 0.5).abs() < 1.0e-6));
    }

    #[test]
    fn optional_frontend_probe_is_not_present_by_default() {
        let script = session_initialization_script("probe", false);
        assert!(!script.contains("shell-probe"));
    }

    #[test]
    fn optional_frontend_probe_uses_the_native_command() {
        let script = session_initialization_script("probe", true);
        assert!(script.contains("window.__AUDIO_ROUTER_FRONTEND_PROBE__ = true"));
    }

    #[test]
    fn native_language_matches_exact_tags_parents_and_english_fallback() {
        assert_eq!(ui_language::canonical("EN"), Some("en"));
        assert_eq!(ui_language::canonical("en-US"), None);
        assert_eq!(
            ui_language::resolve(Some("en-US"), &[]),
            "en",
            "a regional parent resolves to the supported language"
        );
        assert_eq!(
            ui_language::resolve(Some("zz"), &["de-DE".into()]),
            "en",
            "unsupported choices fall through to the system order and English"
        );
        assert_eq!(ui_language::text("en", "native.play"), "Play");
        assert_eq!(ui_language::text("en", "native.missing"), "");
        assert_eq!(
            ui_language::format("en", "native.playFailed", &[("reason", "busy")]),
            "Play failed: busy"
        );
    }

    #[test]
    fn tray_status_uses_authoritative_session_and_privacy_fields() {
        let response = JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: Some(json!("tray-status")),
            result: Some(json!({ "activeSessionCount": 2, "privacyMute": { "muted": true } })),
            error: None,
        };
        assert_eq!(
            tray_status_text(&response, "en"),
            "Playing 2 sessions · Mic muted"
        );
        let stopped = JsonRpcResponse {
            result: Some(json!({ "activeSessionCount": 0, "privacyMute": { "muted": false } })),
            ..response.clone()
        };
        assert_eq!(tray_status_text(&stopped, "en"), "Stopped · Mic on");
        assert_eq!(tray_active_sessions(&stopped), Some(0));
        let unavailable = JsonRpcResponse {
            result: None,
            ..response
        };
        assert_eq!(tray_status_text(&unavailable, "en"), "Status unavailable");
    }

    #[test]
    fn tray_playback_item_names_the_action_it_will_take() {
        assert_eq!(tray_playback_label(Some(0), "en"), "Play");
        assert_eq!(tray_playback_label(Some(2), "en"), "Stop audio");
        assert_eq!(tray_playback_label(None, "en"), "Play");
    }

    #[test]
    fn tray_recording_status_counts_each_authoritative_state() {
        let response = JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: Some(json!("tray-recorders")),
            result: Some(json!([
                { "state": "recording" }, { "state": "recording" },
                { "state": "paused" }, { "state": "armed" }, { "state": "failed" }
            ])),
            error: None,
        };
        assert_eq!(
            tray_recording_text(&response, "en"),
            "Recorders: 2 active · 1 paused · 1 armed · 1 failed"
        );
        let idle = JsonRpcResponse {
            result: Some(json!([{ "state": "stopped" }])),
            ..response
        };
        assert_eq!(tray_recording_text(&idle, "en"), "Not recording");
    }

    #[test]
    fn tray_quit_requires_an_authoritative_stopped_response() {
        let stopped = JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: Some(json!("tray-quit-stop")),
            result: Some(json!({ "state": "stopped" })),
            error: None,
        };
        assert!(tray_stop_succeeded(&stopped));
        assert!(!tray_stop_succeeded(&JsonRpcResponse {
            result: Some(json!({ "state": "failed" })),
            ..stopped.clone()
        }));
        assert!(!tray_stop_succeeded(&JsonRpcResponse {
            result: None,
            ..stopped
        }));
    }

    #[test]
    fn tray_quit_reads_a_coherent_bounded_active_session_set() {
        let response = JsonRpcResponse {
            result: Some(json!({
                "activeSessionCount": 2,
                "activeSessionIds": ["desktop", "voice"]
            })),
            ..JsonRpcResponse::failure(None, -1, "unused")
        };
        assert_eq!(
            tray_active_session_ids(&response),
            Some(vec!["desktop".to_owned(), "voice".to_owned()])
        );

        for result in [
            json!({ "activeSessionCount": 1, "activeSessionIds": ["desktop", "voice"] }),
            json!({ "activeSessionCount": 3, "activeSessionIds": ["a", "b", "c"] }),
            json!({ "activeSessionCount": 2, "activeSessionIds": ["same", "same"] }),
            json!({ "activeSessionCount": 1, "activeSessionIds": [""] }),
        ] {
            let response = JsonRpcResponse {
                result: Some(result),
                ..JsonRpcResponse::failure(None, -1, "unused")
            };
            assert_eq!(tray_active_session_ids(&response), None);
        }
    }

    #[test]
    fn tray_quit_finalizes_active_recorders_for_each_active_session() {
        let response = JsonRpcResponse {
            result: Some(json!([
                { "sessionId": "desktop", "nodeId": "desktop-rec", "state": "recording", "lastFrame": 480 },
                { "sessionId": "voice", "nodeId": null, "state": "paused", "lastFrame": 960 },
                { "sessionId": "desktop", "nodeId": null, "state": "idle", "lastFrame": null }
            ])),
            ..JsonRpcResponse::failure(None, -1, "unused")
        };
        assert_eq!(
            tray_recorders_to_finalize_all(&response),
            Some(vec![
                ("desktop".to_owned(), Some("desktop-rec".to_owned()), 480),
                ("voice".to_owned(), None, 960),
            ])
        );
    }

    #[test]
    fn tray_quit_finalizes_only_active_recorders() {
        let response = JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: Some(json!("tray-quit-recorders")),
            result: Some(json!([
                { "sessionId": DESKTOP_SESSION_ID, "nodeId": "mic-rec", "state": "recording", "lastFrame": 480 },
                { "sessionId": DESKTOP_SESSION_ID, "nodeId": null, "state": "idle", "lastFrame": null },
                { "sessionId": "other-session", "nodeId": "other-rec", "state": "recording", "lastFrame": 960 }
            ])),
            error: None,
        };
        assert_eq!(
            tray_recorders_to_finalize_all(&response),
            Some(vec![
                (
                    DESKTOP_SESSION_ID.to_owned(),
                    Some("mic-rec".to_owned()),
                    480
                ),
                (
                    "other-session".to_owned(),
                    Some("other-rec".to_owned()),
                    960
                ),
            ])
        );
    }

    #[test]
    fn tray_quit_rejects_malformed_or_over_capacity_recorder_status() {
        let malformed = JsonRpcResponse {
            result: Some(json!({ "items": [] })),
            ..JsonRpcResponse::failure(None, -1, "malformed")
        };
        assert_eq!(tray_recorders_to_finalize_all(&malformed), None);

        let over_capacity = JsonRpcResponse {
            result: Some(json!([
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null },
                { "sessionId": DESKTOP_SESSION_ID, "state": "idle", "lastFrame": null }
            ])),
            ..malformed.clone()
        };
        assert_eq!(tray_recorders_to_finalize_all(&over_capacity), None);

        let malformed_item = JsonRpcResponse {
            result: Some(json!([{ "sessionId": DESKTOP_SESSION_ID, "state": "recording" }])),
            ..malformed
        };
        assert_eq!(tray_recorders_to_finalize_all(&malformed_item), None);

        let active_without_frame = JsonRpcResponse {
            result: Some(
                json!([{ "sessionId": DESKTOP_SESSION_ID, "state": "recording", "lastFrame": null }]),
            ),
            ..malformed_item
        };
        assert_eq!(tray_recorders_to_finalize_all(&active_without_frame), None);
    }

    #[test]
    fn tray_privacy_state_requires_authoritative_status_shape() {
        let response = JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: Some(json!("tray-privacy-status")),
            result: Some(json!({ "privacyMute": { "muted": true } })),
            error: None,
        };
        assert_eq!(tray_privacy_muted(&response), Some(true));
        assert_eq!(
            tray_privacy_muted(&JsonRpcResponse {
                result: Some(json!({ "privacyMute": {} })),
                ..response.clone()
            }),
            None
        );
        assert_eq!(
            tray_privacy_muted(&JsonRpcResponse {
                result: None,
                ..response
            }),
            None
        );
    }

    #[test]
    fn probe_marker_is_create_only() {
        let path =
            std::env::temp_dir().join(format!("audiorouter-shell-marker-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        write_probe_marker(&path, br#"{"ok":true}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"ok":true}"#);
        assert!(write_probe_marker(&path, b"replacement").is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn session_log_reference_is_stable_and_does_not_expose_user_ids() {
        let first = session_log_reference("private-session").unwrap();
        assert_eq!(first, session_log_reference("private-session").unwrap());
        assert_ne!(first, session_log_reference("other-session").unwrap());
        assert_eq!(first.len(), 32);
        assert!(!first.contains("private"));
        assert!(session_log_reference("").is_none());
        assert!(session_log_reference(&"a".repeat(129)).is_none());
    }

    #[test]
    fn shell_rpc_log_carries_request_ids_and_verbose_reads_with_durations() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-correlation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let request = |method: &str| JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(1)),
            method: method.into(),
            params: Some(serde_json::json!({"path": "C:\\private"})),
        };
        let ok = Ok(JsonRpcResponse::success(
            Some(serde_json::json!(1)),
            serde_json::json!({"state": "running"}),
        ));
        let context = |request_id: &'static str, verbose: bool, source| ShellLogContext {
            request_id: Some(request_id),
            duration: Some(std::time::Duration::from_micros(2_500)),
            source,
            verbose,
        };
        // Routine reads and HTTP reads are skipped unless verbose.
        write_shell_rpc_log_with(
            &directory,
            &request("system.diagnostics"),
            &ok,
            context("POLL", false, None),
        );
        write_shell_rpc_log_with(
            &directory,
            &request("sessions.list"),
            &ok,
            context("DECK", false, Some("http")),
        );
        write_shell_rpc_log_with(
            &directory,
            &request("graph.commit"),
            &ok,
            context("K7Q2M9XD", false, None),
        );
        write_shell_rpc_log_with(
            &directory,
            &request("nodes.toggle"),
            &ok,
            context("bad id", false, Some("http")),
        );
        write_shell_rpc_log_with(
            &directory,
            &request("system.diagnostics"),
            &ok,
            context("POLL-2", true, None),
        );
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let lines = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), 3, "{log}");
        assert_eq!(lines[0]["method"], "graph.commit");
        assert_eq!(lines[0]["requestId"], "K7Q2M9XD");
        assert!(lines[0].get("durationMs").is_none());
        assert_eq!(lines[1]["method"], "nodes.toggle");
        assert_eq!(lines[1]["source"], "http");
        assert_eq!(lines[1]["requestId"], serde_json::Value::Null);
        assert_eq!(lines[2]["method"], "system.diagnostics");
        assert_eq!(lines[2]["requestId"], "POLL-2");
        assert_eq!(lines[2]["durationMs"], 2.5);
        assert_eq!(lines[2]["verbose"], true);
        assert!(!log.contains("private"));
        assert!(!log.contains("bad id"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shell_follows_the_backend_verbose_window_from_its_responses() {
        let request = |method: &str| JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(1)),
            method: method.into(),
            params: None,
        };
        let now = audiorouter_protocol::diagnostics::unix_time_ms();
        let status = |expires: Option<u64>| {
            Ok(JsonRpcResponse::success(
                Some(serde_json::json!(1)),
                serde_json::json!({"enabled": expires.is_some(), "expiresAtUnixMs": expires}),
            ))
        };
        observe_verbose_response(
            &request("diagnostics.setVerbose"),
            &status(Some(now + 60_000)),
        );
        assert!(shell_verbose_window(now).is_active(now));
        // Other methods never change it, and an implausible expiry is off.
        observe_verbose_response(&request("graph.commit"), &status(None));
        assert!(shell_verbose_window(now).is_active(now));
        observe_verbose_response(
            &request("diagnostics.getVerbose"),
            &status(Some(now + 10 * 60 * 60 * 1000)),
        );
        assert!(!shell_verbose_window(now).is_active(now));
        observe_verbose_response(
            &request("diagnostics.setVerbose"),
            &status(Some(now + 60_000)),
        );
        observe_verbose_response(&request("diagnostics.setVerbose"), &status(None));
        assert!(!shell_verbose_window(now).is_active(now));
    }

    #[test]
    fn shell_rpc_log_records_graph_counts_without_graph_contents() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-log-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(1)),
            method: "sessions.get".into(),
            params: Some(serde_json::json!({"sessionId":"test-session"})),
        };
        let response = Ok(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: request.id.clone(),
            result: Some(serde_json::json!({
                "id":"test-session",
                "revision":7,
                "nodes":[{"id":"private-node-name"}],
                "edges":[{}],
                "runtime":{"detail":"private-runtime-detail"}
            })),
            error: None,
        });
        write_shell_rpc_log(&directory, &request, &response);
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let entry: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(entry["method"], "sessions.get");
        assert_eq!(entry["detail"]["revision"], 7);
        assert_eq!(entry["detail"]["nodes"], 1);
        assert_eq!(entry["detail"]["edges"], 1);
        assert_eq!(
            entry["sessionRef"],
            session_log_reference("test-session").unwrap()
        );
        assert!(entry.get("sessionId").is_none());
        assert!(!log.contains("test-session"));
        assert!(!log.contains("private-node-name"));
        assert!(!log.contains("private-runtime-detail"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shell_rpc_failure_log_keeps_safe_kind_and_omits_message() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-error-log-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(2)),
            method: "graph.commit".into(),
            params: Some(serde_json::json!({"secret":"private-name"})),
        };
        let response = Ok(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: request.id.clone(),
            result: None,
            error: Some(audiorouter_protocol::JsonRpcError {
                code: -32001,
                message: "permission denied: GraphWrite private-name".into(),
                data: Some(serde_json::json!({"code":"permissionDenied"})),
            }),
        });
        write_shell_rpc_log(&directory, &request, &response);
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let entry: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(entry["detail"]["code"], -32001);
        assert_eq!(entry["detail"]["kind"], "permissionDenied");
        assert!(!log.contains("private-name"));
        assert!(!log.contains("GraphWrite"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shell_logs_audio_operation_build_and_hex_hresult_without_private_payload() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-audio-log-{}",
            std::process::id()
        ));
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(9)),
            method: "devices.list".into(),
            params: Some(serde_json::json!({"sessionId":{"secret":"private"}})),
        };
        let response = Ok(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: request.id.clone(),
            result: None,
            error: Some(audiorouter_protocol::JsonRpcError {
                code: -32000,
                message: "private device name".into(),
                data: Some(
                    serde_json::json!({"code":"deviceInvalidated","hresult":3758096907_u32,"operation":"inventory.openPropertyStore","retryable":true}),
                ),
            }),
        });
        write_shell_rpc_log(&directory, &request, &response);
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let entry: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(entry["detail"]["operation"], "inventory.openPropertyStore");
        assert_eq!(entry["detail"]["hresultHex"], "0xE000020B");
        assert_eq!(entry["version"], env!("CARGO_PKG_VERSION"));
        assert!(entry["buildId"].is_string());
        assert!(!log.contains("private"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shell_panic_log_keeps_location_and_thread_but_no_message() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-panic-log-{}",
            std::process::id()
        ));
        let location = std::panic::Location::caller();
        let detail = panic_log_detail(Some("audiorouter-control"), Some(location));
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: None,
            method: "shell.panic".into(),
            params: None,
        };
        write_shell_rpc_log(
            &directory,
            &request,
            &Ok(JsonRpcResponse::success(None, detail)),
        );
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let record: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(record["method"], "shell.panic");
        assert_eq!(record["detail"]["thread"], "audiorouter-control");
        assert_eq!(record["detail"]["line"], location.line());
        assert!(record["detail"]["file"]
            .as_str()
            .unwrap()
            .ends_with("main.rs"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shell_does_not_log_successful_event_polls_but_keeps_poll_failures() {
        for method in ["events.subscribe", "system.diagnostics"] {
            assert_poll_success_skipped_and_failure_kept(method);
        }
    }

    fn assert_poll_success_skipped_and_failure_kept(method: &str) {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-poll-log-{}-{method}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(10)),
            method: method.into(),
            params: None,
        };
        let ok = Ok(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: request.id.clone(),
            result: Some(serde_json::json!({})),
            error: None,
        });
        write_shell_rpc_log(&directory, &request, &ok);
        assert!(!directory.join("shell.jsonl").exists());
        write_shell_rpc_log(&directory, &request, &Err("private transport path".into()));
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        assert!(log.contains("transportError"));
        assert!(!log.contains("private"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shell_start_failure_log_records_bounded_topology_reason() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-shell-topology-log-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(3)),
            method: "session.start".into(),
            params: Some(serde_json::json!({"sessionId":"session"})),
        };
        let response = Ok(JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: request.id.clone(),
            result: None,
            error: Some(audiorouter_protocol::JsonRpcError {
                code: -32602,
                message: "\"private-path\" leads nowhere".into(),
                data: Some(serde_json::json!({
                    "code":"invalidRequest",
                    "reasons":[{"code":"unfinishedPath","nodeIds":["private-path"],"message":"private-path"}]
                })),
            }),
        });
        write_shell_rpc_log(&directory, &request, &response);
        let log = std::fs::read_to_string(directory.join("shell.jsonl")).unwrap();
        let entry: serde_json::Value = serde_json::from_str(log.trim()).unwrap();
        assert_eq!(entry["detail"]["reason"], "unfinishedPath");
        assert_eq!(entry["detail"]["kind"], "invalidRequest");
        assert!(!log.contains("private-path"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn forwards_a_request_through_the_authenticated_control_server() {
        let pipe_name = format!(r"\\.\pipe\audiorouter-shell-forward-{}", std::process::id());
        let server = {
            let pipe_name = pipe_name.clone();
            std::thread::spawn(move || {
                audiorouter_transport::serve_control_connections_as_role(
                    &pipe_name,
                    1,
                    ControlPlane::new("shell-forward-test"),
                    audiorouter_control::ClientRole::Observer,
                )
                .unwrap();
            })
        };
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "system.describe".into(),
            params: None,
        };
        let response = forward_rpc_request(&request, &pipe_name).unwrap();
        assert!(response.error.is_none());
        assert_eq!(response.result.unwrap()["protocolVersion"]["major"], 1);
        server.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_permission_refusal_keeps_its_scope_through_the_shell_transport() {
        let pipe_name = format!(r"\\.\pipe\audiorouter-shell-scope-{}", std::process::id());
        let server = {
            let pipe_name = pipe_name.clone();
            std::thread::spawn(move || {
                audiorouter_transport::serve_control_connections_as_role(
                    &pipe_name,
                    1,
                    ControlPlane::new("shell-scope-test"),
                    audiorouter_control::ClientRole::Observer,
                )
                .unwrap();
            })
        };
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "nativeEndpoints.prepare".into(),
            params: Some(json!({
                "sessionId": "session-scope",
                "captureEndpointId": "capture-scope",
                "renderEndpointId": "render-scope"
            })),
        };
        let response = forward_rpc_request(&request, &pipe_name).unwrap();
        let error = response.error.expect("Observer must be refused");
        assert_eq!(error.code, -32001);
        let data = error.data.expect("a refusal carries its data");
        assert_eq!(data["code"], "permissionDenied");
        assert_eq!(
            data["permissionScope"], "deviceAdministration",
            "the shell transport must preserve the structured scope"
        );
        server.join().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn chosen_save_destination_is_approved_and_exported_through_the_real_pipe() {
        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let pipe = format!(r"\\.\pipe\audiorouter-save-{}-{suffix}", std::process::id());
        let root = std::env::temp_dir().join(format!(
            "audiorouter-native-save-{}-{suffix}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let database = root.join("test.sqlite");
        let path = root.join("saved.audiorouter");
        let server = {
            let pipe = pipe.clone();
            std::thread::spawn(move || {
                let mut plane = ControlPlane::with_storage(
                    "native-save",
                    audiorouter_storage::Storage::open(database).unwrap(),
                );
                plane.insert_session(default_desktop_session()).unwrap();
                audiorouter_transport::serve_control_connections(
                    &pipe,
                    3,
                    plane,
                    ClientGrant::for_desktop_shell(),
                )
                .unwrap();
            })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match approve_export_after_dialog(&pipe, &path) {
                Ok(()) => break,
                Err(error) => assert!(std::time::Instant::now() < deadline, "{error}"),
            }
        }
        let request = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.exportFile".into(),
            params: Some(json!({"sessionId":DESKTOP_SESSION_ID,"path":path,"replace":true})),
        };
        assert!(forward_rpc_request(&request, &pipe)
            .unwrap()
            .error
            .is_none());
        assert!(path.is_file());
        assert!(
            forward_rpc_request(&request, &pipe)
                .unwrap()
                .error
                .is_some(),
            "approval must be used once"
        );
        server.join().unwrap();
    }
}

//! Offline M01 CLI command surface.

#![recursion_limit = "512"]

use audiorouter_control::{ClientGrant, ControlPlane};
use audiorouter_domain::{inspect_routes, validate_session, EntityId, PermissionScope};
use audiorouter_storage::Storage;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};

const MAX_CLI_API_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;

fn read_bounded_text<R: Read>(
    reader: R,
    maximum: usize,
    description: &str,
) -> Result<String, CliError> {
    let read_limit = u64::try_from(maximum)
        .ok()
        .and_then(|value| value.checked_add(1))
        .ok_or_else(|| CliError::InvalidArguments("text input limit is too large".into()))?;
    let mut document = String::new();
    reader
        .take(read_limit)
        .read_to_string(&mut document)
        .map_err(|error| CliError::Io(error.to_string()))?;
    if document.len() > maximum {
        return Err(CliError::InvalidArguments(format!(
            "{description} exceeds the {maximum}-byte limit"
        )));
    }
    Ok(document)
}

fn read_bounded_file(
    path: &std::path::Path,
    maximum: usize,
    description: &str,
) -> Result<String, CliError> {
    let file = std::fs::File::open(path).map_err(|error| CliError::Io(error.to_string()))?;
    read_bounded_text(file, maximum, description)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputMode {
    Human,
    Json,
}

#[derive(Debug, Eq, PartialEq)]
pub enum CliError {
    InvalidArguments(String),
    UnknownCommand(String),
    Io(String),
    Storage(String),
}

pub fn run<I, S>(args: I) -> Result<String, CliError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let mode = if args.iter().any(|arg| arg == "--json") {
        OutputMode::Json
    } else {
        OutputMode::Human
    };
    let command_args: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|arg| *arg != "--json")
        .collect();
    let command = command_args.first().copied().unwrap_or("help");
    let mut plane = ControlPlane::default();
    let value = match command {
        "help" => help_value(),
        "status" => plane
            .dispatch(status_request())
            .result
            .unwrap_or_else(|| json!({ "error": "status unavailable" })),
        "schema" => plane.describe(),
        "diagnostics" => diagnostics_command(&command_args)?,
        "devices" => list_subcommand(&command_args, "devices")?,
        "virtual-devices" => virtual_devices_command(&command_args)?,
        "virtual-routes" => virtual_routes_command(&command_args)?,
        "virtual-cable" => virtual_cable_command(&command_args)?,
        "plugins" => plugins_command(&command_args)?,
        "presets" => presets_command(&command_args)?,
        "processors" => list_subcommand(&command_args, "processors")?,
        "apps" => list_subcommand(&command_args, "apps")?,
        "applications" => list_subcommand(&command_args, "applications")?,
        "nodes" => list_subcommand(&command_args, "nodes")?,
        "routes" => routes_subcommand(&command_args)?,
        "history" => history_command(&command_args)?,
        "watch" => watch_command(&command_args)?,
        "graph" => graph_command(&command_args)?,
        "node" => node_command(&command_args)?,
        "session" => session_command(&command_args)?,
        "api" => api_subcommand(&command_args)?,
        "operation" => operation_command(&command_args)?,
        "recordings" => recordings_command(&command_args)?,
        "recorder" => recorder_command(&command_args)?,
        "privacy" => privacy_command(&command_args)?,
        "recovery" => recovery_command(&command_args)?,
        "startup" => startup_command(&command_args)?,
        "os-transition" => os_transition_command(&command_args)?,
        "backup" => backup_command(&command_args)?,
        "restore" => restore_command(&command_args)?,
        "export" => export_session(&command_args)?,
        "import" => import_session(&command_args)?,
        "export-bundle" => export_bundle(&command_args)?,
        "import-bundle" => import_bundle(&command_args)?,
        other => return Err(CliError::UnknownCommand(other.into())),
    };
    match mode {
        OutputMode::Json => serde_json::to_string(&value)
            .map_err(|error| CliError::InvalidArguments(error.to_string())),
        OutputMode::Human => Ok(render_human(command, &value)),
    }
}

/// Run the authenticated local control backend for a bounded number of
/// connections. The backend owns the durable control plane; the desktop shell
/// remains a transport adapter and never opens the database itself.
pub fn run_control_server(args: &[String]) -> Result<(), CliError> {
    let database_path = option_value_owned(args, "--database")?;
    let pipe_name = optional_option_value_owned(args, "--pipe")?
        .unwrap_or_else(|| r"\\.\pipe\audiorouter-control".to_owned());
    let connections = optional_option_value_owned(args, "--connections")?
        .unwrap_or_else(|| "256".to_owned())
        .parse::<usize>()
        .map_err(|_| CliError::InvalidArguments("--connections must be an integer".into()))?;
    if !(1..=500).contains(&connections) {
        return Err(CliError::InvalidArguments(
            "--connections must be between 1 and 500".into(),
        ));
    }
    let database_path = std::path::PathBuf::from(database_path);
    if !database_path.is_absolute() {
        return Err(CliError::InvalidArguments(
            "--database path must be absolute".into(),
        ));
    }
    // The backend serves audio: keep its 1 ms timer request effective while
    // it runs without a window. Logged once; a refusal is not fatal.
    let timer_state = audiorouter_control::opt_out_of_timer_throttling();
    if timer_state == "refused" {
        eprintln!("timer throttling opt-out refused; plugin routes do not depend on the timer");
    }
    let storage =
        Storage::open(database_path).map_err(|error| CliError::Storage(format!("{error:?}")))?;
    let plane = ControlPlane::with_storage("backend", storage);
    audiorouter_transport::serve_control_connections_for_current_user(
        &pipe_name,
        connections,
        plane,
    )
    .map_err(|error| CliError::Io(format!("control server stopped: {error:?}")))
}

fn status_request() -> audiorouter_protocol::JsonRpcRequest {
    audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "status.get".into(),
        params: None,
    }
}

fn startup_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied().unwrap_or_default();
    let (method, params) = match action {
        "get" => ("startup.get", None),
        "plan" => {
            if !args.contains(&"--database") {
                return Err(CliError::InvalidArguments(
                    "startup plan requires --database <absolute-path>".into(),
                ));
            }
            let enabled = match (args.contains(&"--enabled"), args.contains(&"--disabled")) {
                (true, false) => true,
                (false, true) => false,
                _ => {
                    return Err(CliError::InvalidArguments(
                        "startup plan requires exactly one of --enabled or --disabled".into(),
                    ));
                }
            };
            ("startup.plan", Some(json!({ "enabled": enabled })))
        }
        "apply" => {
            if !args.contains(&"--database") {
                return Err(CliError::InvalidArguments(
                    "startup apply requires --database <absolute-path>".into(),
                ));
            }
            let plan_id = positional(args, 2, "plan-id")?;
            let idempotency_key =
                optional_option_value(args, "--idempotency-key")?.ok_or_else(|| {
                    CliError::InvalidArguments(
                        "startup apply requires --idempotency-key KEY".into(),
                    )
                })?;
            (
                "startup.apply",
                Some(json!({ "planId": plan_id, "idempotencyKey": idempotency_key })),
            )
        }
        _ => {
            return Err(CliError::InvalidArguments(
                "usage: startup <get|plan|apply> [options]".into(),
            ));
        }
    };
    let request = audiorouter_protocol::JsonRpcRequest {
        params,
        ..request(method)
    };
    let response = if args.contains(&"--database") {
        ControlPlane::with_storage("cli", database(args)?).dispatch(request)
    } else {
        ControlPlane::default().dispatch(request)
    };
    response
        .result
        .ok_or_else(|| CliError::InvalidArguments("startup operation unavailable".into()))
}

fn diagnostics_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied();
    if action.is_some_and(|value| value != "export" && !value.starts_with('-')) {
        return Err(CliError::InvalidArguments(
            "usage: diagnostics [export] [--database <path>] [--output <absolute-path>]".into(),
        ));
    }
    if action == Some("export") && !args.contains(&"--output") {
        return Err(CliError::InvalidArguments(
            "diagnostics export requires --output <absolute-path>".into(),
        ));
    }
    let request = request("system.diagnostics");
    let response = if args.contains(&"--database") {
        ControlPlane::with_storage("cli", database(args)?).dispatch(request)
    } else {
        ControlPlane::default().dispatch(request)
    };
    let diagnostics = response
        .result
        .ok_or_else(|| CliError::InvalidArguments("diagnostics unavailable".into()))?;
    let Some(output) = optional_option_value(args, "--output")? else {
        return Ok(diagnostics);
    };
    let output = std::path::Path::new(output);
    if !output.is_absolute() {
        return Err(CliError::InvalidArguments(
            "--output path must be absolute".into(),
        ));
    }
    let contents = serde_json::to_vec_pretty(&diagnostics)
        .map_err(|error| CliError::InvalidArguments(error.to_string()))?;
    write_new_file(output, &contents)?;
    Ok(json!({
        "output": output,
        "written": true,
        "redacted": diagnostics["redacted"]
    }))
}

fn plugins_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied().unwrap_or_default();
    if !matches!(action, "scan" | "list" | "retry" | "inspect") {
        return Err(CliError::InvalidArguments(
            "usage: plugins <scan|list> --directory <absolute-path> | plugins inspect --path <absolute-path>".into(),
        ));
    }
    let (method, params) = if matches!(action, "scan" | "list" | "retry") {
        let directory = option_value(args, "--directory")?;
        if !std::path::Path::new(directory).is_absolute() {
            return Err(CliError::InvalidArguments(
                "--directory path must be absolute".into(),
            ));
        }
        let method = match action {
            "scan" => "plugins.scan",
            "list" => "plugins.list",
            "retry" => "plugins.retry",
            _ => unreachable!(),
        };
        let mut params = json!({ "directory": directory });
        if action == "retry" {
            let key = optional_option_value(args, "--idempotency-key")?.ok_or_else(|| {
                CliError::InvalidArguments("--idempotency-key is required for plugin retry".into())
            })?;
            params["idempotencyKey"] = json!(key);
        }
        (method, params)
    } else {
        let path = option_value(args, "--path")?;
        if !std::path::Path::new(path).is_absolute() {
            return Err(CliError::InvalidArguments("--path must be absolute".into()));
        }
        ("plugins.inspect", json!({ "path": path }))
    };
    let response = ControlPlane::default().dispatch_authorized(
        audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        },
        &ClientGrant::with_scopes([PermissionScope::PluginScan]),
    );
    response.result.ok_or_else(|| {
        CliError::Io(
            response
                .error
                .map_or_else(|| "plugin inspection failed".into(), |error| error.message),
        )
    })
}

fn presets_command(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() != Some("list") {
        return Err(CliError::InvalidArguments("usage: presets list".into()));
    }
    ControlPlane::default()
        .dispatch(request("presets.list"))
        .result
        .ok_or_else(|| CliError::InvalidArguments("presets unavailable".into()))
}

fn backup_command(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() == Some("prune") {
        let directory = option_value(args, "--directory")?;
        let directory_path = std::path::Path::new(directory);
        if !directory_path.is_absolute() {
            return Err(CliError::InvalidArguments(
                "--directory path must be absolute".into(),
            ));
        }
        let removed = Storage::prune_recovery_backups(directory_path)
            .map_err(|error| CliError::Storage(format!("{error:?}")))?;
        return Ok(json!({
            "directory": directory,
            "retainedDaily": audiorouter_storage::DAILY_RECOVERY_BACKUP_LIMIT,
            "removed": removed.iter().map(|path| path.to_string_lossy()).collect::<Vec<_>>()
        }));
    }
    let source = option_value(args, "--database")?;
    let destination = option_value(args, "--output")?;
    let source_path = std::path::Path::new(source);
    let destination_path = std::path::Path::new(destination);
    if !source_path.is_absolute() || !destination_path.is_absolute() {
        return Err(CliError::InvalidArguments(
            "--database and --output paths must be absolute".into(),
        ));
    }
    // Read-only: backing up never migrates or prunes the source.
    Storage::backup_database(source_path, destination_path)
        .map_err(|error| CliError::Storage(format!("{error:?}")))?;
    Ok(json!({ "source": source, "destination": destination, "created": true }))
}

fn restore_command(args: &[&str]) -> Result<Value, CliError> {
    let source = option_value(args, "--backup")?;
    let destination = option_value(args, "--database")?;
    let source_path = std::path::Path::new(source);
    let destination_path = std::path::Path::new(destination);
    if !source_path.is_absolute() || !destination_path.is_absolute() {
        return Err(CliError::InvalidArguments(
            "--backup and --database paths must be absolute".into(),
        ));
    }
    Storage::restore_backup(source_path, destination_path)
        .map_err(|error| CliError::Storage(format!("{error:?}")))?;
    Ok(json!({ "source": source, "destination": destination, "restored": true }))
}

fn operation_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied();
    if !matches!(action, Some("get" | "cancel")) {
        return Err(CliError::InvalidArguments(
            "usage: operation get <operation-id> --database <path> | operation cancel <operation-id> --database <path> --idempotency-key KEY".into(),
        ));
    }
    let operation_id = positional(args, 2, "operation id")?;
    let idempotency_key = if action == Some("cancel") {
        Some(option_value(args, "--idempotency-key")?)
    } else {
        None
    };
    let response = ControlPlane::with_storage("cli", database(args)?).dispatch(
        audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: if action == Some("cancel") {
                "operations.cancel".into()
            } else {
                "operations.get".into()
            },
            params: Some(if action == Some("cancel") {
                json!({
                    "operationId": operation_id,
                    "idempotencyKey": idempotency_key
                })
            } else {
                json!({ "operationId": operation_id })
            }),
        },
    );
    match (response.result, response.error) {
        (Some(result), _) => Ok(result),
        (_, Some(error)) => Err(CliError::InvalidArguments(error.message)),
        _ => Err(CliError::InvalidArguments(
            "operation returned no result".into(),
        )),
    }
}

fn recordings_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied().ok_or_else(|| {
        CliError::InvalidArguments(
            "usage: recordings <list|get|recovery|preview|reveal|set-metadata|rename|remove-entry|recycle> [<recording-id>] --database <path> [--limit N] [--cursor ID] [--idempotency-key KEY]"
                .into(),
        )
    })?;
    let (method, params) = match action {
        "list" => {
            let session_id = args
                .iter()
                .position(|argument| *argument == "--session")
                .map(|index| {
                    args.get(index + 1)
                        .copied()
                        .filter(|value| !value.starts_with('-'))
                        .ok_or_else(|| {
                            CliError::InvalidArguments("--session requires a value".into())
                        })
                })
                .transpose()?;
            let cursor = optional_option_value(args, "--cursor")?;
            let limit = args
                .iter()
                .position(|argument| *argument == "--limit")
                .map(|index| {
                    args.get(index + 1)
                        .copied()
                        .ok_or_else(|| {
                            CliError::InvalidArguments("--limit requires a value".into())
                        })?
                        .parse::<u64>()
                        .map_err(|_| {
                            CliError::InvalidArguments("--limit must be an integer".into())
                        })
                })
                .transpose()?;
            if let Some(limit) = limit {
                if !(1..=500).contains(&limit) {
                    return Err(CliError::InvalidArguments(
                        "--limit must be between 1 and 500".into(),
                    ));
                }
            }
            let paged = cursor.is_some() || limit.is_some();
            let params = if paged {
                Some(json!({
                    "sessionId": session_id,
                    "cursor": cursor,
                    "limit": limit
                }))
            } else {
                session_id.map(|id| json!({ "sessionId": id }))
            };
            ("recordings.list", params)
        }
        "get" => (
            "recordings.get",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?
            })),
        ),
        "recovery" => (
            "recordings.recovery",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?
            })),
        ),
        "preview" => (
            "recordings.preview",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?
            })),
        ),
        "reveal" => (
            "recordings.reveal",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?
            })),
        ),
        "set-metadata" => {
            let recording_id = positional(args, 2, "recording id")?;
            let title = optional_option_value(args, "--title")?;
            let artist = optional_option_value(args, "--artist")?;
            let comment = optional_option_value(args, "--comment")?;
            if title.is_none() && artist.is_none() && comment.is_none() {
                return Err(CliError::InvalidArguments(
                    "set-metadata requires --title, --artist, or --comment".into(),
                ));
            }
            (
                "recordings.setMetadata",
                Some(json!({
                    "recordingId": recording_id,
                    "title": title,
                    "artist": artist,
                    "comment": comment
                })),
            )
        }
        "rename" => (
            "recordings.rename",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?,
                "newPath": absolute_option(args, "--path")?
            })),
        ),
        "remove-entry" => (
            "recordings.removeEntry",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?
            })),
        ),
        "recycle" => (
            "recordings.recycle",
            Some(json!({
                "recordingId": positional(args, 2, "recording id")?,
                "confirm": args.contains(&"--confirm")
            })),
        ),
        _ => return Err(CliError::InvalidArguments(
        "usage: recordings <list|get|recovery|preview|reveal|set-metadata|rename|remove-entry|recycle> [<recording-id>] --database <path> [--limit N] [--cursor ID] [--idempotency-key KEY]"
                .into(),
        )),
    };
    let mut plane = ControlPlane::with_storage("cli", database(args)?);
    let mut params = params;
    let idempotency_key = optional_option_value(args, "--idempotency-key")?;
    if method == "recordings.recycle"
        && params
            .as_ref()
            .and_then(|value| value.get("confirm"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        && idempotency_key.is_none()
    {
        return Err(CliError::InvalidArguments(
            "--idempotency-key is required with --confirm".into(),
        ));
    }
    if let Some(key) = idempotency_key {
        if !matches!(
            method,
            "recordings.setMetadata"
                | "recordings.rename"
                | "recordings.removeEntry"
                | "recordings.recycle"
        ) {
            return Err(CliError::InvalidArguments(
                "--idempotency-key is only valid for recording mutations".into(),
            ));
        }
        if let Some(object) = params.as_mut().and_then(Value::as_object_mut) {
            object.insert("idempotencyKey".into(), json!(key));
        }
    }
    if method == "recordings.setMetadata" {
        let recording_id = params
            .as_ref()
            .and_then(|value| value.get("recordingId"))
            .and_then(Value::as_str)
            .ok_or_else(|| CliError::InvalidArguments("recording id is required".into()))?;
        let current = plane
            .dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "recordings.get".into(),
                params: Some(json!({ "recordingId": recording_id })),
            })
            .result
            .ok_or_else(|| CliError::InvalidArguments("recording not found".into()))?;
        if let Some(params) = params.as_mut() {
            for field in ["title", "artist", "comment"] {
                if params.get(field).is_some_and(Value::is_null) {
                    params[field] = current[field].clone();
                }
            }
        }
    }
    let response = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params,
    });
    if let Some(result) = response.result {
        Ok(result)
    } else {
        Err(CliError::InvalidArguments(response.error.map_or_else(
            || format!("{method} failed"),
            |error| error.message,
        )))
    }
}

fn privacy_command(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() != Some("mute") {
        return Err(CliError::InvalidArguments(
            "usage: privacy mute <on|off> --database <path> --idempotency-key KEY".into(),
        ));
    }
    let muted = match args.get(2).copied() {
        Some("on") => true,
        Some("off") => false,
        _ => {
            return Err(CliError::InvalidArguments(
                "usage: privacy mute <on|off> --database <path> --idempotency-key KEY".into(),
            ))
        }
    };
    let idempotency_key = option_value(args, "--idempotency-key")?;
    let mut plane = ControlPlane::with_storage("cli", database(args)?);
    plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "safety.setPrivacyMute".into(),
            params: Some(json!({
                "muted": muted,
                "idempotencyKey": idempotency_key
            })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("privacy mute update failed".into()))
}

fn os_transition_command(args: &[&str]) -> Result<Value, CliError> {
    let transition = args.get(1).copied().unwrap_or_default();
    if !matches!(transition, "lock" | "signOut" | "sleep" | "resume") {
        return Err(CliError::InvalidArguments(
            "usage: os-transition <lock|signOut|sleep|resume> --database <absolute-path> --idempotency-key KEY".into(),
        ));
    }
    let idempotency_key = option_value(args, "--idempotency-key")?;
    let response = ControlPlane::with_storage("cli", database(args)?).dispatch(
        audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "system.osTransition".into(),
            params: Some(json!({
                "transition": transition,
                "idempotencyKey": idempotency_key
            })),
        },
    );
    response.result.ok_or_else(|| {
        CliError::InvalidArguments(
            response
                .error
                .map_or_else(|| "OS transition failed".into(), |error| error.message),
        )
    })
}

fn recovery_command(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() != Some("clear-safe-mode") {
        return Err(CliError::InvalidArguments(
            "usage: recovery clear-safe-mode --database <path> --idempotency-key KEY".into(),
        ));
    }
    let idempotency_key = option_value(args, "--idempotency-key")?;
    let response = ControlPlane::with_storage("cli", database(args)?).dispatch(
        audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "recovery.clearSafeMode".into(),
            params: Some(json!({ "idempotencyKey": idempotency_key })),
        },
    );
    response
        .result
        .ok_or_else(|| CliError::InvalidArguments("recovery clear failed".into()))
}

fn list_subcommand(args: &[&str], parent: &str) -> Result<Value, CliError> {
    let subcommand = args.get(1).copied();
    let valid = match parent {
        "api" => subcommand == Some("methods"),
        "nodes" => matches!(subcommand, Some("types" | "describe")),
        _ => subcommand == Some("list"),
    };
    if !valid {
        let expected = match parent {
            "api" => "methods",
            "nodes" => "types|describe",
            _ => "list",
        };
        return Err(CliError::InvalidArguments(format!(
            "usage: {parent} {expected} [--limit N] [--cursor ID]"
        )));
    }
    let expected = subcommand.unwrap();
    let mut plane = if parent == "virtual-devices" && args.contains(&"--database") {
        ControlPlane::with_storage("cli", database(args)?)
    } else {
        ControlPlane::default()
    };
    Ok(match parent {
        "devices" | "virtual-devices" => {
            let cursor = optional_option_value(args, "--cursor")?;
            let limit = optional_option_value(args, "--limit")?
                .map(|value| {
                    value.parse::<u64>().map_err(|_| {
                        CliError::InvalidArguments("--limit must be an integer".into())
                    })
                })
                .transpose()?;
            if let Some(limit) = limit {
                if !(1..=500).contains(&limit) {
                    return Err(CliError::InvalidArguments(
                        "--limit must be between 1 and 500".into(),
                    ));
                }
            }
            let method = if parent == "devices" {
                "devices.list"
            } else {
                "virtualDevices.list"
            };
            let mut device_request = request(method);
            if cursor.is_some() || limit.is_some() {
                device_request.params = Some(json!({ "cursor": cursor, "limit": limit }));
            }
            dispatch_discovery_result(plane.dispatch(device_request))?
        }
        "apps" | "applications" => dispatch_discovery_result(plane.dispatch(request("apps.list")))?,
        "nodes" if matches!(expected, "types" | "describe") => {
            plane.describe()["nodeTypes"].clone()
        }
        "processors" => dispatch_discovery_result(plane.dispatch(request("processors.list")))?,
        "api" => plane.describe()["methods"].clone(),
        _ => unreachable!(),
    })
}

/// Preserve structured discovery failures while retaining legacy array results on success.
fn dispatch_discovery_result(
    response: audiorouter_protocol::JsonRpcResponse,
) -> Result<Value, CliError> {
    if response.error.is_some() {
        return serde_json::to_value(response)
            .map_err(|error| CliError::InvalidArguments(error.to_string()));
    }
    Ok(response.result.unwrap_or_else(|| json!([])))
}

fn virtual_devices_command(args: &[&str]) -> Result<Value, CliError> {
    match args.get(1).copied() {
        Some("list") => list_subcommand(args, "virtual-devices"),
        Some("plan") => {
            let operation_path = absolute_option(args, "--operation")?;
            let operation = read_json_object(&operation_path)?;
            let response = ControlPlane::with_storage("cli", database(args)?).dispatch_authorized(
                audiorouter_protocol::JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "virtualDevices.plan".into(),
                    params: Some(json!({ "operation": operation })),
                },
                &ClientGrant::with_scopes([PermissionScope::DeviceAdministration]),
            );
            response.result.ok_or_else(|| {
                CliError::InvalidArguments(response.error.map_or_else(
                    || "virtual device plan failed".into(),
                    |error| error.message,
                ))
            })
        }
        Some("apply") => {
            let plan_id = positional(args, 2, "plan-id")?;
            let idempotency_key = option_value(args, "--idempotency-key")?;
            if idempotency_key.len() > 256 {
                return Err(CliError::InvalidArguments(
                    "--idempotency-key must contain at most 256 characters".into(),
                ));
            }
            let response = ControlPlane::with_storage("cli", database(args)?).dispatch_authorized(
                audiorouter_protocol::JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "virtualDevices.apply".into(),
                    params: Some(json!({
                        "planId": plan_id,
                        "idempotencyKey": idempotency_key,
                    })),
                },
                &ClientGrant::with_scopes([PermissionScope::DeviceAdministration]),
            );
            response.result.ok_or_else(|| {
                CliError::InvalidArguments(response.error.map_or_else(
                    || "virtual device apply failed".into(),
                    |error| error.message,
                ))
            })
        }
        Some("provision") => {
            let bus_id = positional(args, 2, "bus-id")?;
            let instance_id = option_value(args, "--instance-id")?;
            let idempotency_key = option_value(args, "--idempotency-key")?;
            if instance_id.len() > audiorouter_domain::MAX_VIRTUAL_BUS_DRIVER_INSTANCE_ID_CHARS {
                return Err(CliError::InvalidArguments(
                    "--instance-id is too long".into(),
                ));
            }
            if idempotency_key.len() > 256 {
                return Err(CliError::InvalidArguments(
                    "--idempotency-key must contain at most 256 characters".into(),
                ));
            }
            let response = ControlPlane::with_storage("cli", database(args)?).dispatch_authorized(
                audiorouter_protocol::JsonRpcRequest {
                    jsonrpc: "2.0".into(), id: Some(json!(1)), method: "virtualDevices.provision".into(),
                    params: Some(json!({ "busId": bus_id, "instanceId": instance_id, "idempotencyKey": idempotency_key })),
                },
                &ClientGrant::with_scopes([PermissionScope::DeviceAdministration]),
            );
            response.result.ok_or_else(|| {
                CliError::InvalidArguments(response.error.map_or_else(
                    || "virtual device provision failed".into(),
                    |error| error.message,
                ))
            })
        }
        Some("remove") => {
            let bus_id = positional(args, 2, "bus-id")?;
            let idempotency_key = option_value(args, "--idempotency-key")?;
            if idempotency_key.len() > 256 {
                return Err(CliError::InvalidArguments(
                    "--idempotency-key must contain at most 256 characters".into(),
                ));
            }
            let response = ControlPlane::with_storage("cli", database(args)?).dispatch_authorized(
                audiorouter_protocol::JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "virtualDevices.remove".into(),
                    params: Some(json!({ "busId": bus_id, "idempotencyKey": idempotency_key })),
                },
                &ClientGrant::with_scopes([PermissionScope::DeviceAdministration]),
            );
            response.result.ok_or_else(|| {
                CliError::InvalidArguments(response.error.map_or_else(
                    || "virtual device removal failed".into(),
                    |error| error.message,
                ))
            })
        }
        _ => Err(CliError::InvalidArguments(
            "usage: virtual-devices <list|plan|apply|provision|remove> [options]".into(),
        )),
    }
}

fn virtual_routes_command(args: &[&str]) -> Result<Value, CliError> {
    match args.get(1).copied() {
        Some("list") => {
            let response = ControlPlane::with_storage("cli", database(args)?)
                .dispatch(request("virtualRoutes.list"));
            response.result.ok_or_else(|| {
                CliError::InvalidArguments(
                    response
                        .error
                        .map_or_else(|| "virtual route list failed".into(), |error| error.message),
                )
            })
        }
        Some("replace") => {
            let base_revision = option_value(args, "--base-revision")?
                .parse::<u64>()
                .map_err(|_| {
                    CliError::InvalidArguments("--base-revision must be an integer".into())
                })?;
            let routes = read_json_value(&absolute_option(args, "--file")?)?;
            if !routes.is_array() {
                return Err(CliError::InvalidArguments(
                    "route file must contain a JSON array".into(),
                ));
            }
            let idempotency_key = option_value(args, "--idempotency-key")?;
            if idempotency_key.len() > 256 {
                return Err(CliError::InvalidArguments(
                    "--idempotency-key must contain at most 256 characters".into(),
                ));
            }
            let response = ControlPlane::with_storage("cli", database(args)?).dispatch_authorized(
                audiorouter_protocol::JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(1)),
                    method: "virtualRoutes.replace".into(),
                    params: Some(json!({
                        "baseRevision": base_revision,
                        "routes": routes,
                        "idempotencyKey": idempotency_key,
                    })),
                },
                &ClientGrant::with_scopes([PermissionScope::DeviceAdministration]),
            );
            response.result.ok_or_else(|| {
                CliError::InvalidArguments(response.error.map_or_else(
                    || "virtual route replacement failed".into(),
                    |error| error.message,
                ))
            })
        }
        _ => Err(CliError::InvalidArguments(
            "usage: virtual-routes <list|replace> [options]".into(),
        )),
    }
}

fn api_subcommand(args: &[&str]) -> Result<Value, CliError> {
    match args.get(1).copied() {
        Some("methods") => list_subcommand(args, "api"),
        Some("call") => {
            let method = args.get(2).copied().ok_or_else(|| {
                CliError::InvalidArguments(
                    "usage: api call <method> [<params-json-file|->] [--database <path>]".into(),
                )
            })?;
            let params = match args.get(3).copied() {
                None | Some("--database") => None,
                Some("-") => {
                    let document = read_bounded_text(
                        std::io::stdin(),
                        MAX_CLI_API_DOCUMENT_BYTES,
                        "API params",
                    )?;
                    Some(parse_api_params(&document)?)
                }
                Some(path) => {
                    let path = std::path::Path::new(path);
                    if !path.is_absolute() {
                        return Err(CliError::InvalidArguments(
                            "params file path must be absolute (or use --database <path>)".into(),
                        ));
                    }
                    let document =
                        read_bounded_file(path, MAX_CLI_API_DOCUMENT_BYTES, "API params")?;
                    Some(parse_api_params(&document)?)
                }
            };
            // Only the optional params token and the optional --database pair
            // may follow the method. Reject stray arguments before any read.
            let trailing = if args.get(3).copied() == Some("--database") {
                &args[3..]
            } else if args.get(3).is_some() {
                &args[4..]
            } else {
                &args[3..]
            };
            let database_requested = match trailing {
                [] => false,
                ["--database", _] => true,
                _ => {
                    return Err(CliError::InvalidArguments(
                        "usage: api call <method> [<params-json-file|->] [--database <path>]"
                            .into(),
                    ))
                }
            };
            let request = audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params,
            };
            let response = if database_requested {
                let storage = database(args)?;
                ControlPlane::with_storage("cli", storage).dispatch(request)
            } else {
                ControlPlane::default().dispatch(request)
            };
            serde_json::to_value(response)
                .map_err(|error| CliError::InvalidArguments(error.to_string()))
        }
        _ => Err(CliError::InvalidArguments(
            "usage: api methods|call <method> [<params-json-file|->] [--database <path>]".into(),
        )),
    }
}

fn parse_api_params(document: &str) -> Result<Value, CliError> {
    if document.len() > MAX_CLI_API_DOCUMENT_BYTES {
        return Err(CliError::InvalidArguments(
            "API params exceed the 4 MiB limit".into(),
        ));
    }
    serde_json::from_str(document)
        .map_err(|error| CliError::InvalidArguments(format!("invalid API params JSON: {error}")))
}

fn routes_subcommand(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() != Some("inspect") {
        return Err(CliError::InvalidArguments(
            "usage: routes inspect <session-id> <destination-node> --database <path>".into(),
        ));
    }
    let id = args
        .get(2)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: routes inspect <session-id> <destination-node> --database <path>".into(),
            )
        })?;
    let storage = database(args)?;
    let destination = args
        .get(3)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: routes inspect <session-id> <destination-node> --database <path>".into(),
            )
        })?;
    let session = storage
        .load_session(&EntityId::new(id))
        .map_err(|error| CliError::Storage(format!("{error:?}")))?
        .ok_or_else(|| CliError::InvalidArguments("session not found".into()))?;
    let inspection = inspect_routes(&session, &EntityId::new(destination)).map_err(|errors| {
        CliError::InvalidArguments(format!("invalid destination or graph: {errors:?}"))
    })?;
    serde_json::to_value(inspection).map_err(|error| CliError::InvalidArguments(error.to_string()))
}

fn history_command(args: &[&str]) -> Result<Value, CliError> {
    let id = args
        .get(1)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: history <session-id> --database <path> [--limit N] [--cursor REVISION]"
                    .into(),
            )
        })?;
    let limit = args
        .iter()
        .position(|argument| *argument == "--limit")
        .map(|index| {
            args.get(index + 1)
                .copied()
                .ok_or_else(|| CliError::InvalidArguments("--limit requires a value".into()))?
                .parse::<usize>()
                .map_err(|_| CliError::InvalidArguments("--limit must be an integer".into()))
        })
        .transpose()?
        .unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(CliError::InvalidArguments(
            "--limit must be between 1 and 500".into(),
        ));
    }
    let storage = database(args)?;
    if let Some(cursor) = optional_option_value(args, "--cursor")? {
        if limit > 100 {
            return Err(CliError::InvalidArguments(
                "cursor history pages require --limit between 1 and 100".into(),
            ));
        }
        let mut plane = ControlPlane::with_storage("cli", storage);
        let response = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "graph.history".into(),
            params: Some(json!({
                "sessionId": id,
                "cursor": cursor,
                "limit": limit
            })),
        });
        return response.result.ok_or_else(|| {
            CliError::InvalidArguments(
                response
                    .error
                    .map_or_else(|| "history unavailable".into(), |error| error.message),
            )
        });
    }
    let history = storage
        .load_history(&EntityId::new(id), limit)
        .map_err(|error| CliError::Storage(format!("{error:?}")))?;
    serde_json::to_value(history).map_err(|error| CliError::InvalidArguments(error.to_string()))
}

fn watch_command(args: &[&str]) -> Result<Value, CliError> {
    let session_id = positional(args, 1, "session id")?;
    let categories = option_values(args, "--category")?;
    if categories.len() > 32
        || categories
            .iter()
            .any(|category| category.is_empty() || category.chars().count() > 128)
    {
        return Err(CliError::InvalidArguments(
            "--category values must contain 1 to 128 characters, with at most 32 values".into(),
        ));
    }
    let after_sequence = args
        .iter()
        .position(|argument| *argument == "--after")
        .map(|index| {
            args.get(index + 1)
                .copied()
                .ok_or_else(|| CliError::InvalidArguments("--after requires a value".into()))?
                .parse::<u64>()
                .map_err(|_| CliError::InvalidArguments("--after must be an integer".into()))
        })
        .transpose()?
        .unwrap_or(0);
    let limit = args
        .iter()
        .position(|argument| *argument == "--limit")
        .map(|index| {
            args.get(index + 1)
                .copied()
                .ok_or_else(|| CliError::InvalidArguments("--limit requires a value".into()))?
                .parse::<u64>()
                .map_err(|_| CliError::InvalidArguments("--limit must be an integer".into()))
        })
        .transpose()?
        .unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(CliError::InvalidArguments(
            "--limit must be between 1 and 500".into(),
        ));
    }
    let response = ControlPlane::with_storage("cli", database(args)?).dispatch(
        audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "events.subscribe".into(),
            params: Some(json!({
                "sessionId": session_id,
                "afterSequence": after_sequence,
                "limit": limit,
                "categories": (!categories.is_empty()).then_some(categories)
            })),
        },
    );
    response.result.ok_or_else(|| {
        CliError::InvalidArguments(
            response
                .error
                .map_or_else(|| "watch failed".into(), |error| error.message),
        )
    })
}

fn graph_command(args: &[&str]) -> Result<Value, CliError> {
    match args.get(1).copied() {
        Some("plan") => graph_plan_command(args),
        Some("inspect") => graph_inspect_command(args),
        Some("apply") => graph_apply_command(args),
        _ => Err(CliError::InvalidArguments(
            "usage: graph <plan|inspect|apply> ...".into(),
        )),
    }
}

fn node_command(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() != Some("set") {
        return Err(CliError::InvalidArguments(
            "usage: node set <session-id> <node-id> <parameter> --value <json-scalar> [--idempotency-key <key>] [--dry-run] --database <path>".into(),
        ));
    }
    let session_id = positional(args, 2, "session id")?;
    let node_id = positional(args, 3, "node id")?;
    let parameter = positional(args, 4, "parameter")?;
    let raw_value = option_value_allow_negative(args, "--value")?;
    let value: Value = serde_json::from_str(raw_value).map_err(|error| {
        CliError::InvalidArguments(format!("--value must be valid JSON: {error}"))
    })?;
    if !value.is_boolean() && !value.is_number() && !value.is_string() {
        return Err(CliError::InvalidArguments(
            "--value must be a JSON boolean, number, or string".into(),
        ));
    }
    let dry_run = args.contains(&"--dry-run");
    let key = optional_option_value(args, "--idempotency-key")?;
    if !dry_run && key.is_none() {
        return Err(CliError::InvalidArguments(
            "--idempotency-key is required unless --dry-run is used".into(),
        ));
    }
    if let Some(key) = key {
        if key.is_empty() || key.len() > 256 {
            return Err(CliError::InvalidArguments(
                "--idempotency-key must contain 1..256 characters".into(),
            ));
        }
    }
    let storage = database(args)?;
    let mut candidate = storage
        .load_session(&EntityId::new(session_id))
        .map_err(|error| CliError::Storage(format!("{error:?}")))?
        .ok_or_else(|| CliError::InvalidArguments("session not found".into()))?;
    let node = candidate
        .nodes
        .iter_mut()
        .find(|node| node.id == EntityId::new(node_id))
        .ok_or_else(|| CliError::InvalidArguments("node not found".into()))?;
    node.parameters.insert(parameter.into(), value);
    let base_revision = candidate.revision;
    let candidate_id = candidate.id.clone();
    if dry_run {
        validate_session(&candidate).map_err(|errors| {
            CliError::InvalidArguments(format!("node update rejected: {errors:?}"))
        })?;
        return Ok(json!({
            "dryRun": true,
            "sessionId": candidate_id,
            "baseRevision": base_revision,
            "candidate": candidate
        }));
    }
    let mut plane = ControlPlane::with_storage("cli", storage);
    plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.get".into(),
            params: Some(json!({ "sessionId": candidate_id })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("session not found".into()))?;
    let plan = plane
        .plan_graph(&candidate_id, base_revision, candidate)
        .map_err(|error| CliError::InvalidArguments(format!("node update rejected: {error:?}")))?;
    plane
        .commit_graph(&plan, base_revision, key.expect("validated above"))
        .map_err(|error| {
            CliError::InvalidArguments(format!("node update commit rejected: {error:?}"))
        })
}

fn graph_plan_command(args: &[&str]) -> Result<Value, CliError> {
    let session_id = positional(args, 2, "session id")?;
    let candidate_path = absolute_option(args, "--file")?;
    let output_path = absolute_option(args, "--output")?;
    let base_revision = option_value(args, "--base-revision")?
        .parse::<u64>()
        .map_err(|_| CliError::InvalidArguments("--base-revision must be an integer".into()))?;
    let candidate = read_session(&candidate_path)?;
    if candidate.id != EntityId::new(session_id) {
        return Err(CliError::InvalidArguments(
            "candidate session id does not match the requested session".into(),
        ));
    }
    let storage = database(args)?;
    let mut plane = ControlPlane::with_storage("cli", storage);
    let preview = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "graph.plan".into(),
        params: Some(json!({
            "sessionId": session_id,
            "baseRevision": base_revision,
            "candidate": candidate,
        })),
    });
    if let Some(error) = preview.error {
        return Err(CliError::InvalidArguments(error.message));
    }
    let preview = preview
        .result
        .ok_or_else(|| CliError::InvalidArguments("graph.plan returned no result".into()))?;
    let plan = json!({
        "format": "audiorouter.graph-plan",
        "schemaVersion": 1,
        "sessionId": session_id,
        "baseRevision": base_revision,
        "candidate": candidate,
        "preview": preview,
    });
    write_new_file(&output_path, &serde_json::to_vec_pretty(&plan).unwrap())?;
    Ok(json!({
        "planId": plan["preview"]["planId"],
        "sessionId": session_id,
        "baseRevision": base_revision,
        "output": output_path,
        "dryRun": true,
        "preview": plan["preview"],
    }))
}

fn graph_inspect_command(args: &[&str]) -> Result<Value, CliError> {
    let path = positional_path(args, 2, "plan file")?;
    let plan = read_json_object(&path)?;
    if plan["format"] != "audiorouter.graph-plan" || plan["schemaVersion"] != 1 {
        return Err(CliError::InvalidArguments(
            "unsupported graph plan format".into(),
        ));
    }
    Ok(plan)
}

fn graph_apply_command(args: &[&str]) -> Result<Value, CliError> {
    let path = positional_path(args, 2, "plan file")?;
    let key = option_value(args, "--idempotency-key")?;
    if key.len() > 256 || key.is_empty() {
        return Err(CliError::InvalidArguments(
            "--idempotency-key must contain 1..256 characters".into(),
        ));
    }
    let plan = read_json_object(&path)?;
    if plan["format"] != "audiorouter.graph-plan" || plan["schemaVersion"] != 1 {
        return Err(CliError::InvalidArguments(
            "unsupported graph plan format".into(),
        ));
    }
    let session_id = plan["sessionId"]
        .as_str()
        .ok_or_else(|| CliError::InvalidArguments("plan sessionId is required".into()))?;
    let base_revision = plan["baseRevision"]
        .as_u64()
        .ok_or_else(|| CliError::InvalidArguments("plan baseRevision is required".into()))?;
    let candidate: audiorouter_domain::Session = serde_json::from_value(plan["candidate"].clone())
        .map_err(|error| CliError::InvalidArguments(format!("invalid plan candidate: {error}")))?;
    if candidate.id != EntityId::new(session_id) {
        return Err(CliError::InvalidArguments(
            "plan candidate/session mismatch".into(),
        ));
    }
    let storage = database(args)?;
    let mut plane = ControlPlane::with_storage("cli", storage);
    let current = plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.get".into(),
            params: Some(json!({ "sessionId": session_id })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("session not found".into()))?;
    let current_revision = current["revision"]
        .as_u64()
        .ok_or_else(|| CliError::InvalidArguments("current session has no revision".into()))?;
    if current_revision != base_revision {
        return Err(CliError::InvalidArguments(format!(
            "stale graph plan: expected revision {base_revision}, current revision {}",
            current_revision
        )));
    }
    let planned = plane
        .plan_graph(&EntityId::new(session_id), base_revision, candidate)
        .map_err(|error| CliError::InvalidArguments(format!("graph plan rejected: {error:?}")))?;
    plane
        .commit_graph(&planned, base_revision, key)
        .map_err(|error| CliError::InvalidArguments(format!("graph commit rejected: {error:?}")))
}

fn positional<'a>(args: &'a [&str], index: usize, name: &str) -> Result<&'a str, CliError> {
    args.get(index)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| CliError::InvalidArguments(format!("{name} is required")))
}

fn optional_option_value<'a>(args: &'a [&str], option: &str) -> Result<Option<&'a str>, CliError> {
    let Some(index) = args.iter().position(|argument| *argument == option) else {
        return Ok(None);
    };
    args.get(index + 1)
        .copied()
        .filter(|value| !value.is_empty() && !value.starts_with('-'))
        .map(Some)
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} requires a value")))
}

fn option_values<'a>(args: &'a [&str], option: &str) -> Result<Vec<&'a str>, CliError> {
    let mut values = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == option {
            let value = args
                .get(index + 1)
                .copied()
                .filter(|value| !value.is_empty() && !value.starts_with('-'));
            values.push(
                value.ok_or_else(|| {
                    CliError::InvalidArguments(format!("{option} requires a value"))
                })?,
            );
            index += 1;
        }
        index += 1;
    }
    Ok(values)
}

fn positional_path(
    args: &[&str],
    index: usize,
    name: &str,
) -> Result<std::path::PathBuf, CliError> {
    let path = std::path::PathBuf::from(positional(args, index, name)?);
    if !path.is_absolute() {
        return Err(CliError::InvalidArguments(format!(
            "{name} path must be absolute"
        )));
    }
    Ok(path)
}

fn read_session(path: &std::path::Path) -> Result<audiorouter_domain::Session, CliError> {
    let document = read_bounded_file(
        path,
        audiorouter_storage::MAX_SESSION_DOCUMENT_BYTES,
        "session document",
    )?;
    serde_json::from_str(&document)
        .map_err(|error| CliError::InvalidArguments(format!("invalid session JSON: {error}")))
}

fn read_json_object(path: &std::path::Path) -> Result<Value, CliError> {
    let document = read_bounded_file(path, MAX_CLI_API_DOCUMENT_BYTES, "JSON document")?;
    let value: Value = serde_json::from_str(&document)
        .map_err(|error| CliError::InvalidArguments(format!("invalid JSON: {error}")))?;
    if !value.is_object() {
        return Err(CliError::InvalidArguments(
            "plan must be a JSON object".into(),
        ));
    }
    Ok(value)
}

fn read_json_value(path: &std::path::Path) -> Result<Value, CliError> {
    let document = read_bounded_file(path, MAX_CLI_API_DOCUMENT_BYTES, "JSON document")?;
    serde_json::from_str(&document)
        .map_err(|error| CliError::InvalidArguments(format!("invalid JSON: {error}")))
}

fn write_new_file(path: &std::path::Path, contents: &[u8]) -> Result<(), CliError> {
    use std::fs::OpenOptions;
    if !path.is_absolute() {
        return Err(CliError::Io(format!(
            "output path must be absolute: {}",
            path.display()
        )));
    }
    let parent = path.parent().ok_or_else(|| {
        CliError::Io(format!(
            "cannot determine output parent for {}",
            path.display()
        ))
    })?;
    let parent_metadata = std::fs::symlink_metadata(parent).map_err(|error| {
        CliError::Io(format!(
            "cannot inspect output parent {}: {error}",
            parent.display()
        ))
    })?;
    if !parent_metadata.is_dir() || is_reparse_point(&parent_metadata) {
        return Err(CliError::Io(format!(
            "output parent must be a regular non-reparse directory: {}",
            parent.display()
        )));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| CliError::Io(format!("cannot create {}: {error}", path.display())))?;
    let result = std::io::Write::write_all(&mut file, contents)
        .and_then(|()| std::io::Write::flush(&mut file))
        .and_then(|()| file.sync_all());
    if let Err(error) = result {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(CliError::Io(format!(
            "cannot finish {}: {error}",
            path.display()
        )));
    }
    Ok(())
}

fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn recorder_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied().ok_or_else(|| {
        CliError::InvalidArguments(
            "usage: recorder <create|arm|start|pause|resume|split|stop> ...".into(),
        )
    })?;
    if action == "create" {
        let session_id = args
            .get(2)
            .copied()
            .filter(|value| !value.starts_with('-'))
            .ok_or_else(|| CliError::InvalidArguments("recorder session id is required".into()))?;
        let recorder_id = args
            .get(3)
            .copied()
            .filter(|value| !value.starts_with('-'))
            .ok_or_else(|| CliError::InvalidArguments("recorder ID is required".into()))?;
        let format = option_value(args, "--format")?;
        if !matches!(
            format,
            "wavPcm16" | "wavPcm24" | "wavFloat32" | "flac16" | "flac24" | "mp3"
        ) {
            return Err(CliError::InvalidArguments(
                "--format must be wavPcm16, wavPcm24, wavFloat32, flac16, flac24, or mp3".into(),
            ));
        }
        let channels = option_value(args, "--channels")?
            .parse::<u16>()
            .map_err(|_| CliError::InvalidArguments("--channels must be 1 or 2".into()))?;
        if !matches!(channels, 1 | 2) {
            return Err(CliError::InvalidArguments(
                "--channels must be 1 or 2".into(),
            ));
        }
        let sample_rate = option_value(args, "--sample-rate")?
            .parse::<u32>()
            .map_err(|_| {
                CliError::InvalidArguments("--sample-rate must be 44100 or 48000".into())
            })?;
        if !matches!(sample_rate, 44100 | 48000) {
            return Err(CliError::InvalidArguments(
                "--sample-rate must be 44100 or 48000".into(),
            ));
        }
        let idempotency_key = option_value(args, "--idempotency-key")?;
        if idempotency_key.len() > 256 {
            return Err(CliError::InvalidArguments(
                "--idempotency-key must contain at most 256 characters".into(),
            ));
        }
        let node_id = optional_option_value(args, "--node-id")?;
        let sequence = optional_option_value(args, "--sequence")?
            .unwrap_or("1")
            .parse::<u64>()
            .map_err(|_| CliError::InvalidArguments("--sequence must be an integer".into()))?;
        let queue_capacity = optional_option_value(args, "--queue-capacity")?
            .unwrap_or("8")
            .parse::<u64>()
            .map_err(|_| {
                CliError::InvalidArguments("--queue-capacity must be an integer".into())
            })?;
        let maximum_chunks_per_pass = optional_option_value(args, "--maximum-chunks-per-pass")?
            .unwrap_or("1")
            .parse::<u64>()
            .map_err(|_| {
                CliError::InvalidArguments("--maximum-chunks-per-pass must be an integer".into())
            })?;
        let dither = default_recorder_dither(format, args.contains(&"--no-dither"));
        let mut params = json!({ "sessionId": session_id, "recorderId": recorder_id, "format": format, "sequence": sequence, "channels": channels, "sampleRate": sample_rate, "dither": dither, "queueCapacity": queue_capacity, "maximumChunksPerPass": maximum_chunks_per_pass, "idempotencyKey": idempotency_key });
        if let Some(node_id) = node_id {
            params["nodeId"] = json!(node_id);
        }
        let response = ControlPlane::with_storage("cli", database(args)?).dispatch_authorized(
            audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "recorders.create".into(),
                params: Some(params),
            },
            &ClientGrant::with_scopes([PermissionScope::Record]),
        );
        return response.result.ok_or_else(|| {
            CliError::InvalidArguments(
                response
                    .error
                    .map_or_else(|| "recorder creation failed".into(), |error| error.message),
            )
        });
    }
    if !matches!(
        action,
        "arm" | "start" | "pause" | "resume" | "split" | "stop"
    ) {
        return Err(CliError::InvalidArguments(
            "usage: recorder <create|arm|start|pause|resume|split|stop> ...".into(),
        ));
    }
    let session_id = args
        .get(2)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| CliError::InvalidArguments("recorder session id is required".into()))?;
    let frame = args.get(3).copied().filter(|value| !value.starts_with('-'));
    let frame = frame
        .map(|value| {
            value
                .parse::<u64>()
                .map_err(|_| CliError::InvalidArguments("recorder frame must be an integer".into()))
        })
        .transpose()?;
    if action != "arm" && frame.is_none() {
        return Err(CliError::InvalidArguments(
            "recorder frame is required for this action".into(),
        ));
    }
    let storage = database(args)?;
    let mut plane = ControlPlane::with_storage("cli", storage);
    let idempotency_key = option_value(args, "--idempotency-key")?;
    let method = format!("recorders.{action}");
    let mut params = json!({ "sessionId": session_id });
    if let Some(frame) = frame {
        params["frame"] = json!(frame);
    }
    params["idempotencyKey"] = json!(idempotency_key);
    plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method,
            params: Some(params),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("recorder operation failed".into()))
        .map_err(|error| CliError::Storage(format!("{error:?}")))
}

fn default_recorder_dither(format: &str, no_dither: bool) -> bool {
    !matches!(format, "wavFloat32" | "mp3") && !no_dither
}

fn session_command(args: &[&str]) -> Result<Value, CliError> {
    let action = args.get(1).copied().ok_or_else(|| {
        CliError::InvalidArguments(
            "usage: session <get|list|create|start|stop|delete|duplicate> [<session-id>] --database <path> [--limit N] [--cursor ID] [--idempotency-key KEY]".into(),
        )
    })?;
    if !matches!(
        action,
        "get" | "list" | "create" | "start" | "stop" | "delete" | "duplicate"
    ) {
        return Err(CliError::InvalidArguments(
            "usage: session <get|list|create|start|stop|delete|duplicate> [<session-id>] --database <path> [--limit N] [--cursor ID] [--idempotency-key KEY]".into(),
        ));
    }
    let storage = database(args)?;
    if action == "list" {
        let limit = args
            .iter()
            .position(|argument| *argument == "--limit")
            .map(|index| {
                args.get(index + 1)
                    .copied()
                    .ok_or_else(|| CliError::InvalidArguments("--limit requires a value".into()))?
                    .parse::<usize>()
                    .map_err(|_| CliError::InvalidArguments("--limit must be an integer".into()))
            })
            .transpose()?
            .unwrap_or(100);
        if !(1..=500).contains(&limit) {
            return Err(CliError::InvalidArguments(
                "--limit must be between 1 and 500".into(),
            ));
        }
        if let Some(cursor) = optional_option_value(args, "--cursor")? {
            let mut plane = ControlPlane::with_storage("cli", storage);
            let response = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "sessions.list".into(),
                params: Some(json!({ "cursor": cursor, "limit": limit })),
            });
            return response.result.ok_or_else(|| {
                CliError::InvalidArguments(
                    response
                        .error
                        .map_or_else(|| "session list unavailable".into(), |error| error.message),
                )
            });
        }
        return serde_json::to_value(
            storage
                .list_sessions(limit)
                .map_err(|error| CliError::Storage(format!("{error:?}")))?,
        )
        .map_err(|error| CliError::InvalidArguments(error.to_string()));
    }
    if action == "create" {
        let document_path = args
            .get(2)
            .copied()
            .filter(|value| !value.starts_with('-'))
            .ok_or_else(|| {
                CliError::InvalidArguments(
                    "usage: session create <document-path> --database <path> --idempotency-key KEY"
                        .into(),
                )
            })?;
        let document_path = std::path::Path::new(document_path);
        if !document_path.is_absolute() {
            return Err(CliError::InvalidArguments(
                "document path must be absolute".into(),
            ));
        }
        let document = read_bounded_file(
            document_path,
            audiorouter_storage::MAX_SESSION_DOCUMENT_BYTES,
            "session document",
        )?;
        let session: audiorouter_domain::Session = serde_json::from_str(&document)
            .map_err(|error| CliError::InvalidArguments(error.to_string()))?;
        let mut plane = ControlPlane::with_storage("cli", storage);
        let idempotency_key = option_value(args, "--idempotency-key")?;
        return plane
            .dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "sessions.create".into(),
                params: Some(json!({ "session": session, "idempotencyKey": idempotency_key })),
            })
            .result
            .ok_or_else(|| CliError::InvalidArguments("session create failed".into()))
            .map_err(|error| CliError::Storage(format!("{error:?}")));
    }
    let id = args
        .get(2)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: session <get|list|create|start|stop|delete|duplicate> [<session-id>] --database <path> [--limit N] [--cursor ID] --idempotency-key KEY"
                    .into(),
            )
        })?;
    let id = EntityId::new(id);
    if action == "duplicate" {
        let duplicate_id = args
            .get(3)
            .copied()
            .filter(|value| !value.starts_with('-'))
            .ok_or_else(|| {
                CliError::InvalidArguments(
                    "usage: session duplicate <source-session-id> <new-session-id> --database <path> --idempotency-key KEY"
                        .into(),
                )
            })?;
        let mut plane = ControlPlane::with_storage("cli", storage);
        let idempotency_key = option_value(args, "--idempotency-key")?;
        return plane
            .dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "sessions.duplicate".into(),
                params: Some(json!({
                    "sourceSessionId": id,
                    "sessionId": duplicate_id,
                    "idempotencyKey": idempotency_key
                })),
            })
            .result
            .ok_or_else(|| CliError::InvalidArguments("session duplicate failed".into()))
            .map_err(|error| CliError::Storage(format!("{error:?}")));
    }
    if action == "get" {
        let session = storage
            .load_session(&id)
            .map_err(|error| CliError::Storage(format!("{error:?}")))?
            .ok_or_else(|| CliError::InvalidArguments("session not found".into()))?;
        return serde_json::to_value(session)
            .map_err(|error| CliError::InvalidArguments(error.to_string()));
    }
    let mut plane = ControlPlane::with_storage("cli", storage);
    let idempotency_key = option_value(args, "--idempotency-key")?;
    let method = match action {
        "start" => "sessions.start",
        "stop" => "sessions.stop",
        "delete" => "sessions.delete",
        _ => unreachable!(),
    };
    plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(json!({ "sessionId": id, "idempotencyKey": idempotency_key })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("session mutation failed".into()))
        .map_err(|error| CliError::Storage(format!("{error:?}")))
}

fn request(method: &str) -> audiorouter_protocol::JsonRpcRequest {
    audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: None,
    }
}

fn help_value() -> Value {
    let mut value = json!({ "commands": ["help", "status", "diagnostics [--database <path>]", "schema", "devices list [--limit N] [--cursor ID]", "apps list", "applications list", "nodes types", "nodes describe", "routes inspect <session-id> <destination-node> --database <path>", "history <session-id> --database <path> [--limit N] [--cursor REVISION]", "graph plan <session-id> --base-revision <n> --file <candidate.json> --output <plan.json> --database <path>", "graph inspect <plan.json>", "graph apply <plan.json> --idempotency-key <key> --database <path>", "node set <session-id> <node-id> <parameter> --value <json-scalar> [--idempotency-key <key>] --database <path>", "operation get <operation-id> --database <path>", "session <get|list|create|start|stop|delete|duplicate> [<session-id>] --database <path> [--limit N] [--cursor ID]", "api methods", "api call <method> [<params-json-file|->] [--database <path>]", "backend serve --database <path> [--pipe \\\\.\\pipe\\audiorouter-control] [--connections 1..500]", "mcp serve --client-id <enrolled-client> --database <path> [--pipe \\\\.\\pipe\\audiorouter]", "export <session-id> --database <path>", "import <document-path> --database <path>", "export-bundle <session-id> --database <path> --output <path>", "import-bundle <bundle-path> --database <path> --staging <directory>"], "globalOptions": ["--json"], "note": "Graph plans are versioned local files; apply revalidates the current revision before committing. The local MCP stdio adapter supports stateless protocol 2026-07-28 and legacy initialize-handshake clients; all require an enrolled client; the bounded backend server requires the current Windows user to be enrolled in the database." });
    value["commands"][2] =
        json!("diagnostics [export] [--database <path>] [--output <absolute-path>]");
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(4, json!("backup --database <path> --output <new-path>"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(5, json!("virtual-devices list [--limit N] [--cursor ID]"));
    value["commands"].as_array_mut().unwrap().insert(
        6,
        json!("virtual-devices plan --operation <json-file> --database <path>"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        7,
        json!("virtual-devices apply <plan-id> --idempotency-key KEY --database <path>"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        8,
        json!("virtual-devices provision <bus-id> --instance-id ID --idempotency-key KEY --database <path>"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        9,
        json!("virtual-devices remove <bus-id> --idempotency-key KEY --database <path>"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        10,
        json!("virtual-routes list|replace --database <path> [--base-revision N --file <routes.json> --idempotency-key KEY]"),
    );
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(6, json!("plugins scan --directory <absolute-path>"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(7, json!("plugins list --directory <absolute-path>"));
    value["commands"].as_array_mut().unwrap().insert(
        8,
        json!("plugins retry --directory <absolute-path> --idempotency-key KEY"),
    );
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(7, json!("plugins inspect --path <absolute-path>"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(7, json!("presets list"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(7, json!("processors list"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(5, json!("backup prune --directory <path>"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(6, json!("restore --backup <path> --database <new-path>"));
    value["commands"]
        .as_array_mut()
        .unwrap()
        .insert(3, json!("startup get [--database <path>]"));
    value["commands"].as_array_mut().unwrap().insert(
        4,
        json!("startup plan --enabled|--disabled --database <absolute-path>"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        5,
        json!("startup apply <plan-id> --idempotency-key KEY --database <absolute-path>"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        6,
        json!("os-transition <lock|signOut|sleep|resume> --database <absolute-path> --idempotency-key KEY"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        7,
        json!("watch <session-id> --database <path> [--after N] [--limit N] [--category NAME]..."),
    );
    value["commands"].as_array_mut().unwrap().insert(
        15,
        json!("recordings list|get|recovery|preview|reveal|set-metadata|rename|remove-entry|recycle [<recording-id>] --database <path> [--limit N] [--cursor ID]"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        15,
        json!("recorder create <session-id> <recorder-id> --format FORMAT --channels 1|2 --sample-rate 44100|48000 [--no-dither] --database <path> --idempotency-key KEY | recorder <arm|start|pause|resume|split|stop> ..."),
    );
    value["commands"].as_array_mut().unwrap().insert(
        14,
        json!("operation get <operation-id> --database <path> | operation cancel <operation-id> --database <path> --idempotency-key KEY"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        14,
        json!("privacy mute <on|off> --database <path> --idempotency-key KEY"),
    );
    value["commands"].as_array_mut().unwrap().insert(
        15,
        json!("recovery clear-safe-mode --database <path> --idempotency-key KEY"),
    );
    value["commands"]
        .as_array_mut()
        .unwrap()
        .push(json!("virtual-cable status"));
    value
}

/// `virtual-cable status`: the AudioRouter cable driver's state, version and
/// cables (spec 17 §7.2). Read-only; installing stays a shell command.
fn virtual_cable_command(args: &[&str]) -> Result<Value, CliError> {
    if args.get(1).copied() != Some("status") {
        return Err(CliError::InvalidArguments(
            "usage: virtual-cable status".into(),
        ));
    }
    let response = ControlPlane::default().dispatch(request("virtualCable.status"));
    match (response.result, response.error) {
        (Some(result), _) => Ok(result),
        (None, Some(error)) => Err(CliError::InvalidArguments(error.message)),
        (None, None) => Err(CliError::InvalidArguments(
            "cable status unavailable".into(),
        )),
    }
}

fn option_value<'a>(args: &'a [&str], option: &str) -> Result<&'a str, CliError> {
    let index = args
        .iter()
        .position(|argument| *argument == option)
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} is required")))?;
    args.get(index + 1)
        .copied()
        .filter(|value| !value.is_empty() && !value.starts_with('-'))
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} requires a value")))
}

fn option_value_allow_negative<'a>(args: &'a [&str], option: &str) -> Result<&'a str, CliError> {
    let index = args
        .iter()
        .position(|argument| *argument == option)
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} is required")))?;
    args.get(index + 1)
        .copied()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} requires a value")))
}

fn database(args: &[&str]) -> Result<Storage, CliError> {
    let path = option_value(args, "--database")?;
    if !std::path::Path::new(path).is_absolute() {
        return Err(CliError::InvalidArguments(
            "--database path must be absolute".into(),
        ));
    }
    Storage::open(path).map_err(|error| CliError::Storage(format!("{error:?}")))
}

fn export_session(args: &[&str]) -> Result<Value, CliError> {
    let id = args
        .get(1)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments("usage: export <session-id> --database <path>".into())
        })?;
    let storage = database(args)?;
    let mut plane = ControlPlane::with_storage("cli", storage);
    plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.export".into(),
            params: Some(json!({ "sessionId": id })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("session export failed".into()))
        .map_err(|error| CliError::Storage(format!("{error:?}")))
}

fn import_session(args: &[&str]) -> Result<Value, CliError> {
    let path = args
        .get(1)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: import <document-path> --database <path> [--idempotency-key KEY]".into(),
            )
        })?;
    let document = read_bounded_file(
        std::path::Path::new(path),
        audiorouter_storage::MAX_SESSION_DOCUMENT_BYTES,
        "session document",
    )?;
    let storage = database(args)?;
    let session: audiorouter_domain::Session = serde_json::from_str(&document)
        .map_err(|error| CliError::InvalidArguments(error.to_string()))?;
    let mut plane = ControlPlane::with_storage("cli", storage);
    let planned = plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.importPlan".into(),
            params: Some(json!({ "session": session })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("session import plan failed".into()))
        .map_err(|error| CliError::Storage(format!("{error:?}")))?;
    let idempotency_key = optional_option_value(args, "--idempotency-key")?
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "cli-import-{}",
                planned["session"]["id"].as_str().unwrap_or("session")
            )
        });
    plane
        .dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "sessions.importCommit".into(),
            params: Some(json!({ "planId": planned["planId"], "idempotencyKey": idempotency_key })),
        })
        .result
        .ok_or_else(|| CliError::InvalidArguments("session import commit failed".into()))
        .map_err(|error| CliError::Storage(format!("{error:?}")))
}

fn absolute_option(args: &[&str], option: &str) -> Result<std::path::PathBuf, CliError> {
    let value = option_value(args, option)?;
    let path = std::path::PathBuf::from(value);
    if !path.is_absolute() {
        return Err(CliError::InvalidArguments(format!(
            "{option} path must be absolute"
        )));
    }
    Ok(path)
}

fn export_bundle(args: &[&str]) -> Result<Value, CliError> {
    let id = args
        .get(1)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: export-bundle <session-id> --database <path> --output <path>".into(),
            )
        })?;
    let output = absolute_option(args, "--output")?;
    let storage = database(args)?;
    storage
        .export_bundle(&EntityId::new(id), &output)
        .map_err(|error| CliError::Storage(format!("{error:?}")))?;
    Ok(json!({ "sessionId": id, "output": output }))
}

fn import_bundle(args: &[&str]) -> Result<Value, CliError> {
    let input = args
        .get(1)
        .copied()
        .filter(|value| !value.starts_with('-'))
        .ok_or_else(|| {
            CliError::InvalidArguments(
                "usage: import-bundle <bundle-path> --database <path> --staging <directory>".into(),
            )
        })?;
    let input = std::path::Path::new(input);
    if !input.is_absolute() {
        return Err(CliError::InvalidArguments(
            "bundle path must be absolute".into(),
        ));
    }
    let staging = absolute_option(args, "--staging")?;
    let storage = database(args)?;
    let session = storage
        .import_bundle(input, &staging)
        .map_err(|error| CliError::Storage(format!("{error:?}")))?;
    serde_json::to_value(session).map_err(|error| CliError::InvalidArguments(error.to_string()))
}

fn render_human(command: &str, value: &Value) -> String {
    if command == "help" {
        return format!(
            "AudioRouter M01\n{}\n",
            value["commands"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into())
}

/// Run the local MCP stdio adapter for modern stateless and legacy MCP clients.
/// stdout is reserved for newline-delimited JSON-RPC; diagnostics go to stderr.
/// The largest MCP message one stdio line may carry.
const MAX_MCP_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

/// One newline-delimited MCP message read from stdio.
#[derive(Debug, PartialEq, Eq)]
enum McpLine {
    Text(String),
    /// Over the limit; the rest of the line was skipped without buffering.
    TooLong,
    /// Not UTF-8; answered with a parse error instead of ending the session.
    InvalidUtf8,
}

/// Reads the next line, buffering at most `limit` bytes of it (review
/// 2026-11-01, P3-1: `lines()` buffered a whole line before the size check
/// and ended the session on invalid UTF-8). None at end of input.
fn read_mcp_line(
    input: &mut impl std::io::BufRead,
    limit: usize,
) -> std::io::Result<Option<McpLine>> {
    let mut bytes = Vec::new();
    let read = std::io::Read::take(&mut *input, limit as u64 + 1).read_until(b'\n', &mut bytes)?;
    if read == 0 {
        return Ok(None);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    } else if bytes.len() > limit {
        input.skip_until(b'\n')?;
        return Ok(Some(McpLine::TooLong));
    }
    if bytes.len() > limit {
        return Ok(Some(McpLine::TooLong));
    }
    Ok(Some(match String::from_utf8(bytes) {
        Ok(text) => McpLine::Text(text),
        Err(_) => McpLine::InvalidUtf8,
    }))
}

pub fn run_mcp_stdio(args: &[String]) -> Result<(), CliError> {
    // The OpenAI tunnel runtime uses this credential only to authenticate its
    // control-plane connection. It launches this trusted MCP child with the
    // inherited environment, so discard the credential before doing any I/O.
    if std::env::var_os("AUDIOROUTER_TUNNEL_CHILD").is_some() {
        std::env::remove_var("CONTROL_PLANE_API_KEY");
        std::env::remove_var("OPENAI_API_KEY");
        std::env::remove_var("AUDIOROUTER_TUNNEL_CHILD");
    }
    let database_path = option_value_owned(args, "--database")?;
    let client_id = option_value_owned(args, "--client-id")?;
    let pipe_name = args
        .iter()
        .position(|value| value == "--pipe")
        .and_then(|index| args.get(index + 1))
        .cloned()
        .or_else(|| std::env::var("AUDIOROUTER_CONTROL_PIPE").ok());
    let database_path = std::path::PathBuf::from(database_path);
    if !database_path.is_absolute() {
        return Err(CliError::InvalidArguments(
            "--database path must be absolute".into(),
        ));
    }
    if pipe_name.is_none() {
        match is_running_app_database(&database_path) {
            Ok(true) => {
                return Err(CliError::InvalidArguments(format!(
                    "AudioRouter is running and owns this database; add --pipe {APP_CONTROL_PIPE} so MCP works through its backend"
                )))
            }
            Ok(false) => {}
            // The probe saw something it could not open (for example another
            // Windows user's server). Starting a second control plane over
            // this database would race that server, so say what happened.
            Err(reason) => {
                return Err(CliError::InvalidArguments(format!(
                    "AudioRouter's control pipe could not be examined ({reason}); if the app is running, add --pipe {APP_CONTROL_PIPE} so MCP works through its backend"
                )))
            }
        }
    }
    let mut plane = if pipe_name.is_some() {
        // All dispatch goes through the serving backend. Opening its storage
        // as a standalone control plane would prune recovery records and claim
        // another backend epoch even for the desktop's read-only preflight.
        ControlPlane::new("mcp-pipe-proxy")
    } else {
        let storage = Storage::open(&database_path)
            .map_err(|error| CliError::Storage(format!("{error:?}")))?;
        ControlPlane::with_storage("mcp", storage)
    };
    let read_grant = |plane: &ControlPlane| {
        if pipe_name.is_some() {
            mcp_pipe_role_grant(&database_path, &client_id)
        } else {
            plane
                .grant_for_client(&client_id)
                .map_err(|_| CliError::Storage("client enrollment unavailable".into()))
        }
    };
    if read_grant(&plane)?.is_none() {
        return Err(CliError::InvalidArguments(
            "client is not enrolled or has been revoked".into(),
        ));
    }
    let advanced_tools = args.iter().any(|value| value == "--advanced-tools");
    let stdin = std::io::stdin();
    let mut stdout = std::io::BufWriter::new(std::io::stdout().lock());
    let mut initialized = false;
    let mut input = stdin.lock();
    while let Some(line) = read_mcp_line(&mut input, MAX_MCP_MESSAGE_BYTES)
        .map_err(|error| CliError::Io(error.to_string()))?
    {
        // One bad message is answered with a JSON-RPC error; the session
        // stays open for the client's next request.
        let line = match line {
            McpLine::Text(line) => line,
            McpLine::TooLong => {
                write_mcp_message(
                    &mut stdout,
                    &mcp_error(None, -32600, "MCP message exceeds the 4 MiB limit"),
                )?;
                continue;
            }
            McpLine::InvalidUtf8 => {
                write_mcp_message(
                    &mut stdout,
                    &mcp_error(None, -32700, "parse error: invalid UTF-8"),
                )?;
                continue;
            }
        };
        let message: Value = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(_) => {
                write_mcp_message(
                    &mut stdout,
                    &mcp_error(None, -32700, "parse error: invalid JSON"),
                )?;
                continue;
            }
        };
        // A batch (allowed by MCP 2025-03-26, removed in 2025-06-18) or any
        // non-object gets an answer, not silence: a client waiting on it
        // would otherwise hang.
        if !message.is_object() {
            write_mcp_message(
                &mut stdout,
                &mcp_error(
                    None,
                    -32600,
                    if message.is_array() {
                        "JSON-RPC batches are not supported; send one request per line"
                    } else {
                        "invalid request: a JSON-RPC message must be an object"
                    },
                ),
            )?;
            continue;
        }
        // An object without a method is a response to a request this server
        // never sends; there is nothing to answer.
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            continue;
        };
        let id = message.get("id").cloned();
        // JSON-RPC: a message without an id is a notification. It gets no
        // reply, not even an error (`notifications/cancelled`,
        // `notifications/roots/list_changed`, ...), and never runs a tool:
        // the client could not learn its outcome.
        if id.is_none() {
            continue;
        }
        let modern_meta = message.get("params").and_then(|params| params.get("_meta"));
        // Legacy MCP also permits _meta (progress tokens and client extensions).
        // Only discovery or explicit stateless protocol fields select the modern
        // envelope; ordinary metadata must not reject a legacy handshake/call.
        let modern_request = method == "server/discover"
            || modern_meta.is_some_and(|meta| {
                [
                    "io.modelcontextprotocol/protocolVersion",
                    "io.modelcontextprotocol/clientCapabilities",
                    "io.modelcontextprotocol/clientInfo",
                ]
                .iter()
                .any(|key| meta.get(key).is_some())
            });
        let modern_version = modern_meta
            .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"))
            .and_then(Value::as_str);
        // Revocation and role changes must take effect in a live sidecar,
        // including the standalone (no-pipe) mode.
        let grant = read_grant(&plane)?.unwrap_or_default();
        let modern_valid = if modern_request {
            match modern_version {
                Some("2026-07-28") => modern_meta
                    .and_then(|meta| meta.get("io.modelcontextprotocol/clientCapabilities"))
                    .is_some_and(Value::is_object),
                _ => false,
            }
        } else {
            false
        };
        let mut response = if modern_request && modern_version != Some("2026-07-28") {
            Some(mcp_unsupported_protocol_error(
                id.clone(),
                modern_version.unwrap_or(""),
            ))
        } else if modern_request && !modern_valid {
            Some(mcp_error(
                id.clone(),
                -32602,
                "modern MCP requests require protocolVersion 2026-07-28 and an object clientCapabilities",
            ))
        } else {
            match method {
            "server/discover" if modern_valid => Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "resultType": "complete",
                    "supportedVersions": ["2026-07-28"],
                    "capabilities": { "tools": {}, "resources": {} },
                    "_meta": { "io.modelcontextprotocol/serverInfo": {
                        "name": "audiorouter", "version": env!("CARGO_PKG_VERSION")
                    } },
                    "instructions": MCP_SERVER_INSTRUCTIONS,
                    "ttlMs": 3600000,
                    "cacheScope": "public"
                }
            })),
            "initialize" => {
                // Version negotiation (MCP lifecycle): answer the requested
                // version when supported, otherwise the latest one this
                // server supports; the client decides whether to continue.
                let requested = message["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or_default();
                let negotiated = MCP_LEGACY_VERSIONS
                    .iter()
                    .find(|version| **version == requested)
                    .copied()
                    .unwrap_or(MCP_LEGACY_VERSIONS[0]);
                initialized = true;
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": negotiated,
                        "capabilities": { "tools": { "listChanged": false }, "resources": { "subscribe": false, "listChanged": false } },
                        "serverInfo": { "name": "audiorouter", "title": "AudioRouter", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": MCP_SERVER_INSTRUCTIONS
                    }
                }))
            }
            "notifications/initialized" => None,
            // Legacy MCP allows ping at any time, also before initialize.
            "ping" if !modern_request => Some(json!({
                "jsonrpc": "2.0", "id": id, "result": {}
            })),
            "tools/list" if modern_valid || initialized => Some(json!({
                "jsonrpc": "2.0", "id": id, "result": { "tools": mcp_listed_tools(advanced_tools) }
            })),
            "tools/call"
                if (modern_valid || initialized)
                    && !message["params"]["name"]
                        .as_str()
                        .is_some_and(is_known_mcp_tool) =>
            {
                Some(mcp_error(
                    id,
                    -32602,
                    &format!(
                        "Unknown tool: {}. Call tools/list for the available tools.",
                        message["params"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .chars()
                            .filter(|character| !character.is_control())
                            .take(96)
                            .collect::<String>()
                    ),
                ))
            }
            "tools/call"
                if (modern_valid || initialized)
                    && !advanced_tools
                    && !message["params"]["name"]
                        .as_str()
                        .is_some_and(is_default_mcp_tool) =>
            {
                Some(mcp_tool_error(
                    id,
                    "This is an advanced AudioRouter tool. Start the MCP server with --advanced-tools to use it.",
                ))
            }
            "tools/call" if modern_valid || initialized => {
                // One correlation ID per tool call: every backend request the
                // tool makes carries it, and the activity record names it.
                let request_id = audiorouter_protocol::diagnostics::new_correlation_id();
                MCP_TOOL_CONTEXT.with(|current| {
                    *current.borrow_mut() = Some((
                        request_id.clone(),
                        message["params"]["name"] == "list_sessions",
                    ));
                });
                let response = mcp_tool_call(
                    &mut plane,
                    &client_id,
                    &grant,
                    pipe_name.as_deref(),
                    &message,
                );
                MCP_TOOL_CONTEXT.with(|current| *current.borrow_mut() = None);
                log_mcp_tool_activity(&client_id, &message, &response, &request_id);
                Some(response)
            }
            "resources/list" if modern_valid || initialized => Some(json!({
                "jsonrpc": "2.0", "id": id, "result": { "resources": mcp_resources() }
            })),
            // Every resource has a fixed URI; there are no templates.
            "resources/templates/list" if modern_valid || initialized => Some(json!({
                "jsonrpc": "2.0", "id": id, "result": { "resourceTemplates": [] }
            })),
            "resources/read" if modern_valid || initialized => Some(mcp_resource_read(
                &mut plane,
                &client_id,
                &grant,
                pipe_name.as_deref(),
                &message,
            )),
            // -32600, not -32002: MCP uses -32002 for "resource not found".
            _ => Some(mcp_error(
                id,
                if modern_valid || initialized {
                    -32601
                } else {
                    -32600
                },
                if modern_valid || initialized { "method not found" } else { "MCP session is not initialized; send initialize first" },
            )),
            }
        };
        if modern_valid && method != "server/discover" {
            if let Some(value) = response.as_mut() {
                mcp_add_modern_result_metadata(value, method);
            }
        }
        if let Some(response) = response {
            write_mcp_message(&mut stdout, &response)?;
        }
    }
    Ok(())
}

/// Local role information only guards the MCP workflows that create and then
/// open a session. The pipe backend authenticates and reauthorizes each call,
/// including any separate recording permission.
fn mcp_pipe_role_grant(
    database: &std::path::Path,
    client_id: &str,
) -> Result<Option<ClientGrant>, CliError> {
    use audiorouter_control::ClientRole;

    let enrollment = Storage::read_client_enrollment(database, client_id)
        .map_err(|_| CliError::Storage("client enrollment unavailable".into()))?;
    let Some((role, false)) = enrollment else {
        return Ok(None);
    };
    let role = match role.as_str() {
        "observer" => ClientRole::Observer,
        "editor" => ClientRole::Editor,
        "operator" => ClientRole::Operator,
        _ => return Err(CliError::Storage("client enrollment unavailable".into())),
    };
    Ok(Some(ClientGrant::for_role(role)))
}

/// The desktop app's control pipe (`src-tauri` `DEFAULT_PIPE_NAME`).
const APP_CONTROL_PIPE: &str = r"\\.\pipe\audiorouter-control";

/// What the desktop app's control pipe showed.
#[derive(Debug)]
enum AppPipeState {
    /// No server has created the pipe.
    Missing,
    /// A server owns the pipe. A busy pipe (every instance serves another
    /// client, as during a long bundle export) is owned too.
    Owned,
    /// The pipe exists but could not be examined (for example a server of
    /// another Windows user). Carries the reason, so a caller never reports
    /// this as "the app is not running".
    Unreadable(String),
}

/// Probe `name` without sending a request. Only [`AppPipeState::Missing`]
/// means no app is running.
fn app_pipe_state(name: &str) -> AppPipeState {
    match audiorouter_transport::probe_pipe(name) {
        Ok(probe) if probe.is_owned() => AppPipeState::Owned,
        Ok(_) => AppPipeState::Missing,
        Err(error) => AppPipeState::Unreadable(error.to_string()),
    }
}

/// `Ok(true)` when `database` is the desktop app's own database and the app's
/// backend answers on its pipe. An MCP server without `--pipe` would then
/// run a second control plane over the same data, so its edits and device
/// actions would race the app's. `Ok(false)` when the database is another
/// file or nothing owns the pipe; `Err` carries why the pipe could not be
/// examined.
fn is_running_app_database(database: &std::path::Path) -> Result<bool, String> {
    let Some(app_database) = std::env::var_os("LOCALAPPDATA").map(|root| {
        std::path::PathBuf::from(root)
            .join("AudioRouter")
            .join("state.sqlite")
    }) else {
        return Ok(false);
    };
    let same_file = match (
        std::fs::canonicalize(database),
        std::fs::canonicalize(&app_database),
    ) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    };
    if !same_file {
        return Ok(false);
    }
    match app_pipe_state(APP_CONTROL_PIPE) {
        AppPipeState::Owned => Ok(true),
        AppPipeState::Missing => Ok(false),
        AppPipeState::Unreadable(reason) => Err(reason),
    }
}

fn write_mcp_message(output: &mut impl Write, message: &Value) -> Result<(), CliError> {
    serde_json::to_writer(&mut *output, message)
        .map_err(|error| CliError::Io(error.to_string()))?;
    output
        .write_all(b"\n")
        .map_err(|error| CliError::Io(error.to_string()))?;
    output
        .flush()
        .map_err(|error| CliError::Io(error.to_string()))
}

/// Task-level tools an assistant sees by default. The rest (native pumps and
/// bridges, virtual-device apply, low-level recorder steps, OS transitions,
/// raw graph plans and `call_api`) are listed only with `--advanced-tools`:
/// every listed schema costs the assistant context, and internal plumbing
/// invites wrong choices. The backend's permission checks apply either way.
const DEFAULT_MCP_TOOLS: &[&str] = &[
    "get_recipes",
    "list_sessions",
    "open_session",
    "create_session",
    "rename_session",
    "list_goals",
    "list_saved_versions",
    "go_back_to_version",
    "list_my_presets",
    "save_my_preset",
    "delete_my_preset",
    "start_from_goal",
    "get_session_summary",
    "get_session",
    "list_tool_kinds",
    "list_processors",
    "add_tool",
    "remove_tool",
    "connect_nodes",
    "disconnect_nodes",
    "change_settings",
    "toggle_setting",
    "play",
    "toggle_play",
    "control_session",
    "toggle_mic_mute",
    "set_privacy_mute",
    "get_levels",
    "describe_capabilities",
    "list_devices",
    "list_applications",
    "list_plugins",
    "inspect_routes",
    "export_session",
    "plan_session_import",
    "commit_session_import",
    "list_recordings",
    "list_live_recorders",
    "get_recording",
    "start_recording",
    "stop_recording",
    "set_recording_metadata",
    "rename_recording",
    "get_startup",
    "get_operation",
    "cancel_operation",
    "list_sounds",
    "trigger_sound",
    "stop_sounds",
    "get_soundboard_status",
    "list_midi_devices",
    "play_notes",
    "control_audio_file",
    "control_time_shift",
    "reset_meter",
    "resume_plugin",
    "add_plugin_sidechain_port",
    "remove_plugin_sidechain_port",
    "select_plugin_program",
    "apply_plugin_preset",
    "undo_last_change",
    "duplicate_session",
    "delete_session",
    "list_presets",
    "get_status",
    "get_virtual_cable_status",
    // Read-only bus lists (owner decision A3, 2026-11-27): changing buses
    // still needs device administration, which no MCP role holds.
    "list_virtual_devices",
    "list_virtual_routes",
    "get_obs_status",
    "check_setup",
];

fn is_default_mcp_tool(name: &str) -> bool {
    DEFAULT_MCP_TOOLS.contains(&name)
}

/// Any tool in the catalog, default or advanced.
fn is_known_mcp_tool(name: &str) -> bool {
    // The catalog is fixed for the process; build its names once instead of
    // the whole JSON catalog on every tools/call.
    static NAMES: std::sync::OnceLock<std::collections::HashSet<String>> =
        std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            mcp_tools()
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tool| tool["name"].as_str().map(str::to_owned))
                .collect()
        })
        .contains(name)
}

/// Legacy (initialize-based) MCP versions, newest first. An unknown request
/// is answered with the first one.
const MCP_LEGACY_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

/// Sent at initialize: how an assistant should approach AudioRouter.
const MCP_SERVER_INSTRUCTIONS: &str = "AudioRouter routes and processes the user's audio on this PC. Start with get_session_summary to see the open setup, and with get_recipes when the user asks for a result rather than a step. Name nodes as get_session_summary shows them. Tools that act on one session use the open session when sessionId is omitted; on list tools sessionId is an optional filter. Never choose a microphone or output device for the user: ask. Tools use the permissions of this enrolled client (Observer reads, including saved recordings and the plugin list; Editor builds routes; Operator also stops, starts prepared routes and controls running audio). Starting audio with Play and inspecting plugins are done by the user in the AudioRouter window. Starting, stopping, renaming and tagging recordings work only if the user allowed recording for this assistant in AudioRouter; start a recording only when the user asked for one. If a call is refused, say so and suggest the user do it in the AudioRouter window. No audio content is ever exposed. A retry reuses the same idempotency key and returns the recorded outcome; after AudioRouter restarted, a recorded play or recording is refused with idempotencyConflict instead of starting again, so send a new request. Use a new key for a new action, or omit it to get a fresh one.";

fn mcp_listed_tools(advanced: bool) -> Value {
    let tools = mcp_tools();
    if advanced {
        return tools;
    }
    Value::Array(
        tools
            .as_array()
            .into_iter()
            .flatten()
            .filter(|tool| tool["name"].as_str().is_some_and(is_default_mcp_tool))
            .cloned()
            .collect(),
    )
}

thread_local! {
    /// Correlation ID of the MCP tool call this thread is serving, carried as
    /// `requestId` on each backend request it makes (P2-3).
    static MCP_TOOL_CONTEXT: std::cell::RefCell<Option<(String, bool)>> =
        const { std::cell::RefCell::new(None) };
}

/// Keep an auditable, local summary of assistant tool use. Argument values are
/// deliberately excluded because call_api may contain private configuration or
/// opaque media; only safe argument field names and outcome are recorded.
fn log_mcp_tool_activity(client_id: &str, request: &Value, response: &Value, request_id: &str) {
    use std::io::Write;
    static LOG_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let lock = LOG_LOCK.get_or_init(|| std::sync::Mutex::new(()));
    let Ok(_guard) = lock.lock() else { return };
    #[cfg(windows)]
    let Some(_cross_process_guard) =
        audiorouter_transport::acquire_diagnostic_mutex("AudioRouter.McpActivity")
    else {
        return;
    };
    let Some(root) = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(std::path::PathBuf::from))
    else {
        return;
    };
    let directory = root.join("AudioRouter").join("logs");
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let path = directory.join("mcp-activity.jsonl");
    const LIMIT: u64 = 256 * 1024;
    if std::fs::metadata(&path)
        .map(|metadata| metadata.len() >= LIMIT)
        .unwrap_or(false)
    {
        let previous = directory.join("mcp-activity.previous.jsonl");
        let _ = std::fs::remove_file(&previous);
        let _ = std::fs::rename(&path, previous);
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    let record = mcp_tool_activity_record(client_id, request, response, now_ms, request_id);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = serde_json::to_writer(&mut file, &record);
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

fn mcp_tool_activity_record(
    client_id: &str,
    request: &Value,
    response: &Value,
    now_ms: u128,
    request_id: &str,
) -> Value {
    let request_id = audiorouter_protocol::diagnostics::valid_correlation_id(Some(request_id));
    let tool = request
        .pointer("/params/name")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .chars()
        .filter(|character| !character.is_control())
        .take(96)
        .collect::<String>();
    let keys = request
        .pointer("/params/arguments")
        .and_then(Value::as_object)
        .map(|object| {
            object
                .keys()
                .filter(|key| {
                    ![
                        "token",
                        "secret",
                        "password",
                        "credential",
                        "audio",
                        "media",
                        "data",
                        "content",
                        "path",
                        // Network pairing keys (P2-5).
                        "pairing",
                    ]
                    .iter()
                    .any(|sensitive| {
                        key.as_bytes()
                            .windows(sensitive.len())
                            .any(|window| window.eq_ignore_ascii_case(sensitive.as_bytes()))
                    })
                })
                .take(32)
                .map(|key| {
                    key.chars()
                        .filter(|character| !character.is_control())
                        .take(64)
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let failed = response
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || response.get("error").is_some();
    let error_kind = response
        .pointer("/error/data/code")
        .and_then(Value::as_str)
        .filter(|kind| {
            matches!(
                *kind,
                "permissionDenied"
                    | "revisionConflict"
                    | "sessionNotStopped"
                    | "rateLimited"
                    | "invalidParams"
                    | "notFound"
                    | "unavailable"
                    | "unsupported"
                    | "internalError"
            )
        })
        .or_else(|| failed.then_some("toolError"));
    let client_id = client_id
        .chars()
        .filter(|character| !character.is_control())
        .take(128)
        .collect::<String>();
    serde_json::json!({ "timeUnixMs": now_ms, "requestId": request_id, "clientId": client_id, "tool": tool, "argumentFields": keys, "outcome": if failed { "error" } else { "ok" }, "errorKind": error_kind })
}

fn option_value_owned(args: &[String], option: &str) -> Result<String, CliError> {
    let index = args
        .iter()
        .position(|value| value == option)
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} is required")))?;
    args.get(index + 1)
        .filter(|value| !value.is_empty() && !value.starts_with('-'))
        .cloned()
        .ok_or_else(|| CliError::InvalidArguments(format!("{option} requires a value")))
}

fn optional_option_value_owned(args: &[String], option: &str) -> Result<Option<String>, CliError> {
    match args.iter().position(|value| value == option) {
        Some(index) => args
            .get(index + 1)
            .filter(|value| !value.is_empty() && !value.starts_with('-'))
            .cloned()
            .map(Some)
            .ok_or_else(|| CliError::InvalidArguments(format!("{option} requires a value"))),
        None => Ok(None),
    }
}

fn mcp_error(id: Option<Value>, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn mcp_unsupported_protocol_error(id: Option<Value>, requested: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32022,
            "message": "Unsupported protocol version",
            "data": { "supported": ["2026-07-28"], "requested": requested }
        }
    })
}

fn mcp_add_modern_result_metadata(response: &mut Value, method: &str) {
    let Some(result) = response.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    result
        .entry("resultType")
        .or_insert_with(|| json!("complete"));
    result.insert(
        "_meta".into(),
        json!({ "io.modelcontextprotocol/serverInfo": {
            "name": "audiorouter", "version": env!("CARGO_PKG_VERSION")
        } }),
    );
    if matches!(method, "tools/list" | "resources/list" | "resources/read") {
        result.insert(
            "ttlMs".into(),
            json!(if method == "resources/read" {
                0
            } else {
                300000
            }),
        );
        result.insert(
            "cacheScope".into(),
            json!(if method == "resources/read" {
                "private"
            } else {
                "public"
            }),
        );
    }
}

/// MCP behavior hints. `readOnlyHint` must equal "every backend method the
/// tool calls is ReadOnly or PlanOnly in `API_METHODS`";
/// `mcp_read_only_hints_match_the_side_effects_of_the_methods_called`
/// runs every tool and checks it, so a wrong entry fails the build.
fn mcp_tool_annotations(name: &str) -> Value {
    let read_only = matches!(
        name,
        "get_recipes"
            | "list_sessions"
            | "get_session_summary"
            | "list_tool_kinds"
            | "get_levels"
            | "describe_capabilities"
            | "get_startup"
            | "list_devices"
            | "list_plugins"
            | "list_virtual_devices"
            | "list_virtual_routes"
            | "list_applications"
            | "list_processors"
            | "get_session"
            | "export_session"
            | "plan_session_import"
            | "inspect_routes"
            | "get_operation"
            | "list_recordings"
            | "list_live_recorders"
            | "get_recording"
            | "get_recording_recovery"
            | "preview_recording"
            | "plan_graph_change"
            | "plan_startup"
            | "plan_virtual_device"
            | "plan_virtual_device_change"
            | "list_sounds"
            | "get_soundboard_status"
            | "list_midi_devices"
            | "list_plugin_programs"
            | "list_plugin_buses"
            | "list_presets"
            | "list_goals"
            | "list_saved_versions"
            | "list_my_presets"
            | "get_status"
            | "get_virtual_cable_status"
            | "get_obs_status"
            | "check_setup"
    );
    // Changes that undo_last_change cannot reverse. Removing a tool or a
    // connection is undoable, so it is not marked: a confirmation on every
    // edit would bury the ones that matter. call_api may name anything.
    let destructive = !read_only
        && matches!(
            name,
            "delete_session"
                | "delete_my_preset"
                | "remove_recording_entry"
                | "recycle_recording"
                | "apply_virtual_device"
                | "apply_virtual_device_change"
                | "remove_virtual_device"
                | "replace_virtual_routes"
                | "call_api"
        );
    // Repeating the same call changes things again: a toggle flips back, a
    // press plays again, a jump moves again, an undo undoes one more change,
    // and a creation without a key makes a second one.
    let idempotent = read_only
        || !matches!(
            name,
            "reveal_recording"
                | "call_api"
                | "trigger_sound"
                | "play_notes"
                | "control_time_shift"
                | "undo_last_change"
                | "start_from_goal"
                | "go_back_to_version"
                | "duplicate_session"
                | "create_session"
                | "add_tool"
                | "toggle_play"
                | "toggle_mic_mute"
                | "toggle_setting"
        );
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        // Everything acts on this PC's AudioRouter, never the open web.
        "openWorldHint": false
    })
}

/// A short human title for a tool name: `list_sessions` -> `List sessions`.
fn mcp_tool_title(name: &str) -> String {
    let words = name.replace('_', " ");
    let mut characters = words.chars();
    characters
        .next()
        .map(|first| first.to_ascii_uppercase().to_string() + characters.as_str())
        .unwrap_or_default()
}

const OUTPUT_SWITCH_RECIPE: &str = "15. Send one source to either of two outputs (Output Switch): add_tool kind=outputSwitch name=Destinations; connect_nodes from=<source> to=Destinations; connect_nodes from=Destinations fromOutput=a to=<first output>; connect_nodes from=Destinations fromOutput=b to=<second output>. If either output is already connected, disconnect its old source first. toggle_setting node=Destinations target=selected switches the active side. A disconnected selected side stays silent; it never falls back. get_session_summary shows fromOutput and toInput on connections.";

fn mcp_tools() -> Value {
    let mut tools = json!([
        { "name": "prepare_plugin_update", "description": "After the user scans an updated plugin, prepare replacement parameters for its existing node while preserving opaque settings. Does not change the route or play audio. Apply the returned parameters with change_settings while stopped, retaining wiring. resetState=true deliberately ignores saved state and starts from defaults; the old assets remain. Not available to assistants by default: needs the plugin-scan permission, which MCP clients are not given.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string" }, "node": { "type": "string", "minLength": 1 }, "resetState": { "type": "boolean" } }, "required": ["node"], "additionalProperties": false } },
        { "name": "get_recipes", "description": "Start here when the user asks for a result rather than a specific step (clean up my voice, lower the game while I talk, record a podcast, use AudioRouter as a Discord microphone). Returns step-by-step recipes using the other tools.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "list_sessions", "description": "List saved sessions (setups) with their IDs, names and revisions. Results come in pages: pass nextCursor as cursor to read the next page, until nextCursor is null. AudioRouter works on one open session at a time.", "inputSchema": { "type": "object", "properties": { "cursor": { "type": ["string", "null"], "minLength": 1, "description": "The nextCursor returned by the previous page; omit for the first page." }, "limit": { "type": "integer", "minimum": 1, "maximum": 100 } }, "required": [], "additionalProperties": false } },
        { "name": "open_session", "description": "Open (select) a session by ID so later calls without sessionId use it. Does not start audio. Needs the Operator role; an Editor can read and edit a session only by passing its sessionId.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; generated when omitted." } }, "required": ["sessionId"], "additionalProperties": false } },
        { "name": "create_session", "description": "Create a new empty session with a name and open it; then add_tool and connect_nodes to build it. Needs the Operator role, because opening the new session is a session control; ask the user to create it in AudioRouter otherwise.", "inputSchema": { "type": "object", "properties": { "name": { "type": "string", "minLength": 1, "maxLength": 120 }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; generated when omitted." } }, "required": ["name"], "additionalProperties": false } },
        { "name": "rename_session", "description": "Rename a session (default: the one open in AudioRouter). Saved as a new version that undo_last_change can reverse; audio keeps playing. Editor or Operator.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "name": { "type": "string", "minLength": 1, "maxLength": 120, "description": "New session name." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["name"], "additionalProperties": false } },
        { "name": "get_session_summary", "description": "Read the current audio setup in plain terms: every node with its readable settings, every connection by name, and whether audio is playing or the mic is muted. Call this before changing anything.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." } }, "required": [], "additionalProperties": false } },
        { "name": "list_tool_kinds", "description": "List the tools and devices you can add (kind, plain description, inputs, outputs, settings with ranges and defaults).", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "add_tool", "description": "Add a tool or device by kind, for example compressor, gate, duck, meter or recorder. Use between to insert it into an existing connection, or after to place it after a node. Saved and live.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "kind": { "type": "string", "minLength": 1, "description": "Kind from list_tool_kinds." }, "name": { "type": "string", "minLength": 1, "description": "Optional display name." }, "parameters": { "type": "object", "description": "Optional settings, by name." }, "between": { "type": "object", "properties": { "from": { "type": "string" }, "to": { "type": "string" } }, "required": ["from", "to"], "description": "Insert into the connection from -> to." }, "after": { "type": "string", "minLength": 1, "description": "Place after this node (by name)." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["kind"], "additionalProperties": false } },
        { "name": "remove_tool", "description": "Remove a node by name; its neighbours are reconnected unless bridge is false. Saved and live.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Node name or ID." }, "bridge": { "type": "boolean" }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "connect_nodes", "description": "Connect one node's output to another node's input, by name. Saved and live.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "from": { "type": "string", "minLength": 1, "description": "Source node name or ID." }, "to": { "type": "string", "minLength": 1, "description": "Destination node name or ID." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["from", "to"], "additionalProperties": false } },
        { "name": "disconnect_nodes", "description": "Remove the connection between two nodes, by name. Saved and live.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "from": { "type": "string", "minLength": 1, "description": "Source node name or ID." }, "to": { "type": "string", "minLength": 1, "description": "Destination node name or ID." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["from", "to"], "additionalProperties": false } },
        { "name": "change_settings", "description": "Change a node by name: settings (parameters, e.g. {\"thresholdDb\": -40}), enabled, bypass or name. Values are validated; applied live and saved.", "inputSchema": { "type": "object", "properties": { "baseRevision": { "type": "integer", "minimum": 0, "description": "Only apply if the saved session still has this revision." }, "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Node name or ID." }, "parameters": { "type": "object" }, "enabled": { "type": "boolean" }, "bypass": { "type": "boolean" }, "name": { "type": "string", "minLength": 1, "description": "New display name." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "toggle_setting", "description": "Flip one thing on a node: enabled, bypass, an on/off setting (e.g. muted) or a two-choice setting (e.g. selected on an Input Switch).", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Node name or ID." }, "target": { "type": "string", "minLength": 1, "description": "enabled, bypass or a setting name." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["node", "target"], "additionalProperties": false } },
        { "name": "play", "description": "Start audio for the session, preparing every device chosen on its nodes (like the Play button). Opening audio devices needs device administration, which assistant (MCP) clients do not receive: if this is refused, ask the user to press Play in AudioRouter. If the session cannot play, the error data has reasons (code, nodeIds, message, fix): tell the user which cards and what to do. control_session action=stop stops audio.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": [], "additionalProperties": false } },
        { "name": "toggle_play", "description": "Stop audio if it is playing, otherwise play it. Needs the same device permission as play; to only stop, use control_session action=stop.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": [], "additionalProperties": false } },
        { "name": "toggle_mic_mute", "description": "Mute the microphone if it is live, unmute it if it is muted (privacy mute).", "inputSchema": { "type": "object", "properties": { "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": [], "additionalProperties": false } },
        { "name": "get_levels", "description": "Read the live level of every playing node (peak/RMS dBFS, clipping, and how much a Gate, Compressor or Duck is reducing).", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." } }, "required": [], "additionalProperties": false } },
        { "name": "list_sounds", "description": "List the built-in sound library for Soundboard slots: id (lib:...), title, category, tags and duration. Put an id in a Soundboard slot with change_settings {slot1MediaId: \"lib:...\"}, or a category id in slot1Set for a random sound of that category.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "trigger_sound", "description": "Press one slot (1-9) of a Soundboard while audio plays, like its button or a Stream Deck key. action=release ends a hold-mode press; mode overrides the slot's own mode (once, loop, toggle, hold) for this press.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Soundboard node name or ID." }, "slot": { "type": "integer", "minimum": 1, "maximum": 9 }, "action": { "type": "string", "enum": ["press", "release"] }, "mode": { "type": "string", "enum": ["once", "loop", "toggle", "hold"] } }, "required": ["node", "slot"], "additionalProperties": false } },
        { "name": "stop_sounds", "description": "Fade out one Soundboard slot, or every slot when slot is omitted.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Soundboard node name or ID." }, "slot": { "type": "integer", "minimum": 1, "maximum": 9 } }, "required": ["node"], "additionalProperties": false } },
        { "name": "list_midi_devices", "description": "List the connected MIDI keyboards, and for each Instrument of a playing route which device it listens to (midiInput) and whether that device is connected.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "play_notes", "description": "Play notes on a running Instrument tool (a VST synth or sampler) while audio plays, like a keyboard. Each event is noteOn (note 0-127, 60 = middle C; optional velocity 1-127 and durationMs to release it later), noteOff, controlChange (controller, value), pitchBend (bend -1 to 1), aftertouch (value) or allNotesOff. afterMs delays an event, so one call can play a short phrase (up to 64 events, 30 s). Add the Instrument itself in the AudioRouter window (it needs a plugin chosen there).", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Instrument node name or ID." }, "events": { "type": "array", "minItems": 1, "maxItems": 64, "items": { "type": "object", "properties": { "type": { "type": "string", "enum": ["noteOn", "noteOff", "controlChange", "pitchBend", "aftertouch", "allNotesOff"] }, "channel": { "type": "integer", "minimum": 1, "maximum": 16 }, "note": { "type": "integer", "minimum": 0, "maximum": 127 }, "velocity": { "type": "integer", "minimum": 1, "maximum": 127 }, "durationMs": { "type": "integer", "minimum": 0, "maximum": 30000 }, "afterMs": { "type": "integer", "minimum": 0, "maximum": 30000 }, "controller": { "type": "integer", "minimum": 0, "maximum": 127 }, "value": { "type": "integer", "minimum": 0, "maximum": 127 }, "bend": { "type": "number", "minimum": -1, "maximum": 1 } }, "required": ["type"], "additionalProperties": false } } }, "required": ["node", "events"], "additionalProperties": false } },
        { "name": "get_soundboard_status", "description": "Read which Soundboard slots have a sound and which are playing, while audio plays.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Soundboard node name or ID." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "control_audio_file", "description": "Play, pause or stop one Audio file (or Test signal) source while the route plays, without stopping the rest; status reads its position.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Audio file or Test signal node name or ID." }, "action": { "type": "string", "enum": ["play", "pause", "stop", "status"] } }, "required": ["node", "action"], "additionalProperties": false } },
        { "name": "control_time_shift", "description": "Pause, resume, jump back or forward 10 s, or return to live on a Time Shift node while audio plays; status reads its buffer.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Time Shift node name or ID." }, "action": { "type": "string", "enum": ["pause", "resume", "back", "forward", "live", "status"] } }, "required": ["node", "action"], "additionalProperties": false } },
        { "name": "reset_meter", "description": "Clear the held peak and clipping count of a Meter node while audio plays.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Meter node name or ID." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "resume_plugin", "description": "Retry a plugin that AudioRouter silenced because it passed the microphone through unchanged (get_levels shows plugin.silencedUnchanged), usually because it is not licensed or signed in. Ask the user to sign in to the plugin's licence app first. Returns resumed=false and keeps it silent while the plugin still passes audio through; then the user must stop and play the route.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Plugin node name or ID." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "list_plugin_buses", "description": "Not available to assistants by default (needs the plugin-scan permission, which MCP clients are not given). List the exact audio input and output buses of a scanned plugin, including a declared auxiliary input that can become a sidechain port. Discovery only; it changes no route.", "inputSchema": { "type": "object", "properties": { "path": { "type": "string", "minLength": 1, "description": "Plugin binary path from list_plugins." }, "classId": { "type": "string", "minLength": 1, "description": "Optional VST3 class ID." } }, "required": ["path"], "additionalProperties": false } },
        { "name": "list_plugin_programs", "description": "Not available to assistants by default (needs the plugin-scan permission, which MCP clients are not given). List bounded program names and any VST3 unit hierarchy for a plugin in a playing route. VST3 programs are read-only; only VST2 programs can be selected.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Plugin node name or ID." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "remove_plugin_sidechain_port", "description": "Remove the sidechain port of a plugin node. Refused while a connection still uses it: disconnect_nodes first (toInput sidechain). Needs Operator access.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Plugin node name or ID." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "add_plugin_sidechain_port", "description": "Give a VST3 plugin node its declared auxiliary (sidechain) input, or a VST2 plugin node its input pins labelled as a key, as a port named sidechain. Ask the user to check the plugin's key input in the AudioRouter window first; assistants cannot inspect plugin buses. Creates no Mixer and no connection; connect a source to the port afterwards. Needs Operator access.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Plugin node name or ID." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "select_plugin_program", "description": "Select one VST2 program by its index from list_plugin_programs on a plugin in a playing route.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Plugin node name or ID." }, "program": { "type": "integer", "minimum": 0, "maximum": 255 } }, "required": ["node", "program"], "additionalProperties": false } },
        { "name": "apply_plugin_preset", "description": "Apply a VST2 .fxp or .fxb preset file that is in the plugin binary's own directory to a plugin in a playing route. A preset made for another plugin, or a damaged file, is refused and the plugin keeps its previous settings.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Plugin node name or ID." }, "presetPath": { "type": "string", "minLength": 1 } }, "required": ["node", "presetPath"], "additionalProperties": false } },
        { "name": "undo_last_change", "description": "Undo the most recent saved change to the session (a tool added, removed, connected or changed), like Undo in the window. Applied live and saved.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": [], "additionalProperties": false } },
        { "name": "list_saved_versions", "description": "List a session's saved versions: when each was saved, how many tools it has, and which client saved it (null when not known; never guess a person).", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Session; defaults to the open one." } }, "required": [], "additionalProperties": false } },
        { "name": "go_back_to_version", "description": "Return a session to a saved version from list_saved_versions. It saves a new version, so later ones are kept. If the route is playing, the sound changes at once; tell the user first.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Session; defaults to the open one." }, "revision": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["revision"], "additionalProperties": false } },
        { "name": "list_my_presets", "description": "List the named settings the user saved for each kind of tool. Apply one by passing its parameters to change_settings.", "inputSchema": { "type": "object", "properties": { "kind": { "type": "string", "minLength": 1, "description": "Only this kind of tool, for example compressor." } }, "required": [], "additionalProperties": false } },
        { "name": "save_my_preset", "description": "Save settings for a kind of tool under a name. Saving a name again replaces it. Devices and files are not part of a preset.", "inputSchema": { "type": "object", "properties": { "kind": { "type": "string", "minLength": 1 }, "name": { "type": "string", "minLength": 1, "maxLength": 64 }, "parameters": { "type": "object" }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["kind", "name", "parameters"], "additionalProperties": false } },
        { "name": "delete_my_preset", "description": "Delete a saved preset by its ID from list_my_presets.", "inputSchema": { "type": "object", "properties": { "id": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["id"], "additionalProperties": false } },
        { "name": "list_goals", "description": "List the starting routes for what the user wants to do (clean up a mic, game and voice for Discord, record a podcast, record one app, talk to a guest without echo, or empty). Read this before building such a route by hand.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "start_from_goal", "description": "Make a new stopped session from a goal in list_goals and open it. Needs the Operator role, because opening the new session is a session control. It chooses no devices, starts no audio and arms no recorder; the result says what the user must still choose. Do not pick a microphone without asking the user.", "inputSchema": { "type": "object", "properties": { "goal": { "type": "string", "minLength": 1, "description": "Goal ID from list_goals." }, "name": { "type": "string", "maxLength": 256, "description": "Session name; defaults to the goal's title." }, "application": { "type": "object", "description": "The app for the goal's application source, from list_applications. Leave it out if the user has not chosen one.", "properties": { "executable": { "type": "string", "minLength": 1 }, "executablePath": { "type": "string" } }, "required": ["executable"], "additionalProperties": false }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["goal"], "additionalProperties": false } },
        { "name": "duplicate_session", "description": "Copy a saved session under a new name; the copy is not opened.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Session to copy (from list_sessions)." }, "name": { "type": "string", "minLength": 1, "maxLength": 120, "description": "Optional name of the copy." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["sessionId"], "additionalProperties": false } },
        { "name": "delete_session", "description": "Permanently delete a saved session. Ask the user to confirm the exact session first.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Session to delete (from list_sessions)." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["sessionId"], "additionalProperties": false } },
        { "name": "list_presets", "description": "List the built-in processing presets with what each one does.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "get_status", "description": "Read whether the backend and audio are available and which sessions are running.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "check_setup", "description": "Check the saved sessions against this PC's audio devices and list problems with plain fixes: an output device or Surround input that Play would refuse (for example a 7.1 cable used as an output), feedback loops (also between two sessions), devices that are missing or got new IDs, and virtual cables not at 48 kHz. A 7.1 cable feeding a Surround input is correct and is not reported. Findings that name a reason Play would refuse (nothingConnected, noOutput, unfinishedPath, tooManyMixerInputs, deviceNotChosen, pluginNotChosen and others) carry nodeIds, limit and actual too. Read-only; settings inside other apps are not visible.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Only report findings for this session (default: every saved session)." } }, "required": [], "additionalProperties": false } },
        { "name": "get_obs_status", "description": "Read whether AudioRouter is connected to OBS Studio and which OBS audio sources it last saw. Read only: connecting to OBS and changing its sources are done by the user in the AudioRouter window.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "get_virtual_cable_status","description": "Read whether the AudioRouter virtual cable driver is installed, its version, its cables and the most cables it supports (maxCables). Installing it and changing the number of cables are done in the window.", "inputSchema": { "type": "object", "properties": {  }, "required": [], "additionalProperties": false } },
        { "name": "describe_capabilities", "description": "Read the full technical description of this AudioRouter backend: every API method with its input and output schema, limits and version. Large; for building a route use list_tool_kinds and get_recipes instead.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "get_startup", "description": "Read whether AudioRouter starts when the user signs in to Windows. Changes nothing.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "plan_startup", "description": "Preview a sign-in startup policy without applying OS registration; requires startup-write scope.", "inputSchema": { "type": "object", "properties": { "enabled": { "type": "boolean" } }, "required": ["enabled"], "additionalProperties": false } },
        { "name": "apply_startup", "description": "Apply a validated sign-in startup policy when native registration is available; requires startup-write scope.", "inputSchema": { "type": "object", "properties": { "planId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["planId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "list_devices", "description": "List this PC's audio devices (microphones, speakers, headsets, virtual cables) with the exact ID to put in a node's endpointId setting. Long lists come in pages: pass the returned cursor to read the next one.", "inputSchema": { "type": "object", "properties": { "cursor": { "type": ["string", "null"], "minLength": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false } },
        { "name": "list_plugins", "description": "List VST plugins from the user's last scan. Use the plugin's role and exact VST3 class ID (classes include their role); add an effect as plugin and a synth as instrument. An unknown or missing role does not verify either choice: ask the user to rescan. Without directory, lists every remembered folder; with it, only that folder. Never scans or loads plugin code.", "inputSchema": { "type": "object", "properties": { "directory": { "type": "string", "minLength": 1, "description": "Optional: one scanned folder." } }, "required": [], "additionalProperties": false } },
        { "name": "retry_plugins", "description": "Explicitly refresh a bounded plugin inventory after a prior scan failure; requires plugin-scan scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "directory": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["directory", "idempotencyKey"], "additionalProperties": false } },
        { "name": "list_virtual_devices", "description": "List AudioRouter's virtual buses (its own virtual audio devices) and the state each one is set to. Read-only: it opens no device, and creating or removing buses is done in the window. Optional cursor and limit return pages.", "inputSchema": { "type": "object", "properties": { "cursor": { "type": ["string", "null"], "minLength": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false } },
        { "name": "list_virtual_routes", "description": "List which virtual bus carries audio from which session to which other session, with the list's revision. Read-only: it opens no device, and changing these routes needs device administration, which assistants are not given.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "replace_virtual_routes", "description": "Replace explicit cross-session virtual-bus routes as one revisioned, idempotent operation; requires device-administration scope and does not activate endpoints.", "inputSchema": { "type": "object", "properties": { "baseRevision": { "type": "integer", "minimum": 0 }, "routes": { "type": "array", "maxItems": 64, "items": { "type": "object", "properties": { "busId": { "type": "string", "minLength": 1, "maxLength": 128 }, "producerSessionId": { "type": "string", "minLength": 1, "maxLength": 128 }, "consumerSessionId": { "type": "string", "minLength": 1, "maxLength": 128 } }, "required": ["busId", "producerSessionId", "consumerSessionId"], "additionalProperties": false } }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["baseRevision", "routes", "idempotencyKey"], "additionalProperties": false } },
        { "name": "prepare_native_outputs", "description": "Prepare one-to-eight exact stopped physical render branches for a session generation; requires device-administration scope and never changes Windows defaults.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }, "generation": { "type": "integer", "minimum": 1 }, "renderEndpointIds": { "type": "array", "minItems": 1, "maxItems": 8, "items": { "type": "string", "minLength": 1, "maxLength": audiorouter_control::MAX_CONTROL_STRING_BYTES } } }, "required": ["sessionId", "generation", "renderEndpointIds"], "additionalProperties": false } },
        { "name": "prepare_native_multi_inputs", "description": "Prepare two-to-eight exact stopped capture clients (physical microphones and/or application-loopback captures) for a validated mixer/fan-out graph; requires device-administration scope and never selects a fallback microphone or process.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }, "generation": { "type": "integer", "minimum": 1 }, "sources": { "type": "array", "minItems": 2, "maxItems": 8, "items": { "type": "object", "oneOf": [
            { "properties": { "kind": { "const": "physical" }, "endpointId": { "type": "string", "minLength": 1, "maxLength": audiorouter_control::MAX_CONTROL_STRING_BYTES } }, "required": ["kind", "endpointId"], "additionalProperties": false },
            { "properties": { "kind": { "const": "application" }, "processId": { "type": "integer", "minimum": 1 }, "executable": { "type": "string", "minLength": 1, "maxLength": audiorouter_control::MAX_CONTROL_STRING_BYTES }, "executablePath": { "type": ["string", "null"] }, "creationTime100ns": { "type": "string", "minLength": 1, "maxLength": 20 }, "mode": { "enum": ["include", "exclude"] } }, "required": ["kind", "processId", "executable", "creationTime100ns", "mode"], "additionalProperties": false }
        ] } } }, "required": ["sessionId", "generation", "sources"], "additionalProperties": false } },
        { "name": "pump_native_multi_inputs", "description": "Drain bounded capture, graph, and prepared physical/virtual/recording/tool branch work for an exact running multi-input generation; requires session-control scope.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }, "generation": { "type": "integer", "minimum": 1 }, "maxPackets": { "type": "integer", "minimum": 1, "maximum": 64 } }, "required": ["sessionId", "generation"], "additionalProperties": false } },
        { "name": "bind_native_multi_input_branches", "description": "Bind exact ordered physical, virtual, recorder, and tool branch node IDs before starting a prepared multi-input worker; requires device-administration scope.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }, "generation": { "type": "integer", "minimum": 1 }, "branchNodeIds": { "type": "array", "minItems": 1, "maxItems": 8, "items": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES } } }, "required": ["sessionId", "generation", "branchNodeIds"], "additionalProperties": false } },
        { "name": "prepare_native_bridge", "description": "Prepare one exact stopped project-driver render-source/capture-sink lease pair for an enabled bus; requires device-administration scope and a qualifying managed driver.", "inputSchema": { "type": "object", "properties": { "busId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }, "generation": { "type": "integer", "minimum": 1 }, "devicePath": { "type": "string", "minLength": 1, "maxLength": audiorouter_control::MAX_CONTROL_STRING_BYTES }, "renderMappingPath": { "type": "string", "minLength": 1, "maxLength": audiorouter_control::MAX_CONTROL_STRING_BYTES }, "captureMappingPath": { "type": "string", "minLength": 1, "maxLength": audiorouter_control::MAX_CONTROL_STRING_BYTES }, "leaseMs": { "type": "integer", "minimum": 1, "maximum": audiorouter_protocol::MAX_AUDIO_BRIDGE_LEASE_MS } }, "required": ["busId", "generation", "devicePath", "renderMappingPath", "captureMappingPath"], "additionalProperties": false } },
        { "name": "detach_native_bridge", "description": "Detach one stopped project-driver lease pair for an exact virtual bus; requires device-administration scope.", "inputSchema": { "type": "object", "properties": { "busId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES } }, "required": ["busId"], "additionalProperties": false } },
        { "name": "heartbeat_native_bridges", "description": "Refresh all prepared project-driver bridge leases on the control thread; requires device-administration scope.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "pump_native_render_source", "description": "Drain bounded already-available audio from a running virtual render-source worker; requires session-control scope and an exact session generation.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }, "generation": { "type": "integer", "minimum": 1 }, "maxQuanta": { "type": "integer", "minimum": 1, "maximum": 64 } }, "required": ["sessionId", "generation"], "additionalProperties": false } },
        { "name": "plan_virtual_device", "description": "Validate a managed virtual bus lifecycle operation without applying it.", "inputSchema": { "type": "object", "properties": { "operation": { "type": "object" } }, "required": ["operation"], "additionalProperties": false } },
        { "name": "apply_virtual_device", "description": "Apply a validated managed virtual bus lifecycle plan.", "inputSchema": { "type": "object", "properties": { "planId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["planId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "provision_virtual_device", "description": "Provision one explicitly selected managed virtual device; requires device-administration scope and an idempotency key. The managed driver must be installed and qualified.", "inputSchema": { "type": "object", "properties": { "busId": { "type": "string", "minLength": 1, "maxLength": 128 }, "instanceId": { "type": "string", "minLength": 1, "maxLength": 256 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["busId", "instanceId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "remove_virtual_device", "description": "Remove one explicitly owned managed virtual device; requires device-administration scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "busId": { "type": "string", "minLength": 1, "maxLength": 128 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["busId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "plan_virtual_device_change", "description": "Validate a managed virtual bus lifecycle operation without applying it; compatibility name for the focused virtual-device planner.", "inputSchema": { "type": "object", "properties": { "operation": { "type": "object" } }, "required": ["operation"], "additionalProperties": false } },
        { "name": "apply_virtual_device_change", "description": "Apply a validated managed virtual bus lifecycle plan; compatibility name for the focused virtual-device applier.", "inputSchema": { "type": "object", "properties": { "planId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["planId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "list_applications", "description": "List the apps on this PC that can be captured as an audio source (for example Discord, a game or a browser), and which ones are playing sound now. Use an entry's executable in an Application source or in start_from_goal.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "list_processors", "description": "List the built-in audio effects (gate, compressor, EQ, limiter and so on) with what each does and whether it is available. Changes nothing.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "get_session", "description": "Read a whole session as stored: every node with all its settings and every connection, by ID. get_session_summary is easier to read; use this when exact IDs or settings matter.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." } }, "required": [], "additionalProperties": false } },
        { "name": "export_session", "description": "Read a session as a portable document (to back it up or copy it to another PC). Changes nothing. Set raw=true to recover the original stored text of an unavailable session listed in get_status.quarantinedSessions. Raw text is data for repair; never execute or import it without validation.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "raw": { "type": "boolean" } }, "required": [], "additionalProperties": false } },
        { "name": "plan_session_import", "description": "Check a session document (from export_session) before importing it: reports problems and returns a planId. Saves nothing; commit_session_import saves it. An imported session is stopped and never records or installs anything by itself.", "inputSchema": { "type": "object", "properties": { "session": { "type": "object" } }, "required": ["session"], "additionalProperties": false } },
        { "name": "commit_session_import", "description": "Save a session that plan_session_import checked, by its planId. The session arrives stopped.", "inputSchema": { "type": "object", "properties": { "planId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["planId"], "additionalProperties": false } },
        { "name": "inspect_routes", "description": "Trace where a node's audio comes from: every source and tool upstream of it, through Mixers and switches. Use it to explain why something is heard (or silent) at an output.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Node name or ID to trace, usually an output." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "get_operation", "description": "Read the outcome of an earlier request by the operationId it returned (for example a long Play or import): finished, failed or still running.", "inputSchema": { "type": "object", "properties": { "operationId": { "type": "string", "minLength": 1 } }, "required": ["operationId"], "additionalProperties": false } },
        { "name": "cancel_operation", "description": "Ask AudioRouter to cancel an operation that is still running, by its operationId. A finished operation is never undone.", "inputSchema": { "type": "object", "properties": { "operationId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["operationId"], "additionalProperties": false } },
        { "name": "list_recordings", "description": "List the user's saved recordings (title, file, length, session) without reading any audio. Long lists come in pages: pass the returned cursor to read the next one.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": ["string", "null"] }, "cursor": { "type": ["string", "null"], "minLength": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false } },
        { "name": "list_live_recorders", "description": "List the Recorder nodes that are recording or armed right now, and how far each has got. Saved files are in list_recordings.", "inputSchema": { "type": "object", "additionalProperties": false } },
        { "name": "create_recorder", "description": "Create an unarmed file recorder under the approved recording root; omitted dither defaults to TPDF for integer output and is disabled for WAV Float32.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "nodeId": { "type": ["string", "null"], "minLength": 1 }, "recorderId": { "type": "string", "minLength": 1 }, "format": { "enum": ["wavPcm16", "wavPcm24", "wavFloat32", "flac16", "flac24"] }, "sequence": { "type": "integer", "minimum": 0 }, "channels": { "type": "integer", "enum": [1, 2] }, "sampleRate": { "type": "integer", "enum": [44100, 48000] }, "dither": { "type": "boolean", "description": "Optional; defaults to TPDF for integer WAV/FLAC and false for WAV Float32." }, "queueCapacity": { "type": "integer", "minimum": 1, "maximum": 2048 }, "maximumChunksPerPass": { "type": "integer", "minimum": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "recorderId", "format", "sequence", "channels", "sampleRate", "queueCapacity", "maximumChunksPerPass", "idempotencyKey"], "additionalProperties": false } },
        { "name": "arm_recorder", "description": "Arm a session recorder at the control boundary; requires recording scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "start_recorder", "description": "Start a recorder at an explicit frame boundary; requires recording scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "frame": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "frame", "idempotencyKey"], "additionalProperties": false } },
        { "name": "pause_recorder", "description": "Pause a recorder at an explicit frame boundary; requires recording scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "frame": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "frame", "idempotencyKey"], "additionalProperties": false } },
        { "name": "resume_recorder", "description": "Resume a recorder at an explicit frame boundary; requires recording scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "frame": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "frame", "idempotencyKey"], "additionalProperties": false } },
        { "name": "split_recorder", "description": "Split a recorder at an explicit frame boundary; requires recording scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "frame": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "frame", "idempotencyKey"], "additionalProperties": false } },
        { "name": "start_recording", "description": "Start recording now on a Recorder node of the session (the simplest way to record). Uses the node settings for format and automatic file splitting; works while audio plays. Returns the file path. Needs the recording permission, which the user turns on for this assistant in AudioRouter (AI assistants, Allow recording); without it the call is refused: ask the user to record in the window or to allow it. Start only when the user asked for a recording.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Recorder node name or ID." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "stop_recording", "description": "Stop recording on a Recorder node and save the file. Safe to call when it is not recording. Needs the recording permission the user can give this assistant in AudioRouter; without it, ask the user to stop recording in the window.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "node": { "type": "string", "minLength": 1, "description": "Recorder node name or ID." }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["node"], "additionalProperties": false } },
        { "name": "stop_recorder", "description": "Stop a recorder at an explicit frame boundary; requires recording scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "frame": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "frame", "idempotencyKey"], "additionalProperties": false } },
        { "name": "control_recorder", "description": "Control one recorder through the authorized lifecycle API; arm omits frame and other actions require it, all require an idempotency key.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1 }, "action": { "enum": ["arm", "start", "pause", "resume", "split", "stop"] }, "frame": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["sessionId", "action", "idempotencyKey"], "additionalProperties": false } },
        { "name": "get_recording", "description": "Read one saved recording's details (title, artist, file, length, format) by its ID from list_recordings, without reading any audio.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 } }, "required": ["recordingId"], "additionalProperties": false } },
        { "name": "get_recording_recovery", "description": "List validated recorder recovery checkpoints, or read one by its legacy recordingId or the recoveryRef returned by the list. Requires recording scope.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 }, "recoveryRef": { "type": "string", "minLength": 1 }, "cursor": { "type": "string", "minLength": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false } },
        { "name": "preview_recording", "description": "Inspect recording file metadata without decoding audio; requires recording scope.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 } }, "required": ["recordingId"], "additionalProperties": false } },
        { "name": "reveal_recording", "description": "Reveal a recording in the operating system file browser; requires recording scope.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 } }, "required": ["recordingId"], "additionalProperties": false } },
        { "name": "set_recording_metadata", "description": "Set a saved recording's title, artist or comment (null clears one). The audio and the file stay as they are. Needs the recording permission the user can give this assistant in AudioRouter.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 }, "title": { "type": ["string", "null"], "maxLength": 256 }, "artist": { "type": ["string", "null"], "maxLength": 256 }, "comment": { "type": ["string", "null"], "maxLength": 256 }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["recordingId"], "additionalProperties": false } },
        { "name": "rename_recording", "description": "Rename a saved recording's file. newPath must stay in the same folder as the recording. Needs the recording permission the user can give this assistant in AudioRouter.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 }, "newPath": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["recordingId", "newPath"], "additionalProperties": false } },
        { "name": "set_privacy_mute", "description": "Mute (muted=true) or unmute (muted=false) every microphone path at once, like the privacy mute in the tray. Muting takes effect immediately and stays until cleared. Needs Operator access; toggle_mic_mute flips it instead.", "inputSchema": { "type": "object", "properties": { "muted": { "type": "boolean" }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["muted"], "additionalProperties": false } },
        { "name": "clear_recovery_safe_mode", "description": "Clear the latched crash-recovery safe mode after stability is confirmed; requires session-control scope and an idempotency key.", "inputSchema": { "type": "object", "properties": { "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["idempotencyKey"], "additionalProperties": false } },
        { "name": "remove_recording_entry", "description": "Remove recording library metadata without deleting the file; requires an idempotency key.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["recordingId", "idempotencyKey"], "additionalProperties": false } },
        { "name": "recycle_recording", "description": "Preview or explicitly recycle a recording through the OS Recycle Bin; confirmed recycling requires an idempotency key.", "inputSchema": { "type": "object", "properties": { "recordingId": { "type": "string", "minLength": 1 }, "confirm": { "type": "boolean" }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["recordingId"], "additionalProperties": false } },
        { "name": "plan_graph_change", "description": "Validate and preview a complete graph candidate without committing it.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string" }, "baseRevision": { "type": "integer", "minimum": 0 }, "candidate": { "type": "object" } }, "required": ["sessionId", "baseRevision", "candidate"], "additionalProperties": false } },
        { "name": "apply_graph_change", "description": "Commit a previously planned graph change with stale-plan and idempotency checks.", "inputSchema": { "type": "object", "properties": { "planId": { "type": "string" }, "baseRevision": { "type": "integer", "minimum": 0 }, "idempotencyKey": { "type": "string" } }, "required": ["planId", "baseRevision", "idempotencyKey"], "additionalProperties": false } },
        { "name": "control_session", "description": "Stop (action=stop) or start (action=start) the audio of a session. Needs Operator access. action=start only starts a route whose devices are already prepared; to start like the Play button, use play.", "inputSchema": { "type": "object", "properties": { "sessionId": { "type": "string", "minLength": 1, "description": "Optional; defaults to the session open in AudioRouter." }, "action": { "type": "string", "enum": ["start", "stop"] }, "idempotencyKey": { "type": "string", "minLength": 1, "description": "Optional; a unique key is generated when omitted." } }, "required": ["action"], "additionalProperties": false } },
        { "name": "os_transition", "description": "Apply an authenticated lock, sign-out, sleep, or resume transition policy; native and portable routes remain stopped until explicit revalidation.", "inputSchema": { "type": "object", "properties": { "transition": { "enum": ["lock", "signOut", "sleep", "resume"] }, "idempotencyKey": { "type": "string", "minLength": 1 } }, "required": ["transition", "idempotencyKey"], "additionalProperties": false } },
        { "name": "call_api", "description": "Call one validated permitted AudioRouter API method.", "inputSchema": { "type": "object", "properties": { "method": { "type": "string" }, "params": { "type": ["object", "null"] } }, "required": ["method"], "additionalProperties": false } }
    ]);
    for tool in tools.as_array_mut().expect("MCP tool catalog is an array") {
        let name = tool["name"]
            .as_str()
            .expect("MCP tool names are strings")
            .to_owned();
        tool["annotations"] = mcp_tool_annotations(&name);
        tool["title"] = json!(mcp_tool_title(&name));
        if matches!(name.as_str(), "connect_nodes" | "disconnect_nodes") {
            tool["inputSchema"]["properties"]["fromOutput"] = json!({
                "type": "string", "minLength": 1,
                "description": "Optional source output port name; Output Switch uses a and b."
            });
            tool["inputSchema"]["properties"]["toInput"] = json!({
                "type": "string", "minLength": 1,
                "description": "Optional destination input port name."
            });
            let ports = if name == "connect_nodes" {
                " Select named ports with fromOutput and toInput; omit them for the first output and first free input."
            } else {
                " Limit removal with fromOutput and toInput; omit both to remove all connections between those nodes."
            };
            tool["description"] =
                json!(format!("{}{ports}", tool["description"].as_str().unwrap()));
        }
    }
    tools
}

fn mcp_resources() -> Value {
    json!([
        { "uri": "audiorouter://capabilities", "name": "AudioRouter capabilities", "description": "Current backend capabilities, method schemas, and limits.", "mimeType": "application/json" },
        { "uri": "audiorouter://nodes", "name": "Node schemas", "description": "Current bounded node types and parameter schemas.", "mimeType": "application/json" },
        { "uri": "audiorouter://sessions", "name": "Session snapshots", "description": "Current bounded session snapshots without audio payloads.", "mimeType": "application/json" },
        { "uri": "audiorouter://diagnostics", "name": "Redacted diagnostics", "description": "Current redacted backend diagnostic snapshot.", "mimeType": "application/json" },
        { "uri": "audiorouter://workflow/headless", "name": "Headless workflow", "description": "Safe plan, apply, confirmation, and recovery guidance.", "mimeType": "text/plain" }
    ])
}

fn mcp_tool_call(
    plane: &mut ControlPlane,
    client_id: &str,
    grant: &audiorouter_control::ClientGrant,
    pipe_name: Option<&str>,
    message: &Value,
) -> Value {
    let id = message.get("id").cloned();
    let name = message["params"]["name"].as_str().unwrap_or_default();
    let arguments = message["params"]["arguments"].clone();
    // Assistant-first tools: one intention each; a missing idempotency key is
    // generated so a forgotten technical argument never fails the request.
    if let Some((method, mutating)) = mcp_simple_tool(name) {
        let mut params = if arguments.is_object() {
            arguments.clone()
        } else {
            json!({})
        };
        if mutating
            && params
                .get("idempotencyKey")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            params["idempotencyKey"] = json!(mcp_generated_key(name));
        }
        // The recording tasks name their Recorder as `node`, like every other
        // node-targeted tool; the backend takes `nodeId` (an ID or a name).
        if matches!(name, "start_recording" | "stop_recording") {
            params = mcp_node_params(params);
        }
        return mcp_dispatch_tool(plane, client_id, grant, pipe_name, id, method, Some(params));
    }
    // Default tools never fail for a forgotten technical argument: a missing
    // idempotency key is generated, as for the tools above.
    let keyed = |mut arguments: Value| {
        if !arguments.is_object() {
            arguments = json!({});
        }
        arguments["idempotencyKey"] = json!(mcp_key_or_generated(&arguments, name));
        arguments
    };
    let (method, params) = match name {
        "describe_capabilities" => ("system.describe", None),
        "get_startup" => ("startup.get", None),
        "plan_startup" => ("startup.plan", Some(arguments)),
        "apply_startup" => ("startup.apply", Some(arguments)),
        "list_devices" => ("devices.list", Some(arguments)),
        // Without a folder, every remembered scan.
        "list_plugins" if arguments["directory"].as_str().is_none_or(str::is_empty) => {
            ("plugins.inventory", Some(json!({})))
        }
        "list_plugins" => ("plugins.list", Some(arguments)),
        "retry_plugins" => ("plugins.retry", Some(arguments)),
        "list_virtual_devices" => ("virtualDevices.list", Some(arguments)),
        "list_virtual_routes" => ("virtualRoutes.list", None),
        "replace_virtual_routes" => ("virtualRoutes.replace", Some(arguments)),
        "prepare_native_outputs" => ("nativeOutputs.prepare", Some(arguments)),
        "prepare_native_multi_inputs" => ("nativeMultiInputs.prepare", Some(arguments)),
        "pump_native_multi_inputs" => ("nativeMultiInputs.pump", Some(arguments)),
        "bind_native_multi_input_branches" => ("nativeMultiInputs.bindBranches", Some(arguments)),
        "prepare_native_bridge" => ("nativeBridges.prepare", Some(arguments)),
        "detach_native_bridge" => ("nativeBridges.detach", Some(arguments)),
        "heartbeat_native_bridges" => ("nativeBridges.heartbeat", None),
        "pump_native_render_source" => ("nativeRenderSources.pump", Some(arguments)),
        "plan_virtual_device" => ("virtualDevices.plan", Some(arguments)),
        "apply_virtual_device" => ("virtualDevices.apply", Some(arguments)),
        "provision_virtual_device" => ("virtualDevices.provision", Some(arguments)),
        "remove_virtual_device" => ("virtualDevices.remove", Some(arguments)),
        "plan_virtual_device_change" => ("virtualDevices.plan", Some(arguments)),
        "apply_virtual_device_change" => ("virtualDevices.apply", Some(arguments)),
        "list_applications" => ("apps.list", None),
        "list_processors" => ("processors.list", None),
        "list_sounds" => ("soundLibrary.list", None),
        "list_presets" => ("presets.list", None),
        "get_status" => ("status.get", None),
        "get_virtual_cable_status" => ("virtualCable.status", None),
        "get_obs_status" => ("obs.status", None),
        "check_setup" => ("system.checkSetup", Some(arguments)),
        "trigger_sound" => ("soundboard.trigger", Some(mcp_node_params(arguments))),
        "stop_sounds" => ("soundboard.stop", Some(mcp_node_params(arguments))),
        "list_midi_devices" => ("midi.devices", None),
        "play_notes" => ("midi.sendEvents", Some(mcp_node_params(arguments))),
        "get_soundboard_status" => ("soundboard.status", Some(mcp_node_params(arguments))),
        "control_audio_file" => ("audioSources.transport", Some(mcp_node_params(arguments))),
        "control_time_shift" => ("timeShift.transport", Some(mcp_node_params(arguments))),
        "reset_meter" => ("meters.reset", Some(mcp_node_params(arguments))),
        "resume_plugin" => ("plugins.resume", Some(mcp_node_params(arguments))),
        "list_plugin_programs" => ("plugins.programs", Some(mcp_node_params(arguments))),
        "list_plugin_buses" => ("plugins.buses", Some(arguments)),
        "remove_plugin_sidechain_port" => (
            "plugins.removeSidechainPort",
            Some(mcp_node_params(arguments)),
        ),
        "add_plugin_sidechain_port" => {
            ("plugins.addSidechainPort", Some(mcp_node_params(arguments)))
        }
        "select_plugin_program" => ("plugins.selectProgram", Some(mcp_node_params(arguments))),
        "apply_plugin_preset" => ("plugins.applyPreset", Some(mcp_node_params(arguments))),
        "prepare_plugin_update" => ("plugins.prepareUpdate", Some(mcp_node_params(arguments))),
        "duplicate_session" => {
            let source = arguments["sessionId"].as_str().unwrap_or_default();
            // The copy's ID follows from the key, so a retry with the same
            // key repeats the same request instead of colliding with it.
            let key = mcp_key_or_generated(&arguments, name);
            let mut params = json!({
                "sourceSessionId": source,
                "sessionId": mcp_session_id_for_key(client_id, &key),
                "idempotencyKey": key,
            });
            if let Some(copy_name) = arguments["name"].as_str() {
                params["name"] = json!(copy_name);
            }
            ("sessions.duplicate", Some(params))
        }
        "delete_session" => (
            "sessions.delete",
            Some(json!({
                "sessionId": arguments["sessionId"],
                "idempotencyKey": mcp_key_or_generated(&arguments, name),
            })),
        ),
        "undo_last_change" => {
            return mcp_undo_last_change(plane, client_id, grant, pipe_name, id, &arguments, None);
        }
        "get_session" => ("sessions.get", Some(arguments)),
        "export_session" => ("sessions.export", Some(arguments)),
        "plan_session_import" => ("sessions.importPlan", Some(arguments)),
        "commit_session_import" => ("sessions.importCommit", Some(keyed(arguments))),
        "inspect_routes" => {
            let mut params = json!({ "destinationNode": arguments["node"] });
            if let Some(session_id) = arguments.get("sessionId").filter(|value| !value.is_null()) {
                params["sessionId"] = session_id.clone();
            }
            ("routes.inspect", Some(params))
        }
        "get_operation" => ("operations.get", Some(arguments)),
        "cancel_operation" => ("operations.cancel", Some(keyed(arguments))),
        "list_recordings" => ("recordings.list", Some(arguments)),
        "list_live_recorders" => ("recorders.list", Some(arguments)),
        "create_recorder" => ("recorders.create", Some(arguments)),
        "arm_recorder" => ("recorders.arm", Some(arguments)),
        "start_recorder" => ("recorders.start", Some(arguments)),
        "pause_recorder" => ("recorders.pause", Some(arguments)),
        "resume_recorder" => ("recorders.resume", Some(arguments)),
        "split_recorder" => ("recorders.split", Some(arguments)),
        "stop_recorder" => ("recorders.stop", Some(arguments)),
        "control_recorder" => {
            let action = arguments["action"].as_str().unwrap_or_default();
            if !matches!(
                action,
                "arm" | "start" | "pause" | "resume" | "split" | "stop"
            ) {
                return mcp_tool_error(
                    id,
                    "control_recorder action must be arm, start, pause, resume, split, or stop",
                );
            }
            let mut params = json!({
                "sessionId": arguments["sessionId"],
                "idempotencyKey": arguments["idempotencyKey"]
            });
            if let Some(frame) = arguments.get("frame") {
                params["frame"] = frame.clone();
            }
            let method = format!("recorders.{action}");
            return mcp_dispatch_tool(
                plane,
                client_id,
                grant,
                pipe_name,
                id,
                &method,
                Some(params),
            );
        }
        "get_recording" => ("recordings.get", Some(arguments)),
        "get_recording_recovery" => ("recordings.recovery", Some(arguments)),
        "preview_recording" => ("recordings.preview", Some(arguments)),
        "reveal_recording" => ("recordings.reveal", Some(arguments)),
        "set_recording_metadata" => ("recordings.setMetadata", Some(keyed(arguments))),
        "rename_recording" => ("recordings.rename", Some(keyed(arguments))),
        "set_privacy_mute" => ("safety.setPrivacyMute", Some(keyed(arguments))),
        "clear_recovery_safe_mode" => ("recovery.clearSafeMode", Some(arguments)),
        "remove_recording_entry" => ("recordings.removeEntry", Some(arguments)),
        "recycle_recording" => ("recordings.recycle", Some(arguments)),
        "plan_graph_change" => ("graph.plan", Some(arguments)),
        "apply_graph_change" => ("graph.commit", Some(arguments)),
        "control_session" => {
            let action = arguments["action"].as_str().unwrap_or_default();
            let method = match action {
                "start" => "sessions.start",
                "stop" => "sessions.stop",
                _ => return mcp_tool_error(id, "control_session action must be start or stop"),
            };
            // An omitted session is resolved by the backend (the open one).
            let mut params = json!({ "idempotencyKey": mcp_key_or_generated(&arguments, name) });
            if let Some(session_id) = arguments.get("sessionId").filter(|value| !value.is_null()) {
                params["sessionId"] = session_id.clone();
            }
            return mcp_dispatch_tool(plane, client_id, grant, pipe_name, id, method, Some(params));
        }
        "os_transition" => {
            let transition = arguments["transition"].as_str().unwrap_or_default();
            if !matches!(transition, "lock" | "signOut" | "sleep" | "resume") {
                return mcp_tool_error(
                    id,
                    "os_transition transition must be lock, signOut, sleep, or resume",
                );
            }
            let params = json!({
                "transition": transition,
                "idempotencyKey": arguments["idempotencyKey"]
            });
            return mcp_dispatch_tool(
                plane,
                client_id,
                grant,
                pipe_name,
                id,
                "system.osTransition",
                Some(params),
            );
        }
        "list_goals" => ("sessions.goals", Some(json!({}))),
        "list_saved_versions" => {
            let session_id = match arguments["sessionId"].as_str() {
                Some(session_id) => session_id.to_owned(),
                // A refused or failed read is reported as itself, not as
                // "no session is open".
                None => match mcp_api_value(
                    plane,
                    client_id,
                    grant,
                    pipe_name,
                    id.clone(),
                    "sessions.active.get",
                    Some(json!({})),
                ) {
                    Err(error) => return mcp_backend_unreachable(id, &error),
                    Ok(active) if active.get("error").is_some() => {
                        return mcp_tool_result(id, active)
                    }
                    Ok(active) => match active["result"]["sessionId"].as_str() {
                        Some(session_id) => session_id.to_owned(),
                        None => return mcp_tool_error(id, "no session is open; pass sessionId"),
                    },
                },
            };
            ("graph.versions", Some(json!({ "sessionId": session_id })))
        }
        "go_back_to_version" => {
            let Some(revision) = arguments["revision"].as_u64() else {
                return mcp_tool_error(id, "revision is required; see list_saved_versions");
            };
            return mcp_undo_last_change(
                plane,
                client_id,
                grant,
                pipe_name,
                id,
                &arguments,
                Some(revision),
            );
        }
        "list_my_presets" => (
            "toolPresets.list",
            Some(
                arguments["kind"]
                    .as_str()
                    .map_or_else(|| json!({}), |kind| json!({ "kind": kind })),
            ),
        ),
        "save_my_preset" => (
            "toolPresets.save",
            Some(json!({
                "kind": arguments["kind"],
                "name": arguments["name"],
                "parameters": arguments["parameters"],
                "idempotencyKey": mcp_key_or_generated(&arguments, "save_my_preset"),
            })),
        ),
        "delete_my_preset" => (
            "toolPresets.delete",
            Some(json!({
                "id": arguments["id"],
                "idempotencyKey": mcp_key_or_generated(&arguments, "delete_my_preset"),
            })),
        ),
        "start_from_goal" => {
            // A new session is opened as part of the workflow, which needs
            // SessionControl. Refusing before the creation leaves no session
            // the caller cannot open (the old code created one, then failed).
            if !grant.can_control_sessions() {
                return mcp_role_refusal(
                    id,
                    "Making a session from a goal also opens it, which needs the Operator role. Ask the user to do it in AudioRouter, or reconnect as an Operator.",
                );
            }
            let key = arguments["idempotencyKey"]
                .as_str()
                .filter(|key| !key.is_empty())
                .map_or_else(|| mcp_generated_key("start_from_goal"), str::to_owned);
            let mut params = json!({ "goal": arguments["goal"], "idempotencyKey": key });
            for name in ["name", "application"] {
                if arguments.get(name).is_some_and(|value| !value.is_null()) {
                    params[name] = arguments[name].clone();
                }
            }
            let created = mcp_dispatch_tool(
                plane,
                client_id,
                grant,
                pipe_name,
                id.clone(),
                "sessions.createFromGoal",
                Some(params),
            );
            if created["result"]["isError"] == true {
                return created;
            }
            let session_id =
                created["result"]["structuredContent"]["result"]["session"]["id"].clone();
            let opened = mcp_dispatch_tool(
                plane,
                client_id,
                grant,
                pipe_name,
                id,
                "sessions.active.set",
                Some(json!({ "sessionId": session_id, "idempotencyKey": mcp_open_key(&key) })),
            );
            if opened["result"]["isError"] == true {
                return opened;
            }
            return created;
        }
        "create_session" => {
            // The tool creates the session and opens it, so the complete
            // workflow needs SessionControl. Refusing before the creation
            // leaves no orphan session behind: the old code created one and
            // then reported permissionDenied.
            if !grant.can_control_sessions() {
                return mcp_role_refusal(
                    id,
                    "Creating a session also opens it, which needs the Operator role. Ask the user to create the session in AudioRouter, or reconnect as an Operator.",
                );
            }
            let name = arguments["name"]
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("New session");
            let key = arguments["idempotencyKey"]
                .as_str()
                .filter(|key| !key.is_empty())
                .map_or_else(|| mcp_generated_key("create_session"), str::to_owned);
            // Derived from the key: a retry with the same key sends the same
            // request, so the backend replays it instead of refusing it.
            let session_id = mcp_session_id_for_key(client_id, &key);
            let params = json!({ "session": { "id": session_id, "name": name, "schemaVersion": 1, "revision": 0, "nodes": [], "edges": [] }, "idempotencyKey": key });
            let created = mcp_dispatch_tool(
                plane,
                client_id,
                grant,
                pipe_name,
                id.clone(),
                "sessions.create",
                Some(params),
            );
            if created["result"]["isError"] == true {
                return created;
            }
            return mcp_dispatch_tool(
                plane,
                client_id,
                grant,
                pipe_name,
                id,
                "sessions.active.set",
                Some(json!({ "sessionId": session_id, "idempotencyKey": mcp_open_key(&key) })),
            );
        }
        "get_recipes" => {
            return json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": format!("{MCP_RECIPES}\n{NETWORK_PAIRING_RECIPE}\n{OUTPUT_SWITCH_RECIPE}\n16. Plugin update recovery: ask the user to stop the affected route and scan and update the plugin in the AudioRouter window. Assistants cannot scan plugins or prepare plugin updates; scanning in the window does not grant the assistant plugin-scan permission. Keep the existing wiring and old assets. Resetting saved plugin state is a deliberate recovery choice for the user. Do not start audio or silently bypass a failed microphone processor.\nEvery new start, play, toggle, record or mute is a new action: use a new idempotency key (the tools generate one when omitted). Reuse a key only to retry that same request; after AudioRouter restarted a recorded play or recording is refused with idempotencyConflict, so send a new request.") }], "isError": false } });
        }
        "call_api" => {
            let method = arguments["method"].as_str().unwrap_or_default();
            let params = arguments.get("params").cloned();
            if method.is_empty() {
                return mcp_tool_error(id, "call_api requires a method");
            }
            return mcp_dispatch_tool(plane, client_id, grant, pipe_name, id, method, params);
        }
        _ => return mcp_tool_error(id, "unknown tool"),
    };
    mcp_dispatch_tool(plane, client_id, grant, pipe_name, id, method, params)
}

fn mcp_resource_read(
    plane: &mut ControlPlane,
    client_id: &str,
    grant: &audiorouter_control::ClientGrant,
    pipe_name: Option<&str>,
    message: &Value,
) -> Value {
    let id = message.get("id").cloned();
    let uri = message["params"]["uri"].as_str().unwrap_or_default();
    let (mime_type, text) = match uri {
        "audiorouter://capabilities"
        | "audiorouter://diagnostics"
        | "audiorouter://nodes"
        | "audiorouter://sessions" => {
            let (method, params) = match uri {
                "audiorouter://capabilities" => ("system.describe", None),
                "audiorouter://diagnostics" => ("system.diagnostics", None),
                "audiorouter://nodes" => ("nodes.describe", None),
                "audiorouter://sessions" => ("sessions.list", Some(json!({ "limit": 500 }))),
                _ => unreachable!(),
            };
            let payload = match mcp_api_value(
                plane,
                client_id,
                grant,
                pipe_name,
                Some(json!(1)),
                method,
                params,
            ) {
                Ok(payload) => payload,
                Err(error) => {
                    return mcp_error(
                        id,
                        -32603,
                        &format!("AudioRouter did not answer ({error}); check that it is running."),
                    )
                }
            };
            ("application/json", serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()))
        }
        "audiorouter://workflow/headless" => (
            "text/plain",
            "Read capabilities and the current session revision; plan the smallest change; inspect warnings; apply with a unique idempotency key; confirm operation status and events; on conflict, reread and replan. Imports are stopped and never arm recording or install drivers automatically.".into(),
        ),
        // MCP: -32002 is "resource not found".
        _ => {
            return json!({ "jsonrpc": "2.0", "id": id, "error": {
                "code": -32002,
                "message": "Resource not found; resources/list shows the available URIs.",
                "data": { "uri": uri.chars().take(256).collect::<String>() }
            } })
        }
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": { "contents": [{ "uri": uri, "mimeType": mime_type, "text": text }] } })
}

fn mcp_dispatch_tool(
    plane: &mut ControlPlane,
    client_id: &str,
    grant: &audiorouter_control::ClientGrant,
    pipe_name: Option<&str>,
    id: Option<Value>,
    method: &str,
    params: Option<Value>,
) -> Value {
    let payload = match mcp_api_value(
        plane,
        client_id,
        grant,
        pipe_name,
        id.clone(),
        method,
        params,
    ) {
        Ok(payload) => payload,
        Err(error) => return mcp_backend_unreachable(id, &error),
    };
    mcp_tool_result(id, payload)
}

/// The backend could not be reached (the app is closed, or its pipe broke).
/// A tool error, not a protocol error: clients show `isError` results to the
/// model, which can then tell the user what to do.
fn mcp_backend_unreachable(id: Option<Value>, detail: &str) -> Value {
    mcp_tool_error(
        id,
        &format!(
            "AudioRouter did not answer ({detail}). Ask the user to check that AudioRouter is running, then try again."
        ),
    )
}

/// Wrap a backend reply without dropping structured error data. The model
/// sees `{"result": ...}` or `{"error": ...}`: the JSON-RPC envelope
/// (`jsonrpc`, the backend request `id`) is transport detail. The text block
/// repeats it as JSON, which MCP asks of servers that return structured
/// content, for clients that read only text.
fn mcp_tool_result(id: Option<Value>, payload: Value) -> Value {
    let is_error = payload.get("error").is_some();
    let structured = if is_error {
        json!({ "error": payload["error"] })
    } else {
        json!({ "result": payload["result"] })
    };
    json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": serde_json::to_string(&structured).unwrap_or_else(|_| "{}".into()) }], "isError": is_error, "structuredContent": structured } })
}

fn mcp_api_value(
    plane: &mut ControlPlane,
    client_id: &str,
    grant: &audiorouter_control::ClientGrant,
    pipe_name: Option<&str>,
    request_id: Option<Value>,
    method: &str,
    params: Option<Value>,
) -> Result<Value, String> {
    #[cfg(test)]
    tests::MCP_BACKEND_CALLS.with(|calls| calls.borrow_mut().push(method.to_owned()));
    let request = audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: request_id,
        method: method.into(),
        params,
    };
    if let Some(pipe_name) = pipe_name {
        let context = MCP_TOOL_CONTEXT.with(|current| current.borrow().clone());
        let frame = audiorouter_protocol::encode_frame(
            &audiorouter_protocol::diagnostics::CorrelatedRequest::new(
                &request,
                context.as_ref().map(|(request_id, _)| request_id.as_str()),
            ),
        )
        .map_err(|error| format!("cannot encode backend request: {error}"))?;
        let frame = if method == "sessions.list" && context.is_some_and(|(_, list)| list) {
            audiorouter_transport::mcp_list_sessions_frame(client_id, &frame)
        } else {
            audiorouter_transport::enrolled_client_frame(client_id, &frame)
        }
        .map_err(|_| "cannot authenticate backend client".to_owned())?;
        let response = audiorouter_transport::round_trip(pipe_name, &frame)
            .map_err(|error| format!("backend pipe request failed: {error}"))?;
        return audiorouter_protocol::decode_frame::<Value>(&response)
            .map_err(|error| format!("invalid backend response: {error}"));
    }
    let response = plane.dispatch_authorized_for_client(request, client_id, grant);
    serde_json::to_value(response)
        .map_err(|error| format!("response serialization failed: {error}"))
}

/// Assistant-first MCP tools and their backend methods (mutating or not).
fn mcp_simple_tool(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "get_session_summary" => ("sessions.summary", false),
        "list_sessions" => ("sessions.list", false),
        "open_session" => ("sessions.active.set", true),
        "list_tool_kinds" => ("nodes.catalog", false),
        "get_levels" => ("meters.levels", false),
        "add_tool" => ("nodes.add", true),
        "remove_tool" => ("nodes.remove", true),
        "rename_session" => ("sessions.rename", true),
        "connect_nodes" => ("connections.add", true),
        "disconnect_nodes" => ("connections.remove", true),
        "change_settings" => ("nodes.set", true),
        "toggle_setting" => ("nodes.toggle", true),
        "play" => ("sessions.play", true),
        "toggle_play" => ("sessions.togglePlay", true),
        "toggle_mic_mute" => ("safety.togglePrivacyMute", true),
        "start_recording" => ("recorders.startRecording", true),
        "stop_recording" => ("recorders.stopRecording", true),
        _ => return None,
    })
}

/// Arguments of a tool aimed at one node: the assistant names the node as
/// `node` (like the other plain-language tools); the backend method takes
/// `nodeId` and resolves a name or an ID itself.
fn mcp_node_params(arguments: Value) -> Value {
    let mut params = if arguments.is_object() {
        arguments
    } else {
        json!({})
    };
    if let Some(node) = params.as_object_mut().and_then(|map| map.remove("node")) {
        params["nodeId"] = node;
    }
    params
}

/// The caller's idempotency key, or a generated one.
fn mcp_key_or_generated(arguments: &Value, tool: &str) -> String {
    arguments["idempotencyKey"]
        .as_str()
        .filter(|key| !key.is_empty())
        .map_or_else(|| mcp_generated_key(tool), str::to_owned)
}

/// Undo as the window does: read the session's revision, ask the backend
/// for the inverse plan of its last change, then commit that plan.
fn mcp_undo_last_change(
    plane: &mut ControlPlane,
    client_id: &str,
    grant: &audiorouter_control::ClientGrant,
    pipe_name: Option<&str>,
    id: Option<Value>,
    arguments: &Value,
    restore: Option<u64>,
) -> Value {
    let mut step = |method: &str, params: Value| -> Result<Value, Value> {
        let payload = mcp_api_value(
            plane,
            client_id,
            grant,
            pipe_name,
            id.clone(),
            method,
            Some(params),
        )
        .map_err(|error| mcp_backend_unreachable(id.clone(), &error))?;
        if payload.get("error").is_some() {
            return Err(mcp_tool_result(id.clone(), payload));
        }
        Ok(payload)
    };
    let mut run = || -> Result<Value, Value> {
        let session_id = match arguments["sessionId"].as_str().filter(|id| !id.is_empty()) {
            Some(session_id) => session_id.to_owned(),
            None => step("sessions.active.get", json!({}))?["result"]["sessionId"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| mcp_tool_error(id.clone(), "no session is open; pass sessionId"))?,
        };
        let session = step("sessions.get", json!({ "sessionId": session_id }))?;
        let revision = session["result"]["revision"]
            .as_u64()
            .or_else(|| session["result"]["session"]["revision"].as_u64())
            .ok_or_else(|| mcp_tool_error(id.clone(), "the session revision is unavailable"))?;
        let plan = match restore {
            Some(target) => step(
                "graph.restorePlan",
                json!({ "sessionId": session_id, "baseRevision": revision, "revision": target }),
            )?,
            None => step(
                "graph.undoPlan",
                json!({ "sessionId": session_id, "baseRevision": revision }),
            )?,
        };
        let plan_id = plan["result"]["planId"]
            .as_str()
            .ok_or_else(|| mcp_tool_error(id.clone(), "the backend returned no undo plan"))?
            .to_owned();
        step(
            "graph.commit",
            json!({
                "planId": plan_id,
                "baseRevision": revision,
                "idempotencyKey": mcp_key_or_generated(arguments, "undo_last_change"),
            }),
        )
        .map_err(|response| {
            // A retry with the same key plans against the new revision, so
            // the backend sees a different request under a used key. Say what
            // that means instead of showing the raw conflict.
            let code = &response["result"]["structuredContent"]["error"]["data"]["code"];
            if code == "idempotencyConflict" {
                mcp_tool_error(
                    id.clone(),
                    "This key was already used, so the earlier change was probably applied. Check get_session_summary; to undo one more change, call again without an idempotencyKey (or with a new one).",
                )
            } else {
                response
            }
        })
    };
    match run() {
        Ok(committed) => mcp_tool_result(id.clone(), committed),
        Err(response) => response,
    }
}

/// The key of the "open it" step that follows a session creation, derived from
/// the creation's key. The schemas allow keys up to 128 bytes and the backend
/// refuses a longer one, so a long key's derived key is a digest of it: still
/// deterministic, so a retried tool call replays the same step.
fn mcp_open_key(key: &str) -> String {
    let plain = format!("{key}-open");
    if plain.len() <= 128 {
        return plain;
    }
    let hash = |offset: u64| {
        plain.bytes().fold(offset, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
        })
    };
    format!(
        "open-{:016x}{:016x}",
        hash(0xcbf2_9ce4_8422_2325),
        hash(0x8422_2325_cbf2_9ce4)
    )
}

/// A session ID determined by the client and its idempotency key (two
/// FNV-1a 64-bit hashes with different offsets). The backend scopes keys per
/// client, so the client is part of the input: two assistants that both use
/// `create-1` get two sessions. Not a secret: a collision would only make the
/// backend refuse a creation, never overwrite a session.
fn mcp_session_id_for_key(client_id: &str, key: &str) -> String {
    let hash = |offset: u64| {
        client_id
            .bytes()
            .chain(std::iter::once(0))
            .chain(key.bytes())
            .fold(offset, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01B3)
            })
    };
    format!(
        "session-{:016x}{:016x}",
        hash(0xcbf2_9ce4_8422_2325),
        hash(0x6c62_272e_07bb_0142)
    )
}

/// A unique idempotency key for an assistant call that did not supply one.
fn mcp_generated_key(tool: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!(
        "mcp-{tool}-{stamp}-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

const MCP_RECIPES: &str = "AudioRouter recipes (use the names shown by get_session_summary).\n1. Clean up a microphone: add_tool kind=gate after the microphone; add_tool kind=compressor after the gate; add_tool kind=limiter after the compressor. Ask the user to press Play in AudioRouter, then talk, read get_levels: the gate threshold sits between room noise and voice (change_settings thresholdDb), the compressor should reduce 3-6 dB on loud words.\n2. Lower game or music while the user talks: add_tool kind=duck between the game source and its output with parameters {keyNodeId: <microphone node ID>, amountDb: 10}. Raise amountDb for more ducking; thresholdDb sets how loud the voice must be.\n3. Record a podcast or stream: add_tool kind=recorder after the node to record (often a Mixer or the voice chain). change_settings parameters {autoRecord: true} to record on every Play, {splitMinutes: 30} for a new file every 30 minutes. start_recording node=<Recorder name> and stop_recording work when the user allowed recording for this assistant in AudioRouter (AI assistants, Allow recording); if they are refused, tell the user to use the Record controls in the AudioRouter window or to allow recording. list_recordings and get_recording read the saved files; set_recording_metadata and rename_recording tag and rename them.\n4. Use AudioRouter as a Discord or OBS microphone: connect the processed voice chain to an Output device whose device is a virtual cable input (e.g. CABLE Input; list_devices shows IDs; change_settings parameters {endpointId: ...}). In Discord choose the matching cable output as the microphone.\n5. Switch between two sources live (host and guest, or two scenes): add_tool kind=inputSwitch, connect_nodes each source to it (first to A, second to B), then toggle_setting target=selected to switch.\n6. Quick safety: toggle_mic_mute mutes all capture immediately. control_session action=stop stops audio. play / toggle_play start it when this client may open audio devices; if play is refused, ask the user to press Play in AudioRouter.\n7. Play sound effects into a stream or call: add_tool kind=soundboard, then connect_nodes from it to the Mixer that feeds the output (a Mixer accepts several sources), or straight to an output. list_sounds shows the built-in sounds; change_settings on the Soundboard with parameters {slot1MediaId: \"lib:...\", slot1Caption: \"Applause\", slot1Mode: \"once\"} fills slot 1 (slots 1-9; a category id in slot1Set picks a random sound of that category; slot1GainDb from -24 to 6). While audio plays, trigger_sound node=<Soundboard name> slot=1 plays it, stop_sounds stops, get_soundboard_status shows what plays. The same keys work from Stream Deck.\n8. Play is refused, the sound loops or a device seems wrong: run check_setup first. Each finding names the session, node and device and gives the fix; Windows device settings (channels, rate) are changed by the user in Windows Sound settings, not by you. A 7.1 device feeding a Surround input is correct; do not tell the user to make it stereo. A refused play or check_setup finding carries a reason: code, nodeIds (the cards at fault), limit and actual for a limit, message and fix. Read the message and fix aloud and act by code. nothingConnected: connect_nodes from a source to an output. noOutput or unfinishedPath: add_tool an output or recorder, or connect_nodes from the named card to one; or disconnect_nodes the dangling card. unfinishedPath means no path reaches an output at all, so nothing plays. skippedPath is only a note, never a refusal: the named card leads nowhere and was left out while the rest plays; play and check_setup report it, and you offer to connect it to an output or delete it. tooManyMixerInputs, tooManyInputs, tooManyOutputs, tooManyTools: say the limit and the count, then ask which cards to remove or combine in a second Mixer before changing anything. tooManyChannels, deviceNotChosen, pluginNotReady: the user chooses the device, plugin or switch in the AudioRouter window (never pick a microphone yourself). pluginNotChosen: the user chooses the plugin in the window. latencyTooLong or cannotLineUp: ask the user before removing the plugin, Pitch or FIR tool, or one of the two routes into the Mixer. unusableSource: replace that card with an Input device. feedbackLoop: disconnect the loop. unsupportedRoute: turn off cards until it plays and add them back one at a time. A code you do not know still has a message and a fix to read.\n9. Start from what the user wants: list_goals shows ready routes; start_from_goal goal=clean-mic makes a stopped session with those tools connected. Then ask which microphone and output to use and set them with change_settings parameters {endpointId: ...}; never choose a microphone yourself.\n10. Keep settings the user likes: save_my_preset kind=compressor name=\"Steady voice\" parameters={...}; apply later by passing a preset's parameters from list_my_presets to change_settings.\n11. See or return to an earlier setup: list_saved_versions, then go_back_to_version revision=N. Later versions are kept. Say which client saved a version only as reported; never guess a person.\n12. Play a VST synth or sampler: the user adds an Instrument tool in the AudioRouter window (Add tool, then pick the plugin; it needs a file chosen there) and connects it to an output or Mixer. Then list_midi_devices shows keyboards; change_settings on the Instrument with parameters {midiInput: \"keyboard\"} (the on-screen keyboard and play_notes only), \"all\" (every connected keyboard) or a device name from list_midi_devices. With the route playing, play_notes node=<Instrument name> events=[{type:noteOn,note:60,durationMs:500},{type:noteOn,note:64,afterMs:500,durationMs:500}] plays a phrase; events=[{type:allNotesOff}] stops stuck notes. The instrument is silent until a note arrives; if a device is not connected, list_midi_devices says so and no other device is used.\n13. Key a plugin effect from a second source (a plugin sidechain): add the effect first. Ask the user to check in the AudioRouter window whether the plugin has an auxiliary (key) input; list_plugins shows its file; assistants cannot inspect plugin buses. If it has none, say so and stop. Otherwise add_plugin_sidechain_port node=<plugin name> adds a port named sidechain (no Mixer, no connection), and connect_nodes from=<key source> to=<plugin name> toInput=sidechain connects the key. Only one source can feed the port; replace it by disconnect_nodes first. Adding or removing the plugin sidechain port needs Operator access; connecting its key source needs Editor or Operator access. The user presses Play.\nAlways describe what you changed to the user. Settings are validated: if a call fails, read its message (it names the problem and the allowed choices).";

const NETWORK_PAIRING_RECIPE: &str = "14. Send encrypted audio between computers: update AudioRouter on both peers together. On the sending PC add_tool kind=networkSend with parameters {host: <receiving PC IP>, port: 47777}; connect its input to the audio to send. On the receiving PC add_tool kind=networkReceive with parameters {sender: <sending PC IP>, port: 47777}; connect it to an output or Mixer. Ask the user to Generate a strong Pairing key in Properties and copy it to both peers with change_settings parameters {pairingKey: <same key>}. Never repeat the key in summaries or logs. With a key, audio is encrypted and authenticated and captured packets cannot play after receiver restart. Blank keys mean unencrypted, unpaired audio. Running-audio edits and Play require Operator/device authority; an Editor can prepare the stopped graph.";

fn mcp_tool_error(id: Option<Value>, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": { "isError": true, "content": [{ "type": "text", "text": message }] } })
}

/// A step the caller's role may not take, refused before the tool does any
/// work. It carries the backend's own `permissionDenied` code so clients and
/// the role guides treat it like any other permission refusal, instead of a
/// bare tool error after a half-completed workflow.
fn mcp_role_refusal(id: Option<Value>, message: &str) -> Value {
    // The shape `dispatch_authorized_for_client` uses for a role denial
    // (`-32001` plus `data.code = permissionDenied`), so REST, MCP clients and
    // the activity log read one refusal however it was reached.
    mcp_tool_result(
        id,
        json!({
            "error": {
                "code": -32001,
                "message": message,
                "data": {
                    "code": "permissionDenied",
                    "fieldPath": Value::Null,
                    "resourceIds": [],
                    "retryable": false,
                    "remediation": "request the required permission scope for the target operation"
                }
            }
        }),
    )
}

/// Adapter contract cases shared with the control crate and the HTTP API.
#[cfg(test)]
#[path = "../../control/src/contract_cases.rs"]
mod contract_cases;
#[cfg(test)]
mod contract_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// WP3 (configuration review F17): the MCP `play` tool and the desktop's
    /// `nativePaths.prepare` must answer alike for every named session of the
    /// engine's configuration matrix. Each device node gets an exact endpoint
    /// no machine has, so no sound card is opened; the system's endpoint list
    /// is only read.
    #[cfg(windows)]
    #[test]
    fn the_mcp_play_tool_answers_like_the_desktop_prepare_for_every_matrix_session() {
        use audiorouter_domain::{NodeKind, PermissionScope};
        let text = include_str!("../../../ui/src/configurationMatrix.fixture.json");
        let fixture: Value = serde_json::from_str(text).unwrap();
        let grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
            PermissionScope::DeviceAdministration,
        ]);
        let plain = |text: &str| text.replace(['\\', '"'], "");
        let mut compared = 0;
        for case in fixture["cases"].as_array().unwrap() {
            let mut session: audiorouter_domain::Session =
                serde_json::from_value(case["session"].clone()).unwrap();
            for node in &mut session.nodes {
                if matches!(
                    node.kind,
                    NodeKind::PhysicalInput | NodeKind::PhysicalOutput
                ) && !node.parameters.contains_key("endpointId")
                {
                    node.parameters.insert(
                        "endpointId".into(),
                        json!(format!("no-such-endpoint-{}", node.id.as_str())),
                    );
                }
            }
            let id = session.id.clone();
            let mut desktop_plane = ControlPlane::default();
            desktop_plane.insert_session(session.clone()).unwrap();
            let desktop = desktop_plane.dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "nativePaths.prepare".into(),
                params: Some(json!({ "sessionId": id })),
            });
            // Release whatever the first answer prepared (a socket, say) first.
            drop(desktop_plane);
            let mut mcp_plane = ControlPlane::default();
            mcp_plane.insert_session(session).unwrap();
            let mcp = mcp_tool_call(
                &mut mcp_plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": "play", "arguments": {} } }),
            );
            let name = case["name"].as_str().unwrap();
            let mcp_text = plain(&mcp.to_string());
            match desktop.error {
                Some(error) => {
                    assert_eq!(mcp["result"]["isError"], true, "{name}: {mcp}");
                    assert!(
                        mcp_text.contains(&plain(&error.message)),
                        "{name}: desktop says {:?}, MCP says {mcp}",
                        error.message
                    );
                }
                None => assert_eq!(mcp["result"]["isError"], false, "{name}: {mcp}"),
            }
            compared += 1;
        }
        // Every case of the matrix fixture (38 after the closed gaps and F42 left it).
        assert_eq!(compared, fixture["cases"].as_array().unwrap().len());
        assert!(compared >= 38);
    }

    /// An unfinished path beside a route that plays comes back in the answer of
    /// the MCP `play` tool as a note (skippedPath), never as a refusal.
    #[cfg(windows)]
    #[test]
    fn the_mcp_play_tool_reports_a_path_left_out_as_a_note() {
        use audiorouter_domain::PermissionScope;
        let port = |name: &str, direction: &str| json!({ "name": name, "direction": direction, "channels": 2 });
        let node = |id: &str, kind: &str, ports: Vec<Value>, parameters: Value| {
            json!({ "id": id, "kind": kind, "typeVersion": 1, "name": id, "enabled": true,
                "bypass": false, "parameters": parameters, "ports": ports })
        };
        let edge = |id: &str, from: &str, to: &str| {
            json!({ "id": id, "sourceNode": from, "sourcePort": "out", "destinationNode": to,
                "destinationPort": "in", "matrix": [1.0, 0.0, 0.0, 1.0], "enabled": true })
        };
        let tone = json!({ "frequencyHz": 750.0, "levelDb": -12.0, "durationMs": 600000.0 });
        let session: audiorouter_domain::Session = serde_json::from_value(json!({
            "id": "left-out", "name": "left-out", "schemaVersion": 1, "revision": 0,
            "nodes": [
                node("tone", "testSignal", vec![port("out", "output")], tone.clone()),
                node("rec", "recorder", vec![port("in", "input"), port("out", "output")], json!({ "format": "wavFloat32" })),
                node("tone2", "testSignal", vec![port("out", "output")], tone),
                node("dangling", "gain", vec![port("in", "input"), port("out", "output")], json!({ "gainDb": 0.0 })),
            ],
            "edges": [edge("e0", "tone", "rec"), edge("e1", "tone2", "dangling")],
        }))
        .unwrap();
        let grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
            PermissionScope::DeviceAdministration,
        ]);
        let mut plane = ControlPlane::default();
        plane.insert_session(session).unwrap();
        let answer = mcp_tool_call(
            &mut plane,
            "assistant",
            &grant,
            None,
            &json!({ "id": 1, "params": { "name": "play", "arguments": {} } }),
        );
        let text = answer.to_string();
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        assert!(text.contains("skippedPath"), "{answer}");
        assert!(text.contains("dangling"), "{answer}");
    }

    /// A non-UTF-8 line and an oversized line are each one bad message; the
    /// lines after them still arrive (invalid UTF-8 used to end the MCP
    /// session, and an oversized line was buffered whole first).
    #[test]
    fn mcp_stdio_lines_are_bounded_and_survive_invalid_utf8() {
        let mut input = Vec::new();
        input.extend_from_slice(b"{\"a\":1}\r\n");
        input.extend_from_slice(b"\xff\xfe\n");
        input.extend_from_slice(&[b'x'; 40]);
        input.push(b'\n');
        input.extend_from_slice(b"{\"b\":2}");
        let mut reader = std::io::BufReader::with_capacity(8, input.as_slice());
        let mut lines = Vec::new();
        while let Some(line) = read_mcp_line(&mut reader, 16).unwrap() {
            lines.push(line);
        }
        assert_eq!(
            lines,
            vec![
                McpLine::Text("{\"a\":1}".into()),
                McpLine::InvalidUtf8,
                McpLine::TooLong,
                McpLine::Text("{\"b\":2}".into()),
            ]
        );
    }

    thread_local! {
        /// Backend methods `mcp_api_value` was asked to call on this thread.
        pub(super) static MCP_BACKEND_CALLS: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Public API methods an assistant cannot reach through a default MCP
    /// tool or resource, each with the reason. Everything else in
    /// `API_METHODS` must be reached; see
    /// `every_api_method_is_reached_by_a_default_mcp_tool_or_excluded`.
    const MCP_EXCLUDED_METHODS: &[(&str, &str)] = &[
        // Aliases of methods a default tool already calls.
        ("applications.list", ALIAS),
        ("session.start", ALIAS),
        ("session.stop", ALIAS),
        ("nodes.compare", "a press and hold for the person listening; an assistant can neither hold it nor hear the result, and uses toggle_setting on bypass instead"),
        ("nodes.types", "superseded for assistants by list_tool_kinds (nodes.catalog) and the audiorouter://nodes resource"),
        // Window-only consent, folders and integrations (refused to MCP and
        // HTTP grants; see http_access and devices.setAccess).
        ("devices.setAccess", WINDOW_ONLY),
        // The window opens and closes these around its own elevated driver
        // helper; an assistant cannot run the helper, and a begin it never
        // ends would hold the cable route paused (decision 6).
        ("virtualCable.beginMaintenance", WINDOW_ONLY),
        ("virtualCable.endMaintenance", WINDOW_ONLY),
        ("recordings.setRoot", WINDOW_ONLY),
        ("obs.connect", WINDOW_ONLY),
        ("obs.disconnect", WINDOW_ONLY),
        ("obs.preview", WINDOW_ONLY),
        ("obs.apply", WINDOW_ONLY),
        ("obs.restore", WINDOW_ONLY),
        ("obs.refresh", "asks OBS to re-read its sources for the window's preview; get_obs_status reads the latest result"),
        ("plugins.openEditor", "opens a plugin's own window on the desktop; only the person at the PC can use it"),
        ("plugins.closeEditor", "closes the plugin window opened in the desktop app"),
        // Client identity and grants: an assistant must never change its own
        // authority (AUTO-10).
        ("clients.list", AUTHORITY),
        ("clients.authorize", AUTHORITY),
        ("clients.revoke", AUTHORITY),
        ("system.quit", "quitting AudioRouter is the owner's decision from the tray or window"),
        // Bulk media and files: no audio content goes through an assistant
        // (AUTO-08), and file paths are chosen in the window.
        ("audioMedia.beginUpload", MEDIA),
        ("audioMedia.uploadChunk", MEDIA),
        ("audioMedia.finishUpload", MEDIA),
        ("audioMedia.importTemporaryRecording", MEDIA),
        ("audioMedia.delete", MEDIA),
        ("soundLibrary.read", "returns a sound's audio as base64 for the picker preview; an assistant uses list_sounds ids"),
        ("sessions.exportFile", FILES),
        ("sessions.approveExport", FILES),
        ("sessions.importFile", FILES),
        ("events.subscribe", "a replayed event stream for UI clients; assistants read get_session_summary and get_levels"),
        ("system.handshake", "protocol negotiation done by the MCP server itself, not a user action"),
        // Diagnostics settings and folders read by the window.
        ("diagnostics.getVerbose", DIAGNOSTICS),
        ("diagnostics.setVerbose", DIAGNOSTICS),
        ("devices.getAccess", "the play tool's refusal already explains missing device consent"),
        ("recordings.getRoot", "start_recording reports a missing recording folder; choosing one is window-only"),
        ("processors.response", "EQ curve drawing for the Properties panel; settings go through change_settings"),
        ("graph.history", "undo_last_change covers what an assistant needs; history browsing is expert (call_api)"),
        // Scopes no MCP role holds (Observer, Editor and Operator are Read,
        // GraphWrite and SessionControl). The tools stay in the advanced list
        // for a client enrolled by other means; assistants are told to ask
        // the user to use the window. Recording control is no longer here:
        // the window can allow it per client (owner decision A1, 2026-11-27).
        ("plugins.buses", "loads the plugin in a worker to read its buses, which needs the plugin-scan permission no MCP role holds"),
        ("plugins.programs", "asks a running plugin worker for its programs; needs the plugin-scan permission no MCP role holds"),
        ("plugins.prepareUpdate", "needs the plugin-scan permission no MCP role holds; the user updates a plugin in the window"),
        // Plugins: scanning loads code from folders the user chooses and needs
        // the plugin-scan scope; plugin internals are opaque state.
        ("plugins.scan", PLUGINS),
        ("plugins.inspect", PLUGINS),
        ("plugins.retry", PLUGINS),
        ("plugins.parameters", PLUGINS),
        ("plugins.saveState", PLUGINS),
        // Low-level steps the task tools wrap; listed with --advanced-tools.
        ("graph.plan", EXPERT),
        ("recorders.create", EXPERT),
        ("recorders.arm", EXPERT),
        ("recorders.start", EXPERT),
        ("recorders.pause", EXPERT),
        ("recorders.resume", EXPERT),
        ("recorders.split", EXPERT),
        ("recorders.stop", EXPERT),
        ("recordings.preview", EXPERT),
        ("recordings.recovery", EXPERT),
        ("recordings.reveal", EXPERT),
        ("recordings.recycle", EXPERT),
        ("recordings.removeEntry", EXPERT),
        ("recovery.clearSafeMode", EXPERT),
        ("startup.plan", EXPERT),
        ("startup.apply", EXPERT),
        ("system.osTransition", EXPERT),
        // Native device steps behind play; they need device administration,
        // which MCP grants never receive.
        ("nativePaths.prepare", NATIVE),
        ("nativeApplications.prepare", NATIVE),
        ("nativeEndpoints.prepare", NATIVE),
        ("nativeEndpoints.pump", NATIVE),
        ("nativeEndpoints.rebind", NATIVE),
        ("nativeEndpoints.detach", NATIVE),
        ("nativeDuplex.pump", NATIVE),
        ("nativeDuplex.detach", NATIVE),
        ("nativeOutputs.prepare", NATIVE),
        ("nativeMultiInputs.prepare", NATIVE),
        ("nativeMultiInputs.pump", NATIVE),
        ("nativeMultiInputs.bindBranches", NATIVE),
        ("nativeBridges.prepare", NATIVE),
        ("nativeBridges.detach", NATIVE),
        ("nativeBridges.heartbeat", NATIVE),
        ("nativeRenderSources.pump", NATIVE),
        // Virtual device lifecycle: driver administration, done in the window.
        // The two read-only lists are default tools (A3, 2026-11-27).
        ("virtualDevices.plan", VIRTUAL),
        ("virtualDevices.apply", VIRTUAL),
        ("virtualDevices.provision", VIRTUAL),
        ("virtualDevices.remove", VIRTUAL),
        ("virtualRoutes.replace", VIRTUAL),
    ];
    const ALIAS: &str = "older alias of a method a default tool already calls";
    const WINDOW_ONLY: &str =
        "desktop-window only by design (user consent or an outside app); refused to MCP and HTTP";
    const AUTHORITY: &str = "manages client identities and grants; an assistant must not change its own authority (AUTO-10)";
    const MEDIA: &str =
        "moves audio file content; no audio goes through an assistant (AUTO-08), files are chosen in the window";
    const FILES: &str = "reads or writes a .audiorouter file at a path chosen in the window";
    const DIAGNOSTICS: &str = "support logging switch used from the window's Diagnostics tab";
    const PLUGINS: &str =
        "plugin scanning and opaque plugin state need the plugin-scan scope and folders the user chooses";
    const EXPERT: &str =
        "low-level step behind a task tool; listed only with --advanced-tools (expert or scripted use)";
    const NATIVE: &str =
        "native device step behind play; needs device administration, never granted to MCP clients";
    const VIRTUAL: &str =
        "virtual device and cross-session bus administration; expert tools with --advanced-tools";

    /// Arguments for one call of a tool: its required fields with valid
    /// placeholders, then one variant per value of each enum field.
    fn mcp_probe_arguments(schema: &Value) -> Vec<Value> {
        let placeholder = |property: &Value| match property["type"].as_str() {
            Some("integer" | "number") => property.get("minimum").cloned().unwrap_or(json!(1)),
            Some("boolean") => json!(false),
            Some("object") => json!({}),
            Some("array") => json!([]),
            _ => property["enum"]
                .get(0)
                .cloned()
                .unwrap_or_else(|| json!("probe")),
        };
        let properties = schema["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mut base = json!({});
        for name in schema["required"].as_array().into_iter().flatten() {
            let name = name.as_str().unwrap();
            base[name] = placeholder(&properties[name]);
        }
        // Every property at once, so an optional field the backend does not
        // accept is caught too.
        let mut full = base.clone();
        for (name, property) in &properties {
            full[name.as_str()] = placeholder(property);
        }
        let mut variants = vec![base.clone(), full];
        for (name, property) in &properties {
            for value in property["enum"].as_array().into_iter().flatten() {
                let mut variant = base.clone();
                variant[name.as_str()] = value.clone();
                variants.push(variant);
            }
        }
        variants
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires the repository bus fixture and rebuilt VST2 worker"]
    fn default_mcp_adds_and_removes_verified_vst2_key_by_name() {
        let path =
            std::path::PathBuf::from(std::env::var("AUDIOROUTER_TEST_VST2_BUS_FIXTURE").unwrap());
        let root = path.parent().unwrap().to_path_buf();
        let mut plane = ControlPlane::default();
        let scan = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "plugins.scan".into(),
            params: Some(json!({"directory": root})),
        });
        assert!(scan.error.is_none(), "{:?}", scan.error);
        let inventory = scan.result.unwrap();
        assert_eq!(inventory["entries"][0]["identity"]["role"], "effect");
        let list = mcp_tool_call(
            &mut plane,
            "key-fixture",
            &audiorouter_control::ClientGrant::read_only(),
            None,
            &json!({"id": 1, "params": {"name": "list_plugins", "arguments": {"directory": root}}}),
        );
        assert_eq!(list["result"]["structuredContent"]["result"], inventory);
        let fingerprint = inventory["entries"][0]["identity"]["sha256"]
            .as_str()
            .unwrap();
        let session: audiorouter_domain::Session = serde_json::from_value(json!({
            "id": "key-fixture", "name": "Key fixture", "schemaVersion": 1, "revision": 0,
            "nodes": [{
                "id": "effect", "name": "Labelled Key", "kind": "plugin", "enabled": true, "bypass": false,
                "parameters": {"path": path, "format": "vst2", "fingerprint": fingerprint},
                "ports": [
                    {"name": "in", "direction": "input", "channels": 2},
                    {"name": "out", "direction": "output", "channels": 2}
                ]
            }], "edges": []
        })).unwrap();
        plane.insert_session(session).unwrap();
        use audiorouter_control::{ClientGrant, ClientRole};
        let operator = ClientGrant::for_role(ClientRole::Operator);
        let editor = ClientGrant::for_role(ClientRole::Editor);
        let observer = ClientGrant::for_role(ClientRole::Observer);
        for (name, grant, denied) in [
            ("add_plugin_sidechain_port", &observer, true),
            ("add_plugin_sidechain_port", &editor, true),
            ("add_plugin_sidechain_port", &operator, false),
            ("remove_plugin_sidechain_port", &editor, true),
            ("remove_plugin_sidechain_port", &operator, false),
        ] {
            let reply = mcp_tool_call(
                &mut plane,
                "key-fixture",
                grant,
                None,
                &json!({
                    "id": 1, "params": {"name": name, "arguments": {
                        "sessionId": "key-fixture", "node": "Labelled Key"
                    }}
                }),
            );
            assert_eq!(reply["result"]["isError"], denied, "{reply}");
        }
    }

    /// `readOnlyHint` is a hand-kept list in `mcp_tool_annotations`; this
    /// runs every tool (advanced too) against an in-memory backend and
    /// checks it against `API_METHODS` side effects. Plain reads were not
    /// marked read-only (clients asked the user to confirm them) and two
    /// audio pumps were marked read-only.
    #[test]
    fn mcp_read_only_hints_match_the_side_effects_of_the_methods_called() {
        use audiorouter_domain::{PermissionScope, SideEffectClass};
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        // No device administration, recording or startup scope: probes
        // reach the backend but cannot touch this PC.
        let grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
        ]);
        let reads = |method: &str| {
            audiorouter_domain::API_METHODS
                .iter()
                .find(|spec| spec.name == method)
                .is_none_or(|spec| {
                    matches!(
                        spec.side_effect,
                        SideEffectClass::ReadOnly | SideEffectClass::PlanOnly
                    )
                })
        };
        let mut wrong = Vec::new();
        for tool in mcp_tools().as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let read_only = tool["annotations"]["readOnlyHint"] == true;
            let mut called = std::collections::BTreeSet::new();
            // Methods of probes that succeeded. A chained tool (undo reads,
            // plans, then commits; a toggle reads, then sets) stops after its
            // read when the probe arguments fail, so only a successful call
            // shows everything the tool does.
            let mut succeeded = Vec::new();
            for arguments in mcp_probe_arguments(&tool["inputSchema"]) {
                MCP_BACKEND_CALLS.with(|calls| calls.borrow_mut().clear());
                let response = mcp_tool_call(
                    &mut plane,
                    "assistant",
                    &grant,
                    None,
                    &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
                );
                let calls = MCP_BACKEND_CALLS.with(|calls| calls.borrow().clone());
                if response.get("error").is_none() && response["result"]["isError"] != true {
                    succeeded.push(calls.clone());
                }
                called.extend(calls);
            }
            let writes = called
                .iter()
                .filter(|method| !reads(method))
                .collect::<Vec<_>>();
            if read_only && !writes.is_empty() {
                wrong.push(format!("{name} is marked read-only but calls {writes:?}"));
            }
            if let Some(calls) = succeeded
                .iter()
                .find(|calls| !calls.is_empty() && calls.iter().all(|method| reads(method)))
            {
                if !read_only {
                    wrong.push(format!(
                        "{name} succeeded with only reads ({calls:?}) but is not marked read-only"
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Owner rule 2026-10-31: the REST API and MCP must not drift from the
    /// backend. This runs every default MCP tool (every enum variant) and
    /// reads every resource against an in-memory backend, records the
    /// backend methods they call, and requires each `API_METHODS` entry to
    /// be reached or listed in `MCP_EXCLUDED_METHODS` with a reason. A new
    /// API method fails here until it gets a default tool or an exclusion.
    #[test]
    fn every_api_method_is_reached_by_a_default_mcp_tool_or_excluded() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        use audiorouter_domain::PermissionScope;
        let grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
        ]);
        let call = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            mcp_tool_call(
                plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        };
        MCP_BACKEND_CALLS.with(|calls| calls.borrow_mut().clear());
        // A change to undo, so undo_last_change goes through to its commit.
        let added = call(&mut plane, "add_tool", json!({ "kind": "gain" }));
        assert_eq!(added["result"]["isError"], false, "{added}");
        let undone = call(&mut plane, "undo_last_change", json!({}));
        assert_eq!(undone["result"]["isError"], false, "{undone}");
        for tool in mcp_listed_tools(false).as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            for arguments in mcp_probe_arguments(&tool["inputSchema"]) {
                // A tool that sends a parameter the backend allowlist does
                // not know is reached but never works (the Soundboard's
                // "unlisted request parameter" defect).
                let response = call(&mut plane, name, arguments.clone());
                assert!(
                    !response.to_string().contains("unknown parameter"),
                    "{name} {arguments}: the backend refuses a parameter it sends: {response}"
                );
            }
        }
        for resource in mcp_resources().as_array().unwrap() {
            mcp_resource_read(
                &mut plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "uri": resource["uri"] } }),
            );
        }
        let reached = MCP_BACKEND_CALLS.with(|calls| {
            calls
                .borrow()
                .iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
        });
        let methods = audiorouter_domain::API_METHODS
            .iter()
            .map(|spec| spec.name)
            .collect::<std::collections::BTreeSet<_>>();
        let missing = methods
            .iter()
            .filter(|method| !reached.contains(**method))
            .filter(|method| !MCP_EXCLUDED_METHODS.iter().any(|(name, _)| name == *method))
            .collect::<Vec<_>>();
        assert!(
            missing.is_empty(),
            "API methods with no default MCP tool and no recorded exclusion: {missing:?}. \
             Add a plain-language MCP tool (DEFAULT_MCP_TOOLS) or list the method in \
             MCP_EXCLUDED_METHODS with the reason an assistant must not or cannot use it."
        );
        for (method, reason) in MCP_EXCLUDED_METHODS {
            assert!(methods.contains(method), "{method} is not an API method");
            assert!(
                !reached.contains(*method),
                "{method} is reached by a default tool; remove its exclusion"
            );
            assert!(reason.len() > 10, "{method} needs a reason");
        }
        for method in &reached {
            assert!(
                methods.contains(method.as_str()),
                "an MCP tool calls {method}, which is not a public API method"
            );
        }
    }

    /// The Soundboard tools through the real MCP entry point, by node name
    /// and without a session ID, on a route that is actually running (it
    /// ends in Network Send, so no audio device is needed). Before these
    /// tools a default MCP client could not press a Soundboard at all.
    #[cfg(windows)]
    #[test]
    fn soundboard_tools_play_and_stop_a_running_board_by_name() {
        let port = std::net::UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let session: audiorouter_domain::Session = serde_json::from_value(json!({
            "id": "board-session", "name": "Board", "schemaVersion": 1, "revision": 0,
            "nodes": [
                { "id": "board", "kind": "soundboard", "typeVersion": 1, "name": "Party Board",
                  "enabled": true, "bypass": false, "parameters": { "slot1Set": "horns-alerts" },
                  "ports": [{ "name": "out", "direction": "output", "channels": 2 }] },
                { "id": "net", "kind": "networkSend", "typeVersion": 1, "name": "Network send",
                  "enabled": true, "bypass": false, "parameters": { "host": "127.0.0.1", "port": port },
                  "ports": [{ "name": "in", "direction": "input", "channels": 2 }] }
            ],
            "edges": [{ "id": "board-net", "sourceNode": "board", "sourcePort": "out",
                "destinationNode": "net", "destinationPort": "in",
                "matrix": [1.0, 0.0, 0.0, 1.0], "enabled": true }]
        }))
        .unwrap();
        let mut plane = ControlPlane::default();
        plane.insert_session(session).unwrap();
        // Play needs device administration, which MCP never has: start the
        // route as the window does, then hand over to the assistant.
        for (method, params) in [
            (
                "sessions.active.set",
                json!({ "sessionId": "board-session", "idempotencyKey": "open" }),
            ),
            (
                "nativePaths.prepare",
                json!({ "sessionId": "board-session" }),
            ),
            (
                "session.start",
                json!({ "sessionId": "board-session", "idempotencyKey": "start" }),
            ),
        ] {
            let response = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            });
            assert!(response.error.is_none(), "{method}: {:?}", response.error);
        }
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let tool = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            let response = mcp_tool_call(
                plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            );
            assert_eq!(response["result"]["isError"], false, "{name}: {response}");
            response["result"]["structuredContent"]["result"].clone()
        };
        let sounds = tool(&mut plane, "list_sounds", json!({}));
        assert!(sounds.to_string().contains("lib:"), "{sounds}");
        let pressed = tool(
            &mut plane,
            "trigger_sound",
            json!({ "node": "Party Board", "slot": 1 }),
        );
        assert_eq!(pressed["accepted"], true, "{pressed}");
        assert_eq!(pressed["nodeId"], "board");
        let until = std::time::Instant::now() + std::time::Duration::from_millis(300);
        let mut playing = false;
        while std::time::Instant::now() < until && !playing {
            plane.service_running_native_audio(std::time::Instant::now());
            std::thread::sleep(std::time::Duration::from_millis(1));
            let status = tool(
                &mut plane,
                "get_soundboard_status",
                json!({ "node": "party board" }),
            );
            playing = status["slots"][0]["playing"] == true;
        }
        assert!(playing, "the pressed slot plays");
        let stopped = tool(&mut plane, "stop_sounds", json!({ "node": "Party Board" }));
        assert_eq!(stopped["nodeId"], "board", "{stopped}");
    }

    /// The MIDI tools through `mcp_tool_call` (AUTO-18): listing keyboards is a
    /// read, playing notes needs running-audio control (Operator), and a
    /// refusal reaches the assistant with a reason it can act on.
    #[test]
    fn midi_tools_work_through_mcp_with_the_right_roles() {
        use audiorouter_domain::{Node, NodeKind, Port, PortDirection, Session};
        let mut plane = ControlPlane::default();
        plane
            .insert_session(Session {
                id: audiorouter_domain::EntityId::new("band"),
                name: "band".into(),
                schema_version: 1,
                revision: 0,
                nodes: vec![Node {
                    id: audiorouter_domain::EntityId::new("piano"),
                    name: "Grand Piano".into(),
                    kind: NodeKind::Instrument,
                    type_version: 1,
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: 2,
                    }],
                }],
                edges: vec![],
            })
            .unwrap();
        let call = |plane: &mut ControlPlane, role, name: &str, arguments: Value| {
            let grant = audiorouter_control::ClientGrant::for_role(role);
            mcp_tool_call(
                plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        };
        use audiorouter_control::ClientRole::{Observer, Operator};
        let devices = call(&mut plane, Observer, "list_midi_devices", json!({}));
        assert_eq!(devices["result"]["isError"], false, "{devices}");
        let listed = &devices["result"]["structuredContent"]["result"];
        assert!(listed["devices"].is_array(), "{listed}");
        assert_eq!(
            mcp_tool_annotations("list_midi_devices")["readOnlyHint"],
            true
        );
        let phrase = json!({ "node": "grand piano", "events": [
            { "type": "noteOn", "note": 60, "durationMs": 400 },
            { "type": "noteOn", "note": 64, "afterMs": 400 }
        ] });
        // An Observer may not play.
        let denied = call(&mut plane, Observer, "play_notes", phrase.clone());
        assert_eq!(denied["result"]["isError"], true, "{denied}");
        // An Operator is refused only because nothing is playing yet, and the
        // message says what to do (the node was resolved by its name).
        let waiting = call(&mut plane, Operator, "play_notes", phrase);
        assert_eq!(waiting["result"]["isError"], true, "{waiting}");
        assert!(waiting.to_string().contains("start the route"), "{waiting}");
        assert_eq!(mcp_tool_annotations("play_notes")["idempotentHint"], false);
    }

    /// `check_setup` is a read an Observer may run (UI-27); its session
    /// filter reaches the backend and an unknown session is refused there.
    #[test]
    fn check_setup_works_through_mcp_for_an_observer() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let session_id = session.id.as_str().to_owned();
        plane.insert_session(session).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Observer);
        let call = |plane: &mut ControlPlane, arguments: Value| {
            mcp_tool_call(
                plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": "check_setup", "arguments": arguments } }),
            )
        };
        for arguments in [json!({}), json!({ "sessionId": session_id })] {
            let response = call(&mut plane, arguments);
            assert_eq!(response["result"]["isError"], false, "{response}");
            let result = &response["result"]["structuredContent"]["result"];
            assert!(result["findings"].is_array(), "{result}");
            assert!(result["notChecked"].is_array(), "{result}");
        }
        let response = call(&mut plane, json!({ "sessionId": "no-such-session" }));
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert_eq!(mcp_tool_annotations("check_setup")["readOnlyHint"], true);
    }

    /// A session that cannot play is explained to an assistant with the same
    /// reasons the window shows: before Play through `check_setup`, and in the
    /// error of `play` itself (configuration review, WP5).
    #[test]
    fn an_assistant_reads_why_a_session_cannot_play() {
        use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection};
        let node = |id: &str, kind: NodeKind, direction: PortDirection| Node {
            id: EntityId::new(id),
            kind,
            type_version: 1,
            name: id.into(),
            enabled: true,
            bypass: false,
            parameters: Default::default(),
            ports: vec![Port {
                name: if direction == PortDirection::Input {
                    "in"
                } else {
                    "out"
                }
                .into(),
                direction,
                channels: 2,
            }],
        };
        let mut tool = node("effect", NodeKind::Gain, PortDirection::Input);
        tool.ports.push(Port {
            name: "out".into(),
            direction: PortDirection::Output,
            channels: 2,
        });
        let mut plane = ControlPlane::default();
        plane
            .insert_session(audiorouter_domain::Session {
                id: EntityId::new("nowhere"),
                name: "nowhere".into(),
                schema_version: 1,
                revision: 0,
                nodes: vec![
                    node("tone", NodeKind::TestSignal, PortDirection::Output),
                    tool,
                ],
                edges: vec![Edge {
                    id: EntityId::new("e1"),
                    source_node: EntityId::new("tone"),
                    source_port: "out".into(),
                    destination_node: EntityId::new("effect"),
                    destination_port: "in".into(),
                    matrix: vec![1.0, 0.0, 0.0, 1.0],
                    enabled: true,
                }],
            })
            .unwrap();
        let call = |plane: &mut ControlPlane,
                    grant: &audiorouter_control::ClientGrant,
                    name: &str| {
            mcp_tool_call(
                plane,
                "assistant",
                grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": { "sessionId": "nowhere" } } }),
            )
        };
        let observer =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Observer);
        let checked = call(&mut plane, &observer, "check_setup");
        assert_eq!(checked["result"]["isError"], false, "{checked}");
        let finding = checked["result"]["structuredContent"]["result"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|finding| finding["code"] == "noOutput")
            .expect("Setup check names the missing output")
            .clone();
        assert_eq!(finding["nodeIds"], json!(["effect"]));
        assert!(finding["fix"].as_str().unwrap().contains("Add an Output"));

        // A client that may open devices gets the same reason from Play.
        use audiorouter_domain::PermissionScope::{DeviceAdministration, Read, SessionControl};
        let allowed = audiorouter_control::ClientGrant::with_scopes([
            Read,
            SessionControl,
            DeviceAdministration,
        ]);
        let played = call(&mut plane, &allowed, "play");
        assert_eq!(played["result"]["isError"], true, "{played}");
        let error = &played["result"]["structuredContent"]["error"];
        let reasons = error["data"]["reasons"].as_array().expect("reasons");
        assert_eq!(reasons[0]["code"], "noOutput", "{played}");
        assert_eq!(reasons[0]["nodeIds"], json!(["effect"]));
        assert_eq!(error["data"]["resourceIds"], json!(["effect"]));
        assert_eq!(error["data"]["code"], "invalidRequest");
    }

    #[test]
    fn mcp_stop_reports_encoder_failure_without_leaving_audio_running() {
        struct BrokenEncoder;
        impl audiorouter_control::RecorderWorker for BrokenEncoder {
            fn finalize(
                &mut self,
                _: u64,
            ) -> Result<audiorouter_control::RecorderFinalizationOutcome, String> {
                Err("injected disk failure".into())
            }
        }
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let id = session.id.clone();
        plane.insert_session(session).unwrap();
        plane.session_start(&id).unwrap();
        plane
            .attach_recorder_worker(id.clone(), Box::new(BrokenEncoder))
            .unwrap();
        for (method, params) in [
            (
                "recorders.arm",
                json!({"sessionId": id, "idempotencyKey": "arm"}),
            ),
            (
                "recorders.start",
                json!({"sessionId": id, "frame": 0, "idempotencyKey": "record"}),
            ),
        ] {
            let response = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            });
            assert!(response.error.is_none(), "{response:?}");
        }
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let response = mcp_tool_call(
            &mut plane,
            "assistant",
            &grant,
            None,
            &json!({"id": 2, "params": {"name": "control_session", "arguments": {
                "sessionId": id, "action": "stop", "idempotencyKey": "stop"
            }}}),
        );
        assert_eq!(response["result"]["isError"], false, "{response}");
        let result = &response["result"]["structuredContent"]["result"];
        assert_eq!(result["state"], "stopped");
        assert_eq!(result["recorders"][0]["state"], "failed");
        assert_eq!(result["recorders"][0]["recoverable"], true);
        let status = plane
            .dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(3)),
                method: "status.get".into(),
                params: None,
            })
            .result
            .unwrap();
        assert!(status["activeSessionIds"].as_array().unwrap().is_empty());
    }

    #[test]
    fn mcp_repeated_sleep_retains_offers_and_start_reports_node_not_ready() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let id = session.id.clone();
        plane.insert_session(session).unwrap();
        plane.session_start(&id).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        for (index, transition) in ["sleep", "sleep", "resume"].into_iter().enumerate() {
            let response = mcp_tool_call(
                &mut plane,
                "assistant",
                &grant,
                None,
                &json!({"id": 1, "params": {"name": "os_transition", "arguments": {"transition": transition, "idempotencyKey": format!("transition-{index}")}}}),
            );
            assert_eq!(response["result"]["isError"], false, "{response}");
            if transition == "resume" {
                assert_eq!(
                    response["result"]["structuredContent"]["result"]["sessionIds"],
                    json!([id])
                );
            }
        }
        let response = mcp_tool_call(
            &mut plane,
            "assistant",
            &grant,
            None,
            &json!({"id": 2, "params": {"name": "control_session", "arguments": {"sessionId": id, "action": "start", "idempotencyKey": "start-after-resume"}}}),
        );
        assert_eq!(response["result"]["isError"], true, "{response}");
        assert_eq!(
            response["result"]["structuredContent"]["error"]["data"]["code"],
            "nodeNotReady"
        );
    }

    #[test]
    fn default_mcp_lists_exact_roles_from_a_remembered_plugin_scan() {
        use audiorouter_domain::PermissionScope;

        let storage = audiorouter_storage::Storage::open_memory().unwrap();
        let directory = if cfg!(windows) {
            r"C:\Plugins"
        } else {
            "/plugins"
        };
        let classes = json!([
            {"id": "00000000000000000000000000000001", "name": "Filter", "role": "effect"},
            {"id": "00000000000000000000000000000002", "name": "Synth", "role": "instrument"}
        ]);
        let inventory = json!({"directory": directory, "entries": [{"identity": {
            "role": "mixed", "instrument": false, "classes": classes
        }}]});
        storage
            .save_plugin_inventories(&json!([inventory]))
            .unwrap();
        let mut plane = ControlPlane::with_storage("mcp-plugin-roles", storage);
        let grant = ClientGrant::with_scopes([PermissionScope::Read]);

        for (arguments, pointer) in [
            (json!({}), "/inventories/0/entries/0/identity"),
            (json!({"directory": directory}), "/entries/0/identity"),
        ] {
            let response = mcp_tool_call(
                &mut plane,
                "assistant",
                &grant,
                None,
                &json!({"id": 1, "params": {"name": "list_plugins", "arguments": arguments}}),
            );
            assert_eq!(response["result"]["isError"], false, "{response}");
            let identity = response["result"]["structuredContent"]["result"]
                .pointer(pointer)
                .unwrap();
            assert_eq!(identity["role"], "mixed");
            assert_eq!(identity["classes"], classes);
        }
    }

    #[test]
    fn default_mcp_export_can_recover_original_stored_text() {
        let storage = audiorouter_storage::Storage::open_memory().unwrap();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        storage.save_session(&session).unwrap();
        let original = storage.export_raw_session(&session.id).unwrap().unwrap();
        let mut plane = ControlPlane::with_storage("raw-export", storage);
        let response = mcp_tool_call(
            &mut plane,
            "reader",
            &audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Observer),
            None,
            &json!({"id": 1, "params": {"name": "export_session", "arguments": {"sessionId": session.id, "raw": true}}}),
        );
        assert_eq!(response["result"]["isError"], false, "{response}");
        assert_eq!(
            response["result"]["structuredContent"]["result"]["document"],
            original
        );
    }

    /// Owner decision A3 (2026-11-27): the two read-only bus lists are default
    /// tools an Observer can call; changing buses stays out of reach.
    #[test]
    fn an_observer_reads_the_virtual_bus_lists_through_default_mcp_tools() {
        let mut plane = ControlPlane::default();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Observer);
        for name in ["list_virtual_devices", "list_virtual_routes"] {
            assert!(is_default_mcp_tool(name), "{name}");
            let response = mcp_tool_call(
                &mut plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": {} } }),
            );
            assert_ne!(response["result"]["isError"], true, "{name}: {response}");
        }
        assert!(!is_default_mcp_tool("replace_virtual_routes"));
        assert!(!is_default_mcp_tool("provision_virtual_device"));
    }

    /// The other new task tools through the real MCP entry point: reads and
    /// session copies succeed, and runtime controls on a stopped session
    /// reach their own "not playing" refusal (the name and the open session
    /// were resolved), never "is required".
    #[test]
    fn new_task_tools_work_through_mcp_by_name() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let call = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            let response = mcp_tool_call(
                plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            );
            (
                response["result"]["isError"] == true,
                response["result"]["structuredContent"].clone(),
            )
        };
        for name in [
            "list_presets",
            "get_status",
            "get_virtual_cable_status",
            "list_virtual_devices",
            "list_virtual_routes",
            "get_obs_status",
        ] {
            let (error, payload) = call(&mut plane, name, json!({}));
            assert!(!error, "{name}: {payload}");
        }
        let (error, copied) = call(
            &mut plane,
            "duplicate_session",
            json!({ "sessionId": "session-fixture", "name": "Fixture copy" }),
        );
        assert!(!error, "{copied}");
        let copy_id = copied["result"]["sessionId"]
            .as_str()
            .or_else(|| copied["result"]["session"]["id"].as_str())
            .expect("the copy's ID")
            .to_owned();
        assert_ne!(copy_id, "session-fixture");
        let (error, deleted) = call(
            &mut plane,
            "delete_session",
            json!({ "sessionId": copy_id }),
        );
        assert!(!error, "{deleted}");

        for (kind, name) in [
            ("audioFile", "Intro"),
            ("timeShift", "Replay"),
            ("meter", "Level"),
        ] {
            let (error, added) = call(
                &mut plane,
                "add_tool",
                json!({ "kind": kind, "name": name }),
            );
            assert!(!error, "{kind}: {added}");
        }
        for (tool, arguments) in [
            (
                "control_audio_file",
                json!({ "node": "intro", "action": "status" }),
            ),
            (
                "control_time_shift",
                json!({ "node": "Replay", "action": "status" }),
            ),
            ("reset_meter", json!({ "node": "Level" })),
            // No plugin can be added here; the name still resolves and the
            // backend refuses because nothing plays.
            ("resume_plugin", json!({ "node": "Level" })),
        ] {
            let (_, payload) = call(&mut plane, tool, arguments);
            let text = payload.to_string();
            assert!(
                text.contains("start the prepared session") || text.contains("while its route is playing") || text.contains("press Play"),
                "{tool} resolves the open session and the name, then refuses because nothing plays: {text}"
            );
        }
    }

    #[test]
    fn mcp_activity_records_tool_identity_and_safe_argument_names_only() {
        let request = serde_json::json!({
            "params": { "name": "call_api", "arguments": {
                "sessionId": "session-private", "secretToken": "do-not-log", "filePath": "C:/private.wav", "mediaId": "private-media", "revision": 4,
                "pairingKey": "K7QW2X9MPAIRSTUDIO4HJ8NV"
            }}
        });
        let response =
            serde_json::json!({ "result": { "isError": true, "text": "private response" } });
        let record =
            mcp_tool_activity_record("assistant-client", &request, &response, 1234, "K7Q2M9XD");
        assert_eq!(record["tool"], "call_api");
        assert_eq!(record["requestId"], "K7Q2M9XD");
        assert_eq!(record["outcome"], "error");
        assert_eq!(record["timeUnixMs"], 1234);
        assert_eq!(
            record["argumentFields"],
            serde_json::json!(["revision", "sessionId"])
        );
        let encoded = record.to_string();
        for private in [
            "do-not-log",
            "C:/private.wav",
            "private-media",
            "session-private",
            "private response",
            "K7QW2X9MPAIRSTUDIO4HJ8NV",
            "pairingKey",
        ] {
            assert!(!encoded.contains(private));
        }
        assert_eq!(record["errorKind"], "toolError");
    }

    #[test]
    fn mcp_activity_records_safe_json_rpc_error_category_only() {
        let request =
            serde_json::json!({"params":{"name":"apply_graph_change","arguments":{"revision":7}}});
        let response = serde_json::json!({"error":{"code":-32001,"message":"private server detail","data":{"code":"permissionDenied"}}});
        let record =
            mcp_tool_activity_record("assistant-client", &request, &response, 1234, "bad id");
        assert_eq!(record["errorKind"], "permissionDenied");
        // A refused commit that needs its session stopped keeps its own kind.
        let stopped = serde_json::json!({"error":{"code":-32602,"message":"private detail","data":{"code":"sessionNotStopped"}}});
        assert_eq!(
            mcp_tool_activity_record("assistant-client", &request, &stopped, 1234, "bad id")
                ["errorKind"],
            "sessionNotStopped"
        );
        // An invalid correlation ID is never logged.
        assert_eq!(record["requestId"], Value::Null);
        assert_eq!(record["outcome"], "error");
        assert!(!record.to_string().contains("private server detail"));
    }

    #[test]
    fn mcp_activity_field_list_is_bounded_for_large_valid_requests() {
        let long_field = "visible".repeat(100);
        let arguments = (0..80)
            .map(|index| (format!("{long_field}-{index}"), Value::Null))
            .collect::<serde_json::Map<String, Value>>();
        let request =
            serde_json::json!({"params":{"name":"tool".repeat(80),"arguments":arguments}});
        let record = mcp_tool_activity_record(
            &"client".repeat(80),
            &request,
            &serde_json::json!({"result":{}}),
            1234,
            &"x".repeat(33),
        );
        assert_eq!(record["requestId"], Value::Null);
        assert_eq!(record["argumentFields"].as_array().unwrap().len(), 32);
        assert!(record["argumentFields"]
            .as_array()
            .unwrap()
            .iter()
            .all(|field| field.as_str().unwrap().len() <= 64));
        assert!(record["tool"].as_str().unwrap().len() <= 96);
        assert!(record["clientId"].as_str().unwrap().len() <= 128);
        assert!(record.to_string().len() < 10_000);
    }

    #[test]
    fn recorder_dither_defaults_follow_output_precision() {
        assert!(default_recorder_dither("wavPcm16", false));
        assert!(default_recorder_dither("wavPcm24", false));
        assert!(default_recorder_dither("flac16", false));
        assert!(!default_recorder_dither("wavFloat32", false));
        assert!(!default_recorder_dither("wavPcm24", true));
    }

    #[test]
    fn bounded_text_reader_rejects_input_before_unbounded_growth() {
        let input = vec![b'x'; MAX_CLI_API_DOCUMENT_BYTES + 1];
        assert!(matches!(
            read_bounded_text(
                std::io::Cursor::new(input),
                MAX_CLI_API_DOCUMENT_BYTES,
                "API params"
            ),
            Err(CliError::InvalidArguments(message))
                if message == "API params exceeds the 4194304-byte limit"
        ));
    }

    #[test]
    fn help_and_json_schema_are_available_offline() {
        let help = run(["help", "--json"]).unwrap();
        assert!(help.contains("devices list"));
        assert!(help.contains("virtual-devices list"));
        assert!(help.contains("virtual-devices plan"));
        assert!(help.contains("virtual-devices apply"));
        assert!(help.contains("virtual-devices provision"));
        assert!(help.contains("virtual-devices remove"));
        assert!(help.contains("virtual-routes list|replace"));
        assert!(help.contains("plugins scan"));
        assert!(help.contains("operation get"));
        assert!(help.contains("operation cancel"));
        let schema: Value = serde_json::from_str(&run(["schema", "--json"]).unwrap()).unwrap();
        assert_eq!(schema["protocolVersion"]["major"], 1);
        assert_eq!(schema["limits"]["maxVirtualBuses"], 8);
    }

    #[test]
    fn virtual_device_admin_commands_bound_arguments_before_native_access() {
        let oversized =
            "x".repeat(audiorouter_domain::MAX_VIRTUAL_BUS_DRIVER_INSTANCE_ID_CHARS + 1);
        let result = run([
            "virtual-devices",
            "provision",
            "bus-1",
            "--instance-id",
            &oversized,
            "--idempotency-key",
            "key",
            "--database",
            "C:\\does-not-open.sqlite",
            "--json",
        ]);
        assert!(
            matches!(result, Err(CliError::InvalidArguments(message)) if message == "--instance-id is too long")
        );
    }

    #[test]
    fn operation_cli_keeps_read_parameters_separate_from_cancel_parameters() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-operation-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let mut plane = ControlPlane::with_storage("cli-operation-test", storage);
        plane.insert_session(session.clone()).unwrap();
        let mut candidate = session.clone();
        candidate.name = "cli-operation-change".into();
        let plan = plane.plan_graph(&session.id, 0, candidate).unwrap();
        plane.commit_graph(&plan, 0, "cli-operation-id").unwrap();
        drop(plane);

        let database_arg = database.to_string_lossy().into_owned();
        let read: Value = serde_json::from_str(
            &run([
                "operation",
                "get",
                "cli-operation-id",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(read["status"], "completed");
        assert_eq!(read["operationId"], "cli-operation-id");

        let cancelled: Value = serde_json::from_str(
            &run([
                "operation",
                "cancel",
                "cli-operation-id",
                "--database",
                &database_arg,
                "--idempotency-key",
                "cli-cancel-id",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cancelled["cancelled"], false);
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn discovery_errors_keep_the_json_rpc_error_data() {
        let response = audiorouter_protocol::JsonRpcResponse {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            result: None,
            error: Some(audiorouter_protocol::JsonRpcError {
                code: -32010,
                message: "Windows audio endpoint enumeration failed.".into(),
                data: Some(json!({
                    "code": "deviceInUse",
                    "hresult": 0x8889000A_u32,
                    "retryable": true,
                    "remediation": "Retry after the owning stream releases the endpoint."
                })),
            }),
        };
        let value = dispatch_discovery_result(response).unwrap();
        assert_eq!(value["error"]["data"]["code"], "deviceInUse");
        assert_eq!(value["error"]["data"]["hresult"], 0x8889000A_u32);
        assert_eq!(value["error"]["data"]["retryable"], true);
    }

    #[test]
    fn mcp_discovery_errors_keep_structured_data_in_both_views() {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "error": {
                "code": -32010,
                "message": "Windows audio endpoint enumeration failed.",
                "data": {
                    "code": "deviceInUse",
                    "hresult": 0x8889000A_u32,
                    "retryable": true,
                    "remediation": "Retry after the owning stream releases the endpoint."
                }
            }
        });
        let value = mcp_tool_result(Some(json!(7)), payload);
        assert_eq!(value["result"]["isError"], true);
        assert_eq!(
            value["result"]["structuredContent"]["error"]["data"]["code"],
            "deviceInUse"
        );
        let text = value["result"]["content"][0]["text"].as_str().unwrap();
        let text_payload: Value = serde_json::from_str(text).unwrap();
        assert_eq!(text_payload["error"]["data"]["hresult"], 0x8889000A_u32);
    }

    #[test]
    fn list_commands_use_discovery_and_do_not_fake_devices() {
        let devices: Value =
            serde_json::from_str(&run(["devices", "list", "--json"]).unwrap()).unwrap();
        assert!(devices
            .as_array()
            .unwrap()
            .iter()
            .all(|device| { device["state"] == "active" && device["id"].as_str().is_some() }));
        let apps: Value = serde_json::from_str(&run(["apps", "list", "--json"]).unwrap()).unwrap();
        assert!(!apps.as_array().unwrap().is_empty());
        assert!(apps.as_array().unwrap().iter().all(|application| {
            application.get("audioActivity").is_some()
                && application.get("captureCapability").is_some()
                && application.get("audioSessionCount").is_some()
                && application.get("activeAudioSessionCount").is_some()
                && application.get("captureSessionCount").is_some()
                && application.get("renderSessionCount").is_some()
                && application.get("audioDisplayNames").is_some()
                && application["audioEndpoints"].is_array()
        }));
        let applications: Value =
            serde_json::from_str(&run(["applications", "list", "--json"]).unwrap()).unwrap();
        assert!(!applications.as_array().unwrap().is_empty());
        assert!(applications.as_array().unwrap().iter().all(|application| {
            application["processId"].as_u64().is_some_and(|pid| pid > 0)
                && application["executable"].as_str().is_some()
                && application["audioActivity"].is_string()
                && application["captureCapability"].is_string()
        }));
        let virtual_devices: Value =
            serde_json::from_str(&run(["virtual-devices", "list", "--json"]).unwrap()).unwrap();
        assert!(virtual_devices.as_array().unwrap().is_empty());
        let nodes: Value =
            serde_json::from_str(&run(["nodes", "types", "--json"]).unwrap()).unwrap();
        assert!(nodes
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["availability"]["status"] == "unavailable"));
        let descriptions: Value =
            serde_json::from_str(&run(["nodes", "describe", "--json"]).unwrap()).unwrap();
        assert_eq!(
            descriptions.as_array().unwrap().len(),
            nodes.as_array().unwrap().len()
        );
        let processors: Value =
            serde_json::from_str(&run(["processors", "list", "--json"]).unwrap()).unwrap();
        let mut processor_ids = processors
            .as_array()
            .unwrap()
            .iter()
            .map(|processor| processor["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        processor_ids.sort_unstable();
        assert_eq!(
            processor_ids,
            [
                "bassTreble",
                "compressor",
                "declick",
                "dehum",
                "duck",
                "denoise",
                "firFilter",
                "funVoiceChanger",
                "gate",
                "graphicEq",
                "inputSwitch",
                "limiter",
                "outputSwitch",
                "parametricEq",
                "pitch",
                "spectralGate",
                "speechDenoise",
                "timeShift",
                "volume",
                "delay"
            ]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
        );
        assert!(processors
            .as_array()
            .unwrap()
            .iter()
            .any(|processor| processor["availability"]["status"] == "available"));
        assert!(processors.as_array().unwrap().iter().any(|processor| {
            processor["id"] == "parametricEq" && processor["availability"]["status"] == "available"
        }));
    }

    #[test]
    fn virtual_device_plan_and_apply_use_durable_authorized_commands() {
        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let database =
            std::env::temp_dir().join(format!("audiorouter-cli-virtual-{suffix}.sqlite"));
        let operation = std::env::temp_dir().join(format!("audiorouter-cli-virtual-{suffix}.json"));
        let _ = std::fs::remove_file(&database);
        let _ = std::fs::remove_file(&operation);
        std::fs::write(
            &operation,
            r#"{"action":"create","id":"bus-cli","name":"Desktop In"}"#,
        )
        .unwrap();
        let plan: Value = serde_json::from_str(
            &run([
                "virtual-devices",
                "plan",
                "--operation",
                operation.to_str().unwrap(),
                "--database",
                database.to_str().unwrap(),
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        let plan_id = plan["planId"].as_str().unwrap();
        assert_eq!(plan["operation"]["action"], "create");
        let applied: Value = serde_json::from_str(
            &run([
                "virtual-devices",
                "apply",
                plan_id,
                "--idempotency-key",
                "cli-virtual-apply",
                "--database",
                database.to_str().unwrap(),
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(applied["state"], "applied");
        assert_eq!(applied["availability"]["status"], "unavailable");
        assert_eq!(applied["operation"]["action"], "create");
        let listed: Value = serde_json::from_str(
            &run([
                "virtual-devices",
                "list",
                "--database",
                database.to_str().unwrap(),
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["id"], "bus-cli");
        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_file(operation);
    }

    #[test]
    fn virtual_route_commands_use_revisioned_shared_api() {
        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let database = std::env::temp_dir().join(format!("audiorouter-cli-routes-{suffix}.sqlite"));
        let routes = std::env::temp_dir().join(format!("audiorouter-cli-routes-{suffix}.json"));
        let _ = std::fs::remove_file(&database);
        let _ = std::fs::remove_file(&routes);
        std::fs::write(&routes, "[]").unwrap();

        let listed: Value = serde_json::from_str(
            &run([
                "virtual-routes",
                "list",
                "--database",
                database.to_str().unwrap(),
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(listed, json!({ "revision": 0, "routes": [] }));

        let replaced: Value = serde_json::from_str(
            &run([
                "virtual-routes",
                "replace",
                "--base-revision",
                "0",
                "--file",
                routes.to_str().unwrap(),
                "--idempotency-key",
                "cli-route-replace",
                "--database",
                database.to_str().unwrap(),
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(replaced["state"], "applied");
        assert_eq!(replaced["revision"], 1);
        assert_eq!(replaced["routes"], json!([]));

        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_file(routes);
    }

    #[test]
    fn presets_list_exposes_the_read_only_voice_catalog() {
        let presets: Value =
            serde_json::from_str(&run(["presets", "list", "--json"]).unwrap()).unwrap();
        let voice_chains = presets["voiceChains"].as_array().unwrap();
        assert_eq!(voice_chains.len(), 2);
        assert_eq!(voice_chains[0]["id"], "voiceNeutral");
        assert_eq!(voice_chains[1]["id"], "voiceGateAndCompression");
        assert!(voice_chains.iter().all(|preset| preset["version"] == 1
            && preset["name"].as_str().is_some()
            && preset["description"].as_str().is_some()));
        let eq = presets["eq"].as_array().unwrap();
        assert_eq!(
            eq.iter()
                .map(|preset| preset["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["voiceNeutral", "hum50Hz", "hum60Hz"]
        );
    }

    #[test]
    fn recording_commands_use_control_dispatch_and_preserve_file_entries() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-recordings-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        storage
            .save_recording(&audiorouter_storage::RecordingRecord {
                id: "recording-cli".into(),
                session_id: "session-cli".into(),
                recorder_id: "recorder-1".into(),
                path: "C:\\Audio\\recording.wav".into(),
                format: "wav".into(),
                channels: 2,
                sample_rate: 48_000,
                frames: 128,
                file_bytes: 512,
                start_time: "2026-09-06T00:00:00Z".into(),
                state: "complete".into(),
                missing: false,
                title: Some("CLI test".into()),
                artist: None,
                comment: None,
                dither: false,
                conversion: "unknown".into(),
            })
            .unwrap();
        drop(storage);
        let database = database.to_string_lossy().into_owned();
        let listed: Value = serde_json::from_str(
            &run(["recordings", "list", "--database", &database, "--json"]).unwrap(),
        )
        .unwrap();
        assert_eq!(listed[0]["id"], "recording-cli");
        let paged: Value = serde_json::from_str(
            &run([
                "recordings",
                "list",
                "--session",
                "session-cli",
                "--limit",
                "1",
                "--database",
                &database,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(paged["items"][0]["id"], "recording-cli");
        assert_eq!(paged["nextCursor"], Value::Null);
        let fetched: Value = serde_json::from_str(
            &run([
                "recordings",
                "get",
                "recording-cli",
                "--database",
                &database,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(fetched["path"], "C:\\Audio\\recording.wav");
        let preview: Value = serde_json::from_str(
            &run([
                "recordings",
                "preview",
                "recording-cli",
                "--database",
                &database,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(preview["preview"]["status"], "missing");
        let updated: Value = serde_json::from_str(
            &run([
                "recordings",
                "set-metadata",
                "recording-cli",
                "--title",
                "Updated title",
                "--idempotency-key",
                "metadata-1",
                "--database",
                &database,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(updated["updated"], true);
        let replay: Value = serde_json::from_str(
            &run([
                "recordings",
                "set-metadata",
                "recording-cli",
                "--title",
                "Updated title",
                "--idempotency-key",
                "metadata-1",
                "--database",
                &database,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(replay, updated);
        let fetched: Value = serde_json::from_str(
            &run([
                "recordings",
                "get",
                "recording-cli",
                "--database",
                &database,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(fetched["title"], "Updated title");
        assert_eq!(fetched["path"], "C:\\Audio\\recording.wav");
        let muted: Value = serde_json::from_str(
            &run([
                "privacy",
                "mute",
                "on",
                "--database",
                &database,
                "--idempotency-key",
                "privacy-cli-1",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(muted["muted"], true);
        let removed: Value = serde_json::from_str(
            &run([
                "recordings",
                "remove-entry",
                "recording-cli",
                "--database",
                &database,
                "--idempotency-key",
                "remove-cli-1",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(removed["fileAction"], "none");
        assert!(Storage::open(&database)
            .unwrap()
            .get_recording("recording-cli")
            .unwrap()
            .is_none());
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn invalid_and_unknown_commands_are_actionable() {
        assert!(matches!(
            run(["devices", "oops"]),
            Err(CliError::InvalidArguments(_))
        ));
        assert!(matches!(
            run(["devices", "list", "--limit", "0"]),
            Err(CliError::InvalidArguments(_))
        ));
        assert!(matches!(
            run(["nodes", "oops"]),
            Err(CliError::InvalidArguments(_))
        ));
        assert_eq!(run(["nope"]), Err(CliError::UnknownCommand("nope".into())));
        assert!(matches!(
            run(["operation", "oops"]),
            Err(CliError::InvalidArguments(_))
        ));
        assert!(matches!(
            run(["node", "oops"]),
            Err(CliError::InvalidArguments(_))
        ));
        assert!(matches!(
            run(["plugins", "scan", "--directory", "relative"]),
            Err(CliError::InvalidArguments(_))
        ));
        assert!(matches!(
            run(["recorder", "create", "session", "take", "--format", "mp3"]),
            Err(CliError::InvalidArguments(_))
        ));
    }

    #[test]
    fn backend_server_rejects_malformed_optional_arguments_before_opening_storage() {
        let database = std::env::temp_dir().join("audiorouter-parser-test.sqlite");
        let args = vec![
            "--database".into(),
            database.to_string_lossy().into_owned(),
            "--pipe".into(),
        ];
        assert_eq!(
            run_control_server(&args),
            Err(CliError::InvalidArguments("--pipe requires a value".into()))
        );
        assert!(!database.exists());
    }

    #[test]
    fn plugin_scan_cli_keeps_invalid_candidates_visible() {
        let root = std::env::temp_dir().join(format!(
            "audiorouter-cli-plugin-scan-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("candidate.vst3"), b"not a portable executable").unwrap();
        let directory = root.to_string_lossy().into_owned();
        let scanned: Value = serde_json::from_str(
            &run(["plugins", "scan", "--directory", &directory, "--json"]).unwrap(),
        )
        .unwrap();
        assert_eq!(scanned["entries"].as_array().unwrap().len(), 1);
        assert!(scanned["entries"][0]["identity"].is_null());
        assert!(scanned["entries"][0]["error"].is_string());
        let path = root.join("candidate.vst3").to_string_lossy().into_owned();
        let inspected: Value =
            serde_json::from_str(&run(["plugins", "inspect", "--path", &path, "--json"]).unwrap())
                .unwrap();
        assert_eq!(inspected["path"], path);
        assert!(inspected["identity"].is_null());
        assert!(inspected["error"].is_string());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn node_set_uses_plan_commit_and_preserves_revision_safety() {
        let suffix = format!("audiorouter-cli-node-set-{}", std::process::id());
        let database = std::env::temp_dir().join(format!("{suffix}.sqlite"));
        let _ = std::fs::remove_file(&database);
        let fixture = include_str!("../../../tests/fixtures/valid-session.json")
            .replace("session-fixture", "node-set-session")
            .replace("\"kind\": \"physicalInput\"", "\"kind\": \"gain\"");
        let database_arg = database.to_string_lossy().into_owned();
        let storage = Storage::open(&database).unwrap();
        let session: audiorouter_domain::Session = serde_json::from_str(&fixture).unwrap();
        storage.save_session(&session).unwrap();
        drop(storage);
        let committed: Value = serde_json::from_str(
            &run([
                "node",
                "set",
                "node-set-session",
                "input",
                "gainDb",
                "--value",
                "-6",
                "--idempotency-key",
                "node-set-1",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(committed["revision"], 1);
        let session = Storage::open(&database)
            .unwrap()
            .load_session(&EntityId::new("node-set-session"))
            .unwrap()
            .unwrap();
        assert_eq!(session.nodes[0].parameters["gainDb"], -6);
        assert_eq!(session.revision, 1);
        let dry_run: Value = serde_json::from_str(
            &run([
                "node",
                "set",
                "node-set-session",
                "input",
                "gainDb",
                "--value",
                "-3",
                "--dry-run",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(dry_run["dryRun"], true);
        assert_eq!(dry_run["candidate"]["nodes"][0]["parameters"]["gainDb"], -3);
        let unchanged = Storage::open(&database)
            .unwrap()
            .load_session(&EntityId::new("node-set-session"))
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.revision, 1);
        assert_eq!(unchanged.nodes[0].parameters["gainDb"], -6);
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn session_list_exposes_backend_cursor_pages() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-session-page-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        for id in ["page-a", "page-b"] {
            let mut session: audiorouter_domain::Session =
                serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                    .unwrap();
            session.id = EntityId::new(id);
            storage.save_session(&session).unwrap();
        }
        drop(storage);
        let database_arg = database.to_string_lossy().into_owned();
        let page: Value = serde_json::from_str(
            &run([
                "session",
                "list",
                "--cursor",
                "page-a",
                "--limit",
                "1",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(page["items"][0]["id"], "page-b");
        assert_eq!(page["nextCursor"], "page-b");
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn history_exposes_revision_cursor_pages() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-history-page-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        let mut first: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        first.id = EntityId::new("history-page");
        storage.save_session(&first).unwrap();
        let mut second = first.clone();
        second.revision = 1;
        second.name = "Updated".into();
        storage.save_session(&second).unwrap();
        drop(storage);
        let database_arg = database.to_string_lossy().into_owned();
        let page: Value = serde_json::from_str(
            &run([
                "history",
                "history-page",
                "--cursor",
                "2",
                "--limit",
                "1",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(page["items"][0]["revision"], 1);
        assert_eq!(page["nextCursor"], "1");
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn diagnostics_convenience_command_uses_read_only_dispatch() {
        let diagnostics: Value =
            serde_json::from_str(&run(["diagnostics", "--json"]).unwrap()).unwrap();
        assert_eq!(diagnostics["redacted"], true);
        assert_eq!(diagnostics["audio"]["state"], "unavailable");
    }

    #[test]
    fn diagnostics_export_is_redacted_and_exclusive() {
        let output = std::env::temp_dir().join(format!(
            "audiorouter-cli-diagnostics-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&output);
        let output_arg = output.to_string_lossy().into_owned();
        let response: Value = serde_json::from_str(
            &run(["diagnostics", "export", "--output", &output_arg, "--json"]).unwrap(),
        )
        .unwrap();
        assert_eq!(response["written"], true);
        assert_eq!(response["redacted"], true);
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(saved["redacted"], true);
        assert!(run(["diagnostics", "export", "--output", &output_arg]).is_err());
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn output_writer_rejects_unsafe_parent_before_creating_a_file() {
        let relative = std::path::Path::new("diagnostics.json");
        assert!(write_new_file(relative, b"{}").is_err());

        let missing_parent = std::env::temp_dir().join(format!(
            "audiorouter-cli-missing-output-parent-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&missing_parent);
        let destination = missing_parent.join("diagnostics.json");
        assert!(write_new_file(&destination, b"{}").is_err());
        assert!(!destination.exists());
        assert!(!missing_parent.exists());
    }

    #[test]
    fn startup_convenience_command_reports_capability_without_registration() {
        let startup: Value =
            serde_json::from_str(&run(["startup", "get", "--json"]).unwrap()).unwrap();
        assert_eq!(startup["enabled"], false);
        assert_eq!(startup["registration"], "unavailable");
    }

    #[test]
    fn os_transition_command_uses_durable_authenticated_dispatch() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-cli-os-transition-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let path = path.to_string_lossy().into_owned();
        let result: Value = serde_json::from_str(
            &run([
                "os-transition",
                "lock",
                "--database",
                &path,
                "--idempotency-key",
                "cli-os-lock-1",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(result["transition"], "lock");
        assert_eq!(result["action"], "keepRunning");
        assert_eq!(result["nativeSessionIds"], json!([]));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn os_transition_command_rejects_invalid_transition_before_storage_open() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-cli-invalid-transition-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let path = path.to_string_lossy().into_owned();
        let error = run([
            "os-transition",
            "hibernate",
            "--database",
            &path,
            "--idempotency-key",
            "cli-invalid-transition-1",
            "--json",
        ])
        .unwrap_err();
        assert!(
            matches!(error, CliError::InvalidArguments(message) if message.contains("usage: os-transition"))
        );
        assert!(!std::path::Path::new(&path).exists());
    }

    #[test]
    fn startup_plan_and_apply_commands_use_durable_plan_storage() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-cli-startup-plan-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let path = path.to_string_lossy().into_owned();
        let planned: Value = serde_json::from_str(
            &run([
                "startup",
                "plan",
                "--enabled",
                "--database",
                &path,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(planned["enabled"], true);
        assert_eq!(planned["registration"], "unavailable");
        let plan_id = planned["planId"].as_str().unwrap().to_owned();
        let applied: Value = serde_json::from_str(
            &run([
                "startup",
                "apply",
                &plan_id,
                "--idempotency-key",
                "cli-startup-1",
                "--database",
                &path,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(applied["state"], "unavailable");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn backup_and_restore_commands_round_trip_without_overwriting() {
        let suffix = format!("audiorouter-cli-recovery-{}", std::process::id());
        let source = std::env::temp_dir().join(format!("{suffix}-source.sqlite"));
        let backup = std::env::temp_dir().join(format!("{suffix}-backup.sqlite"));
        let restored = std::env::temp_dir().join(format!("{suffix}-restored.sqlite"));
        for path in [&source, &backup, &restored] {
            let _ = std::fs::remove_file(path);
        }
        let source_arg = source.to_string_lossy().into_owned();
        let backup_arg = backup.to_string_lossy().into_owned();
        let restored_arg = restored.to_string_lossy().into_owned();
        // A backup reads an existing database; it never creates one.
        assert!(matches!(
            run([
                "backup",
                "--database",
                &source_arg,
                "--output",
                &backup_arg,
                "--json",
            ]),
            Err(CliError::Storage(_))
        ));
        assert!(!source.exists() && !backup.exists());
        drop(Storage::open(&source).unwrap());
        let created: Value = serde_json::from_str(
            &run([
                "backup",
                "--database",
                &source_arg,
                "--output",
                &backup_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(created["created"], true);
        let restored_result: Value = serde_json::from_str(
            &run([
                "restore",
                "--backup",
                &backup_arg,
                "--database",
                &restored_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(restored_result["restored"], true);
        assert!(restored.is_file());
        assert!(matches!(
            run([
                "restore",
                "--backup",
                &backup_arg,
                "--database",
                &restored_arg,
                "--json"
            ]),
            Err(CliError::Storage(_))
        ));
        for path in [&source, &backup, &restored] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn backup_prune_command_retains_daily_limit_and_pre_migration_files() {
        let directory =
            std::env::temp_dir().join(format!("audiorouter-cli-retention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir(&directory).unwrap();
        for index in 1..=11 {
            std::fs::write(
                directory.join(format!("audiorouter-backup-202609{:02}.sqlite", index)),
                [index as u8],
            )
            .unwrap();
        }
        let pre_migration = directory.join("audiorouter-pre-migration-20260901.sqlite");
        std::fs::write(&pre_migration, b"preserve").unwrap();
        let directory_arg = directory.to_string_lossy().into_owned();
        let result: Value = serde_json::from_str(
            &run(["backup", "prune", "--directory", &directory_arg, "--json"]).unwrap(),
        )
        .unwrap();
        assert_eq!(
            result["retainedDaily"],
            audiorouter_storage::DAILY_RECOVERY_BACKUP_LIMIT
        );
        assert_eq!(result["removed"].as_array().unwrap().len(), 1);
        assert!(!directory
            .join("audiorouter-backup-20260901.sqlite")
            .exists());
        assert!(directory
            .join("audiorouter-backup-20260911.sqlite")
            .exists());
        assert!(pre_migration.exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn recording_recovery_command_reads_checkpoint_without_audio_access() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-recording-recovery-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        let mut recorder = audiorouter_recording::RecorderController::new();
        recorder.arm().unwrap();
        recorder.start(10).unwrap();
        storage
            .save_recording_checkpoint("recovery-cli", &recorder.checkpoint())
            .unwrap();
        let database_arg = database.to_string_lossy().into_owned();
        let result: Value = serde_json::from_str(
            &run([
                "recordings",
                "recovery",
                "recovery-cli",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(result["status"], "available");
        assert_eq!(result["checkpoint"]["state"], "Recording");
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn watch_command_reads_bounded_event_cursor_without_audio_access() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-watch-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        storage.save_session(&session).unwrap();
        let database_arg = database.to_string_lossy().into_owned();
        let result: Value = serde_json::from_str(
            &run([
                "watch",
                "session-fixture",
                "--database",
                &database_arg,
                "--after",
                "0",
                "--limit",
                "10",
                "--category",
                "graph.committed",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(result["events"].as_array().unwrap().len(), 0);
        assert_eq!(result["nextSequence"], 0);
        assert!(matches!(
            run([
                "watch",
                "session-fixture",
                "--database",
                &database_arg,
                "--limit",
                "501",
                "--json",
            ]),
            Err(CliError::InvalidArguments(_))
        ));
        assert!(matches!(
            run([
                "watch",
                "session-fixture",
                "--database",
                &database_arg,
                "--category",
                "",
                "--json",
            ]),
            Err(CliError::InvalidArguments(_))
        ));
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn recovery_clear_command_clears_only_the_safe_mode_latch() {
        let database = std::env::temp_dir().join(format!(
            "audiorouter-cli-recovery-clear-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&database);
        let storage = Storage::open(&database).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        for offset in 0..3 {
            storage.record_recovery_crash(now + offset).unwrap();
        }
        let database_arg = database.to_string_lossy().into_owned();
        let cleared: Value = serde_json::from_str(
            &run([
                "recovery",
                "clear-safe-mode",
                "--database",
                &database_arg,
                "--idempotency-key",
                "recovery-cli-1",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cleared["safeMode"], false);
        assert_eq!(cleared["recentCrashes"], 0);
        let status = Storage::open(&database)
            .unwrap()
            .recovery_status(now)
            .unwrap();
        assert_eq!(status.recent_crashes, 0);
        assert!(!status.safe_mode);
        let _ = std::fs::remove_file(database);
    }

    #[test]
    fn generic_api_call_uses_the_shared_dispatcher() {
        let response: Value =
            serde_json::from_str(&run(["api", "call", "status.get", "--json"]).unwrap()).unwrap();
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["result"]["audio"], "unavailable");

        let path =
            std::env::temp_dir().join(format!("audiorouter-cli-api-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"protocolVersion":{"major":1,"minor":0}}"#).unwrap();
        let path_string = path.to_string_lossy().into_owned();
        let response: Value = serde_json::from_str(
            &run(["api", "call", "system.handshake", &path_string, "--json"]).unwrap(),
        )
        .unwrap();
        assert_eq!(response["result"]["compatible"], true);
        let _ = std::fs::remove_file(path);

        // The documented argv puts --database after a method with no params
        // file; it must load that database instead of treating the flag as a
        // params filename.
        let suffix = format!("audiorouter-cli-api-db-{}", std::process::id());
        let database = std::env::temp_dir().join(format!("{suffix}.sqlite"));
        let document = std::env::temp_dir().join(format!("{suffix}.json"));
        let _ = std::fs::remove_file(&database);
        std::fs::write(
            &document,
            include_str!("../../../tests/fixtures/valid-session.json"),
        )
        .unwrap();
        let database_arg = database.to_string_lossy().into_owned();
        let document_arg = document.to_string_lossy().into_owned();
        run([
            "session",
            "create",
            &document_arg,
            "--database",
            &database_arg,
            "--idempotency-key",
            "cli-api-db-1",
            "--json",
        ])
        .unwrap();
        let response: Value = serde_json::from_str(
            &run([
                "api",
                "call",
                "sessions.list",
                "--database",
                &database_arg,
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert!(response["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|session| session["id"] == "session-fixture"));

        assert!(matches!(
            run(["api", "call", "status.get", "--database", "--json"]),
            Err(CliError::InvalidArguments(_))
        ));
        let params = std::env::temp_dir().join(format!("{suffix}-params.json"));
        std::fs::write(&params, "{}").unwrap();
        let params_arg = params.to_string_lossy().into_owned();
        assert!(matches!(
            run([
                "api",
                "call",
                "status.get",
                &params_arg,
                "--database",
                &database_arg,
                "unexpected",
                "--json",
            ]),
            Err(CliError::InvalidArguments(_))
        ));
        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_file(document);
        let _ = std::fs::remove_file(params);
    }

    #[test]
    fn import_and_export_use_validated_persistent_storage() {
        let suffix = format!("audiorouter-cli-{}", std::process::id());
        let database = std::env::temp_dir().join(format!("{suffix}.sqlite"));
        let document = std::env::temp_dir().join(format!("{suffix}.json"));
        let created_database = std::env::temp_dir().join(format!("{suffix}-created.sqlite"));
        let created_document = std::env::temp_dir().join(format!("{suffix}-created.json"));
        let _ = std::fs::remove_file(&database);
        let _ = std::fs::remove_file(&created_database);
        std::fs::write(
            &document,
            include_str!("../../../tests/fixtures/valid-session.json"),
        )
        .unwrap();
        let create_document = include_str!("../../../tests/fixtures/valid-session.json")
            .replace("session-fixture", "session-created");
        std::fs::write(&created_document, create_document).unwrap();
        let database_arg = database.to_string_lossy().into_owned();
        let document_arg = document.to_string_lossy().into_owned();
        let created_database_arg = created_database.to_string_lossy().into_owned();
        let created_document_arg = created_document.to_string_lossy().into_owned();
        let created = run([
            "session",
            "create",
            &created_document_arg,
            "--database",
            &created_database_arg,
            "--idempotency-key",
            "create-cli-1",
            "--json",
        ])
        .unwrap();
        assert!(created.contains("session-created"));
        let imported = run([
            "import",
            &document_arg,
            "--database",
            &database_arg,
            "--json",
        ])
        .unwrap();
        assert!(imported.contains("session"));
        let history = run([
            "history",
            "session-fixture",
            "--database",
            &database_arg,
            "--limit",
            "1",
            "--json",
        ])
        .unwrap();
        let history: Value = serde_json::from_str(&history).unwrap();
        assert_eq!(history.as_array().unwrap().len(), 1);
        let exported = run([
            "export",
            "session-fixture",
            "--database",
            &database_arg,
            "--json",
        ])
        .unwrap();
        let exported: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(exported["id"], "session-fixture");
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let imported_database = std::env::temp_dir().join(format!("{suffix}-imported.sqlite"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_file(&imported_database);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        let bundle_arg = bundle.to_string_lossy().into_owned();
        let staging_arg = staging.to_string_lossy().into_owned();
        let imported_database_arg = imported_database.to_string_lossy().into_owned();
        run([
            "export-bundle",
            "session-fixture",
            "--database",
            &database_arg,
            "--output",
            &bundle_arg,
            "--json",
        ])
        .unwrap();
        let imported_bundle = run([
            "import-bundle",
            &bundle_arg,
            "--database",
            &imported_database_arg,
            "--staging",
            &staging_arg,
            "--json",
        ])
        .unwrap();
        assert!(imported_bundle.contains("session-fixture"));
        let duplicate_id = "session-fixture-copy";
        let duplicated = run([
            "session",
            "duplicate",
            "session-fixture",
            duplicate_id,
            "--database",
            &database_arg,
            "--idempotency-key",
            "duplicate-cli-1",
            "--json",
        ])
        .unwrap();
        assert!(duplicated.contains(duplicate_id));
        let deleted = run([
            "session",
            "delete",
            "session-fixture",
            "--database",
            &database_arg,
            "--idempotency-key",
            "delete-cli-1",
            "--json",
        ])
        .unwrap();
        assert!(deleted.contains("\"deleted\":true"));
        run([
            "session",
            "delete",
            duplicate_id,
            "--database",
            &database_arg,
            "--idempotency-key",
            "delete-cli-2",
            "--json",
        ])
        .unwrap();
        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_file(document);
        let _ = std::fs::remove_file(created_database);
        let _ = std::fs::remove_file(created_document);
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_file(imported_database);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn graph_plan_file_is_inspectable_and_apply_rechecks_revision() {
        let suffix = format!("audiorouter-cli-plan-{}", std::process::id());
        let database = std::env::temp_dir().join(format!("{suffix}.sqlite"));
        let candidate_path = std::env::temp_dir().join(format!("{suffix}-candidate.json"));
        let plan_path = std::env::temp_dir().join(format!("{suffix}-plan.json"));
        for path in [&database, &candidate_path, &plan_path] {
            let _ = std::fs::remove_file(path);
        }
        let candidate_document = include_str!("../../../tests/fixtures/valid-session.json")
            .replace("session-fixture", "session-plan");
        std::fs::write(&candidate_path, candidate_document).unwrap();
        let database_arg = database.to_string_lossy().into_owned();
        let candidate_arg = candidate_path.to_string_lossy().into_owned();
        let plan_arg = plan_path.to_string_lossy().into_owned();
        run([
            "session",
            "create",
            &candidate_arg,
            "--database",
            &database_arg,
            "--idempotency-key",
            "create-cli-3",
            "--json",
        ])
        .unwrap();
        let first = run([
            "graph",
            "plan",
            "session-plan",
            "--base-revision",
            "0",
            "--file",
            &candidate_arg,
            "--output",
            &plan_arg,
            "--database",
            &database_arg,
            "--json",
        ]);
        assert!(first.is_ok(), "graph plan failed: {first:?}");
        let inspected: Value =
            serde_json::from_str(&run(["graph", "inspect", &plan_arg, "--json"]).unwrap()).unwrap();
        assert_eq!(inspected["format"], "audiorouter.graph-plan");
        assert!(run([
            "graph",
            "apply",
            &plan_arg,
            "--idempotency-key",
            "cli-plan-apply",
            "--database",
            &database_arg,
            "--json",
        ])
        .is_ok());
        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_file(candidate_path);
        let _ = std::fs::remove_file(plan_path);
    }

    #[test]
    fn default_mcp_tools_configure_encrypted_network_pairing_and_explain_compatibility() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        let grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
        ]);
        let tool = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            let response = mcp_tool_call(
                plane,
                "paired-network",
                &grant,
                None,
                &json!({"id":1,"params":{"name":name,"arguments":arguments}}),
            );
            assert_eq!(response["result"]["isError"], false, "{response}");
            response
        };
        let recipes = tool(&mut plane, "get_recipes", json!({}));
        assert!(recipes
            .to_string()
            .contains("update AudioRouter on both peers together"));
        assert!(recipes
            .to_string()
            .contains("captured packets cannot play after receiver restart"));
        tool(
            &mut plane,
            "add_tool",
            json!({
                "kind":"networkSend", "name":"Encrypted send",
                "parameters":{"host":"127.0.0.1","port":47777}
            }),
        );
        tool(
            &mut plane,
            "change_settings",
            json!({
                "node":"Encrypted send", "parameters":{"pairingKey":"NETWORK-PAIRING-TEST-KEY"}
            }),
        );
        let saved = plane
            .dispatch(audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(2)),
                method: "sessions.get".into(),
                params: Some(json!({"sessionId":"session-fixture"})),
            })
            .result
            .unwrap();
        let node = saved["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["name"] == "Encrypted send")
            .unwrap();
        assert_eq!(node["parameters"]["pairingKey"], "NETWORK-PAIRING-TEST-KEY");
    }

    #[test]
    fn default_mcp_rename_keeps_mp3_audio_and_its_extension() {
        let root =
            std::env::temp_dir().join(format!("audiorouter-mcp-rename-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("take.mp3");
        let destination = root.join("renamed.mp3");
        std::fs::write(&source, b"audio fixture").unwrap();
        let storage = audiorouter_storage::Storage::open_memory().unwrap();
        storage
            .save_recording(&audiorouter_storage::RecordingRecord {
                id: "take".into(),
                session_id: "session".into(),
                recorder_id: "recorder".into(),
                path: source.to_string_lossy().into_owned(),
                format: "mp3".into(),
                channels: 2,
                sample_rate: 48_000,
                frames: 1,
                file_bytes: 13,
                start_time: "2026-11-03T00:00:00Z".into(),
                state: "completed".into(),
                missing: false,
                title: None,
                artist: None,
                comment: None,
                dither: false,
                conversion: "none".into(),
            })
            .unwrap();
        let mut plane = ControlPlane::with_storage("mcp-rename", storage);
        let grant = audiorouter_control::ClientGrant::with_scopes([
            audiorouter_domain::PermissionScope::Record,
        ]);
        let response = mcp_tool_call(
            &mut plane,
            "mp3-test",
            &grant,
            None,
            &json!({ "id": 1, "params": { "name": "rename_recording", "arguments": {
                "recordingId": "take", "newPath": destination, "idempotencyKey": "rename-mp3"
            } } }),
        );
        assert_ne!(response["result"]["isError"], true, "{response}");
        assert!(!source.exists());
        assert_eq!(std::fs::read(&destination).unwrap(), b"audio fixture");
        std::fs::remove_file(destination).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn default_mcp_tools_recover_after_the_open_session_is_deleted() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session.clone()).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let tool = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            mcp_tool_call(
                plane,
                "deleted-session-test",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        };
        let removed = tool(
            &mut plane,
            "delete_session",
            json!({ "sessionId": session.id }),
        );
        assert_ne!(removed["result"]["isError"], true, "{removed}");
        let summary = tool(&mut plane, "get_session_summary", json!({}));
        assert_eq!(summary["result"]["isError"], true, "{summary}");
        assert!(summary.to_string().contains("no session is active"));
        let created = tool(
            &mut plane,
            "create_session",
            json!({ "name": "Replacement" }),
        );
        assert_ne!(created["result"]["isError"], true, "{created}");
        let summary = tool(&mut plane, "get_session_summary", json!({}));
        assert_ne!(summary["result"]["isError"], true, "{summary}");
        assert!(summary.to_string().contains("Replacement"));
    }

    #[test]
    fn assistant_can_wire_both_output_switch_ports_and_remove_b_only() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Editor);
        let mut next_id = 0;
        let mut tool = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            next_id += 1;
            let response = mcp_tool_call(
                plane,
                "switch-assistant",
                &grant,
                None,
                &json!({"id": next_id, "params": {"name": name, "arguments": arguments}}),
            );
            assert_ne!(response["result"]["isError"], true, "{name}: {response}");
            response["result"]["structuredContent"]["result"].clone()
        };
        tool(
            &mut plane,
            "add_tool",
            json!({"kind": "outputSwitch", "name": "Destinations"}),
        );
        tool(
            &mut plane,
            "add_tool",
            json!({"kind": "mixer", "name": "Both"}),
        );
        for port in ["a", "b"] {
            tool(
                &mut plane,
                "connect_nodes",
                json!({"from": "Destinations", "fromOutput": port, "to": "Both", "toInput": "in"}),
            );
        }
        let summary = tool(&mut plane, "get_session_summary", json!({}));
        for port in ["a", "b"] {
            assert!(summary["connections"]
                .as_array()
                .unwrap()
                .iter()
                .any(|edge| edge["fromOutput"] == port && edge["toInput"] == "in"));
        }
        tool(
            &mut plane,
            "disconnect_nodes",
            json!({"from": "Destinations", "fromOutput": "b", "to": "Both", "toInput": "in"}),
        );
        let summary = tool(&mut plane, "get_session_summary", json!({}));
        assert!(summary["connections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| edge["fromOutput"] == "a"));
        assert!(!summary["connections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| edge["fromOutput"] == "b"));
        let catalog = mcp_listed_tools(false);
        for name in ["connect_nodes", "disconnect_nodes"] {
            let entry = catalog
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            assert!(entry["inputSchema"]["properties"]["fromOutput"].is_object());
            assert!(entry["inputSchema"]["properties"]["toInput"].is_object());
        }
        let recipes = mcp_tool_call(
            &mut plane,
            "switch-assistant",
            &grant,
            None,
            &json!({"id": 100, "params": {"name": "get_recipes", "arguments": {}}}),
        );
        assert!(recipes
            .to_string()
            .contains("Send one source to either of two outputs"));
    }

    /// The play description and recipe 6 told an assistant to call
    /// `control_session action=stop` with no key and no session, which the
    /// schema refused; get_session, export_session and inspect_routes also
    /// demanded a session ID, and inspect_routes a node ID.
    #[test]
    fn default_tools_work_without_keys_or_a_session_id() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let mut call = |name: &str, arguments: Value| {
            mcp_tool_call(
                &mut plane,
                "no-technical-arguments",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        };
        let opened = call("open_session", json!({ "sessionId": "session-fixture" }));
        assert_eq!(opened["result"]["isError"], false, "{opened}");
        let stopped = call("control_session", json!({ "action": "stop" }));
        assert_eq!(stopped["result"]["isError"], false, "{stopped}");
        let session = call("get_session", json!({}));
        assert_eq!(session["result"]["isError"], false, "{session}");
        assert_eq!(
            session["result"]["structuredContent"]["result"]["id"],
            "session-fixture"
        );
        let exported = call("export_session", json!({}));
        assert_eq!(exported["result"]["isError"], false, "{exported}");
        let traced = call("inspect_routes", json!({ "node": "Output" }));
        assert_eq!(traced["result"]["isError"], false, "{traced}");
        let muted = call("set_privacy_mute", json!({ "muted": true }));
        assert_eq!(muted["result"]["isError"], false, "{muted}");
        let unmuted = call("set_privacy_mute", json!({ "muted": false }));
        assert_eq!(unmuted["result"]["isError"], false, "{unmuted}");
        // A network preset path is refused before anything opens it (an SMB
        // connection would offer the user's credentials).
        let unc = call(
            "apply_plugin_preset",
            json!({ "node": "Output", "presetPath": r"\\attacker\share\x.fxp" }),
        );
        assert_eq!(unc["result"]["isError"], true, "{unc}");
        assert_eq!(
            unc["result"]["structuredContent"]["error"]["data"]["code"], "permissionDenied",
            "{unc}"
        );
        // A missing session is a coded notFound, in plain words.
        let missing = call("get_session", json!({ "sessionId": "no-such-session" }));
        assert_eq!(missing["result"]["isError"], true);
        assert_eq!(
            missing["result"]["structuredContent"]["error"]["data"]["code"], "notFound",
            "{missing}"
        );
        assert!(!missing.to_string().contains("SessionNotFound"));
    }

    /// `create_session` creates a session and opens it, and opening needs
    /// `SessionControl` (the Operator role). An Editor used to get the session
    /// created and then `permissionDenied`, leaving a session it could not
    /// open. The tool now refuses before creating it; an Operator still
    /// creates and opens it.
    /// A2 (owner decision 2026-11-27): an Editor renames a session with the
    /// default `rename_session` tool, without a key or a session ID, and
    /// `undo_last_change` restores the old name. An Observer is refused.
    #[test]
    fn rename_session_tool_renames_the_open_session_and_undo_restores_it() {
        use audiorouter_control::{ClientGrant, ClientRole};

        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let session_id = session.id.clone();
        let original = session.name.clone();
        plane.insert_session(session).unwrap();
        let operator = ClientGrant::for_role(ClientRole::Operator);
        let opened = plane.dispatch_authorized_for_client(
            audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(0)),
                method: "sessions.active.set".into(),
                params: Some(json!({ "sessionId": session_id, "idempotencyKey": "open" })),
            },
            "window",
            &operator,
        );
        assert!(opened.result.is_some(), "{opened:?}");
        let name_now = |plane: &ControlPlane| plane.get_session(&session_id).unwrap().name.clone();
        let call = |plane: &mut ControlPlane,
                    client: &str,
                    grant: &ClientGrant,
                    tool: &str,
                    arguments: Value| {
            mcp_tool_call(
                plane,
                client,
                grant,
                None,
                &json!({ "id": 1, "params": { "name": tool, "arguments": arguments } }),
            )
        };

        let observer = ClientGrant::for_role(ClientRole::Observer);
        let refused = call(
            &mut plane,
            "observer",
            &observer,
            "rename_session",
            json!({ "name": "Nope" }),
        );
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        assert_eq!(name_now(&plane), original);

        let editor = ClientGrant::for_role(ClientRole::Editor);
        let renamed = call(
            &mut plane,
            "editor",
            &editor,
            "rename_session",
            json!({ "name": "Podcast night" }),
        );
        assert_eq!(renamed["result"]["isError"], false, "{renamed}");
        assert_eq!(name_now(&plane), "Podcast night");

        let undone = call(
            &mut plane,
            "editor",
            &editor,
            "undo_last_change",
            json!({ "sessionId": session_id.as_str() }),
        );
        assert_eq!(undone["result"]["isError"], false, "{undone}");
        assert_eq!(name_now(&plane), original);
    }

    #[test]
    fn create_session_refuses_an_editor_before_creating_a_session() {
        use audiorouter_control::{ClientGrant, ClientRole};

        let mut plane = ControlPlane::default();
        // The window already has a session open when the assistant arrives.
        let mut existing: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        existing.id = audiorouter_domain::EntityId::new("window-session");
        plane.insert_session(existing).unwrap();
        let operator = ClientGrant::for_role(ClientRole::Operator);
        let opened = plane.dispatch_authorized_for_client(
            audiorouter_protocol::JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(0)),
                method: "sessions.active.set".into(),
                params: Some(json!({
                    "sessionId": "window-session",
                    "idempotencyKey": "window-open"
                })),
            },
            "window",
            &operator,
        );
        assert!(opened.result.is_some(), "{opened:?}");

        let editor = ClientGrant::for_role(ClientRole::Editor);
        let refused = mcp_tool_call(
            &mut plane,
            "editor",
            &editor,
            None,
            &json!({
                "id": 1,
                "params": { "name": "create_session", "arguments": { "name": "Editor session" } }
            }),
        );
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let text = refused["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Operator role"), "{text}");
        let listed = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "sessions.list".into(),
            params: None,
        });
        let listed = listed.result.unwrap();
        assert!(
            !listed.to_string().contains("Editor session"),
            "the refused call must not leave a session behind: {listed}"
        );

        let created = mcp_tool_call(
            &mut plane,
            "operator",
            &operator,
            None,
            &json!({
                "id": 3,
                "params": { "name": "create_session", "arguments": { "name": "Operator session" } }
            }),
        );
        assert_eq!(created["result"]["isError"], false, "{created}");
        let active = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(4)),
            method: "sessions.active.get".into(),
            params: None,
        });
        assert_eq!(
            active.result.unwrap()["sessionId"],
            created["result"]["structuredContent"]["result"]["sessionId"],
            "an Operator's new session is opened"
        );
    }

    /// The network recipe was numbered 8 (a second 8, printed after 13).
    #[test]
    fn recipes_are_numbered_once_each_in_order() {
        let mut plane = ControlPlane::default();
        let grant = audiorouter_control::ClientGrant::read_only();
        let recipes = mcp_tool_call(
            &mut plane,
            "recipes",
            &grant,
            None,
            &json!({"id": 1, "params": {"name": "get_recipes", "arguments": {}}}),
        );
        let text = recipes["result"]["content"][0]["text"].as_str().unwrap();
        let numbers = text
            .lines()
            .filter_map(|line| {
                line.split_once(". ")
                    .and_then(|(n, _)| n.parse::<u32>().ok())
            })
            .collect::<Vec<_>>();
        assert_eq!(numbers, (1..=16).collect::<Vec<_>>(), "{text}");
    }

    #[test]
    fn assistant_tools_configure_a_route_by_name_without_technical_arguments() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        use audiorouter_domain::PermissionScope;
        let grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
        ]);
        let mut next_id = 100;
        let mut tool = |plane: &mut ControlPlane, name: &str, arguments: Value| {
            next_id += 1;
            let response = mcp_tool_call(
                plane,
                "assistant",
                &grant,
                None,
                &json!({ "id": next_id, "params": { "name": name, "arguments": arguments } }),
            );
            let text = response["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            (
                response["result"]["isError"] == true,
                response["result"]["structuredContent"]["result"].clone(),
                text,
            )
        };
        // Discovery: recipes, plain summary, catalog.
        let (error, _, recipes) = tool(&mut plane, "get_recipes", json!({}));
        assert!(!error && recipes.contains("Lower game or music while the user talks"));
        let (error, summary, _) = tool(&mut plane, "get_session_summary", json!({}));
        assert!(!error, "{summary}");
        assert_eq!(summary["sessionId"], "session-fixture");
        let (_, kinds, _) = tool(&mut plane, "list_tool_kinds", json!({}));
        assert!(kinds
            .as_array()
            .unwrap()
            .iter()
            .any(|kind| kind["kind"] == "gate"));
        // Build: no idempotency keys, names instead of IDs.
        let (error, added, text) = tool(
            &mut plane,
            "add_tool",
            json!({ "kind": "gate", "between": { "from": "Input", "to": "Output" }, "name": "Noise gate" }),
        );
        assert!(!error, "{text}");
        assert_eq!(added["name"], "Noise gate");
        let (stale, _, _) = tool(
            &mut plane,
            "change_settings",
            json!({ "node": "noise gate", "baseRevision": 0, "parameters": { "thresholdDb": -42.0 } }),
        );
        assert!(stale, "a stale adjustment must be refused");
        let (error, _, text) = tool(
            &mut plane,
            "change_settings",
            json!({ "node": "noise gate", "parameters": { "thresholdDb": -40.0 } }),
        );
        assert!(!error, "{text}");
        let (error, toggled, _) = tool(
            &mut plane,
            "toggle_setting",
            json!({ "node": "Noise gate", "target": "bypass" }),
        );
        assert!(!error && toggled["value"] == true);
        let (error, _, text) = tool(
            &mut plane,
            "disconnect_nodes",
            json!({ "from": "Noise gate", "to": "Output" }),
        );
        assert!(!error, "{text}");
        let (error, _, text) = tool(
            &mut plane,
            "connect_nodes",
            json!({ "from": "Noise gate", "to": "Output" }),
        );
        assert!(!error, "{text}");
        let (error, levels, _) = tool(&mut plane, "get_levels", json!({}));
        assert!(!error && levels["playing"] == false);
        let (error, muted, _) = tool(&mut plane, "toggle_mic_mute", json!({}));
        assert!(!error && muted["muted"].is_boolean());
        let gate = plane
            .get_session(&audiorouter_domain::EntityId::new("session-fixture"))
            .unwrap()
            .nodes
            .iter()
            .find(|node| node.name == "Noise gate")
            .cloned()
            .unwrap();
        assert_eq!(gate.parameters["thresholdDb"], json!(-40.0));
        assert!(gate.bypass);
        // Problems come back as readable tool errors, not protocol failures.
        let (error, _, text) = tool(
            &mut plane,
            "change_settings",
            json!({ "node": "Noise gate", "parameters": { "thresholdDb": 50.0 } }),
        );
        assert!(error, "out-of-range value must be refused: {text}");
        let (error, _, text) = tool(
            &mut plane,
            "change_settings",
            json!({ "node": "Guitar", "parameters": {} }),
        );
        assert!(error && text.contains("no node named"), "{text}");
        // Play opens devices: refused without the device-administration grant.
        let (error, _, _) = tool(&mut plane, "play", json!({}));
        assert!(error);
        // A brand-new setup by name: created, opened, and built by name.
        let (error, _, text) = tool(&mut plane, "create_session", json!({ "name": "Podcast" }));
        assert!(!error, "{text}");
        let (_, summary, _) = tool(&mut plane, "get_session_summary", json!({}));
        assert_eq!(summary["name"], "Podcast");
        let podcast = summary["sessionId"].as_str().unwrap().to_owned();
        for (kind, name) in [("testSignal", "Host"), ("recorder", "Podcast recorder")] {
            let (error, _, text) = tool(
                &mut plane,
                "add_tool",
                json!({ "kind": kind, "name": name }),
            );
            assert!(!error, "{text}");
        }
        let (error, _, text) = tool(
            &mut plane,
            "connect_nodes",
            json!({ "from": "Host", "to": "Podcast recorder" }),
        );
        assert!(!error, "{text}");
        let (_, sessions, _) = tool(&mut plane, "list_sessions", json!({}));
        assert!(sessions.to_string().contains(&podcast));
        let (error, _, text) = tool(
            &mut plane,
            "open_session",
            json!({ "sessionId": "session-fixture" }),
        );
        assert!(!error, "{text}");
        let (_, summary, _) = tool(&mut plane, "get_session_summary", json!({}));
        assert_eq!(summary["sessionId"], "session-fixture");
        // Every assistant tool is listed with a description.
        let names = mcp_tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        for name in [
            "get_recipes",
            "get_session_summary",
            "list_tool_kinds",
            "add_tool",
            "remove_tool",
            "connect_nodes",
            "disconnect_nodes",
            "change_settings",
            "toggle_setting",
            "play",
            "toggle_play",
            "toggle_mic_mute",
            "get_levels",
            "start_recording",
            "stop_recording",
        ] {
            assert!(
                names.iter().any(|candidate| candidate == name),
                "{name} is listed"
            );
        }
    }

    /// An assistant reaches goals, presets and saved versions with default tools,
    /// and an Observer may read them but not change anything.
    #[test]
    fn goals_presets_and_saved_versions_work_through_default_tools() {
        fn call(
            plane: &mut ControlPlane,
            grant: &audiorouter_control::ClientGrant,
            name: &str,
            arguments: Value,
        ) -> Value {
            assert!(is_default_mcp_tool(name), "{name} must be a default tool");
            mcp_tool_call(
                plane,
                "mcp-test",
                grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        }
        fn payload(response: &Value) -> Value {
            assert_eq!(response["result"]["isError"], false, "{response}");
            response["result"]["structuredContent"]["result"].clone()
        }
        let mut plane = ControlPlane::default();
        let editor =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let observer = audiorouter_control::ClientGrant::read_only();

        let goals = payload(&call(&mut plane, &observer, "list_goals", json!({})));
        assert!(goals["goals"].as_array().unwrap().len() >= 6);
        let refused = call(
            &mut plane,
            &observer,
            "start_from_goal",
            json!({ "goal": "clean-mic" }),
        );
        assert!(refused["result"]["structuredContent"]["error"].is_object());

        let made = payload(&call(
            &mut plane,
            &editor,
            "start_from_goal",
            json!({ "goal": "clean-mic" }),
        ));
        assert_eq!(made["state"], "stopped");
        assert!(made["stillToChoose"]
            .to_string()
            .contains("your microphone"));
        let id = made["session"]["id"].as_str().unwrap().to_owned();
        let active = plane.dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.active.get".into(),
            params: None,
        });
        assert_eq!(
            active.result.unwrap()["sessionId"],
            id.as_str(),
            "the new session is opened"
        );

        let saved = payload(&call(
            &mut plane,
            &editor,
            "save_my_preset",
            json!({ "kind": "gain", "name": "Quiet", "parameters": { "gainDb": -6.0 } }),
        ));
        let preset = saved["preset"]["id"].clone();
        let listed = payload(&call(
            &mut plane,
            &observer,
            "list_my_presets",
            json!({ "kind": "gain" }),
        ));
        assert_eq!(listed["items"][0]["name"], "Quiet");
        let deleted = payload(&call(
            &mut plane,
            &editor,
            "delete_my_preset",
            json!({ "id": preset }),
        ));
        assert_eq!(deleted["deleted"], true);

        let versions = payload(&call(
            &mut plane,
            &observer,
            "list_saved_versions",
            json!({}),
        ));
        assert!(versions["items"].is_array());
        let added = call(
            &mut plane,
            &editor,
            "add_tool",
            json!({ "kind": "meter", "name": "Level" }),
        );
        assert_eq!(added["result"]["isError"], false, "{added}");
        let versions = payload(&call(
            &mut plane,
            &observer,
            "list_saved_versions",
            json!({}),
        ));
        let first = versions["items"].as_array().unwrap().last().unwrap()["revision"].clone();
        let back = call(
            &mut plane,
            &editor,
            "go_back_to_version",
            json!({ "revision": first }),
        );
        assert_eq!(back["result"]["isError"], false, "{back}");
    }

    #[test]
    fn retrying_an_undo_with_the_same_key_explains_itself() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let id = session.id.as_str().to_owned();
        plane.insert_session(session).unwrap();
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let mut call = |name: &str, arguments: Value| {
            mcp_tool_call(
                &mut plane,
                "mcp-undo",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        };
        for index in 0..2 {
            let added = call(
                "add_tool",
                json!({ "sessionId": id, "kind": "meter", "name": format!("Level {index}") }),
            );
            assert_eq!(added["result"]["isError"], false, "{added}");
        }
        let first = call(
            "undo_last_change",
            json!({ "sessionId": id, "idempotencyKey": "undo-1" }),
        );
        assert_eq!(first["result"]["isError"], false, "{first}");
        let retry = call(
            "undo_last_change",
            json!({ "sessionId": id, "idempotencyKey": "undo-1" }),
        );
        assert_eq!(retry["result"]["isError"], true, "{retry}");
        let text = retry["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("already used"), "{text}");
        assert!(!text.contains("idempotencyConflict"), "{text}");
    }

    #[test]
    fn mcp_session_creation_is_safe_to_retry_with_the_same_key() {
        // Each call used to make up a new session ID, so a retry with the
        // same key was refused as "already used for a different request".
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        // Operator: create_session also opens the new session, which needs
        // the session-control scope an Editor does not have.
        let grant =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let mut call = |name: &str, arguments: Value| {
            mcp_tool_call(
                &mut plane,
                "mcp-retry",
                &grant,
                None,
                &json!({ "id": 1, "params": { "name": name, "arguments": arguments } }),
            )
        };
        for (name, arguments) in [
            (
                "create_session",
                json!({ "name": "Retry me", "idempotencyKey": "retry-create" }),
            ),
            (
                "duplicate_session",
                json!({ "sessionId": "session-fixture", "name": "Retry copy", "idempotencyKey": "retry-copy" }),
            ),
        ] {
            let first = call(name, arguments.clone());
            assert_eq!(first["result"]["isError"], false, "{name}: {first}");
            let retry = call(name, arguments);
            assert_eq!(retry["result"]["isError"], false, "{name} retry: {retry}");
        }
        let listed = call("list_sessions", json!({}));
        let sessions = listed["result"]["structuredContent"]["result"]["items"]
            .as_array()
            .unwrap_or_else(|| panic!("{listed}"))
            .clone();
        for title in ["Retry me", "Retry copy"] {
            assert_eq!(
                sessions
                    .iter()
                    .filter(|session| session["name"] == title)
                    .count(),
                1,
                "{title}: {sessions:?}"
            );
        }
        assert_eq!(
            mcp_session_id_for_key("a", "retry-create"),
            mcp_session_id_for_key("a", "retry-create")
        );
        assert_ne!(
            mcp_session_id_for_key("a", "retry-create"),
            mcp_session_id_for_key("a", "retry-copy")
        );
        // Keys are per client in the backend, so the IDs are too.
        assert_ne!(
            mcp_session_id_for_key("a", "create-1"),
            mcp_session_id_for_key("b", "create-1")
        );
        assert_ne!(
            mcp_session_id_for_key("ab", "c"),
            mcp_session_id_for_key("a", "bc")
        );
    }

    #[test]
    fn mcp_tools_use_the_authorized_control_dispatcher() {
        let mut plane = ControlPlane::default();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        let grant = audiorouter_control::ClientGrant::read_only();
        let response = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 7,
                "params": {
                    "name": "get_session",
                    "arguments": { "sessionId": "session-fixture" }
                }
            }),
        );
        assert_eq!(response["result"]["isError"], false);
        let content = response["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(content).unwrap();
        // The model sees the result alone; the backend envelope stays out.
        assert_eq!(response["id"], 7);
        assert_eq!(payload, response["result"]["structuredContent"]);
        assert!(payload.get("jsonrpc").is_none() && payload.get("id").is_none());
        assert_eq!(payload["result"]["id"], "session-fixture");
        let routes = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 17,
                "params": { "name": "list_virtual_routes", "arguments": {} }
            }),
        );
        assert_eq!(routes["result"]["isError"], false);
        let routes_text = routes["result"]["content"][0]["text"].as_str().unwrap();
        let routes_payload: Value = serde_json::from_str(routes_text).unwrap();
        assert_eq!(
            routes_payload["result"],
            json!({ "revision": 0, "routes": [] })
        );
        let denied_route_replace = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 18,
                "params": {
                    "name": "replace_virtual_routes",
                    "arguments": { "baseRevision": 0, "routes": [], "idempotencyKey": "mcp-routes-1" }
                }
            }),
        );
        assert_eq!(denied_route_replace["result"]["isError"], true);
        assert_eq!(
            denied_route_replace["result"]["structuredContent"]["error"]["data"]["code"],
            "permissionDenied"
        );
        let denied_virtual_device = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 19,
                "params": {
                    "name": "provision_virtual_device",
                    "arguments": {
                        "busId": "voice-bus",
                        "instanceId": "mcp-instance",
                        "idempotencyKey": "mcp-device-1"
                    }
                }
            }),
        );
        assert_eq!(denied_virtual_device["result"]["isError"], true);
        assert_eq!(
            denied_virtual_device["result"]["structuredContent"]["error"]["data"]["code"],
            "permissionDenied"
        );
        let denied_generic = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 8,
                "params": {
                    "name": "call_api",
                    "arguments": {
                        "method": "clients.authorize",
                        "params": {
                            "clientId": "attempted-escalation",
                            "role": "operator",
                            "idempotencyKey": "attempted-escalation-1"
                        }
                    }
                }
            }),
        );
        assert_eq!(denied_generic["result"]["isError"], true);
        assert_eq!(
            denied_generic["result"]["structuredContent"]["error"]["data"]["code"],
            "permissionDenied"
        );
        let denied_resource = mcp_resource_read(
            &mut plane,
            "mcp-test",
            &audiorouter_control::ClientGrant::with_scopes([]),
            None,
            &json!({
                "id": 16,
                "params": { "uri": "audiorouter://sessions" }
            }),
        );
        let denied_resource_text = denied_resource["result"]["contents"][0]["text"]
            .as_str()
            .unwrap();
        let denied_resource_payload: Value = serde_json::from_str(denied_resource_text).unwrap();
        assert_eq!(
            denied_resource_payload["error"]["data"]["code"],
            "permissionDenied"
        );
        let startup = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 9,
                "params": { "name": "get_startup", "arguments": {} }
            }),
        );
        assert_eq!(startup["result"]["isError"], false);
        let startup_content = startup["result"]["content"][0]["text"].as_str().unwrap();
        let startup_payload: Value = serde_json::from_str(startup_content).unwrap();
        assert_eq!(startup_payload["result"]["registration"], "unavailable");
        let startup_grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::StartupWrite,
        ]);
        let startup_plan = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &startup_grant,
            None,
            &json!({
                "id": 13,
                "params": { "name": "plan_startup", "arguments": { "enabled": true } }
            }),
        );
        assert_eq!(startup_plan["result"]["isError"], false);
        let startup_content = startup_plan["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let startup_plan_payload: Value = serde_json::from_str(startup_content).unwrap();
        let startup_plan_id = startup_plan_payload["result"]["planId"].as_str().unwrap();
        let startup_apply = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &startup_grant,
            None,
            &json!({
                "id": 14,
                "params": {
                    "name": "apply_startup",
                    "arguments": { "planId": startup_plan_id, "idempotencyKey": "mcp-startup-1" }
                }
            }),
        );
        assert_eq!(startup_apply["result"]["isError"], false);
        let startup_apply_content = startup_apply["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let startup_apply_payload: Value = serde_json::from_str(startup_apply_content).unwrap();
        assert_eq!(startup_apply_payload["result"]["state"], "unavailable");
        let recording_grant = audiorouter_control::ClientGrant::with_scopes([
            PermissionScope::Read,
            PermissionScope::Record,
        ]);
        let recorder = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &recording_grant,
            None,
            &json!({
                "id": 15,
                "params": {
                    "name": "control_recorder",
                    "arguments": {
                        "sessionId": "session-fixture",
                        "action": "arm",
                        "idempotencyKey": "mcp-recorder-arm-1"
                    }
                }
            }),
        );
        assert_eq!(recorder["result"]["isError"], false);
        let recorder_content = recorder["result"]["content"][0]["text"].as_str().unwrap();
        let recorder_payload: Value = serde_json::from_str(recorder_content).unwrap();
        assert_eq!(recorder_payload["result"]["state"], "armed");
        let live_recorders = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &recording_grant,
            None,
            &json!({
                "id": 16,
                "params": {
                    "name": "list_live_recorders",
                    "arguments": {}
                }
            }),
        );
        assert_eq!(live_recorders["result"]["isError"], false);
        let live_content = live_recorders["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let live_payload: Value = serde_json::from_str(live_content).unwrap();
        assert_eq!(
            live_payload["result"][0],
            json!({ "sessionId": "session-fixture", "state": "armed", "lastFrame": null })
        );
        let recovery = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 10,
                "params": {
                    "name": "get_recording_recovery",
                    "arguments": { "recordingId": "missing" }
                }
            }),
        );
        assert_eq!(recovery["result"]["isError"], true);
        let recovery_content = recovery["result"]["content"][0]["text"].as_str().unwrap();
        let recovery_payload: Value = serde_json::from_str(recovery_content).unwrap();
        assert!(recovery_payload["error"].is_object());
        let operator =
            audiorouter_control::ClientGrant::for_role(audiorouter_control::ClientRole::Operator);
        let cleared = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &operator,
            None,
            &json!({
                "id": 11,
                "params": { "name": "clear_recovery_safe_mode", "arguments": { "idempotencyKey": "mcp-clear-1" } }
            }),
        );
        assert_eq!(cleared["result"]["isError"], false);
        let denied_clear = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 12,
                "params": { "name": "clear_recovery_safe_mode", "arguments": { "idempotencyKey": "mcp-clear-2" } }
            }),
        );
        assert_eq!(denied_clear["result"]["isError"], true);
        let transition = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &operator,
            None,
            &json!({
                "id": 13,
                "params": { "name": "os_transition", "arguments": { "transition": "lock", "idempotencyKey": "mcp-os-lock-1" } }
            }),
        );
        assert_eq!(transition["result"]["isError"], false);
        let transition_content = transition["result"]["content"][0]["text"].as_str().unwrap();
        let transition_payload: Value = serde_json::from_str(transition_content).unwrap();
        assert_eq!(transition_payload["result"]["transition"], "lock");
        assert_eq!(mcp_tools().as_array().unwrap().len(), 109);
        // The default list is the task-level subset; every default name is a
        // real tool and every tool the recipes mention is in it.
        let all = mcp_tools();
        let all_names = all
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();
        for name in DEFAULT_MCP_TOOLS {
            assert!(all_names.contains(name), "unknown default tool {name}");
        }
        assert_eq!(
            mcp_listed_tools(false).as_array().unwrap().len(),
            DEFAULT_MCP_TOOLS.len()
        );
        assert_eq!(mcp_listed_tools(true), all);
        for name in all_names.iter().filter(|name| MCP_RECIPES.contains(**name)) {
            assert!(
                is_default_mcp_tool(name),
                "recipes use advanced tool {name}"
            );
        }
        assert!(!is_default_mcp_tool("pump_native_multi_inputs"));
        assert!(!is_default_mcp_tool("call_api"));
        let tools = mcp_tools();
        let multi_input = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "prepare_native_multi_inputs")
            .unwrap();
        assert_eq!(
            multi_input["inputSchema"]["properties"]["sources"]["minItems"],
            2
        );
        assert_eq!(
            multi_input["inputSchema"]["properties"]["sources"]["maxItems"],
            8
        );
        assert_eq!(
            multi_input["inputSchema"]["properties"]["sources"]["items"]["oneOf"][0]["properties"]
                ["endpointId"]["maxLength"],
            audiorouter_control::MAX_CONTROL_STRING_BYTES
        );
        assert_eq!(
            multi_input["inputSchema"]["properties"]["sessionId"]["maxLength"],
            audiorouter_domain::MAX_ENTITY_ID_BYTES
        );
        let branch_binding = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "bind_native_multi_input_branches")
            .unwrap();
        assert_eq!(
            branch_binding["inputSchema"]["properties"]["branchNodeIds"]["maxItems"],
            8
        );
        let multi_pump = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "pump_native_multi_inputs")
            .unwrap();
        assert_eq!(
            multi_pump["inputSchema"]["properties"]["maxPackets"]["maximum"],
            64
        );
        let render_source_pump = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "pump_native_render_source")
            .unwrap();
        assert_eq!(
            render_source_pump["inputSchema"]["properties"]["sessionId"]["maxLength"],
            audiorouter_domain::MAX_ENTITY_ID_BYTES
        );
        let native_bridge = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "prepare_native_bridge")
            .unwrap();
        assert_eq!(
            native_bridge["inputSchema"]["properties"]["leaseMs"]["maximum"],
            audiorouter_protocol::MAX_AUDIO_BRIDGE_LEASE_MS
        );
        assert_eq!(
            native_bridge["inputSchema"]["properties"]["busId"]["maxLength"],
            audiorouter_domain::MAX_ENTITY_ID_BYTES
        );
        let detached_bridge = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "detach_native_bridge")
            .unwrap();
        assert_eq!(
            detached_bridge["inputSchema"]["properties"]["busId"]["maxLength"],
            audiorouter_domain::MAX_ENTITY_ID_BYTES
        );
        let create_recorder = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "create_recorder")
            .unwrap();
        assert!(create_recorder["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|field| field == "queueCapacity"));
        assert_eq!(
            create_recorder["inputSchema"]["properties"]["queueCapacity"]["maximum"],
            2048
        );
        let list_recordings = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "list_recordings")
            .unwrap();
        assert_eq!(
            list_recordings["inputSchema"]["properties"]["limit"]["maximum"],
            500
        );
        assert_eq!(
            list_recordings["inputSchema"]["properties"]["cursor"]["type"],
            json!(["string", "null"])
        );
        let cancel_operation = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "cancel_operation")
            .unwrap();
        assert_eq!(
            cancel_operation["inputSchema"]["properties"]["idempotencyKey"]["minLength"],
            1
        );
        // A default tool: the key is generated when omitted.
        assert_eq!(
            cancel_operation["inputSchema"]["required"],
            json!(["operationId"])
        );
        for (name, read_only, destructive, idempotent) in [
            ("get_session", true, false, true),
            ("list_virtual_routes", true, false, true),
            ("replace_virtual_routes", false, true, true),
            ("plan_graph_change", true, false, true),
            ("apply_graph_change", false, false, true),
            ("remove_recording_entry", false, true, true),
            ("provision_virtual_device", false, false, true),
            ("remove_virtual_device", false, true, true),
            ("prepare_native_outputs", false, false, true),
            ("prepare_native_multi_inputs", false, false, true),
            ("pump_native_multi_inputs", false, false, true),
            ("bind_native_multi_input_branches", false, false, true),
            ("prepare_native_bridge", false, false, true),
            ("detach_native_bridge", false, false, true),
            ("heartbeat_native_bridges", false, false, true),
            ("pump_native_render_source", false, false, true),
            ("reveal_recording", false, false, false),
            ("call_api", false, true, false),
            ("os_transition", false, false, true),
            // Plain reads used to ask the user for confirmation, and toggles
            // and creations claimed a repeat was harmless.
            ("get_session_summary", true, false, true),
            ("list_sessions", true, false, true),
            ("get_levels", true, false, true),
            ("get_recipes", true, false, true),
            ("toggle_play", false, false, false),
            ("toggle_mic_mute", false, false, false),
            ("toggle_setting", false, false, false),
            ("create_session", false, false, false),
            ("add_tool", false, false, false),
            ("delete_my_preset", false, true, true),
        ] {
            let tool = tools
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap();
            assert_eq!(
                tool["annotations"],
                json!({
                    "readOnlyHint": read_only,
                    "destructiveHint": destructive,
                    "idempotentHint": idempotent,
                    "openWorldHint": false
                }),
                "{name} annotations"
            );
        }
        for (name, required) in [
            ("apply_startup", json!(["planId", "idempotencyKey"])),
            ("retry_plugins", json!(["directory", "idempotencyKey"])),
            ("apply_virtual_device", json!(["planId", "idempotencyKey"])),
            (
                "provision_virtual_device",
                json!(["busId", "instanceId", "idempotencyKey"]),
            ),
            ("remove_virtual_device", json!(["busId", "idempotencyKey"])),
            (
                "replace_virtual_routes",
                json!(["baseRevision", "routes", "idempotencyKey"]),
            ),
            // Default tools generate a missing key and default the session.
            ("commit_session_import", json!(["planId"])),
            ("get_session", json!([])),
            ("export_session", json!([])),
            ("inspect_routes", json!(["node"])),
            ("arm_recorder", json!(["sessionId", "idempotencyKey"])),
            (
                "start_recorder",
                json!(["sessionId", "frame", "idempotencyKey"]),
            ),
            (
                "pause_recorder",
                json!(["sessionId", "frame", "idempotencyKey"]),
            ),
            (
                "resume_recorder",
                json!(["sessionId", "frame", "idempotencyKey"]),
            ),
            (
                "split_recorder",
                json!(["sessionId", "frame", "idempotencyKey"]),
            ),
            (
                "stop_recorder",
                json!(["sessionId", "frame", "idempotencyKey"]),
            ),
            ("start_recording", json!(["node"])),
            ("stop_recording", json!(["node"])),
            ("set_recording_metadata", json!(["recordingId"])),
            ("rename_recording", json!(["recordingId", "newPath"])),
            (
                "remove_recording_entry",
                json!(["recordingId", "idempotencyKey"]),
            ),
            ("set_privacy_mute", json!(["muted"])),
            ("clear_recovery_safe_mode", json!(["idempotencyKey"])),
            ("control_session", json!(["action"])),
            ("os_transition", json!(["transition", "idempotencyKey"])),
            (
                "apply_graph_change",
                json!(["planId", "baseRevision", "idempotencyKey"]),
            ),
            ("plan_virtual_device_change", json!(["operation"])),
            (
                "apply_virtual_device_change",
                json!(["planId", "idempotencyKey"]),
            ),
            (
                "control_recorder",
                json!(["sessionId", "action", "idempotencyKey"]),
            ),
        ] {
            let tool = tools
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["name"] == name)
                .unwrap_or_else(|| panic!("missing MCP tool {name}"));
            assert_eq!(tool["inputSchema"]["required"], required, "{name}");
        }
        let recycle_recording = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "recycle_recording")
            .unwrap();
        assert_eq!(
            recycle_recording["inputSchema"]["required"],
            json!(["recordingId"])
        );
        assert_eq!(mcp_resources().as_array().unwrap().len(), 5);
        let denied = mcp_tool_call(
            &mut plane,
            "mcp-test",
            &grant,
            None,
            &json!({
                "id": 8,
                "params": {
                    "name": "plan_graph_change",
                    "arguments": { "sessionId": "session-fixture", "baseRevision": 0, "candidate": {} }
                }
            }),
        );
        assert_eq!(denied["result"]["isError"], true);
    }

    #[test]
    fn mcp_create_recorder_uses_the_authorized_recording_path() {
        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(format!("audiorouter-mcp-recording-root-{suffix}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let storage = Storage::open_memory().unwrap();
        storage.save_recording_root(&root).unwrap();
        let mut plane = ControlPlane::with_storage("mcp-create", storage);
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        plane.insert_session(session).unwrap();
        let grant = audiorouter_control::ClientGrant::with_scopes([PermissionScope::Record]);
        let response = mcp_tool_call(
            &mut plane,
            "mcp-create-test",
            &grant,
            None,
            &json!({
                "id": 1,
                "params": {
                    "name": "create_recorder",
                    "arguments": {
                        "sessionId": "session-fixture",
                        "recorderId": "mcp-recorder",
                        "format": "wavPcm16",
                        "sequence": 0,
                        "channels": 1,
                        "sampleRate": 48000,
                        "queueCapacity": 8,
                        "maximumChunksPerPass": 1,
                        "idempotencyKey": "mcp-create-1"
                    }
                }
            }),
        );
        assert_eq!(response["result"]["isError"], false);
        let content = response["result"]["content"][0]["text"].as_str().unwrap();
        let payload: Value = serde_json::from_str(content).unwrap();
        assert_eq!(payload["result"]["state"], "idle");
        assert_eq!(payload["result"]["armed"], false);
        assert_eq!(payload["result"]["format"], "wavPcm16");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recorder_commands_use_database_backed_control_dispatch() {
        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let database =
            std::env::temp_dir().join(format!("audiorouter-cli-recorder-{suffix}.sqlite"));
        let recording_root =
            std::env::temp_dir().join(format!("audiorouter-cli-recording-root-{suffix}"));
        let _ = std::fs::remove_file(&database);
        let _ = std::fs::remove_dir_all(&recording_root);
        std::fs::create_dir_all(&recording_root).unwrap();
        let session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        let storage = Storage::open(&database).unwrap();
        storage.save_recording_root(&recording_root).unwrap();
        storage.save_session(&session).unwrap();
        let database_arg = database.to_string_lossy().into_owned();
        let created: Value = serde_json::from_str(
            &run([
                "recorder",
                "create",
                "session-fixture",
                "cli-recorder",
                "--format",
                "wavPcm16",
                "--channels",
                "1",
                "--sample-rate",
                "48000",
                "--database",
                &database_arg,
                "--idempotency-key",
                "create-cli",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(created["state"], "idle");
        assert_eq!(created["armed"], false);
        assert_eq!(created["format"], "wavPcm16");
        assert_eq!(std::fs::read_dir(&recording_root).unwrap().count(), 1);
        let armed: Value = serde_json::from_str(
            &run([
                "recorder",
                "arm",
                "session-fixture",
                "--database",
                &database_arg,
                "--idempotency-key",
                "arm-cli",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(armed["state"], "armed");
        let started: Value = serde_json::from_str(
            &run([
                "recorder",
                "start",
                "session-fixture",
                "128",
                "--database",
                &database_arg,
                "--idempotency-key",
                "start-cli",
                "--json",
            ])
            .unwrap(),
        )
        .unwrap();
        assert_eq!(started["state"], "recording");
        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_dir_all(recording_root);
    }

    fn unique_probe_pipe(label: &str) -> String {
        format!(
            r"\\.\pipe\audiorouter-cli-probe-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    }

    /// A busy backend (every server instance serving another client, as
    /// during a long bundle export) still owns its pipe. The probe used to
    /// send a request and read any failure, including the busy-pipe timeout,
    /// as "the app is not running", so `mcp serve` opened the app's own
    /// database beside it.
    #[cfg(windows)]
    #[test]
    fn a_busy_pipe_counts_as_a_running_app() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};

        let name = unique_probe_pipe("busy");
        let frame = audiorouter_protocol::encode_frame(&json!({ "ok": true })).unwrap();
        let release = Arc::new(Mutex::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let entered = Arc::new(AtomicUsize::new(0));
        let instances = audiorouter_transport::SERVER_PIPE_INSTANCES as usize;
        for _ in 0..instances {
            let (name, release, stop, entered, frame) = (
                name.clone(),
                release.clone(),
                stop.clone(),
                entered.clone(),
                frame.clone(),
            );
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let _ = audiorouter_transport::serve_once_with_client(&name, |_, _| {
                        entered.fetch_add(1, Ordering::AcqRel);
                        while !*release.lock().unwrap() {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                        Ok(frame.clone())
                    });
                }
            });
        }
        let holders: Vec<_> = (0..instances)
            .map(|_| {
                let (name, frame) = (name.clone(), frame.clone());
                std::thread::spawn(move || {
                    audiorouter_transport::round_trip(&name, &frame).unwrap();
                })
            })
            .collect();
        let started = std::time::Instant::now();
        while entered.load(Ordering::Acquire) < instances {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "the holders did not occupy every instance"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        let busy_probe = std::time::Instant::now();
        let state = app_pipe_state(&name);
        let busy_probe = busy_probe.elapsed();

        *release.lock().unwrap() = true;
        for holder in holders {
            holder.join().unwrap();
        }
        stop.store(true, Ordering::Release);
        for _ in 0..instances {
            let _ = audiorouter_transport::send_oneway(&name, &0_u32.to_le_bytes());
        }
        assert!(
            matches!(state, AppPipeState::Owned),
            "a busy pipe must count as a running app: {state:?}"
        );
        assert!(
            busy_probe < std::time::Duration::from_secs(1),
            "the probe waited {busy_probe:?} on a busy pipe"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_pipe_is_not_a_running_app() {
        let state = app_pipe_state(&unique_probe_pipe("missing"));
        assert!(matches!(state, AppPipeState::Missing), "{state:?}");
    }

    /// A pipe the probe could not examine (here a name Windows refuses) keeps
    /// its reason. The old boolean dropped it, so `mcp serve` either reported
    /// a closed app or opened the app's own database beside it.
    #[test]
    fn a_pipe_that_cannot_be_examined_keeps_its_reason() {
        match app_pipe_state("not-a-pipe-name") {
            AppPipeState::Unreadable(reason) => assert!(!reason.is_empty(), "{reason}"),
            other => panic!("expected an unreadable pipe, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_pipe_with_a_free_instance_counts_as_a_running_app() {
        let name = unique_probe_pipe("free");
        let server = {
            let name = name.clone();
            std::thread::spawn(move || {
                // One client arrives (the probe, which leaves without a
                // request) and then the wake-up below.
                for _ in 0..2 {
                    let _ = audiorouter_transport::serve_once_with_client(&name, |_, _| {
                        Err(audiorouter_transport::TransportError::Protocol(
                            "done".into(),
                        ))
                    });
                }
            })
        };
        // The probe waits only briefly for a pipe that does not exist yet, so
        // wait for the server to create it.
        let started = std::time::Instant::now();
        while !matches!(app_pipe_state(&name), AppPipeState::Owned) {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(10),
                "the probe never saw the pipe"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // Wake the server's second wait so its thread ends; it is not joined,
        // so a slow wake-up cannot hang the test.
        let _ = audiorouter_transport::send_oneway(&name, &0_u32.to_le_bytes());
        drop(server);
    }
}

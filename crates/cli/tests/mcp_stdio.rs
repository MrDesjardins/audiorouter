use audiorouter_control::{ClientRole, ControlPlane};
use audiorouter_protocol::{decode_frame, encode_frame, JsonRpcRequest, JsonRpcResponse};
use audiorouter_storage::Storage;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn cli_path() -> String {
    std::env::var("CARGO_BIN_EXE_audiorouter").unwrap_or_else(|_| {
        let test_exe = std::env::current_exe().expect("integration test path");
        test_exe
            .parent()
            .and_then(|deps| deps.parent())
            .expect("Cargo target directory")
            .join(if cfg!(windows) {
                "audiorouter-cli.exe"
            } else {
                "audiorouter-cli"
            })
            .to_string_lossy()
            .into_owned()
    })
}

fn assert_advanced_tool_catalog(tools: &Value) {
    let tools = tools.as_array().expect("tool catalogue array");
    let names = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(names.len(), tools.len(), "tool names must be unique");
    for name in [
        "get_recipes",
        "list_sessions",
        "play_notes",
        "add_plugin_sidechain_port",
        "remove_plugin_sidechain_port",
        "call_api",
    ] {
        assert!(names.contains(name), "missing tool {name}");
    }
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
    }
}

fn send(input: &mut impl Write, output: &mut impl BufRead, message: Value) -> Value {
    writeln!(input, "{}", serde_json::to_string(&message).unwrap()).unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    assert!(!line.is_empty(), "MCP server closed stdout");
    serde_json::from_str(&line).unwrap()
}

#[test]
fn mcp_stdio_client_interoperates_with_cli_process() {
    assert_stdio_client("mcp-stdio-client");
}

#[test]
fn local_cowork_identity_interoperates_with_cli_and_observer_writes_are_denied() {
    assert_stdio_client("audiorouter-cowork-local");
}

fn assert_stdio_client(client_id: &str) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let local_app_data = std::env::temp_dir().join(format!(
        "audiorouter-mcp-stdio-local-{}-{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&local_app_data).unwrap();
    let database = std::env::temp_dir().join(format!(
        "audiorouter-mcp-stdio-{}-{stamp}.sqlite",
        std::process::id(),
    ));
    let _ = std::fs::remove_file(&database);
    let storage = Storage::open(&database).unwrap();
    let mut plane = ControlPlane::with_storage("mcp-stdio-test", storage);
    plane
        .enroll_client(client_id, ClientRole::Observer)
        .unwrap();
    for id in ["page-a", "page-b"] {
        let mut session: audiorouter_domain::Session =
            serde_json::from_str(include_str!("../../../tests/fixtures/valid-session.json"))
                .unwrap();
        session.id = audiorouter_domain::EntityId::new(id);
        plane.insert_session(session).unwrap();
    }
    drop(plane);

    let mut child = Command::new(cli_path())
        .args([
            "mcp",
            "serve",
            "--client-id",
            client_id,
            "--database",
            database.to_str().unwrap(),
            // This test drives internal tools (call_api, plan_graph_change).
            "--advanced-tools",
        ])
        .env("LOCALAPPDATA", &local_app_data)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn CLI MCP server");
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut output = BufReader::new(stdout);

    // Modern MCP is stateless: discovery, catalogs and calls work before any
    // legacy initialize handshake, and retain the same enrolled-client grant.
    let modern_meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "interop-test", "version": "1" }
    });
    let discovered = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "discover", "method": "server/discover",
            "params": { "_meta": modern_meta }
        }),
    );
    assert_eq!(discovered["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(discovered["result"]["resultType"], "complete");
    assert_eq!(
        discovered["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "audiorouter"
    );

    let modern_tools = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "modern-tools", "method": "tools/list",
            "params": { "_meta": modern_meta }
        }),
    );
    assert_advanced_tool_catalog(&modern_tools["result"]["tools"]);
    for name in ["add_plugin_sidechain_port", "remove_plugin_sidechain_port"] {
        let tool = modern_tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap();
        let description = tool["description"].as_str().unwrap();
        assert!(description.contains("Operator"), "{name}: {description}");
        assert!(
            !description.contains("list_plugin_buses"),
            "{name}: {description}"
        );
    }
    let recipes = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "recipe-permissions", "method": "tools/call",
            "params": { "name": "get_recipes", "arguments": {}, "_meta": modern_meta }
        }),
    );
    let text = recipes["result"]["content"][0]["text"].as_str().unwrap();
    let sidechain = text.lines().find(|line| line.starts_with("13. ")).unwrap();
    assert!(sidechain.contains("Operator"), "{sidechain}");
    let recovery = text.lines().find(|line| line.starts_with("16. ")).unwrap();
    assert!(recovery.contains("AudioRouter window"), "{recovery}");
    assert!(
        !recovery.contains("Use prepare_plugin_update"),
        "a normal MCP client cannot gain plugin-scan permission by asking for a scan: {recovery}"
    );
    let session_tool = modern_tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "list_sessions")
        .unwrap();
    assert!(
        session_tool["inputSchema"]["properties"]["cursor"].is_object(),
        "assistants must be able to request the next session page: {session_tool}"
    );
    for (cursor, expected) in [(None, "page-a"), (Some("page-a"), "page-b")] {
        let mut arguments = json!({ "limit": 1 });
        if let Some(cursor) = cursor {
            arguments["cursor"] = json!(cursor);
        }
        let page = send(
            &mut input,
            &mut output,
            json!({
                "jsonrpc": "2.0", "id": format!("sessions-{expected}"),
                "method": "tools/call",
                "params": { "name": "list_sessions", "arguments": arguments,
                    "_meta": modern_meta }
            }),
        );
        assert_eq!(page["result"]["isError"], false, "{page}");
        let payload = &page["result"]["structuredContent"]["result"];
        assert_eq!(payload["items"].as_array().unwrap().len(), 1, "{page}");
        assert_eq!(payload["items"][0]["id"], expected, "{page}");
        assert_eq!(payload["nextCursor"], expected, "{page}");
    }
    let end = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "sessions-end", "method": "tools/call",
            "params": { "name": "list_sessions",
                "arguments": { "limit": 1, "cursor": "page-b" }, "_meta": modern_meta }
        }),
    );
    assert_eq!(end["result"]["isError"], false, "{end}");
    let end = &end["result"]["structuredContent"]["result"];
    assert_eq!(end["items"], json!([]));
    assert_eq!(end["nextCursor"], Value::Null);
    assert_eq!(modern_tools["result"]["resultType"], "complete");
    assert_eq!(modern_tools["result"]["cacheScope"], "public");

    let modern_call = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "modern-call", "method": "tools/call",
            "params": {
                "name": "list_processors", "arguments": {}, "_meta": modern_meta
            }
        }),
    );
    assert_eq!(modern_call["result"]["isError"], false);
    assert_eq!(modern_call["result"]["resultType"], "complete");

    // Task tools added for API parity (spec AUTO-18), through the real
    // binary: reads work for this Observer, a Soundboard press is refused.
    for (index, tool) in ["get_status", "list_sounds"].into_iter().enumerate() {
        let read = send(
            &mut input,
            &mut output,
            json!({
                "jsonrpc": "2.0", "id": format!("parity-read-{index}"), "method": "tools/call",
                "params": { "name": tool, "arguments": {}, "_meta": modern_meta }
            }),
        );
        assert_eq!(read["result"]["isError"], false, "{tool}: {read}");
    }
    let denied_press = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "parity-denied-press", "method": "tools/call",
            "params": {
                "name": "trigger_sound", "arguments": { "node": "Board", "slot": 1 },
                "_meta": modern_meta
            }
        }),
    );
    assert_eq!(denied_press["result"]["isError"], true, "{denied_press}");
    assert!(
        denied_press
            .to_string()
            .to_lowercase()
            .contains("permission"),
        "an Observer may not press a Soundboard: {denied_press}"
    );
    assert_eq!(
        modern_call["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "audiorouter"
    );

    let denied_modern_write = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "modern-denied-write", "method": "tools/call",
            "params": {
                "name": "create_session", "arguments": { "name": "must stay denied" },
                "_meta": modern_meta
            }
        }),
    );
    assert_eq!(denied_modern_write["result"]["isError"], true);
    assert_eq!(
        denied_modern_write["result"]["structuredContent"]["error"]["code"],
        -32001
    );

    let modern_resources = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "modern-resources", "method": "resources/list",
            "params": { "_meta": modern_meta }
        }),
    );
    assert_eq!(
        modern_resources["result"]["resources"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(modern_resources["result"]["cacheScope"], "public");

    let modern_resource = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "modern-resource", "method": "resources/read",
            "params": { "uri": "audiorouter://workflow/headless", "_meta": modern_meta }
        }),
    );
    assert_eq!(
        modern_resource["result"]["contents"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(modern_resource["result"]["cacheScope"], "private");

    let missing_capabilities = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "missing-capabilities", "method": "tools/list",
            "params": { "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28"
            } }
        }),
    );
    assert_eq!(missing_capabilities["error"]["code"], -32602);

    let unsupported = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "unsupported", "method": "tools/list",
            "params": { "_meta": {
                "io.modelcontextprotocol/protocolVersion": "1900-01-01",
                "io.modelcontextprotocol/clientCapabilities": {}
            } }
        }),
    );
    assert_eq!(unsupported["error"]["code"], -32022);
    assert_eq!(unsupported["error"]["data"]["supported"][0], "2026-07-28");

    let modern_ping = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "modern-ping", "method": "ping",
            "params": { "_meta": modern_meta }
        }),
    );
    assert_eq!(modern_ping["error"]["code"], -32601);

    // Legacy MCP allows ping before initialize; other requests are refused
    // with -32600 (MCP keeps -32002 for "resource not found").
    let early_ping = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": "early-ping", "method": "ping" }),
    );
    assert_eq!(early_ping["result"], json!({}), "{early_ping}");
    let early_list = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": "early-list", "method": "tools/list" }),
    );
    assert_eq!(early_list["error"]["code"], -32600, "{early_list}");

    // An unknown (newer) version is negotiated down, not refused.
    let negotiated = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0", "id": "negotiate", "method": "initialize",
            "params": { "protocolVersion": "2099-01-01", "capabilities": {},
                "clientInfo": { "name": "future-client", "version": "1" } }
        }),
    );
    assert_eq!(
        negotiated["result"]["protocolVersion"], "2025-11-25",
        "{negotiated}"
    );
    assert!(negotiated["result"]["instructions"]
        .as_str()
        .is_some_and(|text| text.contains("get_session_summary")));

    let initialized = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "_meta": { "progressToken": "legacy-setup" },
                "capabilities": {},
                "clientInfo": { "name": "interop-test", "version": "1" }
            }
        }),
    );
    assert_eq!(initialized["result"]["protocolVersion"], "2025-11-25");

    let legacy_ping = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": "legacy-ping", "method": "ping" }),
    );
    assert_eq!(legacy_ping["result"], json!({}));

    writeln!(
        input,
        "{}",
        serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        }))
        .unwrap()
    )
    .unwrap();
    input.flush().unwrap();
    // Other notifications get no reply either (an error reply used to
    // arrive with id null), and a tool call sent as a notification never
    // runs: the next reply read below must be the tools/list answer.
    for notification in [
        json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 99 } }),
        json!({ "jsonrpc": "2.0", "method": "tools/call", "params": { "name": "create_session", "arguments": { "name": "from a notification" } } }),
    ] {
        writeln!(input, "{}", serde_json::to_string(&notification).unwrap()).unwrap();
    }
    input.flush().unwrap();

    let tools = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": { "_meta": { "example.com/trace": "legacy-list" } } }),
    );
    assert_eq!(tools["id"], 2, "{tools}");
    assert_advanced_tool_catalog(&tools["result"]["tools"]);

    let unknown_tool = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": "unknown-tool", "method": "tools/call", "params": { "name": "add_tools", "arguments": {} } }),
    );
    assert_eq!(unknown_tool["error"]["code"], -32602, "{unknown_tool}");
    let unknown_resource = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": "unknown-resource", "method": "resources/read", "params": { "uri": "audiorouter://nope" } }),
    );
    assert_eq!(
        unknown_resource["error"]["code"], -32002,
        "{unknown_resource}"
    );
    let templates = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": "templates", "method": "resources/templates/list" }),
    );
    assert_eq!(
        templates["result"]["resourceTemplates"],
        json!([]),
        "{templates}"
    );

    // A malformed line gets a JSON-RPC parse error and the session continues.
    writeln!(input, "{{ not json").unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let parse_error: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(parse_error["error"]["code"], -32700);

    // A batch used to be dropped without a reply, so the client waited.
    let batch = send(
        &mut input,
        &mut output,
        json!([{ "jsonrpc": "2.0", "id": "in-batch", "method": "ping" }]),
    );
    assert_eq!(batch["error"]["code"], -32600, "{batch}");
    assert!(batch["id"].is_null(), "{batch}");

    let processors = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "list_processors", "arguments": {} }
        }),
    );
    assert_eq!(processors["result"]["isError"], false);
    assert_eq!(
        processors["result"]["structuredContent"]["result"][0]["id"],
        "graphicEq"
    );

    let invalid_devices = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": { "name": "list_devices", "arguments": { "limit": 0 } }
        }),
    );
    assert_eq!(invalid_devices["result"]["isError"], true);
    assert_eq!(
        invalid_devices["result"]["structuredContent"]["error"]["message"],
        "limit must be between 1 and 500"
    );
    let error_text = invalid_devices["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let error_payload: Value = serde_json::from_str(error_text).unwrap();
    assert_eq!(
        error_payload["error"]["message"],
        "limit must be between 1 and 500"
    );

    let resources = send(
        &mut input,
        &mut output,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" }),
    );
    assert_eq!(
        resources["result"]["resources"].as_array().unwrap().len(),
        5
    );

    let nodes = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "resources/read",
            "params": { "uri": "audiorouter://nodes" }
        }),
    );
    assert_eq!(
        nodes["result"]["contents"][0]["mimeType"],
        "application/json"
    );

    let sessions = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 32,
            "method": "resources/read",
            "params": { "uri": "audiorouter://sessions" }
        }),
    );
    assert_eq!(
        sessions["result"]["contents"][0]["mimeType"],
        "application/json"
    );

    let diagnostics = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "resources/read",
            "params": { "uri": "audiorouter://diagnostics" }
        }),
    );
    assert_eq!(
        diagnostics["result"]["contents"][0]["mimeType"],
        "application/json"
    );

    let startup = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "get_startup", "arguments": {} }
        }),
    );
    assert_eq!(startup["result"]["isError"], false);

    let denied = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "plan_graph_change",
                "arguments": {
                    "sessionId": "missing",
                    "baseRevision": 0,
                    "candidate": {}
                }
            }
        }),
    );
    assert_eq!(denied["result"]["isError"], true);

    let redaction = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 23,
            "method": "tools/call",
            "params": { "name": "call_api", "arguments": { "method": "nodes.describe", "params": { "kind": "gain", "secret": "private-audio-fixture" } } }
        }),
    );
    assert_eq!(redaction["result"]["isError"], true);

    drop(input);
    assert!(child.wait().unwrap().success());
    let activity_path = local_app_data
        .join("AudioRouter")
        .join("logs")
        .join("mcp-activity.jsonl");
    let activity_text = std::fs::read_to_string(&activity_path).unwrap();
    let activity = activity_text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    let denied_activity = activity
        .iter()
        .find(|entry| entry["tool"] == "list_devices" && entry["outcome"] == "error")
        .expect("the actual MCP tools/call is recorded");
    assert_eq!(denied_activity["errorKind"], "toolError");
    assert_eq!(denied_activity["argumentFields"], json!(["limit"]));
    assert!(!activity_text.contains("\"limit\":0"));
    let redacted_activity = activity
        .iter()
        .find(|entry| entry["tool"] == "call_api")
        .expect("the actual call_api request is recorded");
    assert_eq!(
        redacted_activity["argumentFields"],
        json!(["method", "params"])
    );
    assert!(!activity_text.contains("private-audio-fixture"));
    // Every tool call gets its own correlation ID (P2-3).
    let ids = activity
        .iter()
        .map(|entry| entry["requestId"].as_str().expect("requestId").to_owned())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(ids.len(), activity.len());
    assert!(ids
        .iter()
        .all(|id| audiorouter_protocol::diagnostics::is_valid_correlation_id(id)));
    std::fs::remove_file(database).unwrap();
    let _ = std::fs::remove_file(std::env::temp_dir().join(format!(
        "audiorouter-mcp-stdio-{}-{stamp}.sqlite-wal",
        std::process::id(),
    )));
    let _ = std::fs::remove_file(std::env::temp_dir().join(format!(
        "audiorouter-mcp-stdio-{}-{stamp}.sqlite-shm",
        std::process::id(),
    )));
    std::fs::remove_file(activity_path).unwrap();
    std::fs::remove_dir(local_app_data.join("AudioRouter").join("logs")).unwrap();
    std::fs::remove_dir(local_app_data.join("AudioRouter")).unwrap();
    std::fs::remove_dir(local_app_data).unwrap();
}

#[cfg(windows)]
#[test]
fn mcp_pipe_proxy_interoperates_with_authenticated_backend() {
    assert_pipe_proxy("mcp-pipe-client");
}

#[cfg(windows)]
#[test]
fn assistant_verification_requires_a_fresh_receipt_and_live_grant_on_this_pipe() {
    use audiorouter_control::McpVerificationStatus::{Armed, Reset, Revoked, Verified};
    use audiorouter_transport::{
        desktop_mcp_verification, round_trip, serve_control_connections_as_role,
    };
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    // Both sides use this disposable profile for credentials and logs. A child
    // test process isolates the environment from parallel tests in this binary.
    const PROFILE: &str = "AUDIOROUTER_MCP_VERIFICATION_FIXTURE";
    let Some(root) = std::env::var_os(PROFILE).map(std::path::PathBuf::from) else {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("audiorouter-mcp-verification-{stamp}"));
        std::fs::create_dir(&root).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "assistant_verification_requires_a_fresh_receipt_and_live_grant_on_this_pipe",
                "--nocapture",
            ])
            .env(PROFILE, &root)
            .env("LOCALAPPDATA", &root)
            .env_remove("AUDIOROUTER_CONTROL_PIPE")
            .output()
            .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    assert_eq!(
        std::env::var_os("LOCALAPPDATA").as_deref(),
        Some(root.as_os_str())
    );
    let client = "fixture-assistant";
    let start_backend = |label: &str, connections: usize| {
        let database = root.join(format!("{label}.sqlite"));
        let seed = Storage::open(&database).unwrap();
        seed.save_client_enrollment(client, "observer").unwrap();
        drop(seed);
        let pipe = format!(
            r"\\.\pipe\audiorouter-mcp-verification-{}-{label}",
            std::process::id()
        );
        let backend = std::thread::spawn({
            let database = database.clone();
            let pipe = pipe.clone();
            move || {
                let plane = ControlPlane::with_storage(
                    "verification-test",
                    Storage::open(database).unwrap(),
                );
                serve_control_connections_as_role(&pipe, connections, plane, ClientRole::Observer)
                    .unwrap();
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let describe =
            encode_frame(&json!({"jsonrpc":"2.0","id":1,"method":"system.describe"})).unwrap();
        while round_trip(&pipe, &describe).is_err() {
            assert!(Instant::now() < deadline, "backend didn't start: {pipe}");
            std::thread::sleep(Duration::from_millis(10));
        }
        (database, pipe, backend)
    };
    let (db, pipe, backend) = start_backend("desktop", 17);
    let (other_db, other_pipe, other_backend) = start_backend("other", 2);
    let tool = |database: &std::path::Path, pipe: &str, name: &str, arguments: Value| {
        let mut command = Command::new(cli_path());
        command.args([
            "mcp",
            "serve",
            "--client-id",
            client,
            "--database",
            database.to_str().unwrap(),
            "--pipe",
            pipe,
        ]);
        if name == "call_api" {
            command.arg("--advanced-tools");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        send(
            &mut input,
            &mut output,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
        );
        let reply = send(
            &mut input,
            &mut output,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        );
        if reply["result"]["isError"] == true {
            eprintln!("{name}: {reply}");
        }
        drop(input);
        assert!(child.wait().unwrap().success());
        reply["result"]["isError"].as_bool().unwrap()
    };

    // A real success before arming isn't eligible. Nor is the same client's
    // fresh diagnostic row for a successful read on a different pipe/database.
    assert!(!tool(&db, &pipe, "list_sessions", json!({})));
    let arm = desktop_mcp_verification(&pipe, client, None).unwrap();
    assert_eq!(arm.status, Armed);
    let attempt = arm.attempt.unwrap();
    let status = |attempt: &str| {
        desktop_mcp_verification(&pipe, client, Some(attempt))
            .unwrap()
            .status
    };
    assert!(!tool(&other_db, &other_pipe, "list_sessions", json!({})));
    assert_eq!(status(&attempt), Armed);
    assert!(!tool(&db, &pipe, "describe_capabilities", json!({})));
    assert!(!tool(
        &db,
        &pipe,
        "call_api",
        json!({"method":"sessions.list"})
    ));
    assert!(tool(&db, &pipe, "list_sessions", json!({"cursor": false})));
    assert_eq!(status(&attempt), Armed);

    // Superseding an attempt invalidates its ticket. Revoke after a valid
    // receipt but before the matching poll; the live grant beats the receipt.
    let current = desktop_mcp_verification(&pipe, client, None)
        .unwrap()
        .attempt
        .unwrap();
    assert_eq!(status(&attempt), Reset);
    assert!(!tool(&db, &pipe, "list_sessions", json!({})));
    let store = Storage::open(&db).unwrap();
    assert!(store.revoke_client_enrollment(client).unwrap());
    assert_eq!(status(&current), Revoked);
    store.save_client_enrollment(client, "observer").unwrap();
    assert_eq!(status(&current), Reset);

    let current = desktop_mcp_verification(&pipe, client, None)
        .unwrap()
        .attempt
        .unwrap();
    assert!(!tool(&db, &pipe, "list_sessions", json!({})));
    assert_eq!(status(&current), Verified);
    assert!(store.revoke_client_enrollment(client).unwrap());
    store.save_client_enrollment(client, "observer").unwrap();
    // A separate database connection can revoke and renew between polls.
    assert_eq!(status(&current), Reset);
    other_backend.join().unwrap();
    backend.join().unwrap();
}

#[cfg(windows)]
#[test]
fn local_cowork_stdio_reaches_the_authenticated_pipe_backend() {
    assert_pipe_proxy("audiorouter-cowork-local");
}

#[cfg(windows)]
fn assert_pipe_proxy(client_id: &str) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let database = std::env::temp_dir().join(format!(
        "audiorouter-mcp-pipe-{}-{stamp}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&database);
    let storage = Storage::open(&database).unwrap();
    let mut plane = ControlPlane::with_storage("mcp-pipe-test", storage);
    plane
        .enroll_client(client_id, ClientRole::Observer)
        .unwrap();
    drop(plane);

    let pipe_name = format!(
        r"\\.\pipe\audiorouter-mcp-pipe-{}-{stamp}",
        std::process::id()
    );
    let backend = std::thread::spawn({
        let pipe_name = pipe_name.clone();
        // The backend resolves the client's own grant, so it serves the database
        // the client is enrolled in, as a real backend does.
        let database = database.clone();
        move || {
            audiorouter_transport::serve_control_connections_as_role(
                &pipe_name,
                1,
                ControlPlane::with_storage("mcp-pipe-backend", Storage::open(&database).unwrap()),
                ClientRole::Observer,
            )
            .unwrap();
        }
    });

    let mut child = Command::new(cli_path())
        .args([
            "mcp",
            "serve",
            "--client-id",
            client_id,
            "--database",
            database.to_str().unwrap(),
            "--pipe",
            &pipe_name,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn CLI MCP pipe proxy");
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut output = BufReader::new(stdout);

    let initialized = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "pipe-interop-test", "version": "1" }
            }
        }),
    );
    assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");

    let startup = send(
        &mut input,
        &mut output,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "get_startup", "arguments": {} }
        }),
    );
    assert_eq!(startup["result"]["isError"], false, "{startup}");
    assert_eq!(
        startup["result"]["structuredContent"]["result"]["enabled"],
        false
    );

    drop(input);
    assert!(child.wait().unwrap().success());
    backend.join().unwrap();
    std::fs::remove_file(database).unwrap();
}

#[cfg(windows)]
#[test]
fn bounded_backend_command_interoperates_with_authenticated_pipe_client() {
    let database =
        std::env::temp_dir().join(format!("audiorouter-backend-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&database);
    let storage = Storage::open(&database).unwrap();
    let mut plane = ControlPlane::with_storage("backend-test", storage);
    let sid = audiorouter_transport::current_user_sid().unwrap();
    plane.enroll_client(&sid, ClientRole::Observer).unwrap();
    drop(plane);

    let pipe_name = format!(r"\\.\pipe\audiorouter-backend-{}", std::process::id());
    let mut child = Command::new(cli_path())
        .args([
            "backend",
            "serve",
            "--database",
            database.to_str().unwrap(),
            "--pipe",
            &pipe_name,
            "--connections",
            "3",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bounded backend");

    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "system.describe".into(),
        params: None,
    };
    let frame = encode_frame(&request).unwrap();
    // `round_trip` retries for only ~100 ms, which suits a backend that is
    // already running. This one was just spawned: on a busy CI runner its
    // process start, database open and pipe creation can take longer, so
    // keep retrying until it listens, failing early if it exits.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let response = loop {
        match audiorouter_transport::round_trip(&pipe_name, &frame) {
            Ok(response) => break response,
            Err(error) => {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "backend exited before serving: {error:?}"
                );
                assert!(
                    std::time::Instant::now() < deadline,
                    "backend never listened: {error:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    };
    let response: JsonRpcResponse = decode_frame(&response).unwrap();
    assert!(response.error.is_none());
    assert_eq!(response.result.unwrap()["protocolVersion"]["major"], 1);

    // Same Windows user and an enrolled identity, but the client is a
    // different process from the listener. It must not arm a desktop check,
    // and refusing it must not end the listener before the next connection.
    let arm = encode_frame(&json!({"desktopMcpVerification": {"clientId": sid}})).unwrap();
    let refused = audiorouter_transport::round_trip_with_timeout(
        &pipe_name,
        &arm,
        std::time::Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(
        decode_frame::<Value>(&refused).unwrap(),
        json!({"error": "desktop MCP verification unavailable"})
    );
    let response: JsonRpcResponse =
        decode_frame(&audiorouter_transport::round_trip(&pipe_name, &frame).unwrap()).unwrap();
    assert!(response.error.is_none());
    assert_eq!(response.result.unwrap()["protocolVersion"]["major"], 1);
    assert!(child.wait().unwrap().success());
    std::fs::remove_file(database).unwrap();
}

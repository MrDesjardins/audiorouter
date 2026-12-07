# AudioRouter headless runbook

This runbook describes the currently verified portable control workflow. It
does not by itself qualify live audio, managed virtual-device provisioning,
driver installation, or production signing. Existing-device native routing is
qualified separately through the guarded Windows acceptance wrappers.

## Inspect without side effects

For local Claude Cowork, use the [plugin export guide](cowork-mcp.md).
Cloud tasks need a separate remote transport.

```powershell
audiorouter status --json
audiorouter schema --json
audiorouter session list --database C:\path\to\audiorouter.sqlite --json
```

Use absolute paths for databases and JSON files.

## Run the bounded native backend

On Windows, the external backend can expose the same authenticated control
pipe used by the desktop shell:

```powershell
audiorouter backend serve `
  --database C:\path\to\audiorouter.sqlite `
  --pipe \\\.\pipe\audiorouter-control `
  --connections 256
```

The current Windows user must already be enrolled in the database. The server
accepts at most 500 connections and then exits, making the lifecycle explicit
for development and acceptance tests. It uses the existing owner-only pipe
ACL, same-user peer validation, and stored client grant; it does not bootstrap
permissions, open an audio endpoint, install a driver, or modify Windows audio
settings. The Tauri shell forwards its requests to this pipe and does not open
the database itself.

## Interactive Tauri shell transport acceptance

For the WebView-to-backend transport gate, use a disposable database and pipe.
Run from an elevated PowerShell session after building the CLI and shell.
Enroll only the current Windows user's SID as an observer, start the bounded
backend, and launch the shell:

```powershell
$database = Join-Path $env:TEMP "audiorouter-shell-check.sqlite"
$pipe = "\\.\pipe\audiorouter-shell-check"
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$params = Join-Path $env:TEMP "audiorouter-shell-check.json"
Set-Content -LiteralPath $params -NoNewline -Value ('{"clientId":"' + $sid + '","role":"observer","idempotencyKey":"shell-check-enroll"}')
.\target\debug\audiorouter-cli.exe api call clients.authorize $params --database $database --json
Start-Process .\target\debug\audiorouter-cli.exe -ArgumentList @("backend", "serve", "--database", $database, "--pipe", $pipe, "--connections", "1")
$env:AUDIOROUTER_CONTROL_PIPE = $pipe
.\src-tauri\target\debug\audiorouter-shell.exe
Remove-Item Env:AUDIOROUTER_CONTROL_PIPE -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $params, $database -Force -ErrorAction SilentlyContinue
```

The checked-in `tests/acceptance/m07-shell-rpc.ps1` wrapper verifies that the
real WebView reaches the native `rpc_request` command and authenticated
`system.describe`, then removes its temporary state. This transport gate does
not open an audio stream, install a driver, or change persistent audio
settings. Do not use the normal user database for diagnosis.

The separate manual visual gate still requires an attended desktop review of
layout, scaling, keyboard navigation, and screen-reader behavior after the
connected UI is visible. Transport success must not be reported as completion
of that visual/accessibility review.

### Existing VB-Cable endpoint test

The desktop shell uses the least-privilege enrolled grant by default. Preparing
exact capture/render endpoints from the UI requires the separate device
administration scope, so a human test must opt in for that process explicitly:

```powershell
$env:AUDIOROUTER_ALLOW_DEVICE_ADMIN = "1"
$env:AUDIOROUTER_CAPTURE_ENDPOINT_ID = "{capture endpoint id}"
$env:AUDIOROUTER_RENDER_ENDPOINT_ID = "{render endpoint id}"
.\target\debug\audiorouter-shell.exe
Remove-Item Env:AUDIOROUTER_ALLOW_DEVICE_ADMIN, Env:AUDIOROUTER_CAPTURE_ENDPOINT_ID, Env:AUDIOROUTER_RENDER_ENDPOINT_ID -ErrorAction SilentlyContinue
```

Use endpoint IDs from the read-only inventory command or the UI selectors,
including the direction-specific exact IDs. The shell only opens stopped shared
clients for those exact endpoints and starts them when the user starts the
session. It does not change the Windows default device, volume, mute, privacy,
startup, or driver state. The process grant is not persisted and is rejected
unless the current user has a non-revoked Operator enrollment.

## Plan and apply a graph change

Create a plan against the observed revision, inspect it, then apply it once with a unique idempotency key:

```powershell
audiorouter graph plan session-id `
  --base-revision 0 `
  --file C:\path\candidate.json `
  --output C:\path\change.plan.json `
  --database C:\path\audiorouter.sqlite `
  --json

audiorouter graph inspect C:\path\change.plan.json --json

audiorouter graph apply C:\path\change.plan.json `
  --idempotency-key change-20260906-001 `
  --database C:\path\audiorouter.sqlite `
  --json
```

Apply rereads the current revision and refuses a stale plan. If the caller loses the response, query `operations.get` through `api call` before retrying.

## Handle an operating-system transition

The typed CLI command applies the authenticated lock, sign-out, sleep, or
resume policy through the control plane. It requires a durable database and a
unique idempotency key:

```powershell
audiorouter os-transition sleep `
  --database C:\path\audiorouter.sqlite `
  --idempotency-key os-sleep-20260915-001 `
  --json
```

Sleep and sign-out stop routes; resume reports portable and native session IDs
that require explicit endpoint validation. It never silently reopens native
audio or installs/activates a driver. The Windows shell supplies real lock,
logoff, suspend, and resume notifications to this same method.

## Plan and apply virtual-bus desired state

Virtual-bus lifecycle changes use the same explicit plan/apply boundary. The
CLI requires the `deviceAdministration` scope and persists desired state in
the selected database; until the managed driver is available, apply reports
the operation as applied while its endpoint availability remains unavailable:

```powershell
audiorouter virtual-devices plan `
  --operation C:\path\virtual-bus-operation.json `
  --database C:\path\audiorouter.sqlite `
  --json

audiorouter virtual-devices apply virtual-plan-1 `
  --idempotency-key virtual-change-20260907-001 `
  --database C:\path\audiorouter.sqlite `
  --json
```

The operation file contains one lifecycle object, for example
`{"action":"create","id":"desktop-in","name":"Desktop In"}`. These
commands do not install a driver, create a Windows endpoint, or change audio
configuration.

## Explicit managed-device ownership

After a bus exists and is enabled, device administration is a separate,
idempotent operation. It requires the `deviceAdministration` scope and does
not belong to graph plan/apply atomicity:

```powershell
audiorouter virtual-devices provision desktop-in `
  --instance-id desktop-in `
  --idempotency-key device-provision-001 `
  --database C:\path\audiorouter.sqlite `
  --json

audiorouter virtual-devices remove desktop-in `
  --idempotency-key device-remove-001 `
  --database C:\path\audiorouter.sqlite `
  --json
```

Provisioning and removal are intentionally unavailable until the managed
AudioRouter driver is installed and qualified. They do not touch existing
VB-Cable endpoints or Windows audio defaults; use the guarded isolated-target
procedure for any future driver lifecycle test.

## Watch bounded state events

Replay state events for one session from an opaque cursor. Repeat `--category`
to select only the event categories the client needs; the backend bounds the
filter to 32 category names and the replay to 500 events:

```powershell
audiorouter watch session-id `
  --after 0 `
  --limit 100 `
  --category graph.committed `
  --category session.deleted `
  --database C:\path\audiorouter.sqlite `
  --json
```

An expired cursor requires the returned snapshot/resynchronization flow. This
command only reads persisted control state; it does not open audio or change
machine configuration.

## Backup and restore

Backups require a new destination; the storage layer refuses to overwrite an existing recovery copy. Bundle imports are staged and validated before persistence:

```powershell
audiorouter backup --database C:\path\audiorouter.sqlite --output C:\path\recovery.sqlite --json
audiorouter restore --backup C:\path\recovery.sqlite --database C:\path\restored.sqlite --json
audiorouter backup prune --directory C:\path\recovery --json
```

The backup and restore commands require absolute paths and refuse existing
destinations. Backup opens the source database read-only: it checks it but
never migrates or changes it, and it refuses a database that does not exist.
A backup includes imported audio, so it may be up to 612 MiB (100 MiB of
configuration plus the 512 MiB audio library limit).
Backup verifies and syncs a staging copy before publishing its final name.
An interrupted `.partial` file is not a completed backup and does not count
toward retention. Publication refuses a destination created by another process.
Restore validates SQLite integrity before writing the new file. It copies
saved permissions and device consent unchanged; do not use it to roll back
to an older app or put a historical backup directly into service. See
[database recovery](database-recovery.md#going-back-to-an-older-version).
If an older AudioRouter cannot open a newer database schema, update the app.
That compatibility error does not mean the database is corrupt; keep the
original file rather than replacing it through corruption recovery.
The explicit retention command removes only direct files named
audiorouter-backup-*.sqlite beyond the newest ten lexically timestamped
names; pre-migration backups and unrelated files are preserved. It never
prunes recordings.

```powershell
audiorouter export-bundle session-id --database C:\path\audiorouter.sqlite --output C:\path\session.audiorouter --json
audiorouter import-bundle C:\path\session.audiorouter --database C:\path\new.sqlite --staging C:\path\staging --json
```

Imported sessions are stopped and do not install drivers, execute plugins, arm recording, or enable startup automatically.

## MCP stdio

An enrolled local client can launch:

```powershell
audiorouter mcp serve --client-id enrolled-client --database C:\path\audiorouter.sqlite
```

Use `--pipe \\.\pipe\audiorouter-control` when the desktop app is running (its Settings → AI assistants (MCP) page shows the exact command). Without `--pipe`, `mcp serve` refuses to start on the app's own database while the app is running, so two control planes never edit the same data. MCP stdout is reserved for newline-delimited JSON-RPC; diagnostics belong on stderr. A malformed line is answered with a JSON-RPC parse error (`-32700`) and the session continues.

The adapter supports modern stateless MCP (`2026-07-28`, including
`server/discover` and per-request protocol metadata) and legacy
initialize-handshake clients (`2025-11-25`, `2025-06-18`, and `2025-03-26`).
All versions use the same enrolled-client grants and backend authorization.

`list_sessions` returns a page of saved setups. Pass its `nextCursor` as
`cursor` on the next call (with the same `limit`, up to 100) until
`nextCursor` is null. A full last page may require one final empty read.

By default `tools/list` shows the task-level tools (sessions, adding and connecting tools, settings, play, mute, levels, devices, recordings). Add `--advanced-tools` to also list and allow the internal ones: native pumps and bridges, virtual-device plans and provisioning, low-level recorder steps, OS transitions, raw graph plans and `call_api`. The adapter exposes read tools/resources and forwards API calls through enrolled permissions. It does not accept remote HTTP connections or stream raw audio to tools.

The resource catalog includes capabilities, node schemas, bounded session
snapshots, redacted diagnostics, and headless workflow guidance. Focused tools
publish read-only, destructive, and idempotency hints, but the backend remains
the authority for permission and mutation checks. Confirmed recording recycle
is destructive; preview is read-only.

## ChatGPT Secure MCP Tunnel

See the [worked ChatGPT example](chatgpt-mcp-example.md) for illustrated
AudioRouter and ChatGPT setup steps, followed by a real session-list request
and radio voice route creation with the conversation and app result screenshots.

On the Settings → AI assistants (MCP) page, enter an existing OpenAI tunnel ID and a restricted runtime
key with **Tunnels Read + Use**, then choose **Save securely and connect**.
AudioRouter stores the tunnel settings and runtime key together in a
current-user DPAPI-protected file and starts the bundled OpenAI runtime only
after this action. The first connection enrolls `audiorouter-chatgpt` as an
Observer (read-only) client; change or revoke that grant in Client
permissions. The app does not create Platform tunnels or keys for you.

When the tunnel status says **Tunnel ready**, open ChatGPT connector settings,
add a custom MCP app, choose Tunnel, select the matching tunnel, review the
tools warning, and create the app. Then start a ChatGPT conversation and
enable AudioRouter from its add-tools menu. A ready local runtime does not
prove that ChatGPT has completed approval or enabled the connector in that
conversation. The `audiorouter-chatgpt` client starts as Observer, which is
read-only; creating a session requires changing it to Editor under Client
permissions, and controlling playing audio (Soundboard presses, Audio file
and Time Shift transport, microphone mute, stop) requires Operator. Starting
audio needs device access MCP clients never receive, so Play stays in the
window. That grant remains until changed or revoked. Disconnect stops
the local process and leaves the OpenAI tunnel and runtime key in place;
revoke or rotate those from OpenAI Platform when no longer needed. **Forget
saved details** also removes the local protected copy, but does not revoke
anything in OpenAI. Automatic startup is off.

Use [OpenAI's end-user tunnel guide](https://github.com/openai/tunnel-client/blob/master/docs/end-user-guide.md)
for the required Platform tunnel and restricted runtime-key setup. Do not use
an admin key as the runtime key.

Managed-device administration also has focused tools named
`provision_virtual_device` and `remove_virtual_device`. They require the
`deviceAdministration` grant and an idempotency key; provisioning additionally
requires an explicit bounded `busId` and `instanceId`. Both remain fail-closed
until a qualified managed driver is installed, and neither tool changes the
Windows default endpoint or other persistent audio settings.

Multi-input routing is available through the focused MCP tools
`prepare_native_multi_inputs`, `bind_native_multi_input_branches`, and
`pump_native_multi_inputs`. They use exact capture IDs, generation-bound branch
IDs, bounded packet budgets, and the same authorization as the shared API; they
never select a fallback microphone or stream raw audio through MCP.

Device and application discovery failures retain their structured JSON-RPC error
data through the CLI and MCP boundaries. Inspect `data.code`, `data.hresult`,
`data.retryable`, and `data.remediation`; in particular, `deviceInUse` is a
contention result and is distinct from `invalidArgument`. An empty inventory is
therefore a successful empty result, not a replacement for a discovery error.

The native transport supports bounded persistent connections for clients that
need to send distinct requests without reconnecting; each connection is capped
at 500 request frames and is closed by the owning server after its session
budget. A production daemon still owns the outer shutdown/restart policy.

## Recovery boundaries

If a plan reports a revision conflict, reread the session and create a new plan. Preserve failed or partial recording files for inspection. Do not delete recordings as part of configuration cleanup. The current repository does not provide a signed installer or managed virtual-audio driver; a successful portable test or MCP response is not evidence that those components are installed or that machine audio has changed.

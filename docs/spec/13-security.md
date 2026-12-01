# 13 — Security, privacy, and trust boundaries

Milestone ownership: M01 local API/grants; M03 driver/endpoint isolation; M04 file safety; M06 plugin containment; M07 integrated abuse tests; M08 release review.

## Threat model

Protect microphone/desktop audio, recordings, routing configuration, driver integrity, and other Windows users' data. Relevant threats are an untrusted local client, a malicious web page trying to reach local control, hostile imported files/plugin metadata, a crashing or malicious plugin, unintended LLM actions, and accidental routing of private sources. An already compromised Windows user/kernel can exceed these boundaries; do not market the local API as protection against a fully compromised OS.

OS-visible virtual capture devices are available according to Windows/app microphone access rules. AudioRouter cannot promise that only Discord can consume a system-wide virtual microphone. Restricting which apps may read an endpoint is not a v1 capability.

## Requirements

- **SEC-01 — Local API isolation.** Restrict named-pipe ACLs to the intended user/logon and explicitly required system principals; reject remote connections and validate peer identity before parsing privileged methods. Do not rely on default pipe permissions. Use anti-squatting/first-instance protections and verify backend identity during connection. [Microsoft named-pipe security](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights).
- **SEC-02 — Client enrollment.** Bootstrap a trusted local owner client using an OS-protected installation/first-run channel. Third-party CLI/MCP clients enroll with explicit owner authorization. Store secrets under Windows user protection, never in source, URLs, plain CLI arguments, or browser storage. Grants are revocable, scoped, auditable, and cannot be self-issued by an untrusted client. Document the limitation against hostile code already running as the same user.
- **SEC-03 — Scopes.** Distinguish `config.read`, `graph.write`, `session.control`, `audio.capture`, `recording.write` with allowed roots, `recording.manage`, `plugins.scan`, `startup.write`, `devices.admin`, and `integration.write` (SEC-15). Route changes that newly capture audio or add a recording sink require the corresponding scopes even if graph writes are allowed. A granted template workflow can authorize its ordinary repeated actions without repeated prompts.
- **SEC-04 — Backend enforcement.** Validate every request regardless of UI validation or MCP tool annotations. Bind warnings/acknowledgments to concrete plan/resource revisions. A natural-language description cannot grant permissions; client name is metadata, not authentication. Do not let `call_api`, imports, undo, or presets bypass authorization.
- **SEC-05 — Desktop shell.** Package trusted UI assets; apply restrictive CSP, no remote script execution, minimal shell capabilities, and no arbitrary command execution bridge. External links open through a constrained OS mechanism. Native plugin windows and metadata are untrusted; HTML-escape labels and render text as data.
- **SEC-06 — Audio privacy.** No network audio upload, telemetry audio, or recording by default. Global privacy mute silences physical capture contributions and remains latched across crash/restart. Document that muting within AudioRouter does not disable other applications' direct microphone access. UI/CLI can enumerate active captures and their destinations.
- **SEC-07 — Plugin boundary.** Scan and execute plugins outside the backend with the least Windows privileges that tested compatibility allows, constrained process/job resources, and no inherited backend credentials/handles. Process isolation provides crash containment; full filesystem/network sandboxing is not guaranteed for arbitrary commercial plugins. Each worker runs in a kill-on-close job with a per-process memory cap and a one-process limit. Opening a plugin's own editor raises that limit to 16 until the editor closes, because WebView2-based editors (UADx) start helper processes. The helpers stay in the job and end with it (decision 2026-10-22 in the active plan). Disclose this limitation before enabling third-party binaries and keep them out of kernel/privileged processes.
- **SEC-08 — Driver boundary.** Validate IOCTL lengths, ownership, handles, buffers, rates, and lifecycle transitions; never trust user-mode lengths/pointers. Authenticate bridge ownership with OS handles/security descriptors, not display labels. Reject untrusted driver packages and unsigned update artifacts. Driver testing runs on dedicated Windows test machines/VMs, not by relaxing security on a user's primary machine.
- **SEC-09 — File safety.** Enforce recording/export/import roots and canonical paths, reject traversal/reparse escapes, and avoid overwrite races. Library removal and file recycling are separate scopes/actions. Imported bundles never execute code, install plugins, set startup, or arm recorders automatically.
- **SEC-10 — Audit and diagnostics.** Record who/which client requested a change, operation ID, affected resources, revision, and outcome. Redact usernames, full executable/file paths, device serials, and tokens from default support bundles. Retain 30 days or 20 MiB of audit metadata by default, rotating off realtime threads. Explain that local audit is diagnostic and not tamper-proof evidence against the account owner.
- **SEC-11 — Updates.** Verify signed packages and integrity before applying updates, separate app/driver version compatibility, retain rollback artifacts, and avoid forced updates during live sessions. No network is necessary for ordinary operation; update checks are opt-in or explicit in v1. The per-user MSI's in-app update (UI-18, owner decision 2026-11-30) meets this as follows: a minisign signature by the updater key compiled into the app is verified on download and again before install; the feed is fixed to this repository's release assets and must name exactly the requested version and only the MSI target; installation happens only when the user chooses Restart to update, after Quit's finalization; the app-only MSI carries no driver, so app and driver versions stay separate. The previous MSI remains on its release page for rollback.
- **SEC-12 — Abuse resistance.** Bound input size/depth, resource counts, request rate, event queues, decompression, plugin scan time, and operation concurrency. Fuzz parsers/compiler/import and driver bridge inputs at their own trust boundaries. Rejected requests must not consume realtime resources or modify state.
- **SEC-13 — Network audio boundary.** Network audio (GRAPH-16) exists only while a session containing a Network Send or Network Receive node is prepared, and only to or from the addresses the user entered. A sender transmits only to its configured address. A receiver binds only its configured UDP port, accepts datagrams only from its configured sender address, validates magic, version, format, rate, and exact length before use, and bounds every queue. Network packets reach only bounded audio parsing and transport freshness negotiation, never application commands, files or executable code. Network I/O and cryptography stay off realtime threads. An optional pairing key (blank, or 16–128 printable characters, set on both nodes) enables encrypted version-3 transport: XChaCha20 with a fresh CSPRNG 24-byte nonce per packet and an independently derived HMAC-SHA256 authentication context. The 16-byte truncated tag covers the header, receiver token, nonce and ciphertext; verify it in constant time before decryption. A fresh 16-byte CSPRNG sender challenge authenticates the response supplying the live receiver's 16-byte CSPRNG token. Only an outstanding challenge may select a token. Reconfirm periodically; restarting the receiver or changing its key or negotiated peer invalidates prior tokens. Captured packets cannot establish freshness or play after receiver restart. Within the live token, retain the per-stream 64-packet replay window over the last eight stream IDs. Paired receivers reject plaintext v1 and authenticated-but-unencrypted v2, with an update hint for old senders; both peers must update together. Unpaired receivers reject paired data. Count pairing failures and replays separately from address rejections and show them on the node. Without a key, the stream remains plaintext and unauthenticated beyond the source address, and the UI warns "Not paired". Use a trusted local network; encryption does not hide addresses, timing or packet sizes, and captured authenticated negotiation can be replayed to cause loss but cannot restore an old receiver token. Weak user-chosen keys remain vulnerable to offline guessing (use **Generate**). The key is session data: never log it, include it in diagnostics, or show it in change summaries. Windows Firewall prompts remain the user's choice. This version-3 extension is authorized by the 2026-11-01 code-review fix request and its active-plan freshness decision.
- **SEC-14 — Remote MCP transports (2026-10-11).** MCP protocol support is vendor-neutral; transports and relays may be provider-specific. OpenAI Secure MCP Tunnel is an optional outbound-only transport for ChatGPT, not the MCP server and not a Cowork connection. Keep its runtime API credential in current-user DPAPI-protected storage, never in UI text, command arguments, logs, or support bundles; never retain the Platform admin key. Each remote transport uses a distinct enrolled client identity and the existing scoped grant path. A transport does not authenticate as the local owner, grant scopes, or bypass backend authorization. Connect only after explicit user action and clear disclosure; automatic startup is off unless separately opted in. A future generic remote endpoint must use authenticated Streamable HTTP, a reviewed OAuth/client enrollment and revocation design, and a secure outbound relay or hosted service when the app is behind NAT. Do not expose the REST API, allow anonymous public access, or enable a LAN MCP listener as a substitute. No raw audio or media is exposed through MCP. Test credential redaction, process shutdown, revocation, denied grants, replay/rate bounds, and restart behavior for every transport.
- **SEC-15 — Application integrations (DEC-22, 2026-10-23).** Only OBS Studio has a write path. AudioRouter connects as a client to OBS's WebSocket server on `127.0.0.1` only, after the user chooses Connect, and never listens. It reads the server password from OBS's own settings for this Windows user (`%APPDATA%\obs-studio\plugin_config\obs-websocket\config.json`) or takes one the user pastes. The password stays in the memory of the backend's OBS thread while connected: it is never stored, journaled, logged, returned by any method or shown. The stream key and other OBS files are never read. Writes are limited to the audio device and mute of existing audio sources, at most 16 per change, each from a `previewId` that is at most 5 minutes old and tied to the inspection it was built from; apply and restore revalidate the scene collection and source UUID immediately before each write and address the source by UUID, never by a reused name. Missing identity, a renamed/replaced source or a changed setting prevents that write. Sources without a reported UUID remain read-only. OBS has no atomic compare-and-set across requests; a concurrent change between validation and a write remains a protocol limitation. Every apply keeps the previous values for **Restore previous OBS settings**. Connecting and changing OBS require the `integrationWrite` scope, which only the enrolled desktop shell holds; MCP, CLI and enrolled third-party clients have read access only, and the HTTP adapter refuses the write methods with 403 even though it forwards with the desktop grant. Discord and Windows settings are read only. Inputs are bounded (4 MiB messages, 16 MiB scene file, 64 sources, 256-byte names).

## Authorization UX

Security repair (2026-11-05): pipe-connected MCP requests carry a current-user
DPAPI-protected credential for the adapter's configured enrollment identity.
The backend resolves the current grant on every request, so role changes and
revocation affect running sidecars. Only requests originating in the hosting
desktop process may use its desktop grant; raw external pipe callers are
read-only. Pipe peers must share the Windows user and logon; clients check
the server before sending payloads, and a reserved first instance prevents
pipe-name squatting between requests. Same-user malicious code remains outside
this boundary, including code able to recover the user's DPAPI credentials.

`fileExport` is a separate desktop-only scope, never included in built-in MCP
roles. The native Save dialog calls `sessions.approveExport` after destination
and overwrite consent. That approves exactly one local `.audiorouter` path for
five minutes and is consumed by `sessions.exportFile`. Network/device paths,
mapped network drives, traversal and reparse ancestors are refused. A changed
destination requires new consent. Neither approval nor export is forwarded by
HTTP; scripts may read the session JSON through `sessions.export`. Approval
is temporary and is lost on backend restart.

The optional [localhost HTTP adapter](16-local-http-api.md) uses a bearer token
saved encrypted with current-user Windows DPAPI and the existing desktop grant.
It is retained until explicit regeneration; the listener stays stopped at launch.
It does not grant additional scopes. Local-network control exists only when
the user picks one of this PC's private addresses in the API page (HTTP-09,
2026-10-04): unencrypted HTTP with the same token, private/link-local peers
only, never all interfaces, off at launch. Exact origin/Host checks and bounded requests are
required alongside authentication.

The explicitly local desktop shell may hold `recording.write` so the user can
start an intentional recording in an approved root. This does not imply
`audio.capture` or `devices.admin`; endpoint capture/preparation remains a
separate authorization decision. Remote, CLI, and MCP grants do not inherit
the desktop-shell scope.

Decision (2026-10-01, user-approved after release 0.0.1 refused Play on a
fresh install):
- **The consent:** endpoint preparation for Play (`devices.admin`) is that
  separate decision, made once by the user in the desktop window. The first
  Play asks "Allow AudioRouter to use your audio devices?".
- **Storage and effect:** `devices.setAccess` persists the answer in the local
  database. While it is true, the desktop shell's grant (only that grant)
  includes `devices.admin`.
- **Who can set it:** only the desktop shell's grant may call
  `devices.setAccess`. The localhost HTTP adapter refuses it. CLI, MCP and
  remote grants can neither set it nor gain from it.
- **Withdrawing:** Setup withdraws it.
- **The localhost API:** it shares the desktop grant, so after consent it can
  start Play too (StreamDeck). File and folder path parameters over HTTP must
  point to this PC; network folders remain available in the AudioRouter window.
- **Network locations (2026-11-21):** opening a UNC path or mapped network
  drive offers the user's Windows credentials to that host. The backend
  refuses a network location in any file or folder parameter, at any depth,
  for every grant except the desktop window's (MCP and enrolled pipe
  clients; local CLI commands acting on a database directly run as the
  user and are not refused),
  unless the targeted session already holds that exact location (chosen in
  the window and sent back unchanged in a whole-session candidate);
  the HTTP adapter, which forwards with the window's grant, applies the same
  rule itself. Local device paths (`\\.\pipe\…`, the bridge device, verbatim
  `\\?\C:\…`) are not network locations.
- **Client enrollment (2026-11-22):** the HTTP adapter shares the window's
  device-administration grant after consent, so it refuses `clients.authorize`
  and `clients.revoke` (403); enrolling or removing an assistant is the
  window's decision. The backend also refuses a client revoking its own
  identity, so the window cannot be locked out of its own backend.
- **Decision (2026-11-22, owner: "Option b"): stored reads are Read.**
  Evidence: [second API/MCP review](../plans/archived/2026-11-24-api-mcp-quality.md#r2-1-high-13-default-mcp-tools-can-never-succeed).
  `recordings.list`, `recordings.get`, `recorders.list`, `plugins.list` and
  `plugins.inventory` only return data AudioRouter already stored (recording
  metadata, live recorder status, the remembered plugin scan). They need `read`
  instead of `record` or `pluginScan`, so every enrolled assistant can use
  `list_recordings`, `get_recording`, `list_live_recorders` and `list_plugins`.
  Nothing else changes: starting or stopping a recording, editing or
  renaming one, and `plugins.buses`, `plugins.programs` and
  `plugins.prepareUpdate` (which run plugin code) still need `record` or
  `pluginScan`, which no MCP role holds. Those assistant tools are removed
  from the default list and say so. Rollback: restore the five permissions in
  `API_METHODS`.
- **Decision A1 (2026-11-27, owner: "A1: Yes", option (a)): per-client
  recording opt-in.** Goal stated by the owner: as much flexibility as
  possible for API and MCP users. The window's Connected clients panel has an
  **Also allow recordings** box, off by default. `clients.authorize` takes an
  optional `allowRecording` (strict boolean); `grant_for_client` then adds the
  `record` scope to that client's role grant, so the client can call
  `recorders.startRecording`/`stopRecording`, `recordings.setMetadata` and
  `recordings.rename`, and the default MCP tools `start_recording`,
  `stop_recording`, `set_recording_metadata` and `rename_recording`.
  Unchanged: the role grants themselves, choosing the recording folder
  (`recordings.setRoot`, window only), device administration and Play, the
  privacy mute, and microphone fail-closed rules; `record` never opens a
  capture device. Every authorization restates the choice (a role change
  without the tick turns it off), a revocation clears it, and the grant is
  resolved on every request, so a change reaches a live MCP sidecar at once.
  Only the window can authorize (an assistant cannot hold the scope that
  `clients.authorize` needs, and REST refuses it with 403). The flag is a
  `control_settings` row (`clientRecording:<clientId>`), not a schema change,
  so an older build ignores it and its clients lose the opt-in. Tests:
  `recording_opt_in_is_per_client_off_by_default_and_cleared_by_revocation`,
  `real_mcp_pipe_honors_the_recording_opt_in_and_its_live_removal`. Rollback:
  remove the parameter and the scope addition; stored rows are then ignored.
- **Unchanged:** driver installation still needs Windows elevation.

Show the concrete action and affected resources: for example, “Allow this client to edit Gaming and record under D:\\Recordings.” Do not ask for a universal “AI access” grant. Existing grants may persist until revoked, with last-used time and scope visible. Driver install uses Windows elevation; granting API device administration alone cannot bypass the OS prompt.

Do not add confirmation to every gain tweak. Require specific authorization where it matters: first client enrollment, newly permitted capture/file roots, driver lifecycle/elevation, and destructive file actions. Read-only inspection works with read scope and does not activate audio.

## Required negative tests

Another user cannot open the control pipe or bridge. A stale/revoked client cannot mutate. An untrusted page cannot invoke the shell. A plugin name containing tool instructions/HTML remains text. A crafted bundle cannot write outside staging. A generic MCP API tool cannot elevate a client grant. A slow telemetry consumer cannot starve audio. Reusing a grant under another Windows logon cannot recover old audio buffers. These results are part of M07/M08 evidence, not claims based solely on architecture diagrams.

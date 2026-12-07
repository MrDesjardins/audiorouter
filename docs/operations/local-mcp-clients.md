# Local MCP clients (Codex, Claude Code, Claude Desktop, ChatGPT desktop)

AudioRouter exposes one local stdio MCP server. Any client that can launch a
local command can use it. Open Settings → AI assistants (MCP) → On this PC,
then follow **Connect your AI assistant**. The entry uses the installed
`audiorouter-cli.exe`, this app's database and named pipe, and the connection
name you choose.

## One launch definition

Every format uses the same ordered arguments:

```
mcp serve --client-id <connection> --database <database> --pipe <pipe>
```

Use the exact paths the page shows. There are no placeholders, runtime keys or
inherited grants in a local entry. The connection name is the enrollment ID, not
the vendor's server entry name (`audiorouter`).

## Merge, don't replace

AudioRouter only displays text. It never opens, reads or rewrites a vendor
configuration file, so a mistake in the app cannot touch other servers.

- **Codex (config.toml):** add the `[mcp_servers.audiorouter]` block to the
  file, or update the command and arguments in that existing block. Keep every
  other server and setting. Do not create a second `audiorouter` entry.
- **Claude Code:** run `claude mcp get audiorouter` first. If an entry exists,
  update or remove that one entry; otherwise run the shown `claude mcp add
  --scope user --transport stdio audiorouter -- ...` command once. Restart
  Claude Code or reconnect the server. Do not use `${` in the connection name
  or paths; Claude Code expands environment variables when it launches MCP.
- **Claude Desktop (Chat):** Settings → Developer → Edit Config. Add the shown
  server under `mcpServers`, keep other entries, save, then restart Claude
  Desktop.
- **ChatGPT desktop (local host):** where the desktop app exposes Settings →
  MCP servers, choose STDIO and enter the executable and arguments separately,
  or merge the shown TOML into that host's shared Codex configuration. Keep
  other servers, then restart. Hosted ChatGPT cannot launch this local command;
  its existing OpenAI tunnel is a separate setup. Cloud Cowork cannot launch
  the command either and would need a remote MCP connection.

## Read-only first

On a fresh install, first allow AudioRouter itself to use devices in
**Settings → Device access**. This is required for the window to manage client
enrollment; it does not give the assistant device access.

A new connection starts as **Observer** in Client permissions. Authorize the
exact name there; the guide preselects the same name. Existing roles and the
recording opt-in are preserved: matching an existing client preselects its
current role, and a brand-new identity starts at Observer with recordings off.
If the grant changes while the form is open, AudioRouter reloads the current
permissions. Review the role and recording setting before authorizing again.
Enrolling a missing or revoked client from the Cowork export or ChatGPT tunnel
action grants Observer only and does not change an existing higher role.

## Two different checks

- **Check local access** runs a bounded, read-only `describe_capabilities`
  request through the installed command against this app's backend. It cannot
  enroll a client, change the graph or read audio. It answers one question: does
  the local command work for this exact connection name right now?
- **Verify assistant connection** arms a fresh window, then asks you to have the
  assistant call the default read-only `list_sessions` tool within two minutes.
  Read the result under **Verify assistant connection** in AudioRouter. It counts
  only a successful `list_sessions` from that exact client after the arm time,
  while the client is still authorized. A `describe_capabilities` preflight,
  stale activity, another client, another tool, a failed request or a revoked
  grant never shows verified. Only a fresh read received by this window's
  backend counts. Use the CLI from the same AudioRouter installation so it can
  report the read correctly.
  Verification proves receipt of a fresh read; it
  does not attest the vendor identity, conversation state or ongoing
  connectivity.

If verification is unavailable (an older version, a window using an external
backend, local Cowork, or the ChatGPT tunnel), look for a successful
`list_sessions` from the matching client after your prompt in **Recent MCP
activity**. This is a diagnostic, not a receipt from the window's backend.

## Revoke and roll back

Reauthorizing a client rewrites its role and recording choice. To remove access,
revoke the connection in Client permissions; the vendor entry remains until you
delete it in that assistant. Delete the single server entry you added, or restore
the previous AudioRouter entry if you updated it.

Downgrading the app is a separate operation. Older binaries refuse schema v6.
Do not launch one against a raw pre-migration backup because the backup may
contain grants you later revoked. Use the current desktop's recovery flow to
restore sessions with client grants and recording opt-ins cleared. There is no
supported in-place downgrade.

## Troubleshooting

- Missing CLI: repair or update AudioRouter; the entry needs the packaged
  `audiorouter-cli.exe`.
- CLI stopped connecting after an update: an assistant entry that still points
  to an older copy of the executable may reject the upgraded database. Replace
  that entry's executable with the current path in **AI assistants (MCP)**,
  then restart the assistant or reload the connection.
- Backend error: confirm the exact connection name is authorized as Observer and
  AudioRouter is running.
- Timeout: reconnect the app and retry. Only one local preflight runs at a time.
- Assistant cannot see AudioRouter: confirm the entry name is `audiorouter`, the
  arguments are unchanged, and the assistant was restarted after the edit.

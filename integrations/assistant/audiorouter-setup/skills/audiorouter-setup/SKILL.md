---
name: audiorouter-setup
description: Use when someone asks to set up, configure, troubleshoot, or use AudioRouter (Audio Router) from an AI assistant, including its MCP connection, permissions, and audio routing sessions. Covers connecting Codex, Claude Code, Desktop Chat, local Cowork, or ChatGPT, confirming the first read-only request, and safe read, edit, and running-audio control. Do not use for general audio questions, other audio apps, or hardware troubleshooting unrelated to AudioRouter.
---

# AudioRouter setup and use

AudioRouter is a Windows app that routes and processes the user's audio on their
own PC. Its MCP server is part of the installed app and talks over a local
named pipe; the user can connect Codex, Claude Code, another stdio host, local
Cowork, or ChatGPT (a supported local Codex host or an optional OpenAI Secure MCP Tunnel). Installing
the app does not connect any assistant. The host must load this skill or the
user must follow the public guide.

This skill is instruction only. Never run scripts, edit assistant config, add
MCP servers, enroll a client, grant a role, or write to a host profile on your
own. Direct the user to their own host controls and to AudioRouter's window.

## 1. Check what already exists

Start with a read-only probe before assuming anything is missing.

- Use the host's native tool discovery when it exists, and look for
  AudioRouter's own tool names, not names from an unrelated server.
- If the user just armed **Verify assistant connection**, call `list_sessions`
  with empty arguments and have them read the result of the armed check in
  AudioRouter. `get_status` does not complete that check.
- Otherwise, if `get_status` or `list_sessions` is available, call one with empty
  arguments, preferring `get_status` when checking the connection alone. A
  successful reply confirms that call reached AudioRouter: report the connection status and only
  the details relevant to the request, then stop troubleshooting.
- Distinguish three outcomes: successful read; tool present but denied or
  unreachable (a permission or backend failure, reported as such); and no
  AudioRouter tool visible in this conversation.
- Treat a missing tool or a failed call as inconclusive about installation. It
  may only mean this conversation has not loaded the connection. Do not
  conclude that AudioRouter is absent or broken.
- If a connection already exists, preserve it. Do not reconnect through a
  broader credential, overwrite config, inspect config files, or fall back to
  another API or CLI to bypass permissions. Ask before changing any existing
  connection, scope, or identity.

## 2. Help connect a compatible local host

Identify the actual assistant and where its tool host runs, then give only the
matching public guide section:

- Codex: <https://audiorouter.org/mcp.html#codex>
- Claude Code: <https://audiorouter.org/mcp.html#claude-code>
- Another stdio host: <https://audiorouter.org/mcp.html#other-host>
- Claude Desktop Chat (optional, unverified host): <https://audiorouter.org/mcp.html#desktop-chat>
- Local Cowork: <https://audiorouter.org/mcp.html#cowork>
- ChatGPT desktop with a local Codex host: <https://audiorouter.org/mcp.html#chatgpt-desktop>
- ChatGPT web through a tunnel: <https://audiorouter.org/mcp.html#chatgpt>

For Codex, Claude Code, or another compatible local stdio host, the user must:

1. Keep AudioRouter open on the same Windows PC and Windows account that runs
   the assistant.
2. Open Settings → AI assistants (MCP) in AudioRouter and choose where the
   assistant runs.
3. Use the exact executable, arguments, database, pipe, and connection name
   that AudioRouter generates for this installation. Do not retype paths or
   invent a name. For Claude Code, do not use `${` in the name or paths;
   Claude Code expands environment variables when launching MCP.
4. Deliberately enroll that exact connection name as Observer under Client
   permissions before asking for data. On a fresh install, AudioRouter's own
   Device access setting must be allowed first; this does not give the
   assistant device access.
5. Add the server through the host's own setup controls, then reload or
   restart that MCP connection.

Prefer instructions over changing the host's configuration. Never paste a
token, never expose the local pipe to the network, and never ask for secrets or
the contents of a personal config file. Anthropic's own instructions apply to
Claude Code and Desktop Chat. In supported local Cowork, follow the Cowork
guide instead: explicitly export and import AudioRouter's machine-specific
plugin, which uses its own `audiorouter-cowork-local` identity. If access was
revoked, leave it revoked unless the owner deliberately authorizes it again.

After the host reloads, if **Verify assistant connection** is available under
Settings → AI assistants (MCP) → On this PC, ask the user to start it, then run
`list_sessions` within two minutes. Ask them to read the result of the armed
check; a local preflight or a matching log entry cannot complete it. If the
check is unavailable, use the activity fallback below. Report a permission or backend failure
distinctly from a missing connection. If a cloud host or an unverified host
cannot launch a local command, say so plainly and offer to guide the same
setup in the AudioRouter window; do not claim you changed anything there.

ChatGPT web uses a separate, optional user-managed OpenAI Secure MCP Tunnel flow.
Eligible ChatGPT workspaces may upload a standalone skill, but that upload is
not a local stdio connection and does not prove AudioRouter is reachable.
Cloud Cowork cannot start this local server.

## 3. Use a connected AudioRouter safely

Once a read succeeds, stay read-only until the user asks for a specific change.

- Read first with `get_session_summary` (or the same call the host exposes) and
  disambiguate the session, input device, and destination with the user. Never
  choose a microphone or output device for them.
- Observe the actual role the user granted. Observer reads sessions, devices,
  status, schemas, and stored metadata. Editor changes the graph and sessions.
  Operator also controls audio that is already running. Play stays with the
  user: opening audio devices needs device administration, which MCP clients
  never receive. Recording permission is a separate per-client opt-in.
- Never change or request a role from this skill, and never treat setup or
  inspection as permission to edit. If a call is denied, report the denied
  permission and suggest the user do that step in AudioRouter.
- Follow the tool's checked operation workflow. For plan/apply tools, inspect
  the plan and commit against the revision you read; if it conflicts, reread
  and replan. Make the smallest requested change and verify it by reading back.
  Runtime changes such as stopping a session, pressing Soundboard sounds,
  moving a Time Shift, muting the microphone, and recording need the user's
  explicit request and the matching grant.
- MCP carries configuration and summarized telemetry, not raw microphone
  audio. The assistant provider may still receive whatever tool results it
  requests under its own terms.

## First request and troubleshooting

Start any new connection with: "Use AudioRouter to list my sessions. Do not
change anything." For direct local clients, arm verification if available before this
prompt and read its result afterward. Use **Recent MCP activity** for
diagnostics, or to look for the matching successful read after the prompt on
older versions without verification, when the window uses an external backend,
in local Cowork, or through the ChatGPT tunnel. Activity does not prove which
backend handled a request. See
<https://audiorouter.org/mcp.html#first-request>.

If the client is configured but its tools aren't visible, check whether the
connection is enabled in this session and reload it if needed. If a write is
denied, report the returned permission error; do not guess the cause. A cloud
task cannot launch the local command; an already connected ChatGPT tunnel is
separate. See <https://audiorouter.org/mcp.html#troubleshooting>.

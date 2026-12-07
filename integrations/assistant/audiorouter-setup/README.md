# AudioRouter assistant setup skill

An instruction-only Agent Skill that helps an AI assistant recognize an
AudioRouter (Audio Router) setup or configuration request, use an MCP
connection that already exists, or guide the user through connecting one and
verifying the first read.

Installing this skill and connecting AudioRouter are two different steps:

- **The skill** teaches the assistant how to behave. It contains no code, no
  hooks, no MCP server, no credentials, and no automatic enrollment.
- **The connection** is configured by the user in their assistant and
  authorized in AudioRouter. Until that happens, the assistant cannot call
  AudioRouter, and the skill cannot make it.

The assistant must still find this skill, or the user must follow the public
guide. Installing AudioRouter does not announce it to arbitrary assistant
conversations.

## What is in this directory

```text
integrations/assistant/audiorouter-setup/
  .claude-plugin/plugin.json                         # Claude Code plugin manifest
  skills/audiorouter-setup/SKILL.md                  # the canonical skill
  README.md                                          # this file
```

The same `skills/audiorouter-setup` directory is the standalone skill for
Codex and other hosts that load Agent Skills.

## Load the skill

- **Codex:** copy `skills/audiorouter-setup` into `$HOME/.agents/skills/` (or
  the repository's `.agents/skills/`) so the path is
  `…/skills/audiorouter-setup/SKILL.md`, then start a new session.
- **Claude Code:** from the repository root, start Claude Code with this
  plugin directory:

  ```powershell
  claude --plugin-dir integrations/assistant/audiorouter-setup
  ```

  The plugin manifest is minimal on purpose: one skill, no marketplace, no
  default MCP server, no hooks, and no tool preapprovals.
- **ChatGPT:** eligible ChatGPT workspaces can upload standalone skills,
  subject to OpenAI's policy. See
  [Skills in ChatGPT](https://help.openai.com/en/articles/20001066-skills-in-chatgpt).
  Uploading a skill is not a connection: it does not open the local stdio
  command, and AudioRouter must still be reached through the separate
  optional Secure MCP Tunnel flow.
- **Local Cowork:** the existing, machine-specific Cowork plugin ZIP from
  AudioRouter is a separate connection export. Do not replace it with this
  skill; see the [Cowork setup runbook](../../../docs/operations/cowork-mcp.md).

`--plugin-dir` loads the plugin for that Claude Code session without installing
it. To invoke it directly, use `/audiorouter-setup:audiorouter-setup` in Claude
Code or select `audiorouter-setup` from `/skills` in Codex.

## Connect AudioRouter

The assistant will offer the matching public guide section. You can also follow
it without installing the skill. These steps are for direct local stdio hosts
such as Codex and Claude Code; for Cowork or ChatGPT web, follow their guide
sections below instead.

1. Install and open AudioRouter on the Windows PC that owns the microphone and
   speakers, using the same Windows account as the assistant.
2. In AudioRouter, open Settings → AI assistants (MCP) and choose where the
   assistant runs.
3. Create a distinct connection name and authorize that exact name as
   **Observer** under Client permissions. Observer reads sessions, devices,
   status, and metadata; it cannot change anything.
4. Add the local server in the assistant with the exact executable, arguments,
   database, pipe, and name that AudioRouter shows. Do not retype paths or
   invent a name, and do not paste a token. Claude Code expands environment
   variables when it launches MCP, so its connection name and paths must not
   contain `${`.
5. Reload the assistant's MCP connection or restart the assistant.
6. In AudioRouter, click **Verify assistant connection** if available. Within two minutes of starting the check,
   ask the assistant to list your AudioRouter sessions without changing
   anything. Read the result under **Verify assistant connection**; it looks
   for a fresh, successful `list_sessions` from that exact client.

Use **Recent MCP activity** for troubleshooting. If verification is unavailable
(an older version, a window using an external backend, local Cowork, or the
ChatGPT tunnel), look there for the matching client and a successful
`list_sessions` after your prompt. The activity view does not prove which
backend handled the request.

Per-client guide sections:

- [Codex](https://audiorouter.org/mcp.html#codex)
- [Claude Code](https://audiorouter.org/mcp.html#claude-code)
- [Desktop Chat (optional, unverified)](https://audiorouter.org/mcp.html#desktop-chat)
- [Local Cowork](https://audiorouter.org/mcp.html#cowork)
- [ChatGPT desktop with a local Codex host](https://audiorouter.org/mcp.html#chatgpt-desktop)
- [ChatGPT web through a tunnel](https://audiorouter.org/mcp.html#chatgpt)
- [Another stdio host](https://audiorouter.org/mcp.html#other-host)
- [First request](https://audiorouter.org/mcp.html#first-request)

Local hosts must run on the same PC as AudioRouter. ChatGPT desktop can use
stdio when its local Codex host supports it. ChatGPT web cannot directly launch
the local command; it uses the optional OpenAI Secure MCP Tunnel instead.
AudioRouter does not expose a public HTTP listener or remote MCP endpoint.

### Roles and limits

- **Observer** reads sessions, devices, status, schemas, and stored metadata. A
  safe default for setup checks and questions.
- **Editor** creates and changes sessions, tools, and connections.
- **Operator** also controls audio that is already playing: starting or
  stopping Soundboard sounds, playing or pausing an Audio file, moving a Time
  Shift, resetting a Meter, muting the microphone, or stopping a session.
- **Play stays with the user.** Opening audio devices needs device
  administration, which MCP clients never receive, so the user presses Play in
  AudioRouter.
- **Recording** is a separate per-client opt-in under Connected clients. It is
  off by default, and revoking the grant clears it.
- MCP carries configuration and summarized telemetry, not raw microphone
  audio. The assistant provider may still receive the tool results it
  requests, such as session names and settings, under its own terms.

The skill never changes a role, enrolls a client, or edits host configuration.

## First-run walkthrough

Run this once after loading the skill, before connecting, to see the intended
behavior:

1. Start a new assistant session with the skill loaded.
2. Ask: "Help me configure AudioRouter."
3. The assistant should check for AudioRouter tools, report that none are
   visible in this conversation, and offer the guide section for your host.
   It must not claim AudioRouter is uninstalled.
4. Follow the connection steps above, then reload the assistant.
5. For a direct local host, start **Verify assistant connection** when
   available. Ask: "Use AudioRouter to list my sessions. Do not change anything."
6. Read the armed result in AudioRouter. If the control is unavailable or you
   are using Cowork or the tunnel, use **Recent MCP activity** to look for the
   matching successful read after your prompt. For a permission denial, check the
   exact client identity and its current grant in AudioRouter. If the backend
   is unreachable, check that AudioRouter is running and the host uses its
   current setup values.

## Validation walkthrough

These checks exercise the packaging and documentation shape without changing
an installed profile or sending a model request:

```powershell
claude plugin validate --strict integrations/assistant/audiorouter-setup
powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\docs.ps1
git diff --cached --check
```

For a native Codex skill listing check, copy `skills/audiorouter-setup` into a
disposable project's `.agents/skills/` and use the Codex `app-server`
`skills/list` method (or an equivalent native listing) against that project.
This reads metadata only.

What the checks prove: the plugin manifest and skill frontmatter are valid,
the repository documentation links still resolve, and the diff has no
whitespace errors (stage the new files before checking the staged diff). They
do not prove that a host auto-matches this skill, that an eligible ChatGPT
workspace can upload it, or that an MCP connection works. Those
need the attended first-run walkthrough with the user's own account.

## Undo and removal

- **Remove the skill:** delete the copied skill directory (`$HOME/.agents/skills/audiorouter-setup`
  or the repository `.agents/skills` copy) or stop loading the plugin with
  `--plugin-dir`. Uninstalling the skill does not touch audio routing.
- **Revoke the connection separately:** in AudioRouter, open Client
  permissions and revoke that exact client name, including the separate
  recording opt-in if it was granted. Removing the server from the
  assistant's configuration or restarting the assistant does not revoke its
  AudioRouter grant by itself.
- **ChatGPT:** disconnect the tunnel in AudioRouter and revoke the OpenAI
  runtime key on the OpenAI Platform if it is no longer needed.
- **Cowork:** revoke `audiorouter-cowork-local` and uninstall the plugin in
  Cowork. Deleting the ZIP alone does not revoke access.

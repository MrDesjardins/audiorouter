# AudioRouter assistant setup skill — 2026-12-06

## Objective and requirements

An assistant that already has the skill can recognize AudioRouter setup and
configuration requests, use the existing MCP integration if reachable, or
guide the user to the right setup and verify the first read. This covers the
discovery portion of AUTO-06/08/13, safe use under AUTO-09/10/11 and SEC-02/03/04,
and the existing ChatGPT boundary under AUTO-16/17. It supports the beginning
of M07 UC-10 without changing the protocol, enrollment or any audio operation.
The host must have loaded the skill or discover the public guide itself: an MSI
install does not announce AudioRouter to arbitrary assistant conversations.

## Prerequisites and design decisions

- Base `e62d11aac`; clean `feature/mcp-discovery-skill`. The parent will integrate
  the independently developed guide (`9f388239`) and companion UI changes.
  The guide's canonical URL is `https://audiorouter.org/mcp.html`. Per-client
  anchors: `#codex`, `#claude-code`, `#desktop-chat`, `#cowork`, `#chatgpt`,
  `#other-host`; first-call instructions: `#first-request`.
- Put a single canonical, instruction-only Agent Skill at
  `integrations/assistant/audiorouter-setup/skills/audiorouter-setup/SKILL.md`.
  The enclosing directory is also a Claude Code plugin with a minimal
  `.claude-plugin/plugin.json` and a README. Codex loads the same inner skill
  directory as a standalone skill from `$HOME/.agents/skills` (or repository
  `.agents/skills`), per [OpenAI's skill documentation](https://developers.openai.com/codex/skills).
  Claude Code loads the plugin with `--plugin-dir` and discovers skills there
  per [Anthropic's plugin documentation](https://code.claude.com/docs/en/plugins/overview.md).
  No marketplace listing, default MCP server, hooks, scripts, hard-coded
  paths or tool preapprovals. No installation into the developer's profile.
- Eligible ChatGPT workspaces can upload standalone skills subject to policy
  ([OpenAI Help](https://help.openai.com/en/articles/20001066-skills-in-chatgpt));
  give a separate path to those instructions, without promising an upload
  format unsupported by the retrieved docs or claiming that it opens stdio.
  ChatGPT connecting to AudioRouter is a separate, optional user-managed
  Secure MCP Tunnel flow under AUTO-16. No generic remote transport expansion.
- The existing [local Cowork ZIP](../../operations/cowork-mcp.md) is a
  separate machine-specific connection export built by `cowork_plugin.rs`.
  Keep it intact. Desktop Chat uses local stdio where supported; Claude Code
  plugin loading, desktop Chat config, and a local Cowork task are distinct.
  Cloud Cowork cannot run this local server. No source changes in the shell,
  backend, UI, public guide/catalog, or packaging workflows are required.

## Ordered implementation

1. Write concise, standard frontmatter with a matching directory/name and
   description that covers "configure AudioRouter", "Audio Router", routing,
   and MCP setup/troubleshooting without triggering on generic audio requests.
   Leave implicit activation available wherever the host supports it.
2. Check current-session tool availability first (use native tool discovery if
   exposed). Try AudioRouter's read-only `get_status` or `list_sessions` with
   empty arguments when available; distinguish verified read, tool present but
   denied/unreachable, and not visible in this conversation. Treat missing
   discovery or a failed call as inconclusive about installation. Never
   use matching names from unrelated tool servers. Observe existing connection
   and preserve its configuration, scope and identity; no automatic reconnect
   through a broader credential, config overwrite, file inspection or fallback
   to another API/CLI to bypass permissions.
3. If missing/unusable, identify the actual assistant and where its tool host
   runs; give only the applicable official guide anchor. For a compatible
   local host, keep AudioRouter open on the same Windows PC/account, use
   Settings → AI assistants (MCP), exact app-generated executable/args and
   client identity, deliberate Observer enrollment, and the host's own setup
   controls. Prefer instructions over changing host config. Retest after the
   host reloads/enables it; confirm Recent MCP activity if the user can see it.
   Report a permission/backend failure distinctly; ask for no secrets or
   personal config contents. If a cloud or unsupported host cannot connect,
   offer to guide the route in the AudioRouter UI without claiming any edit.
4. For connected configuration, read first; disambiguate session/device and
   destination. Observe the actual roles: Observer reads, Editor modifies
   graph/sessions, Operator controls already-running audio, Play stays with
   the human, and recording permission is separate. Follow the tool's checked
   operation workflow and verify requested changes. Never change roles from
   the skill or interpret setup/inspection as permission to edit.
5. In the plugin README explain onboarding, per-host load paths, verification
   prompts, undo (remove skill/plugin and separately revoke any MCP client),
   limits/privacy and the difference between installing the skill and connecting.

## Validation and rollback

- Windows local: run `claude plugin validate --strict integrations/assistant/audiorouter-setup`.
  Confirm native Codex skill listing through `app-server` `skills/list` in
  a disposable project containing a copy in `.agents/skills`, or a native
  equivalent. These verify packaging/metadata without sending model requests
  or changing the installed client's profile. Where practical confirm Claude
  runtime discovery through an isolated native load; do not claim auto-match
  or paid-account behavior from a validator.
- Run `powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\docs.ps1`
  and `git diff --check`. Compare named read tools and anchor targets against
  the shipped MCP catalog and guide commit; review behavior for read success,
  absent tools, denied rights, disconnected backend, and unsupported/cloud host.
- Attended qualification: with an explicitly enrolled Observer on Windows,
  try "Help me configure AudioRouter" before connecting, then ask to list
  sessions after connecting; verify matching Recent MCP activity. Revoke and
  confirm the same assistant identity receives denial, without changing it.
  Workspace upload in ChatGPT and Cowork import need eligible accounts and
  owner interaction; existing CLI/backend qualification is not that evidence.
- Rollback: revert this slice; for installed copies remove the skill or stop
  loading the plugin. Remove any connection separately in the host and revoke
  its AudioRouter client only at the owner's request.

## Evidence and handoff

GPT-6.2 Sol wrote the plan; OpenCode `crowbot/deepseek-v4.1-flash` (CHEAP)
implemented the skill, README and Claude Code manifest. Lead review separated
Cowork's export from common stdio setup, distinguished permission errors from
backend failures, and tightened data minimization and revision-conflict advice.

- Windows, Claude Code 2.1.335: `claude plugin validate --strict
  integrations/assistant/audiorouter-setup` passed and listed the namespaced
  skill. Missing listing icon and marketplace-install advice concern catalog
  publication only; this source package is loaded locally with `--plugin-dir`.
- Windows, Codex CLI 0.173.0: isolated `app-server` over stdio, `initialize`
  then `skills/list` with `cwds` pointing at the disposable project's
  `.agents/skills` copy, returned `audiorouter-setup` enabled in `repo` scope
  with no discovery errors. Codex warned it would not create PATH helpers
  with `CODEX_HOME` under Windows Temp; helpers are unnecessary for listing.
  Windows briefly held that temp directory after exit; it was cleaned up in
  a subsequent command. No model calls or changes to a real client profile.
- Documentation acceptance passed: 371 Markdown files, 2,207 local links.
  Checked all eight public guide anchors in `9f388239` and the skill's three
  named tool schemas in the CLI catalog. The staged diff passed whitespace
  checks and review against the success/missing/denied/unreachable scenarios.
- Claude conversational loading/auto-match, live assistant MCP use and
  revocation, ChatGPT workspace upload, and Cowork import were not exercised.
  Packaging checks do not establish any of these gates.

Next: cherry-pick this slice into the parent integration branch with the
public guide and guided desktop changes, then review the combined diff. The
attended first-run walkthrough is in the plugin README.

# Public MCP setup and discovery — 2026-12-06

## Objective, requirements and scope

Make AudioRouter's existing public MCP page answer setup and troubleshooting
searches for Codex, Claude and ChatGPT on Windows. Covers M07 step 7,
AUTO-06/08/10/13/16 and SEC-01/02/14; preserves the AUTO-17 future boundary.
This companion plan owns the website, its discovery metadata and static checks.
The parent thread owns integration with the separately developed desktop and
assistant skill/plugin changes, and opens the single PR. Local commits only.

Read [M07](../../milestones/M07-automation-recovery.md), [automation](../../spec/11-automation.md),
[security](../../spec/13-security.md), [local evidence](../archived/2026-12-05-local-mcp-completion.md),
[headless setup](../../operations/headless-runbook.md#mcp-stdio),
[Cowork setup](../../operations/cowork-mcp.md), [the ChatGPT example](../../operations/chatgpt-mcp-example.md)
and [site generation](../../../site/README.md#link-previews-sitemap-and-robotstxt).

## Sources and decisions

Official docs checked 2026-12-06:

- [Codex MCP](https://developers.openai.com/codex/extend/mcp): local stdio
  configuration is shared by CLI, IDE and desktop when using the same Codex
  host; user `~/.codex/config.toml` by default (or the configured Codex home).
  Do not imply that web/cloud jobs read or run the PC's config.
- [Claude Code MCP](https://code.claude.com/docs/en/mcp): `claude mcp add`
  accepts user scope and a command after `--`; `claude mcp list` and `/mcp`
  check discovery. [MCP local server guide](https://modelcontextprotocol.io/docs/develop/connect-local-servers)
  documents Claude Desktop Chat's `mcpServers` JSON on Windows under
  `%APPDATA%\Claude\claude_desktop_config.json`. Treat it only as a generic
  stdio option when the local config is available; AudioRouter hasn't qualified
  that host separately. Claude Code's command does not configure Desktop Chat.
- [Claude plugins](https://support.claude.com/en/articles/13837440-use-plugins-in-claude):
  plugin visibility and local MCP execution differ; a synced plugin does not
  make a cloud task or chat able to run its local MCP command. Follow the repo
  runbook for qualified export behaviour and conditional local Cowork support.
- [ChatGPT custom MCP help](https://help.openai.com/en/articles/12584461-developer-mode-and-mcp-apps-in-chatgpt):
  eligible ChatGPT web accounts use Plugins → Add custom MCP server → Tunnel;
  account/workspace controls apply. This path is separate from local Codex MCP
  configuration, even when Codex is used in the ChatGPT desktop app. The
  AudioRouter integration has historical evidence, not a newly connected tunnel.

## Ordered implementation

1. Expand `site/mcp.html` at the existing canonical URL. Use a descriptive
   title, search description, visible short explanation of the bundled server,
   and plain static links/anchors for Codex, Claude Code, local Cowork,
   conditional Claude Desktop Chat, ChatGPT web and troubleshooting. Keep the
   French and Simplified Chinese pages equivalent, with matching IDs, locale
   metadata and existing translated site styling. Keep HTML readable without JS.
2. Lead with download/install and same Windows PC/account running AudioRouter;
   follow Settings → AI assistants (MCP). For direct local clients name and
   explicitly authorize a distinct Observer connection, read Check local access,
   and copy the installed executable, exact client ID, database and named pipe
   from Settings (no guessed path or token; no REST listener needed). Provide
   exact Codex config location, Copy Codex config, merge and reload, and exact
   Claude Code Copy Claude command → Windows PowerShell → restart/reconnect.
   For another stdio host enter executable and args separately; Desktop Chat
   may use a small valid JSON template and vendor link, marked unverified.
   Do not make raw stdio server invocation the primary user smoke test.
3. Keep Cowork export/upload, explicit local-task and policy prerequisites,
   config-only ZIP, matching `audiorouter-cowork-local` identity and revocation.
   Explain ChatGPT separately: existing OpenAI Platform tunnel and restricted
   Tunnels Read + Use runtime key, save securely/connect in AudioRouter, ready,
   select the same tunnel in ChatGPT Plugins, review tools, create/install and
   select in a conversation. Link exact Platform setup and illustrated runbook.
   Distinguish tunnel readiness from a successful ChatGPT request. No localhost
   workaround, public listener, generic cloud MCP, or fixed plan claims;
   send readers to OpenAI for current eligibility.
4. Give a read-only first prompt and point to Recent MCP activity for the
   matching client/outcome. Troubleshoot missing CLI/stale installation, local
   process/backend and identity or path mismatch, client not reloaded/selected,
   revoked/insufficient scope, cloud vs local and tunnel vs plugin setup. Explain
   Observer/Editor/Operator, Play in AudioRouter, separate recording opt-in,
   revocation and absence of raw audio in MCP. Local transport says where the
   tool runs; assistant providers may still see tool results. Distinguish
   removing a config, revoking a grant and revoking an OpenAI runtime key.
5. Keep the existing canonical/hreflang/sitemap/robots pipeline; improve the
   existing static home/manual link labels where useful. No fake registry
   manifest, public MCP endpoint, auto-install or marketplace claim. Use the
   existing social generator for changed titles/descriptions and preserve CSP.

## Verification, risks and rollback

- Site on Windows: run the social generator and its check, `node
  site/generate-csp.mjs --check`, `node site/check-i18n.mjs --strict`
  and applicable site tests. Check changed pages' local targets and anchors,
  localized metadata, sitemap and crawler access; a focused static check may
  pin the discovery contract. Smoke-test external documentation links as
  available; record any service redirects or block. Run `tests/acceptance/docs.ps1`
  and `git diff --check`. No API or guide-catalog changes require regenerating
  the known unrelated translated tool pages.
- Read the whole localized diff, compare commands and permissions to current
  app labels, and report separately any vendor login/entitlement or live client
  smoke not performed. No account, audio, hardware or driver test is required
  for static changes; such evidence cannot be inferred from site checks.
- Rollback: revert the website commit(s); the existing URL, desktop grants and
  transport remain intact. Next: parent reviews/cherry-picks and compares any
  strings renamed by the integrated desktop flow before publication.

## Evidence

Before implementation (Windows): social metadata/sitemap/robots check passed
for 153 pages, CSP check passed, strict i18n matched 104 translated pages, and
documentation acceptance passed for 371 Markdown files and 2,214 local links.

DeepSeek V4.1 Flash CHEAP implemented the three guides and inbound links.
The GPT planning lead reviewed the diff, corrected the local status wording
against the desktop source, clarified the Desktop Chat JSON and ChatGPT plugin
steps, and used the site's loaded responsive card styles for the examples.
Windows verification: social generation and drift check (153 pages, sitemap
and robots), CSP drift, strict i18n (104 pages), all 25 site unit tests,
documentation acceptance and whitespace checks passed. Checked internal guide
anchors in all three locales; all 11 external destinations resolved in the
worker's link smoke. The public URL was already listed in the sitemap.

No live vendor client, account entitlement, browser visual or tunnel run was
performed for this documentation change. The next step is integrated review
in the parent branch, including matching the final desktop labels.

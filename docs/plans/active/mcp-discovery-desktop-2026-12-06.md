# Connect your AI assistant — desktop execution plan (2026-12-06)

Status: implemented and exercised on `feature/mcp-discovery-connect`. This is the desktop slice of the owner's three-thread MCP discovery request. The integration thread owns the final bug-review round, site alignment and single PR. Desktop owns this plan, UI/native bridge, relevant tests and operational documentation.

## Objective and acceptance

An AudioRouter user can choose their assistant, identify and explicitly authorize the exact client as Observer, get a ready-to-use configuration from the installed app, keep other assistant settings intact, and verify that a new read actually reached AudioRouter from that configured client. Requirements: M07, AUTO-06/10/12/13/16/18, SEC-01–05/10/12/14, UI-17/19. Read [M07](../../milestones/M07-automation-recovery.md), [automation](../../spec/11-automation.md), [security](../../spec/13-security.md), [previous setup UX](../archived/2026-11-24-mcp-setup-ux.md) and [local completion](../archived/2026-12-05-local-mcp-completion.md). The prior evidence tested the CLI and transports, and does not establish that the chosen vendor client has installed or used the configuration.

## Decisions and implementation order

1. **Guide from the existing MCP page.** Label the section **Connect your AI assistant** within Settings → AI assistants (MCP). Preserve the existing **On this PC**, **Local Cowork** and ChatGPT tunnel workflows; clarify that the tunnel choice is for the existing hosted ChatGPT path. Under On this PC offer Codex, Claude Code, Claude Desktop (Chat), ChatGPT desktop (local host), and Other local MCP app. Keep existing stable action names where they still apply. Explain that ChatGPT desktop uses the same config as Codex on its local host, when available; direct users to Settings → MCP servers / STDIO and Restart, and never send hosted ChatGPT or cloud Cowork to this local command. CodeMap: `Workbench.tsx`, `App.tsx`, `useWorkbenchStatus.ts`, global field styles and the project localization tooling.
2. **Use one launch definition and preserve settings.** Build the same ordered args for all local formats: `mcp serve --client-id <id> --database <db> --pipe <pipe>`. Use exact installed `mcp_setup_info` values, no copied placeholder, runtime keys or inherited grant, and keep the existing default identity for compatibility. Factor into a small testable helper. Generate Codex TOML (also available for ChatGPT desktop) and separate raw command/args for a desktop STDIO form; a Claude Code user-scope PowerShell command with explicit `--transport stdio` and `--` (check existing entry first via `claude mcp get audiorouter`); a Claude Desktop JSON entry under `mcpServers` with merge-only instructions (`Settings → Developer → Edit Config` where available); and raw executable/JSON args for other hosts. In each case give explicit single-entry add/update instructions, warn not to replace the file or create a duplicate entry, and retain unrelated servers/settings. AudioRouter will not open, inspect or rewrite vendors' config files. Ensure TOML escaping, Windows PowerShell native argument handling and JSON survive installed paths with spaces, apostrophes, Unicode and named-pipe backslashes, without executing arbitrary text. Validate new connection name against backend's byte limit and block unrepresentable/empty values, without silently changing valid existing identities. Keep labels and identifiers distinct (server entry name is not the enrollment ID).
3. **Explicit Observer, preserving current roles.** Before any test, show the selected identity and its persisted grant. Never enroll on open, change selection, copy or probe. Prefer presenting a dedicated, accurately labeled **Authorize as Observer** action using the existing authorized backend path, with no recording scope; distinguish reauthorizing a revoked client. Do not accidentally modify an active Observer/Editor/Operator or recording opt-in; re-read before writing and retain existing advanced Client permissions for deliberate upgrades/revocation. If the existing upsert makes a new one-click authorization unsafe under a concurrent role edit, use the existing explicit permission form instead and reset its preselected role/recording choices for a new guided identity. For existing Cowork export/hosted ChatGPT connect, keep current transport behavior and grants. Their existing actions can enroll Observer when missing/revoked; disclose that before the deliberate action or require a separate explicit authorization, and preserve existing higher roles. Update tests if behavior changes.
4. **Real local preflight.** Add a narrow shell-only `mcp_check_local_access` Tauri command (input client ID, no path or executable parameters); reuse/centralize installed CLI lookup with `mcp_setup_info`, share the existing bounded `verify_local_mcp_for_client` runner, use the shell database/pipe and spawn blocking off the UI/runtime thread. Keep concurrent preflight bounded and return only stable safe status/error categories with localized next steps. Preserve Cowork/tunnel callers and their error behavior. The probe reads `describe_capabilities`; it cannot enroll or mutate the graph. Tests must prove real stdio/pipe success and denied/revoked failure on an isolated fixture and no accidental desktop grant. Window orchestration is not a new control-plane API, so the existing `API_METHODS` and TypeScript contracts are unchanged unless a genuine backend contract change is needed. If needed, obey AUTO-18 in full and have parent regenerate site catalogs.
5. **Verify outside the probe.** Clearly separate **Check local access** from **Verify assistant connection**. For verification, arm an explicit, fresh, time-bounded check for this exact client and ask the user to make the selected assistant call default read-only `list_sessions`. Read the bounded activity feed already exposed via `mcp_activity_list`; count only the exact client, exact tool, fresh timestamp and successful outcome, with current nonrevoked grant and backend available. Any `describe_capabilities` preflight (including legacy recorded ones), stale results, another identity, unrelated tool, failed request, selection change, disconnect or revocation cannot produce verified status. Explain that this proves receipt of a fresh read for the enrolled client and does not attest vendor identity, conversation state or ongoing connectivity. Provide a retry/timeout and actionable failure message. Reset scoped async state on selection changes, discard superseded responses, and reserve status space (UI-17) including idle/loading/missing/error. A manual real assistant action is expected; no hidden assistant call.
6. **Docs.** Update relevant operational runbook(s) and AUTO-13/spec as appropriate; document merge, rollback, first read, revocation and transport boundaries. No public website, skill/plugin package, remote implementation or unrelated release changes. Hand exact new labels to the integrator. Client reference: [OpenAI local host setup](https://learn.chatgpt.com/docs/extend/mcp?surface=cli), [Claude Code stdio](https://code.claude.com/docs/en/mcp.md), [Claude Desktop JSON](https://modelcontextprotocol.io/docs/develop/connect-local-servers) and [Claude Desktop extension/policy options](https://support.claude.com/en/articles/10949351-getting-started-with-local-mcp-servers-on-claude-desktop). No new extension package or vendor entitlement is implied.

## Validation and prerequisites

- Native Windows, pinned Rust and built CLI, a new fixture DB/named pipe, and isolated `LOCALAPPDATA` and WebView profile for any launched shell. Check for running owner shell; never replace/stop it or use its pipe, profile, credentials or app config; use the documented disposable external-backend approach if a packaged check is possible. No audio devices/driver needed. Genuine vendor conversation acceptance requires that client/account; report it separately.
- Unit and dispatcher coverage where changed. Test the actual Workbench click and native invoke data, exact argument ordering, shell/JSON/TOML round trips, missing CLI, no grant on copy/probe, no downgrade, and preflight/fresh activity separation (stale/unrelated/error/revoked/timeout). Keep Cowork and existing ChatGPT tests passing. Run Windows real CLI stdio and pipe suites and dedicated real preflight case with disposable logs. Use the generated args on a real fixture, make the actual read-only `list_sessions` request in a separate client process, and verify outcome sourcing; identify simulated UI activity versus actual IPC.
- Run `npm --prefix ui run format:check`, `lint`, `typecheck:all`, relevant Vitest and Playwright setup/Cowork scenarios. Capture and inspect dark/light/high-contrast via the repo's Edge harness; test fixed position of downstream content during refresh/error/verification. `cargo fmt --all -- --check`, `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`, relevant shell + CLI tests, workspace/shell Clippy as available, `npm --prefix contracts run check:drift`, documentation acceptance and `git diff --check`.

Rollback: revert desktop workstream commits. There is no config rewrite, transport switch or migration. Any client explicitly authorized by a person persists until revoked in Client permissions; the person removes just the AudioRouter entry in their assistant if desired.

## Evidence and next action

Clean branch baseline inspected. Existing local status conflates prior matching activity with readiness and doesn't run a local probe; the real bounded probe already exists for Cowork/tunnel. The desktop UI currently offers Codex, Claude Code and a generic manual setup, and does not have a new-read verification window. Vendor docs above were checked during planning. Next: exact DeepSeek V4.1 Flash CHEAP implements this plan, then GPT lead validates and commits locally for parent integration.

## Implementation log (2026-12-06, DeepSeek V4.1 Flash CHEAP)

- `ui/src/mcpLocalSetup.ts` (new): one ordered launch definition plus TOML,
  Claude Desktop JSON, Claude Code PowerShell and generic STDIO builders; UTF-8
  byte validation at the backend's 128-byte limit. `ui/src/mcpLocalSetup.test.ts`
  covers spaces, apostrophes, Unicode, pipe backslashes, ordering and rejection.
- `Workbench.tsx`: On this PC offers Codex, Claude Code, Claude Desktop (Chat),
  ChatGPT desktop (local host) and Other; merge-only copy text; a real
  **Check local access** button and a separate **Verify assistant connection**.
  The old activity-derived readiness text is gone. Verification matches only the
   exact client, the `list_sessions` tool, `outcome: ok`, a timestamp strictly
   after arming and within two minutes, a current non-revoked grant and a connected backend; it resets on
  selection change and times out after two minutes. Status slots keep a reserved
  height (UI-17).
- `AdvancedPanels.tsx`: the existing Client permissions form follows the guide's
  connection name, preselects an existing non-revoked role and recording choice,
  and otherwise starts at Observer with recordings off. No new upsert path.
- `src-tauri`: `mcp_check_local_access` accepts only a client ID, resolves the
  packaged CLI, database and pipe itself, runs the existing bounded
  `verify_local_mcp_for_client` probe on a blocking thread, allows one concurrent
  run and returns stable non-echoing categories. Cowork/tunnel callers unchanged.
  `mcp_cli_path` centralizes the installed-CLI lookup.
- i18n catalogs (en/fr/zh-Hans) and generated keys updated; native text
  regenerated. New runbook `docs/operations/local-mcp-clients.md`; AUTO-13
  updated. No API method, contract, tunnel/Cowork scope, website or plugin change.

Checks run: `cargo fmt` (both) and `--check` clean; `cargo check
--manifest-path src-tauri/Cargo.toml --all-targets`; shell Clippy `-D warnings`;
`cargo test --manifest-path src-tauri/Cargo.toml mcp_tunnel::tests::` (7 passed,
1 ignored live probe); real CLI stdio/pipe suite `cargo test -p audiorouter-cli
--test mcp_stdio` (5 passed, including Observer denial and authenticated pipe);
`npm --prefix ui run i18n:check`, `lint`, `typecheck:all`, `format:check`,
full UI Vitest suite (1302 passed) and Playwright `cowork-mcp.pw.ts` (3 passed) plus a new local-MCP review case that checks the dark/light/high-contrast rendering and a fixed setup height through preflight and verification;
`npm --prefix contracts run check:drift` (159 methods, 38 kinds, 20 processors,
25 event categories).

### Lead verification and handoff

- GPT lead repaired superseded preflight responses, duplicate permissions
  controls, the control-state warning from omitted recording values, and input
  editing/quoting. Windows PowerShell 5.1 and the installed Claude Code then
  confirmed a native argument loses embedded double quotes; the Claude Code
  option now reports that name as unsupported rather than copying a broken
  command. JSON and TOML keep the original value. A disposable native build
  also exposed Tauri's verbatim resource path; ordinary short drive paths are
  now presented without that Win32 prefix so assistants can launch them.
- `cargo build --manifest-path src-tauri/Cargo.toml --features custom-protocol`
  and the current production UI ran in a disposable copy with an isolated
  WebView profile, database, and authenticated fixture pipe. The actual button
  passed the packaged-CLI preflight. A separate stdio process launched the
  executable and args copied from the Claude Desktop JSON with spaces,
  Unicode, and an apostrophe in fixture paths; the UI verified its successful
  `list_sessions` and Observer write stayed denied. The native command refused
  missing enrollment. Local harness `target/mcp-native-qualification.cjs`,
  screenshot `target/mcp-native-Crx7uM/native-verification.png`.
- Explicit ignored `local_mcp_access_checks_real_enrollment_and_stdio` passed
  on Windows against the built CLI (missing, revoked, Observer). CLI tests:
  74 unit, 5 stdio, 3 security passed, 1 opt-in VST test ignored. Shell:
  201 passed, 5 ignored with the HTTP invalid-input parity test filtered;
  that test ran over 120 seconds in both the full run and isolated rerun.
  Workspace/shell Clippy, both Rust format checks, UI lint, format, typecheck,
  locale validation, documentation and contract drift passed. Lead focused
  Vitest: 123 passed; 9 Edge scenarios passed, including setup, redacted
  activity, Cowork and three themes. Screenshots and geometry results are under
  `target/mcp-desktop-edge/`; this session could not visually inspect images.
- The build reported the existing Vite loader/dependency directive/large-chunk
  notices and the browser harness reported the React Flow attribution notice.
  These come from the current build configuration/dependencies; this feature
  makes no changes to those settings. Final Edge rerun did not emit the
  controlled-input warning seen by the worker.
- No vendor conversation, hosted connector, or installer was exercised. Next:
  integration thread aligns the public guide, performs the combined bug review,
  and opens the single approved PR.

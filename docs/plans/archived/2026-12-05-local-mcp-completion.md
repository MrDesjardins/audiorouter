# Local MCP completion — 2026-12-05

Status: local implementation and verification complete, 2026-12-05. F7 owner
visual confirmation and H6 local owner-profile read passed. This is not a
remote/client-vendor installation, hardware or full M07/M08 release verdict.

## Objective and authorization

Owner: complete local MCP tools before considering remote MCP, and consider
remote only if it involves no cost for us. No remote implementation, hosting,
account creation or paid service is included. Complete means exercised through
the real local entry point, with remaining attended gates explicitly recorded.

Requirements: AUTO-06–13/15/18, SEC-01/02/14; M07.
References: [automation](../../spec/11-automation.md),
[security](../../spec/13-security.md), [M07](../../milestones/M07-automation-recovery.md),
[prior review](../archived/2026-11-24-api-mcp-quality.md),
[owner decisions](../active/owner-decisions-2026-11-27.md).

## Prerequisites and decisions

Windows is available. Use disposable databases and enrolled identities;
preserve the owner's running app, routes and grants. Source changes need
focused regressions, compile/typecheck immediately, contract/catalog updates
when applicable, and a reviewed diff. Preserve unrelated untracked build files.
Earlier review findings were closed; recording opt-in, session rename and
read-only virtual-bus lists were subsequently implemented. Verify rather than
reimplement them. Do not expand the granted roles to achieve parity.

## Ordered tasks

Owner continuation (2026-12-05): exhaust locally available verification before
handoff. Build current release CLI/shell, exercise a disposable packaged app
profile and the exact generated MCP command, inspect MCP setup states in all
themes, run backend/adapter and focused UI suites, and independently inspect
schema/role/recipe completeness. A source test alone cannot close H6 (owner's
own profile) or the explicitly human F7 gate. Preserve those gates unless
their required evidence is actually obtained. No remote implementation,
owner-profile mutation, driver/VM work, PR or release is included.
Rollback: revert task edits, stop only newly created test processes and retain
isolated profiles/evidence; do not touch the owner's installed app or grants.

1. Audit default tools, schemas, parameter forwarding, annotations, recipes,
   API exclusions and reachable role grants. Record concrete gaps.
2. Run CLI tests, including real stdio, Windows pipe identity forwarding,
   denied scopes, live revoke and recording opt-in removal; run contract drift.
3. Reproduce each confirmed defect before fixing its owning layer, then
   exercise the exact MCP request through the dispatcher and real entry point.
4. Check setup/runbook instructions against current behavior and separate
   local MCP gates from ChatGPT tunnel/cloud gates.
5. Map requirements to results, inspect the full diff, and identify remaining
   owner-profile/human checks. No PR without explicit human approval.

## Validation matrix

- Default-tool reachability/exclusions, schemas and role behavior:
  `cargo test -p audiorouter-cli` (includes `mcp_stdio` and
  `security_boundaries`). No hardware claim from fixture tests.
- Contracts: `npm --prefix contracts run check:drift`.
- Documentation: `tests/acceptance/docs.ps1`; `git diff --check`.
- If Rust changes: both format checks and applicable workspace/shell Clippy.
- Attended: F7 MCP page visual review and H6 real owner-profile read,
  tracked in [human gates](../active/human-gated-tasks.md). Three-theme UI verification
  applies if UI changes. ChatGPT tunnel interoperability is separate.

## Risks and rollback

Reachability alone does not prove success under an actual grant. Keep
window-only limitations explicit; do not forward desktop grants or weaken
authorization to make tests pass. Rollback is a revert of task changes;
disposable fixtures must not mutate owner data.

## Evidence and next action

2026-12-05: read current priorities, M07, automation/security requirements,
prior API/MCP review and owner-decision references. Archived seven delivered/
promoted future proposals, preserved remaining gates and repaired links.
Initial documentation acceptance passed: 365 files, 2176 local links.
Local CLI tests, explicit VST2 fixture, contract drift, both formatting and
both Clippy runs passed. [Evidence and limits](../active/evidence/2026-12-05-local-mcp.md).
The continuation below closes F7/H6 for their recorded local scope; no remote
work has started. Owner explicitly approved opening the PR on 2026-12-05.
Next: review the local changes in that PR. This does not authorize a release
or remote implementation.
Final documentation acceptance: 366 Markdown files, 2188 local links passed;
final `git diff --check` passed.

## Confirmed finding: session pagination

`list_sessions` advertises a maximum page of 100 but its schema omits the
backend's `cursor`, preventing a schema-following assistant from reaching
later sessions. Reproduced through the CLI process: the added stdio test
fails on the missing cursor property. Fix only the MCP schema/description;
backend dispatch and REST already accept cursor. Verify two consecutive
Observer pages through the real stdio process, including terminal empty
page. Requirements AUTO-03/06/07/18. No role/API/NodeKind/UI change; rollback
is reverting the schema, test and runbook edits.

## Completion campaign continuation

2026-12-05 owner requested full verification. Additional reproduced defects:
sidechain tool descriptions and recipe 13 advertised Editor although the API
requires SessionControl (Operator); the add-port description named an
advanced-only inspection tool. Recipe 16 instructed default clients to call
`prepare_plugin_update`, which they cannot use. Corrected guidance, preserving
permissions, with a real-process regression. Strengthened the explicit VST2
test to use actual Observer/Editor/Operator grants.

The ignored Cowork archive/preflight test failed against an unrelated memory
backend with no enrollment. Its fixture now opens the seeded database on the
server thread; the exact real-CLI export test passes. A first edit attempted
to move a non-Send ControlPlane across threads and failed compilation; moved
construction inside the owning thread and compiled/passed immediately.

Native current-source app verification passed with a separate profile and
external fixture backend: exact generated command, 70 default tools,
Observer read and denied write, 24 path/state/theme screenshots, no page
errors. The standard desktop build could not replace the owner's running exe;
used the newly linked `release/deps/audiorouter_shell.exe` and copied sidecars
in a disposable package. Kept PID 31380 and its profile untouched.

Owner-profile local read passed as the existing `audiorouter-chatgpt`
Observer through the default pipe, without a tunnel or grant change. H6's
local enrolled-client/backend read is exercised; no claim that ChatGPT's
tunnel itself connected. Owner confirmed the three representative native
dark/light/high-contrast screenshots look correct (F7, 2026-12-05).
Full workspace and shell suites, final CLI rerun, 1248 UI tests and 3 Edge
Cowork tests passed. Both formatting and Clippy checks passed. The default
real-pipe role test now proves positive Editor/Operator edits as well as
Observer refusal and live read revocation (H7 local scope).
Final evidence and diff review are complete; documentation acceptance and
whitespace results below record the archive/link cleanup check.
Final live-app inspection resumed after owner authorization: the displayed
`audiorouter-chatgpt: observer` matched the successful local read identity;
tunnel remained disconnected. Returned to the saved, running route without
changing grants or audio. Local verification is complete.

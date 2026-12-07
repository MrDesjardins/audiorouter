# MCP discovery and setup — integration plan (2026-12-06)

## Objective and boundaries

Make the bundled MCP server discoverable through an assistant skill, guided
desktop setup, and the public setup guide. The owner requested three GPT
planning threads, DeepSeek V4.1 Flash CHEAP implementation, a bug-review
round and one PR, and approved opening it after verification.

[M07](../../milestones/M07-automation-recovery.md), AUTO-06/10/13/16/18,
UI-17 and UC-10 apply. Start with a read-only Observer grant; preserve existing
identities and config. Keep local probe results distinct from successful
requests made by the chosen assistant. Generic remote MCP remains deferred.

## Integration and verification

1. Integrate the three local commits on `feature/mcp-discovery-and-setup`.
   The [website](mcp-discovery-website-2026-12-06.md),
   [assistant skill](mcp-discovery-skill-2026-12-06.md), and
   [desktop flow](mcp-discovery-desktop-2026-12-06.md) are integrated.
2. Check that the skill, desktop labels, supported client paths and public
   guide agree. Review the combined diff for functional and authorization bugs.
3. Run applicable UI, shell, contract, packaging and documentation checks.
   Use disposable profiles and identities on Windows; retain the owner's
   installed app and grants. Record vendor/account-dependent tests separately.
4. Open one PR when the combined local checks and review finish.

The website slice independently passed all 25 site unit tests and documentation
acceptance (371 Markdown files, 2,214 local links) on Windows.

Independent GPT reviews also found stale role/recording defaults when switching
or revoking an identity, unlaunchable leading-hyphen and PowerShell names, and
missing first-run device-consent and released-version instructions. The form
now reloads before allowing submission, resets drafts when identities change
or grants are revoked, and the guide explains the existing window-only device
consent prerequisite and 0.0.37 fallback. Scoped UI regressions passed.

The HTTP invalid-input parity test passes on both the website-only baseline
and the integration branch with a 220-second command budget (130 seconds each).
The existing Vite runner notice is pinned to the current build configuration;
loader migration needs separate build qualification. The Claude validator's
icon warning only applies to directory submissions; this is a local plugin.
Three-theme Edge captures and geometry checks passed; the model could not
inspect the screenshot images directly.

### Review findings 2–3: backend-owned verification (AUTO-13, SEC-04, UI-17)

The profile-wide MCP log can contain successful reads from a different pipe or
database. A separate permissions poll can also lag revocation. Arm one bounded
attempt on the desktop's current authenticated pipe and count only successful
`list_sessions` dispatch there. Read its receipt and live grant together on the
backend; keep diagnostics independent and ignore superseded UI responses. No
public API changes or migration. Verify on disposable Windows pipes/databases
with the real stdio CLI and exercise the Workbench action and status states.
Rollback: revert the desktop verification changes with their matching sidecar.

Windows checks passed: six real CLI stdio/pipe tests and three security tests
with disposable AppData; the new two-backend regression covered a fresh read
on the wrong pipe, a superseded ticket, and revocation before polling a valid
receipt. The Workbench regressions discard delayed replies across client,
backend-epoch, and enrollment changes. Edge passed stable status height and
three-theme capture (`target/mcp-verification-edge/`). The current custom-protocol
shell also passed the real Verify click, separate default stdio `list_sessions`,
and receipt invalidation after backend revocation in isolated storage and WebView2
(`target/mcp-native-verify-92ZlLa/`; backend log had no errors). No vendor
conversation was exercised. Workspace and shell Clippy, format checks, focused
UI tests, lint, typecheck, locale validation, and contract drift passed.
Parent rerun from the integration checkout: six CLI stdio and three security
tests, 202 shell tests (5 ignored), 1,304 UI tests, both Clippy and Rust format
checks, UI lint/format/typecheck, contract drift and docs acceptance passed.

Re-review reproduced one remaining case: a second SQLite connection can
revoke and renew the same role before the desktop polls. The real pipe test
failed with an old `Verified` result. Store a per-enrollment generation in an
additive table with insert/update triggers and compare it in the same read as
the grant. Existing rows need no backfill; older writers also fire the triggers.
The real pipe regression now passes, along with the CLI, control, transport
and storage suites, both Clippy checks, and the explicit native preflight test.

Rollback: revert the feature commits together. Users can revoke the specific
client grant and remove the client-specific setup without touching other grants.

### PR #242 Edge gate (AUTO-13, UI-17)

The hosted panel-spacing and three-theme assistant setup tests failed. Windows
Edge reproduced both: the setup test selected the retired `claude` option,
and the spacing audit flagged text touching the verification and preflight
buttons. Add spacing around those two actions and select Claude Code by its
visible label. Rerun both browser files and the MCP verification browser test,
inspect captures in all three themes, then verify the hosted gate. These
checks use the browser harness; no hardware, driver, or vendor account is
needed. Rollback: revert the focused CSS and test commit.

On Windows, `npx playwright test panel-spacing.pw.ts workbench-organization.pw.ts
mcp-local-review.pw.ts --workers=1 --retries=0` from `ui/` with `CI=true`
passed all 18 tests on the first try. The audits covered dark, light and
high contrast, plus 1024×700 in dark. Screenshots were captured in Playwright's
temporary results directory; the model could not inspect the images. UI
formatting, lint, typecheck, and documentation acceptance passed. The old
hosted check annotations reported only the three known job failures. The
local harness emitted the existing Vite runner deprecation noted above and
React Flow attribution notices in the harness; neither was introduced by the
spacing fix.

### PR #242 review follow-up

The hosted Quality gate and all four Edge shards passed on `a2d7d570a`.
Address the eight open review threads before the next push:

1. Put enrollment generations through a backed-up v5-to-v6 migration
   (STATE-07). Use the generation to reject a stale permission update at the
   owning backend, including a revoke-and-renew between form load and submit
   (SEC-04, AUTO-10). Reset the exact target on every guided form open.
2. Keep pipe-backed local preflight off the live writable database, bind UI
   preflight state to the launch configuration, and reject verification
   safely when the shell does not own the backend (AUTO-06/13, UI-17).
3. Reject Claude Code expansion syntax in connection names and point direct
   local users to the armed verification result in the three site languages
   and the setup skill (AUTO-13, UC-10).

Verify current v5 upgrade/backup and rollback, stale grant conflict through the
dispatcher, real Windows CLI/pipe preflight, nonfatal verification rejection,
guided form and delayed preflight regressions, and site locale validation.
Run scoped Edge and UI checks, both Rust format/Clippy checks, contract drift
and docs acceptance. These checks need Windows but no live audio hardware,
driver changes, assistant account, or vendor conversation. Older binaries
reject schema v6. Do not launch an older binary against a raw pre-migration
backup: it may still contain grants since revoked. For app recovery use the
current desktop's restore flow, which clears client grants and recording
opt-ins and upgrades the restored database. There is no supported in-place
downgrade.

Initial integration checks on Windows passed: 555 control, 123 storage,
5 storage fuzz, 133 CLI/transport, 1 real opt-in shell/CLI preflight, 1,317
UI unit and 24 targeted Edge tests. Both Rust format and Clippy checks,
contract drift, UI lint/format/build, and the docs/site verification profile
passed. Browser checks covered all three themes; no native WebView, vendor
conversation, or hardware was exercised in this follow-up. The build emitted
the same runner, chunk-size and React Compiler bundler notices as the
previous head. Independent re-review identified two compatibility issues:
protect revocation under journal pressure and preserve the legacy unversioned
`clients.list` response. The journal now reserves room for active revocations;
versioned lists are opt-in and permission edits fail closed when the backend
cannot supply a version. Cowork and ChatGPT setup use the same guarded write.
Private verification refusals now reply without ending the listener or leaving
a persistent request waiting. The guides explain the external-backend fallback
and how to replace a pinned CLI that cannot read the upgraded database.

Final integrated Windows verification: 555 control, 124 storage, 5 storage
fuzz, 133 CLI/transport, 202 shell, the opt-in real shell/CLI preflight, 1,322
UI unit and 20 affected Edge tests passed. Rust format checks and workspace and
shell Clippy, contract drift, UI format/lint/typecheck, and docs/site passed.
The second review found that entering the journal reserve could evict a
still-retained current-lifetime key (API-07). The control plane now includes
the reserve in its lifetime-key budget; the regression fills that budget and
checks retention and eviction on both sides of the limit. Windows control,
storage and storage-fuzz suites passed again (555, 124 and 5).
Next: push to PR #242 and verify its hosted Quality gate.

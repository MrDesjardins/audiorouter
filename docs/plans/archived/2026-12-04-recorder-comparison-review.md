# Recorder and comparison review fixes

> Archived 2026-12-04. Completed in #208; the later post-#208 packaged qualification supersedes the pending-pipe note below. Schema-v5 rollback still requires its pre-migration backup.
> See [current priorities](../active/current.md) and
> [remaining human gates](../active/human-gated-tasks.md). The original record
> below is historical; its old next actions do not authorize new work.

Scope: REC-08 and REC-09 recorder ownership, failure reporting and recovery,
ARCH-04 callback retirement, STATE-07 database migration, and API-07 comparison
retry behavior. The PR is based on main and excludes the separate driver work.

Validate the session-scoped recorder and recovery paths through the control
dispatcher and SQLite fixtures, including legacy IDs that contain namespace
prefixes. Exercise comparison restoration across repeated failed saves and
verify REST and MCP parameter parity. Run workspace and shell formatting and
Clippy, the affected Rust suites, UI checks, and contract drift.

Live audio hardware and packaged desktop qualification remain separate.
Rollback the application changes together. A build limited to schema v4 must
use the pre-migration backup rather than opening the v5 database.

Windows verification passed for storage, control, CLI, engine and source/tool
combinations, UI typing, lint, formatting and Recorder Controls tests, contract
drift, and workspace and Tauri formatting and Clippy. Next: review the PR and
run its CI checks. The site catalog generator produced no catalog change.

## Merged as #208 and re-verified (2026-11-28)

#208 merged to `main` as `caf2f8b75`. The post-merge app-only build re-ran the
schema v4→v5 and node-checkpoint storage tests, the dispatcher recorder-recovery
and comparison-retry/failed-save restoration tests, MCP stdio parity and the
REST HTTP contract tests; all passed, together with both formatting and Clippy
runs and contract drift. The pair changed schema to v5, so rolling back to a
v4-only build requires the automatic pre-migration backup, not the v5
database. Packaged desktop qualification of the new bytes is pending a free
control pipe. See
[post-#208 evidence](../active/evidence/2026-11-28-app-candidate-208.md).

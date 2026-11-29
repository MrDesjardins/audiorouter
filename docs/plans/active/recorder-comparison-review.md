# Recorder and comparison review fixes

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

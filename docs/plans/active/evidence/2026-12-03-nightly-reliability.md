# Nightly reliability evidence refresh

Collected 2026-12-03 on Windows. Requirements: ENG-02/03/04, NFR-14;
application-quality Q5.2/Q5.6 and owner decisions A10/A11. Measurement and
reporting only; no app, REST/MCP, driver, timing limit or coverage gate changed.

## Sources and reproducibility

Read scheduled runs using `gh run list --workflow quality.yml --limit 35
--json databaseId,headSha,conclusion,createdAt,event`. Selected the newest
14 successful scheduled runs, excluding manual executions and failures.
Downloaded `coverage`, `metrics-startup` and `packaged-webview-smoke` using
`gh run download <id> --name <artifact> --dir <output>`.
Eleven runs had all three coverage summaries; their packaged results report
`status: passed`. The other three selected runs (November 17, 18 and 19) no
longer had matching downloadable coverage/startup artifacts. They were not
reconstructed from aggregate history or counted as fresh artifact rows.

The [retained snapshot](2026-12-03-nightly-reliability.json) records source
run IDs, full SHAs, event/conclusion, per-module line counts/coverage, UI totals,
backend/UI timings and SHA-256 digests of each input summary. For Rust,
sum `file.summary.lines.covered/count` by `crates/<name>/`, normalizing Windows
path separators, exactly as `tools/quality/summary.mjs` does; shell totals come
from `rust-shell.json.data[0].totals`. UI totals come from
`coverage-summary.json.total`. Coverage percentages are descriptive ratios,
not evidence of negative paths, concurrency or hardware qualification.

Raw artifacts, collection script, test output and the durable history copy
are local in `target/nightly-reliability-2026-12-03/`. Durable history was read
from `origin/quality-data` at `d07750b726af54518d679788ff24b0d1d18d94ab`;
it was not modified. The most recent scheduled run is
[47017988713](https://github.com/MrDesjardins/audiorouter/actions/runs/47017988713)
on `d27a2cd7`; all eleven jobs passed. No hosted job was rerun by this task.

## A10: one more scheduled measurement required

The eleven retained complete rows span November 20 through December 3 and
ten distinct commits. The [November 24 baseline](2026-11-24-q5-coverage-baselines.md)
already documents two additional successful rows on November 18/19, both on
`33cdf58d`; their expired/unavailable raw artifacts were not re-read here.
The combined documented evidence is therefore **13 scheduled rows over
11 commits**, with three overlapping old rows counted only once. The manual
November 24 run is excluded. A10 requires 14 rows over seven commits, so
its row prerequisite remains open. A further complete successful scheduled
run is needed before proposing module floors to the owner.

For the eleven freshly recovered artifacts, shell line coverage ranges from
58.253 to 65.986%, control from 69.083 to 73.039%, plugin-host from 62.251 to
62.857%, driver-helper from 67.564 to 68.083%, and windows-audio from 71.671
to 72.179%. UI lines range from 73.27 to 73.69%, branches from 68.13 to
69.01%. Source changes contribute to these ranges; they are not pure runner
noise. Full counts in the snapshot permit future comparison without losing
per-module evidence to the artifact retention window. No floor is proposed.

## A11: separate backend response from usable UI

`metrics-startup/startup.env` measures launch to the first backend answer,
not UI readiness. Across the retained rows it ranges from 410 to 5,427 ms.
On November 30, the 5,427 ms backend sample coexists with a separate passing
packaged UI result of 979 ms fresh-profile and 1,579 ms after restart.
These are separate launches/harnesses, not stages of a single measured launch.
The backend sample must not be compared to the NFR-14 UI-ready budget.

The packaged smoke's `coldUiReadyMs` means a **fresh profile**, not an OS-cold
launch; `warmUiReadyMs` means its restarted launch. Retained fresh-profile
samples range from 811 to 1,563 ms, and restart samples from 1,210 to
1,999 ms. The same `a4e92bb0` source on November 20/21 measured 824/1,551 ms
fresh-profile and 1,251/1,939 ms after restart. This demonstrates variation
without a source change, but one same-SHA pair is not a calibrated tail
distribution. Other rows span changing source and runner/runtime versions.

Keep A11 report-only. Collect repeated same-SHA samples with runner/runtime
identity before proposing a timing gate; do not discard the slow backend
sample or call a hosted fresh-profile run a reference-PC cold-start pass.

## Reporting repair and validation

The nightly startup table incorrectly put the UI-ready target beside the
backend-only measurement. Changed its interpretation to `Report only; not
UI readiness`, retaining the link in prose to the separate packaged UI smoke.
No measurement command, gate, retry or budget changed. The new workflow-policy
regression failed against the original wording and passed after the correction.

`node --test tools/quality/policy.test.mjs tools/quality/summary.test.mjs
tools/quality/quality-history-chart.test.mjs tools/quality/test-trend.test.mjs`:
95 passed, zero failures/skips. Documentation acceptance, snapshot consistency
checks and `git diff --check` passed. This task did not launch an app or measure
local audio, actual sleep, driver behavior or product endurance.

Rollback: revert the reporting label, regression and evidence/index updates;
published history is unchanged. Next: retain the next complete scheduled row,
then prepare A10's floor proposal for owner review. A11 needs repeated-source
calibration before a gate proposal. No new PR is authorized for this branch.

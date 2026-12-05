# A11 repeated-source timing calibration plan

Date: 2026-12-04. Requirement: NFR-14; application-quality Q5.6.
Branch: `docs/current-task-tidy`, from merged #229 (`d136ac064`).
Status: **design only, report-only.** No timing gate is proposed, enabled or
wired into CI. This record does not authorize a workflow change, a budget change
or a release.

Execution update: the owner requested continuation on December 4 and authorized
unattended work while away. The active plan records the resulting local metric
split and validation. This document preserves the original calibration design;
no sampling campaign or timing gate has started. The implementation uses
`warmCanvasReadyMs` and `restartVerifiedMs`, removing `warmUiReadyMs` so older
verification durations cannot silently enter the canvas-ready series.

## The decision requested

1. Approve the metric definitions and the split of the current "warm" number
   into a canvas-ready time and a restart-verified time.
2. Approve the bounded sampling protocol and identity fields for a later,
   separately authorized change.
3. Keep both metrics report-only until two same-SHA calibration blocks agree on
   the runner distribution. Do not compare them or gate them against NFR-14's
   3 s/8 s reference-PC budget.

## What is measured today, exactly

| Metric | Harness | Starts | Stops | This is | This is not |
| --- | --- | --- | --- | --- | --- |
| `backend_ready_ms` | `fresh_install_shell` | shell process spawn | first successful `status.get` over `\\.\pipe\audiorouter-control` (polled every 25 ms) | launch to first backend answer | UI readiness, install time, audio start |
| `coldUiReadyMs` | `packaged-shell-smoke` | shell process spawn | `canvas-readiness` attached plus initial canvas ready (`packaged-shell-smoke.mjs:819`) | launch to usable canvas | OS-cold boot, installer first launch |
| `warmUiReadyMs` | `packaged-shell-smoke` | relaunch after graceful quit | **after** opening-view verification, a Session-tab click, `sessions.get`, `system.describe`, `status.get` and `devices.getAccess` (`packaged-shell-smoke.mjs:1045`) | relaunch through restart verification | relaunch to usable canvas; a simple warm cache |

Two measurement facts drive this plan:

- **The warm stop point is later than the cold stop point.** `coldUiReadyMs` is
  set immediately after the canvas is ready; `warmUiReadyMs` is set after a set
  of post-restart checks. On the retained rows this makes "warm" consistently
  larger than "cold" (1 210–1 999 ms versus 811–1 579 ms), which is the
  opposite of an ordinary cold/warm cache pair. The numbers are real, but they
  are not the same quantity.
- **Hosted "cold" is profile-cold, not machine-cold.** The shell and UI were
  built in the same job minutes earlier, and the WebView2 runtime is installed
  and warmed, so the OS file cache and the runtime are not cold.

`backend_ready_ms` is also quantised by the 25 ms poll and taken in a job that
has just built the exe, so it is comparable to itself over time, not to any
UI figure.

## What the 12 retained rows show

From the [December 3 snapshot](2026-12-03-nightly-reliability.json) and the
[December 4 snapshot](2026-12-04-nightly-continuation.json):

| Metric | Range over 12 rows | Notable sample |
| --- | ---: | --- |
| `backend_ready_ms` | 410–5 427 ms (410–602 without the outlier) | 5 427 ms on `ffd7e2f3`, while a separate packaged launch that day measured 979/1 579 ms |
| `coldUiReadyMs` | 811–1 579 ms | same commit `a4e92bb0`: 824 ms (Nov 20) vs 1 551 ms (Nov 21) |
| `warmUiReadyMs` (contaminated stop point) | 1 210–1 999 ms | same commit `a4e92bb0`: 1 251 ms vs 1 939 ms |

The same-commit pair is the key evidence: identical source on two runner
instances varied **1.88× in fresh-profile time** and **1.55× in restart time**.
That is runner variance, not a product change. A gate fitted to one or two
samples would fail legitimate runs.

The 5 427 ms backend sample is not discarded and is not evidence against
NFR-14: it is a backend-only metric from a different harness than the UI
numbers beside it, and it has not recurred since.

## Why a gate now would be wrong

- One same-commit pair is not a distribution; the other rows span changing
  source, runner images and WebView2 versions.
- `metrics-startup` and `packaged-webview-smoke` artifacts are retained for
  **14 days**, shorter than a meaningful calibration window, so a durable copy
  is required.
- Hosted `windows-latest` is not the reference PC. NFR-14's 3 s/8 s budget is
  a reference-hardware acceptance target; hosted numbers can be a regression
  alarm at most.
- The current warm metric includes post-canvas work, so it cannot be compared
  to the 3 s budget or to `coldUiReadyMs` until it is split.

## Identity tuple to record with every sample

Already available in `packaged-webview-smoke/result.json` or
`metrics-startup/webview2-runtime.json`:

- full `sha`, `shellSha256`, `workingTreeDirty`;
- `windows`, `windowsVersion`, `windowsBuild`, `node`, `webview2Version`;
- WebView2 runtime versions before/after, `userInteractive`, `sessionId`;
- the packaged rpc/protocol results (for validity, not timing).

To add in the later approved change:

- `run_id`, `run_attempt`, `event`, and the calibration ref/tag;
- `ImageOS`, `ImageVersion`, `RUNNER_NAME`, `RUNNER_ARCH`;
- `PROCESSOR_IDENTIFIER`, `NUMBER_OF_PROCESSORS`, `PROCESSOR_ARCHITECTURE`;
- `launchOrdinal` on that runner and whether the exe was built in the same job;
- the metric variant (`fresh-profile` or `restart`), explicitly.

Treat two rows with the same runner tuple as one host for host-level statistics.

## Bounded sampling protocol

Pre-register the block (SHA, counts, analysis) in an evidence file **before**
running. Then:

| Block | Where | Launches | What it estimates |
| --- | --- | ---: | --- |
| **W — within runner** | one job on one runner | 10 | process/WebView jitter and file-cache warm-up |
| **A — across runners** | 15 dispatched/scheduled runs at one SHA | 15 (one each) | host fleet variance |
| **R — reference PC** | the reference PC, quiet window | 10 | the only block that can qualify NFR-14's 3 s/8 s |

Rules:

- **Fixed SHA.** Use a calibration tag or branch, not moving `main`; filter any
  scheduled rows to exactly that SHA. Record the workflow revision too.
- **Exact counts.** 10 / 15 / 10. Do not keep sampling until a result looks
  good; a missing artifact is a missing sample, not a pass.
- **No rerun-to-green.** A failed run keeps its sample and its failure.
- **One variant per metric.** Never pool fresh-profile with restart, or backend
  with UI.
- **Durable copy.** Write every raw sample to an evidence file in the repo or
  the `quality-data` branch; the 14-day artifact is not the record.
- **Time box.** Finish within 30 days. If the SHA cannot be held, stop and
  re-register rather than mixing source eras.

## Pre-registered analysis and decision rule

For each metric and block, report n, min, p50, p90, p95 and max.

Do **not** propose a gate unless both hold:

1. Two independent across-runner blocks at the same SHA agree on p95 within
   ±25 % (the retest).
2. Within-runner spread is small relative to across-runner spread, so the
   runner term is characterised rather than hidden.

If a gate is later proposed, it may only be:

- a **nightly regression alarm**, not a PR check;
- a loose ceiling well above the observed across-runner p95 (for example ≥ 2×
  p95, and never tighter than 4 s restart / 10 s fresh-profile);
- labelled as hosted-runner drift, never as NFR-14 acceptance.

NFR-14 remains qualified by the reference-PC block and the existing C3/E-series
work, not by hosted CI. `backend_ready_ms` keeps its own separate threshold when
one exists; it is never compared to a UI budget.

## Implementation touch points for the later change

- `tools/quality/packaged-shell-smoke.mjs`: stop `warmUiReadyMs` at the
  restart canvas-ready point, or add `warmCanvasReadyMs` and a separate
  `restartVerifiedMs`; add `launchOrdinal` and runner identity; support a
  bounded repeat count without overwriting one `result.json`.
- `crates/transport/tests/fresh_install_shell.rs`: keep one sample per process;
  repeat from the calling job, or emit a samples array under a new opt-in.
- `.github/workflows/quality.yml`: optional `timing_samples` input, the repeat
  loop, identity environment, per-iteration artifacts, and a durable summary.
- `tools/quality/quality-history-chart.mjs`: if the owner wants the UI timings
  in the trend table, add `ui_cold_ready_ms` and `ui_warm_canvas_ready_ms` to
  `HISTORY_COLUMNS` and update its tests. `summary.mjs` already migrates older
  headers, but the chart tests must be updated in the same change.
- Add a small timing report/plot tool with tests, and update
  [production UI tests](../../../operations/production-ui-tests.md) with the final
  definitions.
- Keep the change behind its own review; do not combine it with a threshold.

## What this is not

- Not a gate, a budget change or a release criterion.
- Not an OS-cold measurement and not a reference-PC result.
- Not a claim that a hosted runner is representative of a user's PC.
- Not authorization to change `quality.yml`, the harness or any threshold.
- Not permission to rerun a failed sample until it passes.

## Rollback

Delete this plan and revert the plan/status links; no code, workflow or budget
changed. The retained snapshots stay.

## Next action

Owner approves the definitions and the split of `warmUiReadyMs`. The next
change is the metric split with a regression test; the bounded run starts only
after that lands, and the 3 s/8 s budget stays a reference-PC check.

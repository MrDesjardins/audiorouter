# Current-task document reconciliation

Date: 2026-12-04. Requirements: ENG-04, Q5.2/Q5.6 and the plan lifecycle.
Owner requested both remaining current tasks and tidier task documentation.
Branch: `docs/current-task-tidy`, from merged #229 (`d136ac064`).
This is a documentation/evidence change, not authorization to change CI gates,
implement future features, publish a release or operate another agent's VMs.

## Reconciled status

Git ancestry confirms #229 merged, along with #228's resume regressions,
#226's native qualification fixes, #225's dependency repair, #213's website
work, #211/#212's browser repairs and #208's recorder/comparison work.
Their old "review/open PR/implement" next actions are no longer current tasks.
The failed or superseded runs remain available as evidence.

Replaced the chronological active index with current actions, prerequisites,
requirement IDs and evidence. The [previous page](../../archived/2026-12-04-active-plan-history.md)
is preserved verbatim apart from rebased links and an archival notice. Moved
nine completed/superseded non-driver execution records to dated archive paths:
recorder/comparison, recovery consistency, the 0.0.33 candidate, 0.0.34 preview
and release, website refresh, UI Rounds 32/33 and frontend/app qualification.
Each record has an explicit archive status and remaining-gate pointer.
Updated inbound Markdown links and the [archive index](../../archived/README.md).
Specifications retain their stable paths; the STATE-11 decision reference
was only retargeted to the archived recovery record, without changing its rule.

The active gate list now distinguishes the later F1/F3/F6 passes from the
historical November 28 failures/unrun steps, retains the dated F4/F5 passes,
and marks F2 owner-skipped rather than automatically queued. It replaces
the obsolete 0.0.32 publication choice with the next-release approval gate.
E2's exact-artifact browser/MOTW boundary, second-PC, signing, participant,
fluent-review and listening gates stay open. No failed result was erased or
silently marked passed, and no new UI score was assigned.

## A10 next measurement

The next scheduled quality run is
[47265140071](https://github.com/MrDesjardins/audiorouter/actions/runs/47265140071),
source `09159383e2d543b8ca12a208f3510bdb75fae587`, created 2026-12-04T04:14:53Z,
event `schedule`, conclusion `success`.
Read its metadata with `gh api repos/MrDesjardins/audiorouter/actions/runs/47265140071`;
downloaded `coverage`, `metrics-startup` and `packaged-webview-smoke` with
`gh run download 47265140071 --name <artifact> --dir <output>`.
There is one workspace, shell and UI coverage summary, plus a successful
packaged result and backend startup measurement. All inputs are retained
locally under `target/task-doc-tidy-20261204/47265140071/`.

The [new-row snapshot](2026-12-04-nightly-continuation.json) preserves the
full SHA, source hashes, per-module covered/count values and UI totals.
Grouping and rounding follow the previous collection: normalize Windows path
separators, group workspace file-line totals by `crates/<name>/`, use shell
report totals and Vitest's `total` summary. Validated positive counts and
covered <= count; packaged result is `passed`.

The [December 3 snapshot](2026-12-03-nightly-reliability.json) has eleven
complete rows over ten source commits. This new unique scheduled run adds
one complete row and one commit. Two older rows on `33cdf58d` remain supported
by the [November 24 baseline](2026-11-24-q5-coverage-baselines.md), whose expired
artifacts were not reconstructed. Totals: **fourteen documented scheduled
rows over twelve commits**, with twelve complete raw-artifact snapshots.
Manual runs and failed/incomplete measurements are excluded; overlapping
November rows are counted once. The 14-row/7-commit sample prerequisite is
now met, not the owner approval to set floors.

Next independent task: prepare module-floor proposals for stable modules
with source/count explanations, then obtain the owner's decision before
enabling a floor. A11 still needs repeated-source runner/runtime calibration;
this differently sourced nightly does not establish pure runner jitter or
justify a timing gate. Backend response and UI-ready fields remain separate.

## Isolation, validation and rollback

Driver plans and their dates/status remain owned by the driver agents; none
was edited or archived. No VM, credential, audio route, package or published
release was changed. Unrelated untracked dependencies and preview/build files
were preserved. The cleanup concerns plans; it does not delete worktrees.
The prescribed worktree-cleanup dry run found zero eligible worktrees and
kept fifty; no apply/removal was performed.

Verify all local Markdown targets/anchors with `tests/acceptance/docs.ps1`,
check the archival moves and inbound links, compare archived bodies to their
pre-move versions after link rebasing, and run `git diff --check`. No runtime
code or build input changed, so compilation and app tests are not new evidence
for this task. Rollback: revert this documentation-only commit; the previous
history/evidence remains intact. Opening a new PR requires owner approval.

Validation completed: documentation acceptance passed 357 Markdown files and
2,140 local links/anchors; diff whitespace is clean. An independent body
comparison against Git's pre-move versions verified all nine archived records
retain their text apart from link targets and the explicit archival notices.
The new-row schema/count checks passed and the distinct-commit reconciliation
was recomputed. No driver-plan path appears in the diff.

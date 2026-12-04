# A10 coverage-floor proposal (owner review)

Date: 2026-12-04. Requirements: ENG-02/03/04; application-quality Q5.2.
Branch: `docs/current-task-tidy`, from merged #229 (`d136ac064`).
Status: **Tier A enabled 2026-12-04 by owner decision; Tier B held.** The
nightly quality run now checks the Tier A floors; required PR checks are
unchanged. See "Decision and implementation" below.

The machine-readable inputs, ranges and proposed values are in
[the proposal snapshot](2026-12-04-a10-coverage-floor-proposal.json).

## Decision and implementation (2026-12-04)

The owner answered **Tier A**. The implementation is a separate change from
this proposal:

- [`tools/quality/coverage-floors.json`](../../../../tools/quality/coverage-floors.json)
  holds the nine Tier A module floors, the four UI-dimension floors, and the
  Tier B candidates. Candidates are printed but not enforced.
- [`tools/quality/coverage-floor.mjs`](../../../../tools/quality/coverage-floor.mjs)
  groups the workspace report with the same `crates/<name>/` rule as
  `summary.mjs`, takes the shell total from `rust-shell.json`, takes the UI
  totals from the Vitest summary, and exits non-zero when an enabled module is
  below its floor or a configured module has no measurement.
- The nightly `Coverage summary` step runs the checker after writing
  `coverage.env`; a failure fails the nightly quality run, not a required PR
  check. The checker's table is appended to the step summary first.
- The shared fixture readers live in
  [`tools/quality/coverage.mjs`](../../../../tools/quality/coverage.mjs) so the
  summary and the checker cannot disagree about crate grouping.
- Enabled floors and the rule are documented in
  [the verification runbook](../../../operations/verification.md#merge-and-publication-policy).

Validation: `node --test` over the quality tests passed 122/122, including the
new coverage and floor tests. Running the checker against the real
`09159383` artifacts (run 47265140071) passed every enabled floor, with the
Tier B modules reported as candidates: `cli` 87.8 %, `control` 73.0 %,
`transport` 93.0 %, `shell` 65.5 %. The `summary.mjs` refactor reproduced the
same per-crate and UI values as the retained snapshot. A hosted nightly has not
yet run with the checker; the first scheduled run after merge is that evidence.

### Owner instruction

The owner's answer on 2026-12-04 was "Tier A". Tier B remains recorded below
and is not enforced until the owner approves it or the rule is extended.

## What was requested

1. Accept the floor rule (a whole-percent ratchet, window-based, lowered only
   by a reviewed change).
2. Enable **Tier A** floors in the nightly report at the values in this file.
3. Keep **Tier B** as recorded candidates until one more stable era, or accept
   the same rule for them later.

A "yes" is a policy change to the nightly report, not to the required PR checks
and not to the specification's acceptance budgets.

## Evidence base

The 14 documented successful scheduled rows over 12 commits are unchanged from
the [reconciliation record](2026-12-04-task-document-reconciliation.md#a10-next-measurement):

- 12 complete rows with retained raw coverage/startup/packaged artifacts
  ([December 3 snapshot](2026-12-03-nightly-reliability.json) and
  [December 4 snapshot](2026-12-04-nightly-continuation.json));
- 2 older documented rows on `33cdf58d` in the
  [November 24 baseline](2026-11-24-q5-coverage-baselines.md), whose raw
  artifacts have expired and were not re-read.

Manual runs, failed or incomplete measurements and overlapping November rows are
excluded or counted once. The two older rows count toward the sample
prerequisite and show the earlier source era; the statistics below use the 12
raw rows.

## Rule

- **Window:** the eight most recent complete scheduled rows, 2026-11-26 through
  2026-12-04 (runs 45820390010 â€¦ 47265140071).
- **Floor:** the whole percent of (minimum percentage in the window âˆ’ 1.0
  point).
- **Ratchet:** a floor is raised by adding tests or by a reviewed floor-table
  change when coverage improves. It is lowered only by an explicit reviewed
  change, never automatically.
- **Margins:** the 1.0-point margin is deliberately larger than the measured
  same-commit variation. The same commit `a4e92bb0` measured on two runners
  (Nov 20/21) differs by at most **0.055 points** in any Rust module and
  **0.01 points** in any UI dimension. The rest of the observed spread is
  source-driven, not runner noise.
- **Not a test substitute:** line coverage is not negative-path, sequence,
  concurrency or hardware evidence. Required behaviour changes still need the
  Q2/Q4 test layers (below).

The window excludes the older eras on purpose. For example `shell` was 58.25 %
on `a4e92bb0`, grew to 62.46 % after the Nov 25 test/fuzz work and 65.98 % after
the Nov 26 updater/shell work; a floor fitted to the whole 30-day range (57)
would let an 8-point regression through, while a floor fitted to the window
(64) cannot false-fail any retained window row.

## Tier A â€” recommend enabling now

Windows and/or portable crates whose percentage is flat inside the window:

| Module | Window lines % | Floor | Headroom | Note |
| --- | ---: | ---: | ---: | --- |
| `dsp` | 95.716 | 94 | 1.72 | flat; two denominators only |
| `driver-helper` | 68.083 | 67 | 1.08 | flat |
| `engine` | 94.511â€“94.538 | 93 | 1.51 | flat |
| `domain` | 94.554 | 93 | 1.55 | flat in window; 92.18 in the old era |
| `protocol` | 97.989 | 96 | 1.99 | flat in window; 95.99 in the old era |
| `recording` | 91.568 | 90 | 1.57 | flat |
| `storage` | 91.955â€“92.177 | 90 | 1.96 | denominator grew 6 889 â†’ 7 421 overall |
| `windows-audio` | 71.671â€“72.262 | 70 | 1.67 | denominator grew 13 368 â†’ 13 725 |
| `plugin-host` | 62.791â€“62.857 | 61 | 1.79 | flat |
| UI lines | 73.48â€“73.70 | 72 | 1.48 | Vitest totals |
| UI statements | 71.77â€“72.02 | 70 | 1.77 | Vitest totals |
| UI functions | 69.72â€“70.08 | 68 | 1.72 | Vitest totals |
| UI branches | 68.69â€“69.03 | 67 | 1.69 | Vitest totals |

`domain` and `protocol` are below their Tier A floor only in the pre-Nov-25
era; the window is flat. If the owner prefers a strict whole-history rule, move
them to Tier B.

## Tier B â€” record the candidate, enable after one more stable era

These modules changed their code/test denominator materially in the 30-day
window and still have a wide whole-history range. Their window-only range is
already narrow, so the candidate floors are safe, but one more era confirms the
new baseline:

| Module | Window lines % | Whole-history % | Floor | Headroom |
| --- | ---: | ---: | ---: | ---: |
| `control` | 72.704â€“73.039 | 69.083â€“73.039 | 71 | 1.70 |
| `shell` | 65.38â€“65.986 | 58.253â€“65.986 | 64 | 1.38 |
| `transport` | 93.02â€“93.059 | 90.391â€“93.059 | 92 | 1.02 |
| `cli` | 87.645â€“87.838 | 87.106â€“87.838 | 86 | 1.65 |

## Why the percentages moved (source, not noise)

Denominator and coverage changes line up with merged work, which is why a
floor must be a ratchet rather than a fixed target:

| Rows | Change | What moved |
| --- | --- | --- |
| Nov 24 â†’ 25 (`0fb41911` â†’ `4d62a1ea`) | #187â€“#189 contract/fault/fuzz tests, plan archive | `control` +902, `shell` +949, `engine` +53 lines; `shell` 59.41 â†’ 62.46 % |
| Nov 25 â†’ 26 (`4d62a1ea` â†’ `2002d773`) | #191â€“#193 updater core, 16 cables, soak runner | `shell` +1 104 lines; `shell` 62.46 â†’ 65.98 % |
| Nov 26 â†’ 27 (`2002d773` â†’ `9931bb42`) | site 404 pages | no crate/UI denominator change; `shell` 65.98 â†’ 65.954 % (noise) |
| Nov 27 â†’ 28 (`9931bb42` â†’ `a48e76d2`) | #199 recovery state, #200 packaged UI, docs | `control` +160, `storage` +56, UI +21 |
| Nov 28 â†’ 29 (`a48e76d2` â†’ `08dc5da3`) | themes, recorder recovery, update checks | `control` +269, `storage` +365 (87.7 % covered) â†’ `storage` 92.18 â†’ 91.96 % |
| Nov 29 â†’ 30 (`08dc5da3` â†’ `ffd7e2f3`) | website i18n/screenshots (+17 k lines, mostly site) | UI +104; crates flat |
| Nov 30 â†’ Dec 1 (`ffd7e2f3` â†’ `c30c26b3`) | per-user MSI updater, protocol 1.2 | `shell` +754, `windows-audio` +128, UI +130; `shell` 65.97 â†’ 65.40 % |
| Dec 1 â†’ Dec 3 (`c30c26b3` â†’ `d27a2cd7`) | 0.0.36 prerelease, dependency fixes | `windows-audio` +21 |
| Dec 3 â†’ Dec 4 (`d27a2cd7` â†’ `09159383`) | device-loss repair, resume regressions, driver records | `shell` +81, `control` +10, `windows-audio` +41, UI +9 |

The one clear dilution is `storage` on Nov 29: 365 new lines at about 87.7 %
coverage lowered the module 0.22 points. The 1.0-point margin absorbs that kind
of legitimate change; a 0.1-point floor would not.

## Keep this separate from critical-path evidence

A green percentage does not prove failure paths or ordering. The floors must not
replace:

- the Q2 history/presentation transition tests and mutation checks;
- Q4.1's contract matrix, Q4.2's 29 fault-interleaving tests plus 5 000-seed
  soak, and Q4.3's bounded fuzzing of protocol, network, plugin, engine,
  storage, recording and control dispatch;
- the live-audio, recovery, Windows and driver evidence in the open gates.

For a change to `control`, `engine`, `storage`, `recording`, `windows-audio` or
the shell, require the applicable negative-path and sequence evidence regardless
of the line percentage.

## Enforcement (implemented)

- A checked-in floor table (module and UI dimension â†’ floor) sits beside the
  existing quality tools, with a small `coverage-floor` checker and tests.
- The nightly `Coverage summary` step reads the per-module counts from the same
  JSON inputs after `coverage.env` is written and fails the nightly (not a
  required PR check) with the module, measured value, floor and covered/count.
- Every module's measured value and floor is printed in the step summary so a
  slow drift is visible before it fails.
- The existing trend table is unchanged; per-module detail stays in the
  summarised step and the retained artifacts.
- The enabled floors are documented in the operations verification page, not as
  new NFRs; the specification's budgets remain acceptance targets.
- A floor change is its own reviewed commit with the evidence for why the
  module moved. The owner chose direct enforcement; a warning-only period
  remains an option for a future floor change.

## What this is not

- Not a PR gate and not a release gate.
- Not branch coverage for Rust, and not per-file/region evidence.
- Not a local coverage run; the numbers are hosted nightly artifacts.
- Not evidence that any failure path, concurrency case or hardware path is
  tested.

## Rollback

Revert the enabling commit (the floor table, checker, shared reader, workflow
hook and runbook paragraph). This proposal and the retained nightly snapshots
stay as evidence; no product code or release artifact changes.

## Next action

The first scheduled nightly after merge is the hosted evidence for the checker.
Tier B stays a recorded candidate until one more stable era or an explicit
owner decision. A11's timing calibration still awaits the owner's answer.

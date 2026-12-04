# A10 coverage-floor proposal (owner review)

Date: 2026-12-04. Requirements: ENG-02/03/04; application-quality Q5.2.
Branch: `docs/current-task-tidy`, from merged #229 (`d136ac064`).
Status: **proposal only.** No coverage floor is enabled, approved or wired into
CI. This record does not authorize a workflow, gate or release change.

The machine-readable inputs, ranges and proposed values are in
[the proposal snapshot](2026-12-04-a10-coverage-floor-proposal.json).

## The decision requested

1. Accept the floor rule below (a whole-percent ratchet, window-based, lowered
   only by a reviewed change).
2. Enable **Tier A** floors in the nightly report at the values in this file.
3. Keep **Tier B** as recorded candidates until one more stable era, or accept
   the same rule for them now.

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
  2026-12-04 (runs 45820390010 … 47265140071).
- **Floor:** the whole percent of (minimum percentage in the window − 1.0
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

## Tier A — recommend enabling now

Windows and/or portable crates whose percentage is flat inside the window:

| Module | Window lines % | Floor | Headroom | Note |
| --- | ---: | ---: | ---: | --- |
| `dsp` | 95.716 | 94 | 1.72 | flat; two denominators only |
| `driver-helper` | 68.083 | 67 | 1.08 | flat |
| `engine` | 94.511–94.538 | 93 | 1.51 | flat |
| `domain` | 94.554 | 93 | 1.55 | flat in window; 92.18 in the old era |
| `protocol` | 97.989 | 96 | 1.99 | flat in window; 95.99 in the old era |
| `recording` | 91.568 | 90 | 1.57 | flat |
| `storage` | 91.955–92.177 | 90 | 1.96 | denominator grew 6 889 → 7 421 overall |
| `windows-audio` | 71.671–72.262 | 70 | 1.67 | denominator grew 13 368 → 13 725 |
| `plugin-host` | 62.791–62.857 | 61 | 1.79 | flat |
| UI lines | 73.48–73.70 | 72 | 1.48 | Vitest totals |
| UI statements | 71.77–72.02 | 70 | 1.77 | Vitest totals |
| UI functions | 69.72–70.08 | 68 | 1.72 | Vitest totals |
| UI branches | 68.69–69.03 | 67 | 1.69 | Vitest totals |

`domain` and `protocol` are below their Tier A floor only in the pre-Nov-25
era; the window is flat. If the owner prefers a strict whole-history rule, move
them to Tier B.

## Tier B — record the candidate, enable after one more stable era

These modules changed their code/test denominator materially in the 30-day
window and still have a wide whole-history range. Their window-only range is
already narrow, so the candidate floors are safe, but one more era confirms the
new baseline:

| Module | Window lines % | Whole-history % | Floor | Headroom |
| --- | ---: | ---: | ---: | ---: |
| `control` | 72.704–73.039 | 69.083–73.039 | 71 | 1.70 |
| `shell` | 65.38–65.986 | 58.253–65.986 | 64 | 1.38 |
| `transport` | 93.02–93.059 | 90.391–93.059 | 92 | 1.02 |
| `cli` | 87.645–87.838 | 87.106–87.838 | 86 | 1.65 |

## Why the percentages moved (source, not noise)

Denominator and coverage changes line up with merged work, which is why a
floor must be a ratchet rather than a fixed target:

| Rows | Change | What moved |
| --- | --- | --- |
| Nov 24 → 25 (`0fb41911` → `4d62a1ea`) | #187–#189 contract/fault/fuzz tests, plan archive | `control` +902, `shell` +949, `engine` +53 lines; `shell` 59.41 → 62.46 % |
| Nov 25 → 26 (`4d62a1ea` → `2002d773`) | #191–#193 updater core, 16 cables, soak runner | `shell` +1 104 lines; `shell` 62.46 → 65.98 % |
| Nov 26 → 27 (`2002d773` → `9931bb42`) | site 404 pages | no crate/UI denominator change; `shell` 65.98 → 65.954 % (noise) |
| Nov 27 → 28 (`9931bb42` → `a48e76d2`) | #199 recovery state, #200 packaged UI, docs | `control` +160, `storage` +56, UI +21 |
| Nov 28 → 29 (`a48e76d2` → `08dc5da3`) | themes, recorder recovery, update checks | `control` +269, `storage` +365 (87.7 % covered) → `storage` 92.18 → 91.96 % |
| Nov 29 → 30 (`08dc5da3` → `ffd7e2f3`) | website i18n/screenshots (+17 k lines, mostly site) | UI +104; crates flat |
| Nov 30 → Dec 1 (`ffd7e2f3` → `c30c26b3`) | per-user MSI updater, protocol 1.2 | `shell` +754, `windows-audio` +128, UI +130; `shell` 65.97 → 65.40 % |
| Dec 1 → Dec 3 (`c30c26b3` → `d27a2cd7`) | 0.0.36 prerelease, dependency fixes | `windows-audio` +21 |
| Dec 3 → Dec 4 (`d27a2cd7` → `09159383`) | device-loss repair, resume regressions, driver records | `shell` +81, `control` +10, `windows-audio` +41, UI +9 |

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

## Recommended enforcement, if approved

This is the change a later, separately authorized implementation would make:

- Add a checked-in floor table (module and UI dimension → floor) beside the
  existing quality tools, plus a small `coverage-floor` checker and tests.
- In the nightly `Coverage summary` step, after `coverage.env` is written, read
  the per-module counts from the same JSON inputs and fail the nightly (not a
  required PR check) with the module, measured value, floor and covered/count.
- Print every module's measured value and floor in the step summary so a slow
  drift is visible before it fails.
- Keep the existing trend table; per-module detail stays in the summarised
  step and the retained artifacts.
- Document the enabled floors in the operations verification/quality page, not
  as new NFRs; the specification's budgets remain acceptance targets.
- A floor change is its own reviewed commit with the evidence for why the
  module moved.

A one-week warning-only period is optional and recommended before enforcement.

## What this is not

- Not a PR gate and not a release gate.
- Not branch coverage for Rust, and not per-file/region evidence.
- Not a local coverage run; the numbers are hosted nightly artifacts.
- Not authorization to change `quality.yml`, tools, thresholds or a release.
- Not evidence that any failure path, concurrency case or hardware path is
  tested.

## Rollback

Delete the two proposal files and revert the plan/status links; no code,
workflow or threshold changed. The retained nightly snapshots are untouched.

## Next action

Owner answers the decision above. On approval, prepare a separate change that
adds Tier A floors and the checker, run the quality-tool tests, and confirm one
nightly passes with the floors enabled before enabling Tier B.

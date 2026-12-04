# Active plan — current priorities (2026-12-04)

## Where things stand

The latest published app-only release is **0.0.36**, unsigned and experimental.
Its exact public MSI passed the signed-in standard-user 0.0.35 -> 0.0.36
upgrade, saved-route retention, visible launch/current-version check and
Defender scan/event checks. This is not full M08 qualification: the exclusion
list, browser/MOTW, second-PC and remaining hardware/human gates were not
closed by that run. [Exact artifact and limits](evidence/2026-12-03-msi-036-qualification.md).

The completed work in #199, #208, #211-213, #225-226 and #228-229 is history,
not a queue to implement again. The former chronological index is preserved
in [December 4 history](../archived/2026-12-04-active-plan-history.md);
[the archive index](../archived/README.md) identifies completed and superseded
execution records. Specifications and evidence stay at their stable paths.

## Current priorities

1. **A10 — coverage-floor proposal prepared; owner decision needed.**
   Fourteen documented successful scheduled rows over twelve commits meet the
   sample prerequisite. The proposal uses the eight most recent rows, a
   whole-percent rule (window minimum − 1.0), Tier A floors for flat modules,
   and Tier B candidates for modules that changed denominator. No floor is
   enabled or approved. Requirements: ENG-02/03/04.
   [Proposal and decision](evidence/2026-12-04-a10-coverage-floor-proposal.md).
2. **A11 — timing-calibration design prepared; owner decision needed.**
   The design separates backend first-response time from usable-UI time, shows
   that the current `warmUiReadyMs` stops after post-restart checks (not at the
   canvas), and defines a bounded same-SHA protocol (10 within-runner, 15
   across-runner, 10 reference-PC) with runner/runtime identity. Timings stay
   report-only; NFR-14's 3 s/8 s remains a reference-PC budget. Requirement:
   NFR-14. [Calibration plan](evidence/2026-12-04-a11-timing-calibration-plan.md).
3. **Real in-app update — waiting for a newer release.**
   Preserve saved clone `AR-MSI-036-Earlier-20261203`
   (`865e0f81-0a2c-44ca-8f30-dc3ddd4668c4`) with installed 0.0.36.
   When a separately authorized 0.0.37 release exists, verify download,
   signature acceptance, deliberate Restart to update, reopen and route
   retention against the real GitHub feed. Do not publish a release merely
   to close this gate. Requirements: UI-18, SEC-11, DIST-02/08.
   [Qualification and next run](evidence/2026-12-03-msi-036-qualification.md#successful-signed-in-qualification).
4. **Remaining app reliability measurements — need the owner/hardware.**
   CABLE-A continuity passed its recorded isolated signal repeat. The
   CABLE-B eight-channel decision/check (C2) and licensed latency-changing
   plugin run (G8) remain in [code-review fixes](code-review-fixes.md).
   Do not restart the passed C1 campaign or deferred eight-hour soak.
5. **Human review — needs eyes, ears or participants.**
   F7 MCP-page visual confirmation, plugin/editor listening checks,
   first-use studies (I1/I2), independent UI grading (I3), and fluent language
   review (I4) remain in [human-gated tasks](human-gated-tasks.md).
   F1/F3/F6 passed on the exact local 0.0.35 candidate; F4/F5 retain their
   dated 0.0.33 passes. F2 remains skipped by owner decision.
   [Native evidence](evidence/2026-12-02-native-ui-qualification.md).
6. **Driver track — owned by the driver agents.**
   Use [driver sign-once](driver-sign-once.md), its
   [inventory](driver-irreversibility-inventory.md), and the current
   [December 2 campaign](driver-night-2026-12-02.md).
   Those records own the live update/route/configuration, 24-hour pool and
   other driver gates. This documentation cleanup neither reorders their
   work nor authorizes starting, stopping, cloning or resetting their VMs.

Signing remains deferred until **2027-03-05** under the OSSign decision (B1);
no purchase or enrollment is authorized meanwhile. Newer releases, a second
Windows build/reference PC, real audio and missing credentials remain separate
prerequisites; a portable test cannot replace them.

## Recently completed

- Native device-loss status/named alert and live DPI repair: #226 merged;
  F1/F3/F6 attended passes remain tied to their candidate hash.
- Wake inventory investigation: #228 merged. The existing 300 ms retry
  recovered; regressions pin the observed error and idempotent stopped
  restart offer. Underlying transient Windows cause remains unknown.
- Published MSI qualification and nightly audit/reporting correction:
  #229 merged. No runtime retry, timing or coverage policy changed.
- Dependency repair: #225 merged. Its old PR-approval wait is resolved.
- Recorder/comparison, app candidate, UI browser rounds and website work:
  archived with their remaining human/release limits, not represented as
  unfulfilled implementation tasks.

## Open owner gates

[Human-gated tasks](human-gated-tasks.md) holds the remaining decisions,
hardware, purchase, listening and participant gates. Dated failed attempts stay
in their evidence records. Archiving a plan is not a pass or a waiver.
The [future index](../future/README.md) remains deferred backlog rather than
implicitly authorized work.

## Active plan index

- [Human-gated tasks](human-gated-tasks.md)
- [Code-review measurement remainder](code-review-fixes.md)
- [Owner decisions](owner-decisions-2026-11-27.md)
- [Driver sign-once](driver-sign-once.md)
- [Driver inventory](driver-irreversibility-inventory.md)
- [December 1 driver campaign](driver-night-2026-12-01.md)
- [December 2 driver campaign](driver-night-2026-12-02.md)
- [Completed/superseded execution records](../archived/README.md)

## Next action

The next independent app task is the owner's A10/A11 decision. On approval, a
separate change adds the Tier A coverage floors and the warm-metric split with
its regression test, then runs the bounded timing calibration. The real updater
run waits for a separately authorized newer release.

Documentation maintenance (ENG-04): preserve historical evidence and stable
specifications, archive completed/superseded app records, repair links and
validate the current queue. Driver records and VM state are excluded.
Rollback is a revert of the documentation-only cleanup commit. No new PR or
release is authorized. [Reconciliation record](evidence/2026-12-04-task-document-reconciliation.md).

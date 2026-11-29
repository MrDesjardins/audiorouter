# Driver continuation, November 28/29

Archived after the authorized window's work ended. The six-hour pool and
controls passed; the final two-boot rehearsal is incomplete. Driver gates
remain open; this closes only the bounded campaign, not the driver milestone.

Owner authorized ten unattended hours after the UI grading thread finished.
Takeover: 2026-11-28 21:27 PST; hard stop: 2026-11-29 07:27 PST
(15:27 UTC). No PR, host driver installation, purchase, or host security change.

## Objective and prerequisites

Continue W1/W5 of [driver sign-once](../active/driver-sign-once.md), covering SEC-08,
VCAB-24/25/28/30 and VDEV-09. D1 and D2 are satisfied with the accepted WSL
caveat. Preserve unrelated dirty UI files and prior driver evidence. Prior
NEM continuity rehearsals earned zero valid hours; do not repeat a long soak
without a viable short-run result. Driver-source decisions in D3 remain open.

## Ordered work

1. Reconcile the retained November 28 Verifier host-load CSV and runner state.
   The runner currently discards block/process window starts across planned
   restarts, so final grading sees only the post-restart tail. Reproduce through
   the real Session-Round2 function with mocked guest operations, preserve
   boundaries in serialized state, and run the Windows PowerShell regressions.
2. Re-grade retained evidence without changing its original verdicts. Record
   timestamps, row boundaries, gaps and limitations. No claim of stall-free
   operation follows from an idle host.
3. Inspect remaining W1/W5 harness and VM-only churn opportunities. Favor
   load-tolerant lifecycle/security evidence over another unusable timing soak.
   Run bounded VM blocks only after checking no competing process owns the VM.
4. Inspect results, update evidence and next action, and stop owned processes
   and VM by the hard deadline. Use bounded continuation tasks as needed.

## Validation and rollback

Host harness: Windows PowerShell 5.1 regression suite and parser checks;
reproduce the old failure before applying the fix. VM runs: retain SYS identity,
host CSV, VBox log, guest state and raw output. VM timing is indicative, never
hardware evidence. No kernel source change in this initial work package.
Rollback: revert only this task's harness edits; keep immutable raw evidence.

## Progress

Initial inspection: UI grading finished at 05:25:15 UTC. VM is stopped (no
running VM reported). Shared checkout branch is
`fix/recorder-recovery-and-comparison`, HEAD `f9fae8765`; unrelated dirty files
remain in place. November 28 Verifier archive has 1,185 valid host rows;
the final saved step boundary is 1,183. Rows from 601 onward grade Idle
(584 samples, mean other CPU 0.4%, least available memory 9,342 MB), while
the original final block/process verdict is REVIEW/NoData. Boundaries and
coverage still need reconciliation before assigning a corrected interpretation.

The regression exercised the real Session-Round2 and Save-State functions:
all four assertions failed before the fix and passed afterwards. The existing
round2-support suite also passed on Windows PowerShell 5.1; the new regression
is now included in that suite. Kernel source and binaries remain unchanged.

Retained CSV rows 601..1184 span 08:28:35..11:55:47 UTC with maximum sample
gap 22 seconds (mean 21.324 seconds). This is continuous host coverage through
the long guest stall, not a host/guest clock mismatch. The first runner's
sampler gate reported 601 rows. Original REVIEW verdicts remain untouched.

21:30 PST: launched the bounded control block via existing host watcher
`C:\VMs\ar-share\night-tools\d3v.ps1`, PID 23340, new bundle
`rc-0.2.5-r10-window`, `-Blocks control -Extra "-FuzzSeconds 1800"`, hard
stop 01:30, silence allowance 150 minutes, maximum one silence reset. Owned
sampler PID 25804 expires around 01:30 (240 minutes). The new bundle contains
frozen SYS D2C26DD92C0038FDCF661159FE333F962C9C3C5FB0942A5ED825A5649EBC234A;
runner SHA-256 CDEEB0615EE49D10DB9250071B3F81C7AEDD0938BBBFB75DF9B3726482516A57.
It is an explicitly dirty rehearsal overlay with a new per-file manifest,
not a release package. No competing VM owner was found. VM was saved before
the watcher restores the disposable checkpoint. No host builds are running.

Full host test output: `C:\VMs\ar-share\results-20261128-2135-planning\round2-tests.txt`.
`git diff --check` passed. Next checkpoint scheduled for 22:05 PST; final
cleanup scheduled for 07:20, seven minutes before the hard deadline.

Next action: confirm guest control block progress and preserved hostWindows;
use results for W1 attribution, not continuity or valid soak hours.

22:05 checkpoint: [evidence](../active/evidence/2026-11-29-driver-continuation.md).
Control A fuzz is running, install/identity passed, watcher and sampler are
alive, screenshots changing. Real guest state has both initial windows at
1194 and the current step boundary at 1212. No catch-up lag logged yet.
Do not claim a no-driver control: this block keeps AudioRouter loaded.
If control finishes with no unresolved defect, use the remaining window
for a bounded extended tagged-pool run on frozen 0.2.5. This is partial
VCAB-28 evidence, never its 24-hour gate or G3's 72-hour maximum-cable gate.

23:10 checkpoint: control A/B both passed 1,800-second fuzz, no bugcheck,
Verifier reset/removal and quieting rollback passed. Host windows survived
real reboots: 253 samples, mean other CPU 1.0%, least available 6,992 MB.
VBox accumulated about 375 seconds catch-up lag, including stalls with
AudioRouter-specific Verifier off. Raw archive and nested evidence archives
copied beside the host log before the next snapshot restore.

23:10:45: launched a six-hour tagged-pool block (360 minutes, one render
feeder into Cable A, no capture consumer) on frozen 0.2.5, bundle
`rc-0.2.5-r11-pool`. Watcher PID 59156, hard stop 07:15; sampler PID 8968,
475 minutes (expires about 07:05). Previous owned sampler 25804 was stopped
after command-line/creation-time verification and final CSV preservation.
If sampling expires before cleanup, the tail cannot be judged idle. No
max-cable or 24-hour memory gate is claimed by this partial run.

A second regression found that earlier completed block windows could expand
into later blocks after a reboot. Three new assertions failed before the
repair and passed after: block end is serialized, a completed block is
not replayed, and its load verdict excludes later blocks. The source now
persists `hostWindowEnds`. The running single-block pool bundle deliberately
keeps the already VM-exercised first repair; no live file was changed.
Next: verify pool start/flat samples and run the full host suite for this
additional window-end repair. Continue checkpoints through the deadline.

Second full Windows PowerShell suite PASS, retained as
`results-20261128-2135-planning\round2-tests-window-ends.txt` on the share.
All seven restart-window regressions pass. `git diff --check` passed.
The first docs acceptance run passed (340 Markdown files, 1,986 links).
Next automatic checkpoint: 00:00 PST, to confirm pool samples and then
arrange later checks through completion and final cleanup.

00:00 PST checkpoint: pool is active on the expected 0.2.5 driver, 82
samples through guest minute 40.85. Driver tags are unchanged at 536,800
bytes (28 allocations), fitted growth 0 MiB/h. The host window has 133
samples, mean other CPU 2.8%, peak 12%, least available memory 8,458 MB:
Idle. No catch-up lag entry found in the current VBox log. Watcher and
sampler are alive. Copies of state, pool CSV, host CSV, VBox log and a JSON
summary are in `results-20261128-2310-pool\checkpoint-0000` on the share.
This is an intermediate observation, not the final pool verdict.
Next checkpoint: 03:00 PST. Allow the six-hour run to finish before any
other VM workload. Preserve raw outputs before restoring its checkpoint.

03:00 PST checkpoint: 440 pool samples through minute 220.64; tagged
memory remains exactly 536,800 bytes, fitted growth 0 MiB/h. Host window
639 samples, mean other CPU 3.2%, peak 23%, least available 8,169 MB,
Idle. No catch-up entry found; watcher/sampler alive. Evidence copied to
`results-20261128-2310-pool\checkpoint-0300`. On this progress the block
should finish around 05:20, leaving time for result review and a bounded
multi-block VM check of the final harness repair. Next checkpoint 05:30.

05:30 review: six-hour pool PASS, 717 samples, tagged growth 0 MiB/h,
28 allocations throughout, no tone restart, no bugcheck. Whole-system pool
slope 0.005 MiB/h. Host Idle (1,031 samples, mean other CPU 3.4%, least
available 8,098 MB). Removal and quieting rollback passed. Raw/nested ZIPs,
CSV, state and manifest copied to the host result folder before restoring.
Archive SHA-256 and scope are in the linked evidence.

05:31: launched final real multi-block verification on frozen 0.2.5, new
bundle `rc-0.2.5-r12-windows`, watcher PID 3304. Args: `-Blocks pool,repro
-PoolMinutes 15 -FuzzSeconds 60 -ReproBoots 2`, hard stop 07:00, silence
limit 30 minutes, maximum one silence reset. Existing sampler 8968 covers
this deadline. Fifteen minutes (rather than the initially suggested five)
allows ten samples after the pool grader's five-minute warmup. This run
checks final `hostWindowEnds` persistence through later-block reboots;
it is not the full D2 reproduction or a new memory qualification.

Next action: review around 06:40, preserve final outputs, inspect the
complete task diff, and finish cleanup before 07:27. No new test driver
binary, host security change, PR or release was produced.

## Final review and cleanup, 06:40-06:45 PST

Final multi-block rehearsal stopped at 06:32 under its one-reset limit.
The guest stopped responding after the planned restart for repro boot 2;
the host retained screen, vCPU state, stack and logs before the reset.
VBox logged 1,814 seconds catch-up lag, corroborating a VM-wide stall.
Boot 1's 60-second Verifier fuzz and two-minute watch passed. Boot 2,
post-run crash checks and guest cleanup did not complete: no full repro
pass is claimed. The VM was powered off by the bounded watcher.

The window fix WAS exercised: the completed pool window stayed rows
2544..2604 (61 samples) across the later repro reboot, and its identical
host verdict was retained. Shared state preserved `hostWindowEnds.pool =
2605`, `hostWindows.repro = 2605`. The pool step ran once, 30 samples,
flat driver tags. This verifies final source behavior through the actual
guest runner; the overall rehearsal is incomplete, not a clean session.

Preserved final state, pool CSV, manifest, host CSV and all available host
diagnostics under `C:\VMs\ar-share\results-20261129-0530-pool-repro`.
There is no final guest ZIP because the runner never finished. Guest-local
raw files remain on the powered-off VM disk; do not restore a snapshot if
they are needed. Guest Verifier/quieting cleanup is unverified for this
last run; next use must restore the disposable `04-signed-in` baseline or
recover those files first and explicitly clear the test settings.

Owned sampler 8968 was stopped after matching its command line and its
creation timestamp (including the recorded second). Watchers 3304, 59156,
23340 and old sampler 25804 are absent. No running VM was listed. No
further workload will start. Final scheduled cleanup and this campaign's
last continuation were disabled after verification. The schedule list has
no future campaign run; an unrelated thread's schedule was preserved.

## Handoff and next task

Changes: `tools/vm/run-stage-a.ps1`, `round2-support.tests.ps1` and new
`round2-window.tests.ps1`; this plan and its evidence; a pointer inserted
in `current.md`. At campaign handoff, changes were uncommitted on the
original branch; unrelated dirty files were preserved. The owner subsequently
authorized committing, pushing and opening a new PR for this work.
Seven focused regressions and the full Windows PowerShell host suite pass;
docs acceptance and diff whitespace checks pass. No Rust/UI/kernel change
needed those build suites in this task.

Next driver task: resolve W1/D3 frame-clock and live-update/restart policy
decisions using the completed equal-start A/B and retained live results;
then continue the approved 0.3.0 work packages. The VM still cannot qualify
continuity. VCAB-24/25 hardware timing, VCAB-28's 24-hour run and the
maximum-cable G3 gate remain open. The six-hour one-render pool adds memory
evidence only. No signing/release gate is passed by this campaign.

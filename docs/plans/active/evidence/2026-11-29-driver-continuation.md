# Driver campaign evidence, November 28/29

Requirements: SEC-08, VCAB-24/25/28/30; W1 attribution and W5 harness.
Authorization and deadline: [execution plan](../../archived/2026-11-29-driver-night.md).

## Host-load reconciliation from the previous night

Original input folder: `C:\VMs\ar-share\results-20261128-0026-verifier`.
CSV SHA-256:
`08ABF0023A76BE2DE6D97F058ED2B7C3D99EB1BAA55C597C6A99FCA3476BDD99`.
Archive `stage-a-round2-20261128-035529.zip` SHA-256:
`FE5046DE440AF13CB226125D306E77FDB68CD4B62A0F3FD8953E9B2EA572E2B4`.
Neither original file nor its REVIEW verdicts was modified.

The guest's initial sampler gate recorded 601 parsed rows. Replaying the
unchanged CSV through `Get-HostLoadRows`, `Get-HostLoadWindow -From 601`,
and `Get-HostLoadVerdict` yields 584 rows, Idle. First and last host UTC
timestamps: 2026-11-28 08:28:35 and 11:55:47. Mean non-VM CPU 0.4418%,
peak 25%; least available memory 9,342 MB. Maximum adjacent sample gap
22 seconds; mean gap 21.324 seconds. Machine-readable replay output is
`C:\VMs\ar-share\results-20261128-2135-planning\prior-verifier-host-reconciliation.json`.

This boundary is inferred from the original gate, since the old runner did
not persist the first block boundary. It starts after installation began;
do not infer coverage before the first sample. It covers both fuzz rounds
and the prolonged VM stall. An idle host does not imply a responsive guest.
The two fuzz passes stand with the recorded NEM stall; VCAB-24 and hardware
timing remain open.

## Harness regression and repair

Cause: planned reboots re-enter `Session-Round2`. Local `$from` and
`$processRows` were replaced with the latest CSV count, and completed steps
were skipped. Final grading consequently saw only the cleanup tail, sometimes
zero samples. This was not a guest/host timestamp comparison failure.

`hostWindows` now serializes the initial runner and block row boundaries.
Legacy state starts a new boundary rather than inventing old coverage.
`round2-window.tests.ps1` invokes the real Session-Round2 and Save-State
functions with mocked VM operations, simulates a planned restart and JSON
reload, and checks that row zero also survives. All four assertions failed
on the original runner and passed with the repair. The regression runs as
part of `round2-support.tests.ps1`.

Windows PowerShell 5.1: full round-2 host suite PASS, retained output
`C:\VMs\ar-share\results-20261128-2135-planning\round2-tests.txt`.
`git diff --check` PASS. No Rust, UI, or kernel source changed in this fix.

## Current control run, 22:05 PST checkpoint

Folder: `C:\VMs\ar-share\results-20261128-2130-control`.
Frozen driver 0.2.5 identity and installation passed. Guest is in
`control: A Verifier off: fuzz`; host watcher reports changing screenshots
and no catch-up lag line yet. Both sampler and watcher remain alive.
State contains `hostWindows.control = 1194` and `hostWindows.runner = 1194`,
while the current step starts at row 1212. The new fields reached the real
guest and its shared state. Reboot persistence is not yet VM-verified.

Control B will watch Microsoft's audio stack only. AudioRouter's driver is
still loaded in both parts: a stall there cannot alone exonerate its code.
This is comparative attribution evidence, not a no-driver control or an
audio-continuity qualification. No result claimed before it finishes.

## Control result, 23:10 PST

Archive `stage-a-round2-20261128-225742.zip`, SHA-256
`2DF1793D262A2681219AEF7F942849739182B33218967607D18694C7AA0A185C`.
Both 1,800-second fuzz controls passed (no unexpected result, no crash),
both 10-minute post-fuzz watches passed (maximum in-guest gaps 7.5/5.9 s).
Verifier off, no bugcheck/dump, driver removal and quieting restore passed.
The archive, nested evidence ZIPs, manifest and final guest state were copied
to the host result folder before the next restore.

The repaired guest retained initial row boundaries 1194 through planned
reboots. Final block and runner host verdicts cover 253 samples: Idle,
mean non-VM CPU 1.0%, peak 14%, median available 8,573 MB, minimum 6,992 MB.
This exercises the repair through the real VM entry point. VBox.log's final
catch-up total is about 375 seconds; therefore neither the short in-guest
watch gaps nor Idle means the VM kept real time. Both controls kept the
AudioRouter driver loaded. No-driver attribution remains unproven.

## Completed block boundaries

Follow-up host regression uses the real Session-Round2 across two mocked
blocks and a restart in the second. Before the repair, all three new checks
failed: the first block's end was not saved, it was invoked again, and its
window extended into later activity. Persisting `hostWindowEnds` fixes all
three. The seven focused checks pass. The source repair is separate from
the already-running pool rehearsal, whose bundle contains the first fix.

## Pool intermediate checkpoint, 00:00 PST

`results-20261128-2310-pool\checkpoint-0000` on the host share contains
immutable copies of the four live evidence files and `summary.json`.
82 samples span guest minutes 0..40.85. Tagged bytes are 536,800 at both
ends, growth 0 MiB/h; allocation count remains 28. Host window from row
1475 contains 133 samples, mean other CPU 2.8%, peak 12%, minimum available
8,458 MB, Idle. Watcher and sampler remain active and the current VBox log
contains no catch-up lag entry. The six-hour run has not finished; this
does not satisfy the 24-hour VCAB-28 or maximum-cable G3 gate.

03:00 PST: another checkpoint in `checkpoint-0300` preserves 440 pool
samples through minute 220.64, unchanged 536,800 tagged bytes and 0 MiB/h
growth. Host: 639 samples, mean other CPU 3.2%, peak 23%, least available
8,169 MB, Idle. No VBox catch-up entry found; no interruption performed.

## Six-hour pool result, 05:30 PST review

Archive `results-20261128-2310-pool\stage-a-round2-20261129-052015.zip`,
SHA-256 `3853833DDB661769B4651D91AAA9435CD3FECB321A56C265001BF5C1B8CF64BB`.
The runner completed 360 minutes: 717 samples, tagged memory 536,800 bytes
and 28 allocations throughout, fitted tagged slope 0 MiB/h. Whole-system
nonpaged pool slope 0.005 MiB/h. No feeder restart, bugcheck or dump.
Removal and guest quieting rollback passed. Final host window: 1,031
samples, mean other CPU 3.4%, peak 25%, median available 8,689 MB, minimum
8,098 MB, Idle. Watcher finished at 05:21:42 and powered the VM off.

Raw/nested evidence ZIPs, final state, manifest, pool CSV and an additional
05:30 host CSV were retained beside the watcher log before the next restore.
This is frozen-0.2.5, one render stream with no capture consumer. VCAB-28's
24-hour and G3's 72-hour maximum-cable gates remain open. It does not add
audio-continuity hours.

Final short multi-block rehearsal uses `rc-0.2.5-r12-windows`, runner
SHA-256 `06594516D8898884303481C89FD74B4BEF8883FC94CB95138690010C3816D526`.
Pool 15 minutes precedes two 60-second Verifier repro boots. Its purpose
is real restart-window lifecycle verification, bounded at 07:00 PST.

## Final multi-block VM result and cleanup

`C:\VMs\ar-share\results-20261129-0530-pool-repro` retains host log,
final/shared state, pool CSV, manifest, host CSV, freeze screenshot, stack,
vCPU state and VBox log. It has no completed guest result ZIP.

The 15-minute pool step passed with 30 samples, flat tagged bytes and no
feeder restart. Its whole-system nonpaged slope was 142.29 MiB/h during
this short boot window; no ownership attribution is established for that
system-wide growth. The driver-tagged allocations stayed flat. Do not
use a short system-wide slope as a long-run driver leak verdict.

At the next block's reboot, persisted pool bounds stayed 2544..2605
exclusive (61 samples), while repro began at 2605. The repeated pool
host verdict is identical: mean other CPU 2.0%, peak 10%, minimum available
8,410 MB, Idle. There is one completed pool step in `done`, one pool
measurement, and its earlier window did not expand. This directly exercises
the final repair through real guest serialization and restart.

Repro boot 1's 60-second Verifier fuzz and two-minute watch passed. After
its planned restart, the VM gave no response for 30 minutes. The watcher
preserved diagnostics then reset at 06:32:04 and stopped under its one-reset
limit. VBox logged 1,814.303 seconds of catch-up lag at that reset. The
second boot, final crash checks, Verifier reset/removal and quieting restore
did not finish. This is an incomplete, VM-stalled rehearsal, not a passed
two-boot or D2 qualification. No new driver-fault claim follows from it.

The watcher powered off the VM at 06:32:11. At 06:40-06:45, no running VM
or owned watcher remained; sampler 8968 was stopped after verifying its
exact command line and creation second. Guest-local raw data remains on
the powered-off VM disk; the next user must recover it before a snapshot
restore if needed. Guest test settings remain unverified until baseline
restore or explicit cleanup. No host security or audio settings changed.

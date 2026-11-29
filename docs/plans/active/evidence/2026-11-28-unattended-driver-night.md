# Unattended driver VM campaign, 2026-11-28

Owner authorized eleven unattended hours after PRs 201, 203, 204, 205, 206
and 207 completed. All six are merged. Start approximately 23:29 PST
November 27; deadline 10:29 PST November 28.

Requirements: VCAB-24/25/28/30, SEC-08, NFR-02. Follow
the next-night sequence in ../driver-sign-once.md: equal-start A/B on
rc-0.2.5-r9 (up to three hours), Verifier on r9 (up to five hours,
150-minute silence allowance), then rc-0.2.7-soak at sixteen cables for
the remaining window. Rehearsal hours never qualify 0.3.0.

Preflight: AR-DriverTest powered off at 04-signed-in; 8 GB guest memory;
234 GB free disk; both guest bundles and password file present. No existing
night runner or running VM found. Host preflight refused only WSL, which
the owner previously approved leaving on; retain that caveat and measured
host-load data. No host security settings or driver installation changed.

Runner: C:\VMs\ar-share\night-tools\night.ps1 -End 10:29.
Its sampler path referenced a removed driver16 worktree; repaired to
C:\code\audiorouter\tools\vm. PowerShell parse check passed.
Evidence is written under C:\VMs\ar-share\results-* and night-*.log.

Stop/rollback: bounded host runner ends each VM block at its deadline;
soak pauses itself at 10:29. Preserve logs before any reset. Do not alter
host Secure Boot, Memory Integrity, hypervisor settings, live audio defaults
or install a test driver on the host. No driver-source changes or signing.

Next action: confirm runner launch and guest progress; inspect each block's
records and classify VM stalls separately from driver failures. No results
are claimed yet.

## Midnight checkpoint

00:00-00:03 PST: runner PID 2720 and AR-DriverTest remain active. A/B
completed phases 1 and 2 and is executing phase 3; loaded-image checks passed
for 0.2.5 and RC3, and both used the 180-second post-restart settling step.
Underruns occurred in both drivers' restart cases; no A/B verdict yet.
VBox.log records a 93-second timer catch-up interval, so retain the NEM caveat.
Host-load rows remain fresh (recent available RAM about 9.3-9.9 GB).

Preserved state/rows as round2-state-midnight.json and
round2-ab-rows-midnight.jsonl in C:\VMs\ar-share\results-20261127-2330-ab.
Read-only guest robocopy copied nineteen C:\ar\evidence subdirectories into
that result folder's raw-evidence directory, protecting completed raw runs
from later snapshot restoration. No reset, duplicate campaign or driver
change was performed. Continue the existing bounded runner.

## 03:00 checkpoint

A/B finished at 00:25, all six equal-start phases, 23/24 tone runs valid.
The runner verdict is PASS / no regression: steady median render underrun
RC3 0 frames versus 0.2.5 0; restart medians RC3 3984 versus 0.2.5 2384.5
frames. Median late counts: steady 0/0, restart 2/0.5. This is a relative
VM comparison, not clean continuity or hardware latency evidence. The
reported host-load window was idle (mean other CPU 1.3%, peak 6%); that
runner window covers only nineteen samples, so retain the full host CSV
and VBox timer-lag caveat rather than claiming an entire stall-free run.
Archive: results-20261127-2330-ab/stage-a-round2-20261128-002451.zip.

Verifier began 00:26 on a fresh restore, driver image D2C26DD92C00,
Verifier active confirmed. At 03:00 it is still in round-one 30-minute
IOCTL fuzz, with no screen/state/echo progress since about 00:46.
The runner has not yet reached its 150-minute silence limit. No early
reset performed. Preserved screen-0300.png, VBox-0300.log,
cpumguest-0300.txt, stack-0300.txt, round2-state-0300.json and
host-load-0300.csv in results-20261128-0026-verifier. Recent host other CPU
is zero; guest unresponsiveness is not a passing Verifier result.

## 07:00 checkpoint

Verifier recovered before the 150-minute reset threshold. Both 1800-second
fuzz rounds passed under active Driver Verifier; both ten-minute post-fuzz
responsiveness checks passed (longest sample gaps 6.2 and 7.1 seconds).
Controlled restart, Verifier reset, removal and no-bugcheck/no-dump checks
passed. Archive: results-20261128-0026-verifier/
stage-a-round2-20261128-035529.zip. Guest host-load matching returned REVIEW
(no samples for its time window), despite retained host CSV. VBox timer
lag accumulated about 8053 seconds; this is not a stall-free qualification.
No manual reset was performed at the 03:00 checkpoint.

Soak session 3 began 03:56. At 07:00 the global status reported no clean
hours, eight invalid and two failed records across all sessions. Filtering
this night's session 3 gives eight completed segments: one failed route/probe
exit and seven VM-correlated invalid segments; no corrupted impulses recorded.
The last segment's measured host was idle (other CPU mean 5.2%, peak 18%),
with VM-wide and cross-route events and no unexplained events reported there.

Per the soak runbook's all-segments-unusable stop rule, paused the existing
campaign at approximately 07:02. Confirmed control state pause and VMState
saved; CPU and guest RAM released. No new campaign launched. Snapshot of
records/control/guest state, host-load-0003.csv and VBox.log retained under
results-20261128-0356-soak/checkpoint-0700. The next scheduled final check
will verify it remains stopped by 10:29 and reconcile the evidence. No
clean-hour or Stage A completion claim is made.

## Failed soak segment investigation (VCAB-24, VCAB-30)

Session 3, segment 1 (`0003-0001-f8efe793`) started about 04:03 PST.
The preserved archive is `C:\VMs\ar-share\soak\evidence\0003-0001-f8efe793.zip`,
SHA-256 `D3E6D21FC73669140CFE46889D789A4ACEAA1DF6FDD2A390E40FCC1B6D09AB1B`.
Both `*-tone-stderr.txt` files say `recording buffer pool exhausted; disk
worker stalled`. Both `m03_bridge_tone` route processes exited 1, about
282 seconds into their 1240-second invocation. Both WASAPI impulse probes
exited 0 and continued through the missing output. The final missing runs
were 91,700 and 91,709 impulses, about 99.6% of each route's losses. Zero
impulses were reported corrupted, and the surviving bridge counters show
zero sequence gaps, non-finite samples or format mismatches. The run
reports 397 VM-wide events, 20 cross-route events, 16 relay trims and zero
unexplained events.

Both routes' progress logs show a 20.830-second pump gap followed by a
97.028-second pump gap. The final progress samples are about 7 ms apart on
the same guest QPC clock. The host VirtualBox log independently reports a
97.306-second guest heartbeat gap at VM elapsed `00:11:44.189299`, about
04:08:28 PST, with 128.415 seconds of timer catch-up lag. Both completed
WAV append maxima were below 0.32 ms (317 and 281 microseconds). The host
sampler recorded 4.4% mean and 16% peak non-VM CPU over the segment, with
at least 9,606 MB available. The same two route errors appear in the prior
session 2 segment 1 archive (`0002-0001-5853010b.zip`) after matching
119.8-second pump gaps.

The immediate exit is in the user-mode test tool's 64-block recording
pool. Its render worker consumes another free record buffer after each
packet and fails when the disk worker has not returned one. The matching
pump and VirtualBox heartbeat gaps strongly support VM-wide starvation
as the trigger. The error text describes buffer exhaustion and cannot
identify a slow disk by itself. The logs do not isolate what caused
VirtualBox to stop scheduling the guest or clear the driver's continuity
gate. The archive also contains a stale eight-cable banner and count:
the bundle's count helper scans A-H only, while both bridge queries report
16 active cables and the endpoint inventory includes I-P. A-B and C-D
were the two streaming routes.

Replayed the archive's `result.json` through `Get-SegmentOutcome` with an
idle host. It reproduces `fail`, reason `a route or probe ended with an
error`, zero valid seconds. The grade checks process exit codes before
the stall verdict. Keep the raw failure and zero credited time. A future
runner should timestamp the exit and explicitly identify this test-tool
error so a corroborated VM stall can be distinguished from an unrelated
route failure. A generic `vm-correlated` verdict alone is insufficient
to excuse every nonzero exit. The next qualification run needs an
environment that can sustain real-time audio. This investigation used
the retained evidence without resuming the saved VM.

## Final check at 10:30 PST

The soak stayed paused from about 07:02 through the 10:29 deadline.
VirtualBox reported `VMState="saved"` and listed no running VMs. The
guest's last heartbeat still shows segment 9 as `running` because the
saved guest could no longer update the file. Only eight segments wrote
results: one failed and seven invalid, with zero clean hours credited.

After the deadline, stopped the night runner's remaining status-reporting
child after verifying its command line, parent PID and the saved VM state.
This accounts for `step soak ended (exit -1)` in the host log. The parent
logged `night done` at 10:30:34. The parent, reporter, monitor and both
host-load samplers were no longer running at the final check.

VCAB-24 continuity remains open. The A/B result is a relative comparison
under VM conditions, and the Verifier fuzz results stand with the
host-load matching caveat. Review the host/guest clock mismatch and run
a short real-time continuity check on a suitable test environment
before another long soak.

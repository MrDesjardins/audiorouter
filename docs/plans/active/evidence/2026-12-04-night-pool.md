# Night of 2026-12-03/04: long 16-cable pools on the VM (VCAB-28, indicative)

Owner request (2026-12-03 evening): use the 10 free hours for the nightly
VirtualBox run on the driver. VCAB-28 asks for 24 hours, which does not fit
in a 10-hour window, so the night ran the longest pool that fits. The pool
starts from a fresh restore of `04-signed-in` each time; it cannot resume
after a reset.

Common setup: bundle `rc-0.2.9-p12-r10`, driver 0.2.9.0 (image SHA-256
F451276250D9…, the same image as the December 3 pools), `run-stage-a.ps1
-Session round2 -Blocks pool -PoolCables 16`, watcher `night-tools\d3v.ps1`
with silence limit 30 min and `-MaxResets 1`, WSL on (owner decision
2026-11-26). The watcher and the host-load sampler were started detached
(`Win32_Process Create`), so the agent session's 2-hour command limit could
not stop them.

## Attempt 1 (22:10): guest never ready

`results-20261203-2210-pool`. The guest did not answer within 15 minutes of
the restore, and the watcher powered it off. The agent had a Rust build and
test run going on the host during that boot (merging main into
`fix/cable-maintenance-window`), which probably starved it. Lesson applied
for the rest of the night: keep the host idle while a VM boots.

## Pool 1 (22:26 – 04:17): 309 minutes, then a VM-wide stall

`results-20261203-2226-pool`: `host.log`, `pool-tags.csv` (copied from the
share at 04:17), `round2-state-at-stall.json`, and the stall evidence
`stack-0417.txt`, `cpumguest-0417.txt`, `freeze-0417.png`.

- Setup steps, all PASS: install, status, quiet guest, driver identity,
  enable 16 cables.
- **Driver tags (MNWR, MNTR, SyAu, AUDR) flat for 309 minutes:** MNWR
  541,696 bytes (81 allocations), SyAu 38,736 (72), AUDR 272 (1), MNTR 0,
  from the first sample to the last. 614 samples, one every 30 s; the
  largest gap was 1.7 min, at the stall.
- Whole non-paged pool: rose about 32 MiB in the first 20 minutes (as on
  December 3), then 0.3 MiB over the next 289 minutes (0.07 MiB/h).
- Host, 22:43–03:44 PST: 846 samples, mean non-VM CPU 5.1 %, two single-sample
  spikes (67 % at 23:30, 77 % at 00:20), least available 5,249 MB.
- **03:44: the guest went silent** (screenshot unchanged, no echo, state
  file unchanged). The host stayed idle (non-VM CPU 0–8 %) and VirtualBox
  logged "Giving up catch-up attempt" with a 72 s lag at 04:06 and about
  32 minutes (1,937 s) at the reset. A lag that size means the whole VM
  stopped running, which is the NEM stall seen before (2026-10-10 lesson),
  not a guest or driver hang, which leaves the timer at seconds. The kept
  vCPU state shows three vCPUs in kernel code and one in user mode, with no
  bugcheck screen. The watcher reset the VM at 04:17 and ended the run as
  configured. No result archive was written, because the guest never got to
  its teardown (back to 2 cables, bugcheck check, removal).

Verdict: indicative PASS for driver memory over 309 minutes (5.1 h); the
run is not a complete pool record (no teardown steps) and does not count
toward VCAB-28's 24 hours.

## Pool 2 (04:17 – 07:18): 170 minutes, complete

`results-20261204-0417-pool`, `-PoolMinutes 170`, hard stop 07:55, archive
`stage-a-round2-20261204-071719.zip`, SHA-256
`5d606a4343d64084ea711c07e636ae85333f05ed86c9b8a6025043f87a555808`.

**PASS, every step.** 16 cables enabled. The driver tags went from 567 KiB to
567 KiB (0 MiB/h), and live allocations from 154 to 154. Whole non-paged pool
growth was 0.177 MiB/h. That took 338 samples, the largest gap was 0.9 min,
and the tone restarted 0 times. Then back to 2 cables, with no bugcheck or
dump, and the removal. Host: mean non-VM CPU 4.6 % (peak 25 %), least
available 5,145 MB.

## Summary

| Run | Minutes | Driver tags | Steps |
| --- | --- | --- | --- |
| Pool 1 | 309, ended by a VM-wide NEM stall | 567 KiB flat | setup PASS, no teardown |
| Pool 2 | 170 | 567 KiB flat | all PASS |

Together with December 3 (75 and 201 minutes), the 0.2.9.0 image has now
held its tagged pool flat on 16 cables for 755 minutes across four runs.
None of them reaches VCAB-28's 24 continuous hours. That run needs a window
longer than one night (the owner's PC busy with nothing else for about
25 hours), and the NEM stall rate seen here (one in about 8 VM hours
tonight) makes a 24-hour run in this VM likely to be cut. Bare metal or
native VT-x (no WSL) would avoid the stall; both are owner decisions.

## Likely cause of the stall: VirtualBox bug #1003

Research after the night (2026-12-04) found an open VirtualBox bug that
matches: [#1003](https://github.com/VirtualBox/virtualbox/issues/1003), "NEM
(Windows): guest freezes when the timer vCPU runs guest code without exits".
The first report was on 7.2.22. Later comments report it on 7.2.16 and 7.2.4,
on Windows 11 build 26300 (this PC's build), on Intel, with VBS on. We run
7.2.20, whose timer code the reporters found unchanged.

The reports trace the freeze in VirtualBox's source:

- The last vCPU runs all of the VM's timers.
- Under NEM, `WHvRunVirtualProcessor` has no timeout.
- When another vCPU marks a timer as due, the last vCPU's run is not
  cancelled.

While that vCPU runs guest code that never exits, no timer fires and the
whole guest freezes. A pause and resume ends it; reporters say a register
read on that vCPU usually does too.

Our stall matches:

- In `stack-0417.txt`, vCPU 3 (the last of four) was in user mode while the
  other three were in kernel code.
- The VM process used about one host core (4 % of 24 threads) throughout.
- The freeze ended when the watcher queried the VM's debugger: the
  1,937-second catch-up entry was logged at 04:17, the moment of the
  evidence capture and reset.

Changes made (`tools/vm/d3v.ps1`, tested by `tools/vm/d3v.tests.ps1`):

- `-KickMinutes`: read the last vCPU's registers, then pause and resume the
  VM after a few silent minutes, and again every as many minutes.
- `-StallMinutes`: ride through a stall that VirtualBox marks with a large
  timer catch-up, instead of resetting.
- `-BootTries`: restore and start again when the guest never answers.

Not yet run on the VM; the first long pool with `-KickMinutes 3` is the test.

Our data was added to the issue with the owner's approval on 2026-12-04
([comment](https://github.com/VirtualBox/virtualbox/issues/1003#issuecomment-7417954765)).
No personal details were posted.

Other findings, not acted on:

- **Power throttling.** Windows can place the headless VirtualBox process on
  E-cores as a background task. Some users exclude `VBoxHeadless.exe` from
  power throttling (`powercfg /powerthrottling disable /path ...`, elevated).
  That is a speed problem, not this freeze.
- **Fewer vCPUs** does not avoid the bug: the last vCPU always runs the
  timers. Issue #799 also reports boot hangs with 2 vCPUs.
- **Hyper-V** runs guests directly on the hypervisor, without NEM, and so
  avoids this bug. It needs Windows 11 Pro; enabling it on Home with an
  unsupported DISM script is possible but not supported. The VM guide
  already has a Hyper-V appendix.
- **Native VT-x** (hypervisor off) was tried on 2026-10-10. It failed:
  Windows Hello Enhanced Sign-in Security kept VBS running.

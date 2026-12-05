# Night of 2026-12-04/05: 600-minute 16-cable pool on the VM (VCAB-28, indicative)

Plan and pass rules: [driver night, December 4/5](../driver-night-2026-12-04.md),
written before the run.

## Setup

- Bundle `rc-0.2.9-p12-r10`, driver 0.2.9.0 (image SHA-256 F451276250D9…),
  the same image as the December 3 and 4 pools. One fresh restore of
  `04-signed-in`.
- Watcher `tools/vm/d3v.ps1` at `52c89cfa5` (the kick from #231, with its
  resume now checked and retried): `-Blocks pool -Extra "-PoolMinutes 600
  -PoolCables 16" -SilenceMinutes 30 -MaxResets 1 -KickMinutes 3
  -StallMinutes 120 -BootTries 2`, hard stop 10:05.
- Watcher and host-load sampler started detached. WSL on (owner decision
  2026-11-26). Before the run, `debugvm getregisters --cpu=3`, `pause` and
  `resume` were run by hand on the VM: the state went `paused` then
  `running`, and the guest answered a guest-control echo before and after.

Results: `C:\VMs\ar-share\results-20261204-2223-pool` (`host.log`,
`VBox.log`, `host-load.csv`, `round2-state-final.json`, unpacked archive in
`unz`). Archive `stage-a-round2-20261205-083346.zip`, SHA-256
`1a44cec2cc5496c898909aa2be3bcf013b60e461adb5d75c91bd1a918bf5865f`.

## Result: PASS, every step

| Step | Verdict | Detail |
| --- | --- | --- |
| install, status, quiet guest, driver identity | PASS | protocol 1.2, driver 0.2.9.0, image F451276250D9 |
| enable 16 cables | PASS | status cableCount 16 |
| driver pool tags for 600 min | PASS | MNWR, MNTR, SyAu, AUDR 567 KiB to 567 KiB, 0 MiB/h; live allocations 154 to 154; whole non-paged pool −0.015 MiB/h; 1,195 samples, largest gap 0.93 min; tone restarted 0 times |
| back to 2 cables, no bugcheck, remove | PASS | no bugcheck event, no dump |

Timeline: started 22:23 PST, guest launched 22:25, archive 08:33, runner
done 08:34 (VM powered off). Host, pool block: 1,707 samples, mean non-VM
CPU 5.4 % (one 83 % peak, 1 % of samples above 20 %), least available
4,386 MB.

## The kick

No silence occurred: every 15-minute heartbeat saw the screen change,
the watcher logged no silent minute, and VBox.log holds no "Giving up
catch-up attempt" entry. By the rule set before the run, this night is
**not a kick test**. The kick's commands are checked only by the manual
run above and by `d3v.tests.ps1`; a real NEM stall has not yet met them.

## What it adds

This is the longest complete pool so far: 600 minutes, against 309
(cut by a stall, no teardown) and 170 on December 4. The 0.2.9.0 image has
now held its tagged pool flat on 16 cables for 1,355 minutes in five runs.
None is VCAB-28's 24 continuous hours, which still needs a window of about
25 hours with the PC otherwise idle. VM results stay indicative.

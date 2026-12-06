# Driver night, December 4 / 5

The owner left the computer to the agent for 12 hours at about 22:15 PST
on 2026-12-04 ("resume your work on the virtual box and the audio
driver"). Hard stop 2026-12-05 10:05 PST. No PR, host driver install,
purchase or host security change is allowed. This record follows
[the December 3/4 night pools](evidence/2026-12-04-night-pool.md) under the
[driver plan](driver-sign-once.md).

## Objective and requirements

1. **First run of the stall kick (#231).** VirtualBox bug #1003 (NEM on
   Windows) freezes the whole VM when the last vCPU runs guest code with no
   exit. The watcher now reads that vCPU's registers and pauses and resumes
   the VM after 3 silent minutes (`-KickMinutes 3`), and rides through a
   stall that VirtualBox marks with a large timer catch-up (`-StallMinutes
   120`).
2. **The longest 16-cable tagged pool that fits (VCAB-28, indicative).**
   A 12-hour window cannot hold VCAB-28's 24 continuous hours; this run
   counts as indicative and qualifies the kick for that 24-hour run.

## Prerequisites and decisions

- Branch `driver/vm-20261204` from `origin/main` `aaf26e8c8` (#231 and
  #233 merged).
- Bundle `rc-0.2.9-p12-r10`, driver 0.2.9.0 (image SHA-256
  F451276250D9…), the same as the December 3 and 4 pools.
- **Fix before launch (`52c89cfa5`):** the kick resumed the VM without
  checking its state. A resume that did not take would have left the VM
  paused, and the loop ends the run on any state but `running`. The kick
  now retries the resume up to five times and checks `VMState`, and the
  loop resumes a VM it finds paused. `d3v.tests.ps1`: 23 of 23 pass; the
  three new checks fail on the merged watcher.
- **Kick checked by hand on AR-DriverTest (22:15 PST):** after a fresh
  restore, `debugvm getregisters --cpu=3 rip cs` (the last of 4 vCPUs)
  returned the registers, `pause` gave `paused`, `resume` gave `running`,
  and the guest answered a guest-control echo before and after. The VM was
  then powered off for the watcher's own restore.
- Host-load sampler restarted with `-Truncate -Minutes 720` (the old CSV is
  kept as `night-20261203-aside\host-load-before-20261204-night.csv`).
  Watcher and sampler started detached (`Win32_Process Create`). WSL on
  (owner decision 2026-11-26). The host stays idle: no builds or tests.

Run: `d3v.ps1 -Bundle rc-0.2.9-p12-r10 -Blocks pool -HardStop 10:05
-Extra "-PoolMinutes 600 -PoolCables 16" -SilenceMinutes 30 -MaxResets 1
-KickMinutes 3 -StallMinutes 120 -BootTries 2`. 600 minutes plus about
15 minutes of setup and teardown leaves an hour for one stall before the
hard stop, so the record can finish with its teardown.

## Pass rules (set before the run)

- **Pool:** as on December 1: the driver tags (MNWR, MNTR, SyAu, AUDR)
  end where they start, at most 0.25 MiB/h, the same live allocations;
  every setup and teardown step passes (back to 2 cables, no bugcheck or
  dump, removal).
- **Kick works:** every silence that gets a kick ends within about one
  kick interval of it, and VBox.log catch-up lags stay at minutes, not the
  32 minutes of December 4.
- **Kick fails:** any silence that reaches the 120-minute stall limit or
  forces a reset.
- **Not a kick test:** a night with no silence of 3 minutes or more shows
  nothing about the kick; it is still a pool result.

## Rollback

Revert `52c89cfa5`; the watcher then kicks as merged in #231. The VM
returns to `04-signed-in`; no snapshot is created or deleted.

## Progress

- 22:15 PST: orientation; kick checked by hand; fix `52c89cfa5`.
- 22:23 PST: sampler (PID 50132) and watcher (PID 62468) started.
- 22:32 PST: setup steps passed, 16 cables enabled, pool started.
- 08:34 PST: archive written, VM powered off by the watcher; sampler
  stopped by hand.

## Outcome

| Item | Result |
| --- | --- |
| Pool, 600 min, 16 cables | **PASS, every step**; driver tags 567 KiB flat, 154 live allocations, whole pool −0.015 MiB/h |
| Kick | not exercised: no silence and no timer catch-up all night |

Evidence: [600-minute pool](evidence/2026-12-05-night-pool.md).

## Next action

VCAB-28's 24 h pool, with the same watcher settings, in a window of about
25 hours with the PC otherwise idle (owner to choose the window). The
kick still has to meet a real stall; a 24-hour run is likely to give it
one.

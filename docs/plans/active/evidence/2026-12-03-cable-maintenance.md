# Cable routes around a driver change (decision 6), December 3

Requirements: VDEV-09, spec 17 §7.2, AUTO-18, owner decision 6
(2026-12-03). Plan: [plan history](../../archived/2026-12-04-active-plan-history.md#cable-routes-around-a-driver-change-decision-6-2026-12-03).
Before: [update attribution](2026-12-03-driver-update-attribution.md). VM:
AR-DriverTest, fresh `04-signed-in` restore, VirtualBox under NEM, WSL on.
VM timing is indicative only; nothing here is hardware evidence.

## 1. set-cables and configure with an open bridge handle

Bundle `rc-0.2.9-p12-r8` (driver 0.2.9.0, guest script `30df85c9b`),
08:32–08:39 PST, results `C:\VMs\ar-share\results-20261203-cfg\matrix`.

| Case | Helper exit | Restart | Notes |
| --- | --- | --- | --- |
| Bare bridge handle, `set-cables 4` | 0 | no | 8 Kernel-PnP events; OPEN on the old handle then refused with 1167, as designed |
| Bare bridge handle, `configure MaxLeaseMs=59000` | 0 | no | OPEN on the old handle refused with 1167 |
| Product route playing, `set-cables 2` | 0 | no | the route lost its connection (reconnecting, try 1 of 3) |
| Product route playing, `configure MaxLeaseMs=60000` | 0 | no | same |
| Route started and ended first, `set-cables 3` | 0 | no | control |
| No client, `configure MaxLeaseMs=58000` | 0 | no | control |

Reading: only an update (and repair, which is a forced update) needs a new
driver image, so only they ask for a restart under an open handle. A count
or period change restarts the device with the same image, so it needs no
restart, but it still cuts a playing route. The VM tool stops at the first
non-running state, so whether the route's own reconnect would have
recovered was not observed. The app therefore pauses the route around all
four commands and resumes it itself.

## 2. Pool with 16 cables, 75 minutes (VCAB-28, indicative)

The 08:32 runner went on to a pool block after the matrix, because
`-Skip verifier` left the pool in; this was not planned, but it is the pool
that did not run on December 2. 08:40–10:05 PST, driver 0.2.9.0, archive
`results-20261203-0840-pool\stage-a-round2-20261203-100441.zip`, SHA-256
`5e8e29d0ce2b0ff43c3e61ad4404328f956d160f64399a354f1295fb9763ccbd`.

**PASS, every step.** 16 cables enabled. The driver tags (MNWR, MNTR,
SyAu, AUDR) went from 567 KiB to 567 KiB (0 MiB/h); live allocations went
from 154 to 154; whole non-paged pool growth was 1.7 MiB/h. That took 149
samples, and the tone restarted 0 times. Then back to 2 cables, with no
bugcheck or dump, and the removal. Host: mean non-VM CPU 3.3 %, least
available 6,524 MB. The 24-hour VCAB-28 run is still open.

## 3. The app's maintenance window around each helper command

Bundle `rc-0.2.9-p12-r9`: r8 plus `m03_cable_session.exe` (crt-static, only
Windows system DLLs) and the guest script from `edd19d97c`. 10:22–10:36
PST, results `C:\VMs\ar-share\results-20261203-mw\matrix`. Each phase
starts the product route A→B through the real control plane, so the
backend holds both bridges open. Nothing renders to cable A during these
phases: the route's block counters stay 0 throughout, so they show the
bridge being released, kept closed and reopened, not audio crossing the
window. Audio on the updated driver is `after-up`'s own route check. 20 s in, the
tool calls `virtualCable.beginMaintenance` through the dispatcher, runs the
helper with `cmd /c`, then calls `virtualCable.endMaintenance`, and keeps
the route running until the end of the run (120 s, or 180 s for the
update).

| Phase | Helper command | Exit | Restart | Route after the window |
| --- | --- | --- | --- | --- |
| `mw-count` | `set-cables --count 4` | 0 | no | resumed, `running` to the end; block 480 |
| `mw-lowlat` | `configure --param DefaultPeriodFrames=128` (the app's low-latency switch) | 0 | no | resumed **at block 128** (480 before), `running` to the end |
| `mw-update` | `update --package driver-next` (0.2.9 → 0.2.10) | **0** | **no** | resumed, `running` 157 s after the update; block 128 (the period setting survived the update) |
| `after-up` | | | | status 0.2.10.0, route A→B PASS, removal exit 0, 0 packages left in the driver store |
| `mw-remove` | `remove` (`resume: false`) | 0 | no | stopped: "The AudioRouter cable driver was removed, so the route stopped." |

Each begin answered `pausedSessionId: "vm-cable-route"`. While paused,
diagnostics showed the route as reconnecting with the pause message. Each
end answered `wasActive: true` and named the resumed (or stopped) session.
No bugcheck or dump.

**Result: decision 6 works in the VM.** The same update that asked for a
restart under a playing route on December 2 (exit 5, both runs) completed
without one (exit 0); the route reopened its bridges on the new driver
and stayed `running`, and `after-up` then carried a tone A→B on it.

### Rerun with the stronger tool (r10, `9ff9a7734`)

Bundle `rc-0.2.9-p12-r10`, 11:05–11:18 PST, results
`C:\VMs\ar-share\results-20261203-mw3\matrix` (a first attempt,
`results-20261203-mw2`, froze in the guest right after the snapshot restore
and never started a phase; it was powered off and restarted). The tool now
runs the helper as a child process and services the backend every 1 ms
while it runs, reading `virtualCable.status` every 2 s with the status
cache cleared, so any answer would have come from the driver. It fails if
the route leaves its pause or a status is answered.

| Phase | Helper exit | Restart | Service passes during the command | Status reads (answered) | Left the pause | Route after |
| --- | --- | --- | --- | --- | --- | --- |
| `mw-count` | 0 | no | 444 | 1 (0) | 0 | `running`, block 480 |
| `mw-lowlat` | 0 | no | 417 | 1 (0) | 0 | `running`, block 480 → 128 |
| `mw-update` | 0 | no | 1998 | 3 (0) | 0 | `running` to 180 s, block 128 |
| `after-up` | | | | | | 0.2.10.0, tone A→B PASS, removal exit 0 |
| `reinstall` | 0 | | | | | |
| `mw-remove` | 0 | no | 799 | 1 (0) | 0 | `failed`: "The AudioRouter cable driver was removed, so the route stopped." (`stoppedSessionId`) |

No bugcheck or dump. The guards hold while the backend keeps running its
audio service and answering status requests: nothing reopened the bridge
or queried the driver while a helper command ran.

Not exercised: the desktop shell itself (its `around_cable_change` is
covered by unit tests, including a refused UAC prompt). The VM tool calls
the backend through `ControlPlane::dispatch`, not through the window's
named pipe. Also not exercised: a WASAPI client on a cable during the
update (decision 4 already covers it).

## 4. Pool with 16 cables, 201 minutes (VCAB-28, indicative)

After the r10 rerun, the same runner started a 201-minute pool. 11:19–14:51
PST, driver 0.2.9.0 (image F451276250D9), archive
`results-20261203-1119-pool\stage-a-round2-20261203-145028.zip`, SHA-256
`e952a17808dad067a4f2d497b7c85ab768ecd39bd3c261e14048dff743ad1a5f`.

**PASS, every step.** 16 cables enabled. The driver tags (MNWR, MNTR,
SyAu, AUDR) went from 567 KiB to 567 KiB (0 MiB/h); live allocations went
from 154 to 154. The whole non-paged pool rose about 31 MiB in the first 20
minutes and then stayed within 1 MiB (the tool reports 0.276 MiB/h). That
took 400 samples, and the tone restarted 0 times. Then back to 2 cables,
with no bugcheck or dump, and the removal.

Host side: the runner was a background command of the agent session, and
that session's 2-hour limit stopped it, the pool watcher and the host-load
sampler at 13:05. The guest pool was not affected. A detached finisher then
waited for the archive, copied it and powered the VM off. So from 13:05 to
14:51 there was no silence watchdog. None was needed: the guest's pool
samples, one every 30 s, never had a gap longer than 1 minute. The
host-load figures in the summary (mean non-VM CPU 3.4 %, least available
6,621 MB) cover 11:19–13:05 only. Start a runner that lasts over 2 hours
detached (`Invoke-CimMethod Win32_Process Create`), not as a session
background command.
The 24-hour VCAB-28 run is still open.

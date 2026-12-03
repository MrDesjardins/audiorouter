# Cable routes around a driver change (decision 6), December 3

Requirements: VDEV-09, spec 17 §7.2, AUTO-18, owner decision 6
(2026-12-03). Plan: [active plan](../current.md#cable-routes-around-a-driver-change-decision-6-2026-12-03).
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
plays the product route A→B through the real control plane. 20 s in, the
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
without one (exit 0), and the route played again on the new driver.

Not exercised: the desktop shell itself (its `around_cable_change` is
covered by unit tests, including a refused UAC prompt). The VM tool calls
the backend through `ControlPlane::dispatch`, not through the window's
named pipe. Also not exercised: a WASAPI client on a cable during the
update (decision 4 already covers it).

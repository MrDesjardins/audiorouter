# Driver update while audio plays, and 16-cable fuzzing, December 2 / 3

Requirements: VDEV-09 (update), VCAB-05 (endpoint IDs), SEC-08 and
VCAB-30 (fuzz), owner decision 4. Execution record:
[driver night 2026-12-02](../driver-night-2026-12-02.md). VM:
AR-DriverTest, fresh `04-signed-in` restore, VirtualBox under NEM, WSL on.
VM timing is indicative only.

Drivers: 0.2.9.0 (SYS `F4512762…`, unchanged) updated to 0.2.10.0 (SYS
`3A181FA8…`, same source, built and test-signed on 2026-12-02 from
`e67131559`). Bundle `rc-0.2.9-p12-r6`. Results:
`C:\VMs\ar-share\results-20261202-night\matrix`.

## Fuzzer smoke on 16 cables

`set-cables 16`, then `vm-checks fuzz-plain -FuzzSeconds 120 -FuzzCables 16
-FuzzWorkers 8` (no Verifier): no unexpected result, and every cable was
leased: a=274 b=298 c=282 d=277 e=268 f=309 g=337 h=273 i=304 j=259 k=269
l=266 m=225 n=319 o=312 p=303 (16 of 16). Before `6c4329c59` the fuzzer
leased only Cable A. `set-cables 2` afterwards returned exit 0.

## Update 0.2.9 → 0.2.10 with and without clients

| Client during `helper update` | Exit | Restart | Kernel-PnP | After the update (and restart, if asked) |
| --- | --- | --- | --- | --- |
| WASAPI client playing into Cable A Input | **5** | yes | event 225: **`audiodg.exe` stopped the removal of `ROOT\MEDIA\0000`** | 0.2.10 SYS loaded, status 0.2.10.0, route A→B PASS (0 glitches in 57 s) |
| Product route, bridge leases only | **5** | yes | **no veto event**; the device was configured and started with `oem6.inf` 0.2.10.0, and the four endpoints were recreated | 0.2.10 loaded, route PASS (20 glitches) |
| None | 0 | no | the same 14 events as the route case | 0.2.10 loaded, route PASS (29 glitches; the route process ran past its time limit and was stopped, its tone report was complete) |

Every update removed the superseded package (`oem5.inf removed`), and
every removal after it left no `audioroutervirtual` package in the driver
store, so each reinstall started from 0.2.9 again. Cable A Input got a new
endpoint ID at every update, as recorded on 2026-10-12 (Windows assigns new
IDs on a driver update).

The WASAPI case matches the removal on December 1: Windows' audio engine
holds the endpoint and vetoes the device stop. Decision 4 covers it.

**Finding: an update needs a restart under a product route, a removal does
not.** With the route holding only bridge leases, removal returned 0 on
December 1, but update returned 5 tonight. Windows logged no veto and the
device started again on the new package. The likely cause is the route's
open handle on the bridge control device: it keeps the old driver image
loaded, so Windows cannot load the new image and asks for a restart. A
removal does not need a new image, so it completes. AudioRouter itself is
the program that holds bridge handles in real use, so an update from the
Setup panel would ask for a restart whenever a cable route is playing. The
next runner tests the cause (`up-handle`: a bare handle, no lease;
`up-route-stopped`: the route ended before the update) and repeats
`up-route`.

The guest restart after `up-wasapi` did not come back within 12 minutes
(VirtualBox gave up timer catch-up at a 60 s lag twice, a known NEM
behaviour); the runner kept the screen, stack and log
(`*-221110.*`), reset the VM, and the driver came up as 0.2.10.

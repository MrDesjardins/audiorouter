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

**Finding: an open bridge handle makes an update ask for a restart
(confirmed).** With the route holding only bridge leases, removal returned
0 on December 1, but update returned 5. Windows logged no veto and the
device started again on the new package. Bundle r7
(`results-20261202-night2\matrix2`) separated the causes:

| Case (update 0.2.9 → 0.2.10) | Exit | Restart |
| --- | --- | --- |
| Product route running (repeat) | 5 | yes, no veto event |
| **Bare bridge control-device handle only, no lease** (`m03-bridge-fuzz --probe-stale-open`) | **5** | yes, no veto event |
| **Product route started, then ended before the update** | **0** | no |

In the handle case, OPEN on the old handle was then refused with 1167
(`ERROR_DEVICE_NOT_CONNECTED`) and OPEN on a new handle was accepted, as
designed. Every updated driver again loaded as 0.2.10, carried a route
A→B and was removed with nothing left in the driver store.

Reading: any open handle on `\\.\AudioRouterVirtualBridge` keeps the old
driver image loaded, so Windows starts the device again but asks for a
restart to load the new image. A removal needs no new image, which is why
it completed under the same route. No driver change can close a user's
handle. **App consequence:** AudioRouter's own cable routes hold these
handles, so an update from the Setup panel asks for a restart whenever a
cable route is playing. Ending the cable routes (releasing the bridge
handles) before the helper's `update` avoids it. That changes what users
see (their routes stop, and restart after), so it went to the owner, who
accepted it on 2026-12-03 (decision 6). Not tested: whether `set-cables` or `configure`
(which restart the device) also ask for a restart while a handle is open.

The guest restart after `up-wasapi` did not come back within 12 minutes
(VirtualBox gave up timer catch-up at a 60 s lag twice, a known NEM
behaviour); the runner kept the screen, stack and log
(`*-221110.*`), reset the VM, and the driver came up as 0.2.10.

## Driver Verifier on 16 cables, two 30-minute rounds (SEC-08, VCAB-30)

Bundle r6, `d3v.ps1 -Blocks verifier -Extra "-FuzzSeconds 1800 -FuzzCables
16"`, 8 workers, 22:23–01:29 PST. Archive
`results-20261202-2223-verifier\stage-a-round2-20261203-012823.zip`,
SHA-256 `380b69b30aeac5a5f50ca40b0d206d1622f1da5b859f850695e6a1412cdaf8cc`;
guest evidence `rc-0.2.9-p12-r6\evidence-20261203-012817.zip`, SHA-256
`3980620B26EAA442D1D87C06A1C31AC05E3B859005C110052F616C5F25250355`.

**PASS, every step:** enable 16 cables, Verifier on and active, both fuzz
rounds (no crash, unexpected 0, 16 of 16 cables leased), stall watches
(longest gaps 5.6 s and 6.5 s), the controlled restart under Verifier,
back to 2 cables, Verifier off, no bugcheck or dump, removal.

| Round | Calls | Accepted | Unexpected | Leases | Leases per cable |
| --- | --- | --- | --- | --- | --- |
| 1 | 419,745 | 34,095 | 0 | 976 | 36 to 66 |
| 2 | 31,091,348 | 2,446,860 | 0 | 56,576 | 2,900 to 3,262 |

This is the first Verifier gate in which every cable, not only Cable A,
was leased. Round 1 made far fewer calls because the guest gave no sign of
life from about 22:35 PST for more than 90 minutes while still executing
(instruction pointers kept changing between samples at 00:24); it recovered
with no silence reset, as on December 1. The VM resets at 00:46 and 01:28
were the watcher finishing planned restarts (Verifier between rounds and
Verifier off), 60 s after the guest shut down. The fuzz duration counts
guest seconds.
Host: 511 samples, mean non-VM CPU 0.8 %, least available 6,213 MB.

## Pool with 16 cables: not run

After the restore at 01:59 the guest never started a guest session.
VirtualBox gave up timer catch-up at a 2,458-second lag, a NEM stall
before any test step. The watcher kept the evidence (`*-0241.*` in
`results-20261203-0159-pool`) and reset the VM at its 30-minute silence
limit, its only allowed reset, then stopped. No pool result. December 1's
593-minute pass at 16 cables stands; VCAB-28's 24 h run stays open.

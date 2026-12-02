# Driver matrix and product-route layout, December 1 / 2

Requirements: VCAB-01, VCAB-05, VCAB-10, VCAB-21, VDEV-09, VDEV-12.
Execution record: [driver night 2026-12-01](../driver-night-2026-12-01.md).
VM: AR-DriverTest, fresh `04-signed-in` restore per run, VirtualBox under
NEM, WSL and Discord on. VM timing is indicative only.

Driver: 0.2.9.0, test-signed, SYS SHA-256
`F451276250D9F859146E83BBD22E7532F6941B1F28825D93B7C0E97D4A91C979` (built
from `7ad1078e9`; the driver source is unchanged on `main`). Every phase
checked that the loaded image matched the bundle SYS.

Results folder: `C:\VMs\ar-share\results-20261201-night` (`host.log`;
`matrix` = bundle r4, `matrix-r5c` = bundle r5).

## Defect: the product route wrote PCM into the reserved header (fixed)

Bundle `rc-0.2.9-p12-r4` (tools from `05713b231`). The new layout report in
`m03_cable_session` showed, in all three product routes (O→P at 16 cables,
A→B twice):

| Moment | Render side | Capture side |
| --- | --- | --- |
| After OPEN | 256 bytes, reserved nonzero 0 | 256 bytes, reserved nonzero 0 |
| Before CLOSE | 256 bytes, reserved nonzero 0 | 256 bytes, reserved nonzero **74, 76, 80** |

The tone check had about 10,200–11,300 glitches and as many silent runs per
55 s, two per 480-frame block (first glitches at 0.007, 0.009, 0.017,
0.019 s...). The tone tool's own leases stayed at 0 before CLOSE.

Cause: `crates/control/src/cable_routes.rs` created both sessions with the
negotiated layout (`create_for_driver`), then gave the route worker views
reopened with `NativeBridgeRegion::open`, which always assumes the 128-byte
header. On a 1.2 lease the worker read render audio 128 bytes early (part
from the zeroed reserved area) and wrote capture PCM into bytes 128..256.
This came with #217 (protocol 1.2). No released driver speaks 1.2, so no
user was affected: on the 1.1 driver both layouts are 128 bytes.

Fix `e58e7e79a`: `NativeBridgeSession::open_view` opens a worker view with
the session's own layout, and the route uses it for both directions.
Regressions: the windows-audio layout test checks the view, and
`cable_route_worker_views_come_from_their_sessions` refuses any reopen of a
bridge mapping by path in `cable_routes.rs` (it would fail on the old code,
which called `NativeBridgeRegion::open`).

Bundle `rc-0.2.9-p12-r5` (tools from `e58e7e79a`, same driver bytes):

| Route | Layout lines (256, reserved 0) | Glitches | Silent runs | Tone fraction |
| --- | --- | --- | --- | --- |
| O→P, 16 cables | 4 of 4 | 168 (first at 5.13 s) | 68 | 0.827 |
| A→B run 1 | 4 of 4 | **0** | **0** | 0.839 |
| A→B run 2 | 4 of 4 | 286 | 104 | 0.823 |

O→P final route state: 5,568 render and 5,580 capture blocks, 0 sequence
gaps, 0 dropped. The remaining glitches in two runs are consistent with NEM
stalls; one 57-second run was clean. This is the first product-route audio
on protocol 1.2.

## 16 cables on protocol 1.2

`vm-checks cables` passed 13 checks in both runs: 2 → 8 (16 endpoints) → 9
→ 16 (32 endpoints, all formats) → 17 refused → 2, with A-H endpoint IDs
unchanged from 8 to 16 and A/B unchanged from 2 to 16 to 2.

At 16 cables, the tone tool opened leases on `cable-i` and `cable-p`: 256-byte
header, reserved area 0 after OPEN and before CLOSE on both sides, with WASAPI
clients on Cable I Input and Cable P Output (21.7 MB recorded from P).

Finding: in one run, `set-cables 16` issued within a second of the cables
step's final `set-cables 2` returned exit 5 (restart required). Cable I
Input then stayed missing for 3 minutes. After a 30-second pause, the same
change returned exit 0 twice. Kernel-PnP events were not yet recorded for
the failing change. A count change soon after another can therefore need a
restart. The Setup panel should not offer back-to-back count changes
without settling; this is an app-side follow-up, not a driver change.

## Removal with and without clients (W1 item 3, owner decision 4)

| Client during `helper remove` | Exit | Restart | Kernel-PnP |
| --- | --- | --- | --- |
| None (r4) | 0 | no | 32 endpoint devnodes then `ROOT\MEDIA\0000` deleted |
| WASAPI client playing into Cable A Input (r5) | **5** | yes | event 225 twice: **`audiodg.exe` stopped the removal of `ROOT\MEDIA\0000`** |
| Product route, bridge leases only (r5) | 0 | no | 4 endpoint devnodes and `ROOT\MEDIA\0000` deleted |

With a product route alone, the driver dropped both leases. The route
reported "lost its connection to the cable driver; reconnecting (try 1 of 3).
The cable output is silent meanwhile", then stopped. No phase logged a
bugcheck or dump.

Reading: a restart is needed only while Windows' audio engine
(`audiodg.exe`) has an endpoint stream open, which no driver can avoid.
This meets decision 4's condition for accepting exit 5. The earlier D3
"exit 5 under a playing route" runs started the route with `--tone`
(`Start-CableRoute` in `run-stage-a.ps1`). That opens WASAPI streams on Cable
A Input and Cable B Output, which matches the `audiodg.exe` case.
Update was not retested (one driver version); removal and update both use
the PnP removal of the same device.

App defect found while reading this result (fixed): the desktop shell's
`run_elevated` treated any non-zero helper exit as a failure. A removal,
update or count change that asked for a restart (exit 5, `ok: true,
restartRequired: true`) therefore showed "Cable operation failed." although
the change was applied. The shell now accepts exit 5 only with the helper's
own `ok` and `restartRequired` flags (`helper_outcome`), and the Setup panel
shows "Change applied. Restart Windows to finish it." as a warning.
Regressions: `restart_required_is_a_success_and_other_failures_keep_their_message`
(src-tauri) and the panel test "reports a helper restart request as finished
after a restart, not as a failure", plus a `host.test.ts` case that the
shell bridge passes `restartRequired` through unchanged. The NSIS uninstall
hook had the same defect ("could not remove the virtual cables (result
5)"); it now says the cables were removed and asks for a restart.
`tools/release/test-installer-hooks.ps1` requires that branch (it fails on
the old hook), and the hook compiles with the cached `makensis` 3 in a
stub script. Exercised through unit tests only; the
elevated helper was not run from the built shell (that needs the driver on
the host, which is not allowed).

## Harness repairs during the night

- `fc06d3a2c`: the matrix is split into `cables`, `high` and `routes`
  phases, so a count change that asks for a restart gets one, with its
  Kernel-PnP events saved.
- `27efed178`: the guest polls up to 3 minutes for an endpoint.
- `5cc215846`: the host retries the ArAdmin task start. One start returned
  exit 1 and the r4 `rm-wasapi` phase never ran.
- PowerShell's `Start-Process` gave no exit code (`exit` is empty in the
  JSON) because the guest script did not keep the process handle, as
  `Start-CableRoute` does. The verdicts here use the tool output; the
  script now keeps the handle.
- One planned restart hung on NEM; the runner reset it after 12 minutes,
  as designed.

## Driver Verifier, two 30-minute rounds (SEC-08, VCAB-30)

Bundle r5 (fuzzer from `659029f7d`, protocol 1.2 aware), `d3v.ps1 -Blocks
verifier -Extra "-FuzzSeconds 1800"`, silence limit 150 min, fresh restore,
23:51–03:01 PST. Archive
`results-20261201-2351-verifier\stage-a-round2-20261202-030111.zip`,
SHA-256 `e5d7d3cc9bc6db86dc77dd8a9f5af735103bfc6ccbe936728247206589853639`.

Every step passed: install, status (protocol 1.2, driver 0.2.9.0),
identity, Verifier on and active, **IOCTL fuzz 1800 s under Verifier in
round 1 and round 2 (no crash, no unexpected result, leases exercised)**,
post-fuzz stall watches (longest in-guest gaps 8.3 s and 7.2 s), a
controlled restart under Verifier, Verifier off, no bugcheck event or dump,
removal, and the quieting restore. Host: 526 samples, mean non-VM CPU 0.5 %
(peak 24 %), least available 6,375 MB. This is the first complete
two-round Verifier gate on the 1.2 driver. The previous night's attempt was
reset inside a NEM stall at a 30-minute limit.

During round 1 the guest gave no screen, state or echo signal from 00:14
to 02:16 PST (about 120 minutes). At 02:12 the VM was executing: about 3
cores busy, all vCPUs at varying kernel and user addresses
(`stack-0212-verifier-silence.txt`). It recovered with no reset. VirtualBox
reported a total catch-up lag of 6,910 s, so the guest clock fell nearly two
hours behind. The fuzz duration counts guest seconds. This is NEM timing
behaviour under Verifier load, not a hang. It is why the 150-minute limit
matters.

## Tagged pool with 16 cables (VCAB-28, W2 memory)

Bundle r5, `d3v.ps1 -Blocks pool -Extra "-PoolMinutes 593 -PoolCables 16"`,
hard stop 13:50, silence limit 30 min, fresh restore, started 03:02 PST.
"enable 16 cables" passed. Rule (set before reading the result): driver
tags end where they start, slope at most 0.25 MiB/h, same live allocations.

Interim at 367.8 guest minutes (09:19 PST, 730 samples): every driver tag
held one value in every sample: MNWR 541,696 B in 81 allocations, MNTR 0,
SyAu 38,736 B in 72, AUDR 272 B in 1. Growth 0 MiB/h. Whole non-paged pool
(context only) moved between 122 and 163 MiB.

**Final: PASS** (13:05 PST, archive
`results-20261202-0302-pool\stage-a-round2-20261202-130450.zip`, SHA-256
`531d08cac7c1cb7f40cec51b5ee70e50622c177a561a43df0911159bc8cc5bea`). Every
step passed: install, status (1.2, 0.2.9.0), identity, enable 16 cables,
pool tags for 593 min, back to 2 cables, no bugcheck, removal, quieting
reverted. Driver tags 567 KiB to 567 KiB, growth 0 MiB/h, live allocations
154 to 154, whole non-paged pool 0.055 MiB/h, 1,175 samples, tone restarted
0 times. Host: 1,687 samples, mean non-VM CPU 4.1 % (peak 64 %), least
available 4,593 MB. The guest clock kept pace this time (593 guest minutes
in about 600 host minutes). Hourly CSV copies are in
`results-20261201-night\pool-csv`.

This is the longest tagged run at the highest cable count. It does not meet
VCAB-28's 24 h run or G3's 72 h run, which stay open.

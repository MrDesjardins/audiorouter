# Driver night, December 1 / 2

The owner authorized 16 hours of driver work at about 22:30 PST on
2026-12-01, with long VirtualBox runs allowed. The hard stop is
2026-12-02 14:00 PST. No PR, host driver install, purchase or host
security change is allowed. This record continues
[the 2026-12-01 night](../archived/2026-12-01-driver-night.md) under the
[driver plan](driver-sign-once.md).

## Objective and requirements

Close the open VM items left by the protocol 1.2 night, on the same
driver bytes (0.2.9.0, SYS `F4512762…`, built from `7ad1078e9`; the
driver source is unchanged on `main`):

- live product-route audio on protocol 1.2, with the layout it negotiated
  (VCAB-10, VCAB-21, VDEV-12);
- 16 cables on the 1.2 driver, with leases and a route on the highest
  letters (VCAB-01, VCAB-05);
- why a removal under a playing route asks for a restart (W1 item 3,
  owner decision 4, VDEV-09);
- two full 30-minute Verifier fuzz rounds (SEC-08, VCAB-30);
- tagged pool with 16 cables enabled (VCAB-28, W2 memory).

VM timing stays indicative. Nothing here is hardware or VCAB-24 evidence.

## Prerequisites and decisions

- Branch `driver/vm-20261201`, worktree `C:\code\ar-drv-1201`, from
  `origin/main` `d27a2cd72`.
- `05713b231` makes `m03_cable_session` print each side's bridge layout.
  The route's mapping file is `header + channels × blockFrames × 8` bytes,
  so its size shows the header (128 = minor 1, 256 = minor 2). On 256 it
  also counts non-zero bytes in the reserved area 128..256. Before this,
  a passing product route did not show which layout it chose, since a 1.2
  driver also accepts minor 1. No API or schema change.
- The same commit adds `-PoolCables` to the round-2 pool block, and the
  `driver-matrix-guest.ps1`/`driver-matrix-host.ps1` runners.
- Exit-5 attribution removes the driver three ways: no audio client, a
  WASAPI client playing into Cable A Input, and a product route holding
  both bridge leases with no endpoint client. After each removal the guest
  saves the Kernel-PnP events. Event 225 names the process that vetoed the
  device removal. Removal needs no second driver version, so the exact
  0.2.9 bytes stay in use.
- Verifier runs alone with a 150-minute silence limit. The previous night
  reset a 0.2.9 Verifier round after 30 minutes inside a NEM stall; the
  2026-11-27/28 night showed a 150-minute limit lets both rounds finish.
- Host: 12.6 GB free with no VM running, WSL and Discord on (owner
  decision 2026-11-26). Host-load verdicts may say REVIEW for memory; this
  is a recorded caveat.
- The `pre-20261130-harvest` snapshot is left untouched; harvesting it is
  deferred.

## Ordered tasks

1. Host: unit test, Clippy and fmt for the changed crates; round-2 host
   suite. Build the static tools and bundle `rc-0.2.9-p12-r4` = `r3` with
   the tools and scripts from `05713b231` (driver bytes identical).
2. VM, one fresh `04-signed-in` restore: install, matrix, `rm-none`,
   reinstall, `rm-wasapi`, reinstall, `rm-route`.
3. VM: `d3v.ps1 -Blocks verifier -Extra "-FuzzSeconds 1800"`, silence
   limit 150 min.
4. VM: `d3v.ps1 -Blocks pool -Extra "-PoolMinutes N -PoolCables 16"` for
   the time left.
5. Close out by the deadline: evidence, power off, next action.

## Validation and rollback

Pass rules: identity matches the bundle SYS; every route line shows
header 256 (minor 2) with reserved nonzero 0 on both sides; the tone
result has a tone fraction above zero; the cables step passes; Verifier
rounds end with no crash and no unexpected result. Stream counters are
not gated, because NEM gives non-zero underruns even on 0.2.5.

Pool rule, set at 03:25 PST before any result beyond the first 20 minutes
was read: with 16 cables enabled, the driver tags (MNWR, MNTR, SyAu, AUDR)
end where they start after the first sample, with a slope of at most
0.25 MiB/h (the G3 rule) and the same live allocation counts. The total
non-paged pool is context only. If the hard stop arrives before the guest
finishes its 593 guest minutes (the guest clock fell about two hours behind
under Verifier), the verdict uses `pool-tags.csv`, copied each hour into
the results folder, and says the round-2 archive is missing.

Rollback: revert `05713b231`. The VM returns to `04-signed-in`; the
harvest snapshot is untouched.

## Progress

- 22:28 PST: orientation; worktree created.
- 22:38 PST: `05713b231` committed; host checks passed: windows-audio
  bridge tests (32), Clippy for windows-audio and control (all targets
  and features, `-D warnings`), `cargo fmt --check`, round-2 host suite.
  Bundle r4 built (tools import only system DLLs); runner launched.
- 22:47 PST: **defect found**. The r4 matrix showed the product route
  writing capture PCM into the reserved header area of 1.2 leases, with two
  tone glitches per block. Fix `e58e7e79a` (worker views from the sessions,
  `NativeBridgeSession::open_view`), with two regressions. Bundle r5 =
  r4 + tools rebuilt from the fix, same driver bytes.
- 23:08–23:21 PST: two harness stops (ArAdmin start exit 1; Cable I
  endpoint missing after a `set-cables 16` that needed a restart), repaired
  in `5cc215846`, `27efed178`, `fc06d3a2c`.
- 23:25–23:51 PST: r5 matrix passed. The fix holds on the VM: 256-byte
  layout and reserved zero on both sides in every route. One A→B minute
  had 0 glitches. Removal attribution: only a WASAPI client
  (`audiodg.exe`, event 225) forces exit 5; with no client or with a
  route alone, removal needs no restart. Evidence:
  [matrix and route layout](evidence/2026-12-02-driver-matrix-and-route-layout.md).
- 23:51 PST: Verifier block started (`d3v.ps1`, bundle r5, PID 49760).
  The windows-audio (172) and control (543) suites passed on the host.
- 03:01 PST: **Verifier passed both 30-minute rounds** (archive recorded in
  the evidence). The guest was silent for about 120 minutes inside round 1
  and recovered with no reset.
- 03:02 PST: pool block started with 16 cables (`d3v.ps1`, PID 61720,
  593 minutes, hard stop 13:50, folder `results-20261202-0302-pool`).
  "enable 16 cables" passed.
- 03:20 PST: **app defect fixed** `c1348705f`: the shell reported the
  helper's exit 5 (applied, restart required) as "Cable operation failed."
  Host checks: src-tauri cable tests (4), Clippy for src-tauri (all targets
  and features, `-D warnings`), `cargo fmt --check`, UI format, lint (0
  warnings), typecheck, and `npm test` (140 files, 1,247 tests).
- 09:19 PST: interim pool result recorded (flat at 368 guest minutes).
- 13:05 PST: **pool passed**: 593 guest minutes at 16 cables, driver tags
  567 KiB to 567 KiB, 0 MiB/h, 154 live allocations throughout. The runner
  powered the VM off; the host-load sampler was stopped at 13:08 and the
  CSV copier ended with d3v. Uninstall hook fix `c4494c2d2`.

## Outcome

Every objective was met on driver 0.2.9.0 (bytes unchanged):

| Item | Result |
| --- | --- |
| Product route on protocol 1.2 | PASS after fix `e58e7e79a` (256-byte layout, reserved area zero) |
| 16 cables on 1.2 | PASS (cables step twice, leases and a route on I and P) |
| Exit-5 attribution | Only an open WASAPI stream (`audiodg.exe`, event 225) needs a restart |
| Verifier, 2 × 30 min | PASS |
| Pool, 16 cables, 593 min | PASS, 0 MiB/h |

App fixes found on the way: the route layout (`e58e7e79a`) and exit 5
shown as a failure in the Setup panel and the uninstaller (`c1348705f`,
`c4494c2d2`). All VM evidence is indicative (NEM); nothing here is hardware,
VCAB-24, or a 24 h pool.

## Next action

Owner: review branch `driver/vm-20261201`, approve or not a PR, and decide
on decision 4 (recommendation: accept exit 5). Then, on the VM, a live
update with a WASAPI client (needs a second driver build) and the 24 h
pool. Deferred: the settle time between count changes, and harvesting the
`pre-20261130-harvest` snapshot.

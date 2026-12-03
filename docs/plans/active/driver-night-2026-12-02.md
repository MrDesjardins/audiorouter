# Driver night, December 2 / 3

The owner left the computer to the agent for 12 hours at about 21:30 PST
on 2026-12-02 ("use the Virtual Box machine to continue the audio
driver"). The hard stop is 2026-12-03 09:15 PST. No PR, host driver
install, purchase or host security change is allowed. This record follows
[the December 1 night](driver-night-2026-12-01.md) under the
[driver plan](driver-sign-once.md).

## Objective and requirements

1. **Update while an app plays (decision 4, VDEV-09).** The owner accepted
   exit 5 on 2026-12-02. That acceptance rests on removals only; a live
   update with a client was still to be retested. Update 0.2.9.0 → 0.2.10.0
   three ways: a WASAPI client playing into Cable A Input, a product route
   holding both bridge leases, and no client. After each update the updated
   driver must load, report its version and carry a product route.
2. **Verifier fuzz on all 16 cables (SEC-08, VCAB-30).** The bridge fuzzer
   only ever leased Cable A. `6c4329c59` adds `--cables N`; the verifier
   block runs with 16 cables enabled and 8 workers.
3. Then a tagged pool with 16 cables (VCAB-28) for the time left.

VM timing stays indicative. Nothing here is hardware or VCAB-24 evidence.

## Prerequisites and decisions

- Branch `driver/vm-20261202`, worktree `C:\code\ar-drv-1202`, from
  `origin/main` `e67131559` (PR #224 merged).
- Driver 0.2.9.0 unchanged (SYS `F4512762…`). `driver-next` is 0.2.10.0,
  built and test-signed tonight from `e67131559` with the same source and
  the same test certificate. SYS SHA-256
  `3A181FA863B8CFFE5BF7AA3F5C6FB9C2362EB3A42BD68CF74D4AA47992882BBB`.
- Bundle `rc-0.2.9-p12-r6` = r5 + `driver-next` + the `--cables` fuzzer
  (imports only `KERNEL32.dll`) + `run-stage-a.ps1`, `vm-checks.ps1`,
  `driver-matrix-guest.ps1` from `d5d30763d`. Built by
  `night-tools\make-r6.ps1`; manifest checked.
- Phase order puts `up-wasapi` first. `remove` unstages the package
  (`SetupUninstallOEMInfW`), but if a 0.2.10 package stays in the driver
  store, a later 0.2.9 reinstall may bind it and the identity check stops
  the matrix. `after-up` records the store after each removal.
- A 2-minute `fuzz-smoke` (no Verifier) runs first, so a fuzzer that cannot
  lease cables B–P shows up within minutes, not at the end of a 3-hour
  block.
- Host: 12.8 GB free, no other VM running, WSL on (owner decision
  2026-11-26). The AudioRouter shell is not running.

## Ordered tasks

1. One fresh `04-signed-in` restore: `install`, `fuzz-smoke`, `up-wasapi`,
   `after-up`, `reinstall`, `up-route`, `after-up`, `reinstall`, `up-none`,
   `after-up` (`driver-matrix-host.ps1`, restarts only when a phase asks).
2. `d3v.ps1 -Blocks verifier -Extra "-FuzzSeconds 1800 -FuzzCables 16"`,
   silence limit 150 min.
3. `d3v.ps1 -Blocks pool -Extra "-PoolMinutes N -PoolCables 16"` for the
   time left, hard stop 09:05.
4. Close out: evidence, power off, next action.

## Pass rules (set before any run)

- **Update cases:** record the helper exit, the restart flag and any veto
  event (Kernel-PnP 225/226 naming the process). Expected from the removal
  results: exit 5 with `audiodg.exe` vetoing only with the WASAPI client.
  A different result is a finding, not a failure. Each case then passes
  only if `after-up` sees the 0.2.10 SYS loaded, `installedDriverVersion`
  0.2.10.0, and a route A→B with four 256-byte layout lines (reserved zero)
  and a tone fraction above zero.
- **Fuzz smoke:** 16 of 16 cables leased, no unexpected result.
- **Verifier:** both rounds end with no crash, no unexpected result, and 16
  of 16 cables leased; no bugcheck event or dump.
- **Pool:** as on December 1: driver tags end where they start, at most
  0.25 MiB/h, same live allocations.

## Rollback

Revert `6c4329c59`, `22afbe6fd` and `d5d30763d`; the fuzzer without
`--cables` behaves as before (Cable A only). The VM returns to
`04-signed-in`; the `pre-20261130-harvest` snapshot is untouched.

## Progress

- 21:38 PST: orientation; worktree created from `e67131559`.
- 21:40 PST: driver 0.2.10.0 built and test-signed (host only).
- 21:40–21:47 PST: fuzzer `--cables` and per-cable lease counts (MSVC `/W4
  /WX` clean); update phases and `fuzz-smoke` in the guest matrix; verifier
  block `-FuzzCables`. Host checks: PowerShell parse of every changed
  script, `round2-support.tests.ps1`, `round2-window.tests.ps1`, fuzzer
  argument bound (`--cables 17` refused). Bundle r6 built.
- 21:49 PST: runner started (the first launch at 21:47 lost its deadline
  to argument splitting and was stopped before any guest phase; its log is
  in `results-20261202-night-aborted-deadline-arg`).
- 21:55 PST: fuzz smoke passed, 16 of 16 cables leased.
- 21:56–22:23 PST: update matrix done. WASAPI client: exit 5,
  `audiodg.exe` veto. No client: exit 0. **Product route: exit 5 with no
  veto**, unlike the removal (finding, see
  [update attribution](evidence/2026-12-03-driver-update-attribution.md)).
  Every updated driver loaded as 0.2.10, carried a route and was removed
  cleanly.
- 22:23 PST: Verifier block started (16 cables, d3v PID 29200).
- 22:25 PST: plan change, recorded before the result: the first runner
  stops after Verifier (STOP file); `night-tools\chain-1202.ps1` then runs
  bundle r7 (`bebf1b703`): `up-route` again, `up-handle` (a bare bridge
  handle during the update), `up-route-stopped` (route ended first), each
  followed by `after-up`, then the pool for the time left. Pass rule for
  the attribution: if `up-handle` gives exit 5 and `up-route-stopped`
  gives exit 0, the open bridge handle is the cause and the app should
  end its cable routes before an update.
- 01:29 PST: **Verifier passed both rounds on 16 cables** (unexpected 0,
  16 of 16 cables leased in each round). The guest was silent for more
  than 90 minutes in round 1 while executing, and recovered by itself.
- 01:30–01:59 PST: attribution on r7: route again exit 5, **bare bridge
  handle exit 5, route ended first exit 0**. The pass rule set at 22:25 is
  met: the open bridge handle is the cause.
- 01:59–02:41 PST: pool not run: the guest stalled right after the restore
  (2,458 s timer lag); one reset, then the watcher stopped as designed.
- 07:54 PST: close-out; the VM was off, both host-load samplers were
  stopped (one from the first runner, one from the second).

## Outcome

| Item | Result |
| --- | --- |
| Fuzzer smoke on 16 cables | PASS, 16 of 16 leased |
| Update with a WASAPI client | exit 5, `audiodg.exe` veto (as removal); covered by decision 4 |
| Update with no client | exit 0 |
| Update under a product route | exit 5, **caused by the open bridge handle** (bare handle 5, route ended first 0) |
| Updated driver | loaded as 0.2.10, route A→B PASS, clean removal, 3 of 3 (and 3 of 3 on r7) |
| Verifier, 2 × 30 min, 16 cables | PASS, first gate leasing every cable |
| Pool, 16 cables | not run (NEM stall after restore) |

Evidence: [update attribution and 16-cable Verifier](evidence/2026-12-03-driver-update-attribution.md).
VM results are indicative; nothing here is hardware or VCAB-24 evidence.

## Next action

**Owner decision 6 (2026-12-03): accepted.** The app ends its cable
routes before a driver update and restarts them afterwards, so an update
while AudioRouter plays through the cables needs no Windows restart. First
check `set-cables` and `configure` the same way on the VM; then implement
it in the backend around the helper call. Then: the 24 h pool (VCAB-28).

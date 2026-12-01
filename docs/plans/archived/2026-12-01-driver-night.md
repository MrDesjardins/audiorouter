# Driver night, November 30 / December 1 (archived)

The owner authorized 16 unattended hours at 21:52 PST on 2026-11-30 and
left for sleep and work. The hard stop is 2026-12-01 13:45 PST, a few minutes
before the authorized end. No PR, host driver install, purchase, or host
security change is allowed.

## Objective and requirements

Qualify the protocol 1.2 change from PR #217 on the VM. That means testing
the 1.1/1.2 pairings, Driver Verifier, and tagged pool. Requirements:
VCAB-10, VCAB-21, VDEV-12 (bridge ABI 1.2); SEC-08 and VCAB-28 (Verifier
and pool), as partial evidence only. VM timing is indicative. No result
here counts as hardware or VCAB-24 continuity evidence.

## Prerequisites and decisions

- The candidate is driver 0.2.9.0, test-signed from clean commit `7ad1078e9`
  on branch `driver/night-20261130-p12`, worktree `C:\code\ar-night`. The
  version 0.2.8 was already used for an earlier `driver-next` build, so
  this night skips it.
- The 1.1 side is the frozen 0.2.5 bundle `rc-0.2.5-r12-windows`, with its
  own helper and tone app.
- `7ad1078e9` adds a tone-harness report. It records the header size
  negotiated from QUERY and the non-zero byte count in reserved header bytes
  128..256, sampled after OPEN and before CLOSE. Before this change, a passing
  tone run gave no layout evidence. The same commit also fixes
  `options_default_and_bounds`, which has failed on main since #217 made
  `cable-i` valid.
- The powered-off VM state from the interrupted 11-29 rehearsal was saved
  as snapshot `pre-20261130-harvest` before any restore. Its guest-local raw
  data is not harvested yet.
- The VM `AR-MSI-035-WebViewAbsent` was left running. It is not this
  session's VM, and nothing was driving it. It holds about 7 GB of RAM, so
  roughly 2 GB stays free with AR-DriverTest running. WSL stays on, per the
  owner decision of 2026-11-26. Both are recorded caveats for the
  host-load verdicts.

## Ordered tasks

1. Pairings (`night-tools\pair-guest.ps1` through `night-1130.ps1`). Each
   driver gets one fresh `04-signed-in` restore and is installed by its own
   helper. Two tone apps then run twice each, for 60 s, with WASAPI feeders.
   One feeder plays a tone into Cable A Input. The other captures Cable B
   Output to a file. Order: old driver with the old app, then with the new
   app; new driver with the new app, then with the old app. The repeat run
   checks that a fresh OPEN works after CLOSE.
2. If the new driver passes with the new app, run the round-2 runner on
   bundle `rc-0.2.9-p12-r2` through `d3v.ps1`, blocks `verifier,pool`:
   two 30-minute fuzz rounds under Verifier, then the tagged pool for the
   time left.
3. Close out by the deadline. Collect the logs, CSVs, and archives, then
   power off. Write evidence and the next action.

## Validation and rollback

On the host:
- the windows-audio layout unit test and the tone-example tests (24 passed);
- Clippy for the windows-audio crate (all targets and features);
- `cargo fmt --check`;
- the driver build plus 33 package checks;
- bundle manifest assertions.

On the guest, every stage keeps the raw logs on the share. The
orchestrator allows one silence reset for the whole night; restart-hang
resets do not count against it. A driver failure stops the stages that
depend on it. Rollback: revert `7ad1078e9`. The VM returns to
`04-signed-in`, and the harvest snapshot stays untouched.

## Progress

- 22:00 PST: orchestrator PID 16312 and host-load sampler PID 49788
  launched. Results go to `C:\VMs\ar-share\results-20261130-night`.
- 22:38 PST: the pairings are done. All four driver/app combinations
  passed compatibility. In every combination the loaded driver image
  matched the bundle, and all four 60 s runs per driver ended with
  "Tone tool finished (driver compatible, leases opened and closed)".
  The second run in each pair confirms a fresh OPEN after CLOSE.
  - Old 0.2.5 driver (SYS `D2C26DD9…`) with the new app: the app picked
    the 128-byte header (minor 1). Its reserved check is "None", which is
    correct, since that layout has no reserved area.
  - New 0.2.9 driver (SYS `F4512762…`) with the new app: 256-byte header
    (minor 2). Reserved bytes 128..256 had 0 non-zero bytes after OPEN and
    before CLOSE, on both capture and render.
  - New driver with the old 1.1 app: the run finished, and one of the two
    runs had all error counters at zero.
  - Audio was present in every run. The Cable A feed in the render-source
    WAV peaked at 0.10, and the Cable B capture at 0.25.

  The orchestrator's gate was wrong. It required vm-checks tone exit 0,
  which also requires all error counters to be zero. Under NEM, even the
  unchanged 0.2.5 driver with its own app logged about 650k underrun frames
  per 60 s, so the counters are VM timing and say nothing about
  compatibility. A second launcher, `night-tools\stage2-1130.ps1`, re-gated
  on identity, the finished check, and the layout. It then started `d3v.ps1`
  (PID 59560) on `rc-0.2.9-p12-r2` with `verifier,pool`, FuzzSeconds 1800,
  PoolMinutes 697, a 13:30 hard stop, and MaxResets 2. The old-driver
  boot needed one restart-hang reset (22:17), which does not count against
  the silence budget.
- 23:13 PST: the round-2 runner always runs its blocks in a fixed order,
  pool before verifier. A `verifier,pool` run would have spent the whole
  night on pool, so I stopped it after about 25 minutes of pool on 0.2.9
  (samples kept as `aborted-verifier-pool-*`). `stage3-1130.ps1` now runs
  the two blocks as separate watcher runs, verifier first.
- 23:45 PST: harness defect in Verifier round 1. `m03-bridge-fuzz.exe`
  still expected QUERY to report protocol 1.1. Every 1.2 QUERY counted as
  unexpected, and the stderr line ended the step after one second under
  PowerShell 5.1 (`QUERY returned 104 bytes, protocol 1.2`). The driver did
  nothing wrong: QUERY returned 104 bytes and protocol 1.2, as specified.
  Commit `659029f7d` fixes the fuzzer. It now reads the driver's minor first
  and fuzzes minor-2 leases on 256-byte sections in workers 2 and 3. It
  builds clean with `/W4 /WX`. The post-fuzz stall watch also recorded a
  97.7 s guest gap with no fuzz load, so that gap is a VM stall. I stopped
  the flawed run (state kept as `round2-state-aborted.json`) and restarted
  Verifier at 23:52 on bundle `rc-0.2.9-p12-r3`, which is `r2` plus the
  fixed fuzzer.
- 00:54 PST: Verifier on 0.2.9 is incomplete and VM-stalled. It is not a
  driver result.
  - Install, status (protocol 1.2, driver 0.2.9.0), identity, Verifier
    on, and Verifier active all passed.
  - The fixed fuzzer then ran under Verifier from about 00:12. At about
    00:20 the guest went silent. After 30 minutes the watcher reset it,
    using the night's single silence reset.
  - VBox catch-up lag reached 1,838 s, which matches a VM-wide NEM stall.
    The runner logged "1 bugcheck/unexpected-power event, 0 dumps" for that
    reset.
  - Round 2 was skipped. Verifier off, removal, and quieting restore
    passed.
  - Host-load verdicts are REVIEW, "host starvation": available memory was
    about 4.1 GB, under the runner's 6 GB rule, because the other VM is
    running.
  - Archive: `results-20261130-2352-verifier\stage-a-round2-20261201-005347.zip`.
- 01:08 PST: a 711-minute pool had started at 00:54. I stopped it for
  the `repro` block (Verifier on, 4 boots with 600 s fuzz each, then a
  2-minute watch). Short fuzz windows survived NEM better on 11-29. Pool
  then runs for the remaining time. `stage3-1130.ps1` is now parameterized
  (`-FirstBlocks repro`, `-Budget 1`).
- 02:16 PST: repro block PASS on 0.2.9 with Driver Verifier.
  - Four boots, each with a 600 s IOCTL fuzz under Verifier. Every run
    reported no crash, `unexpected=0`, and exercised leases.
  - Per run: 8.6M–9.9M calls, 1,209–1,295 successful OPENs, and
    610k–706k QUERYs.
  - The fuzzer counts a QUERY as unexpected unless it reports the minor
    read at start. With zero unexpected results across about 2.6M QUERYs,
    it ran in 1.2 mode, so workers 2 and 3 used minor-2 leases on 256-byte
    sections.
  - Stall watches: longest gap 5.9–7.5 s. No bugcheck event and no dump.
    Verifier off, removal, and quieting restore passed. No silence reset.
  - Host load is REVIEW, "host starvation", only because available memory
    was about 4.3 GB, under the 6 GB rule, with the other VM running.
    Non-VM CPU averaged 0.7 %.
  - Archive `results-20261201-0108-repro\stage-a-round2-20261201-021403.zip`,
    SHA-256 `b308711d…7ff1a`. This is the first Verifier fuzz of the 1.2
    OPEN/QUERY paths. It is VM evidence toward SEC-08, not the full
    30-minute two-round gate.
- 02:16 PST: pool block started (628 min, d3v PID 31468, hard stop 13:35).
- 12:54 PST: pool PASS on 0.2.9.
  - Driver tags (MNWR, MNTR, SyAu, AUDR) held at 524 KiB in 28 live
    allocations from start to end: growth 0 MiB/h over 1,247 samples.
  - Whole non-paged pool growth was 0.06 MiB/h. The feeder tone into
    Cable A never restarted.
  - No bugcheck, no dump, no silence reset. Removal and quieting restore
    passed. Two VM catch-up stalls (64 s and 76 s) recovered on their own.
  - Host load is REVIEW: median available memory 4.8 GB, under the 6 GB
    rule. A CPU peak of 96 % came from another session's release build at
    about 09:00; that session paused the unused VM before booting its own,
    so memory stayed neutral.
  - Archive `results-20261201-0216-pool\stage-a-round2-20261201-125429.zip`,
    SHA-256 `d83211b2…afc2a3`.
- 12:55 PST: all workloads stopped. AR-DriverTest is powered off, and my
  sampler (PID 49788) was stopped after a command-line check. The final CSV
  is `results-20261130-night\host-load-final.csv`.

## Outcome

| Stage | Result | Scope |
|---|---|---|
| Protocol pairings (1.1↔1.2) | PASS on compatibility | Every pair ran QUERY, OPEN, audio, and CLOSE, plus a fresh re-OPEN. Header 128 or 256 bytes as specified. The reserved area stayed zero at OPEN and CLOSE. Zero counters are not attainable under NEM, even on 0.2.5. |
| Verifier, 2 × 30 min | Incomplete (VM stall) | Not a driver result |
| Verifier repro, 4 × 600 s | PASS | First Verifier fuzz of the 1.2 OPEN/QUERY paths. Partial SEC-08 evidence, not the full gate |
| Tagged pool, 628 min | PASS | 10.5 h, 0 MiB/h. Partial VCAB-28 evidence; not the 24 h gate or the max-cable gate |

Harness defects found and fixed: the fuzzer's minor-1 assumption
(`659029f7d`) and the tone test's out-of-range cable (`7ad1078e9`). The
night runner's pairing gate and block order were corrected live
(`night-tools\stage2-1130.ps1`, `stage3-1130.ps1`). No kernel source
changed. The host never had the driver installed or trusted.

Not done:
- harvesting the `pre-20261130-harvest` snapshot's guest data;
- a 30-minute two-round Verifier pass without a NEM stall;
- live product-route audio on 1.2 (`m03_cable_session` in the bundle is
  still the 1.1 build);
- 16 cables.

Next action: open a PR for branch `driver/night-20261130-p12` once the
owner approves. Then try a full-length Verifier round in a window where
the host is idle, and harvest the snapshot before restoring it.

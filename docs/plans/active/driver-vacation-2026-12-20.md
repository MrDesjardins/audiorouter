# Four-day unattended driver campaign

## Objective and authority

**Crash work concluded, December 24 (supersedes the priority below).** The
verifier-02 investigation is closed. Its bugcheck and the churn-control
wedges point to VirtualBox NEM interrupt/exception delivery. No AudioRouter
code ran on any stuck vCPU, there is no evidenced driver defect, and no
driver bytes changed. SEC-08 stays failed pending a run on native VT-x or
bare metal; that, and a VirtualBox upstream report, are owner decisions.
Pool, matrix and Verifier phases are allowed again; the owner's extension
(window to 2026-12-26 09:50 PST) and its phase order in "Progress and next
action" now govern.

**Priority correction, December 22:** the owner's December 21 instruction
explicitly authorizes investigating AND fixing the verifier-02 crash without
waiting. It supersedes the frozen-driver testing-only restriction below.
Do not substitute another memory test or passive monitoring for this work.
Analyze the preserved dump, inspect the owning source, design a focused
reproduction/control with richer dumps if needed, fix the evidenced cause,
add a regression, build/test-sign only for the VM, and rerun the failure path.
The running pool may coexist only while it does not obstruct investigation;
preserve its partial evidence and interrupt it when VM reproduction is ready.
New driver bytes reset their qualification score. Do not assume nt on the
stack proves VirtualBox causation, or claim a fix before reproduction checks.
Next action: see the newest Progress entry (December 22 14:00 PST onward).

Owner request, December 20: use VirtualBox for at least four days, emphasize
long unattended driver tests, proceed phase by phase without human interaction,
and resume every few hours when tokens return. Authorized window begins
2026-12-20 11:00 PST; do not close the campaign before December 24 11:00 PST.
Finish and harvest a healthy phase still running at that point. This is Stage A
testing under [sign-once](driver-sign-once.md), not signing or release approval.

Requirements: VCAB-28 (24-hour memory), SEC-08 (Verifier/IOCTL), VDEV-04/07/09/12
(silence, ownership, lifecycle/recovery), VCAB-20/21/26 (quality/isolation),
VCAB-24/30 (indicative continuity/load), ENG-04 (reproducible evidence).

## Prerequisites and fixed decisions

- Only AR-DriverTest, UUID c889da39-b7d2-4800-b656-35319aeba2f5; restore existing
  `04-signed-in`. Preserve `pre-20261130-harvest` and all other VMs/snapshots.
- Initial state: powered off since December 5; no watcher/sampler active;
  17.3 GiB available RAM, 52.9 GiB disk free, 8 GiB/4 vCPU guest.
- Reuse bundle `C:\VMs\ar-share\rc-0.2.9-p12-r10`, driver 0.2.9.0, source
  7ad1078e904aedaabd6fea795ce88b06be9c45a1, SYS SHA-256
  F451276250D9F859146E83BBD22E7532F6941B1F28825D93B7C0E97D4A91C979.
  Verify manifest before launch. Do not modify this driver during the campaign.
- These are rehearsal results on 0.2.9, never hours for the future frozen 0.3.0.
  VM timing never closes hardware, absolute latency, DPC, real sleep, signing,
  or attended Discord/OBS gates. Four days cannot satisfy 300 hours or all G1-G8.
- Leave WSL/host security unchanged (November 26 owner decision). Use host-load
  measurements to qualify results; no builds or heavy host jobs during long runs.
- No host driver install, host reboot/security changes, purchases, PR, release,
  user microphone capture, or unrelated application work.

## Execution and continuation

Local T3 schedule `scheduled-task:abc78345-b12f-4926-98a3-46137f5ce10a` wakes
this thread every three hours, first December 20 14:01 PST. Each fresh session
reads this plan and actual durable state before acting. No duplicate runner.
Service availability/token refill is external: never claim a wake succeeded
without evidence. Native test processes keep working without LLM tokens.
Disable the schedule with `schedule_task(enabled=false)` at close-out.

`tools/vm/vacation-phase.ps1` starts a bounded watcher and sampler, holds the
host awake using a temporary execution request (no power-policy change), and
archives host load per phase under `C:\VMs\ar-share\vacation-20261220`.
Use a unique phase name every time. Watcher output remains in the standard
`results-yyyyMMdd-HHmm-<blocks>` directories. Guest step state and pool samples
are copied live to the bundle share. Inspect processes before any launch.

### Ordered phases and validation matrix

1. **P0 preparation:** inspect tree/VM/prerequisites; verify package manifest;
   regression-test absolute watcher deadlines (old clock-only deadline cannot
   hold 24 hours plus setup/teardown). Preserve unrelated untracked directories.
2. **P1 memory:** `vacation-phase.ps1 -Name pool-24h-01` (1440-minute pool,
   16 cables enabled, 27-hour deadline). Pass only with complete setup,
   expected loaded SYS, nonzero tags, slope <=0.25 MiB/hour, flat live
   allocations/steps, no bugcheck, successful count restoration and removal.
   Inspect whether all 16 cables actually stream: the existing pool runner
   enables 16 but feeds Cable A only. Report that limitation; this does not
   close G3 maximum-streaming-load or G4 continuity.
3. **P2 hardening:** after harvesting P1, run up to ten consecutive independent
   `verifier` phases, `-FuzzSeconds 3600 -FuzzCables 16`, about 3 hours each,
   5-hour deadline each. Each includes two one-hour fuzz rounds, controlled
   restart and stall watches. Require active Verifier, real leases on 16/16
   cables, zero unexpected results, no bugcheck/dump, clean teardown. Stop on
   a defect, preserve evidence and investigate; record achieved sessions/hours
   rather than promising 20 hours if VM stalls consume the window.
   Launch example: `vacation-phase.ps1 -Name verifier-01 -Blocks verifier
   -Extra "-FuzzSeconds 3600 -FuzzCables 16" -Minutes 300`.
4. **P3 lifecycle and quality:** prioritize open decision-6 desktop Setup update
   with a playing route if the actual shell/bundle is available; use existing
   `driver-matrix-host.ps1`/guest phases for count/configuration/update/repair,
   and Stage A quality/users/eight/audio sessions where unattended. Read their
   exact parameters first. Record per-operation counts, version/hash, endpoint
   identities and outcomes; do not count repetition as G1's full quota.
   The matrix host defaults refer to an old checkout/date: explicitly pass
   current `-Repo`, `-Tools`, `-Deadline`, a unique `-Results`, bundle r10,
   selected `-Phases`, and `-Skip verifier,pool` when doing matrix only.
5. **P4 remaining time:** run a second independent 24-hour pool if >=27 hours
   remain; otherwise bounded continuity rehearsal using the existing soak or
   continuity harness, beginning with a short qualification of that harness.
   Preserve counter deltas, guest stalls, host starvation and invalid hours.
   Do not feed days into a harness whose short run cannot produce valid data.
   Continue useful bounded tests until the minimum window has elapsed; phase
   ordering after P2 may change to fit remaining time, with rationale recorded.
6. **P5 close-out:** harvest raw evidence and hashes; map each requirement to
   measured result and limitation; power off AR-DriverTest, stop owned sampler,
   release sleep request, disable schedule. Keep active plan resumable and
   report exact remaining Stage A/sign-once gates. No PR without human approval.

## Failure policy, evidence and rollback

Never restore over unharvested evidence. Capture guest state, dumps, event logs,
VBox.log and host load before any reset/restore. The existing watcher preserves
freeze diagnostics and allows one silence reset, up to two boot attempts, and
pause/resume kicks after three silent minutes. A reset interrupts a continuous
run: never combine fragments into 24 hours. Two recovery attempts per gate at
most before re-planning. A driver failure stops that gate; independent diagnostic
or control tests may proceed after evidence is safe.

Host starvation/guest-wide stalls invalidate affected timing hours, not pass
them. Unattributed loss fails pending investigation; >20% invalid is inconclusive.
Use measured machine hours, not sum of stream hours, for statistical claims.
Maintain raw evidence locally; write concise redacted summaries under
`docs/plans/active/evidence/`. Keep disk above 15 GiB and bound WAV storage.

Rollback: stop only owned phase/sampler, harvest, power off AR-DriverTest;
restore `04-signed-in` only after harvesting if needed. Revert only the deadline,
its tests and campaign launcher to undo harness changes. No worktree deletion.

## Progress and next action

- December 24 09:50 PST, **owner extension:** "You still have 48 hours without me needing the computer. Do the most of it." The window now runs to **2026-12-26 09:50 PST**. That replaces the December 24 11:00 close-out: do not disable the schedule or power off for close-out at the 11:01 wake. Same scope and limits as before: only AR-DriverTest, no host driver or security changes, no PR, and driver 0.2.9 results are rehearsal. The owner also asked to commit the plan and analysis. They are on branch `docs/driver-vacation-campaign` from `origin/main` (the old branch's PR #253 was already merged). verifier-07 (1 vCPU) is healthy in fuzz round 2 and is left running. The extension phase order is recorded in the next entry.

- December 26 06:40 PST: **CAMPAIGN CLOSED. E4 verifier-13 (1 vCPU) PASS. AR-DriverTest off, no runner or sampler alive, schedule `abc78345…` disabled (December 25 22:43).**
  - verifier-13: runner done 06:34:54, launcher 33140 exited; no kick or silent line, only the planned resets (05:20, 06:33). 19 PASS and 2 INFO as verifier-10; stall watches 5.2 s and 5.6 s; no bugcheck event or dump. Host: 444 samples, mean non-VM CPU 2.7 % (peak 16 %), least available 8,783 MB. Harvest `vacation-20261220\verifier-13\harvest`, `harvest-sha256.txt` 14 files, all OK. `host.log` 636F6020…0184, `VBox.log` 36F1B480…969E, `round2-state-final.json` 67140380…CFE3, zip 4148CDB5…0B5D.
  - **Campaign summary (2026-12-20 11:00 to 2026-12-26 06:40 PST, driver 0.2.9.0 rehearsal bundle r10, SYS F451276250D9…, no driver bytes changed):**

    | Requirement | Phases | Result | Limitation |
    | --- | --- | --- | --- |
    | VCAB-28 24 h memory | pool-24h-01, pool-24h-03 (4 vCPUs, 24 h each); pool-24h-02 stopped at 878 min to free the VM for the crash work | **PASS twice**: tags 567 KiB flat, 154 live allocations flat, 2,867 samples each, pool slope 0.042 MiB/h | 16 cables enabled, but only Cable A streams; this does not close G3 or G4 |
    | SEC-08 Verifier and IOCTL fuzz | 4 vCPUs: verifier-01, -03, -04 PASS; verifier-02 **bugcheck 0xA**; verifier-05 cut short by a Windows Update restart. 1 vCPU: verifier-06 to -13, **8 of 8 PASS, 16 fuzz-hours** | **Stays FAILED** pending native VT-x or bare metal. The bugcheck is attributed to NEM event delivery, with no AudioRouter code involved ([analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md)) | 1 vCPU cannot form the cross-CPU fault, so it is reduced coverage |
    | Crash control experiment | churn-control-01 to -09 | Loaded arms: 3 wedges in about 4.7 h. Driver-free arms: 0 in 8.0 h (p≈0.05). Every wedge has a vCPU frozen at `KiPageFault+0` with IF=0 | Package-dependent rate with no driver-code mechanism; no driver fix justified |
    | VDEV-04/07/09/12 lifecycle | matrix-01 + 01r and matrix-02, each a full cover of the 37 phases | **PASS**; every exit code and restart need matches Dec 1–3 | 5 of 10 planned restarts in all matrix runs hung under NEM: a lost reboot NMI, 4 of 5 after an `audiodg`-vetoed phase |
    | VCAB-20/21/26 quality, VCAB-24/30 continuity and load | not run | — | Time went to the crash work and its controls |

  - **Owner decisions still open:**
    - a VirtualBox upstream report on the NEM delivery faults (lost NMI at reboot, #PF at `KiPageFault+0` with IF=0);
    - SEC-08 on native VT-x or bare metal;
    - whether the quality and continuity phases need another unattended window.
  - **Owner, 2026-12-26 ("I approve everything. We can move to the next steps"), with the choices confirmed:**
    - PR #259 opened;
    - [VirtualBox report draft](evidence/2026-12-26-virtualbox-nem-report-draft.md) written, not posted (the owner posts it);
    - [SEC-08 off-NEM plan](../future/sec-08-qualification-off-nem.md) written;
    - [quality and continuity window](../future/vm-quality-continuity-window.md) planned.
  - **Next action:** none unattended. A new campaign needs owner authorization. The branch `docs/driver-vacation-campaign` carries the docs and tools in PR #259, opened with the owner's approval.

- December 26 04:00 PST: **E4 verifier-12 (1 vCPU) PASS; verifier-13 launched (the last that fits the window).**
  - Runner done 03:56:44, VM off, launcher 9648 exited. `host.log`: no kick or silent line; only the planned resets (controlled restart 02:42, end of run). `finished: stage-a-round2-20261226-035618.zip`.
  - 19 PASS and 2 INFO, with the same content as verifier-10: both 3600 s rounds under active Verifier on 16 cables, no crash, no unexpected result, every cable leased; stall watches 5.0 s and 5.2 s; no bugcheck event or dump; removed. Host: 444 samples, mean non-VM CPU 3.2 % (peak 18 %), least available 8,563 MB.
  - Harvested to `vacation-20261220\verifier-12\harvest`, `harvest-sha256.txt` 14 files, all OK and identical to the watcher folder. `host.log` 2243B779…AD60, `VBox.log` 289C51E1…852F, `round2-state-final.json` D68922CA…1852, zip DB2BEA6E…D691.
  - **Tally (1 vCPU, reduced coverage):** seven clean 1-vCPU Verifier phases (-06 to -12), 14 fuzz-hours under Verifier.
  - Before launch: manifest 79/79, VM off, disk 57 GiB free. **verifier-13** launched 03:58:00 (launcher PID 33140) with the same command. Deadline 08:58:00, before the 09:50 window end. Watcher `C:\VMs\ar-share\results-20261226-0358-verifier`, 1 vCPU, VM running. Expected end about 06:36, then close-out.

- December 26 01:21 PST: **E4 verifier-11 (1 vCPU) PASS; verifier-12 launched.**
  - Runner done 01:17:53, VM off, launcher 34428 exited. `host.log`: no kick or silent line; only the two planned resets (00:03, 01:16). `finished: stage-a-round2-20261226-011746.zip`.
  - 19 PASS and 2 INFO, with the same content as verifier-10: both 3600 s rounds under active Verifier on 16 cables, no crash, no unexpected result, every cable leased; stall watches 5.2 s and 6.6 s; no bugcheck event or dump; removed. Host: 443 samples, mean non-VM CPU 3.0 % (peak 18 %), least available 8,839 MB.
  - Harvested to `vacation-20261220\verifier-11\harvest`, `harvest-sha256.txt` 14 files, all OK and identical to the watcher folder. `host.log` C37322EE…CC82, `VBox.log` 78AC4D78…C447, `round2-state-final.json` F2CC390B…C92E, zip 961466B2…6C.
  - **Tally (1 vCPU, reduced coverage):** six clean 1-vCPU Verifier phases (-06 to -11), 12 fuzz-hours under Verifier.
  - Before launch: manifest 79/79, VM off, disk 58 GiB free. **verifier-12** launched 01:19:44 (launcher PID 9648) with the same command. Deadline 06:19:44. Watcher `C:\VMs\ar-share\results-20261226-0119-verifier`, 1 vCPU, VM running. Expected end about 03:58. Then verifier-13, launched only before 04:50.

- December 25 22:43 PST (owner, 21:50: "You still have 10 hours before I take the computer again. Make sure to complete your tests and give me a summary of the last 5 days of work"): **E4 verifier-10 (1 vCPU) PASS; verifier-11 launched. The interactive session now drives the campaign to close-out; the three-hour schedule is disabled to avoid a second runner.**
  - Runner done 22:40:06, VM off, launcher 23612 exited. `host.log`: no kick or silent line; the two resets are the planned ones (controlled restart 21:25, end-of-run restart 22:38, each reset after 60 s). `finished: stage-a-round2-20261225-224002.zip`.
  - 19 PASS and 2 INFO: both 3600 s fuzz rounds under active Verifier on 16 cables, with no crash, no unexpected result and every cable leased; stall watches 5.1 s and 5.5 s; no bugcheck event or dump (`bugcheck-events.txt` empty); removed. Host: 444 samples, mean non-VM CPU 3.0 % (peak 21 %), least available 8,873 MB.
  - Harvested to `vacation-20261220\verifier-10\harvest`, `harvest-sha256.txt` 14 files, all OK and identical to the watcher folder. `host.log` 20CEF7B6…8BEF, `VBox.log` 549508A9…2A36, `round2-state-final.json` C30F809D…058B, `stage-a-round2-20261225-224002.zip` 19C6A8DD…DBF5.
  - **Tally (1 vCPU, reduced coverage):** five clean 1-vCPU Verifier phases (-06 to -10), 10 fuzz-hours under Verifier.
  - Before launch: manifest 79/79, VM off, no runner alive, disk 58 GiB free. **verifier-11** launched 22:41:08 through `Win32_Process Create` (launcher PID 34428) with verifier-08's exact command. Deadline 2026-12-26 03:41:08. Watcher folder `C:\VMs\ar-share\results-20261225-2241-verifier`, 1 vCPU, VM running. Expected end about 01:20. verifier-12 follows (end about 04:00), then verifier-13 if launched before 04:50 (end about 06:40). Close-out follows, before 09:50.

- December 25 20:01 PST scheduled wake: **E4 verifier-09 (1 vCPU) PASS; verifier-10 launched.**
  - Runner done 19:40:00, VM off, launcher 28228 and sampler 15112 exited. `host.log`: heartbeats every 15 min, all `shot=ok`, no kick or silent line; the two resets are the planned ones (controlled restart 18:24, VM reset after 60 s; end-of-run restart 19:37, reset after 60 s). `finished: stage-a-round2-20261225-193854.zip`.
  - All 21 steps PASS: 0.2.9.0, image F451276250D9, 16 cables; both 3600 s fuzz rounds under active Verifier with no crash, no unexpected result and every cable leased; stall watches 7.7 s and 5.7 s; back to 2 cables; Verifier reset; no bugcheck event or dump (`bugcheck-events.txt` empty); removed; quieting reverted. Host: 431 samples (launcher sampler 444), mean non-VM CPU 3.0 % (peak 18 %, 0 % above 20 %), least available 9,006 MB.
  - Harvested to `vacation-20261220\verifier-09\harvest`, `harvest-sha256.txt` 14 files, all OK and identical to the watcher folder. `host.log` E27B7EF1…5ECA, `VBox.log` 6C753557…442E, `round2-state-final.json` AEBFBD94…5ECD, `stage-a-round2-20261225-193854.zip` 754C96F7…DCD9.
  - **Tally (1 vCPU, reduced coverage):** four clean 1-vCPU Verifier phases (-06 to -09), 8 fuzz-hours under Verifier.
  - Before launch: manifest 79/79 (CRLF and backslashes normalized for `sha256sum -c`), VM off, no runner or sampler alive, disk 58 GiB free. **verifier-10** launched 20:03:14 through `Win32_Process Create` (launcher PID 23612) with verifier-08's exact command. Deadline 2026-12-26 01:03:15. Watcher folder `C:\VMs\ar-share\results-20261225-2003-verifier`; snapshot restored, 1 vCPU, link off before and after start, VM started 20:03:33. Pass: verifier-06's criteria.
  - **Next wakes:** do not interrupt; expected end about 22:41. Then harvest and launch verifier-11 (and later ones) only while launch + 300 min falls before 2026-12-26 09:50 (last allowed launch 04:50). Free disk fell from 63 to 58 GiB during verifier-09; stop launching below 20 GiB free.

- December 25 17:01 PST scheduled wake: **E4 verifier-08 (1 vCPU) PASS; verifier-09 launched.**
  - Runner done 16:40:20, VM off, launcher 37704 and sampler 57336 exited. `host.log`: heartbeats every 15 min, all `shot=ok`, no kick or silent line; the two resets are the planned ones (controlled restart 15:24, VM reset after 60 s; end-of-run restart 16:37, reset after 60 s). `finished: stage-a-round2-20261225-163922.zip`.
  - All 21 steps PASS: 0.2.9.0, image F451276250D9, 16 cables; both 3600 s fuzz rounds under active Verifier with no crash, no unexpected result and every cable leased; stall watches 5.1 s and 5.8 s; back to 2 cables; Verifier reset; no bugcheck event or dump (`bugcheck-events.txt` empty); removed; quieting reverted. Host: 431 samples, mean non-VM CPU 3.0 % (peak 31 %, 0 % above 20 %), least available 9,097 MB.
  - Harvested to `vacation-20261220\verifier-08\harvest`, `harvest-sha256.txt` 14 files, all OK and identical to the watcher folder. `host.log` 925236F4…B334, `VBox.log` B0D04139…AF3D, `round2-state-final.json` 32A76E9D…5FE6, `stage-a-round2-20261225-163922.zip` DD4C51BE…560D.
  - **Tally (1 vCPU, reduced coverage):** three clean 1-vCPU Verifier phases (-06, -07, -08), 6 fuzz-hours under Verifier.
  - Before launch: manifest 79/79, VM off, no runner or sampler alive, disk 63 GiB free. **verifier-09** launched 17:02:25 through `Win32_Process Create` (launcher PID 28228) with verifier-08's exact command. Deadline 22:02:27. Watcher folder `C:\VMs\ar-share\results-20261225-1702-verifier`; snapshot restored, 1 vCPU, link off before and after start, VM started 17:02:45. Pass: verifier-06's criteria.
  - **Next wakes:** do not interrupt; expected end about 19:40. Then harvest and launch verifier-10, and so on, only while launch + 300 min falls before 2026-12-26 09:50 (last allowed launch 04:50).

- December 25 14:01 PST scheduled wake: **E3 pool-24h-03 PASS (P1 criteria); E4 verifier-08 (1 vCPU) launched.**
  - Runner done 13:35:12, VM off, cmd 27488, phase 16572 and sampler 32144 exited. `host.log`: heartbeats every 15 min through 13:29, all `shot=ok`, no kick, reset, silent or bugcheck line; `finished: stage-a-round2-20261225-133427.zip`.
  - Final state, all steps PASS: 0.2.9.0, image SHA-256 F451276250D9 (expected), 16 cables; driver tags (MNWR, MNTR, SyAu, AUDR) 567 KiB to 567 KiB, growth 0 MiB/h; live allocations 154 to 154; whole non-paged pool slope 0.042 MiB/h; 2,867 samples over 1,439.52 guest minutes; tone restarted 0 times; back to 2 cables; no bugcheck event or dump; removed; quieting reverted. Host: 4,067 samples, mean non-VM CPU 4.0 % (peak 38 %, 0 % above 20 %), least available 8,709 MB.
  - Same figures as pool-24h-01 (567 KiB, 154 allocations, 2,867 samples). **VCAB-28 rehearsal PASS, second complete 24 h replicate.** Limitation unchanged: 16 cables enabled but only Cable A streams, so this does not close maximum streaming load (G3) or continuity (G4).
  - Harvested to `vacation-20261220\pool-24h-03\harvest` (watcher folder, `evidence-20261225-133422.zip` expanded, `pool-tags.csv`, share `round2-state.json`), `harvest-sha256.txt` 34 files. `host.log` AC0AD40F…324C, `pool-tags.csv` 41377AC9…00B0, `VBox.log` 019C92BD…53A1, `stage-a-round2-20261225-133427.zip` 636C159E…1939.
  - Before launch: manifest 79/79, VM off, no runner or sampler alive, disk 63 GiB free. **verifier-08** launched 14:02:51 through `Win32_Process Create` (launcher PID 37704): `vacation-phase.ps1 -Name verifier-08 -Blocks verifier -Extra "-FuzzSeconds 3600 -FuzzCables 16" -Minutes 300 -KernelDump -Cpus 1`. Deadline 19:02:52. Watcher folder `C:\VMs\ar-share\results-20261225-1402-verifier`; snapshot restored, 1 vCPU, link off, VM started 14:03:11. Pass: verifier-06's criteria; tally "1 vCPU, reduced coverage".
  - **Next wakes:** do not interrupt; read `host.log` and the live state. Expected end about 16:45. Then harvest with hashes and launch verifier-09 while its 300-minute deadline falls before 2026-12-26 09:50.

- December 25 11:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 10:59, all `shot=ok`, no kick, reset, silent or bugcheck line. Disk 62.3 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 25 08:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 07:59, all `shot=ok`, no kick, reset, silent or bugcheck line. Disk 62.5 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 25 05:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 04:59, all `shot=ok`, no kick, reset, silent or bugcheck line. Disk 63.0 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 25 02:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 01:58, all `shot=ok`, no kick, reset, silent or bugcheck line. Live state: current step "driver pool tags for 1440 min", `crashed: false`. Disk 62.8 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 24 23:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 22:58, all `shot=ok`, no kick, reset, silent or bugcheck line. Live state: current step "driver pool tags for 1440 min", `crashed: false`. Disk 64 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 24 20:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 19:58, all `shot=ok`, no kick, reset, silent or bugcheck line. Disk 63.9 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 24 17:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats every 15 min through 16:58, all `shot=ok`, no kick, reset or bugcheck line. Disk 64.1 GiB free. Nothing launched. Harvest about 2026-12-25 14:00.

- December 24 14:01 PST scheduled wake: **pool-24h-03 healthy, left running.** cmd 27488, phase 16572 and sampler 32144 alive; only AR-DriverTest running. `host.log` heartbeats 13:42 and 13:58 `shot=ok`, no kick, reset or bugcheck line. Live state: 6/6 setup steps PASS (0.2.9.0, image F451276250D9, 16 cables), current step "driver pool tags for 1440 min", `crashed: false`. Disk 64.4 GiB free. Nothing launched. Next wakes: read `host.log` only; harvest about 2026-12-25 14:00.

- December 24 13:27 PST: **matrix-02 (replicate) PASS, all 37 phases from one restore; E3 pool-24h-03 launched.**
  - Runner done 13:24:34, VM off. Every phase reached `ok` or `ok restart`, with no restart hang this time: the `up-wasapi` restart came back by itself. This is the single-restore full run E2 asked for.
  - **Results identical to matrix-01/01r and Dec 1–3:**
    - restart asked for (exit 5): `rm-wasapi` (veto 225 twice), `up-wasapi` (veto 225), `up-route` (no veto), `up-handle` (no veto; OPEN on the old handle refused 1167);
    - no restart (exit 0): `rm-route`, `rm-none`, `up-none`, `up-route-stopped`, all six `cfg-*` (handle cases refused 1167; route cases ended 25 s after, as before), and `mw-count`, `mw-lowlat` (block 480 → 128), `mw-update` (block 128), `mw-remove`.
    - All 6 `after-up` checks: 0.2.10.0, A→B PASS, removal exit 0. All 37 phase checks: 0 bugcheck or unexpected-power events, 0 dumps.
  - Hashes: `matrix-02\harvest-sha256.txt`, 219 files, all OK. `host.log` 76EBAD3D…26D7, `matrix\guest.log` F108B03F…6F87, `matrix\VBox.log` B41BAC6F…5953. Host: 150 samples, mean non-VM CPU 2.1 %, least available 8,851 MB. Sampler 45508 was stopped after its CSV was copied.
  - **Lifecycle tally on r10 today:** 2 complete covers of the 37-phase matrix (matrix-01 + 01r, and matrix-02), 0 changed outcomes. `up-wasapi` restarts: 3 runs, 2 NEM hangs (1 recovered by reset), 1 clean.
  - **E3 pool-24h-03 launched** 13:25:42 through `Win32_Process Create` (cmd PID 27488, phase PID 16572, sampler 32144) with the defaults: `vacation-phase.ps1 -Name pool-24h-03`, pool 1,440 min, 16 cables, 4 vCPUs. Deadline 2026-12-25 16:25. Watcher folder `C:\VMs\ar-share\results-20261224-1325-pool`; the guest runner started (guest PID 2896) at 13:27. Before launch: manifest 79/79, VM off, no runner or sampler alive, disk 61 GiB free. Pass: P1's criteria; report the 16-cable streaming limitation again.
  - **Next wakes:** do not interrupt. Read the watcher `host.log` (heartbeats, kicks, resets, bugcheck lines) only. The pool should end about 2026-12-25 14:00; harvest with hashes, apply P1, then launch E4 `verifier-08` (`-Name verifier-08 -Blocks verifier -Extra "-FuzzSeconds 3600 -FuzzCables 16" -Minutes 300 -KernelDump -Cpus 1`) and later ones while their 300-minute deadline falls before 2026-12-26 09:50.

- December 24 12:32 PST: **E2 passed (matrix-01 plus recovery matrix-01r). Every exit code and restart need matches Dec 1–3. matrix-02 replicate launched.**
  - matrix-01r: runner done 12:30:46, VM off. All 25 phases reached their markers. Every `after-up` (5 of them) reported status 0.2.10.0, the A→B route PASS (tone fraction 0.807–0.839), removal exit 0 and no packages left. Every phase logged 0 bugcheck or unexpected-power events and 0 dumps.

    | Phase | matrix-01r | Dec 2–3 |
    | --- | --- | --- |
    | `up-route-stopped` | 0, no restart, 14 Kernel-PnP events | 0 |
    | `cfg-handle-count` (`set-cables 4`, bare handle) | 0, no restart; OPEN on the old handle refused 1167 | 0, 1167 |
    | `cfg-handle-param` (`MaxLeaseMs=59000`) | 0, no restart; 1167 | 0, 1167 |
    | `cfg-route-count`, `cfg-route-param` | 0, no restart; route ended 25 s later, exit 1 (the tool stops at the first non-running state) | 0, route lost its connection |
    | `cfg-stopped`, `cfg-none-param` | 0 | 0 |
    | `mw-count` | 0, paused then resumed, block 480 | same |
    | `mw-lowlat` | 0, resumed, block 480 → 128 | same |
    | `mw-update` | **0, no restart**, resumed, block 128 | same |
    | `mw-remove` | 0, `stoppedSessionId` | same |
    | `up-route` (route, leases only) | **5, restart**, no veto | 5, no veto |
    | `up-handle` (bare handle) | **5, restart**; old handle refused 1167 | 5 |
    | `up-wasapi` | **5, restart**, veto 225 from `audiodg.exe` | 5, veto 225 |

  - The planned restart after `up-wasapi` hung under NEM again: three runs of three, after the same phase. This time the 12:27 reset recovered and `after-up` passed (0.2.10.0, PASS). Evidence: `shot-`, `stack-` and `VBox-122735.*`.
  - Hashes: `matrix-01r\harvest-sha256.txt`, 160 files, all OK. Host: 142 samples, mean non-VM CPU 1.4 %, least available 9,213 MB. Sampler 27288 was stopped after its CSV was copied, as for matrix-01.
  - **E2 result: PASS on r10.** Together the two runs cover every planned phase. The only deviation is that it took two restores, not one. No changed exit code or restart need, so there is no finding. The `up-wasapi` restart hang is a rig limitation (NEM), with no bugcheck.
  - **matrix-02** (the optional replicate) launched with E2's exact full phase list from one restore, `-Deadline` at start + 7 h, results `vacation-20261220\matrix-02`. Rule written before launch: pass as E2. If a restart hang ends the stage, record what ran and go straight to E3 with no recovery attempt, because the replicate is optional and the pool needs its 27 h. Before launch: no runner or sampler alive, VM off; the manifest was already verified at 11:41 and is unchanged. Launched 12:32:04 through `Win32_Process Create` (cmd PID 27240, runner 24964, sampler 45508), `-Deadline "2026-12-24 19:32"`.

- December 24 11:41 PST: **E2 matrix-01 stopped at a NEM restart hang after `up-wasapi`. The 11 phases that ran all match Dec 1–3. Recovery attempt 1 of 2, `matrix-01r`, launched.**
  - Runner done 11:39:09, VM off.
  - Phases 1–14 ran. Each driver result matches the earlier tables:

    | Phase | This run | Dec 1–3 |
    | --- | --- | --- |
    | install, cables (`vm-checks cables` exit 0), high (I→P tone; O→P route PASS, tone fraction 0.831; `set-cables 2` exit 0), routes (A→B twice PASS, 0.839 / 0.810) | ok | ok |
    | `rm-wasapi` | exit 5, restart; event 225 twice, `audiodg.exe` stopped the removal of `ROOT\MEDIA\0000` | 5, veto 225 (r5) |
    | `rm-route` | 0, no restart | 0 |
    | `rm-none` | 0, no restart | 0 |
    | `up-none` | 0, no restart; Cable A Input got a new endpoint ID | 0 |
    | `after-up` | status 0.2.10.0, loaded SYS 3A181FA8…2882BBB matches the bundle, A→B PASS (0.837), removal exit 0, 0 packages left | 0.2.10, PASS |
    | `up-wasapi` | exit 5, restart; veto 225 from `audiodg.exe` | 5, veto 225 |

    Each reinstall reported `vm-checks install` exit 0.
  - The planned restart after `up-wasapi` hung under NEM, as on December 2 after the same phase. The runner kept `shot-`, `stack-`, `cpumguest-` and `VBox-111711.*`, then reset the VM at 11:17. The guest booted and the Guest Additions came up. Then guest-control sessions timed out (VERR_TIMEOUT closing a session at about 11:19), and `after-up` never wrote a marker. Timeout at 11:39, "matrix stage ends at after-up: timeout".
  - The guest log stops at 11:03 (copied before the restart). No bugcheck or unexpected-power event and no dump up to then. This is the rig's restart limitation, not a driver result. Phases from the second `after-up` on never ran.
  - Hashes: `matrix-01\harvest-sha256.txt`, 84 files, all OK. It includes the sampler's CSV as `host-load-matrix-01.csv`: 160 samples, mean non-VM CPU 1.8 %, least available 9,015 MB.
  - The runner had left its `host-load.ps1` sampler (PID 21092) running after `runner done`. I copied its CSV and stopped it, because it would have blocked the next launch's guard.
  - **Recovery `matrix-01r` (attempt 1 of 2 for E2):** the same bundle and command, with a fresh `04-signed-in` restore and `-Deadline` at start + 7 h. Only the phases that did not complete run, reordered so the phases that need no restart come first. A further NEM restart hang then costs the fewest results:
    `install:30,up-route-stopped:30,after-up:20,reinstall:25,cfg-handle-count:20,cfg-handle-param:20,cfg-route-count:20,cfg-route-param:20,cfg-stopped:20,cfg-none-param:20,mw-count:20,mw-lowlat:20,mw-update:30,after-up:20,reinstall:25,mw-remove:20,reinstall:25,up-route:30,after-up:20,reinstall:25,up-handle:30,after-up:20,reinstall:25,up-wasapi:30,after-up:20`.
    Pass rules are E2's. If this one also stops at a restart hang, attempt 2 runs only the phases still missing. After that, E2 closes with the phases that did run, and E3 starts.
  - Before launch: manifest 79/79, VM off, no runner or sampler alive, disk 61 GiB free. Launched 11:41:17 through `Win32_Process Create` (cmd PID 52716, runner PID 33748, sampler 27288), `-Deadline "2026-12-24 18:41"`. Log: `vacation-20261220\matrix-01r\host.log`.
  - **Restart hang symbolized (12:15):** the 11:17 capture fits nt base `fffff800'eb600000`. CPU0 is in `HalpNmiReboot`, waiting for the reboot NMI count to drop. CPUs 1 and 2 took the NMI and halted in `HalpPowerWriteResetCommand`. CPU3 never took it and stayed in `HalProcessorIdle` with interrupts on. That is a lost NMI in NEM, with no AudioRouter frame. Details: [matrix-01 restart hang](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#matrix-01-restart-hang-a-lost-reboot-nmi-2026-12-24). Why `after-up` never ran after the reset stays unknown, because the 11:41 restore discarded the guest's files.

- December 24 10:45 PST: **E1 verifier-07 (1 vCPU) passed; E2 matrix-01 launched.**
  - verifier-07: runner done 10:41:58, VM off. All 21 steps PASS:
    - both 3600 s fuzz rounds under active Verifier on 16 cables, with no crash, no unexpected result and every cable leased;
    - stall watches 5.2 s and 5.1 s;
    - controlled restart (09:26, VM reset after 60 s), back to 2 cables, Verifier reset, no bugcheck, driver removed;
    - host mean non-VM CPU 3.0 %.
  - No kicks or watcher resets. `guest-dumps\bugcheck-events.txt` is empty.
  - Harvested to `vacation-20261220\verifier-07\harvest` with `harvest-sha256.txt` (14 files). Tally: 1 vCPU, reduced coverage. Two clean 1-vCPU Verifier phases now (-06, -07), 4 fuzz-hours.
  - Before launch: manifest 79/79 (`sha256sum -c`), VM off, no runner alive.
  - **matrix-01 launched** at 10:43:38 through `Win32_Process Create` (cmd PID 33388, runner PID 21764, sampler 21092). It uses E2's exact command and phase list with `-Deadline "2026-12-24 17:43"`, and is restored and starting. Log: `vacation-20261220\matrix-01\host.log`, phase files in `matrix-01\matrix`. `vacation-phase.ps1`'s guard sees its `host-load.ps1` sampler, so no phase can start beside it.
  - **Next:** when `runner done` appears, harvest and hash `matrix-01`, then compare each phase's exit code and restart need with the Dec 2–3 tables (E2 rules). Then start E3 `pool-24h-03`.

- December 24 10:10 PST: **extension phase order and pre-registered rules** (written before any extension launch). The 08:01 entry's "Next wake (11:01), close-out" is superseded; close-out moves to the end of the window.
  - **E1. verifier-07 (1 vCPU):** let it finish (about 10:45), then harvest with hashes as for verifier-06. Pass: the same criteria as verifier-06.
  - **E2. P3 lifecycle matrix on bundle r10.** This is the only planned phase that never ran in this campaign. The 2026-12-02/03 runs used r7, r8 and r10 piecemeal; this runs the whole set on r10 from one restore.
    - Command (one fresh `04-signed-in` restore): `driver-matrix-host.ps1 -Bundle rc-0.2.9-p12-r10 -Repo C:\code\audiorouter -Tools C:\code\audiorouter\tools\vm -Results C:\VMs\ar-share\vacation-20261220\matrix-01 -Deadline "<start+7 h>" -Skip verifier,pool -Phases <list below>`.
    - Phases: `install:30,cables:20,high:30,routes:20,rm-wasapi:15,reinstall:25,rm-route:15,reinstall:25,rm-none:15,reinstall:25,up-none:30,after-up:20,reinstall:25,up-wasapi:30,after-up:20,reinstall:25,up-route:30,after-up:20,reinstall:25,up-handle:30,after-up:20,reinstall:25,up-route-stopped:30,after-up:20,reinstall:25,cfg-handle-count:20,cfg-handle-param:20,cfg-route-count:20,cfg-route-param:20,cfg-stopped:20,cfg-none-param:20,mw-count:20,mw-lowlat:20,mw-update:30,after-up:20,reinstall:25,mw-remove:20`.
    - **4 vCPUs (accepted, not changed).** The runner has no `-Cpus`. Its workload is short helper operations, not thread or IPI churn, and the Dec 1–3 runs of these phases had no wedge at 4 vCPUs. A wedge here would be recorded as an NEM limitation of this rig.
    - **Pass:** every phase reaches its marker with `ok` or `ok restart`. A restart is expected only where the Dec 2–3 results asked for one (`up-route`, `up-handle`, and removals or updates under a handle or route). Every `after-up` reports the driver-next version and its route PASS. No bugcheck event or dump.
    - Record per-operation counts, versions and hashes, endpoint identities, and exit codes (0 or 5) against the Dec 2–3 tables. A changed exit code or restart requirement is a finding to investigate, not a failure to retry blindly.
    - If time allows, run a second replicate `matrix-02` with the same command.
  - **E3. pool-24h-03 (4 vCPUs, as pool-24h-01):** `vacation-phase.ps1 -Name pool-24h-03` with the defaults (1,440 min, 16 cables, 1,620 min deadline). It is the second complete VCAB-28 replicate; pool-24h-02 was cut at 878 min. Pass: P1's criteria. The 16-cable streaming limitation (only Cable A streams) is reported again.
  - **E4. Remaining hours: 1-vCPU Verifier phases** (`verifier-08`, `-09`, …) with verifier-06's command (`-Minutes 300 -KernelDump -Cpus 1`). Launch the last one only if its 300-minute deadline falls before 2026-12-26 09:50. Tally them as "1 vCPU, reduced coverage".
  - **Failure policy unchanged:** preserve and hash evidence before any restore; at most two recovery attempts per gate; a driver-attributed failure stops that gate.
  - **Close-out at 2026-12-26 09:50** (or after harvesting a healthy phase still running then): harvest, power off AR-DriverTest, write the campaign summary here and in `current.md`, disable `scheduled-task:abc78345-b12f-4926-98a3-46137f5ce10a`. Commit plan and evidence on `docs/driver-vacation-campaign`.

- December 24 08:01 PST scheduled wake: **verifier-06 (1 vCPU) finished clean; verifier-07 (1 vCPU) launched.**
  - verifier-06: runner done at 06:50:13, VM off. Every step passed: both 3600 s fuzz rounds under active Verifier, 16/16 cables leased, no unexpected result, stall watches 6.5 s and 5.6 s, controlled restart, back to 2 cables, Verifier reset, driver removed.
  - 0 kicks and 0 watcher recoveries. The 05:34 shutdown was the planned controlled restart. `restart-events.txt` holds only 1074 restarts, with no 41/6008. `bugcheck-events.txt` is empty and no dump was written. Host: mean non-VM CPU 2.8 %, least available 9,254 MB.
  - Harvested with hashes to `vacation-20261220\verifier-06\harvest` and `harvest-sha256.txt`, phase files included. Launcher 44616 and sampler 21224 have exited.
  - This counts as 1-vCPU, reduced-coverage evidence. It is tallied apart from the 4-vCPU exposure in the [analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#exposure-tally-original-bytes-f451276250d9-verifier-on-16-cable-fuzz). Fix status unchanged: no evidenced driver defect, no driver bytes.
  - Manifest 79/79, no runner alive, VM off, disk 64.9 GiB free. **verifier-07** launched 08:03:59 through `Win32_Process Create` (launcher PID 26908) with verifier-06's exact command (`-Name verifier-07 … -Minutes 300 -KernelDump -Cpus 1`). Watcher folder `C:\VMs\ar-share\results-20261224-0804-verifier`. VM started and link is off. Expected end about 10:45, hard stop about 13:04.
  - **Next wake (11:01), close-out:** if verifier-07 is done, harvest it with hashes. If it is still healthy, the plan allows it to finish: leave it running and keep the schedule on until the close wake that harvests it. Then power off, add the campaign summary here and in `current.md` (open owner decisions: a VirtualBox upstream report, SEC-08 on native VT-x or bare metal), and disable `scheduled-task:abc78345-b12f-4926-98a3-46137f5ce10a`.

- December 24 05:01 PST scheduled wake: **verifier-06 (1 vCPU) healthy, left running.**
  - Launcher PID 44616 alive; only AR-DriverTest running. `host.log` heartbeats 04:30, 04:45, 05:00 all `shot=ok`; no kick, reset or bugcheck line.
  - `round2-state-live.json`: 8/8 setup steps PASS (install, status 0.2.9.0, quiet guest, image SHA-256 F451276250D9, 16 cables, Verifier on and active); current step "IOCTL fuzz 60 min under Verifier (round 1)", `crashed: false`. Guest has 1 logical processor; kernel dump 2 (dedicated 4,096 MB).
  - Disk free 68.1 GiB. No driver bytes changed; nothing launched.
  - **Next wake (about 08:01):** read `host.log` and the live state only. **Close-out (11:01):** as in the 04:12 entry.

- December 24 04:12 PST: **churn-control-09 (1 vCPU, loaded) clean; verifier-06 at 1 vCPU launched.**
  - -09: `churn-exited` after 121 min, 0 kicks, no wedge, no dump, `bugcheck-events.txt` empty. Last alive 04:00:54: 6,637 s, 74,270 threads, 201.5M IPI rounds. Trims stayed at 10,463 from launch to the end.
  - Workload differs on 1 vCPU: about 11 threads/s against 450 on 4 vCPUs, but about 30,000 IPI rounds/s against about 6,000. It is not a like-for-like exposure. It shows the 1-vCPU rig runs the loaded driver under Verifier without the NEM wedge; it says nothing about the driver.
  - Hashes (`churn-control-09\sha256.txt`): `host.log` 45AE325BA64F…82DFF89, `VBox.log` 2CC8809E9779…A8005DFF, `guest\churn.log` 832A63A499F6…4B38B3, `guest\restart-events.txt` D910E49E015F…B3644, `guest\bugcheck-events.txt` empty.
  - Manifest 79/79, no runner alive, VM off. **verifier-06 launched** 04:12:25 through `Win32_Process Create` (launcher PID 44616): `vacation-phase.ps1 -Name verifier-06 -Blocks verifier -Extra "-FuzzSeconds 3600 -FuzzCables 16" -Minutes 300 -KernelDump -Cpus 1`. Deadline about 09:12. Watcher folder `C:\VMs\ar-share\results-20261224-0412-verifier`. Tally its hours as "1 vCPU, reduced coverage".
  - **Next wake (about 05:01 and 08:01):** do not interrupt; read the watcher log only. **Close-out (11:01):** harvest verifier-06 with hashes (or note it still running and stop it cleanly), power the VM off, record the campaign summary, and disable `scheduled-task:abc78345-b12f-4926-98a3-46137f5ce10a` with `schedule_task(enabled=false)`.

- December 24 02:01 PST scheduled wake: **churn-control-08 wedged the guest (same pattern as -05); rule applied, no driver bytes; churn-control-09 (1 vCPU, loaded) launched.**
  - -08 went silent after its 23:40:25 alive line (1,834 s, 744,629 threads, about 0.5 h of churn). Kicks 1–7 failed, the forced dump keys did not land, outcome `silent` at 00:18, VM off. No reset, no Windows dump.
  - Every RIP has -05's exact nt offset (base `fffff806'9de70000`, checked with `ln` on -02's dump): `KiPageFault+0` with IF=0 on CPU2, IPI spins on CPU1 and CPU3, a page-table lock spin on CPU0. No AudioRouter code. Details and hashes: [analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#churn-control-08-loaded-replicate-wedged-2026-12-24).
  - No post-boot harvest: the -09 restore discarded the guest log. Exposure comes from the host alive line.
  - **Rate:** 3 wedges in about 4.7 h loaded against 0 in 8.0 h driver-free; conditional p ≈ (4.7/12.7)³ ≈ 0.05. Per the pre-registered rule: a package-dependent rate, with no driver-code mechanism (flat Trims and pool counters, source audit). Not a driver defect; no driver bytes. The fault mechanism stays in VirtualBox NEM delivery.
  - **Correction:** nt bases here are only 64 KiB aligned (`…962f0000`, `…9de70000`), not 512 KiB. Fixed in the analysis and in the AGENTS.md lesson.
  - **churn-control-09 running:** `-Verifier -Cpus 1`, 4+4 workers, link off, `-SilenceMinutes 20`, 120 min. Launched 02:04:47 through `Win32_Process Create` (runner PID 44968); it should end about 04:15. Launch job (about 02:16): `cpus=1`, link off before and after start, driver loaded, 1 logical processor, churn PID 6584, no refusal line. Verifier: 0 Raise IRQLs, 0 Acquire Spin Locks, **10,463 Trims** at launch (about 34× the 4-vCPU arms' setup-time count). A clean result shows the 1-vCPU mitigation is usable; it says nothing about the driver, because the IPI deadlock cannot form on one CPU.
  - **Next wake (about 05:01):** check PID 44968 has exited and the VM is off, harvest -09 with hashes. Then launch `vacation-phase.ps1 -Name verifier-06 -Cpus 1 -KernelDump` (Verifier fuzz, 16 cables) if it can start by about 05:30; tally those hours as "1 vCPU, reduced coverage". If -09 wedged or was refused, record it and skip the fuzz phase.
  - **Close-out (11:01 wake):** harvest any arm still running, power the VM off, and disable `scheduled-task:abc78345-b12f-4926-98a3-46137f5ce10a` with `schedule_task(enabled=false)`.

- December 23 23:01–23:25 PST scheduled wake: **churn-control-07 clean; driver question reopened; churn-control-08 (loaded replicate) launched.**
  - -07: full 14,400 s, 6,492,764 threads, 93.1M IPI rounds, `churn-exited` after 241 min. One planned restart-hang reset (18:23), one recovered kick (19:01), no wedge, no dump, no bugcheck event. Hashes in the [analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#churn-control-07-second-driver-free-arm-2026-12-23-finished-clean).
  - Throughput matched across -03/-05/-06/-07 (410–465 threads/s, 5,300–6,600 IPI rounds/s), so the loaded arms did not churn harder.
  - **Statistic corrected.** The "about 2% luck" figure assumed a known rate from only 2 events. The conditional Poisson test gives (4.2/12.2)² ≈ 0.12, or about 0.07 if -02 is counted. That does not establish a package effect.
  - **Rule applied: driver-side question reopened.** Second-pass source audit in the analysis:
    - The spin-lock counter cannot show idleness: `KeAcquireSpinLock` is `RaiseToDpc` on x64 and is evidently not counted.
    - IRQL-checking Trims can. -05's 233 Trims and 7,252 pool allocations stayed flat through its churn, so the driver took no lock and allocated nothing.
    - Every IPI/TLB-capable API in the driver (system-space view mapping, MDL lock, `MmAllocatePagesForMdl`, `KeFlushQueuedDpcs`) needs an open bridge handle or a stream.
    - **No concrete lead for driver bytes.**
  - Manifest 79/79, no runner alive, VM off, disk 61.7 GiB free.
  - **churn-control-08 running:** -05's exact configuration (`-Verifier`, 4 vCPUs, 4+4 workers, link off, `-SilenceMinutes 20`, 240 min) on the current runner. That removes the runner-version confound. Launched 23:05:30 through `Win32_Process Create` (runner PID 22664); it should end about 03:15.
    - Launch job (about 23:18): `cpus=4`, link off before and after start, set-cables exit 0, service Running. Loaded image `DriverStore\…\audioroutervirtual.sys`, SHA-256 F451276250D9…4A91C979. Verifier lists the driver (load 2 / unload 1) with 0 Raise IRQLs, 0 Acquire Spin Locks and 304 Trims. No AudioRouter handle opened, 4 logical processors, churn PID 5072. No refusal line.
  - **Pre-registered -08 rules (written before its result):**
    - **Same-pattern wedge:** 3 loaded against 0 driver-free, conditional p ≈ (loaded/total)³. Report it as a package-dependent rate, still with no driver-code mechanism, because the counters show no driver activity. That is not a driver defect and no driver bytes. Then a 1-vCPU loaded arm (`-Verifier -Cpus 1`, about 2 h) tests the mitigation's usability.
    - **Clean 240 min:** the loaded rate falls to 2 in about 8.2 h, and the package effect weakens further (p ≈ 0.25). Run the remaining slot as the 1-vCPU mitigation check, then verifier fuzz at `-Cpus 1 -KernelDump` if time remains. Tally those hours separately as "1 vCPU, reduced coverage".
    - **Harness failure** (refusal line, `cpus` mismatch, link on, no churn PID): no result; fix it and relaunch under a new name.
  - **Fix status:** no driver change. The evidence locates the fault in VirtualBox NEM interrupt and exception delivery (source path recorded), not in driver code, and new bytes could not be requalified in the remaining window. Owner decisions stay open: a VirtualBox upstream report, and SEC-08 on native VT-x or bare metal.
  - **Next wake (about 02:01):** do not interrupt -08; read `host.log` only (launch-job guard lines, alive, kicks, `wedge`, `vq`). At the 05:01 wake, harvest and apply the rules above. The window closes December 24 11:00 PST. At close-out, harvest any arm still running, power off, and disable the schedule.

- December 23 20:01 PST scheduled wake: **churn-control-07 healthy, left running.**
  - Runner PID 53512 alive (command line checked: `-Name churn-control-07 -VerifyInbox null.sys -Minutes 240`); only AR-DriverTest is running. Last alive line 19:58:58: elapsed 5,639 s, 2,148,762 threads, 39.8M IPI rounds.
  - One planned dump-setting restart (reset 1 at 18:23, the same as -06) and one recovered NEM kick (19:01). No wedge line. null.sys Verifier counters flat through vq80 (2 allocations attempted, 0 current, 0 Trims, 0 spin locks). Disk free 62 GiB. No driver bytes changed; nothing launched.
  - **Next wake (about 23:01):** -07 should end about 22:20. Check PID 53512 has exited and the VM is off, harvest `churn-control-07` with hashes, then apply the -06 rules (18:14 entry): clean → driver-free exposure about 8 h with 0 wedges against 2 in about 4.2 h loaded, so reopen the driver-side question from the idle-driver audit; same-pattern wedge → driver excluded, verifier-02 invalid under NEM, then steps 2 and 3. The window closes December 24 11:00 PST.

- December 23 18:15 PST (owner asked to check -06 after it finished): **churn-control-06 clean, 240 min. Inconclusive by the pre-registered rule.**
  - Driver-free (no AudioRouter package, Verifier on null.sys). Full 14,407 s: 6,405,666 threads and 95.3M IPI rounds, beyond -05's totals at its wedge.
  - Two recovered NEM kicks (14:59, 15:48). No dump, no bugcheck events. Outcome `churn-exited`; VM off. Hashes are in the [analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#churn-control-06-driver-free-arm-2026-12-23-finished-clean).
  - Rate comparison so far: about 4.0 h driver-free with 0 wedges, against about 4.2 h with the package installed (idle) and 2 wedges. About a 15% chance this is luck, so the driver is neither cleared nor implicated.
  - No driver bytes changed; nothing launched by this check.
  - **Next (rule):** check that no runner is alive and the VM is off, then launch `churn-control-07` with -06's exact configuration (about 4 h). Left for the scheduled wake. The window closes December 24 11:00 PST, so -07 should start by about 07:00 to finish.

- December 23 18:14 PST: **churn-control-06 ran 240 min clean; churn-control-07 launched (pre-registered clean rule).**
  - Outcome `churn-exited` after 241 min (thread-churn reached its `--seconds 14400`): churn.log ends at elapsed 14,407 s, 6,405,666 threads, 95.3M IPI rounds. That is more than -05 at its wedge (5.84M threads). Two recovered kicks, no wedge, no bugcheck event, no dump. VBox.log shows 1 reset, the planned dump-setting restart. null.sys counters flat throughout.
  - Files: `churn-control-06\host.log`, `VBox.log`, `guest\churn.log`, `guest\restart-events.txt`, hashed in `sha256.txt`.
  - Reading: inconclusive alone (about 15% chance of luck at the driver-loaded rate). Not evidence against the driver; no driver bytes justified.
  - **churn-control-07 running**, identical config, launched 18:14:45 through `Win32_Process Create` (runner PID 53512); ends about 22:20. No other runner was alive.
    - Launch job (about 18:28): no AudioRouter service, null.sys verified (load 1 / unload 0), kernel dump 2, 4 logical processors, link off before and after start, churn PID 8168. No refusal line.
    - **Next wake (about 20:01):** do not interrupt -07; read `host.log` only. The 23:01 wake harvests it and applies the rules.
  - **Next:** after -07, apply the -06 rules: two clean driver-free arms (about 8 h, about 2% luck) say the loaded driver changes the wedge rate, so reopen the driver-side question from the idle-driver audit. A wedge with the same pattern excludes the driver and reclassifies verifier-02 as invalid under NEM, then steps 2 and 3.

- December 23 17:01 PST scheduled wake: **churn-control-06 healthy, left running.**
  - Runner PID 52004 alive (command line checked); only AR-DriverTest is running. Last alive line 16:49:51: elapsed 9,403 s, 3,989,780 threads, 65.3M IPI rounds. -05 wedged at about 5.58M threads, so -06 has not yet reached -05's exposure.
  - Two recovered NEM kicks (14:59, 15:48), no wedge line. null.sys Verifier counters flat through vq160 (2 allocations attempted, 0 current, 0 Trims, 0 spin locks). Link off, `cpus=4`. Disk free 62.3 GiB. No driver bytes changed.
  - This session waits on PID 52004 in the background, then harvests and applies the -06 rules below. If a later entry is missing, the next wake must check for a live churn runner before launching anything (the churn runner has no duplicate guard).

- December 23 14:01–14:20 PST scheduled wake: **-05 harvested; driver-free churn-control-06 launched.**
  - **Post-boot harvest of -05** (no restore, link off). `C:\ar\churn.log` ends at 12:37:20 guest time: 12,566 s, 5,840,061 threads, 76.2M IPI rounds. Before the stop, each 10 s log interval took 7 s, then 15 s of guest time: the guest slowed gradually.
    - No `MEMORY.DMP`, no minidump and no 1001. The 41/6008 come from the host poweroff.
    - The 1074 at 14:04:52 was logged during the harvest boot, after the run.
    - Files: `churn-control-05\post-boot` (`boot.log`, `System.evtx`, `VBox-postboot.log`), hashed in `sha256.txt`.
    - A first attempt (`attempt1-false-ready`) powered the VM off about a second after start. My readiness check matched "not ready" in a guestcontrol error. That boot never reached Windows. Fixed by matching a line-start token.
  - **Idle-driver audit (source, no VM).** The only periodic source in `drivers/audiorouter-virtual/Source` is the per-stream 1 ms `ExSetTimer` (`minwavertstream.cpp:1467`). It is armed only when a stream enters RUN, or PAUSE with queued render blocks, under `m_PositionSpinLock`. There are no other timers, DPCs, work items or system threads. -05's Verifier counters showed 0 spin-lock acquisitions throughout, so no stream changed state. **The loaded, unopened driver was inert in -03 and -05.** That supports the NEM reading but does not prove it.
  - **Exposure for the rate:** -03 about 0.7 churn-hours (2,455 s to its last log line); -05 about 3.5 h (12,566 s). That is 2 wedges in about 4.2 h, about 0.48 per hour. 3 ÷ rate is about 6 h, so the cap applies: `-Minutes 240`. At this rate, a clean 240 min has about a 15% chance (e^-1.9) of being luck.
  - **Pre-registered rules for churn-control-06** (written before launch):
    - **Wedge or bugcheck with the same pattern** (an IF=0 vCPU at a handler entry, other vCPUs stuck in IPI waits, no AudioRouter code): the driver is excluded. Reclassify verifier-02 as invalid under NEM. Then go on to step 2 (a 1-vCPU usability arm, about 2 h), then step 3 (Verifier fuzz at `-Cpus 1` until the window closes).
    - **Clean 240 min:** inconclusive. It is not evidence against the driver, and it does not justify driver bytes. Run a second identical driver-free arm, `churn-control-07`, so the driver-free exposure reaches about 8 h. Two clean arms would give about a 2% chance of luck, enough to say the loaded driver changes the rate. Only then reopen the driver-side question, starting from the audit above. If time is short after -07, go on to steps 2 and 3.
    - **Harness failure** in setup or launch (AudioRouter service present, null.sys not Running or not verified, `cpus` mismatch, link on, no churn PID): no result. Fix it and relaunch under a new name.
  - **churn-control-06 running.** Launched 14:08:59 through `Win32_Process Create` (runner PID 52004). It should end about 18:15. Host log: `vacation-20261220\churn-control-06\host.log`.
    - This is the first VM run of `-VerifyInbox`. The launch job at 14:13:07 showed:
      - no AudioRouter service or package;
      - null.sys Running, and Verifier `/standard` listing null.sys (load 1 / unload 0);
      - kernel dump 2 (dedicated 4,096 MB file) and 4 logical processors;
      - link off before and after start, and churn PID 4948.
    - **Trims differ at launch: 0 here, 233 in -05.** -05's 233 never changed from launch through vq200, so neither arm had Verifier trim load during the churn itself. The remaining difference between the arms is the installed package: AudioRouter loaded, 16 cables of endpoints present, install-time activity.
  - **Next wake (about 17:01):** do not interrupt -06. Read `host.log` for alive lines, kicks, `wedge` lines and `vq` samples, and do not sleep-poll. After it finishes (about 18:15), apply the rules above. Before any launch, check that no runner is alive and the VM is off. The schedule stays enabled; the window closes December 24 11:00 PST.

- December 23 13:15 PST (owner asked to check -05 after it finished): **churn-control-05 wedged the guest; no bugcheck, no dump.**
  - Last alive line 12:28:30 (12,052 s, 5,583,933 threads, 73.1M IPI rounds); silent from about 12:38.
  - Kicks 2–8 failed. The forced Ctrl+Scroll dump did not land (no guest reset in 15 min). Outcome `silent` at 13:14:44, VM off.
  - The driver's Verifier counters were unchanged through `vq200` at 12:33 (0 Raise IRQLs, 0 Acquire Spin Locks, 146 current allocations).
  - Symbolized at nt base `fffff801'962f0000`, the same shape as churn-control-03:
    - one vCPU frozen at `KiPageFault+0` with IF=0;
    - two spinning on IPI completion (`KiIpiWaitForRequestBarrier`, `KiIpiStallOnPacketTargetsPrcb`);
    - one on a page-table lock (`MiFastLockLeafPageTable`);
    - no AudioRouter code on any vCPU.
  - Details: [analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#churn-control-05-guest-wedge-2026-12-23).
  - No post-boot harvest done, no recovery used, no driver bytes changed.
  - **Next (pre-registered -05 rule, wedge):** check that no runner is alive, then run driver-free `churn-control-06` (`-VerifyInbox null.sys`) before verifier-06. Left for the scheduled 14:01 wake; nothing launched by this check.

- December 23 11:01 PST scheduled review: **churn-control-05 healthy, left running.**
  - Runner PID 57948 alive; VM running, `cpus=4`, link off. Last alive line 10:57:06: elapsed 6,564 s, 2,822,274 threads, 39,466,155 IPI rounds.
  - That is already about 3.7× churn-control-03's thread count at its wedge (761,341), with no wedge, reset or bugcheck. One recovered NEM kick (09:55). Verifier counters for the driver are unchanged from launch through vq100 (0 Raise IRQLs, 0 Acquire Spin Locks, 233 Trims, 146 current allocations).
  - Host disk free 65.7 GiB. No driver bytes changed; no recovery used by this review.
  - **Next wake (about 14:01):** the arm should finish about 13:10. Harvest `churn-control-05` with hashes, then apply the pre-registered -05 rules in the 08:01 entry: a wedge or bugcheck → driver-free `churn-control-06` (`-VerifyInbox null.sys`) first; 240 min clean → verifier-06 at 4 vCPUs with `-KernelDump`. Before launch, check that no runner is alive and verify the manifest.

- December 23 08:01 PST: **churn-control-03 wedged the guest; no bugcheck, no dump.**
  - The arm ran with r10's driver loaded, Verifier `/standard`, 16 cables, the device never opened, and the network off.
  - Timeline: the last `alive` line was at 05:49 (1,916 s, 761,341 threads, 9.7M IPI rounds). There was one recovered kick at 05:33. From about 05:58 the guest was silent. Kicks 2–11 (06:01–06:29) all failed, and the runner ended `silent` at 06:29:41 with the VM powered off.
  - The VM core was lost:
    - `debugvm dumpvmcore` wrote `silent.vmcore` (VBox.log line 3431, "Successfully wrote guest core dump").
    - Host Defender then removed it as Trojan:Linux/Getshell.D!MTB, a false positive on raw guest memory (events 1116/1117 at 06:29:36, 06:29:41 and 06:30:32).
    - That is why `vmcore.txt` is empty and `sha256.txt` omits the file.
  - **Owner decision, open:** do not restore the quarantined core or add an exclusion. Both are host security changes. On this host `dumpvmcore` is not a usable capture.
  - Kept: `churn-control-03\cpumguest.txt`, `stack.txt` (register state only), `host.log` and `VBox.log`. Register observations are in the [bugcheck analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#churn-control-03-guest-wedge-2026-12-23).
  - **Classification:** a hang is covered by neither decision rule. It is not "same signature" and not "driver defect". verifier-02 is not reclassified, and no driver bytes change.
  - **Symbolized (08:15).** nt is at base `fffff801'81380000`, which is only 512 KiB aligned, so the 2 MiB scans missed it. The mapping uses churn-control-02's dump, same nt build 26100.9457, and every RIP lands on a real instruction boundary:
    - CPU0 and CPU2 spin in `KiIpiWaitForRequestBarrier` (an IPI did not complete). CPU2 had just executed an x2APIC `wrmsr`, likely to the ICR (r9 = 0xE1, the IPI vector).
    - CPU1 spins on a page-table lock.
    - CPU3 sits at `nt!KiPageFault+0` with IF=0, unchanged across captures and kicks, so it can never take the IPI.
    - No CPU is in AudioRouter code.
    - This is the same family as verifier-02 (exception and interrupt delivery at a handler entry under NEM), but it is not a reproduction of its bugcheck. Details: [analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md#churn-control-03-guest-wedge-2026-12-23).
  - **Post-boot harvest (08:11–08:38), no restore, link off.**
    - `C:\ar\churn.log` ends at 05:58:14 guest time (1,005,998 threads).
    - The hung boot has no 1001. Its 41/6008 come from the host poweroff.
    - At churn launch, Verifier showed 0 Raise IRQLs and 0 Acquire Spin Locks for the driver, so no stream had touched its position lock. There were 313 Trims.
    - The registry role values did not identify a default device, so that is inconclusive.
    - Files: `churn-control-03\post-boot` (System/Application evtx, events, job output, two cpumguest snapshots of an ordinary #1003 stall at 08:32), hashed in `sha256.txt`.
  - **Harness fix (no driver bytes).** Both runners share an identical `Invoke-WedgeDump`. On a wedge it takes 3 cpumguest snapshots and a stack, writes `DELIBERATE-CRASH.txt`, and sends right-Ctrl + Scroll Lock twice. It then waits 15 min for the guest to reset itself.
    - churn runner: replaces `dumpvmcore`. Outcome `wedge-dumped` is harvested. With `-Verifier` it samples the driver's Verifier counters every 20 min.
    - d3v: used before a silence reset, only with `-KernelDump`.
    - `d3v.tests.ps1` 90/90 pass, including stubbed reset and no-reset cases (`vacation-20261220\d3v-tests-20261223-0900.txt`).
  - **churn-control-04 running.** Launched 08:39:24 through `Win32_Process Create` (PID 59012). It repeats churn-control-03's exact configuration with `-SilenceMinutes 20` and ends about 12:45.
  - **The fix question (decision, 09:00).** No AudioRouter driver change is defensible on this evidence.
    - Both artifacts are cross-vCPU interrupt or exception delivery faults under NEM, and no CPU was in driver code in either.
    - A driver patch would only change the trigger rate and reset qualification.
    - The real fix belongs to VirtualBox, or to running SEC-08 on native VT-x or bare metal. Both are owner decisions, recorded as open.
  - **Test-rig mitigation within authority: `-Cpus` (VM setup only, driver bytes unchanged).**
    - Both runners now take `-Cpus 0..4` (default 0 keeps the snapshot's 4). They apply it with an identical `Set-VmCpus` after every restore and before every start, and log `cpus=`.
    - At 1 vCPU there are no cross-vCPU IPIs, so the located interleaving cannot occur.
    - `d3v.tests.ps1` 97/97 pass (`d3v-tests-20261223-0920.txt`).
    - Wording for any report: "test-rig mitigation of a NEM delivery fault, driver bytes unchanged", never "verifier-02 fixed".
  - **churn-control-04 aborted at launch (harness race, no result), 08:58.**
    - The runner ran `shutdown /r /t 5` and then slept 90 s. An NEM catch-up stall (78 s give-up) delayed the shutdown, so the still-running guest answered the post-restart echo at 00:02:54. Its reset came at 00:03:01.
    - The exe and launch-job copies then went into the booting guest and failed silently. After 15 min with no job output the runner logged "churn did not start" and powered off.
    - Fix in `thread-churn-control.ps1`: the reset count is taken just before `shutdown /r`. `Wait-GuestAfterRestart` accepts an echo only after VBox.log shows a newer reset (its own restart-hang reset counts). The exe copy is verified and retried 3 times.
    - `d3v.tests.ps1` 100/100 pass, including a stub where an echo before the reset must be refused (`d3v-tests-20261223-0930.txt`). That check fails against the old function.
    - Evidence: `churn-control-04\host.log`, `VBox.log`, `sha256.txt`.
  - **churn-control-05 running**, with the same configuration as -03 and `-SilenceMinutes 20`. It was launched 09:03:18 through `Win32_Process Create` (PID 57948) and should end about 13:10. The rules below apply to it in place of -04.
    - At 09:07:41 the launch job showed:
      - the image `DriverStore\…\audioroutervirtual.sys`, SHA-256 F451276250D9…4A91C979;
      - 16 cables, kernel dump 2, and the Verifier list with audioroutervirtual.sys;
      - for the driver: 0 Raise IRQLs, 0 Acquire Spin Locks and 233 Trims.
    - Churn PID 7300. The log shows `cpus=4` (snapshot count) and the link off.
    - Counter samples follow every 20 min in `host.log` (`job vq…`).
  - **Do not interrupt churn-control-05.** At the next wake, read `host.log` (alive lines, kicks, `wedge` lines and `vq` samples) and do not sleep-poll.
  - **Pre-registered rules for churn-control-05** (revised 09:12, before its result; -04 aborted with no result):
    - -05 differs from -03 in one way: it runs an elevated `verifier /query` job every 20 min.
    - **It wedges or bugchecks again.** The reproducer is confirmed (2 events). The rate is events per churn hour across -03 and -05. Then, in order:
      1. **Driver-free arm first.** It is the only arm that bears on reclassifying verifier-02. Command: `thread-churn-control.ps1 -Name churn-control-06 -Workers 4 -IpiWorkers 4 -VerifyInbox null.sys -SilenceMinutes 20 -Minutes <M>`. That means no AudioRouter package, Verifier `/standard` on the loaded inbox `null.sys` (Verifier's trims stay), link off and Trims sampled. Set `M` to at least 3 ÷ the measured rate, capped at 240. Same wedge or bugcheck pattern: the driver is excluded, and verifier-02 is reclassified as invalid under NEM.
      2. **Short 1-vCPU churn arm (about 2 h), a usability check only.** At 1 vCPU the IPI workers send no cross-CPU IPIs, so a clean result proves little about the mechanism. Record kicks and stalls per hour against -05: under NEM bug #1003 the single vCPU runs every timer. If 1 vCPU is unusable, the mitigation fails, and that is a result.
      3. **Verifier fuzz at `-Cpus 1` until the window closes** (`vacation-phase.ps1 ... -KernelDump -Cpus 1`). This reruns the failure path. Against the fuzzer's base rate (about 1 per 7.7 h), the remaining window cannot give statistical strength. Label those hours "indicative, 1 vCPU, reduced coverage" in their own tally.
    - **It runs 240 min clean:** the wedge stays n=1, and no mitigation claim is made. Go on to verifier-06 at 4 vCPUs, as planned in the 05:01 entry.
    - Network confound: churn-control-01 and -02 ran with the link on; -03 and -05 with it off.
    - Readiness, all in `d3v.tests.ps1` 123/123 (`d3v-tests-20261223-1000.txt`):
      - `-Cpus` fails closed. The host `cpus=` must match after every start, and the guest `NumberOfLogicalProcessors` must match at launch; otherwise the runner powers off.
      - `vacation-phase.ps1 -Cpus` passes the count through to d3v.
      - `-VerifyInbox` refuses to churn unless the AudioRouter service is absent and the inbox driver is Running and verified.
      - None of these paths has run in the VM yet. Read their first log lines before trusting them.
  - **SEC-08 coverage:** hours at 1 vCPU lose real IOCTL/DPC parallelism. Tally them separately from 4-vCPU hours, and never add them together.
  - **Next wake:**
    - **Wedge with a dump:** run cdb with `!running -ti`, `!thread` on CPU3, `!pte` on CR2 and `!verifier 3`. Compare with the KiPageFault/IPI-barrier pattern, then apply the rules above.
    - **Wedge without a dump:** this is expected, because CPU3 has IF=0 and the bugcheck freeze may never complete. Treat the register snapshots as the result, and do not debug the keys. Then apply the rules above.
    - **Clean finish:** follow the clean rule above.

- December 23 05:01–05:30 PST: **verifier-05 was stopped by a Windows Update restart, not a crash.**
  - Runner done 03:46:56. Round 1 FAIL "VM restarted during this step", 0 dumps, round 2 skipped, clean teardown.
  - Guest System log (VM booted post-run, no restore): User32 1074 at 03:35:30 guest time, from `MoUsoCoreWorker.exe`, "Operating System: Service pack (Planned)". A TrustedInstaller 1074 ("Upgrade") followed at 03:41. VBox.log shows "Reset initiated through MSR / ACPI", which is an orderly guest reboot. No 1001 or 41 event in the run.
  - Cause: KB5143579 (2026-12 security update) was downloading at the restore, before quiet-guest paused updates. Its install was cut off by the Verifier-on restart (0x800704C7) and started again at 02:41 guest time, inside round 1. The pause registry values cannot stop an install already under way.
  - The 05:03 events 41 and 6008 refer to 03:44:51, which is d3v's own teardown `controlvm poweroff`. They are not a crash.
  - The guest clock went back about 14 min at the Verifier-on reset (firmware time 02:19:45). Guest timestamps of that boot read early.
  - Exposure: round 1 ran about 55–60 min (host-clock bounds 02:37–03:38) and was not finished. No crash.
  - Evidence: `verifier-05\harvest`, `verifier-05\post-boot` (`v05-events.txt`, `v05-events2.txt`), hashes in `harvest-sha256.txt`.
  - **Harness fix (no driver bytes):** `d3v.ps1` and `thread-churn-control.ps1` now run `modifyvm --cableconnected1 off` after every restore and before every `startvm`, and log the value. Guest control and `\\VBoxSvr` were shown to work with the link off (test at 05:08). The harvest also writes `restart-events.txt` (1074) and lists bugcheck events newest first. `d3v.tests.ps1` all pass, including 4 new checks (`d3v-tests-20261223-0525.txt`).
  - **Condition change:** arms from here run with no network and no Windows Update servicing, unlike verifier-01 to -05. Record this when comparing against verifier-02.
  - **churn-control-03 running.**
    - Runner PID 18824, launched 05:13 through `Win32_Process Create`; host log at `vacation-20261220\churn-control-03\host.log`. Link off is logged.
    - Setup job: bundle copied, r10 driver installed (0.2.9.0, oem5.inf), Verifier `/standard` set. The restart completed without a hang.
    - Launch job at 05:17:
      - set-cables reports 16, and the service is Running;
      - `verifier /querysettings` lists audioroutervirtual.sys, and `/query` shows the module loaded (load 2 / unload 1);
      - kernel dump 2, and no AudioRouter handle opened;
      - churn PID 5716, with 4 churn and 4 IPI workers for 240 min, ending about 09:17.
    - The launch job's "loaded image SHA-256" line was empty: it hashed `System32\drivers`, but the driver loads from the DriverStore.
      - Closed at 05:50 by a read-only, unelevated guest-control call. `PathName` is `DriverStore\FileRepository\audioroutervirtual.inf_amd64_c106327c41586284\audioroutervirtual.sys`, state Running, SHA-256 F451276250D9…4A91C979, which is r10's bytes. Evidence: `vacation-20261220\churn-control-03-image-hash.txt`.
      - Fixed for later arms: the launch job now resolves `PathName`, as run-stage-a does. This arm ran the script from before that fix and before the link guard below. The file is untracked, and no as-run copy was kept.
    - Link guard, after this arm started: `Disconnect-VmNetwork` retries `modifyvm` three times. A new `Confirm-VmNetworkOff` after every `startvm` uses `controlvm setlinkstate1 off` if the setting did not take (the live path tested at 05:08). The functions are identical in both runners. `d3v.tests.ps1` passes all 78 checks, including stubbed lock/retry cases (`d3v-tests-20261223-0600.txt`).
    - Verifier-02 servicing check: not possible. The guest event log is lost at each restore and was never harvested. Servicing load during verifier-01 to -04 is likely, because the update downloads after every restore, but it is unverified.
  - **Next wake (about 08:01):**
    - **Running:** read `host.log` for kicks and resets; do not sleep-poll.
    - **Reset or crash:** judge `guest\restart-events.txt` by the process and the guest time, never by whether a 1074 exists. Every arm logs its own planned 1074s: churn-control's `shutdown.exe` dump-setting restart, about 05:15, and run-stage-a's `wmiprvse` restarts at Verifier on, the controlled restart and Verifier off.
      - A 1074 from `MoUsoCoreWorker`, `TrustedInstaller` or `TiWorker` is a Windows Update restart, so the harness failed.
      - A 1074 from `shutdown.exe` or `wmiprvse` at an expected point is the harness's own restart.
      - Any 1001 BugCheck, or a reset with no fresh matching 1074 just before it after the churn or fuzz start, is a candidate reproduction.
      - For a candidate, run cdb on the dump against the decision rules: the IPI frame under #PF, IF=0, RIP at the handler's first instruction, CR2 = the probed address. The same signature reclassifies verifier-02 as invalid under NEM.
    - **Clean finish (about 09:20):** harvest with hashes, verify the manifest, then launch `vacation-phase.ps1 -Name verifier-06 -Blocks verifier -Extra "-FuzzSeconds 3600 -FuzzCables 16" -Minutes 300 -KernelDump`.
      - Its host log must show `cableconnected1="off"` and "network link after start: off".
      - It is the first offline run of run-stage-a. churn-control-03 proved install, set-cables and Verifier work offline. Preflight and quiet-guest are untested; quiet-guest's `Update-MpSignature` is in a try/catch, but it might wait for a timeout.
      - In its first 20 minutes, a network-related preflight or quiet failure is a harness issue, not a driver result.
    - Once verifier-06 gets through setup offline without an update restart, add the AGENTS.md lesson. A restored snapshot can install an update and reboot mid-run despite the pause, so unplug the virtual cable after each restore. A 41/6008 after the teardown `poweroff` is not a crash. Until then the fix is provisional.

- December 23 02:01 PST: **verifier-04 finished clean; verifier-05 running.**
  - verifier-04: both 3600 s rounds PASS, every cable leased, no unexpected result, no dump or bugcheck event. Runner done 01:35:54.
  - Recoveries: NEM kicks 1 (23:30) and 2 (00:32); the controlled restart reset at 00:24:52 (restart-hang rule). About 500 s of catch-up given up.
  - Harvest: `C:\VMs\ar-share\vacation-20261220\verifier-04\harvest`, `harvest-sha256.txt` (8 files).
  - Exposure on the original bytes: about 6.75 nominal fuzz-hours, 1 crash (verifier-02). Still no driver change justified; SEC-08 stays failed.
  - Manifest 79/79 verified; no other runner, VM was off. **verifier-05** launched 02:02 via `Win32_Process Create` (PID 39248), same command with `-KernelDump`; deadline about 07:02. Watcher folder `C:\VMs\ar-share\results-20261223-0202-verifier`.
  - **Next wake (about 05:01):** running → check `host.log` for resets, don't sleep-poll. Crash → follow the 23:01 crash steps. Clean finish → harvest with hashes, then run the prepared driver-free arm `thread-churn-control.ps1 -Name churn-control-03 -Minutes 240 -Workers 4 -IpiWorkers 4 -Verifier`. Watch its first setup job and restart.

- December 22 23:01 PST: **verifier-03 finished clean.**
  - Both 3600 s rounds passed, with every cable leased and no unexpected result. The runner was done at 21:15:46.
  - There was no dump or 1001/41/6008 event, and teardown was clean.
  - The hours were shortened by one restart-hang reset (20:00:44), NEM kicks 6 and 7, and about 1,344 s of catch-up given up.
  - Harvest: `C:\VMs\ar-share\vacation-20261220\verifier-03\harvest`, with `harvest-sha256.txt` (13 files).
  - Exposure on the original bytes is now about 4.75 nominal fuzz-hours with 1 crash, which is still consistent with a real one-in-a-few-hours cause.
  - The series stays unchanged (original fuzzer, `/standard`, `-KernelDump`) so a crash can be compared with verifier-02.
  - **verifier-04 is running.**
    - Launcher PID 33388, started 23:03:56 through `Win32_Process Create` with manifest 79/79; deadline about 04:04 Dec 23.
    - Watcher folder: `C:\VMs\ar-share\results-20261222-2304-verifier`.
    - At 23:20: driver identity F451276250D9, 16 cables, "Driver Verifier active (round 1)" PASS, and round 1's fuzz running.
    - `C:\ar-dedicated-dump.sys` is 4,294,967,296 bytes.
  - **Attribution advance (no fix).** VirtualBox 7.2.20's NEM source has a specific path that produces verifier-02's exact state.
    - The Hyper-V APIC is compiled out, so VirtualBox software-injects IPIs with `IEMInjectTrap` after a canceled exit.
    - It does not take ownership of, or clear, an exception that Hyper-V still holds pending. That #PF is then delivered at the handler's first instruction.
    - I traced the ownership links in source. One link, that Hyper-V reports the #PF pending at the cancel, is Hyper-V-internal inference.
    - See "VirtualBox source" in the [bugcheck analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md); raw files are in `verifier-02\vbox-source-7.2.20`.
    - SEC-08 is still failed. No driver change is justified, and nothing is reclassified until a driver-free arm reproduces the signature (pre-set rule).
    - For the owner to decide: a VirtualBox upstream report (outward-facing, not filed), and SEC-08 on native VT-x or bare metal.
  - **Prepared next arm, run if verifier-04 and -05 are both clean:**
    `thread-churn-control.ps1 -Name churn-control-03 -Minutes 240 -Workers 4 -IpiWorkers 4 -Verifier`.
    - It installs r10's driver, runs `/standard` Verifier and enables 16 cables. It never opens the device.
    - It refuses to churn unless Verifier, Running and 16 cables are shown.
    - It has d3v's restart-hang reset.
    - `d3v.tests.ps1` all pass (`d3v-tests-20261222-2320.txt`).
    - It has not run in the VM yet. Watch its first setup job and its restart.
  - **Next wake (about 02:01):**
    - **Running:** check the state CSV and `host.log` for resets; do not sleep-poll.
    - **Crash:** harvest `results-*\guest-dumps\MEMORY.DMP` (or the dedicated file). Run cdb `.bugcheck; !analyze -v; .trap; !running -ti; !verifier 3` and compare with the impossible pattern and the IEM-inject sequence: the IPI frame on the stack under the #PF frame, IF=0, RIP = the handler's first instruction, CR2 = the probed address. Then apply the decision rules.
    - **Clean finish:** harvest with hashes, verify the manifest, and launch verifier-05 with the same command.

- December 22 20:01–20:25 PST: **verifier-03 round 1 PASS, round 2 running.**
  - Round 1 results:
    - Verifier active, 3600 s fuzz on 16 cables.
    - No crash or unexpected result, and every cable leased.
    - Stall watch's longest gap: 7.4 s.
  - The 19:55 host-side "guest shut down" was **not a crash**: it was the planned "controlled restart under Verifier" between the rounds.
    - Guest event 1074 shows `wmiprvse` restarting on artest's behalf (reason 0x80070015), followed by 109 Reboot and a clean 13. This matches the 18:42 Verifier-on restart.
    - There is no 1001, 41 or 6008.
    - VirtualBox then did not reset the VM (the known NEM restart hang). At 20:00:44 the watcher's 5-minute rule reset it. That is this phase's single watcher recovery, as in verifier-01 at 14:18.
  - The guest clock came back about 16 min behind the host (933 s of catch-up given up across 5 kicks). Guest-stamped files, such as `round2-state-live.json` at "19:46", are therefore later than they look.
  - Round 1 counts as a nominal fuzz hour, not an uninterrupted one.
  - Capture is still armed after both restarts:
    - `C:\ar-dedicated-dump.sys` is 4,294,967,296 bytes.
    - `CrashDumpEnabled=2`, `AlwaysKeepMemoryDump=1`, `DedicatedDumpFile` and `DumpFileSize=0x1000` are set.
    - `CrashOnCtrlScroll=1` is set.
  - Round 2 began after about 20:02 host time and should finish, with teardown, well before the 23:30 deadline.
  - A web search for a VirtualBox NEM/WHP event-ordering report matching the signature found none.
  - The exposure tally is in the evidence file.
  - Raw review copies are in `C:\VMs\ar-share\vacation-20261220\verifier-03\review-2010`: guest System events, a screen shot, `host.log`, the state file and the reset stack. Hashes are in `review-2010-sha256.txt`.

  Next wake (about 23:01):
  - **Clean finish:** harvest, verify the manifest, then launch verifier-04 with `-KernelDump`.
  - **Crash:** cdb on `guest-dumps\MEMORY.DMP` (`.bugcheck; !analyze -v; .trap; !running -ti; !verifier 3`), then apply the decision rules.
  - Do not sleep-poll a healthy run.

- December 22 18:30 PST: **verifier-03 running.** Launcher PID 13996 started
  18:30:48 with deadline 23:30:48, bundle r10 (manifest 79/79), two
  3600-second fuzz rounds on 16 cables, and `-KernelDump`. It was launched
  with `Win32_Process Create`.
  - churn-control-02: no reproduction in 200 min (5.29M threads, 98.6M IPI
    rounds, 2 NEM kicks, Verifier off).
  - The deliberate 0xE2 at 18:27 validated the dump pipeline: a 1.1 GB
    kernel bitmap `MEMORY.DMP` was harvested, cdb reads all four
    processors' stacks, and `!verifier` works.
  Details are in the evidence file.
  Next wake:
  - Still running: leave it, and check the state CSV and `host.log` for
    resets.
  - Crashed: harvest `results-*\guest-dumps\MEMORY.DMP`. Run cdb
    `.bugcheck; !analyze -v; .trap; !running -ti; !verifier 3`, then apply
    the decision rules.
  - Clean finish: harvest, then launch verifier-04 with the same command and
    a new name.

- December 22 17:01–17:15 PST: all three capture checks pass.
  - `forced-dump-02.log` shows the churn started at 15:06:43, with the
    forced dump due at 18:26:43.
  - churn-control-02's `job setup` lists `DedicatedDumpFile` and
    `DumpFileSize=4096`.
  - In the guest, `C:\ar-dedicated-dump.sys` is 4,294,967,296 bytes.
  The trigger can reach Windows: the VM keyboard is `ps2kbd`, i8042prt is
  running, and `CrashOnCtrlScroll=1` was set before the restart.
  churn-control-02 is healthy at 6,594 s: 2.28M threads, 62.2M IPI rounds,
  NEM kicks at 15:33 and 16:20, no reset.
  **Correction:** the "separate candidate defect" cannot happen. The driver's
  exclusive `BridgeControlGuard` covers every IOCTL, including the OPEN
  replacement's drain, and covers cleanup too. An overlapped handle is
  therefore no exception, and the overlapped case-5 fuzzer change is pointless.
  Both are dropped (see the evidence file). No driver change has evidence
  behind it, so driver bytes stay unchanged for the reproduction arms.
  Next:
  - after 18:26, confirm the 0xE2 dump, its harvest and that cdb can read it;
  - after PIDs 8508, 41060 and 52868 exit, verify the manifest and launch
    verifier-03 with `-KernelDump`.

- December 22 14:00–14:30 PST: churn-control-01 is clean at 3 h 05 min
  (33.0M threads, no reset). It ends about 15:00. The chain (PID 8508) then
  starts churn-control-02 (4 churn + 4 IPI workers, 240 min) about 30 s later.
  Both churn arms run with **Verifier off**, a confound to record against any
  clean result. Richer capture added to `d3v.ps1 -KernelDump` and
  `thread-churn-control.ps1` (picked up by churn-control-02): a dedicated dump
  file (`C:\ar-dedicated-dump.sys`, 4096 MB, created at the next boot; guest
  has 43 GiB free) and `i8042prt CrashOnCtrlScroll=1` (PS/2 keyboard) for a
  host-forced dump of a hang. The key is created only if missing, never with
  `New-Item -Force`. `d3v.tests.ps1` all passed, with two new checks.
  Tried twice to validate the dump pipeline on churn-control-01, and neither
  crashed the guest:
  - `VBoxManage debugvm injectnmi` fails under NEM
    (`VERR_NOT_SUP_BY_NEM`).
  - `Stop-Process wininit` in the elevated job did not crash it (protected
    process).

  This is recorded in `churn-control-01\DELIBERATE-CRASH.txt`. The run
  continues unaltered.
  Both harvests now share `Get-DumpCopyText`, and `d3v.tests.ps1` checks that
  the two copies are identical. It logs the size and time of both
  `MEMORY.DMP` and the dedicated file. It copies the 4 GB dedicated file only
  when there is no `MEMORY.DMP` and a WER 1001 bugcheck event exists.
  **Gate before verifier-03 (queued, unattended):**
  `C:\VMs\ar-share\vacation-20261220\forced-dump-02.ps1` (PID 41060, log
  `forced-dump-02.log`). After churn-control-02's churn has run 200 minutes
  (45 before the runner's deadline, so the dump and harvest can finish),
  it writes `churn-control-02\DELIBERATE-CRASH.txt` and sends right-Ctrl +
  Scroll Lock twice (expected bugcheck 0xE2). It does this only if that runner
  is alive and no reset was logged. At the next wake, confirm:
  - a real crash, if any, came before the note's time;
  - the harvest copied `MEMORY.DMP` or the dedicated file;
  - cdb opens it as a kernel dump, `!running -ti` and the other processors'
    stacks are readable, and `!verifier` is usable.

  The first trigger (PID 49476) was stopped unfired. Its regex could not
  match the real `host.log`, where the time stamp is on the `job launch :`
  line. Fixed, and a `-DryRun` against churn-control-01's log parsed 11:00:12.
  At the 17:01 wake, check three things:
  - `forced-dump-02.log` shows a due time;
  - churn-control-02's `job setup` lists `DedicatedDumpFile` and
    `DumpFileSize`;
  - guestcontrol `dir /a C:\ar-dedicated-dump.sys` shows about 4 GB.

  If the file is missing, the dump falls back to the 1,920 MB page file.
  If any check fails, fix the capture before any Verifier phase. If the dump
  is only in the dedicated file, d3v must harvest right after the crash
  reboot, before teardown, or use a larger page file instead. Then verify the
  manifest and run verifier-03 with `-KernelDump`.
  Separate candidate driver defect from reading (cleanup during an OPEN
  replacement leaves the rundown un-reinitialized, so the next lease is
  silent): see the evidence file. It is not verifier-02's cause and not
  reproduced. Check whether it is reachable with synchronous handles. Do not
  change driver bytes before the Verifier arms finish.
  Then run verifier-03, -04, and so on with `-KernelDump` on the original bytes.
  The driver is unchanged since bundle source 7ad1078e (empty
  `git diff 7ad1078e HEAD -- drivers/audiorouter-virtual/Source`).
  The page-fault frame's saved RSP equals `KiIpiInterrupt`'s Child-SP
  (`fe18`). The `#PF` was delivered after the IPI frame was pushed and before
  the handler ran one instruction, consistent with the injection-order reading.

- December 22 11:00–11:15 PST: churn-control-01 (runner PID 10076, guest
  churn PID 1404) is healthy at about 2,800 threads/s; driver absent,
  Verifier off, kernel dumps on. A clean result alone would be weak: the base
  rate is one crash per about three fuzz-hours, and the fuzzer's accepted
  OPEN/CLOSE pairs (107k/h) also map and unmap system-space views, a steady
  IPI source the churn lacks. Added a driver-free IPI arm
  (`thread-churn.exe --ipi-workers`, `thread-churn-control.ps1 -IpiWorkers`)
  and `vacation-phase.ps1 -KernelDump` / `d3v.ps1 -KernelDump` for the fuzzer
  arm (kernel dump set before Verifier's restart, `MEMORY.DMP` harvest; the
  verifier-02 bugcheck reset was guest-initiated, so the 5-minute
  restart-hang rule stays). `d3v.tests.ps1` all passed, including five new
  kernel-dump checks. Decision rules recorded before results in the
  [bugcheck analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md).
  Queued churn-control-02 (4 churn + 4 IPI workers, 240 min) to start when
  01 ends: `C:\VMs\ar-share\vacation-20261220\chain-arm2b.ps1`, PID 8508,
  log `chain-arm2.log`. It starts the runner as a child `powershell -File`
  process the guards can see, but **the waiting chain itself is invisible
  to them: launch nothing while PID 8508 or its child is alive.**
  Next: harvest 01 and 02; then, after verifying the manifest, run
  `vacation-phase.ps1 -Name verifier-03 -Blocks verifier -Extra "-FuzzSeconds
  3600 -FuzzCables 16" -Minutes 300 -KernelDump`, and keep running Verifier
  phases with `-KernelDump` (verifier-04, -05, and so on) back to back until
  one crashes or the window closes December 24 11:00 PST. One clean phase
  proves nothing at about one crash per three fuzz-hours. On any crash,
  analyze the kernel dump against the decision rules. No driver change yet;
  the existing triage dump does not justify one.
- December 22 10:45–11:00 PST (continued on Opus): instruction-level dump
  analysis. The interrupted instruction `PspInitializeThunkContext+0x24f` is
  `mov al,[rcx]` probing the new thread's user stack, and the bugcheck address
  equals `rcx`. Yet the page fault was delivered at `KiIpiInterrupt`'s first
  instruction (`sub rsp,8`) with interrupts off, which is why the IRQL reads
  0xff. Real hardware cannot produce that order. The VM ran on the NEM fallback.
  Probable cause: the hypervisor injected the fault and interrupt in the wrong
  order. **Pending a control, not proven; no driver change made.** Evidence:
  [bugcheck analysis](evidence/2026-12-22-verifier-02-bugcheck-analysis.md).
  Interrupted `pool-24h-02` at 878 guest min (flat 541,696 B / 81 allocations
  at the last sample) to free the VM. Partial evidence and hashes are in
  `pool-24h-02\interrupted-1052`; it is not a 24-hour result. Started control
  `churn-control-01` (runner PID 34112, launched by `Win32_Process Create`):
  thread churn only, the AudioRouter device never opened, kernel dumps on,
  240 min. Next: if it reproduces the signature, reclassify verifier-02 as
  invalid under NEM. If not, run the fuzzer arm with kernel dumps.
- December 22 crash-investigation continuation: read preserved
  `verifier-02/trap-analysis.txt`. The faulting thread has one context switch,
  zero recorded user/kernel time, and a startup stack through
  `PspInitializeThunkContext` / `PspUserThreadStartup`; the debugger cannot
  read the Verifier list from this mini dump. Source inspection confirms
  `tools/m03-bridge-fuzz/bridge_fuzz.cpp` case 5 creates and joins a fresh
  `std::thread` for each heartbeat/CLOSE race. This supports a thread-churn
  control experiment, not attribution to the driver or VirtualBox. No fix or
  reproduction pass claimed; original dump and driver bytes unchanged.
  Next: prepare a bounded no-device thread-churn control and matched original
  fuzzer run, configure kernel dump capture in AR-DriverTest, preserve partial
  pool evidence before taking the VM, then compare crashes and inspect owning
  driver lifecycle code. SEC-08 remains failed. Campaign close remains no
  earlier than December 24 11:00 PST; schedule remains enabled.

- December 22 02:02 PST scheduled review: launcher 9552 and sampler 9312
  remain alive; AR-DriverTest running. Pool CSV continues advancing; setup
  reports expected image, 16 cables and no crash, with measurement ongoing.
  Heartbeats through 01:51 show unchanged 209-second startup catch-up lag.
  Latest host sample: 2% other CPU, 9664 MB available; disk free 72.8 GiB.
  Preserved live CSV, state, host load, watcher log and SHA-256 inventory in
  `C:\VMs\ar-share\vacation-20261220\pool-24h-02\review-0202`.
  Left healthy run untouched; no reset/retry used. Interim VCAB-28 rehearsal
  only; SEC-08 remains failed pending verifier-02 attribution. Next: inspect
  continued progress and harvest completed teardown before P3. Schedule stays
  enabled; earliest close remains December 24 11:00 PST.

- December 21 23:02 PST scheduled review: pool-24h-02 launcher 9552 and
  sampler 9312 alive; AR-DriverTest running. Fresh pool CSV reaches 168.19
  guest minutes, with tag components totaling 580704 bytes and 154 live
  allocations. Setup reports expected image, 16 cables and no crash; current
  step remains the 1440-minute measurement. Watcher used one pause/resume
  kick at 20:11 during startup; subsequent heartbeats through 22:51 show
  unchanged 209-second catch-up lag. Preserve that stall when qualifying
  timing; no continuous-day pass claimed. Latest host sample: 2% other CPU,
  9774 MB available; disk free 74.5 GiB. Raw CSV, state, host load and watcher
  log plus hashes preserved under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-02\review-2302`.
  Left healthy measurement untouched; no reset/retry used by this review.
  SEC-08 remains failed pending attribution of verifier-02. Next: inspect
  continued pool progress, harvest completed teardown before P3; schedule
  remains enabled through at least December 24 11:00 PST.

- December 21 20:03 PST: actual state contradicts the previous next-action
  note: verifier-02 launched at 17:02 and finished at 18:11 with a bugcheck
  during round 1. Final state records one dump, two bugcheck/power events,
  skipped round 2, successful Verifier reset and removal. No runner remained;
  VM powered off. Dump, archive, final state, freeze diagnostics, VBox and
  host-load logs preserved in `C:\VMs\ar-share\vacation-20261220\verifier-02\harvest`;
  SHA-256 inventory now saved alongside it. Existing `analysis.txt` identifies
  bugcheck 0xA, nt!KiIpiInterrupt, process m03-bridge-fuz; this does not
  establish driver or hypervisor causation. Host mean other CPU 0.3%, peak
  9%, least available 6437 MB. SEC-08 gate FAILED pending investigation;
  no Verifier retry authorized by this continuation and no pass hours claimed.
  Reordered P4 ahead of P3 as an independent non-Verifier diagnostic: over
  27 hours remain, so launched pool-24h-02 (PID 9552) after manifest 79/79
  verification and evidence preservation. No recovery retry used. Next:
  inspect pool startup/progress without interrupting a healthy measurement;
  retain Verifier failure for attribution before resuming that gate. Schedule
  remains enabled; earliest close December 24 11:00 PST.

- December 21 17:02 PST: verifier-01 finished at 16:41; no runner remains,
  VM powered off. Final state reports active Verifier in both 3600-second
  fuzz rounds, every cable leased (16/16), zero unexpected results, no
  bugcheck/dump, successful stall watches (maximum gaps 7.5/7.6 s), count
  restoration, Verifier reset and removal. Raw results including freeze/reset
  diagnostics, VBox logs, final state and evidence archive preserved under
  `C:\VMs\ar-share\vacation-20261220\verifier-01\harvest`, with sibling
  SHA-256 inventory. Host mean other CPU 0.6%, least available 9403 MB.
  Watcher used one restart-hang reset at 14:18 and four pause/resume kicks;
  VBox accumulated 684 seconds catch-up lag. Functional SEC-08 rehearsal
  passed; nominal two fuzz hours are not uninterrupted wall-clock evidence.
  No driver failure reported; one watcher recovery used in this session.
  Next: launch independent verifier-02 with the same bounded parameters;
  inspect actual outcome before any further restore. Schedule stays enabled.

- December 21 14:03 PST: P1 completed at 11:14 with clean shutdown. Final
  state reports all steps PASS: 2867 pool samples, 567 KiB unchanged,
  0 MiB/hour tagged growth, 154 live allocations unchanged, zero tone
  restarts, no bugcheck/dump, restored two cables and removed driver.
  Host mean other CPU 3.7%, peak 50%, 1% above 20%; least available
  memory 8042 MB. Raw results, VBox.log, host load, pool CSV and both
  archives preserved before restore in
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\harvest`, with sibling
  `harvest-sha256.txt`. VCAB-28 rehearsal PASS; only Cable A streamed,
  so this does not close maximum-streaming-load/continuity or 0.3.0 gates.
  Manifest reverified 79/79. No active runner and VM powered off before P2.
  First launch was refused by the duplicate guard because its parent command
  contained a matching script path; no phase started or recovery used.
  Separate launch succeeded: verifier-01 PID 29108, start 14:02:54 PST,
  deadline 19:02:54, two 3600-second fuzz rounds with 16 cables requested.
  Next: inspect actual Verifier activation, 16/16 leases, restart and teardown;
  preserve failures before retry. Schedule remains enabled through minimum
  December 24 11:00 PST; no recovery attempts used.

- December 21 11:02 PST scheduled review: launcher 59596 and sampler 33724
  alive; AR-DriverTest running. Preserved live CSV, state, host load and
  watcher log under `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-1102`.
  CSV reaches 1429.21 guest minutes, with 580704 tagged bytes and 154 live
  allocations, unchanged. State remains in the 1440-minute measurement,
  crashed=false; heartbeats through 10:52 show unchanged startup lag.
  Latest host sample: 2% other CPU, 9760 MB available; disk free 80.5 GiB.
  Left healthy P1 untouched; no recovery attempts used. This is interim
  VCAB-28 rehearsal evidence only. Next: harvest measurement and successful
  teardown before launching verifier-01 at the next continuation. Schedule
  stays enabled; minimum campaign end remains December 24 11:00 PST.

- December 21 08:02 PST scheduled review: launcher 59596 and sampler 33724
  alive; AR-DriverTest running. Fresh pool CSV reaches 1248.75 guest minutes;
  tag components total 580704 bytes and 154 live allocations, unchanged.
  State remains in the 1440-minute measurement, crashed=false. Watcher
  heartbeats through 07:52 show unchanged startup lag and no reset. Latest
  host sample: 2% other CPU, 10147 MB available; disk free 80.8 GiB.
  Raw CSV, state, host load and watcher log preserved under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-0802`.
  Left healthy P1 untouched; no recovery attempts used. Interim VCAB-28
  rehearsal evidence only. Next: harvest completed measurement and teardown
  before launching P2; expected measurement end around 11:14 PST, so a review
  before that must leave it running. Schedule remains enabled; minimum end
  remains December 24 11:00 PST.

- December 21 05:02 PST scheduled review: launcher 59596 and sampler 33724
  alive; AR-DriverTest running. Fresh pool CSV reaches 1068.8 guest minutes,
  with tag components totaling 580704 bytes and 154 live allocations, unchanged.
  State remains in the 1440-minute measurement, crashed=false. Watcher
  heartbeats through 04:52 show unchanged startup lag and no reset.
  Raw CSV, state, host load and watcher log preserved under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-0502`.
  Left healthy P1 untouched; no recovery attempts used. Interim VCAB-28
  rehearsal evidence only. Next: inspect continued progress, then harvest
  completed measurement and teardown before launching P2. Schedule remains
  enabled; minimum campaign end remains December 24 11:00 PST.

- December 21 02:02 PST scheduled review: launcher 59596 and sampler 33724
  alive; AR-DriverTest running. Fresh pool CSV reaches 888.62 guest minutes,
  with tag components totaling 580704 bytes and 154 live allocations, unchanged.
  Guest state remains in the 1440-minute measurement, crashed=false. Watcher
  heartbeats through 01:52 show unchanged startup lag and no reset. Latest
  host sample: 2% other CPU, 10191 MB available; disk free 81.2 GiB.
  Preserved CSV, state, host load and watcher log under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-0202`.
  Interim VCAB-28 rehearsal evidence only. Left healthy P1 untouched; no
  recovery attempts used. Next: inspect progress at the next scheduled review,
  then harvest completed measurement and teardown before launching P2.
  Schedule remains enabled; campaign minimum end remains December 24 11:00 PST.

- December 20 11:00-11:04 PST: prerequisites inspected; existing package hash
  matches December 5. Deadline regression suite: 28/28 PASS on Windows
  PowerShell 5.1, including five new deadline cases. Local schedule saved.
- Manifest: 79/79 files verified. PowerShell launcher parse passed; documentation
  acceptance passed (378 Markdown files, 2237 links), `git diff --check` passed.
- Stock preflight refused solely because WSL is running. Applied the existing
  November 26 WSL-on decision, not a new waiver: library measurement with the
  stricter 14,500 MB free threshold was Idle (mean other CPU 8%, peak 14%,
  least available 17,696 MB). Keep live load evidence throughout.
- P1 launcher PID 59596, sampler PID 33724; began December 20 11:03:32 PST,
  absolute deadline December 21 14:03:32 PST. Watcher restored `04-signed-in`
  and started AR-DriverTest headless successfully. Raw watcher log:
  `C:\VMs\ar-share\results-20261220-1103-pool\host.log`.
- Next: verify guest installation and live pool samples before leaving P1
  unattended; next scheduled review December 20 14:01 PST.
- 11:06 PST: guest runner PID 7992 launched by ArAdmin; live state confirms
  current step `pool: install`, no crash, sampler PASS (8 rows and growing).
  Host has about 9 GiB free after VM boot, low non-VM CPU. Existing pool CSV
  is still dated December 5 at this point: do not mistake it for new evidence.
  `powercfg /requests` inspection requires elevation and was not available;
  the launcher's successful execution-request return is the available awake
  evidence, not a power-policy audit.
- 11:08 PST: installation PASS (four endpoints, idempotent); status PASS
  (installed, protocol 1.2, driver 0.2.9.0). Guest is in its planned five-minute
  settling step. `round2-support.tests.ps1` PASS, including planned-restart
  window persistence. Host test transcripts retained in
  `C:\VMs\ar-share\vacation-20261220\d3v-tests.txt` and
  `round2-support-tests.txt`.
- 11:11 PST: exercised the actual launcher a second time with a distinct
  probe name while P1 runs: refused with exit 1 before creating any phase
  directory (`duplicate-guard.txt`). Original runner remains untouched.
- 11:13 PST: **P1 measurement running**, current step `pool: driver pool tags
  for 1440 min (A8, VCAB-28)`. Quiet-guest setup PASS; loaded image identity
  PASS (Running, F451276250D9); enabling 16 cables PASS (reported count 16).
  First fresh pool sample copied to the share at 11:13:32 (December 20).
  First three rows: tag bytes 580704 (567 KiB), 154 live allocations, flat;
  this is startup evidence only, not the 24-hour result.
  Do not interrupt this run at scheduled reviews. Expected measurement end
  December 21 around 11:14 PST, then teardown/archive; hard deadline 14:03.
  Next action: inspect growing live CSV/state at the 14:01 scheduled review,
  leave healthy P1 running, and harvest its archive before launching P2.
- 14:02 PST scheduled review: P1 remains healthy; launcher 59596 and sampler
  33724 alive, AR-DriverTest running. Fresh CSV reaches 168.38 guest minutes;
  tagged bytes remain 580704 and live allocations 154 (same as startup).
  Guest state still measures pool, crashed=false. Watcher heartbeats continue
  through 13:51 with no reset; logged startup catch-up lag is unchanged.
  Latest host samples show 2% other CPU and about 10 GiB available; disk has
  83.9 GiB free. Preserved review copies of CSV, state, host load and watcher
  log under `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-1402`.
  These are interim observations, not a completed VCAB-28 pass. Left the run
  untouched; next review checks continued progress, then harvest after the
  December 21 measurement/teardown before P2. No recovery attempts used.
- 17:02 PST scheduled review: launcher 59596 and sampler 33724 remain alive;
  AR-DriverTest is running. Live pool CSV advances to 348.78 guest minutes;
  latest tag components total 580704 bytes and 154 allocations, unchanged.
  State remains in the 1440-minute measurement, crashed=false. Heartbeats
  continue through 16:51 with unchanged startup lag and no reset. Latest host
  sample: 2% other CPU, 10176 MB available; disk free about 83.7 GiB.
  Raw CSV, state, host load and watcher log preserved under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-1702`.
  This is interim VCAB-28 rehearsal evidence only. Left healthy P1 untouched;
  next review checks progress, then harvest completed teardown before P2.
  No recovery attempts used; schedule remains enabled.
- 23:02 PST scheduled review: launcher 59596 and sampler 33724 alive;
  AR-DriverTest running. Fresh pool CSV reaches 709.28 guest minutes;
  tag components total 580704 bytes and 154 allocations, unchanged.
  Guest state remains in the 1440-minute measurement, crashed=false.
  Watcher heartbeats through 22:51 show unchanged startup lag and no reset.
  Latest host sample: 2% other CPU, 10175 MB available; disk free 83.4 GiB.
  Raw CSV, state, host load and watcher log preserved under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-2302`.
  Left healthy P1 untouched; no recovery attempts used. This is interim
  VCAB-28 rehearsal evidence, not a completed pass. Next: check progress
  at the next scheduled review, harvest completed measurement and teardown
  before starting P2. Schedule remains enabled.
- 20:02 PST scheduled review: launcher 59596 and sampler 33724 alive;
  AR-DriverTest running. Live CSV reaches 529.02 guest minutes, with tag
  components still totaling 580704 bytes and 154 live allocations. Guest
  state remains in the 1440-minute pool measurement, crashed=false. Watcher
  heartbeats through 19:51 show unchanged startup lag and no reset. Latest
  host sample: 2% other CPU, 10087 MB available; disk free 83.6 GiB.
  Preserved CSV, state, host load and watcher log under
  `C:\VMs\ar-share\vacation-20261220\pool-24h-01\review-2002`.
  Interim rehearsal evidence only; no completed VCAB-28 verdict. Left healthy
  P1 untouched, no recovery attempts used. Next: inspect continued progress
  at the next scheduled review; harvest measurement and teardown before P2.

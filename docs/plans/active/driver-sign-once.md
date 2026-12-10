# Plan: one driver, signed once, built to last

Status: **accepted 2026-11-25**; the owner answered decisions 1, 2, 4 and 5 (section 4). No
driver source has changed. This plan extends the archived
[virtual cable plan](../archived/2026-11-24-virtual-cable.md); owner-run tasks stay in
[human-gated tasks](human-gated-tasks.md) (D1-D6, B1) and are cited by ID.

## 1. Objective

Enter signing (OSSign, earliest **2027-03-05**, [B1](human-gated-tasks.md#b1-signing-certificate-identity-and-key-storage))
with a driver we do not expect to change: more cables, the best performance we can
prove, and a stated statistical certainty about long running. All kernel changes go
into **one** release candidate, **0.3.0**, because any edit restarts Stage A anyway.

Requirements: VCAB-01/02/05/20-30, VDEV-01/04/07/09/10/12, SEC-08, NFR-02/16,
ENG-02/04. Design: [spec 17](../../spec/17-virtual-cable.md).

## 2. Where we really stand

| Belief | Evidence on 2026-11-25 |
| --- | --- |
| "Faster than VB-Cable" | **Indicative only.** VM, r11, older driver, default periods, few clean starts: 38.6 ms against 54.6 ms median ([r9-r11](evidence/2026-10-10-m03-cable-latency-preparation.md)). AudioRouter was not slower even with a route in the path. Low-latency periods had no clean start. Never measured on 0.2.5, never on real hardware. The VCAB-25 low-latency target is 20 ms p95. |
| "Over 8 hours of driver tests overnight" | **Not yet.** The 8-hour soak (C3) tests the *app* on VB-Cable, and is open. The longest tagged driver memory run is 60 min (pass). The eight-cable run is 30 min with 4 unexplained events ([gap analysis](evidence/2026-11-21-virtual-cable-stage-a-0.2.5-gap-analysis.md)). The 24 h pool run (VCAB-28) has not been done. |
| "More cables cost nothing" | Money: none. Engineering: a new RC, memory, tests (section 5, W2). |
| "0.2.5 is nearly done" | Stage A is **not passed**: Verifier freeze (D2), frame-clock A/B (D3), helper exit 5 when updating or removing under a live route. |

The VM cannot prove timing: the guest ran at about 70 % of real time with eight
cables and freezes under host load. This is the largest risk to "sign once",
and decision 2 below accepts it for now.

## 3. Principles

1. **Raise ceilings now, choose values later.** A fixed limit that costs only static
   tables is set generously; a value that might need tuning is read from the registry
   within a fixed range. The app then changes without a new signature.
2. **Freeze behavior, not ambition.** A kernel change is accepted only for a defect, a
   limit that cannot be raised later, or a measured gain. No speculative features.
3. **Every claim has a number and a confidence bound** (section 6).
4. **No unexplained event.** A failure is fixed, or attributed by trace, or it blocks signing.
5. One change per commit, with host tests; one revert must be enough to drop it.

## 4. Owner decisions

| # | Decision | Recommendation |
| --- | --- | --- |
| 1 | Maximum cables | **Decided 2026-11-25: 16** (A-P), default 2. Same one-letter bus ID; final for this driver. |
| 2 | Real hardware **before** signing | **Decided 2026-11-25: use the VM for now**, so an agent can run the long tests. No test PC is bought. Consequence: timing results before signing are indicative (section 6). Ask again at the January 24 freeze, with the campaign data so far; a test PC stays the only way to get binding timing before signing. |
| 3 | Frame-clock change (D3) | Decide from a quiet, repeated A/B; on a tie, keep the simpler arithmetic with the better host proof. |
| 4 | Update or removal while audio plays asks for a restart (exit 5) | **Decided 2026-12-02: accept exit 5.** The VM showed that only an open WASAPI stream needs the restart: `audiodg.exe` vetoes the removal (Kernel-PnP 225), which no driver can avoid. With no client, or with an AudioRouter route alone, removal needs none ([evidence](evidence/2026-12-02-driver-matrix-and-route-layout.md)). The app and uninstaller show exit 5 as "restart to finish". Live update with a client is still to be retested. |
| 5 | Freeze date | **Decided 2026-11-25: 2027-01-24.** Features not ready by then are dropped. |
| 6 | Driver update while AudioRouter's own cable routes play | **Decided 2026-12-03: the app ends its cable routes before an update and restarts them afterwards.** An open bridge handle makes the update ask for a restart; ending the routes first avoids it ([evidence](evidence/2026-12-03-driver-update-attribution.md)). |

## 5. Work packages

Order: W0 and W1 start now; W2-W4 host work runs in parallel, but **no driver source
changes before W0 is approved and D2 has an answer**.

### W0. Irreversibility inventory (agent, host, no VM)

Result: [inventory](driver-irreversibility-inventory.md), approved 2026-11-25. Driver edits still wait for D2.

List every compile-time or wire-level limit, with cost now, cost later, who may want
more, and a recommendation. Start from:

| Item | Today | Initial view |
| --- | --- | --- |
| Cables / lease slots | 8 / 16 | 16 / 32 |
| Cable bus ID | one letter, exactly 7 characters | keep |
| Channels | 8 | keep; 16 multiplies payload and tests |
| Rates, formats | 44.1/48/96 kHz; 16/24/32-bit, float | **decide 88.2, 176.4 and 192 kHz**: cheap to list, but each adds tests |
| Frames per quantum | 4096 | keep |
| Render queue | up to 8 blocks, shared slot of 1 block | decide, see W3 |
| Capture queue | 2 blocks | **decide**: 10 ms at 96 kHz is the thinnest margin ([deferred study](../future/virtual-cable-queue-depth.md)); its trigger "a kernel change for another reason" is now met |
| Queue depth setting | compiled | candidate: registry value inside a compiled ceiling |
| Minimum period | 64-480 frames, default 128 | keep |
| Protocol | 1.1, OPEN flags/reserved, QUERY `Reserved[16]`, header reserved to 128 bytes | prove unknown flags are refused and that reserved space suffices for counters wanted in W5 |
| `SilenceOnStaleMs`, `DefaultPeriodFrames`, cable names | not read / reported only | confirm intended |
| Sample-code leftovers | spec 5.1 says remove; `savedata.cpp`, `micarraytopo.cpp`, `speakertopo.cpp` are still compiled | prove unreachable, then remove |
| Windows floor | 22000 (Windows 11) | keep; no Windows 10 |
| ARM64 | builds only | keep out of this signing unless you ask |

Exit: the owner marks each row, the spec records the decisions (VCAB-01, the VDEV-01
deviation, section 1 non-goals, VCAB-24 wording).

### W1. Clear the open blockers (VM, owner D1 first)

1. D2: freeze reproduction, 5 boots on an idle host. Also run the same steps with **no
   driver** as a control, so a freeze can be attributed. Analyse `guest-core.elf`
   (owned by the agent; needs a converter, not yet tried).
2. D3: frame-clock A/B, repeated with fresh restore between drivers and fewer runs per boot.
3. Exit-5 cause: which handle holds the image. Tests with no endpoint open, with a WASAPI
   client only, and with an AudioRouter route only.
4. The four unexplained eight-cable events: reproduce with the scheduler trace, or state
   plainly that only hardware can answer.

Exit: D2 clean, or a defect fixed in 0.3.0. Nothing else is built on an unexplained freeze.

### W2. More cables (kernel, app, tools)

Change together, from one source of truth:

- Driver: `AR_BRIDGE_MAX_CABLES`, the endpoint enum, `DEFINE_CABLE_PAIR` and its
  tables, the INF (generated from `tools/m03-inf-gen/cables.json`, **new GUIDs for I-P,
  A-H GUIDs and filter names unchanged**), registry range of `CableCount`.
- App: `MAX_CABLES` in `driver-helper`; `(1..=8)` in `virtual_cable_shell.rs`;
  `cable-[a-h]` in `api_output_schema.rs` (three places), `cable_routes.rs` and
  `m03_cable_session.rs`; "Cable A to Cable H" texts; UI, MCP and REST text; guides;
  `max_cables: 8` and `MaxCables == 8` tests. Use one domain constant, pinned against
  the C header by a test, and limit by `min(app maximum, QUERY MaxCables)` so an older
  driver still works.
- Scaling audit: the lease-table walks found so far in `adapter.cpp` are handle cleanup,
  OPEN and shutdown, and stream lookup is by index; confirm none is on the per-millisecond path. Idle cables must cost no timer or DPC.
- Memory: each open stream holds two 256 KiB nonpaged arrays, so 16 cables streaming
  both ways is about **16 MiB** (8 MiB today). Measure; shrink if a smaller bound is safe.

Tests: `1, 2, 8, 9, 15, 16` cables (off-by-one and letter boundaries), every letter
routes to itself and no other (crosstalk VCAB-26 over all pairs), count up and down with
apps attached, endpoint settings kept for the cables that stay, reboot, upgrade
0.2.5 to 0.3.0 and back, a device count of 17 refused, boot and device-restart time
recorded, Discord and OBS lists. The VM runs 16 at once for
stability and memory; its continuity result is indicative until Stage C.

Gate (the owner chose 16): if 16 fails the memory, boot or restart bound, report to the owner
and propose a lower number; never ship an untested one.

### W3. Best performance (measure, change, measure)

1. **Method first.** One harness, same PC, same session, interleaved order, at least 20
   fresh starts per product and mode: AudioRouter cable with a route, VB-Cable CABLE
   Input to Output, VB-Cable A/B, default and low-latency periods, idle and 80 % CPU.
   Report p50/p95/p99, jitter (p99-p1), drops, CPU and DPC time, with confidence intervals.
   Existing: `run-cable-latency-starts.ps1`, `run-cable-vbcompare.ps1`.
2. **Budget the path.** Split latency into Windows engine, driver render, bridge slot,
   app, bridge slot, driver capture, Windows engine. Publish what the driver can and
   cannot improve; Windows' shared engine is most of the remainder.
3. **Candidates** (each accepted only with a measured gain and no continuity loss):
   capture queue depth; queue ceilings configurable; a multi-block shared ring instead
   of the single slot; event-driven wake instead of the client's timing wait; 1 ms service
   tick against a period-aligned tick; per-stream timers against one shared timer at
   many cables; DPC cost per stream.
4. **Targets:** VCAB-25 p95 at most 20 ms low-latency and 40 ms default, jitter at most
   2 ms; **stretch: strictly below VB-Cable in every mode** (spec allows +5 ms); VCAB-27
   DPC below 20 us mean and 200 us max; bit-exact VCAB-20; no added distortion.

The shared ring is the biggest one-way door: it changes the wire layout, allowed for
free only before the first release. **Spike it on the host against the timing model
first**; keep the single slot if the measured benefit is under 2 ms or one extra
stall of tolerance.

### W4. Correctness and security hardening (aimed at never changing again)

- Static: CodeQL (Microsoft driver must-fix suite), Code Analysis, SDV or its
  replacement, `infverif /h`, HVCI section scan, on every driver commit in CI.
- Dynamic in the VM: standard Verifier plus IOCTL fuzz, low-resources simulation,
  systematic concurrency where supported, special pool, pool tracking, DMA checks.
- Structured IOCTL and shared-memory fuzzing with a **hostile user-mode writer** on the
  section (double fetch, sequence abuse, unmapping during use, handle close races).
- Fault injection: kill the app at every state, revoke leases, session switch, second
  user, low memory, surprise removal, sleep during streaming.
- Independent fresh-context review of the complete driver, twice: at RC and after the last fix.
- HLK audio tests in the VM where they run; record which need hardware. Attestation does not need them.
- Arithmetic proofs for time and position: 64-bit wrap, 100 days uptime, QPC extremes,
  32-bit packet wire number wrap (about 1.4 years at 10 ms packets, but about
  **66 days** at the 64-frame minimum period); host tests drive them with simulated clocks.

### W5. Stability certainty (the long-run campaign)

**Two separate tracks** in the same VM, judged differently:

| Track | Where | Examples |
| --- | --- | --- |
| Churn (load tolerant, counts) | VM, nightly | open/close leases, start/stop streams, rate, format and channel changes, count changes, app kill and restart, install/update/remove, reboot, default-device changes, Verifier fuzz |
| Time (real-time) | VM, unattended nights, host idle | 2 then 16 cables, idle and 80 % CPU, sleep/resume, device plug/unplug, game-like load |

Every run writes one JSON record: SYS hash, git commit, machine, duration, uptime,
stream-hours, host-load verdict, per-counter deltas (`UnderrunFrames`, `OverrunFrames`,
`SequenceGaps`, `NonFiniteSamples`, `FormatMismatches`, packet late/overrun), tone
discontinuities, tagged pool first/last/slope, handles, DPC max, bugchecks, verdict
(`pass`, `fail`, `invalid` with reason). An invalid run adds **zero** hours and stays visible.
A scoreboard script aggregates by SYS hash, and **any driver change resets the score**.

Build in order: (1) record schema and aggregator with tests; (2) churn runner over the
existing VM tools; (3) time runner with the continuity and latency checks; (4) nightly
schedule, one unattended batch, host preflight gate; (5) weekly owner summary.

## 6. Metrics and gates

For zero failures in *T* valid hours the 95 % upper bound on the failure rate is 3/T
(exact Poisson, `-ln 0.05 / T`). Count **machine hours**, not stream-hours, because streams
on one machine share failures.

| Gate | Required | What it proves at 95 % confidence |
| --- | --- | --- |
| G1 Churn | 10,000 lease and 10,000 stream cycles, 1,000 app kills, 300 count changes, 100 install/update/remove, 100 reboots, 0 failures | Failure below 0.03 % per lease/stream cycle, 0.3 % per kill, 1 % per count change, 3 % per install or reboot |
| G2 Verifier | 10 consecutive sessions end cleanly, 20 h fuzz total | About 26 % per session upper bound; stated honestly as weak |
| G3 Memory | 72 h at maximum cables, tagged pool slope at most 0.25 MiB/h and flat steps | VCAB-28, three times the 24 h requirement |
| G4 Continuity | Target 300 valid hours in the VM, zero unattributed glitch or counter increase, including one 72 h run and eight nights of at least 8 h | Under 1 event per 100 h |
| G5 Pause/resume | 100 VM pause/resume cycles while streaming, 0 failures | Under 3 % per cycle |
| G6 Load | G4 conditions at 80 % CPU, 24 h | VCAB-30 |
| G7 Performance | W3 targets, VB-Cable comparison on the same PC | VCAB-25/27 |
| G8 Quality | bit-exact matrix 3 rates x 1/2/8 ch x each letter, THD+N, sweep, isolation | VCAB-20-23/26 |

**VM rule for the time gates (decision 2).** An hour counts only when the host-load verdict is
idle and no audio was lost. A stall that the cable absorbed without loss stays valid (the soak records stall
intervals but runs no scheduler trace for hundreds of hours). A failure inside a measured guest-wide
stall makes that hour *invalid*, never a pass; a failure outside one is a driver failure until
explained. The scoreboard reports valid, invalid and failed hours side by side, because a high
invalid share could hide defects: **above 20 % invalid, the gate is inconclusive**.
G4, G6 and G7 may therefore end `VM-indicative`, not `passed`; DPC and absolute latency are
not claimed at all from the VM. G5 becomes pause/resume plus guest reboot cycles; real sleep
waits for Stage C. Stage C on the owner's PC with the signed package stays the binding check,
so a Stage C miss can still mean a second signing.

**Feasibility (owner schedule, 2026-11-25).** Weekdays 22:30 to 15:00 is 16.5 h, 82.5 h a week, about
412 h in the five weeks from January 24 to February 28. 300 valid hours fit if at least 73 % of that time is
valid and nothing resets the score. G1 and G2 use the weekends. The longest gap with the
evenings free is Friday 22:30 to Monday 15:00, 64.5 h, so the 72 h run **needs the owner to give up one evening**;
proposal: G3 and G4 share that single 72 h run at maximum cables. Control: [driver soak](../../operations/virtual-cable-soak.md).

**Main risk to G4.** None of the last ten recorded VM continuity runs (10-60 min, four routes, 2026-10-10 to
2026-11-12) was clean: the best were vm-correlated, most had unexplained events, and one 0.2.5 run delivered only
70 % of real time. They predate the idle-host gate and the two-route load. The first rehearsal nights on 0.2.5 decide
whether the VM can produce valid hours at all; if they cannot, decision 2 (real hardware) must be taken again
before the freeze, not after. Rehearsal hours never count for 0.3.0. If fewer hours are reached, report the bound
for those hours (100 h: under 3 per 100 h; 200 h: under 1.5).

Failure policy: first failure stops the campaign for that gate; fix, new version,
reset the score. At most two resets before re-planning, because more means the design,
not the luck, is wrong.

## 7. Schedule (targets)

| Dates | Work |
| --- | --- |
| now - Dec 7 | W0; D1; D2; W5 schema and scoreboard; W3 harness |
| Dec 7 - Dec 31 | W1 ends; W2 and W4 static work on host; W3 spikes; churn runner |
| Jan 1 - Jan 23 | 0.3.0 built (PDB kept), host and VM Stage A subset, independent review |
| **Jan 24** | **Freeze 0.3.0**; hash recorded; scoreboard starts at zero |
| Jan 24 - Feb 28 | Full Stage A, G1-G8 campaign nightly; second review |
| Mar 1 - Mar 4 | Evidence bundle, reproducible build from a clean clone, go/no-go |
| **Mar 5** | Apply to OSSign ([checklist](../future/M03-driver-signing.md#ossign-reply-2026-11-25-ticket-991393)) |

If G4 needs more hours, or a reset lands after Feb 10, the application slips; the rule is
quality first.

OSSign builds from public source, so signed bytes will differ from ours:

- build from a clean public clone with a pinned WDK/compiler, documented so a third party can repeat it;
- compare sections and imports, keep the PDB with the SYS, map every signed function to the tested source;
- run a Stage A subset on **OSSign's test build** before submission, and Stage B/C on the signed package;
- OSSign confirmed no cost for app or driver signing in the follow-up shared
  2026-12-09; arrange the exact test-build handoff before Microsoft submission.
  It generally aims to build submissions in public GitHub Actions. See the
  [recorded follow-up](../future/M03-driver-signing.md#ossign-reply-2026-11-25-ticket-991393).

## 8. Validation matrix

| Change | Host (agent) | VM (agent after D1) | Stage C, after signing | Owner |
| --- | --- | --- | --- | --- |
| W2 cables | unit, INF generator, ABI pin, UI/REST/MCP checks | enumerate, route, count, upgrade | 16-cable continuity | Discord/OBS look |
| W3 performance | timing model, sim clocks | indicative | binding | reads the table |
| W4 hardening | CodeQL, Code Analysis, model tests | Verifier, fuzz, HLK where possible | HLK rest | - |
| W5 stability | schema/aggregator tests | churn and time tracks | repeat time track | leaves PC idle at night |

Required by AGENTS.md: REST and MCP text stays true, guide pages and their videos follow
any changed control, three-theme check of the Setup cable picker, `source_combinations`
and `tool_combinations` suites run for 9-16 cables.

## 9. Risks

| Risk | Response |
| --- | --- |
| A freeze is a real driver defect | W1 first; it blocks everything |
| Bare-metal numbers arrive only after signing (accepted for now) | VM time gates, deep timing models, registry-tunable values in W0/W3, revisit at the freeze |
| The plan adds changes faster than it removes risk | Freeze date; drop, never extend |
| Verifier or NEM noise hides a defect | Control runs without the driver; host-load gate |
| OSSign declines or asks for changes | B1 fallback (own EV) reuses the same RC |
| Attestation policy changes | Ask in writing; HLK results keep WHQL open |
| More cables slow Windows audio enumeration for every user | Default stays 2; measure only, cap offered by the app |

## 10. Rollback

0.2.5 sources (`7c88895c2`) stay in Git history and buildable (tag it only if you want one). Each W2-W4 change is its own commit
and can be reverted before the freeze; after it, only defects are fixed, as 0.3.1. The
app reads the driver's QUERY `MaxCables`, so a new app keeps working with a 0.2.5 driver and its eight
cables. The reverse is not safe yet: rolling back from more than 8 cables to 0.2.5 leaves only cables A-B
(inventory row A14, open, to be settled before the freeze).
Users without the driver keep VB-Cable.

## 11. Progress and next action

2026-11-25 (host only; no VM started, no driver source changed):

- W0: [irreversibility inventory](driver-irreversibility-inventory.md) **approved by the owner as recommended (2026-11-25)**; the owner also gives up one evening for the shared G3/G4 72 h run.
- W5 step 1 and the time runner: `tools/vm/soak*.ps1`, `soak.cmd`, `prepare-soak-bundle.ps1`; bundle
  `C:\VMs\ar-share\rc-0.2.5-soak` (0.2.5, rehearsal, uncommitted scripts). `run-cable-continuity.ps1` gained
  `-RouteCount 2|4` (default 4, unchanged).
- Checks run on the host, Windows PowerShell 5.1, all pass: `soak.tests.ps1`, `soak-guest.tests.ps1` (the real loop
  with stub audio tools), `m03-cable-continuity.ps1` (202), `round2-support.tests.ps1`. The real `soak.cmd start` was
  run and correctly refused (9.9 GB free, WSL running). **Not run:** anything inside the VM.
  `tests/acceptance/m03-cable-quality.ps1` fails on this PC (`IO.Compression.ZipFile` not loaded), also without these changes.

The soak is fixed at eight cables and 2 or 4 routes; W2 must extend it to 16 before any 0.3.0 hour counts.

**W2, app side** (branch `feat/cables-16-app`, 2026-11-25, no driver source changed):

- One app maximum, `audiorouter_domain::MAX_CABLES = 16`, with `cable_bus_index`/`cable_bus_id`
  for `cable-a`..`cable-p`; a test keeps `AR_BRIDGE_MAX_CABLES` (still 8) between 8 and 16. Make it
  an equality in the driver commit.
- **Safety finding:** the 0.2.5 driver reads an out-of-range `CableCount` as 2, so writing 9 would
  silently remove cables C-H. The helper now takes the driver's capacity from the bridge QUERY
  `MaxCables` (8 when the bridge does not answer, never more). `set-cables` refuses a larger count
  before any write, and the status reports the count the driver really uses. Install and update
  wait for the new driver's QUERY before they count cables.
- `configure --name` refuses a cable beyond the driver capacity too.
- `virtualCable.status` gains `maxCables` (schema, contracts, API reference, MCP text). The Setup
  picker offers 1 to `maxCables`. The shell and the schemas accept up to 16, and spec 17 VCAB-01
  says sixteen. Section 5.1 of the spec (driver tables) changes with the driver commit.
- Checks (host, 2026-11-25): `cargo test --workspace --no-fail-fast` (all pass after the fixes;
  `siege_round` feed test failed once and passed on two reruns, unrelated), Clippy for the workspace
  and `src-tauri`, both `cargo fmt --check`, `src-tauri` cable tests, UI typecheck, format and lint,
  `VirtualCablePanel.test.tsx` (22), `e2e/virtual-cables.pw.ts` in the three themes (4), contract
  drift, docs validation, `m03-driver-vm-guards.ps1` (547).
- Not exercised: cables 9-16 on a real driver (none exists yet). The INF generator,
  `m03-inf-gen.ps1` and `m03-driver-build.ps1` still count 8 and change with the driver commit.
  A direct bridge OPEN of `cable-i` against 0.2.5 reports "driver unavailable", not "cable not
  enabled"; only the route compiler opens bridges, and it checks QUERY first.

**W2, driver** (branch `feat/driver-16-cables`, 2026-11-25; the owner asked to raise the driver
to 16 now, ahead of D2):

- `AR_BRIDGE_MAX_CABLES = 16`. Cables I-P were added to the endpoint enum, the minipair
  tables and the generated INF, with new GUIDs. A-H keep their GUIDs, filter names and endpoint
  names, and the INF diff only adds lines. `C_ASSERT`s tie the tables to the constant, and the
  domain test now requires `MAX_CABLES` to equal the header value.
- Host checks: driver unit tests pass (10,915,271 checks). The ASan variant cannot link on this PC
  (`clang_rt.asan_static_runtime_thunk` missing). `m03-inf-gen.ps1` passes (160 interfaces),
  `infverif` reports the INF valid, the domain tests pass, and the soak tests pass.
  `m03-driver-build.ps1` was already stale after `c183b09c0`. Two of its checks were repaired, and
  it still fails at a check of `adapter.cpp`, which this change did not touch.
- VM share `C:\VMs\ar-share\rc-0.2.7-r2` (commit `c6ed3b79b`) holds a test-signed driver 0.2.7
  and 0.2.8 for the upgrade step, both built from the same source. The guest `cables` step now
  goes 2 -> 8 -> 9 -> 16 -> refused 17 -> 2 and checks that the A-H endpoint IDs are kept from
  8 to 16. The 0.2.5-pinned Stage A bundle does not apply. The 16-cable soak bundle still needs
  `m00-probe.exe` from an audio-tools update.
- **Not run:** anything inside the VM. Blocked by D1.
- 16-cable soak bundle `C:\VMs\ar-share\rc-0.2.7-soak` (source `2002d7734`, driver 0.2.7.0,
  SYS `041E4EA281D3`, `cables: 16`): tools from `prepare-cable-latency-update.ps1` on base
  `rc-0.2.7-r2` (`C:\VMs\ar-share\rc-0.2.7-tools`), then `prepare-soak-bundle.ps1 -Cables 16`.
  Start it with `soak.cmd start -Bundle rc-0.2.7-soak`.

**Night run 2026-11-25 (about 10 h, owner asleep, WSL and Firefox closed).** The password
for `artest` is the guide's unattended-install value, now expired; the owner changes it at
sign-in (D1). Owner answers: the PC is needed back at 10:00, the freeze check is wanted.

| Block | Time | What | Stop rule |
| --- | --- | --- | --- |
| 0 | done before the night | D1 done by the agent (owner authorized); snapshot `04-signed-in` saved; at the signal only the host preflight | Preflight red: stop |
| 1 | about 1 h | `rc-0.2.7-r2` `vm-checks.ps1`: preflight, install, status, cables (2-8-9-16-17 refused-2), tone, update to 0.2.8, update-verify, fuzz | A failure ends driver blocks; keep evidence, go to 2 |
| 2 | about 2 h | D2 freeze reproduction on the frozen 0.2.5 (`rc-0.2.5-r7`, 5 boots, fuzz 300 s), fresh restore of `04-signed-in` | Freeze over 10 min: keep `round2-state.json`, host load and `VBox.log`, reset |
| 3 | about 1 h | D2 control: the same boots with no driver installed (W1 item 1) | Freeze here means the VM, not the driver |
| 4 | rest, until the owner's time | Soak rehearsal on 0.2.7 at 16 cables, 2 routes, fresh restore of `04-signed-in` | Rehearsal hours never count for 0.3.0 |

No host build or other load runs during blocks 2-4, so the idle verdict holds. Every block
writes its evidence under `C:\VMs\ar-share`; the morning report maps each result to
VCAB-01, VCAB-24, VCAB-30, SEC-08 and G4.

Owner: D1, then the first rehearsal night. Agent: read its records, then the churn runner.
Rollback: delete the soak files and revert `-RouteCount`; nothing else depends on them.
No pull request, purchase or driver edit is authorized here.

**What happened (2026-11-25/26).** The night did not run. The host preflight failed
because T3 Code (`T3 Code (Beta).exe`) restarts its own WSL runtime after
`wsl --shutdown`, and the agent stopped to ask instead of running with WSL on. Owner rule
since then: in an unattended run, take the degraded option, record the caveat, never
block on a question. A 3-hour window on 2026-11-26 (16:15-19:15) ran blocks 1 and 2
instead, **with WSL running** (preflight exit 2: non-VM CPU about 15 %, about 13 GB free;
the host-load sampler then showed other-process CPU mostly 0-9 %).

Block 1, `rc-0.2.7-r2` plus the `rc-0.2.7-tools` overlay, fresh restore of `04-signed-in`
(evidence: `C:\VMs\ar-share\results-20261126-1617-block1` and `results-20261126-1717-block1b`,
guest folders under `evidence\`):

| Step | Result | Notes |
| --- | --- | --- |
| preflight, install, status | PASS | driver 0.2.7.0, protocol 1.1, `maxCables` 16, 2 cables by default |
| cables | PASS, 13 checks | 2 -> 8 (16 endpoints) -> 9 -> 16 (32 endpoints, all formats); 17 refused (exit 1) and 16 kept; A-H IDs unchanged 8 -> 16; A/B unchanged 2 -> 16 -> 2; C onward gone. VCAB-01, VCAB-05 |
| tone | not run (harness) | the tool stopped before audio: "no capture consumer acknowledged the primed block; enable Listen before running". The snapshot has no Listen or recorder on Cable B; all error counters zero. Needs the Listen setting in the snapshot, not a driver change |
| update to 0.2.8, restart, update-verify | PASS (block 1b) | the first try failed only because `rc-0.2.7-r2` has no `m03_cable_format.exe`; the `rc-0.2.7-tools` overlay was not copied in. A13, VCAB-05 |
| verifier-on, fuzz 900 s, verifier-off | PASS | 8,298,935 calls, 596,608 accepted, 0 unexpected, 1,175 opens, under Driver Verifier. SEC-08, VCAB-30 |

During the fuzz the guest's clock fell behind: VirtualBox logged "TM: Giving up catch-up
attempt at a 1 342 s lag", so 900 guest seconds took about 30 host minutes, and guest
control stopped answering until the fuzz ended. The guest did not freeze and the fuzz
passed; the host script's 30-minute wait expired first. Treat long Verifier runs under NEM
as about 2x slower than wall time when setting waits.

Block 2, D2 on `rc-0.2.5-r7` (`-Session round2 -Blocks repro -FuzzSeconds 300 -ReproBoots 5`,
no `-AutoLogon` since the snapshot signs in by itself), fresh restore of `04-signed-in`,
17:28-18:14. Evidence: `C:\VMs\ar-share\results-20261126-1726-d2` (`stage-a-round2-20261126-181344.zip`,
`host.log`, `host-load.csv`, screenshots, guest CPU state).

- **All 5 boots PASS**: 0.2.5 identity D2C26DD92C00, Verifier on `audioroutervirtual.sys`, each
  300 s fuzz with no crash and no unexpected result, each 2-minute stall watch PASS, no
  bugcheck event or dump, Verifier off and removal PASS. No freeze over 10 minutes.
- Host during the run (129 samples): other-process CPU mean 2.2 % (2 samples over 20 %, max
  60 %), least available memory 7.9 GB. So, apart from WSL being on, this was a quiet host.
  The guest's own host-load check said REVIEW ("no host-load samples for this window"); it
  did not match the rows, most likely because the guest clock ran minutes behind.
- **Minute-long VM stalls happen under Verifier fuzz and recover.** In boot 1 the guest's
  screen and clock stopped at 17:37 for about 10 minutes, then the run went on and passed;
  boot 2 and later boots showed shorter frozen-screen periods (up to 7 minutes). The guest
  clock fell up to 9 minutes behind. The guest's own stall watch reported at most 7.5 s,
  because the guest clock stops too: **an in-guest stall watch cannot see a VM-level stall**;
  only the host can (screen hash, VBox `TM` catch-up lines). During the boot 1 stall the
  agent saved `debugvm info cpumguest` (vCPUs 1-2 at one RIP, 0 and 3 at another, interrupts
  enabled) and a core, `C:\VMs\ar-dump-d2-20261126.elf` (8.7 GB, not analyzed; delete when
  no longer needed).
- Reading: D2's pass rule is met except the idle-host verdict (WSL on). The earlier
  "freezes" were judged at 10-12 minutes; this run shows a stall of that length can end by
  itself, so the 2026-11-22 abort may have been one. Host-side wait rules for Verifier runs
  should be 30 minutes, not 10.

Not run in this window: block 3 (no-driver control; less needed now that D2 did not freeze),
block 4 (soak rehearsal), the tone step (needs Listen in the snapshot). Requirement IDs:
VCAB-01 and VCAB-05 (cables), A13 (update), SEC-08 and VCAB-30 (fuzz under Verifier, both
drivers), VCAB-24 stays open (stalls on NEM). Next: D3 (`-Blocks ab,pool,verifier,live`), which
needed D2 clean, in a window of at least 4 hours.

## What happened (2026-11-27 night, D3)

The owner gave a 10-hour window (00:20-10:20) with WSL on. Plan: D3, then the 16-cable soak
rehearsal (block 4). Evidence: `C:\VMs\ar-share\results-20261127-0022-d3`,
`results-20261127-0202-soak` and the D3 relaunch `results-20261127-0455-d3b`.

**A/B (frame clock, RC3 0.2.4 against 0.2.5), 00:30-00:52, fresh restore: FAIL again, now on a
quiet host** (non-VM CPU mean 2.3 %, peak 14 %, least available memory 8.2 GB). 23 of 24 tone
runs valid. Verdict line: "REGRESSED; steady: RC3 6 valid runs (median underrun 0, late 0, gap
11.15 ms); 0.2.5 6 valid runs (median underrun 1436, late 2, gap 91.8 ms) | no regression;
restarts: RC3 5 valid runs (median underrun 1920, late 1, gap 33.1 ms); 0.2.5 6 valid runs
(median underrun 2783, late 1.5, gap 216.2 ms)". So the steady shape fails and the restart shape
passes.

One confound for the owner's decision: installing 0.2.5 over RC3 returned exit 5 (restart
required) in phases 3 and 5, so those 0.2.5 tone runs started a few minutes after a reboot,
while every RC3 phase installed without one. The bad steady medians come from those runs:
phase 1 (0.2.5, no restart) had steady underruns 127 and 0, close to RC3; phases 3 and 5
(after a restart) had 4176/1355 and 7281/1517. This does not change the verdict, but a repeat
that settles every phase for the same time after install (or restarts before both drivers)
would tell a frame-clock regression from post-boot noise. Only the summary rows survive
(`round2-ab-rows.jsonl`, state JSON); the per-run tone folders were in the guest and were lost
with the next snapshot restore.

**Pool, Verifier and live update in the first launch: not judged, harness defect.** The host
watcher reset the VM at 01:27 and 02:02, during the 120-minute pool block, and then stopped
the run. Its rule counted a failed screenshot as "screen unchanged". When the guest is
quiet its display blanks, VirtualBox's `screenshotpng` then fails (E_FAIL), and 30 minutes of
failed screenshots looked like a 30-minute freeze. VBox.log shows only about 2 s of timer lag
at the first reset: the VM was running. These were not freezes; the relaunch uses a watcher
that counts a failed screenshot as no information and needs the screen, the guest's state file
on the share and a guest-control echo all to be silent for 30 minutes before a reset, and it
turns the guest display timeout off.

**Soak rehearsal (`rc-0.2.7-soak`, 16 cables, 2 routes), 02:02-04:50: a 2.6-hour VM stall.**
The chained soak started when the first D3 launch ended. Install, 16 cables and "Ready" took
7 minutes (the first attempt only timed out on the guest's 10-minute quiet wait). Segment 1
began at 02:08, and about 4 minutes later the guest stopped writing its heartbeat; `soak.ps1` recorded an
incident and reset nothing, as designed. The VM resumed by itself about 04:45: VBox.log says
"TM: Giving up catch-up attempt at a 9 276 650 145 548 ns lag" (9,277 s), and the guest
additions logged a "radical host time change" of the same size. The PC was awake the whole
time (no power events, the soak sampler wrote every 20 s), other-process CPU stayed low, and
the VirtualBox processes used a steady 4 % of host CPU. No segment finished, so the soak
produced no hours. The campaign was stopped at about 04:50 (`soak.cmd stop`; the VM did not
shut down in time and was saved, then discarded by the next restore).

Untested hypothesis for that stall: `soak.ps1` starts the VM with `--type gui`, while every
Stage A runner this week started it headless, and the headless D3 VM kept real time for an
hour in the same window. A 2.6-hour stall with the host idle is far longer than the
Verifier-fuzz stalls seen on 2026-11-26 (up to 10 minutes). Checked the same morning: the
headless VM stalls too (below), so `soak.ps1` stays as it is. VCAB-24 stays open.

**D3 relaunch (`results-20261127-0455-d3b`, `-Blocks pool,verifier,live -PoolMinutes 60`,
fresh restore, new watcher):**

- **Pool: PASS.** Driver tags (MNWR, MNTR, SyAu, AUDR) 524 KiB to 524 KiB over 60 min, growth
  0 MiB/h, live allocations 28 to 28, whole non-paged pool -1.5 MiB/h, 121 samples; host
  non-VM CPU mean 3.2 %. The pool was shortened from 120 to 60 minutes to fit the window
  (a deviation from the D3 command; a 60-minute pool had passed before). VCAB-28's 24 h run
  (D4) is still open.
- **Verifier: not judged.** Verifier was turned on and the guest restarted at 06:14. It then
  showed no sign of life for over 20 minutes (no guest-additions log, screenshots failing,
  no echo) while the VM used 12 % of host CPU. The agent read the vCPU stacks (all four in
  the kernel, System address space, in interrupt and cross-processor paths) as a boot hang
  and reset the VM at 06:40. That was premature. The guest's runner had resumed at 06:32
  (18 minutes after the restart), confirmed Verifier active and started fuzz round 1, so the
  guest was alive, though very slow to answer. VBox.log shows a timer lag of only 15 s at that
  reset, so the VM itself was executing in real time: this was not a NEM stall. Whether it
  was a slowdown under Verifier fuzz or the start of a guest hang cannot be told; the agent's
  reset cut round 1 short. After that reset, the watcher saw a 30-minute silence (a working,
  unchanged screenshot and no echo) and reset again at 07:21. VBox.log logged "Giving up
  catch-up attempt at a 1 767 309 877 686 ns lag" at that moment: the VM had not executed for
  about 29.5 minutes, a NEM stall, so that reset says nothing about the driver. The resumed runner then recorded round 1 as "the VM restarted
  during this step" and died on its own bug: `run-stage-a.ps1` called `Add-HostLoadResult`
  in the resume path 300 lines before defining it. Fixed on this branch with a test that
  any function called from top-level code is defined above the call. No bugcheck and no
  crash dump were found in any boot. Saved: stacks, vCPU state and a core
  (`C:\VMs\ar-dump-d3b-20261127.elf`, 8.1 GB, not analyzed; NMI injection to get a Windows
  dump is not supported under NEM).
- **Live update and removal under a playing route (`results-20261127-0843-d3b`, `-Blocks
  live`, fresh restore, 08:46-09:02): same as 2026-11-22.** The route was running before both
  operations and was still "running" after the update. The helper returned exit 5 (restart
  required) for both the update and the removal. After the update the driver reported 0.2.6.0,
  and after the removal no AudioRouter device was left. No bugcheck. Runner verdicts: REVIEW,
  "review item 3 NOT verified". This is the owner's decision in D3: accept "restart required"
  under a playing route, or ask for a new RC.

**Headless soak check (`results-20261127-0905-soak`, 09:05-10:05, same bundle, VM started
headless before `soak.cmd start`, session 2):** the GUI-versus-headless hypothesis is **not
supported**. The headless VM stalled too: VBox.log "TM: Giving up catch-up attempt at a
120 534 800 079 ns lag" (about 2 minutes) during segment 1. Segment 1 = `fail` ("a route or
probe ended with an error"): both route pairs exited 1 and lost about 84 % of impulses with 0
corrupted, and 92 of 104 events were VM-wide. Segment 2 = `invalid` (guest stall, vm-correlated;
84 impulses lost, 0 corrupted). Host non-VM CPU mean 1.6 % and 3.5 %. Driver pool tags were the
same in both segments (MNWR 13,312 B, SyAu 38,736 B, AUDR 272 B). The second incident ("last
heard s ago") is a harness artifact: the VM was already running, so the monitor had no
fresh-boot grace before the guest runner existed. Reading: on this PC under NEM, 20-minute
soak segments keep getting caught by VM-wide stalls, so the soak cannot collect clean hours
here. That agrees with the 2026-10-10 lesson (VCAB-24 needs native VT-x or bare metal).
The segment-1 `fail` comes from the route exiting inside a stall, so the classifier treats a
route that exited 1 during a VM-wide stall as a failure; review that rule before the real
0.3.0 soak.

Summary for D3: the A/B fails (with the post-restart confound above), pool passes, Verifier
fuzz is not judged (two fuzz rounds still needed, in a run of several hours with no other
block), and live update and removal need a restart while a client is attached.

**Verifier alone, same day 10:56-11:55 (`results-20261127-1056-verifier`, bundle `rc-0.2.5-r8` =
r7 plus the runner fix, `-Blocks verifier`, fresh restore): not judged again, a NEM stall.**
Install, quiet guest, Verifier on and active passed. About 25 minutes into fuzz round 1 the
guest went silent (screenshot working and unchanged, no echo, state unchanged). The watcher
reset it after 30 minutes, at 11:52, and VBox.log logged "Giving up catch-up attempt at a
1 773 783 773 830 ns lag" at that moment: the VM had not executed for about 29.6 minutes. Host
non-VM CPU mean 0.0 % (peak 3 %) over that window. The fixed runner then resumed correctly:
round 1 = "the VM restarted during this step", the later steps SKIP, Verifier off and removal
PASS. "No bugcheck" = FAIL with 1 unexpected-power event and 0 dumps; with no dump and a
host-side reset at 11:52 this is most likely the Kernel-Power event the reset itself causes
(the event text was not kept in the zip). Reading: under VirtualBox NEM on this PC the IOCTL
fuzz under Verifier keeps meeting VM stalls of about 30 minutes, at least as long as the
watcher's reset limit, so the Verifier rounds cannot be judged here with a 30-minute limit.
Options: a reset limit of 2-3 hours (the soak's 2.6-hour stall did recover by itself), or
Verifier on a native VT-x host or bare metal (VCAB-24's own requirement).

**A/B repeat with `-AbSameStart` (`results-20261127-1156-ab`, bundle `rc-0.2.5-r9`,
11:56-13:27): stopped after 2 of 6 phases by two restart hangs.** The new switch worked: both
drivers restarted after install and waited 180 s. Phase 1 (0.2.5) steady underruns 1027 and 0
frames (restarts: one invalid run, one 9321), phase 2 (RC3) steady 432 and 0 (restarts 5520,
2160). With the same start, the two drivers' steady runs look alike, but two phases are far
from the 4 valid runs per shape the verdict needs, so there is no verdict.

**Restart hangs, three times today, both drivers.** Twice in this run (12:49 after RC3's
install restart, 13:27 after 0.2.5's) the guest stayed on Windows' "Restarting" screen for 30
minutes while the VM executed in real time (timer lag at the reset: none and 14 ms). The vCPU
instruction pointers were identical in both, and identical (same low 21 address bits, same
kernel build) to the 06:39 stacks from the D3 relaunch. That capture was symbolized: CPU 2 inside
`HalReturnToFirmware`, the kernel's final restart call, CPUs 0 and 1 in interrupt handling, CPU 3
idle. Reading, with the caveat that the symbols are nearest exports only: Windows had finished
shutting down (drivers already stopped) and asked the virtual hardware to reset, and VirtualBox
under NEM did not do it. A host-side reset then booted normally each time. This
matches nothing in the driver, happens with RC3 too, and may explain some earlier "freezes"
that followed a restart (the 06:39 capture came after Verifier's restart in the D3 relaunch).
Harness consequence: a guest frozen on "Restarting" with no timer lag can be reset safely
after a few minutes rather than 30. VBox.log shows it plainly: a normal restart logs
VBoxService's "main     Ended." and then "Reset initiated by ACPI" about 4 s later; in both
hangs "Ended." was followed by nothing for 30 minutes. The host runner (`d3v.ps1`, below) now
resets the VM 5 minutes after an "Ended." that no reset followed, and does not count that reset
toward its stop limit.

Next action (owner, 2026-11-27 afternoon: full A/B repeat on r9 during the next night, with
enough work for about 10 hours): `C:\VMs\ar-share\night-tools\night.ps1 -End <HH:mm>` runs, in
order, the A/B with `-AbSameStart` on `rc-0.2.5-r9` (at most 3 h), the Verifier block on r9 with
a 150-minute silence limit (at most 5 h; the earlier stalls were about 30 minutes and the soak's
2.6 h stall recovered by itself), then the 16-cable soak rehearsal for what is left. Bundle
`rc-0.2.5-r9` was built from `6892adb93`, which became `37cb492c5` when this branch was rebased
onto main (same files); `rc-0.2.5-r7` still has the resume bug. Moving Verifier to native
hardware stays the fallback if the long limit still cannot judge it. The host runners are kept
in `C:\VMs\ar-share\night-tools` and copied beside each run's evidence. Owner decisions are
listed in D3 of the human-gated tasks.

Requirement IDs: VCAB-24, VCAB-25 (A/B), VCAB-28 (pool), SEC-08 and VCAB-30 (Verifier),
VDEV-09 (live update), NFR-02.

### Night of 2026-11-27/28: results

[Unattended night record](evidence/2026-11-28-unattended-driver-night.md):
equal-start six-phase A/B completed, no comparative regression (23/24 valid
tone runs); Verifier recovered from the long VM stall and both 30-minute
fuzz rounds passed, with guest host-load matching still REVIEW. The
sixteen-cable soak produced no valid hours and was paused at 07:02 under
the all-segments-unusable stop rule. Session 3 has one failed route/probe
exit and seven VM-correlated invalid completed segments, zero corruption
recorded. The 10:30 final check confirmed the VM was saved and the test
processes, host samplers and status reporter had exited. Continuity and
hardware timing gates remain open.
The failed segment was traced to both continuity tools exhausting their
recording buffers after a roughly 97-second VM-wide gap. The prior rehearsal
shows the same error after a roughly 120-second gap. See the linked record
for timestamps, archive identity and the reproduced grader result. Next,
reconcile the Verifier host/guest time windows and use an environment that
can sustain real-time audio for continuity qualification.

### 2026-11-30: protocol 1.2 host qualification (W0 A3–A5)

[Bridge ABI](../../spec/17-virtual-cable.md#52-bridge-protocol-12-multi-cable)
(VCAB-10, VCAB-21, VDEV-12). Keep the 128-byte mapping for minor 1
and use a 256-byte header for minor 2. QUERY advertises the larger
layout as `HEADER_256`. OPEN, HEARTBEAT, and CLOSE use the same minor
for a lease. The Rust controller, prepared backend routes, and the
tone harness choose the layout from QUERY before mapping audio.

Windows host checks passed: the x64 WDK build and catalog acceptance,
the C++ bridge suite (including both mapping sizes and all OPEN extension
reserved words), the Windows-audio library suite (171 passed, four ignored),
and Clippy for the control and Windows-audio crates across all targets and
features. The existing E1/E2 sample cleanup remains a separate commit.

Next, preserve any needed guest-local diagnostics from the
[interrupted Verifier rehearsal](evidence/2026-11-29-driver-continuation.md#final-multi-block-vm-result-and-cleanup)
before restoring a clean VM baseline. Exercise a 1.1 app on the new driver,
the new app on a 1.1 driver, and a 1.2 app and driver together. For each
pair, verify QUERY, OPEN, bidirectional nonzero audio, HEARTBEAT, and CLOSE.
On 1.2, verify the reserved header area starts zero and stays clear of PCM.
Driver install, live audio, Verifier, signing, and soak remain open.
Rollback is a single A3–A5 revert. Retest the restored 1.1 app and driver pair.

### 2026-12-01: protocol 1.2 on the VM (driver 0.2.9.0)

[Night record](../archived/2026-12-01-driver-night.md). Results:

- **Pairings:** all three pairs passed on compatibility. Each opened its
  leases, carried a nonzero tone both ways, closed, and re-opened.
  - New app with the 1.1 driver used the 128-byte layout.
  - 1.2 app with the 1.2 driver used 256 bytes, and the reserved bytes
    stayed zero at OPEN and before CLOSE.
  - The old app ran unchanged on the new driver.
- **Verifier repro:** 4 × 600 s IOCTL fuzz passed, covering both minors.
- **Pool:** 628 minutes passed at 0 MiB/h.
- **Not yet shown:**
  - zero stream counters (NEM gives about 650k underrun frames even on
    0.2.5);
  - two full 30-minute Verifier rounds;
  - live product-route audio on 1.2;
  - 16 cables.

The fuzzer now handles minor 2 (`659029f7d`). VM timing remains
indicative, and signing and the hardware gates remain open.

### 2026-12-01/02: product route on 1.2, 16 cables, removal attribution

[Execution record](driver-night-2026-12-01.md),
[evidence](evidence/2026-12-02-driver-matrix-and-route-layout.md). Driver
0.2.9.0 (SYS `F4512762…`), unchanged.

- **Defect fixed (`e58e7e79a`).** On a protocol 1.2 driver, the product
  cable route reopened its mapping files with the 128-byte layout. It read
  render audio 128 bytes early and wrote capture PCM into the reserved
  header area. After the fix, every route keeps the 256-byte layout and the
  reserved area stays zero; one A→B minute had no glitch on the VM. No user
  was affected, since no released driver speaks 1.2.
- **16 cables on 1.2:** the cables step passed. Leases on `cable-i` and
  `cable-p`, and a product route O→P, used 256 bytes with the reserved area
  zero. A count change issued within a second of another once needed a
  restart; give the Setup panel a settle time (app follow-up).
- **W1 item 3 / decision 4:** removal needs a restart only while a WASAPI
  stream is open. `audiodg.exe` vetoes it (Kernel-PnP 225). With no client,
  or with a product route holding only bridge leases, removal finished
  without a restart, and the route reported the lost driver plainly.
  The owner accepted exit 5 under decision 4 on 2026-12-02.
- **Verifier on 1.2: PASS.** Two full 30-minute IOCTL fuzz rounds under
  Driver Verifier, a restart under Verifier, no bugcheck or dump.
- **Pool with 16 cables: PASS.** 593 guest minutes, 1,175 samples: driver
  tags 567 KiB to 567 KiB (0 MiB/h), 154 live allocations throughout, whole
  non-paged pool 0.055 MiB/h. VCAB-28's 24 h and G3's 72 h runs stay open.
- **App fix (`c1348705f`, `c4494c2d2`):** the Setup panel and the NSIS
  uninstaller reported the helper's exit 5 (applied, restart required) as a
  failure. They now ask for a restart. Unit-tested only; not run from a
  built shell with the driver installed.
- Settle time between count changes: deferred; one observation, cause not
  attributed.

Next action: review the PR for branch `driver/vm-20261201` (decision 4 was
accepted 2026-12-02). Then, on the VM: a live update (not removal) with a WASAPI
client, which needs a second driver build; and the 24 h pool (VCAB-28).

### 2026-12-02/03: update attribution, Verifier on 16 cables

[Execution record](driver-night-2026-12-02.md),
[evidence](evidence/2026-12-03-driver-update-attribution.md). Drivers 0.2.9.0
updated to 0.2.10.0 (same source, test-signed 2026-12-02).

- **Update while an app plays:** exit 5 with an `audiodg.exe` veto, as for
  removal; decision 4 covers it. With no client, exit 0.
- **Update under an AudioRouter cable route:** exit 5 with no veto. Any
  open handle on the bridge control device causes it (a bare handle: 5;
  the route ended first: 0); a removal under the same route needs none.
  Owner decision 6 (2026-12-03): the app ends its cable routes before an
  update and restarts them afterwards.
- **Verifier, 2 × 30 min with 16 cables: PASS.** The fuzzer now leases
  every enabled cable (`--cables`, `6c4329c59`); before, only Cable A.
- Pool with 16 cables: not run (NEM stall right after the restore).

Next action: check `set-cables` and `configure` with an open bridge handle
on the VM, then end and restart cable routes around the helper in the app
(decision 6); then the 24 h pool (VCAB-28).

### 2026-12-03: decision 6 implemented (branch `fix/cable-maintenance-window`)

- `set-cables` and `configure` with an open bridge handle or a playing
  route: exit 0 (no restart), but a playing route was cut.
- App: the shell opens a backend cable maintenance window
  (`virtualCable.beginMaintenance` / `endMaintenance`, desktop window
  only) around update, repair, cable count, low latency and remove.
- VM, with the product route running (no audio fed into it): update
  0.2.9 → 0.2.10 gave **exit 0**, the route reopened on 0.2.10, and a
  tone then crossed A→B on it. Count and low latency resumed the route
  (low latency at block 128). Remove stopped it. The r10 rerun kept the
  backend servicing and reading status during each command: nothing
  reopened the bridge or reached the driver.
- Pools on 16 cables, 75 min and 201 min: PASS (driver tags 567 KiB flat).

Evidence: [cable maintenance](evidence/2026-12-03-cable-maintenance.md).

Next action: owner review and PR approval for the branch; then the 24 h
pool (VCAB-28).

### Night of 2026-12-03/04: long 16-cable pools (VCAB-28, indicative)

- Pool 1: 309 minutes with the driver tags flat (567 KiB, 154 live
  allocations), then a VM-wide NEM stall (timer lag about 32 minutes, host
  idle) ended it before its teardown steps.
- Pool 2: 170 minutes, every step PASS, driver tags flat, 0.177 MiB/h for
  the whole non-paged pool.
- The 0.2.9.0 image has now held its tagged pool flat for 755 minutes in
  four runs; none is 24 continuous hours.

Evidence: [night pool](evidence/2026-12-04-night-pool.md).

The stall matches open VirtualBox bug #1003 (NEM on Windows: the timer
vCPU runs guest code without exits, so no timer fires). The watcher now
kicks a silent VM with a pause and resume (`-KickMinutes`), rides through
a stall that VirtualBox marks with a large timer catch-up (`-StallMinutes`),
and retries a failed boot (`-BootTries`). See the evidence file.

Next action: owner review of branch `vm/ride-through-stalls`, then VCAB-28's
24 h pool with `-KickMinutes 3 -StallMinutes 120` in a window of about 25
hours with the PC otherwise idle. Bare metal is not available (owner,
2026-12-04).

### Night of 2026-12-04/05: 600-minute pool, first run with the kick

- `vm/ride-through-stalls` merged (#231). Before the run, the kick's
  resume gained a state check and retries (`52c89cfa5`); the kick commands
  were checked by hand on AR-DriverTest.
- Pool, 600 minutes on 16 cables: **PASS, every step**, driver tags 567 KiB
  flat, 154 live allocations, whole pool −0.015 MiB/h. The 0.2.9.0 image
  now has 1,355 flat minutes in five runs, none 24 hours.
- The VM never went silent and VBox.log has no timer catch-up, so the kick
  did not fire; it still has to meet a real stall.

Evidence: [600-minute pool](evidence/2026-12-05-night-pool.md),
[night record](driver-night-2026-12-04.md).

Next action: VCAB-28's 24 h pool with `-KickMinutes 3 -StallMinutes 120`
in an owner-chosen window of about 25 hours with the PC otherwise idle.

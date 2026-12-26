# Cable quality and continuity tests in the next VM window

Status: future work, planned 2026-12-26. Running it needs the owner to hand
over the PC again. It is not authorized by this file.

## Why

The 2026-12-20 to 2026-12-26 campaign covered memory (VCAB-28), Verifier
(SEC-08) and the lifecycle matrix. The quality and continuity requirements
were not run, because the time went to the verifier-02 crash work.

| Requirement | Stage A session | What NEM allows |
| --- | --- | --- |
| VCAB-20 float32 bit-exact (44.1/48/96 kHz × 1/2/8 ch, silence → zero) | `quality` (A16, about 30 min) | Fully judged: bit-exactness does not depend on timing |
| VCAB-21 integer formats (PCM16/24/32, ≤ 1 LSB, no wrap) | `quality` | Fully judged |
| VCAB-26 isolation (≤ −140 dBFS, all 56 ordered pairs of 8 cables) | `eight` (A15, about 45 min) | Fully judged |
| VCAB-24 no glitches, 8 cables for 1 h | `audio` (A4–A7) plus the continuity harness | Recorded as `VM` (owner decision 2026-10-13); needs a rig off NEM ([SEC-08 plan](sec-08-qualification-off-nem.md)) |
| VCAB-30 stable under load | the continuity harness with CPU stress | The same as VCAB-24 |

Driver 0.2.9.0 last ran these sessions in November on older bundles. This
window repeats them on r10 (the bundle every campaign result used).

## Tasks

1. **Harness gap (host only, no VM).** `tools/vm/d3v.ps1` hard-codes
   `-Session round2` (line 241), so the unattended watcher cannot run
   `quality`, `eight` or `audio`.
   - Add a `-Session` parameter with the default `round2`, and pass it
     through `vacation-phase.ps1`.
   - Add a regression to `d3v.tests.ps1` showing that the default command
     line is unchanged.
   - Check that bundle r10 carries the session scripts
     (`run-cable-bitexact.ps1`, `run-cable-thdn.ps1`, `run-cable-sweep.ps1`,
     `cable-quality-metrics.ps1`, `run-cable-isolation-matrix.ps1`) at the
     source commit in its MANIFEST.
2. **Short qualification (about 40 min of VM time):** `vacation-phase.ps1
   -Name quality-01 -Session quality -Minutes 90` at 4 vCPUs.
   - It must produce a parsed result row for every format and rate, not
     only a zip.
   - If any row is missing or blank, fix the harness before going further.
     Do not feed hours into a harness whose short run produced no valid data.
3. **Gate runs, in this order:**
   - `quality-02`;
   - `eight-01` (`-Session eight -Minutes 120`);
   - `audio-01` (`-Session audio -Minutes 150`, VCAB-24 recorded as `VM`);
   - then one replicate of `quality` and `eight`.
   - Use 4 vCPUs. If a NEM wedge (a vCPU at `KiPageFault+0` with IF=0)
     stops a run, rerun it once at `-Cpus 1` and label it reduced coverage.
     That is at most two recovery attempts per gate.
4. Pass rules, written before any result:
   - every PASS/FAIL row in A15 and A16 must be PASS;
   - `VM`, `N/A` and `INFO` rows are recorded, not counted;
   - a FAIL stops that gate. Preserve its WAVs and state, then investigate
     before any retry.
5. Record each result with hashes, as for the campaign. Keep WAVs bounded
   (the disk floor is 20 GiB).

## Time

About 7 h unattended for tasks 2 to 3, plus the host-only change.

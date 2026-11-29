# C1 CABLE-A continuity — isolated repeat (2026-11-28)

Task: [human-gated tasks, C1](../human-gated-tasks.md#c1-cable-a-continuity),
plan [code-review fixes](../code-review-fixes.md), audit and prepared
instrumentation [C1/C2/G8 preparation](2026-11-27-live-audio-reliability-gates.md).
Requirement IDs: ARCH-08, CAP-04, NFR-03.

Status: **passed on the measured signal for one window.** Six 20 s runs (three
`gain`, three ten-tool) completed 2026-11-29T01:30:55Z–01:33:10Z with the
owner's confirmed quiet window, a read-only preflight before each run, zero
routed glitches and a clean reference. One deviation is recorded: an
`audiorouter-shell` (PID 48608, from the integrate-next-app-c worktree), launched
by the concurrently running attended frontend qualification, was up but held no
session on the tested endpoints (section 4). Details, caveats and logs are in
sections 3–5. No driver, owner-app, database or profile change was made by this
task, and no PR or publication was started.

## 1. Prerequisites checked before the window

| Item | Result |
| --- | --- |
| Branch / commit | `t3/cable-a-continuity-repeat` at `caf2f8b75`, identical to `origin/main` (0 commits either way after `git fetch origin`) |
| Harness | `cargo test -p audiorouter-transport --test live_audio_continuity --release --locked --no-run` passed in 54.8 s (`CARGO_BUILD_JOBS=4`); executable `target/release/deps/live_audio_continuity-18ab35349cb7f89b.exe` |
| Instrumentation present | `capture position: ... gaps ... SILENT-flagged packets` and `output underruns during measurement: N (start, end)` print sites exist in `crates/transport/tests/live_audio_continuity.rs`; the read-only preflight test `live::live_continuity_endpoints_are_unused_preflight` exists |
| Read-only device inventory | `cargo run -p audiorouter-cli --locked -- devices list --json` resolved all four runbook endpoints |
| AudioRouter running | none (no `audiorouter*` process) |
| Other audio apps | At check time and through the run window: Discord (7 processes), `ms-teams` (2), `EdgeGameAssist`, `GameSDK`; no VirtualBox process. None held a session on the four endpoints at any preflight (section 4 caveats). Three long-lived `node` processes (started 2026-11-26 12:20) were present |
| Sibling threads | "App-only candidate with #208" and "Attended frontend qualification" were running; both were asked not to launch AudioRouter, Play, or frontend audio during the window. The attended frontend qualification launched `audiorouter-shell` PID 48608 at 01:29:02Z; it held no endpoint session (section 4). It was stopped at ~01:42Z, after the window closed |

### The four endpoints (explicit runbook IDs, unchanged)

| Role | ID | Device | Format |
| --- | --- | --- | --- |
| Tone render | `{0.0.0.00000000}.{71f96f14-94c1-4189-b9b9-df8c960db8f2}` | CABLE Input (VB-Audio Virtual Cable), render | 2 ch, 48 000 Hz, float32, 32 bit |
| Route capture | `{0.0.1.00000000}.{06268191-5f8c-42ed-827e-d3c7a19637ed}` | CABLE Output (VB-Audio Virtual Cable), capture | 2 ch, 48 000 Hz |
| Route render | `{0.0.0.00000000}.{03498a2a-ef6a-4dd4-b9ba-72e22f567d7a}` | CABLE-A Input (VB-Audio Virtual Cable A), render | 2 ch, 48 000 Hz, 10 ms default period |
| Result capture | `{0.0.1.00000000}.{ef18e30a-69c9-4299-bae2-1a2452fb8e4f}` | CABLE-A Output (VB-Audio Virtual Cable A), capture | 2 ch, 48 000 Hz |

CABLE-A Output carries the Windows default roles `console, multimedia,
communications`. Any process that opens the default capture — a call client, a
browser tab, a recorder — holds a session on it and breaks isolation. This is
why the preflight is repeated before every run and why the run waits for the
owner's confirmation.

## 2. Read-only preflight snapshot (not a quiet-window proof)

Run at 2026-11-28 (local), `AUDIOROUTER_CONTINUITY_PREFLIGHT=1`, release
harness, no stream opened:

```text
{0.0.0.00000000}.{71f96f14-94c1-4189-b9b9-df8c960db8f2}: 0 active session(s)
{0.0.1.00000000}.{06268191-5f8c-42ed-827e-d3c7a19637ed}: 0 active session(s)
{0.0.0.00000000}.{03498a2a-ef6a-4dd4-b9ba-72e22f567d7a}: 0 active session(s)
{0.0.1.00000000}.{ef18e30a-69c9-4299-bae2-1a2452fb8e4f}: 0 active session(s)
test live::live_continuity_endpoints_are_unused_preflight ... ok
```

A snapshot with no active session does not prove the cable will stay unused: a
call client can open the default capture at any moment. The run still requires
the owner's quiet-window confirmation and a fresh preflight immediately before
each of the six runs.

## 3. Runs performed (six, 20 s each)

Clear every unrelated `AUDIOROUTER_*` continuity variable in the test process.
Keep the in-memory plane and the disposable private pipe the harness uses; do
not point at the owner's session database, shell or pipe.

1. `gain` ×3
2. `gain,parametricEq,graphicEq,bassTreble,dehum,compressor,gate,limiter,delay,meter` ×3

Pass: three of three per chain, zero routed glitches and zero silent runs, with
a clean reference. Read a failure from the new lines first: capture
position gaps or `SILENT`-flagged packets are capture side; a contiguous capture
with a silent run and `output underruns during measurement: 0` points at the
route or device engine; a positive underrun delta points at the output pump.
Preserve reference and routed glitch counts, silent-run durations, queue depth,
capture packet flags, underrun delta, host load and UTC timestamps.

## 4. Results

Owner confirmed the cables free for 15 minutes at 2026-11-29T01:30Z. Every run
used the release harness binary above
(SHA-256 `29D58E8744E81E8424F161DB4225DE6C5968322C00DF0A6A481247F3C3D8ACA8`,
built 2026-11-29T01:22Z from `caf2f8b75`), the in-memory control plane and a
pipe named `\\.\pipe\audiorouter-continuity-<pid>`. The read-only preflight ran
seven times (session start and before each run) and reported 0 active sessions
on all four endpoints each time. Logs:
[2026-11-28 live continuity](2026-11-28-live-continuity/) (14 files; one
`<run>.preflight.log` per preflight and one `<run>.log` per run).

| Run | Chain | UTC start | Reference | Routed result | Capture position | Underruns in window | Audio service |
| --- | --- | --- | --- | --- | --- | --- | --- |
| gain-1 | `gain` | 01:30:55Z | 0 glitches, 0 silent, 0 flags | 0, 0, 0 | contiguous | 0 (1→1) | lateGaps 0, maxGap 3.036 ms, maxima wait 3.021 / dispatch 0.790 / pump 0.254 ms |
| gain-2 | `gain` | 01:31:18Z | 0, 0, 0 | 0, 0, 0 | contiguous | 0 (0→0) | lateGaps 0, maxGap 2.609 ms, maxima wait 2.591 / dispatch 1.412 / pump 0.250 ms |
| gain-3 | `gain` | 01:31:40Z | 0, 0, 0 | 0, 0, 0 | contiguous | 0 (1→1) | lateGaps 0, maxGap 2.208 ms, maxima wait 2.183 / dispatch 0.659 / pump 0.147 ms |
| chain-1 | ten tools | 01:32:03Z | 0, 0, 0 | 0, 0, 0 | contiguous | 0 (1→1) | lateGaps 0, maxGap 3.027 ms, maxima wait 3.019 / dispatch 0.644 / pump 0.531 ms |
| chain-2 | ten tools | 01:32:26Z | 0, 0, 0 | 0, 0, 0 | contiguous | 0 (1→1) | lateGaps 0, maxGap 3.014 ms, maxima wait 3.007 / dispatch 0.699 / pump 0.322 ms |
| chain-3 | ten tools | 01:32:48Z | 0, 0, 0 | 0, 0, 0 | contiguous | 0 (1→1) | lateGaps 0, maxGap 2.256 ms, maxima wait 2.173 / dispatch 0.665 / pump 0.342 ms |

All six runs analysed 20.0 s per recording, peak 0.0500 on both the reference
and the routed result, zero `SILENT`-flagged packets, zero
`DATA_DISCONTINUITY` flags, `pumpErrors` 0, and `test result: ok`.

Recorded per-second fields: output queue depth stayed between 18.6 and 31.3 ms
(the runbook's earlier 10 ms CABLE-A cushion; the harness pumps a slightly
deeper queue on this cable); `submittedQuanta` advanced ~375–387 per second;
`outputUnderruns` was flat at 0 or the startup 1 for every run. Host load
(`cpuBusyPercent`) was 0–23 % for gain-1, gain-3 and all three chain runs, and
gain-2 saw one burst (78 %, then 65 / 48 / 44 % for t=1–4 s, probably from
cargo/PowerShell) that still produced 0 glitches, 0 late gaps and 0 underruns.

Caveats recorded rather than waived:

- **Another thread's shell was running during the window (deviation).**
  `audiorouter-shell.exe` PID 48608 from
  `t3-integrate-next-app-c-86dc5e59fa4ac1f2\src-tauri\target\release` started
  at 17:29:02 local (2026-11-29T01:29:02Z), about two minutes before the first
  tone, so AudioRouter was **not** closed as the gate asks. The attended
  frontend qualification thread launched it (that thread's correction, relayed
  through the app-only candidate thread; the app-only candidate thread reports
  it stopped the process at ~01:42Z and that it relaunched as PID 15960). The
  read-only preflight still reported 0 active sessions on all four endpoints at
  session start, before every run, and again after the six runs, so the shell
  held no stream on CABLE Input, CABLE Output, CABLE-A Input or CABLE-A Output
  during the window. The signal evidence (clean reference, contiguous capture,
  no underruns) is therefore sound, but the isolation proof is the per-run
  preflight, not process absence. This task did not stop the process: it is
  another thread's qualification run. At 01:52:26Z, after the window, the
  process table showed a different shell, PID 44640, from the frontend
  qualification's `owner-session\copy` folder in
  `t3-frontend-attended-qu-fb13eb9be70ba0ec`, and neither 48608 nor the reported
  15960. A 01:56:46Z snapshot showed 44640 gone and a new shell from the
  integration worktree, PID 27264 (started 01:55:10Z); post-window shell churn
  belongs to those threads and is outside this record's scope.
- Discord (7 processes) and Microsoft Teams were still running during the
  window. They held **no** active session on any of the four endpoints at every
  preflight, and nothing opened CABLE-A Output between the preflight and the
  run's end, but this was not a "everything closed" machine: the isolation
  evidence is the per-run preflight plus the clean reference, not process
  absence.
- The harness still prints the fixed label "routed result (CABLE-B Output)"
  although `AUDIOROUTER_CONTINUITY_ROUTE_RENDER_ID` /
  `AUDIOROUTER_CONTINUITY_RESULT_CAPTURE_ID` pointed at CABLE-A. This is the
  known label defect from 2026-11-27; the endpoints are the four IDs above.
- Six runs in one 15-minute window is one isolated session, not six separate
  sessions on different days. The 2026-11-24 failures (3 of 6) did not
  reproduce here; the earlier hypothesis (another client on the default
  communications capture, or a result-capture packet loss) is neither confirmed
  nor excluded by six clean runs.

## 5. Verdict

C1 passes **on the measured signal** for this window: **3 of 3 `gain` and 3 of 3
ten-tool runs with zero routed glitches and zero silent runs on a clean
reference**, with no service lateness (0 late gaps in all six), no output
underrun during measurement, and contiguous capture on both recordings in every
run. ARCH-08 / CAP-04 / NFR-03 continuity therefore has isolated clean evidence
on CABLE-A.

Qualification of that verdict: a shell from the attended frontend qualification
(PID 48608) and the Discord / Teams processes were present, so this is not a
closed-machine run. The
"cables free" condition is supported by the seven read-only preflights (0 active
sessions on all four endpoints each time) and the clean reference, not by the
absence of other processes. If the owner wants process-absence isolation too,
the six runs should be repeated with every `audiorouter-shell` closed.

Still outside this result: the CABLE-B 8-channel output decision, the
latency-changing licensed-plugin run (G8) and the C2 fault/recovery scenarios.
No driver, licensing, sandbox, release, PR or publication work was performed,
and the owner's app, database and profile were not touched (`devices list` and
the preflight are read-only).

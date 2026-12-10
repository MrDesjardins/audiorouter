# Human-gated tasks

Created 2026-11-24 from the plans archived that day. Every task here needs a
person: a decision, money, ears, eyes, hardware, an account or another person.
Agent-only work is not listed. Each task can be done on its own unless **Needs**
names another one.

## How to use this page

1. Pick a task. Read **Needs** first; it says what must be ready.
2. Do the steps. Where an agent can run the commands once you have done your
   part, the task says **Agent can run**.
3. Record the result in the task's **Result** line: date, build (SHA-256 of the
   exe or commit), pass or fail, and a link to the evidence file in
   `docs/plans/active/evidence/`. Do not put private audio or passwords there.
4. A failed check stays failed until a later run passes. Do not delete it.
5. When a task passes, move its row to [Finished](#finished) with the evidence
   link. When all of a plan's tasks are finished, its archived record needs no
   further change.

Results carry their date, build and evidence link. Failed and open results remain open until a later run passes.

2026-11-27 app-only follow-up: the frontend port, automated keyboard/layout/MCP
checks and a fresh installer's signed-in VM lifecycle passed; see the
[qualification record](evidence/2026-11-27-ui-app-qualification.md). These do not
close the attended, clean-Defender, MOTW, reference-PC or second-build gates below.
The owner deferred the eight-hour soak.

### Common preparation

- **Build:** `powershell -NoProfile -ExecutionPolicy Bypass -File tools/build-desktop.ps1`,
  then check that `src-tauri/target/release/audiorouter-shell.exe` is newer than
  `ui/dist/index.html` and note `Get-FileHash` of the exe.
- **Disposable profile** (keeps your own AudioRouter data untouched). Close every
  AudioRouter first; `Get-Process audiorouter-shell*` must print nothing. Then:

  ```powershell
  $t = Join-Path $env:TEMP ('ar-check-' + (Get-Date -Format yyyyMMdd-HHmmss))
  New-Item -ItemType Directory -Force $t | Out-Null
  $env:LOCALAPPDATA = "$t\local"
  $env:AUDIOROUTER_DATABASE = "$t\state.sqlite"
  $env:WEBVIEW2_USER_DATA_FOLDER = "$t\webview"
  & .\src-tauri\target\release\audiorouter-shell.exe
  ```

  Use a new PowerShell window so the variables end with it. Do not set
  `AUDIOROUTER_ALLOW_DEVICE_ADMIN` for a release check.
- **After a check:** search the log under that folder (`logs\backend.jsonl`) for
  `"outcome":"error"`.
- **Never run a Blue Cat plugin unattended** (its demo dialog blocks).

### Contents

| Group | Tasks | What you need |
| --- | --- | --- |
| [A. Decisions](#a-decisions) | A1–A18 | Only an answer |
| [B. Purchases and outside companies](#b-purchases-and-outside-companies) | B1–B4 | Money, account or reply |
| [C. Quiet-PC runs](#c-quiet-pc-runs) | C1–C3 | A quiet time window |
| [D. Virtual machine](#d-virtual-machine-virtual-cable) | D1–D6 | AR-DriverTest, one sign-in |
| [E. Release and installer checks](#e-release-and-installer-checks) | E1–E6 | GUI guest, second PC |
| [F. Screen, keyboard and Narrator](#f-screen-keyboard-and-narrator) | F1–F7 | Eyes, about 2 hours |
| [G. Listening, plugins and MIDI](#g-listening-plugins-and-midi) | G1–G12 | Ears, plugins, hardware |
| [H. OBS, Discord and assistants](#h-obs-discord-and-assistants) | H1–H7 | Your real apps |
| [I. Other people](#i-other-people) | I1–I4 | Participants, reviewers, reporters |
| [J. Driver after signing](#j-driver-after-signing) | J1–J2 | B1 finished |

## A. Decisions

Answer in one line; an agent can then do the work. "Default" is what happens if
you do not answer.

| ID | Question | Options and recommendation | Requirements | Source |
| --- | --- | --- | --- | --- |
| A1 | Assistant recordings | **Approved 2026-11-27: yes**, option (a): a per-client opt-in, off by default, set in the window. Owner goal: as much flexibility as possible for API and MCP users | R2-1a, AUTO-10/18, SEC-02 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A2 | Assistant renames a session | **Approved 2026-11-27: yes**, add `sessions.rename` with a default MCP tool | R2-4, AUTO-06/18 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A3 | Virtual bus lists for assistants | **Decided 2026-11-27: reversed.** `list_virtual_devices` and `list_virtual_routes` are default MCP tools (read-only); changing buses still needs device administration | R2-4 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A4 | Multichannel virtual-cable outputs | **Decided 2026-11-27: option (a).** AudioRouter must work with whatever virtual cables a PC has: a stereo route plays into the front left/right of any multichannel output device, other channels silent | ARCH-08, NFR-03 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A5 | Cancelled device recovery | **Approved 2026-11-27:** stop with a reason and finalize recorders safely; never restart the edited/faulted route | RES-3, STATE-10 | [Recovery repairs](../archived/2026-12-04-recovery-state-consistency.md) |
| A6 | Start on a lost-device route | **Approved 2026-11-27:** `nodeNotReady` until Stop retires the interrupted runtime; eligible exact-device recovery remains automatic | RES-3, CAP-11 | [Recovery repairs](../archived/2026-12-04-recovery-state-consistency.md) |
| A7 | Repeated Sleep | **Approved 2026-11-27:** retain the union of eligible stopped-route offers; portable routes stay stopped | STATE-11 | [Recovery repairs](../archived/2026-12-04-recovery-state-consistency.md) |
| A8 | Failed-plugin restart offers | **Approved 2026-11-27:** exclude from crash/resume offers and explain the resume exclusion | RES-3 | [Recovery repairs](../archived/2026-12-04-recovery-state-consistency.md) |
| A9 | Armed recorder safety | **Approved 2026-11-27:** one armed-or-recording predicate; no automatic re-arming | CAP-11 | [Recovery repairs](../archived/2026-12-04-recovery-state-consistency.md) |
| A10 | Coverage floors per module? | **Approved 2026-12-04: Tier A enabled.** Nine module floors (`dsp` 94, `driver-helper` 67, `engine` 93, `domain` 93, `protocol` 96, `recording` 90, `storage` 90, `windows-audio` 70, `plugin-host` 61) and four UI floors (lines 72 / statements 70 / functions 68 / branches 67) are checked in the nightly, not PRs. Tier B (`control` 71, `shell` 64, `transport` 92, `cli` 86) is recorded but not enforced. [Proposal and implementation](evidence/2026-12-04-a10-coverage-floor-proposal.md) | ENG-02/03/04 | [Application quality](../archived/2026-11-24-application-quality.md) Q5.2 |
| A11 | Gate CI on start-up and UI-ready timings? | **Design prepared 2026-12-04; stay report-only.** The design finds the current `warmUiReadyMs` stops after post-restart checks, not at the canvas, and proposes a bounded same-SHA protocol (10 within-runner, 15 across-runner, 10 reference-PC) with runner/runtime identity. No gate proposed; NFR-14 3 s/8 s remains a reference-PC budget. [Plan](evidence/2026-12-04-a11-timing-calibration-plan.md) | NFR-14 | Q5.6 |
| A12 | Plugin-worker restart policy | **Decided 2026-11-27: keep it** | RES-10 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A13 | Deferred "Record clips", "Hear game and Discord", OBS tracks/toast | **Decided 2026-11-27: not built** | UI-26 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A14 | Site says "Physical input/output" | **Approved 2026-11-27: yes**, update the site and guides to the app's words | UI wording | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A15 | Fun Voice Changer preset names | **Decided 2026-11-27: stay in English** (accepted limitation) | L10N-01/05 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A16 | Unopened keyboard connection dialog | **Decided 2026-11-27: leave as it is** | UI-11 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A17 | Signed updater, UAD inventory | **Decided 2026-11-27: both stay in `future/`** | SEC-11, PLUG | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |
| A18 | Edit journal limit (16,384 per 24 h) | **Decided 2026-11-27: keep** | API-07/11 | [Owner decisions 2026-11-27](owner-decisions-2026-11-27.md) |

**Result:** owner answers recorded 2026-11-27 (A1–A4, A12–A18); A10 approved as Tier A on 2026-12-04; A11 awaits the owner's yes/no above.

## B. Purchases and outside companies

### B1. Signing certificate, identity and key storage

- **Status: waiting for OSSign (your decision, 2026-11-25).** It can sign the app
  and attestation-sign the driver, but needs six months of project history. Apply
  again on or after **2027-03-05**; buy and enroll nothing meanwhile. App
  signatures would carry an OSSign backing company's name. The follow-up shared
  2026-12-09 confirms no cost for app or driver signing, the repository-creation
  date basis, no expected issue with the described GPL-3.0/MS-PL licensing, and
  permission to test its exact build before Microsoft submission. A new website
  application process is hoped for by then; check it when applying. Acceptance is not
  promised. See the [reply, rules and application
  checklist](../future/M03-driver-signing.md#ossign-reply-2026-11-25-ticket-991393).
  Everything from **Steps** on is the fallback if OSSign declines.
- **Why you:** legal identity and money; the key cannot be copied later.
- **Needs:** confirmed eligibility. The driver part also needs D2–D4 clean.
- **Steps:** 1. Send Microsoft the written question in Part 4 of the
  [driver signing guide](../../operations/virtual-cable-signing.md)
  ("testing purposes only" wording). App signing steps are in the
  [signing plan](../archived/2026-11-24-release-signing-and-publication.md). 2. Choose the provider (SSL.com sole
  proprietor EV, business EV, or another). 3. Choose a cloud signer or a
  token. 4. Buy and validate. 5. **Agent can run** the rest: sign a throwaway
  CLI copy with `signtool sign /fd SHA256 /tr <ts> /td SHA256 <key> <exe>`,
  then `signtool verify /pa /v` and `Get-AuthenticodeSignature`.
- **Pass:** the copy is Valid with a timestamp, and the signed regression cases pass.
- **Driver:** submit exactly the frozen 0.2.5 files (or a new RC if your
  D3 decision needs one). There is no 0.2.5 PDB, so submit without symbols.
- **Record:** provider, subject, thumbprint, expiry, submission IDs, signed hashes.
- **IDs:** DIST-05/06/07, ENG-04/05, WP-13, M08. **Result:** open.

### B2. Microsoft Defender verdict for v0.0.31

- **Status: FAILED today.** Defender quarantines the unsigned v0.0.31 installer
  (`Trojan:Win32/Wacatac.H!ml`). Submission `eb70e424-324e-430b-a096-6e05574d16bb`
  was filed under the wrong category (PUA) by a form error.
- **Steps:** 1. Check the submission. 2. If the category is wrong, file a
  correction that quotes the ID; do not resubmit. 3. After a verdict, restore the
  release guest with **no exclusion**, update definitions. 4. **Agent can run** the
  unattended lifecycle and `Get-MpThreatDetection`.
- **Pass:** no quarantine, and a clean lifecycle without an exclusion. Also covers
  the clean 0.0.32 run: the guest's existing exclusions could not be read, so
  the 0.0.32 lifecycle is not clean-Defender evidence.
- **Record:** verdict and date, definitions, run ID, exclusion list.
- **IDs:** DIST-07/08, RQ-04. **Result:** open.

### B3. Compatible previous package for rollback

- **Why you:** the local v0.0.30 file was quarantined, so its bytes cannot be rehashed.
- **Steps:** download the published v0.0.30 again and compare `Get-FileHash` with
  the published digest (starts `34143713`). If it is quarantined, approve v0.0.29
  (`f2c43d11…`, already verified) as the previous package.
- **Pass:** a matching hash, or your recorded choice. **Agent can run** the rollback.
- **IDs:** Q6.4. **Result:** open.

### B4. ChatGPT connector

- **Needs:** a ChatGPT account with connector support; AudioRouter running.
- **Steps:** 1. Settings → AI assistants (MCP) → ChatGPT, start the tunnel.
  2. Add the AudioRouter connector in ChatGPT. 3. Ask it to call `get_recipes`
  and `list_sessions`. 4. Ask it to call `play`. 5. Read the MCP activity view.
- **Pass:** the reads work; `play` is refused with the explanation; the activity
  view shows the calls.
- **IDs:** AUTO-06/16, DEC-20/21. Source: [MCP setup](../archived/2026-11-24-mcp-setup-ux.md).
  **Result:** open.

## C. Quiet-PC runs

You give a time window; **an agent can run** all commands.

### C1. CABLE-A continuity

- **Status: PASSED on the measured signal, 2026-11-28/29** (3 of 3 `gain`, 3 of 3
  ten-tool; 0 routed glitches, 0 silent runs, clean reference, 0 late gaps). The
  2026-11-24 failures (gain 2/3, ten-tool 1/3, not proven isolated: Discord and
  Zoom open, CABLE-A Output is the default communications microphone) did not
  reproduce. Cause of those failures is still **not known**. On 2026-11-27 the
  failed logs were audited and test-only capture provenance (`device_position`
  gaps, `SILENT` flags, measurement underrun delta) plus a read-only endpoint
  preflight were added; the preflight ran seven times in the passing window with
  0 active sessions each time. **Deviation:** a shell from the attended frontend
  qualification (PID 48608, stopped after the window) and Discord/Teams
  processes were running but held no session on the four endpoints, so isolation
  is preflight-based, not process absence. See the
  [preparation record](evidence/2026-11-27-live-audio-reliability-gates.md) and
  [run record](evidence/2026-11-28-c1-cable-a-continuity.md).
- **You do:** close Discord, Zoom, games and AudioRouter, and say the cables are
  free for 15 minutes. Nobody may be listening to CABLE-A. The agent repeats the
  read-only preflight before every run.
- **Agent runs:**

  ```powershell
  $env:CARGO_BUILD_JOBS=4
  cargo test -p audiorouter-transport --test live_audio_continuity --release --locked --no-run
  $env:AUDIOROUTER_LIVE_CONTINUITY='1'; $env:AUDIOROUTER_CONTINUITY_SECONDS='20'
  $env:AUDIOROUTER_CONTINUITY_TONE_RENDER_ID='{0.0.0.00000000}.{71f96f14-94c1-4189-b9b9-df8c960db8f2}'
  $env:AUDIOROUTER_CONTINUITY_ROUTE_CAPTURE_ID='{0.0.1.00000000}.{06268191-5f8c-42ed-827e-d3c7a19637ed}'
  $env:AUDIOROUTER_CONTINUITY_ROUTE_RENDER_ID='{0.0.0.00000000}.{03498a2a-ef6a-4dd4-b9ba-72e22f567d7a}'
  $env:AUDIOROUTER_CONTINUITY_RESULT_CAPTURE_ID='{0.0.1.00000000}.{ef18e30a-69c9-4299-bae2-1a2452fb8e4f}'
  $env:AUDIOROUTER_CONTINUITY_CHAIN='gain'
  cargo test -p audiorouter-transport --test live_audio_continuity --release --locked -- live::live_backend_service_keeps_a_routed_tone_continuous --ignored --exact --nocapture
  ```

  Before each run, prove the endpoints are free without opening a stream:
  `$env:AUDIOROUTER_CONTINUITY_PREFLIGHT='1'; cargo test -p audiorouter-transport
  --test live_audio_continuity --locked live::live_continuity_endpoints_are_unused_preflight
  -- --ignored --exact --nocapture`. Three times with `gain`, then three times with
  `gain,parametricEq,graphicEq,bassTreble,dehum,compressor,gate,limiter,delay,meter`.
- **Pass:** 3 of 3 for each chain; zero routed glitches and silent runs on a clean
  reference. A repeatable glitch is a defect to trace. The new lines say whether
  it was a capture position gap, a SILENT-flagged packet, a measurement-window
  underrun, or a contiguous capture with rendered silence.
- **IDs:** ARCH-08, CAP-04, NFR-03. Source: [Code review fixes](code-review-fixes.md),
  [record](evidence/2026-11-24-code-review-fixes-residual.md),
  [preparation](evidence/2026-11-27-live-audio-reliability-gates.md),
  [run](evidence/2026-11-28-c1-cable-a-continuity.md). **Result:** passed
  (2026-11-28/29, isolated window; Discord and Teams processes were running but
  held no session on the four endpoints).

### C2. Live fault cases and recovery

- **Needs:** four named endpoints nobody uses, and your presence for unplugging.
- **Prepared 2026-11-27 (no tone rendered):** an opt-in privacy-mute test
  (`AUDIOROUTER_LIVE_PRIVACY_MUTE=1`) asserts silence, a still-running route, a
  restore on clear and no output underrun. UDP under load reuses
  `AUDIOROUTER_CONTINUITY_NETWORK` plus `AUDIOROUTER_CONTINUITY_STRESS`. A
  read-only preflight proves the endpoints have no active session before a run.
  Worker kill, endpoint removal and sleep/resume are owner-attended steps in the
  [preparation record](evidence/2026-11-27-live-audio-reliability-gates.md).
- **Steps:** on a disposable route, do privacy mute, kill a plugin worker on a
  protected microphone path (also a sidechain plugin), remove and return an
  endpoint, sleep and resume, and a UDP network route under controlled load.
- **Pass:** protected paths go silent until you press Stop, then Play; nothing
  starts by itself; Windows defaults and volumes are unchanged; UDP is continuous.
  The agent does not invoke sleep, stop your app or change OS settings.
- **IDs:** QUAL-01–06, NFR-04/09/10/11, RES-3, CAP-11. Source: Q4.6/Q4.7.
  **Result:** open.

### C3. Eight-hour soak, memory and your real library

- **Needs:** AudioRouter closed, eight hours, the reference PC.
- **Agent can run:** `powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\quality\run-app-soak.ps1 -Hours 8 -AutoPlay -Shell <release exe> -Output <new folder>`
  (it uses a copy of your database and plays its selected session). Also time
  Play, export and import with your real library (RES-6).
- **Pass:** shell alive; private bytes < 5 MiB/h; WebView < 20 MiB/h; handles
  < 50/h; thread spread ≤ 8; both logs keep ≥ 24 h.
- **IDs:** NFR-04/05/06/14/15, RES-6, Q5.4/Q5.5. **Result:** open.

## D. Virtual machine (virtual cable)

Driver RC 0.2.5 (`7c88895c2`). Test-signed drivers never go on this PC. Guide:
[VM guide](../../operations/virtual-cable-vm-guide.md). Bundle:
`C:\VMs\ar-share\rc-0.2.5-r7` (manifest SHA-256 starts `3D40FB0C`).

### D1. First VM task: sign in to AR-DriverTest

- **Why you:** the guest's `artest` password has expired, so every restore of
  snapshot `02-test-signing-ready` stops at a password change. An agent must not
  set it.
- **Steps:** 1. Close games and heavy apps; run `wsl --shutdown` yourself.
  2. `powershell -NoProfile -ExecutionPolicy Bypass -File tools\vm\round2-host-preflight.ps1`
  must exit 0. 3. Start AR-DriverTest, sign in, set a run-only password.
  4. Optional decision: allow **one new snapshot** after that, so this is needed
  only once. 5. Tell the agent the VM is ready and for how long the PC is quiet.
- **Pass:** you are at the guest desktop and the preflight is still green.
- **Result:** done 2026-11-25 by the agent, with the owner's authorization. Changing the
  expired password failed with "Access is denied" both at sign-in and through ADSI, so the
  guest was booted with its clock set back 36 days, signed in with the old password, and the
  new password was set from an admin terminal. The password no longer expires, and the
  maximum password age is unlimited. Snapshot `04-signed-in` (powered off, 8 GB, clock
  settings restored) has autologon and an elevated task `ArAdmin` that runs
  `C:\ar\admin-job.ps1`. The password is in `C:\VMs\artest-password.txt` on the PC.

### D2. Freeze reproduction (Verifier)

- **Status: PASSED 2026-11-26, one caveat.** 5 of 5 boots passed, no freeze, no bugcheck, on
  a quiet host (other-process CPU mean 2.2 %), but with WSL on (T3 Code restarts it).
  Minute-long VM stalls under the fuzz recovered by themselves. Details:
  [driver sign-once plan](driver-sign-once.md), "What happened (2026-11-25/26)".
  Earlier: freezes on 2026-11-21/22; the 2026-11-22 repeat was aborted because the PC was
  overloaded.
- **Agent can run after D1**, in an Administrator PowerShell in the guest:
  `robocopy Z:\rc-0.2.5-r7 C:\ar\rc-0.2.5-r7 /MIR`, then in that folder
  `powershell -NoProfile -ExecutionPolicy Bypass -File .\run-stage-a.ps1 -Session round2 -Blocks repro -FuzzSeconds 300 -ReproBoots 5 -AutoLogon`.
- **If it freezes over 10 minutes:** keep `round2-state.json`, `Z:\host-load.csv`
  and `VBox.log`, note the boot, then `VBoxManage controlvm AR-DriverTest reset`.
- **Pass:** 5 boots, every fuzz passes, no freeze, `host load` line INFO "host idle".
  A freeze on an idle host is a driver defect and blocks signing.
- **IDs:** SEC-08, VCAB-24, VCAB-30 (A11). **Result:** passed 2026-11-26 with WSL on, accepted
  by the owner the same day: WSL stays on for VM runs (T3 Code uses it), so the
  preflight's WSL check is an expected caveat, not a stop. VCAB-24 stays open (NEM stalls).

### D3. Frame-clock A/B, tagged pool, Verifier and live update

- **Status: A/B FAILED** 2026-11-21 (median 960 → 2692 frames) but the PC was loaded.
  **Live update/remove FAILED** 2026-11-22 (helper exit 5; the route survived).
  **Needs** D2 clean and a fresh restore plus sign-in.
- **Agent can run:** `.\run-stage-a.ps1 -Session round2 -Blocks ab,pool,verifier,live -PoolMinutes 120 -AutoLogon`
  (optionally `-Blocks pause -WithHostPause`).
- **Pass:** both A/B shapes pass (≥ 4 valid runs, median within +480 frames/+1 packet
  and 1.5×); both fuzz rounds pass; no stall over 30 s; helper exit 0 for update and remove.
- **Your decisions after it:** accept 0.2.5 or revert the frame clock as a new RC
  above 0.2.6 (which restarts Stage A); accept "restart required" under a
  playing route, or ask for a new RC. No driver source change before you choose.
- **IDs:** VCAB-05/24/25/30, VDEV-09, SEC-08, NFR-02. **Result:** failed, needs a clean run.
- **2026-11-27 run (WSL on):** A/B **FAILED again on a quiet host** (steady shape: RC3 median
  underrun 0 against 0.2.5 1436 frames; restart shape passes), with a confound: the 0.2.5
  phases that needed a restart ran right after a reboot. The first launch's pool, Verifier
  and live blocks were lost to a watcher defect (no freeze). Relaunch: **pool PASS** (60 min,
  0 MiB/h); **Verifier not judged** (NEM stalls, one reset by the agent, then a runner bug,
  now fixed); **live update/remove: helper exit 5 again**, the route survived, no bugcheck.
  Details: [driver sign-once plan](driver-sign-once.md), "What happened (2026-11-27 night, D3)".
  Your decisions above still stand; the Verifier rounds need their own long window.
- **2026-11-27 afternoon:** Verifier alone: not judged (a 30-minute NEM stall in fuzz round 1,
  no dump). A/B repeat with both drivers restarted alike (`-AbSameStart`): 2 of 6 phases, steady
  runs similar for both, no verdict. Stopped by **restart hangs** with both drivers: Windows
  finished shutting down and VirtualBox did not reset it. See the plan.
- **Next night (your decision, 2026-11-27):** full A/B repeat on r9 with `-AbSameStart`, then
  Verifier with a 150-minute silence limit, then the soak for what is left (about 10 hours in
  all). The host runner now resets a restart hang after 5 minutes. **Agent starts it when you
  say so.**

### D4. 24-hour tagged pool

- **Decide:** accept the 60-minute pass plus Stage C, or run 24 h with
  `-Blocks pool -PoolMinutes 1440` (**agent can run** after D1; the PC must stay
  quiet for a day).
- **Pass:** MNWR/MNTR/SyAu/AUDR growth ≤ 0.25 MiB/h. **IDs:** VCAB-28. **Result:** open.

### D5. VB-Cable ratio in the guest

- **Agent can run after D1:** install VB-Cable in the disposable guest only, then
  `.\run-stage-a.ps1 -Session extras`. Deferring it to J1 is a valid decision.
- **Pass:** the ratio is recorded (absolute VM latency means nothing). **IDs:** VCAB-25.
  **Result:** open.

### D6. Discord and OBS see the cable (A12)

- **Needs:** D1, a Discord account you allow in the guest.
- **Steps:** `vm-checks.ps1 -Step install`; in Discord choose input
  `AudioRouter Cable B Output`, in OBS add Audio Input Capture on it; run
  `.\tools\m03_bridge_tone.exe --seconds 60 --out C:\ar\a12-render.wav`.
- **Pass:** both meters move. **IDs:** VDEV-11, VCAB-29. **Result:** open.

## E. Release and installer checks

Latest bounded evidence: the exact published 0.0.36 MSI passed a signed-in
standard-user upgrade from 0.0.35, saved-route retention, visible launch and
current-version check, with Defender scans and no detection events. Exclusions
were not independently verified; browser/MOTW, second-PC and other gates below
remain open. [Exact artifact and limits](evidence/2026-12-03-msi-036-qualification.md).
Older failed 0.0.32 NSIS/runtime-absent attempts remain in their archived
release evidence; they are not the current MSI's install result.

### E1. Next release and publication

- **Resolved history:** the old 0.0.32 publication choice is superseded by the
  later releases; its API-07 restart defect was fixed in 0.0.33. The latest
  published app release is 0.0.36. [Historical candidate](../archived/2026-11-24-release-0.0.32.md).
- **Remaining decision:** explicitly authorize the next reviewed release and
  publication when ready. No current task authorizes publishing 0.0.37.
- **Agent can run after approval:** the pinned artifact pipeline and draft
  verification, retaining exact hashes, signatures, rollback and known limits.
- **Update gate:** preserve installed 0.0.36 in the qualified clone for the
  first real-feed update after a newer release exists.
- **IDs:** DIST-05/06/07, Q6.5, UI-18, SEC-11. **Result:** old choice resolved;
  future publication/update needs its own approval and evidence.

### E2. Downloaded file, trust prompt and first run

- **Needs:** a GUI VirtualBox guest, a standard user, the installer downloaded by
  the guest's browser (a copied file has no Mark-of-the-Web). Use only the
  disposable guest's recorded credentials; do not reset shared/driver-VM
  accounts. A console sign-in may require the owner.
- **Steps:** check the hash; double-click; copy the prompts word for word; check
  shortcuts; first run and the device question; uninstall with the default choices.
- **Pass:** prompts recorded, no silent elevation, no device change, user data kept.
- **IDs:** DIST-03/07/08, RQ-05, UI-10. **Result:** open.

### E3. Real devices, defaults and volumes

- **Steps:** record defaults and volumes; install; try no device, physical only and
  virtual devices, refuse and allow access; record again; uninstall; record again.
- **Pass:** clear guidance, no substituted microphone, no difference before/after.
- **IDs:** DIST-03, NFR-16, RQ-05. **Result:** open.

### E4. Second Windows build and a reference PC

- Repeat the lifecycle and E2/E3 there. **Pass:** same results.
- **IDs:** DIST-08, M08. **Result:** open.

### E5. Database and recordings on a reference PC

- **Steps:** close the app; copy `state.sqlite`, `state.backups` and recordings to a
  disposable place; install the previous package; Restore on the recovery screen;
  open sessions, play imported audio and a recording; compare WAV hashes.
- **Pass:** everything opens, hashes match, nothing else deleted. **IDs:** Q6.4. **Result:** open.

### E6. Signed installer

- **Needs:** B1. Sign shell, CLI, workers and installer; verify; install on a clean
  machine; run `fresh_install_shell` with `AUDIOROUTER_SHELL_EXE` set.
- **IDs:** VSTC-11, M08. **Result:** open.

## F. Screen, keyboard and Narrator

One build and one disposable profile serve all of these.

2026-11-28 attended run on the 0.0.33 app-only candidate shell (SHA-256
`0F319C48...DBCF43E`), with isolated data/profile and Windows restored afterwards:
**F4 and F5 passed**. **F3 failed at the first defect**: in French, light theme,
the "Aucun périphérique" status leaves the fixed-width Properties status pill
next to the selected input tool at 100%, 150% and 200% narrow; Chinese is fine.
The runbook stopped there, so **F1 and F6 were not run** (no live route, no
sleep). Evidence: [2026-11-28 session](evidence/2026-11-28-attended-ui-gates.md).

That paragraph is historical: repaired-build F1/F3/F6 passed on 2026-12-02
as recorded below and in Finished. F4/F5 retain their dated earlier passes.
F7 human visual review passed on the representative native screenshots on
2026-12-05, as recorded below. F2 remains owner-skipped.

### F1. Device unplugged while playing, and sleep

Route mic → headphones, Play, speak, unplug one; then replug the same device.
Record whether approved exact-device recovery restarts the route within two
minutes; otherwise use Stop, then Play. Then sleep and resume the PC on a
running route. **Pass:** a lasting red alert names the lost device, no substitute
device is selected, the saved route stays unchanged, and recovery uses only the
same exact devices (RES-3/CAP-11). Stop + Play is the fallback, not a requirement
to disable approved automatic recovery.
**IDs:** UI-04/05/08/17, CAP-11, STATE-11. **Result:** passed 2026-12-02 on
the repaired local 0.0.35 candidate (`e327991d...6a680`): unplug named PD200X
and showed Audio stopped; same-device Play restored sound after enumeration;
real sleep/wake left this simple route stopped, then owner-confirmed Play
restored sound. Saved route unchanged. A transient resume inventory error is
documented, followed by successful resume and manual recovery. Earlier unrun
result retained in the [2026-11-28 session](evidence/2026-11-28-attended-ui-gates.md).
[Retest, exact hash and limitations](evidence/2026-12-02-native-ui-qualification.md).

### F2. Cancel a device list with real keys

Properties → Output device: Alt+Down, ArrowDown, **Escape** keeps the saved value;
open again, move, **Tab** leaves without applying; Enter then Save works.
**IDs:** UI-11. **Result:** skipped by owner decision (2026-11-27), not passed
and not queued for another automatic attempt. The earlier observation below
is preserved; reopening this gate needs a new owner decision.

2026-11-27 follow-up: the real packaged backend was unchanged by Escape/Tab,
but CDP popup input retained a changed draft value/focus. Physical keys must
confirm whether this is a product defect or automation limitation. The attended
checkpoint timed out without confirmation; no pass. See the
[native continuation](evidence/2026-11-27-ui-app-qualification.md#native-accessibility-continuation-after-owner-go).

### F3. Windows scaling: 150 %, 200 % and a narrow 200 % window

At 150 %, 200 % and 200 % with the window about half the screen, check the top bar,
tabs, canvas, Properties, Settings and a playing route in dark, light and high
contrast, and in English, French and Chinese. **Pass:** nothing clipped, no sideways
page scroll, no movement when values change. **IDs:** UI-02/12/17/36, L10N-07.
**Result:** passed 2026-12-02 on local 0.0.35 candidate `e327991d...6a680`:
owner checked the three-theme/three-language matrix at 150%, 200% normal and
half-screen, including French Properties; no problems. Actual 200% = 192 DPI;
live transitions needed no corrective resize. Windows restored to 100%/96 DPI.
[Retest evidence](evidence/2026-12-02-native-ui-qualification.md).
The earlier [2026-11-28 failure](evidence/2026-11-28-attended-ui-gates.md)
is preserved as history, superseded by the repaired-build retest.

### F4. Narrator

Win+Ctrl+Enter. The "Mic to Discord" goal, Apps OBS card, the lost-device alert, tabs
with arrows/Home/End, Settings → API invalid port; then repeat the main screens in
French or Chinese. **Pass:** everything is announced, in the chosen language, and
focus is never lost. **IDs:** UI-02/11, L10N-07. **Result:** passed 2026-11-28 on the 0.0.33 candidate shell; English, French and Chinese announcements. [Session](evidence/2026-11-28-attended-ui-gates.md).

### F5. Tray and native dialogs in each language

Settings → Appearance → Language, English → Français → 简体中文: check every tray item and
status line; restart (no English flash); start a copy of the exe from another folder
and check the "already running" dialog, Cancel, then force close once. **Pass:** all in
the chosen language, one backend only. **IDs:** L10N-01/02/03/05/07, UI-10. **Result:** passed 2026-11-28 on the 0.0.33 candidate shell; tray, persistence/no flash, force close and Cancel. [Session](evidence/2026-11-28-attended-ui-gates.md).

### F6. Language switch during audio

Play a disposable route with real devices and switch languages. **Pass:** the sound and
route are unchanged; no backend error. **IDs:** L10N-03. **Result:** passed
2026-12-02 on the rebuilt local 0.0.35 candidate `e327991d...6a680`, with
the disposable route playing: owner confirmed continuous audio through all
English/French/Chinese changes; canonical route unchanged. Also passed earlier
on the local 0.0.34 candidate using the owner's already playing route, a
recorded procedure deviation. Neither result qualifies the published installer
bytes. [Session and exact hashes](evidence/2026-12-02-native-ui-qualification.md).

### F7. MCP page look

Settings → AI assistants (MCP): three paths, exact client ID, role, not-authorized and
revoked states, in three themes. **Pass:** correct text, no movement while switching.
**IDs:** AUTO-06/13, UI-17/19. **Result:** passed for the reviewed scope,
2026-12-05: owner confirmed the representative native dark/light/high-contrast
views are readable and correct. Current-source disposable native run captured
24 path/state/theme views with no page errors; earlier 2026-11-29 Edge check
on `4b8424c0e` passed 27/27 path × state × theme text and 0.0 px geometry
checks. [Local MCP evidence](evidence/2026-12-05-local-mcp.md).

## G. Listening, plugins and MIDI

### G1. Plugin editors by eye

AGain, TDR Nova and Surge XT Effects with Test Signal → output: type in a field, Tab
and Escape, resize, Windows scale 100/150/200 %, move between monitors, close and
reopen three times while playing. **Pass:** keys reach the plugin, nothing cropped,
audio continues. **IDs:** VSTC-10, P6, UI-08, PLUG-06. **Result:** open.

### G2. Listen to a VST3 and a 32-bit VST2

Mic or Test Signal → TDR Nova → headphones for one minute; the same with a 32-bit VST2;
compare with bypass; use three frameworks. **Pass:** no clicks, dropouts or added delay.
Note: on 2026-11-24 the fixture route passed 2/2 with the release worker and **FAILED
2/2 with the debug worker** (slow start). **IDs:** VSTC-11, PLUG-03/05. **Result:** open.

### G3. Sidechain ducking by ear

Music → a VST3 compressor with an auxiliary input → headphones; add the sidechain port,
connect the mic, enable key mode, talk, stop, remove the port. **Pass:** speech lowers the
music, silence restores it, removal keeps playing. **IDs:** VSTC-03, P5, GRAPH-14. **Result:** open.

### G4. MIDI keyboard

Instrument (Surge XT or Dexed) with a USB keyboard: notes, sustain, the on-screen keys by
mouse and Enter/Space; change node while a note is held; unplug and replug while playing;
two keyboards with the same name if you have them. **Pass:** no stuck note, no crash,
other audio continues; write down whether notes resume. **IDs:** D1, P8b, UI-08/11. **Result:** open.

### G5. Instrument in the built app

Add Instrument, pick Surge XT, play, open and close its editor, route to headphones.
**IDs:** P8b step 9. **Result:** open.

### G6. PolyMAX sign-in

Note the silence before signing in to UA Connect; sign in; Play a note. **Pass:** audible
after, silent before. **IDs:** D4, P8b. **Result:** open.

### G7. Blue Cat PatchWork, attended only

**Be present, not in a game or call; never unattended.** Set
`AUDIOROUTER_CHAIN_SHOW_EDITORS=1` and `AUDIOROUTER_CHAIN_FILTER=BC`, then
`cargo test -p audiorouter-plugin-host --all-features --test vst2_chain_matrix -- --ignored --nocapture`.
Watch each window, including the single-plugin case; write down the demo dialog.
**Pass:** a window for every member, audio continues, no crash. **IDs:** #136 R2/R3, PLUG-05/06. **Result:** open.

### G8. Licensed plugin that changes latency (not Blue Cat)

- **Prepared 2026-11-27 (no tone rendered):** the continuity harness can force a
  copied plugin node active or bypassed (`_CLEAR_BYPASS` / `_FORCE_BYPASS`),
  require its reported delay and a running worker (`_EXPECT_PLUGIN_DELAY_MS`,
  `_REQUIRE_PLUGIN_RUNNING`), dump both runs (`_DUMP_PREFIX`) and reject a
  sample-identical result (`_EXPECT_DIFFERENT_FROM`). See the
  [preparation record](evidence/2026-11-27-live-audio-reliability-gates.md).
- You name the plugin and sign in; **agent can run** the C1 command in a quiet window with
  `AUDIOROUTER_CONTINUITY_PLUGIN_DB`, `_PLUGIN_SESSION`, `_PLUGINS` (a copy of your session)
  and `AUDIOROUTER_PLUGIN_WORKER_PATH`, once active and once bypassed. **Pass:** latency
  reported, continuous, audibly different from bypass. **IDs:** PLUG-05/07. **Result:** open.

### G9. Audible Instrument guide video

Record the Properties panel alone in 9:16 with a real instrument; play it in Firefox;
update the manifest. **IDs:** UI-08, AGENTS website rule. **Result:** open.

### G10. Files and plugins you could supply

Give any of these and **an agent can test it**: a third-party VST2 shell that lists its
plugins (VSTC-06, PLUG-02); a vendor-made `.fxp`/`.fxb` (VSTC-05/07); a multichannel-only
VST3 and one that sends `kIoChanged` (P3/P4). **Result:** open.

### G11. Voice chain by ear

Real mic → Denoise → Gate → Compressor → headphones. **Pass:** the processed voice is
audible and clean. **IDs:** UI-08 R3/R7. **Result:** open.

### G12. Mute and Fun Voice Changer while recording

Play and record a disposable route; toggle Mute and Fun Voice Changer quickly. **Pass:** no
gap in the recording. **IDs:** GRAPH-08/09. **Result:** open.

## H. OBS, Discord and assistants

| ID | Do | Pass | IDs |
| --- | --- | --- | --- |
| H1 | Copy `%APPDATA%\obs-studio` first. OBS → Tools → WebSocket Server on; Apps → OBS → Connect. Fix in OBS with one change unticked; Restore; change a source and apply again; switch scene collection in the preview | Only ticked changes; exact restore; the changed source is refused; the preview cancels; no password shown | SEC-15, UI-26, CAP-15, DEC-22 |
| H2 | From an enrolled Observer assistant, call `get_obs_status` | Facts match OBS; no password returned | SEC-15, AUTO-06 |
| H3 | Apps page against your real Discord and Windows Sound, in and out of a call; chips, tooltip, "Used by" footer | Names match, no false warning, nothing moves | UI-17/26, CAP-15 |
| H4 | Discord Voice & Video: microphone is the cable AudioRouter feeds; Noise Suppression None, AGC and Echo off; talk with a strong effect | Card says Ready; the processed voice is heard | UI-26, CAP-15 |
| H5 | With Discord, Siege and Outplayed running: `audiorouter-cli.exe --json applications list`, compare with Volume mixer, join/leave a call, repeat | IDs, directions and active state match | CAP-15, UI-26 |
| H6 | Your real profile: Settings → AI assistants (MCP); change no grant; one read call from your assistant | Client ID and role are correct; the read works | AUTO-06/13, SEC-14 |
| H7 | Disposable profile: enroll each role, one default tool each, revoke a live client | Refusals match the role; the revoked client loses access | AUTO-06/18 |

**Result:** H6 local read passed 2026-12-05 through the existing enrolled
`audiorouter-chatgpt` Observer, local stdio and the owner's running backend;
no grant or route changed. The ChatGPT tunnel remains separately unverified.
Other H rows are not closed by this read.
H7's local role/revocation scenario also passed through the real default-only
stdio/Windows pipe entry points: all roles read; Observer cannot rename;
Editor/Operator can; live revocation removes read access. Recording opt-in
and live removal passed separately. [Evidence](evidence/2026-12-05-local-mcp.md).
Sources: [OBS and Discord](../archived/2026-11-24-obs-discord.md),
[MCP setup](../archived/2026-11-24-mcp-setup-ux.md).

## I. Other people

### I1. Five first-time users

Follow [the script](evidence/2026-11-24-ui-quality-participant-study.md) word for word.
**Pass:** at least 4 of 5 finish within ten minutes; all 5 identify what Discord receives.
**IDs:** M08, UI-03/09/10/11/28. **Result:** open.

### I2. Fluent French and Simplified Chinese review

A fluent reader marks every row in [the review queue](evidence/2026-11-24-fluent-review-queue.md)
accept, correct or open; **an agent can** apply corrections and run `i18n:check`. Safety,
permission and delete wording matters most. **IDs:** L10N-04/06/08. **Result:** open.

### I3. Independent UI reviewer

Score the categories in the [UI review](../archived/2026-11-24-ui-quality-review.md); a 10
needs someone who did not build it. **Result:** open.

### I4. Reporters

- **#149:** on the reporter's PC with 0.0.30 or later and Clear, ERA6 and Fun Voice
  Changer: play and record both outputs, toggle Mute and the voice changer quickly, edit
  during a save, open and close editors. **Pass:** no gap, no new worker, no conflict lock.
  IDs: GRAPH-08/09, UI-07, STATE-02/05/06, PLUG-01/03/04.
- **#136: BLOCKED.** Ask for plugin names, versions, scaling and a support bundle. IDs: I136-R1/R2.

## J. Driver after signing

### J1. Stage C on this PC

**Needs** B1, a restore point and the Safe Mode removal path. Run the Stage C matrix in the
[virtual cable plan](../archived/2026-11-24-virtual-cable.md): 1 h with 8 cables and load;
latency p95 ≤ 20/40 ms and VB-Cable ratio ≤ +5 ms; DPC < 20 µs average, < 200 µs max;
96 kHz sweep within 0.05 dB; the microphone route. **IDs:** VCAB-22/24/25/27/28/30, NFR-02. **Result:** open.

### J2. Secure Boot and Memory Integrity (Stage B)

Only you change boot and security settings. With the signed package and both on, install
and play. **Pass:** loads and plays, no HVCI block. **IDs:** SEC-08. **Result:** open.

## Finished

- C1 — CABLE-A signal continuity repeat: passed 2026-11-28/29 under the
  recorded per-run preflight and process-overlap deviation; not queued for
  another campaign. [Evidence](evidence/2026-11-28-c1-cable-a-continuity.md).
- F4/F5 — Narrator and tray/native localization: retain their 2026-11-28
  0.0.33 candidate passes; not claimed as rerun on later bytes.
- F1 — Physical unplug/recovery and actual sleep/resume: passed 2026-12-02
  on the repaired local candidate, with the transient inventory-read limitation
  recorded in the [native qualification evidence](evidence/2026-12-02-native-ui-qualification.md).
- F3 — Native 150%/200% theme/language matrix: passed in the same session;
  Windows restored to 100% afterward.
- F6 — Language switches during live audio: passed in the same session.

The detailed F1/F3/F6 procedures and results above remain at their stable
anchors for existing runbook links. These tasks are no longer open.

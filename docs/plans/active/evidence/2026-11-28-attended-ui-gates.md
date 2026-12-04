# Attended UI gates session, 2026-11-28

## Scope and authority

Owner asked to execute the remaining frontend gates F1 and F3-F6 from
[human-gated tasks](../human-gated-tasks.md#f-screen-keyboard-and-narrator)
using the [qualification plan](../../archived/2026-12-04-ui-app-qualification.md) and the
[2026-11-27 preparation record](2026-11-27-attended-ui-gates-preparation.md).
The owner granted a quiet window and confirmed no C1 continuity run or other
AudioRouter instance was active. F2 stays skipped by owner decision. The
eight-hour soak stays deferred. No driver work, PR, tag or publication.

The session ran on 2026-11-28 from about 17:29 to 18:08 local time with the
owner at the desktop. It stopped at the first reproduced defect (F3, French
status pill overflow), as the runbook requires. F4 and F5 passed; F3 failed;
F1 and F6 were not run because live audio starts after the stopped step.

## Build alignment

The session used the app-only candidate shell, not a fresh rebuild, so its bytes
match the recorded candidate artifact.

| Item | Value |
| --- | --- |
| Shell | `t3-integrate-next-app-c-86dc5e59fa4ac1f2\src-tauri\target\release\audiorouter-shell.exe` |
| Version | 0.0.33 |
| Bytes | 28,065,792 |
| Timestamp | 2026-11-27T22:35:14-08:00 |
| SHA-256 | `0F319C482028034D2A9C15C068DEDA8FCF7F1C251E0F766C8ACED55B7DBCF43E` |
| Signature | Not signed (`Get-AuthenticodeSignature` status `NotSigned`) |

This hash is the qualified shell recorded in the
[app-only candidate plan](../../archived/2026-12-04-app-candidate-integration.md) (`0f319c48...`). The
candidate worktree's HEAD is `a190c8cb6`; the shell was built before that
documentation-only merge and after the qualified integration. #208
(`caf2f8b75`, recorder recovery) is not in these bytes; these gates do not use
recording, and no rebuild was made so the candidate bytes stay aligned. The
earlier [preparation record](2026-11-27-attended-ui-gates-preparation.md) used a
different local shell (`020389EC...`); its preparation remains valid, but this
session deliberately used the candidate shell for hash alignment.

Companions in the same folder: CLI 0.0.33 (18,245,632 bytes), x64 plugin worker
(1,412,608), x86 plugin worker (1,180,672), x64 VST3 worker (503,808), x86 VST3
worker (417,792). No plugin was used by these gates.

## Starting environment

Captured before any desktop change in
`target/attended-ui-qualification-2026-11-28/owner-session/start-state.initial.json`:

- Windows 11 Home build 26300, culture and UI culture `en-US`.
- Windows display scale 100% (per-monitor-aware system DPI 96). Three monitors:
  primary and second 3840x2160, third 2160x3840.
- App and system themes dark (`AppsUseLightTheme=0`, `SystemUsesLightTheme=0`).
- Narrator not running.
- No `audiorouter-shell` or `AudioRouter` process and no default control pipe.
- No `AUDIOROUTER_*` or `WEBVIEW2_*` environment overrides in the agent shell.

The owner's normal database and WebView profile were never opened. A fresh
isolated database and profile were created under the session folder.

## Isolation and evidence paths

Everything lived under
`target/attended-ui-qualification-2026-11-28/owner-session/`, outside the
owner's `%LOCALAPPDATA%\AudioRouter` data:

- `state.sqlite` - disposable database.
- `localappdata/`, `appdata/`, `webview/` - private shell, settings and WebView
  state. Backend and shell logs are under `localappdata/AudioRouter/logs/`.
- `shots/` - nine screenshots; names and SHA-256 values are in
  `collect-summary.json`.
- `copy/` - the second executable copy for the single-instance dialog.
- `start-state.initial.json` - original scale, theme, Narrator and language.
- `launch-attended.ps1` - verifies the shell hash, refuses to run beside another
  AudioRouter, writes start state, sets the isolated environment and starts the
  shell.
- `start-copy.ps1` - starts the second copy with the same isolated environment.
- `collect-evidence.ps1` - records log sizes, searches `backend.jsonl` and
  `shell.jsonl` for `"outcome":"error"` and hashes the screenshots.

The launch deliberately omitted `AUDIOROUTER_ALLOW_DEVICE_ADMIN` and
`AUDIOROUTER_CONTROL_PIPE`; the owner answered the normal device-access prompt.

## Results

### F4 Narrator - PASS

The owner started Narrator and reported every listed item announced with a
useful name: the fresh goal picker heading and the "Mic to Discord" goal, the
Status/Apps OBS card, the main tabs with Left/Right, Home and End, and the
invalid API port (`99999`) with its valid range and restored old value. Focus
was not lost. During F5 the owner also repeated the main tabs and Status/Apps in
French and Simplified Chinese; both were fully correct.

### F5 tray and native dialogs - PASS

- The tray item and status line followed **English -> Français -> 简体中文**,
  with no English remnant, and the translated Narrator check passed in both.
- **Restart persistence:** the first restart attempt was voided because the
  owner deliberately changed the language back to English before quitting. On a
  clean redo, `shell-settings.json` held `zh-Hans`, the app quit in Chinese, and
  it relaunched in Chinese with **no English flash**.
- **Force close:** starting the copy while the original ran showed the native
  "already running" dialog in Simplified Chinese. Choosing the first button
  (force close old instance and continue) left exactly one shell and one
  backend.
- **Cancel:** on a second copy start, the dialog appeared and the owner pressed
  the other button (Cancel). The second copy exited and the existing Chinese
  window stayed open.

### F3 Windows scaling - FAIL

150% and 200% were confirmed at the OS level: system DPI 144 at 150% and 192 at
200%, measured with per-monitor DPI awareness. At 150%, and again at 200% with
the window about half the screen wide, the owner checked the top bar, tabs,
canvas, Properties, Settings and Appearance in dark, light and high contrast;
those surfaces were clean.

The failure is a translated status pill:

- Selected **input tool**, **Properties** panel header, **light** theme.
- The fixed-width red status pill contains **"Aucun périphérique"**. The French
  text leaves the pill and is clipped/overflowing.
- Reproduced at **150%** and **200% narrow**. The owner also confirms it at
  **100%**, so it is a translation-length defect, not a scaling-only defect.
- **Simplified Chinese is fine.** French is longer in characters.

Requirement impact: UI-12 (usable at 100-200%), UI-17 (stable layout), L10N-07
(longer translated text must fit). Screenshot:
`target/attended-ui-qualification-2026-11-28/owner-session/shots/f3-200-fr-properties-pill.png`.

Source lead, not a confirmed root cause: `.node-state.node-property-status` in
`ui/src/styles.css` fixes the pill at `7.5rem`, sets `white-space: nowrap`, and
does not provide an overflow rule. The fixed width exists to keep
Ready/Active/Bypass swaps from moving the title row (UI-17), so a fix must keep
a stable slot while fitting the longest shipped translation. No source or build
was changed during the session.

After the session, the app-only thread produced a post-#208 candidate shell
(`2AC18C95...`, built from `caf2f8b75`). `ui/src/styles.css` has no diff between
the exercised candidate base (`a190c8cb6`) and `caf2f8b75`, and the new worktree
has the same `7.5rem`/`nowrap` rule, so the F3 defect is present in that build
too. Those newer bytes are not an F3-passing artifact until this is fixed.

The app-only thread separately qualified that shell for packaging: on a clean
tree, `fresh_install_shell` passed 1/1 and all 11 packaged-shell smoke cases
passed (`target/qualification-post-208-clean/qualification.json` in that
worktree). This is packaging/recovery evidence, not F3 UI evidence.

### F1 device unplug and sleep - NOT RUN

The session stopped at the F3 defect before any live route started. No endpoint
was opened, no microphone route ran, and no sleep/resume was performed. The
previous F1 evidence and the A5-A9 automatic exact-endpoint recovery policy
remain as described in the preparation record; no current-build attended result
is claimed.

### F6 language switch during audio - NOT RUN

No audible route was started after the stop. The isolated language persistence
and stopped-route checks are not live-audio evidence.

### F2 and the eight-hour soak

F2 remains skipped by the owner and was not repeated. The eight-hour soak remains
deferred.

## CABLE-A continuity overlap

The CABLE-A thread's finished quiet window was 01:30:55-01:33:10Z (17:30:55-
17:33:10 local), during the F4/F5 checks. The isolated shell PID 48608 (started
01:29:02Z) was open but **idle**: no Play, route, recording or capture was
started, and no live audio step had begun. The continuity run's four-endpoint
preflight showed 0 active sessions before, between and after its six runs, and
it records the result clean with this overlap as a deviation. The overlap does
not change the F4/F5 outcomes. Future continuity windows: leave no AudioRouter
shell open. The default pipe was free at the end of this session; the app-only
thread then started its own post-#208 shell for packaged qualification, which
this session does not touch.

## Logs and restore

- Backend log 13,252 bytes and shell log 20,132 bytes; **0** lines with
  `"outcome":"error"` in either. Both loops stayed isolated.
- Nine screenshots were retained and hashed in `collect-summary.json`.
- Windows restored to **100%** (system DPI 96), app theme **dark**, Narrator
  **off**, and no AudioRouter process. The OS UI language was unchanged
  (`en-US`).
- The disposable profile was closed and is not reused. Its last saved language
  value was `fr`; this is discarded test state, not the owner's profile or a
  claimed English-restore result.

## Next action

1. Fix the Properties status pill so the longest shipped translation fits
   without leaving the pill while the slot stays fixed (UI-17). Cover French at
   100%, 150% and 200% narrow, and keep Chinese/English unchanged.
2. Add a regression that fails on the current fixed-width/nowrap pill with the
   French "Aucun périphérique" status, in the narrow and scaled layouts.
3. Rebuild the candidate, then re-run the failing F3 case and finish F1/F6 in a
   new owner window, with sleep last. Do not run the deferred soak.

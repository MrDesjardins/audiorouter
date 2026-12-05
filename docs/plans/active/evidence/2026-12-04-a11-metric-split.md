# A11 startup metric split — local verification

Date: 2026-12-04. Requirement: NFR-14 measurement correctness, ENG-02/04.
Owner requested continuation and unattended work. No timing gate or budget
changed; no calibration campaign, PR or release started.

The packaged harness now stops `warmCanvasReadyMs` immediately after restarted
canvas readiness. `restartVerifiedMs` preserves the later saved-state/native
bridge verification duration. The misleading `warmUiReadyMs` is removed, and
the nightly report names both new fields. Historical warm values remain
verification durations and must not enter the canvas-ready series.

## Checks

Windows, Node v22.22.3:

- `node --check tools/quality/packaged-shell-smoke.mjs`: passed.
- `node --test tools/quality/*.test.mjs`: 140 passed, no failures or skips.
- `node tools/quality/verify.mjs --checks policy`: 136 passed, including the
  three new stop-point/report regressions in the shared CI inventory.
- Prettier check of the changed harness, test and workflow: passed after
  formatting the new test. `git diff --check`: passed.
- `powershell -NoProfile -ExecutionPolicy Bypass -File tests/acceptance/docs.ps1`:
  passed, 362 Markdown files and 2163 links after adding this evidence file.
- `npm.cmd --prefix ui run build`: typecheck and production build passed.
  Warnings retained with explicit scope rationale: migrating Vite's deprecated
  runner config loader changes the build path and needs its own qualification;
  chunk splitting requires startup/bundle analysis rather than a timing-harness
  fix; the React compiler runtime's `use no memo` directive warning comes from
  the vendor bundle and needs dependency/compiler qualification. None is a
  diagnostic caused by the metric split, and none is treated as resolved.

## Real harness execution

Command: `node tools/quality/packaged-shell-smoke.mjs --shell
src-tauri/target/release/audiorouter-shell.exe --output <fresh temporary directory>`.
Exit 0, report status `passed`, using the existing November 30 release shell.
The harness isolates database and WebView2 profile and leaves device access
ungranted and audio stopped; it cleans up only its owned child processes.

- Harness base SHA: `9682e509d844bb3cb6d0788bd991e59f28927432`, with these
  uncommitted harness changes.
- Shell SHA-256: `027257945422e3c253ad9d3c05e900881066851646e9084b80632e096fc7959d`.
- WebView2: `158.0.4370.45`.
- Fresh-profile canvas: 748 ms; restarted canvas: 649 ms;
  restart verification: 1228 ms.
- Local report:
  `C:\Users\miste\AppData\Local\Temp\audiorouter-a11-smoke-52e66e25dfd2492f8b2b08c82add7acb\result.json`.

This single older-binary run verifies the changed harness through its real entry
point. It is neither current-source app qualification nor a pre-registered
same-SHA calibration sample, and does not qualify NFR-14's reference-PC budgets.

## Current-source build and smoke

`cargo build --manifest-path src-tauri/Cargo.toml --release --locked --features
custom-protocol` passed without warnings after the UI build. The executable
timestamp (18:10:43 local) is later than `ui/dist/index.html` (18:09:20).
The same smoke command with a fresh output directory passed against this build:

- Base SHA: `9682e509d844bb3cb6d0788bd991e59f28927432`, dirty working tree
  containing this harness/report/documentation change.
- Shell SHA-256: `dd293675fb1a0e509eeea654023dd4ce6583d2ba817b89306016ed31ec6456c5`.
- Fresh-profile canvas: 1123 ms; restarted canvas: 632 ms;
  restart verification: 1217 ms.
- WebView2: `158.0.4370.45`; report status `passed`, exit 0.
- Local report:
  `C:\Users\miste\AppData\Local\Temp\audiorouter-a11-current-b5acfdbc05314369b1564c87a235f70c\result.json`.

This is current-source packaged regression evidence, not calibration or a
reference-PC budget qualification. Both local reports retain their exact
environment, RPC checks and owned-process cleanup records.

## Next action and rollback

Review/land branch `fix/a11-startup-metrics`, then pre-register
the fixed-SHA calibration block before collecting samples. Owner/quiet-window
and hosted-runner prerequisites remain. Revert the harness, report, test,
inventory and documentation changes to roll back; no runtime state migration
is needed.

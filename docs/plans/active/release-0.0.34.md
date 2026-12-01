# Release 0.0.34 (2026-11-29)

## Objective and authority

Owner requested a new `0.0.34` release on merged `main` (`4b8424c0e`, including
#208–#213), together with post-Round-33 UI/MCP checks and an agent localization
audit while keeping human-only gates honestly open. Built, verified, uploaded
and owner-published `v0.0.34` as an unsigned experimental app-only GitHub
prerelease. Driver work (#2) was explicitly deferred until the owner finishes
playing.

Requirements: DIST-01/05/06/07/08, ENG-04/05, UI-02/11/12/17/19/36, L10N-04/07/08,
AUTO-06/13, M08.

## Validation and evidence

Windows 11 x64, Node 22.22.3, pinned Rust 1.96.0.
Source commit: `4b8424c0e6b59762261ffb1c54a7140f3ebff94e` (`main`, green CI run
`46343567147`, Pages `46343567137`, CodeQL `46343566903`). Tag: `v0.0.34`.
Isolated clean worktree: `.worktrees/release-v0.0.34` (`CARGO_BUILD_JOBS=2` to
protect the owner's live audio session).

- Docs acceptance: 346 Markdown files, 2,028 links passed.
- Both Rust `cargo fmt -- --check` runs passed.
- Contract typecheck and drift: 157 methods, 38 node kinds, 20 processors, 25
  event categories passed.
- UI `format:check`, `lint` (`--max-warnings 0`), `typecheck:all`, `i18n:check`
  (3,824 messages across 3 catalogs), `site/check-i18n.mjs --strict` (104
  translated pages) and `site/check-guides.mjs` (39 English + 78 translated
  guides) passed.
- UI Vitest suite: 139 files, 1,220 tests passed.
- Post-Round-33 Edge suite: 75 scenarios passed (`round-33-layout`,
  `round-33-async-actions`, `donate-button`, `cowork-mcp`, `text-field-feedback`,
  `clipped-text`, `narrow-200-percent`, `scaled-layout-matrix`).
- F7 MCP page Edge geometry/text sweep: 27/27 combinations passed (`On this PC`,
  `Local Cowork`, `ChatGPT` × `not authorized`, `observer`/`editor`/`operator`,
  `revoked` × `dark`, `light`, `high-contrast`), 0.0 px `.mcp-path-picker`
  height/top shift. Visual confirmation by a human remains open because this
  model has no image input.
- Agent FR/ZH localization audit: 126 keys in `2026-11-24-fluent-review-queue.md`
  checked against `en.json`, `fr.json` and `zh-Hans.json` with 0 placeholder
  mismatches and intact safety/permission/unsigned disclosures; native-speaker
  review (I2, G1), five-user study (I1) and independent UI grading (I3) remain
  open human gates.
- `node tools/quality/verify.mjs --checks release-tests`: passed (path safety,
  verifier, runbook command, app-only profile, lifecycle process/guards/WAV/unattended
  guards, UI hook regressions).
- `prepare-artifacts.ps1 -AppOnly -ReleaseTag v0.0.34` produced all 15 release
  files; `verify-artifacts.ps1` passed on both local and re-downloaded GitHub
  assets with 0 SHA-256 mismatches.
- Embedded UI timestamp `2026-11-30T04:11:58Z` precedes shell
  `2026-11-30T04:13:30Z`; `ui/dist/assets/*.js` verified to contain the latest
  `#212` Donate bundle; native WebView2 booted `http://tauri.localhost/` on a
  private pipe without disturbing the owner's running `audiorouter-shell.exe`
  (PID 14740).
- Installer: `AudioRouter_0.0.34_x64-setup.exe`, 24,559,439 bytes, SHA-256
  `52213c75614189f43501fbcbc1fc100264503b23ba3679cb4c427564c173a039`.
- Shell (`audiorouter-shell.exe`): 28,025,856 bytes, SHA-256
  `6fa4dc7165bffa6e2286e1cd185357d76d7823747489204a141f7a2d8654551c`.
- Published prerelease: [v0.0.34](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.34)
  (`isDraft: false`, `isPrerelease: true`, `publishedAt: 2026-11-30T04:57:53Z`).

## Limitations and rollback

Default-pipe `fresh_install_shell` and `packaged-shell-smoke.mjs` were not run
at publication on the standalone `6fa4dc71...` shell bytes because the owner's live
`audiorouter-shell.exe` (PID 14740) occupied `\\.\pipe\audiorouter-control`
during gameplay. Attended OS scaling (F3), device unplug/sleep (F1), live-audio
language switch (F6), clean-Defender/MOTW, VM installer lifecycle on these exact
bytes, second PC, fluent human review (I2/G1), five-user study (I1), outside UI
grading (I3), signing (B1) and the deferred eight-hour soak (C3) remain open.

Rollback: close AudioRouter before downgrading to `v0.0.33`; restore a pre-v5
configuration backup if returning to a schema-v4-only build.

## Post-publication qualification (2026-11-30)

The published installer matched its recorded SHA-256. Its extracted
`audiorouter-shell.exe` has SHA-256
`a3e454ca7918d631d05b0f48f5fd2bbc96f82c2003db092d3609198b69621b91`,
which differs from the standalone shell recorded above. On Windows, both
default-pipe checks passed against the extracted payload. `fresh_install_shell`
passed 1/1, with the backend answering after 113 ms. The packaged smoke
passed and closed both processes it launched. Local evidence is in
`target/qualification-v0.0.34/fresh-install.log` and
`target/qualification-v0.0.34/smoke/result.json`. Extraction verifies the
published payload. Installer lifecycle and trust are separate gates.

The latest completed app quality, history and VST nightlies succeeded
([app quality](https://github.com/MrDesjardins/audiorouter/actions/runs/46430293701),
[history](https://github.com/MrDesjardins/audiorouter/actions/runs/46434031356),
[VST](https://github.com/MrDesjardins/audiorouter/actions/runs/46453630680)).
The retained quality CSV has nine rows across eight commits. A10 still needs
14 rows. Startup timing spans 410–5,427 ms, so A11 remains report-only.
The November 22 coverage run had a GlobalKeybinds assertion and a
LogFilesPanel timeout. The November 23 packaged qualifier passed its
fresh-install test and failed its baseline child exit check (1 versus 0).
The subsequent eight app quality runs succeeded.

Three disposable linked clones preserved the original VirtualBox guests and
snapshots. The fresh clone began a pending Windows update. Its offline
standard-user sibling rejected sign-in and shut down. The
`AR-Qualification-v0034-Attended` clone resumed the already signed-in
standard user from `lifecycle-ready-20261116`.

- **E2 browser trust and lifecycle.** Edge said the installer “isn't
  commonly downloaded.” Keeping the verified release download preserved
  `ZoneId=3`. The hash matched before execution. Setup opened without a
  Windows elevation prompt, installed per-user, created the desktop
  shortcut, and launched the onboarding screen and stopped canvas. The
  installed shell matched the extracted payload hash above. Default
  uninstall removed the shell and desktop shortcut and retained
  `state.sqlite`. Screenshots: `attended-downloads.png`, `attended-motw.png`,
  `attended-first-run.png`, `attended-installed-hash.png` and
  `attended-uninstall-retention.png` in the local qualification directory.
- **F3 display.** The French Properties badge fit at 100% and again
  after a window resize at 125%. Switching the live shell from 100%
  to 125% clipped the top bar and Properties panel at the right edge
  until the native window was resized. Screenshots:
  `attended-fr-properties-125.png` and
  `attended-fr-properties-125-resized.png`. The guest's standard scale
  picker offered 100% and 125%, including at 1920×1346. The required
  150%/200% matrix remains open. Reproduce the live resize defect before
  completing that matrix (UI-02/12/17/36, L10N-07).
- **F1/F6 and clean Defender.** This signed-in VM has no audio controller,
  and `powercfg /a` reports no supported Windows standby state. F1 and
  F6 were not run. Defender real-time protection was on, with definitions
  1.463.329.0 from November 15. The standard user could not verify the
  exclusion list. The clean-Defender gate remains open.
- **Independent gates.** A second physical reference PC, fluent French
  and Simplified Chinese reviewers, and five first-time users are still
  needed for E4, I2 and I1 respectively.

## Native DPI retest

For the F3 regression, maximize the packaged shell at 100% and open
Properties on the unbound input in French. Leave the shell running.
Switch Windows display settings to 125%, return to the shell, and capture
it before resizing. Repeat from 125% to 100%. At both scales, Properties
and the canvas must fill the client area, the full badge must fit, and
Settings and Quit must be reachable.

The shell now queues a WebView bounds refresh after the native scale
factor event. On the reloaded `AR-DPI-Candidate` VirtualBox guest at
1920×1346, the release-mode candidate
(`027257945422e3c253ad9d3c05e900881066851646e9084b80632e096fc7959d`)
passed 100% → 125%, 125% → 100%, and 100% → 125% again without manual
resize. English and French Properties remained visible. The published
0.0.34 shell left unused space at the right and bottom on 125% → 100%
in the same guest.

Evidence under `target/qualification-v0.0.34/`:
`dpi-candidate-fr-100-live.png`, `dpi-candidate-fr-125-live.png`,
`dpi-same-vm-published-scale-100.png` and
`dpi-candidate-smoke/result.json`. Shell check, Clippy, release build,
packaged smoke and API drift passed. The shell suite passed 187 tests
with 4 ignored, and the candidate default-pipe fresh-install test
passed 1/1 (150 ms to first backend answer). Both retest clones shut down.
The clean guest remained on its
Windows Update screen. F3 at 150%/200%, F1/F6 and clean Defender remain
open for an environment with the required capabilities.

## Clean Defender retest

The `AR-Clean-Defender-Retest` linked clone resumed an administrator
session from the fresh snapshot. A disposable standard-user account
replaced the unavailable guest login. Before the download, the elevated
Defender preference check showed empty path, process and extension
exclusions. Real-time protection was on in Normal mode, using definitions
1.463.549.0 (2026-11-30) and engine 1.1.26110.3.

**Clean Defender failed.** Edge initially showed the uncommon-download
warning for the published 0.0.34 installer, then reported a download
error. Defender event 1116 identified `Trojan:Win32/Wacatac.H!ml`
(2147814523) at 18:39:37 local time. Event 1117 recorded successful
quarantine of the partial download. A single Edge resume produced a
second 1116 detection on the final installer path at 18:40:00. The
installer was never executed on this clone. This is a detection result,
with the vendor verdict pending. Preserve the published installer digest
and submit the detection for Microsoft review before repeating the gate.
This result applies to the published installer and does not qualify the
unpublished DPI candidate.

### Source and package investigation

The installer SHA-256 matches the release manifest, GitHub's asset digest,
and the local copy. The manifest source revision matches the v0.0.34 tag.
Extraction identified a solid LZMA NSIS package of 126 entries. The
installer and all eight extracted EXEs lack Authenticode signatures.
The per-user app-only configuration has no custom NSIS hook or driver
payload. The generated installer can download the WebView2 bootstrapper
when needed. Neither setup nor any bundled process ran before the
Defender event, which was classified as Downloads and attachments/FastPath.

Unsigned installer packaging is the leading hypothesis. The detection
recurred on v0.0.31, whose app-only NSIS configuration and pinned OpenAI
tunnel staging script match v0.0.34. The tunnel client is an additional
payload to test independently. Its extracted executable matched the
official v0.0.16 ZIP entry byte for byte and the ZIP passed GitHub
attestation verification against `openai/tunnel-client`. Normal tunnel
startup requires configured credentials and a successful local MCP probe.
Provenance does not establish Defender's classification.

The alert identifies the outer installer and did not name a specific
component or source line. The bundle's shell hash differs from the
standalone shell hash recorded above. Release preparation runs a standalone
build followed by a Tauri build and packages the latter. Future evidence
should retain the installed-payload hashes alongside the installer digest.
Next diagnostic step: scan the exact extracted files and a known-good
control in a clean guest with the same Defender engine and definitions.
Preserve protection and quarantine. Submit the exact published installer
to [Microsoft Security Intelligence](https://www.microsoft.com/en-us/wdsi/filesubmission)
when authorized. A clean component scan alone cannot clear the installer.

### WiX MSI comparison

Built a local, app-only Tauri WiX MSI using the extracted v0.0.34 payload,
with binary patching disabled. Extraction of the MSI confirmed an exact
hash match for all seven application executables, including the shell
and tunnel runtime. The MSI uses Windows Installer for removal.
Comparison SHA-256:
`b0c1fd7dbcb69db071c03a6e48fc28e94107196ada9f740cb264daf3886cf2d5`.

In the fresh `AR-MSI-Compare` VirtualBox clone, Defender real-time
protection was enabled, with no path, process or extension exclusions.
The guest had the same engine 1.1.26110.3 and definitions 1.463.549.0 as
the failing NSIS test. The explicit signature refresh reported
`0x80240016`; the loaded versions were verified afterward.

- Custom scans retained a Windows Notepad control, all eight executables
  extracted from NSIS (including its uninstaller), and the MSI. The test
  window had zero 1116/1117 detection or remediation events.
- Edge downloaded the MSI via the VM's host loopback mapping. It showed
  an uncommon-download warning. The saved file retained `ZoneId=3`,
  matched the SHA-256 above, survived a custom scan, and installed to
  Program Files after the unknown-publisher UAC prompt.
- The installed app reached onboarding and the canvas. Windows Installer
  returned exit 0 on uninstall, removed the shell and preserved
  `state.sqlite`. No Defender detection or remediation was recorded
  through uninstall. Evidence: `msi-scan-complete.png`,
  `msi-browser-scan-done.png`, `msi-first-launch-ready.png` and
  `msi-uninstall-final.png` under `target/qualification-v0.0.34/`.

This establishes a tested MSI alternative for the observed quarantine.
The stock MSI uses machine-wide installation, and the test download was
from the host loopback mapping. A release decision still needs to resolve
per-user installation, existing NSIS upgrades and rollback, and repeat
the clean check from the intended distribution origin. The published
NSIS result remains failed. No new Microsoft file submission was made.

### Per-user MSI prototype

The local prototype uses WiX per-user limited privileges, a separate
installation directory under LocalAppData, and distinct MSI registry
ownership. It packages the published 0.0.34 payload. SHA-256:
`d5d56e0fd42a450a147630fb7d359434c24051b90d2777945e9587830bedf47a`.
The generated WiX source and MSI are in
`target/qualification-v0.0.34/peruser-msi/`.

In the `AR-PerUser-MSI` clone, the medium-integrity standard-user
installation returned 0 with the target account signed in. The same
operation before desktop sign-in failed with MSI 1401 while writing the
user registry hive. The app installed into LocalAppData and made no
Program Files copy. The shell hash matched the release payload.
Real-time Defender protection was on with definitions 1.463.549.0 and
engine 1.1.26110.3. The guest reported zero 1116/1117 events for this run.

The standard user launched the retained 0.0.32 NSIS build and created
its database, closed it, uninstalled NSIS with data retention, then
installed the MSI. Both installer operations left the database
byte-identical. The 0.0.34 MSI app opened the saved desktop canvas.
MSI uninstall removed the new executable and preserved the database.
Restoring the pre-upgrade database and reinstalling 0.0.32 succeeded,
with a byte-identical restored database. Screenshots:
`peruser-legacy-ready.png` and `peruser-msi-ready.png`.

This was a local transfer and a manual migration across installer
families. The MSI still needs the browser-origin Defender gate, release
build integration, missing-WebView2 coverage and resolution of WiX
validation warnings (ICE03 bootstrapper command length, ICE40 explicit
reinstall mode, ICE61 downgrade rule, and ICE90/91 per-user paths).
The only WebView2 case exercised had the runtime present. The prototype
remains local.

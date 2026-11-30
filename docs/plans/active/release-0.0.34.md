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
on the final `6fa4dc71...` shell bytes because the owner's live
`audiorouter-shell.exe` (PID 14740) occupied `\\.\pipe\audiorouter-control`
during gameplay. Attended OS scaling (F3), device unplug/sleep (F1), live-audio
language switch (F6), clean-Defender/MOTW, VM installer lifecycle on these exact
bytes, second PC, fluent human review (I2/G1), five-user study (I1), outside UI
grading (I3), signing (B1) and the deferred eight-hour soak (C3) remain open.

Rollback: close AudioRouter before downgrading to `v0.0.33`; restore a pre-v5
configuration backup if returning to a schema-v4-only build.

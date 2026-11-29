# 0.0.34 app-only preview

The owner requested one PR collecting the continuity, app-only candidate and
attended frontend work, a patch version bump, and a local gaming preview.
Base: main at caf2f8b75, including the recorder and comparison fixes from #208.

- C1 (ARCH-08/CAP-04/NFR-03): retain the six passing runs and the documented
  process overlap in the [continuity record](evidence/2026-11-28-c1-cable-a-continuity.md).
- API-07, REC-08/09 and STATE-07: retain [post-#208 qualification](evidence/2026-11-28-app-candidate-208.md)
  against the measured 0.0.33 source and bytes.
- UI-02/04/05/08/11/12/17/36 and L10N-07: retain the
  [attended results](evidence/2026-11-28-attended-ui-gates.md). F4/F5 passed on
  the earlier candidate. F3 failed on French status-pill overflow; F1/F6 are
  pending, and F2 remains skipped by the owner.
- DIST-02/03/06/07: synchronize app version metadata to 0.0.34, verify locked
  manifests, docs and contract drift, build the Windows shell and sidecars,
  and check the built app with disposable state. Retain the earlier installer
  and its checksum. Verify exact version and hash before handing over the preview.

Rollback: close the preview before launching the previous build. To return to a
build that supports only database schema v4, use a matching pre-migration
backup. This PR prepares a preview and release version; signing and packaging
for publication have separate qualification and authorization.


## Local preview results

Windows release desktop build from the 0.0.34 source at 7a65bfe0f completed
with the shell, CLI and four workers. The shell reports 0.0.34, is newer than
the built UI, is unsigned, and has SHA-256
`DEEC0A36818F6445E1C81465CA0686C34189D678173B4155CB239D006914BC7A`.
The earlier 0.0.33 installer still matches its recorded hash.

First launch passed with disposable database, AppData and WebView paths.
The backend answered status.get in 80 ms and denied raw device-consent
requests. The real packaged-shell baseline passed initial launch and
restart. Its local evidence is in target/preview-0.0.34/packaged/qualification.json.
No live audio, installer lifecycle or attended checks were run on 0.0.34.

Documentation acceptance, both Rust format checks, locked Cargo metadata for
all three manifests, contract drift, UI typecheck/build, lint and format
passed. Vite reported chunk-size and dependency module-directive warnings;
the bundle completed and passed the packaged launch and restart checks.
This metadata-only version bump leaves bundle splitting and dependency
behavior as currently configured.

## Light canvas correction

The owner reported a black canvas in Light mode on the Windows 0.0.34 preview
(M05, UI-02/UI-11). Reproduced in Edge with React Flow resolving its vendor
background to #141414 under a dark color scheme. Keep the canvas wrapper in
charge of the background, verify all three themes in Edge, and rebuild the
embedded UI for the preview. Roll back the CSS and its browser regression
together. Device and runtime behavior are outside this change.

On Windows Edge, the regression first measured the covered surface as
`rgb(20, 20, 20)`. After the fix, the React Flow container and grid are
transparent in all three themes. The reviewed screenshots show the pale
gradient in Light, slate in Dark, and black in High contrast. All three
browser cases, UI build/typecheck, lint, format and docs acceptance passed.
The rebuilt 0.0.34 shell in `target/light-canvas-preview/release` loaded the
corrected embedded CSS in native WebView2 with a disposable profile and private
pipe. Its SHA-256 is
`75DAF204DD792771CED3D408CE7146A285EFA906A094129A6795899C37D51310`.
The original running preview stayed open during verification.

## Additional appearance presets

Add Neon Cyber Punk, Hacker and Golden Olive to the built-in Appearance picker
(M05, UI-11, L10N-01). Reuse the custom palette renderer and existing theme
preference. Verify selection, reload and the canvas and Properties surfaces in
Edge. Roll back the preset entries and picker wiring together; stored unknown
theme IDs fall back to Dark.

Windows Edge passed all three preset selection/reload cases and the three
existing canvas theme cases. The preset screenshots were checked on both the
canvas and Properties. Twenty focused preference, custom theme and contrast
tests passed, including the existing contrast rules for each preset. UI
typecheck/build, lint, formatting, the three language catalogs and docs
acceptance passed. Live audio was outside this presentation-only check.
The local 0.0.34 shell at `target/theme-presets-preview/audiorouter-shell.exe`
loaded the final preset bundle in WebView2 on a private pipe and disposable
profile. Its SHA-256 is
`3918AF4E49B9502024FCAE067313995F1578745B4D3E64D278CA841998E30900`.

PR #209's [Edge shard](https://github.com/MrDesjardins/audiorouter/actions/runs/46221527850/job/141217851031)
failed because the custom-theme import/export test counted the original
built-in choices. The assertion now checks the exact custom entries before
and after deletion. Windows Edge passed all 12 cases in
`workbench-organization.pw.ts` and `appearance-presets.pw.ts` together.
The changed test also passed Prettier and ESLint. The desktop preview bytes
are unchanged by this test correction.

### Update checks in the desktop preview

Reproduce the UI-18 release request in the desktop entry page. The Tauri
policy permits GitHub's API, but the entry page adds a second policy that
restricts connections to the app origin. Align the entry policy for the
public release-list request, run a network-free browser regression, and
verify the rebuilt WebView against GitHub with a disposable profile.
Rollback is limited to the entry policy and its regression.

The old 0.0.34 build reproduced the failed check and WebView2 logged the
entry-page policy block. The rebuilt shell received HTTP 200 from the real
GitHub endpoint, recorded a successful check and found no newer release.
Both runs used disposable profiles and a private control pipe. The rebuilt
shell is `target/update-check-preview/audiorouter-shell.exe`, SHA-256
`D2B274992BBBD11B4A182D4D3C7F04479B84B6007975C963D337886878CCF1B7`.
The new browser test failed before the fix and passed afterwards alongside
the six existing update-notice tests. UI lint and format passed.

### Windows probe compile repair

The PR's probe-build job found three calls to the private recorder helper
after #208 (REC-08, ARCH-04). The Windows probe now dispatches the same arm,
start and stop operations with explicit session and recorder IDs, supplying
frames only for start and stop. The control crate retains recorder ownership.
Rollback restores the prior probe source and its known compile failure.
The exact Windows CI `probe-build` check passed locally, including the
native C++ acceptance build. The Rust probe also linked, and the control
crate's dispatcher test exercised arm, start and stop on attached recorder
nodes. The live audio probe was not run.

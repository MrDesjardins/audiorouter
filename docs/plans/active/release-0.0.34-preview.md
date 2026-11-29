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

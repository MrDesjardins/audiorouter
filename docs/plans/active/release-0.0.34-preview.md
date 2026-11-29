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

# Release 0.0.33 (2026-11-28)

## Objective and authority

Owner requested a new release version. Prepared the existing 0.0.33 version
from merged main a48e76d28 as an unsigned experimental app-only GitHub draft.
DIST-05 requires a separate human publication action. No driver, live audio,
owner-profile changes, deferred soak or new PR is in scope.
Requirements: DIST-01/05/06/07/08, ENG-04/05, M08.

## Prerequisites and decisions

Read M08, the distribution and qualification runbooks, current plan and the
app-candidate integration plan/evidence. Latest published version is 0.0.31;
0.0.32 was never tagged. All initial current-branch commits are ancestors of
main. Preserved unrelated driver notes and untracked build directories in the
original checkout. Used the isolated release/0.0.33 worktree. Version metadata
already matched; no application code or version bump was needed.

## Ordered tasks and results

1. Verified merged source, matching version metadata and release-note scope.
2. Ran documentation/release/static/UI checks; prior full Rust/Clippy evidence
   remains in app-candidate-integration.md, distinct from this run.
3. Tagged merged main as v0.0.33, built complete app-only assets from clean tagged
   inputs and verified hashes, provenance, SBOMs and bundled companions.
4. Exercised the exact shell with isolated database/WebView profiles.
5. Pushed the tag, created an unpublished draft prerelease and downloaded every
   asset again for independent verification. No PR or publication occurred.

## Validation and evidence

Windows 11 Home build 26300, Node 22.22.3, WebView2 158.0.4370.45, Rust 1.96.0.
Source: a48e76d28e286ca2e11e8261a3cad4a1499f2fb6. Tag: v0.0.33.
All paths below are relative to this release worktree.

- Docs acceptance: 335 Markdown files, 1,970 links passed.
- Contract drift: 157 methods, 38 kinds, 20 processors, 24 event categories passed.
- Both Rust format checks, contract typecheck, UI typecheck/format/lint passed.
- UI unit tests: 137 files, 1,210 tests passed (`target/release-ui-tests.log`).
- `node tools/quality/verify.mjs --checks release-tests` passed. Synthetic
  recorder cleanup warnings are deliberate fault fixtures, not product failures.
- PR #207 final-head check inventory had zero annotations; several checks were
  skipped on that documentation-only head. No new PR was opened.
- `prepare-artifacts.ps1 -AppOnly -ReleaseTag v0.0.33` produced the package;
  `verify-artifacts.ps1` passed independently on local and downloaded assets.
  `target/release-build.log` captures the full build. The outer PowerShell 5.1
  redirected invocation returned 1 after successful preparation and recorded
  native compiler stderr as NativeCommandError. This is retained as a command
  limitation; preparation is established by the completed manifest and separate
  verifier, not by claiming that outer command passed.
- Build warnings: unsigned bundling is intentional; Vite chunk-size, React
  `use no memo`, and Stream Deck Zod annotation/circular-dependency diagnostics
  remain recorded. No bundler/dependency change was included in release work.
- Exact packaged smoke passed launch/native bridge/save/restart/graceful quit
  with a clean source tree, isolated profiles, device access denied, no uncaught
  UI errors and both owned processes exited 0. Evidence:
  `target/release-smoke/result.json`.
- Embedded UI timestamp 18:53:32 UTC precedes shell 18:54:17 UTC.
- Installer: `target/releases/0.0.33/AudioRouter_0.0.33_x64-setup.exe`,
  24,560,069 bytes, SHA-256
  `734745fb2a3310874329bfede118dd834d65db7452f4fb6cf6cd4e40ebd8788d`.
- Shell SHA-256:
  `668ef6ba64c8a2781c471f733ba56b6a10787b6278c545cee48d9fee4030a0cb`.
- Manifest records unsigned, includesDriver false and publicationReady false.
  All 15 GitHub assets were downloaded to `target/release-download-0.0.33`;
  their verifier passed and downloaded/local manifest hashes match.

Draft: [AudioRouter v0.0.33](https://github.com/MrDesjardins/audiorouter/releases/tag/untagged-470ff68f9ff761405a3e).
Notes: `target/release-notes-0.0.33.md`. Manifest and SBOMs accompany the draft.

## Risks and rollback

Unsigned trust/Defender, installer VM lifecycle on these exact bytes, attended
UI/hardware, second-PC and signing gates remain open. No installer was executed
and no live audio was started. The eight-hour soak stays deferred. Prior
candidate results do not qualify newly built bytes. Never replace published
assets; retain previous installers and compatible configuration backups.
Worktree cleanup uses only the prescribed script after merge. No owner data
was changed and no rollback of owner data is authorized.

## Next action

Owner explicitly requested publication on 2026-11-28. Rechecked the draft's
15 assets and installer digest against the verified candidate, then published
with `gh release edit v0.0.33 --draft=false --prerelease`. GitHub confirms
isDraft false, isPrerelease true, publishedAt 2026-11-28T19:44:35Z.
Published release: [v0.0.33](https://github.com/MrDesjardins/audiorouter/releases/tag/v0.0.33).
This supersedes the draft-only status above; no assets were replaced and no
open qualification gate was passed by publication. Next: the outstanding M08
installer/trust/attended qualification tasks in human-gated-tasks.md.

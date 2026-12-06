# Frontend review fixes — 2026-12-05

## PR #238 post-merge regression follow-up

- **GRAPH-01 / STATE-03:** Load a legacy saved route with duplicate 128-byte
  UTF-8 edge IDs. Make the repair fit the byte budget and preserve IDs already
  in the document, including ones that occur later.
- **API-07:** Seed the durable journal with pre-guard Start and Stop hashes;
  dispatch unchanged retries after reopening storage. Preserve the hash when
  the guard is absent and include the guard when it is supplied.
- **HTTP-08:** Remove the pinned route with another route still available.
  Keep the selection controls visible without generating or sending to an
  implicit fallback. Verify explicit repinning in the component and browser.
- Run focused Rust and UI checks on Windows, the request-builder browser tests
  in all three themes, contract drift, and documentation acceptance. No audio
  device, driver or credential is needed. Rollback: revert the follow-up commit.

Windows results: storage tests (125 passed, one OneDrive test ignored), the
12 `recorder_play_tests`, and the default MCP reachability test passed. The
durable replay regression distinguishes an expired runtime Start from a hash
conflict and checks both historical Stop encodings. The final UTF-8 repair
regression also passed after replacing the first truncation implementation
with one compatible with Rust 1.85. Both Rust format checks and all-target,
all-feature Clippy passed for the workspace and shell. Contract drift passed.
UI lint, typecheck, format, production build and 16 focused tests passed.
The request-builder Playwright suite passed all 10 cases after the test
triggered an inventory refresh following the external deletion (the current
route's event subscription does not receive other routes' delete events).
The suite captures the missing-pin state in dark, light and high-contrast;
screenshots were not manually inspected. The Vite runner deprecation, bundle
size, React compiler runtime directive and React Flow attribution diagnostics
are from unchanged tooling or app-wide settings; no changes to those here.
Next: review PR #238's CI results. Live audio and the packaged shell were not
run for these storage, API and browser changes.

## Objective

Implement the frontend findings from
[the 2026-12-05 frontend code review](../future/2026-12-05-frontend-code-review.md)
on branch `review/frontend-code-review-2026-12-05`. This is a review follow-up:
the review's code-traced findings are reproduced first, then fixed, each with a
focused regression. The Rust backend is out of scope except for the two
coordinated contract changes below.

Requirements: UI-01/03/09/10/11/13/14/15/17/25, HTTP-08, API-02/04/05,
REC-04/10, and the [editor invariants](../../operations/editor-invariants.md).

## Decisions recorded

- **FE-001, owner 2026-12-05.** Send now deliberately targets the displayed
  route and shows that route next to the action. Generated JSON/curl/PowerShell
  examples stay dynamic in Follow mode (omit `sessionId`). The immediate send
  adds the displayed `sessionId` to the body; it does not change the builder
  text.
- **FE-002, owner 2026-12-05.** Extend the existing `recorders.stopRecording`
  with optional `expectedRecorderId`. The UI owns the Sound Check timer and
  adapter; the backend thread owns the Rust guard, schema/registration and
  generated outputs. The UI regression uses a typed mock until the backend
  field lands, then real-backend verification is handed off.
- **FE-015, coordinator 2026-12-05.** The contracts change (required
  `idempotencyKey` on the six recorder lifecycle methods) is sent to the
  backend thread for the shared contract diff. This branch makes the UI
  adapter always include keys and requires them at the `UiBackend` boundary;
  the type-level contract assertion lands after consolidation.
- UI adapter changes only for FE-002/FE-015. No Rust, driver, VM, live audio
  device or shell launch in this plan.

## Prerequisites and constraints

- Preserve the untracked review document at
  `docs/plans/future/2026-12-05-frontend-code-review.md`.
- No subagents, pushes, PRs, live audio devices or driver/VM changes.
- Distinguish reproduced findings from code-traced ones in the batch record.
- Use the real entry point for regressions (App handlers, `ControlPlane`
  dispatch is backend-owned, Tauri bridge, or the exact UI request).
- Keep each batch focused and reviewable; save progress here after each batch.
- High-risk App lifecycle diffs are left clearly described for coordinator
  review.

## Ordered batches

1. **Batch E — independent small guards (FE-012, FE-016).**
   - FE-012: use `optionalLocalStorage()` for the plugin drop write.
   - FE-016: move the JSON-RPC `2.0` check into the shared response guard.
2. **Batch A — draft ownership (FE-003, FE-004, FE-017).**
   - FE-003: write the draft's own id/revision into the recovery envelope.
   - FE-004: scope the older-edits offer to its session.
   - FE-017: structurally decode nodes/ports/edges before restoring.
3. **Batch B — late media/recording work (FE-005, FE-007, FE-008, FE-009).**
   - FE-005: capture the target session for Soundboard import assignment.
   - FE-007: one recording-inventory owner keyed by session and generation.
   - FE-008: token-guard sound previews after close/unmount.
   - FE-009: assign Audio File media id/name as one draft change.
4. **Batch F — network field and picker behavior (FE-010, FE-013, FE-014).**
   - FE-010: validate IPv6 through the URL parser after the character filter.
   - FE-013: reserve stable network status/sender slots.
   - FE-014: contain and restore focus in the sound picker.
5. **Batch D — switch and counter isolation (FE-006, FE-011).**
   - FE-006: hold one switch transaction through adapter cleanup.
   - FE-011: drop retired counter publications and stabilize the poll key.
6. **Batch C — chosen audio target (FE-001, FE-002).**
   - FE-001: show and send the displayed route for Send now.
   - FE-002: pass the expected recorder on Sound Check stop; no retry after a
     definitive refusal; import the original take only.
7. **FE-015 UI half.**
   - Require keys in the `UiBackend` lifecycle methods and always include them
     in payloads. Contract type assertion waits for the backend thread's
     shared contract diff.

## Validation matrix

- UI code: `npm --prefix ui run format`, `format:check`, `lint` (zero
  warnings), `typecheck`, `typecheck:all`.
- Focused Vitest: the spec named in each finding, plus the touched App tests.
- Playwright only for FE-012/FE-013/FE-014/FE-001/FE-006 when the guarded
  fixture already exists; otherwise record the browser gate as remaining.
- Visual: dark, light and high-contrast for FE-001, FE-007, FE-010, FE-013 and
  FE-014. No screenshots into tracked directories.
- Contracts: `npm --prefix contracts run typecheck`; `check:drift` only after
  the backend thread's contract change (it invokes Cargo).
- Record every command, result and unrun gate here.

## Rollback

Revert the individual batch commit. Keep each batch's regression test with the
code it exercises. No data migration is introduced.

## Next action

Batch E first, then A; record results here after each batch.

## Progress log

- 2026-12-05: Plan created. Began code tracing for FE-003/008/012/016.
- 2026-12-05 — Batch E (FE-012, FE-016) implemented.
  - FE-012: plugin drop now writes through `optionalLocalStorage()`.
  - FE-016: `isJsonRpcResponse` requires `jsonrpc: "2.0"`; `host.test.ts`
    adds missing/1.0 result and error replies plus a valid reply.
  - Browser check for the denied-storage plugin drop remains (Playwright
    `drag-place.pw.ts` needs the guarded fixture; not run here).
- 2026-12-05 — Batch A (FE-003, FE-004, FE-017) implemented.
  - FE-003: recovery envelope uses the draft's id/revision and refuses a
    mismatched draft/session id. Regression in `draftRecovery.test.tsx`.
  - FE-004: the older-edits offer carries its route, is dormant on another
    route, and both actions re-check the captured route. Regression in
    `App.sessionSelection.test.tsx`.
  - FE-017: `decodeStoredDraft` canonically validates nodes, ports, edges and
    parameters and uses the compile-checked node-kind registry. Regressions in
    `draftRecovery.test.tsx`.
- 2026-12-05 — Batch B (FE-005, FE-007, FE-008, FE-009) implemented.
  - FE-005: `SoundboardController.assign` takes the captured session and
    returns assigned/refused; App checks the current session/draft and node;
    upload reports success only after assignment. Regression in
    `soundboardEditor.test.tsx` (deferred upload across a switch).
  - FE-007: one recording-inventory owner keyed by session and generation;
    session/event/mutation reads use it; current-session rows are derived;
    loading/error states added to `RecordingWorkbench`. Regression in
    `App.sessionSelection.test.tsx` (late A rows cannot replace B).
  - FE-008: preview tokens invalidate on close/unmount and before each create
    or start; the latest request wins. Regressions in `soundboardEditor.test.tsx`.
  - FE-009: Audio File media id/name are one validated draft change through
    `changeAudioFileMediaOn` and `onSetMedia`; over-limit names refuse both.
    Regressions in `AudioFileNodeEditor.test.tsx` and the App undo path is
    covered by the focused test structure.
- 2026-12-05 — Batch F (FE-010, FE-013, FE-014) implemented.
  - FE-010: IPv6 literals go through the URL parser after the strict
    character filter. Table and draft-writing regressions in
    `NetworkNodeEditor.test.tsx`.
  - FE-013: receive status and sender slots are always rendered with reserved
    heights; waiting state plus disabled action. Browser three-theme geometry
    check remains.
  - FE-014: the picker captures/restores focus, contains Tab/Shift+Tab with a
    live query and consumes Escape; component-local heading id. Focus
    regression in `soundboardEditor.test.tsx`.
- 2026-12-05 — Batch D (FE-006, FE-011) implemented.
  - FE-006: one switch transaction holds `sessionBusy` through adapter release,
    rechecks source session and draft before stopping/publishing, and publishes
    only the accepted generation. Regression in `App.sessionSelection.test.tsx`
    (held diagnostics; Play disabled; second switch refused).
  - FE-011: retired native counter reads cannot publish or clear; stable
    content key for active IDs. Regressions in `useNativeCounters.test.tsx`.
- 2026-12-05 — Batch C UI (FE-001, FE-002) implemented.
  - FE-001: Send now adds the displayed `sessionId` and shows the target
    session; generated Follow text stays dynamic; a missing pinned route no
    longer falls back. Regression in `ApiRequestBuilder.test.tsx`.
  - FE-002 UI: Sound Check passes `take.recorderId` as `expectedRecorderId`;
    a resolved failure is definitive (no retry) and imports only the original
    completed row. Regressions in `AudioFileNodeEditor.test.tsx` and
    `backend.test.ts`. The Rust guard/schema and real-backend run belong to the
    backend thread.
- 2026-12-05 — FE-015 UI half implemented: the six `UiBackend` lifecycle
  signatures require a key and live adapters always include it. The
  contracts-level required-key change and `expectTypeOf` assertion are the
  backend thread's shared contract diff; this plan retains the precise change
  below.

## Checks run (2026-12-05)

- `npm --prefix ui run typecheck` and `typecheck:all` — pass.
- `npm --prefix ui run format:check` — pass.
- `npm --prefix ui run lint` — pass, zero warnings.
- `npm --prefix ui test` — 141 files, 1,287 tests pass.
- Focused `host`, `draftRecovery`, `AudioFileNodeEditor`, `NetworkNodeEditor`,
  `ApiRequestBuilder`, `soundboardEditor`, `soundboardControls`,
  `useWorkspaceEvents`, `useNativeCounters`, `backend`,
  `App.sessionSelection`, `App.lifecycle`, `App.accessibility`,
  `uiReviewRegressions` — pass.
- `npm --prefix contracts run typecheck` — pass.
- `npm --prefix ui run i18n:check` — pass (3 catalogs, 3,848 messages).
- `powershell -NoProfile -ExecutionPolicy Bypass -File .\tests\acceptance\docs.ps1`
  — pass (366 Markdown files, 2,179 links).
- The two new `ui/e2e` specs are included in `typecheck:all`, `format:check`
  and `lint`, but were not run (no `e2e_backend.exe`).

## Remaining gates and handoffs

- **FE-002/FE-015 contract integration: done.** Backend PR #236
  (`review/backend-code-review-2026-12-05`, head `80fef8a2a`, base
  `main`) supplies FE-002: optional `expectedRecorderId`, the
  `mismatch` result state/IDs, and the Rust guarded Stop. This branch is
  rebased onto that head, the local FE-002 intersection is removed, and
  `AudioFileNodeEditor` treats `mismatch` as definitive. FE-015's required
  `idempotencyKey` change is carried by this frontend PR in
  `contracts/src/index.ts` because it would break the backend-only build
  before the UI adapter change; `backend.test.ts` asserts the required
  keys and the optional guard. `contracts` typecheck and `check:drift`
  pass on this side.
- **Browser gates not run here:** FE-012 plugin drop with a denied storage
  getter (`e2e/drag-place.pw.ts`, added); FE-013 network footer geometry in
  three themes (`e2e/network-receive-hint.pw.ts`, added); FE-001 dirty-A /
  external-B real-backend sequence; FE-006 session web suite; FE-007 recording
  library three-theme visual check; FE-009 `media-and-routing` real-backend
  run. These need the guarded `e2e_backend` build (heavy Rust) and/or the
  owner's browser session. The added specs were formatted, linted and
  typechecked but not executed because `target/debug/examples/e2e_backend.exe`
  was absent and the owner asked to avoid heavy Rust builds.
- **Visual/guide gates:** FE-001 target label, FE-007 loading/error, FE-010
  validation, FE-013 slots, FE-014 focus need dark/light/high-contrast review.
  No guide video was refreshed because no tool Properties workflow changed
  materially; FE-002's Sound Check is the exception to revisit when backend
  feedback text changes.
- **High-risk App diffs for coordinator review:** `switchSession`,
  `refreshRecordings`, the recording effect/event routing, the
  `changeAudioFileMediaOn` integration in `PropertiesPanel`, and the Soundboard
  assign signature.

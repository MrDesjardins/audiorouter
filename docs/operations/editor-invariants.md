# Editor state invariants

Requirements: UI-02/11/16/17, ENG-01/02. These invariants describe the editor's
existing ownership boundaries and guide regression tests. They do not grant
the renderer graph validation or audio authority.

## Ownership and lifetime

Click a library tool or press Enter to add it at the center of the current
view. If another card occupies the center, the new card lands in the nearest
free space. The canvas pans at the same zoom if the card would be clipped.
The dashed outline stays until you interact with the card or add another
tool. Drag from the library to choose an exact position. Only the position
is saved. See `ui/e2e/node-placement.pw.ts`.

- The backend owns saved graph identity, revisions, parameters, connections,
  authorization and runtime state. A draft edit uses backend plan/commit before
  becoming authoritative. A graph undo cannot be replaced by a layout undo.
- Per-session local presentation owns group annotations, node coordinates,
  requested sizes and connector sides. Editing it never changes routing,
  graph revision, recording state or the Save route indicator.
- Layout history belongs to one visible session and is bounded to 20 entries
  in each direction. Switching sessions clears it; an old session snapshot or
  gesture cannot apply to another session. History snapshots own their arrays
  and nested values; later caller edits cannot modify an undo point.
- Selection, open menus, measurements and in-progress gestures are transient.
  A gesture freezes ownership and initial geometry. The app-local tool
  clipboard has window lifetime and deliberately survives session switching;
  pasted nodes receive new IDs and omit connections and sidechain references.
- Switching sessions requires a clean draft: Save or Revert edits first.
  An active-session change from MCP or another client leaves a dirty editor
  on its current session with a visible explanation. Confirmed deletion is
  deliberate discard; deleting the selected session also clears its default
  API target until another session is selected or created.

## Commands and restore

- The window's Undo, Redo and their shortcuts act on the newest change, whether
  a route edit or a layout change. Each history restores only its own data, so a
  layout undo never stands in for a route undo; the older one follows on the next
  press. Undo layout and Redo layout reach only the layout history.
- Connection bends are a local appearance option across sessions. The curve,
  action bar and animated signal follow the same path. The + menu scrolls
  independently of canvas zoom.
- Drag, resize, alignment, distribution, size matching, connector-side edits,
  right-panel width and Arrange use one layout history path. Resizing several
  selected groups is one step. Undo arrange is a temporary shortcut
  to that path, with the same redo semantics. A later edit or history restore
  retires the shortcut.
- A no-op never adds a history entry or clears redo. Missing connector-side
  preferences mean the same as explicit right-source/left-target defaults.
  A real new layout edit clears redo. Changing group lock/carry options is a
  presentation setting; history does not revert the user's current lock/carry.
- Undo and redo restore only geometry/preferences for objects still present
  with the same identity. They cannot resurrect deleted nodes/edges or discard
  newer objects and their preferences. Backend-created IDs identify objects;
  presentation code must use own dictionary keys, including unusual IDs.
- A restore that would move or resize a currently locked group rejects the
  whole command and leaves both history stacks intact. Unlocking permits retry.
  Movement/size commands preserve locked frames and usable content minima.
- Membership means full enclosure by the smallest containing group, with
  stable ID tie-breaking. Strictly larger parent area prevents cycles. Moving
  a carrying ancestor translates each descendant once, preserving offsets;
  selecting a child too must not double its displacement. A locked descendant
  blocks carrying its ancestor. Resizing a frame leaves contents still.

## Failure boundaries and evidence

Optional layout storage reads/writes may throw. Null, scalar, array, malformed,
out-of-range and legacy values must not crash the editor. Keep valid entries
where possible, bound parsing/geometry, and never spread unchecked persisted
fields into geometry identities. Import validation remains backend-owned.

Position, size and connector codecs retain only their declared fields and
entity IDs of at most 128 UTF-8 bytes (the backend's bound). JSON is limited to
1,048,576 characters before parsing. Ordinary saved records remain compatible;
oversized records use defaults and oversized writes leave the prior value.
The storage accessor catches a denied getter as well as read/write failures.

Executable coverage:

- [Pure history model](../../ui/src/canvasHistory.test.ts): immutable snapshots,
  session rejection, no-op/redo, atomic lock rejection, surviving/new/deleted
  identities and prototype-shaped keys. Five fixed seeds each run 400 actions
  against a separate coordinate/connector reference model. A failure prints
  seed and action prefix. Retain a minimal failing sequence as a named test.
- [Geometry](../../ui/src/canvasGeometry.test.ts): nested/overlapping groups,
  carrying, bounds, locks, alignment, size and distribution.
- [Persistence](../../ui/src/layout.test.ts) and
  [groups](../../ui/src/CanvasGroups.test.tsx): malformed/legacy data and
  per-session ownership.
- [Browser history](../../ui/e2e/canvas-layout-review.pw.ts),
  [session transitions](../../ui/e2e/canvas-layout-session.pw.ts),
  [layout](../../ui/e2e/canvas-layout.pw.ts) and
  [clipboard](../../ui/e2e/canvas-clipboard-regressions.pw.ts): real adapter and
  event interleavings. Three-theme scenarios establish browser appearance;
  packaged WebView2, Narrator and real audio remain distinct evidence.
- [Draft selection safety](../../ui/e2e/session-draft-safety.pw.ts) and
  [selection events](../../ui/src/App.sessionSelection.test.tsx): picker and
  external selection preserve dirty drafts without stopping audio; Save or
  Revert permits subsequent selection.

The generated geometry suite covers 600 nested gestures under fixed seeds.
The persistence corpus checks 300 generated records and canonical round-trips.
Nightly coverage adds a seed derived from `github.run_id` while keeping all fixed
PR seeds; reproduce with `AUDIOROUTER_TEST_SEED=<run ID>` and the same tests.
Logs print the bounded seed and failing action prefix/sample. Remaining Q2
work in the [quality plan](../plans/archived/2026-11-24-application-quality.md) includes
broader import/failure interleavings and permanent minimized fixtures for new
failures. A test count alone does not establish those unrun gates.

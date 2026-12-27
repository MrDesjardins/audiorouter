# 10 — Public local API and transaction contract

Milestone ownership: M01 protocol/discovery/transactions; M02–M06 extend node/resource capabilities; M07 event/retry/parity hardening. No feature may wait until M07 to acquire its basic API.

## Transport and schemas

The baseline application protocol is JSON-RPC 2.0 over a local Windows named pipe. The pipe is scoped to the authenticated Windows user/logon context, rejects remote clients, and uses explicit ACLs. Desktop shell, CLI, and MCP adapter use the same endpoint and generated client contracts. The user-authorized optional [localhost HTTP adapter](16-local-http-api.md) forwards to this same backend. Network access is limited to the opt-in
local-network listener of HTTP-09; internet-facing HTTP remains excluded.

Use UTF-8 messages framed by a 4-byte unsigned little-endian length, maximum 4 MiB, then exactly that many bytes. Reject malformed/oversized frames before allocation. JSON-RPC batches are supported with at most 32 requests, processed independently in supplied order; a batch is not a graph transaction. Mutating notifications without request IDs are rejected at the application boundary because callers need a result. Document this restriction in protocol discovery. [JSON-RPC 2.0](https://www.jsonrpc.org/specification) provides request/result/error semantics; framing and methods here are AudioRouter decisions.

A request may carry an optional top-level `requestId` member beside `jsonrpc`, `id`, `method` and `params`: a correlation ID of 1–32 characters from `[A-Za-z0-9-]` that names one user action or adapter request in the shell, backend and MCP logs (P2-3). It is diagnostic only: it never changes dispatch, authorization or idempotency, an invalid value is dropped rather than logged, and backends that predate it ignore the unknown member. The desktop window sends a fresh one per request, the tray and HTTP adapter one per action or HTTP request, and the MCP adapter one per tool call.

M01 shall produce machine-readable method and node schemas, golden request/response fixtures, a versioned generated TypeScript client, Rust types, and readable reference documentation. This file is the design contract, not a substitute for those generated schemas.

## Requirements

`meters.reset` takes sessionId/nodeId and clears one prepared Meter's held
peaks, clipping counters and observed-frame count through SessionControl.
It is a runtime statistics mutation without persistence or graph changes;
it is not a recorder/capture operation. All adapters expose the same method.
Meter diagnostics retain peakDb as held sample peak for compatibility and add
currentPeakDb/channelCurrentPeakDb, observedFrames and sampleRateHz. Duration
is channelClippedSamples / sampleRateHz; channel durations may overlap.

- **API-01 — Discovery.** `system.describe` returns protocol/schema versions, build, supported methods with input/output JSON Schemas, permission scopes, node registry versions, limits, event types, and unsupported capability reasons. Include descriptions, units, ranges, defaults, examples, and side-effect classification. Discovery is usable offline before any session exists.
- **API-02 — Identity/versioning.** Resources use UUID-like opaque IDs; clients never resolve an ambiguous label silently. A handshake negotiates major/minor API versions. Unknown major versions fail without mutation; additive minor fields are tolerated. Persisted session schema version is independent of transport version.
- **API-03 — Reads.** Queries provide authoritative snapshots with config revision, active runtime revision, generation, timestamp, and stale/availability indicators. List methods accept cursor pagination with default 100/max 500 records. Route inspection reports actual desired and running paths where activation is pending. Its path result is bounded to 500 entries and includes `complete: false` when additional provenance paths were omitted; consumers must show that result as partial rather than infer completeness.
- **API-04 — Graph planning.** `graph.plan` takes a session ID, base revision, ordered typed operations, and proposed client-created IDs. It validates the complete candidate, resolves capabilities, and returns a plan ID, canonical diff, dependencies/assumptions, permission requirements, affected routes, warnings, estimated latency, and expiry. Planning may inspect resources but shall not capture audio, create files, install drivers, or activate the graph.
- **API-05 — Commit.** `graph.commit` supplies plan ID, base revision, idempotency key, and acknowledgments for specific warning IDs if required. Recheck revision, device generation, capabilities, and permissions. A plan expires after five minutes or relevant resource changes. One accepted commit produces exactly one session revision; conflicting clients receive `revisionConflict` and latest revision, never last-writer-wins overwrites.
- **API-06 — Atomicity boundaries.** Graph topology/parameter edits commit together. Driver lifecycle, app selections, recording start/stop, file operations, and startup registration are explicit operation resources outside graph atomicity. A plan that needs them returns ordered prerequisite operations; it cannot pretend an OS install or file write is reversible by graph rollback.
- **API-07 — Durable outcomes.** Every mutation has an idempotency key scoped to authenticated client and method. Store request hash and outcome for at least 24 hours; same key/different payload returns `idempotencyConflict`. After a transport timeout, `operations.get` or a same-key retry reveals the prior outcome and never repeats the side effect. A same-key retry always replays the recorded outcome verbatim within one backend lifetime, even if the route was later stopped or started under another key. A recorded outcome from an earlier backend lifetime that claims a live runtime state (a route that was playing, a recording that was running, a recorder that existed, a privacy mute) is refused with `idempotencyConflict` and a message that AudioRouter restarted since the request; the caller sends a new request with a new key. Use a new key for each new runtime action; reuse a key only to retry that same request. Long operations return an operation ID with stage/progress/cancellation limits.
- **API-08 — Events.** Support `events.subscribe` with session/resource filters, event categories, and after-sequence cursor. State events have increasing sequence, backend epoch, resource revision, and operation ID. Retain 10,000 state events or 15 minutes, whichever bound is reached first. `nextSequence` is the last event inspected by the bounded page (or the latest retained sequence when the page is short), so a full page can be resumed without skipping retained events. A lost cursor returns `resyncRequired`; clients fetch a snapshot. Meter events are lossy/coalesced and not replayed.
- **API-09 — Errors.** Errors have a stable application code, readable message, JSON field path, relevant resource IDs, retryability, and suggested remediation. A `permissionDenied` refusal also names the required `permissionScope`, so an adapter can offer the right recovery without reading the message. No raw filesystem secrets or stack traces in normal responses. Distinguish unsupported, unavailable, access denied, conflict, invalid, budget exceeded, failed, and canceled.
- **API-10 — Undo.** Store enough bounded history for at least 100 graph commits per session. Undo/redo produces a new revision through plan/commit and validates the current base. Show the inverse diff, account for intervening changes, and refuse ambiguous inversion. Graph undo cannot restore deleted files or undo an external application setting.
- **API-11 — Control/telemetry load.** Rate-limit each client to 20 mutation requests/second with bounded bursts of 40 and `rateLimited` retry hints. Coalesce slider updates client-side. Limit meter subscriptions to 30 updates/second per client. Slow clients lose metering first; state-event overflow triggers resync rather than unbounded queues.
- **API-12 — No private feature paths.** Device provisioning, recorder actions, plugin scans/state, startup, emergency mute, imports, and all graph edits have documented methods. The shell may pick a file or display OS dialogs; resulting authorized paths/choices go through the backend. Automated parity tests compare all adapters against the same fixtures.

## Minimum method families

| Methods | Contract and important result |
| --- | --- |
| `system.describe`, `system.status`, `system.diagnostics` | Discovery; backend/audio health; redacted diagnostic report |
| `system.checkSetup` | Read (UI-27). Optional `sessionId` limits the sessions judged. Returns bounded `findings` (code, severity, session, node, device, optional unique exact-name `suggestedEndpointId`/`suggestedEndpointName`, message, fix), counts checked, and `notChecked` limits. The read-only check never changes a session; the UI commits a qualifying stopped-session replacement through `graph.plan/commit`. |
| `diagnostics.getVerbose`, `diagnostics.setVerbose` | Opt-in verbose logging window: `{enabled}` switches it on for one hour (or off) under `sessionControl`; it expires by itself. Results report `enabled`, `expiresAtUnixMs`, `remainingSeconds` and `maxSeconds`. Verbose logs add routine-read successes and request durations, never parameters, paths or audio. |
| `clients.list`, `clients.authorize`, `clients.revoke` | Local enrollment/grants; authorization only by an already authorized owner context |
| `devices.list`, `nativeEndpoints.prepare`, `nativeEndpoints.detach`, `nativeApplications.prepare`, `nativeEndpoints.pump`, `nativeDuplex.detach`, `nativeDuplex.pump`, `nativeRenderSources.pump`, `nativeMultiInputs.prepare`, `nativeMultiInputs.pump`, `applications.list` | Paged endpoint/application descriptors and binding candidates; `nativeEndpoints.prepare` validates exact active capture/render IDs and prepares stopped clients under `deviceAdministration`. `nativeEndpoints.detach` and `nativeDuplex.detach` remove only the exact session's stopped native worker or project-driver bridge, allowing deliberate replacement. `nativeApplications.prepare` validates the selected PID, executable/path/creation identity, matching committed `applicationCapture` node, and exact stereo render endpoint before preparing stopped process-loopback capture. `nativeMultiInputs.prepare` validates the exact active capture IDs against the committed physical-input source order, resolves any required pre-bound plugin stages, and prepares a stopped generation-bound multi-capture worker. `nativeEndpoints.pump` drains a bounded packet budget for the exact running generation; `nativeDuplex.pump` independently bounds input and output work for an attached running duplex generation; `nativeRenderSources.pump` drains bounded work from an attached standalone virtual render-source worker for its exact running generation; `nativeMultiInputs.pump` drains several exact capture workers into a generation-bound feeder and reports physical fan-out delivery when an explicitly prepared output owner is attached. Application entries include PID, executable basename, nullable verified full executable path when permitted, creation identity, observed audio activity/session counts, separate render/capture session counts, display names, and capture-session observations; `notObserved` is not a claim that protected or future capture is impossible. |
| `obs.status`, `obs.refresh`, `obs.connect`, `obs.disconnect`, `obs.preview`, `obs.apply`, `obs.restore` | OBS Studio integration (DEC-22, SEC-15). Status and refresh are reads; connect, disconnect, preview, apply and restore need `integrationWrite` (desktop shell only). Apply and restore take an idempotency key; apply takes a `previewId` from preview and leaves any source that changed in OBS since |
| `sessions.list/get/create/duplicate/delete`, `sessions.active.get/set` | Versioned session resources; inventory includes every backend session; active selection is the UI's current editing session and can be read or changed independently of audio start. Create stopped; delete refuses active resources unless a separate stop completed. |
| `nativeMultiInputs.bindBranches` | Bind the exact ordered output-node IDs of a prepared multi-input graph to branch-local virtual, recording, and tool observers before worker start. |
| `sessions.start/stop` | Idempotent lifecycle operations with per-node/recorder outcomes. Start may include an optional validated `candidate` session for temporary native preview; it must match the saved base revision, remains in memory for that run, and does not change the persisted session. Candidate preview uses the single-endpoint worker that `nativePaths.prepare` prepared for that candidate (one microphone, a straight chain of one width, one output device; any other shape answers `prepared: false` and must be saved first); it does not broaden the caller's grant. Test Signal node Play/Stop controls use these same methods. |
| `sessions.export`, `sessions.importPlan`, `sessions.importCommit` | Portable bundle and stopped import with rebind report |
| `graph.plan/commit`, `graph.history`, `graph.undoPlan` | Atomic graph edit/inspection/revision history. `graph.commit` may include `requireStoppedSessionId` as a commit-time session/runtime precondition for recovery edits; it rejects a running session or native worker attachment and does not start or stop audio. |
| `routes.inspect`, `nodes.describe` | Source provenance and complete type/parameter schemas |
| `virtualDevices.list/plan/apply` | Bus lifecycle as explicit privileged operations, separate from graph commits |
| `virtualRoutes.list/replace` | Explicit cross-session bus routes; replacement is authorized, revision-checked, durable, and idempotent |
| `plugins.scan/list/inspect`, `plugins.retry` | Isolated discovery, compatibility/quarantine, deliberate retry |
| `presets.list/save/import/export` | Versioned parameter/subgraph presets; apply through graph.plan |
| `recorders.list` | Live in-memory recorder state and last frame boundary; does not imply persisted file finalization |
| `recorders.arm/start/pause/resume/split/stop` | Recording state changes with exact frame/file identities |
| `recordings.list/get/rename/setMetadata/reveal/preview/removeEntry/recycle` | Independent library/file actions and permission scopes |
| `audioMedia.beginUpload/uploadChunk/finishUpload/delete`, `audioSources.transport` | Bounded WAV/MP3 import into opaque backend media storage; per-node play/pause/stop/status for a running Audio File source and play/stop/status for a running Test Signal source. Import and source playback never open arbitrary file paths from the audio callback. |
| `audioMedia.importTemporaryRecording` | Convert a completed WAV created by an explicitly started temporary-take recorder into 24-hour media (permanent once a saved session plays it); remove the exact temporary file and library row after validation. Requires `record` and enforces the existing 64 MiB / 120-second source limits. |
| `startup.get/plan/apply` | Sign-in behavior preview and registration result |
| `virtualCable.status` | AudioRouter cable driver state (`notInstalled`, `installed`, `needsRepair`, `needsRestart`, `incompatible`), driver version, bridge protocol and each enabled cable's endpoints (spec 17 §7.1). Read-only; installation is a desktop-shell command, never an API method. |
| `safety.setPrivacyMute` | Immediate source suppression, then durable latch update |
| `operations.get/cancel` | Persistent operation status; cancellation cannot undo completed side effects |
| `events.subscribe/unsubscribe` | State and meter event stream |

`graph.plan` operation types minimally include `node.add`, `node.remove`, `node.rename`, `node.setEnabled`, `node.setBypass`, `node.setParameter`, `node.setBinding`, `edge.add`, `edge.remove`, `edge.setEnabled`, `edge.setMatrix`, and `session.setPolicy`. UI layout uses a separate presentation resource/revision so dragging does not cause audio revision conflicts.

## Worked request

The privileged `nativeBridges.prepare` method publishes one exact project-driver
render-source/capture-sink lease pair for an enabled virtual bus and declared
graph generation. `nativeBridges.detach` and `nativeBridges.heartbeat` provide
explicit cleanup and control-thread lease refresh; neither operation installs or
loads a driver or activates a graph.
The following uses abbreviated IDs only for readability. Discovery returns the actual parameter/type identifiers. Gain changes also use plan/commit; no adapter writes node state directly.

```json
{
  "jsonrpc": "2.0",
  "id": "request-41",
  "method": "graph.plan",
  "params": {
    "sessionId": "session-gaming",
    "baseRevision": 12,
    "operations": [
      {
        "op": "node.setParameter",
        "nodeId": "mic-monitor-gain",
        "parameter": "gainDb",
        "value": -12
      }
    ]
  }
}
```

```json
{
  "jsonrpc": "2.0",
  "id": "request-41",
  "result": {
    "planId": "plan-42",
    "baseRevision": 12,
    "expiresAt": "2026-09-05T20:05:00Z",
    "diff": [{"path": "/nodes/mic-monitor-gain/parameters/gainDb", "before": 0, "after": -12}],
    "affectedDestinations": ["headphones"],
    "warnings": [],
    "requiredScopes": ["graph.write"]
  }
}
```

Commit adds `idempotencyKey`, references `plan-42`, and returns `operationId`, `revision:13`, and activation status. The UI must not call the route changed until `graph.activated` or a completed operation confirms it.

## Configuration and runtime crash consistency

For a running session, prepare candidate resources, journal the candidate durably, publish the runtime generation at a safe block boundary, and durably mark the revision committed before reporting success. The journal distinguishes `prepared`, `activated`, and `committed`. On crash during this boundary, resolve the last durable committed revision on restart and expose the interrupted operation as rolled back/failed; never replay a recording start merely because its graph revision exists. A client must be able to determine whether an unacknowledged request committed.

Retain the previous runtime generation until the durable commit succeeds. If final persistence fails while the process remains alive, restore that generation at a block boundary, publish an activation-failed event, and return failure. A short-lived candidate may already have affected live sound; transaction atomicity does not undo audio already emitted. Configuration readers distinguish pending activation from durable commitment throughout this interval.

If activation cannot finish within two seconds, retain the old graph and return a timed operation/failure, cleaning prepared resources off-thread. Multi-device output transitions are not guaranteed to change at the same wall-clock nanosecond; atomicity refers to coherent graph generation and bounded transition, not hardware-clock simultaneity.

## Application error vocabulary

Windows audio errors include optional `data.operation`, a fixed native operation
label when available. Clients must tolerate absent labels and unknown future
labels. Support logs preserve only recognized labels, typed codes/HRESULTs and
retryability; raw OS messages and request parameters are excluded.

Use JSON-RPC standard numeric errors for parse/invalid request/method/params failures. Application errors use server-error numeric codes plus `data.code`, including `revisionConflict`, `planExpired`, `capabilityChanged`, `permissionDenied`, `deviceUnavailable`, `ambiguousBinding`, `feedbackCycle`, `unsupportedFormat`, `pluginUnavailable`, `resourceConflict`, `budgetExceeded`, `diskFull`, `resyncRequired`, `restartRequired`, `idempotencyConflict`, `rateLimited`, and `nodeNotReady` (one node cannot play as configured, for example its audio file is gone; `fieldPath` is `nodes/<id>` and `resourceIds` holds that node ID, and the message names the node and its file). A graph commit that requires its session stopped reports `sessionNotStopped` with the same JSON-RPC invalid-params code as before, so a client can wait and retry without reading the message. Windows audio failures additionally use stable `invalidArgument`, `accessDenied`, `deviceInUse`, `exclusiveModeOnly`, `deviceInvalidated`, `unsupportedFormat`, `serviceUnavailable`, `bufferConstraint`, or `other` codes and include the unsigned `hresult` when an OS error is available. M01 freezes numeric mappings in schemas and golden fixtures; clients branch on stable codes rather than English messages.

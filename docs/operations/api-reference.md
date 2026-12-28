# AudioRouter API reference

This is the readable method and node index for the current development
protocol. The backend discovery response is authoritative for exact JSON
schemas, bounds, defaults, and output shapes:

```powershell
audiorouter schema --json
audiorouter api methods --json
```

All methods use the same local authorized backend through named-pipe JSON-RPC
2.0, MCP, or the optional [localhost HTTP adapter](local-http-api.md). `permission`
is the minimum backend scope; a client name or MCP annotation never grants it.
`side effect` describes the operation boundary exposed to adapters.

## Methods

`status.get` and `system.diagnostics` include `quarantinedSessions` when saved
session data cannot be loaded. Those rows stay intact and never play.
`sessions.export` with `raw: true` returns `{ sessionId, document }`, preserving
the stored text for repair. The default MCP `export_session` tool accepts the
same option. Ordinary export still returns a validated graph. Delete a
quarantined row deliberately through `sessions.delete`; recordings remain.

`sessions.stop` and `system.quit` stop audio before finalizing files. Their
`recorders` arrays report each recorder's `state`, `fileFinalized` and
`recoverable` flags, optional `nodeId`, and a `reason` on failure. A recorder
failure preserves its recovery evidence and does not refuse shutdown. Quit
stops every route before attempting any file finalization.
Encoder reply waits share one shutdown deadline. A timed-out writer is
reported failed/recoverable; its thread keeps the file until the I/O returns,
and shutdown does not wait indefinitely for that thread to exit.

The current catalog contains 154 methods, including backend-owned quit/finalize,
session portability, bounded WAV/MP3 media import, source transport, recorder
lifecycle, plugin inventory/retry, and startup plan/apply methods.

Network Send/Receive `pairingKey` settings now select encrypted v3 transport;
update both paired peers together. Receive telemetry can report
`authProblem: "senderOutdated"` when an older sender cannot use encryption.
See [network privacy and permissions](privacy-permissions.md#audio-privacy-boundary).

| Method | Permission | Side effect |
| --- | --- | --- |
| `system.describe` | `read` | read-only |
| `system.handshake` | `read` | read-only |
| `status.get` | `read` | read-only |
| `system.diagnostics` | `read` | read-only |
| `system.checkSetup` | `read` | read-only; judges saved sessions against the active devices (UI-27): outputs and Surround inputs Play would refuse, feedback loops (also across sessions), missing devices, cables not at 48 kHz, and the same refusal reasons Play gives (see [Refusal reasons](#refusal-reasons)); a missing Physical Input may include `suggestedEndpointId`/`suggestedEndpointName` for one exact friendly-name match; optional `sessionId`; MCP tool `check_setup` |
| `diagnostics.getVerbose` | `read` | read-only; whether opt-in verbose logging is on and the seconds left |
| `diagnostics.setVerbose` | `sessionControl` | mutating; `{enabled}` turns verbose logging on for one hour (it expires by itself) or off; logs only, never audio or the saved graph |
| `system.quit` | `sessionControl` | external operation; requires an idempotency key; finalizes active recorders before stopping running sessions |
| `system.osTransition` | `sessionControl` | mutating; requires an idempotency key; reports routes requiring explicit resume validation |
| `clients.list` | `read` | read-only; pass `{ "includeEnrollmentVersion": true }` to add an opaque `enrollmentVersion` to each row, including revoked clients. Otherwise the original row shape is returned |
| `clients.authorize` | `deviceAdministration` | mutating; requires an idempotency key; optional `allowRecording` (default `false`) adds the `record` scope for that client; each authorization restates it and revocation clears it; optional `expectedEnrollmentVersion` applies only to the listed version (`null` requires no row; omission is unconditional); a stale write returns `revisionConflict`; unavailable over HTTP |
| `clients.revoke` | `deviceAdministration` | mutating; requires an idempotency key. Revoking active access can use reserved journal space if the general journal is full |
| `operations.get` | `read` | read-only |
| `operations.cancel` | `sessionControl` | mutating; requires an idempotency key |
| `recordings.list` | `read` | read-only |
| `audioMedia.beginUpload` | `graphWrite` | mutating; starts one bounded WAV/MP3 upload |
| `audioMedia.uploadChunk` | `graphWrite` | mutating; appends the next ordered bounded upload chunk |
| `audioMedia.finishUpload` | `graphWrite` | mutating; validates, decodes, and stores opaque media |
| `audioMedia.importTemporaryRecording` | `record` | mutating; imports only a completed `audio-file-take-*` WAV, removes its temporary file/library row, and expires the graph media after 24 hours |
| `audioMedia.delete` | `graphWrite` | mutating; deletes media only when no session references it |
| `audioSources.transport` | `sessionControl` | mutating; plays/stops a prepared Test Signal or plays/pauses/stops a prepared Audio File in a running session; `status` reads source state; `sessionId` optional (active session), `nodeId` an ID or exact name |
| `timeShift.transport` | `sessionControl` | mutating; pauses, resumes, jumps back/forward 10 s, or returns to live on a running Time Shift node; `status` reads its delay and buffer; `sessionId` optional, `nodeId` an ID or exact name |
| `recorders.list` | `read` | read-only |
| `recorders.create` | `record` | mutating; requires an idempotency key |
| `recorders.arm` | `record` | mutating; requires an idempotency key |
| `recorders.start` | `record` | mutating; requires an idempotency key |
| `recorders.pause` | `record` | mutating; requires an idempotency key |
| `recorders.resume` | `record` | mutating; requires an idempotency key |
| `recorders.split` | `record` | mutating; requires an idempotency key |
| `recorders.stop` | `record` | mutating; requires an idempotency key |
| `recorders.startRecording` | `record` | mutating; one-click Record on a Recorder node with its saved format and split settings; works while playing; returns the file path |
| `recorders.stopRecording` | `record` | mutating; saves the file; an optional `expectedRecorderId` refuses to stop a different take that replaced it; a no-op when the node is not recording |
| `devices.getAccess` | `read` | read-only; whether the user allowed the desktop app to open audio devices on Play |
| `devices.setAccess` | `session.control` | mutating; gives or withdraws that consent; desktop window grant only (refused for CLI/MCP grants and with 403 by the localhost HTTP adapter) |
| `recordings.getRoot` | `record` | read-only; the approved recording folder (`null` until chosen) and a suggested folder |
| `recordings.setRoot` | `record` | mutating; approves a local folder (`create: true` creates it); desktop window only, refused with 403 by the localhost HTTP adapter and not offered over MCP |
| `recordings.get` | `read` | read-only |
| `recordings.recovery` | `record` | read-only |
| `recordings.reveal` | `record` | external operation |
| `recordings.preview` | `record` | read-only |
| `recordings.setMetadata` | `record` | mutating; requires an idempotency key |
| `recordings.rename` | `record` | external operation; requires an idempotency key |
| `recordings.removeEntry` | `record` | mutating; requires an idempotency key |
| `recordings.recycle` | `record` | preview is read-only; confirmed recycling requires an idempotency key |
| `safety.setPrivacyMute` | `sessionControl` | mutating; requires an idempotency key |
| `recovery.clearSafeMode` | `sessionControl` | mutating; requires an idempotency key |
| `soundLibrary.list` | `read` | read-only; bundled sound library manifest |
| `soundLibrary.read` | `read` | read-only; one bundled sound as base64 for preview |
| `midi.devices` | `read` | read-only; connected MIDI keyboards (by name) and, for each Instrument of a playing route, the device it listens to and whether it is connected; MCP tool `list_midi_devices` |
| `midi.sendEvents` | `sessionControl` | mutating; plays notes on a running Instrument: up to 64 `events` (`noteOn` with optional `durationMs`, `noteOff`, `controlChange`, `pitchBend`, `aftertouch`, `allNotesOff`), each optionally `afterMs` later; no idempotency key because a repeat plays again; `sessionId` optional (active session), `nodeId` an ID or exact name; MCP tool `play_notes` |
| `soundboard.trigger` | `sessionControl` | mutating; plays a slot, no idempotency key because a repeat press plays again; optional per-press `mode`; `sessionId` optional (active session), `nodeId` an ID or exact name |
| `soundboard.stop` | `sessionControl` | mutating; fades out one slot or all voices; same addressing as `soundboard.trigger` |
| `soundboard.status` | `read` | read-only; live voices per slot; same addressing as `soundboard.trigger` |

`recordings.recovery` accepts a legacy `recordingId` verbatim, or a
`recoveryRef` copied from a listing entry. Omit both to list checkpoints.
Pass the returned `nextCursor` as `cursor` to fetch another page. Listing
returns `available`, `missing`, or `invalid` status without touching audio
devices or recording files.

Recorder lifecycle methods require `sessionId`; they may also receive
`nodeId` to address an independently attached recorder node. Node-addressed
operations use that node's own lifecycle state and idempotency request hash.
`recorders.create` likewise accepts optional `nodeId`; when supplied, the new
file worker and lifecycle state are attached to that validated recorder node.
`recorders.list` reports `nodeId` for node-targeted entries and keeps it absent
for compatibility session entries; results are bounded and deterministically
ordered.
The recorder `format` accepts `wavPcm16`, `wavPcm24`, `wavFloat32`, `flac16`,
`flac24`, or `mp3`. MP3 is fixed at 192 kbps, supports mono/stereo at 44.1 or
48 kHz, disables dither, and rejects split requests. Its finalized library
metadata reports `format: "mp3"`; preview performs a bounded MP3 frame-header
check and reports file size.
`recovery.clearSafeMode` clears durable crash markers and the safe-mode latch
atomically with its idempotent journal result; if that journal write cannot be
committed, recovery state remains unchanged.
Finalized node-targeted recording rows from `recordings.list` and
`recordings.get` include the persisted `nodeId`; legacy rows return `null`.
| `startup.get` | `read` | read-only |
| `virtualCable.status` | `read` | read-only; cable driver state, version, cable count and the most cables the driver accepts (`maxCables`), configured cable names, preferred block size and endpoints (2 s cache); during a cable maintenance window it returns the last result without querying the driver |
| `virtualCable.beginMaintenance` | `session.control` | mutating; before the shell's elevated driver helper (update, repair, cable count, low latency, remove): closes the cable route's leases and bridge handles, keeps its session playing (route `reconnecting`), and refuses cable-route Play and reconnects until the window ends; ends by itself after 15 minutes (`expiresInMs`); desktop window grant only (refused for CLI/MCP grants and with 403 by the localhost HTTP adapter) |
| `virtualCable.endMaintenance` | `session.control` | mutating; `resume: true` reopens the paused route through the ordinary reconnect, `false` (after a removal) stops its session; a second call returns `wasActive: false`; desktop window grant only |
| `startup.plan` | `startupWrite` | plan-only |
| `startup.apply` | `startupWrite` | mutating; requires an idempotency key |
| `devices.list` | `read` | read-only |
| `nativeEndpoints.prepare` | `deviceAdministration` | external operation; prepares exact stopped clients |
| `nativeOutputs.prepare` | `deviceAdministration` | external operation; prepares 1–8 exact stopped IEEE-float render clients with 2–32 channels at 8–192 kHz for a generation (default: the session's next start generation); each plays the stereo route on its first two channels |
| `nativeMultiInputs.prepare` | `deviceAdministration` | external operation; prepares 2–8 exact stopped physical and/or application-capture clients for the committed mixer/fan-out source order, resolving any required pre-bound plugin stages; `generation` defaults to the next start generation, and a closed application input starts silent and reconnects |
| `nativePaths.prepare` | `deviceAdministration` | external operation; chooses the worker for a saved session in the backend (`worker` in the result: one enabled microphone to one output device through a straight chain of one channel width plays on the single-endpoint worker, every other shape on the multi-path worker, and a route with a Cable input and a Cable output on the cable worker (`worker: "cable"`, `prepared: true`); desktop Play, `sessions.play` and this method share the one rule) and prepares it, replacing this session's own stopped worker and any other session's stopped worker (a worker is refused only while its session plays or its recorder is finishing, by that session's name); an optional `candidate` (an unsaved edit at the saved revision) is prepared only on the single-endpoint worker, otherwise the result says `prepared: false` (save the route, then Play). On the multi-path worker it prepares every independent path of a saved session (sources and explicit connected Mixers with shared tool caches and separate output branches; direct pre-Mixer outputs exclude other mixed inputs; up to 8 sources and 8 outputs in total) from the exact `endpointId` stored on each Physical Input/Output node and the identity stored on each Application Capture node; a mono endpoint feeding a stereo node is duplicated to both channels; one render endpoint may serve several paths; start, pump, stop and detach use the `nativeMultiInputs` methods |
| `nativeBridges.prepare` | `deviceAdministration` | external operation; prepares an exact stopped project-driver render-source/capture-sink lease pair |
| `nativeBridges.detach` | `deviceAdministration` | external operation; detaches an exact stopped project-driver lease pair |
| `nativeBridges.heartbeat` | `deviceAdministration` | external operation; refreshes bounded project-driver leases |
| `nativeEndpoints.rebind` | `deviceAdministration` | external operation; refreshes and reopens exact stopped clients |
| `nativeEndpoints.detach` | `deviceAdministration` | external operation; detaches an exact stopped native worker |
| `nativeDuplex.detach` | `deviceAdministration` | external operation; detaches an exact stopped project-driver bridge |
| `nativeApplications.prepare` | `deviceAdministration` | external operation; prepares a verified stopped process-loopback capture and exact render client |
| `nativeEndpoints.pump` | `sessionControl` | external operation; drains a bounded packet budget for the exact running native generation |
| `nativeDuplex.pump` | `sessionControl` | external operation; drains independently bounded input and output work for the exact running duplex generation |
| `nativeRenderSources.pump` | `sessionControl` | external operation; drains bounded work for the exact running standalone virtual render-source generation |
| `nativeMultiInputs.pump` | `sessionControl` | external operation; drains bounded work from several exact capture workers into their prepared generation-bound feeder |
| `nativeMultiInputs.bindBranches` | `sessionControl` | external operation; binds ordered validated output nodes to branch-local virtual, recording, and tool observers |
| `plugins.scan` | `pluginScan` | reads directory metadata and identifies effect and instrument roles in isolated workers; with `shellPath`, only the selected VST2 shell runs and reports its named effects |
| `plugins.list` | `read` | read-only |
| `plugins.inventory` | `read` | read-only; every remembered scan (one per folder), persisted across restarts; never scans or loads plugin code |
| `plugins.saveState` | `pluginScan` | mutating; captures a playing plugin node's opaque state, stores it under the database's `plugin-states` folder, and returns a `stateId` to set on the node |
| `plugins.prepareUpdate` | `pluginScan` | mutating; optional `sessionId`, `nodeId` as ID or exact name; prepares parameters for a currently scanned vendor update while keeping old state assets. `resetState: true` explicitly prepares factory defaults. Apply returned parameters through ordinary graph plan/commit; preparation changes no route or audio. |
| `plugins.openEditor` | `pluginScan` | external operation; opens a playing VST3 or VST2 plugin's own editor inside a parent window owned by `ownerProcessId` (the desktop shell) |
| `plugins.closeEditor` | `pluginScan` | external operation; closes the editor and applies its edits to the instance that processes audio |
| `plugins.resume` | `sessionControl` | mutating; `nodeId` (ID or exact name) selects a plugin in a playing route, `sessionId` defaults to the active session; Retry after the plugin was silenced for passing a recording device's audio through unchanged (`plugin.silencedUnchanged`); `resumed` is false, and the plugin stays silent, while it still passes audio through |
| `plugins.retry` | `pluginScan` | mutating; requires an idempotency key |
| `plugins.inspect` | `pluginScan` | read-only |
| `plugins.parameters` | `pluginScan` | external operation; bounded descriptors from the exact revalidated plugin worker |
| `plugins.buses` | `pluginScan` | read-only; exact VST2/VST3 audio bus discovery through a verified isolated worker; optional exact VST3 `classId`; no graph mutation |
| `plugins.removeSidechainPort` | `sessionControl` | mutating; removes the `sidechain` port of a plugin node as one reversible graph commit; refused while any connection uses it |
| `plugins.addSidechainPort` | `sessionControl` | mutating; creates the named `sidechain` port from a declared VST3 auxiliary bus or explicitly labelled non-shell VST2 key pins, verified by a live worker; one reversible edit that creates no Mixer or connection |
| `plugins.programs` | `pluginScan` | read-only; bounded program list for a plugin in a playing route (VST2 and VST3; VST3 is read-only); optional `sessionId`, `nodeId` is an ID or exact name |
| `plugins.selectProgram` | `pluginScan` | mutating; selects a bounded VST2 program index on a playing plugin; optional `sessionId`, `nodeId` is an ID or exact name |
| `plugins.applyPreset` | `sessionControl` | external operation; applies a bounded VST2 `.fxp`/`.fxb` file from the plugin's own directory to a playing plugin; optional `sessionId`, `nodeId` is an ID or exact name |
| `virtualDevices.list` | `read` | read-only; MCP tool `list_virtual_devices` (default since A3, 2026-11-27) |
| `virtualDevices.plan` | `deviceAdministration` | plan-only |
| `virtualDevices.apply` | `deviceAdministration` | mutating; requires an idempotency key |
| `virtualDevices.provision` | `deviceAdministration` | external operation; requires an idempotency key; explicitly creates and owns one managed software device |
| `virtualDevices.remove` | `deviceAdministration` | external operation; requires an idempotency key; explicitly removes one owned managed software device |
| `virtualRoutes.list` | `read` | read-only; returns explicit durable cross-session routes; MCP tool `list_virtual_routes` (default since A3, 2026-11-27) |
| `virtualRoutes.replace` | `deviceAdministration` | mutating; revision-checked and requires an idempotency key |
| `apps.list` | `read` | read-only; `audioEndpoints` names each endpoint the process has a session on (`render` also covers a loopback recorder of that output) |
| `obs.status` | `read` | read-only; OBS Studio facts from the backend's OBS thread: installed, connection, `live` or `savedFile` source, scene collection, up to 64 audio sources (UUID, kind, device ID, application, muted, active in Program, enabled audio tracks 1–6, Monitor Only) and the last change. Activity, tracks and monitoring are null for saved files or unavailable facts. Never returns the password |
| `obs.refresh` | `read` | read-only; asks the OBS thread to read OBS again (or the saved scene collection while OBS is closed) |
| `obs.connect` | `integrationWrite` | mutating; connects to OBS's WebSocket server on `127.0.0.1` with the password from OBS's settings, or an optional pasted `password` (at most 256 bytes). Not journaled; the password stays in memory only |
| `obs.disconnect` | `integrationWrite` | mutating; closes the connection and forgets the password and the restore list |
| `obs.preview` | `integrationWrite` | plan-only; `changes` (1–16 of `{inputName, deviceId}` or `{inputName, muted}`) checked against the current OBS sources and Windows devices; returns `previewId`, before/after per change and `expiresInSeconds` (300) |
| `obs.apply` | `integrationWrite` | external operation; requires an idempotency key and a current `previewId`; leaves a source that changed in OBS since as it is (`changedInObs`) |
| `obs.restore` | `integrationWrite` | external operation; requires an idempotency key; puts back the values the last apply replaced, unless they changed in OBS since |
| `applications.list` | `read` | read-only; returns bounded process identity, including nullable executable path and creation timestamp |
| `nodes.types` | `read` | read-only |
| `nodes.describe` | `read` | read-only |
| `presets.list` | `read` | read-only |
| `processors.list` | `read` | read-only |
| `processors.response` | `read` | read-only |
| `routes.inspect` | `read` | read-only; optional `sessionId` (open session); `destinationNode` is an ID or exact name; MCP tool `inspect_routes` |
| `graph.history` | `read` | read-only |
| `graph.versions` | `read` | read-only; saved versions with counts, time and who saved |
| `graph.restorePlan` | `graphWrite` | plan-only; commit makes a new saved version |
| `graph.undoPlan` | `graphWrite` | plan-only |
| `events.subscribe` | `read` | read-only; replays by cursor with optional session and bounded category filters |
| `sessions.get` | `read` | read-only; optional `sessionId` (open session); a missing session is `notFound` |
| `sessions.export` | `read` | read-only; optional `sessionId` (open session) |
| `sessions.approveExport` | `fileExport` | plan only; desktop Save-dialog approval of one exact local `.audiorouter` destination and optional replacement for five minutes; unavailable to HTTP and MCP |
| `sessions.exportFile` | `fileExport` | external operation; desktop only; consumes the exact Save-dialog approval and writes saved nodes, imported audio and plugin states; a changed destination needs new consent; refuses network and reparse paths |
| `sessions.importFile` | `graphWrite` | mutating; imports a `.audiorouter` file as a new stopped session (a used session ID gets `-imported-N` and an "(imported)" name) and restores missing audio and plugin states |
| `sessions.importPlan` | `graphWrite` | plan-only |
| `sessions.importCommit` | `graphWrite` | mutating; requires an idempotency key |
| `sessions.list` | `read` | read-only |
| `sessions.active.get` | `read` | read-only; returns the UI's selected editing session or `null` |
| `sessions.active.set` | `sessionControl` | mutating; requires an idempotency key; selects an existing editing session without starting audio |
| `sessions.create` | `graphWrite` | mutating; requires an idempotency key |
| `sessions.goals` | `read` | read-only; what each goal adds and what is left to choose |
| `sessions.createFromGoal` | `graphWrite` | mutating; requires an idempotency key; makes a stopped session with no device bound; optional `name` and `application` |
| `toolPresets.list` | `read` | read-only; optional `kind` |
| `toolPresets.save` | `graphWrite` | mutating; requires an idempotency key; a named set of one tool's settings, on this PC; the same name replaces |
| `toolPresets.delete` | `graphWrite` | mutating; requires an idempotency key |
| `nodes.compare` | `sessionControl` | runtime only, never saved; leaves tools out of a running route for at most 30 s; an empty `nodes` list ends it; not offered to MCP |
| `sessions.duplicate` | `graphWrite` | mutating; requires an idempotency key |
| `meters.reset` | `sessionControl` | runtime statistics only; `nodeId` (ID or exact name) selects a prepared Meter, `sessionId` defaults to the active session; clears held peaks and clipping counters without changing sound or saving |
| `sessions.delete` | `graphWrite` | mutating; requires an idempotency key |
| `sessions.rename` | `graphWrite` | mutating; requires an idempotency key; `sessionId` defaults to the active session; 1–120 characters; saved as a new revision without interrupting audio; the current name returns `unchanged: true` |
| `sessions.play` | `deviceAdministration` | external operation; prepares the devices saved on the nodes and starts, like Play; sessionId defaults to the active session |
| `sessions.togglePlay` | `deviceAdministration` | external operation; stops if playing, otherwise plays |
| `sessions.summary` | `read` | read-only; nodes with readable settings, connections by name with `fromOutput` and `toInput` ports, playing and mute state |
| `safety.togglePrivacyMute` | `sessionControl` | mutating; flips privacy mute and returns the new state |
| `nodes.catalog` | `read` | read-only; addable kinds with plain descriptions, inputs, outputs and settings |
| `nodes.set` | `graphWrite` | mutating; node by ID or name; parameters, enabled, bypass or name; applied live and saved. Optional `baseRevision` rejects stale updates with `revisionConflict` (HTTP 409) |
| `nodes.toggle` | `graphWrite` | mutating; flips enabled, bypass, an on/off or a two-choice setting |
| `nodes.add` | `graphWrite` | mutating; adds a kind, optionally between two nodes or after one, preserving the replaced connection's ports, mapping, enabled state and Mixer input volume |
| `nodes.remove` | `graphWrite` | mutating; removes a node and by default bridges a single incoming/outgoing pair, preserving ports and Mixer volume and composing its edge mappings |
| `connections.add` | `graphWrite` | mutating; connects nodes by name or ID, with optional `fromOutput` and `toInput` port names; defaults to the first output and first free input; refuses an occupied single input |
| `connections.remove` | `graphWrite` | mutating; removes connections between nodes, optionally limited by `fromOutput` and `toInput` port names |
| `meters.levels` | `read` | read-only; peak/RMS dBFS, clipping and reduction per playing node |
| `graph.plan` | `graphWrite` | plan-only |
| `graph.commit` | `graphWrite` | mutating; requires an idempotency key; optional `requireStoppedSessionId` rejects at commit if that session is running or owns a native worker |
| `session.start` | `sessionControl` | external operation; requires an idempotency key; optional `sessionId` (open session); optional `candidate` starts a temporary preview without saving the session revision; a route with audio-device nodes that is not prepared is refused (`nodeNotReady`), use `sessions.play` |
| `sessions.start` | `sessionControl` | external operation; requires an idempotency key; optional `sessionId` (open session); optional `candidate` starts a temporary preview without saving the session revision; a route with audio-device nodes that is not prepared is refused (`nodeNotReady`), use `sessions.play` |
| `session.stop` | `sessionControl` | external operation; requires an idempotency key; optional `sessionId` (open session) |
| `sessions.stop` | `sessionControl` | external operation; requires an idempotency key; optional `sessionId` (open session); MCP tool `control_session` generates the key |

`devices.list` returns active endpoint metadata without opening a stream. Pass
`includeInactive: true` to include disabled, unplugged, not-present, and
forward-compatible unknown endpoint records; those records intentionally omit
format and period data when the endpoint cannot be activated. Each active item
includes a bounded presentation `name` and `defaultRoles`, containing zero or more of `console`,
`multimedia`, and `communications`; these are current Windows default-role
observations, not persistent bindings. A pinned endpoint remains identified by
its opaque ID, and follow-default behavior must be an explicit graph choice.
When endpoint notifications produce a non-empty snapshot diff, the control
plane retains a bounded `devices.changed` state event; clients should refetch
`devices.list` rather than expect endpoint details in the event payload.
The mutating native pump polls for endpoint changes; if a changed or removed
endpoint is owned by its running worker, that worker is stopped and its staged
audio is reset before `devices.bindingInvalidated` is retained. Rebinding is
always explicit and must revalidate the exact endpoint identity and format.

`nativeEndpoints.prepare` requires exact active capture and render endpoint IDs
and opens both clients stopped; it never changes the system default endpoint,
volume, or mute state. A float32 render endpoint with 2 to 32 channels plays the
stereo graph on its first two channels, with the other channels silent (A4,
2026-11-27). `nativeEndpoints.pump` requires the prepared session's current
positive runtime generation and drains only already-available packets, up to
the documented per-wake bound. It does not wait, rebind, select a replacement
endpoint, or activate a stopped session.
`nativeOutputs.prepare` requires the exact active render endpoint IDs for a
prepared native session and opens each stopped output branch without changing
system defaults, volume, or mute state. It accepts one through eight IEEE-float
render endpoints with 2 to 32 channels at 8–192 kHz and binds them to the
supplied positive session generation; it never substitutes a missing endpoint
or starts the session. Each output plays the session's stereo route on its
first two channels (front left/right in a standard layout), with every other
channel silent (A4, 2026-11-27). The running session's bounded pump reports
fan-out packet, frame, and backpressure counters alongside the primary native
worker counters.
`nativeBridges.prepare` requires an enabled virtual bus, a positive graph
generation, the fixed `\\.\AudioRouterVirtualBridge` device path, and two
distinct absolute mapping paths. The backend derives matching protocol hellos
for both `renderSource` and `captureSink`, validates the bounded sample/lease
shape, and leaves both leases stopped. `nativeBridges.detach` closes only the
requested bus pair; `nativeBridges.heartbeat` refreshes all prepared pairs on
the control thread. These methods do not install or load the driver, choose a
Windows endpoint, or make a graph active.
`nativeEndpoints.detach` requires the session to be stopped and removes only
that session's stopped worker, allowing a deliberate exact-endpoint selection
and preparation to follow.
`nativeEndpoints.rebind` is the explicit replacement path for an attached
stopped endpoint worker. It refreshes and validates the supplied exact capture
and render IDs, reopens stopped clients, and returns `configured-stopped`; it
does not choose a replacement or start the session.
`nativeDuplex.detach` has the same stopped-session rule for the project-driver
bridge and returns unavailable on non-Windows hosts.

Pump ticks are intentionally not counted against the user mutation-rate bucket:
they are bounded scheduler traffic rather than user mutations. They remain
authenticated, session-generation-bound, and fail closed when the native
worker or prepared graph is absent. The response also reports the bounded
number of recorder chunks drained on the control thread; file encoding and
flushing never run in the realtime callback.

`nativeDuplex.pump` applies the same authentication, generation, no-rebind,
and fail-closed rules to a paired native bridge worker. Its `maxInputQuanta`
and `maxOutputPackets` budgets are independently bounded, and the response
keeps input and output counters separate so a stalled direction is observable.

`nativeRenderSources.pump` applies the same authentication and generation
checks to a standalone render-source worker. Its `maxQuanta` budget is bounded
and the response reports processed and rendered frames separately. This path
can coexist with the primary capture/graph worker but does not make a render-
only worker graph-capable for plugin authorization.

Any request may carry an optional top-level `requestId` correlation ID
(1–32 characters from `A-Z a-z 0-9 -`), for example
`{"jsonrpc":"2.0","id":7,"method":"graph.commit","params":{…},"requestId":"K7Q2M9XD"}`.
The backend writes it to `backend.jsonl`; it never affects dispatch. An
invalid value is dropped. Over HTTP use the `X-Request-Id` header instead.
With verbose logging on (`diagnostics.setVerbose`), backend records also
include routine reads and `durationMs`.

The singular and plural session lifecycle names are compatibility aliases with
the same authorization and behavior. Mutating graph and virtual-device calls
require an idempotency key where the discovered input schema says so. For an
authenticated client, operation keys are isolated by client and method; the
original human-readable operation ID remains in responses and events.

## Node types

The current node catalog is available through `nodes.describe` and contains:

| Type | Availability | Notes |
| --- | --- | --- |
| `physical-input@1` | available | Requires an exact active capture endpoint at runtime |
| `application-capture@1` | available | Requires an observed process identity and exact render binding at runtime |
| `endpoint-loopback@1` | available | Requires an exact active render endpoint at runtime |
| `physical-output@1` | available | Requires an exact active render endpoint at runtime |
| `virtual-render-source@1` | unavailable | AudioRouter-owned virtual devices are out of scope; use an installed virtual cable through `physical-input` |
| `virtual-capture-sink@1` | unavailable | AudioRouter-owned virtual devices are out of scope; use an installed virtual cable through `physical-output` |
| `test-signal@1` | available | `frequencyHz` 20–20,000, `levelDb` -60–0, `durationMs` 1–600,000; paced in real time |
| `audio-file@1` | available | Imported WAV/MP3 media (`mediaId`), optional `loop`; paced in real time |
| `network-send@1` | available | Streams its input over UDP to `host` (IPv4/IPv6 literal) and `port` (default 47800); optional `pairingKey` (blank or 16–128 printable characters) tags every packet; see GRAPH-16/SEC-13 |
| `network-receive@1` | available | Plays the stream from `sender` (IP literal) on `port`, with a `bufferMs` jitter buffer of 10–500 ms (default 40); with `pairingKey`, plays only packets tagged with the same key and drops replays (telemetry `authFailures`, `authProblem`, `replayedPackets`) |
| `recorder@1` | available | Recording sink branch; the runtime tap is attached by the control plane |
| `mixer@1` | available | Bounded graph mixer with per-input volume |
| `input-switch@1` | available | Passes input A or B with a crossfade |
| `gain@1` | available | `gainDb`, from -60 to +24 dB |
| `volume@1` | available | `percent`, 0–200 % |
| `mute@1` | available | `muted`, boolean |
| `meter@1` | available | Bounded per-node telemetry boundary |
| `parametric-eq@1` | available | Sixteen independently enabled bands; peaking, shelf, pass, and notch filters |
| `graphic-eq@1` | available | Fixed ten-band EQ; `band0Db`–`band9Db`, -18 to +18 dB |
| `bass-treble@1` | available | Bass and treble shelves, ±12 dB |
| `compressor@1` | available | Stereo-capable dynamics stage |
| `gate@1` | available | Downward gate/expander stage |
| `limiter@1` | available | Sample-peak ceiling -12 to 0 dBFS; 240-sample default lookahead |
| `delay@1` | available | Preallocated delay, 0–1,000 ms |
| `pitch@1` | available | Streaming pitch stage; semitones -12 to +12, cents -100 to +100; 896-sample latency |
| `dehum@1` | available | Mains hum and harmonics at 50/60 Hz |
| `declick@1` | available | Click/crackle repair; 64-sample latency |
| `denoise@1` | available | Learned noise-profile reduction; 1,024-sample latency |
| `speech-denoise@1` | available | Automatic spectral noise reduction around speech; 1,024-sample latency |
| `spectral-gate@1` | available | "Spectral Gate" (formerly "FIR Filter Hz"): learns the noise level of 64 log-spaced bands (peak hold), then turns down bands that stay under it by `thresholdDb`; live spectrum in node telemetry; 1,024-sample latency |
| `fun-voice-changer@1` | available | Fun Voice Changer (DSP-20): pitch correction, pitch and formant shift, ring modulator, bit crusher, saturation, whisper, tone, chorus/flanger, space; 14 presets with full values in `presets.voiceChanger`; mono output; fixed 1,024-sample latency; `voiceChanger` pitch telemetry |
| `fir-filter@1` | available | Impulse-response convolution (up to 2 s); 512-sample latency |
| `time-shift@1` | available | Live DVR: pause, jump ±10 s, return to live; up to 120 s |
| `plugin@1` | available when bound | VST2/VST3 effect in an isolated worker; unavailable until a scanned plugin is bound |

The separately reported `processors` catalog in `system.describe` documents the
implemented DSP primitives and their typed parameter ranges. `parametricEq` is
available as the corresponding sixteen-band graph node (legacy `frequencyHz`,
`q`, and `gainDb` fields remain as band-0 compatibility aliases), and `compressor` is
available as graph dynamics nodes, `delay` is available as a preallocated graph
time stage, `graphicEq` is available as a fixed ten-band graph EQ, and `pitch`
is available as a fixed-quantum streaming graph stage. Pitch reset/reconnect
semantics and measured realtime quality remain qualification items.
The pitch entry reports its 896-sample algorithmic latency (a 1,024-frame window less its 128-frame hop).
Route inspection paths also report accumulated `latencySamples`; this includes
the declared 896-sample pitch warmup and configured built-in delay at the
48 kHz portable graph baseline. The default limiter lookahead contributes 240
samples at that baseline; changing lookahead or sample rate changes the
effective latency and must be included by callers when budgeting the route.
The UI displays these parameter types and ranges as read-only metadata; it does
not imply that an unavailable processor can be activated.

`processors.response` is a bounded, read-only EQ preview contract. It accepts a
sample rate, up to eight enabled/disabled parametric bands, and up to 256
frequencies, then returns one magnitude value per frequency. The calculation
uses the same Rust biquad coefficients as the audio processor; clients must
not duplicate coefficient math. This endpoint has no audio, graph, plugin, or
machine-configuration side effects.

The built-in preset catalog is exposed by `presets.list`. Each entry includes a
stable numeric `version` alongside its ID, name, and explanation. It currently includes
the voice-chain presets `voiceNeutral` and `voiceGateAndCompression`, plus EQ
starting points `voiceNeutral`, `hum50Hz`, and `hum60Hz`. Preset discovery is
read-only; applying a graph change still requires an explicit plan and commit.

## Refusal reasons

`nativePaths.prepare` can return an empty `branchNodeIds` array for a route
whose outputs are all off or whose bypassed outputs are unavailable. Play can
start such a route in silence. An unavailable bypassed input also contributes
silence. AudioRouter keeps the endpoint selected on each card.

When a session cannot play, `nativePaths.prepare`, `nativeMultiInputs.prepare`,
`session.start`, `sessions.play` and the other prepare methods fail with the
existing code `invalidRequest` (JSON-RPC `-32602`) and add
`error.data.reasons`. `error.data.resourceIds` lists the cards at fault,
`fieldPath` marks the first one and `remediation` is the first fix.
`system.checkSetup` returns the same reasons as findings, with the reason's
`code`, `nodeIds`, `limit` and `actual`, so a script or assistant can read
them before Play. Play and Setup check share one diagnosis; the log keeps
only the code and the two numbers.

Each reason is `{ code, severity, nodeIds, limit?, actual?, message, fix }`.
`severity` is `refusal` (Play stops) or `note` (something was left out while
the rest plays). A client that does not know a `code` shows `message` and
`fix`.

| `code` | Meaning | Numbers | Fix |
| --- | --- | --- | --- |
| `nothingConnected` | No card is connected. | | Connect an input to an output. |
| `noOutput` | A route has no output or recorder to play into. | | Add an Output or Recorder after the card. |
| `unfinishedPath` | Every path ends nowhere (an output card that nothing reaches does not count), so nothing plays. Names the cards the audio stops at. | | Connect it to an output or recorder. |
| `skippedPath` | Note, never a refusal: an unfinished path was left out while the others play. Given as `notes` in the answer of `sessions.play`, `nativePaths.prepare` and `nativeMultiInputs.prepare`, and as a tip by Setup check. Absent when nothing was left out, or when the path's input is off. | | Connect or delete the path. |
| `tooManyInputs` | More inputs in a session than it carries. | `limit` 8, `actual` | Turn off or delete inputs. |
| `tooManyOutputs` | More outputs and recorders than it carries. | `limit` 8, `actual` | Turn off or delete outputs. |
| `tooManyMixerInputs` | A Mixer has more inputs than it takes. | `limit` 8, `actual` | Combine inputs in a second Mixer. |
| `tooManyTools` | One input passes through too many tools before a Mixer. | `limit` 16, `actual` | Remove tools or add a Mixer. |
| `tooManyChannels` | A card has more than two channels. | `limit` 2, `actual` | Set the device to mono or stereo. |
| `cannotLineUp` | The same sound reaches a Mixer by routes AudioRouter cannot line up. | | Feed the Mixer from one route. |
| `latencyTooLong` | Lining up a Mixer needs more delay than allowed. | `limit` 250 (ms), `actual` | Remove the tool with the long delay. |
| `pluginNotChosen` | A plugin card has no plugin. | | Choose a plugin or turn the card off. |
| `pluginNotReady` | The chosen plugin is not loaded. | | Check it is installed, then Play again. |
| `inputOff` | Only from `nativeMultiInputs.prepare`, whose caller lists the sources itself: a listed input is off or bypassed. Play by node plays an off or bypassed input as silence instead. | | Turn it on or delete it. |
| `deviceNotChosen` | An input or output has no device or application chosen. | | Choose one in its Properties. |
| `unusableSource` | A source kind that cannot take part in the route. | | Use an Input device or Application input. |
| `feedbackLoop` | An output feeds the input that captures it. | | Break the loop. |
| `applicationNotRunning` | An Application input names a program that is not running. | | Start the application, then Play. |
| `applicationSeveralCopies` | An Application input matches more than one running copy. | | Choose which one in its Properties. |
| `deviceNotConnected` | The device chosen for an input or output is not connected. | | Plug it in or choose another. |
| `cableCount` | A cable route needs exactly one Cable input and one Cable output. | | Keep one of each. |
| `cableTool` | A card that cannot sit between two cables. | | Remove it or use built-in tools only. |
| `cableNotChosen` | A Cable card has no cable chosen. | | Choose the cable in its Properties. |
| `cableFeedsItself` | The Cable input and output use the same cable. | | Choose another cable for the output. |
| `cableStereoOnly` | A tool on a multichannel cable route. | | Join the cables directly or use 2 channels. |
| `cableDirectLink` | The cables of a multichannel route are not joined by one connection. | | Connect them directly. |
| `unsupportedRoute` | A wiring AudioRouter cannot play yet and has no more specific reason for. | | Turn off cards until it plays. |

The list is exported as `REFUSAL_CODES` in `contracts/src/index.ts` and a test
keeps it equal to the engine's. For assistants, `get_recipes` recipe 8 says what
to do for each code.

## Adapter commands

The CLI and MCP adapters route through the same control dispatcher. The generic
CLI path is useful when no typed convenience command exists:

```powershell
audiorouter api call status.get --json
audiorouter api call sessions.list --database C:\path\state.sqlite --json
audiorouter diagnostics --output C:\path\diagnostics.json --json
audiorouter diagnostics export --output C:\path\diagnostics.json --json
```

The processor catalog is also available through the typed read-only command
`audiorouter processors list --json`.

Discovery failures are not represented as an empty inventory. The CLI discovery
commands preserve the JSON-RPC error envelope, including `data.code`, unsigned
Windows `data.hresult` when available, `data.retryable`, and `data.remediation`.
The MCP adapter returns `{"result": ...}` or `{"error": ...}` (the backend's
JSON-RPC envelope without `jsonrpc` and `id`) in both `structuredContent` and
its textual JSON content. Clients should branch on the stable code (for
example, `deviceInUse`, `notFound` or `idempotencyConflict`) rather than
parsing the message, which is plain text for a person (never Rust debug
text) and may change between versions.
An unreachable backend is an `isError` tool result that tells the user to
check AudioRouter is running, so the assistant sees it.

Every client other than the desktop window (local CLI commands on their own
database excepted) is refused a network location
(UNC path, `\\?\UNC\…`, `\??\UNC\…`, a mapped network drive or a drive
letter that does not exist) in any file or folder parameter, at any depth,
with `permissionDenied` and the parameter's JSON pointer in
`data.fieldPath`. Opening such a path would offer the user's Windows
credentials to that host. Only inside a whole-session `candidate`
(`graph.plan`, a preview Start) may a location the targeted session already
holds (chosen in the window) come back unchanged; everywhere else every
network location is refused. The HTTP API cannot see
the session and refuses every network location.

The diagnostics export is a redacted, read-only JSON snapshot. Its destination
must be absolute and must not already exist; this prevents accidental overwrite
of an earlier support bundle. The explicit `diagnostics export` form and the
option form are equivalent.

Process-loopback packet telemetry is currently exposed by the Windows adapter
that owns a live capture object. When a native endpoint worker is attached,
the control-plane diagnostics response also exposes its bounded scheduler
counter snapshot as `schedulerTelemetry`; it is `null` when no worker is
attached and therefore never presents an unavailable adapter as healthy zeros.
Its bounded snapshot reports wait calls/timeouts, successful packets and
frames, minimum/maximum packet period, silent packets, and rejected packets.
The adapter scheduler probe additionally reports bounded processing-time and
deadline-lateness distributions, including conservative p99.9 bucket upper
bounds, for its processed engine quanta; these are probe evidence, not
control-plane or production-driver callback telemetry.
When no native adapter session is owned by the control plane,
`system.diagnostics.nativeAdapter` is `implemented-not-activated` and
`nativeSessionId` is `null`. An explicitly attached but stopped worker reports
`configured-stopped`; a deliberately started worker reports `running` and its
bound session ID. Attachment requires a caller-supplied exact-binding worker,
so discovery and ordinary session open cannot activate audio implicitly. These
statuses do not claim a production driver, graph activation, or physical
latency qualification.
`nativeAdapterKind` is `endpoint` for the single endpoint worker,
`duplex` for a paired bridge worker, and `null` when no worker is attached.
Adapters use it to select the matching pump method.

`schedulerTelemetry` contains the active graph generation and negotiated sample
rate, bounded input/output overrun and underrun counters, processed quanta,
repaired samples, xruns, processing-time totals/maxima, and deadline-miss and
lateness counters. It is a read-only control-thread snapshot of atomics; the
audio callback does not wait for diagnostics or serialize JSON.

`nodeTelemetry` is a bounded array of observations for the attached session's
prepared meter, gate, compressor, and limiter nodes. Each item includes the
authored node ID and kind, with finite meter dB/clip values or processor gain
reduction/gate state. Compressor, Gate and Limiter observations also carry
optional `inputLevelDb` and `outputLevelDb` arrays: the sample peak entering
and leaving the tool in dBFS, which rises at once and falls 40 dB/s. The DSP
updates them once per processed block, so a reader polling every 50 ms still
sees recent peaks and reading never resets them. It is empty without an attached worker or when no
matching prepared stage is available; a busy realtime processor is omitted
rather than waited on. The response is observational and does not alter the
saved graph.

The nested telemetry schema is strict: meter and processor fields are required
when present, channel arrays are capped at two channels, counters are
nonnegative, and unknown properties are rejected.

The UI requests this diagnostic snapshot every 50 ms while a session is
running. Diagnostics are not replayed or retained as meter events;
the UI keeps the last successful snapshot if a refresh fails.

The MCP stdio adapter lists plain-language task tools by default (sessions,
tools and connections, settings, Soundboard, Audio file and Time Shift
transport, meters, undo, recording, status) and, with `--advanced-tools`,
focused graph, virtual-route, native-output and project-driver bridge tools
plus `call_api`. Every public method is reached by a default tool or resource
or is excluded with a recorded reason (`MCP_EXCLUDED_METHODS`, spec AUTO-18).
Default tools generate a missing idempotency key, default `sessionId` to the
open session and name nodes as `node` (an ID or exact name). Each tool carries
a `title` and the hints `readOnlyHint` (checked against `API_METHODS` side
effects by a test), `destructiveHint` (changes undo cannot reverse),
`idempotentHint` and `openWorldHint: false`. The server negotiates the MCP
version at `initialize` (2025-11-25, 2025-06-18 or 2025-03-26), answers
`ping` at any time, never replies to notifications, sends usage
`instructions`, returns -32602 for an unknown tool and -32002 for an unknown
resource.
It uses the enrolled client identity and cannot bypass the backend permission
checks. Native bridge preparation still requires the exact broker path and
mapping inputs, and remains stopped until a qualifying managed driver exists.
See the [headless runbook](headless-runbook.md) for launch and recovery
examples. Native audio activation, managed endpoint provisioning, and signed
driver actions remain unavailable and are reported as such by discovery.

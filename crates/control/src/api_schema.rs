//! API discovery: method descriptions and input schemas.

use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodDescription {
    pub name: &'static str,
    pub description: &'static str,
    pub permission: audiorouter_domain::PermissionScope,
    pub side_effect: audiorouter_domain::SideEffectClass,
    pub input_schema: Value,
    pub output_schema: Value,
}

impl From<ApiMethodSpec> for MethodDescription {
    fn from(spec: ApiMethodSpec) -> Self {
        Self {
            name: spec.name,
            description: method_description(spec.name),
            permission: spec.permission,
            side_effect: spec.side_effect,
            input_schema: method_input_schema(spec.name),
            output_schema: method_output_schema(spec.name),
        }
    }
}

/// What every method that prepares or plays a session tells a client about a
/// refusal (configuration review, WP5).
macro_rules! refusal_reasons_note {
    () => {
        " If the session cannot play, the call fails with code invalidRequest and error.data.reasons: a list of {code, severity, nodeIds, limit?, actual?, message, fix} naming the cards at fault (also in resourceIds), the limit and count, and what to do; system.checkSetup gives the same list before Play."
    };
}

pub(crate) fn method_description(name: &str) -> &'static str {
    match name {
        "system.describe" => "Describe protocol capabilities, methods, node types, and limits.",
        "system.handshake" => "Negotiate a compatible protocol version before requests.",
        "status.get" => "Return backend, runtime, and audio availability status.",
        "system.osTransition" => {
            "Apply a lock, sign-out, sleep, or resume lifecycle transition policy."
        }
        "system.diagnostics" => "Return a redacted backend diagnostic snapshot.",
        "system.checkSetup" => "Check saved sessions against the active audio devices: outputs or Surround inputs Play would refuse, feedback loops (also across sessions), missing devices and cable rates, and the reasons a session cannot play (nothing connected, no output, an unfinished path, a limit passed, no device or plugin chosen: the same codes, cards and fixes Play gives in error.data.reasons). Each finding has a plain fix; nothing is changed.",
        "diagnostics.getVerbose" => "Report whether opt-in verbose logging is on and how long it has left.",
        "diagnostics.setVerbose" => "Switch opt-in verbose logging on for one hour (routine reads and request durations, never parameters, paths or audio), or off.",
        "system.quit" => "Finalize active recorders and stop all running sessions before the owner exits.",
        "clients.list" => "List enrolled local client identities and roles.",
        "clients.authorize" => "Authorize a client with an explicit built-in role.",
        "clients.revoke" => "Revoke a client enrollment without deleting its audit record.",
        "operations.get" => "Read the durable outcome of an idempotent operation.",
        "operations.cancel" => "Cancel a pending operation when it has not completed.",
        "recordings.list" => "List persisted recording metadata without touching audio files.",
        "audioMedia.beginUpload" => "Begin a bounded WAV/MP3 upload that will be decoded off the audio callback and stored under an opaque backend media ID.",
        "audioMedia.uploadChunk" => "Append the next ordered bounded chunk of a selected WAV/MP3 file.",
        "audioMedia.finishUpload" => "Validate, decode, and persist a complete WAV/MP3 audio source.",
        "audioMedia.importTemporaryRecording" => "Convert a completed temporary-take WAV into expiring graph media, then remove its temporary recording file and library entry.",
        "audioMedia.delete" => "Delete imported audio media that is not referenced by any session graph.",
        "timeShift.transport" => "Pause, resume, jump back or forward 10 s, or return to live on one running Time Shift node; status reads its buffer.",
        "meters.reset" => "Reset held sample peaks and clipping statistics of one prepared Meter without changing audio or the saved graph.",
        "soundLibrary.list" => "List the built-in sounds for the Soundboard picker: id, title, category, tags, duration and license.",
        "soundLibrary.read" => "Read one built-in sound as base64 FLAC, for previewing in the picker. The preview never goes to a route.",
        "midi.devices" => "List connected MIDI keyboards, and for each Instrument tool of a playing route which device it listens to and whether that device is connected.",
        "midi.sendEvents" => "Play notes on a running Instrument tool: note on/off (a note can last durationMs), control change (such as the sustain pedal), pitch bend, aftertouch and all-notes-off. Events start at the next audio block, or afterMs later.",
        "soundboard.trigger" => "Press (or release) one slot of a running Soundboard tool; the sound starts at the next audio block. An optional mode (once, loop, toggle, hold) replaces the slot's own for this press.",
        "soundboard.stop" => "Fade out one slot, or every slot when no slot is given, of a running Soundboard tool.",
        "soundboard.status" => "Which Soundboard slots are loaded and playing, with progress and ignored or dropped triggers.",
        "audioSources.transport" => "Play or stop one prepared Test Signal or audio-file source without stopping other graph routes; pause applies to audio files.",
        "recorders.list" => "List live in-memory recorder states and frame boundaries.",
                "recorders.create" => "Create and attach an unarmed file recorder under the approved root. Omitted dither defaults to TPDF for integer output and is disabled for Float32 and MP3.",
        "recorders.arm" => "Arm a session recorder without opening an audio device.",
        "recorders.start" => "Start a recorder at an explicit engine frame boundary.",
        "recorders.pause" => "Pause a recorder at an explicit engine frame boundary.",
        "recorders.resume" => "Resume a recorder at an explicit engine frame boundary.",
        "recorders.split" => "Split a recorder at an explicit engine frame boundary.",
        "recorders.startRecording" => "Start recording a Recorder node now with its own settings (format, automatic split). Works while the route plays; returns the new file path.",
        "recorders.stopRecording" => "Stop a Recorder node's recording and finalize its file. An optional expectedRecorderId refuses to stop a different take that replaced it. Does nothing when it is not recording.",
        "recorders.stop" => "Stop a recorder at an explicit engine frame boundary.",
        "devices.getAccess" => "Whether the user allowed the desktop app to open audio devices when Play is pressed.",
        "devices.setAccess" => "Allow or withdraw the desktop app's permission to open audio devices on Play. Desktop window only.",
        "recordings.getRoot" => "Read the approved recording folder (null until the user chooses one) and a suggested folder.",
        "recordings.setRoot" => "Approve a local folder for every recording; create it when create is true. Desktop app only.",
        "recordings.get" => {
            "Read one persisted recording metadata resource without touching its file."
        }
        "recordings.recovery" => {
            "Read a validated recorder recovery checkpoint without touching audio files."
        }
        "recordings.reveal" => "Reveal a recorded file in the operating system file browser.",
        "recordings.preview" => "Inspect recording file format metadata without decoding audio.",
        "recordings.setMetadata" => {
            "Update recording metadata without changing audio content or path."
        }
        "recordings.rename" => "Rename a recording within its approved directory.",
        "safety.setPrivacyMute" => "Latch or clear process-local privacy mute for capture paths.",
        "recovery.clearSafeMode" => {
            "Clear the latched crash-recovery safe mode after an operator confirms stability."
        }
        "startup.get" => "Report the desired sign-in startup policy and registration capability.",
        "virtualCable.status" => "Report the AudioRouter cable driver state, version and cables (read-only; installation is a shell command).",
        "virtualCable.beginMaintenance" => "Pause the cable route and release the cable driver before the desktop window changes the driver. Desktop window only.",
        "virtualCable.endMaintenance" => "End a cable driver change: resume the paused cable route, or stop it after a removal. Desktop window only.",
        "startup.plan" => "Preview a sign-in startup policy change without applying OS registration.",
        "startup.apply" => "Apply a validated sign-in startup policy when native registration is available.",
        "recordings.removeEntry" => "Remove a recording library entry without deleting its file.",
        "recordings.recycle" => {
            "Move a recording to the operating system Recycle Bin after explicit confirmation."
        }
        "devices.list" => "List authoritative audio endpoint descriptors.",
        "nativeEndpoints.prepare" => {
            "Prepare exact capture/render clients without starting audio."
        }
        "nativeOutputs.prepare" => {
            "Prepare multiple exact physical render clients as independent bounded output branches without starting audio."
        }
        "nativeMultiInputs.prepare" => {
            concat!("Prepare multiple exact physical and/or application-capture clients for a validated mixer/fan-out graph, including pre-bound plugin stages, without starting audio.", refusal_reasons_note!())
        }
        "nativePaths.prepare" => {
            concat!("Prepare a saved session for Play from the exact devices and applications stored on its nodes, without starting audio. The backend picks the worker (`worker`: one microphone to one output through a straight chain plays on the single-endpoint worker, everything else on the multi-path worker); every door (desktop, REST, MCP) gets the same choice.", refusal_reasons_note!())
        }
        "nativeBridges.prepare" => {
            "Prepare one exact project-driver render-source and capture-sink lease pair without starting audio."
        }
        "nativeBridges.detach" => {
            "Detach one stopped project-driver bridge lease pair for an exact virtual bus."
        }
        "nativeBridges.heartbeat" => {
            "Refresh all prepared project-driver bridge leases on the control thread."
        }
        "nativeEndpoints.rebind" => {
            "Rebind an attached stopped native worker to refreshed exact endpoints without starting audio."
        }
        "nativeEndpoints.detach" => {
            "Detach a stopped native endpoint worker so exact bindings can be replaced."
        }
        "nativeDuplex.detach" => {
            "Detach a stopped native duplex bridge so its exact driver binding can be replaced."
        }
        "nativeApplications.prepare" => {
            "Prepare a verified application process-loopback capture and exact render client without starting audio."
        }
        "nativeEndpoints.pump" => {
            "Drain a bounded amount of already-available native audio for a running session."
        }
        "nativeDuplex.pump" => {
            "Drain bounded already-available audio from both directions of a running duplex session."
        }
        "nativeRenderSources.pump" => {
            "Drain bounded already-available audio from a running virtual render-source worker."
        }
        "nativeMultiInputs.pump" => {
            "Drain bounded already-available audio from several capture workers into their prepared fan-out graph."
        }
        "nativeMultiInputs.bindBranches" => {
            "Bind ordered validated fan-out destination nodes to branch-local virtual, recording, and tool observers."
        }
        "plugins.scan" => "Scan a plugin directory and run isolated role discovery. With an exact VST2 shell path, only that binary runs in a worker to list its sub-plugins without loading them individually.",
        "plugins.list" => "List the last bounded plugin scan inventory without scanning or loading plugin code.",
        "plugins.inventory" => "List every remembered plugin scan (one per scanned folder, persisted across restarts) without scanning or loading plugin code.",
        "plugins.retry" => "Explicitly refresh a plugin inventory after a prior scan failure or quarantine decision.",
        "plugins.inspect" => "Inspect one explicitly selected plugin binary without loading plugin code.",
        "plugins.saveState" => "Capture the opaque state of a plugin node in a playing route and store it; set the returned stateId on the node to restore it on the next start.",
        "plugins.openEditor" => "Open the native editor of a plugin node in a playing route inside a parent window owned by the calling desktop shell.",
        "plugins.closeEditor" => "Close a plugin node editor. The editor shows the instance that processes audio, so edits already apply live.",
        "plugins.resume" => "Retry a plugin in a playing route that was silenced because it passed a recording device's audio through unchanged (for example an unlicensed plugin). Audio resumes only if the plugin has changed audio since; otherwise it stays silent and resumed is false.",
        "plugins.parameters" => "Load one currently scanned plugin in its isolated worker and return bounded parameter descriptors.",
        "plugins.buses" => "Load one currently scanned plugin in its isolated worker and return its exact audio input/output buses, including any declared auxiliary input that can become a sidechain port.",
        "plugins.removeSidechainPort" => "Remove the sidechain port of a plugin node; refused while a connection still uses it.",
        "plugins.addSidechainPort" => "Add a named sidechain port from a declared VST3 auxiliary bus or explicitly labelled VST2 key pins. Creates no Mixer or connection.",
        "plugins.programs" => "List bounded program names and any VST3 unit hierarchy for a plugin node in a playing route; VST3 programs are read-only.",
        "plugins.selectProgram" => "Select one bounded VST2 program by index on a plugin node in a playing route.",
        "plugins.applyPreset" => "Apply a bounded VST2 .fxp or .fxb preset file from the plugin's own directory to a plugin node in a playing route.",
        "plugins.prepareUpdate" => "Prepare replacement node parameters from a current scan after a vendor update, retaining the old state asset. Does not change a route or start audio: apply the returned parameters through graph plan/commit. resetState deliberately starts from defaults instead.",
        "virtualDevices.list" => "List managed virtual bus desired state without activating endpoints.",
        "virtualDevices.plan" => "Validate a managed virtual bus lifecycle change without applying it.",
        "virtualDevices.apply" => "Apply a validated virtual bus lifecycle plan to desired state.",
        "virtualDevices.provision" => "Provision one explicitly selected managed virtual bus device.",
        "virtualDevices.remove" => "Remove one explicitly selected managed virtual bus device.",
        "virtualRoutes.list" => "List explicit cross-session virtual-bus routes without activating audio.",
        "virtualRoutes.replace" => "Atomically replace explicit cross-session routes using a revision and idempotency key.",
        "apps.list" | "applications.list" => {
            "List discoverable application identities and observed Windows audio-session activity for binding."
        }
        "obs.status" => "Report the OBS connection and OBS audio sources: live from OBS, or from its last saved scene collection while it is closed.",
        "obs.refresh" => "Read OBS audio sources again, reconnecting if OBS has started since.",
        "obs.connect" => "Connect to OBS on this PC through its WebSocket server, with the password from OBS settings or a pasted one. The password is never stored or returned.",
        "obs.disconnect" => "Disconnect from OBS and forget its password and any pending restore.",
        "obs.preview" => "Check OBS source changes and return each with the value it replaces. Nothing is sent to OBS.",
        "obs.apply" => "Make the changes of a confirmed preview in OBS, skipping any source changed in OBS since the preview.",
        "obs.restore" => "Put back the OBS values the last apply replaced.",
        "nodes.types" => "List supported node types and their availability.",
        "routes.inspect" => "Trace every source and tool upstream of a destination node (an ID or exact name), in the open session by default.",
        "graph.history" => "List bounded committed graph revisions for a session.",
        "graph.undoPlan" => "Prepare an inverse graph plan from retained history.",
        "events.subscribe" => "Replay retained state events from an optional cursor.",
        "nodes.describe" => "Describe node types, availability, and realtime cost.",
        "presets.list" => "List explainable built-in processing presets.",
        "processors.list" => "List built-in DSP processor metadata and availability.",
        "processors.response" => "Evaluate a bounded parametric-EQ magnitude response using the DSP coefficient path.",
        "sessions.get" => "Return one session resource (default: the open session).",
        "sessions.export" => "Export one canonical session document (default: the open session) without changing state; raw=true returns the original stored text for recovery, including quarantined sessions, without validating or executing it.",
        "sessions.exportFile" => "Export to the exact local destination approved by the desktop Save dialog in the last five minutes; consumes that approval. Desktop only.",
        "sessions.approveExport" => "Approve one local export destination and optional replacement after the native Save dialog. Desktop only; not available to HTTP or MCP clients.",
        "sessions.importFile" => "Import a .audiorouter session file as a new stopped session.",
        "sessions.importPlan" => "Validate a stopped session import without persisting it.",
        "sessions.importCommit" => "Commit a previously validated stopped session import.",
        "sessions.list" => "List session resources with stable cursor pagination.",
        "sessions.active.get" => "Return the currently selected editing session, without starting audio.",
        "sessions.active.set" => "Select an existing editing session and notify connected desktop clients; this does not start audio.",
        "sessions.create" => "Create a validated stopped session resource.",
        "sessions.duplicate" => "Clone a session into a new stopped resource.",
        "graph.versions" => "List a session's saved versions with when each was saved and by which client.",
        "graph.restorePlan" => "Plan going back to a saved version. Committing it makes a new version, so later ones are kept.",
        "nodes.compare" => "While a route plays, hear it without the listed tools until released. Nothing is saved, and a hold ends by itself after 30 seconds. An empty list releases.",
        "toolPresets.list" => "List the named settings a person saved for each kind of tool.",
        "toolPresets.save" => "Save settings for a kind of tool under a name. Saving a name again replaces it. Apply one with nodes.set.",
        "toolPresets.delete" => "Delete a named tool preset.",
        "sessions.goals" => "List the starting routes a session can be made from, in plain words.",
        "sessions.createFromGoal" => "Make a new stopped session from a goal. It chooses no devices, starts no audio and arms no recorder, and returns what the person must still choose.",
        "sessions.delete" => "Delete a stopped session resource and its history.",
        "graph.plan" => "Validate and preview a graph candidate without mutation.",
        "graph.commit" => "Commit an unexpired graph plan with idempotent mutation. Optional requireStoppedSessionId rejects if its saved session or native worker is running or attached.",
        "session.start" | "sessions.start" => {
            "Start an already-prepared committed route (default: the open session). For a saved multi-path audio session, call nativePaths.prepare (HTTP POST /api/v1/nativePaths/prepare) with sessionId first; preparation requires deviceAdministration and does not start playback. Desktop Play performs preparation first. A route with audio-device nodes that is not prepared is refused (nodeNotReady) instead of reporting running with no sound; sessions.play prepares and starts in one step. Alternatively temporarily preview a validated candidate graph without saving a new session revision; candidate preview requires both sessionControl and graphWrite grants plus a prepared single-endpoint native route."
        }
        "session.stop" | "sessions.stop" => {
            "Stop a session's audio (default: the open session) and publish its lifecycle result."
        }
        "sessions.play" => concat!("Play a saved session (default: the active session): prepares every device chosen on its nodes and starts, like the Play button. Needs the device administration grant.", refusal_reasons_note!()),
        "sessions.togglePlay" => "Play the session if it is stopped, stop it if it is playing (one StreamDeck key). Needs the device administration grant.",
        "sessions.summary" => "Describe a session in plain terms: nodes with readable settings, connections by name, playing and privacy-mute state.",
        "safety.togglePrivacyMute" => "Mute the microphone if it is live, unmute it if it is muted. Returns the new state.",
        "nodes.catalog" => "List the tools and devices that can be added by kind, with a plain description, inputs, outputs and settings.",
        "nodes.set" => "Change one node, found by ID or name: settings (parameters), enabled, bypass or name. Applied live and saved.",
        "nodes.toggle" => "Flip one node's enabled, bypass, an on/off setting or a two-choice setting (for example an Input or Output Switch between A and B). Applied live and saved.",
        "nodes.add" => "Add a tool or device by kind (see nodes.catalog), optionally between two connected nodes or after a node. Saved.",
        "nodes.remove" => "Remove a node by ID or name; by default its upstream and downstream nodes are reconnected. Saved.",
        "sessions.rename" => "Rename a session (default: the active one). Saved as a new revision; audio is not interrupted.",
        "connections.add" => "Connect two nodes by ID or name. Optionally select fromOutput and toInput by port name; defaults to the first output and first free input. Saved.",
        "connections.remove" => "Remove connections between two nodes, optionally limited by fromOutput and toInput port names. Saved.",
        "meters.levels" => "Current level of each playing node (peak and RMS dBFS, clipping, and reduction for Gate, Compressor, Limiter and Duck).",
        _ => "Invoke an AudioRouter control-plane method.",
    }
}

/// Optional continuity statistics of the backend audio service, attached to
/// native pump results (see `AudioServiceStats`).
pub(crate) fn audio_service_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "active": { "type": "boolean" },
            "passes": { "type": "integer", "minimum": 0 },
            "lateGaps": { "type": "integer", "minimum": 0 },
            "maxGapMicros": { "type": "integer", "minimum": 0 }
        },
        "required": ["active", "passes", "lateGaps", "maxGapMicros"],
        "additionalProperties": false
    })
}

/// The dedicated multi-input audio thread's continuity, present while it
/// runs. Its gaps, not the control thread's, are the audible risk then.
pub(crate) fn audio_thread_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "passes": { "type": "integer", "minimum": 0 },
            "lateGaps": { "type": "integer", "minimum": 0 },
            "maxGapMicros": { "type": "integer", "minimum": 0 },
            "pumpErrors": { "type": "integer", "minimum": 0 },
            "skippedPasses": { "type": "integer", "minimum": 0 }
        },
        "required": ["passes", "lateGaps", "maxGapMicros", "pumpErrors", "skippedPasses"],
        "additionalProperties": false
    })
}

/// `sessionId` of a node-targeted runtime call; the backend defaults it to
/// the active session (`resolve_node_target`).
fn target_session() -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES,
        "description": "Optional; defaults to the active session." })
}

/// `nodeId` of a node-targeted runtime call: an ID or the exact node name.
fn target_node() -> Value {
    json!({ "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES,
        "description": "Node ID, or the node's exact name (case-insensitive)." })
}

pub(crate) fn object_schema(properties: Value, required: &[&str]) -> Value {
    let required = required
        .iter()
        .map(|value| Value::String((*value).into()))
        .collect::<Vec<_>>();
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

pub(crate) fn method_input_schema(name: &str) -> Value {
    match name {
        "diagnostics.setVerbose" => {
            object_schema(json!({ "enabled": { "type": "boolean" } }), &["enabled"])
        }
        "system.quit" => object_schema(
            json!({
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["idempotencyKey"],
        ),
        "system.handshake" => object_schema(
            json!({
                "protocolVersion": {
                    "type": "object",
                    "properties": {
                        "major": { "type": "integer", "minimum": 0 },
                        "minor": { "type": "integer", "minimum": 0 }
                    },
                    "required": ["major", "minor"],
                    "additionalProperties": false
                }
            }),
            &["protocolVersion"],
        ),
        "system.checkSetup" => object_schema(
            json!({
                "sessionId": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &[],
        ),
        "system.osTransition" => object_schema(
            json!({
                "transition": { "enum": ["lock", "signOut", "sleep", "resume"] },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["transition", "idempotencyKey"],
        ),
        "clients.list" => object_schema(
            json!({
                "includeEnrollmentVersion": { "type": "boolean", "default": false, "description": "Include the opaque enrollmentVersion on each row for guarded authorization." }
            }),
            &[],
        ),
        "clients.authorize" => object_schema(
            json!({
                "clientId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "role": { "enum": ["observer", "editor", "operator"] },
                "allowRecording": { "type": "boolean", "description": "Also let this client start, stop, rename and tag recordings (default false). Each authorization sets it again; revoking clears it." },
                "expectedEnrollmentVersion": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_storage::MAX_ENROLLMENT_VERSION_BYTES, "description": "Set to the enrollmentVersion from clients.list with includeEnrollmentVersion: true to apply only to that version, or null to apply only when no enrollment exists (a revoked row still exists). Omit for unconditional authorization. A stale version returns revisionConflict." },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["clientId", "role", "idempotencyKey"],
        ),
        "clients.revoke" => object_schema(
            json!({
                "clientId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["clientId", "idempotencyKey"],
        ),
        "operations.get" => object_schema(
            json!({ "operationId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["operationId"],
        ),
        "operations.cancel" => object_schema(
            json!({
                "operationId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["operationId", "idempotencyKey"],
        ),
        "recordings.list" => object_schema(
            json!({
                "sessionId": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "cursor": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_RECORDING_LIST_ITEMS }
            }),
            &[],
        ),
        "audioMedia.beginUpload" => object_schema(
            json!({
                "fileName": { "type": "string", "minLength": 1, "maxLength": 256 },
                "sizeBytes": { "type": "integer", "minimum": 1, "maximum": audiorouter_storage::MAX_AUDIO_MEDIA_BYTES }
            }),
            &["fileName", "sizeBytes"],
        ),
        "audioMedia.uploadChunk" => object_schema(
            json!({
                "uploadId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "chunkIndex": { "type": "integer", "minimum": 0, "maximum": 1024 },
                "dataBase64": { "type": "string", "minLength": 4, "maxLength": AUDIO_UPLOAD_CHUNK_BYTES * 4 / 3 + 8 }
            }),
            &["uploadId", "chunkIndex", "dataBase64"],
        ),
        "audioMedia.finishUpload" => object_schema(
            json!({
                "uploadId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["uploadId"],
        ),
        "audioMedia.importTemporaryRecording" => object_schema(
            json!({
                "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES }
            }),
            &["recordingId"],
        ),
        "audioMedia.delete" => object_schema(
            json!({
                "mediaId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["mediaId"],
        ),
        "timeShift.transport" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node(),
                "action": { "enum": ["pause", "resume", "back", "forward", "live", "status"] }
            }),
            &["nodeId", "action"],
        ),
        "soundLibrary.list" => object_schema(json!({}), &[]),
        "soundLibrary.read" => object_schema(
            json!({ "id": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES } }),
            &["id"],
        ),
        "midi.devices" => object_schema(json!({}), &[]),
        "midi.sendEvents" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node(),
                "events": {
                    "type": "array", "minItems": 1, "maxItems": crate::midi::MAX_SEND_EVENTS,
                    "items": {
                        "type": "object",
                        "properties": {
                            "type": { "enum": ["noteOn", "noteOff", "controlChange", "pitchBend", "aftertouch", "allNotesOff"] },
                            "channel": { "type": "integer", "minimum": 1, "maximum": 16, "description": "MIDI channel, 1 when omitted." },
                            "note": { "type": "integer", "minimum": 0, "maximum": 127, "description": "Note number; 60 is middle C, 69 is A 440 Hz." },
                            "velocity": { "type": "integer", "minimum": 1, "maximum": 127, "description": "How hard a noteOn is played; 100 when omitted." },
                            "durationMs": { "type": "integer", "minimum": 0, "maximum": crate::midi::MAX_SCHEDULE_MS, "description": "noteOn only: release the note after this long." },
                            "afterMs": { "type": "integer", "minimum": 0, "maximum": crate::midi::MAX_SCHEDULE_MS, "description": "Start the event this long after the call." },
                            "controller": { "type": "integer", "minimum": 0, "maximum": 127, "description": "controlChange: controller number (1 modulation, 64 sustain pedal)." },
                            "value": { "type": "integer", "minimum": 0, "maximum": 127, "description": "controlChange or aftertouch value." },
                            "bend": { "type": "number", "minimum": -1.0, "maximum": 1.0, "description": "pitchBend amount from -1 (down) to 1 (up)." }
                        },
                        "required": ["type"],
                        "additionalProperties": false
                    }
                }
            }),
            &["nodeId", "events"],
        ),
        "soundboard.trigger" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node(),
                "slot": { "type": "integer", "minimum": 1, "maximum": audiorouter_domain::SOUNDBOARD_SLOTS },
                "action": { "enum": ["press", "release"] },
                "mode": { "enum": ["once", "loop", "toggle", "hold"] }
            }),
            &["nodeId", "slot"],
        ),
        "soundboard.stop" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node(),
                "slot": { "type": "integer", "minimum": 1, "maximum": audiorouter_domain::SOUNDBOARD_SLOTS }
            }),
            &["nodeId"],
        ),
        "soundboard.status" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node()
            }),
            &["nodeId"],
        ),
        "audioSources.transport" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node(),
                "action": { "enum": ["play", "pause", "stop", "status"] }
            }),
            &["nodeId", "action"],
        ),
        "meters.reset" => object_schema(
            json!({ "sessionId": target_session(), "nodeId": target_node() }),
            &["nodeId"],
        ),
        "recorders.list" => object_schema(json!({}), &[]),
        "recorders.create" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "recorderId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "format": { "enum": ["wavPcm16", "wavPcm24", "wavFloat32", "flac16", "flac24", "mp3"] },
                "sequence": { "type": "integer", "minimum": 0 },
                "channels": { "type": "integer", "enum": [1, 2] },
                "sampleRate": { "type": "integer", "enum": [44100, 48000] },
                "dither": { "type": "boolean", "description": "Optional; defaults to TPDF for integer WAV/FLAC and false for WAV Float32 or MP3." },
                "queueCapacity": { "type": "integer", "minimum": 1, "maximum": audiorouter_recording::MAX_RECORDING_QUEUE_CHUNKS },
                "maximumChunksPerPass": { "type": "integer", "minimum": 1 },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &[
                "sessionId",
                "nodeId",
                "recorderId",
                "format",
                "sequence",
                "channels",
                "sampleRate",
                "queueCapacity",
                "maximumChunksPerPass",
                "idempotencyKey",
            ],
        ),
        "recorders.arm" => recorder_input_schema(false),
        "recorders.start" | "recorders.pause" | "recorders.resume" | "recorders.split"
        | "recorders.stop" => recorder_input_schema(true),
        "devices.getAccess" => object_schema(json!({}), &[]),
        "devices.setAccess" => object_schema(
            json!({
                "allowed": { "type": "boolean" },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["allowed", "idempotencyKey"],
        ),
        "recordings.getRoot" => object_schema(json!({}), &[]),
        "recordings.setRoot" => object_schema(
            json!({
                "root": { "type": "string", "minLength": 1, "maxLength": 1024 },
                "create": { "type": "boolean" },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["root", "idempotencyKey"],
        ),
        "recorders.startRecording" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["nodeId", "idempotencyKey"],
        ),
        "recorders.stopRecording" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "expectedRecorderId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["nodeId", "idempotencyKey"],
        ),
        "devices.list" => object_schema(
            json!({
                "cursor": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_DEVICE_LIST_ITEMS },
                "includeInactive": { "type": "boolean" }
            }),
            &[],
        ),
        "nativeEndpoints.prepare" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "captureEndpointId": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES },
                "renderEndpointId": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES }
            }),
            &["sessionId", "captureEndpointId", "renderEndpointId"],
        ),
        "nativeOutputs.prepare" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "renderEndpointIds": { "type": "array", "minItems": 1, "maxItems": audiorouter_engine::MAX_AUDIO_TAPS, "items": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES } }
            }),
            &["sessionId", "renderEndpointIds"],
        ),
        "nativeMultiInputs.prepare" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "sources": { "type": "array", "minItems": 2, "maxItems": audiorouter_engine::MAX_MIXER_INPUTS, "items": { "type": "object", "oneOf": [
                    { "properties": { "kind": { "const": "physical" }, "endpointId": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES } }, "required": ["kind", "endpointId"], "additionalProperties": false },
                    { "properties": { "kind": { "const": "generated" } }, "required": ["kind"], "additionalProperties": false },
                    { "properties": { "kind": { "const": "application" }, "processId": { "type": "integer", "minimum": 1 }, "executable": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES }, "executablePath": { "type": ["string", "null"] }, "creationTime100ns": { "type": "string", "minLength": 1, "maxLength": 20 }, "mode": { "enum": ["include", "exclude"] } }, "required": ["kind", "processId", "executable", "creationTime100ns", "mode"], "additionalProperties": false }
                ] } }
            }),
            &["sessionId", "sources"],
        ),
        "nativePaths.prepare" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "candidate": { "type": "object", "description": "Optional unsaved edit of this session at its saved revision. Only a route the single-endpoint worker plays is prepared for it; any other shape is answered with prepared: false (save the route first)." }
            }),
            &["sessionId"],
        ),
        "nativeBridges.prepare" => object_schema(
            json!({
                "busId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "devicePath": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES },
                "renderMappingPath": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES },
                "captureMappingPath": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES },
                "leaseMs": { "type": "integer", "minimum": 1, "maximum": audiorouter_protocol::MAX_AUDIO_BRIDGE_LEASE_MS }
            }),
            &[
                "busId",
                "generation",
                "devicePath",
                "renderMappingPath",
                "captureMappingPath",
            ],
        ),
        "nativeBridges.detach" => object_schema(
            json!({
                "busId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["busId"],
        ),
        "nativeBridges.heartbeat" => object_schema(json!({}), &[]),
        "nativeEndpoints.rebind" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "captureEndpointId": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES },
                "renderEndpointId": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES }
            }),
            &["sessionId", "captureEndpointId", "renderEndpointId"],
        ),
        "nativeEndpoints.detach" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["sessionId"],
        ),
        "nativeDuplex.detach" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["sessionId"],
        ),
        "nativeApplications.prepare" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "processId": { "type": "integer", "minimum": 1, "maximum": u32::MAX },
                "executable": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES },
                "executablePath": { "type": ["string", "null"], "maxLength": MAX_CONTROL_STRING_BYTES },
                "creationTime100ns": { "type": "string", "pattern": "^[0-9]+$", "maxLength": 20 },
                "mode": { "enum": ["include", "exclude"] },
                "renderEndpointId": { "type": "string", "minLength": 1, "maxLength": MAX_CONTROL_STRING_BYTES }
            }),
            &[
                "sessionId",
                "processId",
                "executable",
                "creationTime100ns",
                "mode",
                "renderEndpointId",
            ],
        ),
        "nativeEndpoints.pump" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "maxPackets": { "type": "integer", "minimum": 1, "maximum": audiorouter_windows_audio::MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE }
            }),
            &["sessionId", "generation"],
        ),
        "nativeDuplex.pump" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "maxInputQuanta": { "type": "integer", "minimum": 1, "maximum": audiorouter_windows_audio::MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE },
                "maxOutputPackets": { "type": "integer", "minimum": 1, "maximum": audiorouter_windows_audio::MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE }
            }),
            &["sessionId", "generation"],
        ),
        "nativeRenderSources.pump" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "maxQuanta": { "type": "integer", "minimum": 1, "maximum": audiorouter_windows_audio::MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE }
            }),
            &["sessionId", "generation"],
        ),
        "nativeMultiInputs.pump" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "maxPackets": { "type": "integer", "minimum": 1, "maximum": audiorouter_windows_audio::MAX_ENDPOINT_WORKER_PACKETS_PER_WAKE }
            }),
            &["sessionId", "generation"],
        ),
        "nativeMultiInputs.bindBranches" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "generation": { "type": "integer", "minimum": 1 },
                "branchNodeIds": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": audiorouter_engine::MAX_AUDIO_TAPS,
                    "items": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
                }
            }),
            &["sessionId", "generation", "branchNodeIds"],
        ),
        "plugins.scan" => object_schema(
            json!({
                "directory": { "type": "string", "minLength": 1 },
                "shellPath": { "type": "string", "minLength": 1 }
            }),
            &["directory"],
        ),
        "plugins.list" => object_schema(
            json!({
                "directory": { "type": "string", "minLength": 1 }
            }),
            &["directory"],
        ),
        "plugins.inventory" => object_schema(json!({}), &[]),
        "plugins.retry" => object_schema(
            json!({
                "directory": { "type": "string", "minLength": 1 },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["directory", "idempotencyKey"],
        ),
        "plugins.inspect" => object_schema(
            json!({
                "path": { "type": "string", "minLength": 1 }
            }),
            &["path"],
        ),
        "plugins.buses" => object_schema(
            json!({
                "path": { "type": "string", "minLength": 1 },
                "classId": { "type": "string", "minLength": 1 }
            }),
            &["path"],
        ),
        "plugins.parameters" => object_schema(
            json!({
                "path": { "type": "string", "minLength": 1 },
                "classId": { "type": "string", "minLength": 1, "description": "Optional audio-effect class ID from the scan; selects an effect in a multi-effect VST3 module." },
                "instrument": { "type": "boolean", "description": "Load the plugin as an instrument (a synth or sampler, for the Instrument tool) instead of an effect. false when omitted." }
            }),
            &["path"],
        ),
        "plugins.resume" => object_schema(
            json!({
                "sessionId": target_session(),
                "nodeId": target_node()
            }),
            &["nodeId"],
        ),
        "plugins.prepareUpdate" => object_schema(
            json!({
                "sessionId": target_session(), "nodeId": target_node(), "resetState": { "type": "boolean" }
            }),
            &["nodeId"],
        ),
        "plugins.saveState" | "plugins.closeEditor" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["sessionId", "nodeId"],
        ),
        "plugins.removeSidechainPort" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["nodeId"],
        ),
        "plugins.addSidechainPort" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["nodeId"],
        ),
        "plugins.programs" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &["nodeId"],
        ),
        "plugins.selectProgram" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "program": { "type": "integer", "minimum": 0, "maximum": 255 }
            }),
            &["nodeId", "program"],
        ),
        "plugins.applyPreset" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "presetPath": { "type": "string", "minLength": 1, "maxLength": 32767 }
            }),
            &["nodeId", "presetPath"],
        ),
        "plugins.openEditor" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "parentWindow": { "type": "integer", "minimum": 1 },
                "ownerProcessId": { "type": "integer", "minimum": 1, "maximum": u32::MAX }
            }),
            &["sessionId", "nodeId", "parentWindow", "ownerProcessId"],
        ),
        "virtualDevices.list" => object_schema(
            json!({
                "cursor": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_VIRTUAL_DEVICE_LIST_ITEMS }
            }),
            &[],
        ),
        "virtualDevices.plan" => object_schema(
            json!({
                "operation": virtual_device_operation_schema()
            }),
            &["operation"],
        ),
        "virtualDevices.apply" => object_schema(
            json!({
                "planId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["planId", "idempotencyKey"],
        ),
        "virtualDevices.provision" => object_schema(
            json!({
                "busId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "instanceId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_VIRTUAL_BUS_DRIVER_INSTANCE_ID_CHARS },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["busId", "instanceId", "idempotencyKey"],
        ),
        "virtualDevices.remove" => object_schema(
            json!({
                "busId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["busId", "idempotencyKey"],
        ),
        "virtualRoutes.replace" => object_schema(
            json!({
                "baseRevision": { "type": "integer", "minimum": 0 },
                "routes": { "type": "array", "maxItems": audiorouter_domain::MAX_VIRTUAL_BUS_ROUTES, "items": virtual_bus_route_schema() },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["baseRevision", "routes", "idempotencyKey"],
        ),
        "recordings.get" => object_schema(
            json!({ "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES } }),
            &["recordingId"],
        ),
        "recordings.recovery" => object_schema(
            json!({
                "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES },
                "recoveryRef": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES + 8 },
                "cursor": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES + 8 },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_RECORDING_LIST_ITEMS }
            }),
            &[],
        ),
        "recordings.reveal" => object_schema(
            json!({ "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES } }),
            &["recordingId"],
        ),
        "recordings.preview" => object_schema(
            json!({ "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES } }),
            &["recordingId"],
        ),
        "recordings.setMetadata" => object_schema(
            json!({
                "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES },
                "title": { "type": ["string", "null"], "maxLength": 256 },
                "artist": { "type": ["string", "null"], "maxLength": 256 },
                "comment": { "type": ["string", "null"], "maxLength": 256 },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["recordingId", "idempotencyKey"],
        ),
        "recordings.rename" => object_schema(
            json!({
                "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES },
                "newPath": { "type": "string", "minLength": 1 },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["recordingId", "newPath", "idempotencyKey"],
        ),
        "safety.setPrivacyMute" => object_schema(
            json!({
                "muted": { "type": "boolean" },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["muted", "idempotencyKey"],
        ),
        "recovery.clearSafeMode" => object_schema(
            json!({ "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["idempotencyKey"],
        ),
        "startup.get" => object_schema(json!({}), &[]),
        "virtualCable.status" => object_schema(json!({}), &[]),
        "virtualCable.beginMaintenance" => object_schema(json!({}), &[]),
        "virtualCable.endMaintenance" => {
            object_schema(json!({ "resume": { "type": "boolean" } }), &["resume"])
        }
        "startup.plan" => object_schema(json!({ "enabled": { "type": "boolean" } }), &["enabled"]),
        "startup.apply" => object_schema(
            json!({
                "planId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["planId", "idempotencyKey"],
        ),
        "recordings.removeEntry" => object_schema(
            json!({ "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["recordingId", "idempotencyKey"],
        ),
        "recordings.recycle" => object_schema(
            json!({
                "recordingId": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_RECORDING_ID_BYTES },
                "confirm": { "type": "boolean" },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["recordingId"],
        ),
        "sessions.get" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the session open in AudioRouter." } }),
            &[],
        ),
        "sessions.export" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "raw": { "type": "boolean", "description": "Export the original stored text for recovery, including quarantined sessions; never executes it." } }),
            &[],
        ),
        "sessions.approveExport" => object_schema(
            json!({ "path": { "type": "string", "minLength": 1, "maxLength": 1024 }, "replace": { "type": "boolean" } }),
            &["path"],
        ),
        "sessions.exportFile" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "path": { "type": "string", "minLength": 1, "maxLength": 1024 },
                "replace": { "type": "boolean" }
            }),
            &["sessionId", "path"],
        ),
        "sessions.importFile" => object_schema(
            json!({ "path": { "type": "string", "minLength": 1, "maxLength": 1024 } }),
            &["path"],
        ),
        "sessions.importPlan" => {
            object_schema(json!({ "session": session_item_schema() }), &["session"])
        }
        "sessions.importCommit" => object_schema(
            json!({
                "planId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["planId", "idempotencyKey"],
        ),
        "sessions.delete" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["sessionId", "idempotencyKey"],
        ),
        "session.start" | "sessions.start" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES },
                "candidate": session_item_schema()
            }),
            &["idempotencyKey"],
        ),
        "session.stop" | "sessions.stop" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the session open in AudioRouter." },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["idempotencyKey"],
        ),
        "sessions.list" => object_schema(
            json!({
                "cursor": { "type": ["string", "null"], "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_SESSION_LIST_ITEMS }
            }),
            &[],
        ),
        "sessions.active.get" => object_schema(json!({}), &[]),
        "sessions.active.set" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["sessionId", "idempotencyKey"],
        ),
        "sessions.create" => object_schema(
            json!({
                "session": session_item_schema(),
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["session", "idempotencyKey"],
        ),
        "graph.versions" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES } }),
            &["sessionId"],
        ),
        "graph.restorePlan" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "baseRevision": { "type": "integer", "minimum": 0 },
                "revision": { "type": "integer", "minimum": 0, "description": "A revision from graph.versions." }
            }),
            &["sessionId", "baseRevision", "revision"],
        ),
        "nodes.compare" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodes": { "type": "array", "maxItems": audiorouter_domain::MAX_NODES_PER_SESSION, "items": { "type": "string", "minLength": 1 }, "description": "Tools to leave out, by ID or exact name. An empty list releases the hold." },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["nodes", "idempotencyKey"],
        ),
        "toolPresets.list" => object_schema(
            json!({ "kind": { "type": "string", "minLength": 1, "description": "Only presets for this kind of tool." } }),
            &[],
        ),
        "toolPresets.save" => object_schema(
            json!({
                "kind": { "type": "string", "minLength": 1 },
                "name": { "type": "string", "minLength": 1, "maxLength": 256 },
                "parameters": { "type": "object" },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["kind", "name", "parameters", "idempotencyKey"],
        ),
        "toolPresets.delete" => object_schema(
            json!({ "id": { "type": "string", "minLength": 1 }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["id", "idempotencyKey"],
        ),
        "sessions.goals" => object_schema(json!({}), &[]),
        "sessions.createFromGoal" => object_schema(
            json!({
                "goal": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "A goal ID from sessions.goals." },
                "name": { "type": "string", "maxLength": 256, "description": "Session name. Defaults to the goal's title." },
                "application": {
                    "type": ["object", "null"],
                    "description": "The app for the goal's application source, from applications.list. Without it that source is left out and listed in stillToChoose.",
                    "properties": {
                        "executable": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_APPLICATION_EXECUTABLE_BYTES },
                        "executablePath": { "type": "string", "maxLength": audiorouter_domain::MAX_APPLICATION_PATH_BYTES }
                    },
                    "required": ["executable"],
                    "additionalProperties": false
                },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["goal", "idempotencyKey"],
        ),
        "sessions.duplicate" => object_schema(
            json!({
                "sourceSessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "name": { "type": ["string", "null"] },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["sourceSessionId", "sessionId", "idempotencyKey"],
        ),
        "routes.inspect" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "destinationNode": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Node ID or exact name." }
            }),
            &["destinationNode"],
        ),
        "graph.history" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "cursor": { "type": ["string", "null"], "maxLength": MAX_REVISION_CURSOR_BYTES },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_GRAPH_HISTORY_ITEMS }
            }),
            &["sessionId"],
        ),
        "graph.undoPlan" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "baseRevision": { "type": "integer", "minimum": 0 }
            }),
            &["sessionId", "baseRevision"],
        ),
        "events.subscribe" => object_schema(
            json!({
                "afterSequence": { "type": "integer", "minimum": 0 },
                "backendEpoch": { "type": "integer", "minimum": 0 },
                "categories": {
                    "type": "array",
                    "items": { "type": "string", "minLength": 1, "maxLength": 128, "enum": STATE_CATEGORIES },
                    "maxItems": 32
                },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_EVENT_SUBSCRIPTION_ITEMS },
                "sessionId": { "type": ["string", "null"], "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES }
            }),
            &[],
        ),
        "graph.plan" => object_schema(
            json!({
                "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "baseRevision": { "type": "integer", "minimum": 0 },
                "candidate": session_item_schema()
            }),
            &["sessionId", "baseRevision", "candidate"],
        ),
        "graph.commit" => object_schema(
            json!({
                "planId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "baseRevision": { "type": "integer", "minimum": 0 },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES },
                "requireStoppedSessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Optional commit-time precondition: reject if this planned session is running or owns a native worker. Used for stopped-session recovery edits." },
                "acknowledgments": {
                    "type": ["array", "null"],
                    "items": { "type": "string", "minLength": 1, "maxLength": 2048 },
                    "maxItems": 100
                }
            }),
            &["planId", "baseRevision", "idempotencyKey"],
        ),
        "processors.response" => object_schema(
            json!({
                "sampleRateHz": { "type": "number", "minimum": 8000, "maximum": 192000 },
                "bands": { "type": "array", "maxItems": MAX_RESPONSE_BANDS, "items": {
                    "type": "object", "properties": {
                        "enabled": { "type": "boolean" },
                        "type": { "enum": ["peaking", "lowShelf", "highShelf", "lowPass", "highPass", "bandPass", "allPass", "notch"] },
                        "frequencyHz": { "type": "number", "minimum": 20, "maximum": 20000 },
                        "q": { "type": "number", "minimum": 0.1, "maximum": 20 },
                        "gainDb": { "type": "number", "minimum": -24, "maximum": 24 }
                    }, "required": ["type", "frequencyHz", "q", "gainDb"], "additionalProperties": false
                }},
                "frequenciesHz": { "type": "array", "minItems": 1, "maxItems": MAX_RESPONSE_FREQUENCIES, "items": { "type": "number", "minimum": 1, "maximum": 96000 } }
            }),
            &["sampleRateHz", "bands", "frequenciesHz"],
        ),
        "sessions.play" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["idempotencyKey"],
        ),
        "sessions.togglePlay" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["idempotencyKey"],
        ),
        "sessions.summary" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." } }),
            &[],
        ),
        "meters.levels" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." } }),
            &[],
        ),
        "nodes.catalog" => object_schema(json!({}), &[]),
        "safety.togglePrivacyMute" => object_schema(
            json!({ "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["idempotencyKey"],
        ),
        "nodes.set" => object_schema(
            json!({ "baseRevision": { "type": "integer", "minimum": 0, "description": "Only apply if the saved session still has this revision." }, "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "node": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Node ID or exact name." }, "parameters": { "type": "object", "description": "Settings to change, by name (see nodes.catalog)." }, "enabled": { "type": "boolean" }, "bypass": { "type": "boolean" }, "name": { "type": "string", "minLength": 1, "maxLength": 120 }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["node", "idempotencyKey"],
        ),
        "nodes.toggle" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "node": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Node ID or exact name." }, "target": { "type": "string", "minLength": 1, "maxLength": 128, "description": "enabled, bypass, or an on/off or two-choice setting name." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["node", "target", "idempotencyKey"],
        ),
        "nodes.add" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "kind": { "type": "string", "minLength": 1, "maxLength": 64, "description": "Node kind from nodes.catalog, for example compressor." }, "name": { "type": "string", "minLength": 1, "maxLength": 120 }, "parameters": { "type": "object" }, "between": { "type": "object", "properties": { "from": { "type": "string" }, "to": { "type": "string" } }, "required": ["from", "to"] }, "after": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Node to place the new one after." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["kind", "idempotencyKey"],
        ),
        "nodes.remove" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "node": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Node ID or exact name." }, "bridge": { "type": "boolean", "description": "Reconnect its neighbours (default true)." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["node", "idempotencyKey"],
        ),
        "sessions.rename" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "name": { "type": "string", "minLength": 1, "maxLength": crate::simple::MAX_SESSION_NAME_CHARS, "description": "New session name." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["name", "idempotencyKey"],
        ),
        "connections.add" | "connections.remove" => object_schema(
            json!({ "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Defaults to the active session." }, "from": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Source node ID or name." }, "to": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Destination node ID or name." }, "fromOutput": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Optional source output port name, such as a or b." }, "toInput": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES, "description": "Optional destination input port name." }, "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES } }),
            &["from", "to", "idempotencyKey"],
        ),
        "obs.connect" => object_schema(
            json!({
                "password": { "type": "string", "minLength": 1, "maxLength": crate::obs::MAX_OBS_PASSWORD_BYTES, "writeOnly": true },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["idempotencyKey"],
        ),
        "obs.disconnect" | "obs.restore" => object_schema(
            json!({
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["idempotencyKey"],
        ),
        "obs.preview" => object_schema(
            json!({
                "changes": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": crate::obs::MAX_OBS_CHANGES,
                    "items": {
                        "type": "object",
                        "properties": {
                            "inputName": { "type": "string", "minLength": 1, "maxLength": crate::obs::MAX_OBS_NAME_BYTES },
                            "deviceId": { "type": "string", "minLength": 1, "maxLength": crate::obs::MAX_OBS_DEVICE_ID_BYTES },
                            "muted": { "type": "boolean" }
                        },
                        "required": ["inputName"],
                        "additionalProperties": false
                    }
                }
            }),
            &["changes"],
        ),
        "obs.apply" => object_schema(
            json!({
                "previewId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
            }),
            &["previewId", "idempotencyKey"],
        ),
        _ => object_schema(json!({}), &[]),
    }
}

pub(crate) fn recorder_input_schema(frame_required: bool) -> Value {
    let mut properties = json!({
        "sessionId": { "type": "string", "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "nodeId": { "type": ["string", "null"], "minLength": 1, "maxLength": audiorouter_domain::MAX_ENTITY_ID_BYTES },
                "idempotencyKey": { "type": "string", "minLength": 1, "maxLength": audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES }
    });
    if frame_required {
        properties["frame"] = json!({ "type": "integer", "minimum": 0 });
    }
    if frame_required {
        object_schema(properties, &["sessionId", "frame", "idempotencyKey"])
    } else {
        object_schema(properties, &["sessionId", "idempotencyKey"])
    }
}

pub(crate) fn spectrum_telemetry_schema() -> Value {
    let bands =
        json!({ "type": "array", "items": { "type": "number" }, "minItems": 64, "maxItems": 64 });
    json!({
        "type": "object",
        "properties": { "levelsDb": bands.clone(), "bandFrequenciesHz": bands },
        "required": ["levelsDb", "bandFrequenciesHz"],
        "additionalProperties": false
    })
}

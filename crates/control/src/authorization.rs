//! Client grants, enrollment, request validation and mutation rate limits.

use super::*;
use audiorouter_storage::{EnrollmentExpectation, MAX_ENROLLMENT_VERSION_BYTES};

pub(crate) struct MemoryEnrollment {
    role: ClientRole,
    revoked: bool,
    allow_recording: bool,
    version: String,
}

fn next_memory_enrollment_version() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!("memory-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

#[derive(Debug)]
pub(crate) struct MutationBucket {
    tokens: f64,
    last_refill: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct MutationRateLimiter {
    pub(crate) buckets: HashMap<String, MutationBucket>,
}

impl MutationRateLimiter {
    pub(crate) fn allow(&mut self, client_id: &str) -> Result<(), u64> {
        self.allow_at(client_id, Instant::now())
    }

    pub(crate) fn allow_at(&mut self, client_id: &str, now: Instant) -> Result<(), u64> {
        if !self.buckets.contains_key(client_id) && self.buckets.len() >= MAX_MUTATION_BUCKETS {
            self.buckets.retain(|_, bucket| {
                now.saturating_duration_since(bucket.last_refill) <= MUTATION_BUCKET_RETENTION
            });
            if self.buckets.len() >= MAX_MUTATION_BUCKETS {
                return Err(1_000);
            }
        }
        let bucket = self
            .buckets
            .entry(client_id.to_owned())
            .or_insert_with(|| MutationBucket {
                tokens: MUTATION_BURST,
                last_refill: now,
            });
        let elapsed = now
            .saturating_duration_since(bucket.last_refill)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * MUTATION_RATE_PER_SECOND).min(MUTATION_BURST);
        bucket.last_refill = now;
        if bucket.tokens < 1.0 {
            let retry_after_ms =
                (((1.0 - bucket.tokens) / MUTATION_RATE_PER_SECOND) * 1000.0).ceil() as u64;
            return Err(retry_after_ms.max(1));
        }
        bucket.tokens -= 1.0;
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientGrant {
    scopes: std::collections::HashSet<PermissionScope>,
    /// Only the local desktop shell: the user can consent once (in the app
    /// window) to let it open audio devices on Play, which adds device
    /// administration to this grant. CLI, MCP and remote grants never do.
    device_consent: bool,
}

pub(crate) fn caller_can_restart_devices(grant: &ClientGrant, consent: bool) -> bool {
    grant.allows(PermissionScope::SessionControl)
        && (grant.allows(PermissionScope::DeviceAdministration)
            || (grant.accepts_device_consent() && consent))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientRole {
    Observer,
    Editor,
    Operator,
}

impl ClientGrant {
    pub fn read_only() -> Self {
        Self::with_scopes([PermissionScope::Read])
    }

    pub fn with_scopes(scopes: impl IntoIterator<Item = PermissionScope>) -> Self {
        Self {
            scopes: scopes.into_iter().collect(),
            device_consent: false,
        }
    }

    /// Whether the user's in-app consent can add device administration.
    pub fn accepts_device_consent(&self) -> bool {
        self.device_consent
    }

    /// True when this grant may open a session. A tool whose workflow ends by
    /// opening the session it just created can refuse up front instead of
    /// completing the creation and then failing the open; the Editor role has
    /// `GraphWrite` but not `SessionControl`.
    pub fn can_control_sessions(&self) -> bool {
        self.allows(PermissionScope::SessionControl)
    }

    /// Map an enrolled role to the narrowest built-in grant for that role.
    /// Capture, recording, and device administration are never implied by these
    /// convenience roles and require a separately constructed explicit grant.
    pub fn for_role(role: ClientRole) -> Self {
        match role {
            ClientRole::Observer => Self::read_only(),
            ClientRole::Editor => {
                Self::with_scopes([PermissionScope::Read, PermissionScope::GraphWrite])
            }
            ClientRole::Operator => Self::with_scopes([
                PermissionScope::Read,
                PermissionScope::GraphWrite,
                PermissionScope::SessionControl,
            ]),
        }
    }

    /// Grant the desktop shell's explicitly local user surface the startup
    /// capability and permission to create explicitly requested recordings
    /// in approved roots. Record does not authorize opening capture devices;
    /// this is not an enrolled role and must not be used for remote, MCP, or
    /// CLI clients. PluginScan (explicit metadata scans of chosen folders;
    /// plugins only ever execute in isolated workers) was authorized for the
    /// local shell by the user on 2026-09-25. IntegrationWrite (connect to
    /// OBS and change its sources after a confirmed preview) was authorized
    /// for the local shell by the user on 2026-10-23 (DEC-22).
    pub fn for_desktop_shell() -> Self {
        let mut grant = Self::with_scopes([
            PermissionScope::Read,
            PermissionScope::GraphWrite,
            PermissionScope::SessionControl,
            PermissionScope::Record,
            PermissionScope::StartupWrite,
            PermissionScope::PluginScan,
            PermissionScope::IntegrationWrite,
            PermissionScope::FileExport,
        ]);
        // Opening audio devices on Play needs the user's one-time consent
        // in the app (devices.setAccess), persisted in the database.
        grant.device_consent = true;
        grant
    }

    pub(crate) fn allows(&self, scope: PermissionScope) -> bool {
        self.scopes.contains(&scope)
    }
}

/// A top-level scalar parameter and the JSON types its published schema allows.
struct ScalarRule {
    name: String,
    types: Vec<String>,
    /// The published `minLength` of a string parameter, in characters.
    min_length: Option<usize>,
    /// The published `maxLength` of a string parameter, in characters.
    max_length: Option<usize>,
}

/// The scalar parameter rules of every method, built once from the same
/// schemas `system.describe` publishes. Only plain `string`, `integer`,
/// `number` and `boolean` properties are checked here; objects, arrays and
/// enums keep their own handler messages.
fn scalar_param_rules() -> &'static std::collections::HashMap<&'static str, Vec<ScalarRule>> {
    static RULES: std::sync::OnceLock<std::collections::HashMap<&'static str, Vec<ScalarRule>>> =
        std::sync::OnceLock::new();
    RULES.get_or_init(|| {
        API_METHODS
            .iter()
            .map(|spec| {
                let schema = method_input_schema(spec.name);
                let rules = schema["properties"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, property)| property.get("enum").is_none())
                    .filter_map(|(name, property)| {
                        let declared: Vec<String> = match &property["type"] {
                            Value::String(kind) => vec![kind.clone()],
                            Value::Array(kinds) => kinds
                                .iter()
                                .filter_map(|kind| kind.as_str().map(str::to_owned))
                                .collect(),
                            _ => return None,
                        };
                        let types: Vec<String> =
                            declared.into_iter().filter(|kind| kind != "null").collect();
                        let scalar = !types.is_empty()
                            && types.iter().all(|kind| {
                                matches!(kind.as_str(), "string" | "integer" | "number" | "boolean")
                            });
                        scalar.then(|| ScalarRule {
                            name: name.clone(),
                            types,
                            min_length: property["minLength"]
                                .as_u64()
                                .and_then(|min| usize::try_from(min).ok()),
                            max_length: property["maxLength"]
                                .as_u64()
                                .and_then(|max| usize::try_from(max).ok()),
                        })
                    })
                    .collect();
                (spec.name, rules)
            })
            .collect()
    })
}

/// Refuse a scalar parameter of the wrong JSON type, and a string outside the
/// published `minLength`/`maxLength`. Handlers used to read an optional
/// `sessionId`, `limit` or `kind` with `as_str()`/`as_u64()` and treat a value
/// of another type as absent, so `sessions.summary` with a numeric `sessionId`
/// answered about the active session; they also accepted an empty string for
/// every optional string the schema marks `minLength: 1`. `null` still means
/// omitted.
fn validate_scalar_param_types(
    method: &str,
    params: &serde_json::Map<String, Value>,
) -> Result<(), ControlError> {
    let Some(rules) = scalar_param_rules().get(method) else {
        return Ok(());
    };
    for rule in rules {
        let Some(value) = params.get(&rule.name).filter(|value| !value.is_null()) else {
            continue;
        };
        let matches = rule.types.iter().any(|kind| match kind.as_str() {
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            _ => false,
        });
        if !matches {
            let expected = rule
                .types
                .iter()
                .map(|kind| match kind.as_str() {
                    "integer" => "an integer",
                    "number" => "a number",
                    "boolean" => "a boolean",
                    _ => "a string",
                })
                .collect::<Vec<_>>()
                .join(" or ");
            return Err(ControlError::InvalidRequest(format!(
                "{} must be {expected}",
                rule.name
            )));
        }
        if let (Some(min), Some(text)) = (rule.min_length, value.as_str()) {
            if text.chars().count() < min {
                return Err(ControlError::InvalidRequest(format!(
                    "{} must be at least {min} character{}",
                    rule.name,
                    if min == 1 { "" } else { "s" }
                )));
            }
        }
        if let (Some(max), Some(text)) = (rule.max_length, value.as_str()) {
            if text.chars().count() > max {
                return Err(ControlError::InvalidRequest(format!(
                    "{} must be at most {max} characters",
                    rule.name
                )));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_method_params(
    method: &str,
    params: Option<&Value>,
) -> Result<(), ControlError> {
    let Some(params) = params else {
        return Ok(());
    };
    let mut value_count = 0;
    if method == "audioMedia.uploadChunk" {
        let mut bounded = params.clone();
        let encoded = bounded
            .get("dataBase64")
            .and_then(Value::as_str)
            .ok_or_else(|| ControlError::InvalidRequest("dataBase64 is required".into()))?;
        if encoded.len() > AUDIO_UPLOAD_CHUNK_BYTES * 4 / 3 + 8 {
            return Err(ControlError::InvalidRequest(
                "audio upload chunk exceeds its size limit".into(),
            ));
        }
        if let Some(object) = bounded.as_object_mut() {
            object.insert("dataBase64".into(), Value::String(String::new()));
        }
        validate_control_value_budget(&bounded, 0, &mut value_count)?;
    } else {
        validate_control_value_budget(params, 0, &mut value_count)?;
    }
    let Some(object) = params.as_object() else {
        return Err(ControlError::InvalidRequest(
            "method params must be an object".into(),
        ));
    };
    validate_scalar_param_types(method, object)?;
    let allowed: &[&str] = match method {
        "meters.reset" => &["sessionId", "nodeId"],
        "sessions.get" => &["sessionId"],
        "sessions.export" => &["sessionId", "raw"],
        "sessions.exportFile" => &["sessionId", "path", "replace"],
        "sessions.approveExport" => &["path", "replace"],
        "sessions.importFile" => &["path"],
        "sessions.importPlan" => &["session"],
        "sessions.importCommit" => &["planId", "idempotencyKey"],
        "sessions.delete" => &["sessionId", "idempotencyKey"],
        "sessions.active.get" => &[],
        "sessions.active.set" => &["sessionId", "idempotencyKey"],
        "session.start" | "sessions.start" => &["sessionId", "idempotencyKey", "candidate"],
        "session.stop" | "sessions.stop" => &["sessionId", "idempotencyKey"],
        "sessions.list" => &["cursor", "limit"],
        "sessions.create" => &["session", "idempotencyKey"],
        "graph.versions" => &["sessionId"],
        "graph.restorePlan" => &["sessionId", "baseRevision", "revision"],
        "nodes.compare" => &["sessionId", "nodes", "idempotencyKey"],
        "toolPresets.list" => &["kind"],
        "toolPresets.save" => &["kind", "name", "parameters", "idempotencyKey"],
        "toolPresets.delete" => &["id", "idempotencyKey"],
        "sessions.goals" => &[],
        "sessions.createFromGoal" => &["goal", "name", "application", "idempotencyKey"],
        "sessions.duplicate" => &["sourceSessionId", "sessionId", "name", "idempotencyKey"],
        "routes.inspect" => &["sessionId", "destinationNode"],
        "graph.history" => &["sessionId", "cursor", "limit"],
        "graph.undoPlan" => &["sessionId", "baseRevision"],
        "events.subscribe" => &[
            "afterSequence",
            "backendEpoch",
            "categories",
            "limit",
            "sessionId",
        ],
        "graph.plan" => &["sessionId", "baseRevision", "candidate"],
        "graph.commit" => &[
            "planId",
            "baseRevision",
            "idempotencyKey",
            "acknowledgments",
            "requireStoppedSessionId",
        ],
        "system.handshake" => &["protocolVersion"],
        "system.quit" => &["idempotencyKey"],
        "system.osTransition" => &["transition", "idempotencyKey"],
        "system.checkSetup" => &["sessionId"],
        "clients.authorize" => &[
            "clientId",
            "role",
            "allowRecording",
            "expectedEnrollmentVersion",
            "idempotencyKey",
        ],
        "clients.revoke" => &["clientId", "idempotencyKey"],
        "operations.get" => &["operationId"],
        "operations.cancel" => &["operationId", "idempotencyKey"],
        "recordings.list" => &["sessionId", "cursor", "limit"],
        "audioMedia.beginUpload" => &["fileName", "sizeBytes"],
        "audioMedia.uploadChunk" => &["uploadId", "chunkIndex", "dataBase64"],
        "audioMedia.finishUpload" => &["uploadId"],
        "audioMedia.importTemporaryRecording" => &["recordingId"],
        "audioMedia.delete" => &["mediaId"],
        "soundLibrary.list" => &[],
        "soundLibrary.read" => &["id"],
        "midi.devices" => &[],
        "midi.sendEvents" => &["sessionId", "nodeId", "events"],
        "soundboard.trigger" => &["sessionId", "nodeId", "slot", "action", "mode"],
        "soundboard.stop" => &["sessionId", "nodeId", "slot"],
        "soundboard.status" => &["sessionId", "nodeId"],
        "audioSources.transport" => &["sessionId", "nodeId", "action"],
        "timeShift.transport" => &["sessionId", "nodeId", "action"],
        "recorders.list" => &[],
        "recorders.create" => &[
            "sessionId",
            "nodeId",
            "recorderId",
            "format",
            "sequence",
            "channels",
            "sampleRate",
            "dither",
            "queueCapacity",
            "maximumChunksPerPass",
            "idempotencyKey",
        ],
        "recorders.arm" => &["sessionId", "nodeId", "idempotencyKey"],
        "recorders.start" | "recorders.pause" | "recorders.resume" | "recorders.split"
        | "recorders.stop" => &["sessionId", "nodeId", "frame", "idempotencyKey"],
        "recorders.startRecording" => &["sessionId", "nodeId", "idempotencyKey"],
        "recorders.stopRecording" => &[
            "sessionId",
            "nodeId",
            "expectedRecorderId",
            "idempotencyKey",
        ],
        "devices.getAccess" => &[],
        "devices.setAccess" => &["allowed", "idempotencyKey"],
        "virtualCable.beginMaintenance" => &[],
        "virtualCable.endMaintenance" => &["resume"],
        "recordings.getRoot" => &[],
        "recordings.setRoot" => &["root", "create", "idempotencyKey"],
        "recordings.get" | "recordings.reveal" | "recordings.preview" => &["recordingId"],
        "recordings.recovery" => &["recordingId", "recoveryRef", "cursor", "limit"],
        "recordings.setMetadata" => &[
            "recordingId",
            "title",
            "artist",
            "comment",
            "idempotencyKey",
        ],
        "recordings.rename" => &["recordingId", "newPath", "idempotencyKey"],
        "safety.setPrivacyMute" => &["muted", "idempotencyKey"],
        "recovery.clearSafeMode" => &["idempotencyKey"],
        "recordings.removeEntry" => &["recordingId", "idempotencyKey"],
        "recordings.recycle" => &["recordingId", "confirm", "idempotencyKey"],
        "devices.list" => &["cursor", "limit", "includeInactive"],
        "nativeEndpoints.prepare" | "nativeEndpoints.rebind" => {
            &["sessionId", "captureEndpointId", "renderEndpointId"]
        }
        "nativeOutputs.prepare" => &["sessionId", "generation", "renderEndpointIds"],
        "nativeMultiInputs.prepare" => &["sessionId", "generation", "sources"],
        "nativePaths.prepare" => &["sessionId", "generation", "candidate"],
        "sessions.play" => &["sessionId", "idempotencyKey"],
        "sessions.togglePlay" => &["sessionId", "idempotencyKey"],
        "sessions.summary" => &["sessionId"],
        "meters.levels" => &["sessionId"],
        "nodes.catalog" => &[],
        "safety.togglePrivacyMute" => &["idempotencyKey"],
        "nodes.set" => &[
            "sessionId",
            "baseRevision",
            "node",
            "parameters",
            "enabled",
            "bypass",
            "name",
            "idempotencyKey",
        ],
        "nodes.toggle" => &["sessionId", "node", "target", "idempotencyKey"],
        "nodes.add" => &[
            "sessionId",
            "kind",
            "name",
            "parameters",
            "between",
            "after",
            "idempotencyKey",
        ],
        "nodes.remove" => &["sessionId", "node", "bridge", "idempotencyKey"],
        "sessions.rename" => &["sessionId", "name", "idempotencyKey"],
        "connections.add" | "connections.remove" => &[
            "sessionId",
            "from",
            "to",
            "fromOutput",
            "toInput",
            "idempotencyKey",
        ],
        "nativeBridges.prepare" => &[
            "busId",
            "generation",
            "devicePath",
            "renderMappingPath",
            "captureMappingPath",
            "leaseMs",
        ],
        "nativeBridges.detach" => &["busId"],
        "nativeBridges.heartbeat" => &[],
        "nativeEndpoints.detach" => &["sessionId"],
        "nativeDuplex.detach" => &["sessionId"],
        "nativeApplications.prepare" => &[
            "sessionId",
            "processId",
            "executable",
            "executablePath",
            "creationTime100ns",
            "mode",
            "renderEndpointId",
        ],
        "nativeEndpoints.pump" => &["sessionId", "generation", "maxPackets"],
        "nativeDuplex.pump" => &[
            "sessionId",
            "generation",
            "maxInputQuanta",
            "maxOutputPackets",
        ],
        "nativeRenderSources.pump" => &["sessionId", "generation", "maxQuanta"],
        "nativeMultiInputs.pump" => &["sessionId", "generation", "maxPackets"],
        "nativeMultiInputs.bindBranches" => &["sessionId", "generation", "branchNodeIds"],
        "plugins.scan" => &["directory", "shellPath"],
        "plugins.list" => &["directory"],
        "plugins.inventory" => &[],
        "plugins.retry" => &["directory", "idempotencyKey"],
        "plugins.inspect" => &["path"],
        "plugins.parameters" => &["path", "classId", "instrument"],
        "plugins.buses" => &["path", "classId"],
        "plugins.prepareUpdate" => &["sessionId", "nodeId", "resetState"],
        "plugins.saveState" | "plugins.closeEditor" | "plugins.resume" => &["sessionId", "nodeId"],
        "plugins.removeSidechainPort" => &["sessionId", "nodeId"],
        "plugins.addSidechainPort" => &["sessionId", "nodeId"],
        "plugins.programs" => &["sessionId", "nodeId"],
        "plugins.selectProgram" => &["sessionId", "nodeId", "program"],
        "plugins.applyPreset" => &["sessionId", "nodeId", "presetPath"],
        "plugins.openEditor" => &["sessionId", "nodeId", "parentWindow", "ownerProcessId"],
        "virtualDevices.list" => &["cursor", "limit"],
        "virtualDevices.plan" => &["operation"],
        "virtualDevices.apply" => &["planId", "idempotencyKey"],
        "virtualDevices.provision" => &["busId", "instanceId", "idempotencyKey"],
        "virtualDevices.remove" => &["busId", "idempotencyKey"],
        "virtualRoutes.list" => &[],
        "virtualRoutes.replace" => &["baseRevision", "routes", "idempotencyKey"],
        "startup.plan" => &["enabled"],
        "startup.apply" => &["planId", "idempotencyKey"],
        "diagnostics.getVerbose" => &[],
        "diagnostics.setVerbose" => &["enabled"],
        "obs.status" | "obs.refresh" => &[],
        "obs.connect" => &["password", "idempotencyKey"],
        "obs.disconnect" | "obs.restore" => &["idempotencyKey"],
        "obs.preview" => &["changes"],
        "obs.apply" => &["previewId", "idempotencyKey"],
        "system.describe"
        | "status.get"
        | "system.diagnostics"
        | "startup.get"
        | "virtualCable.status"
        | "apps.list"
        | "applications.list"
        | "nodes.types"
        | "nodes.describe"
        | "presets.list"
        | "processors.list" => &[],
        "clients.list" => &["includeEnrollmentVersion"],
        "processors.response" => &["sampleRateHz", "bands", "frequenciesHz"],
        _ => return Ok(()),
    };
    if let Some(field) = object
        .keys()
        .find(|field| !allowed.contains(&field.as_str()))
    {
        return Err(ControlError::InvalidRequest(format!(
            "unknown parameter: {field}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_control_value_budget(
    value: &Value,
    depth: usize,
    value_count: &mut usize,
) -> Result<(), ControlError> {
    *value_count = value_count.checked_add(1).ok_or_else(|| {
        ControlError::InvalidRequest("method parameters exceed the value budget".into())
    })?;
    if *value_count > MAX_CONTROL_VALUE_COUNT {
        return Err(ControlError::InvalidRequest(
            "method parameters contain too many JSON values".into(),
        ));
    }
    if depth > MAX_CONTROL_VALUE_DEPTH {
        return Err(ControlError::InvalidRequest(
            "method parameters exceed the maximum JSON nesting depth".into(),
        ));
    }
    match value {
        Value::String(string) if string.len() > MAX_CONTROL_STRING_BYTES => {
            Err(ControlError::InvalidRequest(
                "method parameter string exceeds the maximum length".into(),
            ))
        }
        Value::Array(values) => values
            .iter()
            .try_for_each(|value| validate_control_value_budget(value, depth + 1, value_count)),
        Value::Object(values) => values.iter().try_for_each(|(key, value)| {
            if key.len() > MAX_CONTROL_STRING_BYTES {
                return Err(ControlError::InvalidRequest(
                    "method parameter key exceeds the maximum length".into(),
                ));
            }
            validate_control_value_budget(value, depth + 1, value_count)
        }),
        _ => Ok(()),
    }
}

pub(crate) fn role_name(role: ClientRole) -> &'static str {
    match role {
        ClientRole::Observer => "observer",
        ClientRole::Editor => "editor",
        ClientRole::Operator => "operator",
    }
}

pub(crate) fn role_from_name(name: &str) -> Option<ClientRole> {
    match name {
        "observer" => Some(ClientRole::Observer),
        "editor" => Some(ClientRole::Editor),
        "operator" => Some(ClientRole::Operator),
        _ => None,
    }
}

pub(crate) fn is_mutating_method(method: &str) -> bool {
    API_METHODS
        .iter()
        .find(|spec| spec.name == method)
        .is_some_and(|spec| spec.side_effect != audiorouter_domain::SideEffectClass::ReadOnly)
}

pub(crate) fn rate_limit_method(method: &str) -> bool {
    is_mutating_method(method)
        && !matches!(
            method,
            "nativeEndpoints.pump"
                | "nativeDuplex.pump"
                | "nativeRenderSources.pump"
                | "nativeMultiInputs.pump"
        )
}

impl ControlPlane {
    pub fn enroll_client(
        &mut self,
        client_id: impl Into<String>,
        role: ClientRole,
    ) -> Result<(), ControlError> {
        let client_id = client_id.into();
        Self::validate_enrollment_client_id(&client_id)?;
        if let Some(storage) = &self.storage {
            storage
                .save_client_enrollment(&client_id, role_name(role))
                .map_err(storage_error)?;
            // Retain the local identity marker used by revision notes.
            self.enrollments.insert(
                client_id.clone(),
                MemoryEnrollment {
                    role,
                    revoked: false,
                    allow_recording: false,
                    version: next_memory_enrollment_version(),
                },
            );
        } else {
            let allow_recording = self.client_recording_allowed(&client_id)?;
            self.enroll_memory_client(
                &client_id,
                role,
                allow_recording,
                EnrollmentExpectation::Unconditional,
            )?;
        }
        self.invalidate_mcp_verification(&client_id);
        Ok(())
    }

    fn validate_enrollment_client_id(client_id: &str) -> Result<(), ControlError> {
        if client_id.is_empty() {
            return Err(ControlError::InvalidRequest("client_id is required".into()));
        }
        if client_id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
            return Err(ControlError::InvalidRequest("client_id is too long".into()));
        }
        Ok(())
    }

    fn enroll_memory_client(
        &mut self,
        client_id: &str,
        role: ClientRole,
        allow_recording: bool,
        expected: EnrollmentExpectation<'_>,
    ) -> Result<(), ControlError> {
        let current = self.enrollments.get(client_id);
        let matches = match expected {
            EnrollmentExpectation::Unconditional => true,
            EnrollmentExpectation::Absent => current.is_none(),
            EnrollmentExpectation::Version(version) => {
                current.is_some_and(|entry| entry.version == version)
            }
        };
        if !matches {
            return Err(ControlError::EnrollmentVersionConflict);
        }
        if current.is_none()
            && self.enrollments.len() >= audiorouter_storage::MAX_CLIENT_ENROLLMENTS
        {
            return Err(ControlError::InvalidRequest(
                "client enrollment limit reached".into(),
            ));
        }
        self.enrollments.insert(
            client_id.to_owned(),
            MemoryEnrollment {
                role,
                revoked: false,
                allow_recording,
                version: next_memory_enrollment_version(),
            },
        );
        Ok(())
    }

    pub fn revoke_client(&mut self, client_id: &str) -> Result<bool, ControlError> {
        if client_id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
            return Err(ControlError::InvalidRequest("client_id is too long".into()));
        }
        let changed = if let Some(storage) = &self.storage {
            storage
                .revoke_client_enrollment(client_id)
                .map_err(storage_error)?
        } else {
            self.enrollments.get_mut(client_id).is_some_and(|entry| {
                let changed = !entry.revoked;
                if changed {
                    entry.version = next_memory_enrollment_version();
                }
                entry.revoked = true;
                entry.allow_recording = false;
                changed
            })
        };
        self.invalidate_mcp_verification(client_id);
        Ok(changed)
    }

    pub fn grant_for_client(&self, client_id: &str) -> Result<Option<ClientGrant>, ControlError> {
        let (enrollment, allow_recording) = match &self.storage {
            Some(storage) => {
                let Some(entry) = storage
                    .load_client_access_record(client_id)
                    .map_err(storage_error)?
                else {
                    return Ok(None);
                };
                (
                    role_from_name(&entry.role).map(|role| (role, entry.revoked)),
                    entry.allow_recording,
                )
            }
            None => (
                self.client_enrollment(client_id)?,
                self.client_recording_allowed(client_id)?,
            ),
        };
        let Some((role, false)) = enrollment else {
            return Ok(None);
        };
        let mut grant = ClientGrant::for_role(role);
        if allow_recording {
            grant.scopes.insert(PermissionScope::Record);
        }
        Ok(Some(grant))
    }

    pub(crate) fn client_enrollment(
        &self,
        client_id: &str,
    ) -> Result<Option<(ClientRole, bool)>, ControlError> {
        Ok(match &self.storage {
            Some(storage) => storage
                .load_client_enrollment(client_id)
                .map_err(storage_error)?
                .and_then(|(role, revoked)| role_from_name(&role).map(|role| (role, revoked))),
            None => self
                .enrollments
                .get(client_id)
                .map(|entry| (entry.role, entry.revoked)),
        })
    }

    /// The window's opt-in for one enrolled client to control recordings
    /// (owner decision A1, 2026-11-27). Off unless the user turned it on when
    /// authorizing that client; a new authorization or a revocation resets it.
    pub fn client_recording_allowed(&self, client_id: &str) -> Result<bool, ControlError> {
        match &self.storage {
            Some(storage) => storage
                .load_client_recording_allowed(client_id)
                .map_err(storage_error),
            None => Ok(self
                .enrollments
                .get(client_id)
                .is_some_and(|entry| entry.allow_recording)),
        }
    }

    pub(crate) fn client_records(&self, include_version: bool) -> Result<Vec<Value>, ControlError> {
        let record = |id: &str, role: &str, revoked, allow_recording, version: Option<&str>| {
            let mut row = json!({
                "clientId": id, "role": role, "revoked": revoked,
                "allowRecording": allow_recording
            });
            if include_version {
                row["enrollmentVersion"] = json!(version);
            }
            row
        };
        if let Some(storage) = &self.storage {
            return Ok(storage
                .list_client_access_records()
                .map_err(storage_error)?
                .into_iter()
                .map(|entry| {
                    record(
                        &entry.client_id,
                        &entry.role,
                        entry.revoked,
                        entry.allow_recording,
                        entry.enrollment_version.as_deref(),
                    )
                })
                .collect());
        }
        let mut clients: Vec<_> = self.enrollments.iter().collect();
        clients.sort_by_key(|(id, _)| *id);
        Ok(clients
            .into_iter()
            .map(|(id, entry)| {
                record(
                    id,
                    role_name(entry.role),
                    entry.revoked,
                    entry.allow_recording,
                    Some(&entry.version),
                )
            })
            .collect())
    }

    pub(crate) fn dispatch_clients_list(
        &self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let include_version = params
            .as_ref()
            .and_then(|params| params.get("includeEnrollmentVersion"))
            == Some(&Value::Bool(true));
        Ok(Value::Array(self.client_records(include_version)?))
    }

    pub(crate) fn dispatch_client_authorize(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params
            .ok_or_else(|| ControlError::InvalidRequest("clientId and role are required".into()))?;
        let client_id = params
            .get("clientId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("clientId is required".into()))?;
        let role_name_value = params
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| ControlError::InvalidRequest("role is required".into()))?;
        let role = role_from_name(role_name_value)
            .ok_or_else(|| ControlError::InvalidRequest("unknown client role".into()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let allow_recording = match params.get("allowRecording") {
            None => false,
            Some(Value::Bool(allowed)) => *allowed,
            Some(_) => {
                return Err(ControlError::InvalidRequest(
                    "allowRecording must be true or false".into(),
                ))
            }
        };
        let expected = match params.get("expectedEnrollmentVersion") {
            None => EnrollmentExpectation::Unconditional,
            Some(Value::Null) => EnrollmentExpectation::Absent,
            Some(Value::String(version))
                if !version.is_empty() && version.len() <= MAX_ENROLLMENT_VERSION_BYTES =>
            {
                EnrollmentExpectation::Version(version)
            }
            Some(_) => {
                return Err(ControlError::InvalidRequest(
                    "expectedEnrollmentVersion must be null or a valid version string".into(),
                ))
            }
        };
        // The flag joins the request hash only when set, so a retry recorded
        // before the flag existed still matches its original request.
        let mut hashed = json!({ "clientId": client_id, "role": role_name_value });
        if allow_recording {
            hashed["allowRecording"] = json!(true);
        }
        if let Some(version) = params.get("expectedEnrollmentVersion") {
            hashed["expectedEnrollmentVersion"] = version.clone();
        }
        let operation = (
            self.scoped_idempotency_key("clients.authorize", idempotency_key),
            Self::request_hash(&hashed),
        );
        // Same-lifetime replays keep using the normal memory cache. On a
        // miss, the durable writer checks and commits under one SQLite lock.
        if self.operation_outcomes.contains_key(&operation.0) {
            if let Some(previous) = self.lookup_idempotent_result(&operation.0, &operation.1)? {
                return Ok(previous);
            }
        }
        let result = if let Some(storage) = &self.storage {
            let (result, committed) = storage
                .authorize_client_enrollment(
                    client_id,
                    role_name_value,
                    allow_recording,
                    expected,
                    &operation.0,
                    &operation.1,
                )
                .map_err(storage_error)?;
            if !committed {
                return Ok(result);
            }
            self.enrollments.insert(
                client_id.to_owned(),
                MemoryEnrollment {
                    role,
                    revoked: false,
                    allow_recording,
                    version: next_memory_enrollment_version(),
                },
            );
            result
        } else {
            Self::validate_enrollment_client_id(client_id)?;
            self.enroll_memory_client(client_id, role, allow_recording, expected)?;
            json!({ "clientId": client_id, "role": role_name_value, "revoked": false, "allowRecording": allow_recording })
        };
        self.invalidate_mcp_verification(client_id);
        self.remember_operation_outcome(
            &operation.0,
            result.clone(),
            "clients.authorize",
            Some(&operation.1),
        );
        Ok(result)
    }

    pub(crate) fn dispatch_client_revoke(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("clientId is required".into()))?;
        let client_id = params
            .get("clientId")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("clientId is required".into()))?;
        let idempotency_key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let operation = (
            self.scoped_idempotency_key("clients.revoke", idempotency_key),
            Self::request_hash(&json!({ "clientId": client_id })),
        );
        if self.operation_outcomes.contains_key(&operation.0) {
            if let Some(previous) = self.lookup_idempotent_result(&operation.0, &operation.1)? {
                return Ok(previous);
            }
        }
        let result = if let Some(storage) = &self.storage {
            let (result, committed) = storage
                .revoke_client_enrollment_once(client_id, &operation.0, &operation.1)
                .map_err(storage_error)?;
            if !committed {
                return Ok(result);
            }
            self.invalidate_mcp_verification(client_id);
            result
        } else {
            let changed = self.revoke_client(client_id)?;
            json!({ "clientId": client_id, "revoked": true, "changed": changed })
        };
        self.remember_operation_outcome(
            &operation.0,
            result.clone(),
            "clients.revoke",
            Some(&operation.1),
        );
        Ok(result)
    }
}

#[cfg(test)]
#[path = "authorization_tests.rs"]
mod tests;

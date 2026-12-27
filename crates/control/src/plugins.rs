//! Plug-ins: worker location, bridges, chains, inventory, scanning, state and editors.

use super::*;
use audiorouter_plugin_host::{PluginCompatibility, PluginFormat, PluginRole, PluginRoleDiscovery};

/// Factory discovery emits the Windows GUID spelling. Older inventories and
/// saved nodes may use raw byte order, which the native runtime also accepts.
fn vst3_class_ids_match(stored: &str, requested: &str) -> bool {
    if stored.eq_ignore_ascii_case(requested) {
        return true;
    }
    if stored.len() != 32 || !stored.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    let mut bytes = stored.as_bytes().chunks_exact(2).collect::<Vec<_>>();
    bytes[..4].reverse();
    bytes[4..6].reverse();
    bytes[6..8].reverse();
    bytes.concat().eq_ignore_ascii_case(requested.as_bytes())
}

/// The two isolated worker executables: VST2 effects run in the Rust
/// `audiorouter-plugin-worker`, VST3 effects in the native
/// `audiorouter-vst3-worker` built from `tools/m06-vst3-worker`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PluginWorkerKind {
    Vst2,
    Vst3,
    /// The 32-bit builds of the two workers, for x86 plugins.
    Vst2X86,
    Vst3X86,
}

impl PluginWorkerKind {
    pub(crate) fn for_format(format: audiorouter_plugin_host::PluginFormat) -> Self {
        match format {
            audiorouter_plugin_host::PluginFormat::Vst3 => Self::Vst3,
            _ => Self::Vst2,
        }
    }

    /// The worker for a scanned plugin: its format and its bitness (a 32-bit
    /// plugin cannot load into a 64-bit process).
    pub(crate) fn for_identity(
        format: audiorouter_plugin_host::PluginFormat,
        architecture: audiorouter_plugin_host::PeArchitecture,
    ) -> Self {
        let x86 = architecture == audiorouter_plugin_host::PeArchitecture::X86;
        match (Self::for_format(format), x86) {
            (Self::Vst3, true) => Self::Vst3X86,
            (_, true) => Self::Vst2X86,
            (kind, false) => kind,
        }
    }

    pub(crate) fn file_name(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Self::Vst2, true) => "audiorouter-plugin-worker.exe",
            (Self::Vst2, false) => "audiorouter-plugin-worker",
            (Self::Vst3, true) => "audiorouter-vst3-worker.exe",
            (Self::Vst3, false) => "audiorouter-vst3-worker",
            (Self::Vst2X86, true) => "audiorouter-plugin-worker-x86.exe",
            (Self::Vst2X86, false) => "audiorouter-plugin-worker-x86",
            (Self::Vst3X86, true) => "audiorouter-vst3-worker-x86.exe",
            (Self::Vst3X86, false) => "audiorouter-vst3-worker-x86",
        }
    }

    pub(crate) fn override_variable(self) -> &'static str {
        match self {
            Self::Vst2 => "AUDIOROUTER_PLUGIN_WORKER_PATH",
            Self::Vst3 => "AUDIOROUTER_VST3_WORKER_PATH",
            Self::Vst2X86 => "AUDIOROUTER_PLUGIN_WORKER_X86_PATH",
            Self::Vst3X86 => "AUDIOROUTER_VST3_WORKER_X86_PATH",
        }
    }
}

pub(crate) fn packaged_plugin_worker_path(
    shell_executable: &std::path::Path,
    kind: PluginWorkerKind,
) -> Option<std::path::PathBuf> {
    let directory = shell_executable.parent()?;
    packaged_plugin_worker_candidates(directory, kind)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

pub(crate) fn packaged_plugin_worker_candidates(
    directory: &std::path::Path,
    kind: PluginWorkerKind,
) -> [std::path::PathBuf; 2] {
    let worker = kind.file_name();
    [
        directory.join(worker),
        directory.join("resources").join(worker),
    ]
}

pub(crate) fn plugin_worker_unavailable_message(
    shell_executable: Option<&std::path::Path>,
    kind: PluginWorkerKind,
) -> String {
    let worker_name = kind.file_name();
    let locations = shell_executable
        .and_then(std::path::Path::parent)
        .map(|directory| {
            packaged_plugin_worker_candidates(directory, kind)
                .into_iter()
                .map(|path| format!("`{}`", path.display()))
                .collect::<Vec<_>>()
                .join(" or ")
        })
        .unwrap_or_else(|| "the shell's install directory or its `resources` folder".into());
    format!(
        "Plugin worker executable `{worker_name}` was not found. Checked {locations}. Install or rebuild the complete AudioRouter package so the worker is beside the shell or in `resources`, or set `{}` to the worker's full path.",
        kind.override_variable()
    )
}

pub(crate) fn plugin_worker_path(kind: PluginWorkerKind) -> Option<std::path::PathBuf> {
    std::env::var_os(kind.override_variable())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|executable| packaged_plugin_worker_path(&executable, kind))
        })
}

/// The worker for one plugin format, or the error that names where it was
/// looked for.
pub(crate) fn require_plugin_worker(
    kind: PluginWorkerKind,
) -> Result<std::path::PathBuf, ControlError> {
    plugin_worker_path(kind).ok_or_else(|| {
        ControlError::InvalidRequest(plugin_worker_unavailable_message(
            std::env::current_exe().ok().as_deref(),
            kind,
        ))
    })
}

type ScanRoleResult = Result<PluginRoleDiscovery, (&'static str, String)>;

fn discover_scan_role(
    identity: &audiorouter_plugin_host::PluginIdentity,
    root: &std::path::Path,
    enumerate_shell: bool,
    budget: &audiorouter_plugin_host::ScanControl,
    library_deadline: Instant,
) -> ScanRoleResult {
    #[cfg(not(windows))]
    {
        let _ = (identity, root, enumerate_shell, budget, library_deadline);
        Err((
            "roleDiscoveryFailed",
            "Plugin role discovery requires Windows.".into(),
        ))
    }
    #[cfg(windows)]
    {
        use audiorouter_plugin_host::{discover_plugin_role, WorkerProcessError};
        let kind = PluginWorkerKind::for_identity(identity.format, identity.architecture);
        let executable = plugin_worker_path(kind).ok_or_else(|| {
            (
                "roleDiscoveryFailed",
                plugin_worker_unavailable_message(std::env::current_exe().ok().as_deref(), kind),
            )
        })?;
        discover_plugin_role(&executable, identity, root, enumerate_shell, budget).map_err(|error| {
            match error {
                WorkerProcessError::Timeout if Instant::now() >= library_deadline => (
                    "deadlineExceeded",
                    "The folder scan ran out of time before checking this plugin's role. Scan its folder separately.".into(),
                ),
                WorkerProcessError::Exited | WorkerProcessError::Timeout => (
                    "roleDiscoveryQuarantined",
                    "The plugin worker crashed or timed out while checking its role. Check the plugin installation or licence, then choose Retry scan.".into(),
                ),
                WorkerProcessError::Message(audiorouter_plugin_host::WorkerMessageError::Io(reason)) => (
                    "roleDiscoveryFailed",
                    format!("Could not determine the plugin's role: {}", reason.chars().filter(|c| !c.is_control()).take(512).collect::<String>()),
                ),
                _ => ("roleDiscoveryFailed", format!("Could not determine the plugin's role: {error}")),
            }
        })
    }
}

/// Issuer of native-editor parent capabilities. The key never leaves this
/// process; it is derived once per backend run from process-local entropy.
pub(crate) fn editor_authorization_issuer(
) -> &'static audiorouter_plugin_host::EditorParentAuthorizationIssuer {
    static ISSUER: std::sync::OnceLock<audiorouter_plugin_host::EditorParentAuthorizationIssuer> =
        std::sync::OnceLock::new();
    ISSUER.get_or_init(|| {
        use sha2::Digest;
        let mut digest = sha2::Sha256::new();
        digest.update(std::process::id().to_le_bytes());
        digest.update(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_nanos())
                .to_le_bytes(),
        );
        digest.update((&ISSUER as *const _ as usize).to_le_bytes());
        audiorouter_plugin_host::EditorParentAuthorizationIssuer::from_key(digest.finalize().into())
    })
}

/// The input channel count a plugin node runs at.
fn plugin_input_channels(node: &audiorouter_domain::Node) -> usize {
    node.ports
        .iter()
        .find(|port| port.direction == audiorouter_domain::PortDirection::Input)
        .map(|port| usize::from(port.channels))
        .unwrap_or(1)
}

/// Slider values the route asks the plugin to apply.
fn plugin_parameter_events(
    node: &audiorouter_domain::Node,
    captured_sliders: Option<&serde_json::Map<String, Value>>,
) -> Vec<audiorouter_plugin_host::ParameterEvent> {
    let mut parameters = plugin_sliders_to_apply(&node.parameters, captured_sliders)
        .into_iter()
        .filter_map(|(name, value)| {
            Some(audiorouter_plugin_host::ParameterEvent {
                parameter_id: name.strip_prefix("pluginParameter:")?.parse().ok()?,
                normalized_value: value.as_f64()? as f32,
                sample_offset: 0,
            })
        })
        .collect::<Vec<_>>();
    parameters.sort_by_key(|event| event.parameter_id);
    parameters
}

/// Slider events for a reused bridge. While a member stays active, send only
/// values that changed since the saved node, so edits made in the plugin's own
/// editor survive. A member becoming active gets the full authored set: its
/// template may still hold changes saved while it was bypassed, and replacing
/// it with a delta would drop them. A slider removed from the node keeps its
/// last applied value.
fn reused_parameter_events(
    before: &audiorouter_domain::Node,
    after: &audiorouter_domain::Node,
) -> Vec<audiorouter_plugin_host::ParameterEvent> {
    let was_active = before.enabled && !before.bypass;
    let is_active = after.enabled && !after.bypass;
    if is_active && !was_active {
        plugin_parameter_events(after, None)
    } else {
        plugin_parameter_events(after, Some(&before.parameters))
    }
}

/// Plugin identity and saved state, excluding parameters that can be pushed
/// into a live bridge and excluding the enabled/bypass flags.
fn plugin_identity_matches(
    before: &audiorouter_domain::Node,
    after: &audiorouter_domain::Node,
) -> bool {
    before.kind == after.kind
        && before.type_version == after.type_version
        && before.ports == after.ports
        && ["path", "fingerprint", "classId", "format", "stateId"]
            .iter()
            .all(|name| before.parameters.get(*name) == after.parameters.get(*name))
}

/// Whether a live plugin bridge can carry this save. A failed or quarantined
/// worker stays silent until it is restarted; reusing it would keep the route
/// silent after a parameter change, so the reuse path starts a fresh worker
/// instead. `Stopped` is a healthy bridge whose runtime has not processed a
/// quantum yet, not a failure.
fn plugin_bridge_state_is_reusable(state: audiorouter_plugin_host::WorkerState) -> bool {
    !matches!(
        state,
        audiorouter_plugin_host::WorkerState::Failed
            | audiorouter_plugin_host::WorkerState::Quarantined
    )
}

/// VST2 nodes that may share an exclusive plugin worker, by node and channel
/// count.
fn vst2_eligible(session: &Session) -> HashMap<EntityId, usize> {
    session
        .nodes
        .iter()
        .filter(|node| {
            node.enabled
                && node.kind == NodeKind::Plugin
                && node.parameters.get("format").and_then(Value::as_str) == Some("vst2")
        })
        .map(|node| (node.id.clone(), plugin_input_channels(node)))
        .collect()
}

/// A stable identity for one VST2 chain group. The order is the processing
/// order the shared worker runs, so reversing a chain is a different group.
fn plugin_group_key(group: &[EntityId]) -> Vec<String> {
    group
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect::<Vec<_>>()
}

/// Whether a slider template is acceptable to the worker bridge. Mirrors the
/// bridge's own bounds so a deferred update cannot fail after publication.
fn plugin_parameters_valid(events: &[audiorouter_plugin_host::ParameterEvent]) -> bool {
    events.len() <= audiorouter_plugin_host::MAX_PARAMETER_EVENTS
        && events.iter().all(|event| {
            event.normalized_value.is_finite() && (0.0..=1.0).contains(&event.normalized_value)
        })
}

/// The live-bridge operations plugin reuse needs. `PluginRuntimeBridge` is the
/// production implementation; a test double lets reuse be exercised without a
/// worker process, so a parameter save can be proven to reuse a loaded plugin.
pub(crate) trait ReusablePluginBridge: RealtimePluginProcessor {
    /// Published worker health. A failed or quarantined bridge is not reused.
    fn bridge_health(&self) -> audiorouter_plugin_host::WorkerState;
    /// Push a slider template into the loaded plugin.
    fn apply_parameters(
        &self,
        parameters: Vec<audiorouter_plugin_host::ParameterEvent>,
    ) -> Result<(), String>;
    fn apply_silence_if_unchanged(&self, silence: bool);
    fn apply_processing_active(&self, active: bool);
    /// The pipeline depth the bridge was started with, in quanta; `None` for
    /// a bridge that has none to compare.
    fn bridge_pipeline_depth(&self) -> Option<u32> {
        None
    }
    /// The graph stage for this bridge.
    fn into_processor(self: Arc<Self>) -> Arc<dyn RealtimePluginProcessor>;
    /// The handle registered for a bridge this preparation started. A reused
    /// or test bridge is already registered (or never will be), so `None`.
    fn into_registered_bridge(
        self: Arc<Self>,
    ) -> Option<Arc<audiorouter_plugin_host::PluginRuntimeBridge>>;
}

impl ReusablePluginBridge for audiorouter_plugin_host::PluginRuntimeBridge {
    fn bridge_health(&self) -> audiorouter_plugin_host::WorkerState {
        self.health_state()
    }

    fn apply_parameters(
        &self,
        parameters: Vec<audiorouter_plugin_host::ParameterEvent>,
    ) -> Result<(), String> {
        self.set_parameters(parameters)
            .map_err(|error| format!("{error:?}"))
    }

    fn apply_silence_if_unchanged(&self, silence: bool) {
        self.set_silence_if_unchanged(silence);
    }

    fn apply_processing_active(&self, active: bool) {
        self.set_processing_active(active);
    }

    fn bridge_pipeline_depth(&self) -> Option<u32> {
        Some(self.pipeline_depth_quanta())
    }

    fn into_processor(self: Arc<Self>) -> Arc<dyn RealtimePluginProcessor> {
        self
    }

    fn into_registered_bridge(
        self: Arc<Self>,
    ) -> Option<Arc<audiorouter_plugin_host::PluginRuntimeBridge>> {
        Some(self)
    }
}

/// One live plugin bridge whose control state is applied only after the new
/// graph has replaced the playing one.
struct DeferredPluginUpdate<B: ReusablePluginBridge> {
    bridge: Arc<B>,
    /// Only sliders that differ from the previously saved node, so values
    /// changed in the plugin's own editor are not overwritten.
    parameters: Vec<audiorouter_plugin_host::ParameterEvent>,
    silence_unchanged: bool,
    processing_active: bool,
}

/// The plugin stages of one prepared graph, plus the live control changes
/// that must wait for its atomic publication.
pub(crate) struct PluginStageSet<
    B: ReusablePluginBridge = audiorouter_plugin_host::PluginRuntimeBridge,
> {
    pub(crate) stages: HashMap<EntityId, Arc<dyn RealtimePluginProcessor>>,
    started: Vec<(EntityId, Arc<B>)>,
    updates: Vec<DeferredPluginUpdate<B>>,
    auxiliary: Vec<(EntityId, PreparedPluginBridge)>,
}

impl<B: ReusablePluginBridge> PluginStageSet<B> {
    pub(crate) fn empty() -> Self {
        Self {
            stages: HashMap::new(),
            started: Vec::new(),
            updates: Vec::new(),
            auxiliary: Vec::new(),
        }
    }

    /// Add a bridge that keeps playing the new graph, with its control changes
    /// applied only at publication.
    pub(crate) fn defer_reuse(
        &mut self,
        node_id: EntityId,
        bridge: Arc<B>,
        parameters: Vec<audiorouter_plugin_host::ParameterEvent>,
        silence_unchanged: bool,
        processing_active: bool,
    ) {
        self.stages
            .insert(node_id, Arc::clone(&bridge).into_processor());
        self.updates.push(DeferredPluginUpdate {
            bridge,
            parameters,
            silence_unchanged,
            processing_active,
        });
    }

    /// A bridge started for this prepared graph (not a reused one).
    pub(crate) fn started_bridge(&self, node_id: &EntityId) -> Option<&Arc<B>> {
        self.started
            .iter()
            .find(|(id, _)| id == node_id)
            .map(|(_, bridge)| bridge)
    }

    /// Mark a started bridge inactive without removing it from the graph: a
    /// bypassed plugin still runs and passes audio dry.
    pub(crate) fn deactivate_started_bridge(&self, node_id: &EntityId) -> bool {
        match self.started_bridge(node_id) {
            Some(bridge) => {
                bridge.apply_processing_active(false);
                true
            }
            None => false,
        }
    }

    /// How many plugin workers this preparation started. Reused bridges are
    /// not counted; reported with `graph.commit` so a live save can prove it
    /// did not reload unrelated plugins.
    pub(crate) fn started_count(&self) -> usize {
        self.started.len() + self.auxiliary.len()
    }

    /// Publish the new worker handles and apply the deferred control changes.
    /// Call only after the compiled graph has replaced the playing one; on a
    /// failed preparation nothing here has touched the old graph.
    pub(crate) fn publish(
        &self,
        plane: &ControlPlane,
        session_id: &EntityId,
    ) -> Result<(), ControlError> {
        #[cfg(windows)]
        if let Ok(mut bridges) = plane.sidechain_bridges.lock() {
            bridges.retain(|_, bridge| bridge.strong_count() > 0);
            for (id, bridge) in &self.auxiliary {
                if let Some(bridge) = bridge.sidechain() {
                    bridges.insert((session_id.clone(), id.clone()), Arc::downgrade(bridge));
                }
            }
        }
        if let Ok(mut bridges) = plane.plugin_bridges.lock() {
            bridges.retain(|(owner, _), bridge| owner != session_id || bridge.strong_count() > 0);
            for (id, bridge) in &self.started {
                if let Some(bridge) = Arc::clone(bridge).into_registered_bridge() {
                    bridges.insert((session_id.clone(), id.clone()), Arc::downgrade(&bridge));
                }
            }
        }
        for update in &self.updates {
            if !update.parameters.is_empty() {
                update
                    .bridge
                    .apply_parameters(update.parameters.clone())
                    .map_err(|error| {
                        ControlError::InvalidRequest(format!(
                            "plugin parameter template rejected: {error}"
                        ))
                    })?;
            }
            update
                .bridge
                .apply_silence_if_unchanged(update.silence_unchanged);
            update
                .bridge
                .apply_processing_active(update.processing_active);
        }
        Ok(())
    }
}

pub(crate) struct PluginStageRequest {
    node_id: EntityId,
    /// The binary path exactly as scanned under `configured_root`.
    scanned_path: std::path::PathBuf,
    configured_root: std::path::PathBuf,
    fingerprint: String,
    channels: usize,
    state: Option<audiorouter_plugin_host::PluginStateAsset>,
    parameters: Vec<audiorouter_plugin_host::ParameterEvent>,
}

pub(crate) enum PreparedPluginBridge {
    Standard(Arc<audiorouter_plugin_host::PluginRuntimeBridge>),
    #[cfg(windows)]
    Sidechain(Arc<audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge>),
}

impl PreparedPluginBridge {
    #[cfg(test)]
    fn standard(&self) -> Option<&Arc<audiorouter_plugin_host::PluginRuntimeBridge>> {
        match self {
            Self::Standard(bridge) => Some(bridge),
            #[cfg(windows)]
            Self::Sidechain(_) => None,
        }
    }
    #[cfg(windows)]
    fn sidechain(
        &self,
    ) -> Option<&Arc<audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge>> {
        match self {
            Self::Standard(_) => None,
            Self::Sidechain(bridge) => Some(bridge),
        }
    }
}

/// Control surface shared by the ordinary and multi-bus plugin bridges.
pub(crate) enum LivePluginBridge {
    Standard(Arc<audiorouter_plugin_host::PluginRuntimeBridge>),
    #[cfg(windows)]
    Sidechain(Arc<audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge>),
}

impl LivePluginBridge {
    pub(crate) fn save_state(&self) -> Result<audiorouter_plugin_host::PluginStateAsset, String> {
        match self {
            Self::Standard(bridge) => bridge.save_state(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.save_state(),
        }
    }

    pub(crate) fn open_editor(
        &self,
        authorization: audiorouter_plugin_host::EditorParentAuthorization,
    ) -> Result<(), String> {
        match self {
            Self::Standard(bridge) => bridge.open_editor(authorization),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.open_editor(authorization),
        }
    }

    pub(crate) fn close_editor(&self) -> Result<(), String> {
        match self {
            Self::Standard(bridge) => bridge.close_editor(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.close_editor(),
        }
    }

    pub(crate) fn programs(&self) -> Result<audiorouter_plugin_host::PluginProgramList, String> {
        match self {
            Self::Standard(bridge) => bridge.programs(),
            #[cfg(windows)]
            Self::Sidechain(_) => Err("programs are only available for VST2 plugins".into()),
        }
    }

    pub(crate) fn select_program(&self, index: u32) -> Result<(), String> {
        match self {
            Self::Standard(bridge) => bridge.select_program(index),
            #[cfg(windows)]
            Self::Sidechain(_) => Err("programs are only available for VST2 plugins".into()),
        }
    }

    pub(crate) fn apply_preset(&self, bytes: &[u8]) -> Result<(), String> {
        match self {
            Self::Standard(bridge) => bridge.apply_preset(bytes),
            #[cfg(windows)]
            Self::Sidechain(_) => Err("preset import is only available for VST2 plugins".into()),
        }
    }

    pub(crate) fn resume_after_unchanged(&self) -> bool {
        match self {
            Self::Standard(bridge) => bridge.resume_after_unchanged(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.resume_after_unchanged(),
        }
    }

    pub(crate) fn passes_audio_unchanged(&self) -> bool {
        match self {
            Self::Standard(bridge) => bridge.passes_audio_unchanged(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.passes_audio_unchanged(),
        }
    }

    pub(crate) fn silenced_for_unchanged_audio(&self) -> bool {
        match self {
            Self::Standard(bridge) => bridge.silenced_for_unchanged_audio(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.silenced_for_unchanged_audio(),
        }
    }

    pub(crate) fn set_silence_if_unchanged(&self, silence: bool) {
        match self {
            Self::Standard(bridge) => bridge.set_silence_if_unchanged(silence),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.set_silence_if_unchanged(silence),
        }
    }

    pub(crate) fn continuity_counts(&self) -> (u32, u32) {
        match self {
            Self::Standard(bridge) => bridge.continuity_counts(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.continuity_counts(),
        }
    }

    pub(crate) fn failure_reason(&self) -> Option<String> {
        match self {
            Self::Standard(bridge) => bridge.failure_reason(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.failure_reason(),
        }
    }

    /// How the bridge's pipeline is doing: its depth, the results that were
    /// due and the ones that were late, and its worker's round trip.
    pub(crate) fn pipeline_health(&self) -> audiorouter_plugin_host::PipelineHealth {
        match self {
            Self::Standard(bridge) => bridge.pipeline_health(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.pipeline_health(),
        }
    }

    pub(crate) fn worker_state(&self) -> audiorouter_plugin_host::WorkerState {
        match self {
            Self::Standard(bridge) => bridge.health_state(),
            #[cfg(windows)]
            Self::Sidechain(bridge) => bridge.health_state(),
        }
    }

    /// One figure per bridge object, so a bridge shared by several nodes (a
    /// VST2 chain) is counted once.
    pub(crate) fn identity(&self) -> usize {
        match self {
            Self::Standard(bridge) => Arc::as_ptr(bridge) as *const () as usize,
            #[cfg(windows)]
            Self::Sidechain(bridge) => Arc::as_ptr(bridge) as *const () as usize,
        }
    }
}

/// Re-hash each plugin binary, start its worker process (one per exclusive
/// VST2 chain), restore saved state and start the runtime bridges. Needs no
/// control-plane state, so it can run while audio keeps being serviced. On
/// error the bridges started so far are dropped, which stops their workers.
#[cfg(windows)]
fn start_sidechain_bridge(
    node: &audiorouter_domain::Node,
    request: &PluginStageRequest,
    identity: &audiorouter_plugin_host::PluginIdentity,
    sample_rate_hz: u32,
    depth: u32,
) -> Result<Arc<audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge>, ControlError> {
    let not_ready = |message: String| ControlError::NodeNotReady {
        node_id: node.id.as_str().into(),
        message: format!("\"{}\" cannot prepare its sidechain: {message}", node.name),
    };
    use audiorouter_plugin_host::{PluginFormat, SupervisedWorkerProcess};
    use std::path::PathBuf;
    type WorkerResult =
        Result<SupervisedWorkerProcess, audiorouter_plugin_host::WorkerProcessError>;
    if node.kind != NodeKind::Plugin {
        return Err(not_ready("multi-bus processing requires an effect".into()));
    }
    let selected_class = node
        .parameters
        .get("classId")
        .and_then(Value::as_str)
        .filter(|id| *id != "default");
    let (discover, spawn) = match (identity.format, selected_class) {
        (PluginFormat::Vst3, Some(_)) => (
            SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate
                as fn(PathBuf, &_, &_, _, _, _) -> WorkerResult,
            SupervisedWorkerProcess::spawn_verified_bound_vst3
                as fn(PathBuf, &_, &_, &_, _, _) -> WorkerResult,
        ),
        (PluginFormat::Vst2, None) => (
            SupervisedWorkerProcess::spawn_verified_with_sample_rate
                as fn(PathBuf, &_, &_, _, _, _) -> WorkerResult,
            SupervisedWorkerProcess::spawn_verified_bound_vst2
                as fn(PathBuf, &_, &_, &_, _, _) -> WorkerResult,
        ),
        _ => {
            return Err(not_ready(
                "select an exact VST3 class or a non-shell VST2 effect".into(),
            ))
        }
    };
    let key = node
        .plugin_sidechain_port()
        .ok_or_else(|| not_ready("the sidechain input port is missing".into()))?;
    let executable = require_plugin_worker(PluginWorkerKind::for_identity(
        identity.format,
        identity.architecture,
    ))?;
    let roots = std::slice::from_ref(&request.configured_root);
    let mut discovery = discover(
        executable.clone(),
        identity,
        roots,
        request.channels as u16,
        sample_rate_hz,
        Instant::now(),
    )
    .map_err(|error| not_ready(error.to_string()))?;
    if let Some(state) = &request.state {
        discovery
            .restore_state(state.clone(), Instant::now())
            .map_err(|error| not_ready(format!("saved state restore failed: {error}")))?;
    }
    let binding = discovery
        .verify_sidechain_binding(
            roots,
            &request.fingerprint,
            selected_class,
            (request.channels as u16, u16::from(key.channels)),
            Instant::now(),
        )
        .map_err(|error| not_ready(error.to_string()))?;
    discovery
        .shutdown()
        .map_err(|error| not_ready(error.to_string()))?;
    let mut worker = spawn(
        executable,
        identity,
        roots,
        &binding,
        sample_rate_hz,
        Instant::now(),
    )
    .map_err(|error| not_ready(error.to_string()))?;
    if let Some(state) = &request.state {
        worker
            .restore_state(state.clone(), Instant::now())
            .map_err(|error| not_ready(format!("saved state restore failed: {error}")))?;
        let buses = worker
            .describe_buses(Instant::now())
            .map_err(|error| not_ready(error.to_string()))?;
        if buses.processing_layout().ok().as_ref() != Some(binding.layout())
            || buses.inputs.get(1).map(|bus| bus.native_index) != Some(binding.native_index())
        {
            return Err(not_ready("saved state changed the discovered bus layout; reconnect the auxiliary input deliberately".into()));
        }
    }
    // This scheduler is private to this bridge and never reused on graph
    // replacement. Its local epoch cannot publish into another bridge.
    // The same depth as the route's ordinary plugins (see `plugin_depth`): the
    // key and the main input stay lined up when the device hands over a 10 ms
    // packet, and the stage is not silent for most of each packet.
    audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge::spawn_with_pipeline(
        worker,
        RuntimeGeneration::new(1),
        audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
        crate::plugin_depth::slots_for_depth(depth),
        depth as usize,
        request.parameters.clone(),
    )
    .map_err(|error| not_ready(format!("bridge startup failed: {error:?}")))
}

fn requested_plugin_groups(
    session: &Session,
    eligible: &HashMap<EntityId, usize>,
    requested: &std::collections::HashSet<EntityId>,
) -> Result<Vec<Vec<EntityId>>, ControlError> {
    let mut groups_to_start = Vec::new();
    for group in plugin_chain_groups(session, eligible) {
        let requested_members = group.iter().filter(|id| requested.contains(*id)).count();
        if requested_members == 0 {
            continue;
        }
        if requested_members != group.len() {
            return Err(ControlError::Internal(
                "prepared plugin group is missing a member",
            ));
        }
        groups_to_start.push(group);
    }
    Ok(groups_to_start)
}

/// What starts a route's plugin workers: the session, one request per plugin,
/// the sample rate and the route's source packet in frames.
type PluginBridgeStarter = fn(
    &Session,
    Vec<PluginStageRequest>,
    u32,
    u32,
) -> Result<Vec<(EntityId, PreparedPluginBridge)>, ControlError>;

pub(crate) fn start_plugin_bridges(
    session: &Session,
    requests: Vec<PluginStageRequest>,
    sample_rate_hz: u32,
    route_depth: u32,
) -> Result<Vec<(EntityId, PreparedPluginBridge)>, ControlError> {
    // Every bridge of the route is lined up by the same figure: the quanta
    // its source packets make per pass (see `plugin_depth`).
    let (pipeline_slots, pipeline_depth) = crate::plugin_depth::pipeline_for_depth(route_depth);
    let mut prepared = HashMap::new();
    #[cfg(windows)]
    let mut sidechains = Vec::new();
    #[cfg(not(windows))]
    let sidechains = Vec::new();
    for request in requests {
        let mut verified = audiorouter_plugin_host::inspect_binary(
            &request.scanned_path,
            std::slice::from_ref(&request.configured_root),
        )
        .map_err(|error| {
            ControlError::InvalidRequest(format!("plugin revalidation failed: {error:?}"))
        })?;
        if verified.sha256 != request.fingerprint {
            return Err(ControlError::InvalidRequest(
                "plugin fingerprint changed since scan".into(),
            ));
        }
        if matches!(
            verified.format,
            audiorouter_plugin_host::PluginFormat::Vst3
                | audiorouter_plugin_host::PluginFormat::Vst2
        ) {
            if let Some(class_id) = session
                .nodes
                .iter()
                .find(|node| node.id == request.node_id)
                .and_then(|node| node.parameters.get("classId"))
                .and_then(Value::as_str)
                .filter(|id| *id != "default")
            {
                // Optional module metadata can omit audio classes. It is not
                // execution authority: the verified binary's isolated factory
                // must accept this exact class or refuse, never substitute it.
                verified.metadata.class_ids = vec![class_id.to_owned()];
            }
        }
        if let Some(node) = session
            .nodes
            .iter()
            .find(|node| node.id == request.node_id && node.plugin_sidechain_port().is_some())
        {
            #[cfg(windows)]
            {
                let bridge =
                    start_sidechain_bridge(node, &request, &verified, sample_rate_hz, route_depth)?;
                // The same protected-microphone policy as an ordinary plugin:
                // an unlicensed effect must not pass the dry voice through.
                bridge.set_silence_if_unchanged(plugin_silences_unchanged_audio(
                    session,
                    &request.node_id,
                ));
                sidechains.push((
                    request.node_id.clone(),
                    PreparedPluginBridge::Sidechain(bridge),
                ));
                continue;
            }
            #[cfg(not(windows))]
            {
                let _ = node;
                return Err(ControlError::InvalidRequest(
                    "sidechain workers require Windows".into(),
                ));
            }
        }
        prepared.insert(
            request.node_id,
            (
                verified,
                request.configured_root,
                request.channels,
                request.state,
                request.parameters,
            ),
        );
    }
    let eligible = prepared
        .iter()
        .filter(|(id, (identity, _, _, _, _))| {
            identity.format == audiorouter_plugin_host::PluginFormat::Vst2
                && identity.metadata.class_ids.is_empty()
                // A chain is one process, so it cannot mix bitness; each 32-bit
                // plugin runs in its own 32-bit worker.
                && identity.architecture == audiorouter_plugin_host::PeArchitecture::X64
                // An instrument is a source with its own MIDI-fed worker; it
                // never shares a chain process with effects.
                && session
                    .nodes
                    .iter()
                    .any(|node| &node.id == *id && !node.bypass && node.kind == NodeKind::Plugin)
        })
        .map(|(id, (_, _, channels, _, _))| (id.clone(), *channels))
        .collect();
    let mut started = sidechains;
    for group in requested_plugin_groups(session, &eligible, &prepared.keys().cloned().collect())? {
        // The grouping helper includes standalone effects. Only this request
        // set belongs to the legacy path; auxiliary effects were prepared
        // above and nodes without requests must not acquire a worker here.
        if group.iter().any(|id| !prepared.contains_key(id)) {
            continue;
        }
        let members = group
            .iter()
            .map(|id| {
                prepared
                    .get(id)
                    .ok_or(ControlError::Internal("prepared plugin group missing"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (verified, configured_root, channels, _, _) = members
            .first()
            .ok_or(ControlError::Internal("prepared plugin group empty"))?;
        let node = session
            .nodes
            .iter()
            .find(|node| Some(&node.id) == group.first())
            .ok_or(ControlError::Internal("prepared plugin node missing"))?;
        let not_ready = |message: String| ControlError::NodeNotReady {
            node_id: node.id.as_str().to_owned(),
            message: format!("\"{}\" cannot play: {message}", node.name),
        };
        let worker_executable = require_plugin_worker(PluginWorkerKind::for_identity(
            verified.format,
            verified.architecture,
        ))
        .map_err(|error| match error {
            ControlError::InvalidRequest(message) => not_ready(message),
            other => other,
        })?;
        let worker_executable = worker_executable.as_path();
        let mut worker = if members.len() > 1 {
            let plugins = members.iter().map(|(identity, root, _, _, _)| audiorouter_plugin_host::WorkerChainPlugin {
                path: identity.path.clone(), sha256: identity.sha256.clone(), configured_roots: vec![root.clone()],
            }).collect::<Vec<_>>();
            audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_chain(
                worker_executable, &plugins, *channels as u16, sample_rate_hz, Instant::now())
        } else if verified.format == audiorouter_plugin_host::PluginFormat::Vst3 {
            #[cfg(windows)]
            {
                audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
                    worker_executable,
                    verified,
                    std::slice::from_ref(configured_root),
                    *channels as u16,
                    sample_rate_hz,
                    Instant::now(),
                )
            }
            #[cfg(not(windows))]
            {
                return Err(ControlError::InvalidRequest(
                    "VST3 worker activation requires Windows".into(),
                ));
            }
        } else {
            audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_with_sample_rate(
                worker_executable,
                verified,
                std::slice::from_ref(configured_root),
                *channels as u16,
                sample_rate_hz,
                Instant::now(),
            )
        }
        .map_err(|error| {
            let message = format!("Plugin worker launch failed: {error}");
            not_ready(message)
        })?;
        for (index, (_, _, _, state, _)) in members.iter().enumerate() {
            if let Some(asset) = state {
                if members.len() > 1 {
                    worker
                        .select_instance(index, Instant::now())
                        .map_err(|error| {
                            ControlError::InvalidRequest(format!(
                                "plugin state instance selection failed: {error:?}"
                            ))
                        })?;
                }
                worker
                    .restore_state(asset.clone(), Instant::now())
                    .map_err(|error| {
                        not_ready(format!(
                            "Plugin state restore failed: {error}. Start from defaults is available in Properties; your previous state files are kept"
                        ))
                    })?;
            }
        }
        let bridges = if members.len() > 1 {
            audiorouter_plugin_host::PluginRuntimeBridge::start_chain_with_pipeline(
                worker,
                *channels,
                audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
                pipeline_slots,
                members.len(),
                pipeline_depth,
            )
        } else {
            audiorouter_plugin_host::PluginRuntimeBridge::start_with_pipeline(
                worker,
                *channels,
                audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
                pipeline_slots,
                pipeline_depth,
            )
            .map(|bridge| vec![bridge])
        }
        .map_err(|error| {
            ControlError::InvalidRequest(format!("plugin runtime bridge failed: {error:?}"))
        })?;
        for ((id, member), bridge) in group.iter().zip(members).zip(bridges) {
            bridge.set_parameters(member.4.clone()).map_err(|error| {
                ControlError::InvalidRequest(format!(
                    "plugin parameter template rejected: {error:?}"
                ))
            })?;
            bridge.set_silence_if_unchanged(plugin_silences_unchanged_audio(session, id));
            started.push((id.clone(), PreparedPluginBridge::Standard(bridge)));
        }
    }
    // Instruments: one worker each, started with `--instrument`, fed by the
    // bridge's MIDI queue (played from the keyboard, a MIDI device or the API).
    for node in session
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Instrument)
    {
        let Some((verified, configured_root, channels, state, parameters)) = prepared.get(&node.id)
        else {
            continue;
        };
        let not_ready = |message: String| ControlError::NodeNotReady {
            node_id: node.id.as_str().to_owned(),
            message: format!("\"{}\" cannot play: {message}", node.name),
        };
        let worker_executable = require_plugin_worker(PluginWorkerKind::for_identity(
            verified.format,
            verified.architecture,
        ))
        .map_err(|error| match error {
            ControlError::InvalidRequest(message) => not_ready(message),
            other => other,
        })?;
        let mut worker =
            audiorouter_plugin_host::SupervisedWorkerProcess::spawn_instrument_verified(
                worker_executable.as_path(),
                verified,
                std::slice::from_ref(configured_root),
                *channels as u16,
                sample_rate_hz,
                Instant::now(),
            )
            .map_err(|error| not_ready(format!("Instrument worker launch failed: {error}")))?;
        if let Some(asset) = state {
            worker
                .restore_state(asset.clone(), Instant::now())
                .map_err(|error| {
                    not_ready(format!(
                        "Instrument state restore failed: {error}. Start from defaults is available in Properties; your previous state files are kept"
                    ))
                })?;
        }
        let bridge = audiorouter_plugin_host::PluginRuntimeBridge::start_instrument_with_pipeline(
            worker,
            *channels,
            audiorouter_engine::PROCESSING_QUANTUM_FRAMES,
            pipeline_slots,
            pipeline_depth,
        )
        .map_err(|error| {
            ControlError::InvalidRequest(format!("instrument runtime bridge failed: {error:?}"))
        })?;
        bridge.set_parameters(parameters.clone()).map_err(|error| {
            ControlError::InvalidRequest(format!(
                "instrument parameter template rejected: {error:?}"
            ))
        })?;
        started.push((node.id.clone(), PreparedPluginBridge::Standard(bridge)));
    }
    Ok(started)
}

/// Whether a plugin that passes audio through unchanged is silenced (owner
/// decision DEC U6, 2026-10-31). An unlicensed plugin (UADx signed out of UA
/// Connect) returns its input untouched without reporting an error, so on a
/// path fed by a recording device it would send the dry voice on. The user
/// can switch this off for a plugin that is meant to be neutral
/// (`passThroughAllowed`).
pub(crate) fn plugin_silences_unchanged_audio(session: &Session, node_id: &EntityId) -> bool {
    let Some(node) = session.nodes.iter().find(|node| &node.id == node_id) else {
        return false;
    };
    if node
        .parameters
        .get("passThroughAllowed")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return false;
    }
    let mut pending = vec![node_id.clone()];
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        for edge in session
            .edges
            .iter()
            .filter(|edge| edge.enabled && edge.destination_node == id)
        {
            let Some(source) = session
                .nodes
                .iter()
                .find(|node| node.id == edge.source_node)
            else {
                continue;
            };
            if records_from_a_device(source.kind) {
                return true;
            }
            pending.push(source.id.clone());
        }
    }
    false
}

/// Keep a plugin node in the graph by turning its flags on, and record it in
/// `inactive` first when the session really has it off or bypassed. The
/// compiler must see the node on (a bypassed plugin still runs, with its
/// bridge passing the audio dry, so a later live un-bypass inserts no stage),
/// but the alignment plan must count what arrives: the worker's pipeline and
/// not the plugin's own latency. The bridge's `active` flag is not read for
/// this; the saved flags are the fact.
pub(crate) fn turn_plugin_on_for_compile(
    node: &mut audiorouter_domain::Node,
    inactive: &mut std::collections::HashSet<EntityId>,
) {
    if !node.enabled || node.bypass {
        inactive.insert(node.id.clone());
    }
    node.enabled = true;
    node.bypass = false;
}

/// The plugin nodes of `session` whose unchanged audio is silenced, computed
/// before a live commit rewrites the nodes' flags.
pub(crate) fn plugin_unchanged_guards(session: &Session) -> std::collections::HashSet<EntityId> {
    session
        .nodes
        .iter()
        // Effects only: an instrument has no input to pass through.
        .filter(|node| node.kind == NodeKind::Plugin)
        .filter(|node| plugin_silences_unchanged_audio(session, &node.id))
        .map(|node| node.id.clone())
        .collect()
}

/// Kinds whose audio comes from a recording device (a microphone or line
/// input). Exhaustive, so a new kind has to be classified here.
fn records_from_a_device(kind: NodeKind) -> bool {
    match kind {
        NodeKind::PhysicalInput => true,
        // Other computers, apps, playback and generated audio are not a
        // recording device on this PC.
        NodeKind::ApplicationCapture
        | NodeKind::EndpointLoopback
        | NodeKind::VirtualRenderSource
        | NodeKind::NetworkReceive
        | NodeKind::TestSignal
        | NodeKind::AudioFile
        | NodeKind::Instrument
        | NodeKind::Soundboard => false,
        NodeKind::PhysicalOutput
        | NodeKind::VirtualCaptureSink
        | NodeKind::Mixer
        | NodeKind::Gain
        | NodeKind::Mute
        | NodeKind::Meter
        | NodeKind::ParametricEq
        | NodeKind::Compressor
        | NodeKind::Gate
        | NodeKind::Limiter
        | NodeKind::Delay
        | NodeKind::GraphicEq
        | NodeKind::Pitch
        | NodeKind::Recorder
        | NodeKind::Plugin
        | NodeKind::Volume
        | NodeKind::BassTreble
        | NodeKind::Dehum
        | NodeKind::Declick
        | NodeKind::InputSwitch
        | NodeKind::OutputSwitch
        | NodeKind::Denoise
        | NodeKind::SpeechDenoise
        | NodeKind::FirFilter
        | NodeKind::SpectralGate
        | NodeKind::TimeShift
        | NodeKind::NetworkSend
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger => false,
    }
}

/// Group only exclusive identity edges; absorbing a branch or matrix would
/// change which signal an intermediate graph node receives.
pub(crate) fn plugin_chain_groups(
    session: &Session,
    eligible: &HashMap<EntityId, usize>,
) -> Vec<Vec<EntityId>> {
    let mut next = HashMap::new();
    for edge in session.edges.iter().filter(|edge| edge.enabled) {
        let Some(&channels) = eligible.get(&edge.source_node) else {
            continue;
        };
        if eligible.get(&edge.destination_node) != Some(&channels) {
            continue;
        }
        let identity = edge.matrix.len() == channels * channels
            && edge.matrix.iter().enumerate().all(|(index, gain)| {
                *gain
                    == if index / channels == index % channels {
                        1.0
                    } else {
                        0.0
                    }
            });
        let ports_match = session
            .nodes
            .iter()
            .filter(|node| node.id == edge.source_node || node.id == edge.destination_node)
            .all(|node| {
                node.ports
                    .iter()
                    .all(|port| usize::from(port.channels) == channels)
            });
        if identity
            && ports_match
            && session
                .edges
                .iter()
                .filter(|other| other.enabled && other.source_node == edge.source_node)
                .count()
                == 1
            && session
                .edges
                .iter()
                .filter(|other| other.enabled && other.destination_node == edge.destination_node)
                .count()
                == 1
        {
            next.insert(edge.source_node.clone(), edge.destination_node.clone());
        }
    }
    let plugins = session
        .nodes
        .iter()
        .filter(|node| node.enabled && node.kind == NodeKind::Plugin)
        .collect::<Vec<_>>();
    let mut visited = std::collections::HashSet::new();
    let mut groups = Vec::new();
    // Start at heads, independent of saved node order. The second pass covers
    // isolated nodes and defensively bounds invalid cycles before compilation.
    for head in plugins
        .iter()
        .filter(|node| !next.values().any(|id| id == &node.id))
        .chain(plugins.iter())
    {
        if visited.contains(&head.id) {
            continue;
        }
        let mut id = head.id.clone();
        let mut group = Vec::new();
        loop {
            if !visited.insert(id.clone()) {
                break;
            }
            group.push(id.clone());
            if group.len() == audiorouter_plugin_host::MAX_PLUGIN_CHAIN_MEMBERS {
                groups.push(std::mem::take(&mut group));
            }
            let Some(successor) = next.get(&id) else {
                break;
            };
            id = successor.clone();
        }
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups
}

#[cfg(test)]
mod plugin_chain_group_tests {
    use super::*;
    use audiorouter_domain::{Edge, Node, Port};

    #[derive(Debug, Default)]
    struct ReuseProbe(std::sync::atomic::AtomicUsize);

    impl RealtimePluginProcessor for ReuseProbe {
        fn process(&self, _: &mut audiorouter_engine::AudioBlock) {}
    }

    impl ReusablePluginBridge for ReuseProbe {
        fn bridge_health(&self) -> audiorouter_plugin_host::WorkerState {
            audiorouter_plugin_host::WorkerState::Running
        }
        fn apply_parameters(
            &self,
            _: Vec<audiorouter_plugin_host::ParameterEvent>,
        ) -> Result<(), String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn apply_silence_if_unchanged(&self, _: bool) {}
        fn apply_processing_active(&self, _: bool) {}
        fn into_processor(self: Arc<Self>) -> Arc<dyn RealtimePluginProcessor> {
            self
        }
        fn into_registered_bridge(
            self: Arc<Self>,
        ) -> Option<Arc<audiorouter_plugin_host::PluginRuntimeBridge>> {
            None
        }
    }

    #[test]
    fn merged_preparation_reuses_worker_and_defers_slider_changes_until_publication() {
        let before = graph();
        let mut after = before.clone();
        let id = after.nodes[0].id.clone();
        after.nodes[0]
            .parameters
            .insert("pluginParameter:0".into(), json!(0.75));
        let bridge = Arc::new(ReuseProbe::default());
        let live = HashMap::from([(id.clone(), Arc::clone(&bridge))]);
        let mut plane = ControlPlane::default();
        let prepared = plane
            .prepare_plugin_stages_with(&after, Some(&before), &live, Some(&id), |_, requests| {
                assert!(requests.is_empty(), "a reused plugin must not be reloaded");
                Ok(Vec::new())
            })
            .unwrap();
        assert_eq!(prepared.started_count(), 0);
        assert_eq!(prepared.stages.len(), 1);
        assert_eq!(bridge.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        prepared.publish(&plane, &after.id).unwrap();
        assert_eq!(bridge.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
    /// A bridge that reports the depth it was started with.
    #[derive(Debug)]
    struct DepthProbe(u32);

    impl RealtimePluginProcessor for DepthProbe {
        fn process(&self, _: &mut audiorouter_engine::AudioBlock) {}
    }

    impl ReusablePluginBridge for DepthProbe {
        fn bridge_health(&self) -> audiorouter_plugin_host::WorkerState {
            audiorouter_plugin_host::WorkerState::Running
        }
        fn apply_parameters(
            &self,
            _: Vec<audiorouter_plugin_host::ParameterEvent>,
        ) -> Result<(), String> {
            Ok(())
        }
        fn apply_silence_if_unchanged(&self, _: bool) {}
        fn apply_processing_active(&self, _: bool) {}
        fn bridge_pipeline_depth(&self) -> Option<u32> {
            Some(self.0)
        }
        fn into_processor(self: Arc<Self>) -> Arc<dyn RealtimePluginProcessor> {
            self
        }
        fn into_registered_bridge(
            self: Arc<Self>,
        ) -> Option<Arc<audiorouter_plugin_host::PluginRuntimeBridge>> {
            None
        }
    }

    /// A live bridge keeps playing through a save only when it is lined up
    /// the way the route is now. One started for another packet size would
    /// shift the route's alignment, so it restarts (here: the route asks to
    /// start the plugin, and refuses because the node names no plugin).
    #[test]
    fn a_live_bridge_with_another_depth_is_not_reused() {
        let before = graph();
        let mut after = before.clone();
        let id = after.nodes[0].id.clone();
        after.nodes[0]
            .parameters
            .insert("pluginParameter:0".into(), json!(0.75));
        let mut plane = ControlPlane::default();
        plane.set_route_packet_frames(&before.id, 480);
        let reuse = |plane: &mut ControlPlane, depth: u32| {
            let live = HashMap::from([(id.clone(), Arc::new(DepthProbe(depth)))]);
            plane.prepare_plugin_stages_with(
                &after,
                Some(&before),
                &live,
                Some(&id),
                |_, requests| {
                    Ok(requests
                        .into_iter()
                        .map(|_| unreachable!("the plugin node is not scanned"))
                        .collect())
                },
            )
        };
        let kept = reuse(&mut plane, 4).unwrap();
        assert_eq!(kept.stages.len(), 1, "the bridge of depth 4 plays on");
        assert!(
            reuse(&mut plane, 1).is_err(),
            "a bridge of depth 1 is replaced, not reused"
        );
        plane.set_route_packet_frames(&before.id, 960);
        assert!(
            reuse(&mut plane, 4).is_err(),
            "a longer packet needs a deeper bridge"
        );
        assert_eq!(reuse(&mut plane, 8).unwrap().stages.len(), 1);
    }

    /// The depths `record_depth` was asked with. Plugins start on a helper
    /// thread while audio is serviced, so this cannot be thread-local; only
    /// one test uses it.
    static ASKED: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

    fn record_depth(
        _: &Session,
        requests: Vec<PluginStageRequest>,
        _: u32,
        depth: u32,
    ) -> Result<Vec<(EntityId, PreparedPluginBridge)>, ControlError> {
        assert_eq!(requests.len(), 1, "one plugin is asked for");
        ASKED.lock().unwrap().push(depth);
        Ok(Vec::new())
    }

    fn scanned_plugin_session() -> (ControlPlane, Session) {
        use audiorouter_domain::{Node, Port};
        let port = |name: &str, direction| Port {
            name: name.into(),
            direction,
            channels: 2,
        };
        let session = Session {
            id: EntityId::new("route"),
            name: "route".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![Node {
                id: EntityId::new("fx"),
                name: "fx".into(),
                kind: NodeKind::Plugin,
                type_version: 1,
                enabled: true,
                bypass: false,
                parameters: serde_json::from_value(json!({
                    "path": "C:/plugins/fx.dll",
                    "fingerprint": "abc",
                    "format": "vst2",
                }))
                .unwrap(),
                ports: vec![
                    port("in", PortDirection::Input),
                    port("out", PortDirection::Output),
                ],
            }],
            edges: Vec::new(),
        };
        let mut plane = ControlPlane::default();
        plane.plugin_inventories.insert(
            "C:/plugins".into(),
            json!({"entries": [{
                "path": "C:/plugins/fx.dll",
                "identity": {"sha256": "abc", "binaryPath": "C:/plugins/fx.dll"},
            }]}),
        );
        plane.plugin_inventory_order.push_back("C:/plugins".into());
        (plane, session)
    }

    /// Every plugin start of a route asks for the packet its worker was
    /// prepared with: the first start, a live edit, Hold-to-compare, a plugin
    /// reload and an automatic restart all reach `start_plugin_bridges`
    /// through the same call and read the same recorded figure. A new route
    /// records its own; a route with nothing recorded gets the documented
    /// 10 ms fallback.
    #[test]
    fn every_start_of_a_route_asks_for_the_depth_it_was_prepared_with() {
        let (mut plane, session) = scanned_plugin_session();
        let id = EntityId::new("fx");
        let start = |plane: &mut ControlPlane, session: &Session, previous: Option<&Session>| {
            plane
                .prepare_plugin_stages_starting(session, 48_000, Some(&id), previous, record_depth)
                .unwrap();
        };
        ASKED.lock().unwrap().clear();
        // Nothing recorded: the fallback.
        start(&mut plane, &session, None);
        plane.set_route_packet_frames(&session.id, 960);
        // First start of the prepared route.
        start(&mut plane, &session, None);
        // A live edit of a slider.
        let mut edited = session.clone();
        edited.nodes[0]
            .parameters
            .insert("pluginParameter:0".into(), json!(0.4));
        start(&mut plane, &edited, Some(&session));
        // Hold-to-compare: the saved graph with the plugin bypassed.
        let mut compared = session.clone();
        compared.nodes[0].bypass = true;
        start(&mut plane, &compared, Some(&session));
        // A plugin reload (a new binary of the same plugin).
        let mut reloaded = session.clone();
        reloaded.nodes[0]
            .parameters
            .insert("fingerprint".into(), json!("abc"));
        start(&mut plane, &reloaded, Some(&edited));
        // An automatic restart after the worker failed: nothing to reuse.
        start(&mut plane, &session, None);
        // A different route on the same session id.
        plane.set_route_packet_frames(&session.id, 480);
        start(&mut plane, &session, None);
        // The worker detached.
        plane.clear_route_packet_frames(&session.id);
        start(&mut plane, &session, None);
        // A 480-frame packet is four quanta, a 960-frame one eight.
        assert_eq!(ASKED.lock().unwrap().clone(), [4, 8, 8, 8, 8, 8, 4, 4]);
    }

    fn graph() -> Session {
        let nodes = ["c", "a", "b", "d"]
            .into_iter()
            .map(|id| Node {
                id: EntityId::new(id),
                name: id.into(),
                kind: NodeKind::Plugin,
                type_version: 1,
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![
                    Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: 1,
                    },
                    Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: 1,
                    },
                ],
            })
            .collect();
        let edges = [("a", "b"), ("b", "c"), ("c", "d")]
            .into_iter()
            .map(|(source, destination)| Edge {
                id: EntityId::new(format!("{source}-{destination}")),
                source_node: EntityId::new(source),
                source_port: "out".into(),
                destination_node: EntityId::new(destination),
                destination_port: "in".into(),
                matrix: vec![1.0],
                enabled: true,
            })
            .collect();
        Session {
            id: EntityId::new("chain"),
            name: "chain".into(),
            schema_version: 1,
            revision: 0,
            nodes,
            edges,
        }
    }
    fn groups(session: &Session) -> Vec<Vec<String>> {
        let eligible = session
            .nodes
            .iter()
            .filter(|node| node.enabled && !node.bypass && node.kind == NodeKind::Plugin)
            .map(|node| (node.id.clone(), usize::from(node.ports[0].channels)))
            .collect();
        plugin_chain_groups(session, &eligible)
            .into_iter()
            .map(|group| group.into_iter().map(|id| id.as_str().to_owned()).collect())
            .collect()
    }
    /// DEC U6 (2026-10-31): a recording device anywhere upstream makes a
    /// plugin's unchanged audio a reason to silence it; app audio does not,
    /// and the user's `passThroughAllowed` lifts the guard.
    #[test]
    fn unchanged_audio_is_silenced_only_downstream_of_a_recording_device() {
        let mut session = graph();
        // a → b → c → d, all plugins: no recording device feeds them.
        assert!(plugin_unchanged_guards(&session).is_empty());
        let mut source = session.nodes[0].clone();
        source.id = EntityId::new("mic");
        source.kind = NodeKind::PhysicalInput;
        session.nodes.push(source);
        session.edges.push(Edge {
            id: EntityId::new("mic-b"),
            source_node: EntityId::new("mic"),
            source_port: "out".into(),
            destination_node: EntityId::new("b"),
            destination_port: "in".into(),
            matrix: vec![1.0],
            enabled: true,
        });
        let guarded = |session: &Session| {
            let mut ids = plugin_unchanged_guards(session)
                .into_iter()
                .map(|id| id.as_str().to_owned())
                .collect::<Vec<_>>();
            ids.sort();
            ids
        };
        // Downstream of the microphone, not upstream of it.
        assert_eq!(guarded(&session), ["b", "c", "d"]);
        // Play prunes inactive upstream nodes before preparing plugins; the
        // live microphone survives, so the guard does too.
        let pruned = audiorouter_engine::prune_inactive_upstream(&session).into_owned();
        assert_eq!(guarded(&pruned), ["b", "c", "d"]);
        session
            .nodes
            .iter_mut()
            .find(|node| node.id.as_str() == "c")
            .unwrap()
            .parameters
            .insert("passThroughAllowed".into(), json!(true));
        assert_eq!(guarded(&session), ["b", "d"]);
        // A disabled connection feeds nothing.
        session.edges.last_mut().unwrap().enabled = false;
        assert!(guarded(&session).is_empty());
        // Application audio is not a recording device.
        session.edges.last_mut().unwrap().enabled = true;
        session.nodes.last_mut().unwrap().kind = NodeKind::ApplicationCapture;
        assert!(guarded(&session).is_empty());
    }

    /// `plugins.resume` through the dispatcher: an optional session, a node
    /// named rather than identified, and a plain refusal while nothing plays.
    #[test]
    fn plugin_resume_resolves_the_active_session_and_a_node_name() {
        let mut plane = ControlPlane::default();
        plane.insert_session(graph()).unwrap();
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "plugins.resume".into(),
            params: Some(json!({ "sessionId": "chain", "nodeId": "B" })),
        });
        let message = response.error.expect("nothing plays").message;
        assert!(message.contains("while its route is playing"), "{message}");
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "plugins.resume".into(),
            params: Some(json!({ "sessionId": "chain", "nodeId": "no such plugin" })),
        });
        let message = response.error.expect("unknown node").message;
        assert!(!message.contains("while its route is playing"), "{message}");
    }

    #[test]
    fn sidechain_plugins_require_scan_identity_but_are_not_rejected_by_topology() {
        let mut session = graph();
        let node = &mut session.nodes[0];
        node.parameters = serde_json::from_value(json!({
            "path": "C:\\fixture\\effect.vst3",
            "fingerprint": "a".repeat(64),
            "format": "vst3"
        }))
        .unwrap();
        node.ports.push(audiorouter_domain::Port {
            name: "sidechain".into(),
            direction: audiorouter_domain::PortDirection::Input,
            channels: 1,
        });
        let mut plane = ControlPlane::default();
        let error = plane
            .prepare_plugin_stages(&session, 48_000, None)
            .err()
            .expect("unscanned plugin identity must not be loaded");
        assert!(
            matches!(&error, ControlError::InvalidRequest(message)
            if message.contains("matching scan identity")),
            "{error:?}"
        );
    }

    #[test]
    fn shared_plugin_groups_follow_signal_order_and_keep_boundaries() {
        let mut session = graph();
        assert_eq!(groups(&session), vec![vec!["a", "b", "c", "d"]]);
        session.edges[1].matrix[0] = 0.5;
        let result = groups(&session);
        assert!(result.contains(&vec!["a".into(), "b".into()]));
        assert!(result.contains(&vec!["c".into(), "d".into()]));
        session.edges[1].matrix[0] = 1.0;
        session.nodes[0].bypass = true;
        assert!(groups(&session).contains(&vec!["a".into(), "b".into()]));
        session.nodes[0].bypass = false;
        session.nodes[0].kind = NodeKind::Gain;
        assert!(groups(&session).contains(&vec!["a".into(), "b".into()]));
    }
    #[test]
    fn shared_plugin_groups_do_not_absorb_fanout_or_channel_conversion() {
        let mut session = graph();
        let mut branch = session.edges[0].clone();
        branch.id = EntityId::new("branch");
        branch.destination_node = EntityId::new("d");
        session.edges.push(branch);
        assert!(groups(&session).contains(&vec!["a".into()]));
        assert!(groups(&session).contains(&vec!["b".into(), "c".into()]));
        session.edges.pop();
        session.nodes[0]
            .ports
            .iter_mut()
            .for_each(|port| port.channels = 2);
        assert!(groups(&session).contains(&vec!["a".into(), "b".into()]));
        assert!(groups(&session).contains(&vec!["c".into()]));
    }
    #[test]
    fn plugin_reuse_accepts_slider_and_flag_changes_but_not_identity_or_state() {
        let before = graph().nodes[1].clone();
        let mut after = before.clone();
        after
            .parameters
            .insert("path".into(), json!(r"C:\Plugins\clear.vst3"));
        after.parameters.insert("fingerprint".into(), json!("abc"));
        after.parameters.insert("format".into(), json!("vst3"));
        after
            .parameters
            .insert("pluginParameter:1".into(), json!(0.25));
        let mut saved = before.clone();
        saved.parameters = after.parameters.clone();
        assert!(plugin_identity_matches(&saved, &after));

        // Sliders and the live enabled/bypass flags are not identity.
        after
            .parameters
            .insert("pluginParameter:1".into(), json!(0.75));
        after.bypass = true;
        after.enabled = false;
        assert!(plugin_identity_matches(&saved, &after));
        let delta = plugin_parameter_events(&after, Some(&saved.parameters));
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].parameter_id, 1);
        assert!((delta[0].normalized_value - 0.75).abs() < 1.0e-6);
        assert!(plugin_parameter_events(&saved, Some(&saved.parameters)).is_empty());

        // While active, only the changed slider is pushed, so an editor edit
        // to another slider survives. Becoming active sends the full set so a
        // change saved while bypassed is not dropped with the template.
        let mut two_sliders = saved.clone();
        two_sliders
            .parameters
            .insert("pluginParameter:2".into(), json!(0.4));
        let mut changed_one = two_sliders.clone();
        changed_one
            .parameters
            .insert("pluginParameter:1".into(), json!(0.9));
        assert_eq!(reused_parameter_events(&two_sliders, &changed_one).len(), 1);
        let mut was_bypassed = two_sliders.clone();
        was_bypassed.bypass = true;
        assert_eq!(
            reused_parameter_events(&was_bypassed, &changed_one).len(),
            2
        );

        // A different saved state, binary, class, format or channel layout
        // must restart the plugin.
        for (name, value) in [
            ("stateId", json!("state-2")),
            ("path", json!(r"C:\Plugins\other.vst3")),
            ("fingerprint", json!("def")),
            ("classId", json!("class-2")),
            ("format", json!("vst2")),
        ] {
            let mut changed = saved.clone();
            changed.parameters.insert(name.into(), value);
            assert!(
                !plugin_identity_matches(&saved, &changed),
                "{name} must restart the plugin"
            );
        }
        let mut wider = saved.clone();
        wider.ports[0].channels = 2;
        assert!(!plugin_identity_matches(&saved, &wider));
        let mut newer = saved.clone();
        newer.type_version += 1;
        assert!(!plugin_identity_matches(&saved, &newer));
    }

    #[test]
    fn plugin_group_keys_follow_processing_order() {
        assert_ne!(
            plugin_group_key(&[EntityId::new("b"), EntityId::new("a")]),
            plugin_group_key(&[EntityId::new("a"), EntityId::new("b")])
        );
        assert_eq!(
            plugin_group_key(&[EntityId::new("a"), EntityId::new("b")]),
            plugin_group_key(&[EntityId::new("a"), EntityId::new("b")])
        );
    }

    #[test]
    fn only_requested_plugin_groups_start_and_fully_reused_groups_are_skipped() {
        let mut session = graph();
        session.edges.clear();
        let eligible = session
            .nodes
            .iter()
            .map(|node| (node.id.clone(), 1))
            .collect();
        let requested = [EntityId::new("b")].into_iter().collect();
        let groups = requested_plugin_groups(&session, &eligible, &requested).unwrap();
        // "a", "c" and "d" are reused and must not get a second worker.
        assert_eq!(groups, vec![vec![EntityId::new("b")]]);
        let all = session.nodes.iter().map(|node| node.id.clone()).collect();
        assert_eq!(
            requested_plugin_groups(&session, &eligible, &all)
                .unwrap()
                .len(),
            4
        );
    }

    #[test]
    fn a_partial_shared_vst2_chain_is_refused() {
        let session = graph();
        let eligible = session
            .nodes
            .iter()
            .map(|node| (node.id.clone(), 1))
            .collect();
        let requested = [EntityId::new("c")].into_iter().collect();
        assert!(matches!(
            requested_plugin_groups(&session, &eligible, &requested),
            Err(ControlError::Internal(_))
        ));
    }

    #[test]
    fn shared_plugin_groups_bound_members_even_for_large_or_cyclic_graphs() {
        let mut session = graph();
        session.nodes.clear();
        session.edges.clear();
        for index in 0..19 {
            let mut node = graph().nodes[0].clone();
            node.id = EntityId::new(format!("p{index}"));
            session.nodes.push(node);
            if index > 0 {
                let mut edge = graph().edges[0].clone();
                edge.id = EntityId::new(format!("e{index}"));
                edge.source_node = EntityId::new(format!("p{}", index - 1));
                edge.destination_node = EntityId::new(format!("p{index}"));
                session.edges.push(edge);
            }
        }
        assert_eq!(
            groups(&session).iter().map(Vec::len).collect::<Vec<_>>(),
            vec![8, 8, 3]
        );
        let mut edge = graph().edges[0].clone();
        edge.source_node = EntityId::new("p18");
        edge.destination_node = EntityId::new("p0");
        session.edges.push(edge);
        assert_eq!(groups(&session).iter().map(Vec::len).sum::<usize>(), 19);
    }
}

/// Whether a remembered scan entry is the plugin at `path`. A node may carry
/// either the scanned path or the canonical binary path (`\\?\C:\...`), so
/// both are accepted without the verbatim prefix and without case. The binary
/// fingerprint is still checked by the caller.
pub(crate) fn scan_entry_matches_path(entry: &Value, path: &str) -> bool {
    let wanted = normalized_scan_path(path);
    [
        entry.get("path").and_then(Value::as_str),
        entry
            .get("identity")
            .and_then(|identity| identity.get("binaryPath"))
            .and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .any(|candidate| normalized_scan_path(candidate) == wanted)
}

fn normalized_scan_path(path: &str) -> String {
    path.strip_prefix(r"\\?\")
        .unwrap_or(path)
        .to_ascii_lowercase()
}

#[cfg(test)]
mod plugin_inventory_tests {
    use super::*;

    #[test]
    fn creating_a_session_requires_the_exact_verified_vst3_class_and_role() {
        let mut plane = ControlPlane::default();
        let root = r"C:\Plugins";
        let path = r"C:\Plugins\mixed.vst3";
        let sha = "a".repeat(64);
        let effect = "1".repeat(32);
        let synth = "2".repeat(32);
        plane.insert_plugin_inventory(
            root.into(),
            json!({"entries":[{
                "path":path,"identity":{"format":"vst3","sha256":sha,"role":"mixed","classes":[
                    {"id":effect,"role":"effect"},{"id":synth,"role":"instrument"}
                ]}
            }]}),
        );
        for (index, class_id, expected_error) in [
            (0, "default", Some("exact audio class")),
            (1, effect.as_str(), Some("is an effect")),
            (2, synth.as_str(), None),
        ] {
            let response = plane.dispatch(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(index)),
                method: "sessions.create".into(),
                params: Some(json!({"idempotencyKey":format!("create-{index}"),"session":{
                    "id":format!("new-{index}"), "name":"New", "schemaVersion":1, "revision":0,
                    "nodes":[{"id":"synth", "name":"Synth", "kind":"instrument", "typeVersion":1,
                        "enabled":false, "bypass":false, "parameters":{"path":path,"format":"vst3","fingerprint":sha,"classId":class_id},
                        "ports":[{"name":"out","direction":"output","channels":2}]}], "edges":[]
                }})),
            });
            match expected_error {
                Some(expected) => assert!(response.error.unwrap().message.contains(expected)),
                None => assert!(response.result.is_some(), "{:?}", response.error),
            }
        }
    }

    #[test]
    fn a_partial_scan_keeps_saved_plugin_provenance_but_refuses_new_adds() {
        let mut plane = ControlPlane::default();
        let root = r"C:\Plugins";
        let path = r"C:\Plugins\vendor\synth.dll";
        let sha = "a".repeat(64);
        let identity = json!({"path":path, "binaryPath":path, "sha256":sha, "format":"vst2"});
        let store = |plane: &mut ControlPlane, root: &str, entry: Value| {
            plane.insert_plugin_inventory(
                root.to_owned(),
                json!({"directory":root,"entries":[entry]}),
            );
        };
        store(&mut plane, root, json!({"path":path,"identity":identity}));
        let candidate: Session = serde_json::from_value(json!({
            "id":"saved", "name":"Saved", "schemaVersion":1, "revision":0,
            "nodes":[{"id":"synth", "name":"Synth", "kind":"instrument", "typeVersion":1,
                "enabled":true, "bypass":false, "parameters":{"path":path,"format":"vst2","fingerprint":sha,"classId":"default"},
                "ports":[{"name":"out","direction":"output","channels":2}]}], "edges":[]
        })).unwrap();
        assert!(plane
            .validate_plugin_placeholders(&candidate)
            .unwrap_err()
            .to_string()
            .contains("scan"));
        plane.insert_session(candidate.clone()).unwrap();
        let incomplete = audiorouter_plugin_host::ScanEntry {
            path: path.into(),
            identity: None,
            error: Some(audiorouter_plugin_host::InspectionError::DeadlineExceeded),
        };
        // An overlapping identity-less failure must hide the legacy success
        // for new adds, while the saved route still has exact evidence.
        store(
            &mut plane,
            r"C:\Plugins\vendor",
            scan_entry_result(incomplete.clone(), None, &HashMap::new(), false, None),
        );
        assert!(plane.latest_plugin_inventory(path).unwrap().0["identity"].is_null());
        assert!(plane.validate_plugin_placeholders(&candidate).is_ok());
        // A partial scan of the original root may replace its entire saved
        // inventory. Preserve exact identity but do not publish a role.
        let retained = scan_entry_result(incomplete, None, &HashMap::new(), false, Some(&identity));
        assert_eq!(retained["identity"]["role"], "unknown");
        store(&mut plane, root, retained);
        assert_eq!(plane.matching_plugin_inventory(path, &sha).unwrap().1, root);
        assert!(plane.validate_plugin_placeholders(&candidate).is_ok());
        let mut new = candidate;
        new.nodes[0].id = EntityId::new("new-selection");
        assert!(plane.validate_plugin_placeholders(&new).is_err());
    }

    #[test]
    fn remembered_plugin_scans_survive_a_backend_restart() {
        let unique = format!("{}-{:?}", std::process::id(), std::thread::current().id())
            .replace(['(', ')'], "");
        let database =
            std::env::temp_dir().join(format!("audiorouter-plugin-inventory-{unique}.sqlite"));
        let folder =
            std::env::temp_dir().join(format!("audiorouter-plugin-inventory-folder-{unique}"));
        let _ = std::fs::remove_file(&database);
        std::fs::create_dir_all(&folder).unwrap();
        let directory = folder.to_string_lossy().into_owned();
        {
            let mut plane = ControlPlane::with_storage("first", Storage::open(&database).unwrap());
            plane
                .dispatch_plugins_scan(Some(json!({ "directory": directory })))
                .unwrap();
        }
        let plane = ControlPlane::with_storage("second", Storage::open(&database).unwrap());
        let remembered = plane.remembered_plugin_inventories();
        assert_eq!(remembered.as_array().unwrap().len(), 1);
        assert_eq!(remembered[0]["directory"], json!(directory));
        assert!(remembered[0]["entries"].is_array());
        drop(plane);
        let _ = std::fs::remove_file(&database);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A plugin folder reached through a link (for example one on another
    /// drive) is scanned under its real folder, and listing with the link's
    /// own spelling finds that scan. Skipped where the PC cannot create links.
    #[cfg(windows)]
    #[test]
    fn a_scanned_folder_behind_a_link_is_listed_under_the_link_spelling() {
        let unique = format!("{}-{:?}", std::process::id(), std::thread::current().id())
            .replace(['(', ')'], "");
        let base = std::env::temp_dir().join(format!("audiorouter-plugin-link-{unique}"));
        let _ = std::fs::remove_dir_all(&base);
        let target = base.join("real");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("effect.dll"), b"not a plugin").unwrap();
        let link = base.join("link");
        if std::os::windows::fs::symlink_dir(&target, &link).is_ok() {
            let typed = link.to_string_lossy().into_owned();
            let mut plane = ControlPlane::default();
            let scanned = plane
                .dispatch_plugins_scan(Some(json!({ "directory": typed })))
                .unwrap();
            assert_eq!(scanned["entries"].as_array().unwrap().len(), 1);
            let path = scanned["entries"][0]["path"].as_str().unwrap();
            assert!(
                !path.starts_with(r"\\?\") && !path.starts_with(&typed),
                "{path}"
            );
            let listed = plane
                .dispatch_plugins_list(Some(json!({ "directory": typed })))
                .unwrap();
            assert_eq!(listed["entries"], scanned["entries"]);
            let _ = std::fs::remove_dir(&link);
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod scan_entry_path_tests {
    use super::*;

    #[test]
    fn scan_entries_match_the_scanned_or_canonical_binary_path() {
        let entry = json!({
            "path": r"C:\Program Files\VSTPlugins\ReaPlugs\reaeq-standalone.dll",
            "identity": { "binaryPath": r"\\?\C:\Program Files\VSTPlugins\ReaPlugs\reaeq-standalone.dll" }
        });
        // The scanned path, the canonical binary path a node may carry, and a
        // different letter case all identify the same plugin.
        assert!(scan_entry_matches_path(
            &entry,
            r"C:\Program Files\VSTPlugins\ReaPlugs\reaeq-standalone.dll"
        ));
        assert!(scan_entry_matches_path(
            &entry,
            r"\\?\C:\Program Files\VSTPlugins\ReaPlugs\reaeq-standalone.dll"
        ));
        assert!(scan_entry_matches_path(
            &entry,
            r"c:\program files\vstplugins\reaplugs\REAEQ-STANDALONE.dll"
        ));
        assert!(!scan_entry_matches_path(
            &entry,
            r"C:\Program Files\VSTPlugins\ReaPlugs\reacomp-standalone.dll"
        ));
    }
}

impl ControlPlane {
    pub(crate) fn remember_plugin_inventory(
        &mut self,
        directory: String,
        result: Value,
    ) -> Result<(), ControlError> {
        // Check the whole snapshot before replacing an attestation a saved
        // route may still need. Leave space for the JSON-RPC envelope and
        // `plugins.inventory`'s outer object under the pipe's frame limit.
        const LIMIT: usize = if audiorouter_storage::MAX_PLUGIN_INVENTORY_BYTES
            < audiorouter_protocol::MAX_FRAME_BYTES - 4096
        {
            audiorouter_storage::MAX_PLUGIN_INVENTORY_BYTES
        } else {
            audiorouter_protocol::MAX_FRAME_BYTES - 4096
        };
        let mut inventories = self
            .plugin_inventory_order
            .iter()
            .filter(|root| **root != directory)
            .filter_map(|root| self.plugin_inventories.get(root))
            .collect::<Vec<_>>();
        if inventories.len() == MAX_PLUGIN_INVENTORY_ROOTS {
            inventories.remove(0);
        }
        inventories.push(&result);
        let serialized = serde_json::to_vec(&inventories)
            .map_err(|error| ControlError::Storage(error.to_string()))?;
        if serialized.len() > LIMIT {
            return Err(ControlError::InvalidRequest(
                "Plugin inventory exceeds the size limit. Scan a smaller plugin folder; previous scan results were kept.".into(),
            ));
        }
        if let Some(storage) = &self.storage {
            storage
                .save_plugin_inventories(&json!(inventories))
                .map_err(|error| ControlError::Storage(format!("{error:?}")))?;
        }
        self.insert_plugin_inventory(directory, result);
        Ok(())
    }

    pub(crate) fn insert_plugin_inventory(&mut self, directory: String, result: Value) {
        self.plugin_inventory_order.retain(|key| key != &directory);
        self.plugin_inventory_order.push_back(directory.clone());
        self.plugin_inventories.insert(directory, result);
        while self.plugin_inventory_order.len() > MAX_PLUGIN_INVENTORY_ROOTS {
            if let Some(oldest) = self.plugin_inventory_order.pop_front() {
                self.plugin_inventories.remove(&oldest);
            }
        }
    }

    /// Reload remembered scan results at startup (metadata only; nothing is
    /// loaded or executed, and each add still re-verifies the binary hash).
    pub(crate) fn restore_plugin_inventories(&mut self) {
        let Some(storage) = &self.storage else { return };
        let Ok(inventories) = storage.load_plugin_inventories() else {
            return;
        };
        for inventory in inventories.into_iter().take(MAX_PLUGIN_INVENTORY_ROOTS) {
            let Some(directory) = inventory
                .get("directory")
                .and_then(Value::as_str)
                .filter(|directory| std::path::Path::new(directory).is_absolute())
                .map(str::to_owned)
            else {
                continue;
            };
            if inventory.get("entries").is_some_and(Value::is_array) {
                self.insert_plugin_inventory(directory, inventory);
            }
        }
    }

    /// Every remembered plugin scan, newest folder last (`plugins.list` with
    /// no directory).
    pub(crate) fn remembered_plugin_inventories(&self) -> Value {
        Value::Array(
            self.plugin_inventory_order
                .iter()
                .filter_map(|directory| self.plugin_inventories.get(directory).cloned())
                .collect(),
        )
    }

    fn plugin_inventory_latest_first(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.plugin_inventory_order.iter().rev().filter_map(|root| {
            self.plugin_inventories
                .get(root)
                .map(|inventory| (root, inventory))
        })
    }

    /// Find the newest entry that attests the exact binary behind a node.
    /// An inspection timeout on a different hash must not invalidate a saved
    /// route; worker launch will still recheck the on-disk fingerprint.
    fn matching_plugin_inventory<'a>(
        &'a self,
        path: &str,
        fingerprint: &str,
    ) -> Option<(&'a Value, &'a String)> {
        self.plugin_inventory_latest_first()
            .find_map(|(root, inventory)| {
                let entry = inventory["entries"].as_array()?.iter().find(|entry| {
                    scan_entry_matches_path(entry, path)
                        && entry["identity"]["sha256"].as_str() == Some(fingerprint)
                })?;
                Some((entry, root))
            })
    }

    fn latest_plugin_inventory<'a>(&'a self, path: &str) -> Option<(&'a Value, &'a String)> {
        self.plugin_inventory_latest_first()
            .find_map(|(root, inventory)| {
                let entry = inventory["entries"]
                    .as_array()?
                    .iter()
                    .find(|entry| scan_entry_matches_path(entry, path))?;
                Some((entry, root))
            })
    }

    /// Require plugin placeholders to originate from a current explicit scan.
    /// The cached identity is discovery evidence, not permission to execute;
    /// worker launch will revalidate the binary again at its own boundary.
    pub(crate) fn validate_plugin_placeholders(
        &self,
        session: &Session,
    ) -> Result<(), ControlError> {
        for node in session
            .nodes
            .iter()
            .filter(|node| audiorouter_engine::hosts_plugin_worker(node.kind))
        {
            let path = node
                .parameters
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ControlError::InvalidRequest("plugin placeholder path is missing".into())
                })?;
            let format = node
                .parameters
                .get("format")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ControlError::InvalidRequest("plugin placeholder format is missing".into())
                })?;
            let fingerprint = node
                .parameters
                .get("fingerprint")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ControlError::InvalidRequest("plugin placeholder fingerprint is missing".into())
                })?;
            // Rescanning does not invalidate a node's saved role, wiring or
            // state. When editing the route, apply role checks only to newly
            // selected plugin identities; playback still checks the worker.
            let already_saved = self.get_session(&session.id).ok().is_some_and(|saved| {
                saved.nodes.iter().any(|old| {
                    old.id == node.id
                        && old.kind == node.kind
                        && ["path", "format", "fingerprint", "classId"]
                            .into_iter()
                            .all(|key| old.parameters.get(key) == node.parameters.get(key))
                })
            });
            let lookup = if already_saved {
                self.matching_plugin_inventory(path, fingerprint)
            } else {
                self.latest_plugin_inventory(path)
            };
            let Some((entry, _)) = lookup.filter(|(entry, _)| {
                entry["identity"]["format"].as_str() == Some(format)
                    && entry["identity"]["sha256"].as_str() == Some(fingerprint)
            }) else {
                return Err(ControlError::InvalidRequest(
                    "plugin placeholder requires a current explicit scan result; scan the plugin's folder again".into(),
                ));
            };
            if already_saved {
                continue;
            }
            let identity = &entry["identity"];
            let selected = node
                .parameters
                .get("classId")
                .and_then(Value::as_str)
                .filter(|id| *id != "default");
            let role = match (identity["role"].as_str(), selected) {
                (Some("unknown") | None, _) => {
                    return Err(ControlError::InvalidRequest(format!(
                        "\"{}\" could not be classified; scan the plugin again before adding it",
                        node.name
                    )))
                }
                (Some("vst2Shell"), Some(id))
                    if identity["classIds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|class| {
                            class
                                .as_str()
                                .is_some_and(|class| class.eq_ignore_ascii_case(id))
                        }) =>
                {
                    "effect"
                }
                (Some("vst2Shell"), _) => {
                    return Err(ControlError::InvalidRequest(
                        "Select an exact VST2 shell effect from an explicit shell scan".into(),
                    ))
                }
                (Some(_), Some(id)) if format == "vst3" => identity["classes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|class| {
                        class["id"]
                            .as_str()
                            .is_some_and(|cid| vst3_class_ids_match(cid, id))
                    })
                    .and_then(|class| class["role"].as_str())
                    .ok_or_else(|| {
                        ControlError::InvalidRequest(
                            "Select an audio class listed by the scanned VST3 module".into(),
                        )
                    })?,
                (Some(_), None) if format == "vst3" => {
                    return Err(ControlError::InvalidRequest(
                        "Select an exact audio class listed by the scanned VST3 module".into(),
                    ))
                }
                (Some(role), _) => role,
            };
            if role == "instrument" && node.kind == NodeKind::Plugin {
                return Err(ControlError::InvalidRequest(format!(
                    "\"{}\" is an instrument (a synth or sampler); add it with the Instrument tool to play it with MIDI",
                    node.name
                )));
            }
            if role == "effect" && node.kind == NodeKind::Instrument {
                return Err(ControlError::InvalidRequest(format!(
                    "\"{}\" is an effect, not an instrument; add it with the Plugin tool",
                    node.name,
                )));
            }
        }
        Ok(())
    }

    /// Resolve and launch only plugin identities present in the current scan
    /// inventory. The scan lookup and saved state are read here; re-hashing
    /// each binary, starting its worker process and its runtime bridge run on
    /// a helper thread while routes that are already running keep being
    /// serviced (the route being prepared is not published until the caller
    /// compiles and swaps it in). Nothing here changes a bridge that is still
    /// serving the old graph; [`PluginStageSet::publish`] applies those
    /// changes only after the swap succeeds.
    pub(crate) fn prepare_plugin_stages(
        &mut self,
        session: &Session,
        sample_rate_hz: u32,
        previous: Option<&Session>,
    ) -> Result<PluginStageSet, ControlError> {
        // A route is starting: workers kept alive only for a stopped-session
        // editor would duplicate its plugins.
        self.release_editor_only_plugins(&session.id);
        self.prepare_plugin_stages_for(session, sample_rate_hz, None, previous)
    }

    /// Start one plugin node's worker without a route, so its editor can open
    /// while the session is stopped. The worker stays until the editor is
    /// closed or the route starts.
    fn start_editor_only_plugin(
        &mut self,
        session: &Session,
        node_id: &EntityId,
    ) -> Result<(), ControlError> {
        let started = self.prepare_plugin_stages_for(
            session,
            audiorouter_engine::INTERNAL_SAMPLE_RATE_HZ,
            Some(node_id),
            None,
        )?;
        started.publish(self, &session.id)?;
        if let Ok(mut held) = self.editor_only_plugins.lock() {
            for (id, processor) in started.stages {
                held.insert((session.id.clone(), id), processor);
            }
        }
        Ok(())
    }

    /// Drop the workers kept only for stopped-session editors of a session.
    pub(crate) fn release_editor_only_plugins(&self, session_id: &EntityId) {
        if let Ok(mut held) = self.editor_only_plugins.lock() {
            held.retain(|(session, _), _| session != session_id);
        }
    }

    fn prepare_plugin_stages_for(
        &mut self,
        session: &Session,
        sample_rate_hz: u32,
        only: Option<&EntityId>,
        previous: Option<&Session>,
    ) -> Result<PluginStageSet, ControlError> {
        self.prepare_plugin_stages_starting(
            session,
            sample_rate_hz,
            only,
            previous,
            start_plugin_bridges,
        )
    }

    /// [`ControlPlane::prepare_plugin_stages_for`] with the function that
    /// starts the workers passed in, so a test can see what a route asks it.
    fn prepare_plugin_stages_starting(
        &mut self,
        session: &Session,
        sample_rate_hz: u32,
        only: Option<&EntityId>,
        previous: Option<&Session>,
        start_bridges: PluginBridgeStarter,
    ) -> Result<PluginStageSet, ControlError> {
        let live = session
            .nodes
            .iter()
            .filter_map(|node| {
                self.plugin_bridge(&session.id, &node.id)
                    .ok()
                    .map(|bridge| (node.id.clone(), bridge))
            })
            .collect();
        let auxiliary = std::sync::Mutex::new(Vec::new());
        let route_depth = self.route_depth(&session.id);
        let mut stages = self.prepare_plugin_stages_with(
            session,
            previous,
            &live,
            only,
            |session, requests| {
                let mut standard = Vec::new();
                for (id, bridge) in start_bridges(session, requests, sample_rate_hz, route_depth)? {
                    match bridge {
                        PreparedPluginBridge::Standard(bridge) => standard.push((id, bridge)),
                        #[cfg(windows)]
                        bridge @ PreparedPluginBridge::Sidechain(_) => auxiliary
                            .lock()
                            .map_err(|_| {
                                ControlError::Internal("plugin preparation lock poisoned")
                            })?
                            .push((id, bridge)),
                    }
                }
                Ok(standard)
            },
        )?;
        stages.auxiliary = auxiliary
            .into_inner()
            .map_err(|_| ControlError::Internal("plugin preparation lock poisoned"))?;
        for (id, bridge) in &stages.auxiliary {
            #[cfg(windows)]
            if let Some(bridge) = bridge.sidechain() {
                stages.stages.insert(
                    id.clone(),
                    Arc::clone(bridge) as Arc<dyn RealtimePluginProcessor>,
                );
            }
        }
        self.prune_instrument_midi();
        for (id, bridge) in &stages.started {
            if let Some(node) = session
                .nodes
                .iter()
                .find(|node| &node.id == id && node.kind == NodeKind::Instrument)
            {
                self.connect_instrument_midi(&session.id, node, bridge);
            }
        }
        Ok(stages)
    }

    fn prepare_plugin_stages_with<B: ReusablePluginBridge + 'static>(
        &mut self,
        session: &Session,
        previous: Option<&Session>,
        live: &HashMap<EntityId, Arc<B>>,
        only: Option<&EntityId>,
        start: impl Fn(&Session, Vec<PluginStageRequest>) -> Result<Vec<(EntityId, Arc<B>)>, ControlError>
            + Send
            + Sync,
    ) -> Result<PluginStageSet<B>, ControlError> {
        let pruned;
        let session = if only.is_some() {
            session
        } else {
            pruned = audiorouter_engine::prune_unfed_upstream(session);
            pruned.as_ref()
        };
        let wanted = |node: &&audiorouter_domain::Node| {
            audiorouter_engine::hosts_plugin_worker(node.kind)
                && match only {
                    Some(id) => &node.id == id,
                    None => node.enabled,
                }
        };
        if !session.nodes.iter().any(|node| wanted(&node)) {
            return Ok(PluginStageSet::empty());
        }
        let guards = plugin_unchanged_guards(session);
        let route_depth = self.route_depth(&session.id);
        // A live bridge can keep playing when its plugin binary, saved state,
        // channel count and VST2 chain membership are unchanged. Parameter
        // sliders are pushed into the bridge instead of reloading it.
        let mut reused: HashMap<EntityId, (Arc<B>, &audiorouter_domain::Node)> = HashMap::new();
        if let Some(previous) = previous {
            for node in session
                .nodes
                .iter()
                .filter(|node| node.enabled && node.kind == NodeKind::Plugin)
            {
                let Some(before) = previous
                    .nodes
                    .iter()
                    .find(|before| before.id == node.id && before.kind == NodeKind::Plugin)
                else {
                    continue;
                };
                if !plugin_identity_matches(before, node) {
                    continue;
                }
                // A bridge lined up for another packet size would shift this
                // route's alignment; it restarts with the route's depth.
                if let Some(bridge) = live.get(&node.id).filter(|bridge| {
                    plugin_bridge_state_is_reusable(bridge.bridge_health())
                        && bridge
                            .bridge_pipeline_depth()
                            .is_none_or(|depth| depth == route_depth)
                }) {
                    reused.insert(node.id.clone(), (Arc::clone(bridge), before));
                }
            }
            // A VST2 chain shares one exclusive worker. Reuse is valid only
            // when the whole group is unchanged; a changed member, a new
            // member or a changed chain shape restarts every member.
            let previous_eligible = vst2_eligible(previous);
            let previous_groups = plugin_chain_groups(previous, &previous_eligible)
                .iter()
                .filter(|group| group.iter().any(|id| previous_eligible.contains_key(id)))
                .map(|group| plugin_group_key(group))
                .collect::<std::collections::HashSet<_>>();
            let current_eligible = vst2_eligible(session);
            for group in plugin_chain_groups(session, &current_eligible) {
                if !group.iter().any(|id| current_eligible.contains_key(id)) {
                    continue;
                }
                if !previous_groups.contains(&plugin_group_key(&group))
                    || group.iter().any(|id| !reused.contains_key(id))
                {
                    for id in group {
                        reused.remove(&id);
                    }
                }
            }
        }
        let mut stages = PluginStageSet::empty();
        let mut requests = Vec::new();
        for node in session.nodes.iter().filter(wanted) {
            if let Some((bridge, before)) = reused.remove(&node.id) {
                let parameters = reused_parameter_events(before, node);
                if !plugin_parameters_valid(&parameters) {
                    return Err(ControlError::InvalidRequest(
                        "plugin parameter template is out of range".into(),
                    ));
                }
                stages.defer_reuse(
                    node.id.clone(),
                    bridge,
                    parameters,
                    guards.contains(&node.id),
                    node.enabled && !node.bypass,
                );
                continue;
            }
            let (Some(path), Some(fingerprint)) = (
                node.parameters.get("path").and_then(Value::as_str),
                node.parameters.get("fingerprint").and_then(Value::as_str),
            ) else {
                return Err(crate::refusals::refused(vec![
                    audiorouter_engine::refusal_reason::plugin_not_chosen(node),
                ]));
            };
            let (entry, root) = self
                .matching_plugin_inventory(path, fingerprint)
                .ok_or_else(|| {
                    ControlError::InvalidRequest(
                        "plugin worker requires a current matching scan identity".into(),
                    )
                })?;
            // Re-inspect using the path exactly as scanned under its root.
            let scanned_path =
                std::path::PathBuf::from(entry.get("path").and_then(Value::as_str).unwrap_or(path));
            let configured_root = std::path::PathBuf::from(root);
            // An effect follows its input port; an instrument has only an
            // output port.
            let channel_direction = if node.kind == NodeKind::Instrument {
                audiorouter_domain::PortDirection::Output
            } else {
                audiorouter_domain::PortDirection::Input
            };
            let channels = node
                .ports
                .iter()
                .find(|port| port.direction == channel_direction && port.name != "sidechain")
                .map(|port| usize::from(port.channels))
                .unwrap_or(1);
            // The node's latest capture (editor close, Save state, Stop) wins;
            // a capture from a different plugin binary is ignored. Otherwise
            // the state saved with the route (or imported with it) applies.
            let (state, captured_sliders) = if self.storage.is_some() {
                self.with_storage_worker(|storage| {
                    let latest_id = storage
                        .plugin_node_state(session.id.as_str(), node.id.as_str())
                        .ok()
                        .flatten();
                    let latest = latest_id.as_deref().and_then(|id| {
                        Self::load_plugin_state_for_node(storage, id, fingerprint, node).ok()
                    });
                    // Slider values the latest capture already contains; see
                    // capture_plugin_state.
                    let captured_sliders = latest
                        .as_ref()
                        .and(latest_id.as_deref())
                        .and_then(|id| Self::plugin_slider_snapshot(storage, id))
                        .or_else(|| {
                            node.parameters
                                .get("stateId")
                                .and_then(Value::as_str)
                                .and_then(|id| Self::plugin_slider_snapshot(storage, id))
                        });
                    let state = match latest {
                        Some(state) => Some(state),
                        None => node
                            .parameters
                            .get("stateId")
                            .and_then(Value::as_str)
                            .map(|id| {
                                Self::load_plugin_state_for_node(storage, id, fingerprint, node)
                            })
                            .transpose()?,
                    };
                    Ok((state, captured_sliders))
                })?
            } else if node
                .parameters
                .get("stateId")
                .and_then(Value::as_str)
                .is_some()
            {
                return Err(ControlError::InvalidRequest(
                    "plugin state storage is unavailable".into(),
                ));
            } else {
                (None, None)
            };
            requests.push(PluginStageRequest {
                node_id: node.id.clone(),
                scanned_path,
                configured_root,
                fingerprint: fingerprint.to_owned(),
                channels,
                state,
                parameters: plugin_parameter_events(node, captured_sliders.as_ref()),
            });
        }
        let started = self.while_servicing_audio(|| start(session, requests))?;
        for (id, bridge) in started {
            stages.started.push((id.clone(), Arc::clone(&bridge)));
            stages.stages.insert(id, bridge.into_processor());
        }
        Ok(stages)
    }

    /// Explicit update preparation keeps authoring separate from activation.
    /// Old state is never relabelled in place or applied to an unscanned binary.
    pub(crate) fn dispatch_plugins_prepare_update(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let (session_id, node_id) = Self::plugin_node_request(&params)?;
        let node = self
            .get_session(&session_id)?
            .nodes
            .iter()
            .find(|node| node.id == node_id && audiorouter_engine::hosts_plugin_worker(node.kind))
            .cloned()
            .ok_or_else(|| ControlError::InvalidRequest("nodeId must name a plugin".into()))?;
        let path = node
            .parameters
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ControlError::InvalidRequest("plugin path is missing".into()))?;
        let previous = node
            .parameters
            .get("fingerprint")
            .and_then(Value::as_str)
            .unwrap_or("");
        let (identity, _) = self.scanned_plugin_identity(path)?;
        let expected_format = match identity.format {
            audiorouter_plugin_host::PluginFormat::Vst2 => "vst2",
            audiorouter_plugin_host::PluginFormat::Vst3 => "vst3",
            audiorouter_plugin_host::PluginFormat::Unknown => "unknown",
        };
        if node.parameters.get("format").and_then(Value::as_str) != Some(expected_format) {
            return Err(ControlError::InvalidRequest(
                "The plugin format changed; choose and add the intended plugin explicitly".into(),
            ));
        }
        let mut parameters = node.parameters.clone();
        parameters.insert("fingerprint".into(), json!(identity.sha256));
        let reset = params
            .as_ref()
            .and_then(|value| value.get("resetState"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut preserved = false;
        if reset {
            // Start from defaults once: drop the saved-state reference and
            // forget the latest capture (its file is kept). Settings made
            // after this are captured and restored as usual; a permanent
            // "ignore captures" marker would discard them at every Play.
            parameters.retain(|name, _| name != "stateId" && !name.starts_with("pluginParameter:"));
            if let Some(storage) = &self.storage {
                storage
                    .clear_plugin_node_state(session_id.as_str(), node_id.as_str())
                    .map_err(storage_error)?;
            }
        } else if let Some(storage) = &self.storage {
            let captured = storage
                .plugin_node_state(session_id.as_str(), node_id.as_str())
                .map_err(storage_error)?;
            let state_id = captured
                .as_deref()
                .or_else(|| node.parameters.get("stateId").and_then(Value::as_str));
            if let Some(state_id) = state_id {
                let asset = Self::load_plugin_state_for_node(storage, state_id, previous, &node)?;
                let root = storage.plugin_state_directory().ok_or_else(|| {
                    ControlError::InvalidRequest("plugin state storage is unavailable".into())
                })?;
                let id = format!(
                    "plugin-update-{}-{}",
                    &asset.sha256[..16],
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |duration| duration.as_nanos())
                );
                let state_path = audiorouter_plugin_host::write_state_asset(&root, &id, &asset)
                    .map_err(|error| {
                        ControlError::InvalidRequest(format!(
                            "Could not preserve plugin state: {error:?}"
                        ))
                    })?;
                if let Some(sliders) = Self::plugin_slider_snapshot(storage, state_id) {
                    std::fs::write(
                        plugin_slider_snapshot_path(&root, &id),
                        Value::Object(sliders).to_string(),
                    )
                    .map_err(|error| {
                        ControlError::InvalidRequest(format!(
                            "Could not preserve plugin slider snapshot: {error}"
                        ))
                    })?;
                }
                storage
                    .save_plugin_state(&audiorouter_storage::PluginStateRecord {
                        id: id.clone(),
                        plugin_id: plugin_state_identity(&node, &identity.sha256),
                        plugin_sha256: identity.sha256.clone(),
                        version: asset.version,
                        path: state_path.to_string_lossy().into_owned(),
                        state_sha256: asset.sha256,
                        size_bytes: asset.bytes.len() as u64,
                    })
                    .map_err(storage_error)?;
                parameters.insert("stateId".into(), json!(id));
                preserved = true;
            }
        }
        Ok(
            json!({"sessionId": session_id, "nodeId": node_id, "parameters": parameters, "previousFingerprint": previous, "statePreserved": preserved}),
        )
    }

    /// `plugins.resume`: the deliberate Retry after a plugin was silenced for
    /// passing a recording device's audio through unchanged. The target is
    /// already resolved (`resolve_node_target`).
    pub(crate) fn dispatch_plugins_resume(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("nodeId is required".into()))?;
        let field = |name: &str| {
            params
                .get(name)
                .and_then(Value::as_str)
                .map(EntityId::new)
                .ok_or_else(|| ControlError::InvalidRequest(format!("{name} is required")))
        };
        let (session_id, node_id) = (field("sessionId")?, field("nodeId")?);
        let resumed = self
            .plugin_live_bridge(&session_id, &node_id)?
            .resume_after_unchanged();
        Ok(json!({ "sessionId": session_id, "nodeId": node_id, "resumed": resumed }))
    }

    /// `plugins.programs`: the bounded VST2 program list of a playing plugin.
    pub(crate) fn dispatch_plugins_programs(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let (session_id, node_id) = Self::plugin_node_request(&params)?;
        let listing = self
            .plugin_live_bridge(&session_id, &node_id)?
            .programs()
            .map_err(|error| {
                ControlError::InvalidRequest(format!("plugin programs unavailable: {error}"))
            })?;
        Ok(
            json!({ "sessionId": session_id, "nodeId": node_id, "programs": listing.programs, "units": listing.units }),
        )
    }

    /// `plugins.selectProgram`: choose one bounded VST2 program.
    pub(crate) fn dispatch_plugins_select_program(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("nodeId is required".into()))?;
        let program = params
            .get("program")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .ok_or_else(|| {
                ControlError::InvalidRequest("program must be a non-negative index".into())
            })?;
        let (session_id, node_id) = Self::plugin_node_request(&Some(params))?;
        self.plugin_live_bridge(&session_id, &node_id)?
            .select_program(program)
            .map_err(|error| {
                ControlError::InvalidRequest(format!("plugin program selection failed: {error}"))
            })?;
        Ok(json!({ "sessionId": session_id, "nodeId": node_id, "program": program }))
    }

    /// `plugins.applyPreset`: import a bounded `.fxp`/`.fxb` from the plugin's
    /// own directory into a playing VST2 node.
    pub(crate) fn dispatch_plugins_apply_preset(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params =
            params.ok_or_else(|| ControlError::InvalidRequest("nodeId is required".into()))?;
        let preset_path = params
            .get("presetPath")
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from)
            .ok_or_else(|| ControlError::InvalidRequest("presetPath is required".into()))?;
        let (session_id, node_id) = Self::plugin_node_request(&Some(params))?;
        let plugin_path = self
            .get_session(&session_id)?
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .and_then(|node| node.parameters.get("path"))
            .and_then(Value::as_str)
            .map(std::path::PathBuf::from)
            .ok_or_else(|| {
                ControlError::InvalidRequest("nodeId is not a plugin with a path".into())
            })?;
        let plugin_directory = plugin_path
            .parent()
            .ok_or_else(|| ControlError::InvalidRequest("plugin path has no directory".into()))?
            .canonicalize()
            .map_err(|_| ControlError::InvalidRequest("plugin directory is unavailable".into()))?;
        let preset_path = preset_path.canonicalize().map_err(|_| {
            ControlError::InvalidRequest("presetPath does not name a readable file".into())
        })?;
        if preset_path.parent() != Some(plugin_directory.as_path()) {
            return Err(ControlError::InvalidRequest(
                "presetPath must be inside the plugin's own directory".into(),
            ));
        }
        let metadata = std::fs::metadata(&preset_path).map_err(|_| {
            ControlError::InvalidRequest("presetPath does not name a readable file".into())
        })?;
        if metadata.len() == 0
            || metadata.len() > audiorouter_plugin_host::vst2_preset::MAX_VST2_PRESET_BYTES as u64
        {
            return Err(ControlError::InvalidRequest(
                "preset file size is outside the accepted range".into(),
            ));
        }
        let bytes = std::fs::read(&preset_path)
            .map_err(|_| ControlError::InvalidRequest("preset file could not be read".into()))?;
        audiorouter_plugin_host::vst2_preset::parse(&bytes).map_err(|error| {
            ControlError::InvalidRequest(format!("preset file is invalid: {error}"))
        })?;
        self.plugin_live_bridge(&session_id, &node_id)?
            .apply_preset(&bytes)
            .map_err(|error| {
                ControlError::InvalidRequest(format!("plugin preset import failed: {error}"))
            })?;
        Ok(json!({ "sessionId": session_id, "nodeId": node_id, "presetPath": preset_path }))
    }

    /// The live runtime bridge of a plugin node in a playing route.
    pub(crate) fn plugin_bridge(
        &self,
        session_id: &EntityId,
        node_id: &EntityId,
    ) -> Result<Arc<audiorouter_plugin_host::PluginRuntimeBridge>, ControlError> {
        self.plugin_bridges
            .lock()
            .ok()
            .and_then(|bridges| {
                bridges
                    .get(&(session_id.clone(), node_id.clone()))
                    .and_then(std::sync::Weak::upgrade)
            })
            .ok_or_else(|| {
                ControlError::InvalidRequest(
                    "the plugin is available while its route is playing".into(),
                )
            })
    }

    /// The live multi-bus bridge of a node with an auxiliary input.
    #[cfg(windows)]
    pub(crate) fn sidechain_bridge(
        &self,
        session_id: &EntityId,
        node_id: &EntityId,
    ) -> Result<Arc<audiorouter_plugin_host::sidechain_bridge::SidechainRuntimeBridge>, ControlError>
    {
        self.sidechain_bridges
            .lock()
            .ok()
            .and_then(|bridges| {
                bridges
                    .get(&(session_id.clone(), node_id.clone()))
                    .and_then(std::sync::Weak::upgrade)
            })
            .ok_or_else(|| {
                ControlError::InvalidRequest(
                    "the plugin is available while its route is playing".into(),
                )
            })
    }

    /// Either kind of live plugin bridge, for control operations that are the
    /// same on both (state, editor, recovery, telemetry).
    pub(crate) fn plugin_live_bridge(
        &self,
        session_id: &EntityId,
        node_id: &EntityId,
    ) -> Result<LivePluginBridge, ControlError> {
        if let Ok(bridge) = self.plugin_bridge(session_id, node_id) {
            return Ok(LivePluginBridge::Standard(bridge));
        }
        #[cfg(windows)]
        if let Ok(bridge) = self.sidechain_bridge(session_id, node_id) {
            return Ok(LivePluginBridge::Sidechain(bridge));
        }
        Err(ControlError::InvalidRequest(
            "the plugin is available while its route is playing".into(),
        ))
    }

    /// Continuity counters, unchanged-audio verdict, silence policy state and
    /// failure reason of either bridge kind, for status telemetry.
    pub(crate) fn plugin_bridge_telemetry(
        &self,
        session_id: &EntityId,
        node_id: &EntityId,
    ) -> Option<(u32, u32, bool, bool, Option<String>)> {
        let bridge = self.plugin_live_bridge(session_id, node_id).ok()?;
        let (output_misses, input_drops) = bridge.continuity_counts();
        Some((
            output_misses,
            input_drops,
            bridge.passes_audio_unchanged(),
            bridge.silenced_for_unchanged_audio(),
            bridge.failure_reason(),
        ))
    }

    /// The slider values saved with a captured state, when it has them
    /// (captures from before 2026-10-22 do not).
    fn plugin_slider_snapshot(
        storage: &Storage,
        state_id: &str,
    ) -> Option<serde_json::Map<String, Value>> {
        let root = storage.plugin_state_directory()?;
        let path = plugin_slider_snapshot_path(&root, state_id);
        // Bounded independently from opaque state: up to 4096 numeric sliders.
        if std::fs::metadata(&path).ok()?.len() > 512 * 1024 {
            return None;
        }
        match serde_json::from_slice(&std::fs::read(path).ok()?).ok()? {
            Value::Object(values) => Some(values),
            _ => None,
        }
    }

    /// Read and verify a stored plugin state for the plugin binary it was
    /// captured from.
    #[cfg(test)]
    pub(crate) fn load_plugin_state_asset(
        storage: &Storage,
        state_id: &str,
        plugin_sha256: &str,
    ) -> Result<audiorouter_plugin_host::PluginStateAsset, ControlError> {
        Self::load_plugin_state_with_identity(storage, state_id, plugin_sha256, None)
    }

    fn load_plugin_state_for_node(
        storage: &Storage,
        state_id: &str,
        fingerprint: &str,
        node: &audiorouter_domain::Node,
    ) -> Result<audiorouter_plugin_host::PluginStateAsset, ControlError> {
        let identity = plugin_state_identity(node, fingerprint);
        Self::load_plugin_state_with_identity(storage, state_id, fingerprint, Some(&identity))
    }

    fn load_plugin_state_with_identity(
        storage: &Storage,
        state_id: &str,
        plugin_sha256: &str,
        identity: Option<&str>,
    ) -> Result<audiorouter_plugin_host::PluginStateAsset, ControlError> {
        let root = storage.plugin_state_directory().ok_or_else(|| {
            ControlError::InvalidRequest("plugin state storage is unavailable".into())
        })?;
        let record = storage
            .list_plugin_states(Some(identity.unwrap_or(plugin_sha256)))
            .map_err(storage_error)?
            .into_iter()
            .find(|record| record.id == state_id && record.plugin_sha256 == plugin_sha256)
            .ok_or_else(|| {
                ControlError::InvalidRequest(
                    "the saved plugin state is missing or belongs to a different plugin identity"
                        .into(),
                )
            })?;
        audiorouter_plugin_host::read_state_asset(
            &root,
            std::path::Path::new(&record.path),
            record.version,
            &record.state_sha256,
        )
        .map_err(|error| {
            ControlError::InvalidRequest(format!("saved plugin state is unreadable: {error:?}"))
        })
    }

    pub(crate) fn dispatch_plugins_scan(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        self.scan_plugins(params, false)
    }

    fn scan_plugins(&mut self, params: Option<Value>, retry: bool) -> Result<Value, ControlError> {
        let directory = params
            .as_ref()
            .and_then(|value| value.get("directory"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("directory is required".into()))?;
        let root = std::path::Path::new(directory);
        if !root.is_absolute() {
            return Err(ControlError::InvalidRequest(
                "directory path must be absolute".into(),
            ));
        }
        // The caller's spelling is kept unless the folder is reached through a
        // junction or link; then the resolved folder is the key and the grant.
        let resolved_root =
            audiorouter_plugin_host::resolve_scan_root(root).map_err(ControlError::PluginScan)?;
        let directory = if resolved_root == root {
            directory.to_owned()
        } else {
            resolved_root.to_string_lossy().into_owned()
        };
        let root = resolved_root.as_path();
        let shell_path = params
            .as_ref()
            .and_then(|value| value["shellPath"].as_str());
        let shell_candidate = shell_path.map(std::path::Path::new);
        // Keep exact VST2 shell selections from a prior explicit enumeration
        // for the same binary, and skip quarantined discovery until Retry.
        let mut quarantine = HashMap::new();
        let mut shell_effects = HashMap::new();
        for (_, inventory) in self.plugin_inventory_latest_first() {
            for entry in inventory["entries"].as_array().into_iter().flatten() {
                let identity = &entry["identity"];
                let (Some(path), Some(hash)) =
                    (identity["binaryPath"].as_str(), identity["sha256"].as_str())
                else {
                    continue;
                };
                let key = (path.to_owned(), hash.to_owned());
                if identity.get("role").is_some() {
                    quarantine
                        .entry(key.clone())
                        .or_insert_with(|| entry["errorCode"] == "roleDiscoveryQuarantined");
                }
                if identity["shellEffects"]
                    .as_array()
                    .is_some_and(|effects| !effects.is_empty())
                {
                    shell_effects
                        .entry(key)
                        .or_insert_with(|| identity["shellEffects"].clone());
                }
            }
        }
        let (entries, mut roles) = self.while_servicing_audio(|| {
            use audiorouter_plugin_host::{ScanControl, LIBRARY_SCAN_DEADLINE};
            let mut roles = HashMap::new();
            let library_deadline = Instant::now() + LIBRARY_SCAN_DEADLINE;
            let budget = ScanControl::with_deadline(library_deadline);
            let entries = audiorouter_plugin_host::scan_directory_with_probe(
                root,
                &budget,
                |entry, root, budget| {
                    let Some(identity) = entry.identity.as_ref() else { return };
                    if identity.compatibility() == PluginCompatibility::UnsupportedFormat {
                        return;
                    }
                    // A named shell action authorizes only that exact load.
                    // Other binaries keep their previous discovery in this case.
                    if shell_candidate.is_some_and(|path| entry.path != path) {
                        return;
                    }
                    let enumerate_shell = shell_candidate.is_some()
                        && identity.format == PluginFormat::Vst2;
                    if shell_candidate.is_some() && !enumerate_shell {
                        return;
                    }
                    let key = (identity.binary_path.to_string_lossy().into_owned(), identity.sha256.clone());
                    let result = if quarantine.get(&key) == Some(&true) && !retry {
                        Err(("roleDiscoveryQuarantined", "Plugin discovery was stopped after a worker crash or timeout. Fix the plugin, then choose Retry scan.".into()))
                    } else {
                        discover_scan_role(identity, root, enumerate_shell, budget, library_deadline)
                    };
                    roles.insert(entry.path.clone(), result);
                },
            )?;
            Ok::<_, audiorouter_plugin_host::ScanError>((entries, roles))
        }).map_err(ControlError::PluginScan)?;
        if let Some(path) = shell_path {
            let entry = entries
                .iter()
                .find(|entry| entry.path == std::path::Path::new(path));
            if !entry
                .and_then(|entry| entry.identity.as_ref())
                .is_some_and(|identity| identity.format == PluginFormat::Vst2)
            {
                return Err(ControlError::InvalidRequest(
                    "shellPath must name a VST2 binary in this scan".into(),
                ));
            }
        }
        let mut cached_entries = HashMap::new();
        if shell_candidate.is_some() {
            for (_, inventory) in self.plugin_inventory_latest_first() {
                for entry in inventory["entries"].as_array().into_iter().flatten() {
                    for path in [
                        entry["path"].as_str(),
                        entry["identity"]["binaryPath"].as_str(),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        cached_entries
                            .entry(normalized_scan_path(path))
                            .or_insert(entry);
                    }
                }
            }
        }
        let prior_entries: HashMap<_, _> = self
            .plugin_inventories
            .get(&directory)
            .and_then(|inventory| inventory["entries"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                Some((
                    std::path::Path::new(entry["path"].as_str()?),
                    &entry["identity"],
                ))
            })
            .collect();
        let result_entries = entries
            .into_iter()
            .map(|entry| {
                let explicitly_requested = shell_candidate.is_some_and(|path| entry.path == path);
                if !explicitly_requested {
                    if let Some(identity) = entry.identity.as_ref() {
                        let cached = cached_entries
                            .get(&normalized_scan_path(&entry.path.to_string_lossy()))
                            .or_else(|| {
                                cached_entries.get(&normalized_scan_path(
                                    &identity.binary_path.to_string_lossy(),
                                ))
                            });
                        if let Some(cached) = cached.filter(|cached| {
                            cached["identity"]["sha256"].as_str() == Some(identity.sha256.as_str())
                        }) {
                            let mut cached = (*cached).clone();
                            cached["path"] = json!(entry.path);
                            return cached;
                        }
                    }
                }
                let discovery = roles.remove(&entry.path);
                let prior = prior_entries.get(entry.path.as_path()).copied();
                scan_entry_result(
                    entry,
                    discovery,
                    &shell_effects,
                    explicitly_requested,
                    prior,
                )
            })
            .collect::<Vec<_>>();
        let result = json!({
            "directory": directory,
            "entries": result_entries,
        });
        self.remember_plugin_inventory(directory.to_owned(), result.clone())?;
        Ok(result)
    }

    pub(crate) fn dispatch_plugins_list(
        &self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let directory = params
            .as_ref()
            .and_then(|value| value.get("directory"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("directory is required".into()))?;
        if !std::path::Path::new(directory).is_absolute() {
            return Err(ControlError::InvalidRequest(
                "directory path must be absolute".into(),
            ));
        }
        // A scan of a folder reached through a junction is remembered under
        // the resolved folder; accept the spelling the caller scanned with.
        let resolved = audiorouter_plugin_host::resolve_scan_root(std::path::Path::new(directory))
            .ok()
            .map(|path| path.to_string_lossy().into_owned());
        Ok(self
            .plugin_inventories
            .get(directory)
            .or_else(|| {
                resolved
                    .as_deref()
                    .and_then(|key| self.plugin_inventories.get(key))
            })
            .cloned()
            .unwrap_or_else(|| json!({ "directory": directory, "entries": [] })))
    }
}

fn scan_entry_result(
    entry: audiorouter_plugin_host::ScanEntry,
    discovery: Option<ScanRoleResult>,
    shell_effects: &HashMap<(String, String), Value>,
    explicitly_requested: bool,
    prior_identity: Option<&Value>,
) -> Value {
    // A partial scan supersedes the add verdict but must not erase the last
    // exact attestation for an existing route. The worker rechecks the hash
    // before any load, and this row cannot authorize a newly added node.
    if entry.error == Some(audiorouter_plugin_host::InspectionError::DeadlineExceeded) {
        if let Some(prior) = prior_identity.filter(|identity| identity.is_object()) {
            let mut identity = prior.clone();
            identity["role"] = json!("unknown");
            identity["instrument"] = json!(false);
            identity["classes"] = json!([]);
            if identity["format"] != "vst2" {
                identity["classIds"] = json!([]);
            }
            return json!({"path": entry.path, "identity": identity, "errorCode": "deadlineExceeded",
                "error": "The folder scan ran out of time before checking this plugin. Scan its folder separately."});
        }
    }
    let failure = discovery.as_ref().and_then(|result| result.as_ref().err());
    let identity = entry.identity.map(|identity| {
        let mut classes = &[][..];
        let mut effects = Vec::new();
        let role = match discovery.as_ref().and_then(|result| result.as_ref().ok()) {
            Some(PluginRoleDiscovery::Vst3 {
                classes: discovered,
            }) => {
                classes = discovered;
                match (
                    classes
                        .iter()
                        .any(|class| class.role == PluginRole::Instrument),
                    classes.iter().any(|class| class.role == PluginRole::Effect),
                ) {
                    (true, true) => "mixed",
                    (true, false) => "instrument",
                    (false, true) => "effect",
                    (false, false) => "unknown",
                }
            }
            Some(PluginRoleDiscovery::Vst2 {
                role: PluginRole::Effect,
            }) => "effect",
            Some(PluginRoleDiscovery::Vst2 {
                role: PluginRole::Instrument,
            }) => "instrument",
            Some(PluginRoleDiscovery::Vst2Shell { plugins }) => {
                effects = if explicitly_requested {
                    plugins
                        .iter()
                        .map(|p| json!({"id": format!("{:08X}", p.id), "name": p.name}))
                        .collect()
                } else {
                    let key = (
                        identity.binary_path.to_string_lossy().into_owned(),
                        identity.sha256.clone(),
                    );
                    shell_effects
                        .get(&key)
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                };
                "vst2Shell"
            }
            None => "unknown",
        };
        let class_ids = classes
            .iter()
            .map(|class| class.id.as_str())
            .chain(effects.iter().filter_map(|effect| effect["id"].as_str()))
            .collect::<Vec<_>>();
        json!({
            "path": identity.path,
            "binaryPath": identity.binary_path,
            "format": match identity.format {
                PluginFormat::Vst3 => "vst3",
                PluginFormat::Vst2 => "vst2",
                PluginFormat::Unknown => "unknown",
            },
            "architecture": match identity.architecture {
                audiorouter_plugin_host::PeArchitecture::X64 => "x64",
                audiorouter_plugin_host::PeArchitecture::X86 => "x86",
                audiorouter_plugin_host::PeArchitecture::Arm64 => "arm64",
                audiorouter_plugin_host::PeArchitecture::Unknown => "unknown",
            },
            "fileBytes": identity.file_bytes,
            "sha256": identity.sha256,
            "vendor": identity.metadata.vendor,
            "version": identity.metadata.version,
            "classIds": class_ids,
            "classes": classes,
            "shellEffects": effects,
            "compatibility": match identity.compatibility() {
                PluginCompatibility::SupportedVst3X64 => "supportedVst3X64",
                PluginCompatibility::SupportedVst2X64Gated => "supportedVst2X64Gated",
                PluginCompatibility::SupportedVst3X86 => "supportedVst3X86",
                PluginCompatibility::SupportedVst2X86 => "supportedVst2X86",
                PluginCompatibility::UnsupportedFormat => "unsupportedFormat",
            },
            "instrument": role == "instrument",
            "role": role,
        })
    });
    json!({
        "path": entry.path,
        "identity": identity,
        "error": failure.map(|(_, message)| message.clone()).or_else(|| entry.error.as_ref().map(|error| format!("{error:?}"))),
        "errorCode": failure.map(|(code, _)| *code).or_else(|| entry.error.as_ref().map(|error| error.code()))
    })
}

impl ControlPlane {
    pub(crate) fn dispatch_plugins_retry(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let params = params.unwrap_or_else(|| json!({}));
        let directory = params
            .get("directory")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("directory is required".into()))?;
        let key = params
            .get("idempotencyKey")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("idempotencyKey is required".into()))?;
        let scoped_key = self.scoped_idempotency_key("plugins.retry", key);
        let hash = Self::request_hash(&json!({ "directory": directory }));
        if let Some(result) = self.lookup_idempotent_result(&scoped_key, &hash)? {
            return Ok(result);
        }
        let result = self.scan_plugins(Some(json!({ "directory": directory })), true)?;
        self.journal_idempotent_result(&scoped_key, "plugins.retry", &hash, &result)?;
        Ok(result)
    }

    pub(crate) fn dispatch_plugins_inspect(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let path = params
            .as_ref()
            .and_then(|value| value.get("path"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("path is required".into()))?;
        let candidate = std::path::Path::new(path);
        if !candidate.is_absolute() {
            return Err(ControlError::InvalidRequest("path must be absolute".into()));
        }
        let root = candidate.parent().ok_or_else(|| {
            ControlError::InvalidRequest("path must have a parent directory".into())
        })?;
        let roots = [root.to_path_buf()];
        let inspected = self
            .while_servicing_audio(|| audiorouter_plugin_host::inspect_binary(candidate, &roots));
        let result = match inspected {
            Ok(identity) => json!({
                "path": path,
                "identity": {
                    "path": identity.path,
                    "binaryPath": identity.binary_path,
                    "format": match identity.format {
                        audiorouter_plugin_host::PluginFormat::Vst3 => "vst3",
                        audiorouter_plugin_host::PluginFormat::Vst2 => "vst2",
                        audiorouter_plugin_host::PluginFormat::Unknown => "unknown",
                    },
                    "architecture": match identity.architecture {
                        audiorouter_plugin_host::PeArchitecture::X64 => "x64",
                        audiorouter_plugin_host::PeArchitecture::X86 => "x86",
                        audiorouter_plugin_host::PeArchitecture::Arm64 => "arm64",
                        audiorouter_plugin_host::PeArchitecture::Unknown => "unknown",
                    },
                    "fileBytes": identity.file_bytes,
                    "sha256": identity.sha256,
                    "vendor": identity.metadata.vendor,
                    "version": identity.metadata.version,
                    "classIds": identity.metadata.class_ids,
                    "compatibility": match identity.compatibility() {
                        audiorouter_plugin_host::PluginCompatibility::SupportedVst3X64 => "supportedVst3X64",
                        audiorouter_plugin_host::PluginCompatibility::SupportedVst2X64Gated => "supportedVst2X64Gated",
                        audiorouter_plugin_host::PluginCompatibility::SupportedVst3X86 => "supportedVst3X86",
                        audiorouter_plugin_host::PluginCompatibility::SupportedVst2X86 => "supportedVst2X86",
                        audiorouter_plugin_host::PluginCompatibility::UnsupportedFormat => "unsupportedFormat",
                    },
                    "instrument": identity.is_instrument()
                },
                "error": null,
                "errorCode": null
            }),
            Err(error) => json!({
                "path": path,
                "identity": null,
                "error": format!("{error:?}"),
                "errorCode": error.code()
            }),
        };
        Ok(result)
    }

    pub(crate) fn scanned_plugin_identity(
        &self,
        path: &str,
    ) -> Result<(audiorouter_plugin_host::PluginIdentity, std::path::PathBuf), ControlError> {
        let (root, fingerprint, scanned_path, classes) = self
            .latest_plugin_inventory(path)
            .and_then(|(entry, root)| {
                Some((
                    root,
                    entry["identity"]["sha256"].as_str()?,
                    entry["path"].as_str()?,
                    entry["identity"]["classIds"].as_array(),
                ))
            })
            .ok_or_else(|| {
                ControlError::InvalidRequest(
                    "plugin parameters require a current explicit scan result".into(),
                )
            })?;
        let root = std::path::PathBuf::from(root);
        // Re-inspect using the path exactly as scanned under its root.
        let mut identity = audiorouter_plugin_host::inspect_binary(
            std::path::Path::new(scanned_path),
            std::slice::from_ref(&root),
        )
        .map_err(|error| {
            ControlError::InvalidRequest(format!("plugin revalidation failed: {error:?}"))
        })?;
        if identity.sha256 != fingerprint {
            return Err(ControlError::InvalidRequest(
                "plugin fingerprint changed since scan".into(),
            ));
        }
        if identity.format == PluginFormat::Vst2 {
            identity.metadata.class_ids = classes
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
        // Effects and instruments are both hostable; each tool checks the
        // kind where it adds the plugin (`validate_plugin_placeholders`)
        // and the worker refuses the wrong role with its own reason.
        if identity.compatibility()
            == audiorouter_plugin_host::PluginCompatibility::UnsupportedFormat
        {
            return Err(ControlError::InvalidRequest(
                "plugin format or architecture is unsupported".into(),
            ));
        }
        Ok((identity, root))
    }

    pub(crate) fn plugin_node_request(
        params: &Option<Value>,
    ) -> Result<(EntityId, EntityId), ControlError> {
        let text = |name: &str| {
            params
                .as_ref()
                .and_then(|params| params.get(name))
                .and_then(Value::as_str)
                .filter(|value| {
                    !value.is_empty() && value.len() <= audiorouter_domain::MAX_ENTITY_ID_BYTES
                })
                .map(EntityId::new)
                .ok_or_else(|| ControlError::InvalidRequest(format!("{name} is required")))
        };
        Ok((text("sessionId")?, text("nodeId")?))
    }

    /// Capture a playing plugin's state from its processing instance and
    /// store it (PLUG-04: versioned, size-limited, hashed). The caller sets
    /// the returned `stateId` on the node so the next start restores it.
    pub(crate) fn dispatch_plugins_save_state(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let (session_id, node_id) = Self::plugin_node_request(&params)?;
        let (state_id, size_bytes) = self.capture_plugin_state(&session_id, &node_id, false)?;
        Ok(
            json!({ "sessionId": session_id, "nodeId": node_id, "stateId": state_id, "sizeBytes": size_bytes }),
        )
    }

    /// Capture every playing plugin of a session (before Stop) so the next
    /// Play restores what the user set in the plugins' editors. Best effort:
    /// a plugin that cannot report its state keeps its previous capture.
    pub(crate) fn capture_playing_plugin_states(&mut self, session_id: &EntityId) {
        let nodes = self
            .plugin_bridges
            .lock()
            .map(|bridges| {
                bridges
                    .iter()
                    .filter(|((session, _), bridge)| {
                        session == session_id && bridge.strong_count() > 0
                    })
                    .map(|((_, node), _)| node.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        #[cfg(windows)]
        let nodes = {
            let mut nodes = nodes;
            if let Ok(bridges) = self.sidechain_bridges.lock() {
                nodes.extend(
                    bridges
                        .iter()
                        .filter(|((session, _), bridge)| {
                            session == session_id && bridge.strong_count() > 0
                        })
                        .map(|((_, node), _)| node.clone()),
                );
            }
            nodes.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
            nodes.dedup();
            nodes
        };
        for node_id in nodes {
            if let Err(error) = self.capture_plugin_state(session_id, &node_id, true) {
                eprintln!(
                    "AudioRouter plugin state capture skipped for {}: {error:?}",
                    node_id.as_str()
                );
            }
        }
    }

    /// Store a playing plugin's current state (PLUG-04: versioned,
    /// size-limited, hashed) and record it as the node's latest state, which
    /// the next Play restores. An `automatic` capture replaces the node's
    /// previous automatic capture so they never accumulate; states from an
    /// explicit Save state are kept.
    pub(crate) fn capture_plugin_state(
        &mut self,
        session_id: &EntityId,
        node_id: &EntityId,
        automatic: bool,
    ) -> Result<(String, usize), ControlError> {
        let (session_id, node_id) = (session_id.clone(), node_id.clone());
        let (fingerprint, state_identity, sliders) = self
            .get_session(&session_id)?
            .nodes
            .iter()
            .find(|node| node.id == node_id && audiorouter_engine::hosts_plugin_worker(node.kind))
            .and_then(|node| {
                let fingerprint = node
                    .parameters
                    .get("fingerprint")
                    .and_then(Value::as_str)?
                    .to_owned();
                Some((
                    fingerprint.clone(),
                    plugin_state_identity(node, &fingerprint),
                    plugin_slider_values(&node.parameters),
                ))
            })
            .ok_or_else(|| {
                ControlError::InvalidRequest("nodeId is not a plugin node in this session".into())
            })?;
        let asset = self
            .plugin_live_bridge(&session_id, &node_id)?
            .save_state()
            .map_err(|error| {
                ControlError::InvalidRequest(format!("plugin state capture failed: {error}"))
            })?;
        let storage = self.storage.as_ref().ok_or_else(|| {
            ControlError::InvalidRequest("plugin state storage is unavailable".into())
        })?;
        let root = storage.plugin_state_directory().ok_or_else(|| {
            ControlError::InvalidRequest("plugin state storage is unavailable".into())
        })?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let prefix = if automatic {
            AUTOMATIC_PLUGIN_STATE_PREFIX
        } else {
            "plugin-state-"
        };
        let state_id = format!("{prefix}{}-{nanos}", &asset.sha256[..16]);
        let path = audiorouter_plugin_host::write_state_asset(&root, &state_id, &asset).map_err(
            |error| ControlError::InvalidRequest(format!("plugin state write failed: {error:?}")),
        )?;
        // The slider values this state already contains. At the next Play
        // only sliders moved since then are applied over it, so a change made
        // in the plugin's own window is not undone by an older slider value.
        if let Err(error) = std::fs::write(
            plugin_slider_snapshot_path(&root, &state_id),
            Value::Object(sliders).to_string(),
        ) {
            eprintln!("AudioRouter plugin slider snapshot write failed: {error}");
        }
        storage
            .save_plugin_state(&audiorouter_storage::PluginStateRecord {
                id: state_id.clone(),
                plugin_id: state_identity,
                plugin_sha256: fingerprint,
                version: asset.version,
                path: path.to_string_lossy().into_owned(),
                state_sha256: asset.sha256.clone(),
                size_bytes: asset.bytes.len() as u64,
            })
            .map_err(storage_error)?;
        let replaced = storage
            .set_plugin_node_state(session_id.as_str(), node_id.as_str(), &state_id)
            .map_err(storage_error)?;
        // Drop the automatic capture this one replaces, unless another node
        // (for example a duplicated session) still restores it.
        if let Some(previous) = replaced {
            self.cleanup_automatic_plugin_states(&[previous]);
        }
        Ok((state_id, asset.bytes.len()))
    }

    pub(crate) fn session_plugin_state_candidates(
        &self,
        session_id: &EntityId,
    ) -> Result<Vec<String>, ControlError> {
        let mut states = self
            .storage
            .as_ref()
            .map(|storage| storage.plugin_node_states(session_id.as_str()))
            .transpose()
            .map_err(storage_error)?
            .unwrap_or_default()
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>();
        let history = self.store.history(session_id, MAX_GRAPH_HISTORY_ITEMS);
        for saved in self
            .store
            .session(session_id)
            .cloned()
            .into_iter()
            .chain(history)
        {
            for node in saved.nodes {
                if let Some(id) = node.parameters.get("stateId").and_then(Value::as_str) {
                    states.push(id.to_owned());
                }
            }
        }
        states.sort_unstable();
        states.dedup();
        Ok(states)
    }

    /// Reclaim only backend-owned captures after their references disappear.
    /// Explicit library states and unverifiable quarantined graphs are kept.
    /// File failures retain the metadata rather than losing the cleanup record.
    pub(crate) fn cleanup_automatic_plugin_states(&self, candidates: &[String]) {
        if !self.quarantined_sessions.is_empty()
            || !candidates
                .iter()
                .any(|id| id.starts_with(AUTOMATIC_PLUGIN_STATE_PREFIX))
        {
            return;
        }
        let Some(storage) = &self.storage else {
            return;
        };
        let Ok(records) = storage.list_plugin_states(None) else {
            return;
        };
        let Some(root) = storage.plugin_state_directory() else {
            return;
        };
        let Some(parent) = storage
            .session_inventory_path()
            .and_then(std::path::Path::parent)
        else {
            return;
        };
        let (Ok(root), Ok(parent)) = (root.canonicalize(), parent.canonicalize()) else {
            return;
        };
        if root != parent.join("plugin-states") {
            return;
        }
        let mut protected = std::collections::HashSet::new();
        for session in self.store.sessions(audiorouter_domain::MAX_SESSIONS_GLOBAL) {
            let history = self.store.history(&session.id, MAX_GRAPH_HISTORY_ITEMS);
            for saved in std::iter::once(session).chain(history) {
                for node in saved.nodes {
                    if let Some(id) = node.parameters.get("stateId").and_then(Value::as_str) {
                        protected.insert(id.to_owned());
                    }
                }
            }
        }
        let remove = |path: std::path::PathBuf| match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        };
        for record in records {
            let id = &record.id;
            if !candidates.contains(id)
                || !id.starts_with(AUTOMATIC_PLUGIN_STATE_PREFIX)
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                || protected.contains(id)
                || !matches!(storage.plugin_node_state_in_use(id), Ok(false))
            {
                continue;
            }
            // Derive names inside the owned directory; never follow a stored
            // arbitrary path when deleting an automatic capture.
            if remove(root.join(format!("{id}.bin")))
                && remove(plugin_slider_snapshot_path(&root, id))
            {
                let _ = storage.remove_plugin_state(id);
            }
        }
    }

    /// Open or close a playing plugin's native editor. The parent window must
    /// exist and belong to `ownerProcessId` (the worker checks it again).
    pub(crate) fn dispatch_plugins_editor(
        &mut self,
        params: Option<Value>,
        open: bool,
    ) -> Result<Value, ControlError> {
        let (session_id, node_id) = Self::plugin_node_request(&params)?;
        let started_here = open && self.plugin_live_bridge(&session_id, &node_id).is_err();
        if started_here {
            // Stopped session: start only this plugin, without audio.
            let session = self.get_session(&session_id)?.clone();
            self.start_editor_only_plugin(&session, &node_id)?;
        }
        let bridge = self.plugin_live_bridge(&session_id, &node_id)?;
        // A worker started only for this editor must not outlive a failed open.
        let release_if_started_here = |plane: &Self| {
            if started_here {
                if let Ok(mut held) = plane.editor_only_plugins.lock() {
                    held.remove(&(session_id.clone(), node_id.clone()));
                }
            }
        };
        if open {
            let number = |name: &str| {
                params
                    .as_ref()
                    .and_then(|params| params.get(name))
                    .and_then(Value::as_u64)
                    .filter(|value| *value > 0)
            };
            let (Some(parent_window), Some(owner_process_id)) = (
                number("parentWindow"),
                number("ownerProcessId").and_then(|value| u32::try_from(value).ok()),
            ) else {
                drop(bridge);
                release_if_started_here(self);
                return Err(ControlError::InvalidRequest(
                    "parentWindow and ownerProcessId are required".into(),
                ));
            };
            let authorization = editor_authorization_issuer()
                .issue(parent_window, owner_process_id)
                .map_err(|error| {
                    ControlError::InvalidRequest(format!("editor authorization failed: {error:?}"))
                })?;
            let opened = bridge.open_editor(authorization);
            drop(bridge);
            if opened.is_err() {
                release_if_started_here(self);
            }
            opened.map_err(|error| {
                ControlError::InvalidRequest(if error.contains("editorUnavailable") || error.contains("UnsupportedFeature") {
                    "this plugin has no editor window AudioRouter can open; use its parameters in Properties".into()
                } else {
                    format!("plugin editor failed to open: {error}")
                })
            })?;
        } else {
            bridge.close_editor().map_err(|error| {
                ControlError::InvalidRequest(format!("plugin editor failed to close: {error}"))
            })?;
            drop(bridge);
            // Keep what the user set in the editor for the next Play.
            if let Err(error) = self.capture_plugin_state(&session_id, &node_id, true) {
                eprintln!("AudioRouter plugin state capture after editor close failed: {error:?}");
            }
            // A worker started only for this editor ends with it.
            if let Ok(mut held) = self.editor_only_plugins.lock() {
                held.remove(&(session_id.clone(), node_id.clone()));
            }
        }
        Ok(
            json!({ "sessionId": session_id, "nodeId": node_id, "state": if open { "open" } else { "closed" } }),
        )
    }

    pub(crate) fn dispatch_plugins_parameters(
        &self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let path = params
            .as_ref()
            .and_then(|value| value.get("path"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("path is required".into()))?;
        let (mut identity, root) = self.scanned_plugin_identity(path)?;
        if let Some(class_id) = params
            .as_ref()
            .and_then(|value| value.get("classId"))
            .and_then(Value::as_str)
            .filter(|id| *id != "default")
        {
            if identity.format == PluginFormat::Vst3 {
                // Verification of the exact CID belongs to the loaded factory.
                // Without this override we preserve the same legacy default as
                // playback and bus discovery (the first sidecar CID, if any).
                identity.metadata.class_ids = vec![class_id.to_owned()];
            } else {
                let index = identity
                    .metadata
                    .class_ids
                    .iter()
                    .position(|id| id.eq_ignore_ascii_case(class_id))
                    .ok_or_else(|| {
                        ControlError::InvalidRequest(
                            "classId is not a listed VST2 shell effect".into(),
                        )
                    })?;
                identity.metadata.class_ids.swap(0, index);
            }
        } else if identity.format == audiorouter_plugin_host::PluginFormat::Vst2
            && !identity.metadata.class_ids.is_empty()
        {
            return Err(ControlError::InvalidRequest(
                "select an exact VST2 shell effect".into(),
            ));
        }
        let executable = require_plugin_worker(PluginWorkerKind::for_identity(
            identity.format,
            identity.architecture,
        ))?;
        let as_instrument = params
            .as_ref()
            .and_then(|value| value.get("instrument"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let worker = if as_instrument {
            audiorouter_plugin_host::SupervisedWorkerProcess::spawn_instrument_verified(
                &executable,
                &identity,
                std::slice::from_ref(&root),
                2,
                48_000,
                Instant::now(),
            )
        } else if identity.format == audiorouter_plugin_host::PluginFormat::Vst3 {
            #[cfg(windows)]
            {
                audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
                    &executable,
                    &identity,
                    std::slice::from_ref(&root),
                    1,
                    48_000,
                    Instant::now(),
                )
            }
            #[cfg(not(windows))]
            {
                return Err(ControlError::InvalidRequest(
                    "VST3 parameter discovery requires Windows".into(),
                ));
            }
        } else {
            audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_with_sample_rate(
                &executable,
                &identity,
                std::slice::from_ref(&root),
                1,
                48_000,
                Instant::now(),
            )
        }
        .map_err(|error| {
            let message = format!("plugin worker launch failed: {error:?}");
            ControlError::InvalidRequest(message)
        })?;
        let mut worker = worker;
        let parameters = worker
            .describe_parameters(Instant::now())
            .map_err(|error| {
                ControlError::InvalidRequest(format!(
                    "plugin parameter discovery failed: {error:?}"
                ))
            })?;
        let _ = worker.shutdown_with_timeout(Duration::from_secs(2));
        Ok(json!({
            "path": path,
            "sha256": identity.sha256,
            "format": match identity.format {
                audiorouter_plugin_host::PluginFormat::Vst2 => "vst2",
                audiorouter_plugin_host::PluginFormat::Vst3 => "vst3",
                audiorouter_plugin_host::PluginFormat::Unknown => "unknown",
            },
            "parameters": parameters.into_iter().map(|parameter| json!({
                "parameterId": parameter.parameter_id,
                "title": parameter.title,
                "defaultValue": parameter.default_value,
                "minimum": parameter.minimum,
                "maximum": parameter.maximum,
            })).collect::<Vec<_>>()
        }))
    }

    /// `plugins.buses`: the exact input/output buses a scanned plugin reports,
    /// including a declared auxiliary input. Discovery only; it never changes
    /// a graph or starts audio.
    pub(crate) fn dispatch_plugins_buses(
        &self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let path = params
            .as_ref()
            .and_then(|value| value.get("path"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ControlError::InvalidRequest("path is required".into()))?;
        let (mut identity, root) = self.scanned_plugin_identity(path)?;
        if let Some(class_id) = params
            .as_ref()
            .and_then(|value| value.get("classId"))
            .and_then(Value::as_str)
            .filter(|id| *id != "default")
        {
            // Optional module metadata can omit a class. Forward the explicit ID
            // to the verified worker, which must accept it or refuse; never
            // substitute another class.
            if let Some(index) = identity
                .metadata
                .class_ids
                .iter()
                .position(|id| vst3_class_ids_match(id, class_id))
            {
                identity.metadata.class_ids.swap(0, index);
            } else {
                identity.metadata.class_ids = vec![class_id.to_owned()];
            }
        }
        let executable = require_plugin_worker(PluginWorkerKind::for_identity(
            identity.format,
            identity.architecture,
        ))?;
        let mut worker = if identity.format == audiorouter_plugin_host::PluginFormat::Vst3 {
            #[cfg(windows)]
            {
                audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
                    &executable,
                    &identity,
                    std::slice::from_ref(&root),
                    2,
                    48_000,
                    Instant::now(),
                )
            }
            #[cfg(not(windows))]
            {
                return Err(ControlError::InvalidRequest(
                    "VST3 bus discovery requires Windows".into(),
                ));
            }
        } else {
            audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_with_sample_rate(
                &executable,
                &identity,
                std::slice::from_ref(&root),
                2,
                48_000,
                Instant::now(),
            )
        }
        .map_err(|error| {
            ControlError::InvalidRequest(format!("plugin worker launch failed: {error:?}"))
        })?;
        let buses = worker.describe_buses(Instant::now()).map_err(|error| {
            ControlError::InvalidRequest(format!("plugin bus discovery failed: {error:?}"))
        })?;
        let _ = worker.shutdown_with_timeout(Duration::from_secs(2));
        Ok(json!({
            "path": path,
            "sha256": identity.sha256,
            "format": match identity.format {
                audiorouter_plugin_host::PluginFormat::Vst2 => "vst2",
                audiorouter_plugin_host::PluginFormat::Vst3 => "vst3",
                audiorouter_plugin_host::PluginFormat::Unknown => "unknown",
            },
            "buses": buses,
        }))
    }

    /// `plugins.removeSidechainPort`: take the named `sidechain` port off a
    /// plugin node. Refused while a connection uses it, so no edge is ever
    /// dropped silently; one reversible graph commit.
    pub(crate) fn dispatch_plugins_remove_sidechain_port(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let (session_id, node_id) = Self::plugin_node_request(&params)?;
        self.ensure_session_loaded(&session_id)?;
        let session = self.get_session(&session_id)?.clone();
        let mut candidate = session.clone();
        let node = candidate
            .nodes
            .iter_mut()
            .find(|node| node.id == node_id)
            .ok_or_else(|| ControlError::InvalidRequest("plugin node was not found".into()))?;
        if node.kind != NodeKind::Plugin || node.plugin_sidechain_port().is_none() {
            return Err(ControlError::InvalidRequest(format!(
                "\"{}\" has no sidechain port to remove",
                node.name
            )));
        }
        let name = node.name.clone();
        node.ports.retain(|port| port.name != "sidechain");
        if session
            .edges
            .iter()
            .any(|edge| edge.destination_node == node_id && edge.destination_port == "sidechain")
        {
            return Err(ControlError::InvalidRequest(format!(
                "\"{name}\" still has a connection into its sidechain port; disconnect it first"
            )));
        }
        let plan = self.plan_graph(&session_id, session.revision, candidate)?;
        let key = format!("plugins.removeSidechainPort:{}", plan.as_str());
        let commit = self.commit_graph_scoped(&plan, session.revision, &key, &key, None)?;
        Ok(json!({
            "sessionId": session_id,
            "nodeId": node_id,
            "removed": true,
            "revision": commit.get("revision").cloned().unwrap_or(Value::Null),
            "activation": commit.get("activation").cloned().unwrap_or(Value::Null),
        }))
    }

    /// `plugins.addSidechainPort`: give a plugin node its declared auxiliary
    /// input as the named `sidechain` port. The binding comes from the live,
    /// identity-checked worker, never from request JSON; the edit is one
    /// reversible graph commit. No Mixer is created and no edge is added.
    pub(crate) fn dispatch_plugins_add_sidechain_port(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let (session_id, node_id) = Self::plugin_node_request(&params)?;
        self.ensure_session_loaded(&session_id)?;
        let session = self.get_session(&session_id)?.clone();
        let node = session
            .nodes
            .iter()
            .find(|node| node.id == node_id)
            .ok_or_else(|| ControlError::InvalidRequest("plugin node was not found".into()))?;
        let name = node.name.clone();
        let refuse = |message: &str| {
            ControlError::InvalidRequest(format!(
                "\"{name}\" cannot get a sidechain port: {message}"
            ))
        };
        if node.kind != NodeKind::Plugin {
            return Err(refuse("only a plugin node can have one"));
        }
        let selected_class = node
            .parameters
            .get("classId")
            .and_then(Value::as_str)
            .filter(|id| *id != "default");
        use audiorouter_plugin_host::PluginFormat;
        let (format, class_id) = match node.parameters.get("format").and_then(Value::as_str) {
            Some("vst3") => (
                PluginFormat::Vst3,
                Some(selected_class.ok_or_else(|| refuse("select the exact VST3 class first"))?),
            ),
            Some("vst2") if selected_class.is_none() => (PluginFormat::Vst2, None),
            Some("vst2") => {
                return Err(refuse(
                    "VST2 shell effects are unavailable for sidechain routing",
                ))
            }
            _ => return Err(refuse("select a VST2 or VST3 effect first")),
        };
        let path = node
            .parameters
            .get("path")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| refuse("the node has no plugin binary"))?
            .to_owned();
        let main_channels = node
            .ports
            .iter()
            .find(|port| {
                port.direction == audiorouter_domain::PortDirection::Input
                    && port.name != "sidechain"
            })
            .map(|port| u16::from(port.channels))
            .ok_or_else(|| refuse("it has no main input"))?;
        #[cfg(not(windows))]
        {
            let _ = (format, class_id, &path, main_channels);
            Err(refuse("plugin bus discovery requires Windows"))
        }
        #[cfg(windows)]
        {
            let (mut identity, root) = self.scanned_plugin_identity(&path)?;
            if identity.format != format {
                return Err(refuse("the scanned binary format differs from the node"));
            }
            if let Some(class_id) = class_id {
                identity.metadata.class_ids = vec![class_id.to_owned()];
            }
            let executable = require_plugin_worker(PluginWorkerKind::for_identity(
                identity.format,
                identity.architecture,
            ))?;
            let roots = std::slice::from_ref(&root);
            let discover = if format == PluginFormat::Vst3 {
                audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate as fn(_, &_, &_, _, _, _) -> Result<_, audiorouter_plugin_host::WorkerProcessError>
            } else {
                audiorouter_plugin_host::SupervisedWorkerProcess::spawn_verified_with_sample_rate
            };
            let mut worker = discover(
                &executable,
                &identity,
                roots,
                main_channels,
                48_000,
                Instant::now(),
            )
            .map_err(|error| refuse(&format!("the plugin worker did not start: {error:?}")))?;
            let result = (|| {
                let buses = worker
                    .describe_buses(Instant::now())
                    .map_err(|error| refuse(&format!("bus discovery failed: {error:?}")))?;
                let aux = buses
                    .inputs
                    .get(1)
                    .ok_or_else(|| refuse("the plugin declares no auxiliary input"))?;
                worker
                    .verify_sidechain_binding(
                        roots,
                        &identity.sha256,
                        class_id,
                        (main_channels, aux.channels),
                        Instant::now(),
                    )
                    .map_err(|error| refuse(&format!("{error:?}")))
            })();
            let _ = worker.shutdown_with_timeout(Duration::from_secs(2));
            let binding = result?;
            let channels = binding.layout().input_buses()[1];
            let plan = self.plan_bound_plugin_sidechain(
                &session_id,
                session.revision,
                &node_id,
                &binding,
            )?;
            let key = format!("plugins.addSidechainPort:{}", plan.as_str());
            let commit = self.commit_graph_scoped(&plan, session.revision, &key, &key, None)?;
            Ok(json!({
                "sessionId": session_id,
                "nodeId": node_id,
                "port": "sidechain",
                "channels": channels,
                "revision": commit.get("revision").cloned().unwrap_or(Value::Null),
                "activation": commit.get("activation").cloned().unwrap_or(Value::Null),
            }))
        }
    }
}

/// A plugin node's slider values (`pluginParameter:<id>`).
fn plugin_slider_values(
    parameters: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
    parameters
        .iter()
        .filter(|(name, value)| name.starts_with("pluginParameter:") && value.is_number())
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn plugin_state_identity(node: &audiorouter_domain::Node, fingerprint: &str) -> String {
    let class = node
        .parameters
        .get("classId")
        .and_then(Value::as_str)
        .filter(|class| class.len() == 8 && class.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if node.parameters.get("format").and_then(Value::as_str) == Some("vst2") {
        if let Some(class) = class {
            return format!("{fingerprint}:{}", class.to_ascii_uppercase());
        }
    }
    fingerprint.to_owned()
}

fn plugin_slider_snapshot_path(root: &std::path::Path, state_id: &str) -> std::path::PathBuf {
    root.join(format!("{state_id}.sliders.json"))
}

/// The slider values to apply over a restored state at Play: all of them
/// without a snapshot, otherwise only those set since the state was captured.
fn plugin_sliders_to_apply(
    parameters: &serde_json::Map<String, Value>,
    captured: Option<&serde_json::Map<String, Value>>,
) -> Vec<(String, Value)> {
    plugin_slider_values(parameters)
        .into_iter()
        .filter(|(name, value)| {
            let Some(captured) = captured else {
                return true;
            };
            match (value.as_f64(), captured.get(name).and_then(Value::as_f64)) {
                (Some(now), Some(then)) => (now - then).abs() > 1.0e-9,
                _ => true,
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "plugin_state_cleanup_tests.rs"]
mod state_cleanup_tests;

#[cfg(all(test, windows))]
#[path = "plugin_census_tests.rs"]
mod census_tests;

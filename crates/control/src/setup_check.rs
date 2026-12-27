//! Setup check (UI-27): saved sessions compared with the active devices.
//!
//! A device is judged only by how a session uses it, never alone: a 7.1
//! cable is right for a Surround input and wrong for an output. Findings
//! that say Play will be refused use the same predicates as native
//! preparation (`output_format_supported`, `surround_capture_refusal`,
//! `reject_endpoint_feedback`), so the check cannot drift from the refusal.

use super::*;

/// Most findings one check returns; the rest are counted in `truncated`.
pub(crate) const MAX_SETUP_FINDINGS: usize = 100;

/// The rate virtual cables should run at (the engine's internal rate).
const CABLE_RATE_HZ: u32 = 48_000;

/// What the check reads about one device record. Inactive entries contribute
/// only the friendly name used to match the old exact endpoint ID.
#[derive(Clone, Debug)]
pub(crate) struct DeviceFacts {
    pub id: String,
    pub active: bool,
    /// A playback (render) device; otherwise a recording (capture) device.
    pub render: bool,
    pub name: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub is_float32: bool,
    pub bits_per_sample: u16,
    pub channel_mask: u32,
    /// The virtual cable the device belongs to (both ends share it).
    pub cable_key: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Severity {
    /// Play is refused, or audio loops.
    Problem,
    /// Likely wrong.
    Warning,
    /// Optional improvement.
    Tip,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetupFinding {
    pub code: &'static str,
    pub severity: Severity,
    pub session_id: String,
    pub session_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Unique active capture endpoint with the exact saved friendly name;
    /// proposal only, the caller must commit it deliberately.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_endpoint_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_endpoint_name: Option<String>,
    /// The other session of a loop across sessions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_session_id: Option<String>,
    /// Every card a refusal reason names (the first is `nodeId`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub node_ids: Vec<String>,
    /// Their names, in the same order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub node_names: Vec<String>,
    /// The limit that was passed and what the session has, for limit reasons.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<u64>,
    pub message: String,
    pub fix: String,
}

/// How a node kind uses a Windows device. Exhaustive on purpose (no `_`
/// arm): a new kind must say whether it binds a device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeviceUse {
    /// Records a recording device, or loopback-records a playback device
    /// when set to Surround.
    Input,
    /// Plays to a playback device.
    Output,
    /// Loopback-records a playback device.
    Loopback,
}

fn device_use(kind: NodeKind) -> Option<DeviceUse> {
    match kind {
        NodeKind::PhysicalInput => Some(DeviceUse::Input),
        NodeKind::PhysicalOutput => Some(DeviceUse::Output),
        NodeKind::EndpointLoopback => Some(DeviceUse::Loopback),
        NodeKind::ApplicationCapture
        | NodeKind::VirtualRenderSource
        | NodeKind::VirtualCaptureSink
        | NodeKind::TestSignal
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
        | NodeKind::AudioFile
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
        | NodeKind::NetworkReceive
        | NodeKind::Duck
        | NodeKind::FunVoiceChanger
        | NodeKind::Instrument
        | NodeKind::Soundboard => None,
    }
}

/// Render → capture pairs of the same virtual cable: what plays into the
/// render end comes out of the capture end.
pub(crate) fn cable_returns(devices: &[DeviceFacts]) -> Vec<(String, String)> {
    let mut returns = Vec::new();
    for render in devices
        .iter()
        .filter(|device| device.active && device.render)
    {
        let Some(key) = &render.cable_key else {
            continue;
        };
        for capture in devices
            .iter()
            .filter(|device| device.active && !device.render)
        {
            if capture.cable_key.as_ref() == Some(key) {
                returns.push((render.id.clone(), capture.id.clone()));
            }
        }
    }
    returns
}

/// A node Play would bind: enabled and connected by an enabled edge.
fn in_use(session: &Session, node: &audiorouter_domain::Node) -> bool {
    node.enabled
        && !node.bypass
        && session.edges.iter().any(|edge| {
            edge.enabled && (edge.source_node == node.id || edge.destination_node == node.id)
        })
}

fn format_rate(hz: u32) -> String {
    if hz % 1000 == 0 {
        format!("{} kHz", hz / 1000)
    } else {
        format!("{:.1} kHz", f64::from(hz) / 1000.0)
    }
}

/// Check `sessions` (each with whether it is running) against `devices`.
pub(crate) fn check_setup(
    sessions: &[(&Session, bool)],
    devices: &[DeviceFacts],
) -> Vec<SetupFinding> {
    let returns = cable_returns(devices);
    let mut findings = Vec::new();
    for &(session, running) in sessions {
        check_session_devices(session, running, devices, &mut findings);
        if let Err(ControlError::Refused { message, reasons }) =
            reject_endpoint_feedback(session, &returns)
        {
            let mut finding = refusal_finding(session, &reasons[0]);
            finding.message = message;
            finding.fix = "Send the output to a different cable, or remove the connection that returns to the input.".into();
            findings.push(finding);
        }
        // The reasons Play would refuse the route for, from the same function.
        for reason in crate::refusals::route_reasons(session) {
            findings.push(refusal_finding(session, &reason));
        }
    }
    cross_session_loops(sessions, devices, &returns, &mut findings);
    findings.sort_by_key(|finding| match finding.severity {
        Severity::Problem => 0,
        Severity::Warning => 1,
        Severity::Tip => 2,
    });
    findings
}

fn check_session_devices(
    session: &Session,
    running: bool,
    devices: &[DeviceFacts],
    findings: &mut Vec<SetupFinding>,
) {
    let mut rate_tipped = Vec::<&str>::new();
    for node in session.nodes.iter().filter(|node| in_use(session, node)) {
        let Some(usage) = device_use(node.kind) else {
            continue;
        };
        let Some(endpoint_id) = node.parameters.get("endpointId").and_then(Value::as_str) else {
            // A loopback that follows a Windows default role has no fixed
            // device. An input or output with none chosen is refused at Play
            // ("choose the device for ... in its Properties").
            if matches!(usage, DeviceUse::Input | DeviceUse::Output) {
                findings.push(refusal_finding(
                    session,
                    &crate::refusals::device_not_chosen(session, &node.id),
                ));
            }
            continue;
        };
        let surround = node_spatial_options(node).is_some();
        let device = devices.iter().find(|device| {
            device.active
                && device.id == endpoint_id
                && match usage {
                    DeviceUse::Output | DeviceUse::Loopback => device.render,
                    DeviceUse::Input => !device.render || surround,
                }
        });
        let finding =
            |code, severity, device: Option<&DeviceFacts>, message: String, fix: String| {
                SetupFinding {
                    code,
                    severity,
                    session_id: session.id.as_str().to_owned(),
                    session_name: session.name.clone(),
                    node_id: Some(node.id.as_str().to_owned()),
                    node_name: Some(node.name.clone()),
                    device_id: Some(endpoint_id.to_owned()),
                    device_name: device.map(|device| device.name.clone()),
                    suggested_endpoint_id: None,
                    suggested_endpoint_name: None,
                    other_session_id: None,
                    node_ids: Vec::new(),
                    node_names: Vec::new(),
                    limit: None,
                    actual: None,
                    message,
                    fix,
                }
            };
        let Some(device) = device else {
            let mut missing = finding(
                "deviceMissing",
                Severity::Problem,
                None,
                format!("The device chosen for \"{}\" is not connected or is turned off in Windows.", node.name),
                "Plug it in or enable it in Windows Sound settings. If Windows assigned a new ID, choose the proposed matching input in this tool's Properties and Save; otherwise select the correct input manually.".into(),
            );
            if node.kind == NodeKind::PhysicalInput && !surround && !running {
                let saved_name = devices
                    .iter()
                    .find(|candidate| {
                        !candidate.active && !candidate.render && candidate.id == endpoint_id
                    })
                    .map(|candidate| candidate.name.as_str());
                let matches = saved_name
                    .map(|saved_name| {
                        devices
                            .iter()
                            .filter(|candidate| {
                                candidate.active
                                    && !candidate.render
                                    && candidate.name.to_lowercase() == saved_name.to_lowercase()
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if let [candidate] = matches.as_slice() {
                    missing.suggested_endpoint_id = Some(candidate.id.clone());
                    missing.suggested_endpoint_name = Some(candidate.name.clone());
                    missing.fix = format!(
                        "AudioRouter found one active input named {}. It can update this stopped session to that new ID. The session stays stopped until you press Play; if this is not your microphone, open the tool and choose the correct one manually.",
                        candidate.name
                    );
                }
            }
            findings.push(missing);
            continue;
        };
        match usage {
            DeviceUse::Output
                if !output_format_supported(
                    device.is_float32,
                    device.channels,
                    device.sample_rate_hz,
                ) =>
            {
                findings.push(finding(
                    "outputFormat",
                    Severity::Problem,
                    Some(device),
                    format!(
                        "\"{}\" plays to {}, which is set to {} channel(s) at {}{}. AudioRouter plays to float devices with 2 to {} channels at 8–192 kHz, so Play is refused.",
                        node.name,
                        device.name,
                        device.channels,
                        format_rate(device.sample_rate_hz),
                        if device.is_float32 { "" } else { " (not float)" },
                        crate::MAX_OUTPUT_DEVICE_CHANNELS
                    ),
                    format!(
                        "In Windows Sound settings, set {} to Stereo or a surround layout at 48 kHz, or choose another output.",
                        device.name
                    ),
                ));
            }
            DeviceUse::Input if !surround => {
                // The same check Play makes (`capture_format_problem`): a
                // mono or stereo node reads a mono or stereo float device.
                let node_channels = node
                    .ports
                    .iter()
                    .find(|port| port.direction == PortDirection::Output)
                    .map_or(2, |port| usize::from(port.channels));
                let channels = match (device.channels, node_channels) {
                    (1, 2) | (2, 1) => usize::from(device.channels),
                    _ => node_channels,
                };
                let endpoint = audiorouter_windows_audio::EndpointInfo {
                    id: device.id.clone(),
                    direction: audiorouter_windows_audio::EndpointDirection::Capture,
                    default_period_100ns: 0,
                    minimum_period_100ns: 0,
                    sample_rate_hz: device.sample_rate_hz,
                    channels: device.channels,
                    bits_per_sample: device.bits_per_sample,
                    format_tag: if device.is_float32 { 3 } else { 1 },
                    channel_mask: device.channel_mask,
                    subformat_guid: String::new(),
                };
                if let Some(problem) =
                    crate::native_paths::capture_format_problem(&endpoint, channels)
                {
                    findings.push(finding(
                        "inputFormat",
                        Severity::Problem,
                        Some(device),
                        format!(
                            "\"{}\" cannot use {}: {problem}. Play is refused.",
                            node.name, device.name
                        ),
                        format!(
                            "Choose another input for \"{}\", or change {} in Windows Sound settings (Properties, Advanced).",
                            node.name, device.name
                        ),
                    ));
                }
            }
            DeviceUse::Input => {
                if let Some(refusal) = surround_capture_refusal(
                    device.is_float32,
                    device.channels,
                    device.channel_mask,
                    device.sample_rate_hz,
                ) {
                    let detail = match refusal {
                        SurroundRefusal::Layout => {
                            format!("is set to {} channel(s)", device.channels)
                        }
                        SurroundRefusal::Format => format!(
                            "has a format AudioRouter cannot read at {}",
                            format_rate(device.sample_rate_hz)
                        ),
                    };
                    findings.push(finding(
                        "surroundDevice",
                        Severity::Problem,
                        Some(device),
                        format!(
                            "\"{}\" uses Surround, which needs a 5.1 or 7.1 device, but {} {}. Play is refused.",
                            node.name, device.name, detail
                        ),
                        format!(
                            "In Windows Sound settings, set {} to 7.1 Surround (Configure) at 48 kHz and restart the game, or turn Surround off for this input.",
                            device.name
                        ),
                    ));
                }
            }
            _ => {}
        }
        if device.cable_key.is_some()
            && device.sample_rate_hz != CABLE_RATE_HZ
            && !rate_tipped.contains(&endpoint_id)
        {
            rate_tipped.push(endpoint_id);
            findings.push(finding(
                "cableRate",
                Severity::Tip,
                Some(device),
                format!(
                    "{} runs at {}. AudioRouter works at 48 kHz, so rate conversion is needed for this cable's audio.",
                    device.name, format_rate(device.sample_rate_hz)
                ),
                format!("In Windows Sound settings, set {} to 48000 Hz (Properties → Advanced).", device.name),
            ));
        }
    }
}

/// Loops that need two sessions: one plays into a device whose audio
/// another records, and back. Reported once per pair, when at least one of
/// the two is running. A loop inside one session is the Play refusal above.
fn cross_session_loops(
    sessions: &[(&Session, bool)],
    devices: &[DeviceFacts],
    returns: &[(String, String)],
    findings: &mut Vec<SetupFinding>,
) {
    let render_ids = devices
        .iter()
        .filter(|device| device.render)
        .map(|device| device.id.as_str())
        .collect::<Vec<_>>();
    // Per session: the device each source records → the devices it plays to.
    let flows = sessions
        .iter()
        .map(|&(session, _)| {
            let mut flow = Vec::<(String, String)>::new();
            for source in session.nodes.iter().filter(|node| {
                node.enabled
                    && !node.bypass
                    && matches!(
                        device_use(node.kind),
                        Some(DeviceUse::Input | DeviceUse::Loopback)
                    )
            }) {
                let Some(capture) = source.parameters.get("endpointId").and_then(Value::as_str)
                else {
                    continue;
                };
                for output in reachable_outputs(session, &source.id) {
                    if let Some(render) =
                        output.parameters.get("endpointId").and_then(Value::as_str)
                    {
                        flow.push((capture.to_owned(), render.to_owned()));
                    }
                }
            }
            flow
        })
        .collect::<Vec<_>>();
    // What a device's audio becomes: a playback device is recorded as itself
    // (loopback) and at its cable's other end.
    let heard_as = |render: &str| {
        let mut ids = vec![render.to_owned()];
        if render_ids.contains(&render) {
            ids.extend(
                returns
                    .iter()
                    .filter(|(r, _)| r == render)
                    .map(|(_, capture)| capture.clone()),
            );
        }
        ids
    };
    let mut reported = Vec::<(usize, usize)>::new();
    for (a, &(session_a, running_a)) in sessions.iter().enumerate() {
        for (b, &(session_b, running_b)) in sessions.iter().enumerate() {
            if a == b || !(running_a || running_b) || reported.contains(&(a.min(b), a.max(b))) {
                continue;
            }
            // A path of A plays into a device a path of B records, and that
            // path of B plays back into the device A's path records. Two
            // unrelated paths that merely share cables are not a loop.
            let looped = flows[a].iter().any(|(capture_a, render_a)| {
                let heard_by_b = heard_as(render_a);
                flows[b].iter().any(|(capture_b, render_b)| {
                    heard_by_b.contains(capture_b) && heard_as(render_b).contains(capture_a)
                })
            });
            if !looped {
                continue;
            }
            reported.push((a.min(b), a.max(b)));
            let (message, fix) = if running_a && running_b {
                (
                    format!(
                        "\"{}\" and \"{}\" are both playing and send audio into each other through your devices: a feedback loop.",
                        session_a.name, session_b.name
                    ),
                    "Stop one of them, or send one of them to a different cable.".to_owned(),
                )
            } else {
                let (idle, playing) = if running_a {
                    (session_b, session_a)
                } else {
                    (session_a, session_b)
                };
                (
                    format!(
                        "Playing \"{}\" while \"{}\" plays makes a feedback loop: each sends audio into a device the other records.",
                        idle.name, playing.name
                    ),
                    format!(
                        "Stop \"{}\" first, or send \"{}\" to a different cable.",
                        playing.name, idle.name
                    ),
                )
            };
            findings.push(SetupFinding {
                code: "crossSessionLoop",
                severity: Severity::Warning,
                session_id: session_a.id.as_str().to_owned(),
                session_name: session_a.name.clone(),
                node_id: None,
                node_name: None,
                device_id: None,
                device_name: None,
                suggested_endpoint_id: None,
                suggested_endpoint_name: None,
                other_session_id: Some(session_b.id.as_str().to_owned()),
                node_ids: Vec::new(),
                node_names: Vec::new(),
                limit: None,
                actual: None,
                message,
                fix,
            });
        }
    }
    // A cycle can cross three or more routes without any pair returning
    // directly. Vertices are individual source-to-output flows, rather than
    // sessions, so unrelated branches within a session cannot invent a loop.
    let paths = flows
        .iter()
        .enumerate()
        .flat_map(|(session, flows)| {
            flows
                .iter()
                .map(move |(capture, render)| (session, capture, render))
        })
        .collect::<Vec<_>>();
    let mut reported_cycles = std::collections::BTreeSet::new();
    let mut captures = std::collections::HashMap::<&str, Vec<usize>>::new();
    for (index, (_, capture, _)) in paths.iter().enumerate() {
        captures.entry(capture.as_str()).or_default().push(index);
    }
    let adjacency = paths
        .iter()
        .map(|(_, _, render)| {
            heard_as(render)
                .iter()
                .flat_map(|id| captures.get(id.as_str()).into_iter().flatten().copied())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for start in 0..paths.len() {
        let mut parents = vec![usize::MAX; paths.len()];
        parents[start] = start;
        let mut pending = std::collections::VecDeque::from([start]);
        while let Some(current) = pending.pop_front() {
            for &next in &adjacency[current] {
                if next != start {
                    if parents[next] == usize::MAX {
                        parents[next] = current;
                        pending.push_back(next);
                    }
                    continue;
                }
                let mut cycle = vec![paths[start].0];
                let mut previous = current;
                while previous != start {
                    cycle.push(paths[previous].0);
                    previous = parents[previous];
                }
                cycle.sort_unstable();
                cycle.dedup();
                if cycle.len() < 3
                    || !cycle.iter().any(|&index| sessions[index].1)
                    || !reported_cycles.insert(cycle.clone())
                {
                    continue;
                }
                let names = cycle
                    .iter()
                    .map(|&index| format!("\"{}\"", sessions[index].0.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let message = if cycle.iter().all(|&index| sessions[index].1) {
                    format!(
                        "The playing routes {names} form a feedback loop through their devices."
                    )
                } else {
                    format!("Running the routes {names} together would form a feedback loop through their devices.")
                };
                for (position, &index) in cycle.iter().enumerate() {
                    let session = sessions[index].0;
                    findings.push(SetupFinding {
                        code: "crossSessionLoop", severity: Severity::Warning,
                        session_id: session.id.as_str().to_owned(), session_name: session.name.clone(),
                        node_id: None, node_name: None, device_id: None, device_name: None,
                        suggested_endpoint_id: None, suggested_endpoint_name: None,
                        other_session_id: Some(sessions[cycle[(position + 1) % cycle.len()]].0.id.as_str().to_owned()),
                        node_ids: Vec::new(),
 node_names: Vec::new(), limit: None, actual: None,
                        message: message.clone(),
                        fix: "Stop a route in this loop, or change a return connection so these routes cannot feed back into each other.".into(),
                    });
                }
            }
        }
    }
}

impl ControlPlane {
    /// `system.checkSetup`: judge every saved session against the active
    /// devices. A read: nothing is changed.
    pub(crate) fn dispatch_setup_check(
        &mut self,
        params: Option<Value>,
    ) -> Result<Value, ControlError> {
        let filter = params
            .as_ref()
            .and_then(|params| params.get("sessionId"))
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_str()
                    .filter(|value| {
                        !value.is_empty() && value.len() <= audiorouter_domain::MAX_ENTITY_ID_BYTES
                    })
                    .map(EntityId::new)
                    .ok_or_else(|| {
                        ControlError::InvalidRequest(
                            "sessionId must be a nonempty string within the ID limit".into(),
                        )
                    })
            })
            .transpose()?;
        let mut by_id = BTreeMap::<String, Session>::new();
        let inventory_path = self
            .storage
            .as_ref()
            .and_then(|storage| storage.session_inventory_path())
            .map(ToOwned::to_owned);
        let persisted = if let Some(path) = inventory_path {
            self.while_servicing_audio(move || Storage::read_session_inventory(&path))
                .map_err(storage_error)?
        } else if let Some(storage) = &self.storage {
            // Memory-only fixtures have no disk or busy file lock to wait on.
            storage
                .list_sessions_after(None, MAX_SESSION_LIST_ITEMS)
                .map_err(storage_error)?
        } else {
            Vec::new()
        };
        for session in persisted {
            by_id.insert(session.id.as_str().to_owned(), session);
        }
        for session in self.store.sessions_after(None, MAX_SESSION_LIST_ITEMS) {
            by_id.insert(session.id.as_str().to_owned(), session);
        }
        if let Some(filter) = &filter {
            if !by_id.contains_key(filter.as_str()) {
                return Err(ControlError::Store(
                    audiorouter_domain::StoreError::SessionNotFound,
                ));
            }
        }
        // Reading the devices takes about 10 ms (more on the first call in a
        // process); this thread also services running audio, so read them on
        // a helper while it keeps pumping. Without a device list nothing can
        // be judged (every bound device would look missing): say so instead
        // of failing the whole check.
        #[cfg(windows)]
        let devices = {
            #[cfg(test)]
            let fake = self.fake_devices.as_ref().map(|fake| fake.facts());
            #[cfg(not(test))]
            let fake: Option<Vec<DeviceFacts>> = None;
            match fake {
                Some(facts) => Some(facts),
                None => self.while_servicing_audio(|| setup_devices().ok()),
            }
        };
        #[cfg(not(windows))]
        let devices: Option<Vec<DeviceFacts>> = None;
        let sessions = by_id
            .values()
            .map(|session| {
                let running = self
                    .runtimes
                    .get(&session.id)
                    .is_some_and(|runtime| runtime.state() == RuntimeState::Running);
                (session, running)
            })
            .collect::<Vec<_>>();
        let mut not_checked = vec![
            "Settings inside other apps, such as a game's speaker setup or the devices Discord uses (see the Apps tab).",
        ];
        let mut findings = match &devices {
            Some(devices) => self.while_servicing_audio(|| check_setup(&sessions, devices)),
            None => {
                not_checked.push("Audio devices: the Windows device list could not be read.");
                Vec::new()
            }
        };
        if let Some(filter) = &filter {
            findings.retain(|finding| {
                finding.session_id == filter.as_str()
                    || finding.other_session_id.as_deref() == Some(filter.as_str())
            });
        }
        let truncated = findings.len().saturating_sub(MAX_SETUP_FINDINGS);
        findings.truncate(MAX_SETUP_FINDINGS);
        Ok(json!({
            "findings": findings,
            "truncated": truncated,
            "sessionsChecked": if filter.is_some() { 1 } else { sessions.len() },
            "devicesChecked": devices
                .as_ref()
                .map_or(0, |devices| devices.iter().filter(|device| device.active).count()),
            "notChecked": not_checked,
        }))
    }
}

/// The active Windows devices, with the cable each belongs to.
#[cfg(windows)]
fn setup_devices() -> Result<Vec<DeviceFacts>, ControlError> {
    let endpoints =
        audiorouter_windows_audio::enumerate_active_endpoints().map_err(audio_control_error)?;
    let display = audiorouter_windows_audio::enumerate_endpoint_display_info()
        .map_err(audio_control_error)?;
    Ok(endpoints
        .into_iter()
        .map(|endpoint| {
            let info = display
                .iter()
                .find(|info| info.id == endpoint.id && info.direction == endpoint.direction);
            DeviceFacts {
                active: true,
                render: endpoint.direction == audiorouter_windows_audio::EndpointDirection::Render,
                name: info.map_or_else(|| "Unknown audio device".into(), |info| info.name.clone()),
                sample_rate_hz: endpoint.sample_rate_hz,
                channels: endpoint.channels,
                is_float32: endpoint.is_ieee_float32(),
                bits_per_sample: endpoint.bits_per_sample,
                channel_mask: endpoint.channel_mask,
                cable_key: info.and_then(|info| {
                    audiorouter_windows_audio::known_virtual_cable_key(
                        &info.device_description,
                        &info.driver_inf_section,
                    )
                }),
                id: endpoint.id,
            }
        })
        .chain(
            audiorouter_windows_audio::enumerate_endpoint_states()
                .map_err(audio_control_error)?
                .into_iter()
                .filter(|endpoint| {
                    endpoint.state != audiorouter_windows_audio::EndpointState::Active
                })
                .map(|endpoint| {
                    let info = display.iter().find(|info| {
                        info.id == endpoint.id && info.direction == endpoint.direction
                    });
                    DeviceFacts {
                        id: endpoint.id,
                        active: false,
                        render: endpoint.direction
                            == audiorouter_windows_audio::EndpointDirection::Render,
                        name: info.map_or_else(
                            || "Unknown audio device".into(),
                            |info| info.name.clone(),
                        ),
                        sample_rate_hz: 0,
                        channels: 0,
                        is_float32: false,
                        bits_per_sample: 0,
                        channel_mask: 0,
                        cable_key: None,
                    }
                }),
        )
        .collect())
}

#[cfg(test)]
#[path = "setup_check_tests.rs"]
mod tests;

/// A Setup check finding for one refusal reason. The code is the reason's own,
/// so a client that knows a reason's text shows it here too.
fn refusal_finding(
    session: &Session,
    reason: &audiorouter_engine::refusal_reason::RefusalReason,
) -> SetupFinding {
    use audiorouter_engine::refusal_reason::RefusalCode;
    let node = reason
        .node_ids
        .first()
        .and_then(|id| session.nodes.iter().find(|node| node.id == *id));
    SetupFinding {
        code: reason.code.as_str(),
        severity: match reason.code {
            RefusalCode::SkippedPath => Severity::Tip,
            // A session still being wired is not broken, only unfinished.
            RefusalCode::NothingConnected => Severity::Warning,
            RefusalCode::NoOutput
            | RefusalCode::UnfinishedPath
            | RefusalCode::TooManyInputs
            | RefusalCode::TooManyOutputs
            | RefusalCode::TooManyMixerInputs
            | RefusalCode::TooManyTools
            | RefusalCode::TooManyChannels
            | RefusalCode::CannotLineUp
            | RefusalCode::LatencyTooLong
            | RefusalCode::PluginNotChosen
            | RefusalCode::PluginNotReady
            | RefusalCode::InputOff
            | RefusalCode::DeviceNotChosen
            | RefusalCode::UnusableSource
            | RefusalCode::FeedbackLoop
            | RefusalCode::UnsupportedRoute
            | RefusalCode::ApplicationNotRunning
            | RefusalCode::ApplicationSeveralCopies
            | RefusalCode::DeviceNotConnected
            | RefusalCode::CableCount
            | RefusalCode::CableTool
            | RefusalCode::CableNotChosen
            | RefusalCode::CableFeedsItself
            | RefusalCode::CableStereoOnly
            | RefusalCode::CableDirectLink => Severity::Problem,
        },
        session_id: session.id.as_str().to_owned(),
        session_name: session.name.clone(),
        node_id: node.map(|node| node.id.as_str().to_owned()),
        node_name: node.map(|node| node.name.clone()),
        device_id: None,
        device_name: None,
        suggested_endpoint_id: None,
        suggested_endpoint_name: None,
        other_session_id: None,
        node_ids: reason
            .node_ids
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect(),
        node_names: reason.node_names.clone(),
        limit: reason.limit,
        actual: reason.actual,
        message: reason.message.clone(),
        fix: reason.fix.clone(),
    }
}

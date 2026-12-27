#[cfg(windows)]
use audiorouter_plugin_host::vst2::{Vst2EditorThread, Vst2Library, Vst2Role};
#[cfg(feature = "test-fixtures")]
use audiorouter_plugin_host::ParameterDescriptor;
use audiorouter_plugin_host::{
    read_worker_message_into, validate_parameter_events_for_frame, worker_clock_tick,
    write_worker_message, PluginStateAsset, SharedAudioLayout, SharedAudioTransport,
    WorkerAudioBusLayout, WorkerFrameGuard, WorkerMessage, WorkerSession,
    DEFAULT_WORKER_SAMPLE_RATE_HZ, MAX_WORKER_SAMPLE_RATE_HZ, MIN_WORKER_SAMPLE_RATE_HZ,
    WORKER_PROTOCOL_VERSION,
};
#[cfg(feature = "test-fixtures")]
use std::io::Write;
use std::io::{self, BufReader, BufWriter};
use std::path::PathBuf;
use std::process::ExitCode;
#[cfg(feature = "test-fixtures")]
use std::thread;
#[cfg(feature = "test-fixtures")]
use std::time::Duration;

type WorkerArguments = (
    String,
    u16,
    u32,
    Option<(PathBuf, PathBuf)>,
    Option<String>,
    Option<PathBuf>,
    Option<WorkerAudioBusLayout>,
    // True when the plugin is an instrument played with MIDI (--instrument).
    bool,
    Option<u32>,
);

/// The worker's stderr line is what the supervisor shows after a failed
/// load: say "instrument" plainly instead of printing the enum.
#[cfg(windows)]
fn load_failure_text(
    prefix: &str,
    error: &audiorouter_plugin_host::vst2::Vst2LibraryError,
) -> String {
    use audiorouter_plugin_host::vst2::Vst2LibraryError;
    match error {
        Vst2LibraryError::InvalidEffect(header) => format!("{prefix}: {}", header.user_message()),
        other => format!("{prefix}: {other:?}"),
    }
}

fn main() -> ExitCode {
    suppress_windows_fault_reporting_ui();
    // Before any plugin is loaded: editors then draw in real pixels and
    // report sizes that fit the shell's window on a scaled display.
    #[cfg(windows)]
    audiorouter_plugin_host::vst2::enable_per_monitor_dpi_awareness();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("plugin worker stopped: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Prevent a third-party native plugin fault from leaving an interactive
/// Windows crash dialog attached to this disposable worker. The supervisor
/// observes the worker exit and applies the bounded failure policy instead.
#[cfg(windows)]
fn suppress_windows_fault_reporting_ui() {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;
    const WER_FAULT_REPORTING_NO_UI: u32 = 0x0001;

    #[link(name = "kernel32")]
    #[link(name = "wer")]
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
        fn WerSetFlags(flags: u32) -> i32;
    }

    // SAFETY: Both functions are process-wide Windows APIs with no borrowed
    // pointers. They are called before any plugin DLL is loaded; failures are
    // intentionally ignored because dialog suppression is best effort and
    // worker supervision remains the containment boundary.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
        let _ = WerSetFlags(WER_FAULT_REPORTING_NO_UI);
    }
}

#[cfg(not(windows))]
fn suppress_windows_fault_reporting_ui() {}

fn receive_while_pumping(
    messages: &std::sync::mpsc::Receiver<
        Result<WorkerMessage, audiorouter_plugin_host::WorkerMessageError>,
    >,
) -> Result<WorkerMessage, String> {
    loop {
        #[cfg(windows)]
        audiorouter_plugin_host::vst2::pump_owner_messages();
        match messages.recv_timeout(std::time::Duration::from_millis(4)) {
            Ok(result) => return result.map_err(|error| format!("{error:?}")),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("worker protocol closed".into())
            }
        }
    }
}

#[cfg(windows)]
fn isolated_protocol_streams() -> Result<(std::fs::File, std::fs::File), String> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetStdHandle(kind: u32) -> *mut std::ffi::c_void;
        fn SetStdHandle(kind: u32, handle: *mut std::ffi::c_void) -> i32;
        fn DuplicateHandle(
            source_process: *mut std::ffi::c_void,
            source: *mut std::ffi::c_void,
            target_process: *mut std::ffi::c_void,
            target: *mut *mut std::ffi::c_void,
            access: u32,
            inherit: i32,
            options: u32,
        ) -> i32;
    }
    unsafe extern "C" {
        fn _open(path: *const i8, flags: i32, ...) -> i32;
        fn _dup2(source: i32, target: i32) -> i32;
        fn _close(fd: i32) -> i32;
    }
    let duplicate = |kind| -> Result<std::fs::File, String> {
        let mut result = std::ptr::null_mut();
        // SAFETY: duplicate the current process's protocol handles into owned,
        // non-inheritable File handles before loading any plugin. Windows
        // writes exactly one handle; File closes each successful duplicate.
        unsafe {
            let process = GetCurrentProcess();
            if DuplicateHandle(process, GetStdHandle(kind), process, &mut result, 0, 0, 2) == 0 {
                return Err("Could not isolate plugin protocol pipes".into());
            }
            Ok(std::fs::File::from_raw_handle(result))
        }
    };
    let input = duplicate((-10_i32) as u32)?;
    let output = duplicate((-11_i32) as u32)?;
    let null = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("NUL")
        .map_err(|e| e.to_string())?;
    // SAFETY: these process-wide redirections occur once, before plugins or
    // editor threads exist. Protocol uses only the duplicated File handles.
    // SetStdHandle borrows the NUL handle, which is retained for process life.
    unsafe {
        if SetStdHandle((-10_i32) as u32, null.as_raw_handle()) == 0
            || SetStdHandle((-11_i32) as u32, null.as_raw_handle()) == 0
        {
            return Err("Could not redirect plugin stdio".into());
        }
        let descriptor = _open(c"NUL".as_ptr(), 2 | 0x8000);
        if descriptor < 0 {
            return Err("Could not redirect plugin CRT stdio".into());
        }
        let result = _dup2(descriptor, 0) | _dup2(descriptor, 1);
        _close(descriptor);
        if result != 0 {
            return Err("Could not redirect plugin CRT stdio".into());
        }
    }
    std::mem::forget(null);
    Ok((input, output))
}

#[cfg(windows)]
fn discover_vst2(path: &std::path::Path) -> Result<(), String> {
    use audiorouter_plugin_host::{read_worker_message, PluginRole, PluginRoleDiscovery};
    let (stdin, stdout) = isolated_protocol_streams()?;
    let WorkerMessage::DiscoverPlugin { enumerate_shell } =
        read_worker_message(&mut BufReader::new(stdin)).map_err(|error| format!("{error:?}"))?
    else {
        return Err("expected plugin discovery request".into());
    };
    // The parent sends the request only after the worker is assigned to its
    // job. Before that point even DLL entry-point code must not run.
    let result = {
        let (mut library, role) = Vst2Library::load_for_discovery(path)
            .map_err(|error| load_failure_text("VST2 discovery failed", &error))?;
        if library.is_shell() {
            let plugins = if enumerate_shell {
                library
                    .shell_sub_plugins()
                    .map_err(|error| load_failure_text("VST2 shell discovery failed", &error))?
            } else {
                Vec::new()
            };
            PluginRoleDiscovery::Vst2Shell { plugins }
        } else {
            PluginRoleDiscovery::Vst2 {
                role: match role {
                    Vst2Role::Effect => PluginRole::Effect,
                    Vst2Role::Instrument => PluginRole::Instrument,
                },
            }
        }
    }; // Close and unload before publishing the result.
    write_worker_message(
        &mut BufWriter::new(stdout),
        &WorkerMessage::DiscoveredPlugin(result),
    )
    .map_err(|error| format!("plugin discovery write failed: {error:?}"))
}

fn run() -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some(std::ffi::OsStr::new("--discover-plugin")) {
            let path = args.next().ok_or("discovery requires a plugin path")?;
            if args.next().is_some() {
                return Err("unexpected plugin discovery argument".into());
            }
            return discover_vst2(&PathBuf::from(path));
        }
    }
    let (
        plugin_sha256,
        channels,
        sample_rate_hz,
        shared_paths,
        fixture_mode,
        plugin_path,
        multi_bus_layout,
        instrument,
        shell_id,
    ) = parse_arguments()?;
    if let Some(layout) = multi_bus_layout.clone().filter(|_| plugin_path.is_none()) {
        return run_multi_bus(plugin_sha256, layout, fixture_mode.as_deref());
    }
    #[cfg(windows)]
    let (stdin, stdout) = isolated_protocol_streams()?;
    let _fixture_mode = fixture_mode;
    #[cfg(feature = "test-fixtures")]
    if _fixture_mode.as_deref() == Some("slow-load") {
        thread::sleep(Duration::from_secs(6));
    }
    // Each plugin is loaded on its editor's UI thread, which later shows its
    // window: many plugins crash when another thread opens it (2026-11-12).
    #[cfg(windows)]
    let vst2_role = if instrument {
        Vst2Role::Instrument
    } else {
        Vst2Role::Effect
    };
    #[cfg(not(windows))]
    let _ = (instrument, shell_id);
    // MIDI received for the next block (instrument workers only).
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut pending_midi: Vec<audiorouter_plugin_host::MidiEvent> = Vec::new();
    #[cfg(windows)]
    let loaded = plugin_path
        .clone()
        .map(|path| Vst2EditorThread::spawn_loading_selected(&path, vst2_role, shell_id))
        .transpose()
        .map_err(|error| load_failure_text("VST2 load failed", &error))?;
    #[cfg(windows)]
    let (first_plugin, first_editor) = loaded.map_or((None, None), |(plugin, editor)| {
        (Some(plugin), Some(editor))
    });
    #[cfg(windows)]
    let mut vst2_plugins: Vec<Vst2Library> = first_plugin.into_iter().collect();
    #[cfg(windows)]
    if multi_bus_layout.is_some() && vst2_plugins.first_mut().is_some_and(Vst2Library::is_shell) {
        return Err("VST2 shell sidechain processing requires a bound sub-plugin".into());
    }
    #[cfg(windows)]
    // Each editor thread shows its processing instance. Declared after the
    // plugins so it is dropped (editor closed, thread joined) first.
    let mut vst2_editors: Vec<Vst2EditorThread> = first_editor.into_iter().collect();
    let mut selected_instance = 0;
    let mut chain_configured = false;
    #[cfg(feature = "test-fixtures")]
    let mut fixture_latency_requests = 0_u32;
    let initial_plugin_sha256 = plugin_sha256.clone();
    #[cfg(not(windows))]
    if plugin_path.is_some() {
        return Err("VST2 loading requires Windows".into());
    }
    let mut session = WorkerSession::new(&plugin_sha256, channels)
        .map_err(|error| format!("invalid worker configuration: {error:?}"))?;
    let mut shared = shared_paths
        .map(|(input_path, output_path)| {
            SharedAudioTransport::open(
                input_path,
                output_path,
                SharedAudioLayout::new(channels).map_err(|error| format!("{error:?}"))?,
            )
            .map_err(|error| format!("shared transport open failed: {error:?}"))
        })
        .transpose()?;
    let mut state: Option<PluginStateAsset> = None;
    #[cfg(not(windows))]
    let (stdin, stdout) = (io::stdin(), io::stdout());
    let mut reader = BufReader::new(stdin);
    let mut writer = BufWriter::new(stdout);
    let (message_sender, messages) = std::sync::mpsc::sync_channel(4);
    std::thread::spawn(move || {
        let mut scratch = Vec::new();
        loop {
            let result = read_worker_message_into(&mut reader, &mut scratch);
            let finished = result.is_err();
            if message_sender.send(result).is_err() || finished {
                break;
            }
        }
    });

    let hello = match &multi_bus_layout {
        Some(layout) => WorkerMessage::HelloBuses {
            protocol_version: WORKER_PROTOCOL_VERSION,
            plugin_sha256: plugin_sha256.clone(),
            layout: layout.clone(),
        },
        None => WorkerMessage::Hello {
            protocol_version: WORKER_PROTOCOL_VERSION,
            plugin_sha256: plugin_sha256.clone(),
            channels,
        },
    };
    let mut bus_session = multi_bus_layout
        .map(|layout| audiorouter_plugin_host::WorkerBusSession::new(plugin_sha256, layout))
        .transpose()
        .map_err(|error| format!("invalid bus session: {error:?}"))?;
    if let Some(bus) = &mut bus_session {
        bus.accept(&hello, 0)
            .map_err(|error| format!("{error:?}"))?;
    }
    write_worker_message(&mut writer, &hello)
        .map_err(|error| format!("hello write failed: {error:?}"))?;
    session
        .hello_sent()
        .map_err(|error| format!("hello state transition failed: {error:?}"))?;
    let ready = receive_while_pumping(&messages)
        .map_err(|error| format!("ready read failed: {error:?}"))?;
    if ready != WorkerMessage::Ready {
        return Err("worker requires Ready after Hello".into());
    }
    session
        .accept(&ready, 0)
        .map_err(|error| format!("ready rejected: {error:?}"))?;
    if let Some(bus) = &mut bus_session {
        bus.accept(&ready, 0)
            .map_err(|error| format!("{error:?}"))?;
    }

    // The message loop below is the plugin audio path of this process.
    let _scheduling = audiorouter_plugin_host::ProAudioThread::enter();

    #[cfg(feature = "test-fixtures")]
    if _fixture_mode.as_deref() == Some("crash") {
        return Err("controlled fixture crash".into());
    }

    #[cfg(feature = "test-fixtures")]
    if _fixture_mode.as_deref() == Some("hang") {
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    }

    loop {
        let message = receive_while_pumping(&messages)
            .map_err(|error| format!("message read failed: {error:?}"))?;
        if bus_session.is_some() && matches!(message, WorkerMessage::Process { .. }) {
            return Err("a bound bus worker requires ProcessBuses".into());
        }
        #[cfg(windows)]
        if let WorkerMessage::ProcessBuses { parameters, .. } = &message {
            let bus = bus_session.as_mut().ok_or("worker has no bound buses")?;
            let input = bus
                .accept(&message, worker_clock_tick())
                .map_err(|error| format!("bus request rejected: {error:?}"))?
                .ok_or("missing bus input")?;
            let plugin = vst2_plugins.first_mut().ok_or("no VST2 processor")?;
            let layout = bus.layout().clone();
            let reply =
                process_vst2_buses(plugin, &layout, input.frames(), parameters, sample_rate_hz)?;
            bus.accept_result(&reply)
                .map_err(|error| format!("bus output rejected: {error:?}"))?;
            write_worker_message(&mut writer, &reply).map_err(|error| format!("{error:?}"))?;
            continue;
        }
        if let Err(error) = session.accept(&message, worker_clock_tick()) {
            write_worker_message(
                &mut writer,
                &WorkerMessage::Failure {
                    code: format!("session:{error:?}"),
                },
            )
            .map_err(|write_error| format!("failure write failed: {write_error:?}"))?;
            return Err(format!("worker session rejected message: {error:?}"));
        }
        match message {
            WorkerMessage::ConfigureChain { plugins } => {
                if chain_configured
                    || plugin_path.is_some()
                    || shared.is_some()
                    || plugins[0].sha256 != initial_plugin_sha256
                {
                    return Err("chain configuration is allowed only once on a fresh worker".into());
                }
                #[cfg(windows)]
                {
                    // All identities are verified before any DLL is loaded.
                    for member in &plugins {
                        let identity = audiorouter_plugin_host::inspect_binary(
                            &member.path,
                            &member.configured_roots,
                        )
                        .map_err(|error| format!("chain identity inspection failed: {error:?}"))?;
                        if identity.sha256 != member.sha256
                            || identity.format != audiorouter_plugin_host::PluginFormat::Vst2
                        {
                            return Err("chain identity changed or is not VST2".into());
                        }
                    }
                    for member in &plugins {
                        // Loaded on its editor's UI thread (see `spawn_loading`).
                        let (plugin, editor) = Vst2EditorThread::spawn_loading(&member.path)
                            .map_err(|error| {
                                load_failure_text("chain member load failed", &error)
                            })?;
                        vst2_plugins.push(plugin);
                        vst2_editors.push(editor);
                    }
                }
                #[cfg(not(windows))]
                return Err("VST2 chain loading requires Windows".into());
                chain_configured = true;
                write_worker_message(
                    &mut writer,
                    &WorkerMessage::ChainReady {
                        fingerprints: plugins.iter().map(|member| member.sha256.clone()).collect(),
                    },
                )
                .map_err(|error| format!("chain acknowledgement failed: {error:?}"))?;
            }
            WorkerMessage::SelectInstance { index } => {
                #[cfg(windows)]
                if !chain_configured || index >= vst2_plugins.len() {
                    return Err("invalid chain instance".into());
                }
                #[cfg(not(windows))]
                return Err("chain instance unavailable".into());
                selected_instance = index;
                write_worker_message(&mut writer, &WorkerMessage::InstanceSelected { index })
                    .map_err(|error| format!("chain selection write failed: {error:?}"))?;
            }
            WorkerMessage::ProcessChain {
                mut frame,
                parameters,
                active,
            } => {
                #[cfg(windows)]
                {
                    if !chain_configured
                        || frame.channels != channels
                        || parameters.len() != vst2_plugins.len()
                    {
                        return Err("chain shape mismatch".into());
                    }
                    for (index, (plugin, events)) in
                        vst2_plugins.iter_mut().zip(&parameters).enumerate()
                    {
                        if active.get(index) == Some(&false) {
                            continue;
                        }
                        if let Err(error) =
                            process_vst2_frame(plugin, &mut frame, events, &[], sample_rate_hz)
                        {
                            write_worker_message(
                                &mut writer,
                                &WorkerMessage::Failure {
                                    code: format!("chainMember{index}:{error}"),
                                },
                            )
                            .map_err(|error| format!("chain failure write failed: {error:?}"))?;
                            return Err(format!("chain member {index} failed"));
                        }
                    }
                }
                #[cfg(not(windows))]
                return Err("chain processing requires Windows".into());
                write_worker_message(&mut writer, &WorkerMessage::Processed { frame })
                    .map_err(|error| format!("chain output write failed: {error:?}"))?;
            }
            WorkerMessage::ProcessShared {
                sequence,
                deadline_tick,
                channels: frame_channels,
                frames,
                parameters: _,
            } => {
                let transport = shared
                    .as_mut()
                    .ok_or_else(|| "shared transport was not configured".to_string())?;
                let frame = transport
                    .read_input()
                    .map_err(|error| format!("shared input read failed: {error:?}"))?;
                if frame.sequence != sequence
                    || frame.deadline_tick != deadline_tick
                    || frame.channels != frame_channels
                    || frame.frame_count() != frames as usize
                {
                    return Err("shared input metadata mismatch".into());
                }
                transport
                    .write_output(&frame)
                    .map_err(|error| format!("shared output write failed: {error:?}"))?;
                write_worker_message(
                    &mut writer,
                    &WorkerMessage::ProcessedShared {
                        sequence,
                        deadline_tick,
                        channels: frame_channels,
                        frames,
                    },
                )
                .map_err(|error| format!("processed shared write failed: {error:?}"))?;
            }
            WorkerMessage::Midi { events } => {
                // One-way. Only an instrument plays MIDI; for an effect the
                // events are dropped. Never evict an older note event: that
                // could discard a note-off and leave the instrument stuck.
                if instrument {
                    if events.len()
                        > audiorouter_plugin_host::MAX_MIDI_EVENTS_PER_BLOCK
                            .saturating_sub(pending_midi.len())
                    {
                        return Err(
                            "pending MIDI event backlog exceeded the bounded contract".into()
                        );
                    }
                    pending_midi.extend(events);
                }
            }
            WorkerMessage::Process {
                mut frame,
                parameters,
            } => {
                if chain_configured {
                    return Err("configured chains require ProcessChain".into());
                }
                if frame.channels != channels {
                    write_worker_message(
                        &mut writer,
                        &WorkerMessage::Failure {
                            code: "channelMismatch".into(),
                        },
                    )
                    .map_err(|error| format!("failure write failed: {error:?}"))?;
                    return Err("process frame channel count does not match Hello".into());
                }
                #[cfg(windows)]
                if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    let midi = std::mem::take(&mut pending_midi);
                    if let Err(error) =
                        process_vst2_frame(plugin, &mut frame, &parameters, &midi, sample_rate_hz)
                    {
                        let failure = format!("vst2Processing:{error}");
                        write_worker_message(
                            &mut writer,
                            &WorkerMessage::Failure { code: failure },
                        )
                        .map_err(|write_error| {
                            format!("VST2 failure write failed: {write_error:?}")
                        })?;
                        return Err(format!("VST2 processing failed: {error}"));
                    }
                }
                #[cfg(feature = "test-fixtures")]
                fixture_cost(_fixture_mode.as_deref());
                #[cfg(feature = "test-fixtures")]
                if _fixture_mode.as_deref() == Some("invalid-output") {
                    let payload = br#"{"Processed":{"frame":{"sequence":1,"deadline_tick":1,"channels":1,"samples":[null]}}}"#;
                    writer
                        .write_all(&(payload.len() as u32).to_le_bytes())
                        .and_then(|_| writer.write_all(payload))
                        .and_then(|_| writer.flush())
                        .map_err(|error| format!("invalid fixture write failed: {error}"))?;
                    return Err("controlled fixture invalid output".into());
                }
                write_worker_message(&mut writer, &WorkerMessage::Processed { frame })
                    .map_err(|error| format!("processed write failed: {error:?}"))?;
            }
            WorkerMessage::Latency(latency) => {
                #[cfg(windows)]
                let latency = if let Some(plugin) = vst2_plugins.get(selected_instance) {
                    plugin
                        .latency(latency.sample_rate_hz)
                        .map_err(|error| format!("VST2 latency query failed: {error:?}"))?
                } else {
                    latency
                };
                #[cfg(feature = "test-fixtures")]
                let latency = match _fixture_mode.as_deref() {
                    Some("latency") => audiorouter_plugin_host::WorkerLatency::new(
                        latency.samples.saturating_add(64),
                        latency.sample_rate_hz,
                    )
                    .map_err(|error| format!("fixture latency invalid: {error:?}"))?,
                    // A plugin whose delay grows while it runs: 64 samples
                    // more each time it is asked.
                    Some("latency-steps") => {
                        fixture_latency_requests = fixture_latency_requests.saturating_add(1);
                        audiorouter_plugin_host::WorkerLatency::new(
                            fixture_latency_requests.saturating_mul(64),
                            latency.sample_rate_hz,
                        )
                        .map_err(|error| format!("fixture latency invalid: {error:?}"))?
                    }
                    _ => latency,
                };
                write_worker_message(&mut writer, &WorkerMessage::Latency(latency))
                    .map_err(|error| format!("latency write failed: {error:?}"))?;
            }
            WorkerMessage::DescribeBuses => {
                #[cfg(windows)]
                let response = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    if plugin.is_shell() {
                        WorkerMessage::Failure {
                            code: "shellSidechainUnavailable".into(),
                        }
                    } else {
                        match plugin.describe_buses() {
                            Ok(buses) => WorkerMessage::Buses(buses),
                            Err(_) => WorkerMessage::Failure {
                                code: "unsupportedVst2BusLayout".into(),
                            },
                        }
                    }
                } else {
                    WorkerMessage::Failure {
                        code: "busDiscoveryUnavailable".into(),
                    }
                };
                #[cfg(not(windows))]
                let response = WorkerMessage::Failure {
                    code: "busDiscoveryUnavailable".into(),
                };
                write_worker_message(&mut writer, &response)
                    .map_err(|error| format!("bus description write failed: {error:?}"))?;
            }
            WorkerMessage::DescribeShell => {
                let response = WorkerMessage::ShellPlugins(Vec::new());
                #[cfg(windows)]
                let response = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    if plugin.is_shell() {
                        match plugin.shell_sub_plugins() {
                            Ok(plugins) => WorkerMessage::ShellPlugins(plugins),
                            Err(_) => WorkerMessage::Failure {
                                code: "vst2ShellEnumerationFailed".into(),
                            },
                        }
                    } else {
                        response
                    }
                } else {
                    response
                };
                write_worker_message(&mut writer, &response)
                    .map_err(|error| format!("shell inventory write failed: {error:?}"))?;
            }
            WorkerMessage::DescribeParameters => {
                let fixture_descriptors = {
                    #[cfg(feature = "test-fixtures")]
                    {
                        if _fixture_mode.as_deref() == Some("descriptors") {
                            vec![
                                ParameterDescriptor::new(1, "Mix", 0.5, 0.0, 1.0).map_err(
                                    |error| format!("fixture descriptor invalid: {error:?}"),
                                )?,
                                ParameterDescriptor::new(2, "Output", 0.0, 0.0, 1.0).map_err(
                                    |error| format!("fixture descriptor invalid: {error:?}"),
                                )?,
                            ]
                        } else {
                            Vec::new()
                        }
                    }
                    #[cfg(not(feature = "test-fixtures"))]
                    {
                        Vec::new()
                    }
                };
                #[cfg(windows)]
                let descriptors = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    plugin
                        .parameter_descriptors()
                        .map_err(|error| format!("VST2 parameter description failed: {error:?}"))?
                } else {
                    fixture_descriptors
                };
                #[cfg(not(windows))]
                let descriptors = fixture_descriptors;
                write_worker_message(&mut writer, &WorkerMessage::Parameters { descriptors })
                    .map_err(|error| format!("parameter description write failed: {error:?}"))?;
            }
            WorkerMessage::DescribePrograms => {
                #[cfg(windows)]
                let programs = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    plugin
                        .programs()
                        .map_err(|error| format!("VST2 program description failed: {error:?}"))?
                } else {
                    Vec::new()
                };
                #[cfg(not(windows))]
                let programs = Vec::new();
                write_worker_message(
                    &mut writer,
                    &WorkerMessage::Programs {
                        programs,
                        units: Vec::new(),
                    },
                )
                .map_err(|error| format!("program description write failed: {error:?}"))?;
            }
            WorkerMessage::SelectProgram { index } => {
                #[cfg(windows)]
                if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    plugin
                        .set_program(index)
                        .map_err(|error| format!("VST2 program selection failed: {error:?}"))?;
                }
                write_worker_message(&mut writer, &WorkerMessage::ProgramSelected { index })
                    .map_err(|error| format!("program selection write failed: {error:?}"))?;
            }
            WorkerMessage::ApplyPreset { bytes } => {
                // A preset the plugin refuses (bad file, another plugin's
                // preset, a value it declines) is answered and the worker
                // keeps processing: apply_preset already put the previous
                // program and state back. Only a failed rollback, which leaves
                // the plugin's settings unknown, stops the worker.
                #[cfg(windows)]
                let response = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    use audiorouter_plugin_host::vst2::Vst2LibraryError;
                    match audiorouter_plugin_host::vst2_preset::parse(&bytes) {
                        Err(error) => WorkerMessage::Failure {
                            code: format!("presetRejected: {error}"),
                        },
                        Ok(preset) => match plugin.apply_preset(&preset) {
                            Ok(()) => WorkerMessage::PresetApplied,
                            Err(Vst2LibraryError::PresetRollbackFailed) => {
                                return Err("VST2 preset failed and its rollback failed".into())
                            }
                            Err(Vst2LibraryError::PresetForAnotherPlugin) => {
                                WorkerMessage::Failure {
                                    code: "presetRejected: the preset belongs to another plugin"
                                        .into(),
                                }
                            }
                            Err(error) => WorkerMessage::Failure {
                                code: format!("presetRejected: {error:?}"),
                            },
                        },
                    }
                } else {
                    WorkerMessage::PresetApplied
                };
                #[cfg(not(windows))]
                let response = WorkerMessage::PresetApplied;
                write_worker_message(&mut writer, &response)
                    .map_err(|error| format!("preset applied write failed: {error:?}"))?;
            }
            WorkerMessage::DescribeEditor => {
                #[cfg(windows)]
                let descriptor = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    plugin
                        .editor_descriptor()
                        .map_err(|error| format!("VST2 editor description failed: {error:?}"))?
                } else {
                    audiorouter_plugin_host::EditorDescriptor::new(false, 0, 0)
                        .map_err(|error| format!("editor descriptor invalid: {error:?}"))?
                };
                #[cfg(not(windows))]
                let descriptor = audiorouter_plugin_host::EditorDescriptor::new(false, 0, 0)
                    .map_err(|error| format!("editor descriptor invalid: {error:?}"))?;
                write_worker_message(&mut writer, &WorkerMessage::Editor(descriptor))
                    .map_err(|error| format!("editor description write failed: {error:?}"))?;
            }
            WorkerMessage::EditorOpen {
                parent_window,
                parent_process_id,
                authorization_token,
            } => {
                #[cfg(windows)]
                let result = match vst2_editors.get(selected_instance) {
                    Some(editor) => usize::try_from(parent_window)
                        .map_err(|_| "invalid parent window".to_string())
                        .and_then(|parent| {
                            // The editor shows the processing instance itself.
                            editor.open(parent, parent_process_id, &authorization_token)
                        }),
                    None => Err("editorUnavailable".to_string()),
                };
                #[cfg(not(windows))]
                let result: Result<(), String> = Err("editorUnavailable".into());
                match result {
                    Ok(()) => write_worker_message(
                        &mut writer,
                        &WorkerMessage::EditorOpened { parent_window },
                    )
                    .map_err(|error| format!("editor open write failed: {error:?}"))?,
                    Err(error) => {
                        write_worker_message(&mut writer, &WorkerMessage::Failure { code: error })
                            .map_err(|write_error| {
                            format!("editor failure write failed: {write_error:?}")
                        })?
                    }
                }
            }
            WorkerMessage::EditorClose => {
                #[cfg(windows)]
                let result = vst2_editors.get(selected_instance).map_or_else(
                    || Err("editorUnavailable".to_string()),
                    Vst2EditorThread::close,
                );
                #[cfg(not(windows))]
                let result: Result<(), String> = Err("editorUnavailable".into());
                match result {
                    Ok(()) => write_worker_message(&mut writer, &WorkerMessage::EditorClosed)
                        .map_err(|error| format!("editor close write failed: {error:?}"))?,
                    Err(error) => {
                        write_worker_message(&mut writer, &WorkerMessage::Failure { code: error })
                            .map_err(|write_error| {
                            format!("editor failure write failed: {write_error:?}")
                        })?
                    }
                }
            }
            WorkerMessage::StateRestore { asset } => {
                #[cfg(windows)]
                if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    if let Err(error) = plugin.restore_state(&asset.bytes) {
                        write_worker_message(
                            &mut writer,
                            &WorkerMessage::Failure {
                                code: format!("vst2StateRestore:{error:?}"),
                            },
                        )
                        .map_err(|write_error| {
                            format!("VST2 state failure write failed: {write_error:?}")
                        })?;
                        continue;
                    }
                }
                state = Some(asset.clone());
                write_worker_message(&mut writer, &WorkerMessage::State { asset })
                    .map_err(|error| format!("state restore write failed: {error:?}"))?;
            }
            WorkerMessage::StateSave => {
                #[cfg(feature = "test-fixtures")]
                if _fixture_mode.as_deref() == Some("state-refused") {
                    write_worker_message(
                        &mut writer,
                        &WorkerMessage::Failure {
                            code: "StateSaveDeclined".into(),
                        },
                    )
                    .map_err(|error| format!("{error:?}"))?;
                    continue;
                }
                #[cfg(windows)]
                let plugin_asset = if let Some(plugin) = vst2_plugins.get_mut(selected_instance) {
                    match plugin.save_state() {
                        Ok(bytes) => Some(
                            PluginStateAsset::new(1, bytes)
                                .map_err(|error| format!("VST2 state asset invalid: {error:?}"))?,
                        ),
                        Err(error) => {
                            write_worker_message(
                                &mut writer,
                                &WorkerMessage::Failure {
                                    code: format!("vst2StateSave:{error:?}"),
                                },
                            )
                            .map_err(|write_error| {
                                format!("VST2 state failure write failed: {write_error:?}")
                            })?;
                            continue;
                        }
                    }
                } else {
                    None
                };
                #[cfg(not(windows))]
                let plugin_asset = None;
                let Some(asset) = plugin_asset.or_else(|| state.clone()) else {
                    write_worker_message(
                        &mut writer,
                        &WorkerMessage::Failure {
                            code: "stateUnavailable".into(),
                        },
                    )
                    .map_err(|error| format!("state failure write failed: {error:?}"))?;
                    continue;
                };
                write_worker_message(&mut writer, &WorkerMessage::State { asset })
                    .map_err(|error| format!("state save write failed: {error:?}"))?;
            }
            WorkerMessage::Shutdown => return Ok(()),
            _ => {
                write_worker_message(
                    &mut writer,
                    &WorkerMessage::Failure {
                        code: "unexpectedMessage".into(),
                    },
                )
                .map_err(|error| format!("failure write failed: {error:?}"))?;
                return Err("unexpected worker message".into());
            }
        }
    }
}

fn run_multi_bus(
    plugin_sha256: String,
    layout: WorkerAudioBusLayout,
    _fixture_mode: Option<&str>,
) -> Result<(), String> {
    if layout.output_buses().len() > layout.input_buses().len() {
        return Err("multi-bus fixture cannot synthesize missing output buses".into());
    }
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = BufWriter::new(stdout.lock());
    let mut frame_guard = WorkerFrameGuard::new();
    write_worker_message(
        &mut writer,
        &WorkerMessage::HelloBuses {
            protocol_version: WORKER_PROTOCOL_VERSION,
            plugin_sha256,
            layout: layout.clone(),
        },
    )
    .map_err(|error| format!("multi-bus hello write failed: {error:?}"))?;
    let mut scratch = Vec::new();
    let ready = read_worker_message_into(&mut reader, &mut scratch)
        .map_err(|error| format!("multi-bus ready read failed: {error:?}"))?;
    if ready != WorkerMessage::Ready {
        return Err("multi-bus worker requires Ready after HelloBuses".into());
    }
    #[cfg(feature = "test-fixtures")]
    if _fixture_mode == Some("hang") {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }
    loop {
        let message = read_worker_message_into(&mut reader, &mut scratch)
            .map_err(|error| format!("multi-bus message read failed: {error:?}"))?;
        match message {
            WorkerMessage::ProcessBuses {
                layout: message_layout,
                frames,
                parameters,
            } if message_layout == layout => {
                let frames = layout
                    .input_frames(frames)
                    .map_err(|error| format!("multi-bus input rejected: {error:?}"))?;
                validate_parameter_events_for_frame(&parameters, frames.frame_count())
                    .map_err(|error| format!("multi-bus parameters rejected: {error:?}"))?;
                if let Err(error) = frame_guard.accept(
                    frames
                        .frames()
                        .first()
                        .ok_or_else(|| "multi-bus input has no main bus".to_string())?,
                    worker_clock_tick(),
                ) {
                    write_worker_message(
                        &mut writer,
                        &WorkerMessage::Failure {
                            code: format!("multiBusIdentity:{error:?}"),
                        },
                    )
                    .map_err(|write_error| {
                        format!("multi-bus identity failure write failed: {write_error:?}")
                    })?;
                    return Err(format!("multi-bus identity rejected: {error:?}"));
                }
                #[cfg_attr(not(feature = "test-fixtures"), allow(unused_mut))]
                let mut output_frames: Vec<audiorouter_plugin_host::WorkerFrame> = frames
                    .frames()
                    .iter()
                    .take(layout.output_buses().len())
                    .cloned()
                    .collect();
                #[cfg(feature = "test-fixtures")]
                fixture_cost(_fixture_mode);
                #[cfg(feature = "test-fixtures")]
                if _fixture_mode == Some("echo-parameters") {
                    if let Some(frame) = output_frames.first_mut() {
                        if let Some(sample) = frame.samples.first_mut() {
                            *sample = parameters.len() as f32;
                        }
                    }
                }
                #[cfg(feature = "test-fixtures")]
                if _fixture_mode == Some("stale-identity") {
                    if let Some(frame) = output_frames.first_mut() {
                        frame.sequence = frame.sequence.saturating_add(1);
                    }
                }
                let output_frames = layout
                    .output_frames(output_frames)
                    .map_err(|error| format!("multi-bus output rejected: {error:?}"))?;
                write_worker_message(
                    &mut writer,
                    &WorkerMessage::ProcessedBuses {
                        layout: layout.clone(),
                        frames: output_frames.frames().to_vec(),
                    },
                )
                .map_err(|error| format!("multi-bus response write failed: {error:?}"))?;
            }
            // The owner polls the plugin's reported delay between quanta, as
            // the real VST3 worker does; the fixture has no delay of its own.
            WorkerMessage::Latency(latency) => {
                write_worker_message(&mut writer, &WorkerMessage::Latency(latency))
                    .map_err(|error| format!("multi-bus latency write failed: {error:?}"))?;
            }
            WorkerMessage::Shutdown => return Ok(()),
            _ => {
                write_worker_message(
                    &mut writer,
                    &WorkerMessage::Failure {
                        code: "multiBusUnexpectedMessage".into(),
                    },
                )
                .map_err(|error| format!("multi-bus failure write failed: {error:?}"))?;
                return Err("multi-bus worker rejected message".into());
            }
        }
    }
}

/// The fixture mode `cost-<n>us`: the fixture spends about `n` microseconds
/// of CPU on every quantum, like a plugin that takes half of a 2.67 ms
/// quantum or more.
#[cfg(feature = "test-fixtures")]
fn fixture_cost_us(mode: Option<&str>) -> Option<u64> {
    mode?
        .strip_prefix("cost-")?
        .strip_suffix("us")?
        .parse::<u64>()
        .ok()
        .filter(|micros| *micros <= 5_000)
}

#[cfg(feature = "test-fixtures")]
fn fixture_cost(mode: Option<&str>) {
    if let Some(micros) = fixture_cost_us(mode) {
        let until = std::time::Instant::now() + std::time::Duration::from_micros(micros);
        while std::time::Instant::now() < until {
            std::hint::spin_loop();
        }
    }
}

fn parse_arguments() -> Result<WorkerArguments, String> {
    let mut arguments = std::env::args().skip(1);
    let mut hash = None;
    let mut channels = None;
    let mut sample_rate_hz = None;
    let mut input_path = None;
    let mut output_path = None;
    let mut plugin_path = None;
    let mut shell_id = None;
    let mut input_buses = None;
    let mut output_buses = None;
    let mut instrument = false;
    #[cfg(feature = "test-fixtures")]
    let mut fixture_mode = None;
    #[cfg(not(feature = "test-fixtures"))]
    let fixture_mode: Option<String> = None;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--plugin-sha256" => hash = arguments.next(),
            "--channels" => {
                channels = Some(
                    arguments
                        .next()
                        .ok_or_else(|| "--channels requires a value".to_string())?
                        .parse::<u16>()
                        .map_err(|_| "--channels must be 1 or 2".to_string())?,
                )
            }
            "--sample-rate" => {
                sample_rate_hz = Some(
                    arguments
                        .next()
                        .ok_or_else(|| "--sample-rate requires a value".to_string())?
                        .parse::<u32>()
                        .map_err(|_| "--sample-rate must be an integer".to_string())?,
                )
            }
            "--input-path" => input_path = arguments.next().map(PathBuf::from),
            "--output-path" => output_path = arguments.next().map(PathBuf::from),
            "--plugin-path" => {
                plugin_path =
                    Some(PathBuf::from(arguments.next().ok_or_else(|| {
                        "--plugin-path requires a value".to_string()
                    })?));
            }
            "--input-buses" => input_buses = arguments.next(),
            "--output-buses" => output_buses = arguments.next(),
            "--instrument" => instrument = true,
            "--vst2-shell-id" => {
                let value = arguments.next().ok_or("--vst2-shell-id requires a value")?;
                shell_id = Some(
                    u32::from_str_radix(&value, 16)
                        .ok()
                        .filter(|id| *id != 0 && value.len() == 8)
                        .ok_or("--vst2-shell-id requires eight hex digits and a nonzero ID")?,
                );
            }
            "--fixture-mode" => {
                #[cfg(feature = "test-fixtures")]
                {
                    let mode = arguments
                        .next()
                        .ok_or_else(|| "--fixture-mode requires a value".to_string())?;
                    if fixture_cost_us(Some(mode.as_str())).is_none()
                        && !matches!(
                            mode.as_str(),
                            "crash"
                                | "hang"
                                | "invalid-output"
                                | "descriptors"
                                | "latency"
                                | "latency-steps"
                                | "echo-parameters"
                                | "stale-identity"
                                | "slow-load"
                                | "state-refused"
                        )
                    {
                        return Err("unsupported --fixture-mode".into());
                    }
                    fixture_mode = Some(mode);
                }
                #[cfg(not(feature = "test-fixtures"))]
                return Err("--fixture-mode is unavailable in this build".into());
            }
            _ => return Err(format!("unknown argument: {argument}")),
        }
    }
    let hash = hash.ok_or_else(|| "--plugin-sha256 is required".to_string())?;
    let channels = channels.ok_or_else(|| "--channels is required".to_string())?;
    if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("--plugin-sha256 must be 64 hexadecimal characters".into());
    }
    if !matches!(channels, 1 | 2) {
        return Err("--channels must be 1 or 2".into());
    }
    let sample_rate_hz = sample_rate_hz.unwrap_or(DEFAULT_WORKER_SAMPLE_RATE_HZ);
    if !(MIN_WORKER_SAMPLE_RATE_HZ..=MAX_WORKER_SAMPLE_RATE_HZ).contains(&sample_rate_hz) {
        return Err("--sample-rate must be between 8000 and 192000 Hz".into());
    }
    let multi_bus_layout = match (input_buses, output_buses) {
        (Some(input), Some(output)) => {
            if instrument || input_path.is_some() || output_path.is_some() {
                return Err("multi-bus mode requires an effect and cannot use shared paths".into());
            }
            let parse_buses = |value: String| -> Result<Vec<u16>, String> {
                let buses = value
                    .split(',')
                    .map(|bus| {
                        bus.parse::<u16>()
                            .map_err(|_| "bus channels must be 1 or 2".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if buses.is_empty() {
                    return Err("bus list must not be empty".into());
                }
                Ok(buses)
            };
            Some(
                WorkerAudioBusLayout::new(&parse_buses(input)?, &parse_buses(output)?)
                    .map_err(|error| format!("invalid multi-bus layout: {error:?}"))?,
            )
        }
        (None, None) => None,
        _ => return Err("--input-buses and --output-buses must be supplied together".into()),
    };
    if shell_id.is_some() && (plugin_path.is_none() || multi_bus_layout.is_some() || instrument) {
        return Err("VST2 shell selection requires a single-stream effect path".into());
    }
    match (input_path, output_path) {
        (Some(input), Some(output)) => Ok((
            hash,
            channels,
            sample_rate_hz,
            Some((input, output)),
            fixture_mode,
            plugin_path,
            multi_bus_layout,
            instrument,
            shell_id,
        )),
        (None, None) => Ok((
            hash,
            channels,
            sample_rate_hz,
            None,
            fixture_mode,
            plugin_path,
            multi_bus_layout,
            instrument,
            shell_id,
        )),
        _ => Err("--input-path and --output-path must be supplied together".into()),
    }
}

#[cfg(windows)]
fn process_vst2_frame(
    plugin: &mut Vst2Library,
    frame: &mut audiorouter_plugin_host::WorkerFrame,
    parameters: &[audiorouter_plugin_host::ParameterEvent],
    midi: &[audiorouter_plugin_host::MidiEvent],
    sample_rate_hz: u32,
) -> Result<(), String> {
    if plugin.is_shell() {
        return Err("select a VST2 shell sub-plugin before processing".into());
    }
    let channels = usize::from(frame.channels);
    let frames = frame.samples.len() / channels;
    if !channel_layouts_are_mappable(channels, plugin.output_channels()) {
        return Err(format!(
            "VST2 output channels {} do not match graph channels {channels}",
            plugin.output_channels()
        ));
    }
    let mut input_channels = vec![vec![0.0_f32; frames]; plugin.input_channels()];
    let mut output_channels = vec![vec![0.0_f32; frames]; plugin.output_channels()];
    spread_graph_to_plugin_inputs(&frame.samples, channels, &mut input_channels);
    process_vst2_planar(
        plugin,
        &input_channels,
        &mut output_channels,
        parameters,
        midi,
        sample_rate_hz,
    )?;
    fold_plugin_outputs_to_graph(&output_channels, channels, &mut frame.samples);
    Ok(())
}

#[cfg(windows)]
fn process_vst2_buses(
    plugin: &mut Vst2Library,
    layout: &WorkerAudioBusLayout,
    frames: &[audiorouter_plugin_host::WorkerFrame],
    parameters: &[audiorouter_plugin_host::ParameterEvent],
    sample_rate_hz: u32,
) -> Result<WorkerMessage, String> {
    plugin.apply_io_change();
    let buses = plugin
        .describe_buses()
        .map_err(|error| format!("{error:?}"))?;
    if buses.processing_layout().ok().as_ref() != Some(layout)
        || layout.input_buses().len() != 2
        || layout.output_buses().len() != 1
        || usize::from(buses.inputs[1].native_index) != usize::from(layout.input_buses()[0])
    {
        return Err("VST2 labelled sidechain layout does not match the bound buses".into());
    }
    let frame_count = frames[0].samples.len() / usize::from(frames[0].channels);
    let mut inputs = Vec::new();
    for frame in frames {
        let width = usize::from(frame.channels);
        inputs.extend((0..width).map(|channel| {
            frame
                .samples
                .iter()
                .skip(channel)
                .step_by(width)
                .copied()
                .collect()
        }));
    }
    let width = usize::from(layout.output_buses()[0]);
    let mut outputs = vec![vec![0.0; frame_count]; width];
    process_vst2_planar(
        plugin,
        &inputs,
        &mut outputs,
        parameters,
        &[],
        sample_rate_hz,
    )?;
    let mut output = frames[0].clone();
    output.channels = layout.output_buses()[0];
    output.samples.resize(frame_count * width, 0.0);
    fold_plugin_outputs_to_graph(&outputs, width, &mut output.samples);
    Ok(WorkerMessage::ProcessedBuses {
        layout: layout.clone(),
        frames: vec![output],
    })
}

#[cfg(windows)]
fn process_vst2_planar(
    plugin: &mut Vst2Library,
    input_channels: &[Vec<f32>],
    output_channels: &mut [Vec<f32>],
    parameters: &[audiorouter_plugin_host::ParameterEvent],
    midi: &[audiorouter_plugin_host::MidiEvent],
    sample_rate_hz: u32,
) -> Result<(), String> {
    let frames = output_channels[0].len();
    // A plugin that reported an I/O change is suspended and resumed first.
    plugin.apply_io_change();
    plugin
        .set_processing_format(
            sample_rate_hz as f32,
            i32::try_from(frames).map_err(|_| "frame count overflow")?,
        )
        .map_err(|error| format!("format setup failed: {error:?}"))?;
    let mut ordered_events = parameters.to_vec();
    ordered_events.sort_by_key(|event| event.sample_offset);
    for event in &ordered_events {
        if event.sample_offset >= frames {
            return Err(format!(
                "parameter sample offset {} exceeds block length {frames}",
                event.sample_offset
            ));
        }
    }
    if let Some(event) = midi
        .iter()
        .find(|event| event.sample_offset as usize >= frames)
    {
        return Err(format!(
            "MIDI sample offset {} exceeds block length {frames}",
            event.sample_offset
        ));
    }
    let mut segment_start = 0;
    let mut event_index = 0;
    while event_index < ordered_events.len() {
        let offset = ordered_events[event_index].sample_offset;
        if offset > segment_start {
            let inputs: Vec<&[f32]> = input_channels
                .iter()
                .map(|channel| &channel[segment_start..offset])
                .collect();
            let mut outputs: Vec<&mut [f32]> = output_channels
                .iter_mut()
                .map(|channel| &mut channel[segment_start..offset])
                .collect();
            plugin
                .send_midi(midi, segment_start, offset)
                .map_err(|error| format!("MIDI delivery failed: {error:?}"))?;
            plugin
                .process_replacing(&inputs, &mut outputs)
                .map_err(|error| format!("process callback failed: {error:?}"))?;
        }
        while event_index < ordered_events.len()
            && ordered_events[event_index].sample_offset == offset
        {
            let event = &ordered_events[event_index];
            plugin
                .set_parameter(event.parameter_id, event.normalized_value)
                .map_err(|error| format!("parameter update failed: {error:?}"))?;
            event_index += 1;
        }
        segment_start = offset;
    }
    if segment_start < frames {
        let inputs: Vec<&[f32]> = input_channels
            .iter()
            .map(|channel| &channel[segment_start..frames])
            .collect();
        let mut outputs: Vec<&mut [f32]> = output_channels
            .iter_mut()
            .map(|channel| &mut channel[segment_start..frames])
            .collect();
        plugin
            .send_midi(midi, segment_start, frames)
            .map_err(|error| format!("MIDI delivery failed: {error:?}"))?;
        plugin
            .process_replacing(&inputs, &mut outputs)
            .map_err(|error| format!("process callback failed: {error:?}"))?;
    }
    if output_channels
        .iter()
        .flat_map(|channel| channel.iter())
        .any(|sample| !sample.is_finite())
    {
        return Err("plugin produced a non-finite sample".into());
    }
    Ok(())
}

/// Whether a graph of `graph_channels` can use a plugin with
/// `plugin_outputs` outputs: the same count (any width), or a mono or stereo
/// graph with a plugin of any supported width, whose first one or two
/// channels carry the signal.
fn channel_layouts_are_mappable(graph_channels: usize, plugin_outputs: usize) -> bool {
    plugin_outputs == graph_channels
        || (matches!(graph_channels, 1 | 2) && (1..=64).contains(&plugin_outputs))
}

/// Copy interleaved graph audio into planar plugin inputs. Equal counts map
/// one to one; a mono graph feeds every plugin input; a stereo graph feeds a
/// mono plugin with (L+R)/2. Extra plugin inputs stay silent.
fn spread_graph_to_plugin_inputs(samples: &[f32], graph_channels: usize, inputs: &mut [Vec<f32>]) {
    let frames = samples.len() / graph_channels.max(1);
    for frame in 0..frames {
        let row = &samples[frame * graph_channels..(frame + 1) * graph_channels];
        match (graph_channels, inputs.len()) {
            (1, _) => inputs
                .iter_mut()
                .take(2)
                .for_each(|input| input[frame] = row[0]),
            (2, 1) => inputs[0][frame] = (row[0] + row[1]) * 0.5,
            _ => {
                for (channel, sample) in row.iter().enumerate() {
                    if let Some(input) = inputs.get_mut(channel) {
                        input[frame] = *sample;
                    }
                }
            }
        }
    }
}

/// Copy planar plugin outputs back to interleaved graph audio. Equal counts
/// map one to one; a mono graph takes the average of a stereo plugin; a
/// stereo graph duplicates a mono plugin.
fn fold_plugin_outputs_to_graph(outputs: &[Vec<f32>], graph_channels: usize, samples: &mut [f32]) {
    let frames = samples.len() / graph_channels.max(1);
    for frame in 0..frames {
        for channel in 0..graph_channels {
            samples[frame * graph_channels + channel] = match (graph_channels, outputs.len()) {
                (1, count) if count >= 2 => (outputs[0][frame] + outputs[1][frame]) * 0.5,
                (2, 1) => outputs[0][frame],
                _ => outputs[channel][frame],
            };
        }
    }
}

#[cfg(test)]
mod channel_mapping_tests {
    use super::*;

    #[test]
    fn a_mono_route_uses_a_stereo_plugin() {
        assert!(channel_layouts_are_mappable(1, 2) && channel_layouts_are_mappable(2, 1));
        assert!(channel_layouts_are_mappable(2, 4));
        // A wider graph keeps working with a plugin of the same width.
        assert!(channel_layouts_are_mappable(6, 6) && !channel_layouts_are_mappable(6, 2));
        let mut inputs = vec![vec![0.0; 3]; 2];
        spread_graph_to_plugin_inputs(&[0.1, 0.2, 0.3], 1, &mut inputs);
        assert_eq!(inputs, vec![vec![0.1, 0.2, 0.3]; 2]);
        let mut mono = vec![0.0; 3];
        fold_plugin_outputs_to_graph(&[vec![0.2, 0.4, 0.6], vec![0.4, 0.4, 0.2]], 1, &mut mono);
        assert!(mono
            .iter()
            .zip([0.3, 0.4, 0.4])
            .all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn a_stereo_route_uses_a_mono_plugin_and_equal_layouts_pass_through() {
        let mut inputs = vec![vec![0.0; 2]];
        spread_graph_to_plugin_inputs(&[0.2, 0.4, 1.0, 0.0], 2, &mut inputs);
        assert!(inputs[0]
            .iter()
            .zip([0.3, 0.5])
            .all(|(a, b)| (a - b).abs() < 1e-6));
        let mut stereo = vec![0.0; 4];
        fold_plugin_outputs_to_graph(&[vec![0.7, 0.9]], 2, &mut stereo);
        assert_eq!(stereo, vec![0.7, 0.7, 0.9, 0.9]);
        let mut same = vec![0.0; 4];
        fold_plugin_outputs_to_graph(&[vec![1.0, 2.0], vec![3.0, 4.0]], 2, &mut same);
        assert_eq!(same, vec![1.0, 3.0, 2.0, 4.0]);
    }
}

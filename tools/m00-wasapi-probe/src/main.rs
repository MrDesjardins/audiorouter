//! M00 WASAPI endpoint inventory and opt-in adapter smoke probe.
//!
//! The default inventory path does not capture audio, alter defaults, install
//! drivers, or write outside stdout. The explicit `adapter-smoke` mode opens
//! bounded production Rust capture/render clients, reads caller-owned capture
//! data, submits zero-valued caller-owned render buffers, then stops and resets
//! both streams. The separately named `adapter-route` mode is an opt-in,
//! endpoint-ID-selected digital route smoke for compatible 32-bit endpoints.
//! `adapter-bridge` directly exercises the bounded WASAPI scheduler bridge for
//! matching float32 endpoint formats.

use audiorouter_engine::{
    histogram_upper_bound_ns, AudioBlock, AudioTap, DriftController, Pcm16QuantumAdapter,
    ProcessingStage, RealtimeScheduler, RuntimeGeneration, RuntimeGraph, StreamingResampler,
};
use audiorouter_control::{
    FileRecorderConfig, FileRecorderFormat, RecorderWorker, StreamingFlacRecorderWorker,
};
use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_recording::WavFormat;
use audiorouter_windows_audio::{
    enumerate_active_endpoints, AudioError, EndpointDirection, EndpointMonitor,
    ProcessLoopbackCapture, ProcessLoopbackMode, SharedCapture, SharedRender,
    WasapiSchedulerBridge,
};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use windows::core::Result;
use windows::core::{implement, Interface};
use windows::Win32::Media::Audio::{
    eAll, ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_NOPERSIST, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, DEVICE_STATE_ACTIVE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, BLOB,
    CLSCTX_ALL, COINIT_MULTITHREADED,
};

fn graph_quantum_duration(sample_rate_hz: u32, frames: u64) -> Duration {
    let rate = u64::from(sample_rate_hz).max(1);
    let nanos = frames.saturating_mul(1_000_000_000).div_ceil(rate);
    Duration::from_nanos(nanos)
}
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::System::Variant::VT_BLOB;

#[derive(Default)]
struct ProbeTap {
    calls: std::sync::atomic::AtomicU64,
    non_finite_samples: std::sync::atomic::AtomicU64,
}

impl AudioTap for ProbeTap {
    fn on_processed_block(&self, _start_frame: u64, block: &AudioBlock) {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let invalid = (0..block.channels()).fold(0_u64, |count, channel| {
            count.saturating_add(
                block
                    .channel(channel)
                    .unwrap_or_default()
                    .iter()
                    .filter(|sample| !sample.is_finite())
                    .count() as u64,
            )
        });
        self.non_finite_samples
            .fetch_add(invalid, std::sync::atomic::Ordering::Relaxed);
    }
}

struct TemporaryRecordingRoot(std::path::PathBuf);

impl Drop for TemporaryRecordingRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("adapter-smoke") {
        let duration_ms = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        if let Err(error) = adapter_smoke(duration_ms, None, None, false) {
            eprintln!("adapter_smoke_error={error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("adapter-route") {
        let duration_ms = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        let capture_id = std::env::args().nth(3);
        let render_id = std::env::args().nth(4);
        if let Err(error) = adapter_smoke(
            duration_ms,
            capture_id.as_deref(),
            render_id.as_deref(),
            true,
        ) {
            eprintln!("adapter_route_error={error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("adapter-bridge") {
        let duration_ms = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        let capture_id = std::env::args().nth(3);
        let render_id = std::env::args().nth(4);
        if let Err(error) = adapter_bridge_smoke(
            duration_ms,
            capture_id.as_deref(),
            render_id.as_deref(),
        ) {
            eprintln!("adapter_bridge_error={error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("raw-capture-init") {
        let endpoint_id = std::env::args().nth(2).ok_or_else(|| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "capture endpoint ID is required",
            )
        })?;
        if let Err(error) = raw_capture_initialize(&endpoint_id) {
            eprintln!("raw_capture_init_error={error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("adapter-control-route") {
        let duration_ms = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        let capture_id = std::env::args().nth(3);
        let render_id = std::env::args().nth(4);
        if let (Some(capture_id), Some(render_id)) = (capture_id, render_id) {
            if let Err(error) = adapter_control_route(duration_ms, &capture_id, &render_id, None, None) {
                eprintln!("adapter_control_route_error={error}");
                std::process::exit(1);
            }
        } else {
            eprintln!("adapter_control_route_error=capture and render endpoint IDs are required");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("adapter-control-vst2-route") {
        let duration_ms = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        let capture_id = std::env::args().nth(3);
        let render_id = std::env::args().nth(4);
        let plugin_path = std::env::args().nth(5);
        let parameter_id_arg = std::env::args().nth(6);
        let parameter_value_arg = std::env::args().nth(7);
        let parameter = match (parameter_id_arg, parameter_value_arg) {
            (None, None) => Some(None),
            (Some(id), Some(value)) => id.parse::<u32>().ok().zip(value.parse::<f32>().ok()).map(Some),
            _ => None,
        };
        if let (Some(capture_id), Some(render_id), Some(plugin_path), Some(parameter)) =
            (capture_id, render_id, plugin_path, parameter)
        {
            if let Err(error) = adapter_control_route(
                duration_ms,
                &capture_id,
                &render_id,
                Some(&plugin_path),
                parameter,
            ) {
                eprintln!("adapter_control_vst2_route_error={error}");
                std::process::exit(1);
            }
        } else {
            eprintln!("adapter_control_vst2_route_error=capture ID, render ID, and explicit VST2 plugin path are required");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args().nth(1).as_deref() == Some("process-loopback") {
        let duration_ms = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(500);
        let mode = if std::env::args().nth(3).as_deref() == Some("exclude") {
            ProcessLoopbackMode::ExcludeTargetTree
        } else {
            ProcessLoopbackMode::IncludeTargetTree
        };
        if let Err(error) = process_loopback_smoke(duration_ms, mode) {
            eprintln!("process_loopback_error={error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // SAFETY: CoInitializeEx takes no pointers. CoUninitialize runs only after it
    // succeeded and after `enumerate` has returned, so every COM interface that
    // function created has already been released.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let result = enumerate();
        CoUninitialize();
        result
    }
}

fn scanned_vst2_node(
    control: &mut audiorouter_control::ControlPlane,
    plugin_path: &str,
    channels: u8,
    parameter: Option<(u32, f32)>,
) -> std::result::Result<(Node, String), String> {
    let selected_path = std::path::Path::new(plugin_path);
    if !selected_path.is_absolute() {
        return Err("VST2 plugin path must be absolute".into());
    }
    let selected_path = std::fs::canonicalize(selected_path)
        .map_err(|error| format!("VST2 plugin path could not be resolved: {error}"))?;
    let directory = selected_path
        .parent()
        .ok_or_else(|| "VST2 plugin path has no parent directory".to_owned())?;
    let directory_text = directory.to_string_lossy().into_owned();
    let selected_path_text = selected_path.to_string_lossy().into_owned();
    let response = control.dispatch(audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!(1)),
        method: "plugins.scan".into(),
        params: Some(serde_json::json!({ "directory": directory_text })),
    });
    let inventory = response.result.ok_or_else(|| {
        response
            .error
            .map_or_else(|| "VST2 plugin scan failed".to_owned(), |error| error.message)
    })?;
    let entry = inventory
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .find(|entry| {
            entry.get("path").and_then(serde_json::Value::as_str)
                == Some(selected_path_text.as_str())
        })
        .ok_or_else(|| "selected VST2 binary was not returned by the exact directory scan".to_owned())?;
    let identity = entry
        .get("identity")
        .filter(|identity| !identity.is_null())
        .ok_or_else(|| {
            entry
                .get("error")
                .and_then(serde_json::Value::as_str)
                .map_or_else(
                    || "selected VST2 binary has no verified plugin identity".to_owned(),
                    |error| format!("selected VST2 binary is unsupported: {error}"),
                )
        })?;
    if identity.get("format").and_then(serde_json::Value::as_str) != Some("vst2")
        || identity
            .get("architecture")
            .and_then(serde_json::Value::as_str)
            != Some("x64")
        || identity
            .get("compatibility")
            .and_then(serde_json::Value::as_str)
            != Some("supportedVst2X64Gated")
    {
        return Err("selected plugin is not an approved x64 VST2 audio effect".into());
    }
    let fingerprint = identity
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "selected VST2 identity has no SHA-256 fingerprint".to_owned())?;
    let parameters_response = control.dispatch(audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!(2)),
        method: "plugins.parameters".into(),
        params: Some(serde_json::json!({ "path": selected_path_text.clone() })),
    });
    let parameters = parameters_response.result.ok_or_else(|| {
        parameters_response.error.map_or_else(
            || "selected VST2 parameters could not be described".to_owned(),
            |error| format!("selected VST2 parameters could not be described: {}", error.message),
        )
    })?;
    println!(
        "adapter_control_plugin_parameters={}",
        serde_json::to_string(&parameters).unwrap_or_else(|_| "<serialization failed>".into())
    );
    let selected_parameter = parameter
        .map(|(parameter_id, value)| {
            let descriptor = parameters
                .get("parameters")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .find(|descriptor| {
                    descriptor.get("parameterId").and_then(serde_json::Value::as_u64)
                        == Some(u64::from(parameter_id))
                })
                .ok_or_else(|| format!("plugin parameter ID {parameter_id} is not exposed"))?;
            let minimum = descriptor.get("minimum").and_then(serde_json::Value::as_f64)
                .ok_or_else(|| format!("plugin parameter ID {parameter_id} has no minimum"))?;
            let maximum = descriptor.get("maximum").and_then(serde_json::Value::as_f64)
                .ok_or_else(|| format!("plugin parameter ID {parameter_id} has no maximum"))?;
            if !value.is_finite() || f64::from(value) < minimum || f64::from(value) > maximum {
                return Err(format!("plugin parameter ID {parameter_id} value is outside {minimum}..={maximum}"));
            }
            let title = descriptor.get("title").and_then(serde_json::Value::as_str).unwrap_or("unnamed");
            println!("adapter_control_plugin_parameter_set id={parameter_id} title={title} normalized_value={value}");
            Ok((parameter_id, value))
        })
        .transpose()?;
    // VST3 class IDs come from the bundle metadata. VST2 has no equivalent
    // static class ID in this scanner; the UI already uses this explicit
    // placeholder, while activation authorization is the exact path+SHA-256.
    let class_id = identity
        .get("classIds")
        .and_then(serde_json::Value::as_array)
        .and_then(|class_ids| class_ids.first())
        .and_then(serde_json::Value::as_str)
        .filter(|class_id| !class_id.is_empty())
        .unwrap_or("default");
    let plugin_node = Node {
        id: EntityId::new("plugin"),
        kind: NodeKind::Plugin,
        type_version: 1,
        name: "Selected VST2 worker".into(),
        enabled: true,
        bypass: false,
        parameters: serde_json::Map::from_iter([
            ("path".into(), serde_json::json!(selected_path_text)),
            ("format".into(), serde_json::json!("vst2")),
            ("fingerprint".into(), serde_json::json!(fingerprint)),
            ("classId".into(), serde_json::json!(class_id)),
        ].into_iter().chain(selected_parameter.map(|(id, value)| (format!("pluginParameter:{id}"), serde_json::json!(value))))),
        ports: vec![
            Port {
                name: "in".into(),
                direction: PortDirection::Input,
                channels,
            },
            Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels,
            },
        ],
    };
    Ok((plugin_node, fingerprint.to_owned()))
}

fn probe_recorder_action(
    control: &mut audiorouter_control::ControlPlane,
    session_id: &audiorouter_domain::EntityId,
    method: &str,
    frame: Option<u64>,
) -> std::result::Result<(), String> {
    let mut params = serde_json::json!({
        "sessionId": session_id.as_str(),
        "nodeId": "recorder",
        "idempotencyKey": format!("probe-{method}"),
    });
    if let Some(frame) = frame {
        params["frame"] = serde_json::json!(frame);
    }
    let response = control.dispatch(audiorouter_protocol::JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(serde_json::json!(method)),
        method: method.into(),
        params: Some(params),
    });
    match (response.result, response.error) {
        (_, Some(error)) => Err(format!("{method}: {}", error.message)),
        (Some(_), None) => Ok(()),
        (None, None) => Err(format!("{method}: missing result")),
    }
}

fn adapter_control_route(
    duration_ms: u64,
    capture_id: &str,
    render_id: &str,
    plugin_path: Option<&str>,
    plugin_parameter: Option<(u32, f32)>,
) -> std::result::Result<(), String> {
    // Extended from an original 2,000 ms cap to accommodate NFR-02
    // mic-to-virtual-capture latency measurement, which needs the route
    // alive for the full duration of an external 1,000-impulse capture
    // correlation run (tools/m00-native-wasapi-probe's capture-loopback
    // mode); still bounded so a guarded live-audio call cannot run
    // indefinitely.
    if !(100..=12_000).contains(&duration_ms) {
        return Err("duration must be between 100 and 12000 ms".into());
    }
    let mut monitor = EndpointMonitor::start().map_err(|error| format!("monitor: {error:?}"))?;
    let capture_info = monitor
        .snapshot()
        .iter()
        .find(|endpoint| endpoint.id == capture_id && endpoint.direction == EndpointDirection::Capture)
        .cloned()
        .ok_or_else(|| "capture endpoint is not present in the exact monitor snapshot".to_owned())?;
    let render_info = monitor
        .snapshot()
        .iter()
        .find(|endpoint| endpoint.id == render_id && endpoint.direction == EndpointDirection::Render)
        .cloned()
        .ok_or_else(|| "render endpoint is not present in the exact monitor snapshot".to_owned())?;
    if capture_info.channels != render_info.channels {
        return Err("capture/render channel counts do not match".into());
    }
    let channels = usize::from(capture_info.channels);
    let channel_count = u8::try_from(channels).map_err(|_| "endpoint has too many channels")?;
    let capture = SharedCapture::open_refreshed_bound(&mut monitor, &capture_info, 1_000_000)
        .map_err(|error| format!("capture open: {error:?}"))?;
    let render = SharedRender::open_refreshed_bound(&mut monitor, &render_info, 1_000_000)
        .map_err(|error| format!("render open: {error:?}"))?;
    let bridge = WasapiSchedulerBridge::new_for_endpoints(
        8,
        &capture_info,
        &render_info,
        128,
        4_096,
    )
    .map_err(|error| format!("bridge: {error:?}"))?;
    let worker = audiorouter_windows_audio::WasapiEndpointWorker::new(capture, render, bridge);
    let session_id = EntityId::new("native-control-probe");
    let input_id = EntityId::new("input");
    let gain_id = EntityId::new("gain");
    let recorder_id = EntityId::new("recorder");
    let output_id = EntityId::new("output");
    let mut control = audiorouter_control::ControlPlane::default();
    let plugin_info = if let Some(plugin_path) = plugin_path {
        Some(scanned_vst2_node(
            &mut control,
            plugin_path,
            channel_count,
            plugin_parameter,
        )?)
    } else {
        None
    };
    let ports = |direction| {
        vec![Port {
            name: "main".into(),
            direction,
            channels: channel_count,
        }]
    };
    let session = Session {
        id: session_id.clone(),
        name: "native control probe".into(),
        schema_version: 1,
        revision: 0,
        nodes: {
            let mut nodes = vec![
            Node {
                id: input_id.clone(),
                kind: NodeKind::PhysicalInput,
                type_version: 1,
                name: "probe input".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: ports(PortDirection::Output),
            },
            Node {
                id: gain_id.clone(),
                kind: NodeKind::Gain,
                type_version: 1,
                name: "probe gain".into(),
                enabled: true,
                bypass: false,
                parameters: serde_json::Map::from_iter([(
                    "gainDb".into(),
                    serde_json::json!(-6.0),
                )]),
                ports: vec![
                    Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: channel_count,
                    },
                    Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: channel_count,
                    },
                ],
            },
            Node {
                id: recorder_id.clone(),
                kind: NodeKind::Recorder,
                type_version: 1,
                name: "probe recorder".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![
                    Port {
                        name: "in".into(),
                        direction: PortDirection::Input,
                        channels: channel_count,
                    },
                    Port {
                        name: "out".into(),
                        direction: PortDirection::Output,
                        channels: channel_count,
                    },
                ],
            },
            Node {
                id: output_id.clone(),
                kind: NodeKind::PhysicalOutput,
                type_version: 1,
                name: "probe output".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: ports(PortDirection::Input),
            },
            ];
            if let Some((plugin_node, _)) = &plugin_info {
                nodes.insert(2, plugin_node.clone());
            }
            nodes
        },
        edges: {
            let mut edges = vec![
            Edge {
                id: EntityId::new("probe-input-recorder"),
                source_node: input_id,
                source_port: "main".into(),
                destination_node: gain_id.clone(),
                destination_port: "in".into(),
                matrix: (0..channels)
                    .flat_map(|row| {
                        (0..channels).map(move |column| {
                            if row == column { 1.0 } else { 0.0 }
                        })
                    })
                    .collect(),
                enabled: true,
            },
            Edge {
                id: EntityId::new("probe-gain-recorder"),
                source_node: gain_id.clone(),
                source_port: "out".into(),
                destination_node: recorder_id.clone(),
                destination_port: "in".into(),
                matrix: (0..channels)
                    .flat_map(|row| {
                        (0..channels).map(move |column| {
                            if row == column { 1.0 } else { 0.0 }
                        })
                    })
                    .collect(),
                enabled: true,
            },
            Edge {
                id: EntityId::new("probe-recorder-output"),
                source_node: recorder_id.clone(),
                source_port: "out".into(),
                destination_node: output_id,
                destination_port: "main".into(),
                matrix: (0..channels)
                    .flat_map(|row| {
                        (0..channels).map(move |column| {
                            if row == column { 1.0 } else { 0.0 }
                        })
                    })
                    .collect(),
                enabled: true,
            },
            ];
            if let Some((plugin_node, _)) = &plugin_info {
                edges[1] = Edge {
                    id: EntityId::new("probe-gain-plugin"),
                    source_node: gain_id.clone(),
                    source_port: "out".into(),
                    destination_node: plugin_node.id.clone(),
                    destination_port: "in".into(),
                    matrix: (0..channels)
                        .flat_map(|row| {
                            (0..channels).map(move |column| {
                                if row == column { 1.0 } else { 0.0 }
                            })
                        })
                        .collect(),
                    enabled: true,
                };
                edges.insert(
                    2,
                    Edge {
                        id: EntityId::new("probe-plugin-recorder"),
                        source_node: plugin_node.id.clone(),
                        source_port: "out".into(),
                        destination_node: recorder_id.clone(),
                        destination_port: "in".into(),
                        matrix: (0..channels)
                            .flat_map(|row| {
                                (0..channels).map(move |column| {
                                    if row == column { 1.0 } else { 0.0 }
                                })
                            })
                            .collect(),
                        enabled: true,
                    },
                );
            }
            edges
        },
    };
    let recording_root = std::env::temp_dir().join(format!(
        "audiorouter-control-route-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&recording_root)
        .map_err(|error| format!("recording root: {error}"))?;
    let _recording_root = TemporaryRecordingRoot(recording_root.clone());
    control
        .insert_session(session)
        .map_err(|error| format!("session insert: {error:?}"))?;
    control
        .configure_recording_root(&recording_root)
        .map_err(|error| format!("recording root configuration: {error:?}"))?;
    let recording_path = control
        .create_and_attach_configured_file_recorder_to_node(
            session_id.clone(),
            EntityId::new("recorder"),
            &FileRecorderConfig {
                version: audiorouter_control::FILE_RECORDER_CONFIG_VERSION,
                session_id: session_id.as_str(),
                recorder_id: "recorder",
                sequence: 0,
                format: FileRecorderFormat::Wav(WavFormat::Pcm16),
                channels: capture_info.channels,
                sample_rate: capture_info.sample_rate_hz,
                dither: false,
                queue_capacity: 8,
                maximum_chunks_per_pass: 64,
            },
        )
        .map_err(|error| format!("recorder creation: {error:?}"))?;
    probe_recorder_action(&mut control, &session_id, "recorders.arm", None)?;
    probe_recorder_action(&mut control, &session_id, "recorders.start", Some(0))?;
    control
        .attach_native_endpoint_worker(session_id.clone(), worker)
        .map_err(|error| format!("worker attach: {error:?}"))?;
    let started = control
        .session_start(&session_id)
        .map_err(|error| format!("session start: {error:?}"))?;
    let generation = started
        .get("generation")
        .and_then(|value| value.as_u64())
        .ok_or_else(|| "session start did not return a generation".to_owned())?;
    control
        .activate_native_graph(&session_id, generation, capture_info.sample_rate_hz)
        .map_err(|error| format!("graph activation: {error:?}"))?;
    if control
        .pump_native_endpoint_worker_with_bound_taps(&session_id, generation + 1, 64)
        .is_ok()
    {
        return Err("stale native generation was not rejected".into());
    }
    let started_at = std::time::Instant::now();
    let mut packets = 0_u64;
    let mut captured_frames = 0_u64;
    let mut processed_quanta = 0_u64;
    let mut rendered_frames = 0_u64;
    while started_at.elapsed() < Duration::from_millis(duration_ms) {
        let result = control
            .pump_native_endpoint_worker_with_bound_taps(&session_id, generation, 64)
            .map_err(|error| format!("native pump: {error:?}"))?;
        packets = packets.saturating_add(result["packets"].as_u64().unwrap_or(0));
        captured_frames = captured_frames.saturating_add(result["capturedFrames"].as_u64().unwrap_or(0));
        processed_quanta = processed_quanta.saturating_add(result["processedQuanta"].as_u64().unwrap_or(0));
        rendered_frames = rendered_frames.saturating_add(result["renderedFrames"].as_u64().unwrap_or(0));
        std::thread::sleep(Duration::from_millis(1));
    }
    let plugin_health = if plugin_info.is_some() {
        let diagnostics = control.dispatch(audiorouter_protocol::JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(serde_json::json!(3)),
            method: "system.diagnostics".into(),
            params: Some(serde_json::json!({})),
        });
        let diagnostics = diagnostics.result.ok_or_else(|| {
            diagnostics.error.map_or_else(
                || "plugin worker diagnostics were unavailable".to_owned(),
                |error| error.message,
            )
        })?;
        let health = diagnostics
            .get("nodeTelemetry")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .find(|node| node.get("nodeId").and_then(serde_json::Value::as_str) == Some("plugin"))
            .and_then(|node| node.get("plugin"))
            .filter(|health| !health.is_null())
            .ok_or_else(|| "selected VST2 worker health telemetry was unavailable".to_owned())?;
        let state = health
            .get("state")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let failure_count = health
            .get("failureCount")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(u64::MAX);
        if state != "running" || failure_count != 0 {
            return Err(format!(
                "selected VST2 worker was not healthy after live routing: state={state} failure_count={failure_count}"
            ));
        }
        Some((state.to_owned(), failure_count))
    } else {
        None
    };
    probe_recorder_action(
        &mut control,
        &session_id,
        "recorders.stop",
        Some(captured_frames.max(128)),
    )?;
    control
        .session_stop(&session_id)
        .map_err(|error| format!("session stop: {error:?}"))?;
    let lifecycle = control.native_endpoint_lifecycle_telemetry();
    control
        .detach_native_endpoint_worker()
        .map_err(|error| format!("worker detach: {error:?}"))?;
    let recording_bytes = std::fs::metadata(&recording_path)
        .map_err(|error| format!("recording metadata: {error}"))?
        .len();
    if recording_bytes <= 44 {
        return Err(format!(
            "recorder tap produced an empty or header-only file: {recording_bytes} bytes"
        ));
    }
    if packets == 0 || captured_frames == 0 || processed_quanta == 0 || rendered_frames == 0 {
        return Err(format!(
            "control route reported no complete audio work: packets={packets} captured_frames={captured_frames} processed_quanta={processed_quanta} rendered_frames={rendered_frames}"
        ));
    }
    if let (Some((plugin_node, fingerprint)), Some((state, failure_count))) =
        (&plugin_info, plugin_health)
    {
        println!(
            "adapter_control_plugin plugin_node={} plugin_worker_state={} plugin_failure_count={} plugin_sha256={}",
            plugin_node.id.as_str(), state, failure_count, fingerprint
        );
    }
    println!(
        "adapter_control_route route=true generation={generation} packets={packets} captured_frames={captured_frames} processed_quanta={processed_quanta} rendered_frames={rendered_frames} recording_bytes={recording_bytes} start_attempts={} successful_starts={} stop_attempts={} successful_stops={} reset_successes={} rejected_pumps={} capture_rate_hz={} render_rate_hz={}",
        lifecycle["startAttempts"],
        lifecycle["successfulStarts"],
        lifecycle["stopAttempts"],
        lifecycle["successfulStops"],
        lifecycle["resetSuccesses"],
        lifecycle["rejectedPumps"],
        capture_info.sample_rate_hz, render_info.sample_rate_hz
    );
    Ok(())
}

fn process_loopback_smoke(
    duration_ms: u64,
    mode: ProcessLoopbackMode,
) -> std::result::Result<u32, AudioError> {
    if !(100..=2_000).contains(&duration_ms) {
        return Err(AudioError::InvalidFrameSize);
    }
    let mut capture = ProcessLoopbackCapture::open(
        // SAFETY: GetCurrentProcessId has no preconditions and takes no pointers.
        unsafe { windows::Win32::System::Threading::GetCurrentProcessId() },
        mode,
    )?;
    capture.start()?;
    let mut buffer = vec![0u8; 65_536];
    let mut pcm16 = vec![0i16; buffer.len() / 2];
    let mut quantum = Pcm16QuantumAdapter::new(2).map_err(|_| AudioError::InvalidFrameSize)?;
    let mut source_block = AudioBlock::new(2, 128).map_err(|_| AudioError::InvalidFrameSize)?;
    let mut engine_block = AudioBlock::new(2, 128).map_err(|_| AudioError::InvalidFrameSize)?;
    // Process-loopback is opened in a caller-owned 44.1 kHz PCM16 format while
    // the graph is fixed at 48 kHz. Keep the clock-domain conversion explicit;
    // this probe does not claim long-term drift correction because it has no
    // independent render clock.
    let mut resampler =
        StreamingResampler::new(2, 1024).map_err(|_| AudioError::InvalidFrameSize)?;
    let resample_ratio = 44_100.0_f64 / 48_000.0_f64;
    let scheduler = RealtimeScheduler::new(8, 2, 128).map_err(|_| AudioError::InvalidFrameSize)?;
    let generation = RuntimeGeneration::new(1);
    let _ = scheduler.publish(RuntimeGraph::prepare(
        generation,
        vec![ProcessingStage::Gain { linear: 0.5 }],
    ));
    let started = std::time::Instant::now();
    let mut packets = 0u32;
    let mut source_frames = 0u32;
    let mut engine_frames = 0u32;
    let mut quantum_blocks = 0u32;
    while started.elapsed() < std::time::Duration::from_millis(duration_ms) {
        if capture.wait_for_data(10)? {
            while let Some(packet) = capture.read_packet(&mut buffer)? {
                packets = packets.saturating_add(1);
                source_frames = source_frames.saturating_add(packet.frames);
                let sample_count = packet.frames as usize * capture.bytes_per_frame() / 2;
                if sample_count > pcm16.len() || capture.bytes_per_frame() != 4 {
                    return Err(AudioError::InvalidFrameSize);
                }
                for (sample, bytes) in pcm16[..sample_count]
                    .iter_mut()
                    .zip(buffer[..sample_count * 2].chunks_exact(2))
                {
                    *sample = i16::from_ne_bytes([bytes[0], bytes[1]]);
                }
                let mut offset = 0usize;
                while offset < packet.frames as usize {
                    let consumed = quantum
                        .push_packet(&pcm16[offset * 2..sample_count])
                        .map_err(|_| AudioError::InvalidFrameSize)?;
                    offset += consumed;
                    if consumed == 0 {
                        if !quantum
                            .pop_into(&mut source_block)
                            .map_err(|_| AudioError::InvalidFrameSize)?
                        {
                            return Err(AudioError::InvalidFrameSize);
                        }
                        let accepted = resampler
                            .push(&source_block)
                            .map_err(|_| AudioError::InvalidFrameSize)?;
                        if accepted != source_block.frames() {
                            return Err(AudioError::BufferTooSmall {
                                required: source_block.frames(),
                                available: accepted,
                            });
                        }
                        loop {
                            let produced = resampler
                                .process(&mut engine_block, resample_ratio)
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            if produced == 0 {
                                break;
                            }
                            if produced != engine_block.frames() {
                                return Err(AudioError::InvalidFrameSize);
                            }
                            quantum_blocks = quantum_blocks.saturating_add(1);
                            engine_frames =
                                engine_frames.saturating_add(engine_block.frames() as u32);
                            let mut input =
                                scheduler
                                    .acquire_input()
                                    .ok_or(AudioError::BufferTooSmall {
                                        required: 128,
                                        available: 0,
                                    })?;
                            input
                                .copy_from(&engine_block)
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            scheduler
                                .submit_input(input)
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            let processed = scheduler
                                .process_once()
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            if processed != Some(generation) {
                                return Err(AudioError::InvalidFrameSize);
                            }
                            let output = scheduler
                                .receive_output_for_generation(generation)
                                .ok_or(AudioError::InvalidFrameSize)?;
                            scheduler
                                .output()
                                .try_recycle(output)
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                        }
                    }
                }
            }
        }
    }
    capture.stop()?;
    let telemetry = capture.telemetry();
    let scheduler_telemetry = scheduler.telemetry();
    println!(
        "process_loopback mode={} source_rate_hz=44100 engine_rate_hz=48000 resample_ratio={:.8} bytes_per_frame={} packets={} source_frames={} engine_frames={} quantum_blocks={} scheduler_generation={} waits={} timeouts={} packet_min_frames={} packet_max_frames={} silent_packets={} rejected_packets={} resampler_queued_frames={} scheduler_processed_quanta={} scheduler_xruns={} scheduler_input_overruns={} scheduler_input_underruns={} scheduler_output_overruns={} scheduler_output_underruns={}",
        match mode {
            ProcessLoopbackMode::IncludeTargetTree => "include",
            ProcessLoopbackMode::ExcludeTargetTree => "exclude",
        },
        resample_ratio,
        capture.bytes_per_frame(),
        packets,
        source_frames,
        engine_frames,
        quantum_blocks,
        generation.value(),
        telemetry.wait_calls,
        telemetry.wait_timeouts,
        telemetry.minimum_packet_frames,
        telemetry.maximum_packet_frames,
        telemetry.silent_packets,
        telemetry.rejected_packets,
        resampler.queued_frames(),
        scheduler_telemetry.processed_quanta,
        scheduler_telemetry.xruns,
        scheduler_telemetry.input_overruns,
        scheduler_telemetry.input_underruns,
        scheduler_telemetry.output_overruns,
        scheduler_telemetry.output_underruns
    );
    if source_frames == 0 || engine_frames == 0 {
        return Err(AudioError::InvalidFrameSize);
    }
    Ok(engine_frames)
}

fn adapter_smoke(
    duration_ms: u64,
    capture_id: Option<&str>,
    render_id: Option<&str>,
    route: bool,
) -> std::result::Result<(), AudioError> {
    let endpoints = enumerate_active_endpoints()?;
    let capture_info = select_endpoint(&endpoints, EndpointDirection::Capture, capture_id)
        .ok_or_else(|| {
            AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80070490u32 as i32),
                "no active capture endpoint",
            ))
        })?;
    let render_info = select_endpoint(&endpoints, EndpointDirection::Render, render_id)
        .ok_or_else(|| {
            AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80070490u32 as i32),
                "no active render endpoint",
            ))
        })?;
    let capture_bytes_per_frame = capture_info.bytes_per_frame()?;
    let render_bytes_per_frame = render_info.bytes_per_frame()?;
    if capture_bytes_per_frame == 0 || render_bytes_per_frame == 0 {
        return Err(AudioError::InvalidFrameSize);
    }
    if !capture_info.is_ieee_float32() || capture_info.channels > 2 {
        return Err(AudioError::InvalidFrameSize);
    }
    if route
        && (!render_info.is_ieee_float32() || render_info.channels == 0 || render_info.channels > 2)
    {
        return Err(AudioError::InvalidFrameSize);
    }
    let mut monitor = EndpointMonitor::start()?;
    let mut capture = SharedCapture::open_refreshed_bound(&mut monitor, capture_info, 1_000_000)?;
    let mut render = SharedRender::open_refreshed_bound(&mut monitor, render_info, 1_000_000)?;
    let scheduler = RealtimeScheduler::new(8, usize::from(capture_info.channels), 128)
        .map_err(|_| AudioError::InvalidFrameSize)?;
    let generation = RuntimeGeneration::new(1);
    let _ = scheduler.publish(RuntimeGraph::prepare(
        generation,
        vec![ProcessingStage::Gain { linear: 0.5 }],
    ));
    capture.start()?;
    render.start()?;
    let result = (|| {
        let deadline = std::time::Instant::now()
            .checked_add(std::time::Duration::from_millis(duration_ms))
            .unwrap_or_else(std::time::Instant::now);
        let mut capture_packets = 0u32;
        let mut capture_frames = 0u32;
        let mut capture_bytes = 0usize;
        let mut scheduler_frames = 0u32;
        let mut graph_blocks = 0u32;
        let mut render_frames = 0u32;
        let mut destination = vec![0u8; 1_048_576];
        let render_source = vec![0u8; 1_048_576];
        // Keep a finite carry queue for a render period that is temporarily
        // smaller than a processed block. At 64 graph blocks this is bounded
        // to roughly 170 ms for stereo float32, and exhaustion fails closed.
        let render_pending_capacity = 64 * 128 * render_bytes_per_frame;
        let mut render_pending = vec![0u8; render_pending_capacity];
        let mut render_pending_bytes = 0usize;
        let mut staging = vec![0u8; 128 * capture_bytes_per_frame];
        let mut source_block = AudioBlock::new(usize::from(capture_info.channels), 128)
            .map_err(|_| AudioError::InvalidFrameSize)?;
        let mut pending_frames = 0usize;
        let mut routed_frames = 0u32;
        let mut drift = (capture_info.sample_rate_hz != render_info.sample_rate_hz)
            // Keep the controller target at the midpoint of the bounded
            // resampler FIFO so both clock directions have room to recover.
            .then(|| {
                DriftController::new(
                    capture_info.sample_rate_hz,
                    render_info.sample_rate_hz,
                    512,
                    100.0,
                )
            })
            .transpose()
            .map_err(|_| AudioError::InvalidFrameSize)?;
        let mut streaming_resampler = (capture_info.sample_rate_hz != render_info.sample_rate_hz)
            .then(|| StreamingResampler::new(usize::from(capture_info.channels), 1024))
            .transpose()
            .map_err(|_| AudioError::InvalidFrameSize)?;
        while std::time::Instant::now() < deadline {
            let mut render_submitted = false;
            let mut render_submitted_frames = 0u32;
            if capture.wait_for_data(10)? {
                while let Some((packet, bytes)) =
                    capture.next_packet_into(&mut destination, capture_bytes_per_frame)?
                {
                    capture_packets = capture_packets.saturating_add(1);
                    capture_frames = capture_frames.saturating_add(packet.frames);
                    capture_bytes = capture_bytes.saturating_add(bytes);
                    let mut packet_frame_offset = 0usize;
                    while packet_frame_offset < packet.frames as usize {
                        let frames_to_copy = (128 - pending_frames)
                            .min(packet.frames as usize - packet_frame_offset);
                        let source_start = packet_frame_offset * capture_bytes_per_frame;
                        let source_end = source_start + frames_to_copy * capture_bytes_per_frame;
                        let staging_start = pending_frames * capture_bytes_per_frame;
                        let staging_end = staging_start + frames_to_copy * capture_bytes_per_frame;
                        staging[staging_start..staging_end]
                            .copy_from_slice(&destination[source_start..source_end]);
                        pending_frames += frames_to_copy;
                        packet_frame_offset += frames_to_copy;
                        if pending_frames != 128 {
                            continue;
                        }
                        let mut block =
                            scheduler
                                .acquire_input()
                                .ok_or(AudioError::BufferTooSmall {
                                    required: 128,
                                    available: 0,
                                })?;
                        for frame in 0..128 {
                            for channel in 0..usize::from(capture_info.channels) {
                                let offset = frame * capture_bytes_per_frame + channel * 4;
                                let sample = f32::from_le_bytes(
                                    staging[offset..offset + 4]
                                        .try_into()
                                        .map_err(|_| AudioError::InvalidFrameSize)?,
                                );
                                source_block.channel_mut(channel).unwrap()[frame] = sample;
                            }
                        }
                        if capture_info.sample_rate_hz == render_info.sample_rate_hz {
                            for channel in 0..usize::from(capture_info.channels) {
                                block.channel_mut(channel).unwrap().copy_from_slice(
                                    source_block
                                        .channel(channel)
                                        .ok_or(AudioError::InvalidFrameSize)?,
                                );
                            }
                        } else {
                            let resampler = streaming_resampler
                                .as_mut()
                                .ok_or(AudioError::InvalidFrameSize)?;
                            let accepted = resampler
                                .push(&source_block)
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            if accepted != source_block.frames() {
                                return Err(AudioError::BufferTooSmall {
                                    required: source_block.frames(),
                                    available: accepted,
                                });
                            }
                            if let Some(controller) = drift.as_mut() {
                                controller.observe_queue(resampler.queued_frames());
                            }
                            let produced = resampler
                                .process(
                                    &mut block,
                                    drift.as_ref().map_or_else(
                                        || {
                                            capture_info.sample_rate_hz as f64
                                                / render_info.sample_rate_hz as f64
                                        },
                                        DriftController::adjusted_ratio,
                                    ),
                                )
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            if produced != block.frames() {
                                scheduler
                                    .input()
                                    .try_recycle(block)
                                    .map_err(|_| AudioError::InvalidFrameSize)?;
                                pending_frames = 0;
                                continue;
                            }
                        }
                        if let Err(block) = scheduler.submit_input(block) {
                            scheduler
                                .input()
                                .try_recycle(block)
                                .map_err(|_| AudioError::InvalidFrameSize)?;
                            continue;
                        }
                        let processed_generation = scheduler
                            .process_once_with_deadline(
                                std::time::Instant::now()
                                    .checked_add(graph_quantum_duration(
                                        capture_info.sample_rate_hz,
                                        128,
                                    ))
                                    .unwrap_or_else(std::time::Instant::now),
                            )
                            .map_err(|_| AudioError::InvalidFrameSize)?;
                        if let Some(output) = scheduler.receive_output() {
                            if processed_generation != Some(generation)
                                || (0..output.channels()).any(|channel| {
                                    output.channel(channel).is_none_or(|samples| {
                                        samples.iter().any(|sample| !sample.is_finite())
                                    })
                                })
                            {
                                scheduler
                                    .output()
                                    .try_recycle(output)
                                    .map_err(|_| AudioError::InvalidFrameSize)?;
                                return Err(AudioError::Windows(windows::core::Error::new(
                                    windows::core::HRESULT(0x80004005u32 as i32),
                                    "adapter smoke graph output was invalid",
                                )));
                            }
                            graph_blocks = graph_blocks.saturating_add(1);
                            scheduler_frames = scheduler_frames.saturating_add(128);
                            let route_result = if route {
                                (|| {
                                    let required = 128 * render_bytes_per_frame;
                                    if render_pending_bytes + required > render_pending.len() {
                                        return Err(AudioError::BufferTooSmall {
                                            required: render_pending_bytes + required,
                                            available: render_pending.len(),
                                        });
                                    }
                                    for frame in 0..128 {
                                        for channel in 0..usize::from(render_info.channels) {
                                            let first = output
                                                .channel(0)
                                                .ok_or(AudioError::InvalidFrameSize)?[frame];
                                            let second = if capture_info.channels > 1 {
                                                Some(
                                                    output
                                                        .channel(1)
                                                        .ok_or(AudioError::InvalidFrameSize)?
                                                        [frame],
                                                )
                                            } else {
                                                None
                                            };
                                            let sample = map_route_sample(
                                                first,
                                                second,
                                                capture_info.channels,
                                                render_info.channels,
                                                channel,
                                            );
                                            let offset =
                                                frame * render_bytes_per_frame + channel * 4;
                                            let pending_offset = render_pending_bytes + offset;
                                            render_pending[pending_offset..pending_offset + 4]
                                                .copy_from_slice(&sample.to_le_bytes());
                                        }
                                    }
                                    render_pending_bytes += required;
                                    Ok(())
                                })()
                            } else {
                                Ok(())
                            };
                            let recycle_result = scheduler.output().try_recycle(output);
                            route_result?;
                            recycle_result.map_err(|_| AudioError::InvalidFrameSize)?;
                        }
                        pending_frames = 0;
                    }
                }
            }
            if route {
                let submitted = if render.wait_for_data(10)? {
                    drain_render_pending(
                        &render,
                        &mut render_pending,
                        &mut render_pending_bytes,
                        render_bytes_per_frame,
                    )?
                } else {
                    0
                };
                routed_frames = routed_frames.saturating_add(submitted);
                render_submitted_frames = render_submitted_frames.saturating_add(submitted);
                render_submitted |= submitted > 0;
            }
            if !render_submitted && (!route || render_pending_bytes == 0) {
                render_frames = render_frames
                    .saturating_add(render.submit_bytes(&render_source, render_bytes_per_frame)?);
            } else {
                render_frames = render_frames.saturating_add(render_submitted_frames);
            }
        }
        if capture_packets == 0
            || scheduler_frames == 0
            || render_frames == 0
            || (route && routed_frames == 0)
        {
            return Err(AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "adapter smoke test received no bounded stream data",
            )));
        }
        let telemetry = scheduler.telemetry();
        let resampler_queued_frames = streaming_resampler
            .as_ref()
            .map_or(0, StreamingResampler::queued_frames);
        let drift_correction_ppm = drift.as_ref().map_or(0.0, DriftController::correction_ppm);
        let processing_time_histogram_samples = telemetry
            .processing_time_histogram
            .iter()
            .copied()
            .sum::<u64>();
        let processing_time_histogram = telemetry
            .processing_time_histogram
            .iter()
            .enumerate()
            .map(|(bucket, count)| format!("{bucket}:{count}"))
            .collect::<Vec<_>>()
            .join(",");
        let deadline_lateness_histogram = telemetry
            .deadline_lateness_histogram
            .iter()
            .enumerate()
            .map(|(bucket, count)| format!("{bucket}:{count}"))
            .collect::<Vec<_>>()
            .join(",");
        let deadline_lateness_samples = telemetry
            .deadline_lateness_histogram
            .iter()
            .copied()
            .sum::<u64>();
        let processing_time_p999_upper_bound_ns =
            histogram_upper_bound_ns(&telemetry.processing_time_histogram, 999_000).unwrap_or(0);
        let deadline_lateness_p999_upper_bound_ns =
            histogram_upper_bound_ns(&telemetry.deadline_lateness_histogram, 999_000).unwrap_or(0);
        if telemetry.active_generation != Some(generation)
            || telemetry.processed_quanta != u64::from(graph_blocks)
            || processing_time_histogram_samples != telemetry.processed_quanta
            || telemetry.xruns != 0
            || telemetry.input_overruns != 0
            || telemetry.output_overruns != 0
            || telemetry.deadline_misses > telemetry.processed_quanta
            || deadline_lateness_samples != telemetry.deadline_misses
            || telemetry.deadline_lateness_ns_total < telemetry.deadline_lateness_ns_max
            || resampler_queued_frames > 1024
            || drift_correction_ppm.abs() > 100.0
        {
            return Err(AudioError::Windows(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "adapter smoke scheduler telemetry was invalid",
            )));
        }
        let graph_deadline_ns = graph_quantum_duration(capture_info.sample_rate_hz, 128).as_nanos();
        println!(
            "adapter_smoke capture_endpoint={} render_endpoint={} capture_rate_hz={} render_rate_hz={} graph_quantum_frames=128 graph_deadline_ns={} capture_packets={} capture_frames={} capture_bytes={} graph_generation={} graph_blocks={} scheduler_frames={} pending_frames={} render_frames={} routed_frames={} route={} resampler_queued_frames={} drift_correction_ppm={:.3} scheduler_processed_quanta={} scheduler_xruns={} scheduler_input_overruns={} scheduler_output_overruns={} scheduler_processing_time_ns_total={} scheduler_processing_time_ns_max={} scheduler_processing_time_p999_upper_bound_ns={} scheduler_processing_time_histogram_samples={} scheduler_processing_time_histogram={} scheduler_deadline_misses={} scheduler_deadline_lateness_ns_total={} scheduler_deadline_lateness_ns_max={} scheduler_deadline_lateness_p999_upper_bound_ns={} scheduler_deadline_lateness_histogram={}",
            capture_info.id,
            render_info.id,
            capture_info.sample_rate_hz,
            render_info.sample_rate_hz,
            graph_deadline_ns,
            capture_packets,
            capture_frames,
            capture_bytes,
            generation.value(),
            graph_blocks,
            scheduler_frames,
            pending_frames,
            render_frames,
            routed_frames,
            route,
            resampler_queued_frames,
            drift_correction_ppm,
            telemetry.processed_quanta,
            telemetry.xruns,
            telemetry.input_overruns,
            telemetry.output_overruns,
            telemetry.processing_time_ns_total,
            telemetry.processing_time_ns_max,
            processing_time_p999_upper_bound_ns,
            processing_time_histogram_samples,
            processing_time_histogram,
            telemetry.deadline_misses,
            telemetry.deadline_lateness_ns_total,
            telemetry.deadline_lateness_ns_max,
            deadline_lateness_p999_upper_bound_ns,
            deadline_lateness_histogram
        );
        Ok(())
    })();
    let capture_stop = capture.stop();
    let render_stop = render.stop();
    result.and(capture_stop).and(render_stop)
}

fn adapter_bridge_smoke(
    duration_ms: u64,
    capture_id: Option<&str>,
    render_id: Option<&str>,
) -> std::result::Result<(), AudioError> {
    if !(100..=2_000).contains(&duration_ms) {
        return Err(AudioError::InvalidFrameSize);
    }
    let endpoints = enumerate_active_endpoints()?;
    let capture_info = match select_endpoint(&endpoints, EndpointDirection::Capture, capture_id) {
        Some(endpoint) => endpoint,
        None => {
            eprintln!(
                "adapter_bridge_diagnostic=endpoint_not_present direction=capture requested={}",
                capture_id.unwrap_or("automatic")
            );
            return Err(AudioError::InvalidFrameSize);
        }
    };
    let render_info = match select_endpoint(&endpoints, EndpointDirection::Render, render_id) {
        Some(endpoint) => endpoint,
        None => {
            eprintln!(
                "adapter_bridge_diagnostic=endpoint_not_present direction=render requested={}",
                render_id.unwrap_or("automatic")
            );
            return Err(AudioError::InvalidFrameSize);
        }
    };
    let mut monitor = EndpointMonitor::start()?;
    let mut capture = SharedCapture::open_refreshed_bound(&mut monitor, capture_info, 1_000_000)?;
    let mut render = SharedRender::open_refreshed_bound(&mut monitor, render_info, 1_000_000)?;
    let mut bridge = WasapiSchedulerBridge::new_for_endpoints(
        8,
        capture_info,
        render_info,
        128,
        4_096,
    )?;
    let generation = RuntimeGeneration::new(1);
    let _ = bridge.scheduler_mut().publish(RuntimeGraph::prepare(
        generation,
        vec![ProcessingStage::Gain { linear: 0.5 }],
    ));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| AudioError::InvalidFrameSize)?
        .as_nanos();
    let recording_path = std::env::temp_dir().join(format!(
        "audiorouter-bridge-recording-{}-{}.flac",
        std::process::id(),
        nonce
    ));
    let recording_cleanup = TemporaryRecording::new(recording_path.clone());
    let recording_file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&recording_path)
        .map_err(|_| AudioError::InvalidFrameSize)?;
    let mut recorder = StreamingFlacRecorderWorker::new(
        recording_file,
        capture_info.channels,
        capture_info.sample_rate_hz,
        24,
        false,
        32,
        64,
    )
    .map_err(|_| AudioError::InvalidFrameSize)?;
    recorder.arm().map_err(|_| AudioError::InvalidFrameSize)?;
    recorder.start(0).map_err(|_| AudioError::InvalidFrameSize)?;
    capture.start()?;
    render.start()?;
    let recorder_tap = recorder.audio_tap();
    let tap = ProbeTap::default();
    let result = (|| {
        let deadline = std::time::Instant::now()
            .checked_add(Duration::from_millis(duration_ms))
            .unwrap_or_else(std::time::Instant::now);
        let mut pump = audiorouter_windows_audio::WasapiSchedulerPump::default();
        while std::time::Instant::now() < deadline {
            if capture.wait_for_data(10)? {
                let current = bridge.pump_with_tap_and_quantum_deadline(
                    &capture,
                    &render,
                    &CombinedTap {
                        recorder: &recorder_tap,
                        probe: &tap,
                    },
                    std::time::Instant::now()
                        .checked_add(graph_quantum_duration(capture_info.sample_rate_hz, 128))
                        .unwrap_or_else(std::time::Instant::now),
                    graph_quantum_duration(capture_info.sample_rate_hz, 128),
                )?;
                pump.packets = pump.packets.saturating_add(current.packets);
                pump.captured_frames = pump.captured_frames.saturating_add(current.captured_frames);
                pump.processed_quanta = pump
                    .processed_quanta
                    .saturating_add(current.processed_quanta);
                pump.rendered_frames = pump.rendered_frames.saturating_add(current.rendered_frames);
                pump.dropped_render_frames = pump
                    .dropped_render_frames
                    .saturating_add(current.dropped_render_frames);
            }
        }
        let telemetry = bridge.scheduler().telemetry();
        if pump.packets == 0
            || pump.processed_quanta == 0
            || u64::from(pump.processed_quanta) != tap.calls.load(std::sync::atomic::Ordering::Relaxed)
            || tap.non_finite_samples.load(std::sync::atomic::Ordering::Relaxed) != 0
        {
            eprintln!(
                "adapter_bridge_diagnostic=processing_boundary packets={} captured_frames={} processed_quanta={} tap_calls={} tap_non_finite_samples={} rendered_frames={} dropped_render_frames={}",
                pump.packets,
                pump.captured_frames,
                pump.processed_quanta,
                tap.calls.load(std::sync::atomic::Ordering::Relaxed),
                tap.non_finite_samples.load(std::sync::atomic::Ordering::Relaxed),
                pump.rendered_frames,
                pump.dropped_render_frames,
            );
            return Err(AudioError::InvalidFrameSize);
        }
        drop(recorder_tap);
        let finalized = recorder
            .finalize(bridge.timeline_frame())
            .map_err(|_| AudioError::InvalidFrameSize)?;
        if !finalized.file_finalized
            || finalized.state != "completed"
            || std::fs::metadata(&recording_path)
                .map_err(|_| AudioError::InvalidFrameSize)?
                .len()
                <= 128
        {
            eprintln!(
                "adapter_bridge_diagnostic=recording_boundary file_finalized={} state={} recording_file_bytes={}",
                finalized.file_finalized,
                finalized.state,
                std::fs::metadata(&recording_path)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0),
            );
            return Err(AudioError::InvalidFrameSize);
        }
        println!(
            "adapter_bridge capture_endpoint={} render_endpoint={} rate_hz={} channels={} packets={} captured_frames={} processed_quanta={} tap_calls={} tap_non_finite_samples={} rendered_frames={} dropped_render_frames={} timeline_frame={} recording_file_bytes={} scheduler_xruns={} scheduler_deadline_misses={}",
            capture_info.id,
            render_info.id,
            capture_info.sample_rate_hz,
            capture_info.channels,
            pump.packets,
            pump.captured_frames,
            pump.processed_quanta,
            tap.calls.load(std::sync::atomic::Ordering::Relaxed),
            tap.non_finite_samples.load(std::sync::atomic::Ordering::Relaxed),
            pump.rendered_frames,
            pump.dropped_render_frames,
            bridge.timeline_frame(),
            std::fs::metadata(&recording_path)
                .map_err(|_| AudioError::InvalidFrameSize)?
                .len(),
            telemetry.xruns,
            telemetry.deadline_misses,
        );
        Ok(())
    })();
    let capture_stop = capture.stop();
    let render_stop = render.stop();
    let result = result.and(capture_stop).and(render_stop);
    drop(recording_cleanup);
    result
}

/// Reproduce the reference probe's capture-client initialization without the
/// AudioRouter monitor, binding, or scheduler lifecycle. This is diagnostic
/// only: it does not start the client or read audio buffers.
fn raw_capture_initialize(endpoint_id: &str) -> std::result::Result<(), AudioError> {
    use windows::Win32::Media::Audio::{
        eCapture, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_NOPERSIST, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

    // Declared first so it drops last: every interface below must be released
    // before CoUninitialize (an explicit early `drop(com)` used to run first).
    let _com = ComApartmentProbe::initialize()?;
    // SAFETY: COM is initialized on this thread by `_com`, which is declared
    // first and therefore dropped after every interface below. The call
    // writes a new owned interface reference.
    let enumerator: IMMDeviceEnumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    // SAFETY: `enumerator` is a live interface on this COM-initialized thread.
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
    // SAFETY: `devices` is the live collection returned above.
    let count = unsafe { devices.GetCount()? };
    let mut selected = None;
    for index in 0..count {
        // SAFETY: `index` is below the collection's own count.
        let device = unsafe { devices.Item(index)? };
        // SAFETY: `device` is a live endpoint; the wrapper copies and frees the ID.
        let id = unsafe { device.GetId()?.to_string().map_err(|_| AudioError::InvalidUtf16)? };
        if id == endpoint_id {
            selected = Some(device);
            break;
        }
    }
    let device = selected.ok_or_else(|| AudioError::Windows(windows::core::Error::new(
        windows::core::HRESULT(0x80070490u32 as i32),
        "capture endpoint not found",
    )))?;
    // SAFETY: `device` is a live endpoint; no activation parameters are passed.
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
    // SAFETY: on success the WAVEFORMATEX is a CoTaskMem allocation owned here
    // and freed once below.
    let format = unsafe { client.GetMixFormat()? };
    // SAFETY: `format` is the live mix-format allocation, freed only after this
    // call; no session GUID is passed.
    let initialized = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_NOPERSIST,
            1_000_000,
            0,
            format,
            None,
        )
    };
    // SAFETY: `format` came from GetMixFormat, is not used after this point, and
    // is freed exactly once here.
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(format.cast())) };
    initialized.map_err(|error| AudioError::WindowsOperation {
        operation: "raw IAudioClient::Initialize(capture)",
        error,
    })?;
    println!("raw_capture_init endpoint={} initialized=true", endpoint_id);
    Ok(())
}

struct ComApartmentProbe;

impl ComApartmentProbe {
    fn initialize() -> std::result::Result<Self, AudioError> {
        // SAFETY: CoInitializeEx takes no pointers; `Self` exists only after it
        // succeeds, so each value owes exactly one CoUninitialize on this thread.
        unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            )
            .ok()?;
        }
        Ok(Self)
    }
}

impl Drop for ComApartmentProbe {
    fn drop(&mut self) {
        // SAFETY: balances the successful CoInitializeEx in `initialize`. The probe
        // keeps this value alive (declared first) until its interfaces are released.
        unsafe { windows::Win32::System::Com::CoUninitialize() }
    }
}

struct TemporaryRecording {
    path: std::path::PathBuf,
}

impl TemporaryRecording {
    fn new(path: std::path::PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for TemporaryRecording {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct CombinedTap<'a> {
    recorder: &'a dyn AudioTap,
    probe: &'a ProbeTap,
}

impl AudioTap for CombinedTap<'_> {
    fn on_processed_block(&self, start_frame: u64, block: &AudioBlock) {
        self.recorder.on_processed_block(start_frame, block);
        self.probe.on_processed_block(start_frame, block);
    }
}

fn select_endpoint<'a>(
    endpoints: &'a [audiorouter_windows_audio::EndpointInfo],
    direction: EndpointDirection,
    endpoint_id: Option<&str>,
) -> Option<&'a audiorouter_windows_audio::EndpointInfo> {
    endpoints.iter().find(|endpoint| {
        endpoint.direction == direction && endpoint_id.is_none_or(|id| endpoint.id == id)
    })
}

fn map_route_sample(
    first: f32,
    second: Option<f32>,
    source_channels: u16,
    destination_channels: u16,
    destination_channel: usize,
) -> f32 {
    match (source_channels, destination_channels, destination_channel) {
        (2, 1, 0) => (first + second.unwrap_or(first)) * 0.5,
        (1, 2, _) => first,
        _ => {
            if destination_channel == 0 {
                first
            } else {
                second.unwrap_or(first)
            }
        }
    }
}

fn drain_render_pending(
    render: &SharedRender,
    pending: &mut [u8],
    pending_bytes: &mut usize,
    bytes_per_frame: usize,
) -> std::result::Result<u32, AudioError> {
    let mut submitted_total = 0u32;
    while *pending_bytes > 0 {
        let submitted = render.submit_bytes(&pending[..*pending_bytes], bytes_per_frame)?;
        if submitted == 0 {
            break;
        }
        let submitted_bytes = usize::try_from(submitted)
            .ok()
            .and_then(|frames| frames.checked_mul(bytes_per_frame))
            .ok_or(AudioError::InvalidFrameSize)?;
        if submitted_bytes > *pending_bytes {
            return Err(AudioError::InvalidFrameSize);
        }
        pending.copy_within(submitted_bytes..*pending_bytes, 0);
        *pending_bytes -= submitted_bytes;
        submitted_total = submitted_total.saturating_add(submitted);
    }
    Ok(submitted_total)
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ProcessLoopbackHandler {
    completion: Arc<(Mutex<Option<i32>>, Condvar)>,
}

impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl
    for ProcessLoopbackHandler_Impl
{
    fn ActivateCompleted(
        &self,
        operation: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let mut activation_result = windows::core::HRESULT(0);
        let mut activated_interface = None;
        // SAFETY: `operation` is the async operation Windows passes for the duration
        // of this callback, and both out pointers refer to live locals. The
        // activated interface, if any, is an owned reference dropped normally.
        let final_hresult = unsafe {
            match operation.ok().and_then(|operation| {
                operation.GetActivateResult(&mut activation_result, &mut activated_interface)
            }) {
                Ok(()) => activation_result.0,
                Err(error) => error.code().0,
            }
        };
        let (lock, wake) = &*self.completion;
        *lock.lock().unwrap() = Some(final_hresult);
        wake.notify_one();
        Ok(())
    }
}

#[allow(dead_code)]
unsafe fn process_loopback_initialize() -> i32 {
    let process_id = GetCurrentProcessId();
    let process_params = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
        TargetProcessId: process_id,
        ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    };
    let activation_params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: process_params,
        },
    };
    let blob_data = CoTaskMemAlloc(std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>());
    if blob_data.is_null() {
        return -4;
    }
    std::ptr::copy_nonoverlapping(
        std::ptr::addr_of!(activation_params) as *const u8,
        blob_data as *mut u8,
        std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>(),
    );
    let property = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                        pBlobData: blob_data as *mut u8,
                    },
                },
            }),
        },
    };
    let completion = Arc::new((Mutex::new(None), Condvar::new()));
    let handler: IActivateAudioInterfaceCompletionHandler = ProcessLoopbackHandler {
        completion: Arc::clone(&completion),
    }
    .into();
    let operation = match ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(std::ptr::addr_of!(property)),
        &handler,
    ) {
        Ok(operation) => operation,
        Err(error) => return error.code().0,
    };
    let (lock, wake) = &*completion;
    let mut result = lock.lock().unwrap();
    if result.is_none() {
        let (updated, timeout) = wake
            .wait_timeout(result, std::time::Duration::from_secs(5))
            .unwrap();
        result = updated;
        if timeout.timed_out() && result.is_none() {
            // The API owns the callback lifetime until it completes. Do not drop the
            // operation/handler on timeout while Windows may still call back.
            std::mem::forget(operation);
            std::mem::forget(handler);
            CoTaskMemFree(Some(blob_data));
            return -2;
        }
    }
    CoTaskMemFree(Some(blob_data));
    result.unwrap_or(-3)
}

unsafe fn enumerate() -> Result<()> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let devices = enumerator.EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE)?;
    let count = devices.GetCount()?;
    println!("active_endpoint_count={count}");

    for index in 0..count {
        let device = devices.Item(index)?;
        let id = device.GetId()?;
        let state = device.GetState()?;
        let id_string = id.to_string()?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let mut default_period = 0i64;
        let mut minimum_period = 0i64;
        client.GetDevicePeriod(Some(&mut default_period), Some(&mut minimum_period))?;
        let format = client.GetMixFormat()?;
        let format_value = *format;
        let format_tag = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.wFormatTag));
        let channels = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.nChannels));
        let sample_rate = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.nSamplesPerSec));
        let bits = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.wBitsPerSample));
        let block_align = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.nBlockAlign));
        let avg_bytes = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.nAvgBytesPerSec));
        let extra_size = std::ptr::read_unaligned(std::ptr::addr_of!(format_value.cbSize));
        let support_44100_mono = format_support(&client, 44_100, 1).0;
        let support_44100_stereo = format_support(&client, 44_100, 2).0;
        let support_48000_mono = format_support(&client, 48_000, 1).0;
        let support_48000_stereo = format_support(&client, 48_000, 2).0;
        CoTaskMemFree(Some(format.cast()));
        // Use a fresh client for Initialize. Capability queries are intentionally
        // isolated from stream lifecycle state on the client used for negotiation.
        let stream_client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let stream_format = stream_client.GetMixFormat()?;
        let stream_extensible = if id_string.starts_with("{0.0.1.") {
            Some(std::ptr::read_unaligned(
                stream_format.cast::<WAVEFORMATEXTENSIBLE>(),
            ))
        } else {
            None
        };
        let channel_mask = stream_extensible
            .as_ref()
            .map(|format| format.dwChannelMask)
            .unwrap_or(0);
        let subformat = stream_extensible
            .as_ref()
            .map(|format| {
                let guid = std::ptr::read_unaligned(std::ptr::addr_of!(format.SubFormat));
                format!("{guid:?}")
            })
            .unwrap_or_else(|| "-".into());
        let initialize_format = stream_extensible.as_ref().map_or(stream_format, |format| {
            std::ptr::addr_of!(format.Format) as *mut WAVEFORMATEX
        });
        let mut closest_capture_format = std::ptr::null_mut();
        let negotiated_format = if id_string.starts_with("{0.0.1.") {
            let requested = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: channels,
                nSamplesPerSec: sample_rate,
                nAvgBytesPerSec: sample_rate * channels as u32 * 4,
                nBlockAlign: channels * 4,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let support = stream_client.IsFormatSupported(
                AUDCLNT_SHAREMODE_SHARED,
                &requested,
                Some(&mut closest_capture_format),
            );
            if support.0 == 1 && !closest_capture_format.is_null() {
                closest_capture_format
            } else {
                initialize_format
            }
        } else {
            initialize_format
        };
        let stream_flags = if id_string.starts_with("{0.0.0.") {
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_NOPERSIST
        } else {
            0
        };
        // Use the engine-selected shared-mode period so this probe does not
        // impose an additional buffer-size choice. A zero duration is the
        // required value for shared event-driven streams and the minimum-
        // latency choice for other shared streams; this does not by itself
        // establish the cause of any E_INVALIDARG result.
        let buffer_duration = 0;
        let stream_result = stream_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            stream_flags,
            buffer_duration,
            0,
            negotiated_format,
            None,
        );
        let (initialize_hresult, start_hresult, buffer_frames, stream_latency_100ns) =
            match stream_result {
                Ok(()) => {
                    let buffer = stream_client.GetBufferSize()?;
                    let latency = stream_client.GetStreamLatency()?;
                    let start_hresult = if id_string.starts_with("{0.0.0.") {
                        let result = stream_client.Start();
                        if result.is_ok() {
                            stream_client.Stop()?;
                        }
                        result.map(|()| 0).unwrap_or_else(|error| error.code().0)
                    } else {
                        0
                    };
                    stream_client.Reset()?;
                    (0, start_hresult, Some(buffer), Some(latency))
                }
                Err(error) => (error.code().0, -1, None, None),
            };
        let loopback_hresult = if id_string.starts_with("{0.0.0.") {
            let loopback_client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let loopback_format = loopback_client.GetMixFormat()?;
            let result = loopback_client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_NOPERSIST,
                0,
                0,
                loopback_format,
                None,
            );
            let hresult = match result {
                Ok(()) => {
                    loopback_client.Reset()?;
                    0
                }
                Err(error) => error.code().0,
            };
            CoTaskMemFree(Some(loopback_format.cast()));
            hresult
        } else {
            -1
        };
        let capture_original_hresult = if id_string.starts_with("{0.0.1.") {
            capture_initialize_variant(&device, 0)
        } else {
            -1
        };
        let capture_extensible_hresult = if id_string.starts_with("{0.0.1.") {
            capture_initialize_variant(&device, 1)
        } else {
            -1
        };
        let capture_float_hresult = if id_string.starts_with("{0.0.1.") {
            capture_initialize_variant(&device, 2)
        } else {
            -1
        };
        CoTaskMemFree(Some(stream_format.cast()));
        if !closest_capture_format.is_null() {
            CoTaskMemFree(Some(closest_capture_format.cast()));
        }
        println!(
            "endpoint index={index} state=0x{:08x} id={} format_tag={} channels={} rate_hz={} bits={} block_align={} avg_bytes={} cb_size={} channel_mask=0x{channel_mask:08x} subformat={subformat} default_period_100ns={} minimum_period_100ns={} is_supported_44100_mono=0x{support_44100_mono:08x} is_supported_44100_stereo=0x{support_44100_stereo:08x} is_supported_48000_mono=0x{support_48000_mono:08x} is_supported_48000_stereo=0x{support_48000_stereo:08x} initialize_hresult=0x{initialize_hresult:08x} start_hresult=0x{start_hresult:08x} loopback_hresult=0x{loopback_hresult:08x} capture_original_hresult=0x{capture_original_hresult:08x} capture_extensible_hresult=0x{capture_extensible_hresult:08x} capture_float_hresult=0x{capture_float_hresult:08x} buffer_frames={} stream_latency_100ns={}",
            state.0,
            id_string,
            format_tag,
            channels,
            sample_rate,
            bits,
            block_align,
            avg_bytes,
            extra_size,
            default_period,
            minimum_period,
            buffer_frames.map_or_else(|| "-".to_string(), |value| value.to_string()),
            stream_latency_100ns.map_or_else(|| "-".to_string(), |value| value.to_string()),
        );
    }

    Ok(())
}

unsafe fn capture_initialize_variant(
    device: &windows::Win32::Media::Audio::IMMDevice,
    mode: u8,
) -> i32 {
    let client: IAudioClient = match device.Activate(CLSCTX_ALL, None) {
        Ok(client) => client,
        Err(error) => return error.code().0,
    };
    let format = match client.GetMixFormat() {
        Ok(format) => format,
        Err(error) => return error.code().0,
    };
    let copied_extensible = std::ptr::read_unaligned(format.cast::<WAVEFORMATEXTENSIBLE>());
    let float_format = WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: copied_extensible.Format.nChannels,
        nSamplesPerSec: copied_extensible.Format.nSamplesPerSec,
        nAvgBytesPerSec: copied_extensible.Format.nSamplesPerSec
            * copied_extensible.Format.nChannels as u32
            * 4,
        nBlockAlign: copied_extensible.Format.nChannels * 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let initialize_format = match mode {
        0 => format,
        1 => std::ptr::addr_of!(copied_extensible.Format) as *mut WAVEFORMATEX,
        _ => std::ptr::addr_of!(float_format) as *mut WAVEFORMATEX,
    };
    let result = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 0, 0, initialize_format, None);
    let hresult = match result {
        Ok(()) => {
            let _ = client.Reset();
            0
        }
        Err(error) => error.code().0,
    };
    CoTaskMemFree(Some(format.cast()));
    hresult
}

unsafe fn format_support(
    client: &IAudioClient,
    sample_rate: u32,
    channels: u16,
) -> windows::core::HRESULT {
    let format = WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate * channels as u32 * 4,
        nBlockAlign: channels * 4,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let mut closest: *mut WAVEFORMATEX = std::ptr::null_mut();
    let result = client.IsFormatSupported(AUDCLNT_SHAREMODE_SHARED, &format, Some(&mut closest));
    if !closest.is_null() {
        CoTaskMemFree(Some(closest.cast()));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::map_route_sample;
    use super::select_endpoint;
    use audiorouter_windows_audio::{EndpointDirection, EndpointInfo};

    fn endpoint(id: &str, direction: EndpointDirection) -> EndpointInfo {
        EndpointInfo {
            id: id.into(),
            direction,
            default_period_100ns: 100_000,
            minimum_period_100ns: 20_000,
            sample_rate_hz: 48_000,
            channels: 2,
            bits_per_sample: 32,
            format_tag: 3,
            channel_mask: 0,
            subformat_guid: String::new(),
        }
    }

    #[test]
    fn route_selection_matches_opaque_id_and_direction() {
        let endpoints = vec![
            endpoint("capture-a", EndpointDirection::Capture),
            endpoint("render-a", EndpointDirection::Render),
            endpoint("capture-b", EndpointDirection::Capture),
        ];
        assert_eq!(
            select_endpoint(&endpoints, EndpointDirection::Capture, Some("capture-b"))
                .map(|item| item.id.as_str()),
            Some("capture-b")
        );
        assert!(
            select_endpoint(&endpoints, EndpointDirection::Render, Some("capture-b")).is_none()
        );
        assert!(select_endpoint(&endpoints, EndpointDirection::Capture, Some("missing")).is_none());
    }

    #[test]
    fn route_selection_without_id_only_supports_explicit_direction() {
        let endpoints = vec![
            endpoint("render-a", EndpointDirection::Render),
            endpoint("capture-a", EndpointDirection::Capture),
        ];
        assert_eq!(
            select_endpoint(&endpoints, EndpointDirection::Capture, None)
                .map(|item| item.id.as_str()),
            Some("capture-a")
        );
    }

    #[test]
    fn route_channel_mapping_handles_mono_and_stereo() {
        assert_eq!(map_route_sample(0.25, Some(0.75), 2, 1, 0), 0.5);
        assert_eq!(map_route_sample(0.25, None, 1, 2, 0), 0.25);
        assert_eq!(map_route_sample(0.25, None, 1, 2, 1), 0.25);
        assert_eq!(map_route_sample(0.25, Some(0.75), 2, 2, 1), 0.75);
    }

    #[test]
    fn graph_quantum_deadline_uses_the_negotiated_rate() {
        assert_eq!(
            super::graph_quantum_duration(48_000, 128),
            std::time::Duration::from_nanos(2_666_667)
        );
        assert_eq!(
            super::graph_quantum_duration(44_100, 128),
            std::time::Duration::from_nanos(2_902_495)
        );
        assert!(
            super::graph_quantum_duration(44_100, 128)
                > super::graph_quantum_duration(48_000, 128)
        );
    }
}

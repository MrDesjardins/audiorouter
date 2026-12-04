//! VM tool: run one product cable-to-cable route (WP-09) through the real
//! control plane for a fixed time, the way the desktop backend runs it.
//!
//! Creates an in-memory session `Cable <render> → Cable <capture>`, calls
//! `nativePaths.prepare` and `session.start` through the request dispatcher,
//! then runs the backend's audio service pass every millisecond (lease
//! heartbeats, failure handling) and prints the `cableRoute` diagnostics
//! once a second. Requires the AudioRouter driver; never touches the host
//! database or any other device.
//!
//! Usage: m03_cable_session [--render-bus cable-a] [--capture-bus cable-b] [--seconds N] [--check]
//!        [--channels 1-8] [--tone HZ --render-endpoint ID --capture-endpoint ID]
//!        [--stall-at-s N --stall-ms M] [--tolerate-reconnect]
//!        [--maintenance-at-s N --maintenance-command CMD [--maintenance-resume false]]
//!
//! `--channels` sets both cables' channel count (identity map); other than
//! 2 it runs the multichannel route (direct mapping, WP-09 slice 5).
//!
//! `--tone` plays a quiet sine (amplitude 0.05) into the render endpoint
//! (Cable A Input) for the whole run and records the capture endpoint
//! (Cable B Output) plus a loopback reference of the render endpoint. From
//! 2 s after start until 1 s before stop it counts every discontinuity in
//! each recording with the sine recurrence `x[n] = 2cos(w)x[n-1] - x[n-2]`
//! (the method of `crates/transport/tests/live_audio_continuity.rs`),
//! streaming, so a long run needs no recording buffer.
//!
//! `--stall-at-s N --stall-ms M` sleeps the service loop for M ms once, N
//! seconds in, so no lease heartbeat is sent (a whole-system hitch longer
//! than the 2 s lease). `--tolerate-reconnect` keeps running while the route
//! is `reconnecting` (the backend's bounded reopen after a lost lease) and
//! prints the sampled state timeline; the run fails if the route ends in any
//! state other than `running`.
//!
//! `--maintenance-at-s N --maintenance-command "<cmd>"` (decision 6) calls
//! `virtualCable.beginMaintenance` N seconds in, runs the command through
//! `cmd /c` (the elevated helper: update, set-cables, configure, remove),
//! prints its exit code, then calls `virtualCable.endMaintenance` with
//! `--maintenance-resume` (default true). It implies `--tolerate-reconnect`.
//! With resume the route must play again by the end of the run; without it
//! (after a removal) it must have stopped.
//!
//! `--check` runs every request except `session.start` (prepare,
//! diagnostics, stop), so the request shapes are verified without a driver.
use audiorouter_control::ControlPlane;
use audiorouter_domain::{Edge, EntityId, Node, NodeKind, Port, PortDirection, Session};
use audiorouter_protocol::JsonRpcRequest;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn cable_bus(text: &str) -> Result<String, String> {
    match audiorouter_domain::cable_bus_index(text) {
        Some(_) => Ok(text.to_owned()),
        None => Err(format!(
            "cable IDs are cable-a … {}, not {text}",
            audiorouter_domain::cable_bus_id(audiorouter_domain::MAX_CABLES - 1)
        )),
    }
}

fn cable_node(id: &str, kind: NodeKind, bus: &str, direction: PortDirection, channels: u8) -> Node {
    Node {
        id: EntityId::new(id),
        kind,
        type_version: 1,
        name: id.into(),
        enabled: true,
        bypass: false,
        parameters: json!({ "busId": bus })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        ports: vec![Port {
            name: if direction == PortDirection::Output {
                "out"
            } else {
                "in"
            }
            .into(),
            direction,
            channels,
        }],
    }
}

fn call(plane: &mut ControlPlane, method: &str, params: Value) -> Result<Value, String> {
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: Some(params),
    });
    match (response.result, response.error) {
        (Some(result), None) => Ok(result),
        (_, Some(error)) => Err(format!("{method}: {}", error.message)),
        _ => Err(format!("{method}: empty response")),
    }
}

/// Print the bridge layout the running route negotiated, for the protocol
/// 1.2 VM pairings: each side's mapping file (named by this process ID, bus
/// and direction in the temp folder) is `header + channels × blockFrames × 8`
/// bytes, so its size shows the header (128 = minor 1, 256 = minor 2). On the
/// 256-byte layout it also counts non-zero bytes in the reserved area
/// 128..256, which the driver zeros at OPEN and nothing may write. A plain
/// file read sees the same pages as the mapped view.
#[cfg(windows)]
fn report_bridge_layouts(plane: &mut ControlPlane, moment: &str) -> Result<(), String> {
    let diagnostics = call(plane, "system.diagnostics", json!({}))?;
    let route = &diagnostics["cableRoute"];
    let frames = route["blockFrames"].as_u64().unwrap_or(0) as u16;
    let entries: Vec<_> = std::fs::read_dir(std::env::temp_dir())
        .map_err(|error| format!("bridge layout: temp folder: {error}"))?
        .filter_map(Result::ok)
        .collect();
    for (side, bus, channels) in [
        ("render", &route["renderBus"], &route["renderChannels"]),
        ("capture", &route["captureBus"], &route["captureChannels"]),
    ] {
        let bus = bus.as_str().unwrap_or("?");
        let channels = channels.as_u64().unwrap_or(0) as u16;
        let prefix = format!("audiorouter-cable-{}-{bus}-", std::process::id());
        let suffix = format!("-{side}.slot");
        let Some(entry) = entries.iter().find(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.starts_with(&prefix) && name.ends_with(&suffix)
        }) else {
            println!("bridge layout {moment} {side} {bus}: no mapping file found");
            continue;
        };
        let bytes = std::fs::read(entry.path())
            .map_err(|error| format!("bridge layout: {}: {error}", entry.path().display()))?;
        match audiorouter_windows_audio::native_bridge_header_bytes(bytes.len(), channels, frames) {
            Some(header) => {
                let reserved = if header > 128 {
                    bytes[128..header].iter().filter(|byte| **byte != 0).count().to_string()
                } else {
                    "none (128-byte layout)".to_owned()
                };
                println!(
                    "bridge layout {moment} {side} {bus}: mapping {} bytes, header {header} bytes (minor {}), reserved nonzero {reserved}",
                    bytes.len(),
                    if header > 128 { 2 } else { 1 }
                );
            }
            None => println!(
                "bridge layout {moment} {side} {bus}: mapping {} bytes matches no layout for {channels} ch x {frames} frames",
                bytes.len()
            ),
        }
    }
    Ok(())
}

/// Begin the cable maintenance window, run the driver command, end it.
fn run_maintenance(
    plane: &mut ControlPlane,
    command: &str,
    resume: bool,
    start: Instant,
) -> Result<(), String> {
    let begun = call(plane, "virtualCable.beginMaintenance", json!({}))?;
    println!(
        "maintenance begin {} ms: {begun}",
        start.elapsed().as_millis()
    );
    let diagnostics = call(plane, "system.diagnostics", json!({}))?;
    println!(
        "maintenance paused cableRoute={}",
        diagnostics["cableRoute"]
    );
    let paused_message = diagnostics["cableRoute"]["failure"].clone();
    // While the helper works, do what the desktop backend does: service
    // every millisecond (the paused route's reopen is already due) and
    // answer the UI's status read every 2 s. Neither may touch the driver.
    let mut child = std::process::Command::new("cmd")
        .args(["/c", command])
        .spawn()
        .map_err(|error| format!("maintenance command: {error}"))?;
    let (mut passes, mut status_reads, mut status_served, mut left_pause) = (0_u64, 0, 0, 0);
    let mut last_status: Option<Instant> = None;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("maintenance command: {error}"))?
        {
            break status;
        }
        plane.service_running_native_audio(Instant::now());
        passes += 1;
        if last_status.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
            last_status = Some(Instant::now());
            status_reads += 1;
            if call(plane, "virtualCable.status", json!({})).is_ok() {
                status_served += 1;
            }
            let route = &call(plane, "system.diagnostics", json!({}))?["cableRoute"];
            if route["state"] != "reconnecting" || route["failure"] != paused_message {
                left_pause += 1;
                println!("maintenance: the route left its pause: {route}");
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    // This tool never read the status before the window, so the backend has
    // no last result to serve: a status answered here was read from the
    // driver (bridge QUERY), which must not happen.
    println!(
        "maintenance during the command: {passes} service passes, {status_reads} status reads ({status_served} answered from the driver), route left its pause {left_pause} time(s)"
    );
    if left_pause > 0 {
        return Err("the paused route reopened during the maintenance window".into());
    }
    if status_served > 0 {
        return Err("a status read queried the driver during the maintenance window".into());
    }
    println!(
        "maintenance command exit {} at {} ms",
        status
            .code()
            .map_or_else(|| "none".to_owned(), |code| code.to_string()),
        start.elapsed().as_millis()
    );
    let ended = call(
        plane,
        "virtualCable.endMaintenance",
        json!({ "resume": resume }),
    )?;
    println!(
        "maintenance end {} ms: {ended}",
        start.elapsed().as_millis()
    );
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut render_bus = "cable-a".to_owned();
    let mut capture_bus = "cable-b".to_owned();
    let mut seconds = 20_u64;
    let mut check = false;
    let mut channels = 2_u8;
    let mut tone_hz = None;
    let mut render_endpoint = None;
    let mut capture_endpoint = None;
    let mut stall_at_s = None;
    let mut stall_ms = 0_u64;
    let mut tolerate_reconnect = false;
    let mut maintenance_at_s = None;
    let mut maintenance_command = None;
    let mut maintenance_resume = true;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--render-bus" => render_bus = cable_bus(&value()?)?,
            "--capture-bus" => capture_bus = cable_bus(&value()?)?,
            "--seconds" => {
                seconds = value()?
                    .parse()
                    .ok()
                    .filter(|seconds| (1..=3_600).contains(seconds))
                    .ok_or("--seconds must be 1..3600")?
            }
            "--check" => check = true,
            "--channels" => {
                channels = value()?
                    .parse()
                    .ok()
                    .filter(|channels| (1..=8).contains(channels))
                    .ok_or("--channels must be 1..8")?
            }
            "--tone" => {
                tone_hz = Some(
                    value()?
                        .parse::<f64>()
                        .ok()
                        .filter(|hz| (20.0..=4_000.0).contains(hz))
                        .ok_or("--tone must be 20..4000 Hz")?,
                )
            }
            "--stall-at-s" => {
                stall_at_s = Some(
                    value()?
                        .parse::<u64>()
                        .ok()
                        .filter(|seconds| (1..=3_600).contains(seconds))
                        .ok_or("--stall-at-s must be 1..3600")?,
                )
            }
            "--stall-ms" => {
                stall_ms = value()?
                    .parse()
                    .ok()
                    .filter(|ms| (1..=60_000).contains(ms))
                    .ok_or("--stall-ms must be 1..60000")?
            }
            "--tolerate-reconnect" => tolerate_reconnect = true,
            "--maintenance-at-s" => {
                maintenance_at_s = Some(
                    value()?
                        .parse::<u64>()
                        .ok()
                        .filter(|seconds| (1..=3_600).contains(seconds))
                        .ok_or("--maintenance-at-s must be 1..3600")?,
                )
            }
            "--maintenance-command" => maintenance_command = Some(value()?),
            "--maintenance-resume" => {
                maintenance_resume = value()?
                    .parse()
                    .map_err(|_| "--maintenance-resume must be true or false")?
            }
            "--render-endpoint" => render_endpoint = Some(value()?),
            "--capture-endpoint" => capture_endpoint = Some(value()?),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if render_bus == capture_bus {
        return Err("choose two different cables".into());
    }
    let maintenance = match (maintenance_at_s, maintenance_command) {
        (Some(at), Some(command)) => Some((at, command)),
        (None, None) => None,
        _ => return Err("--maintenance-at-s and --maintenance-command go together".into()),
    };
    // The paused route shows as reconnecting until the window ends.
    tolerate_reconnect |= maintenance.is_some();
    let mut plane = ControlPlane::new("m03-cable-session");
    let session = Session {
        id: EntityId::new("vm-cable-route"),
        name: "VM cable route".into(),
        schema_version: 1,
        revision: 0,
        nodes: vec![
            cable_node(
                "cable-in",
                NodeKind::VirtualRenderSource,
                &render_bus,
                PortDirection::Output,
                channels,
            ),
            cable_node(
                "cable-out",
                NodeKind::VirtualCaptureSink,
                &capture_bus,
                PortDirection::Input,
                channels,
            ),
        ],
        edges: vec![Edge {
            id: EntityId::new("cable-in-out"),
            source_node: EntityId::new("cable-in"),
            source_port: "out".into(),
            destination_node: EntityId::new("cable-out"),
            destination_port: "in".into(),
            // Identity: channel n to channel n (bit-exact pass-through).
            matrix: (0..usize::from(channels) * usize::from(channels))
                .map(|index| f32::from(u8::from(index % (usize::from(channels) + 1) == 0)))
                .collect(),
            enabled: true,
        }],
    };
    plane
        .create_session(session)
        .map_err(|error| format!("session: {error:?}"))?;
    let prepared = call(
        &mut plane,
        "nativePaths.prepare",
        json!({ "sessionId": "vm-cable-route" }),
    )?;
    println!("prepared: {prepared}");
    if check {
        let diagnostics = call(&mut plane, "system.diagnostics", json!({}))?;
        println!(
            "check diagnostics nativeAdapterKind={}",
            diagnostics["nativeAdapterKind"]
        );
        let stopped = call(
            &mut plane,
            "session.stop",
            json!({ "sessionId": "vm-cable-route", "idempotencyKey": "vm-cable-route-stop" }),
        )?;
        println!("check stopped: {stopped}");
        return Ok(());
    }
    #[cfg(windows)]
    let tone = match tone_hz {
        Some(hz) => Some(tone::Run::start(
            hz,
            render_endpoint.ok_or("--tone needs --render-endpoint")?,
            capture_endpoint.ok_or("--tone needs --capture-endpoint")?,
        )?),
        None => None,
    };
    #[cfg(not(windows))]
    let _ = (tone_hz, render_endpoint, capture_endpoint);
    let started = call(
        &mut plane,
        "session.start",
        json!({ "sessionId": "vm-cable-route", "idempotencyKey": "vm-cable-route-start" }),
    )?;
    println!("started: {started}");
    println!("cable route running: {render_bus} -> {capture_bus} for {seconds} s");
    #[cfg(windows)]
    report_bridge_layouts(&mut plane, "after OPEN")?;
    let start = Instant::now();
    let mut progress = start;
    let mut max_pass_gap = Duration::ZERO;
    let mut last = start;
    let mut failed = None;
    let mut stalled = false;
    let mut maintained = false;
    let mut last_poll = start;
    let mut timeline: Vec<String> = Vec::new();
    while start.elapsed() < Duration::from_secs(seconds) {
        if let Some(at) = stall_at_s {
            if !stalled && start.elapsed() >= Duration::from_secs(at) {
                stalled = true;
                println!(
                    "stall: service loop paused for {stall_ms} ms at {} ms",
                    start.elapsed().as_millis()
                );
                std::thread::sleep(Duration::from_millis(stall_ms));
                println!(
                    "stall: service loop resumed at {} ms",
                    start.elapsed().as_millis()
                );
            }
        }
        if let Some((at, command)) = &maintenance {
            if !maintained && start.elapsed() >= Duration::from_secs(*at) {
                maintained = true;
                run_maintenance(&mut plane, command, maintenance_resume, start)?;
                // The command took the service loop's time on purpose.
                last = Instant::now();
            }
        }
        let now = Instant::now();
        max_pass_gap = max_pass_gap.max(now - last);
        last = now;
        plane.service_running_native_audio(now);
        // Analyse from 2 s after the route started until 1 s before it stops.
        #[cfg(windows)]
        if let Some(tone) = &tone {
            let elapsed = start.elapsed();
            tone.set_measuring(
                elapsed >= Duration::from_secs(2)
                    && elapsed + Duration::from_secs(1) < Duration::from_secs(seconds),
            );
        }
        if progress.elapsed() >= Duration::from_secs(1) {
            progress = Instant::now();
            let diagnostics = call(&mut plane, "system.diagnostics", json!({}))?;
            println!(
                "progress {} ms: cableRoute={} max_service_gap_us={}",
                start.elapsed().as_millis(),
                diagnostics["cableRoute"],
                max_pass_gap.as_micros()
            );
            max_pass_gap = Duration::ZERO;
            let state = &diagnostics["cableRoute"]["state"];
            // After a removal the maintenance end stops the route on purpose.
            if maintained && !maintenance_resume && state == "failed" {
                println!("route stopped after the removal, as expected");
                break;
            }
            if state != "running" && !(tolerate_reconnect && state == "reconnecting") {
                failed = Some(diagnostics["cableRoute"].to_string());
                break;
            }
        }
        if tolerate_reconnect && last_poll.elapsed() >= Duration::from_millis(100) {
            last_poll = Instant::now();
            let diagnostics = call(&mut plane, "system.diagnostics", json!({}))?;
            let state = diagnostics["cableRoute"]["state"]
                .as_str()
                .unwrap_or("unknown")
                .to_owned();
            if timeline.last() != Some(&state) {
                println!("state {} ms: {state}", start.elapsed().as_millis());
                timeline.push(state);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    if tolerate_reconnect {
        println!("state timeline: {}", timeline.join(" -> "));
    }
    #[cfg(windows)]
    report_bridge_layouts(&mut plane, "before CLOSE")?;
    let diagnostics = call(&mut plane, "system.diagnostics", json!({}))?;
    println!("final cableRoute={}", diagnostics["cableRoute"]);
    let expected_end = if maintenance.is_some() && !maintenance_resume {
        "failed"
    } else {
        "running"
    };
    if maintenance.is_some() && !maintained {
        failed = Some(format!(
            "the run ended before the maintenance window: {}",
            diagnostics["cableRoute"]
        ));
    }
    if tolerate_reconnect && failed.is_none() && diagnostics["cableRoute"]["state"] != expected_end
    {
        failed = Some(diagnostics["cableRoute"].to_string());
    }
    #[cfg(windows)]
    if let Some(tone) = tone {
        let (result, reference) = tone.finish()?;
        println!("tone result (Cable B Output): {result}");
        println!("tone reference (Cable A Input loopback): {reference}");
    }
    let stopped = call(
        &mut plane,
        "session.stop",
        json!({ "sessionId": "vm-cable-route", "idempotencyKey": "vm-cable-route-stop" }),
    )?;
    println!("stopped: {stopped}");
    let diagnostics = call(&mut plane, "system.diagnostics", json!({}))?;
    println!("after stop cableRoute={}", diagnostics["cableRoute"]);
    match failed {
        Some(route) => Err(format!("cable route stopped early: {route}")),
        None => Ok(()),
    }
}

#[cfg(windows)]
mod tone {
    use audiorouter_windows_audio::{
        enumerate_active_endpoints, AudioError, AudioServiceThreadGuard, EndpointDirection,
        SharedCapture, SharedRender,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;

    const RATE: f64 = 48_000.0;
    const AMPLITUDE: f32 = 0.05;

    fn sample(hz: f64, index: u64) -> f32 {
        (f64::from(AMPLITUDE) * (2.0 * std::f64::consts::PI * hz * index as f64 / RATE).sin())
            as f32
    }

    fn audio(error: AudioError) -> String {
        format!("{error:?}")
    }

    /// Streaming discontinuity count of a recorded pure tone (left channel).
    #[derive(Default)]
    pub struct Analysis {
        coefficient: f32,
        // The two previous samples, oldest first; prediction needs both.
        history: (Option<f32>, Option<f32>),
        samples: u64,
        tone_samples: u64,
        peak: f32,
        glitches: u64,
        last_glitch: Option<u64>,
        first_glitches_s: Vec<f64>,
        max_residual: f32,
        zero_run: u64,
        silent_runs: u64,
        silent_samples: u64,
        flags: u64,
    }

    impl Analysis {
        fn new(hz: f64) -> Self {
            Self {
                coefficient: (2.0 * (2.0 * std::f64::consts::PI * hz / RATE).cos()) as f32,
                ..Self::default()
            }
        }

        /// Measurement starts or stops: the next sample has no predecessor.
        fn reset_history(&mut self) {
            self.history = (None, None);
            self.zero_run = 0;
        }

        fn push(&mut self, x: f32) {
            self.samples += 1;
            self.peak = self.peak.max(x.abs());
            if x.abs() > AMPLITUDE / 4.0 {
                self.tone_samples += 1;
            }
            if let (Some(older), Some(old)) = self.history {
                let residual = (x - (self.coefficient * old - older)).abs();
                if residual > AMPLITUDE * 0.05 {
                    self.max_residual = self.max_residual.max(residual / AMPLITUDE);
                    // Detections within 64 samples are one glitch.
                    if self
                        .last_glitch
                        .is_none_or(|last| self.samples - last >= 64)
                    {
                        self.glitches += 1;
                        if self.first_glitches_s.len() < 20 {
                            self.first_glitches_s.push(self.samples as f64 / RATE);
                        }
                    }
                    self.last_glitch = Some(self.samples);
                }
            }
            self.history = (self.history.1, Some(x));
            // Underruns render exact digital silence; a run of zeros longer
            // than two samples cannot occur inside the sine.
            if x == 0.0 {
                self.zero_run += 1;
            } else {
                if self.zero_run > 2 {
                    self.silent_runs += 1;
                    self.silent_samples += self.zero_run;
                }
                self.zero_run = 0;
            }
        }
    }

    impl std::fmt::Display for Analysis {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let first: Vec<f64> = self
                .first_glitches_s
                .iter()
                .map(|seconds| (seconds * 1000.0).round() / 1000.0)
                .collect();
            write!(
                f,
                "analysed_s={:.1} tone_fraction={:.3} peak={:.4} glitches={} max_residual={:.2} silent_runs={} silent_samples={} discontinuity_flags={} first_glitches_s={first:?}",
                self.samples as f64 / RATE,
                self.tone_samples as f64 / self.samples.max(1) as f64,
                self.peak,
                self.glitches,
                self.max_residual,
                self.silent_runs,
                self.silent_samples,
                self.flags,
            )
        }
    }

    pub struct Run {
        stop: Arc<AtomicBool>,
        measuring: Arc<AtomicBool>,
        generator: JoinHandle<Result<(), String>>,
        result: JoinHandle<Result<Analysis, String>>,
        reference: JoinHandle<Result<Analysis, String>>,
    }

    fn generate(
        hz: f64,
        render_id: &str,
        channels: usize,
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let (_guard, _) = AudioServiceThreadGuard::enter();
        let mut render = SharedRender::open_with_headroom(render_id, 500_000).map_err(audio)?;
        let mut next = 0_u64;
        let mut chunk = Vec::with_capacity(4096 * channels * 4);
        let mut fill = |render: &SharedRender, next: &mut u64| -> Result<(), String> {
            chunk.clear();
            for index in *next..*next + 4096 {
                let bytes = sample(hz, index).to_le_bytes();
                for _ in 0..channels {
                    chunk.extend_from_slice(&bytes);
                }
            }
            *next += u64::from(render.submit_bytes(&chunk, channels * 4).map_err(audio)?);
            Ok(())
        };
        fill(&render, &mut next)?;
        render.start().map_err(audio)?;
        while !stop.load(Ordering::Acquire) {
            render.wait_for_data(20).map_err(audio)?;
            fill(&render, &mut next)?;
        }
        Ok(())
    }

    fn record(
        hz: f64,
        id: &str,
        loopback: bool,
        stop: &AtomicBool,
        measuring: &AtomicBool,
    ) -> Result<Analysis, String> {
        let (_guard, _) = AudioServiceThreadGuard::enter();
        let endpoint = enumerate_active_endpoints()
            .map_err(audio)?
            .into_iter()
            .find(|endpoint| endpoint.id == id)
            .ok_or("recorded endpoint disappeared")?;
        let frame_bytes = usize::from(endpoint.channels) * 4;
        let mut capture = if loopback {
            SharedCapture::open_loopback(id)
        } else {
            SharedCapture::open(id, 0)
        }
        .map_err(audio)?;
        let mut buffer = vec![0_u8; 48_000 * frame_bytes];
        let mut analysis = Analysis::new(hz);
        let mut was_measuring = false;
        capture.start().map_err(audio)?;
        while !stop.load(Ordering::Acquire) {
            capture.wait_for_data(20).map_err(audio)?;
            while let Some((packet, bytes)) = capture
                .next_packet_into(&mut buffer, frame_bytes)
                .map_err(audio)?
            {
                let measure = measuring.load(Ordering::Acquire);
                if measure != was_measuring {
                    analysis.reset_history();
                    was_measuring = measure;
                }
                if !measure {
                    continue;
                }
                // AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY
                if packet.flags & 0x1 != 0 {
                    analysis.flags += 1;
                }
                for frame in buffer[..bytes].chunks_exact(frame_bytes) {
                    analysis.push(f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]));
                }
            }
        }
        Ok(analysis)
    }

    impl Run {
        pub fn start(hz: f64, render_id: String, capture_id: String) -> Result<Self, String> {
            let endpoints = enumerate_active_endpoints().map_err(audio)?;
            let find = |id: &str, direction| {
                endpoints
                    .iter()
                    .find(|endpoint| endpoint.id == id && endpoint.direction == direction)
                    .cloned()
                    .ok_or_else(|| format!("endpoint {id} ({direction:?}) is not active"))
            };
            let render = find(&render_id, EndpointDirection::Render)?;
            find(&capture_id, EndpointDirection::Capture)?;
            if !render.is_ieee_float32() || render.sample_rate_hz != 48_000 {
                return Err("the render endpoint must be 48 kHz float32".into());
            }
            let stop = Arc::new(AtomicBool::new(false));
            let measuring = Arc::new(AtomicBool::new(false));
            let channels = usize::from(render.channels);
            let generator = {
                let stop = Arc::clone(&stop);
                let render_id = render_id.clone();
                std::thread::spawn(move || generate(hz, &render_id, channels, &stop))
            };
            let recorder = |id: String, loopback: bool| {
                let stop = Arc::clone(&stop);
                let measuring = Arc::clone(&measuring);
                std::thread::spawn(move || record(hz, &id, loopback, &stop, &measuring))
            };
            let result = recorder(capture_id, false);
            let reference = recorder(render_id, true);
            Ok(Self {
                stop,
                measuring,
                generator,
                result,
                reference,
            })
        }

        pub fn set_measuring(&self, measuring: bool) {
            self.measuring.store(measuring, Ordering::Release);
        }

        pub fn finish(self) -> Result<(Analysis, Analysis), String> {
            self.measuring.store(false, Ordering::Release);
            self.stop.store(true, Ordering::Release);
            let join = |handle: JoinHandle<Result<Analysis, String>>| {
                handle
                    .join()
                    .map_err(|_| "tone recorder panicked".to_owned())?
            };
            let result = join(self.result)?;
            let reference = join(self.reference)?;
            self.generator
                .join()
                .map_err(|_| "tone generator panicked".to_owned())??;
            Ok((result, reference))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn streaming_analysis_matches_the_live_harness_cases() {
            let mut clean = Analysis::new(997.0);
            (0..48_000).for_each(|index| clean.push(sample(997.0, index)));
            assert_eq!((clean.glitches, clean.silent_runs), (0, 0));
            // Drop one 480-frame block and zero another (live harness case).
            let mut damaged = Analysis::new(997.0);
            (0..10_000)
                .chain(10_480..30_000)
                .enumerate()
                .for_each(|(position, index)| {
                    damaged.push(if (20_000..20_480).contains(&position) {
                        0.0
                    } else {
                        sample(997.0, index)
                    })
                });
            assert_eq!(damaged.glitches, 3, "drop, zero start and zero end");
            assert_eq!((damaged.silent_runs, damaged.silent_samples), (1, 480));
            let mut low = Analysis::new(47.0);
            (0..96_000).for_each(|index| low.push(sample(47.0, index)));
            assert_eq!(low.glitches, 0);
        }
    }
}

//! Opt-in plugin census (full VST compatibility plan, phase 0).
//!
//! Walks folders of installed plugins (VST2 DLLs and VST3 bundles, 64-bit and
//! 32-bit) and runs each supported effect through the production path: the
//! dispatcher's `plugins.parameters`, then the real isolated worker for the
//! plugin's format and bitness at mono and stereo: start, 100 blocks of a
//! tone, save state, restore, restore into a fresh worker. Every result is
//! recorded, none asserted, so one bad plugin never hides the rest.
//!
//! ```text
//! AUDIOROUTER_CENSUS_DIRS="C:\Program Files\VSTPlugins;C:\Program Files\Common Files\VST3"
//! AUDIOROUTER_CENSUS_SKIP="Name A,Name B"       (substrings, comma or semicolon separated)
//! Blue Cat plugins are always skipped (demo windows) unless AUDIOROUTER_CENSUS_RUN_DEMOS=1.
//! AUDIOROUTER_CENSUS_REPORT=C:\path\census.json (also writes .md beside it)
//! cargo test -p audiorouter-control plugin_census -- --ignored --nocapture
//! ```
//!
//! It opens no audio device and no plugin editor (the VST2 chain matrix in
//! `crates/plugin-host/tests` covers editors). A plugin that opens a licence
//! or demo dialog can block a worker until the supervisor deadline: skip it.
#![cfg(windows)]

use super::*;
use audiorouter_plugin_host::{
    inspect_binary, worker_clock_tick, MidiEvent, PluginCompatibility, PluginFormat,
    SupervisedWorkerProcess, WorkerFrame,
};
use std::path::{Path, PathBuf};

/// One plugin file or bundle found under a census folder.
fn candidates(directory: &Path, found: &mut Vec<PathBuf>, depth: usize) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        match name.as_deref() {
            Some("vst3") => found.push(path),
            Some("dll") if path.is_file() => found.push(path),
            _ if path.is_dir() && depth < 3 => candidates(&path, found, depth + 1),
            _ => {}
        }
    }
}

fn tone(block: u64, channels: u16) -> Vec<f32> {
    (0..128_u64)
        .flat_map(|frame| {
            let value = 0.25
                * (std::f32::consts::TAU * 220.0 * (block * 128 + frame) as f32 / 48_000.0).sin();
            std::iter::repeat_n(value, usize::from(channels))
        })
        .collect()
}

/// Everything one width tells about one plugin; an `Err` is the first step
/// that failed.
fn census_width(
    identity: &audiorouter_plugin_host::PluginIdentity,
    root: &Path,
    channels: u16,
) -> serde_json::Value {
    let kind = PluginWorkerKind::for_identity(identity.format, identity.architecture);
    let executable = match require_plugin_worker(kind) {
        Ok(path) => path,
        Err(error) => {
            return json!({ "channels": channels, "failed": format!("no worker: {error:?}") })
        }
    };
    let spawn = || match kind {
        PluginWorkerKind::Vst2 | PluginWorkerKind::Vst2X86 => {
            SupervisedWorkerProcess::spawn_verified_with_sample_rate(
                &executable,
                identity,
                std::slice::from_ref(&root.to_path_buf()),
                channels,
                48_000,
                Instant::now(),
            )
        }
        PluginWorkerKind::Vst3 | PluginWorkerKind::Vst3X86 => {
            SupervisedWorkerProcess::spawn_verified_native_vst3_with_sample_rate(
                &executable,
                identity,
                std::slice::from_ref(&root.to_path_buf()),
                channels,
                48_000,
                Instant::now(),
            )
        }
    };
    let mut worker = match spawn() {
        Ok(worker) => worker,
        Err(error) => return json!({ "channels": channels, "failed": format!("start: {error:?}") }),
    };
    // A plugin with a declared auxiliary input (a sidechain key) may be silent
    // on purpose when only its main input is fed, as it is here. Only the VST3
    // worker is asked: a failed bus query ends a VST2 worker.
    let is_vst3 = matches!(kind, PluginWorkerKind::Vst3 | PluginWorkerKind::Vst3X86);
    let key_inputs = if !is_vst3 {
        0
    } else {
        worker.describe_buses(Instant::now()).map_or(0, |buses| {
            buses
                .inputs
                .iter()
                .filter(|bus| {
                    bus.role == audiorouter_plugin_host::bus_discovery::AudioBusRole::Auxiliary
                })
                .count()
        })
    };
    let saved = worker.save_state(Instant::now());
    let state_bytes = saved.as_ref().map(|asset| asset.bytes.len()).ok();
    let (mut peak, mut difference, mut non_finite) = (0.0_f32, 0.0_f32, false);
    let mut audio_error = None;
    for block in 0..100_u64 {
        let samples = tone(block, channels);
        let frame = match WorkerFrame::new(
            block + 1,
            worker_clock_tick().saturating_add(10_000),
            channels,
            samples.clone(),
        ) {
            Ok(frame) => frame,
            Err(error) => {
                audio_error = Some(format!("frame: {error:?}"));
                break;
            }
        };
        match worker.process(frame, vec![], Instant::now()) {
            Ok(output) => {
                for (sample, input) in output.samples.into_iter().zip(samples) {
                    non_finite |= !sample.is_finite();
                    peak = peak.max(sample.abs());
                    difference = difference.max((sample - input).abs());
                }
            }
            Err(error) => {
                audio_error = Some(format!("process: {error:?}"));
                break;
            }
        }
    }
    let restore_same = saved
        .as_ref()
        .map_err(|error| format!("{error:?}"))
        .and_then(|asset| {
            worker
                .restore_state(asset.clone(), Instant::now())
                .map_err(|error| format!("{error:?}"))
        });
    let exit_ok = worker.shutdown().map(|status| status.success()).ok();
    let restore_fresh = match (&saved, spawn()) {
        (Ok(asset), Ok(mut fresh)) => {
            let result = fresh
                .restore_state(asset.clone(), Instant::now())
                .map_err(|error| format!("{error:?}"));
            let _ = fresh.shutdown();
            result
        }
        (Err(error), _) => Err(format!("no state to restore: {error:?}")),
        (_, Err(error)) => Err(format!("restart: {error:?}")),
    };
    json!({
        "channels": channels,
        "keyInputs": key_inputs,
        "stateBytes": state_bytes,
        "stateSaved": saved.is_ok(),
        "audioError": audio_error,
        "nonFinite": non_finite,
        "peak": peak,
        "changesSignal": difference > 0.001,
        "silent": peak <= 0.001,
        "restoreSame": restore_same.as_ref().err(),
        "restoreFresh": restore_fresh.as_ref().err(),
        "cleanExit": exit_ok,
    })
}

/// An instrument is played, not fed: start it in stereo, check it is quiet,
/// hold middle C and measure what comes out, then release the note.
fn census_instrument(
    identity: &audiorouter_plugin_host::PluginIdentity,
    root: &Path,
) -> serde_json::Value {
    let kind = PluginWorkerKind::for_identity(identity.format, identity.architecture);
    let executable = match require_plugin_worker(kind) {
        Ok(path) => path,
        Err(error) => return json!({ "failed": format!("no worker: {error:?}") }),
    };
    let mut worker = match SupervisedWorkerProcess::spawn_instrument_verified(
        &executable,
        identity,
        std::slice::from_ref(&root.to_path_buf()),
        2,
        48_000,
        Instant::now(),
    ) {
        Ok(worker) => worker,
        Err(error) => return json!({ "failed": format!("start: {error:?}") }),
    };
    let mut sequence = 0_u64;
    let mut non_finite = false;
    let mut run = |worker: &mut SupervisedWorkerProcess, blocks: u64| -> Result<f32, String> {
        let mut peak = 0.0_f32;
        for _ in 0..blocks {
            sequence += 1;
            let frame = WorkerFrame::new(
                sequence,
                worker_clock_tick().saturating_add(10_000),
                2,
                vec![0.0; 256],
            )
            .map_err(|error| format!("frame: {error:?}"))?;
            let output = worker
                .process(frame, vec![], Instant::now())
                .map_err(|error| format!("process: {error:?}"))?;
            for sample in output.samples {
                non_finite |= !sample.is_finite();
                peak = peak.max(sample.abs());
            }
        }
        Ok(peak)
    };
    let played = (|| {
        let quiet = run(&mut worker, 8)?;
        worker
            .send_midi(
                vec![MidiEvent::new(0, 0x90, 60, 110).map_err(|error| format!("{error:?}"))?],
                Instant::now(),
            )
            .map_err(|error| format!("note on: {error:?}"))?;
        let held = run(&mut worker, 150)?;
        worker
            .send_midi(
                vec![MidiEvent::new(0, 0x80, 60, 0).map_err(|error| format!("{error:?}"))?],
                Instant::now(),
            )
            .map_err(|error| format!("note off: {error:?}"))?;
        run(&mut worker, 4)?;
        Ok::<_, String>((quiet, held))
    })();
    let exit_ok = worker.shutdown().map(|status| status.success()).ok();
    match played {
        Ok((quiet, held)) => json!({
            "quietPeak": quiet,
            "heldPeak": held,
            "sounds": held > 0.001 && held > quiet * 10.0,
            "nonFinite": non_finite,
            "cleanExit": exit_ok,
        }),
        Err(error) => json!({ "failed": error, "cleanExit": exit_ok }),
    }
}

/// The sub-plugins a VST2 shell DLL offers, as (count, first ID, first name).
/// A plain VST2 or any failure yields `None`: the census then tests the file
/// as it is.
fn shell_first_sub(
    identity: &audiorouter_plugin_host::PluginIdentity,
    root: &Path,
) -> Option<(usize, u32, String)> {
    if identity.format != PluginFormat::Vst2 {
        return None;
    }
    let kind = PluginWorkerKind::for_identity(identity.format, identity.architecture);
    let executable = require_plugin_worker(kind).ok()?;
    let roots = [root.to_path_buf()];
    let mut worker = SupervisedWorkerProcess::spawn_verified_with_sample_rate(
        &executable,
        identity,
        &roots,
        2,
        48_000,
        Instant::now(),
    )
    .or_else(|_| {
        SupervisedWorkerProcess::spawn_instrument_verified(
            &executable,
            identity,
            &roots,
            2,
            48_000,
            Instant::now(),
        )
    })
    .ok()?;
    let plugins = worker.describe_shell(Instant::now()).ok()?;
    let _ = worker.shutdown();
    let first = plugins.first()?;
    Some((plugins.len(), first.id, first.name.clone()))
}

fn census_one(path: &Path, root: &Path, plane: &mut ControlPlane) -> serde_json::Value {
    let mut identity = match inspect_binary(path, std::slice::from_ref(&root.to_path_buf())) {
        Ok(identity) => identity,
        Err(error) => return json!({ "path": path, "refused": format!("{error:?}") }),
    };
    // A shell DLL hosts several effects behind one file. It cannot run until
    // one is chosen, so the census tests the first and says so in the report.
    let shell = shell_first_sub(&identity, root);
    if let Some((_, id, _)) = &shell {
        identity.metadata.class_ids = vec![format!("{id:08X}")];
    }
    let compatibility = identity.compatibility();
    let mut result = json!({
        "path": path,
        "format": match identity.format { PluginFormat::Vst3 => "vst3", PluginFormat::Vst2 => "vst2", _ => "unknown" },
        "architecture": format!("{:?}", identity.architecture),
        "compatibility": format!("{compatibility:?}"),
    });
    if let Some((count, id, name)) = &shell {
        result["shell"] =
            json!({ "count": count, "testedId": format!("{id:08X}"), "testedName": name });
    }
    if !matches!(
        compatibility,
        PluginCompatibility::SupportedVst3X64
            | PluginCompatibility::SupportedVst2X64Gated
            | PluginCompatibility::SupportedVst3X86
            | PluginCompatibility::SupportedVst2X86
    ) {
        result["skipped"] = json!("not a supported effect");
        return result;
    }
    if identity.is_instrument() {
        result["instrument"] = census_instrument(&identity, root);
        return result;
    }
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "plugins.parameters".into(),
        params: Some(json!({ "path": path })),
    });
    result["parameters"] = match (&response.error, &response.result) {
        (None, Some(value)) => json!(value["parameters"].as_array().map_or(0, Vec::len)),
        (Some(error), _) => json!({ "error": error.message }),
        _ => json!({ "error": "no result" }),
    };
    result["widths"] = json!([
        census_width(&identity, root, 1),
        census_width(&identity, root, 2)
    ]);
    result
}

#[test]
#[ignore = "opt-in census of installed plugins; see the module documentation"]
fn plugin_census() {
    let directories = std::env::var("AUDIOROUTER_CENSUS_DIRS").expect("AUDIOROUTER_CENSUS_DIRS");
    let skip = std::env::var("AUDIOROUTER_CENSUS_SKIP").unwrap_or_default();
    let mut plane = ControlPlane::default();
    let mut rows = Vec::new();
    for directory in directories.split(';').filter(|entry| !entry.is_empty()) {
        let root = PathBuf::from(directory);
        // `plugins.parameters` only accepts a path from a current scan.
        let scan = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "plugins.scan".into(),
            params: Some(json!({ "directory": root })),
        });
        if let Some(error) = scan.error {
            eprintln!("census: scan of {directory} failed: {}", error.message);
        }
        let mut found = Vec::new();
        candidates(&root, &mut found, 0);
        found.sort();
        for path in found {
            let text = path.display().to_string();
            // Blue Cat demos open a "Limiting demo" window while the owner may
            // be playing or on a call: they are left out unless asked for.
            let demo = std::env::var_os("AUDIOROUTER_CENSUS_RUN_DEMOS")
                .is_none_or(|value| value != "1")
                && ["BC PatchWork", "Blue Cat"]
                    .iter()
                    .any(|name| text.contains(name));
            if demo
                || skip
                    .split([',', ';'])
                    .filter(|part| !part.is_empty())
                    .any(|part| text.contains(part))
            {
                rows.push(
                    json!({ "path": text, "skipped": "left out by AUDIOROUTER_CENSUS_SKIP" }),
                );
                continue;
            }
            eprintln!("census: {text}");
            rows.push(census_one(&path, &root, &mut plane));
        }
    }
    let report = json!({ "plugins": rows });
    let destination = std::env::var("AUDIOROUTER_CENSUS_REPORT").map_or_else(
        |_| std::env::temp_dir().join("plugin-census.json"),
        PathBuf::from,
    );
    std::fs::write(&destination, serde_json::to_string_pretty(&report).unwrap()).unwrap();
    std::fs::write(destination.with_extension("md"), census_markdown(&report)).unwrap();
    eprintln!("{}", census_markdown(&report));
    eprintln!("report: {}", destination.display());
}

fn census_markdown(report: &serde_json::Value) -> String {
    let mut text = String::from(
        "| Plugin | Format | Bits | Params | Mono | Stereo | Notes |\n|---|---|---|---|---|---|---|\n",
    );
    for row in report["plugins"].as_array().into_iter().flatten() {
        let name = Path::new(row["path"].as_str().unwrap_or("?"))
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        if let Some(reason) = row["refused"].as_str().or_else(|| row["skipped"].as_str()) {
            text.push_str(&format!("| {name} | - | - | - | - | - | {reason} |\n"));
            continue;
        }
        if row["instrument"].is_object() {
            let instrument = &row["instrument"];
            let outcome = if let Some(failed) = instrument["failed"].as_str() {
                format!("FAILED {failed}")
            } else if instrument["nonFinite"] == true {
                "non-finite".into()
            } else if instrument["sounds"] == true {
                "plays a note".into()
            } else {
                "silent with a note held".into()
            };
            text.push_str(&format!(
                "| {name} | {} | {} | - | - | {outcome} | instrument |\n",
                row["format"].as_str().unwrap_or("?"),
                row["architecture"].as_str().unwrap_or("?"),
            ));
            continue;
        }
        let width = |index: usize| -> String {
            let width = &row["widths"][index];
            if let Some(failed) = width["failed"].as_str() {
                return format!("FAILED {failed}");
            }
            let mut flags = Vec::new();
            if width["audioError"].is_string() {
                flags.push("audio error");
            }
            if width["nonFinite"] == true {
                flags.push("non-finite");
            }
            if width["silent"] == true {
                flags.push("silent");
            }
            if width["changesSignal"] == false {
                flags.push("pass-through");
            }
            if !width["restoreSame"].is_null() || !width["restoreFresh"].is_null() {
                flags.push("restore failed");
            }
            if width["stateSaved"] == false {
                flags.push("no state");
            }
            if flags.is_empty() {
                "ok".into()
            } else {
                flags.join(", ")
            }
        };
        text.push_str(&format!(
            "| {name} | {} | {} | {} | {} | {} | |\n",
            row["format"].as_str().unwrap_or("?"),
            row["architecture"].as_str().unwrap_or("?"),
            row["parameters"],
            width(0),
            width(1),
        ));
    }
    text
}

/// Role discovery must not depend on sidecars (including stale/fabricated
/// CIDs), PE strings, past load attempts, or a binary-wide instrument flag.
#[test]
#[ignore = "requires the rebuilt workers, SDK AGain/mda and the repository VST2 instrument"]
fn first_scan_discovers_exact_vst_roles_in_the_real_workers() {
    let root = std::env::temp_dir().join(format!(
        "audiorouter-role-{}-{}",
        std::process::id(),
        unix_epoch_seconds()
    ));
    std::fs::create_dir(&root).unwrap();
    let copy_fixture = |env: &str, name: &str, instrument_hint: Option<bool>| {
        let source = PathBuf::from(std::env::var_os(env).expect(env));
        let destination = root.join(name);
        let binary = if let Some(instrument) = instrument_hint {
            let identity = inspect_binary(&source, &[source.parent().unwrap().to_owned()]).unwrap();
            let architecture =
                if identity.architecture == audiorouter_plugin_host::PeArchitecture::X86 {
                    "x86-win"
                } else {
                    "x86_64-win"
                };
            let contents = destination.join("Contents");
            std::fs::create_dir_all(contents.join(architecture)).unwrap();
            std::fs::create_dir_all(contents.join("Resources")).unwrap();
            std::fs::write(contents.join("Resources/moduleinfo.json"), json!({
                "Factory Info": { "Vendor": "Sidecar Test" },
                "Compatibility": [{"New":"00000000000000000000000000000000"}],
                "Classes": [{"Category":"Audio Module Class","CID":"00000000000000000000000000000000",
                    "Sub Categories":[if instrument { "Instrument" } else { "Fx" }]}]
            }).to_string()).unwrap();
            let binary = contents.join(architecture).join(name);
            std::fs::copy(identity.binary_path, &binary).unwrap();
            binary
        } else {
            std::fs::copy(source, &destination).unwrap();
            destination.clone()
        };
        (destination, binary)
    };
    let (again, _) = copy_fixture("AUDIOROUTER_VST3_FIXTURE", "again.vst3", Some(true));
    let (mda, _) = copy_fixture("AUDIOROUTER_TEST_VST3_INSTRUMENT", "mda.vst3", Some(false));
    let (synth, _) = copy_fixture("AUDIOROUTER_TEST_VST2_INSTRUMENT", "synth.dll", None);
    let mut plane = ControlPlane::default();
    let mut call = |method: &str, params: serde_json::Value| {
        let reply = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        });
        assert!(reply.error.is_none(), "{method}: {:?}", reply.error);
        reply.result.unwrap()
    };
    let passive = call("plugins.inspect", json!({ "path": again }));
    assert_eq!(passive["identity"]["instrument"], true);
    assert!(passive["identity"].get("role").is_none());
    assert_eq!(
        call("plugins.list", json!({"directory":root}))["entries"],
        json!([])
    );
    let scan = call("plugins.scan", json!({ "directory": root }));
    let identity = |path: &Path| {
        let entry = scan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| {
                entry["path"]
                    .as_str()
                    .is_some_and(|text| Path::new(text) == path)
            })
            .unwrap();
        assert!(entry["error"].is_null(), "{entry}");
        &entry["identity"]
    };
    let again_info = identity(&again);
    assert_eq!(again_info["role"], "effect");
    assert!(!again_info["classIds"]
        .as_array()
        .unwrap()
        .contains(&json!("0".repeat(32))));
    assert_eq!(identity(&synth)["role"], "instrument");
    let mda_info = identity(&mda);
    assert_eq!(mda_info["role"], "mixed");
    let classes = mda_info["classes"].as_array().unwrap();
    let jx10 = classes
        .iter()
        .find(|class| {
            class["name"]
                .as_str()
                .is_some_and(|name| name.to_ascii_lowercase().contains("jx10"))
        })
        .unwrap();
    let effect = classes
        .iter()
        .find(|class| class["role"] == "effect")
        .unwrap();
    assert_eq!(jx10["role"], "instrument");
    call(
        "plugins.parameters",
        json!({ "path": mda, "classId": jx10["id"], "instrument": true }),
    );
    call(
        "plugins.parameters",
        json!({ "path": mda, "classId": effect["id"] }),
    );
    assert_eq!(call("plugins.list", json!({"directory":root})), scan);
    assert_eq!(
        call("plugins.inventory", json!({}))["inventories"],
        json!([scan])
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires the rebuilt VST2 worker and the discovery-hang instrument fixture"]
fn scan_contains_a_vst2_load_timeout_without_guessing_its_role() {
    let root = std::env::temp_dir().join(format!(
        "audiorouter-role-timeout-{}-{}",
        std::process::id(),
        unix_epoch_seconds()
    ));
    std::fs::create_dir(&root).unwrap();
    let hanging = root.join("a-hangs.dll");
    let synth = root.join("b-synth.dll");
    std::fs::copy(
        std::env::var_os("AUDIOROUTER_TEST_VST2_DISCOVERY_HANG").unwrap(),
        &hanging,
    )
    .unwrap();
    std::fs::copy(
        std::env::var_os("AUDIOROUTER_TEST_VST2_INSTRUMENT").unwrap(),
        &synth,
    )
    .unwrap();
    let mut plane = ControlPlane::default();
    let mut call = |method: &str, params: Value| {
        let reply = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        });
        assert!(reply.error.is_none(), "{method}: {:?}", reply.error);
        reply.result.unwrap()
    };
    let started = Instant::now();
    let scan = call("plugins.scan", json!({"directory":root}));
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "per-candidate bound elapsed: {:?}",
        started.elapsed()
    );
    assert_eq!(scan["entries"][0]["identity"]["role"], "unknown");
    assert_eq!(scan["entries"][0]["errorCode"], "roleDiscoveryQuarantined");
    assert_eq!(scan["entries"][1]["identity"]["role"], "instrument");
    let started = Instant::now();
    assert_eq!(call("plugins.list", json!({"directory":root})), scan);
    let rescanned = call("plugins.scan", json!({"directory":root}));
    assert_eq!(
        rescanned["entries"][0]["errorCode"],
        "roleDiscoveryQuarantined"
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "passive list or quarantine reloaded the hanging DLL"
    );
    // A different binary at the same path needs no retry; the quarantine is
    // tied to the fingerprint. Copying also checks the hung DLL was released.
    std::fs::copy(&synth, &hanging).unwrap();
    let rescanned = call("plugins.scan", json!({"directory":root}));
    assert_eq!(rescanned["entries"][0]["identity"]["role"], "instrument");
    std::fs::remove_dir_all(root).unwrap();
}

/// A window on a message-pumping thread, like the desktop shell's editor host.
mod host_window {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            extended_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: *mut c_void,
            menu: *mut c_void,
            instance: *mut c_void,
            parameter: *mut c_void,
        ) -> *mut c_void;
        fn DestroyWindow(window: *mut c_void) -> i32;
        fn PeekMessageW(
            message: *mut [usize; 6],
            window: *mut c_void,
            minimum: u32,
            maximum: u32,
            remove: u32,
        ) -> i32;
        fn TranslateMessage(message: *const [usize; 6]) -> i32;
        fn DispatchMessageW(message: *const [usize; 6]) -> isize;
    }

    pub struct HostWindow {
        pub handle: u64,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl HostWindow {
        pub fn open() -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let (sender, receiver) = std::sync::mpsc::channel();
            let thread_stop = Arc::clone(&stop);
            let thread = std::thread::spawn(move || {
                let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
                let title: Vec<u16> = "census editor host\0".encode_utf16().collect();
                // SAFETY: NUL-terminated buffers outlive the synchronous call.
                let window = unsafe {
                    CreateWindowExW(
                        0,
                        class.as_ptr(),
                        title.as_ptr(),
                        0,
                        100,
                        100,
                        800,
                        600,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                sender.send(window as usize).expect("send window");
                let mut message = [0_usize; 6];
                while !thread_stop.load(Ordering::Acquire) {
                    // SAFETY: non-blocking pump of this thread's windows.
                    unsafe {
                        while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, 1) != 0 {
                            TranslateMessage(&message);
                            DispatchMessageW(&message);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                // SAFETY: created on this thread.
                unsafe { DestroyWindow(window) };
            });
            let handle = receiver.recv().expect("host window") as u64;
            assert_ne!(handle, 0, "host window creation failed");
            Self {
                handle,
                stop,
                thread: Some(thread),
            }
        }
    }

    impl Drop for HostWindow {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Owner report (issue #136): the plugin window could only open after Play.
/// With the session stopped, `plugins.openEditor` starts that one plugin's
/// worker, opens its editor, and `plugins.closeEditor` ends the worker again.
#[test]
#[ignore = "requires AUDIOROUTER_TEST_PLUGIN (an effect with an editor) and the packaged workers"]
fn the_editor_opens_while_the_session_is_stopped() {
    use crate::test_support::session;
    use audiorouter_domain::{Node, Port};
    let path = PathBuf::from(std::env::var_os("AUDIOROUTER_TEST_PLUGIN").unwrap());
    let root = path.parent().unwrap().to_path_buf();
    let identity = inspect_binary(&path, std::slice::from_ref(&root)).unwrap();
    let state_root =
        std::env::temp_dir().join(format!("audiorouter-stopped-editor-{}", std::process::id()));
    std::fs::create_dir_all(&state_root).unwrap();
    let storage = audiorouter_storage::Storage::open(state_root.join("state.sqlite")).unwrap();
    let mut plane = ControlPlane::with_storage("stopped-editor", storage);
    let mut saved = session();
    saved.nodes.push(Node {
        id: EntityId::new("effect"),
        name: "Effect".into(),
        kind: NodeKind::Plugin,
        type_version: 1,
        enabled: true,
        bypass: false,
        parameters: serde_json::from_value(json!({
            "path": identity.path, "format": if identity.format == PluginFormat::Vst3 { "vst3" } else { "vst2" },
            "classId": "default", "fingerprint": identity.sha256
        }))
        .unwrap(),
        ports: vec![
            Port { name: "in".into(), direction: PortDirection::Input, channels: 2 },
            Port { name: "out".into(), direction: PortDirection::Output, channels: 2 },
        ],
    });
    plane.insert_session(saved.clone()).unwrap();
    plane.active_session_id = Some(saved.id.clone());
    let mut call = |method: &str, params: serde_json::Value| {
        plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: method.into(),
            params: Some(params),
        })
    };
    let scan = call("plugins.scan", json!({ "directory": root }));
    assert!(scan.error.is_none(), "{:?}", scan.error);
    let window = host_window::HostWindow::open();
    let node = json!({ "sessionId": saved.id.as_str(), "nodeId": "effect" });
    // Nothing is playing: before this change the answer was "available while
    // its route is playing".
    let mut open = node.clone();
    open["parentWindow"] = json!(window.handle);
    open["ownerProcessId"] = json!(std::process::id());
    let opened = call("plugins.openEditor", open);
    assert!(
        opened.error.is_none(),
        "stopped-session editor: {:?}",
        opened.error
    );
    assert_eq!(opened.result.unwrap()["state"], "open");
    let closed = call("plugins.closeEditor", node);
    assert!(closed.error.is_none(), "{:?}", closed.error);
    assert!(
        plane.editor_only_plugins.lock().unwrap().is_empty(),
        "the editor-only worker must end with its editor"
    );
    drop(window);
    drop(plane);
    let _ = std::fs::remove_dir_all(state_root);
}

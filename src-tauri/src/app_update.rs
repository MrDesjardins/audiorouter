//! In-app update for the per-user MSI (UI-18, SEC-11; owner decision
//! 2026-11-30): download a signed MSI in the background, then install it only
//! when the user chooses "Restart to update".
//!
//! * Discovery stays with the UI-18 release-list check. The page passes only a
//!   `vMAJOR.MINOR.PATCH` tag; this module builds the feed address
//!   (`…/releases/download/<tag>/latest.json` in this repository) itself, so
//!   no page can choose a host, URL or path.
//! * The Tauri updater plugin checks the minisign signature with the public
//!   key in `tauri.conf.json`. A release without a valid signature for this
//!   key is never staged or installed.
//! * The verified MSI is staged on disk beside the database and verified again
//!   immediately before it is handed to `msiexec`.
//! * Installing runs the same backend finalization as Quit (stop audio, finish
//!   recordings). A refused or unanswered quit installs nothing.
//! * Only a shell built into the per-user MSI updates itself. The NSIS
//!   (driver) profile and development builds keep the release-page link.
//!
//! None of this is reachable through REST, MCP or remote clients: replacing
//! the desktop build is a decision for the person at the window.
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::Manager;
use tauri_plugin_updater::UpdaterExt;

/// Where every update manifest lives: one `latest.json` per release.
const FEED_PREFIX: &str = "https://github.com/MrDesjardins/audiorouter/releases/download/";
/// The updater target for the per-user MSI. The release manifest lists only
/// this key, so an NSIS install (target `windows-x86_64-nsis`) never receives
/// the MSI and ends up with a second copy of the app.
pub const MSI_TARGET: &str = "windows-x86_64-msi";
const STAGING_FOLDER: &str = "updates";
const FEED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// `"0.0.36"` for `"v0.0.36"`; anything but `vMAJOR.MINOR.PATCH` is refused.
pub fn release_tag_version(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix('v')?;
    let mut parts = version.split('.');
    let valid = (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            !part.is_empty() && part.len() <= 6 && part.bytes().all(|byte| byte.is_ascii_digit())
        })
    }) && parts.next().is_none();
    valid.then_some(version)
}

/// The signed manifest of one release of this repository.
pub fn feed_url(tag: &str) -> Option<String> {
    release_tag_version(tag).map(|_| format!("{FEED_PREFIX}{tag}/latest.json"))
}

fn numeric_version(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.').map(|part| part.parse::<u64>().ok());
    let parsed = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(parsed)
}

/// True when `candidate` is a strictly newer `MAJOR.MINOR.PATCH` than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!(
        (numeric_version(candidate), numeric_version(current)),
        (Some(a), Some(b)) if a > b
    )
}

/// The staged installer for one version. Callers pass a validated version.
fn staged_file(folder: &Path, version: &str) -> PathBuf {
    folder.join(format!("AudioRouter_{version}_x64.msi"))
}

/// Why this copy cannot update itself; the page keeps the release link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unsupported {
    /// Installed by the NSIS setup, or a development build.
    NotMsiInstall,
    /// No updater public key is configured in this build.
    NoKey,
}

/// What the page shows about the in-app update.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdatePhase {
    Unsupported {
        reason: Unsupported,
    },
    Idle,
    #[serde(rename_all = "camelCase")]
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    Ready {
        version: String,
    },
    Failed {
        version: String,
        reason: FailureReason,
    },
    Installing {
        version: String,
    },
}

/// Stable failure categories; error text from the network or the OS is not
/// shown or logged, so no path or address leaks into the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureReason {
    /// The feed could not be read (offline, timeout, HTTP error, bad JSON).
    Feed,
    /// The feed did not offer exactly the requested version for this install.
    NotOffered,
    /// The download failed or its signature did not verify.
    Download,
    /// The verified installer could not be written to or read from disk.
    Storage,
    /// Windows could not start the installer.
    Launch,
}

/// The phase a fresh shell starts in.
pub fn initial_phase(bundle_is_msi: bool, has_key: bool) -> UpdatePhase {
    if !bundle_is_msi {
        UpdatePhase::Unsupported {
            reason: Unsupported::NotMsiInstall,
        }
    } else if !has_key {
        UpdatePhase::Unsupported {
            reason: Unsupported::NoKey,
        }
    } else {
        UpdatePhase::Idle
    }
}

/// What `update_prepare` should do for a requested version.
#[derive(Debug, PartialEq, Eq)]
pub enum PrepareDecision {
    /// Unsupported, already working on it, already staged or installing.
    Keep,
    /// Start (or restart) the download of this version.
    Start,
}

pub fn prepare_decision(phase: &UpdatePhase, requested: &str, running: &str) -> PrepareDecision {
    if !is_newer(requested, running) {
        return PrepareDecision::Keep;
    }
    match phase {
        UpdatePhase::Unsupported { .. } | UpdatePhase::Installing { .. } => PrepareDecision::Keep,
        // Another version (newer, or older after a switch to stable releases
        // only) replaces the one in progress or staged.
        UpdatePhase::Downloading { version, .. } | UpdatePhase::Ready { version }
            if version == requested =>
        {
            PrepareDecision::Keep
        }
        // A failed version is retried only when the page asks again (the
        // next daily check or "Check now"), never in a loop here.
        _ => PrepareDecision::Start,
    }
}

/// Shell-wide update state. The run marker is shared with the exit event,
/// because the installer launch ends the process without that event.
pub struct AppUpdate {
    phase: Mutex<UpdatePhase>,
    /// The verified update behind a `Ready` phase.
    ready: Mutex<Option<tauri_plugin_updater::Update>>,
    public_key: Mutex<Option<String>>,
    staging: PathBuf,
    process_run: Arc<Mutex<Option<crate::process_run::ProcessRun>>>,
    /// Bumped by each download start; a superseded download stops updating.
    generation: std::sync::atomic::AtomicU64,
    /// The running download, aborted when superseded or cancelled.
    task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    /// Set by the installer's exit hook, which runs just before msiexec.
    exit_prepared: Arc<std::sync::atomic::AtomicBool>,
}

impl AppUpdate {
    pub fn new(
        database_path: &Path,
        process_run: Arc<Mutex<Option<crate::process_run::ProcessRun>>>,
    ) -> Self {
        let staging = database_path.parent().map_or_else(
            || PathBuf::from(STAGING_FOLDER),
            |dir| dir.join(STAGING_FOLDER),
        );
        Self {
            // `configure` sets the real phase once the app config is known.
            phase: Mutex::new(initial_phase(running_bundle_is_msi(), false)),
            ready: Mutex::new(None),
            public_key: Mutex::new(None),
            staging,
            process_run,
            generation: std::sync::atomic::AtomicU64::new(0),
            task: Mutex::new(None),
            exit_prepared: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Read the updater public key from the app config (`plugins.updater`).
    pub fn configure(&self, app: &tauri::AppHandle) {
        // After an update the installer that produced this build (or an
        // older one) is no longer needed, even if the window never opens.
        prune_not_newer(&self.staging, env!("CARGO_PKG_VERSION"));
        let key = configured_public_key(app);
        let phase = initial_phase(running_bundle_is_msi(), key.is_some());
        if let Ok(mut current) = self.public_key.lock() {
            *current = key;
        }
        if let Ok(mut current) = self.phase.lock() {
            *current = phase;
        }
    }

    fn key(&self) -> Option<String> {
        self.public_key.lock().ok().and_then(|key| key.clone())
    }

    pub fn phase(&self) -> UpdatePhase {
        self.phase
            .lock()
            .map(|phase| phase.clone())
            .unwrap_or(UpdatePhase::Idle)
    }

    fn set(&self, generation: u64, phase: UpdatePhase) {
        if self.generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
            return;
        }
        if let Ok(mut current) = self.phase.lock() {
            if !matches!(phase, UpdatePhase::Ready { .. }) {
                if let Ok(mut ready) = self.ready.lock() {
                    *ready = None;
                }
            }
            *current = phase;
        }
    }

    fn set_ready(&self, generation: u64, update: tauri_plugin_updater::Update, version: String) {
        if self.generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
            return;
        }
        if let (Ok(mut current), Ok(mut ready)) = (self.phase.lock(), self.ready.lock()) {
            *ready = Some(update);
            *current = UpdatePhase::Ready { version };
        }
    }

    fn current_generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Abandon any download or staged update. An unsupported or installing
    /// copy keeps its phase; everything else returns to idle.
    pub fn cancel(&self) {
        let generation = self
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if let Some(task) = self.task.lock().ok().and_then(|mut task| task.take()) {
            task.abort();
        }
        let phase = self.phase();
        if !matches!(
            phase,
            UpdatePhase::Unsupported { .. } | UpdatePhase::Installing { .. }
        ) {
            self.set(generation, UpdatePhase::Idle);
            prune_staging(&self.staging, None);
        }
    }
}

fn running_bundle_is_msi() -> bool {
    matches!(
        tauri::utils::platform::bundle_type(),
        Some(tauri::utils::config::BundleType::Msi)
    )
}

/// The updater public key compiled into this build through `tauri.conf.json`.
fn configured_public_key(app: &tauri::AppHandle) -> Option<String> {
    #[cfg(feature = "update-test-feed")]
    if let Ok(key) = std::env::var("AUDIOROUTER_UPDATE_TEST_PUBKEY") {
        return Some(key);
    }
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater.get("pubkey"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// The feed for a tag. Test builds (feature `update-test-feed`, never used by
/// the release workflow) may point at a local qualification server.
fn feed_for(tag: &str) -> Option<String> {
    #[cfg(feature = "update-test-feed")]
    if let Ok(base) = std::env::var("AUDIOROUTER_UPDATE_TEST_FEED") {
        return release_tag_version(tag).map(|_| format!("{base}/{tag}/latest.json"));
    }
    feed_url(tag)
}

fn build_updater(
    app: &tauri::AppHandle,
    tag: &str,
) -> Result<tauri_plugin_updater::Updater, FailureReason> {
    let url = feed_for(tag)
        .and_then(|url| url.parse().ok())
        .ok_or(FailureReason::Feed)?;
    let state = app.state::<AppUpdate>();
    let key = state.key().ok_or(FailureReason::Feed)?;
    let process_run = state.process_run.clone();
    let exit_prepared = state.exit_prepared.clone();
    let handle = app.clone();
    app.updater_builder()
        .pubkey(key)
        .target(MSI_TARGET)
        .timeout(FEED_TIMEOUT)
        .endpoints(vec![url])
        .map_err(|_| FailureReason::Feed)?
        // msiexec replaces this build only after the process is gone, so the
        // usual exit work happens here: the run marker is removed (a clean
        // exit, not a crash) and the tray icon does not linger.
        .on_before_exit(move || {
            exit_prepared.store(true, std::sync::atomic::Ordering::SeqCst);
            if let Some(run) = process_run.lock().ok().and_then(|mut run| run.take()) {
                let _ = run.finish();
            }
            let _ = handle.remove_tray_by_id("audiorouter");
        })
        .build()
        .map_err(|_| FailureReason::Feed)
}

/// Ask the feed for exactly `tag` and return the update it describes.
async fn offered_update(
    app: &tauri::AppHandle,
    tag: &str,
) -> Result<tauri_plugin_updater::Update, FailureReason> {
    let version = release_tag_version(tag).ok_or(FailureReason::NotOffered)?;
    let update = build_updater(app, tag)?
        .check()
        .await
        .map_err(|_| FailureReason::Feed)?
        .ok_or(FailureReason::NotOffered)?;
    // The manifest is not itself signed: it must name the very version the
    // page asked for, so a feed cannot pair this tag with another release.
    if update.version.trim_start_matches('v') != version {
        return Err(FailureReason::NotOffered);
    }
    Ok(update)
}

/// Remove staged installers other than `keep` (older or abandoned versions).
fn prune_staging(folder: &Path, keep: Option<&Path>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let staged = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("AudioRouter_") && name.ends_with("_x64.msi"));
        if staged && Some(path.as_path()) != keep {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Remove staged installers (and partial writes) for versions not newer
/// than `running`.
fn prune_not_newer(folder: &Path, running: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let version = name.strip_prefix("AudioRouter_").and_then(|rest| {
            rest.strip_suffix("_x64.msi")
                .or_else(|| rest.strip_suffix("_x64.msi.partial"))
        });
        if version.is_some_and(|version| !is_newer(version, running)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn write_staged(folder: &Path, file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let partial = file.with_extension("msi.partial");
    std::fs::write(&partial, bytes)?;
    std::fs::rename(&partial, file)
}

async fn download(app: tauri::AppHandle, tag: String, generation: u64) {
    let state = app.state::<AppUpdate>();
    let Some(version) = release_tag_version(&tag).map(str::to_owned) else {
        return;
    };
    let fail = |reason| UpdatePhase::Failed {
        version: version.clone(),
        reason,
    };
    let update = match offered_update(&app, &tag).await {
        Ok(update) => update,
        Err(reason) => return state.set(generation, fail(reason)),
    };
    let file = staged_file(&state.staging, &version);
    prune_staging(&state.staging, Some(&file));
    // A copy staged before a restart is reused once it verifies again.
    if let Ok(bytes) = std::fs::read(&file) {
        if update.verify(&bytes).is_ok() {
            return state.set_ready(generation, update, version);
        }
        let _ = std::fs::remove_file(&file);
    }
    let progress = app.clone();
    let progress_version = version.clone();
    let mut downloaded = 0_u64;
    // `download` verifies the signature before it returns the bytes.
    let bytes = match update
        .download(
            move |chunk, total| {
                downloaded += chunk as u64;
                progress.state::<AppUpdate>().set(
                    generation,
                    UpdatePhase::Downloading {
                        version: progress_version.clone(),
                        downloaded,
                        total,
                    },
                );
            },
            || {},
        )
        .await
    {
        Ok(bytes) => bytes,
        Err(_) => return state.set(generation, fail(FailureReason::Download)),
    };
    match write_staged(&state.staging, &file, &bytes) {
        Ok(()) => state.set_ready(generation, update, version),
        Err(_) => state.set(generation, fail(FailureReason::Storage)),
    }
}

/// The page's view of the in-app update.
#[tauri::command]
pub fn update_status(state: tauri::State<'_, AppUpdate>) -> UpdatePhase {
    state.phase()
}

/// Start downloading `tag` in the background when this copy can update itself
/// and it is newer than the running build. Safe to call repeatedly.
#[tauri::command]
pub fn update_prepare(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppUpdate>,
    tag: String,
) -> Result<UpdatePhase, String> {
    let version = release_tag_version(&tag).ok_or("Not an AudioRouter release tag")?;
    let decision = prepare_decision(&state.phase(), version, env!("CARGO_PKG_VERSION"));
    if decision == PrepareDecision::Start {
        let generation = state
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        state.set(
            generation,
            UpdatePhase::Downloading {
                version: version.to_owned(),
                downloaded: 0,
                total: None,
            },
        );
        let task = tauri::async_runtime::spawn(download(app.clone(), tag, generation));
        if let Ok(mut current) = state.task.lock() {
            if let Some(previous) = current.replace(task) {
                previous.abort();
            }
        }
    }
    Ok(state.phase())
}

/// The user turned background downloads off: stop any download, forget a
/// staged update and delete its file. The page then shows only the notice.
#[tauri::command]
pub fn update_cancel(state: tauri::State<'_, AppUpdate>) -> UpdatePhase {
    state.cancel();
    state.phase()
}

/// Prefix of an install error naming other AudioRouter programs that hold
/// files in the install folder (an MCP client's CLI, for example). Windows
/// would otherwise ask to restart the computer to finish.
pub const BUSY_PREFIX: &str = "updateBusy: ";

/// Install the staged update: finish recordings and stop audio exactly as
/// Quit does, then start the MSI and exit. The new build starts when the
/// installer finishes. Nothing is installed after a refused quit, and no
/// network is needed: the update was verified when it was staged and its
/// file is verified again here.
pub async fn install<F>(app: &tauri::AppHandle, finalize: F) -> Result<(), String>
where
    F: FnOnce() -> Result<(), String> + Send + 'static,
{
    let state = app.state::<AppUpdate>();
    let UpdatePhase::Ready { version } = state.phase() else {
        return Err("No update is ready to install.".into());
    };
    let update = state
        .ready
        .lock()
        .ok()
        .and_then(|ready| ready.clone())
        .ok_or("No update is ready to install.")?;
    let busy = other_programs_in_install_folder();
    if !busy.is_empty() {
        return Err(format!("{BUSY_PREFIX}{}", busy.join(", ")));
    }
    let generation = state.current_generation();
    let file = staged_file(&state.staging, &version);
    let verified = std::fs::read(&file)
        .ok()
        .filter(|bytes| update.verify(bytes).is_ok());
    let Some(bytes) = verified else {
        let _ = std::fs::remove_file(&file);
        state.set(
            generation,
            UpdatePhase::Failed {
                version,
                reason: FailureReason::Storage,
            },
        );
        return Err("The downloaded update is missing or damaged. Check for updates again.".into());
    };
    tauri::async_runtime::spawn_blocking(finalize)
        .await
        .map_err(|_| "Can't stop audio before updating. Try again.".to_owned())??;
    state.set(
        generation,
        UpdatePhase::Installing {
            version: version.clone(),
        },
    );
    // On success this does not return: msiexec starts and the process exits.
    let _ = update.install(&bytes);
    state.set(
        generation,
        UpdatePhase::Failed {
            version,
            reason: FailureReason::Launch,
        },
    );
    if state
        .exit_prepared
        .load(std::sync::atomic::Ordering::SeqCst)
    {
        // The exit hook already removed the tray icon and the run marker, so
        // finish the exit the user asked for; the staged update stays for
        // the next try.
        app.exit(0);
    }
    Err("Windows could not start the installer. Audio was stopped; press Play to resume.".into())
}

/// Running programs, other than this shell and its own children, whose
/// executable lives in this build's folder.
fn other_programs_in_install_folder() -> Vec<String> {
    let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return Vec::new();
    };
    blocking_programs(&folder, std::process::id(), &running_processes())
}

/// One running process: id, parent id and full image path when readable.
#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent: u32,
    pub image: Option<PathBuf>,
}

/// File names of processes running from `folder` that are not `own_pid` or
/// its descendants. The shell's own workers and tunnel are in kill-on-close
/// job objects and end with it; anything else (an MCP client's CLI, a second
/// copy) would keep the files busy.
pub fn blocking_programs(folder: &Path, own_pid: u32, processes: &[ProcessInfo]) -> Vec<String> {
    let mut ours = std::collections::HashSet::from([own_pid]);
    // Parents can appear after children in a snapshot; repeat until stable.
    loop {
        let before = ours.len();
        for process in processes {
            if ours.contains(&process.parent) && process.pid != 0 {
                ours.insert(process.pid);
            }
        }
        if ours.len() == before {
            break;
        }
    }
    let folder = folder.to_string_lossy().to_lowercase();
    let mut names: Vec<String> = processes
        .iter()
        .filter(|process| !ours.contains(&process.pid))
        .filter_map(|process| {
            let image = process.image.as_ref()?;
            let parent = image.parent()?.to_string_lossy().to_lowercase();
            (parent == folder).then(|| {
                image
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
            })
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

#[cfg(windows)]
fn running_processes() -> Vec<ProcessInfo> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot handle is owned here and closed once below. The
    // entry's size field is set as Process32FirstW/NextW require, and Windows
    // writes only within the fixed-size structure. Each opened process handle
    // is closed after one image-name query into a buffer whose length is
    // passed alongside it.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more && found.len() < 4096 {
            let mut image = None;
            if let Ok(process) = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                entry.th32ProcessID,
            ) {
                let mut buffer = vec![0_u16; 32768];
                let mut length = buffer.len() as u32;
                if QueryFullProcessImageNameW(
                    process,
                    PROCESS_NAME_WIN32,
                    PWSTR(buffer.as_mut_ptr()),
                    &mut length,
                )
                .is_ok()
                {
                    image = Some(PathBuf::from(String::from_utf16_lossy(
                        &buffer[..length as usize],
                    )));
                }
                let _ = CloseHandle(process);
            }
            found.push(ProcessInfo {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                image,
            });
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

#[cfg(not(windows))]
fn running_processes() -> Vec<ProcessInfo> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_feed_is_built_only_from_a_release_tag_of_this_repository() {
        assert_eq!(
            feed_url("v0.0.36").as_deref(),
            Some(
                "https://github.com/MrDesjardins/audiorouter/releases/download/v0.0.36/latest.json"
            )
        );
        for bad in [
            "0.0.36",
            "v0.0",
            "v0.0.36.1",
            "v0.0.36-beta",
            "v0.0.x",
            "v0..36",
            "v1234567.0.0",
            "v0.0.36/../../evil",
            "https://evil.example/v0.0.36",
            "",
        ] {
            assert_eq!(feed_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(is_newer("0.0.36", "0.0.35"));
        assert!(is_newer("0.1.0", "0.0.99"));
        assert!(is_newer("0.0.100", "0.0.99"));
        assert!(!is_newer("0.0.35", "0.0.35"));
        assert!(!is_newer("0.0.34", "0.0.35"));
        assert!(!is_newer("bad", "0.0.35"));
    }

    #[test]
    fn only_a_keyed_msi_build_starts_idle() {
        assert_eq!(
            initial_phase(false, true),
            UpdatePhase::Unsupported {
                reason: Unsupported::NotMsiInstall
            }
        );
        assert_eq!(
            initial_phase(true, false),
            UpdatePhase::Unsupported {
                reason: Unsupported::NoKey
            }
        );
        assert_eq!(initial_phase(true, true), UpdatePhase::Idle);
    }

    #[test]
    fn prepare_starts_once_per_newer_version_and_never_downgrades() {
        let running = "0.0.35";
        let downloading = UpdatePhase::Downloading {
            version: "0.0.36".into(),
            downloaded: 10,
            total: Some(100),
        };
        let ready = UpdatePhase::Ready {
            version: "0.0.36".into(),
        };
        let failed = UpdatePhase::Failed {
            version: "0.0.36".into(),
            reason: FailureReason::Feed,
        };
        assert_eq!(
            prepare_decision(&UpdatePhase::Idle, "0.0.36", running),
            PrepareDecision::Start
        );
        assert_eq!(
            prepare_decision(&UpdatePhase::Idle, "0.0.35", running),
            PrepareDecision::Keep
        );
        assert_eq!(
            prepare_decision(&UpdatePhase::Idle, "0.0.34", running),
            PrepareDecision::Keep
        );
        assert_eq!(
            prepare_decision(&downloading, "0.0.36", running),
            PrepareDecision::Keep
        );
        assert_eq!(
            prepare_decision(&ready, "0.0.36", running),
            PrepareDecision::Keep
        );
        assert_eq!(
            prepare_decision(&ready, "0.0.37", running),
            PrepareDecision::Start
        );
        // Switching to stable releases only can target an older (but still
        // newer than running) version than the staged prerelease.
        let staged_prerelease = UpdatePhase::Ready {
            version: "0.0.38".into(),
        };
        assert_eq!(
            prepare_decision(&staged_prerelease, "0.0.36", running),
            PrepareDecision::Start
        );
        assert_eq!(
            prepare_decision(&failed, "0.0.36", running),
            PrepareDecision::Start
        );
        for phase in [
            UpdatePhase::Unsupported {
                reason: Unsupported::NotMsiInstall,
            },
            UpdatePhase::Installing {
                version: "0.0.36".into(),
            },
        ] {
            assert_eq!(
                prepare_decision(&phase, "0.0.37", running),
                PrepareDecision::Keep
            );
        }
    }

    #[test]
    fn the_page_receives_stable_phase_names() {
        let json = |phase: UpdatePhase| serde_json::to_value(phase).unwrap();
        assert_eq!(
            json(UpdatePhase::Downloading {
                version: "0.0.36".into(),
                downloaded: 5,
                total: None
            }),
            serde_json::json!({"state": "downloading", "version": "0.0.36", "downloaded": 5, "total": null})
        );
        assert_eq!(
            json(UpdatePhase::Unsupported {
                reason: Unsupported::NotMsiInstall
            }),
            serde_json::json!({"state": "unsupported", "reason": "notMsiInstall"})
        );
        assert_eq!(
            json(UpdatePhase::Failed {
                version: "0.0.36".into(),
                reason: FailureReason::NotOffered
            }),
            serde_json::json!({"state": "failed", "version": "0.0.36", "reason": "notOffered"})
        );
    }

    fn process(pid: u32, parent: u32, image: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            parent,
            image: Some(PathBuf::from(image)),
        }
    }

    #[test]
    fn only_foreign_programs_in_the_install_folder_block_the_update() {
        let folder = Path::new(r"C:\Users\u\AppData\Local\AudioRouterApp");
        let processes = [
            process(
                10,
                1,
                r"C:\Users\u\AppData\Local\AudioRouterApp\audiorouter-shell.exe",
            ),
            // The shell's own worker and its tunnel's CLI end with the shell.
            process(
                11,
                10,
                r"C:\Users\u\AppData\Local\AudioRouterApp\audiorouter-plugin-worker.exe",
            ),
            process(
                13,
                12,
                r"C:\Users\u\AppData\Local\AudioRouterApp\audiorouter-cli.exe",
            ),
            process(
                12,
                10,
                r"C:\Users\u\AppData\Local\AudioRouterApp\tunnel-client-runtime.exe",
            ),
            // An MCP client's CLI keeps files busy.
            process(
                20,
                5,
                r"C:\Users\u\AppData\Local\AudioRouterApp\AUDIOROUTER-CLI.EXE",
            ),
            process(
                21,
                5,
                r"C:\Users\u\AppData\Local\AudioRouterApp\audiorouter-cli.exe",
            ),
            // Other folders and unreadable images do not count.
            process(
                30,
                5,
                r"C:\Users\u\AppData\Local\AudioRouter\audiorouter-cli.exe",
            ),
            process(31, 5, r"C:\Users\u\AppData\Local\AudioRouterApp\sub\x.exe"),
            ProcessInfo {
                pid: 32,
                parent: 5,
                image: None,
            },
        ];
        assert_eq!(
            blocking_programs(folder, 10, &processes),
            vec![
                "AUDIOROUTER-CLI.EXE".to_owned(),
                "audiorouter-cli.exe".to_owned()
            ]
        );
        assert!(blocking_programs(folder, 10, &processes[..4]).is_empty());
    }

    #[test]
    fn cancelling_discards_the_download_and_ignores_its_late_progress() {
        let root = std::env::temp_dir().join(format!(
            "audiorouter-update-cancel-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = AppUpdate::new(&root.join("state.sqlite"), Arc::new(Mutex::new(None)));
        *state.phase.lock().unwrap() = UpdatePhase::Idle;
        let generation = state
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        state.set(
            generation,
            UpdatePhase::Downloading {
                version: "0.0.36".into(),
                downloaded: 1,
                total: Some(2),
            },
        );
        let staged = staged_file(&state.staging, "0.0.36");
        write_staged(&state.staging, &staged, b"msi").unwrap();

        state.cancel();
        assert_eq!(state.phase(), UpdatePhase::Idle);
        assert!(!staged.exists());
        // The abandoned download reports in late; nothing changes.
        state.set(
            generation,
            UpdatePhase::Failed {
                version: "0.0.36".into(),
                reason: FailureReason::Download,
            },
        );
        assert_eq!(state.phase(), UpdatePhase::Idle);

        // A copy that cannot update itself stays unsupported.
        *state.phase.lock().unwrap() = UpdatePhase::Unsupported {
            reason: Unsupported::NotMsiInstall,
        };
        state.cancel();
        assert_eq!(
            state.phase(),
            UpdatePhase::Unsupported {
                reason: Unsupported::NotMsiInstall
            }
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn startup_removes_installers_that_are_already_installed() {
        let root = std::env::temp_dir().join(format!(
            "audiorouter-update-installed-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_staged(&root, &staged_file(&root, "0.0.36"), b"this build").unwrap();
        write_staged(&root, &staged_file(&root, "0.0.35"), b"older").unwrap();
        write_staged(&root, &staged_file(&root, "0.0.37"), b"newer").unwrap();
        std::fs::write(root.join("AudioRouter_0.0.36_x64.msi.partial"), b"x").unwrap();
        std::fs::write(root.join("keep.txt"), b"x").unwrap();
        prune_not_newer(&root, "0.0.36");
        assert!(!staged_file(&root, "0.0.36").exists());
        assert!(!staged_file(&root, "0.0.35").exists());
        assert!(!root.join("AudioRouter_0.0.36_x64.msi.partial").exists());
        assert!(staged_file(&root, "0.0.37").exists());
        assert!(root.join("keep.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn staging_keeps_only_the_wanted_installer() {
        let root = std::env::temp_dir().join(format!(
            "audiorouter-update-staging-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let keep = staged_file(&root, "0.0.37");
        write_staged(&root, &staged_file(&root, "0.0.36"), b"old").unwrap();
        write_staged(&root, &keep, b"new").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        prune_staging(&root, Some(&keep));
        assert!(!staged_file(&root, "0.0.36").exists());
        assert_eq!(std::fs::read(&keep).unwrap(), b"new");
        assert!(root.join("notes.txt").exists());
        assert!(!keep.with_extension("msi.partial").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}

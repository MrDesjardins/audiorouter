//! SQLite persistence boundary for M01.

use audiorouter_domain::{
    format_validation_errors, node_registry, validate_session, EntityId, Session,
    VirtualBusRegistry, VirtualBusRouteRegistry, VirtualBusSnapshot, MAX_ENTITY_ID_BYTES,
    RECOVERY_CRASH_WINDOW_SECONDS, RECOVERY_SAFE_MODE_CRASHES,
};
use audiorouter_recording::RecorderCheckpoint;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::io::Write;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::time::{SystemTime, UNIX_EPOCH};
use zip::ZipArchive;

/// Lowercase hexadecimal of a digest, the form stored in manifests and
/// request hashes (`sha2` 0.11 digests no longer implement `LowerHex`).
pub fn lower_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Maximum number of short-lived plan records hydrated during startup. Plans
/// expire quickly and are never a durable unbounded collection; the extra row
/// is a look-ahead sentinel for fail-closed validation.
pub const MAX_PENDING_PLAN_RECORDS: usize = 100;
/// Maximum number of enrolled local client identities retained by the control
/// plane. The extra row used by list reads is a fail-closed overflow sentinel.
pub const MAX_CLIENT_ENROLLMENTS: usize = 256;
/// `control_settings` key prefix of a client's recording opt-in.
const CLIENT_RECORDING_KEY_PREFIX: &str = "clientRecording:";
const CLIENT_ACCESS_SELECT: &str =
    "SELECT client_id, role, revoked, generation, control_settings.value
    FROM client_enrollments LEFT JOIN client_enrollment_generations USING (client_id)
    LEFT JOIN control_settings ON control_settings.key = ?1 || client_id";
/// General budget for recent idempotency outcomes retained by SQLite. A graph
/// edit writes two rows (the edit outcome and its commit), so this holds 16,384
/// edits in the 24-hour API-07 window. Every commit counts the rows, so the
/// bound also limits handler time (about 0.5 ms at this size, 2 ms at 131,072).
/// Sustained automation near the API-11 ceiling can still reach it and is refused.
pub const MAX_OPERATION_JOURNAL_ENTRIES: usize = 32_768;
// Keep room to revoke every currently enrolled client if ordinary writes have
// saturated the journal. Only a revocation that removes live access can spend
// this reserve; no-op requests and replays cannot exhaust it.
const REVOKE_JOURNAL_RESERVE: usize = MAX_CLIENT_ENROLLMENTS;
/// Upper bound including the capacity reserved for safety-reducing revocations.
pub const TOTAL_OPERATION_JOURNAL_CAPACITY: usize =
    MAX_OPERATION_JOURNAL_ENTRIES + REVOKE_JOURNAL_RESERVE;

#[cfg(test)]
thread_local! {
    /// A small capacity for the refusal test, so the production bound does not
    /// require tens of thousands of inserts. Thread-local keeps parallel tests independent.
    static TEST_JOURNAL_CAPACITY: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn journal_capacity() -> usize {
    #[cfg(test)]
    {
        let value = TEST_JOURNAL_CAPACITY.with(std::cell::Cell::get);
        if value > 0 {
            return value;
        }
    }
    MAX_OPERATION_JOURNAL_ENTRIES
}
pub const MAX_AUDIO_MEDIA_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_AUDIO_MEDIA_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantinedSession {
    pub session_id: String,
    pub reason: String,
}

pub struct SessionInventory {
    pub sessions: Vec<Session>,
    pub quarantined: Vec<QuarantinedSession>,
}

#[derive(Debug)]
pub enum StorageError {
    Sql(rusqlite::Error),
    Json(serde_json::Error),
    Io(std::io::Error),
    InvalidSession(String),
    InvalidBundle(String),
    InvalidRecording(String),
    InvalidAudioMedia(String),
    InvalidPluginState(String),
    InvalidEnrollment(String),
    EnrollmentVersionConflict,
    InvalidPlan(String),
    InvalidJournal(String),
    JournalLimitReached,
    CorruptDatabase(String),
    NewerSchema { found: i64, supported: i64 },
    IdempotencyConflict,
    DocumentTooLarge { bytes: usize, maximum: usize },
    InvalidBackupPath(String),
    InvalidRecoveryTimestamp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryStatus {
    pub recent_crashes: usize,
    pub safe_mode: bool,
}

pub const MAX_SESSION_DOCUMENT_BYTES: usize = 1024 * 1024;
/// Budget for everything in a backup except imported audio (STATE-12).
pub const MAX_CONFIGURATION_BACKUP_BYTES: u64 = 100 * 1024 * 1024;
/// A backup copies the whole database, and imported audio (Audio File and
/// Soundboard sounds) lives in it, so the budget is the configuration budget
/// plus the audio library limit (owner decision 2026-11-01, STATE-12).
pub const MAX_BACKUP_BYTES: u64 = MAX_CONFIGURATION_BACKUP_BYTES + MAX_AUDIO_MEDIA_TOTAL_BYTES;
pub const MAX_BUNDLE_COMPRESSED_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_BUNDLE_EXPANDED_BYTES: u64 = 250 * 1024 * 1024;
pub const MAX_BUNDLE_ENTRIES: usize = 1_000;
pub const MAX_BUNDLE_ASSET_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_RECORDING_ID_BYTES: usize = 128;
pub const MAX_RECORDING_METADATA_CHARS: usize = 256;
pub const MAX_RECORDING_LIST_ITEMS: usize = 500;
pub const MAX_PLUGIN_STATE_LIST_ITEMS: usize = 500;
/// Upper bound for persisted plugin scan metadata (all remembered folders).
pub const MAX_PLUGIN_INVENTORY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
pub const MAX_REQUEST_HASH_BYTES: usize = 128;
pub const MAX_SESSION_LIST_ITEMS: usize = 500;
/// Highest schema migration this binary knows how to apply. Newer databases
/// must be opened by a newer binary rather than silently written by this one.
pub const MAX_SCHEMA_VERSION: i64 = 6;
pub const MAX_ENROLLMENT_VERSION_BYTES: usize = 64;

/// A precondition on the enrollment row, including a revoked row.
#[derive(Clone, Copy)]
pub enum EnrollmentExpectation<'a> {
    Unconditional,
    Absent,
    Version(&'a str),
}

pub struct ClientAccessRecord {
    pub client_id: String,
    pub role: String,
    pub revoked: bool,
    pub allow_recording: bool,
    pub enrollment_version: Option<String>,
}
/// One extra row is permitted so callers can detect a full page.
pub const MAX_SESSION_HISTORY_ITEMS: usize = 101;
/// Maximum number of directory entries inspected by recovery retention.
pub const MAX_RECOVERY_DIRECTORY_ENTRIES: usize = 1_024;

fn validate_schema_version(version: i64) -> Result<(), StorageError> {
    if version > MAX_SCHEMA_VERSION {
        return Err(StorageError::NewerSchema {
            found: version,
            supported: MAX_SCHEMA_VERSION,
        });
    }
    if version < 0 {
        return Err(StorageError::CorruptDatabase(format!(
            "invalid schema migration version {version}"
        )));
    }
    Ok(())
}

fn validate_recording_id(recording_id: &str) -> Result<(), StorageError> {
    if recording_id.is_empty() || recording_id.len() > MAX_RECORDING_ID_BYTES {
        return Err(StorageError::InvalidRecording(
            "invalid recording checkpoint ID".into(),
        ));
    }
    Ok(())
}

/// Namespace prefixes for the merged recovery listing. They keep a legacy
/// session-recorder ID and a node-recorder handle distinct even when their raw
/// text matches, so the listing can never hide one row behind the other and
/// the pagination cursor identifies exactly one record.
const RECORDING_CHECKPOINT_PREFIX: &str = "rec:";
const NODE_CHECKPOINT_PREFIX: &str = "node:";
/// A namespaced recovery handle is longer than a raw ID by its short prefix.
const MAX_RECOVERY_HANDLE_BYTES: usize = MAX_RECORDING_ID_BYTES + 8;

fn validate_recovery_handle(handle: &str) -> Result<(), StorageError> {
    if handle.is_empty() || handle.len() > MAX_RECOVERY_HANDLE_BYTES {
        return Err(StorageError::InvalidRecording(
            "invalid recording recovery ID".into(),
        ));
    }
    Ok(())
}

/// Escape one half of a node checkpoint handle so the `:` separator can never
/// be part of an ID. Entity IDs allow any text, so `session:node` alone is
/// ambiguous (`a:b` + `c` vs `a` + `b:c`).
fn escape_checkpoint_part(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '%' => escaped.push_str("%25"),
            ':' => escaped.push_str("%3A"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Namespaced handle for a node-owned recorder's checkpoint. Node checkpoints
/// live in their own table, so they can never overwrite a session recorder's
/// checkpoint (keyed by the session ID) or a legacy bare-node key. The short
/// form is injective and always contains a `:` separator, while the digest
/// fallback for an over-long pair never does; the two forms cannot collide.
fn node_checkpoint_handle(session_id: &str, node_id: &str) -> String {
    let readable = format!(
        "node-checkpoint/{}:{}",
        escape_checkpoint_part(session_id),
        escape_checkpoint_part(node_id)
    );
    if readable.len() <= MAX_RECORDING_ID_BYTES {
        return readable;
    }
    let mut digest = Sha256::new();
    digest.update((session_id.len() as u64).to_le_bytes());
    digest.update(session_id.as_bytes());
    digest.update((node_id.len() as u64).to_le_bytes());
    digest.update(node_id.as_bytes());
    format!("node-checkpoint/{}", lower_hex(&digest.finalize()))
}

/// The destination of a backup must be a new absolute file in an existing,
/// regular (non-reparse) directory, and never the database being copied.
fn validate_backup_destination(
    destination: &std::path::Path,
    live_database: Option<&std::path::Path>,
) -> Result<(), StorageError> {
    if !destination.is_absolute() {
        return Err(StorageError::InvalidBackupPath(
            "backup destination must be absolute".into(),
        ));
    }
    let parent = destination.parent().ok_or_else(|| {
        StorageError::InvalidBackupPath("backup destination must have a parent".into())
    })?;
    if !parent.is_dir() {
        return Err(StorageError::InvalidBackupPath(
            "backup destination parent must already exist".into(),
        ));
    }
    let parent_metadata = std::fs::symlink_metadata(parent)?;
    if !parent_metadata.is_dir()
        || is_reparse_point(&parent_metadata)
        || path_has_reparse_ancestor(parent)
    {
        return Err(StorageError::InvalidBackupPath(
            "backup destination parent must be a regular non-reparse directory".into(),
        ));
    }
    match std::fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if is_reparse_point(&metadata) || path_is_symbolic_link(destination) {
                return Err(StorageError::InvalidBackupPath(
                    "backup destination cannot be a symbolic link or reparse point".into(),
                ));
            }
            return Err(StorageError::InvalidBackupPath(
                "backup destination must not already exist".into(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(StorageError::Io(error)),
    }
    if let Some(source) = live_database {
        let source = std::fs::canonicalize(source)?;
        let existing = destination
            .exists()
            .then(|| std::fs::canonicalize(destination))
            .transpose()?;
        if existing.as_ref() == Some(&source) {
            return Err(StorageError::InvalidBackupPath(
                "backup destination cannot be the live database".into(),
            ));
        }
    }
    Ok(())
}

/// Copy `connection`'s main database to `destination`. The size is checked
/// from the page count first, so an oversized database fails before any
/// work, and again on the written file.
fn backup_connection(
    connection: &Connection,
    destination: &std::path::Path,
) -> Result<(), StorageError> {
    let pages: u64 = connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let page_bytes: u64 = connection.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let estimated = pages.saturating_mul(page_bytes);
    if estimated > MAX_BACKUP_BYTES {
        return Err(StorageError::DocumentTooLarge {
            bytes: usize::try_from(estimated).unwrap_or(usize::MAX),
            maximum: MAX_BACKUP_BYTES as usize,
        });
    }
    write_backup(destination, |path| {
        // One step copies every page inside a single read transaction: a
        // consistent snapshot that WAL lets the backend keep writing beside.
        // Copying in small steps restarted the copy after every commit from
        // the backend's own connection, so a large library might never finish.
        let mut copy = Connection::open(path)?;
        let backup = rusqlite::backup::Backup::new(connection, &mut copy)?;
        match backup.step(-1)? {
            rusqlite::backup::StepResult::Done => Ok(()),
            _ => Err(StorageError::Sql(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                Some("the database stayed busy during the backup".into()),
            ))),
        }
    })
}

fn write_backup(
    destination: &std::path::Path,
    write: impl FnOnce(&std::path::Path) -> Result<(), StorageError>,
) -> Result<(), StorageError> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let parent = destination.parent().ok_or_else(|| {
        StorageError::InvalidBackupPath("backup requires a parent directory".into())
    })?;
    let (staging, file) = loop {
        let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = parent.join(format!(
            ".audiorouter-backup-{}-{serial}.partial",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    drop(file);
    // Only this newly reserved path is cleaned. A competing destination must
    // never be removed or overwritten, including on publication failure.
    let result = (|| {
        write(&staging)?;
        validate_backup_size(&staging)?;
        // SQLite backups inherit the source's WAL header. Convert the private
        // staging copy to a self-contained file before validation/publication;
        // a read-only check otherwise leaves orphaned staging WAL/SHM files.
        let copy =
            Connection::open_with_flags(&staging, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        copy.pragma_update(None, "journal_mode", "DELETE")?;
        let integrity: String = copy.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(StorageError::CorruptDatabase(integrity));
        }
        drop(copy);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&staging)?
            .sync_all()?;
        publish_backup(&staging, destination)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(&staging);
    result
}

#[cfg(windows)]
fn publish_backup(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }
    let source = source
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let destination = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: both buffers are owned, NUL-terminated and live through the call.
    // Same-directory move, with WRITE_THROUGH only: omitting REPLACE_EXISTING
    // atomically refuses a competing destination on NTFS and FAT filesystems.
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 8) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_backup(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    // hard_link atomically creates a new name and refuses an existing one.
    // The caller then removes its staging name, even if that cleanup fails.
    std::fs::hard_link(source, destination)
}

fn validate_backup_size(destination: &std::path::Path) -> Result<(), StorageError> {
    let bytes = std::fs::metadata(destination)?.len();
    if bytes > MAX_BACKUP_BYTES {
        std::fs::remove_file(destination)?;
        return Err(StorageError::DocumentTooLarge {
            bytes: bytes as usize,
            maximum: MAX_BACKUP_BYTES as usize,
        });
    }
    Ok(())
}

fn validate_plan_id(id: &str) -> Result<(), StorageError> {
    if id.is_empty() || id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
        return Err(StorageError::InvalidPlan("invalid plan ID".into()));
    }
    Ok(())
}

fn validate_session_id(id: &EntityId) -> Result<(), StorageError> {
    if id.as_str().is_empty() || id.as_str().len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
        return Err(StorageError::InvalidSession("invalid session ID".into()));
    }
    Ok(())
}

/// Make the audio media a saved session references permanent. An imported
/// recording take is stored with a 24-hour expiry; once a session that
/// plays it is saved, letting it expire broke that session's Play with
/// "media is missing" a day later (owner report, 2026-10-24).
fn keep_session_audio_media(
    transaction: &Transaction<'_>,
    session: &Session,
) -> Result<(), StorageError> {
    for media_id in session.audio_media_ids() {
        transaction.execute(
            "UPDATE audio_media SET expires_at = NULL WHERE id = ?1 AND expires_at IS NOT NULL",
            params![media_id],
        )?;
    }
    Ok(())
}

fn trim_session_history(
    transaction: &Transaction<'_>,
    session_id: &EntityId,
) -> Result<(), StorageError> {
    transaction.execute(
        "DELETE FROM session_history
         WHERE session_id = ?1
           AND revision NOT IN (
               SELECT revision FROM session_history
               WHERE session_id = ?1
               ORDER BY revision DESC
               LIMIT ?2
           )",
        params![
            session_id.as_str(),
            audiorouter_domain::MAX_GRAPH_HISTORY_ENTRIES as i64
        ],
    )?;
    Ok(())
}

fn validate_idempotency_key(key: &str) -> Result<(), StorageError> {
    if key.is_empty() || key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(StorageError::InvalidJournal(
            "invalid idempotency key".into(),
        ));
    }
    Ok(())
}

fn validate_request_hash(request_hash: &str) -> Result<(), StorageError> {
    if request_hash.len() > MAX_REQUEST_HASH_BYTES {
        return Err(StorageError::InvalidJournal(
            "request hash is too large".into(),
        ));
    }
    Ok(())
}

fn validate_journal_fields(
    operation: &str,
    result: &str,
    committed_revision: i64,
) -> Result<u64, StorageError> {
    if operation.is_empty() || operation.len() > audiorouter_domain::MAX_EVENT_OPERATION_ID_BYTES {
        return Err(StorageError::InvalidJournal(
            "invalid journal operation".into(),
        ));
    }
    if result.len() > MAX_SESSION_DOCUMENT_BYTES {
        return Err(StorageError::DocumentTooLarge {
            bytes: result.len(),
            maximum: MAX_SESSION_DOCUMENT_BYTES,
        });
    }
    u64::try_from(committed_revision)
        .map_err(|_| StorageError::InvalidJournal("invalid journal revision".into()))
}

fn validate_client_id(client_id: &str) -> Result<(), StorageError> {
    if client_id.is_empty() || client_id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
        return Err(StorageError::InvalidEnrollment(
            "invalid client enrollment ID".into(),
        ));
    }
    Ok(())
}

fn validate_client_role(role: &str) -> Result<(), StorageError> {
    if !matches!(role, "observer" | "editor" | "operator") {
        return Err(StorageError::InvalidEnrollment(
            "invalid client enrollment role".into(),
        ));
    }
    Ok(())
}

fn validate_plugin_id(plugin_id: &str) -> Result<(), StorageError> {
    if plugin_id.is_empty() || plugin_id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
        return Err(StorageError::InvalidPluginState("invalid plugin ID".into()));
    }
    Ok(())
}

fn valid_recording_metadata(value: Option<&str>) -> bool {
    match value {
        None => true,
        Some(value) => {
            value.chars().count() <= MAX_RECORDING_METADATA_CHARS
                && !value.chars().any(char::is_control)
        }
    }
}
pub const IDEMPOTENCY_RETENTION_SECONDS: i64 = 24 * 60 * 60;

#[cfg(windows)]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    // `file_attributes` is the authoritative Windows check, while the
    // file-type bit covers metadata produced by alternate Windows filesystem
    // providers that do not preserve the attribute through Rust's metadata
    // conversion. Keep both checks so dangling links are rejected too.
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.file_type().is_symlink()
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn path_is_symbolic_link(path: &std::path::Path) -> bool {
    std::fs::read_link(path).is_ok()
}

fn path_has_reparse_ancestor(path: &std::path::Path) -> bool {
    let mut current = Some(path);
    while let Some(component) = current {
        if path_is_symbolic_link(component) {
            return true;
        }
        if let Ok(metadata) = std::fs::symlink_metadata(component) {
            if is_reparse_point(&metadata) {
                return true;
            }
        }
        current = component.parent();
    }
    false
}

/// Validate a recording file before an operation may inspect, reveal, or
/// recycle it. Existing-file operations must not follow a redirected path.
pub fn validate_recording_file_path(path: &std::path::Path) -> Result<(), StorageError> {
    if !path.is_absolute() {
        return Err(StorageError::InvalidRecording(
            "recording path must be absolute".into(),
        ));
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.is_file() || is_reparse_point(&metadata) || path_has_reparse_ancestor(path) {
        return Err(StorageError::InvalidRecording(
            "recording path must be a regular non-reparse file".into(),
        ));
    }
    Ok(())
}
pub const GRAPH_PLAN_RETENTION_SECONDS: i64 = 5 * 60;
pub const DAILY_RECOVERY_BACKUP_LIMIT: usize = 10;

fn is_executable_name(name: &str) -> bool {
    matches!(
        std::path::Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_lowercase())
            .as_deref(),
        Some("exe")
            | Some("dll")
            | Some("sys")
            | Some("com")
            | Some("bat")
            | Some("cmd")
            | Some("ps1")
    )
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Debug, Deserialize)]
struct BundleManifest {
    #[serde(rename = "format")]
    format: String,
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "graphPath")]
    graph_path: String,
    #[serde(default)]
    assets: Vec<BundleAsset>,
    #[serde(rename = "requiredNodeTypes", default)]
    required_node_types: Vec<RequiredNodeType>,
    #[serde(default)]
    media: Vec<BundleMedia>,
    #[serde(rename = "pluginStates", default)]
    plugin_states: Vec<BundlePluginState>,
}

/// Imported audio carried in a session file, restored on import.
#[derive(Debug, Serialize, Deserialize)]
struct BundleMedia {
    id: String,
    #[serde(rename = "fileName")]
    file_name: String,
    format: String,
    path: String,
}

/// Saved plugin state carried in a session file, restored on import.
#[derive(Debug, Serialize, Deserialize)]
struct BundlePluginState {
    id: String,
    #[serde(rename = "pluginId")]
    plugin_id: String,
    #[serde(rename = "pluginSha256")]
    plugin_sha256: String,
    version: u32,
    #[serde(rename = "stateSha256")]
    state_sha256: String,
    path: String,
}

#[derive(Debug, Serialize)]
struct ExportBundleAsset {
    path: String,
    sha256: String,
    size: u64,
}

/// What a session-file import restored besides the session itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BundleImportReport {
    pub media_restored: usize,
    pub plugin_states_restored: usize,
    /// Assets referenced by the session that the file did not contain.
    pub missing_assets: usize,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
struct RequiredNodeType {
    #[serde(rename = "type")]
    type_name: String,
    version: u32,
}

#[derive(serde::Serialize)]
struct ExportBundleManifest<'a> {
    format: &'a str,
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    #[serde(rename = "createdWith")]
    created_with: &'a str,
    #[serde(rename = "graphPath")]
    graph_path: &'a str,
    assets: Vec<ExportBundleAsset>,
    #[serde(rename = "requiredNodeTypes")]
    required_node_types: Vec<RequiredNodeType>,
    media: Vec<BundleMedia>,
    #[serde(rename = "pluginStates")]
    plugin_states: Vec<BundlePluginState>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum BundleAsset {
    Path(String),
    Metadata {
        path: String,
        #[serde(default)]
        sha256: Option<String>,
        #[serde(default)]
        size: Option<u64>,
    },
}

impl BundleAsset {
    fn path(&self) -> &str {
        match self {
            Self::Path(path) | Self::Metadata { path, .. } => path,
        }
    }

    fn metadata(&self) -> (Option<&str>, Option<u64>) {
        match self {
            Self::Path(_) => (None, None),
            Self::Metadata { sha256, size, .. } => (sha256.as_deref(), *size),
        }
    }
}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sql(error)
    }
}

impl From<serde_json::Error> for StorageError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<std::io::Error> for StorageError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Check a session-file destination: absolute, new, in an existing regular
/// (non-reparse) directory, and not a link.
fn validate_bundle_destination(destination: &std::path::Path) -> Result<(), StorageError> {
    if !destination.is_absolute() {
        return Err(StorageError::InvalidBackupPath(
            "bundle destination must be absolute".into(),
        ));
    }
    let parent = destination.parent().ok_or_else(|| {
        StorageError::InvalidBackupPath("bundle destination must have a parent".into())
    })?;
    if !parent.is_dir() {
        return Err(StorageError::InvalidBackupPath(
            "bundle destination parent must exist and destination must be new".into(),
        ));
    }
    let parent_metadata = std::fs::symlink_metadata(parent)?;
    if !parent_metadata.is_dir()
        || is_reparse_point(&parent_metadata)
        || path_has_reparse_ancestor(destination)
    {
        return Err(StorageError::InvalidBackupPath(
            "bundle destination parent must be a regular non-reparse directory".into(),
        ));
    }
    if std::fs::symlink_metadata(destination).is_ok() {
        return Err(StorageError::InvalidBackupPath(
            "bundle destination must be new".into(),
        ));
    }
    Ok(())
}

/// One file of a session file being exported, in node order.
enum PendingBundleFile {
    /// Imported audio, already read from the database.
    Bytes(String, Vec<u8>),
    /// A saved plugin state, read from its file when the bundle is written;
    /// left out (with its manifest entry) if that file cannot be read.
    PluginState {
        source: std::path::PathBuf,
        entry: BundlePluginState,
    },
}

/// A session file gathered from the database by
/// [`Storage::prepare_bundle_export`]. Writing it needs no connection, so the
/// slow part (state files, hashing, ZIP) can run off the thread that owns
/// the storage.
pub struct PreparedBundleExport {
    document: String,
    files: Vec<PendingBundleFile>,
    media: Vec<BundleMedia>,
    required_node_types: Vec<RequiredNodeType>,
}

fn bundle_entry_limit(name: &str) -> u64 {
    if name == "manifest.json" || name == "session.json" {
        MAX_SESSION_DOCUMENT_BYTES as u64
    } else if name.starts_with("media/") {
        MAX_AUDIO_MEDIA_BYTES as u64
    } else {
        MAX_BUNDLE_ASSET_BYTES
    }
}

impl PreparedBundleExport {
    /// Write the `.audiorouter` ZIP to a new file. The destination rules are
    /// those of [`Storage::export_bundle`]; a failed write removes the file.
    pub fn write(self, destination: impl AsRef<std::path::Path>) -> Result<(), StorageError> {
        let destination = destination.as_ref();
        validate_bundle_destination(destination)?;
        let Self {
            document,
            files: pending,
            media,
            required_node_types,
        } = self;
        let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(pending.len());
        let mut plugin_states = Vec::new();
        let mut expanded = document.len() as u64;
        for file in pending {
            match file {
                PendingBundleFile::Bytes(path, bytes) => {
                    let limit = bundle_entry_limit(&path);
                    if bytes.len() as u64 > limit {
                        return Err(StorageError::DocumentTooLarge {
                            bytes: bytes.len(),
                            maximum: limit as usize,
                        });
                    }
                    expanded = expanded.checked_add(bytes.len() as u64).ok_or_else(|| {
                        StorageError::InvalidBundle("bundle expanded size overflow".into())
                    })?;
                    files.push((path, bytes));
                }
                PendingBundleFile::PluginState { source, entry } => {
                    let Ok(metadata) = std::fs::metadata(&source) else {
                        continue;
                    };
                    if metadata.len() > MAX_BUNDLE_ASSET_BYTES {
                        return Err(StorageError::DocumentTooLarge {
                            bytes: metadata.len() as usize,
                            maximum: MAX_BUNDLE_ASSET_BYTES as usize,
                        });
                    }
                    let Ok(bytes) = std::fs::read(&source) else {
                        continue;
                    };
                    expanded = expanded.checked_add(bytes.len() as u64).ok_or_else(|| {
                        StorageError::InvalidBundle("bundle expanded size overflow".into())
                    })?;
                    files.push((entry.path.clone(), bytes));
                    plugin_states.push(entry);
                }
            }
        }
        if files.len().saturating_add(2) > MAX_BUNDLE_ENTRIES {
            return Err(StorageError::InvalidBundle(
                "too many bundle entries".into(),
            ));
        }
        let assets = files
            .iter()
            .map(|(path, bytes)| ExportBundleAsset {
                path: path.clone(),
                sha256: lower_hex(&Sha256::digest(bytes)),
                size: bytes.len() as u64,
            })
            .collect();
        let manifest = ExportBundleManifest {
            format: "audiorouter.session",
            schema_version: 1,
            created_with: env!("CARGO_PKG_VERSION"),
            graph_path: "session.json",
            assets,
            media,
            plugin_states,
            required_node_types,
        };
        let manifest_bytes = serde_json::to_vec(&manifest)?;
        if manifest_bytes.len() > MAX_SESSION_DOCUMENT_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: manifest_bytes.len(),
                maximum: MAX_SESSION_DOCUMENT_BYTES,
            });
        }
        expanded = expanded
            .checked_add(manifest_bytes.len() as u64)
            .ok_or_else(|| StorageError::InvalidBundle("bundle expanded size overflow".into()))?;
        if expanded > MAX_BUNDLE_EXPANDED_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: expanded as usize,
                maximum: MAX_BUNDLE_EXPANDED_BYTES as usize,
            });
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        let mut archive = zip::ZipWriter::new(file);
        let result = (|| -> Result<(), StorageError> {
            archive
                .start_file("manifest.json", zip::write::SimpleFileOptions::default())
                .map_err(|error| StorageError::InvalidBundle(error.to_string()))?;
            archive.write_all(&manifest_bytes)?;
            archive
                .start_file("session.json", zip::write::SimpleFileOptions::default())
                .map_err(|error| StorageError::InvalidBundle(error.to_string()))?;
            archive.write_all(document.as_bytes())?;
            for (path, bytes) in &files {
                archive
                    .start_file(path.as_str(), zip::write::SimpleFileOptions::default())
                    .map_err(|error| StorageError::InvalidBundle(error.to_string()))?;
                archive.write_all(bytes)?;
            }
            let file = archive
                .finish()
                .map_err(|error| StorageError::InvalidBundle(error.to_string()))?;
            let compressed = file.metadata()?.len();
            if compressed > MAX_BUNDLE_COMPRESSED_BYTES {
                return Err(StorageError::DocumentTooLarge {
                    bytes: compressed as usize,
                    maximum: MAX_BUNDLE_COMPRESSED_BYTES as usize,
                });
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(destination);
        }
        result
    }
}

/// A session file unpacked and verified by
/// [`Storage::stage_session_bundle`], with the assets it carries read into
/// memory, ready for [`Storage::restore_session_bundle`].
pub struct StagedSessionBundle {
    session: Session,
    media: Vec<(BundleMedia, Vec<u8>)>,
    plugin_states: Vec<(BundlePluginState, Vec<u8>)>,
}

pub struct Storage {
    connection: Connection,
    database_path: Option<std::path::PathBuf>,
    memory_uri: Option<String>,
}

/// Reopens an already initialized database on a worker without migrations or
/// recovery maintenance. Keep the originating `Storage` alive while using it,
/// especially for a named in-memory database.
#[derive(Clone)]
pub struct StorageWorkerTarget {
    database_path: Option<std::path::PathBuf>,
    memory_uri: Option<String>,
}

impl StorageWorkerTarget {
    pub fn open(&self) -> Result<Storage, StorageError> {
        let flags =
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_URI;
        let connection = match (&self.database_path, &self.memory_uri) {
            (Some(path), _) => Connection::open_with_flags(path, flags)?,
            (None, Some(uri)) => Connection::open_with_flags(uri, flags)?,
            (None, None) => unreachable!("every storage has a connection target"),
        };
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
        Ok(Storage {
            connection,
            database_path: self.database_path.clone(),
            memory_uri: self.memory_uri.clone(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingRecord {
    pub id: String,
    pub session_id: String,
    pub recorder_id: String,
    pub path: String,
    pub format: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: u64,
    pub file_bytes: u64,
    pub start_time: String,
    pub state: String,
    pub missing: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub comment: Option<String>,
    pub dither: bool,
    pub conversion: String,
}

fn recording_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RecordingRecord> {
    Ok(RecordingRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        recorder_id: row.get(2)?,
        path: row.get(3)?,
        format: row.get(4)?,
        channels: u16::try_from(row_u64(row, 5)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                5,
                rusqlite::types::Type::Integer,
                Box::new(error),
            )
        })?,
        sample_rate: u32::try_from(row_u64(row, 6)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Integer,
                Box::new(error),
            )
        })?,
        frames: row_u64(row, 7)?,
        file_bytes: row_u64(row, 8)?,
        start_time: row.get(9)?,
        state: row.get(10)?,
        missing: row.get::<_, i64>(11)? != 0,
        title: row.get(12)?,
        artist: row.get(13)?,
        comment: row.get(14)?,
        dither: row.get::<_, i64>(15)? != 0,
        conversion: row.get(16)?,
    })
}

fn row_u64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let value = row.get::<_, i64>(index)?;
    u64::try_from(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn row_u32(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<u32> {
    u32::try_from(row_u64(row, index)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn checked_sqlite_count(count: i64, name: &str) -> Result<usize, StorageError> {
    usize::try_from(count)
        .map_err(|_| StorageError::CorruptDatabase(format!("SQLite {name} count is negative")))
}

fn validate_recording_record(recording: &RecordingRecord) -> Result<(), StorageError> {
    if recording.id.is_empty()
        || recording.session_id.is_empty()
        || recording.recorder_id.is_empty()
        || recording.path.is_empty()
        || recording.format.is_empty()
        || recording.start_time.is_empty()
        || recording.state.is_empty()
        || !matches!(recording.channels, 1 | 2)
        || !matches!(recording.sample_rate, 44_100 | 48_000)
        || recording.id.len() > MAX_RECORDING_ID_BYTES
        || recording.session_id.len() > MAX_RECORDING_ID_BYTES
        || recording.recorder_id.len() > MAX_RECORDING_ID_BYTES
        || recording.frames > i64::MAX as u64
        || recording.file_bytes > i64::MAX as u64
        || !valid_recording_metadata(recording.title.as_deref())
        || !valid_recording_metadata(recording.artist.as_deref())
        || !valid_recording_metadata(recording.comment.as_deref())
        || recording.conversion.is_empty()
        || !valid_recording_metadata(Some(recording.conversion.as_str()))
    {
        return Err(StorageError::InvalidRecording(
            "invalid recording fields".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphPlanRecord {
    pub id: String,
    pub session_id: String,
    pub base_revision: u64,
    pub candidate: Session,
    pub expires_at: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginStateRecord {
    pub id: String,
    pub plugin_id: String,
    pub plugin_sha256: String,
    pub version: u32,
    pub path: String,
    pub state_sha256: String,
    pub size_bytes: u64,
}

fn validate_plugin_state_record(state: &PluginStateRecord) -> Result<(), StorageError> {
    validate_plugin_id(&state.plugin_id)?;
    if state.id.is_empty()
        || state.id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES
        || !is_sha256(&state.plugin_sha256)
        || state.version == 0
        || state.path.is_empty()
        || !std::path::Path::new(&state.path).is_absolute()
        || !is_sha256(&state.state_sha256)
        || state.size_bytes == 0
        || state.size_bytes > MAX_BUNDLE_ASSET_BYTES
        || path_has_reparse_ancestor(std::path::Path::new(&state.path))
    {
        return Err(StorageError::InvalidPluginState(
            "invalid plugin state fields".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JournalFailureStage {
    BeforeHistory,
    AfterHistory,
    AfterCurrent,
    AfterJournal,
}

/// How long a write waits for another connection (the CLI, an MCP server
/// started without `--pipe`) to release the database before failing with
/// "database is locked".
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
impl Storage {
    /// File-backed diagnostic inventory can be read without moving the service connection.
    pub fn session_inventory_path(&self) -> Option<&std::path::Path> {
        self.database_path.as_deref()
    }

    /// Read saved sessions without migration, pruning or an integrity scan.
    pub fn read_session_inventory(path: &std::path::Path) -> Result<Vec<Session>, StorageError> {
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        let reader = Self {
            connection,
            database_path: Some(path.to_owned()),
            memory_uri: None,
        };
        let mut sessions = Vec::new();
        let mut cursor = None;
        loop {
            let page = reader.list_sessions_after(cursor.as_deref(), MAX_SESSION_LIST_ITEMS)?;
            let complete = page.len() < MAX_SESSION_LIST_ITEMS;
            cursor = page.last().map(|session| session.id.as_str().to_owned());
            sessions.extend(page);
            if complete {
                return Ok(sessions);
            }
        }
    }

    pub fn open_memory() -> Result<Self, StorageError> {
        static NEXT_MEMORY_DATABASE: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_MEMORY_DATABASE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let uri = format!(
            "file:audiorouter-memory-{}-{id}?mode=memory&cache=shared",
            std::process::id()
        );
        let storage = Self {
            connection: Connection::open(&uri)?,
            database_path: None,
            memory_uri: Some(uri),
        };
        storage.check_integrity()?;
        storage.migrate()?;
        storage.prune_expired_recovery()?;
        Ok(storage)
    }

    pub fn worker_target(&self) -> StorageWorkerTarget {
        StorageWorkerTarget {
            database_path: self.database_path.clone(),
            memory_uri: self.memory_uri.clone(),
        }
    }

    /// Open the database for ordinary use (CLI commands, `mcp serve`, the
    /// shell's small recovery reads). The full `PRAGMA integrity_check` reads
    /// every page, which with an audio library can mean hundreds of MiB, so
    /// it runs here only before a migration changes the file. The desktop
    /// backend checks once per app start with [`Storage::open_checked`]
    /// (review 2026-11-01, P2-9).
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self, StorageError> {
        Self::open_with_check(path.as_ref(), false)
    }

    /// Open the database and always run the full integrity check first.
    pub fn open_checked(path: impl AsRef<std::path::Path>) -> Result<Self, StorageError> {
        Self::open_with_check(path.as_ref(), true)
    }

    fn open_with_check(path: &std::path::Path, full_check: bool) -> Result<Self, StorageError> {
        let storage = Self {
            connection: Connection::open(path)?,
            database_path: Some(path.to_path_buf()),
            memory_uri: None,
        };
        storage.connection.busy_timeout(BUSY_TIMEOUT)?;
        let needs_migration = storage.needs_migration()?;
        if full_check || needs_migration {
            storage.check_integrity()?;
        }
        if needs_migration {
            storage.backup_before_migration()?;
        }
        storage.use_write_ahead_log();
        storage.migrate()?;
        storage.prune_expired_recovery()?;
        Ok(storage)
    }

    /// Whether [`Storage::migrate`] would change the schema: no migration
    /// table yet, or an older version than this binary's newest. A file
    /// SQLite cannot read at all is reported as corrupt.
    fn needs_migration(&self) -> Result<bool, StorageError> {
        let corrupt = |error: rusqlite::Error| StorageError::CorruptDatabase(error.to_string());
        let table: Option<String> = self
            .connection
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(corrupt)?;
        if table.is_none() {
            return Ok(true);
        }
        let version: i64 = self
            .connection
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .map_err(corrupt)?;
        validate_schema_version(version)?;
        Ok(version < MAX_SCHEMA_VERSION)
    }

    /// Isolate recovery files for each database, including disposable profiles.
    pub fn recovery_backup_directory(database: &std::path::Path) -> std::path::PathBuf {
        database.with_extension("backups")
    }

    /// Read-only validation for desktop recovery choices. Never migrates a
    /// candidate or accepts an unrelated SQLite file as an application backup.
    pub fn validate_recovery_backup(path: &std::path::Path) -> Result<(), StorageError> {
        if !path.is_absolute()
            || path_has_reparse_ancestor(path)
            || !std::fs::symlink_metadata(path)?.is_file()
            || is_reparse_point(&std::fs::symlink_metadata(path)?)
        {
            return Err(StorageError::InvalidBackupPath(
                "expected a regular recovery file".into(),
            ));
        }
        let bytes = std::fs::metadata(path)?.len();
        if bytes > MAX_BACKUP_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: bytes as usize,
                maximum: MAX_BACKUP_BYTES as usize,
            });
        }
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        let integrity: String =
            connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(StorageError::CorruptDatabase(integrity));
        }
        let version: i64 = connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )?;
        validate_schema_version(version)?;
        let _: i64 = connection.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))?;
        if version < 1 {
            return Err(StorageError::InvalidBackupPath(
                "missing application schema".into(),
            ));
        }
        Ok(())
    }

    /// Seal a private restored copy before publishing it. Restoring older data
    /// cannot revive revoked clients or capture consent. Local enrollment is
    /// created afresh by the explicitly invoked desktop recovery workflow.
    pub fn prepare_desktop_restore(&self) -> Result<(), StorageError> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch("DELETE FROM client_enrollments;
            DELETE FROM control_settings WHERE key GLOB 'clientRecording:*';
            DELETE FROM graph_plans; DELETE FROM startup_plans; DELETE FROM virtual_device_plans;
            INSERT INTO control_settings(key,value) VALUES('privacyMute','true') ON CONFLICT(key) DO UPDATE SET value='true';
            INSERT INTO control_settings(key,value) VALUES('startupEnabled','false') ON CONFLICT(key) DO UPDATE SET value='false';
            INSERT INTO control_settings(key,value) VALUES('deviceAccessAllowed','false') ON CONFLICT(key) DO UPDATE SET value='false';")?;
        transaction.commit()?;
        Ok(())
    }

    fn backup_before_migration(&self) -> Result<(), StorageError> {
        let Some(database) = self.database_path.as_ref() else {
            return Ok(());
        };
        let tables: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )?;
        if tables == 0 {
            return Ok(());
        }
        let has_versions: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_migrations')",
            [], |row| row.get(0))?;
        let version: i64 = if has_versions {
            self.connection.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )?
        } else {
            0
        };
        let directory = Self::recovery_backup_directory(database);
        std::fs::create_dir_all(&directory)?;
        let destination = directory.join(format!(
            "audiorouter-pre-migration-{version:04}-to-{MAX_SCHEMA_VERSION:04}.sqlite"
        ));
        // Never overwrite an earlier pre-upgrade recovery point.
        if !destination.try_exists()? {
            self.backup_to(destination)?;
        }
        Ok(())
    }

    /// One consistent backup per UTC day. Called on a helper thread after a
    /// successful desktop open, never on the audio or control request path.
    pub fn ensure_daily_backup(
        database: &std::path::Path,
        unix_seconds: u64,
    ) -> Result<(), StorageError> {
        let directory = Self::recovery_backup_directory(database);
        std::fs::create_dir_all(&directory)?;
        let day = unix_seconds / 86_400;
        let destination = directory.join(format!("audiorouter-backup-{day:010}.sqlite"));
        if !destination.try_exists()? {
            Self::backup_database(database, destination)?;
        }
        Self::prune_recovery_backups(directory)?;
        Ok(())
    }

    /// Commits run on the backend's control thread, which also feeds running
    /// audio. The default rollback journal with full sync flushes to disk
    /// several times per commit; a write-ahead log with `synchronous=NORMAL`
    /// flushes once per checkpoint instead and lets readers in other
    /// processes (CLI, MCP) work alongside the writer. A power cut can lose
    /// the last commits but cannot corrupt the database. Best effort: a
    /// database that cannot switch (read-only media) keeps its journal mode.
    fn use_write_ahead_log(&self) {
        let switched = self
            .connection
            .query_row("PRAGMA journal_mode = WAL", [], |row| {
                row.get::<_, String>(0)
            })
            .is_ok_and(|mode| mode.eq_ignore_ascii_case("wal"));
        if switched {
            let _ = self
                .connection
                .execute_batch("PRAGMA synchronous = NORMAL;");
        }
    }

    /// Begin a write transaction that takes the write lock up front
    /// (`BEGIN IMMEDIATE`). A deferred transaction that reads first and then
    /// writes cannot wait for another writer: SQLite reports "database is
    /// locked" at once instead of honouring the busy timeout.
    fn write_transaction(&self) -> Result<rusqlite::Transaction<'_>, StorageError> {
        Ok(rusqlite::Transaction::new_unchecked(
            &self.connection,
            rusqlite::TransactionBehavior::Immediate,
        )?)
    }

    /// The journal mode SQLite reports for this connection (`wal`, `delete`,
    /// `memory`), for diagnostics and tests.
    pub fn journal_mode(&self) -> Result<String, StorageError> {
        Ok(self
            .connection
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))?)
    }

    /// Persist a user-selected audio file under an opaque ID, keeping graph
    /// sessions independent of arbitrary external filesystem paths.
    pub fn store_audio_media(
        &self,
        id: &str,
        file_name: &str,
        format: &str,
        bytes: &[u8],
        expires_at_unix: Option<i64>,
    ) -> Result<(), StorageError> {
        self.connection.execute(
            "DELETE FROM audio_media WHERE expires_at IS NOT NULL AND expires_at <= unixepoch()",
            [],
        )?;
        if id.is_empty()
            || id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES
            || file_name.is_empty()
            || file_name.len() > 256
            || !matches!(format, "wav" | "mp3")
            || bytes.is_empty()
            || bytes.len() > MAX_AUDIO_MEDIA_BYTES
        {
            return Err(StorageError::InvalidAudioMedia(
                "audio media metadata or size is outside its supported bound".into(),
            ));
        }
        let total_bytes: u64 = self.connection.query_row(
            "SELECT COALESCE(SUM(length(bytes)), 0) FROM audio_media",
            [],
            |row| row.get(0),
        )?;
        if total_bytes.saturating_add(bytes.len() as u64) > MAX_AUDIO_MEDIA_TOTAL_BYTES {
            return Err(StorageError::InvalidAudioMedia(
                "audio media library exceeds the 512 MiB storage limit".into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO audio_media(id, file_name, format, bytes, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, file_name, format, bytes, expires_at_unix],
        )?;
        Ok(())
    }

    pub fn load_audio_media(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, Vec<u8>)>, StorageError> {
        self.connection
            .query_row(
                "SELECT file_name, format, bytes FROM audio_media
                 WHERE id = ?1 AND (expires_at IS NULL OR expires_at > unixepoch())",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(StorageError::from)
    }

    pub fn delete_audio_media(&self, id: &str) -> Result<bool, StorageError> {
        Ok(self
            .connection
            .execute("DELETE FROM audio_media WHERE id = ?1", [id])?
            > 0)
    }

    /// Reject malformed SQLite before migrations can make any changes. This
    /// is intentionally a read-only check; recovery uses an explicit backup
    /// or restore destination instead of modifying the damaged source.
    fn check_integrity(&self) -> Result<(), StorageError> {
        let result: String = self
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|error| StorageError::CorruptDatabase(error.to_string()))?;
        if result == "ok" {
            Ok(())
        } else {
            Err(StorageError::CorruptDatabase(result))
        }
    }

    /// Create a consistent SQLite backup while the source connection remains open.
    pub fn backup_to(&self, destination: impl AsRef<std::path::Path>) -> Result<(), StorageError> {
        let destination = destination.as_ref();
        validate_backup_destination(destination, self.database_path.as_deref())?;
        backup_connection(&self.connection, destination)
    }

    /// Back up the database file at `source` without changing it: the file
    /// is opened read-only and checked, but never migrated or pruned, so
    /// backing up an older database keeps it as it was (review 2026-11-01,
    /// P2-7). Use this rather than `open` + `backup_to` for a file backup.
    pub fn backup_database(
        source: impl AsRef<std::path::Path>,
        destination: impl AsRef<std::path::Path>,
    ) -> Result<(), StorageError> {
        let source = source.as_ref();
        let destination = destination.as_ref();
        if !source.is_absolute() || !source.is_file() {
            return Err(StorageError::InvalidBackupPath(
                "backup source must be an existing absolute file".into(),
            ));
        }
        validate_backup_destination(destination, Some(source))?;
        let connection =
            Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        let integrity: String = connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .map_err(|error| StorageError::CorruptDatabase(error.to_string()))?;
        if integrity != "ok" {
            return Err(StorageError::CorruptDatabase(integrity));
        }
        backup_connection(&connection, destination)
    }

    /// Retain the newest ten explicitly named daily recovery backups.
    ///
    /// Only direct regular files named audiorouter-backup-*.sqlite are
    /// eligible. Files named audiorouter-pre-migration-*.sqlite are always
    /// preserved, as are all unrelated files. The caller owns the selected
    /// directory and invokes this operation as an explicit maintenance action.
    pub fn prune_recovery_backups(
        directory: impl AsRef<std::path::Path>,
    ) -> Result<Vec<std::path::PathBuf>, StorageError> {
        let directory = directory.as_ref();
        if !directory.is_absolute() {
            return Err(StorageError::InvalidBackupPath(
                "backup retention directory must be absolute".into(),
            ));
        }
        let metadata = std::fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || is_reparse_point(&metadata) || path_has_reparse_ancestor(directory)
        {
            return Err(StorageError::InvalidBackupPath(
                "backup retention directory must be a regular non-symlink directory".into(),
            ));
        }

        let mut daily = Vec::new();
        let mut inspected = 0usize;
        for entry in std::fs::read_dir(directory)? {
            inspected = inspected.saturating_add(1);
            if inspected > MAX_RECOVERY_DIRECTORY_ENTRIES {
                return Err(StorageError::InvalidBackupPath(format!(
                    "backup retention directory exceeds {} entries",
                    MAX_RECOVERY_DIRECTORY_ENTRIES
                )));
            }
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if !metadata.is_file() || is_reparse_point(&metadata) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.starts_with("audiorouter-backup-")
                && name.ends_with(".sqlite")
                && !name.starts_with("audiorouter-backup-pre-migration-")
            {
                daily.push((name.to_owned(), path));
            }
        }
        daily.sort_by(|left, right| right.0.cmp(&left.0));

        let mut removed = Vec::new();
        for (_, path) in daily.into_iter().skip(DAILY_RECOVERY_BACKUP_LIMIT) {
            std::fs::remove_file(&path)?;
            removed.push(path);
        }
        Ok(removed)
    }

    /// Restore a validated SQLite backup into a new file. Existing files and
    /// symbolic links are never overwritten; callers must explicitly move a
    /// validated result into place using their own deployment policy.
    pub fn restore_backup(
        source: impl AsRef<std::path::Path>,
        destination: impl AsRef<std::path::Path>,
    ) -> Result<(), StorageError> {
        let source = source.as_ref();
        let destination = destination.as_ref();
        if !source.is_absolute() || !destination.is_absolute() {
            return Err(StorageError::InvalidBackupPath(
                "backup paths must be absolute".into(),
            ));
        }
        if path_has_reparse_ancestor(source) || path_has_reparse_ancestor(destination) {
            return Err(StorageError::InvalidBackupPath(
                "backup paths must not use reparse-point ancestors".into(),
            ));
        }
        if !source.is_file() || is_reparse_point(&std::fs::symlink_metadata(source)?) {
            return Err(StorageError::InvalidBackupPath(
                "backup source must be a regular non-symlink file".into(),
            ));
        }
        let size = std::fs::metadata(source)?.len();
        if size > MAX_BACKUP_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: size as usize,
                maximum: MAX_BACKUP_BYTES as usize,
            });
        }
        let parent = destination.parent().ok_or_else(|| {
            StorageError::InvalidBackupPath("restore destination must have a parent".into())
        })?;
        if !parent.is_dir() {
            return Err(StorageError::InvalidBackupPath(
                "restore destination parent must already exist".into(),
            ));
        }
        let parent_metadata = std::fs::symlink_metadata(parent)?;
        if !parent_metadata.is_dir()
            || is_reparse_point(&parent_metadata)
            || path_has_reparse_ancestor(parent)
        {
            return Err(StorageError::InvalidBackupPath(
                "restore destination parent must be a regular non-reparse directory".into(),
            ));
        }
        match std::fs::symlink_metadata(destination) {
            Ok(_) => {
                return Err(StorageError::InvalidBackupPath(
                    "restore destination must not already exist".into(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(StorageError::Io(error)),
        }
        if std::fs::canonicalize(source).ok()
            == std::fs::canonicalize(parent.join(destination.file_name().unwrap_or_default())).ok()
        {
            return Err(StorageError::InvalidBackupPath(
                "restore destination cannot be the backup source".into(),
            ));
        }
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
        let source_connection = Connection::open_with_flags(source, flags)?;
        let integrity: String =
            source_connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(StorageError::InvalidBackupPath(format!(
                "backup integrity check failed: {integrity}"
            )));
        }
        match source_connection.backup(
            rusqlite::MAIN_DB,
            destination,
            None::<fn(rusqlite::backup::Progress)>,
        ) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = std::fs::remove_file(destination);
                Err(StorageError::Sql(error))
            }
        }
    }

    fn migrate(&self) -> Result<(), StorageError> {
        let schema_table_exists: Option<String> = self
            .connection
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if schema_table_exists.is_some() {
            let version: i64 = self.connection.query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get(0),
            )?;
            validate_schema_version(version)?;
        }
        self.connection.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS schema_migrations (
                 version INTEGER PRIMARY KEY,
                 applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS sessions (
                 id TEXT PRIMARY KEY,
                 revision INTEGER NOT NULL,
                 document TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS session_history (
                 session_id TEXT NOT NULL,
                 revision INTEGER NOT NULL,
                 document TEXT NOT NULL,
                 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 PRIMARY KEY(session_id, revision)
             );
             CREATE TABLE IF NOT EXISTS operation_journal (
                 idempotency_key TEXT PRIMARY KEY,
                 operation TEXT NOT NULL,
                 result TEXT NOT NULL,
                 committed_revision INTEGER NOT NULL,
                 request_hash TEXT NOT NULL DEFAULT '',
                 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS graph_plans (
                 id TEXT PRIMARY KEY,
                 session_id TEXT NOT NULL,
                 base_revision INTEGER NOT NULL,
                 candidate TEXT NOT NULL,
                 expires_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS graph_plans_expires_at ON graph_plans(expires_at);
             CREATE TABLE IF NOT EXISTS control_settings (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS virtual_buses (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL UNIQUE COLLATE NOCASE,
                 enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0, 1)),
                 driver_instance_id TEXT
             );
             CREATE TABLE IF NOT EXISTS virtual_device_plans (
                 id TEXT PRIMARY KEY,
                 operation TEXT NOT NULL,
                 expires_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS startup_plans (
                 id TEXT PRIMARY KEY,
                 enabled INTEGER NOT NULL CHECK(enabled IN (0, 1)),
                 expires_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS recovery_crashes (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 occurred_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS recovery_crashes_occurred_at
                 ON recovery_crashes(occurred_at);
             CREATE TABLE IF NOT EXISTS client_enrollments (
                 client_id TEXT PRIMARY KEY,
                 role TEXT NOT NULL CHECK(role IN ('observer', 'editor', 'operator')),
                 revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0, 1)),
                 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 revoked_at TEXT
             );
             CREATE TABLE IF NOT EXISTS recordings (
                 id TEXT PRIMARY KEY,
                 session_id TEXT NOT NULL,
                 recorder_id TEXT NOT NULL,
                 path TEXT NOT NULL,
                 format TEXT NOT NULL,
                 channels INTEGER NOT NULL,
                 sample_rate INTEGER NOT NULL,
                 frames INTEGER NOT NULL,
                 file_bytes INTEGER NOT NULL,
                 start_time TEXT NOT NULL,
                 state TEXT NOT NULL,
                 missing INTEGER NOT NULL DEFAULT 0 CHECK(missing IN (0, 1)),
                 title TEXT,
                 artist TEXT,
                 comment TEXT,
                 dither INTEGER NOT NULL DEFAULT 0 CHECK(dither IN (0, 1)),
                 conversion TEXT NOT NULL DEFAULT 'unknown'
             );
             CREATE INDEX IF NOT EXISTS recordings_session_id ON recordings(session_id);
             CREATE TABLE IF NOT EXISTS recording_node_bindings (
                 recording_id TEXT PRIMARY KEY,
                 node_id TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS recording_node_bindings_node_id
                 ON recording_node_bindings(node_id);
             CREATE TABLE IF NOT EXISTS recording_checkpoints (
                 recording_id TEXT PRIMARY KEY,
                 checkpoint TEXT NOT NULL,
                 updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS node_recording_checkpoints (
                 handle TEXT PRIMARY KEY,
                 session_id TEXT NOT NULL,
                 node_id TEXT NOT NULL,
                 checkpoint TEXT NOT NULL,
                 updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE IF NOT EXISTS plugin_states (
                 id TEXT PRIMARY KEY,
                 plugin_id TEXT NOT NULL,
                 plugin_sha256 TEXT NOT NULL,
                 version INTEGER NOT NULL,
                 path TEXT NOT NULL,
                 state_sha256 TEXT NOT NULL,
                 size_bytes INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS audio_media (
                 id TEXT PRIMARY KEY,
                 file_name TEXT NOT NULL,
                 format TEXT NOT NULL CHECK(format IN ('wav', 'mp3')),
                 bytes BLOB NOT NULL,
                 expires_at INTEGER,
                 created_at INTEGER NOT NULL DEFAULT (unixepoch())
             );
             CREATE INDEX IF NOT EXISTS plugin_states_plugin_id ON plugin_states(plugin_id);
             INSERT OR IGNORE INTO schema_migrations(version) VALUES (1);",
        )?;
        // Latest captured state per plugin node (editor close, Save state,
        // Stop), restored on the next Play without a graph revision.
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS plugin_node_states (
                 session_id TEXT NOT NULL,
                 node_id TEXT NOT NULL,
                 state_id TEXT NOT NULL,
                 PRIMARY KEY (session_id, node_id)
             );",
        )?;
        let has_request_hash = self
            .connection
            .prepare("PRAGMA table_info(operation_journal)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .any(|column| column.as_deref().ok() == Some("request_hash"));
        if !has_request_hash {
            self.connection.execute(
                "ALTER TABLE operation_journal ADD COLUMN request_hash TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let has_recording_dither = self
            .connection
            .prepare("PRAGMA table_info(recordings)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .any(|column| column.as_deref().ok() == Some("dither"));
        if !has_recording_dither {
            self.connection.execute(
                "ALTER TABLE recordings ADD COLUMN dither INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        let has_recording_conversion = self
            .connection
            .prepare("PRAGMA table_info(recordings)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .any(|column| column.as_deref().ok() == Some("conversion"));
        if !has_recording_conversion {
            self.connection.execute(
                "ALTER TABLE recordings ADD COLUMN conversion TEXT NOT NULL DEFAULT 'unknown'",
                [],
            )?;
        }
        // Version 2 records the bounded recording-encoding metadata contract
        // (including conservative defaults for databases created before the
        // columns existed). Keep this marker after both columns are present so
        // reopening a partially upgraded database can finish the same upgrade.
        self.connection.execute(
            "INSERT OR IGNORE INTO schema_migrations(version) VALUES (2)",
            [],
        )?;
        let has_driver_instance_id = self
            .connection
            .prepare("PRAGMA table_info(virtual_buses)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .any(|column| column.as_deref().ok() == Some("driver_instance_id"));
        if !has_driver_instance_id {
            self.connection.execute(
                "ALTER TABLE virtual_buses ADD COLUMN driver_instance_id TEXT",
                [],
            )?;
        }
        self.connection.execute(
            "INSERT OR IGNORE INTO schema_migrations(version) VALUES (3)",
            [],
        )?;
        self.connection.execute(
            "INSERT OR IGNORE INTO schema_migrations(version) VALUES (4)",
            [],
        )?;
        // Version 5 moved node-owned recorder checkpoints into their own
        // `node_recording_checkpoints` table (created above) so they can never
        // overwrite a session recorder's checkpoint. Recording the marker here
        // makes v4 databases take the versioned upgrade path (integrity check
        // and a pre-migration backup); an older build refuses a v5 database
        // instead of silently ignoring its node recovery rows.
        self.connection.execute(
            "INSERT OR IGNORE INTO schema_migrations(version) VALUES (5)",
            [],
        )?;
        // Some development builds created the generation table at v5. Keep
        // their existing tokens and backfill all missing rows, including revoked
        // clients. DDL, backfill, and schema marker commit together.
        let version: i64 =
            self.connection
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get(0)
                })?;
        if version < 6 {
            let migration = self.write_transaction()?;
            migration.execute_batch(
                "CREATE TABLE IF NOT EXISTS client_enrollment_generations (
                     client_id TEXT PRIMARY KEY REFERENCES client_enrollments(client_id) ON DELETE CASCADE,
                     generation TEXT NOT NULL
                 );
                 CREATE TRIGGER IF NOT EXISTS client_enrollment_generation_on_insert
                 AFTER INSERT ON client_enrollments BEGIN
                     INSERT INTO client_enrollment_generations(client_id, generation)
                     VALUES (NEW.client_id, lower(hex(randomblob(16))))
                     ON CONFLICT(client_id) DO UPDATE SET generation=excluded.generation;
                 END;
                 CREATE TRIGGER IF NOT EXISTS client_enrollment_generation_on_update
                 AFTER UPDATE ON client_enrollments BEGIN
                     INSERT INTO client_enrollment_generations(client_id, generation)
                     VALUES (NEW.client_id, lower(hex(randomblob(16))))
                     ON CONFLICT(client_id) DO UPDATE SET generation=excluded.generation;
                 END;
                 INSERT OR IGNORE INTO client_enrollment_generations(client_id, generation)
                     SELECT client_id, lower(hex(randomblob(16))) FROM client_enrollments;
                 INSERT OR IGNORE INTO schema_migrations(version) VALUES (6);",
            )?;
            migration.commit()?;
        }
        self.connection.execute(
            "DELETE FROM audio_media WHERE expires_at IS NOT NULL AND expires_at <= unixepoch()",
            [],
        )?;
        self.connection.execute(
            "CREATE INDEX IF NOT EXISTS operation_journal_created_at
             ON operation_journal(created_at)",
            [],
        )?;
        Ok(())
    }

    /// Claim the next backend epoch for a durable control-plane instance.
    ///
    /// The epoch is intentionally advanced in the same database that holds
    /// the control state, so a client can distinguish a restarted backend
    /// from a delayed response or an exhausted event cursor.
    pub fn claim_backend_epoch(&self) -> Result<u64, StorageError> {
        let transaction =
            Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)?;
        let current = transaction
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'backendEpoch'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let current = match current {
            Some(value) => value.parse::<u64>().map_err(|_| {
                StorageError::CorruptDatabase("backendEpoch is not an unsigned integer".into())
            })?,
            None => 0,
        };
        let next = current
            .checked_add(1)
            .ok_or_else(|| StorageError::CorruptDatabase("backendEpoch overflow".into()))?;
        transaction.execute(
            "INSERT INTO control_settings(key, value) VALUES ('backendEpoch', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![next.to_string()],
        )?;
        transaction.commit()?;
        Ok(next)
    }

    pub fn save_virtual_buses(&self, registry: &VirtualBusRegistry) -> Result<(), StorageError> {
        let snapshots = registry.snapshots();
        if snapshots.len() > audiorouter_domain::MAX_VIRTUAL_BUSES {
            return Err(StorageError::InvalidSession(
                "too many virtual buses".into(),
            ));
        }
        let transaction = self.write_transaction()?;
        transaction.execute("DELETE FROM virtual_buses", [])?;
        for snapshot in snapshots {
            transaction.execute(
                "INSERT INTO virtual_buses(id, name, enabled, driver_instance_id) VALUES (?1, ?2, ?3, ?4)",
                params![
                    snapshot.id.as_str(),
                    snapshot.name,
                    i64::from(snapshot.enabled),
                    snapshot.driver_instance_id
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn save_virtual_buses_and_delete_plan(
        &self,
        registry: &VirtualBusRegistry,
        plan_id: &EntityId,
    ) -> Result<(), StorageError> {
        validate_plan_id(plan_id.as_str())?;
        let snapshots = registry.snapshots();
        if snapshots.len() > audiorouter_domain::MAX_VIRTUAL_BUSES {
            return Err(StorageError::InvalidSession(
                "too many virtual buses".into(),
            ));
        }
        let transaction = self.write_transaction()?;
        transaction.execute("DELETE FROM virtual_buses", [])?;
        for snapshot in snapshots {
            transaction.execute(
                "INSERT INTO virtual_buses(id, name, enabled, driver_instance_id) VALUES (?1, ?2, ?3, ?4)",
                params![
                    snapshot.id.as_str(),
                    snapshot.name,
                    i64::from(snapshot.enabled),
                    snapshot.driver_instance_id
                ],
            )?;
        }
        transaction.execute(
            "DELETE FROM virtual_device_plans WHERE id = ?1",
            params![plan_id.as_str()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn save_virtual_buses_and_journal(
        &self,
        registry: &VirtualBusRegistry,
        plan_id: &EntityId,
        idempotency_key: &str,
        request_hash: &str,
        result: &Value,
    ) -> Result<(), StorageError> {
        validate_plan_id(plan_id.as_str())?;
        validate_idempotency_key(idempotency_key)?;
        validate_request_hash(request_hash)?;
        let snapshots = registry.snapshots();
        if snapshots.len() > audiorouter_domain::MAX_VIRTUAL_BUSES {
            return Err(StorageError::InvalidSession(
                "too many virtual buses".into(),
            ));
        }
        let result = serde_json::to_string(result)?;
        validate_journal_fields("virtualDevices.apply", &result, 0)?;
        let transaction = self.write_transaction()?;
        Self::delete_expired_journal(&transaction)?;
        Self::check_journal_capacity(&transaction, idempotency_key, journal_capacity())?;
        transaction.execute("DELETE FROM virtual_buses", [])?;
        for snapshot in snapshots {
            transaction.execute(
                "INSERT INTO virtual_buses(id, name, enabled, driver_instance_id) VALUES (?1, ?2, ?3, ?4)",
                params![
                    snapshot.id.as_str(),
                    snapshot.name,
                    i64::from(snapshot.enabled),
                    snapshot.driver_instance_id
                ],
            )?;
        }
        transaction.execute(
            "DELETE FROM virtual_device_plans WHERE id = ?1",
            params![plan_id.as_str()],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO operation_journal
             (idempotency_key, operation, result, committed_revision, request_hash)
             VALUES (?1, 'virtualDevices.apply', ?2, 0, ?3)",
            params![idempotency_key, result, request_hash],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn save_virtual_buses_and_external_journal(
        &self,
        registry: &VirtualBusRegistry,
        operation: &str,
        idempotency_key: &str,
        request_hash: &str,
        result: &Value,
    ) -> Result<(), StorageError> {
        validate_idempotency_key(idempotency_key)?;
        validate_request_hash(request_hash)?;
        let snapshots = registry.snapshots();
        if snapshots.len() > audiorouter_domain::MAX_VIRTUAL_BUSES {
            return Err(StorageError::InvalidSession(
                "too many virtual buses".into(),
            ));
        }
        let result = serde_json::to_string(result)?;
        validate_journal_fields(operation, &result, 0)?;
        let transaction = self.write_transaction()?;
        Self::delete_expired_journal(&transaction)?;
        Self::check_journal_capacity(&transaction, idempotency_key, journal_capacity())?;
        transaction.execute("DELETE FROM virtual_buses", [])?;
        for snapshot in snapshots {
            transaction.execute(
                "INSERT INTO virtual_buses(id, name, enabled, driver_instance_id) VALUES (?1, ?2, ?3, ?4)",
                params![snapshot.id.as_str(), snapshot.name, i64::from(snapshot.enabled), snapshot.driver_instance_id],
            )?;
        }
        transaction.execute(
            "INSERT OR IGNORE INTO operation_journal
             (idempotency_key, operation, result, committed_revision, request_hash)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![idempotency_key, operation, result, request_hash],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Restore a virtual-bus snapshot and remove the external-operation
    /// journal row as one transaction. This is used when a native operation
    /// fails after its durable completion record was committed, so a retry
    /// cannot observe a completed operation whose native owner was not
    /// actually changed.
    pub fn rollback_virtual_buses_external_journal(
        &self,
        registry: &VirtualBusRegistry,
        idempotency_key: &str,
        request_hash: &str,
    ) -> Result<(), StorageError> {
        validate_idempotency_key(idempotency_key)?;
        validate_request_hash(request_hash)?;
        let snapshots = registry.snapshots();
        if snapshots.len() > audiorouter_domain::MAX_VIRTUAL_BUSES {
            return Err(StorageError::InvalidSession(
                "too many virtual buses".into(),
            ));
        }
        let transaction = self.write_transaction()?;
        let deleted = transaction.execute(
            "DELETE FROM operation_journal WHERE idempotency_key = ?1 AND request_hash = ?2",
            params![idempotency_key, request_hash],
        )?;
        if deleted != 1 {
            return Err(StorageError::InvalidJournal(
                "external operation journal row was not found during rollback".into(),
            ));
        }
        transaction.execute("DELETE FROM virtual_buses", [])?;
        for snapshot in snapshots {
            transaction.execute(
                "INSERT INTO virtual_buses(id, name, enabled, driver_instance_id) VALUES (?1, ?2, ?3, ?4)",
                params![
                    snapshot.id.as_str(),
                    snapshot.name,
                    i64::from(snapshot.enabled),
                    snapshot.driver_instance_id
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn load_virtual_buses(&self) -> Result<VirtualBusRegistry, StorageError> {
        let mut statement = self
            .connection
            .prepare("SELECT id, name, enabled, driver_instance_id FROM virtual_buses ORDER BY id ASC LIMIT ?1")?;
        let snapshots = statement
            .query_map([audiorouter_domain::MAX_VIRTUAL_BUSES + 1], |row| {
                Ok(VirtualBusSnapshot {
                    id: EntityId::new(row.get::<_, String>(0)?),
                    name: row.get(1)?,
                    enabled: row.get::<_, i64>(2)? != 0,
                    driver_instance_id: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if snapshots.len() > audiorouter_domain::MAX_VIRTUAL_BUSES {
            return Err(StorageError::InvalidSession(
                "too many virtual buses".into(),
            ));
        }
        VirtualBusRegistry::from_snapshots(snapshots).map_err(|error| {
            StorageError::InvalidSession(format!("invalid virtual bus: {error:?}"))
        })
    }

    /// Persist the bounded explicit cross-session virtual-bus route registry.
    /// A small named value in the settings table, for state that needs no table of its own.
    pub fn load_control_value(&self, key: &str) -> Result<Option<String>, StorageError> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?)
    }

    pub fn save_control_value(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_control_value(&self, key: &str) -> Result<(), StorageError> {
        self.connection
            .execute("DELETE FROM control_settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Remember the session the user last selected, so a restart (for example
    /// AudioRouter started at sign-in with autoplay) selects the same route.
    pub fn save_active_session_id(&self, session_id: &EntityId) -> Result<(), StorageError> {
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('activeSessionId', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![session_id.as_str()],
        )?;
        Ok(())
    }

    /// The last selected session ID, if one was saved. The caller checks it
    /// still names a stored session.
    pub fn load_active_session_id(&self) -> Result<Option<EntityId>, StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'activeSessionId'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(value
            .filter(|id| !id.is_empty() && id.len() <= audiorouter_domain::MAX_ENTITY_ID_BYTES)
            .map(EntityId::new))
    }

    /// Runtime leases and driver handles are intentionally not serialized.
    pub fn save_virtual_bus_routes(
        &self,
        routes: &VirtualBusRouteRegistry,
    ) -> Result<(), StorageError> {
        let value = serde_json::to_string(routes)?;
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('virtualBusRoutes', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![value],
        )?;
        Ok(())
    }

    /// Load explicit virtual-bus routes, rejecting malformed or oversized
    /// persisted state before it reaches the control plane.
    pub fn load_virtual_bus_routes(&self) -> Result<VirtualBusRouteRegistry, StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'virtualBusRoutes'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        value
            .map(|value| {
                let routes: VirtualBusRouteRegistry = serde_json::from_str(&value)?;
                VirtualBusRouteRegistry::new(routes.list().to_vec())
                    .map_err(|error| StorageError::InvalidSession(error.into()))
            })
            .transpose()
            .map(|routes| routes.unwrap_or_default())
    }

    /// Persist the most recent plugin scan results (metadata only, keyed by
    /// scanned directory) so the plugin list survives a restart without
    /// rescanning. Bounded by `MAX_PLUGIN_INVENTORY_BYTES`.
    pub fn save_plugin_inventories(
        &self,
        inventories: &serde_json::Value,
    ) -> Result<(), StorageError> {
        let value = serde_json::to_string(inventories)?;
        if value.len() > MAX_PLUGIN_INVENTORY_BYTES {
            return Err(StorageError::InvalidSession(
                "plugin inventory is too large to persist".into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('pluginInventories', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![value],
        )?;
        Ok(())
    }

    /// Load persisted plugin scan results; malformed or oversized state is
    /// ignored (an empty list) rather than blocking startup.
    pub fn load_plugin_inventories(&self) -> Result<Vec<serde_json::Value>, StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'pluginInventories'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(value
            .filter(|value| value.len() <= MAX_PLUGIN_INVENTORY_BYTES)
            .and_then(|value| serde_json::from_str::<Vec<serde_json::Value>>(&value).ok())
            .unwrap_or_default())
    }

    /// Persist routes together with their control-plane revision. The object
    /// wrapper is forward-compatible with the earlier raw-registry format.
    pub fn save_virtual_bus_route_state(
        &self,
        routes: &VirtualBusRouteRegistry,
        revision: u64,
    ) -> Result<(), StorageError> {
        let value = serde_json::json!({ "revision": revision, "routes": routes });
        let value = serde_json::to_string(&value)?;
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('virtualBusRoutes', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![value],
        )?;
        Ok(())
    }

    pub fn load_virtual_bus_route_state(
        &self,
    ) -> Result<(VirtualBusRouteRegistry, u64), StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'virtualBusRoutes'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(value) = value else {
            return Ok((VirtualBusRouteRegistry::default(), 0));
        };
        let value: Value = serde_json::from_str(&value)?;
        let (routes, revision) = if value.get("routes").is_some() {
            let revision = value
                .get("revision")
                .and_then(Value::as_u64)
                .ok_or_else(|| {
                    StorageError::InvalidSession("invalid virtual-bus route revision".into())
                })?;
            (value["routes"].clone(), revision)
        } else {
            (value, 0)
        };
        let routes: VirtualBusRouteRegistry = serde_json::from_value(routes)?;
        let routes = VirtualBusRouteRegistry::new(routes.list().to_vec())
            .map_err(|error| StorageError::InvalidSession(error.into()))?;
        Ok((routes, revision))
    }

    /// Commit route state and its idempotent mutation result as one durable
    /// change. A replay record must never be absent after route state advances.
    pub fn save_virtual_bus_route_state_and_journal(
        &self,
        routes: &VirtualBusRouteRegistry,
        revision: u64,
        idempotency_key: &str,
        request_hash: &str,
        result: &Value,
    ) -> Result<(), StorageError> {
        validate_idempotency_key(idempotency_key)?;
        validate_request_hash(request_hash)?;
        let state = serde_json::to_string(&serde_json::json!({
            "revision": revision,
            "routes": routes
        }))?;
        let result = serde_json::to_string(result)?;
        validate_journal_fields("virtualRoutes.replace", &result, 0)?;
        let transaction = self.write_transaction()?;
        Self::delete_expired_journal(&transaction)?;
        Self::check_journal_capacity(&transaction, idempotency_key, journal_capacity())?;
        transaction.execute(
            "INSERT INTO control_settings(key, value) VALUES ('virtualBusRoutes', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![state],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO operation_journal
             (idempotency_key, operation, result, committed_revision, request_hash)
             VALUES (?1, 'virtualRoutes.replace', ?2, 0, ?3)",
            params![idempotency_key, result, request_hash],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn save_virtual_device_plan(
        &self,
        id: &EntityId,
        operation: &Value,
        expires_at: i64,
    ) -> Result<(), StorageError> {
        validate_plan_id(id.as_str())?;
        self.prune_expired_pending_plans()?;
        let live_count = checked_sqlite_count(
            self.connection.query_row(
                "SELECT COUNT(*) FROM virtual_device_plans
                 WHERE expires_at > strftime('%s', 'now') AND id <> ?1",
                [id.as_str()],
                |row| row.get::<_, i64>(0),
            )?,
            "virtual-device plans",
        )?;
        if live_count >= MAX_PENDING_PLAN_RECORDS {
            return Err(StorageError::InvalidPlan(
                "pending virtual-device plan inventory exceeds 100 items".into(),
            ));
        }
        let operation = serde_json::to_string(operation)?;
        self.connection.execute(
            "INSERT OR REPLACE INTO virtual_device_plans(id, operation, expires_at)
             VALUES (?1, ?2, ?3)",
            params![id.as_str(), operation, expires_at],
        )?;
        Ok(())
    }

    pub fn load_virtual_device_plans(&self) -> Result<Vec<(EntityId, Value, i64)>, StorageError> {
        self.prune_expired_pending_plans()?;
        let mut statement = self.connection.prepare(
            "SELECT id, operation, expires_at FROM virtual_device_plans
             WHERE expires_at > strftime('%s', 'now') ORDER BY id ASC LIMIT ?1",
        )?;
        let plans = statement
            .query_map([MAX_PENDING_PLAN_RECORDS + 1], |row| {
                let operation: String = row.get(1)?;
                let operation = serde_json::from_str(&operation).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
                Ok((
                    EntityId::new(row.get::<_, String>(0)?),
                    operation,
                    row.get(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::Sql);
        let plans = plans?;
        if plans.len() > MAX_PENDING_PLAN_RECORDS {
            return Err(StorageError::InvalidPlan(
                "pending virtual-device plan inventory exceeds 100 items".into(),
            ));
        }
        for (id, _, _) in &plans {
            validate_plan_id(id.as_str())?;
        }
        Ok(plans)
    }

    pub fn save_startup_plan(
        &self,
        id: &EntityId,
        enabled: bool,
        expires_at: i64,
    ) -> Result<(), StorageError> {
        validate_plan_id(id.as_str())?;
        self.prune_expired_pending_plans()?;
        let live_count = checked_sqlite_count(
            self.connection.query_row(
                "SELECT COUNT(*) FROM startup_plans
                 WHERE expires_at > strftime('%s', 'now') AND id <> ?1",
                [id.as_str()],
                |row| row.get::<_, i64>(0),
            )?,
            "startup plans",
        )?;
        if live_count >= MAX_PENDING_PLAN_RECORDS {
            return Err(StorageError::InvalidPlan(
                "startup plan inventory exceeds 100 items".into(),
            ));
        }
        self.connection.execute(
            "INSERT OR REPLACE INTO startup_plans(id, enabled, expires_at)
             VALUES (?1, ?2, ?3)",
            params![id.as_str(), if enabled { 1 } else { 0 }, expires_at],
        )?;
        Ok(())
    }

    pub fn load_startup_plans(&self) -> Result<Vec<(EntityId, bool, i64)>, StorageError> {
        self.prune_expired_pending_plans()?;
        let mut statement = self.connection.prepare(
            "SELECT id, enabled, expires_at FROM startup_plans
             WHERE expires_at > strftime('%s', 'now') ORDER BY id LIMIT ?1",
        )?;
        let rows = statement.query_map([MAX_PENDING_PLAN_RECORDS + 1], |row| {
            Ok((
                EntityId::new(row.get::<_, String>(0)?),
                row.get::<_, i64>(1)? != 0,
                row.get(2)?,
            ))
        })?;
        let rows = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::Sql)?;
        if rows.len() > MAX_PENDING_PLAN_RECORDS {
            return Err(StorageError::InvalidPlan(
                "startup plan inventory exceeds 100 items".into(),
            ));
        }
        for (id, _, _) in &rows {
            validate_plan_id(id.as_str())?;
        }
        Ok(rows)
    }

    pub fn delete_startup_plan(&self, id: &EntityId) -> Result<(), StorageError> {
        validate_plan_id(id.as_str())?;
        self.connection.execute(
            "DELETE FROM startup_plans WHERE id = ?1",
            params![id.as_str()],
        )?;
        Ok(())
    }

    pub fn delete_virtual_device_plan(&self, id: &EntityId) -> Result<(), StorageError> {
        validate_plan_id(id.as_str())?;
        self.connection.execute(
            "DELETE FROM virtual_device_plans WHERE id = ?1",
            params![id.as_str()],
        )?;
        Ok(())
    }

    fn serialize_validated_session(session: &Session) -> Result<String, StorageError> {
        validate_session(session)
            .map_err(|errors| StorageError::InvalidSession(format_validation_errors(&errors)))?;
        let document = serde_json::to_string(session)?;
        if document.len() > MAX_SESSION_DOCUMENT_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: document.len(),
                maximum: MAX_SESSION_DOCUMENT_BYTES,
            });
        }
        Ok(document)
    }

    /// Older saved sessions may contain two different connections that share
    /// an edge ID. Repair only the duplicate IDs, deterministically and with
    /// collision checks, before validation; the first edge keeps its ID and
    /// every endpoint, matrix and flag is preserved.
    fn repair_duplicate_edge_ids(session: &mut Session) {
        // Reserve every original ID up front so a repair cannot rename a
        // different edge that happens to occur later in the document.
        let mut used = session
            .edges
            .iter()
            .map(|edge| edge.id.clone())
            .collect::<HashSet<_>>();
        let mut seen = HashSet::new();
        let mut suffix = 1_usize;
        for edge in &mut session.edges {
            if seen.insert(edge.id.clone()) {
                continue;
            }
            loop {
                let suffix_text = format!("~{suffix}");
                suffix += 1;
                if suffix_text.len() >= MAX_ENTITY_ID_BYTES {
                    break;
                }
                let original = edge.id.as_str();
                let mut keep = (MAX_ENTITY_ID_BYTES - suffix_text.len()).min(original.len());
                while !original.is_char_boundary(keep) {
                    keep -= 1;
                }
                let base = &original[..keep];
                let candidate = EntityId::new(format!("{base}{suffix_text}"));
                if used.insert(candidate.clone()) {
                    edge.id = candidate;
                    break;
                }
            }
        }
    }

    fn deserialize_validated_session(document: &str) -> Result<Session, StorageError> {
        if document.len() > MAX_SESSION_DOCUMENT_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: document.len(),
                maximum: MAX_SESSION_DOCUMENT_BYTES,
            });
        }
        let mut session: Session = serde_json::from_str(document)?;
        Self::repair_duplicate_edge_ids(&mut session);
        validate_session(&session)
            .map_err(|errors| StorageError::InvalidSession(format_validation_errors(&errors)))?;
        Ok(session)
    }

    fn validate_stored_session_identity(
        stored_id: &str,
        session: &Session,
    ) -> Result<(), StorageError> {
        validate_session_id(&EntityId::new(stored_id))?;
        if session.id.as_str() != stored_id {
            return Err(StorageError::InvalidSession(
                "persisted session key does not match document ID".into(),
            ));
        }
        Ok(())
    }

    fn validate_stored_session_revision(
        stored_revision: i64,
        session: &Session,
    ) -> Result<(), StorageError> {
        let stored_revision = u64::try_from(stored_revision).map_err(|_| {
            StorageError::InvalidSession("persisted session revision is negative".into())
        })?;
        if session.revision != stored_revision {
            return Err(StorageError::InvalidSession(
                "persisted session revision does not match document".into(),
            ));
        }
        Ok(())
    }

    pub fn save_session(&self, session: &Session) -> Result<(), StorageError> {
        let document = Self::serialize_validated_session(session)?;
        let revision = i64::try_from(session.revision)
            .map_err(|_| StorageError::InvalidSession("session revision is too large".into()))?;
        let transaction = self.write_transaction()?;
        let existing: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            params![session.id.as_str()],
            |row| row.get(0),
        )?;
        if !existing {
            let count: i64 =
                transaction.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))?;
            if checked_sqlite_count(count, "sessions")? >= audiorouter_domain::MAX_SESSIONS_GLOBAL {
                return Err(StorageError::InvalidSession(format!(
                    "global session limit reached ({})",
                    audiorouter_domain::MAX_SESSIONS_GLOBAL
                )));
            }
        }
        transaction.execute(
            "INSERT OR REPLACE INTO session_history(session_id, revision, document) VALUES (?1, ?2, ?3)",
            params![session.id.as_str(), revision, &document],
        )?;
        trim_session_history(&transaction, &session.id)?;
        transaction.execute(
            "INSERT INTO sessions(id, revision, document) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET revision=excluded.revision, document=excluded.document",
            params![session.id.as_str(), revision, &document],
        )?;
        keep_session_audio_media(&transaction, session)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn delete_session(&self, id: &EntityId) -> Result<bool, StorageError> {
        validate_session_id(id)?;
        let transaction = self.write_transaction()?;
        let changed =
            transaction.execute("DELETE FROM sessions WHERE id = ?1", params![id.as_str()])?;
        transaction.execute(
            "DELETE FROM session_history WHERE session_id = ?1",
            params![id.as_str()],
        )?;
        transaction.execute(
            "DELETE FROM graph_plans WHERE session_id = ?1",
            params![id.as_str()],
        )?;
        transaction.execute(
            "DELETE FROM plugin_node_states WHERE session_id = ?1",
            params![id.as_str()],
        )?;
        transaction.execute(
            "DELETE FROM node_recording_checkpoints WHERE session_id = ?1",
            params![id.as_str()],
        )?;
        transaction.execute(
            "DELETE FROM control_settings WHERE key = 'activeSessionId' AND value = ?1",
            params![id.as_str()],
        )?;
        transaction.commit()?;
        Ok(changed != 0)
    }

    pub fn save_recording(&self, recording: &RecordingRecord) -> Result<(), StorageError> {
        validate_recording_record(recording)?;
        self.connection.execute(
            "INSERT INTO recordings
             (id, session_id, recorder_id, path, format, channels, sample_rate, frames,
              file_bytes, start_time, state, missing, title, artist, comment, dither, conversion)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
               session_id=excluded.session_id, recorder_id=excluded.recorder_id,
               path=excluded.path, format=excluded.format, channels=excluded.channels,
               sample_rate=excluded.sample_rate, frames=excluded.frames,
               file_bytes=excluded.file_bytes, start_time=excluded.start_time,
               state=excluded.state, missing=excluded.missing, title=excluded.title,
               artist=excluded.artist, comment=excluded.comment, dither=excluded.dither,
               conversion=excluded.conversion",
            params![
                recording.id,
                recording.session_id,
                recording.recorder_id,
                recording.path,
                recording.format,
                i64::from(recording.channels),
                i64::from(recording.sample_rate),
                recording.frames as i64,
                recording.file_bytes as i64,
                recording.start_time,
                recording.state,
                recording.missing as i64,
                recording.title,
                recording.artist,
                recording.comment,
                recording.dither as i64,
                recording.conversion,
            ],
        )?;
        Ok(())
    }

    /// Persist the graph recorder node that produced a recording. Legacy
    /// recordings may remain unmapped and continue to return `None`.
    pub fn save_recording_node_binding(
        &self,
        recording_id: &str,
        node_id: &str,
    ) -> Result<(), StorageError> {
        validate_recording_id(recording_id)?;
        validate_recording_id(node_id)?;
        self.connection.execute(
            "INSERT INTO recording_node_bindings(recording_id, node_id)
             VALUES (?1, ?2)
             ON CONFLICT(recording_id) DO UPDATE SET node_id=excluded.node_id",
            params![recording_id, node_id],
        )?;
        Ok(())
    }

    pub fn load_recording_node_binding(
        &self,
        recording_id: &str,
    ) -> Result<Option<String>, StorageError> {
        validate_recording_id(recording_id)?;
        self.connection
            .query_row(
                "SELECT node_id FROM recording_node_bindings WHERE recording_id = ?1",
                params![recording_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Persist only a validated recorder state checkpoint. Audio samples,
    /// queues, and file handles remain outside SQLite.
    pub fn save_recording_checkpoint(
        &self,
        recording_id: &str,
        checkpoint: &RecorderCheckpoint,
    ) -> Result<(), StorageError> {
        validate_recording_id(recording_id)?;
        let checkpoint = audiorouter_recording::RecorderController::restore(checkpoint.clone())
            .map_err(|_| StorageError::InvalidRecording("invalid recording checkpoint".into()))?;
        let document = checkpoint
            .checkpoint_json()
            .map_err(|error| StorageError::InvalidRecording(error.to_string()))?;
        self.connection.execute(
            "INSERT INTO recording_checkpoints(recording_id, checkpoint)
             VALUES (?1, ?2)
             ON CONFLICT(recording_id) DO UPDATE SET
               checkpoint=excluded.checkpoint, updated_at=CURRENT_TIMESTAMP",
            params![recording_id, document],
        )?;
        Ok(())
    }

    pub fn load_recording_checkpoint(
        &self,
        recording_id: &str,
    ) -> Result<Option<RecorderCheckpoint>, StorageError> {
        validate_recording_id(recording_id)?;
        let document = self
            .connection
            .query_row(
                "SELECT checkpoint FROM recording_checkpoints WHERE recording_id = ?1",
                params![recording_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        document
            .map(|document| {
                audiorouter_recording::RecorderController::restore_json(&document)
                    .map(|controller| controller.checkpoint())
                    .map_err(|_| {
                        StorageError::InvalidRecording(
                            "persisted recording checkpoint is invalid".into(),
                        )
                    })
            })
            .transpose()
    }

    pub fn clear_recording_checkpoint(&self, recording_id: &str) -> Result<bool, StorageError> {
        validate_recording_id(recording_id)?;
        Ok(self.connection.execute(
            "DELETE FROM recording_checkpoints WHERE recording_id = ?1",
            params![recording_id],
        )? == 1)
    }

    /// Read a bounded, stable page of persisted recorder checkpoint IDs.
    /// Checkpoint payloads are intentionally loaded separately so one corrupt
    /// entry can remain visible to recovery UI without hiding other entries.
    pub fn list_recording_checkpoint_ids(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<String>, bool), StorageError> {
        if let Some(cursor) = cursor {
            validate_recording_id(cursor)?;
            let exists = self
                .connection
                .query_row(
                    "SELECT 1 FROM recording_checkpoints WHERE recording_id = ?1",
                    params![cursor],
                    |_| Ok(()),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StorageError::InvalidRecording(
                    "invalid recording recovery cursor".into(),
                ));
            }
        }
        if !(1..=MAX_RECORDING_LIST_ITEMS).contains(&limit) {
            return Err(StorageError::InvalidRecording(
                "recording recovery page limit must be between 1 and 500".into(),
            ));
        }
        let mut statement = self.connection.prepare(
            "SELECT recording_id FROM recording_checkpoints
             WHERE (?1 IS NULL OR recording_id > ?1)
             ORDER BY recording_id ASC
             LIMIT ?2",
        )?;
        let mut ids = statement
            .query_map(params![cursor, (limit + 1) as i64], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = ids.len() > limit;
        ids.truncate(limit);
        for id in &ids {
            validate_recording_id(id)?;
        }
        Ok((ids, has_more))
    }

    /// Persist one node-owned recorder's state checkpoint in its own table, so
    /// it can never overwrite a session recorder's checkpoint or a legacy
    /// bare-node key.
    pub fn save_node_recording_checkpoint(
        &self,
        session_id: &str,
        node_id: &str,
        checkpoint: &RecorderCheckpoint,
    ) -> Result<(), StorageError> {
        validate_recording_id(session_id)?;
        validate_recording_id(node_id)?;
        let checkpoint = audiorouter_recording::RecorderController::restore(checkpoint.clone())
            .map_err(|_| StorageError::InvalidRecording("invalid recording checkpoint".into()))?;
        let document = checkpoint
            .checkpoint_json()
            .map_err(|error| StorageError::InvalidRecording(error.to_string()))?;
        let handle = node_checkpoint_handle(session_id, node_id);
        validate_recording_id(&handle)?;
        self.connection.execute(
            "INSERT INTO node_recording_checkpoints(handle, session_id, node_id, checkpoint)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(handle) DO UPDATE SET
               session_id=excluded.session_id,
               node_id=excluded.node_id,
               checkpoint=excluded.checkpoint,
               updated_at=CURRENT_TIMESTAMP",
            params![handle, session_id, node_id, document],
        )?;
        Ok(())
    }

    pub fn load_node_recording_checkpoint(
        &self,
        session_id: &str,
        node_id: &str,
    ) -> Result<Option<RecorderCheckpoint>, StorageError> {
        validate_recording_id(session_id)?;
        validate_recording_id(node_id)?;
        self.load_node_recording_checkpoint_by_handle(&node_checkpoint_handle(session_id, node_id))
    }

    pub fn load_node_recording_checkpoint_by_handle(
        &self,
        handle: &str,
    ) -> Result<Option<RecorderCheckpoint>, StorageError> {
        validate_recording_id(handle)?;
        let document = self
            .connection
            .query_row(
                "SELECT checkpoint FROM node_recording_checkpoints WHERE handle = ?1",
                params![handle],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        document
            .map(|document| {
                audiorouter_recording::RecorderController::restore_json(&document)
                    .map(|controller| controller.checkpoint())
                    .map_err(|_| {
                        StorageError::InvalidRecording(
                            "persisted recording checkpoint is invalid".into(),
                        )
                    })
            })
            .transpose()
    }

    pub fn clear_node_recording_checkpoint(
        &self,
        session_id: &str,
        node_id: &str,
    ) -> Result<bool, StorageError> {
        validate_recording_id(session_id)?;
        validate_recording_id(node_id)?;
        Ok(self.connection.execute(
            "DELETE FROM node_recording_checkpoints WHERE handle = ?1",
            params![node_checkpoint_handle(session_id, node_id)],
        )? == 1)
    }

    /// Load a recovery checkpoint by the namespaced ID listed by
    /// [`Self::list_any_recording_checkpoint_ids`]. An un-namespaced ID from an
    /// older client still loads from either table.
    pub fn load_any_recording_checkpoint(
        &self,
        id: &str,
    ) -> Result<Option<RecorderCheckpoint>, StorageError> {
        if let Some(raw) = id.strip_prefix(RECORDING_CHECKPOINT_PREFIX) {
            return self.load_recording_checkpoint(raw);
        }
        if let Some(handle) = id.strip_prefix(NODE_CHECKPOINT_PREFIX) {
            return self.load_node_recording_checkpoint_by_handle(handle);
        }
        if let Some(checkpoint) = self.load_recording_checkpoint(id)? {
            return Ok(Some(checkpoint));
        }
        self.load_node_recording_checkpoint_by_handle(id)
    }

    /// Read a bounded, stable page over both checkpoint namespaces. IDs are
    /// namespaced (`rec:` / `node:`) so a legacy row and a node row with the
    /// same raw text stay distinct, and the cursor can identify either one.
    pub fn list_any_recording_checkpoint_ids(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<String>, bool), StorageError> {
        if !(1..=MAX_RECORDING_LIST_ITEMS).contains(&limit) {
            return Err(StorageError::InvalidRecording(
                "recording recovery page limit must be between 1 and 500".into(),
            ));
        }
        if let Some(cursor) = cursor {
            validate_recovery_handle(cursor)?;
            let exists = self
                .connection
                .query_row(
                    "SELECT 1 FROM (
                         SELECT 'rec:' || recording_id AS id FROM recording_checkpoints
                         UNION ALL
                         SELECT 'node:' || handle AS id FROM node_recording_checkpoints
                     )
                     WHERE id = ?1
                     LIMIT 1",
                    params![cursor],
                    |_| Ok(()),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StorageError::InvalidRecording(
                    "invalid recording recovery cursor".into(),
                ));
            }
        }
        let mut statement = self.connection.prepare(
            "SELECT id FROM (
                 SELECT 'rec:' || recording_id AS id FROM recording_checkpoints
                 UNION ALL
                 SELECT 'node:' || handle AS id FROM node_recording_checkpoints
             )
             WHERE (?1 IS NULL OR id > ?1)
             ORDER BY id ASC
             LIMIT ?2",
        )?;
        let mut ids = statement
            .query_map(params![cursor, (limit + 1) as i64], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = ids.len() > limit;
        ids.truncate(limit);
        for id in &ids {
            validate_recovery_handle(id)?;
        }
        Ok((ids, has_more))
    }

    pub fn list_recordings(
        &self,
        session_id: Option<&str>,
    ) -> Result<Vec<RecordingRecord>, StorageError> {
        if let Some(session_id) = session_id {
            validate_recording_id(session_id)?;
        }
        let mut statement = self.connection.prepare(
            "SELECT id, session_id, recorder_id, path, format, channels, sample_rate,
                    frames, file_bytes, start_time, state, missing, title, artist, comment,
                    dither, conversion
             FROM recordings
             WHERE (?1 IS NULL OR session_id = ?1)
             ORDER BY start_time ASC, id ASC
             LIMIT ?2",
        )?;
        let records = statement
            .query_map(
                params![session_id, (MAX_RECORDING_LIST_ITEMS + 1) as i64],
                recording_from_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        for record in &records {
            validate_recording_record(record)?;
        }
        if records.len() > MAX_RECORDING_LIST_ITEMS {
            return Err(StorageError::InvalidRecording(
                "recording list exceeds 500 items; use cursor pagination".into(),
            ));
        }
        Ok(records)
    }

    /// Read one bounded recording page. The cursor is the last returned
    /// recording ID in the stable (start_time, id) ordering.
    pub fn list_recordings_page(
        &self,
        session_id: Option<&str>,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<RecordingRecord>, bool), StorageError> {
        if let Some(session_id) = session_id {
            validate_recording_id(session_id)?;
        }
        if let Some(cursor) = cursor {
            validate_recording_id(cursor)?;
        }
        if !(1..=500).contains(&limit) {
            return Err(StorageError::InvalidRecording(
                "recording page limit must be between 1 and 500".into(),
            ));
        }
        if let Some(cursor) = cursor {
            let exists = self
                .connection
                .query_row(
                    "SELECT 1 FROM recordings WHERE id = ?1
                     AND (?2 IS NULL OR session_id = ?2)",
                    params![cursor, session_id],
                    |_| Ok(()),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StorageError::InvalidRecording(
                    "invalid recording cursor".into(),
                ));
            }
        }
        let mut statement = if cursor.is_some() {
            self.connection.prepare(
                "SELECT id, session_id, recorder_id, path, format, channels, sample_rate,
                        frames, file_bytes, start_time, state, missing, title, artist, comment,
                        dither, conversion
                 FROM recordings
                 WHERE (?1 IS NULL OR session_id = ?1)
                   AND (start_time, id) > (
                       SELECT start_time, id FROM recordings WHERE id = ?2
                   )
                 ORDER BY start_time ASC, id ASC
                 LIMIT ?3",
            )?
        } else {
            self.connection.prepare(
                "SELECT id, session_id, recorder_id, path, format, channels, sample_rate,
                    frames, file_bytes, start_time, state, missing, title, artist, comment,
                        dither, conversion
                 FROM recordings
                 WHERE (?1 IS NULL OR session_id = ?1)
                 ORDER BY start_time ASC, id ASC
                 LIMIT ?2",
            )?
        };
        let fetch_limit = (limit + 1) as i64;
        let mut records = if let Some(cursor) = cursor {
            statement
                .query_map(params![session_id, cursor, fetch_limit], recording_from_row)?
                .collect::<Result<Vec<_>, _>>()?
        } else {
            statement
                .query_map(params![session_id, fetch_limit], recording_from_row)?
                .collect::<Result<Vec<_>, _>>()?
        };
        let has_more = records.len() > limit;
        for record in &records {
            validate_recording_record(record)?;
        }
        records.truncate(limit);
        Ok((records, has_more))
    }

    pub fn get_recording(&self, id: &str) -> Result<Option<RecordingRecord>, StorageError> {
        validate_recording_id(id)?;
        self.connection
            .query_row(
                "SELECT id, session_id, recorder_id, path, format, channels, sample_rate,
                        frames, file_bytes, start_time, state, missing, title, artist, comment,
                        dither, conversion
                 FROM recordings WHERE id = ?1",
                params![id],
                recording_from_row,
            )
            .optional()?
            .map(|record| {
                validate_recording_record(&record)?;
                Ok(record)
            })
            .transpose()
    }

    /// Removes only the durable library row; it never touches the recording path.
    pub fn remove_recording_entry(&self, id: &str) -> Result<bool, StorageError> {
        validate_recording_id(id)?;
        let transaction = self.write_transaction()?;
        let removed =
            transaction.execute("DELETE FROM recordings WHERE id = ?1", params![id])? == 1;
        if removed {
            transaction.execute(
                "DELETE FROM recording_node_bindings WHERE recording_id = ?1",
                params![id],
            )?;
            transaction.execute(
                "DELETE FROM recording_checkpoints WHERE recording_id = ?1",
                params![id],
            )?;
        }
        transaction.commit()?;
        Ok(removed)
    }

    pub fn set_recording_missing(&self, id: &str, missing: bool) -> Result<bool, StorageError> {
        validate_recording_id(id)?;
        let changed = self.connection.execute(
            "UPDATE recordings SET missing = ?2 WHERE id = ?1",
            params![id, missing as i64],
        )?;
        Ok(changed == 1)
    }

    /// Rename a recording within its existing canonical directory and update
    /// only the durable library path. The destination must not already exist.
    pub fn rename_recording(&self, id: &str, new_path: &str) -> Result<bool, StorageError> {
        validate_recording_id(id)?;
        let Some(recording) = self.get_recording(id)? else {
            return Ok(false);
        };
        let source = std::path::Path::new(&recording.path);
        let destination = std::path::Path::new(new_path);
        if !destination.is_absolute()
            || !matches!(
                destination
                    .extension()
                    .and_then(|value| value.to_str())
                    .map(|value| value.to_ascii_lowercase())
                    .as_deref(),
                Some("wav") | Some("flac") | Some("mp3")
            )
        {
            return Err(StorageError::InvalidRecording(
                "rename destination must be an absolute wav/flac/mp3 path".into(),
            ));
        }
        if !source
            .extension()
            .and_then(|value| value.to_str())
            .zip(destination.extension().and_then(|value| value.to_str()))
            .is_some_and(|(before, after)| before.eq_ignore_ascii_case(after))
        {
            return Err(StorageError::InvalidRecording(
                "renaming does not convert audio; keep the original file extension".into(),
            ));
        }
        let source_metadata = std::fs::symlink_metadata(source)?;
        if !source_metadata.is_file() || is_reparse_point(&source_metadata) {
            return Err(StorageError::InvalidRecording(
                "recording source must be a regular file".into(),
            ));
        }
        if destination.exists() || std::fs::symlink_metadata(destination).is_ok() {
            return Err(StorageError::InvalidRecording(
                "rename destination must not already exist".into(),
            ));
        }
        let source_parent_path = source.parent().ok_or_else(|| {
            StorageError::InvalidRecording("recording source has no parent".into())
        })?;
        let destination_parent_path = destination.parent().ok_or_else(|| {
            StorageError::InvalidRecording("rename destination has no parent".into())
        })?;
        let source_parent_metadata = std::fs::symlink_metadata(source_parent_path)?;
        let destination_parent_metadata = std::fs::symlink_metadata(destination_parent_path)?;
        if !source_parent_metadata.is_dir()
            || is_reparse_point(&source_parent_metadata)
            || !destination_parent_metadata.is_dir()
            || is_reparse_point(&destination_parent_metadata)
            || path_has_reparse_ancestor(source)
            || path_has_reparse_ancestor(destination)
        {
            return Err(StorageError::InvalidRecording(
                "recording directories must be regular non-reparse directories".into(),
            ));
        }
        let source_parent = std::fs::canonicalize(source_parent_path)?;
        let destination_parent = std::fs::canonicalize(destination_parent_path)?;
        if source_parent != destination_parent {
            return Err(StorageError::InvalidRecording(
                "recordings may only be renamed within their existing directory".into(),
            ));
        }
        std::fs::rename(source, destination)?;
        let updated = self.connection.execute(
            "UPDATE recordings SET path = ?2 WHERE id = ?1",
            params![id, new_path],
        );
        match updated {
            Ok(1) => Ok(true),
            Ok(_) => {
                let _ = std::fs::rename(destination, source);
                Ok(false)
            }
            Err(error) => {
                let _ = std::fs::rename(destination, source);
                Err(StorageError::Sql(error))
            }
        }
    }

    pub fn update_recording_metadata(
        &self,
        id: &str,
        title: Option<&str>,
        artist: Option<&str>,
        comment: Option<&str>,
    ) -> Result<bool, StorageError> {
        validate_recording_id(id)?;
        for value in [title, artist, comment].into_iter().flatten() {
            if value.chars().count() > 256 || value.chars().any(|character| character.is_control())
            {
                return Err(StorageError::InvalidRecording("invalid metadata".into()));
            }
        }
        Ok(self.connection.execute(
            "UPDATE recordings SET title = ?2, artist = ?3, comment = ?4 WHERE id = ?1",
            params![id, title, artist, comment],
        )? == 1)
    }

    /// Folder for plugin state files, next to the database (created on
    /// demand). `None` for an in-memory store.
    pub fn plugin_state_directory(&self) -> Option<std::path::PathBuf> {
        let directory = self.database_path.as_ref()?.parent()?.join("plugin-states");
        std::fs::create_dir_all(&directory).ok()?;
        Some(directory)
    }

    pub fn save_plugin_state(&self, state: &PluginStateRecord) -> Result<(), StorageError> {
        validate_plugin_state_record(state)?;
        self.connection.execute(
            "INSERT INTO plugin_states
             (id, plugin_id, plugin_sha256, version, path, state_sha256, size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET plugin_id=excluded.plugin_id,
               plugin_sha256=excluded.plugin_sha256, version=excluded.version,
               path=excluded.path, state_sha256=excluded.state_sha256,
               size_bytes=excluded.size_bytes",
            params![
                state.id,
                state.plugin_id,
                state.plugin_sha256,
                i64::from(state.version),
                state.path,
                state.state_sha256,
                state.size_bytes as i64,
            ],
        )?;
        Ok(())
    }

    pub fn list_plugin_states(
        &self,
        plugin_id: Option<&str>,
    ) -> Result<Vec<PluginStateRecord>, StorageError> {
        if let Some(plugin_id) = plugin_id {
            validate_plugin_id(plugin_id)?;
        }
        let mut statement = self.connection.prepare(
            "SELECT id, plugin_id, plugin_sha256, version, path, state_sha256, size_bytes
             FROM plugin_states
             WHERE (?1 IS NULL OR plugin_id = ?1)
             ORDER BY id ASC
             LIMIT ?2",
        )?;
        let records = statement
            .query_map(
                params![plugin_id, (MAX_PLUGIN_STATE_LIST_ITEMS + 1) as i64],
                |row| {
                    Ok(PluginStateRecord {
                        id: row.get(0)?,
                        plugin_id: row.get(1)?,
                        plugin_sha256: row.get(2)?,
                        version: row_u32(row, 3)?,
                        path: row.get(4)?,
                        state_sha256: row.get(5)?,
                        size_bytes: row_u64(row, 6)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if records.len() > MAX_PLUGIN_STATE_LIST_ITEMS {
            return Err(StorageError::InvalidPluginState(
                "plugin state list exceeds 500 items; use bounded state inventory".into(),
            ));
        }
        for record in &records {
            validate_plugin_state_record(record)?;
        }
        Ok(records)
    }

    /// Record the latest captured state of a plugin node, returning the state
    /// it replaces. Play restores this state before the node's own `stateId`.
    pub fn set_plugin_node_state(
        &self,
        session_id: &str,
        node_id: &str,
        state_id: &str,
    ) -> Result<Option<String>, StorageError> {
        for value in [session_id, node_id, state_id] {
            if value.is_empty() || value.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
                return Err(StorageError::InvalidPluginState(
                    "invalid plugin node state key".into(),
                ));
            }
        }
        let previous = self.plugin_node_state(session_id, node_id)?;
        self.connection.execute(
            "INSERT INTO plugin_node_states (session_id, node_id, state_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, node_id) DO UPDATE SET state_id = excluded.state_id",
            params![session_id, node_id, state_id],
        )?;
        Ok(previous.filter(|previous| previous != state_id))
    }

    /// Forget a plugin node's latest captured state, so the next Play does not
    /// restore it. The state asset itself is kept. Returns the forgotten ID.
    pub fn clear_plugin_node_state(
        &self,
        session_id: &str,
        node_id: &str,
    ) -> Result<Option<String>, StorageError> {
        let previous = self.plugin_node_state(session_id, node_id)?;
        self.connection.execute(
            "DELETE FROM plugin_node_states WHERE session_id = ?1 AND node_id = ?2",
            params![session_id, node_id],
        )?;
        Ok(previous)
    }

    /// The latest captured state of a plugin node, if any.
    pub fn plugin_node_state(
        &self,
        session_id: &str,
        node_id: &str,
    ) -> Result<Option<String>, StorageError> {
        Ok(self
            .connection
            .query_row(
                "SELECT state_id FROM plugin_node_states WHERE session_id = ?1 AND node_id = ?2",
                params![session_id, node_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Latest captured plugin states of every node in a session.
    pub fn plugin_node_states(
        &self,
        session_id: &str,
    ) -> Result<Vec<(String, String)>, StorageError> {
        let mut statement = self
            .connection
            .prepare("SELECT node_id, state_id FROM plugin_node_states WHERE session_id = ?1 ORDER BY node_id LIMIT 1000")?;
        let rows = statement
            .query_map(params![session_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Whether any plugin node still records this state as its latest.
    pub fn plugin_node_state_in_use(&self, state_id: &str) -> Result<bool, StorageError> {
        Ok(self
            .connection
            .query_row(
                "SELECT 1 FROM plugin_node_states WHERE state_id = ?1 LIMIT 1",
                params![state_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// Removes only state metadata; the asset file remains untouched.
    pub fn remove_plugin_state(&self, id: &str) -> Result<bool, StorageError> {
        if id.is_empty() || id.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
            return Err(StorageError::InvalidPluginState(
                "invalid plugin state ID".into(),
            ));
        }
        Ok(self
            .connection
            .execute("DELETE FROM plugin_states WHERE id = ?1", params![id])?
            == 1)
    }

    pub fn load_history(&self, id: &EntityId, limit: usize) -> Result<Vec<Session>, StorageError> {
        self.load_history_before(id, None, limit)
    }

    pub fn load_history_before(
        &self,
        id: &EntityId,
        before_revision: Option<u64>,
        limit: usize,
    ) -> Result<Vec<Session>, StorageError> {
        validate_session_id(id)?;
        if !(1..=MAX_SESSION_HISTORY_ITEMS).contains(&limit) {
            return Err(StorageError::InvalidSession(
                "session history limit must be between 1 and 101".into(),
            ));
        }
        let before_revision = before_revision
            .map(|revision| {
                i64::try_from(revision).map_err(|_| {
                    StorageError::InvalidSession("session revision cursor is too large".into())
                })
            })
            .transpose()?;
        let mut statement = if before_revision.is_some() {
            self.connection.prepare(
                "SELECT session_id, revision, document FROM session_history WHERE session_id = ?1 AND revision < ?2
                 ORDER BY revision DESC LIMIT ?3",
            )?
        } else {
            self.connection.prepare(
                "SELECT session_id, revision, document FROM session_history WHERE session_id = ?1
                 ORDER BY revision DESC LIMIT ?2",
            )?
        };
        let documents: Vec<(String, i64, String)> = if let Some(before_revision) = before_revision {
            statement
                .query_map(params![id.as_str(), before_revision, limit as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
        } else {
            statement
                .query_map(params![id.as_str(), limit as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
        };
        documents
            .into_iter()
            .map(|(stored_id, stored_revision, document)| {
                let session = Self::deserialize_validated_session(&document)?;
                Self::validate_stored_session_identity(&stored_id, &session)?;
                Self::validate_stored_session_revision(stored_revision, &session)?;
                Ok(session)
            })
            .collect()
    }

    pub fn load_session(&self, id: &EntityId) -> Result<Option<Session>, StorageError> {
        validate_session_id(id)?;
        let row: Option<(String, i64, String)> = self
            .connection
            .query_row(
                "SELECT id, revision, document FROM sessions WHERE id = ?1",
                params![id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(stored_id, stored_revision, document)| {
            let session = Self::deserialize_validated_session(&document)?;
            Self::validate_stored_session_identity(&stored_id, &session)?;
            Self::validate_stored_session_revision(stored_revision, &session)?;
            Ok(session)
        })
        .transpose()
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<Session>, StorageError> {
        self.list_sessions_after(None, limit)
    }

    /// Isolate invalid graph documents without weakening strict single-row
    /// reads or treating database I/O failures as an empty successful setup.
    /// Original rows remain untouched for export, repair or deliberate delete.
    pub fn session_inventory(&self) -> Result<SessionInventory, StorageError> {
        let mut statement = self
            .connection
            .prepare("SELECT id FROM sessions ORDER BY id LIMIT ?1")?;
        let ids = statement
            .query_map(
                [audiorouter_domain::MAX_SESSIONS_GLOBAL as i64 + 1],
                |row| row.get::<_, String>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if ids.len() > audiorouter_domain::MAX_SESSIONS_GLOBAL {
            return Err(StorageError::InvalidSession(
                "stored session inventory exceeds the global limit".into(),
            ));
        }
        let mut inventory = SessionInventory {
            sessions: Vec::new(),
            quarantined: Vec::new(),
        };
        for id in ids {
            match self.load_session(&EntityId::new(&id)) {
                Ok(Some(session)) => inventory.sessions.push(session),
                Ok(None) => {}
                Err(
                    StorageError::InvalidSession(_)
                    | StorageError::Json(_)
                    | StorageError::DocumentTooLarge { .. },
                ) => {
                    inventory.quarantined.push(QuarantinedSession { session_id: id,
                        reason: "This saved session cannot be read by this version of AudioRouter. Its original data has been kept.".into() });
                }
                Err(error) => return Err(error),
            }
        }
        Ok(inventory)
    }

    /// History is advisory recovery data. Skip only invalid documents; an
    /// unreadable database still fails. The validated current row is loaded
    /// independently, so a damaged history tail cannot replace that graph.
    pub fn load_usable_history(&self, id: &EntityId) -> Result<Vec<Session>, StorageError> {
        validate_session_id(id)?;
        let mut statement = self.connection.prepare(
            "SELECT revision, document FROM session_history WHERE session_id = ?1 ORDER BY revision DESC LIMIT ?2")?;
        let rows = statement
            .query_map(
                params![id.as_str(), MAX_SESSION_HISTORY_ITEMS as i64],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut history = Vec::new();
        for (revision, document) in rows {
            let validated = (|| {
                let session = Self::deserialize_validated_session(&document)?;
                Self::validate_stored_session_identity(id.as_str(), &session)?;
                Self::validate_stored_session_revision(revision, &session)?;
                Ok::<_, StorageError>(session)
            })();
            match validated {
                Ok(session) => history.push(session),
                Err(
                    StorageError::InvalidSession(_)
                    | StorageError::Json(_)
                    | StorageError::DocumentTooLarge { .. },
                ) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(history)
    }

    pub fn count_sessions(&self) -> Result<usize, StorageError> {
        let count = self
            .connection
            .query_row("SELECT COUNT(*) FROM sessions", [], |row| {
                row.get::<_, i64>(0)
            })?;
        checked_sqlite_count(count, "sessions")
    }

    pub fn list_sessions_after(
        &self,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Session>, StorageError> {
        if !(1..=MAX_SESSION_LIST_ITEMS).contains(&limit) {
            return Err(StorageError::InvalidSession(
                "session list limit must be between 1 and 500".into(),
            ));
        }
        if let Some(cursor) = cursor {
            if cursor.is_empty() || cursor.len() > audiorouter_domain::MAX_ENTITY_ID_BYTES {
                return Err(StorageError::InvalidSession(
                    "invalid session cursor".into(),
                ));
            }
        }
        let mut statement = if cursor.is_some() {
            self.connection.prepare(
                "SELECT id, revision, document FROM sessions WHERE id > ?1 ORDER BY id ASC LIMIT ?2",
            )?
        } else {
            self.connection
                .prepare("SELECT id, revision, document FROM sessions ORDER BY id ASC LIMIT ?1")?
        };
        let documents: Vec<(String, i64, String)> = if let Some(cursor) = cursor {
            statement
                .query_map(params![cursor, limit as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
        } else {
            statement
                .query_map(params![limit as i64], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<Result<_, _>>()?
        };
        documents
            .into_iter()
            .map(|(stored_id, stored_revision, document)| {
                let session = Self::deserialize_validated_session(&document)?;
                Self::validate_stored_session_identity(&stored_id, &session)?;
                Self::validate_stored_session_revision(stored_revision, &session)?;
                Ok(session)
            })
            .collect()
    }

    pub fn export_session(&self, id: &EntityId) -> Result<Option<String>, StorageError> {
        validate_session_id(id)?;
        self.load_session(id)?
            .map(|session| serde_json::to_string(&session).map_err(StorageError::Json))
            .transpose()
    }

    /// Explicit recovery export: return the stored text without parsing or
    /// rewriting it. This never admits the document to an executable graph.
    pub fn export_raw_session(&self, id: &EntityId) -> Result<Option<String>, StorageError> {
        validate_session_id(id)?;
        let document: Option<String> = self
            .connection
            .query_row(
                "SELECT document FROM sessions WHERE id = ?1",
                [id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(document) = &document {
            if document.len() > MAX_SESSION_DOCUMENT_BYTES {
                return Err(StorageError::DocumentTooLarge {
                    bytes: document.len(),
                    maximum: MAX_SESSION_DOCUMENT_BYTES,
                });
            }
        }
        Ok(document)
    }

    /// Export a stopped session document as a v1 `.audiorouter` ZIP bundle.
    /// The destination must be an absolute, new regular file; this method
    /// never overwrites a file or follows a destination symbolic link.
    pub fn export_bundle(
        &self,
        id: &EntityId,
        destination: impl AsRef<std::path::Path>,
    ) -> Result<(), StorageError> {
        validate_session_id(id)?;
        let destination = destination.as_ref();
        validate_bundle_destination(destination)?;
        self.prepare_bundle_export(id)?.write(destination)
    }

    /// The database part of [`Storage::export_bundle`]: read the session and
    /// the imported audio it references. Reading plugin state files, hashing
    /// and writing the ZIP are left to [`PreparedBundleExport::write`], which
    /// needs no connection, so a caller can run it on another thread.
    pub fn prepare_bundle_export(
        &self,
        id: &EntityId,
    ) -> Result<PreparedBundleExport, StorageError> {
        validate_session_id(id)?;
        let document = self
            .export_session(id)?
            .ok_or_else(|| StorageError::InvalidBundle("session not found".into()))?;
        let mut exported_session: Session = serde_json::from_str(&document)?;
        // A plugin's latest captured state (editor close, Save state, Stop)
        // is what the user last heard, so the file carries that one.
        let mut latest_applied = false;
        for (node_id, state_id) in self.plugin_node_states(id.as_str())? {
            if let Some(node) = exported_session.nodes.iter_mut().find(|node| {
                node.id.as_str() == node_id
                    && matches!(
                        node.kind,
                        audiorouter_domain::NodeKind::Plugin
                            | audiorouter_domain::NodeKind::Instrument
                    )
            }) {
                node.parameters
                    .insert("stateId".into(), serde_json::Value::String(state_id));
                latest_applied = true;
            }
        }
        let document = if latest_applied {
            serde_json::to_string(&exported_session)?
        } else {
            document
        };
        // Carry what the nodes reference so the file restores the session on
        // another computer: imported audio (Audio File, FIR Filter) and saved
        // plugin states. A missing asset is left out; the import reports it.
        let mut files = Vec::new();
        let mut media = Vec::new();
        let mut state_ids: Vec<&str> = Vec::new();
        let safe_id = |id: &str| {
            !id.is_empty()
                && id.len() <= audiorouter_domain::MAX_ENTITY_ID_BYTES
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
                && !id.starts_with('.')
        };
        let state_records = self.list_plugin_states(None)?;
        for node in &exported_session.nodes {
            for id in node.audio_media_ids() {
                if safe_id(id) && !media.iter().any(|entry: &BundleMedia| entry.id == id) {
                    if let Some((file_name, format, bytes)) = self.load_audio_media(id)? {
                        let path = format!("media/{id}");
                        files.push(PendingBundleFile::Bytes(path.clone(), bytes));
                        media.push(BundleMedia {
                            id: id.into(),
                            file_name,
                            format,
                            path,
                        });
                    }
                }
            }
            if let Some(id) = node
                .parameters
                .get("stateId")
                .and_then(|value| value.as_str())
            {
                if safe_id(id) && !state_ids.contains(&id) {
                    if let Some(record) = state_records.iter().find(|record| record.id == id) {
                        state_ids.push(id);
                        files.push(PendingBundleFile::PluginState {
                            source: std::path::PathBuf::from(&record.path),
                            entry: BundlePluginState {
                                id: id.into(),
                                plugin_id: record.plugin_id.clone(),
                                plugin_sha256: record.plugin_sha256.clone(),
                                version: record.version,
                                state_sha256: record.state_sha256.clone(),
                                path: format!("plugin-states/{id}.bin"),
                            },
                        });
                    }
                }
            }
        }
        let required_node_types = node_registry()
            .iter()
            .filter(|spec| {
                exported_session
                    .nodes
                    .iter()
                    .any(|node| node.kind.type_name() == spec.kind.type_name())
            })
            .map(|spec| RequiredNodeType {
                type_name: spec.kind.type_name().into(),
                version: spec.version,
            })
            .collect();
        Ok(PreparedBundleExport {
            document,
            files,
            media,
            required_node_types,
        })
    }

    /// Validate and persist an imported session document. Validation happens
    /// before `save_session`, so rejected documents cannot create a row/history.
    pub fn import_session(&self, document: &str) -> Result<Session, StorageError> {
        if document.len() > MAX_SESSION_DOCUMENT_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: document.len(),
                maximum: MAX_SESSION_DOCUMENT_BYTES,
            });
        }
        let session: Session = serde_json::from_str(document)?;
        validate_session(&session)
            .map_err(|errors| StorageError::InvalidSession(format_validation_errors(&errors)))?;
        self.save_session(&session)?;
        Ok(session)
    }

    /// Safely stage and import a `.audiorouter` ZIP bundle. The staging root
    /// is caller-owned and must already exist; this method never writes
    /// anywhere else and never overwrites an existing staged file.
    pub fn import_bundle(
        &self,
        bundle: impl AsRef<std::path::Path>,
        staging_root: impl AsRef<std::path::Path>,
    ) -> Result<Session, StorageError> {
        let bundle = bundle.as_ref();
        let staging_root = staging_root.as_ref();
        if !bundle.is_absolute() || !staging_root.is_absolute() {
            return Err(StorageError::InvalidBundle(
                "bundle and staging paths must be absolute".into(),
            ));
        }
        if !bundle.is_file()
            || is_reparse_point(&std::fs::symlink_metadata(bundle)?)
            || path_has_reparse_ancestor(bundle)
        {
            return Err(StorageError::InvalidBundle(
                "bundle must be a regular non-symlink file".into(),
            ));
        }
        if !staging_root.is_dir()
            || is_reparse_point(&std::fs::symlink_metadata(staging_root)?)
            || path_has_reparse_ancestor(staging_root)
        {
            return Err(StorageError::InvalidBundle(
                "staging root must be an existing non-symlink directory".into(),
            ));
        }
        let compressed = std::fs::metadata(bundle)?.len();
        if compressed > MAX_BUNDLE_COMPRESSED_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: compressed as usize,
                maximum: MAX_BUNDLE_COMPRESSED_BYTES as usize,
            });
        }
        let file = File::open(bundle)?;
        let mut archive = ZipArchive::new(file)
            .map_err(|error| StorageError::InvalidBundle(format!("invalid ZIP: {error}")))?;
        if archive.len() > MAX_BUNDLE_ENTRIES {
            return Err(StorageError::InvalidBundle(
                "too many bundle entries".into(),
            ));
        }
        let staging = staging_root.join(format!(
            "audiorouter-import-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| StorageError::InvalidBundle(error.to_string()))?
                .as_nanos()
        ));
        std::fs::create_dir(&staging)?;
        let result = Self::stage_bundle(&mut archive, &staging).and_then(|manifest| {
            let graph = std::fs::read_to_string(staging.join(&manifest.graph_path))?;
            self.import_session(&graph)
        });
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&staging);
        }
        result
    }

    /// Read a session file (`.audiorouter` bundle) for import: stage and
    /// verify it like `import_bundle`, restore the imported audio and plugin
    /// states it carries (existing ones with the same ID are kept), and return
    /// the validated session *without saving it*. The caller chooses a free
    /// session ID and persists it. The staging copy is removed afterwards.
    pub fn read_session_bundle(
        &self,
        bundle: impl AsRef<std::path::Path>,
        staging_root: impl AsRef<std::path::Path>,
    ) -> Result<(Session, BundleImportReport), StorageError> {
        let staged = Self::stage_session_bundle(bundle, staging_root)?;
        self.restore_session_bundle(staged)
    }

    /// The file part of [`Storage::read_session_bundle`]: check, unpack and
    /// hash-verify the bundle, validate its session and read the assets it
    /// carries into memory. It needs no connection, so a caller can run it on
    /// another thread; [`Storage::restore_session_bundle`] then applies it.
    /// The staging copy is removed before this returns.
    pub fn stage_session_bundle(
        bundle: impl AsRef<std::path::Path>,
        staging_root: impl AsRef<std::path::Path>,
    ) -> Result<StagedSessionBundle, StorageError> {
        let bundle = bundle.as_ref();
        let staging_root = staging_root.as_ref();
        if !bundle.is_absolute() || !staging_root.is_absolute() {
            return Err(StorageError::InvalidBundle(
                "bundle and staging paths must be absolute".into(),
            ));
        }
        if !bundle.is_file()
            || is_reparse_point(&std::fs::symlink_metadata(bundle)?)
            || path_has_reparse_ancestor(bundle)
        {
            return Err(StorageError::InvalidBundle(
                "bundle must be a regular non-symlink file".into(),
            ));
        }
        std::fs::create_dir_all(staging_root)?;
        if is_reparse_point(&std::fs::symlink_metadata(staging_root)?)
            || path_has_reparse_ancestor(staging_root)
        {
            return Err(StorageError::InvalidBundle(
                "staging root must be a non-symlink directory".into(),
            ));
        }
        let compressed = std::fs::metadata(bundle)?.len();
        if compressed > MAX_BUNDLE_COMPRESSED_BYTES {
            return Err(StorageError::DocumentTooLarge {
                bytes: compressed as usize,
                maximum: MAX_BUNDLE_COMPRESSED_BYTES as usize,
            });
        }
        let mut archive = ZipArchive::new(File::open(bundle)?)
            .map_err(|error| StorageError::InvalidBundle(format!("invalid ZIP: {error}")))?;
        if archive.len() > MAX_BUNDLE_ENTRIES {
            return Err(StorageError::InvalidBundle(
                "too many bundle entries".into(),
            ));
        }
        let staging = staging_root.join(format!(
            "audiorouter-import-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|error| StorageError::InvalidBundle(error.to_string()))?
                .as_nanos()
        ));
        std::fs::create_dir(&staging)?;
        let result = (|| -> Result<StagedSessionBundle, StorageError> {
            let manifest = Self::stage_bundle(&mut archive, &staging)?;
            let graph = std::fs::read_to_string(staging.join(&manifest.graph_path))?;
            if graph.len() > MAX_SESSION_DOCUMENT_BYTES {
                return Err(StorageError::DocumentTooLarge {
                    bytes: graph.len(),
                    maximum: MAX_SESSION_DOCUMENT_BYTES,
                });
            }
            let session: Session = serde_json::from_str(&graph)?;
            validate_session(&session).map_err(|errors| {
                StorageError::InvalidSession(format_validation_errors(&errors))
            })?;
            let listed = |path: &str| manifest.assets.iter().any(|asset| asset.path() == path);
            let mut media = Vec::with_capacity(manifest.media.len());
            for entry in manifest.media {
                if !listed(&entry.path) {
                    return Err(StorageError::InvalidBundle(format!(
                        "unlisted media: {}",
                        entry.path
                    )));
                }
                let bytes = std::fs::read(staging.join(&entry.path))?;
                media.push((entry, bytes));
            }
            let mut plugin_states = Vec::with_capacity(manifest.plugin_states.len());
            for entry in manifest.plugin_states {
                if !listed(&entry.path) {
                    return Err(StorageError::InvalidBundle(format!(
                        "unlisted plugin state: {}",
                        entry.path
                    )));
                }
                let bytes = std::fs::read(staging.join(&entry.path))?;
                plugin_states.push((entry, bytes));
            }
            Ok(StagedSessionBundle {
                session,
                media,
                plugin_states,
            })
        })();
        let _ = std::fs::remove_dir_all(&staging);
        result
    }

    /// The database part of [`Storage::read_session_bundle`]: restore the
    /// staged audio and plugin states that are not here yet, and count the
    /// assets the session references but neither the file nor this database
    /// holds. Returns the session unsaved.
    pub fn restore_session_bundle(
        &self,
        staged: StagedSessionBundle,
    ) -> Result<(Session, BundleImportReport), StorageError> {
        let StagedSessionBundle {
            session,
            media,
            plugin_states,
        } = staged;
        let mut report = BundleImportReport::default();
        for (entry, bytes) in &media {
            if self.load_audio_media(&entry.id)?.is_none() {
                self.store_audio_media(&entry.id, &entry.file_name, &entry.format, bytes, None)?;
                report.media_restored += 1;
            }
        }
        let existing_states = self.list_plugin_states(None)?;
        for (state, bytes) in &plugin_states {
            if existing_states.iter().any(|record| record.id == state.id) {
                continue;
            }
            let Some(directory) = self.plugin_state_directory() else {
                report.missing_assets += 1;
                continue;
            };
            let safe_name = !state.id.starts_with('.')
                && state
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
            let destination = directory.join(format!("{}.bin", state.id));
            if !safe_name || !destination.starts_with(&directory) {
                return Err(StorageError::InvalidBundle(
                    "plugin state escapes its directory".into(),
                ));
            }
            {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&destination)?;
                file.write_all(bytes)?;
            }
            self.save_plugin_state(&PluginStateRecord {
                id: state.id.clone(),
                plugin_id: state.plugin_id.clone(),
                plugin_sha256: state.plugin_sha256.clone(),
                version: state.version,
                path: destination.to_string_lossy().into_owned(),
                state_sha256: state.state_sha256.clone(),
                size_bytes: bytes.len() as u64,
            })?;
            report.plugin_states_restored += 1;
        }
        let missing_media = session
            .audio_media_ids()
            .into_iter()
            .filter(|id| {
                !media.iter().any(|(entry, _)| entry.id == *id)
                    && self.load_audio_media(id).ok().flatten().is_none()
            })
            .count();
        let referenced = session
            .nodes
            .iter()
            .filter(|node| {
                node.parameters
                    .get("stateId")
                    .and_then(|value| value.as_str())
                    .is_some_and(|id| {
                        !plugin_states.iter().any(|(state, _)| state.id == id)
                            && !existing_states.iter().any(|record| record.id == id)
                    })
            })
            .count();
        report.missing_assets += missing_media + referenced;
        Ok((session, report))
    }

    fn stage_bundle(
        archive: &mut ZipArchive<File>,
        staging: &std::path::Path,
    ) -> Result<BundleManifest, StorageError> {
        let mut paths = HashSet::new();
        let mut hashes = std::collections::HashMap::new();
        let mut expanded = 0u64;
        let mut manifest = None;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| {
                StorageError::InvalidBundle(format!("cannot read ZIP entry: {error}"))
            })?;
            let name = entry
                .name()
                .map_err(|error| {
                    StorageError::InvalidBundle(format!("unreadable ZIP entry name: {error}"))
                })?
                .replace('\\', "/");
            let path = std::path::Path::new(&name);
            if name.is_empty()
                || name.starts_with('/')
                || name.contains(':')
                || path
                    .components()
                    .any(|component| matches!(component, std::path::Component::ParentDir))
            {
                return Err(StorageError::InvalidBundle(format!(
                    "unsafe archive path: {name}"
                )));
            }
            if !paths.insert(name.clone()) {
                return Err(StorageError::InvalidBundle(format!(
                    "duplicate archive path: {name}"
                )));
            }
            if entry.is_dir() {
                continue;
            }
            if entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            {
                return Err(StorageError::InvalidBundle(format!(
                    "symbolic links are not allowed: {name}"
                )));
            }
            if is_executable_name(&name) {
                return Err(StorageError::InvalidBundle(format!(
                    "executable content is not allowed: {name}"
                )));
            }
            let declared_size = entry.size();
            let entry_limit = if name == "manifest.json" {
                MAX_SESSION_DOCUMENT_BYTES as u64
            } else if name.starts_with("media/") {
                MAX_AUDIO_MEDIA_BYTES as u64
            } else {
                MAX_BUNDLE_ASSET_BYTES
            };
            if declared_size > entry_limit {
                return Err(StorageError::DocumentTooLarge {
                    bytes: declared_size as usize,
                    maximum: entry_limit as usize,
                });
            }
            let mut bytes = Vec::with_capacity(declared_size.min(1024 * 1024) as usize);
            let actual_size = (&mut entry).take(entry_limit + 1).read_to_end(&mut bytes)? as u64;
            if actual_size > entry_limit {
                return Err(StorageError::DocumentTooLarge {
                    bytes: actual_size as usize,
                    maximum: entry_limit as usize,
                });
            }
            expanded = expanded.checked_add(actual_size).ok_or_else(|| {
                StorageError::InvalidBundle("bundle expanded size overflow".into())
            })?;
            if expanded > MAX_BUNDLE_EXPANDED_BYTES {
                return Err(StorageError::DocumentTooLarge {
                    bytes: expanded as usize,
                    maximum: MAX_BUNDLE_EXPANDED_BYTES as usize,
                });
            }
            let output = staging.join(path);
            if !output.starts_with(staging) || path_has_reparse_ancestor(&output) {
                return Err(StorageError::InvalidBundle("staging escape".into()));
            }
            if let Some(parent) = output.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut target = std::fs::OpenOptions::new();
            target.write(true).create_new(true);
            use std::io::Write;
            let mut target = target.open(&output)?;
            target.write_all(&bytes)?;
            let hash = Sha256::digest(&bytes);
            hashes.insert(name.clone(), (actual_size, lower_hex(&hash)));
            if name == "manifest.json" {
                manifest = Some(serde_json::from_slice::<BundleManifest>(&bytes)?);
            }
        }
        let manifest = manifest
            .ok_or_else(|| StorageError::InvalidBundle("manifest.json is required".into()))?;
        if manifest.format != "audiorouter.session" || manifest.schema_version != 1 {
            return Err(StorageError::InvalidBundle(
                "unsupported bundle manifest".into(),
            ));
        }
        let registry = node_registry();
        for required in &manifest.required_node_types {
            let supported = registry
                .iter()
                .find(|spec| spec.kind.type_name() == required.type_name);
            if supported.is_none_or(|spec| spec.version != required.version) {
                return Err(StorageError::InvalidBundle(format!(
                    "unsupported required node type: {} v{}",
                    required.type_name, required.version
                )));
            }
        }
        for asset in &manifest.assets {
            let path = asset.path();
            if !paths.contains(path)
                || path.starts_with('/')
                || path.contains(':')
                || path.contains("..")
            {
                return Err(StorageError::InvalidBundle(format!(
                    "manifest references unsafe or missing path: {path}"
                )));
            }
            let (expected_hash, expected_size) = asset.metadata();
            let (actual_size, actual_hash) = hashes.get(path).ok_or_else(|| {
                StorageError::InvalidBundle(format!("manifest asset is not a file: {path}"))
            })?;
            if expected_size.is_some_and(|size| size != *actual_size) {
                return Err(StorageError::InvalidBundle(format!(
                    "asset size mismatch: {path}"
                )));
            }
            if let Some(expected_hash) = expected_hash {
                if expected_hash.len() != 64
                    || !expected_hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                    || !expected_hash.eq_ignore_ascii_case(actual_hash)
                {
                    return Err(StorageError::InvalidBundle(format!(
                        "asset hash mismatch: {path}"
                    )));
                }
            }
        }
        if !paths.contains(&manifest.graph_path)
            || manifest.graph_path.starts_with('/')
            || manifest.graph_path.contains(':')
            || manifest.graph_path.contains("..")
        {
            return Err(StorageError::InvalidBundle(format!(
                "manifest references unsafe or missing path: {}",
                manifest.graph_path
            )));
        }
        Ok(manifest)
    }

    pub fn journal_result(&self, key: &str) -> Result<Option<String>, StorageError> {
        validate_idempotency_key(key)?;
        let row: Option<(String, String, i64)> = self
            .connection
            .query_row(
                "SELECT operation, result, committed_revision
                 FROM operation_journal WHERE idempotency_key = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(operation, result, revision)| {
            validate_journal_fields(&operation, &result, revision).map(|_| result)
        })
        .transpose()
    }

    pub fn operation_status(
        &self,
        operation_id: &str,
    ) -> Result<Option<(String, String, u64, String)>, StorageError> {
        validate_idempotency_key(operation_id)?;
        let row: Option<(String, String, i64, String)> = self
            .connection
            .query_row(
                "SELECT operation, result, committed_revision, created_at
                 FROM operation_journal WHERE idempotency_key = ?1",
                params![operation_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)?, row.get(3)?)),
            )
            .optional()?;
        row.map(|(operation, result, revision, created_at)| {
            let revision = validate_journal_fields(&operation, &result, revision)?;
            Ok((operation, result, revision, created_at))
        })
        .transpose()
    }

    pub fn save_client_enrollment(&self, client_id: &str, role: &str) -> Result<(), StorageError> {
        validate_client_id(client_id)?;
        validate_client_role(role)?;
        let transaction = self.write_transaction()?;
        Self::write_client_enrollment(
            &transaction,
            client_id,
            role,
            EnrollmentExpectation::Unconditional,
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn write_client_enrollment(
        connection: &Connection,
        client_id: &str,
        role: &str,
        expected: EnrollmentExpectation<'_>,
    ) -> Result<(), StorageError> {
        let existing: Option<Option<String>> = connection
            .query_row(
                "SELECT generation FROM client_enrollments
             LEFT JOIN client_enrollment_generations USING (client_id) WHERE client_id = ?1",
                params![client_id],
                |row| row.get(0),
            )
            .optional()?;
        let matches = match expected {
            EnrollmentExpectation::Unconditional => true,
            EnrollmentExpectation::Absent => existing.is_none(),
            EnrollmentExpectation::Version(version) => {
                existing.as_ref().and_then(|value| value.as_deref()) == Some(version)
            }
        };
        if !matches {
            return Err(StorageError::EnrollmentVersionConflict);
        }
        if existing.is_none() {
            let count: usize =
                connection.query_row("SELECT COUNT(*) FROM client_enrollments", [], |row| {
                    row.get(0)
                })?;
            if count >= MAX_CLIENT_ENROLLMENTS {
                return Err(StorageError::InvalidEnrollment(
                    "client enrollment limit reached".into(),
                ));
            }
        }
        connection.execute(
            "INSERT INTO client_enrollments(client_id, role, revoked, revoked_at)
             VALUES (?1, ?2, 0, NULL)
             ON CONFLICT(client_id) DO UPDATE SET role=excluded.role, revoked=0, revoked_at=NULL",
            params![client_id, role],
        )?;
        Ok(())
    }

    pub fn revoke_client_enrollment(&self, client_id: &str) -> Result<bool, StorageError> {
        validate_client_id(client_id)?;
        let transaction = self.write_transaction()?;
        let changed = Self::write_client_revocation(&transaction, client_id)?;
        transaction.commit()?;
        Ok(changed)
    }

    fn write_client_revocation(
        connection: &Connection,
        client_id: &str,
    ) -> Result<bool, StorageError> {
        let changed = connection.execute(
            "UPDATE client_enrollments SET revoked=1, revoked_at=CURRENT_TIMESTAMP
             WHERE client_id = ?1 AND revoked = 0",
            params![client_id],
        )? == 1;
        // Clear an old opt-in even if the client was already revoked.
        Self::write_client_recording_allowed(connection, client_id, false)?;
        Ok(changed)
    }

    /// Apply a permissions submission and record its reply under one write lock.
    /// A replay is checked before the precondition and never repeats the write.
    pub fn authorize_client_enrollment(
        &self,
        client_id: &str,
        role: &str,
        allow_recording: bool,
        expected: EnrollmentExpectation<'_>,
        key: &str,
        request_hash: &str,
    ) -> Result<(serde_json::Value, bool), StorageError> {
        validate_client_role(role)?;
        if let EnrollmentExpectation::Version(version) = expected {
            if version.is_empty() || version.len() > MAX_ENROLLMENT_VERSION_BYTES {
                return Err(StorageError::InvalidEnrollment(
                    "invalid enrollment version".into(),
                ));
            }
        }
        self.commit_client_permission(client_id, key, request_hash, "clients.authorize", |connection| {
            Self::write_client_enrollment(connection, client_id, role, expected)?;
            Self::write_client_recording_allowed(connection, client_id, allow_recording)?;
            Ok((serde_json::json!({"clientId": client_id, "role": role, "revoked": false, "allowRecording": allow_recording}), 0))
        })
    }

    pub fn revoke_client_enrollment_once(
        &self,
        client_id: &str,
        key: &str,
        request_hash: &str,
    ) -> Result<(serde_json::Value, bool), StorageError> {
        self.commit_client_permission(
            client_id,
            key,
            request_hash,
            "clients.revoke",
            |connection| {
                let changed = Self::write_client_revocation(connection, client_id)?;
                let reserve = if changed { REVOKE_JOURNAL_RESERVE } else { 0 };
                Ok((
                    serde_json::json!({"clientId": client_id, "revoked": true, "changed": changed}),
                    reserve,
                ))
            },
        )
    }

    /// The boolean indicates a fresh commit rather than an idempotent replay.
    fn commit_client_permission(
        &self,
        client_id: &str,
        key: &str,
        request_hash: &str,
        operation: &str,
        write: impl FnOnce(&Connection) -> Result<(serde_json::Value, usize), StorageError>,
    ) -> Result<(serde_json::Value, bool), StorageError> {
        validate_client_id(client_id)?;
        validate_idempotency_key(key)?;
        validate_request_hash(request_hash)?;
        let transaction = self.write_transaction()?;
        Self::delete_expired_journal(&transaction)?;
        if let Some(result) = Self::query_journal_result_checked(&transaction, key, request_hash)? {
            return Ok((serde_json::from_str(&result)?, false));
        }
        let (result, reserve) = write(&transaction)?;
        Self::check_journal_capacity(&transaction, key, journal_capacity() + reserve)?;
        let encoded = serde_json::to_string(&result)?;
        validate_journal_fields(operation, &encoded, 0)?;
        transaction.execute(
            "INSERT INTO operation_journal(idempotency_key, operation, result, committed_revision, request_hash)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![key, operation, encoded, request_hash],
        )?;
        transaction.commit()?;
        Ok((result, true))
    }

    pub fn load_client_enrollment(
        &self,
        client_id: &str,
    ) -> Result<Option<(String, bool)>, StorageError> {
        Self::query_client_enrollment(&self.connection, client_id)
    }

    /// Read a live grant without creating or migrating the database, claiming a
    /// backend epoch, or pruning any state. A read failure is not a grant.
    pub fn read_client_enrollment(
        path: impl AsRef<std::path::Path>,
        client_id: &str,
    ) -> Result<Option<(String, bool)>, StorageError> {
        let connection =
            Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        Self::query_client_enrollment(&connection, client_id)
    }

    fn query_client_enrollment(
        connection: &Connection,
        client_id: &str,
    ) -> Result<Option<(String, bool)>, StorageError> {
        validate_client_id(client_id)?;
        let enrollment = connection
            .query_row(
                "SELECT role, revoked FROM client_enrollments WHERE client_id = ?1",
                params![client_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0)),
            )
            .optional()?;
        if let Some((role, _)) = &enrollment {
            validate_client_role(role)?;
        }
        Ok(enrollment)
    }

    /// Read the grant and its generation in one SQLite snapshot. The database
    /// changes the generation even when a different process renews the same role.
    pub fn load_versioned_client_enrollment(
        &self,
        client_id: &str,
    ) -> Result<Option<(String, bool, Option<String>)>, StorageError> {
        validate_client_id(client_id)?;
        let enrollment = self
            .connection
            .query_row(
                "SELECT role, revoked, generation FROM client_enrollments
                 LEFT JOIN client_enrollment_generations USING (client_id)
                 WHERE client_id = ?1",
                params![client_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)? != 0,
                        row.get(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((role, revoked, generation)) = enrollment {
            validate_client_role(&role)?;
            Ok(Some((role, revoked, generation)))
        } else {
            Ok(None)
        }
    }

    pub fn list_client_enrollments(&self) -> Result<Vec<(String, String, bool)>, StorageError> {
        Ok(self
            .list_client_access_records()?
            .into_iter()
            .map(|record| (record.client_id, record.role, record.revoked))
            .collect())
    }

    /// Permissions and their version must be read from the same snapshot.
    pub fn list_client_access_records(&self) -> Result<Vec<ClientAccessRecord>, StorageError> {
        let mut statement = self.connection.prepare(&format!(
            "{CLIENT_ACCESS_SELECT} ORDER BY client_id ASC LIMIT ?2"
        ))?;
        let mut rows = statement.query(params![
            CLIENT_RECORDING_KEY_PREFIX,
            MAX_CLIENT_ENROLLMENTS + 1
        ])?;
        let mut records = Vec::new();
        while let Some(row) = rows.next()? {
            if records.len() >= MAX_CLIENT_ENROLLMENTS {
                return Err(StorageError::InvalidEnrollment(
                    "client enrollment inventory exceeds limit".into(),
                ));
            }
            records.push(Self::decode_client_access_record(row)?);
        }
        Ok(records)
    }

    pub fn load_client_access_record(
        &self,
        client_id: &str,
    ) -> Result<Option<ClientAccessRecord>, StorageError> {
        validate_client_id(client_id)?;
        let mut statement = self
            .connection
            .prepare_cached(&format!("{CLIENT_ACCESS_SELECT} WHERE client_id = ?2"))?;
        let mut rows = statement.query(params![CLIENT_RECORDING_KEY_PREFIX, client_id])?;
        rows.next()?
            .map(Self::decode_client_access_record)
            .transpose()
    }

    fn decode_client_access_record(
        row: &rusqlite::Row<'_>,
    ) -> Result<ClientAccessRecord, StorageError> {
        let client_id: String = row.get(0)?;
        let role: String = row.get(1)?;
        let revoked = row.get::<_, i64>(2)? != 0;
        let allowed: Option<String> = row.get(4)?;
        validate_client_id(&client_id)?;
        validate_client_role(&role)?;
        Ok(ClientAccessRecord {
            client_id,
            role,
            revoked,
            allow_recording: !revoked && Self::decode_client_recording_allowed(allowed.as_deref())?,
            enrollment_version: row.get(3)?,
        })
    }

    /// The window's per-client opt-in that lets an enrolled assistant start,
    /// stop, rename and tag recordings (owner decision A1, 2026-11-27). Kept
    /// in `control_settings` so older builds simply ignore it (no schema
    /// change); absent means not allowed.
    pub fn save_client_recording_allowed(
        &self,
        client_id: &str,
        allowed: bool,
    ) -> Result<(), StorageError> {
        validate_client_id(client_id)?;
        let transaction = self.write_transaction()?;
        Self::write_client_recording_allowed(&transaction, client_id, allowed)?;
        // Even a direct settings write invalidates a previous permissions form.
        transaction.execute(
            "UPDATE client_enrollments SET role = role WHERE client_id = ?1",
            params![client_id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn write_client_recording_allowed(
        connection: &Connection,
        client_id: &str,
        allowed: bool,
    ) -> Result<(), StorageError> {
        let key = format!("{CLIENT_RECORDING_KEY_PREFIX}{client_id}");
        if allowed {
            connection.execute(
                "INSERT INTO control_settings(key, value) VALUES (?1, 'true')
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key],
            )?;
        } else {
            connection.execute("DELETE FROM control_settings WHERE key = ?1", params![key])?;
        }
        Ok(())
    }

    pub fn load_client_recording_allowed(&self, client_id: &str) -> Result<bool, StorageError> {
        validate_client_id(client_id)?;
        let key = format!("{CLIENT_RECORDING_KEY_PREFIX}{client_id}");
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Self::decode_client_recording_allowed(value.as_deref())
    }

    fn decode_client_recording_allowed(value: Option<&str>) -> Result<bool, StorageError> {
        match value {
            None => Ok(false),
            Some("true") => Ok(true),
            Some(_) => Err(StorageError::CorruptDatabase(
                "client recording permission is not a boolean".into(),
            )),
        }
    }

    pub fn journal_commit(
        &self,
        key: &str,
        operation: &str,
        result: &str,
        revision: u64,
    ) -> Result<bool, StorageError> {
        self.journal_commit_with_hash(key, operation, result, revision, "")
    }

    pub fn journal_commit_with_hash(
        &self,
        key: &str,
        operation: &str,
        result: &str,
        revision: u64,
        request_hash: &str,
    ) -> Result<bool, StorageError> {
        validate_idempotency_key(key)?;
        validate_request_hash(request_hash)?;
        let revision = i64::try_from(revision)
            .map_err(|_| StorageError::InvalidJournal("journal revision is too large".into()))?;
        validate_journal_fields(operation, result, revision)?;
        let transaction = self.write_transaction()?;
        Self::delete_expired_journal(&transaction)?;
        Self::check_journal_capacity(&transaction, key, journal_capacity())?;
        let inserted = transaction.execute(
            "INSERT OR IGNORE INTO operation_journal(idempotency_key, operation, result, committed_revision, request_hash) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key, operation, result, revision, request_hash],
        )?;
        transaction.commit()?;
        Ok(inserted == 1)
    }

    /// Atomically persist the desired startup preference, journal the
    /// fail-closed apply result, and consume its one-shot authorization plan.
    /// The control plane uses this boundary so a storage failure cannot leave
    /// the preference, idempotency record, and plan at different lifecycle
    /// stages.
    pub fn commit_startup_apply(
        &mut self,
        plan_id: &EntityId,
        enabled: bool,
        key: &str,
        operation: &str,
        result: &str,
        request_hash: &str,
    ) -> Result<(), StorageError> {
        validate_plan_id(plan_id.as_str())?;
        validate_idempotency_key(key)?;
        validate_request_hash(request_hash)?;
        validate_journal_fields(operation, result, 0)?;

        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute(
            "DELETE FROM operation_journal
             WHERE created_at < datetime('now', ?1)",
            params![format!("-{} seconds", IDEMPOTENCY_RETENTION_SECONDS)],
        )?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM operation_journal WHERE idempotency_key = ?1)",
            params![key],
            |row| row.get(0),
        )?;
        if !exists {
            let count: usize =
                transaction.query_row("SELECT COUNT(*) FROM operation_journal", [], |row| {
                    row.get(0)
                })?;
            if count >= journal_capacity() {
                return Err(StorageError::JournalLimitReached);
            }
        }
        transaction.execute(
            "INSERT OR IGNORE INTO operation_journal
             (idempotency_key, operation, result, committed_revision, request_hash)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![key, operation, result, request_hash],
        )?;
        transaction.execute(
            "INSERT INTO control_settings(key, value) VALUES ('startupEnabled', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![if enabled { "true" } else { "false" }],
        )?;
        transaction.execute(
            "DELETE FROM startup_plans WHERE id = ?1",
            params![plan_id.as_str()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn journal_result_checked(
        &self,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<String>, StorageError> {
        validate_idempotency_key(key)?;
        validate_request_hash(request_hash)?;
        self.prune_expired_journal()?;
        Self::query_journal_result_checked(&self.connection, key, request_hash)
    }

    fn query_journal_result_checked(
        connection: &Connection,
        key: &str,
        request_hash: &str,
    ) -> Result<Option<String>, StorageError> {
        let row: Option<(String, String, i64, String)> = connection
            .query_row(
                "SELECT operation, result, committed_revision, request_hash
                 FROM operation_journal WHERE idempotency_key = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        match row {
            Some((operation, result, revision, stored_hash)) => {
                validate_journal_fields(&operation, &result, revision)?;
                validate_request_hash(&stored_hash)?;
                if stored_hash == request_hash {
                    Ok(Some(result))
                } else {
                    Err(StorageError::IdempotencyConflict)
                }
            }
            None => Ok(None),
        }
    }

    fn prune_expired_journal(&self) -> Result<(), StorageError> {
        Self::delete_expired_journal(&self.connection)
    }

    fn delete_expired_journal(connection: &Connection) -> Result<(), StorageError> {
        connection.execute(
            "DELETE FROM operation_journal
             WHERE created_at < datetime('now', ?1)",
            params![format!("-{} seconds", IDEMPOTENCY_RETENTION_SECONDS)],
        )?;
        Ok(())
    }

    fn check_journal_capacity(
        connection: &Connection,
        key: &str,
        capacity: usize,
    ) -> Result<(), StorageError> {
        let exists: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM operation_journal WHERE idempotency_key = ?1)",
            params![key],
            |row| row.get(0),
        )?;
        if exists {
            return Ok(());
        }
        let count: usize =
            connection.query_row("SELECT COUNT(*) FROM operation_journal", [], |row| {
                row.get(0)
            })?;
        if count >= capacity {
            return Err(StorageError::JournalLimitReached);
        }
        Ok(())
    }

    pub fn save_graph_plan(&self, plan: &GraphPlanRecord) -> Result<(), StorageError> {
        validate_plan_id(&plan.id)?;
        validate_plan_id(&plan.session_id)?;
        self.prune_expired_graph_plans()?;
        let live_count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM graph_plans WHERE id <> ?1",
            params![plan.id.as_str()],
            |row| row.get(0),
        )?;
        let live_count = checked_sqlite_count(live_count, "graph plans")?;
        let base_revision = i64::try_from(plan.base_revision)
            .map_err(|_| StorageError::InvalidPlan("graph plan revision is too large".into()))?;
        let candidate = Self::serialize_validated_session(&plan.candidate)?;
        if plan.candidate.id.as_str() != plan.session_id {
            return Err(StorageError::InvalidPlan(
                "graph plan session ID does not match candidate".into(),
            ));
        }
        // A full inventory drops its oldest plans rather than refusing the
        // newest: previewed plans are rarely committed, and refusing blocked
        // every save until they expired (PLAN-1). Validation comes first so a
        // rejected plan never evicts another.
        // Plans whose session has since moved past their base revision go
        // first, as in the in-memory store (`GraphStore::make_room_for_plan`),
        // so both inventories keep the same plans; then the oldest plans.
        let excess = (live_count + 1).saturating_sub(audiorouter_domain::MAX_PENDING_GRAPH_PLANS);
        if excess > 0 {
            let dropped_stale = self.connection.execute(
                "DELETE FROM graph_plans WHERE id IN (
                     SELECT plan.id FROM graph_plans AS plan
                     JOIN sessions ON sessions.id = plan.session_id
                     WHERE plan.id <> ?1 AND sessions.revision <> plan.base_revision
                     ORDER BY plan.rowid ASC LIMIT ?2)",
                params![plan.id.as_str(), excess as i64],
            )?;
            let remaining = excess.saturating_sub(dropped_stale);
            if remaining > 0 {
                self.connection.execute(
                    "DELETE FROM graph_plans WHERE id IN (
                         SELECT id FROM graph_plans WHERE id <> ?1
                         ORDER BY rowid ASC LIMIT ?2)",
                    params![plan.id.as_str(), remaining as i64],
                )?;
            }
        }
        self.connection.execute(
            "INSERT OR REPLACE INTO graph_plans(id, session_id, base_revision, candidate, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                plan.id,
                plan.session_id,
                base_revision,
                candidate,
                plan.expires_at
            ],
        )?;
        Ok(())
    }

    pub fn load_graph_plan(&self, id: &str) -> Result<Option<GraphPlanRecord>, StorageError> {
        validate_plan_id(id)?;
        self.prune_expired_graph_plans()?;
        let row: Option<(String, String, i64, String, i64)> = self
            .connection
            .query_row(
                "SELECT id, session_id, base_revision, candidate, expires_at
                 FROM graph_plans WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((plan_id, session_id, base_revision, candidate, expires_at)) = row else {
            return Ok(None);
        };
        validate_plan_id(&plan_id)?;
        validate_plan_id(&session_id)?;
        if base_revision < 0 {
            return Err(StorageError::InvalidPlan(
                "graph plan revision must not be negative".into(),
            ));
        }
        let candidate = Self::deserialize_validated_session(&candidate)?;
        if candidate.id.as_str() != session_id {
            return Err(StorageError::InvalidPlan(
                "graph plan session ID does not match candidate".into(),
            ));
        }
        Ok(Some(GraphPlanRecord {
            id: plan_id,
            session_id,
            base_revision: base_revision as u64,
            candidate,
            expires_at,
        }))
    }

    /// Return retained graph-plan IDs so a restarted control plane can avoid
    /// reusing a generated numeric plan ID before an older plan is committed.
    pub fn list_graph_plan_ids(&self) -> Result<Vec<String>, StorageError> {
        self.prune_expired_graph_plans()?;
        let mut statement = self.connection.prepare(
            "SELECT id FROM graph_plans
             WHERE expires_at > strftime('%s', 'now') ORDER BY id LIMIT ?1",
        )?;
        let ids = statement
            .query_map([audiorouter_domain::MAX_PENDING_GRAPH_PLANS + 1], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()
            .map_err(StorageError::Sql)?;
        if ids.len() > audiorouter_domain::MAX_PENDING_GRAPH_PLANS {
            return Err(StorageError::InvalidPlan(
                "graph plan inventory exceeds 100 items".into(),
            ));
        }
        for id in &ids {
            validate_plan_id(id)?;
        }
        Ok(ids)
    }

    pub fn delete_graph_plan(&self, id: &str) -> Result<(), StorageError> {
        validate_plan_id(id)?;
        self.connection
            .execute("DELETE FROM graph_plans WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn save_privacy_mute(&self, muted: bool) -> Result<(), StorageError> {
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('privacyMute', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![if muted { "true" } else { "false" }],
        )?;
        Ok(())
    }

    /// Persist the user-approved local recording root after validating its
    /// current filesystem identity. The path is configuration only; this does
    /// not create files or alter any audio state.
    pub fn save_recording_root(
        &self,
        root: impl AsRef<std::path::Path>,
    ) -> Result<(), StorageError> {
        audiorouter_recording::RecordingPathPolicy::new(root.as_ref()).map_err(|error| {
            StorageError::InvalidRecording(format!("invalid recording root: {error:?}"))
        })?;
        let value = root.as_ref().to_str().ok_or_else(|| {
            StorageError::InvalidRecording("recording root is not valid Unicode".into())
        })?;
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('recordingRoot', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![value],
        )?;
        Ok(())
    }

    pub fn load_recording_root(&self) -> Result<Option<std::path::PathBuf>, StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'recordingRoot'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        value
            .map(|value| {
                let path = std::path::PathBuf::from(value);
                audiorouter_recording::RecordingPathPolicy::new(&path).map_err(|error| {
                    StorageError::InvalidRecording(format!(
                        "persisted recording root is invalid: {error:?}"
                    ))
                })?;
                Ok(path)
            })
            .transpose()
    }

    pub fn load_privacy_mute(&self) -> Result<bool, StorageError> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'privacyMute'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            == Some("true"))
    }

    /// Persist the desired sign-in startup policy. This is configuration
    /// state only; it never writes an operating-system startup registration.
    pub fn save_startup_enabled(&self, enabled: bool) -> Result<(), StorageError> {
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('startupEnabled', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![if enabled { "true" } else { "false" }],
        )?;
        Ok(())
    }

    /// The user's one-time consent for the desktop app to open audio devices
    /// on Play (device administration for the local desktop shell only).
    pub fn save_device_access_allowed(&self, allowed: bool) -> Result<(), StorageError> {
        self.connection.execute(
            "INSERT INTO control_settings(key, value) VALUES ('deviceAccessAllowed', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![if allowed { "true" } else { "false" }],
        )?;
        Ok(())
    }

    pub fn load_device_access_allowed(&self) -> Result<bool, StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'deviceAccessAllowed'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        match value.as_deref() {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(_) => Err(StorageError::CorruptDatabase(
                "deviceAccessAllowed is not a boolean".into(),
            )),
        }
    }

    pub fn load_startup_enabled(&self) -> Result<bool, StorageError> {
        let value = self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'startupEnabled'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        match value.as_deref() {
            None | Some("false") => Ok(false),
            Some("true") => Ok(true),
            Some(_) => Err(StorageError::CorruptDatabase(
                "startupEnabled is not a boolean".into(),
            )),
        }
    }

    /// Persist one bounded crash marker and return the number of recent
    /// markers. The supervisor supplies epoch seconds; no restart or audio
    /// action is performed by this storage primitive.
    pub fn record_recovery_crash(&self, timestamp_seconds: u64) -> Result<usize, StorageError> {
        let timestamp =
            i64::try_from(timestamp_seconds).map_err(|_| StorageError::InvalidRecoveryTimestamp)?;
        let cutoff = timestamp.saturating_sub(RECOVERY_CRASH_WINDOW_SECONDS as i64);
        let transaction = self.write_transaction()?;
        transaction.execute(
            "DELETE FROM recovery_crashes WHERE occurred_at < ?1",
            params![cutoff],
        )?;
        transaction.execute(
            "INSERT INTO recovery_crashes(occurred_at) VALUES (?1)",
            params![timestamp],
        )?;
        transaction.execute(
            "DELETE FROM recovery_crashes
             WHERE id NOT IN (
                 SELECT id FROM recovery_crashes ORDER BY id DESC LIMIT ?1
             )",
            params![RECOVERY_SAFE_MODE_CRASHES as i64],
        )?;
        let count = transaction.query_row(
            "SELECT COUNT(*) FROM recovery_crashes WHERE occurred_at >= ?1",
            params![cutoff],
            |row| row.get::<_, i64>(0),
        )?;
        let count = checked_sqlite_count(count, "recovery crash")?;
        if count >= RECOVERY_SAFE_MODE_CRASHES {
            transaction.execute(
                "INSERT INTO control_settings(key, value) VALUES ('recoverySafeMode', 'true')
                 ON CONFLICT(key) DO UPDATE SET value='true'",
                [],
            )?;
        }
        transaction.commit()?;
        Ok(count)
    }

    pub fn recovery_crash_count(&self, timestamp_seconds: u64) -> Result<usize, StorageError> {
        let timestamp =
            i64::try_from(timestamp_seconds).map_err(|_| StorageError::InvalidRecoveryTimestamp)?;
        let cutoff = timestamp.saturating_sub(RECOVERY_CRASH_WINDOW_SECONDS as i64);
        let count = self.connection.query_row(
            "SELECT COUNT(*) FROM recovery_crashes WHERE occurred_at >= ?1",
            params![cutoff],
            |row| row.get::<_, i64>(0),
        )?;
        checked_sqlite_count(count, "recovery crash")
    }

    /// Read the bounded crash count and durable safe-mode latch from one
    /// SQLite read transaction. This is the consistent persisted input for a
    /// future process supervisor.
    pub fn recovery_status(&self, timestamp_seconds: u64) -> Result<RecoveryStatus, StorageError> {
        let timestamp =
            i64::try_from(timestamp_seconds).map_err(|_| StorageError::InvalidRecoveryTimestamp)?;
        let cutoff = timestamp.saturating_sub(RECOVERY_CRASH_WINDOW_SECONDS as i64);
        let transaction = self.write_transaction()?;
        let recent_crashes = transaction.query_row(
            "SELECT COUNT(*) FROM recovery_crashes WHERE occurred_at >= ?1",
            params![cutoff],
            |row| row.get::<_, i64>(0),
        )?;
        let safe_mode = transaction
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'recoverySafeMode'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            == Some("true");
        transaction.commit()?;
        Ok(RecoveryStatus {
            recent_crashes: checked_sqlite_count(recent_crashes, "recovery crash")?,
            safe_mode,
        })
    }

    pub fn clear_recovery_crashes(&self) -> Result<(), StorageError> {
        let transaction = self.write_transaction()?;
        transaction.execute("DELETE FROM recovery_crashes", [])?;
        transaction.execute(
            "INSERT INTO control_settings(key, value) VALUES ('recoverySafeMode', 'false')
             ON CONFLICT(key) DO UPDATE SET value='false'",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Clear the durable recovery latch and record its idempotent outcome as
    /// one SQLite transaction. A journal-capacity or validation failure must
    /// therefore leave the recovery state unchanged.
    pub fn clear_recovery_crashes_and_journal(
        &self,
        key: &str,
        operation: &str,
        result: &str,
        request_hash: &str,
    ) -> Result<(), StorageError> {
        validate_idempotency_key(key)?;
        validate_request_hash(request_hash)?;
        validate_journal_fields(operation, result, 0)?;
        let transaction = self.write_transaction()?;
        transaction.execute(
            "DELETE FROM operation_journal
             WHERE created_at < datetime('now', ?1)",
            params![format!("-{} seconds", IDEMPOTENCY_RETENTION_SECONDS)],
        )?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM operation_journal WHERE idempotency_key = ?1)",
            params![key],
            |row| row.get(0),
        )?;
        if !exists {
            let count: usize =
                transaction.query_row("SELECT COUNT(*) FROM operation_journal", [], |row| {
                    row.get(0)
                })?;
            if count >= journal_capacity() {
                return Err(StorageError::JournalLimitReached);
            }
        }
        transaction.execute("DELETE FROM recovery_crashes", [])?;
        transaction.execute(
            "INSERT INTO control_settings(key, value) VALUES ('recoverySafeMode', 'false')
             ON CONFLICT(key) DO UPDATE SET value='false'",
            [],
        )?;
        transaction.execute(
            "INSERT OR IGNORE INTO operation_journal
             (idempotency_key, operation, result, committed_revision, request_hash)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![key, operation, result, request_hash],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn recovery_safe_mode(&self) -> Result<bool, StorageError> {
        Ok(self
            .connection
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'recoverySafeMode'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            == Some("true"))
    }

    fn prune_expired_graph_plans(&self) -> Result<(), StorageError> {
        self.connection.execute(
            "DELETE FROM graph_plans WHERE expires_at <= unixepoch('now')",
            [],
        )?;
        Ok(())
    }

    fn prune_expired_pending_plans(&self) -> Result<(), StorageError> {
        self.connection.execute(
            "DELETE FROM virtual_device_plans WHERE expires_at <= unixepoch('now')",
            [],
        )?;
        self.connection.execute(
            "DELETE FROM startup_plans WHERE expires_at <= unixepoch('now')",
            [],
        )?;
        Ok(())
    }

    /// Remove bounded recovery records that have passed their retention
    /// windows. This is safe maintenance only; it never touches sessions,
    /// recordings, plugin assets, or files on disk.
    pub fn prune_expired_recovery(&self) -> Result<(), StorageError> {
        self.prune_expired_journal()?;
        self.prune_expired_graph_plans()?;
        self.prune_expired_pending_plans()?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| StorageError::Io(std::io::Error::other(error)))?
            .as_secs();
        let now = i64::try_from(now).map_err(|_| StorageError::InvalidRecoveryTimestamp)?;
        let cutoff = now.saturating_sub(RECOVERY_CRASH_WINDOW_SECONDS as i64);
        self.connection.execute(
            "DELETE FROM recovery_crashes WHERE occurred_at < ?1",
            params![cutoff],
        )?;
        Ok(())
    }

    /// Persist the current session and its idempotency record as one SQLite
    /// transaction. The failure stage is test-only infrastructure used to
    /// prove that partial journal writes cannot survive a restart.
    pub fn save_session_with_journal(
        &self,
        session: &Session,
        key: &str,
        operation: &str,
        result: &str,
        failure: Option<JournalFailureStage>,
    ) -> Result<(), StorageError> {
        self.save_session_with_journal_with_hash(session, key, operation, result, "", failure)
    }

    pub fn save_session_with_journal_with_hash(
        &self,
        session: &Session,
        key: &str,
        operation: &str,
        result: &str,
        request_hash: &str,
        failure: Option<JournalFailureStage>,
    ) -> Result<(), StorageError> {
        validate_idempotency_key(key)?;
        validate_request_hash(request_hash)?;
        let revision = i64::try_from(session.revision)
            .map_err(|_| StorageError::InvalidSession("session revision is too large".into()))?;
        validate_journal_fields(operation, result, revision)?;
        let document = Self::serialize_validated_session(session)?;
        let transaction = self.write_transaction()?;
        Self::delete_expired_journal(&transaction)?;
        Self::check_journal_capacity(&transaction, key, journal_capacity())?;
        let existing: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            params![session.id.as_str()],
            |row| row.get(0),
        )?;
        if !existing {
            let count: i64 =
                transaction.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))?;
            if checked_sqlite_count(count, "sessions")? >= audiorouter_domain::MAX_SESSIONS_GLOBAL {
                return Err(StorageError::InvalidSession(format!(
                    "global session limit reached ({})",
                    audiorouter_domain::MAX_SESSIONS_GLOBAL
                )));
            }
        }
        if failure == Some(JournalFailureStage::BeforeHistory) {
            return Err(StorageError::InvalidSession(
                "injected journal failure".into(),
            ));
        }
        transaction.execute(
            "INSERT OR REPLACE INTO session_history(session_id, revision, document) VALUES (?1, ?2, ?3)",
            params![session.id.as_str(), revision, &document],
        )?;
        trim_session_history(&transaction, &session.id)?;
        if failure == Some(JournalFailureStage::AfterHistory) {
            return Err(StorageError::InvalidSession(
                "injected journal failure".into(),
            ));
        }
        transaction.execute(
            "INSERT INTO sessions(id, revision, document) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET revision=excluded.revision, document=excluded.document",
            params![session.id.as_str(), revision, &document],
        )?;
        keep_session_audio_media(&transaction, session)?;
        if failure == Some(JournalFailureStage::AfterCurrent) {
            return Err(StorageError::InvalidSession(
                "injected journal failure".into(),
            ));
        }
        transaction.execute(
            "INSERT OR IGNORE INTO operation_journal(idempotency_key, operation, result, committed_revision, request_hash) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key, operation, result, revision, request_hash],
        )?;
        if failure == Some(JournalFailureStage::AfterJournal) {
            return Err(StorageError::InvalidSession(
                "injected journal failure".into(),
            ));
        }
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiorouter_domain::{Edge, Node, NodeKind, Port, PortDirection};
    use audiorouter_recording::{
        RecordingChunk, RecordingError, RecordingQueue, WavFormat, WavRecorder, WavWriter,
    };
    use std::io::{Cursor, Write};

    #[test]
    fn worker_connections_share_only_their_originating_memory_database() {
        let original = Storage::open_memory().unwrap();
        let other = Storage::open_memory().unwrap();
        original.save_privacy_mute(true).unwrap();
        let target = original.worker_target();
        std::thread::spawn(move || {
            let worker = target.open().unwrap();
            assert!(worker.load_privacy_mute().unwrap());
            worker.save_privacy_mute(false).unwrap();
            assert_eq!(
                worker
                    .connection
                    .query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
                    .unwrap(),
                1
            );
        })
        .join()
        .unwrap();
        assert!(!original.load_privacy_mute().unwrap());
        assert!(!other.load_privacy_mute().unwrap());
        original.save_privacy_mute(true).unwrap();
        assert!(!other.load_privacy_mute().unwrap());
    }

    #[test]
    fn worker_open_does_not_create_a_missing_database() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-missing-worker-{}.sqlite",
            std::process::id()
        ));
        assert!(!path.exists());
        let target = StorageWorkerTarget {
            database_path: Some(path.clone()),
            memory_uri: None,
        };
        assert!(target.open().is_err());
        assert!(!path.exists());
    }

    #[test]
    fn sqlite_count_conversion_rejects_negative_values() {
        assert_eq!(checked_sqlite_count(3, "example").unwrap(), 3);
        assert!(matches!(
            checked_sqlite_count(-1, "example"),
            Err(StorageError::CorruptDatabase(message)) if message.contains("example")
        ));
    }

    fn session() -> Session {
        Session {
            id: EntityId::new("session"),
            name: "persisted".into(),
            schema_version: 1,
            revision: 3,
            nodes: vec![
                Node {
                    id: EntityId::new("in"),
                    kind: NodeKind::PhysicalInput,
                    type_version: 1,
                    name: "Input".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "main".into(),
                        direction: PortDirection::Output,
                        channels: 1,
                    }],
                },
                Node {
                    id: EntityId::new("out"),
                    kind: NodeKind::PhysicalOutput,
                    type_version: 1,
                    name: "Output".into(),
                    enabled: true,
                    bypass: false,
                    parameters: Default::default(),
                    ports: vec![Port {
                        name: "main".into(),
                        direction: PortDirection::Input,
                        channels: 1,
                    }],
                },
            ],
            edges: vec![Edge {
                id: EntityId::new("edge"),
                source_node: EntityId::new("in"),
                source_port: "main".into(),
                destination_node: EntityId::new("out"),
                destination_port: "main".into(),
                matrix: vec![1.0],
                enabled: true,
            }],
        }
    }

    fn write_bundle(path: &std::path::Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        for (name, bytes) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap();
    }

    fn bundle_manifest() -> Vec<u8> {
        br#"{"format":"audiorouter.session","schemaVersion":1,"graphPath":"session.json","assets":[]}"#.to_vec()
    }

    #[test]
    fn virtual_device_plans_round_trip_and_expired_plans_are_hidden() {
        let storage = Storage::open_memory().unwrap();
        let live_id = EntityId::new("virtual-plan-live");
        storage
            .save_virtual_device_plan(
                &live_id,
                &serde_json::json!({ "action": "create", "id": "bus-1", "name": "Desktop" }),
                i64::MAX,
            )
            .unwrap();
        storage
            .save_virtual_device_plan(
                &EntityId::new("virtual-plan-expired"),
                &serde_json::json!({ "action": "delete", "id": "bus-1" }),
                0,
            )
            .unwrap();
        let plans = storage.load_virtual_device_plans().unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].0, live_id);
        assert_eq!(plans[0].1["action"], "create");
        assert_eq!(
            storage
                .connection
                .query_row("SELECT COUNT(*) FROM virtual_device_plans", [], |row| {
                    row.get::<_, usize>(0)
                })
                .unwrap(),
            1
        );
        storage.delete_virtual_device_plan(&live_id).unwrap();
        assert!(storage.load_virtual_device_plans().unwrap().is_empty());
    }

    #[test]
    fn pending_plan_hydration_rejects_oversized_inventories() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..=MAX_PENDING_PLAN_RECORDS {
            storage
                .connection
                .execute(
                    "INSERT INTO virtual_device_plans(id, operation, expires_at)
                     VALUES (?1, '{}', strftime('%s', 'now') + 300)",
                    rusqlite::params![format!("virtual-plan-{index}")],
                )
                .unwrap();
            storage
                .connection
                .execute(
                    "INSERT INTO startup_plans(id, enabled, expires_at)
                     VALUES (?1, 1, strftime('%s', 'now') + 300)",
                    rusqlite::params![format!("startup-plan-{index}")],
                )
                .unwrap();
        }
        assert!(matches!(
            storage.load_virtual_device_plans(),
            Err(StorageError::InvalidPlan(message))
                if message == "pending virtual-device plan inventory exceeds 100 items"
        ));
        assert!(matches!(
            storage.load_startup_plans(),
            Err(StorageError::InvalidPlan(message))
                if message == "startup plan inventory exceeds 100 items"
        ));
    }

    #[test]
    fn pending_plan_writes_reject_live_overflow_but_allow_replace_and_expiry() {
        let storage = Storage::open_memory().unwrap();
        storage
            .save_startup_plan(&EntityId::new("startup-plan-expired"), true, 0)
            .unwrap();
        assert_eq!(
            storage
                .connection
                .query_row("SELECT COUNT(*) FROM startup_plans", [], |row| {
                    row.get::<_, usize>(0)
                })
                .unwrap(),
            1
        );
        for index in 0..MAX_PENDING_PLAN_RECORDS {
            storage
                .save_startup_plan(
                    &EntityId::new(format!("startup-plan-{index}")),
                    true,
                    i64::MAX,
                )
                .unwrap();
        }
        assert!(matches!(
            storage.save_startup_plan(&EntityId::new("startup-plan-overflow"), true, i64::MAX),
            Err(StorageError::InvalidPlan(message))
                if message == "startup plan inventory exceeds 100 items"
        ));
        storage
            .save_startup_plan(&EntityId::new("startup-plan-0"), false, i64::MAX)
            .unwrap();

        let virtual_storage = Storage::open_memory().unwrap();
        virtual_storage
            .save_virtual_device_plan(
                &EntityId::new("virtual-plan-expired"),
                &serde_json::json!({ "action": "delete" }),
                0,
            )
            .unwrap();
        for index in 0..MAX_PENDING_PLAN_RECORDS {
            virtual_storage
                .save_virtual_device_plan(
                    &EntityId::new(format!("virtual-plan-{index}")),
                    &serde_json::json!({ "action": "create" }),
                    i64::MAX,
                )
                .unwrap();
        }
        assert!(matches!(
            virtual_storage.save_virtual_device_plan(
                &EntityId::new("virtual-plan-overflow"),
                &serde_json::json!({ "action": "create" }),
                i64::MAX,
            ),
            Err(StorageError::InvalidPlan(message))
                if message == "pending virtual-device plan inventory exceeds 100 items"
        ));
        virtual_storage
            .save_virtual_device_plan(
                &EntityId::new("virtual-plan-0"),
                &serde_json::json!({ "action": "rename" }),
                i64::MAX,
            )
            .unwrap();
    }

    #[test]
    fn startup_plans_round_trip_and_delete_without_os_side_effects() {
        let storage = Storage::open_memory().unwrap();
        assert!(!storage.load_startup_enabled().unwrap());
        storage.save_startup_enabled(true).unwrap();
        assert!(storage.load_startup_enabled().unwrap());
        storage.save_startup_enabled(false).unwrap();
        assert!(!storage.load_startup_enabled().unwrap());
        let plan_id = EntityId::new("startup-plan-live");
        storage.save_startup_plan(&plan_id, true, i64::MAX).unwrap();
        storage
            .save_startup_plan(&EntityId::new("startup-plan-expired"), false, 0)
            .unwrap();
        let plans = storage.load_startup_plans().unwrap();
        assert_eq!(plans.len(), 1);
        assert!(plans.iter().any(|(id, enabled, expires_at)| {
            id == &plan_id && *enabled && *expires_at == i64::MAX
        }));
        storage.delete_startup_plan(&plan_id).unwrap();
        assert!(storage.load_startup_plans().unwrap().is_empty());
    }

    #[test]
    fn startup_apply_commit_atomically_persists_and_consumes_state() {
        let mut storage = Storage::open_memory().unwrap();
        let plan_id = EntityId::new("startup-transaction");
        storage.save_startup_plan(&plan_id, true, i64::MAX).unwrap();

        storage
            .commit_startup_apply(
                &plan_id,
                true,
                "startup.apply:transaction",
                "startup.apply",
                r#"{"state":"unavailable"}"#,
                "request-hash",
            )
            .unwrap();

        assert!(storage.load_startup_enabled().unwrap());
        assert!(storage.load_startup_plans().unwrap().is_empty());
        assert_eq!(
            storage
                .journal_result_checked("startup.apply:transaction", "request-hash")
                .unwrap()
                .as_deref(),
            Some(r#"{"state":"unavailable"}"#)
        );
    }

    #[test]
    fn startup_apply_commit_rolls_back_all_surfaces_on_storage_failure() {
        let mut storage = Storage::open_memory().unwrap();
        let plan_id = EntityId::new("startup-rollback");
        storage.save_startup_enabled(false).unwrap();
        storage.save_startup_plan(&plan_id, true, i64::MAX).unwrap();
        storage
            .connection
            .execute_batch(
                "CREATE TRIGGER fail_startup_apply
                 BEFORE UPDATE OF value ON control_settings
                 WHEN OLD.key = 'startupEnabled'
                 BEGIN SELECT RAISE(ABORT, 'forced startup failure'); END;",
            )
            .unwrap();

        assert!(storage
            .commit_startup_apply(
                &plan_id,
                true,
                "startup.apply:rollback",
                "startup.apply",
                r#"{"state":"unavailable"}"#,
                "request-hash",
            )
            .is_err());
        assert!(!storage.load_startup_enabled().unwrap());
        assert_eq!(
            storage
                .journal_result_checked("startup.apply:rollback", "request-hash")
                .unwrap(),
            None
        );
        assert_eq!(storage.load_startup_plans().unwrap().len(), 1);
    }

    #[test]
    fn corrupt_startup_preference_fails_closed() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO control_settings(key, value) VALUES ('startupEnabled', 'maybe')",
                [],
            )
            .unwrap();
        assert!(matches!(
            storage.load_startup_enabled(),
            Err(StorageError::CorruptDatabase(message))
                if message == "startupEnabled is not a boolean"
        ));
    }

    #[test]
    fn migration_and_session_round_trip_are_durable_in_connection() {
        let storage = Storage::open_memory().unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        assert_eq!(storage.load_session(&original.id).unwrap(), Some(original));
        assert!(storage
            .load_session(&EntityId::new("missing"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn session_writes_bound_new_records_but_allow_replacement() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..audiorouter_domain::MAX_SESSIONS_GLOBAL {
            let mut value = session();
            value.id = EntityId::new(format!("session-{index}"));
            value.revision = 0;
            value.nodes.clear();
            value.edges.clear();
            storage.save_session(&value).unwrap();
        }
        let mut overflow = session();
        overflow.id = EntityId::new("session-overflow");
        overflow.revision = 0;
        overflow.nodes.clear();
        overflow.edges.clear();
        assert!(matches!(
            storage.save_session(&overflow),
            Err(StorageError::InvalidSession(message))
                if message == "global session limit reached (128)"
        ));

        let mut replacement = overflow;
        replacement.id = EntityId::new("session-0");
        storage.save_session(&replacement).unwrap();
        assert_eq!(
            storage.count_sessions().unwrap(),
            audiorouter_domain::MAX_SESSIONS_GLOBAL
        );
    }

    #[test]
    fn journaled_session_writes_bound_new_records() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..audiorouter_domain::MAX_SESSIONS_GLOBAL {
            let mut value = session();
            value.id = EntityId::new(format!("journal-session-{index}"));
            value.revision = 0;
            value.nodes.clear();
            value.edges.clear();
            storage
                .save_session_with_journal(
                    &value,
                    &format!("journal-key-{index}"),
                    "sessions.create",
                    "{}",
                    None,
                )
                .unwrap();
        }
        let mut overflow = session();
        overflow.id = EntityId::new("journal-session-overflow");
        overflow.revision = 0;
        overflow.nodes.clear();
        overflow.edges.clear();
        assert!(matches!(
            storage.save_session_with_journal(
                &overflow,
                "journal-key-overflow",
                "sessions.create",
                "{}",
                None,
            ),
            Err(StorageError::InvalidSession(message))
                if message == "global session limit reached (128)"
        ));
    }

    #[test]
    fn direct_session_reads_and_deletes_reject_unbounded_ids() {
        let storage = Storage::open_memory().unwrap();
        let invalid = EntityId::new("s".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1));
        assert!(matches!(
            storage.load_session(&invalid),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.load_history(&invalid, 1),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.delete_session(&invalid),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.export_session(&invalid),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.list_sessions_after(Some(invalid.as_str()), 1),
            Err(StorageError::InvalidSession(_))
        ));
    }

    #[test]
    fn revision_values_that_do_not_fit_sqlite_are_rejected() {
        let storage = Storage::open_memory().unwrap();
        let mut oversized_session = session();
        oversized_session.revision = u64::MAX;
        assert!(matches!(
            storage.save_session(&oversized_session),
            Err(StorageError::InvalidSession(message))
                if message.contains("revision is too large")
        ));

        let candidate = session();
        assert!(matches!(
            storage.save_graph_plan(&GraphPlanRecord {
                id: "oversized-revision-plan".into(),
                session_id: candidate.id.as_str().into(),
                base_revision: u64::MAX,
                candidate,
                expires_at: i64::MAX,
            }),
            Err(StorageError::InvalidPlan(message))
                if message.contains("revision is too large")
        ));

        assert!(matches!(
            storage.load_history_before(&session().id, Some(u64::MAX), 1),
            Err(StorageError::InvalidSession(message))
                if message.contains("revision cursor is too large")
        ));
    }

    #[test]
    fn session_reads_reject_corrupt_domain_documents() {
        let storage = Storage::open_memory().unwrap();
        let mut invalid = session();
        invalid.name = "x".repeat(257);
        let document = serde_json::to_string(&invalid).unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO sessions(id, revision, document) VALUES (?1, ?2, ?3)",
                rusqlite::params![invalid.id.as_str(), invalid.revision as i64, &document],
            )
            .unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO session_history(session_id, revision, document)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![invalid.id.as_str(), invalid.revision as i64, &document],
            )
            .unwrap();

        assert!(matches!(
            storage.load_session(&invalid.id),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.load_history(&invalid.id, 1),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.list_sessions_after(None, 1),
            Err(StorageError::InvalidSession(_))
        ));
    }

    #[test]
    fn session_reads_reject_revision_mismatches() {
        let storage = Storage::open_memory().unwrap();
        let value = session();
        storage.save_session(&value).unwrap();
        storage
            .connection
            .execute(
                "UPDATE sessions SET revision = ?1 WHERE id = ?2",
                rusqlite::params![value.revision as i64 + 1, value.id.as_str()],
            )
            .unwrap();
        storage
            .connection
            .execute(
                "UPDATE session_history SET revision = ?1 WHERE session_id = ?2",
                rusqlite::params![value.revision as i64 + 1, value.id.as_str()],
            )
            .unwrap();

        assert!(matches!(
            storage.load_session(&value.id),
            Err(StorageError::InvalidSession(message))
                if message.contains("revision does not match")
        ));
        assert!(matches!(
            storage.load_history(&value.id, 1),
            Err(StorageError::InvalidSession(message))
                if message.contains("revision does not match")
        ));
        assert!(matches!(
            storage.list_sessions_after(None, 1),
            Err(StorageError::InvalidSession(message))
                if message.contains("revision does not match")
        ));
    }

    #[test]
    fn session_pagination_rejects_unbounded_limits() {
        let storage = Storage::open_memory().unwrap();
        assert!(matches!(
            storage.list_sessions(0),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.list_sessions(MAX_SESSION_LIST_ITEMS + 1),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.load_history(&session().id, 0),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(matches!(
            storage.load_history(&session().id, MAX_SESSION_HISTORY_ITEMS + 1),
            Err(StorageError::InvalidSession(_))
        ));
    }

    #[test]
    fn direct_graph_plan_save_rejects_invalid_candidate_documents() {
        let storage = Storage::open_memory().unwrap();
        let mut invalid = session();
        invalid.name = "x".repeat(257);
        let plan = GraphPlanRecord {
            id: "plan".into(),
            session_id: invalid.id.as_str().into(),
            base_revision: invalid.revision,
            candidate: invalid,
            expires_at: i64::MAX,
        };

        assert!(matches!(
            storage.save_graph_plan(&plan),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(storage.load_graph_plan("plan").unwrap().is_none());

        let valid = session();
        assert!(matches!(
            storage.save_graph_plan(&GraphPlanRecord {
                id: "mismatch".into(),
                session_id: "another-session".into(),
                base_revision: valid.revision,
                candidate: valid,
                expires_at: i64::MAX,
            }),
            Err(StorageError::InvalidPlan(_))
        ));
    }

    /// PLAN-1 review: the in-memory store drops plans whose session moved past
    /// their base revision before it drops live ones, and the durable inventory
    /// must pick the same plans. Dropping only the oldest rows kept every stale
    /// plan of a committed session and evicted the older live plans of another
    /// session, which a restart then lost.
    #[test]
    fn a_full_durable_inventory_drops_stale_plans_before_live_ones() {
        let storage = Storage::open_memory().unwrap();
        let mut other = session();
        other.id = EntityId::new("other-session");
        let mut committed = session();
        storage.save_session(&other).unwrap();
        storage.save_session(&committed).unwrap();
        let save = |id: String, candidate: &Session| {
            storage
                .save_graph_plan(&GraphPlanRecord {
                    id,
                    session_id: candidate.id.as_str().into(),
                    base_revision: candidate.revision,
                    candidate: candidate.clone(),
                    expires_at: i64::MAX,
                })
                .unwrap();
        };
        // Older live plans of one session, then newer plans of another that
        // a commit makes stale.
        for index in 0..50 {
            save(format!("live-{index}"), &other);
        }
        for index in 0..50 {
            save(format!("stale-{index}"), &committed);
        }
        committed.revision += 1;
        storage.save_session(&committed).unwrap();
        for index in 0..10 {
            save(format!("new-{index}"), &other);
        }
        for index in 0..50 {
            assert!(
                storage
                    .load_graph_plan(&format!("live-{index}"))
                    .unwrap()
                    .is_some(),
                "live plan {index} was evicted while stale plans remained"
            );
        }
        let stale_left = (0..50)
            .filter(|index| {
                storage
                    .load_graph_plan(&format!("stale-{index}"))
                    .unwrap()
                    .is_some()
            })
            .count();
        assert_eq!(stale_left, 40, "only the stale plans make room");
    }

    #[test]
    fn direct_graph_plan_writes_bound_live_inventory() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..audiorouter_domain::MAX_PENDING_GRAPH_PLANS {
            let candidate = session();
            storage
                .save_graph_plan(&GraphPlanRecord {
                    id: format!("plan-{index}"),
                    session_id: candidate.id.as_str().into(),
                    base_revision: candidate.revision,
                    candidate,
                    expires_at: i64::MAX,
                })
                .unwrap();
        }

        // PLAN-1: a full inventory drops its oldest plan, not the new one.
        let count = |storage: &Storage| -> i64 {
            storage
                .connection
                .query_row("SELECT COUNT(*) FROM graph_plans", [], |row| row.get(0))
                .unwrap()
        };
        let candidate = session();
        storage
            .save_graph_plan(&GraphPlanRecord {
                id: "plan-overflow".into(),
                session_id: candidate.id.as_str().into(),
                base_revision: candidate.revision,
                candidate,
                expires_at: i64::MAX,
            })
            .unwrap();
        assert_eq!(count(&storage), 100);
        assert!(storage.load_graph_plan("plan-overflow").unwrap().is_some());
        assert!(storage.load_graph_plan("plan-0").unwrap().is_none());
        assert!(storage.load_graph_plan("plan-1").unwrap().is_some());

        // Replacing a live plan keeps the inventory at its size.
        let replacement = session();
        storage
            .save_graph_plan(&GraphPlanRecord {
                id: "plan-overflow".into(),
                session_id: replacement.id.as_str().into(),
                base_revision: replacement.revision,
                candidate: replacement,
                expires_at: i64::MAX,
            })
            .unwrap();
        assert_eq!(count(&storage), 100);
        assert!(storage.load_graph_plan("plan-1").unwrap().is_some());

        // A rejected plan evicts nothing.
        let mut mismatched = session();
        mismatched.id = EntityId::new("another-session");
        assert!(storage
            .save_graph_plan(&GraphPlanRecord {
                id: "plan-bad".into(),
                session_id: "session".into(),
                base_revision: 0,
                candidate: mismatched,
                expires_at: i64::MAX,
            })
            .is_err());
        assert_eq!(count(&storage), 100);
        assert!(storage.load_graph_plan("plan-1").unwrap().is_some());
    }

    #[test]
    fn graph_plan_reads_reject_corrupt_candidates() {
        let storage = Storage::open_memory().unwrap();
        let mut invalid = session();
        invalid.name = "x".repeat(257);
        let document = serde_json::to_string(&invalid).unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO graph_plans(id, session_id, base_revision, candidate, expires_at)
                 VALUES ('corrupt-plan', 'session', 3, ?1, ?2)",
                rusqlite::params![document, i64::MAX],
            )
            .unwrap();
        assert!(matches!(
            storage.load_graph_plan("corrupt-plan"),
            Err(StorageError::InvalidSession(_))
        ));

        storage
            .connection
            .execute(
                "INSERT INTO graph_plans(id, session_id, base_revision, candidate, expires_at)
                 VALUES ('mismatch-plan', 'other-session', 3, ?1, ?2)",
                rusqlite::params![serde_json::to_string(&session()).unwrap(), i64::MAX],
            )
            .unwrap();
        assert!(matches!(
            storage.load_graph_plan("mismatch-plan"),
            Err(StorageError::InvalidPlan(_))
        ));
    }

    #[test]
    fn direct_plan_saves_reject_unbounded_identifiers() {
        let storage = Storage::open_memory().unwrap();
        let oversized = EntityId::new("p".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1));

        assert!(matches!(
            storage.save_startup_plan(&oversized, true, i64::MAX),
            Err(StorageError::InvalidPlan(_))
        ));
        assert!(matches!(
            storage.save_virtual_device_plan(&oversized, &serde_json::json!({}), i64::MAX),
            Err(StorageError::InvalidPlan(_))
        ));
        let valid = session();
        assert!(matches!(
            storage.save_graph_plan(&GraphPlanRecord {
                id: "plan".into(),
                session_id: oversized.as_str().into(),
                base_revision: valid.revision,
                candidate: valid,
                expires_at: i64::MAX,
            }),
            Err(StorageError::InvalidPlan(_))
        ));
        assert!(matches!(
            storage.delete_startup_plan(&oversized),
            Err(StorageError::InvalidPlan(_))
        ));
        assert!(matches!(
            storage.delete_virtual_device_plan(&oversized),
            Err(StorageError::InvalidPlan(_))
        ));
        assert!(matches!(
            storage.load_graph_plan(oversized.as_str()),
            Err(StorageError::InvalidPlan(_))
        ));
        assert!(matches!(
            storage.delete_graph_plan(oversized.as_str()),
            Err(StorageError::InvalidPlan(_))
        ));
    }

    #[test]
    fn virtual_bus_commit_paths_reject_unbounded_plan_and_journal_ids() {
        let storage = Storage::open_memory().unwrap();
        let registry = VirtualBusRegistry::default();
        let oversized_plan = EntityId::new("p".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1));

        assert!(matches!(
            storage.save_virtual_buses_and_delete_plan(&registry, &oversized_plan),
            Err(StorageError::InvalidPlan(_))
        ));
        assert!(matches!(
            storage.save_virtual_buses_and_journal(
                &registry,
                &EntityId::new("plan"),
                "",
                "hash",
                &serde_json::json!({})
            ),
            Err(StorageError::InvalidJournal(_))
        ));
        let oversized_key = "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1);
        assert!(matches!(
            storage.save_virtual_buses_and_journal(
                &registry,
                &EntityId::new("plan"),
                &oversized_key,
                "hash",
                &serde_json::json!({})
            ),
            Err(StorageError::InvalidJournal(_))
        ));
    }

    #[test]
    fn virtual_bus_journal_commit_prunes_expired_outcomes() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO operation_journal
                 (idempotency_key, operation, result, committed_revision, request_hash,
                  created_at)
                 VALUES ('expired', 'virtualDevices.apply', '{}', 0, '',
                         datetime('now', '-2 days'))",
                [],
            )
            .unwrap();

        storage
            .save_virtual_buses_and_journal(
                &VirtualBusRegistry::default(),
                &EntityId::new("plan"),
                "current",
                "hash",
                &serde_json::json!({ "state": "applied" }),
            )
            .unwrap();

        assert!(storage.journal_result("expired").unwrap().is_none());
        assert_eq!(
            storage.journal_result("current").unwrap().as_deref(),
            Some("{\"state\":\"applied\"}")
        );
    }

    #[test]
    fn external_virtual_bus_journal_commits_snapshot_and_result_together() {
        let storage = Storage::open_memory().unwrap();
        let mut registry = VirtualBusRegistry::default();
        registry.create(EntityId::new("bus"), "Bus").unwrap();
        storage
            .save_virtual_buses_and_external_journal(
                &registry,
                "virtualDevices.provision",
                "provision-key",
                "request-hash",
                &serde_json::json!({ "state": "completed" }),
            )
            .unwrap();
        assert_eq!(storage.load_virtual_buses().unwrap().list().len(), 1);
        assert_eq!(
            storage.journal_result("provision-key").unwrap().as_deref(),
            Some("{\"state\":\"completed\"}")
        );
        assert!(storage
            .save_virtual_buses_and_external_journal(
                &registry,
                "virtualDevices.remove",
                "bad-hash-key",
                &"h".repeat(MAX_REQUEST_HASH_BYTES + 1),
                &serde_json::json!({}),
            )
            .is_err());
        assert_eq!(storage.load_virtual_buses().unwrap().list().len(), 1);
    }

    #[test]
    fn external_virtual_bus_journal_rollback_restores_snapshot_and_removes_result() {
        let storage = Storage::open_memory().unwrap();
        let mut committed = VirtualBusRegistry::default();
        committed.create(EntityId::new("bus"), "Bus").unwrap();
        storage
            .save_virtual_buses_and_external_journal(
                &committed,
                "virtualDevices.remove",
                "rollback-key",
                "request-hash",
                &serde_json::json!({ "state": "completed" }),
            )
            .unwrap();

        let restored = VirtualBusRegistry::default();
        storage
            .rollback_virtual_buses_external_journal(&restored, "rollback-key", "request-hash")
            .unwrap();

        assert!(storage.load_virtual_buses().unwrap().list().is_empty());
        assert!(storage.journal_result("rollback-key").unwrap().is_none());
    }

    #[test]
    fn journal_operations_reject_empty_or_unbounded_keys() {
        let storage = Storage::open_memory().unwrap();
        let oversized = "k".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1);
        for key in ["", &oversized] {
            assert!(matches!(
                storage.journal_result(key),
                Err(StorageError::InvalidJournal(_))
            ));
            assert!(matches!(
                storage.operation_status(key),
                Err(StorageError::InvalidJournal(_))
            ));
            assert!(matches!(
                storage.journal_commit(key, "operation", "{}", 1),
                Err(StorageError::InvalidJournal(_))
            ));
            assert!(matches!(
                storage.journal_result_checked(key, "hash"),
                Err(StorageError::InvalidJournal(_))
            ));
        }
    }

    #[test]
    fn journal_reads_reject_corrupt_operation_fields_and_revision() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO operation_journal
                 (idempotency_key, operation, result, committed_revision)
                 VALUES ('corrupt', 'graph.commit', '{}', -1)",
                [],
            )
            .unwrap();
        assert!(matches!(
            storage.journal_result("corrupt"),
            Err(StorageError::InvalidJournal(_))
        ));
        assert!(matches!(
            storage.operation_status("corrupt"),
            Err(StorageError::InvalidJournal(_))
        ));
        assert!(matches!(
            storage.journal_result_checked("corrupt", ""),
            Err(StorageError::InvalidJournal(_))
        ));
        assert!(matches!(
            storage.journal_commit("write-invalid", "", "{}", 0),
            Err(StorageError::InvalidJournal(_))
        ));
        assert!(matches!(
            storage.journal_commit(
                "write-large",
                "graph.commit",
                &"x".repeat(MAX_SESSION_DOCUMENT_BYTES + 1),
                0,
            ),
            Err(StorageError::DocumentTooLarge { .. })
        ));
        assert!(matches!(
            storage.journal_commit("write-revision", "graph.commit", "{}", u64::MAX),
            Err(StorageError::InvalidJournal(message)) if message.contains("too large")
        ));
        let oversized_hash = "h".repeat(MAX_REQUEST_HASH_BYTES + 1);
        assert!(matches!(
            storage.journal_commit_with_hash("write-hash", "graph.commit", "{}", 0, &oversized_hash),
            Err(StorageError::InvalidJournal(message)) if message.contains("hash")
        ));
        assert!(matches!(
            storage.journal_result_checked("corrupt", &oversized_hash),
            Err(StorageError::InvalidJournal(message)) if message.contains("hash")
        ));
    }

    #[test]
    fn direct_session_save_rejects_invalid_domain_documents() {
        let storage = Storage::open_memory().unwrap();
        let mut invalid = session();
        invalid.name = "x".repeat(257);

        assert!(matches!(
            storage.save_session(&invalid),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(storage.load_session(&invalid.id).unwrap().is_none());
    }

    #[test]
    fn journaled_session_save_rejects_invalid_domain_documents_before_journaling() {
        let storage = Storage::open_memory().unwrap();
        let mut invalid = session();
        invalid.name = "x".repeat(257);

        assert!(matches!(
            storage.save_session_with_journal(
                &invalid,
                "invalid-session",
                "graph.commit",
                "{}",
                None,
            ),
            Err(StorageError::InvalidSession(_))
        ));
        assert!(storage.load_session(&invalid.id).unwrap().is_none());
    }

    #[test]
    fn backend_epoch_claim_is_monotonic_and_durable() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-backend-epoch-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let first = Storage::open(&path).unwrap();
        assert_eq!(first.claim_backend_epoch().unwrap(), 1);
        assert_eq!(first.claim_backend_epoch().unwrap(), 2);
        drop(first);
        let second = Storage::open(&path).unwrap();
        assert_eq!(second.claim_backend_epoch().unwrap(), 3);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn newer_schema_is_rejected_before_migration_writes() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-newer-schema-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                     INSERT INTO schema_migrations(version) VALUES (99);",
                )
                .unwrap();
        }
        let original_bytes = std::fs::read(&path).unwrap();
        let result = Storage::open(&path);
        assert!(
            !matches!(&result, Err(StorageError::CorruptDatabase(_))),
            "a newer schema needs an app update, not corrupt-database recovery"
        );
        assert!(matches!(
            result,
            Err(StorageError::NewerSchema {
                found: 99,
                supported: MAX_SCHEMA_VERSION
            })
        ));
        assert!(matches!(
            Storage::open_checked(&path),
            Err(StorageError::NewerSchema {
                found: 99,
                supported: MAX_SCHEMA_VERSION
            })
        ));
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
        let connection = Connection::open(&path).unwrap();
        let table_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'sessions'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(table_count, 0);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn virtual_bus_inventory_round_trips_without_persisting_runtime_leases() {
        let storage = Storage::open_memory().unwrap();
        let mut registry = VirtualBusRegistry::default();
        registry
            .create(EntityId::new("bus-2"), "Voice Chat")
            .unwrap();
        registry
            .create(EntityId::new("bus-1"), "Desktop In")
            .unwrap();
        registry
            .set_enabled(&EntityId::new("bus-1"), false)
            .unwrap();
        registry
            .set_driver_instance_id(&EntityId::new("bus-2"), "SWD\\AudioRouterVirtual\\bus-2")
            .unwrap();
        registry
            .acquire_lease(&EntityId::new("bus-2"), EntityId::new("session"))
            .unwrap();

        storage.save_virtual_buses(&registry).unwrap();
        let restored = storage.load_virtual_buses().unwrap();
        assert_eq!(
            restored
                .list()
                .iter()
                .map(|bus| {
                    (
                        bus.id().as_str(),
                        bus.name(),
                        bus.enabled(),
                        bus.driver_instance_id(),
                    )
                })
                .collect::<Vec<_>>(),
            vec![
                ("bus-1", "Desktop In", false, None),
                (
                    "bus-2",
                    "Voice Chat",
                    true,
                    Some("SWD\\AudioRouterVirtual\\bus-2")
                )
            ]
        );
        assert!(restored
            .list()
            .iter()
            .all(|bus| bus.lease().owner().is_none()));
    }

    #[test]
    fn virtual_bus_routes_round_trip_without_runtime_state() {
        let storage = Storage::open_memory().unwrap();
        let route = audiorouter_domain::VirtualBusRoute {
            bus_id: EntityId::new("bus-1"),
            producer_session_id: EntityId::new("producer"),
            consumer_session_id: EntityId::new("consumer"),
        };
        let registry = VirtualBusRouteRegistry::new(vec![route.clone()]).unwrap();
        storage.save_virtual_bus_routes(&registry).unwrap();
        assert_eq!(
            storage.load_virtual_bus_routes().unwrap().list(),
            std::slice::from_ref(&route)
        );
        storage.save_virtual_bus_route_state(&registry, 7).unwrap();
        let (restored, revision) = storage.load_virtual_bus_route_state().unwrap();
        assert_eq!(restored.list(), &[route]);
        assert_eq!(revision, 7);
    }

    #[test]
    fn virtual_bus_load_rejects_an_oversized_inventory_before_unbounded_read() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..=audiorouter_domain::MAX_VIRTUAL_BUSES {
            storage
                .connection
                .execute(
                    "INSERT INTO virtual_buses(id, name, enabled) VALUES (?1, ?2, 1)",
                    rusqlite::params![format!("bus-{index}"), format!("Bus {index}")],
                )
                .unwrap();
        }
        assert!(matches!(
            storage.load_virtual_buses(),
            Err(StorageError::InvalidSession(message)) if message == "too many virtual buses"
        ));
    }

    #[test]
    fn recovery_crash_markers_are_bounded_and_expire() {
        let storage = Storage::open_memory().unwrap();
        assert_eq!(storage.record_recovery_crash(100).unwrap(), 1);
        assert_eq!(storage.record_recovery_crash(101).unwrap(), 2);
        assert_eq!(storage.record_recovery_crash(102).unwrap(), 3);
        assert_eq!(
            storage.recovery_status(102).unwrap(),
            RecoveryStatus {
                recent_crashes: 3,
                safe_mode: true,
            }
        );
        assert!(storage.recovery_safe_mode().unwrap());
        assert_eq!(storage.recovery_crash_count(102).unwrap(), 3);
        assert_eq!(storage.record_recovery_crash(103).unwrap(), 3);
        assert_eq!(
            storage
                .recovery_crash_count(100 + RECOVERY_CRASH_WINDOW_SECONDS + 4)
                .unwrap(),
            0
        );
        storage.clear_recovery_crashes().unwrap();
        assert_eq!(storage.recovery_crash_count(103).unwrap(), 0);
        assert!(!storage.recovery_safe_mode().unwrap());
    }

    #[test]
    fn recovery_crash_markers_reject_unrepresentable_timestamps() {
        let storage = Storage::open_memory().unwrap();
        assert!(matches!(
            storage.record_recovery_crash(u64::MAX),
            Err(StorageError::InvalidRecoveryTimestamp)
        ));
        assert!(matches!(
            storage.recovery_crash_count(u64::MAX),
            Err(StorageError::InvalidRecoveryTimestamp)
        ));
    }

    #[test]
    fn recovery_crash_markers_survive_storage_reopen() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-recovery-markers-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        {
            let storage = Storage::open(&path).unwrap();
            assert_eq!(storage.record_recovery_crash(timestamp).unwrap(), 1);
            assert_eq!(storage.record_recovery_crash(timestamp + 1).unwrap(), 2);
            assert_eq!(storage.record_recovery_crash(timestamp + 2).unwrap(), 3);
        }
        {
            let storage = Storage::open(&path).unwrap();
            assert_eq!(storage.recovery_crash_count(timestamp + 2).unwrap(), 3);
            assert!(storage.recovery_safe_mode().unwrap());
            storage.clear_recovery_crashes().unwrap();
            assert_eq!(storage.recovery_crash_count(timestamp + 2).unwrap(), 0);
            assert!(!storage.recovery_safe_mode().unwrap());
        }
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn recovery_clear_and_journal_commit_together() {
        let storage = Storage::open_memory().unwrap();
        storage.record_recovery_crash(100).unwrap();
        storage.record_recovery_crash(101).unwrap();
        storage
            .clear_recovery_crashes_and_journal(
                "recovery-clear",
                "recovery.clearSafeMode",
                r#"{"safeMode":false,"recentCrashes":0}"#,
                "request-hash",
            )
            .unwrap();

        assert_eq!(storage.recovery_crash_count(101).unwrap(), 0);
        assert!(!storage.recovery_safe_mode().unwrap());
        assert_eq!(
            storage
                .journal_result_checked("recovery-clear", "request-hash")
                .unwrap()
                .as_deref(),
            Some(r#"{"safeMode":false,"recentCrashes":0}"#)
        );
    }

    #[test]
    fn recovery_clear_does_not_commit_when_journal_is_full() {
        let storage = Storage::open_memory().unwrap();
        storage.record_recovery_crash(100).unwrap();
        storage.record_recovery_crash(101).unwrap();
        storage.record_recovery_crash(102).unwrap();
        for index in 0..MAX_OPERATION_JOURNAL_ENTRIES {
            storage
                .journal_commit(&format!("existing-{index}"), "test", "{}", 0)
                .unwrap();
        }

        assert!(matches!(
            storage.clear_recovery_crashes_and_journal(
                "new-recovery-clear",
                "recovery.clearSafeMode",
                r#"{"safeMode":false,"recentCrashes":0}"#,
                "request-hash",
            ),
            Err(StorageError::JournalLimitReached)
        ));
        assert_eq!(storage.recovery_crash_count(102).unwrap(), 3);
        assert!(storage.recovery_safe_mode().unwrap());
        assert!(storage
            .journal_result("new-recovery-clear")
            .unwrap()
            .is_none());
    }

    #[test]
    fn recovery_retention_prunes_old_markers_but_keeps_safe_mode_latch() {
        let storage = Storage::open_memory().unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        storage
            .record_recovery_crash(now - RECOVERY_CRASH_WINDOW_SECONDS - 1)
            .unwrap();
        storage.record_recovery_crash(now).unwrap();
        storage.record_recovery_crash(now + 1).unwrap();
        storage.record_recovery_crash(now + 2).unwrap();
        assert!(storage.recovery_safe_mode().unwrap());

        storage.prune_expired_recovery().unwrap();
        assert_eq!(storage.recovery_crash_count(now + 2).unwrap(), 3);
        assert!(storage.recovery_safe_mode().unwrap());
    }

    #[test]
    fn opening_corrupt_database_returns_explicit_read_only_error() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-corrupt-storage-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        std::fs::write(&path, b"not a sqlite database").unwrap();
        let result = Storage::open(&path);
        assert!(matches!(result, Err(StorageError::CorruptDatabase(_))));
        assert_eq!(std::fs::read(&path).unwrap(), b"not a sqlite database");
        let _ = std::fs::remove_file(path);
    }

    /// Review 2026-11-01, P2-9: an up-to-date database opens without the
    /// full page scan, while `open_checked` (once per app start) still finds
    /// damage the cheap open cannot see.
    #[test]
    fn only_a_checked_open_scans_every_page_of_a_current_database() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-storage-damaged-pages-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let storage = Storage::open(&path).unwrap();
            storage
                .store_audio_media(
                    "sound",
                    "sound.wav",
                    "wav",
                    &vec![7_u8; 4 * 1024 * 1024],
                    None,
                )
                .unwrap();
            storage
                .connection
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .unwrap();
        }
        // Damage the overflow-page chain of the stored sound.
        let mut bytes = std::fs::read(&path).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle..middle + 64 * 1024].fill(0xff);
        std::fs::write(&path, &bytes).unwrap();
        assert!(Storage::open(&path).is_ok());
        assert!(matches!(
            Storage::open_checked(&path),
            Err(StorageError::CorruptDatabase(_))
        ));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(path.with_extension("sqlite-shm"));
    }

    #[test]
    fn deleting_session_removes_current_and_history_rows() {
        let storage = Storage::open_memory().unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        storage
            .set_plugin_node_state(original.id.as_str(), "fx", "state-solo")
            .unwrap();
        storage
            .set_plugin_node_state(original.id.as_str(), "shared-fx", "state-shared")
            .unwrap();
        storage
            .set_plugin_node_state("another-session", "fx", "state-shared")
            .unwrap();
        storage
            .save_graph_plan(&GraphPlanRecord {
                id: "plan-delete".into(),
                session_id: original.id.as_str().into(),
                base_revision: original.revision,
                candidate: original.clone(),
                expires_at: i64::MAX,
            })
            .unwrap();
        storage
            .save_node_recording_checkpoint(
                original.id.as_str(),
                "node",
                &audiorouter_recording::RecorderController::new().checkpoint(),
            )
            .unwrap();
        assert!(storage.delete_session(&original.id).unwrap());
        assert!(!storage.delete_session(&original.id).unwrap());
        assert!(storage.load_session(&original.id).unwrap().is_none());
        assert!(storage.load_history(&original.id, 10).unwrap().is_empty());
        assert!(storage.load_graph_plan("plan-delete").unwrap().is_none());
        assert!(storage
            .plugin_node_states(original.id.as_str())
            .unwrap()
            .is_empty());
        assert!(!storage.plugin_node_state_in_use("state-solo").unwrap());
        assert!(storage.plugin_node_state_in_use("state-shared").unwrap());
        assert!(storage
            .load_node_recording_checkpoint(original.id.as_str(), "node")
            .unwrap()
            .is_none());
        // Any future session-owned table requires an explicit deletion/keep
        // decision and a fixture here, rather than silently leaking rows.
        let mut tables = storage.connection.prepare("SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) p WHERE m.type = 'table' AND p.name = 'session_id' ORDER BY m.name").unwrap();
        let tables = tables
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            tables,
            [
                "graph_plans",
                "node_recording_checkpoints",
                "plugin_node_states",
                "recordings",
                "session_history"
            ]
        );
    }

    #[test]
    fn deleting_a_session_only_clears_its_own_active_selection() {
        let storage = Storage::open_memory().unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        storage.save_active_session_id(&original.id).unwrap();
        storage.delete_session(&EntityId::new("unrelated")).unwrap();
        assert_eq!(
            storage.load_active_session_id().unwrap(),
            Some(original.id.clone())
        );
        storage.delete_session(&original.id).unwrap();
        assert_eq!(storage.load_active_session_id().unwrap(), None);
    }

    #[test]
    fn session_listing_uses_stable_id_cursors() {
        let storage = Storage::open_memory().unwrap();
        for id in ["a", "b", "c"] {
            let mut value = session();
            value.id = EntityId::new(id);
            storage.save_session(&value).unwrap();
        }
        let first = storage.list_sessions_after(None, 2).unwrap();
        assert_eq!(
            first
                .iter()
                .map(|value| value.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        let second = storage.list_sessions_after(Some("b"), 2).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id.as_str(), "c");
    }

    #[test]
    fn journal_insert_is_idempotent() {
        let storage = Storage::open_memory().unwrap();
        assert!(storage
            .journal_commit("op", "graph.commit", "{\"revision\":1}", 1)
            .unwrap());
        assert!(!storage
            .journal_commit("op", "graph.commit", "{\"revision\":2}", 2)
            .unwrap());
        assert_eq!(
            storage.journal_result("op").unwrap().as_deref(),
            Some("{\"revision\":1}")
        );
    }

    #[test]
    fn operation_journal_rejects_new_keys_at_capacity_but_replays_existing() {
        // A small thread-local cap exercises the refusal without inserting the
        // production bound's rows.
        TEST_JOURNAL_CAPACITY.with(|capacity| capacity.set(8));
        let storage = Storage::open_memory().unwrap();
        for index in 0..8 {
            assert!(storage
                .journal_commit(&format!("journal-{index}"), "graph.commit", "{}", 1)
                .unwrap());
        }
        assert!(matches!(
            storage.journal_commit("journal-overflow", "graph.commit", "{}", 1),
            Err(StorageError::JournalLimitReached)
        ));
        assert!(!storage
            .journal_commit("journal-0", "graph.commit", "different", 2)
            .unwrap());
        TEST_JOURNAL_CAPACITY.with(|capacity| capacity.set(0));
    }

    const _: () = assert!(MAX_OPERATION_JOURNAL_ENTRIES >= 32_768);

    #[test]
    fn operation_journal_accepts_more_than_the_old_small_bound() {
        // A graph edit writes two journal rows. The old 4,096-row bound refused
        // the 2,049th edit; a normal editing day needs far more.
        let storage = Storage::open_memory().unwrap();
        for index in 0..4_097 {
            assert!(
                storage
                    .journal_commit(&format!("day-{index}"), "nodes.set", "{}", 1)
                    .unwrap(),
                "day edit {index} was refused"
            );
        }
        assert!(storage
            .journal_commit("day-last", "nodes.set", "{}", 1)
            .unwrap());
    }

    #[test]
    fn journal_request_hash_replays_only_matching_requests() {
        let storage = Storage::open_memory().unwrap();
        assert!(storage
            .journal_commit_with_hash("hashed", "graph.commit", "result", 1, "hash-a")
            .unwrap());
        assert_eq!(
            storage
                .journal_result_checked("hashed", "hash-a")
                .unwrap()
                .as_deref(),
            Some("result")
        );
        assert!(matches!(
            storage.journal_result_checked("hashed", "hash-b"),
            Err(StorageError::IdempotencyConflict)
        ));
    }

    #[test]
    fn legacy_journal_schema_is_upgraded_with_a_conservative_empty_hash() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-legacy-journal-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE operation_journal (
                        idempotency_key TEXT PRIMARY KEY,
                        operation TEXT NOT NULL,
                        result TEXT NOT NULL,
                        committed_revision INTEGER NOT NULL,
                        created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                    );
                    INSERT INTO operation_journal
                        (idempotency_key, operation, result, committed_revision)
                    VALUES ('legacy', 'graph.commit', 'old-result', 1);",
                )
                .unwrap();
        }
        let storage = Storage::open(&path).unwrap();
        assert_eq!(
            storage.journal_result_checked("legacy", "").unwrap(),
            Some("old-result".into())
        );
        assert!(matches!(
            storage.journal_result_checked("legacy", "new-hash"),
            Err(StorageError::IdempotencyConflict)
        ));
        drop(storage);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn expired_journal_entries_are_pruned_before_replay() {
        let storage = Storage::open_memory().unwrap();
        assert!(storage
            .journal_commit_with_hash("expired", "graph.commit", "old", 1, "hash")
            .unwrap());
        storage
            .connection
            .execute(
                "UPDATE operation_journal SET created_at = datetime('now', '-2 days') WHERE idempotency_key = 'expired'",
                [],
            )
            .unwrap();
        assert_eq!(
            storage.journal_result_checked("expired", "hash").unwrap(),
            None
        );
        assert!(storage
            .journal_commit_with_hash("expired", "graph.commit", "new", 2, "new-hash")
            .unwrap());
    }

    #[test]
    fn reopening_storage_prunes_idle_recovery_rows() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-retention-open-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let storage = Storage::open(&path).unwrap();
            storage
                .journal_commit("idle-journal", "graph.commit", "{}", 1)
                .unwrap();
            storage
                .connection
                .execute(
                    "UPDATE operation_journal SET created_at = datetime('now', '-2 days')",
                    [],
                )
                .unwrap();
            let candidate = session();
            storage
                .save_graph_plan(&GraphPlanRecord {
                    id: "idle-plan".into(),
                    session_id: candidate.id.as_str().into(),
                    base_revision: 0,
                    candidate,
                    expires_at: 0,
                })
                .unwrap();
        }
        let storage = Storage::open(&path).unwrap();
        let journal_count: i64 = storage
            .connection
            .query_row("SELECT COUNT(*) FROM operation_journal", [], |row| {
                row.get(0)
            })
            .unwrap();
        let plan_count: i64 = storage
            .connection
            .query_row("SELECT COUNT(*) FROM graph_plans", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal_count, 0);
        assert_eq!(plan_count, 0);
        drop(storage);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn session_history_keeps_prior_revisions_and_honors_limit() {
        let storage = Storage::open_memory().unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        let mut newer = original.clone();
        newer.revision = 4;
        newer.name = "newer".into();
        storage.save_session(&newer).unwrap();
        let history = storage.load_history(&original.id, 2).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0], newer);
        assert_eq!(history[1], original);
        assert_eq!(storage.load_history(&original.id, 1).unwrap(), vec![newer]);
        assert_eq!(
            storage
                .load_history_before(&original.id, Some(4), 2)
                .unwrap(),
            vec![original]
        );
    }

    #[test]
    fn ordinary_session_history_retains_only_newest_revisions() {
        let storage = Storage::open_memory().unwrap();
        for revision in 0..(audiorouter_domain::MAX_GRAPH_HISTORY_ENTRIES as u64 + 2) {
            let mut value = session();
            value.revision = revision;
            storage.save_session(&value).unwrap();
        }

        let history = storage
            .load_history(&session().id, MAX_SESSION_HISTORY_ITEMS)
            .unwrap();
        assert_eq!(history.len(), audiorouter_domain::MAX_GRAPH_HISTORY_ENTRIES);
        assert_eq!(history.first().unwrap().revision, 101);
        assert_eq!(history.last().unwrap().revision, 2);
        assert_eq!(
            storage
                .connection
                .query_row(
                    "SELECT COUNT(*) FROM session_history WHERE session_id = ?1",
                    params![session().id.as_str()],
                    |row| row.get::<_, usize>(0),
                )
                .unwrap(),
            audiorouter_domain::MAX_GRAPH_HISTORY_ENTRIES
        );
    }

    #[test]
    fn journaled_session_history_retains_only_newest_revisions() {
        let storage = Storage::open_memory().unwrap();
        for revision in 0..(audiorouter_domain::MAX_GRAPH_HISTORY_ENTRIES as u64 + 2) {
            let mut value = session();
            value.revision = revision;
            storage
                .save_session_with_journal(
                    &value,
                    &format!("history-key-{revision}"),
                    "sessions.update",
                    "{}",
                    None,
                )
                .unwrap();
        }

        let history = storage
            .load_history(&session().id, MAX_SESSION_HISTORY_ITEMS)
            .unwrap();
        assert_eq!(history.len(), audiorouter_domain::MAX_GRAPH_HISTORY_ENTRIES);
        assert_eq!(history.first().unwrap().revision, 101);
        assert_eq!(history.last().unwrap().revision, 2);
    }

    #[test]
    fn import_validates_before_writing_and_export_round_trips() {
        let storage = Storage::open_memory().unwrap();
        let original = session();
        let document = serde_json::to_string(&original).unwrap();
        assert_eq!(storage.import_session(&document).unwrap(), original);
        assert_eq!(
            storage.export_session(&original.id).unwrap(),
            Some(document.clone())
        );

        let invalid = document.replace("\"nodes\":[", "\"nodes\":[{");
        assert!(matches!(
            storage.import_session(&invalid),
            Err(StorageError::Json(_)) | Err(StorageError::InvalidSession(_))
        ));
        assert_eq!(
            storage.load_session(&EntityId::new("missing")).unwrap(),
            None
        );
    }

    #[test]
    fn bundle_import_stages_a_valid_session_before_commit() {
        let suffix = format!("audiorouter-bundle-valid-{}", std::process::id());
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        let document = serde_json::to_vec(&session()).unwrap();
        write_bundle(
            &bundle,
            &[
                ("manifest.json", &bundle_manifest()),
                ("session.json", &document),
            ],
        );
        let storage = Storage::open_memory().unwrap();
        let imported = storage.import_bundle(&bundle, &staging).unwrap();
        assert_eq!(imported, session());
        assert_eq!(
            storage.load_session(&EntityId::new("session")).unwrap(),
            Some(session())
        );
        drop(storage);
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn bundle_import_rejects_unknown_required_node_type_before_commit() {
        let suffix = format!("audiorouter-bundle-node-type-{}", std::process::id());
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        let manifest = serde_json::to_vec(&serde_json::json!({
            "format": "audiorouter.session",
            "schemaVersion": 1,
            "graphPath": "session.json",
            "assets": [],
            "requiredNodeTypes": [{"type": "future-node", "version": 1}]
        }))
        .unwrap();
        let document = serde_json::to_vec(&session()).unwrap();
        write_bundle(
            &bundle,
            &[("manifest.json", &manifest), ("session.json", &document)],
        );
        let storage = Storage::open_memory().unwrap();
        let error = storage.import_bundle(&bundle, &staging);
        assert!(
            matches!(error, Err(StorageError::InvalidBundle(message)) if message.contains("required node type"))
        );
        assert!(storage
            .load_session(&EntityId::new("session"))
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn session_file_carries_imported_audio_and_plugin_state_to_another_database() {
        let root =
            std::env::temp_dir().join(format!("audiorouter-session-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (source_dir, target_dir) = (root.join("source"), root.join("target"));
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();
        let source = Storage::open(source_dir.join("audiorouter.db")).unwrap();
        let mut original = session();
        original.nodes[0].kind = NodeKind::AudioFile;
        original.nodes[0]
            .parameters
            .insert("mediaId".into(), Value::String("media-1".into()));
        original.nodes.push(Node {
            id: EntityId::new("fx"),
            kind: NodeKind::Plugin,
            type_version: 1,
            name: "ReaFIR".into(),
            enabled: true,
            bypass: false,
            parameters: [
                ("stateId".to_string(), Value::String("state-1".into())),
                ("format".to_string(), Value::String("vst2".into())),
                (
                    "path".to_string(),
                    Value::String("C:\\Plugins\\reafir.dll".into()),
                ),
            ]
            .into_iter()
            .collect(),
            ports: vec![],
        });
        source.save_session(&original).unwrap();
        source
            .store_audio_media("media-1", "voice.wav", "wav", b"RIFF-voice", None)
            .unwrap();
        let state_bytes = b"plugin-chunk".to_vec();
        let state_path = source.plugin_state_directory().unwrap().join("state-1.bin");
        std::fs::write(&state_path, &state_bytes).unwrap();
        source
            .save_plugin_state(&PluginStateRecord {
                id: "state-1".into(),
                plugin_id: "vst2-reafir".into(),
                plugin_sha256: "a".repeat(64),
                version: 1,
                path: state_path.to_string_lossy().into_owned(),
                state_sha256: lower_hex(&Sha256::digest(&state_bytes)),
                size_bytes: state_bytes.len() as u64,
            })
            .unwrap();
        let bundle = root.join("my-setup.audiorouter");
        source.export_bundle(&original.id, &bundle).unwrap();

        let target = Storage::open(target_dir.join("audiorouter.db")).unwrap();
        let (imported, report) = target
            .read_session_bundle(&bundle, root.join("staging"))
            .unwrap();
        assert_eq!(imported, original);
        assert_eq!(
            report,
            BundleImportReport {
                media_restored: 1,
                plugin_states_restored: 1,
                missing_assets: 0
            }
        );
        assert_eq!(
            target.load_audio_media("media-1").unwrap(),
            Some(("voice.wav".into(), "wav".into(), b"RIFF-voice".to_vec()))
        );
        let restored = target.list_plugin_states(None).unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(std::fs::read(&restored[0].path).unwrap(), state_bytes);
        assert!(restored[0].path.starts_with(&*target_dir.to_string_lossy()));
        // A second import keeps what is already there and still returns the session.
        let (_, again) = target
            .read_session_bundle(&bundle, root.join("staging"))
            .unwrap();
        assert_eq!(again, BundleImportReport::default());
        drop((source, target));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn plugin_node_states_record_the_latest_capture_and_travel_in_session_files() {
        let root =
            std::env::temp_dir().join(format!("audiorouter-node-states-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let storage = Storage::open(root.join("db.sqlite")).unwrap();
        assert_eq!(storage.plugin_node_state("s", "fx").unwrap(), None);
        assert_eq!(
            storage.set_plugin_node_state("s", "fx", "auto-1").unwrap(),
            None
        );
        assert_eq!(
            storage.set_plugin_node_state("s", "fx", "auto-1").unwrap(),
            None,
            "same state is not a replacement"
        );
        assert_eq!(
            storage.set_plugin_node_state("s", "fx", "auto-2").unwrap(),
            Some("auto-1".into())
        );
        assert_eq!(
            storage.plugin_node_state("s", "fx").unwrap(),
            Some("auto-2".into())
        );
        assert!(!storage.plugin_node_state_in_use("auto-1").unwrap());
        storage
            .set_plugin_node_state("copy", "fx", "auto-2")
            .unwrap();
        assert!(storage.plugin_node_state_in_use("auto-2").unwrap());
        assert_eq!(
            storage.plugin_node_states("s").unwrap(),
            vec![("fx".to_string(), "auto-2".to_string())]
        );

        // A session file carries the latest capture as the node's stateId.
        let mut original = session();
        original.nodes.push(Node {
            id: EntityId::new("fx"),
            kind: NodeKind::Plugin,
            type_version: 1,
            name: "ReaComp".into(),
            enabled: true,
            bypass: false,
            parameters: [("format".to_string(), Value::String("vst2".into()))]
                .into_iter()
                .collect(),
            ports: vec![],
        });
        storage.save_session(&original).unwrap();
        storage
            .set_plugin_node_state(original.id.as_str(), "fx", "auto-3")
            .unwrap();
        let bundle = root.join("setup.audiorouter");
        storage.export_bundle(&original.id, &bundle).unwrap();
        let target = Storage::open(root.join("other.sqlite")).unwrap();
        let (imported, _) = target
            .read_session_bundle(&bundle, root.join("staging"))
            .unwrap();
        let fx = imported
            .nodes
            .iter()
            .find(|node| node.id.as_str() == "fx")
            .unwrap();
        assert_eq!(
            fx.parameters.get("stateId"),
            Some(&Value::String("auto-3".into()))
        );
        assert!(
            storage
                .load_session(&original.id)
                .unwrap()
                .unwrap()
                .nodes
                .iter()
                .all(|node| !node.parameters.contains_key("stateId")),
            "the saved session is unchanged"
        );
        drop((storage, target));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bundle_file_work_runs_without_the_connection() {
        // The control thread also pumps audio, so it hands the slow part of a
        // session-file export or import (ZIP, hashing, asset files) to another
        // thread. That part must not need the (non-Sync) connection.
        fn assert_send<T: Send + 'static>() {}
        assert_send::<PreparedBundleExport>();
        assert_send::<StagedSessionBundle>();
        let root =
            std::env::temp_dir().join(format!("audiorouter-bundle-split-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = Storage::open(root.join("source.db")).unwrap();
        let mut original = session();
        original.nodes[0].kind = NodeKind::AudioFile;
        original.nodes[0]
            .parameters
            .insert("mediaId".into(), Value::String("media-1".into()));
        source.save_session(&original).unwrap();
        source
            .store_audio_media("media-1", "voice.wav", "wav", b"RIFF-voice", None)
            .unwrap();
        let bundle = root.join("setup.audiorouter");
        let prepared = source.prepare_bundle_export(&original.id).unwrap();
        let written = {
            let bundle = bundle.clone();
            std::thread::spawn(move || prepared.write(bundle))
                .join()
                .unwrap()
        };
        written.unwrap();
        assert!(matches!(
            source
                .prepare_bundle_export(&original.id)
                .unwrap()
                .write(&bundle),
            Err(StorageError::InvalidBackupPath(_))
        ));

        let staging = root.join("staging");
        let staged = {
            let (bundle, staging) = (bundle.clone(), staging.clone());
            std::thread::spawn(move || Storage::stage_session_bundle(bundle, staging))
                .join()
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            std::fs::read_dir(&staging).unwrap().count(),
            0,
            "staging copy removed before the database step"
        );
        let target = Storage::open(root.join("target.db")).unwrap();
        let (imported, report) = target.restore_session_bundle(staged).unwrap();
        assert_eq!(imported, original);
        assert_eq!(report.media_restored, 1);
        assert_eq!(report.missing_assets, 0);
        assert_eq!(
            target.load_audio_media("media-1").unwrap(),
            Some(("voice.wav".into(), "wav".into(), b"RIFF-voice".to_vec()))
        );
        drop((source, target));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn soundboard_media_is_kept_and_carried_in_bundles() {
        let source = Storage::open_memory().unwrap();
        for id in ["pad", "set"] {
            source
                .store_audio_media(id, "sound.wav", "wav", b"sound", Some(i64::MAX))
                .unwrap();
        }
        let mut original = session();
        original.nodes[0].kind = NodeKind::Soundboard;
        original.nodes[0].parameters = serde_json::from_value(serde_json::json!({
            "slot1MediaId": "pad", "slot2Set": ["set", "lib:fixture"],
            "slot3MediaId": "missing"
        }))
        .unwrap();
        source.save_session(&original).unwrap();
        for id in ["pad", "set"] {
            let expiry: Option<i64> = source
                .connection
                .query_row(
                    "SELECT expires_at FROM audio_media WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(expiry, None, "{id}");
        }
        let prepared = source.prepare_bundle_export(&original.id).unwrap();
        let root =
            std::env::temp_dir().join(format!("audiorouter-board-bundle-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let bundle = root.join("board.audiorouter");
        prepared.write(&bundle).unwrap();
        let target = Storage::open_memory().unwrap();
        let staged = Storage::stage_session_bundle(&bundle, root.join("staging")).unwrap();
        let (_, report) = target.restore_session_bundle(staged).unwrap();
        assert_eq!(report.media_restored, 2);
        assert_eq!(report.missing_assets, 1);
        for id in ["pad", "set"] {
            assert!(target.load_audio_media(id).unwrap().is_some(), "{id}");
        }
        std::fs::remove_file(bundle).unwrap();
        // Only files owned by this test are removed; no recursive traversal.
        std::fs::remove_dir(root.join("staging")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn bundle_export_round_trips_and_never_overwrites() {
        let suffix = format!("audiorouter-bundle-export-{}", std::process::id());
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        let original = session();
        let storage = Storage::open_memory().unwrap();
        storage.save_session(&original).unwrap();
        storage.export_bundle(&original.id, &bundle).unwrap();
        assert!(matches!(
            storage.export_bundle(&original.id, &bundle),
            Err(StorageError::InvalidBackupPath(_))
        ));
        let imported_storage = Storage::open_memory().unwrap();
        assert_eq!(
            imported_storage.import_bundle(&bundle, &staging).unwrap(),
            original
        );
        std::fs::remove_file(&bundle).unwrap();
        let dangling_target = std::env::temp_dir().join(format!("{suffix}-missing.audiorouter"));
        let _ = std::fs::remove_file(&dangling_target);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(&dangling_target, &bundle);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&dangling_target, &bundle);
        if link_result.is_ok() {
            assert!(matches!(
                storage.export_bundle(&original.id, &bundle),
                Err(StorageError::InvalidBackupPath(_))
            ));
            std::fs::remove_file(&bundle).unwrap();
        }
        let _ = std::fs::remove_file(dangling_target);
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn bundle_import_rejects_traversal_without_writing_outside_staging() {
        let suffix = format!("audiorouter-bundle-traversal-{}", std::process::id());
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let outside = std::env::temp_dir().join(format!("{suffix}-outside.txt"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        write_bundle(&bundle, &[("../outside.txt", b"must not escape")]);
        let error = Storage::open_memory()
            .unwrap()
            .import_bundle(&bundle, &staging);
        assert!(matches!(error, Err(StorageError::InvalidBundle(_))));
        assert!(!outside.exists());
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn bundle_import_rejects_oversized_assets_before_extraction() {
        let suffix = format!("audiorouter-bundle-size-{}", std::process::id());
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        let oversized = vec![0u8; MAX_BUNDLE_ASSET_BYTES as usize + 1];
        write_bundle(&bundle, &[("asset.bin", &oversized)]);
        let error = Storage::open_memory()
            .unwrap()
            .import_bundle(&bundle, &staging);
        assert!(matches!(error, Err(StorageError::DocumentTooLarge { .. })));
        assert_eq!(std::fs::read_dir(&staging).unwrap().count(), 0);
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn bundle_import_rejects_asset_hash_mismatch_before_commit() {
        let suffix = format!("audiorouter-bundle-hash-{}", std::process::id());
        let bundle = std::env::temp_dir().join(format!("{suffix}.audiorouter"));
        let staging = std::env::temp_dir().join(format!("{suffix}-staging"));
        let _ = std::fs::remove_file(&bundle);
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging).unwrap();
        let manifest = serde_json::to_vec(&serde_json::json!({
            "format": "audiorouter.session",
            "schemaVersion": 1,
            "graphPath": "session.json",
            "assets": [{"path": "state.bin", "size": 5, "sha256": "00".repeat(32)}]
        }))
        .unwrap();
        let document = serde_json::to_vec(&session()).unwrap();
        write_bundle(
            &bundle,
            &[
                ("manifest.json", &manifest),
                ("session.json", &document),
                ("state.bin", b"state"),
            ],
        );
        let storage = Storage::open_memory().unwrap();
        let error = storage.import_bundle(&bundle, &staging);
        assert!(
            matches!(error, Err(StorageError::InvalidBundle(message)) if message.contains("hash mismatch"))
        );
        assert!(storage
            .load_session(&EntityId::new("session"))
            .unwrap()
            .is_none());
        let _ = std::fs::remove_file(bundle);
        let _ = std::fs::remove_dir_all(staging);
    }

    #[test]
    fn online_backup_round_trips_a_live_database() {
        let suffix = format!("audiorouter-storage-backup-{}", std::process::id());
        let source = std::env::temp_dir().join(format!("{suffix}-source.sqlite"));
        let destination = std::env::temp_dir().join(format!("{suffix}-destination.sqlite"));
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_file(&destination);
        let storage = Storage::open(&source).unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        storage.backup_to(&destination).unwrap();
        let backup = Storage::open(&destination).unwrap();
        assert_eq!(backup.load_session(&original.id).unwrap(), Some(original));
        drop(backup);
        drop(storage);
        let _ = std::fs::remove_file(source);
        let _ = std::fs::remove_file(destination);
    }

    #[test]
    fn failed_backup_never_publishes_a_partial_retention_candidate() {
        let root =
            std::env::temp_dir().join(format!("audiorouter-backup-failure-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let destination = root.join("audiorouter-backup-failed.sqlite");
        let result = write_backup(&destination, |path| {
            std::fs::write(path, b"partially copied database")?;
            Err(StorageError::Io(std::io::Error::other(
                "injected disk failure",
            )))
        });
        assert!(result.is_err());
        assert!(
            !destination.exists(),
            "failed output must never enter retention"
        );
        assert_eq!(
            std::fs::read_dir(&root).unwrap().count(),
            0,
            "ordinary failures clean staging files"
        );
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn backup_publication_preserves_competing_destination_and_rejects_invalid_copy() {
        let root =
            std::env::temp_dir().join(format!("audiorouter-backup-publish-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let destination = root.join("audiorouter-backup-race.sqlite");
        let result = write_backup(&destination, |path| {
            let connection = Connection::open(path)?;
            connection.execute_batch("CREATE TABLE fixture(value INTEGER);")?;
            drop(connection);
            // Another actor wins after destination validation, before publish.
            std::fs::write(&destination, b"another actor's backup")?;
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"another actor's backup"
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_file(&destination).unwrap();
        assert!(write_backup(&destination, |path| {
            std::fs::write(path, b"not a SQLite database")?;
            Ok(())
        })
        .is_err());
        assert!(!destination.exists());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn backup_size_validation_removes_oversized_output() {
        let destination = std::env::temp_dir().join(format!(
            "audiorouter-storage-oversized-backup-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&destination);
        let file = File::create(&destination).unwrap();
        file.set_len(MAX_BACKUP_BYTES + 1).unwrap();
        drop(file);

        assert!(matches!(
            validate_backup_size(&destination),
            Err(StorageError::DocumentTooLarge { bytes, maximum })
                if bytes == (MAX_BACKUP_BYTES + 1) as usize
                    && maximum == MAX_BACKUP_BYTES as usize
        ));
        assert!(!destination.exists());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a real OneDrive placeholder root; metadata-only qualification"]
    fn real_onedrive_root_is_accepted_by_storage_path_policies() {
        let root = std::path::PathBuf::from(
            std::env::var_os("OneDrive").expect("OneDrive must be configured"),
        );
        assert!(!path_has_reparse_ancestor(&root));
        let destination = root.join(format!(
            "audiorouter-policy-probe-{}.sqlite",
            std::process::id()
        ));
        validate_backup_destination(&destination, None).unwrap();
        validate_bundle_destination(&root.join(format!(
            "audiorouter-policy-probe-{}.audiorouter",
            std::process::id()
        )))
        .unwrap();
        assert!(
            !destination.exists(),
            "policy qualification must not create files"
        );
    }

    #[test]
    fn diagnostic_inventory_is_read_only_and_never_migrates_or_creates() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-inventory-{}.sqlite",
            std::process::id()
        ));
        assert!(!path.exists());
        assert!(Storage::read_session_inventory(&path).is_err());
        assert!(!path.exists());
        let storage = Storage::open(&path).unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        // A diagnostic read must not repair an older migration marker.
        storage
            .connection
            .execute("DELETE FROM schema_migrations", [])
            .unwrap();
        assert_eq!(
            Storage::read_session_inventory(&path).unwrap(),
            vec![original]
        );
        let count: i64 = storage
            .connection
            .query_row("SELECT count(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        drop(storage);
        std::fs::remove_file(path).unwrap();
    }

    /// RES-1: the daily backup runs beside the backend's own connection. It
    /// must finish while that connection writes, holding committed data only.
    #[test]
    fn a_backup_completes_beside_an_open_write_and_holds_committed_data() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-storage-backup-beside-write-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("source.sqlite");
        let backup = directory.join("backup.sqlite");
        let restored = directory.join("restored.sqlite");
        let writer = Storage::open(&source).unwrap();
        writer
            .store_audio_media("committed", "committed.wav", "wav", &[1, 2, 3], None)
            .unwrap();
        // An uncommitted write of the backend's connection is in progress.
        writer.connection.execute_batch("BEGIN IMMEDIATE;").unwrap();
        writer
            .store_audio_media("uncommitted", "uncommitted.wav", "wav", &[4, 5, 6], None)
            .unwrap();
        Storage::backup_database(&source, &backup).unwrap();
        writer.connection.execute_batch("ROLLBACK;").unwrap();
        drop(writer);
        Storage::restore_backup(&backup, &restored).unwrap();
        let storage = Storage::open(&restored).unwrap();
        assert!(storage.load_audio_media("committed").unwrap().is_some());
        assert!(storage.load_audio_media("uncommitted").unwrap().is_none());
        drop(storage);
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// Review 2026-11-01, P2-7: imported audio lives in the database, so a
    /// library past the 100 MiB configuration budget must still back up and
    /// restore with its bytes intact.
    #[test]
    fn backups_carry_an_audio_library_past_the_configuration_budget() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-storage-large-backup-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("source.sqlite");
        let backup = directory.join("backup.sqlite");
        let restored = directory.join("restored.sqlite");
        let first = vec![0x5a_u8; 60 * 1024 * 1024];
        let second = vec![0xa5_u8; 60 * 1024 * 1024];
        {
            let storage = Storage::open(&source).unwrap();
            storage
                .store_audio_media("first", "first.wav", "wav", &first, None)
                .unwrap();
            storage
                .store_audio_media("second", "second.wav", "wav", &second, None)
                .unwrap();
        }
        assert!(std::fs::metadata(&source).unwrap().len() > MAX_CONFIGURATION_BACKUP_BYTES);
        Storage::backup_database(&source, &backup).unwrap();
        Storage::restore_backup(&backup, &restored).unwrap();
        let storage = Storage::open(&restored).unwrap();
        assert_eq!(storage.load_audio_media("first").unwrap().unwrap().2, first);
        assert_eq!(
            storage.load_audio_media("second").unwrap().unwrap().2,
            second
        );
        drop(storage);
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// Backing up a database file opens it read-only: an older or foreign
    /// database is copied as it is, not migrated first (review 2026-11-01).
    #[test]
    fn file_backup_does_not_migrate_its_source() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-storage-readonly-backup-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let source = directory.join("old.sqlite");
        let backup = directory.join("backup.sqlite");
        Connection::open(&source)
            .unwrap()
            .execute_batch("CREATE TABLE legacy(value INTEGER); INSERT INTO legacy VALUES (7);")
            .unwrap();
        let before = std::fs::read(&source).unwrap();
        Storage::backup_database(&source, &backup).unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), before);
        let copy = Connection::open(&backup).unwrap();
        let tables: Vec<String> = copy
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(tables, ["legacy"]);
        drop(copy);
        assert!(matches!(
            Storage::backup_database(&source, &backup),
            Err(StorageError::InvalidBackupPath(_))
        ));
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn desktop_daily_backups_are_idempotent_and_retain_ten_days() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-daily-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let database = directory.join("state.sqlite");
        let storage = Storage::open(&database).unwrap();
        for day in 1..=11 {
            Storage::ensure_daily_backup(&database, day * 86_400).unwrap();
            Storage::ensure_daily_backup(&database, day * 86_400 + 60).unwrap();
        }
        let backups = Storage::recovery_backup_directory(&database);
        let files: Vec<_> = std::fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(files.len(), 10);
        assert!(!backups
            .join("audiorouter-backup-0000000001.sqlite")
            .exists());
        assert!(backups
            .join("audiorouter-backup-0000000011.sqlite")
            .exists());
        for path in files {
            Storage::backup_database(&path, directory.join("validate.sqlite")).unwrap();
            std::fs::remove_file(directory.join("validate.sqlite")).unwrap();
            std::fs::remove_file(path).unwrap();
        }
        drop(storage);
        std::fs::remove_file(database).unwrap();
        std::fs::remove_dir(backups).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn inspecting_an_oversized_backup_never_deletes_it() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-oversized-recovery-{}-{}.sqlite",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        file.set_len(MAX_BACKUP_BYTES + 1).unwrap();
        drop(file);
        assert!(matches!(
            Storage::validate_recovery_backup(&path),
            Err(StorageError::DocumentTooLarge { .. })
        ));
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            MAX_BACKUP_BYTES + 1
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn migration_preserves_the_old_schema_before_any_changes() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-premigration-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let database = directory.join("state.sqlite");
        Connection::open(&database).unwrap().execute_batch(
            "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY); INSERT INTO schema_migrations VALUES(1);"
        ).unwrap();
        let storage = Storage::open(&database).unwrap();
        let backups = Storage::recovery_backup_directory(&database);
        let backup = std::fs::read_dir(&backups)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let old = Connection::open(&backup).unwrap();
        let version: i64 = old
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, 1);
        let tables: i64 = old
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 1);
        drop(old);
        drop(storage);
        std::fs::remove_file(backup).unwrap();
        std::fs::remove_file(database).unwrap();
        std::fs::remove_dir(backups).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    /// STATE-07: a version 4 database upgrades to version 5 through the
    /// versioned path (integrity check + pre-migration backup), keeps its
    /// legacy recovery rows, and gains the node-checkpoint table even when
    /// upgrading directly to the latest schema. The backup is the before image.
    #[test]
    fn version_four_database_upgrades_to_node_checkpoint_namespace() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-v4-upgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let database = directory.join("state.sqlite");
        let checkpoint = audiorouter_recording::RecorderController::new()
            .checkpoint_json()
            .unwrap();
        {
            let old = Connection::open(&database).unwrap();
            old.execute_batch(
                "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY);
                 INSERT INTO schema_migrations VALUES(4);
                 CREATE TABLE recording_checkpoints(
                     recording_id TEXT PRIMARY KEY,
                     checkpoint TEXT NOT NULL,
                     updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                 );",
            )
            .unwrap();
            old.execute(
                "INSERT INTO recording_checkpoints(recording_id, checkpoint) VALUES (?1, ?2)",
                params!["legacy", checkpoint],
            )
            .unwrap();
        }
        let storage = Storage::open(&database).unwrap();
        let version: i64 = storage
            .connection
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(version, MAX_SCHEMA_VERSION);
        let node_table: i64 = storage
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'
                 AND name='node_recording_checkpoints'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(node_table, 1);
        assert!(storage
            .load_recording_checkpoint("legacy")
            .unwrap()
            .is_some());
        let (ids, _) = storage.list_any_recording_checkpoint_ids(None, 10).unwrap();
        assert!(ids.contains(&"rec:legacy".to_owned()));
        // The pre-migration backup is the untouched version 4 before image.
        let backup = Storage::recovery_backup_directory(&database).join(format!(
            "audiorouter-pre-migration-0004-to-{MAX_SCHEMA_VERSION:04}.sqlite"
        ));
        assert!(
            backup.exists(),
            "a v4 upgrade must keep a pre-migration backup"
        );
        let before = Connection::open(&backup).unwrap();
        let before_version: i64 = before
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(before_version, 4);
        let before_node_table: i64 = before
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'
                 AND name='node_recording_checkpoints'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(before_node_table, 0);
        drop(before);
        drop(storage);
        std::fs::remove_file(backup).unwrap();
        std::fs::remove_dir(Storage::recovery_backup_directory(&database)).unwrap();
        std::fs::remove_file(&database).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn version_five_enrollments_upgrade_with_a_restorable_before_image() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-v5-enrollment-upgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let database = directory.join("state.sqlite");
        // The v5 application tables used by this migration, without any v6
        // table or triggers. Keep the old writer open to include WAL contents
        // that haven't reached the main file in the backup.
        let old = Connection::open(&database).unwrap();
        old.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
             INSERT INTO schema_migrations(version) VALUES(1), (2), (3), (4), (5);
             CREATE TABLE sessions(id TEXT PRIMARY KEY, revision INTEGER NOT NULL, document TEXT NOT NULL);
             CREATE TABLE control_settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE client_enrollments(
                 client_id TEXT PRIMARY KEY,
                 role TEXT NOT NULL CHECK(role IN ('observer', 'editor', 'operator')),
                 revoked INTEGER NOT NULL DEFAULT 0 CHECK(revoked IN (0, 1)),
                 created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 revoked_at TEXT
             );
             INSERT INTO client_enrollments(client_id, role, revoked, revoked_at)
                 VALUES('active', 'operator', 0, NULL), ('revoked', 'editor', 1, '2026-12-01 10:00:00');
             INSERT INTO control_settings VALUES('clientRecording:active', 'true');",
        ).unwrap();
        let version = |connection: &Connection| {
            connection
                .query_row::<i64, _, _>("SELECT MAX(version) FROM schema_migrations", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        assert_eq!(version(&old), 5);
        let upgraded = Storage::open(&database).unwrap();
        assert_eq!(version(&upgraded.connection), 6);
        let rows = upgraded.list_client_access_records().unwrap();
        assert!(rows.iter().all(|row| row
            .enrollment_version
            .as_ref()
            .is_some_and(|token| token.len() == 32)));
        assert_ne!(rows[0].enrollment_version, rows[1].enrollment_version);
        assert_eq!(
            (
                &rows[0].client_id[..],
                &rows[0].role[..],
                rows[0].revoked,
                rows[0].allow_recording
            ),
            ("active", "operator", false, true)
        );
        assert_eq!(
            (
                &rows[1].client_id[..],
                &rows[1].role[..],
                rows[1].revoked,
                rows[1].allow_recording
            ),
            ("revoked", "editor", true, false)
        );

        // The migration backfill is one-time, and the backup keeps the old
        // version even after later edits and a reopen of the upgraded database.
        let backup_dir = Storage::recovery_backup_directory(&database);
        let backup = backup_dir.join("audiorouter-pre-migration-0005-to-0006.sqlite");
        let backup_bytes = std::fs::read(&backup).unwrap();
        upgraded.revoke_client_enrollment("active").unwrap();
        drop(upgraded);
        drop(old);
        let reopened = Storage::open(&database).unwrap();
        assert_eq!(
            reopened
                .load_client_access_record("revoked")
                .unwrap()
                .unwrap()
                .enrollment_version,
            rows[1].enrollment_version
        );
        assert_eq!(std::fs::read(&backup).unwrap(), backup_bytes);

        let raw_restore = directory.join("raw-restore.sqlite");
        Storage::validate_recovery_backup(&backup).unwrap();
        Storage::restore_backup(&backup, &raw_restore).unwrap();
        let previous = Connection::open(&raw_restore).unwrap();
        assert_eq!(version(&previous), 5);
        let generation_objects: usize = previous.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'client_enrollment_generation%'", [], |row| row.get(0)
        ).unwrap();
        assert_eq!(generation_objects, 0);
        assert_eq!(
            Storage::read_client_enrollment(&raw_restore, "active").unwrap(),
            Some(("operator".into(), false))
        );
        assert_eq!(
            Storage::read_client_enrollment(&raw_restore, "revoked").unwrap(),
            Some(("editor".into(), true))
        );
        let recording: String = previous
            .query_row(
                "SELECT value FROM control_settings WHERE key = 'clientRecording:active'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recording, "true");
        drop(previous);
        drop(reopened);
        // Opening a staged copy with the newer app migrates it before desktop
        // recovery clears old grants. A raw restore is not a safe downgrade.
        let recovered = Storage::open(&raw_restore).unwrap();
        assert_eq!(version(&recovered.connection), 6);
        recovered.prepare_desktop_restore().unwrap();
        assert!(recovered.list_client_access_records().unwrap().is_empty());
        assert!(recovered.load_privacy_mute().unwrap());
        recovered
            .save_client_enrollment("active", "observer")
            .unwrap();
        assert!(!recovered.load_client_recording_allowed("active").unwrap());
        drop(recovered);
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// 2026-10-07 review P1-3: commits run on the audio service thread, and a
    /// second process got an immediate "database is locked".
    #[test]
    fn file_databases_use_a_write_ahead_log_and_wait_for_a_busy_writer() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-storage-wal-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        assert_eq!(storage.journal_mode().unwrap(), "wal");
        assert_eq!(
            Storage::open_memory().unwrap().journal_mode().unwrap(),
            "memory"
        );

        // Another process holds the write lock for 300 ms; this writer waits
        // for it instead of failing.
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN IMMEDIATE;").unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            other.execute_batch("COMMIT;").unwrap();
        });
        let original = session();
        storage.save_session(&original).unwrap();
        releaser.join().unwrap();
        assert_eq!(storage.load_session(&original.id).unwrap(), Some(original));
        drop(storage);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn restore_backup_requires_new_destination_and_round_trips_data() {
        let suffix = format!("audiorouter-storage-restore-{}", std::process::id());
        let source = std::env::temp_dir().join(format!("{suffix}-source.sqlite"));
        let backup = std::env::temp_dir().join(format!("{suffix}-backup.sqlite"));
        let restored = std::env::temp_dir().join(format!("{suffix}-restored.sqlite"));
        for path in [&source, &backup, &restored] {
            let _ = std::fs::remove_file(path);
        }
        let storage = Storage::open(&source).unwrap();
        let original = session();
        storage.save_session(&original).unwrap();
        storage.backup_to(&backup).unwrap();
        Storage::restore_backup(&backup, &restored).unwrap();
        let restored_storage = Storage::open(&restored).unwrap();
        assert_eq!(
            restored_storage.load_session(&original.id).unwrap(),
            Some(original)
        );
        assert!(matches!(
            Storage::restore_backup(&backup, &restored),
            Err(StorageError::InvalidBackupPath(_))
        ));
        drop(restored_storage);
        std::fs::remove_file(&restored).unwrap();
        let dangling_target = std::env::temp_dir().join(format!("{suffix}-missing.sqlite"));
        let _ = std::fs::remove_file(&dangling_target);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(&dangling_target, &restored);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&dangling_target, &restored);
        if link_result.is_ok() {
            assert!(matches!(
                Storage::restore_backup(&backup, &restored),
                Err(StorageError::InvalidBackupPath(_))
            ));
            std::fs::remove_file(&restored).unwrap();
        }
        let _ = std::fs::remove_file(dangling_target);
        drop(storage);
        for path in [&source, &backup, &restored] {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn backup_rejects_relative_missing_parent_and_live_database_targets() {
        let suffix = format!("audiorouter-storage-policy-{}", std::process::id());
        let source = std::env::temp_dir().join(format!("{suffix}-source.sqlite"));
        let missing = std::env::temp_dir()
            .join(format!("{suffix}-missing"))
            .join("backup.sqlite");
        let _ = std::fs::remove_file(&source);
        let _ = std::fs::remove_dir_all(missing.parent().unwrap());
        let storage = Storage::open(&source).unwrap();
        assert!(matches!(
            storage.backup_to("relative.sqlite"),
            Err(StorageError::InvalidBackupPath(_))
        ));
        assert!(matches!(
            storage.backup_to(&missing),
            Err(StorageError::InvalidBackupPath(_))
        ));
        assert!(matches!(
            storage.backup_to(&source),
            Err(StorageError::InvalidBackupPath(_))
        ));
        drop(storage);
        let _ = std::fs::remove_file(source);
    }

    #[test]
    fn backup_never_overwrites_an_existing_recovery_copy() {
        let suffix = format!("audiorouter-storage-backup-existing-{}", std::process::id());
        let source = std::env::temp_dir().join(format!("{suffix}-source.sqlite"));
        let destination = std::env::temp_dir().join(format!("{suffix}-destination.sqlite"));
        for path in [&source, &destination] {
            let _ = std::fs::remove_file(path);
        }
        let storage = Storage::open(&source).unwrap();
        storage.save_session(&session()).unwrap();
        std::fs::write(&destination, b"preserve this recovery copy").unwrap();
        assert!(matches!(
            storage.backup_to(&destination),
            Err(StorageError::InvalidBackupPath(message)) if message.contains("must not already exist")
        ));
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"preserve this recovery copy"
        );
        std::fs::remove_file(&destination).unwrap();
        let dangling_target = std::env::temp_dir().join(format!("{suffix}-missing.sqlite"));
        let _ = std::fs::remove_file(&dangling_target);
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_file(&dangling_target, &destination);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&dangling_target, &destination);
        if link_result.is_ok() {
            assert!(matches!(
                storage.backup_to(&destination),
                Err(StorageError::InvalidBackupPath(message))
                    if message.contains("symbolic link")
            ));
            std::fs::remove_file(&destination).unwrap();
        }
        drop(storage);
        let _ = std::fs::remove_file(source);
        let _ = std::fs::remove_file(dangling_target);
        let _ = std::fs::remove_file(destination);
    }

    #[test]
    fn recovery_retention_keeps_newest_daily_and_all_pre_migration_backups() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-storage-retention-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir(&directory).unwrap();
        for index in 1..=12 {
            std::fs::write(
                directory.join(format!("audiorouter-backup-202609{:02}.sqlite", index)),
                [index as u8],
            )
            .unwrap();
        }
        let pre_migration = directory.join("audiorouter-pre-migration-20260901.sqlite");
        let unrelated = directory.join("notes.txt");
        std::fs::write(&pre_migration, b"keep").unwrap();
        std::fs::write(&unrelated, b"keep").unwrap();

        let removed = Storage::prune_recovery_backups(&directory).unwrap();
        assert_eq!(removed.len(), 2);
        assert!(!directory
            .join("audiorouter-backup-20260901.sqlite")
            .exists());
        assert!(!directory
            .join("audiorouter-backup-20260902.sqlite")
            .exists());
        assert!(directory
            .join("audiorouter-backup-20260903.sqlite")
            .exists());
        assert!(directory
            .join("audiorouter-backup-20260912.sqlite")
            .exists());
        assert!(pre_migration.exists());
        assert!(unrelated.exists());
        assert!(matches!(
            Storage::prune_recovery_backups("relative"),
            Err(StorageError::InvalidBackupPath(message))
                if message.contains("must be absolute")
        ));

        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn recovery_retention_rejects_oversized_directories_before_deletion() {
        let directory = std::env::temp_dir().join(format!(
            "audiorouter-storage-retention-limit-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir(&directory).unwrap();
        for index in 0..=MAX_RECOVERY_DIRECTORY_ENTRIES {
            std::fs::write(directory.join(format!("entry-{index}")), [0u8]).unwrap();
        }
        let candidate = directory.join("audiorouter-backup-20260901.sqlite");
        std::fs::write(&candidate, [1u8]).unwrap();

        assert!(matches!(
            Storage::prune_recovery_backups(&directory),
            Err(StorageError::InvalidBackupPath(message))
                if message == "backup retention directory exceeds 1024 entries"
        ));
        assert!(candidate.exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn live_wav_worker_persists_each_committed_boundary_to_storage() {
        let storage = Storage::open_memory().unwrap();
        let writer =
            WavWriter::new(Cursor::new(Vec::new()), WavFormat::Pcm16, 1, 48_000, false).unwrap();
        let mut recorder = WavRecorder::new(writer);
        recorder.arm().unwrap();
        recorder.start(100).unwrap();
        let queue = RecordingQueue::new(2).unwrap();
        queue
            .try_push(RecordingChunk {
                start_frame: 100,
                samples: vec![0.25, -0.25],
            })
            .unwrap();
        queue
            .try_push(RecordingChunk {
                start_frame: 102,
                samples: vec![0.5],
            })
            .unwrap();

        let drained = recorder
            .drain_queue_with_checkpoint(&queue, 2, |checkpoint| {
                storage
                    .save_recording_checkpoint("live-worker", checkpoint)
                    .map_err(|_| RecordingError::InvalidWav)
            })
            .unwrap();
        assert_eq!(drained, 2);
        assert_eq!(
            storage
                .load_recording_checkpoint("live-worker")
                .unwrap()
                .unwrap()
                .last_frame,
            Some(103)
        );
    }

    #[test]
    fn journal_failure_stages_leave_no_partial_snapshot() {
        for stage in [
            JournalFailureStage::BeforeHistory,
            JournalFailureStage::AfterHistory,
            JournalFailureStage::AfterCurrent,
            JournalFailureStage::AfterJournal,
        ] {
            let storage = Storage::open_memory().unwrap();
            let original = session();
            storage.save_session(&original).unwrap();
            let mut changed = original.clone();
            changed.revision = 4;
            changed.name = "partial-must-not-survive".into();
            assert!(storage
                .save_session_with_journal(
                    &changed,
                    "crash-op",
                    "graph.commit",
                    "{\"revision\":4}",
                    Some(stage),
                )
                .is_err());
            assert_eq!(
                storage.load_session(&original.id).unwrap(),
                Some(original.clone())
            );
            assert_eq!(
                storage.load_history(&original.id, 10).unwrap(),
                vec![original]
            );
            assert_eq!(storage.journal_result("crash-op").unwrap(), None);
        }
    }

    #[test]
    fn recording_checkpoint_persists_and_surfaces_corruption() {
        let storage = Storage::open_memory().unwrap();
        let mut recorder = audiorouter_recording::RecorderController::new();
        recorder.arm().unwrap();
        recorder.start(10).unwrap();
        recorder.pause(20).unwrap();
        let checkpoint = recorder.checkpoint();
        storage
            .save_recording(&RecordingRecord {
                id: "recording".into(),
                session_id: "session".into(),
                recorder_id: "recorder".into(),
                path: "C:\\recordings\\recovery.wav".into(),
                format: "wav".into(),
                channels: 1,
                sample_rate: 48_000,
                frames: 0,
                file_bytes: 0,
                start_time: "2026-09-06T00:00:00Z".into(),
                state: "recording".into(),
                missing: false,
                title: None,
                artist: None,
                comment: None,
                dither: false,
                conversion: "unknown".into(),
            })
            .unwrap();
        storage
            .save_recording_checkpoint("recording", &checkpoint)
            .unwrap();
        assert_eq!(
            storage.load_recording_checkpoint("recording").unwrap(),
            Some(checkpoint.clone())
        );
        storage
            .connection
            .execute(
                "UPDATE recording_checkpoints SET checkpoint = ?1 WHERE recording_id = 'recording'",
                params![r#"{"version":1,"state":"Paused"}"#],
            )
            .unwrap();
        assert!(matches!(
            storage.load_recording_checkpoint("recording"),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(storage.remove_recording_entry("recording").unwrap());
        assert_eq!(
            storage.load_recording_checkpoint("recording").unwrap(),
            None
        );
        assert!(!storage.remove_recording_entry("recording").unwrap());
    }

    #[test]
    fn recording_checkpoint_ids_are_bounded_and_cursor_paginated() {
        let storage = Storage::open_memory().unwrap();
        let checkpoint = audiorouter_recording::RecorderController::new().checkpoint();
        for id in ["checkpoint-a", "checkpoint-b", "checkpoint-c"] {
            storage.save_recording_checkpoint(id, &checkpoint).unwrap();
        }
        let (first, more) = storage.list_recording_checkpoint_ids(None, 2).unwrap();
        assert_eq!(first, vec!["checkpoint-a", "checkpoint-b"]);
        assert!(more);
        let (second, more) = storage
            .list_recording_checkpoint_ids(first.last().map(String::as_str), 2)
            .unwrap();
        assert_eq!(second, vec!["checkpoint-c"]);
        assert!(!more);
        assert!(matches!(
            storage.list_recording_checkpoint_ids(Some("unknown"), 2),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.list_recording_checkpoint_ids(None, 0),
            Err(StorageError::InvalidRecording(_))
        ));
    }

    #[test]
    fn node_checkpoints_use_their_own_namespace_and_coexist_with_legacy_rows() {
        let storage = Storage::open_memory().unwrap();
        let mut armed = audiorouter_recording::RecorderController::new();
        armed.arm().unwrap();
        let armed_checkpoint = armed.checkpoint();
        let mut recording = audiorouter_recording::RecorderController::new();
        recording.arm().unwrap();
        recording.start(10).unwrap();
        let recording_checkpoint = recording.checkpoint();
        // A legacy session recorder checkpoint and a legacy bare-node row.
        storage
            .save_recording_checkpoint("node-checkpoint", &armed_checkpoint)
            .unwrap();
        storage
            .save_recording_checkpoint("shared-node", &armed_checkpoint)
            .unwrap();
        // A legacy row whose ID is exactly a node handle for session "a",
        // node "b": the merged listing must keep both rows distinct.
        storage
            .save_recording_checkpoint("node-checkpoint/a:b", &armed_checkpoint)
            .unwrap();
        // Two node checkpoints whose ambiguous plain join would collide, one
        // whose session/node text equals the legacy row above.
        storage
            .save_node_recording_checkpoint("a:b", "c", &armed_checkpoint)
            .unwrap();
        storage
            .save_node_recording_checkpoint("a", "b:c", &armed_checkpoint)
            .unwrap();
        storage
            .save_node_recording_checkpoint("a", "b", &recording_checkpoint)
            .unwrap();
        storage
            .save_node_recording_checkpoint("shared", "node", &armed_checkpoint)
            .unwrap();
        // Each pair loads independently even though a bare join would share a key.
        assert_eq!(
            storage
                .load_node_recording_checkpoint("a:b", "c")
                .unwrap()
                .as_ref()
                .map(|checkpoint| checkpoint.state),
            Some(armed_checkpoint.state)
        );
        assert_eq!(
            storage
                .load_node_recording_checkpoint("a", "b:c")
                .unwrap()
                .as_ref()
                .map(|checkpoint| checkpoint.state),
            Some(armed_checkpoint.state)
        );
        // Legacy rows are untouched and still addressable.
        assert!(storage
            .load_recording_checkpoint("node-checkpoint")
            .unwrap()
            .is_some());
        assert!(storage
            .load_recording_checkpoint("shared-node")
            .unwrap()
            .is_some());
        // The merged list namespaces both tables, so the colliding legacy row
        // and node row appear separately and each loads its own checkpoint.
        let (all, more) = storage
            .list_any_recording_checkpoint_ids(None, 500)
            .unwrap();
        assert!(!more);
        assert_eq!(all.len(), 7);
        assert!(all.iter().any(|id| id == "rec:node-checkpoint"));
        assert!(all.iter().any(|id| id == "rec:shared-node"));
        assert!(all.iter().any(|id| id == "rec:node-checkpoint/a:b"));
        assert!(all.iter().any(|id| id == "node:node-checkpoint/a:b"));
        assert_eq!(
            storage
                .load_any_recording_checkpoint("rec:node-checkpoint/a:b")
                .unwrap()
                .as_ref()
                .map(|checkpoint| checkpoint.state),
            Some(armed_checkpoint.state),
            "the legacy row loads as the legacy checkpoint"
        );
        assert_eq!(
            storage
                .load_any_recording_checkpoint("node:node-checkpoint/a:b")
                .unwrap()
                .as_ref()
                .map(|checkpoint| checkpoint.state),
            Some(recording_checkpoint.state),
            "the node row loads as the node checkpoint"
        );
    }

    #[test]
    fn recording_checkpoint_operations_reject_unbounded_ids() {
        let storage = Storage::open_memory().unwrap();
        let id = "r".repeat(MAX_RECORDING_ID_BYTES + 1);
        let checkpoint = audiorouter_recording::RecorderController::new().checkpoint();
        assert!(matches!(
            storage.save_recording_checkpoint(&id, &checkpoint),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.load_recording_checkpoint(&id),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.clear_recording_checkpoint(&id),
            Err(StorageError::InvalidRecording(_))
        ));
    }

    #[test]
    fn recording_library_operations_reject_unbounded_ids() {
        let storage = Storage::open_memory().unwrap();
        let id = "r".repeat(MAX_RECORDING_ID_BYTES + 1);
        assert!(matches!(
            storage.list_recordings(Some(&id)),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.list_recordings_page(None, Some(&id), 1),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.get_recording(&id),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.remove_recording_entry(&id),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.set_recording_missing(&id, true),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.rename_recording(&id, "C:\\recordings\\take.wav"),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.update_recording_metadata(&id, None, None, None),
            Err(StorageError::InvalidRecording(_))
        ));
    }

    #[test]
    fn client_enrollment_is_explicit_and_revocation_is_auditable() {
        let storage = Storage::open_memory().unwrap();
        assert_eq!(storage.load_client_enrollment("client").unwrap(), None);
        storage.save_client_enrollment("client", "editor").unwrap();
        assert_eq!(
            storage.load_client_enrollment("client").unwrap(),
            Some(("editor".into(), false))
        );
        assert!(storage.revoke_client_enrollment("client").unwrap());
        assert!(!storage.revoke_client_enrollment("client").unwrap());
        assert_eq!(
            storage.load_client_enrollment("client").unwrap(),
            Some(("editor".into(), true))
        );
        storage
            .save_client_enrollment("client", "observer")
            .unwrap();
        assert_eq!(
            storage.load_client_enrollment("client").unwrap(),
            Some(("observer".into(), false))
        );
    }

    #[test]
    fn a_failed_permission_journal_does_not_change_the_grant_or_version() {
        let storage = Storage::open_memory().unwrap();
        storage
            .save_client_enrollment("client", "observer")
            .unwrap();
        let before = storage
            .load_client_access_record("client")
            .unwrap()
            .unwrap();
        storage
            .connection
            .execute_batch(
                "CREATE TRIGGER reject_permission_journal BEFORE INSERT ON operation_journal
             BEGIN SELECT RAISE(ABORT, 'test journal failure'); END;",
            )
            .unwrap();
        let expected =
            EnrollmentExpectation::Version(before.enrollment_version.as_deref().unwrap());
        assert!(matches!(
            storage.authorize_client_enrollment("client", "operator", true, expected, "grant", ""),
            Err(StorageError::Sql(_))
        ));
        assert!(matches!(
            storage.revoke_client_enrollment_once("client", "revoke", ""),
            Err(StorageError::Sql(_))
        ));
        let after = storage
            .load_client_access_record("client")
            .unwrap()
            .unwrap();
        assert_eq!(after.role, "observer");
        assert!(!after.revoked && !after.allow_recording);
        assert_eq!(after.enrollment_version, before.enrollment_version);
        assert!(storage.operation_status("grant").unwrap().is_none());
        assert!(storage.operation_status("revoke").unwrap().is_none());
    }

    #[test]
    fn a_full_shared_journal_keeps_bounded_space_for_live_revocations() {
        let storage = Storage::open_memory().unwrap();
        TEST_JOURNAL_CAPACITY.with(|capacity| capacity.set(1));
        storage
            .journal_commit("ordinary", "sessions.stop", "{}", 0)
            .unwrap();
        for index in 0..MAX_CLIENT_ENROLLMENTS {
            let client = format!("client-{index}");
            storage.save_client_enrollment(&client, "operator").unwrap();
            storage
                .save_client_recording_allowed(&client, true)
                .unwrap();
        }
        assert!(matches!(
            storage.authorize_client_enrollment(
                "client-0",
                "editor",
                false,
                EnrollmentExpectation::Unconditional,
                "grant",
                ""
            ),
            Err(StorageError::JournalLimitReached)
        ));
        assert!(matches!(
            storage.journal_commit("generic", "clients.revoke", "{}", 0),
            Err(StorageError::JournalLimitReached)
        ));
        assert!(matches!(
            storage.revoke_client_enrollment_once("unknown", "noop", ""),
            Err(StorageError::JournalLimitReached)
        ));
        for index in 0..MAX_CLIENT_ENROLLMENTS {
            let client = format!("client-{index}");
            let key = format!("revoke-{index}");
            let before = storage.load_client_access_record(&client).unwrap().unwrap();
            assert_eq!(before.role, "operator");
            assert!(before.allow_recording && !before.revoked);
            let (result, committed) = storage
                .revoke_client_enrollment_once(&client, &key, "")
                .unwrap();
            assert!(committed);
            assert_eq!(result["changed"], true);
            let revoked = storage.load_client_access_record(&client).unwrap().unwrap();
            assert!(revoked.revoked && !revoked.allow_recording);
            assert_ne!(revoked.enrollment_version, before.enrollment_version);
        }
        // Simulate a fresh enrollment by a separate administrative path.
        // The reserve is still bounded, and a rejected revocation is atomic.
        storage
            .save_client_enrollment("client-0", "editor")
            .unwrap();
        storage
            .save_client_recording_allowed("client-0", true)
            .unwrap();
        let renewed = storage
            .load_client_access_record("client-0")
            .unwrap()
            .unwrap();
        let (result, committed) = storage
            .revoke_client_enrollment_once("client-0", "revoke-0", "")
            .unwrap();
        assert!(!committed);
        assert_eq!(result["changed"], true);
        assert!(matches!(
            storage.revoke_client_enrollment_once("client-0", "extra", ""),
            Err(StorageError::JournalLimitReached)
        ));
        let after = storage
            .load_client_access_record("client-0")
            .unwrap()
            .unwrap();
        assert!(after.allow_recording && !after.revoked);
        assert_eq!(after.enrollment_version, renewed.enrollment_version);
        assert!(storage.operation_status("extra").unwrap().is_none());
        TEST_JOURNAL_CAPACITY.with(|capacity| capacity.set(0));
    }

    #[test]
    fn read_client_enrollment_neither_creates_nor_migrates_the_database() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-read-client-enrollment-{}.sqlite",
            std::process::id()
        ));
        assert!(Storage::read_client_enrollment(&path, "client").is_err());
        assert!(!path.exists());

        let legacy = Connection::open(&path).unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY);
                 INSERT INTO schema_migrations VALUES(5);
                 CREATE TABLE client_enrollments(client_id TEXT PRIMARY KEY, role TEXT, revoked INTEGER);
                 INSERT INTO client_enrollments VALUES('client', 'editor', 0);",
            )
            .unwrap();
        assert_eq!(
            Storage::read_client_enrollment(&path, "client").unwrap(),
            Some(("editor".into(), false))
        );
        assert_eq!(
            Storage::read_client_enrollment(&path, "absent").unwrap(),
            None
        );
        let tables: usize = legacy
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tables, 2);
        assert!(!Storage::recovery_backup_directory(&path).exists());
        drop(legacy);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn client_recording_opt_in_is_off_by_default_and_round_trips() {
        let storage = Storage::open_memory().unwrap();
        assert!(!storage.load_client_recording_allowed("client").unwrap());
        storage
            .save_client_recording_allowed("client", true)
            .unwrap();
        assert!(storage.load_client_recording_allowed("client").unwrap());
        assert!(!storage.load_client_recording_allowed("other").unwrap());
        storage
            .save_client_recording_allowed("client", false)
            .unwrap();
        assert!(!storage.load_client_recording_allowed("client").unwrap());
        assert!(storage.save_client_recording_allowed("", true).is_err());
        storage
            .connection
            .execute(
                "INSERT INTO control_settings(key, value) VALUES ('clientRecording:bad', 'yes')",
                [],
            )
            .unwrap();
        assert!(matches!(
            storage.load_client_recording_allowed("bad"),
            Err(StorageError::CorruptDatabase(_))
        ));
    }

    #[test]
    fn direct_client_enrollment_save_rejects_invalid_fields() {
        let storage = Storage::open_memory().unwrap();
        assert!(matches!(
            storage.save_client_enrollment("", "observer"),
            Err(StorageError::InvalidEnrollment(_))
        ));
        assert!(matches!(
            storage.save_client_enrollment("client", "admin"),
            Err(StorageError::InvalidEnrollment(_))
        ));
        assert!(matches!(
            storage.save_client_enrollment(
                &"c".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1),
                "editor"
            ),
            Err(StorageError::InvalidEnrollment(_))
        ));
        assert!(matches!(
            storage
                .revoke_client_enrollment(&"c".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1)),
            Err(StorageError::InvalidEnrollment(_))
        ));
        assert!(matches!(
            storage.load_client_enrollment(""),
            Err(StorageError::InvalidEnrollment(_))
        ));
    }

    #[test]
    fn client_enrollment_reads_reject_corrupt_rows() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO client_enrollments(client_id, role, revoked, revoked_at)
                 VALUES ('corrupt-role', 'admin', 0, NULL)",
                [],
            )
            .unwrap();
        assert!(matches!(
            storage.load_client_enrollment("corrupt-role"),
            Err(StorageError::InvalidEnrollment(_))
        ));
        assert!(matches!(
            storage.list_client_enrollments(),
            Err(StorageError::InvalidEnrollment(_))
        ));

        storage
            .connection
            .execute("DELETE FROM client_enrollments", [])
            .unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO client_enrollments(client_id, role, revoked, revoked_at)
                 VALUES (?1, 'observer', 0, NULL)",
                [&"c".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1)],
            )
            .unwrap();
        assert!(matches!(
            storage.list_client_enrollments(),
            Err(StorageError::InvalidEnrollment(_))
        ));
    }

    #[test]
    fn client_enrollment_writes_and_reads_are_bounded() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..MAX_CLIENT_ENROLLMENTS {
            storage
                .save_client_enrollment(&format!("client-{index}"), "observer")
                .unwrap();
        }
        assert!(matches!(
            storage.save_client_enrollment("client-overflow", "observer"),
            Err(StorageError::InvalidEnrollment(message))
                if message == "client enrollment limit reached"
        ));
        assert_eq!(
            storage.list_client_enrollments().unwrap().len(),
            MAX_CLIENT_ENROLLMENTS
        );

        storage
            .connection
            .execute(
                "INSERT INTO client_enrollments(client_id, role, revoked, revoked_at)
                 VALUES ('client-corrupt-overflow', 'observer', 0, NULL)",
                [],
            )
            .unwrap();
        assert!(matches!(
            storage.list_client_enrollments(),
            Err(StorageError::InvalidEnrollment(message))
                if message == "client enrollment inventory exceeds limit"
        ));
    }

    #[test]
    fn recording_library_rows_persist_and_remove_without_file_action() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-recording-storage-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let storage = Storage::open(&path).unwrap();
        let recording = RecordingRecord {
            id: "rec-1".into(),
            session_id: "session".into(),
            recorder_id: "voice".into(),
            path: "C:\\Recordings\\voice.wav".into(),
            format: "wav".into(),
            channels: 2,
            sample_rate: 48_000,
            frames: 480,
            file_bytes: 1_964,
            start_time: "2026-09-05T12:00:00Z".into(),
            state: "completed".into(),
            missing: false,
            title: None,
            artist: None,
            comment: None,
            dither: true,
            conversion: "targetSampleRate=48000;channels=2;format=wav".into(),
        };
        storage.save_recording(&recording).unwrap();
        storage
            .save_recording_node_binding("rec-1", "capture-recorder")
            .unwrap();
        assert_eq!(
            storage.load_recording_node_binding("rec-1").unwrap(),
            Some("capture-recorder".into())
        );
        let mut second = recording.clone();
        second.id = "rec-2".into();
        second.start_time = "2026-09-05T12:01:00Z".into();
        second.missing = true;
        storage.save_recording(&second).unwrap();
        let loaded = storage.get_recording("rec-1").unwrap().unwrap();
        assert!(loaded.dither);
        assert_eq!(loaded.conversion, recording.conversion);
        assert_eq!(storage.list_recordings(Some("session")).unwrap().len(), 2);
        let (page, has_more) = storage
            .list_recordings_page(Some("session"), None, 1)
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, "rec-1");
        assert!(has_more);
        let (page, has_more) = storage
            .list_recordings_page(Some("session"), Some("rec-1"), 1)
            .unwrap();
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].id, "rec-2");
        assert!(!has_more);
        assert!(matches!(
            storage.list_recordings_page(Some("session"), Some("missing"), 1),
            Err(StorageError::InvalidRecording(message))
                if message.contains("invalid recording cursor")
        ));
        assert!(storage
            .update_recording_metadata("rec-1", Some("Take 1"), Some("User"), None)
            .unwrap());
        assert!(matches!(
            storage.update_recording_metadata("rec-1", Some("bad\nvalue"), None, None),
            Err(StorageError::InvalidRecording(_))
        ));
        drop(storage);
        let reopened = Storage::open(&path).unwrap();
        assert_eq!(
            reopened.list_recordings(Some("session")).unwrap()[0].title,
            Some("Take 1".into())
        );
        assert!(reopened.remove_recording_entry("rec-1").unwrap());
        assert_eq!(reopened.load_recording_node_binding("rec-1").unwrap(), None);
        assert!(!reopened.remove_recording_entry("rec-1").unwrap());
        assert_eq!(reopened.list_recordings(None).unwrap().len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn legacy_recording_schema_gets_conservative_metadata_columns() {
        let path = std::env::temp_dir().join(format!(
            "audiorouter-recording-migration-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                     INSERT INTO schema_migrations(version) VALUES (1);
                     CREATE TABLE recordings(
                       id TEXT PRIMARY KEY, session_id TEXT NOT NULL, recorder_id TEXT NOT NULL,
                       path TEXT NOT NULL, format TEXT NOT NULL, channels INTEGER NOT NULL,
                       sample_rate INTEGER NOT NULL, frames INTEGER NOT NULL, file_bytes INTEGER NOT NULL,
                       start_time TEXT NOT NULL, state TEXT NOT NULL, missing INTEGER NOT NULL,
                       title TEXT, artist TEXT, comment TEXT
                     );
                     INSERT INTO recordings VALUES
                       ('legacy', 'session', 'recorder', 'C:\\legacy.wav', 'wav', 1, 48000,
                        0, 0, '2026-09-14T00:00:00Z', 'completed', 0, NULL, NULL, NULL);",
                )
                .unwrap();
        }
        let storage = Storage::open(&path).unwrap();
        let legacy = storage.get_recording("legacy").unwrap().unwrap();
        assert!(!legacy.dither);
        assert_eq!(legacy.conversion, "unknown");
        let columns = storage
            .connection
            .prepare("PRAGMA table_info(recordings)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(columns.iter().any(|column| column == "dither"));
        assert!(columns.iter().any(|column| column == "conversion"));
        assert_eq!(
            storage
                .connection
                .query_row(
                    "SELECT 1 FROM schema_migrations WHERE version = 2",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            1
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn unpaged_recording_list_rejects_an_unbounded_result() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..=MAX_RECORDING_LIST_ITEMS {
            storage
                .save_recording(&RecordingRecord {
                    id: format!("recording-{index:03}"),
                    session_id: "session".into(),
                    recorder_id: "recorder".into(),
                    path: format!("C:\\recordings\\{index:03}.wav"),
                    format: "wav".into(),
                    channels: 1,
                    sample_rate: 48_000,
                    frames: 1,
                    file_bytes: 2,
                    start_time: format!("2026-09-08T00:00:{index:02}Z"),
                    state: "completed".into(),
                    missing: true,
                    title: None,
                    artist: None,
                    comment: None,
                    dither: false,
                    conversion: "unknown".into(),
                })
                .unwrap();
        }

        assert!(matches!(
            storage.list_recordings(Some("session")),
            Err(StorageError::InvalidRecording(message))
                if message.contains("use cursor pagination")
        ));
        assert!(storage.get_recording("recording-500").unwrap().is_some());
        let (page, has_more) = storage
            .list_recordings_page(Some("session"), None, MAX_RECORDING_LIST_ITEMS)
            .unwrap();
        assert_eq!(page.len(), MAX_RECORDING_LIST_ITEMS);
        assert!(has_more);
    }

    #[test]
    fn recording_rows_reject_oversized_identity_fields() {
        let storage = Storage::open_memory().unwrap();
        let recording = RecordingRecord {
            id: "x".repeat(MAX_RECORDING_ID_BYTES + 1),
            session_id: "session".into(),
            recorder_id: "recorder".into(),
            path: "C:\\recordings\\test.wav".into(),
            format: "wav".into(),
            channels: 1,
            sample_rate: 48_000,
            frames: 1,
            file_bytes: 1,
            start_time: "2026-09-07T00:00:00Z".into(),
            state: "completed".into(),
            missing: false,
            title: None,
            artist: None,
            comment: None,
            dither: false,
            conversion: "unknown".into(),
        };
        assert!(matches!(
            storage.save_recording(&recording),
            Err(StorageError::InvalidRecording(message)) if message.contains("invalid recording fields")
        ));

        let mut oversized_frames = recording.clone();
        oversized_frames.id = "oversized-frames".into();
        oversized_frames.frames = i64::MAX as u64 + 1;
        assert!(matches!(
            storage.save_recording(&oversized_frames),
            Err(StorageError::InvalidRecording(message)) if message.contains("invalid recording fields")
        ));
    }

    #[test]
    fn recording_reads_reject_corrupt_rows() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute_batch("PRAGMA ignore_check_constraints = ON;")
            .unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO recordings
                 (id, session_id, recorder_id, path, format, channels, sample_rate,
                  frames, file_bytes, start_time, state, missing, title, artist, comment)
                 VALUES (?1, 'session', 'recorder', 'C:\\recordings\\bad.wav',
                         'wav', 1, 48000, 0, 0, '2026-09-08T00:00:00Z',
                         'completed', 0, NULL, NULL, NULL)",
                [&"r".repeat(MAX_RECORDING_ID_BYTES + 1)],
            )
            .unwrap();
        assert!(matches!(
            storage.list_recordings(None),
            Err(StorageError::InvalidRecording(_))
        ));
        assert!(matches!(
            storage.list_recordings_page(None, None, 1),
            Err(StorageError::InvalidRecording(_))
        ));
    }

    #[test]
    fn recording_reads_reject_negative_counters() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO recordings
                 (id, session_id, recorder_id, path, format, channels, sample_rate,
                  frames, file_bytes, start_time, state, missing, title, artist, comment)
                 VALUES ('negative', 'session', 'recorder', 'C:\\recordings\\bad.wav',
                         'wav', 1, 48000, -1, 1, '2026-09-08T00:00:00Z',
                         'completed', 0, NULL, NULL, NULL)",
                [],
            )
            .unwrap();
        assert!(matches!(
            storage.list_recordings(None),
            Err(StorageError::Sql(
                rusqlite::Error::FromSqlConversionFailure(..)
            ))
        ));
    }

    #[test]
    fn recording_rows_reject_invalid_metadata_fields() {
        let storage = Storage::open_memory().unwrap();
        let base = RecordingRecord {
            id: "metadata-recording".into(),
            session_id: "session".into(),
            recorder_id: "recorder".into(),
            path: "C:\\recordings\\metadata.wav".into(),
            format: "wav".into(),
            channels: 1,
            sample_rate: 48_000,
            frames: 1,
            file_bytes: 1,
            start_time: "2026-09-08T00:00:00Z".into(),
            state: "completed".into(),
            missing: false,
            title: None,
            artist: None,
            comment: None,
            dither: false,
            conversion: "unknown".into(),
        };
        for metadata in [
            Some("bad\nvalue".to_owned()),
            Some("x".repeat(MAX_RECORDING_METADATA_CHARS + 1)),
        ] {
            let mut recording = base.clone();
            recording.title = metadata;
            assert!(matches!(
                storage.save_recording(&recording),
                Err(StorageError::InvalidRecording(message))
                    if message.contains("invalid recording fields")
            ));
        }
    }

    #[test]
    fn recording_rename_updates_path_only_after_safe_same_directory_move() {
        let root = std::env::temp_dir();
        let suffix = format!("audiorouter-recording-rename-{}", std::process::id());
        let database = root.join(format!("{suffix}.sqlite"));
        let source = root.join(format!("{suffix}.wav"));
        let destination = root.join(format!("{suffix}-renamed.wav"));
        for path in [&database, &source, &destination] {
            let _ = std::fs::remove_file(path);
        }
        std::fs::write(&source, b"recording placeholder").unwrap();
        let storage = Storage::open(&database).unwrap();
        storage
            .save_recording(&RecordingRecord {
                id: "rename-1".into(),
                session_id: "session".into(),
                recorder_id: "voice".into(),
                path: source.to_string_lossy().into_owned(),
                format: "wav".into(),
                channels: 1,
                sample_rate: 48_000,
                frames: 0,
                file_bytes: 20,
                start_time: "2026-09-06T00:00:00Z".into(),
                state: "complete".into(),
                missing: false,
                title: None,
                artist: None,
                comment: None,
                dither: false,
                conversion: "unknown".into(),
            })
            .unwrap();
        assert!(storage
            .rename_recording("rename-1", &destination.to_string_lossy())
            .unwrap());
        assert!(!source.exists());
        assert!(destination.exists());
        assert_eq!(
            storage.get_recording("rename-1").unwrap().unwrap().path,
            destination.to_string_lossy()
        );
        let _ = std::fs::remove_file(database);
        let _ = std::fs::remove_file(destination);
    }

    #[test]
    fn recording_paths_reject_reparse_ancestors() {
        let root =
            std::env::temp_dir().join(format!("audiorouter-recording-path-{}", std::process::id()));
        let target = root.join("target");
        let link = root.join("redirected");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&target).unwrap();
        #[cfg(windows)]
        let link_result = std::os::windows::fs::symlink_dir(&target, &link);
        #[cfg(unix)]
        let link_result = std::os::unix::fs::symlink(&target, &link);
        if link_result.is_ok() {
            assert!(path_has_reparse_ancestor(&link.join("take.wav")));
            // A directory symlink is removed as a directory on Windows and
            // as a file on Unix.
            #[cfg(windows)]
            std::fs::remove_dir(&link).unwrap();
            #[cfg(not(windows))]
            std::fs::remove_file(&link).unwrap();
        }
        assert!(!path_has_reparse_ancestor(&target.join("take.wav")));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// An absolute plugin-state path on the platform running the tests.
    fn absolute_state_path(name: &str) -> String {
        if cfg!(windows) {
            format!("C:\\AudioRouter\\state\\{name}")
        } else {
            format!("/AudioRouter/state/{name}")
        }
    }

    #[test]
    fn plugin_state_metadata_persists_and_removal_keeps_asset_path_untouched() {
        let storage = Storage::open_memory().unwrap();
        let state = PluginStateRecord {
            id: "state-1".into(),
            plugin_id: "plugin-1".into(),
            plugin_sha256: "a".repeat(64),
            version: 1,
            path: absolute_state_path("state-1.bin"),
            state_sha256: "b".repeat(64),
            size_bytes: 128,
        };
        storage.save_plugin_state(&state).unwrap();
        assert_eq!(
            storage.list_plugin_states(Some("plugin-1")).unwrap(),
            vec![state]
        );
        assert!(storage.remove_plugin_state("state-1").unwrap());
        assert!(storage.list_plugin_states(None).unwrap().is_empty());
    }

    #[test]
    fn plugin_state_rejects_relative_asset_paths() {
        let storage = Storage::open_memory().unwrap();
        let state = PluginStateRecord {
            id: "state-relative".into(),
            plugin_id: "plugin-1".into(),
            plugin_sha256: "a".repeat(64),
            version: 1,
            path: "relative/state.bin".into(),
            state_sha256: "b".repeat(64),
            size_bytes: 1,
        };
        assert!(matches!(
            storage.save_plugin_state(&state),
            Err(StorageError::InvalidPluginState(_))
        ));
    }

    #[test]
    fn plugin_state_rejects_unbounded_record_ids() {
        let storage = Storage::open_memory().unwrap();
        let state = PluginStateRecord {
            id: "s".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1),
            plugin_id: "plugin-1".into(),
            plugin_sha256: "a".repeat(64),
            version: 1,
            path: "C:\\AudioRouter\\state\\state-1.bin".into(),
            state_sha256: "b".repeat(64),
            size_bytes: 1,
        };
        assert!(matches!(
            storage.save_plugin_state(&state),
            Err(StorageError::InvalidPluginState(_))
        ));
        assert!(matches!(
            storage.remove_plugin_state(&state.id),
            Err(StorageError::InvalidPluginState(_))
        ));
        let mut invalid_plugin = state;
        invalid_plugin.id = "state-valid".into();
        invalid_plugin.plugin_id = "p".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1);
        assert!(matches!(
            storage.save_plugin_state(&invalid_plugin),
            Err(StorageError::InvalidPluginState(_))
        ));
        assert!(matches!(
            storage.list_plugin_states(Some(&invalid_plugin.plugin_id)),
            Err(StorageError::InvalidPluginState(_))
        ));
    }

    #[test]
    fn plugin_state_reads_reject_corrupt_rows() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO plugin_states
                 (id, plugin_id, plugin_sha256, version, path, state_sha256, size_bytes)
                 VALUES (?1, 'plugin-1', ?2, 1, 'relative/state.bin', ?3, 1)",
                rusqlite::params!["state-corrupt", "a".repeat(64), "b".repeat(64)],
            )
            .unwrap();
        assert!(matches!(
            storage.list_plugin_states(None),
            Err(StorageError::InvalidPluginState(_))
        ));
    }

    #[test]
    fn plugin_state_list_rejects_an_unbounded_result() {
        let storage = Storage::open_memory().unwrap();
        for index in 0..=MAX_PLUGIN_STATE_LIST_ITEMS {
            storage
                .save_plugin_state(&PluginStateRecord {
                    id: format!("state-{index:03}"),
                    plugin_id: "plugin-1".into(),
                    plugin_sha256: "a".repeat(64),
                    version: 1,
                    path: absolute_state_path(&format!("state-{index:03}.bin")),
                    state_sha256: "b".repeat(64),
                    size_bytes: 1,
                })
                .unwrap();
        }
        assert!(matches!(
            storage.list_plugin_states(None),
            Err(StorageError::InvalidPluginState(message))
                if message.contains("exceeds 500")
        ));
        assert!(storage.list_plugin_states(Some("plugin-1")).is_err());
    }

    #[test]
    fn plugin_state_reads_reject_negative_versions() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO plugin_states
                 (id, plugin_id, plugin_sha256, version, path, state_sha256, size_bytes)
                 VALUES ('negative-version', 'plugin-1', ?1, -1,
                         'C:\\AudioRouter\\state\\state.bin', ?2, 1)",
                rusqlite::params!["a".repeat(64), "b".repeat(64)],
            )
            .unwrap();
        assert!(matches!(
            storage.list_plugin_states(None),
            Err(StorageError::Sql(
                rusqlite::Error::FromSqlConversionFailure(..)
            ))
        ));
    }

    #[test]
    fn plugin_state_reads_reject_negative_sizes() {
        let storage = Storage::open_memory().unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO plugin_states
                 (id, plugin_id, plugin_sha256, version, path, state_sha256, size_bytes)
                 VALUES ('negative-size', 'plugin-1', ?1, 1,
                         'C:\\AudioRouter\\state\\state.bin', ?2, -1)",
                rusqlite::params!["a".repeat(64), "b".repeat(64)],
            )
            .unwrap();
        assert!(matches!(
            storage.list_plugin_states(None),
            Err(StorageError::Sql(
                rusqlite::Error::FromSqlConversionFailure(..)
            ))
        ));
    }

    #[test]
    fn recording_root_round_trips_and_rejects_missing_root() {
        let suffix = format!(
            "audiorouter-storage-recording-root-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(suffix);
        std::fs::create_dir_all(&root).unwrap();
        let storage = Storage::open_memory().unwrap();
        storage.save_recording_root(&root).unwrap();
        assert_eq!(storage.load_recording_root().unwrap(), Some(root.clone()));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(storage.load_recording_root().is_err());
    }

    #[test]
    fn audio_media_is_opaque_bounded_and_deletable() {
        let storage = Storage::open_memory().unwrap();
        let bytes = b"RIFF-WAVE-test";
        storage
            .store_audio_media("media-1", "voice.wav", "wav", bytes, None)
            .unwrap();
        assert_eq!(
            storage.load_audio_media("media-1").unwrap(),
            Some(("voice.wav".into(), "wav".into(), bytes.to_vec()))
        );
        assert!(matches!(
            storage.store_audio_media(
                "media-too-large",
                "voice.wav",
                "wav",
                &vec![0; MAX_AUDIO_MEDIA_BYTES + 1],
                None
            ),
            Err(StorageError::InvalidAudioMedia(_))
        ));
        assert!(storage.delete_audio_media("media-1").unwrap());
        assert_eq!(storage.load_audio_media("media-1").unwrap(), None);
    }

    #[test]
    fn expired_audio_media_is_unavailable_and_pruned_before_next_insert() {
        let storage = Storage::open_memory().unwrap();
        storage
            .store_audio_media(
                "expired-media",
                "Temporary voice take.wav",
                "wav",
                b"expired",
                Some(0),
            )
            .unwrap();
        assert_eq!(storage.load_audio_media("expired-media").unwrap(), None);
        storage
            .store_audio_media("current-media", "voice.wav", "wav", b"current", None)
            .unwrap();
        let count: i64 = storage
            .connection
            .query_row("SELECT COUNT(*) FROM audio_media", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn saving_a_session_keeps_the_temporary_take_it_plays() {
        let storage = Storage::open_memory().unwrap();
        let in_an_hour = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        for id in ["kept-take", "other-take"] {
            storage
                .store_audio_media(
                    id,
                    "Temporary voice take.wav",
                    "wav",
                    b"take",
                    Some(in_an_hour),
                )
                .unwrap();
        }
        let mut saved = session();
        saved.nodes.push(Node {
            id: EntityId::new("audioFile-1"),
            kind: NodeKind::AudioFile,
            type_version: 1,
            name: "Audio file 1".into(),
            enabled: true,
            bypass: false,
            parameters: serde_json::from_value(serde_json::json!({
                "mediaId": "kept-take",
                "fileName": "Temporary voice take.wav",
                "loop": false
            }))
            .unwrap(),
            ports: vec![Port {
                name: "out".into(),
                direction: PortDirection::Output,
                channels: 2,
            }],
        });
        storage.save_session(&saved).unwrap();
        let expiry = |id: &str| -> Option<i64> {
            storage
                .connection
                .query_row(
                    "SELECT expires_at FROM audio_media WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(expiry("kept-take"), None);
        // A take no saved session plays still expires.
        assert_eq!(expiry("other-take"), Some(in_an_hour));

        // The journaled save (graph commits) keeps it too.
        storage
            .store_audio_media(
                "journal-take",
                "Temporary voice take.wav",
                "wav",
                b"take",
                Some(in_an_hour),
            )
            .unwrap();
        saved.revision += 1;
        saved.nodes.last_mut().unwrap().parameters["mediaId"] = "journal-take".into();
        storage
            .save_session_with_journal(&saved, "commit-1", "graph.commit", "{}", None)
            .unwrap();
        assert_eq!(expiry("journal-take"), None);
    }

    #[test]
    fn legacy_duplicate_edge_ids_are_repaired_deterministically_on_read() {
        let storage = Storage::open_memory().unwrap();
        let mut legacy = session();
        let original_id = "é".repeat(MAX_ENTITY_ID_BYTES / 2);
        let reserved_id = EntityId::new(format!("{}~1", &original_id[..MAX_ENTITY_ID_BYTES - 2]));
        legacy.edges[0].id = EntityId::new(original_id.clone());
        let mut out2 = legacy.nodes[1].clone();
        out2.id = EntityId::new("out2");
        out2.name = "Output 2".into();
        legacy.nodes.push(out2);
        let mut second = legacy.edges[0].clone();
        second.destination_node = EntityId::new("out2");
        legacy.edges.push(second);
        let mut out3 = legacy.nodes[1].clone();
        out3.id = EntityId::new("out3");
        out3.name = "Output 3".into();
        legacy.nodes.push(out3);
        let mut third = legacy.edges[0].clone();
        third.id = reserved_id.clone();
        third.destination_node = EntityId::new("out3");
        legacy.edges.push(third);
        let document = serde_json::to_string(&legacy).unwrap();
        storage
            .connection
            .execute(
                "INSERT INTO sessions(id, revision, document) VALUES (?1, ?2, ?3)",
                params![legacy.id.as_str(), legacy.revision as i64, document],
            )
            .unwrap();

        let loaded = storage
            .load_session(&legacy.id)
            .unwrap()
            .expect("the legacy row loads");
        assert_eq!(loaded.edges.len(), 3);
        assert_eq!(loaded.edges[0].id, EntityId::new(original_id.clone()));
        assert_eq!(
            loaded.edges[1].id,
            EntityId::new(format!("{}~2", &original_id[..MAX_ENTITY_ID_BYTES - 2]))
        );
        assert_eq!(loaded.edges[2].id, reserved_id);
        assert_eq!(loaded.edges[1].destination_node, EntityId::new("out2"));
        assert_eq!(loaded.edges[1].matrix, vec![1.0]);
        assert_eq!(loaded.revision, legacy.revision);
    }

    #[test]
    fn bundle_export_rejects_an_archive_its_importer_cannot_read() {
        let destination = std::env::temp_dir().join(format!(
            "audiorouter-export-limit-{}.audiorouter",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&destination);
        let document = serde_json::to_string(&session()).unwrap();

        let oversized = PreparedBundleExport {
            document: document.clone(),
            files: vec![PendingBundleFile::Bytes(
                "assets/oversized.bin".into(),
                vec![0; MAX_BUNDLE_ASSET_BYTES as usize + 1],
            )],
            media: Vec::new(),
            required_node_types: Vec::new(),
        };
        assert!(matches!(
            oversized.write(&destination),
            Err(StorageError::DocumentTooLarge { .. })
        ));
        assert!(!destination.exists(), "a rejected export leaves no file");

        let too_many = PreparedBundleExport {
            document,
            files: (0..MAX_BUNDLE_ENTRIES - 1)
                .map(|index| PendingBundleFile::Bytes(format!("assets/{index}.bin"), Vec::new()))
                .collect(),
            media: Vec::new(),
            required_node_types: Vec::new(),
        };
        assert!(matches!(
            too_many.write(&destination),
            Err(StorageError::InvalidBundle(message)) if message.contains("too many")
        ));
        assert!(!destination.exists());
    }
}

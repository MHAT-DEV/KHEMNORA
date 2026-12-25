//! On-disk layout, atomic publication and fail-closed read-only opening.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{KhemnoraError, Result};
use crate::knowledge_engine::types::{
    SnapshotDescriptor, SnapshotSummary, SourceManifest, VerificationReport,
    EXTRACTION_SCHEMA_VERSION, KNOWLEDGE_SCHEMA_VERSION,
};

/// Required sibling directories for the isolated engine.
pub const ENGINE_DIRECTORIES: [&str; 6] = [
    "sources",
    "snapshots",
    "manifests",
    "staging",
    "cache",
    "indexes",
];

pub(crate) fn validate_source_id(source_id: &str) -> Result<()> {
    if source_id.is_empty()
        || source_id.len() > 64
        || !source_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(KhemnoraError::Invalid(format!(
            "invalid source id `{source_id}`"
        )));
    }
    Ok(())
}

pub(crate) fn ensure_layout(root: &Path) -> Result<()> {
    for name in ENGINE_DIRECTORIES {
        fs::create_dir_all(root.join(name))?;
    }
    Ok(())
}

pub(crate) fn source_id_for(origin: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(origin.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("src_{}", &digest[..12])
}

pub(crate) fn manifest_path(root: &Path, source_id: &str) -> Result<PathBuf> {
    validate_source_id(source_id)?;
    Ok(root.join("manifests").join(format!("{source_id}.json")))
}

pub(crate) fn source_workspace(root: &Path, source_id: &str) -> Result<PathBuf> {
    validate_source_id(source_id)?;
    Ok(root.join("sources").join(source_id).join("repo"))
}

pub(crate) fn snapshot_dir(root: &Path, source_id: &str, generation: u64) -> Result<PathBuf> {
    validate_source_id(source_id)?;
    Ok(root
        .join("snapshots")
        .join(source_id)
        .join(format!("{generation:06}")))
}

pub(crate) fn snapshot_db_path(root: &Path, source_id: &str, generation: u64) -> Result<PathBuf> {
    Ok(snapshot_dir(root, source_id, generation)?.join("knowledge.db"))
}

pub(crate) fn snapshot_descriptor_path(
    root: &Path,
    source_id: &str,
    generation: u64,
) -> Result<PathBuf> {
    Ok(snapshot_dir(root, source_id, generation)?.join("snapshot.json"))
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| KhemnoraError::Invalid(format!("path has no parent: {}", path.display())))?;
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file"),
        uuid::Uuid::new_v4()
    ));
    {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    atomic_write(path, &bytes)
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(KhemnoraError::from)
}

pub(crate) fn write_manifest(root: &Path, manifest: &SourceManifest) -> Result<()> {
    let path = manifest_path(root, &manifest.source_id)?;
    write_json_atomic(&path, manifest)
}

pub(crate) fn read_manifest(root: &Path, source_id: &str) -> Result<SourceManifest> {
    let path = manifest_path(root, source_id)?;
    if !path.is_file() {
        return Err(KhemnoraError::NotFound(format!(
            "knowledge source `{source_id}` was not found"
        )));
    }
    read_json(&path)
}

pub(crate) fn list_manifests(root: &Path) -> Result<Vec<SourceManifest>> {
    let dir = root.join("manifests");
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut manifests = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(&dir)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        // Ignore temp files left by an interrupted manifest publication.
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.starts_with('.'))
            .unwrap_or(false)
        {
            continue;
        }
        match read_json::<SourceManifest>(&path) {
            Ok(manifest) => {
                validate_source_id(&manifest.source_id)?;
                manifests.push(manifest);
            }
            Err(error) => {
                return Err(KhemnoraError::Invalid(format!(
                    "cannot read knowledge manifest {}: {error}",
                    path.display()
                )));
            }
        }
    }
    manifests.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.source_id.cmp(&right.source_id))
    });
    Ok(manifests)
}

pub(crate) fn write_snapshot_descriptor(
    root: &Path,
    source_id: &str,
    descriptor: &SnapshotDescriptor,
) -> Result<()> {
    let path = snapshot_descriptor_path(root, source_id, descriptor.summary.generation)?;
    write_json_atomic(&path, descriptor)
}

pub(crate) fn read_snapshot_descriptor(
    root: &Path,
    source_id: &str,
    generation: u64,
) -> Result<SnapshotDescriptor> {
    read_json(&snapshot_descriptor_path(root, source_id, generation)?)
}

pub(crate) fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// Create a staging database with durable publication semantics. The staging
/// connection is never exposed outside the engine build path.
pub(crate) fn create_staging_database(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = DELETE;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;",
    )?;
    Ok(conn)
}

/// Open a published snapshot strictly read-only. Every query connection goes
/// through this function, so no public search/read API can mutate a snapshot.
pub(crate) fn open_snapshot_read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| {
        KhemnoraError::Invalid(format!(
            "cannot open knowledge snapshot {} read-only: {error}",
            path.display()
        ))
    })?;
    // Belt and braces with the read-only open flag: SQLite rejects writes even
    // if a mistaken code path reaches this connection.
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA trusted_schema = OFF;")?;
    Ok(conn)
}

pub(crate) fn verify_snapshot(
    root: &Path,
    manifest: &SourceManifest,
    generation: u64,
) -> VerificationReport {
    let expected = manifest
        .snapshots
        .iter()
        .find(|snapshot| snapshot.generation == generation)
        .cloned();
    let Some(expected) = expected else {
        return VerificationReport {
            source_id: manifest.source_id.clone(),
            ok: false,
            generation: Some(generation),
            expected_sha256: None,
            actual_sha256: None,
            schema_version: None,
            revision: None,
            expected_revision: None,
            message: format!("generation {generation} is not recorded in the manifest"),
        };
    };
    let result = verify_snapshot_inner(root, manifest, &expected);
    match result {
        Ok(()) => VerificationReport {
            source_id: manifest.source_id.clone(),
            ok: true,
            generation: Some(generation),
            expected_sha256: Some(expected.db_sha256.clone()),
            actual_sha256: Some(expected.db_sha256.clone()),
            schema_version: Some(expected.schema_version),
            revision: Some(expected.revision.clone()),
            expected_revision: Some(expected.revision.clone()),
            message: "snapshot hash, schema, identity and integrity checks passed".to_string(),
        },
        Err(error) => VerificationReport {
            source_id: manifest.source_id.clone(),
            ok: false,
            generation: Some(generation),
            expected_sha256: Some(expected.db_sha256.clone()),
            actual_sha256: None,
            schema_version: None,
            revision: None,
            expected_revision: Some(expected.revision.clone()),
            message: error.to_string(),
        },
    }
}

fn verify_snapshot_inner(
    root: &Path,
    manifest: &SourceManifest,
    expected: &SnapshotSummary,
) -> Result<()> {
    let dir = snapshot_dir(root, &manifest.source_id, expected.generation)?;
    let db_path = dir.join("knowledge.db");
    if !db_path.is_file() {
        return Err(KhemnoraError::Invalid(format!(
            "snapshot database is missing: {}",
            db_path.display()
        )));
    }
    let (actual_sha, size) = sha256_file(&db_path)?;
    if actual_sha != expected.db_sha256 {
        return Err(KhemnoraError::Invalid(format!(
            "snapshot hash mismatch: expected {}, got {}",
            expected.db_sha256, actual_sha
        )));
    }
    if size != expected.size_bytes {
        return Err(KhemnoraError::Invalid(format!(
            "snapshot size mismatch: expected {}, got {size}",
            expected.size_bytes
        )));
    }
    let descriptor: SnapshotDescriptor =
        read_snapshot_descriptor(root, &manifest.source_id, expected.generation)?;
    if descriptor.source_id != manifest.source_id
        || descriptor.summary.generation != expected.generation
        || descriptor.summary.db_sha256 != expected.db_sha256
        || descriptor.summary.revision != expected.revision
        || descriptor.database_file != "knowledge.db"
        || !descriptor.read_only
    {
        return Err(KhemnoraError::Invalid(
            "snapshot descriptor does not match manifest metadata".to_string(),
        ));
    }
    let conn = open_snapshot_read_only(&db_path)?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(KhemnoraError::Invalid(format!(
            "snapshot quick_check failed: {check}"
        )));
    }
    let schema = meta_value(&conn, "schema_version")?
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(-1);
    let extraction = meta_value(&conn, "extraction_schema_version")?
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0);
    let source_id = meta_value(&conn, "source_id")?;
    let revision = meta_value(&conn, "revision")?;
    if schema != KNOWLEDGE_SCHEMA_VERSION {
        return Err(KhemnoraError::Invalid(format!(
            "knowledge snapshot schema {schema} is not supported (expected {KNOWLEDGE_SCHEMA_VERSION})"
        )));
    }
    if extraction != EXTRACTION_SCHEMA_VERSION {
        return Err(KhemnoraError::Invalid(format!(
            "knowledge extraction schema {extraction} is not supported (expected {EXTRACTION_SCHEMA_VERSION})"
        )));
    }
    if source_id.as_deref() != Some(manifest.source_id.as_str()) {
        return Err(KhemnoraError::Invalid(
            "snapshot source identity does not match manifest".to_string(),
        ));
    }
    if revision.as_deref() != Some(expected.revision.as_str()) {
        return Err(KhemnoraError::Invalid(format!(
            "snapshot revision {} does not match manifest revision {}",
            revision.unwrap_or_else(|| "<missing>".to_string()),
            expected.revision
        )));
    }
    Ok(())
}

pub(crate) fn meta_value(conn: &Connection, key: &str) -> Result<Option<String>> {
    let value = conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(value)
}

/// Validate the published snapshot's identity without hashing the entire file.
/// Search calls this on every query so stale or mismatched manifests fail
/// closed instead of serving data from another revision.
pub(crate) fn check_active_snapshot_identity(
    root: &Path,
    manifest: &SourceManifest,
) -> Result<(SnapshotSummary, PathBuf)> {
    let summary = manifest.active_snapshot().cloned().ok_or_else(|| {
        KhemnoraError::NotFound(format!(
            "knowledge source `{}` has no active snapshot",
            manifest.source_id
        ))
    })?;
    if summary.schema_version != KNOWLEDGE_SCHEMA_VERSION
        || summary.extraction_schema_version != EXTRACTION_SCHEMA_VERSION
    {
        return Err(KhemnoraError::Invalid(format!(
            "knowledge snapshot for `{}` uses an unsupported schema",
            manifest.source_id
        )));
    }
    let db_path = snapshot_db_path(root, &manifest.source_id, summary.generation)?;
    if !db_path.is_file() {
        return Err(KhemnoraError::Invalid(format!(
            "active snapshot database is missing for `{}`",
            manifest.source_id
        )));
    }
    let descriptor_path = snapshot_descriptor_path(root, &manifest.source_id, summary.generation)?;
    let descriptor: SnapshotDescriptor = read_json(&descriptor_path).map_err(|error| {
        KhemnoraError::Invalid(format!(
            "snapshot descriptor for `{}` is unreadable: {error}",
            manifest.source_id
        ))
    })?;
    if descriptor.source_id != manifest.source_id
        || descriptor.summary.db_sha256 != summary.db_sha256
        || descriptor.summary.revision != summary.revision
        || !descriptor.read_only
        || descriptor.database_file != "knowledge.db"
    {
        return Err(KhemnoraError::Invalid(format!(
            "snapshot descriptor for `{}` does not match the manifest",
            manifest.source_id
        )));
    }
    let conn = open_snapshot_read_only(&db_path)?;
    let source_id = meta_value(&conn, "source_id")?;
    let revision = meta_value(&conn, "revision")?;
    let schema = meta_value(&conn, "schema_version")?;
    if source_id.as_deref() != Some(manifest.source_id.as_str())
        || revision.as_deref() != Some(summary.revision.as_str())
        || schema.as_deref() != Some(&KNOWLEDGE_SCHEMA_VERSION.to_string())
    {
        return Err(KhemnoraError::Invalid(format!(
            "active snapshot metadata for `{}` does not match its manifest",
            manifest.source_id
        )));
    }
    Ok((summary, db_path))
}

pub(crate) fn remove_snapshot(root: &Path, source_id: &str, generation: u64) -> Result<bool> {
    validate_source_id(source_id)?;
    let root_canonical = fs::canonicalize(root)?;
    let dir = snapshot_dir(root, source_id, generation)?;
    if !dir.exists() {
        return Ok(false);
    }
    let canonical = fs::canonicalize(&dir)?;
    if !canonical.starts_with(root_canonical.join("snapshots")) {
        return Err(KhemnoraError::Permission(
            "refusing to remove a path outside knowledge snapshots".to_string(),
        ));
    }
    fs::remove_dir_all(&canonical)?;
    Ok(true)
}

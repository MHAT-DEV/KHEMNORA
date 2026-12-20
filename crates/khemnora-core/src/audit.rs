//! Tamper-evident audit history.
//!
//! Every audit row is part of a SHA-256 hash chain over a canonical,
//! versioned record. A chain alone cannot stop someone who controls the
//! database from rewriting all of it, so an HMAC-protected checkpoint is kept
//! both in the database and in a file outside it. Truncation is only
//! detectable when a checkpoint covers the removed tail; this is stated in
//! `SECURITY.md` rather than implied away.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use hmac::{Hmac, Mac};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

type HmacSha256 = Hmac<Sha256>;

/// Previous hash of the first record.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// Audit record schema version written by this build.
pub const AUDIT_SCHEMA_VERSION: i64 = 1;
/// Default name of the external checkpoint file inside the vault directory.
pub const CHECKPOINT_FILE: &str = "audit.checkpoint";
const CHECKPOINT_VERSION: u32 = 1;
const RECORD_DOMAIN: &str = "KHEMNORA audit record v1";
const CHECKPOINT_DOMAIN: &str = "KHEMNORA audit checkpoint v1";

/// Optional identity attribution attached to one audit record.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditAttribution {
    pub client_id: Option<String>,
    pub session_id: Option<String>,
    pub task_id: Option<String>,
}

/// Canonical record fields covered by the hash. Field order is fixed by the
/// struct and JSON object keys are sorted, so the encoding is stable.
#[derive(Serialize)]
struct CanonicalRecord<'a> {
    schema_version: i64,
    event_id: &'a str,
    at: &'a str,
    actor: &'a str,
    action: &'a str,
    entity_type: &'a str,
    entity_id: Option<&'a str>,
    /// Canonical JSON text, not a Value: the encoding must not depend on
    /// serde_json's map implementation or feature flags.
    detail: &'a str,
    client_id: Option<&'a str>,
    session_id: Option<&'a str>,
    task_id: Option<&'a str>,
    prev_hash: &'a str,
}

/// Recursively sort object keys so canonical output is independent of the
/// `preserve_order` feature.
fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut sorted = serde_json::Map::new();
            for (key, value) in entries {
                sorted.insert(key.clone(), canonicalize(value));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

/// The content of one audit record, before hashing.
pub struct AuditFields<'a> {
    pub schema_version: i64,
    pub event_id: &'a str,
    pub at: &'a str,
    pub actor: &'a str,
    pub action: &'a str,
    pub entity_type: &'a str,
    pub entity_id: Option<&'a str>,
    pub detail: &'a Value,
}

/// Hash one audit record. `detail` must already be canonical JSON.
pub fn record_hash(
    fields: &AuditFields<'_>,
    attribution: &AuditAttribution,
    prev_hash: &str,
) -> Result<String> {
    let canonical = canonical_detail(fields.detail)?;
    let record = CanonicalRecord {
        schema_version: fields.schema_version,
        event_id: fields.event_id,
        at: fields.at,
        actor: fields.actor,
        action: fields.action,
        entity_type: fields.entity_type,
        entity_id: fields.entity_id,
        detail: &canonical,
        client_id: attribution.client_id.as_deref(),
        session_id: attribution.session_id.as_deref(),
        task_id: attribution.task_id.as_deref(),
        prev_hash,
    };
    let encoded = serde_json::to_string(&record)?;
    let mut hasher = Sha256::new();
    hasher.update(RECORD_DOMAIN.as_bytes());
    hasher.update(b"\n");
    hasher.update(encoded.as_bytes());
    Ok(hex::encode(hasher.finalize()))
}

/// Canonical JSON for a detail value (object keys recursively sorted).
pub fn canonical_detail(detail: &Value) -> Result<String> {
    Ok(serde_json::to_string(&canonicalize(detail))?)
}

/// True when the audit chain head has not been built yet.
pub(crate) fn needs_initialization(conn: &Connection) -> Result<bool> {
    Ok(head(conn)?.is_none())
}

fn head(conn: &Connection) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT head_seq, head_hash FROM audit_chain WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// Build hashes for rows written before the chain existed.
///
/// If any row already carries a hash, the head is missing because of damage or
/// tampering, not because of an upgrade: the existing chain is verified and
/// never recomputed. A legacy (entirely unhashed) log is chained once. The
/// caller holds an immediate write transaction.
pub(crate) fn initialize_chain(conn: &Connection) -> Result<()> {
    if head(conn)?.is_some() {
        return Ok(());
    }
    let rows = read_all(conn)?;

    let already_chained = rows
        .iter()
        .any(|row| row.entry_hash.is_some() || row.prev_hash.is_some());
    let mut previous = GENESIS_HASH.to_string();
    for row in &rows {
        let detail: Value = serde_json::from_str(&row.detail_json).map_err(|error| {
            KhemnoraError::Invalid(format!(
                "audit id {} has invalid detail JSON ({error}); refusing to guess its content",
                row.id
            ))
        })?;
        let attribution = AuditAttribution {
            client_id: row.client_id.clone(),
            session_id: row.session_id.clone(),
            task_id: row.task_id.clone(),
        };
        let expected = if already_chained {
            let event_id = row.event_id.as_deref().ok_or_else(|| {
                KhemnoraError::Invalid(format!(
                    "audit id {} has no event id while the chain head is missing; refusing to re-chain",
                    row.id
                ))
            })?;
            let fields = AuditFields {
                schema_version: row.schema_version,
                event_id,
                at: &row.at,
                actor: &row.actor,
                action: &row.action,
                entity_type: &row.entity_type,
                entity_id: row.entity_id.as_deref(),
                detail: &detail,
            };
            let recomputed = record_hash(&fields, &attribution, &previous)?;
            if row.prev_hash.as_deref() != Some(previous.as_str())
                || row.entry_hash.as_deref() != Some(recomputed.as_str())
            {
                return Err(KhemnoraError::Invalid(format!(
                    "audit id {} does not match the existing chain while the chain head is missing; \
                     refusing to re-chain (restore a verified backup instead)",
                    row.id
                )));
            }
            recomputed
        } else {
            let event_id = Uuid::new_v4().to_string();
            let fields = AuditFields {
                schema_version: AUDIT_SCHEMA_VERSION,
                event_id: &event_id,
                at: &row.at,
                actor: &row.actor,
                action: &row.action,
                entity_type: &row.entity_type,
                entity_id: row.entity_id.as_deref(),
                detail: &detail,
            };
            let hash = record_hash(&fields, &attribution, &previous)?;
            conn.execute(
                "UPDATE audit_log SET event_id = ?1, prev_hash = ?2, entry_hash = ?3, \
                 schema_version = ?4 WHERE id = ?5",
                params![event_id, previous, hash, AUDIT_SCHEMA_VERSION, row.id],
            )?;
            hash
        };
        previous = expected;
    }
    conn.execute(
        "INSERT INTO audit_chain (id, head_seq, head_hash) VALUES (1, ?1, ?2)",
        params![rows.len() as i64, previous],
    )?;
    Ok(())
}

/// Append one record and advance the chain head in the caller's transaction.
///
/// The optimistic head update fails if another writer advanced the chain, so a
/// fork is impossible: the caller's transaction rolls back instead.
pub fn append(
    conn: &Connection,
    actor: &str,
    action: &str,
    entity_type: &str,
    entity_id: Option<&str>,
    detail: Value,
    attribution: &AuditAttribution,
) -> Result<()> {
    // A savepoint works both inside a caller's transaction and in autocommit
    // mode, so the audit row and the chain-head update can never be separated
    // by a crash.
    conn.execute_batch("SAVEPOINT khem_audit_append")?;
    let outcome = (|| -> Result<()> {
        // Backfill belongs to Store::migrate. Refusing here keeps a concurrent
        // append from interleaving with a half-built chain.
        let (seq, previous) = head(conn)?.ok_or_else(|| {
            KhemnoraError::Conflict(
                "audit chain is not initialized; open the vault through Store::migrate first"
                    .to_string(),
            )
        })?;
        let at = now_rfc3339();
        let event_id = Uuid::new_v4().to_string();
        let fields = AuditFields {
            schema_version: AUDIT_SCHEMA_VERSION,
            event_id: &event_id,
            at: &at,
            actor,
            action,
            entity_type,
            entity_id,
            detail: &detail,
        };
        let hash = record_hash(&fields, attribution, &previous)?;
        conn.execute(
            "INSERT INTO audit_log (at, actor, action, entity_type, entity_id, detail_json, \
             event_id, prev_hash, entry_hash, schema_version, client_id, session_id, task_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                at,
                actor,
                action,
                entity_type,
                entity_id,
                canonical_detail(&detail)?,
                event_id,
                previous,
                hash,
                AUDIT_SCHEMA_VERSION,
                attribution.client_id,
                attribution.session_id,
                attribution.task_id,
            ],
        )?;
        let updated = conn.execute(
            "UPDATE audit_chain SET head_seq = ?1, head_hash = ?2 \
             WHERE id = 1 AND head_seq = ?3 AND head_hash = ?4",
            params![seq + 1, hash, seq, previous],
        )?;
        if updated != 1 {
            return Err(KhemnoraError::Conflict(
                "audit chain advanced concurrently; the operation was rolled back".to_string(),
            ));
        }
        Ok(())
    })();
    match outcome {
        Ok(()) => {
            conn.execute_batch("RELEASE khem_audit_append")?;
            Ok(())
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK TO khem_audit_append; RELEASE khem_audit_append");
            Err(error)
        }
    }
}

/// One signed checkpoint of the chain head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCheckpoint {
    pub version: u32,
    pub seq: i64,
    pub head_hash: String,
    pub created_at: String,
    pub mac: String,
}

#[derive(Serialize)]
struct CanonicalCheckpoint<'a> {
    version: u32,
    seq: i64,
    head_hash: &'a str,
    created_at: &'a str,
}

fn checkpoint_mac(
    audit_key: &[u8; 32],
    version: u32,
    seq: i64,
    head_hash: &str,
    created_at: &str,
) -> Result<String> {
    let canonical = CanonicalCheckpoint {
        version,
        seq,
        head_hash,
        created_at,
    };
    let encoded = serde_json::to_string(&canonical)?;
    let mut mac = <HmacSha256 as Mac>::new_from_slice(audit_key)
        .map_err(|_| KhemnoraError::Invalid("invalid audit key".to_string()))?;
    mac.update(CHECKPOINT_DOMAIN.as_bytes());
    mac.update(b"\n");
    mac.update(encoded.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

impl AuditCheckpoint {
    pub fn verify_mac(&self, audit_key: &[u8; 32]) -> Result<bool> {
        let expected = checkpoint_mac(
            audit_key,
            self.version,
            self.seq,
            &self.head_hash,
            &self.created_at,
        )?;
        Ok(expected.as_bytes().ct_eq(self.mac.as_bytes()).into())
    }
}

/// Read the external checkpoint file, if it exists.
pub fn load_checkpoint(path: &Path) -> Result<Option<AuditCheckpoint>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)?;
    let checkpoint: AuditCheckpoint = serde_json::from_str(&text).map_err(|error| {
        KhemnoraError::Invalid(format!(
            "invalid audit checkpoint {}: {error}",
            path.display()
        ))
    })?;
    Ok(Some(checkpoint))
}

/// Write an authenticated checkpoint of the current chain head to the
/// database table and to `path`, atomically and outside the database.
pub fn write_checkpoint(
    conn: &Connection,
    audit_key: &[u8; 32],
    path: &Path,
) -> Result<AuditCheckpoint> {
    let (seq, head_hash) = head(conn)?
        .ok_or_else(|| KhemnoraError::Conflict("audit chain is not initialized".to_string()))?;
    let created_at = now_rfc3339();
    let mac = checkpoint_mac(audit_key, CHECKPOINT_VERSION, seq, &head_hash, &created_at)?;
    let checkpoint = AuditCheckpoint {
        version: CHECKPOINT_VERSION,
        seq,
        head_hash,
        created_at,
        mac,
    };
    conn.execute(
        "INSERT INTO audit_checkpoints (seq, head_hash, created_at, signature) \
         VALUES (?1, ?2, ?3, ?4)",
        params![
            checkpoint.seq,
            checkpoint.head_hash,
            checkpoint.created_at,
            checkpoint.mac
        ],
    )?;

    // Publish the file before the database row: the file is the authoritative
    // witness, and a crash between the two must not leave a row claiming a
    // checkpoint that does not exist.
    let text = serde_json::to_string_pretty(&checkpoint)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "audit.checkpoint".to_string());
    let temp = path.with_file_name(format!(".{name}.{}.tmp", Uuid::new_v4()));
    fs::write(&temp, text)?;
    fs::OpenOptions::new().write(true).open(&temp)?.sync_all()?;
    fs::rename(&temp, path)?;
    sync_parent(path);

    conn.execute(
        "INSERT INTO audit_checkpoints (seq, head_hash, created_at, signature) \
         VALUES (?1, ?2, ?3, ?4)",
        params![
            checkpoint.seq,
            checkpoint.head_hash,
            checkpoint.created_at,
            checkpoint.mac
        ],
    )?;
    Ok(checkpoint)
}

/// Best-effort directory fsync so a rename survives power loss. Windows has no
/// portable directory handle here, so it is a no-op there and documented.
fn sync_parent(path: &Path) {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            if let Ok(directory) = fs::File::open(parent) {
                let _ = directory.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// State of the external checkpoint relative to the verified chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointState {
    /// Checkpoint is authentic and matches the chain head.
    Verified { seq: i64 },
    /// No checkpoint file exists.
    Missing,
    /// No audit key was supplied, so the checkpoint was not checked.
    NotChecked,
    /// The chain is shorter than the checkpoint: rows were removed.
    Truncated { checkpoint_seq: i64, head_seq: i64 },
    /// Checkpoint MAC is invalid: it was modified or signed with another key.
    InvalidMac,
    /// Chain head differs at the checkpointed length.
    Rewritten { checkpoint_seq: i64 },
    /// New rows exist after the checkpoint; they are not covered yet.
    Behind { checkpoint_seq: i64, head_seq: i64 },
}

/// Result of verifying the audit chain.
#[derive(Debug, Clone)]
pub struct AuditVerification {
    pub ok: bool,
    pub entries: i64,
    pub head_seq: i64,
    pub head_hash: String,
    /// First problem found in the chain itself, if any.
    pub problem: Option<String>,
    pub checkpoint: CheckpointState,
}

struct StoredAudit {
    id: i64,
    at: String,
    actor: String,
    action: String,
    entity_type: String,
    entity_id: Option<String>,
    detail_json: String,
    event_id: Option<String>,
    prev_hash: Option<String>,
    entry_hash: Option<String>,
    schema_version: i64,
    client_id: Option<String>,
    session_id: Option<String>,
    task_id: Option<String>,
}

fn read_all(conn: &Connection) -> Result<Vec<StoredAudit>> {
    let mut stmt = conn.prepare(
        "SELECT id, at, actor, action, entity_type, entity_id, detail_json, event_id, \
         prev_hash, entry_hash, schema_version, client_id, session_id, task_id \
         FROM audit_log ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(StoredAudit {
            id: row.get(0)?,
            at: row.get(1)?,
            actor: row.get(2)?,
            action: row.get(3)?,
            entity_type: row.get(4)?,
            entity_id: row.get(5)?,
            detail_json: row.get(6)?,
            event_id: row.get(7)?,
            prev_hash: row.get(8)?,
            entry_hash: row.get(9)?,
            schema_version: row.get(10)?,
            client_id: row.get(11)?,
            session_id: row.get(12)?,
            task_id: row.get(13)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Verify the chain, then the external checkpoint when a key is available.
pub fn verify(
    conn: &Connection,
    checkpoint_path: Option<&Path>,
    audit_key: Option<&[u8; 32]>,
) -> Result<AuditVerification> {
    let records = read_all(conn)?;
    let checkpoint = match checkpoint_path {
        Some(path) => load_checkpoint(path)?,
        None => None,
    };
    // Remember the chain hash at the checkpointed length: a signed prefix is
    // enforced even when rows were appended after it.
    let watched_seq = checkpoint.as_ref().map(|checkpoint| checkpoint.seq);
    let mut hash_at_checkpoint: Option<String> = if watched_seq == Some(0) {
        Some(GENESIS_HASH.to_string())
    } else {
        None
    };
    let mut previous = GENESIS_HASH.to_string();
    let mut problem = None;
    let mut last_id = 0i64;
    let mut position = 0i64;

    for record in &records {
        if problem.is_some() {
            break;
        }
        if record.id <= last_id {
            problem = Some(format!(
                "audit ids are not strictly increasing at id {}",
                record.id
            ));
            break;
        }
        last_id = record.id;
        let Some(event_id) = record.event_id.as_deref() else {
            problem = Some(format!("audit id {} has no event id", record.id));
            break;
        };
        if record.schema_version != AUDIT_SCHEMA_VERSION {
            problem = Some(format!(
                "audit id {} has unsupported schema version {}",
                record.id, record.schema_version
            ));
            break;
        }
        if record.prev_hash.as_deref() != Some(previous.as_str()) {
            problem = Some(format!(
                "audit id {} does not follow the previous record (chain broken, reordered or deleted)",
                record.id
            ));
            break;
        }
        let detail: Value = match serde_json::from_str(&record.detail_json) {
            Ok(value) => value,
            Err(error) => {
                problem = Some(format!(
                    "audit id {} has invalid detail JSON: {error}",
                    record.id
                ));
                break;
            }
        };
        let attribution = AuditAttribution {
            client_id: record.client_id.clone(),
            session_id: record.session_id.clone(),
            task_id: record.task_id.clone(),
        };
        let fields = AuditFields {
            schema_version: record.schema_version,
            event_id,
            at: &record.at,
            actor: &record.actor,
            action: &record.action,
            entity_type: &record.entity_type,
            entity_id: record.entity_id.as_deref(),
            detail: &detail,
        };
        let recomputed = record_hash(&fields, &attribution, &previous)?;
        match record.entry_hash.as_deref() {
            Some(stored) if stored == recomputed => {}
            _ => {
                problem = Some(format!(
                    "audit id {} was modified: stored hash does not match its content",
                    record.id
                ));
                break;
            }
        }
        previous = recomputed;
        position += 1;
        if watched_seq == Some(position) {
            hash_at_checkpoint = Some(previous.clone());
        }
    }
    let entries = records.len() as i64;

    // A tail deletion leaves the AUTOINCREMENT counter above the last id.
    if problem.is_none() {
        if let Some(sequence) = conn
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'audit_log'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
        {
            if sequence > last_id {
                problem = Some(format!(
                    "audit log may be truncated: sqlite sequence is {sequence} but the last record id is {last_id}"
                ));
            }
        }
    }

    let chain_head = head(conn)?;
    if let Some((seq, hash)) = &chain_head {
        if *seq != entries || *hash != previous {
            problem.get_or_insert_with(|| {
                "audit chain head does not match the stored records (rewrite or truncation)"
                    .to_string()
            });
        }
    } else if entries > 0 {
        problem.get_or_insert_with(|| "audit chain is not initialized".to_string());
    }

    let mut checkpoint_state = CheckpointState::Missing;
    if let Some(checkpoint) = checkpoint {
        checkpoint_state = match audit_key {
            None => CheckpointState::NotChecked,
            Some(key) if !checkpoint.verify_mac(key)? => CheckpointState::InvalidMac,
            Some(_) if checkpoint.seq > entries => CheckpointState::Truncated {
                checkpoint_seq: checkpoint.seq,
                head_seq: entries,
            },
            // The chain itself failed; a prefix comparison would be noise.
            Some(_) if problem.is_some() => CheckpointState::NotChecked,
            Some(_) if hash_at_checkpoint.as_deref() != Some(checkpoint.head_hash.as_str()) => {
                CheckpointState::Rewritten {
                    checkpoint_seq: checkpoint.seq,
                }
            }
            Some(_) if checkpoint.seq == entries => CheckpointState::Verified { seq: entries },
            Some(_) => CheckpointState::Behind {
                checkpoint_seq: checkpoint.seq,
                head_seq: entries,
            },
        };
    } else {
        // A checkpoint file that was deleted is itself evidence of loss.
        let stored: i64 = conn.query_row("SELECT COUNT(*) FROM audit_checkpoints", [], |row| {
            row.get(0)
        })?;
        if stored > 0 {
            problem.get_or_insert_with(|| {
                "the external audit checkpoint file is missing but signed checkpoints exist in the database"
                    .to_string()
            });
        }
    }

    if matches!(
        checkpoint_state,
        CheckpointState::Truncated { .. }
            | CheckpointState::InvalidMac
            | CheckpointState::Rewritten { .. }
            | CheckpointState::NotChecked
    ) {
        problem.get_or_insert_with(|| match checkpoint_state {
            CheckpointState::Truncated { .. } => {
                "the audit chain is shorter than its signed checkpoint".to_string()
            }
            CheckpointState::InvalidMac => {
                "the audit checkpoint failed its MAC (modified or signed with another key)"
                    .to_string()
            }
            CheckpointState::Rewritten { .. } => {
                "the audit chain was rewritten before the signed checkpoint".to_string()
            }
            _ => {
                "the audit checkpoint could not be authenticated without the vault key".to_string()
            }
        });
    }

    let head_seq = chain_head.map(|(seq, _)| seq).unwrap_or(entries);
    Ok(AuditVerification {
        ok: problem.is_none(),
        entries,
        head_seq,
        head_hash: previous,
        problem,
        checkpoint: checkpoint_state,
    })
}

/// Write the whole chain as newline-delimited canonical JSON for external
/// verification and archival.
pub fn export_jsonl(conn: &Connection, writer: &mut impl Write) -> Result<u64> {
    let records = read_all(conn)?;
    let mut count = 0;
    for record in records {
        let detail: Value = serde_json::from_str(&record.detail_json).map_err(|error| {
            KhemnoraError::Invalid(format!(
                "audit id {} has invalid detail JSON ({error}); export refused rather than lossy",
                record.id
            ))
        })?;
        let mut object: BTreeMap<&str, Value> = BTreeMap::new();
        object.insert("id", Value::from(record.id));
        object.insert("at", Value::from(record.at));
        object.insert("actor", Value::from(record.actor));
        object.insert("action", Value::from(record.action));
        object.insert("entity_type", Value::from(record.entity_type));
        object.insert("entity_id", Value::from(record.entity_id));
        object.insert("detail", detail);
        object.insert("event_id", Value::from(record.event_id));
        object.insert("prev_hash", Value::from(record.prev_hash));
        object.insert("entry_hash", Value::from(record.entry_hash));
        object.insert("schema_version", Value::from(record.schema_version));
        object.insert("client_id", Value::from(record.client_id));
        object.insert("session_id", Value::from(record.session_id));
        object.insert("task_id", Value::from(record.task_id));
        serde_json::to_writer(&mut *writer, &object)?;
        writer.write_all(b"\n")?;
        count += 1;
    }
    Ok(count)
}

/// External checkpoint path inside a vault directory.
pub fn checkpoint_path(vault_dir: &Path) -> PathBuf {
    vault_dir.join(CHECKPOINT_FILE)
}

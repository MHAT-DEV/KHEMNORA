//! Reviewable, reversible memory-change proposals produced by agents.
//!
//! A proposal is never a change by itself. Applying requires an approved
//! proposal; every apply writes a history row with before/after snapshots, and
//! a revert refuses to overwrite a memory that changed since the apply.

use std::collections::BTreeSet;
use std::str::FromStr;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::db::{audit, insert_memory_row, read_memory, update_memory_row, write_tags, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::{link_type, Memory, MemoryPatch, NewMemory};
use crate::notifications::{
    NewNotification, NotificationAction, NotificationCategory, NotificationSeverity,
    NotificationTarget,
};
use crate::now_rfc3339;

use super::MAX_COGNITIVE_PAGE;

/// Forward operation a proposal would perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryProposalKind {
    /// Create one memory from a candidate.
    Encode,
    /// Patch an existing memory.
    Update,
    /// Archive (never delete) an existing memory.
    Archive,
    /// Link two memories.
    Link,
    /// Synthesize episodic memories into one semantic memory.
    Consolidate,
    /// Replace an outdated memory with a corrected revision.
    Supersede,
}

impl MemoryProposalKind {
    pub const ALL: [MemoryProposalKind; 6] = [
        MemoryProposalKind::Encode,
        MemoryProposalKind::Update,
        MemoryProposalKind::Archive,
        MemoryProposalKind::Link,
        MemoryProposalKind::Consolidate,
        MemoryProposalKind::Supersede,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MemoryProposalKind::Encode => "encode",
            MemoryProposalKind::Update => "update",
            MemoryProposalKind::Archive => "archive",
            MemoryProposalKind::Link => "link",
            MemoryProposalKind::Consolidate => "consolidate",
            MemoryProposalKind::Supersede => "supersede",
        }
    }
}

impl std::fmt::Display for MemoryProposalKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryProposalKind {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "encode" => Ok(MemoryProposalKind::Encode),
            "update" => Ok(MemoryProposalKind::Update),
            "archive" => Ok(MemoryProposalKind::Archive),
            "link" => Ok(MemoryProposalKind::Link),
            "consolidate" => Ok(MemoryProposalKind::Consolidate),
            "supersede" => Ok(MemoryProposalKind::Supersede),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown memory proposal kind `{other}`"
            ))),
        }
    }
}

/// Review state of a cognitive proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CognitiveProposalStatus {
    Proposed,
    Approved,
    Rejected,
    Applied,
    Reverted,
    Failed,
}

impl CognitiveProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CognitiveProposalStatus::Proposed => "proposed",
            CognitiveProposalStatus::Approved => "approved",
            CognitiveProposalStatus::Rejected => "rejected",
            CognitiveProposalStatus::Applied => "applied",
            CognitiveProposalStatus::Reverted => "reverted",
            CognitiveProposalStatus::Failed => "failed",
        }
    }
}

impl FromStr for CognitiveProposalStatus {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "proposed" => Ok(CognitiveProposalStatus::Proposed),
            "approved" => Ok(CognitiveProposalStatus::Approved),
            "rejected" => Ok(CognitiveProposalStatus::Rejected),
            "applied" => Ok(CognitiveProposalStatus::Applied),
            "reverted" => Ok(CognitiveProposalStatus::Reverted),
            "failed" => Ok(CognitiveProposalStatus::Failed),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown proposal status `{other}`"
            ))),
        }
    }
}

/// One stored proposal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryProposal {
    pub id: String,
    pub kind: MemoryProposalKind,
    pub target_memory_id: Option<String>,
    pub payload: Value,
    pub rationale: String,
    pub confidence: Option<f64>,
    pub status: CognitiveProposalStatus,
    pub requested_by: String,
    pub idempotency_key: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub reviewed_at: Option<String>,
    pub reviewed_by: Option<String>,
    pub applied_at: Option<String>,
    pub reverted_at: Option<String>,
}

/// Input for preparing a proposal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMemoryProposal {
    pub kind: MemoryProposalKind,
    pub target_memory_id: Option<String>,
    pub payload: Value,
    pub rationale: String,
    pub confidence: Option<f64>,
    pub requested_by: String,
    pub idempotency_key: Option<String>,
}

impl NewMemoryProposal {
    pub fn new(
        kind: MemoryProposalKind,
        rationale: impl Into<String>,
        requested_by: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            target_memory_id: None,
            payload: json!({}),
            rationale: rationale.into(),
            confidence: None,
            requested_by: requested_by.into(),
            idempotency_key: None,
        }
    }

    pub fn with_target(mut self, memory_id: impl Into<String>) -> Self {
        self.target_memory_id = Some(memory_id.into());
        self
    }

    pub fn with_payload(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }

    pub fn with_confidence(mut self, confidence: f64) -> Self {
        self.confidence = Some(confidence.clamp(0.0, 1.0));
        self
    }

    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    fn validate(&self) -> Result<()> {
        if self.rationale.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "proposal rationale cannot be empty".to_string(),
            ));
        }
        if !self.payload.is_object() {
            return Err(KhemnoraError::Invalid(
                "proposal payload must be a JSON object".to_string(),
            ));
        }
        if let Some(confidence) = self.confidence {
            if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
                return Err(KhemnoraError::Invalid(
                    "proposal confidence must be between 0 and 1".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// One recorded apply/revert step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryProposalHistoryEntry {
    pub id: i64,
    pub proposal_id: String,
    pub action: String,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub actor: String,
    pub created_at: String,
}

const PROPOSAL_COLUMNS: &str = "id, kind, target_memory_id, payload_json, rationale, confidence, \
     status, requested_by, idempotency_key, last_error, created_at, reviewed_at, reviewed_by, \
     applied_at, reverted_at";

fn proposal_from_row(row: &Row<'_>) -> rusqlite::Result<MemoryProposal> {
    let kind: String = row.get(1)?;
    let payload_json: String = row.get(3)?;
    let status: String = row.get(6)?;
    let conversion = |column: usize, error: KhemnoraError| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    Ok(MemoryProposal {
        id: row.get(0)?,
        kind: MemoryProposalKind::from_str(&kind).map_err(|e| conversion(1, e))?,
        target_memory_id: row.get(2)?,
        payload: serde_json::from_str(&payload_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        rationale: row.get(4)?,
        confidence: row.get(5)?,
        status: CognitiveProposalStatus::from_str(&status).map_err(|e| conversion(6, e))?,
        requested_by: row.get(7)?,
        idempotency_key: row.get(8)?,
        last_error: row.get(9)?,
        created_at: row.get(10)?,
        reviewed_at: row.get(11)?,
        reviewed_by: row.get(12)?,
        applied_at: row.get(13)?,
        reverted_at: row.get(14)?,
    })
}

fn read_proposal(conn: &Connection, id: &str) -> Result<Option<MemoryProposal>> {
    Ok(conn
        .query_row(
            &format!("SELECT {PROPOSAL_COLUMNS} FROM memory_proposals WHERE id = ?1"),
            [id],
            proposal_from_row,
        )
        .optional()?)
}

fn payload<T: serde::de::DeserializeOwned>(proposal: &MemoryProposal, key: &str) -> Result<T> {
    let value = proposal
        .payload
        .get(key)
        .cloned()
        .ok_or_else(|| KhemnoraError::Invalid(format!("proposal payload missing `{key}`")))?;
    serde_json::from_value(value).map_err(Into::into)
}

fn insert_history(
    conn: &Connection,
    proposal_id: &str,
    action: &str,
    before: Option<&Value>,
    after: Option<&Value>,
    actor: &str,
) -> Result<i64> {
    let before_json = before.map(serde_json::to_string).transpose()?;
    let after_json = after.map(serde_json::to_string).transpose()?;
    conn.execute(
        "INSERT INTO memory_proposal_history \
         (proposal_id, action, before_json, after_json, actor, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            proposal_id,
            action,
            before_json,
            after_json,
            actor,
            now_rfc3339()
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Restore one memory exactly from a snapshot, as a new revision.
///
/// The caller checks the revision guard first. `kind` and validity fields are
/// restored too; tags are replaced with the snapshot's set.
fn restore_snapshot(
    conn: &Connection,
    snapshot: &Memory,
    actor: &str,
    note: &str,
) -> Result<Memory> {
    let current = read_memory(conn, &snapshot.id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", snapshot.id)))?;
    let now = now_rfc3339();
    let cue_anchors = serde_json::to_string(&snapshot.cue_anchors)?;
    let metadata = serde_json::to_string(&snapshot.metadata)?;
    conn.execute(
        "UPDATE memories SET kind = ?1, content = ?2, abstraction = ?3, cue_anchors_json = ?4, \
         confidence = ?5, verification = ?6, importance = ?7, valid_from = ?8, valid_to = ?9, \
         updated_at = ?10, archived_at = ?11, revision = ?12, metadata_json = ?13 WHERE id = ?14",
        params![
            snapshot.kind.as_str(),
            snapshot.content,
            snapshot.abstraction,
            cue_anchors,
            snapshot.confidence,
            snapshot.verification.as_str(),
            snapshot.importance,
            snapshot.valid_from,
            snapshot.valid_to,
            now,
            snapshot.archived_at,
            current.revision + 1,
            metadata,
            snapshot.id,
        ],
    )?;
    write_tags(conn, &snapshot.id, &snapshot.tags)?;
    let restored = read_memory(conn, &snapshot.id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {} after restore", snapshot.id)))?;
    crate::db::insert_revision(conn, &restored, "revert", Some(note))?;
    audit(
        conn,
        actor,
        "memory.revert",
        "memory",
        Some(&snapshot.id),
        json!({ "revision": restored.revision }),
    )?;
    Ok(restored)
}

fn canonical_link(from: &str, to: &str, link_type: &str) -> (String, String) {
    let symmetric = matches!(link_type, link_type::RELATED | link_type::CONTRADICTS);
    if symmetric && from > to {
        (to.to_string(), from.to_string())
    } else {
        (from.to_string(), to.to_string())
    }
}

/// Collect every embedded memory snapshot by `(id, revision)`.
fn collect_memory_versions(value: &serde_json::Value, out: &mut BTreeSet<(String, i64)>) {
    match value {
        serde_json::Value::Object(map) => {
            if let (Some(id), Some(revision)) = (
                map.get("id").and_then(serde_json::Value::as_str),
                map.get("revision").and_then(serde_json::Value::as_i64),
            ) {
                out.insert((id.to_string(), revision));
            }
            for child in map.values() {
                collect_memory_versions(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                collect_memory_versions(child, out);
            }
        }
        _ => {}
    }
}

impl Store {
    /// Prepare a proposal. Reusing an idempotency key returns the stored row.
    pub fn create_memory_proposal(&mut self, new: &NewMemoryProposal) -> Result<MemoryProposal> {
        new.validate()?;
        if let Some(key) = &new.idempotency_key {
            if let Some(existing) = self
                .conn
                .query_row(
                    &format!("SELECT {PROPOSAL_COLUMNS} FROM memory_proposals WHERE idempotency_key = ?1"),
                    [key],
                    proposal_from_row,
                )
                .optional()?
            {
                return Ok(existing);
            }
        }
        if let Some(target) = &new.target_memory_id {
            if self.get_memory(target)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {target}")));
            }
        }
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let payload = serde_json::to_string(&new.payload)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO memory_proposals (id, kind, target_memory_id, payload_json, rationale, \
             confidence, status, requested_by, idempotency_key, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'proposed', ?7, ?8, ?9)",
            params![
                id,
                new.kind.as_str(),
                new.target_memory_id,
                payload,
                new.rationale,
                new.confidence,
                new.requested_by,
                new.idempotency_key,
                now
            ],
        )?;
        audit(
            &tx,
            &new.requested_by,
            "memory.proposal.create",
            "memory_proposal",
            Some(&id),
            json!({ "kind": new.kind.as_str(), "target": new.target_memory_id }),
        )?;
        tx.commit()?;
        let stored = read_proposal(&self.conn, &id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id} after insert")))?;
        self.notify_pending_proposals();
        Ok(stored)
    }

    /// One grouped Inbox entry for every proposal waiting on a human. The
    /// count is refreshed on each new proposal instead of adding one row per
    /// proposal. Best effort: the proposal itself is already committed.
    fn notify_pending_proposals(&mut self) {
        let pending: i64 = match self.conn.query_row(
            "SELECT COUNT(*) FROM memory_proposals WHERE status = 'proposed'",
            [],
            |row| row.get(0),
        ) {
            Ok(count) => count,
            Err(_) => return,
        };
        let Ok(target) = NotificationTarget::parse("cognitive") else {
            return;
        };
        let new = NewNotification::new(
            NotificationCategory::Agent,
            "agent.proposal.pending",
            NotificationSeverity::Warning,
            "Agent proposals need review",
        )
        .message(format!("{pending} proposal(s) are waiting for review."))
        .source("cognitive")
        .dedup("agent:proposals:pending")
        .metadata("pending", pending.to_string())
        .target(target.clone())
        .action(NotificationAction::navigate(
            "open-proposals",
            "Review proposals",
            target,
        ));
        let _ = self.notify(&new);
    }

    pub fn get_memory_proposal(&self, id: &str) -> Result<Option<MemoryProposal>> {
        read_proposal(&self.conn, id)
    }

    pub fn list_memory_proposals(
        &self,
        status: Option<CognitiveProposalStatus>,
        kind: Option<MemoryProposalKind>,
        limit: usize,
    ) -> Result<Vec<MemoryProposal>> {
        let limit = limit.min(MAX_COGNITIVE_PAGE) as i64;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PROPOSAL_COLUMNS} FROM memory_proposals \
             WHERE (?1 IS NULL OR status = ?1) AND (?2 IS NULL OR kind = ?2) \
             ORDER BY created_at DESC, id LIMIT ?3"
        ))?;
        let rows = stmt.query_map(
            params![status.map(|s| s.as_str()), kind.map(|k| k.as_str()), limit],
            proposal_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Proposals whose target is `memory_id`, newest first.
    pub fn memory_proposals_for(
        &self,
        memory_id: &str,
        limit: usize,
    ) -> Result<Vec<MemoryProposal>> {
        let limit = limit.min(MAX_COGNITIVE_PAGE) as i64;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {PROPOSAL_COLUMNS} FROM memory_proposals \
             WHERE target_memory_id = ?1 ORDER BY created_at DESC, id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![memory_id, limit], proposal_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Approve or reject a proposed change.
    pub fn review_memory_proposal(
        &mut self,
        id: &str,
        approve: bool,
        reviewer: &str,
    ) -> Result<MemoryProposal> {
        if reviewer.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "reviewer cannot be empty".to_string(),
            ));
        }
        let now = now_rfc3339();
        let status = if approve { "approved" } else { "rejected" };
        let changed = self.conn.execute(
            "UPDATE memory_proposals SET status = ?1, reviewed_at = ?2, reviewed_by = ?3 \
             WHERE id = ?4 AND status = 'proposed'",
            params![status, now, reviewer, id],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {id} is not awaiting review"
            )));
        }
        self.append_audit(
            reviewer,
            if approve {
                "memory.proposal.approve"
            } else {
                "memory.proposal.reject"
            },
            "memory_proposal",
            Some(id),
            json!({}),
        )?;
        self.get_memory_proposal(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id}")))
    }

    /// Reject a proposal that is awaiting review.
    pub fn reject_memory_proposal(&mut self, id: &str, reviewer: &str) -> Result<MemoryProposal> {
        self.review_memory_proposal(id, false, reviewer)
    }

    /// Apply an approved proposal atomically and record its snapshots.
    pub fn apply_memory_proposal(&mut self, id: &str, actor: &str) -> Result<MemoryProposal> {
        let tx = self.conn.transaction()?;
        let proposal = read_proposal(&tx, id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id}")))?;
        if proposal.status != CognitiveProposalStatus::Approved {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {id} is {}; approve it before applying",
                proposal.status.as_str()
            )));
        }

        let (before, after) = match proposal.kind {
            MemoryProposalKind::Encode => {
                let new: NewMemory = payload(&proposal, "memory")?;
                let memory_id = Uuid::new_v4().to_string();
                let memory = insert_memory_row(&tx, &memory_id, &new, actor)?;
                if let Some(document_id) =
                    proposal.payload.get("document_id").and_then(Value::as_str)
                {
                    let quote = proposal.payload.get("quote").and_then(Value::as_str);
                    tx.execute(
                        "INSERT INTO memory_sources (memory_id, document_id, locator, quote, created_at) \
                         VALUES (?1, ?2, NULL, ?3, ?4)",
                        params![memory.id, document_id, quote, now_rfc3339()],
                    )?;
                }
                let mut links = Vec::new();
                if let Some(associate_ids) = proposal
                    .payload
                    .get("associate_ids")
                    .and_then(Value::as_array)
                {
                    for other in associate_ids.iter().filter_map(Value::as_str) {
                        if other == memory.id {
                            continue;
                        }
                        if read_memory(&tx, other)?.is_none() {
                            return Err(KhemnoraError::NotFound(format!("memory {other}")));
                        }
                        let (left, right) = canonical_link(&memory.id, other, link_type::RELATED);
                        let inserted = tx.execute(
                            "INSERT OR IGNORE INTO memory_links \
                             (from_memory_id, to_memory_id, link_type, created_at) \
                             VALUES (?1, ?2, ?3, ?4)",
                            params![left, right, link_type::RELATED, now_rfc3339()],
                        )?;
                        if inserted > 0 {
                            links.push(json!({
                                "from": left, "to": right, "link_type": link_type::RELATED
                            }));
                        }
                    }
                }
                let mut entity_links = Vec::new();
                if let Some(entity_ids) =
                    proposal.payload.get("entity_ids").and_then(Value::as_array)
                {
                    for entity_id in entity_ids.iter().filter_map(Value::as_str) {
                        let inserted = tx.execute(
                            "INSERT OR IGNORE INTO memory_entities \
                             (memory_id, entity_id, role, confidence, provenance_json) \
                             VALUES (?1, ?2, 'mentioned', 0.5, '{\"source\":\"cognitive_proposal\"}')",
                            params![memory.id, entity_id],
                        )?;
                        if inserted > 0 {
                            entity_links.push(json!({
                                "entity_id": entity_id, "role": "mentioned"
                            }));
                        }
                    }
                }
                (
                    None,
                    json!({ "memory": memory, "links": links, "entity_links": entity_links }),
                )
            }
            MemoryProposalKind::Update => {
                let target = proposal
                    .target_memory_id
                    .as_deref()
                    .ok_or_else(|| KhemnoraError::Invalid("update needs a target".into()))?;
                let expected: Option<i64> = proposal
                    .payload
                    .get("expected_revision")
                    .and_then(Value::as_i64);
                let current = read_memory(&tx, target)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target}")))?;
                if let Some(expected) = expected {
                    if current.revision != expected {
                        return Err(KhemnoraError::Conflict(format!(
                            "memory {target} is at revision {}, proposal expected {expected}",
                            current.revision
                        )));
                    }
                }
                let mut patch: MemoryPatch = payload(&proposal, "patch")?;
                patch.change_note = Some(format!("proposal {id}: {}", proposal.rationale));
                let updated = update_memory_row(&tx, target, &patch, actor)?;
                (Some(json!(current)), json!(updated))
            }
            MemoryProposalKind::Archive => {
                let target = proposal
                    .target_memory_id
                    .as_deref()
                    .ok_or_else(|| KhemnoraError::Invalid("archive needs a target".into()))?;
                let expected: Option<i64> = proposal
                    .payload
                    .get("expected_revision")
                    .and_then(Value::as_i64);
                let current = read_memory(&tx, target)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target}")))?;
                if let Some(expected) = expected {
                    if current.revision != expected {
                        return Err(KhemnoraError::Conflict(format!(
                            "memory {target} is at revision {}, proposal expected {expected}",
                            current.revision
                        )));
                    }
                }
                let patch = MemoryPatch {
                    archive: true,
                    change_note: Some(format!("proposal {id}: {}", proposal.rationale)),
                    ..MemoryPatch::default()
                };
                let updated = update_memory_row(&tx, target, &patch, actor)?;
                (Some(json!(current)), json!(updated))
            }
            MemoryProposalKind::Link => {
                let from = proposal
                    .target_memory_id
                    .as_deref()
                    .ok_or_else(|| KhemnoraError::Invalid("link needs a source target".into()))?;
                let to: String = payload(&proposal, "to_memory_id")?;
                let raw_type: String = payload(&proposal, "link_type")?;
                let link_type = crate::lifecycle::normalize_link_type(&raw_type);
                if link_type.is_empty() {
                    return Err(KhemnoraError::Invalid("link type cannot be empty".into()));
                }
                for memory_id in [from, to.as_str()] {
                    if read_memory(&tx, memory_id)?.is_none() {
                        return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
                    }
                }
                let (left, right) = canonical_link(from, &to, &link_type);
                tx.execute(
                    "INSERT OR IGNORE INTO memory_links \
                     (from_memory_id, to_memory_id, link_type, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![left, right, link_type, now_rfc3339()],
                )?;
                (
                    None,
                    json!({ "from": left, "to": right, "link_type": link_type }),
                )
            }
            MemoryProposalKind::Consolidate => {
                let new: NewMemory = payload(&proposal, "memory")?;
                let members: Vec<String> = payload(&proposal, "member_ids")?;
                if members.is_empty() {
                    return Err(KhemnoraError::Invalid(
                        "consolidation needs at least one member".into(),
                    ));
                }
                for member in &members {
                    if read_memory(&tx, member)?.is_none() {
                        return Err(KhemnoraError::NotFound(format!("memory {member}")));
                    }
                }
                let memory_id = Uuid::new_v4().to_string();
                let memory = insert_memory_row(&tx, &memory_id, &new, actor)?;
                let mut links = Vec::new();
                for member in &members {
                    tx.execute(
                        "INSERT OR IGNORE INTO memory_links \
                         (from_memory_id, to_memory_id, link_type, created_at) \
                         VALUES (?1, ?2, 'derived_from', ?3)",
                        params![memory.id, member, now_rfc3339()],
                    )?;
                    links.push(
                        json!({ "from": memory.id, "to": member, "link_type": "derived_from" }),
                    );
                }
                (
                    None,
                    json!({ "memory": memory, "member_ids": members, "links": links }),
                )
            }
            MemoryProposalKind::Supersede => {
                let target = proposal
                    .target_memory_id
                    .as_deref()
                    .ok_or_else(|| KhemnoraError::Invalid("supersede needs a target".into()))?;
                let old = read_memory(&tx, target)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target}")))?;
                let new: NewMemory = payload(&proposal, "memory")?;
                let memory_id = Uuid::new_v4().to_string();
                let created = insert_memory_row(&tx, &memory_id, &new, actor)?;
                let patch = MemoryPatch {
                    archive: true,
                    valid_to: Some(now_rfc3339()),
                    change_note: Some(format!(
                        "superseded by {}: {}",
                        created.id, proposal.rationale
                    )),
                    ..MemoryPatch::default()
                };
                let replaced = update_memory_row(&tx, target, &patch, actor)?;
                tx.execute(
                    "INSERT OR IGNORE INTO memory_links \
                     (from_memory_id, to_memory_id, link_type, created_at) \
                     VALUES (?1, ?2, 'supersedes', ?3)",
                    params![created.id, target, now_rfc3339()],
                )?;
                (
                    Some(json!({ "memory": old })),
                    json!({ "memory": created, "replaced": replaced }),
                )
            }
        };

        let now = now_rfc3339();
        let mut versions = BTreeSet::new();
        collect_memory_versions(&after, &mut versions);
        for (memory_id, revision) in versions {
            super::events::enqueue_memory_lifecycle_in_tx(&tx, &memory_id, revision, &now)?;
        }
        tx.execute(
            "UPDATE memory_proposals SET status = 'applied', applied_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        insert_history(&tx, id, "apply", before.as_ref(), Some(&after), actor)?;
        audit(
            &tx,
            actor,
            "memory.proposal.apply",
            "memory_proposal",
            Some(id),
            json!({ "kind": proposal.kind.as_str() }),
        )?;
        tx.commit()?;
        self.get_memory_proposal(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id}")))
    }

    /// Reverse an applied proposal without overwriting newer memory revisions.
    pub fn revert_memory_proposal(&mut self, id: &str, actor: &str) -> Result<MemoryProposal> {
        let tx = self.conn.transaction()?;
        let proposal = read_proposal(&tx, id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id}")))?;
        if proposal.status != CognitiveProposalStatus::Applied {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {id} is {}; only an applied proposal can be reverted",
                proposal.status.as_str()
            )));
        }
        let (before, after): (Option<String>, Option<String>) = tx.query_row(
            "SELECT before_json, after_json FROM memory_proposal_history \
             WHERE proposal_id = ?1 AND action = 'apply' ORDER BY id DESC LIMIT 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let after: Value = serde_json::from_str(
            after
                .as_deref()
                .ok_or_else(|| KhemnoraError::Conflict("apply history is missing".into()))?,
        )?;
        let before: Option<Value> = before.as_deref().map(serde_json::from_str).transpose()?;

        let revert_after = match proposal.kind {
            MemoryProposalKind::Encode => {
                let memory: Memory = serde_json::from_value(after["memory"].clone())?;
                let current = read_memory(&tx, &memory.id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", memory.id)))?;
                if current.revision != memory.revision {
                    return Err(KhemnoraError::Conflict(format!(
                        "memory {} changed after apply (revision {} -> {})",
                        memory.id, memory.revision, current.revision
                    )));
                }
                if let Some(links) = after["links"].as_array() {
                    for link in links {
                        tx.execute(
                            "DELETE FROM memory_links WHERE from_memory_id = ?1 \
                             AND to_memory_id = ?2 AND link_type = ?3",
                            params![
                                link["from"].as_str().unwrap_or_default(),
                                link["to"].as_str().unwrap_or_default(),
                                link["link_type"].as_str().unwrap_or_default()
                            ],
                        )?;
                    }
                }
                if let Some(links) = after["entity_links"].as_array() {
                    for link in links {
                        tx.execute(
                            "DELETE FROM memory_entities WHERE memory_id = ?1 \
                             AND entity_id = ?2 AND role = ?3",
                            params![
                                memory.id,
                                link["entity_id"].as_str().unwrap_or_default(),
                                link["role"].as_str().unwrap_or("mentioned")
                            ],
                        )?;
                    }
                }
                let patch = MemoryPatch {
                    archive: true,
                    change_note: Some(format!("revert proposal {id}")),
                    ..MemoryPatch::default()
                };
                let reverted = update_memory_row(&tx, &memory.id, &patch, actor)?;
                json!({ "memory": reverted })
            }
            MemoryProposalKind::Consolidate => {
                let memory: Memory = serde_json::from_value(after["memory"].clone())?;
                let current = read_memory(&tx, &memory.id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", memory.id)))?;
                if current.revision != memory.revision {
                    return Err(KhemnoraError::Conflict(format!(
                        "memory {} changed after apply (revision {} -> {})",
                        memory.id, memory.revision, current.revision
                    )));
                }
                if let Some(links) = after["links"].as_array() {
                    for link in links {
                        let from = link["from"].as_str().unwrap_or_default();
                        let to = link["to"].as_str().unwrap_or_default();
                        let kind = link["link_type"].as_str().unwrap_or_default();
                        tx.execute(
                            "DELETE FROM memory_links WHERE from_memory_id = ?1 \
                             AND to_memory_id = ?2 AND link_type = ?3",
                            params![from, to, kind],
                        )?;
                    }
                }
                let patch = MemoryPatch {
                    archive: true,
                    change_note: Some(format!("revert proposal {id}")),
                    ..MemoryPatch::default()
                };
                let reverted = update_memory_row(&tx, &memory.id, &patch, actor)?;
                json!({ "memory": reverted })
            }
            MemoryProposalKind::Link => {
                let from = after["from"].as_str().unwrap_or_default();
                let to = after["to"].as_str().unwrap_or_default();
                let kind = after["link_type"].as_str().unwrap_or_default();
                tx.execute(
                    "DELETE FROM memory_links WHERE from_memory_id = ?1 \
                     AND to_memory_id = ?2 AND link_type = ?3",
                    params![from, to, kind],
                )?;
                json!({ "removed_link": after })
            }
            MemoryProposalKind::Update | MemoryProposalKind::Archive => {
                let expected: Memory = serde_json::from_value(after.clone())?;
                let snapshot: Memory = serde_json::from_value(
                    before
                        .as_ref()
                        .and_then(|value| {
                            value.get("memory").cloned().or_else(|| Some(value.clone()))
                        })
                        .ok_or_else(|| {
                            KhemnoraError::Conflict("before snapshot is missing".into())
                        })?,
                )?;
                let current = read_memory(&tx, &expected.id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", expected.id)))?;
                if current.revision != expected.revision {
                    return Err(KhemnoraError::Conflict(format!(
                        "memory {} changed after apply (revision {} -> {})",
                        expected.id, expected.revision, current.revision
                    )));
                }
                let restored =
                    restore_snapshot(&tx, &snapshot, actor, &format!("revert proposal {id}"))?;
                json!({ "memory": restored })
            }
            MemoryProposalKind::Supersede => {
                let created: Memory = serde_json::from_value(after["memory"].clone())?;
                let replaced: Memory = serde_json::from_value(after["replaced"].clone())?;
                let current_created = read_memory(&tx, &created.id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", created.id)))?;
                if current_created.revision != created.revision {
                    return Err(KhemnoraError::Conflict(format!(
                        "superseding memory {} changed after apply",
                        created.id
                    )));
                }
                let current_replaced = read_memory(&tx, &replaced.id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", replaced.id)))?;
                if current_replaced.revision != replaced.revision {
                    return Err(KhemnoraError::Conflict(format!(
                        "superseded memory {} changed after apply",
                        replaced.id
                    )));
                }
                let snapshot: Memory = serde_json::from_value(
                    before
                        .as_ref()
                        .and_then(|value| value.get("memory").cloned())
                        .ok_or_else(|| {
                            KhemnoraError::Conflict("before snapshot is missing".into())
                        })?,
                )?;
                let restored =
                    restore_snapshot(&tx, &snapshot, actor, &format!("revert proposal {id}"))?;
                let patch = MemoryPatch {
                    archive: true,
                    change_note: Some(format!("revert supersession by proposal {id}")),
                    ..MemoryPatch::default()
                };
                let archived = update_memory_row(&tx, &created.id, &patch, actor)?;
                json!({ "restored": restored, "archived": archived })
            }
        };

        let now = now_rfc3339();
        let mut versions = BTreeSet::new();
        collect_memory_versions(&revert_after, &mut versions);
        for (memory_id, revision) in versions {
            super::events::enqueue_memory_lifecycle_in_tx(&tx, &memory_id, revision, &now)?;
        }
        tx.execute(
            "UPDATE memory_proposals SET status = 'reverted', reverted_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        insert_history(&tx, id, "revert", Some(&after), Some(&revert_after), actor)?;
        audit(
            &tx,
            actor,
            "memory.proposal.revert",
            "memory_proposal",
            Some(id),
            json!({ "kind": proposal.kind.as_str() }),
        )?;
        tx.commit()?;
        self.get_memory_proposal(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {id}")))
    }

    /// Recorded apply/revert steps for one proposal.
    pub fn memory_proposal_history(&self, id: &str) -> Result<Vec<MemoryProposalHistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, proposal_id, action, before_json, after_json, actor, created_at \
             FROM memory_proposal_history WHERE proposal_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([id], |row| {
            let before_json: Option<String> = row.get(3)?;
            let after_json: Option<String> = row.get(4)?;
            Ok(MemoryProposalHistoryEntry {
                id: row.get(0)?,
                proposal_id: row.get(1)?,
                action: row.get(2)?,
                before: before_json
                    .map(|value| serde_json::from_str(&value))
                    .transpose()
                    .map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                after: after_json
                    .map(|value| serde_json::from_str(&value))
                    .transpose()
                    .map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                actor: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MemoryKind;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn encode_proposal_is_reviewed_applied_and_reverted() {
        let mut store = store();
        let proposal = store
            .create_memory_proposal(
                &NewMemoryProposal::new(
                    MemoryProposalKind::Encode,
                    "durable fact from an agent observation",
                    "agent:test",
                )
                .with_payload(json!({
                    "memory": NewMemory::new(MemoryKind::Semantic, "KHEMNORA runs locally")
                }))
                .with_idempotency_key("encode:test:1"),
            )
            .unwrap();
        // Idempotent replay.
        let replay = store
            .create_memory_proposal(
                &NewMemoryProposal::new(MemoryProposalKind::Encode, "again", "agent:test")
                    .with_payload(json!({
                        "memory": NewMemory::new(MemoryKind::Semantic, "different content")
                    }))
                    .with_idempotency_key("encode:test:1"),
            )
            .unwrap();
        assert_eq!(proposal.id, replay.id);

        let error = store
            .apply_memory_proposal(&proposal.id, "agent:test")
            .unwrap_err();
        assert!(error.to_string().contains("approve"), "{error}");
        store
            .review_memory_proposal(&proposal.id, true, "user")
            .unwrap();
        let applied = store
            .apply_memory_proposal(&proposal.id, "agent:test")
            .unwrap();
        assert_eq!(applied.status, CognitiveProposalStatus::Applied);
        let history = store.memory_proposal_history(&proposal.id).unwrap();
        assert_eq!(history.len(), 1);
        let created: Memory =
            serde_json::from_value(history[0].after.clone().unwrap()["memory"].clone()).unwrap();
        assert_eq!(created.content, "KHEMNORA runs locally");
        // Apply commits the memory and its outbox events together.
        let events = store.list_memory_events(None, 50).unwrap();
        assert!(events.iter().any(|event| {
            event.kind == super::super::MemoryEventKind::IndexRequested
                && event.payload["memory_id"].as_str() == Some(created.id.as_str())
        }));

        let reverted = store.revert_memory_proposal(&proposal.id, "user").unwrap();
        assert_eq!(reverted.status, CognitiveProposalStatus::Reverted);
        let after = store.get_memory(&created.id).unwrap().unwrap();
        assert!(after.archived_at.is_some());
        assert!(after.revision > created.revision);
    }

    #[test]
    fn update_revert_refuses_to_overwrite_a_newer_revision() {
        let mut store = store();
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "original value"),
                "user",
            )
            .unwrap();
        let proposal = store
            .create_memory_proposal(
                &NewMemoryProposal::new(MemoryProposalKind::Update, "correct it", "agent:test")
                    .with_target(&memory.id)
                    .with_payload(json!({
                        "patch": MemoryPatch { content: Some("corrected value".into()), ..Default::default() },
                        "expected_revision": memory.revision,
                    })),
            )
            .unwrap();
        store
            .review_memory_proposal(&proposal.id, true, "user")
            .unwrap();
        store
            .apply_memory_proposal(&proposal.id, "agent:test")
            .unwrap();
        // Another writer advances the revision.
        store
            .update_memory(
                &memory.id,
                &MemoryPatch {
                    importance: Some(0.9),
                    ..Default::default()
                },
                "other",
            )
            .unwrap();
        let error = store
            .revert_memory_proposal(&proposal.id, "user")
            .unwrap_err();
        assert!(error.to_string().contains("changed after apply"), "{error}");
    }

    #[test]
    fn stale_expected_revision_blocks_apply() {
        let mut store = store();
        let memory = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "value"), "user")
            .unwrap();
        let proposal = store
            .create_memory_proposal(
                &NewMemoryProposal::new(MemoryProposalKind::Archive, "stale archive", "agent")
                    .with_target(&memory.id)
                    .with_payload(json!({ "expected_revision": memory.revision })),
            )
            .unwrap();
        store
            .update_memory(
                &memory.id,
                &MemoryPatch {
                    importance: Some(0.8),
                    ..Default::default()
                },
                "other",
            )
            .unwrap();
        store
            .review_memory_proposal(&proposal.id, true, "user")
            .unwrap();
        let error = store
            .apply_memory_proposal(&proposal.id, "agent")
            .unwrap_err();
        assert!(error.to_string().contains("expected"), "{error}");
    }

    #[test]
    fn pending_proposals_are_grouped_into_one_notification() {
        let mut store = store();
        for index in 0..3 {
            store
                .create_memory_proposal(&NewMemoryProposal::new(
                    MemoryProposalKind::Encode,
                    format!("fact {index}"),
                    "agent:test",
                ))
                .unwrap();
        }
        let notifications = store
            .list_notifications(&crate::notifications::NotificationFilter::default())
            .unwrap();
        assert_eq!(notifications.len(), 1, "one grouped review entry");
        assert_eq!(
            notifications[0].dedup_key.as_deref(),
            Some("agent:proposals:pending")
        );
        assert_eq!(notifications[0].occurrences, 3);
        assert!(notifications[0].message.contains('3'));
        assert_eq!(notifications[0].severity, NotificationSeverity::Warning);
    }
}

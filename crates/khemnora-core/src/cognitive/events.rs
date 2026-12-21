//! Durable cognitive event outbox.
//!
//! A memory row is committed before its derived work is enqueued. `event_key`
//! is unique, so a replayed observation or a retried pipeline stage enqueues
//! once. A worker claims one event with a compare-and-set inside an immediate
//! transaction, performs one idempotent handler, then completes or fails it.
//! An interrupted worker's lease expires and the event becomes claimable
//! again; a poisoned event is parked as `dead` after bounded attempts.

use std::str::FromStr;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

use super::{EVENT_LEASE_MINUTES, MAX_COGNITIVE_PAGE, MAX_EVENT_ATTEMPTS};

/// Kinds of durable cognitive work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEventKind {
    CandidateObserved,
    MemoryEncoded,
    MemoryUpdated,
    AssociationSuggested,
    ConsolidationProposed,
    ReflectionCompleted,
    IndexRequested,
    RetrievalCacheInvalidated,
    ProposalApplied,
    ProposalReverted,
}

impl MemoryEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryEventKind::CandidateObserved => "candidate_observed",
            MemoryEventKind::MemoryEncoded => "memory_encoded",
            MemoryEventKind::MemoryUpdated => "memory_updated",
            MemoryEventKind::AssociationSuggested => "association_suggested",
            MemoryEventKind::ConsolidationProposed => "consolidation_proposed",
            MemoryEventKind::ReflectionCompleted => "reflection_completed",
            MemoryEventKind::IndexRequested => "index_requested",
            MemoryEventKind::RetrievalCacheInvalidated => "retrieval_cache_invalidated",
            MemoryEventKind::ProposalApplied => "proposal_applied",
            MemoryEventKind::ProposalReverted => "proposal_reverted",
        }
    }
}

impl std::fmt::Display for MemoryEventKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryEventKind {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "candidate_observed" => Ok(MemoryEventKind::CandidateObserved),
            "memory_encoded" => Ok(MemoryEventKind::MemoryEncoded),
            "memory_updated" => Ok(MemoryEventKind::MemoryUpdated),
            "association_suggested" => Ok(MemoryEventKind::AssociationSuggested),
            "consolidation_proposed" => Ok(MemoryEventKind::ConsolidationProposed),
            "reflection_completed" => Ok(MemoryEventKind::ReflectionCompleted),
            "index_requested" => Ok(MemoryEventKind::IndexRequested),
            "retrieval_cache_invalidated" => Ok(MemoryEventKind::RetrievalCacheInvalidated),
            "proposal_applied" => Ok(MemoryEventKind::ProposalApplied),
            "proposal_reverted" => Ok(MemoryEventKind::ProposalReverted),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown memory event kind `{other}`"
            ))),
        }
    }
}

/// Processing state of one outbox row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryEventStatus {
    Pending,
    Processing,
    Done,
    Failed,
    Dead,
}

impl MemoryEventStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryEventStatus::Pending => "pending",
            MemoryEventStatus::Processing => "processing",
            MemoryEventStatus::Done => "done",
            MemoryEventStatus::Failed => "failed",
            MemoryEventStatus::Dead => "dead",
        }
    }
}

impl FromStr for MemoryEventStatus {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pending" => Ok(MemoryEventStatus::Pending),
            "processing" => Ok(MemoryEventStatus::Processing),
            "done" => Ok(MemoryEventStatus::Done),
            "failed" => Ok(MemoryEventStatus::Failed),
            "dead" => Ok(MemoryEventStatus::Dead),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown memory event status `{other}`"
            ))),
        }
    }
}

/// One durable event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEvent {
    pub id: i64,
    pub event_key: String,
    pub kind: MemoryEventKind,
    pub payload: Value,
    pub status: MemoryEventStatus,
    pub attempts: i64,
    pub available_at: String,
    pub locked_at: Option<String>,
    pub locked_by: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub processed_at: Option<String>,
}

/// Result of one bounded worker run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EventProcessReport {
    pub claimed: usize,
    pub completed: usize,
    pub failed: usize,
    pub dead: usize,
    /// True when at least one handler ran the incremental indexer.
    pub indexed: bool,
}

const EVENT_COLUMNS: &str = "id, event_key, kind, payload_json, status, attempts, available_at, \
     locked_at, locked_by, last_error, created_at, updated_at, processed_at";

fn event_from_row(row: &Row<'_>) -> rusqlite::Result<MemoryEvent> {
    let kind: String = row.get(2)?;
    let payload_json: String = row.get(3)?;
    let status: String = row.get(4)?;
    let conversion = |column: usize, error: KhemnoraError| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    Ok(MemoryEvent {
        id: row.get(0)?,
        event_key: row.get(1)?,
        kind: MemoryEventKind::from_str(&kind).map_err(|e| conversion(2, e))?,
        payload: serde_json::from_str(&payload_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        status: MemoryEventStatus::from_str(&status).map_err(|e| conversion(4, e))?,
        attempts: row.get(5)?,
        available_at: row.get(6)?,
        locked_at: row.get(7)?,
        locked_by: row.get(8)?,
        last_error: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
        processed_at: row.get(12)?,
    })
}

fn shift_minutes(instant: &str, minutes: i64) -> String {
    chrono::DateTime::parse_from_rfc3339(instant)
        .map(|parsed| {
            (parsed + chrono::Duration::minutes(minutes))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .unwrap_or_else(|_| instant.to_string())
}

/// Insert one event idempotently on an existing connection or transaction.
pub(crate) fn enqueue_event_in_tx(
    conn: &Connection,
    event_key: &str,
    kind: MemoryEventKind,
    payload: &Value,
    now: &str,
) -> Result<()> {
    let payload_json = serde_json::to_string(payload)?;
    conn.execute(
        "INSERT OR IGNORE INTO memory_events \
         (event_key, kind, payload_json, status, attempts, available_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, 'pending', 0, ?4, ?4, ?4)",
        params![event_key, kind.as_str(), payload_json, now],
    )?;
    Ok(())
}

/// Enqueue the lifecycle events for one committed memory revision.
///
/// The keys include the revision, so a replay for an older revision cannot
/// suppress the event for a newer one, and an asynchronous handler always
/// reads current authoritative data.
pub(crate) fn enqueue_memory_lifecycle_in_tx(
    conn: &Connection,
    memory_id: &str,
    revision: i64,
    now: &str,
) -> Result<()> {
    for (prefix, kind) in [
        ("memory", MemoryEventKind::MemoryEncoded),
        ("index", MemoryEventKind::IndexRequested),
        ("cache", MemoryEventKind::RetrievalCacheInvalidated),
    ] {
        enqueue_event_in_tx(
            conn,
            &format!("{prefix}:{memory_id}:{revision}"),
            kind,
            &serde_json::json!({ "memory_id": memory_id, "revision": revision }),
            now,
        )?;
    }
    Ok(())
}

impl Store {
    /// Enqueue one event idempotently by `event_key`.
    ///
    /// A replayed key returns the already stored event; it never resets its
    /// attempts or status.
    pub fn enqueue_memory_event(
        &mut self,
        event_key: &str,
        kind: MemoryEventKind,
        payload: &Value,
    ) -> Result<MemoryEvent> {
        let event_key = event_key.trim();
        if event_key.is_empty() {
            return Err(KhemnoraError::Invalid(
                "memory event requires an idempotency key".to_string(),
            ));
        }
        let now = now_rfc3339();
        enqueue_event_in_tx(&self.conn, event_key, kind, payload, &now)?;
        self.conn
            .query_row(
                &format!("SELECT {EVENT_COLUMNS} FROM memory_events WHERE event_key = ?1"),
                [event_key],
                event_from_row,
            )
            .map_err(Into::into)
    }

    /// Claim the oldest available event for `worker`.
    ///
    /// Expired leases are released first. The claim is a compare-and-set, so
    /// two workers cannot process the same row.
    pub fn claim_memory_event(&mut self, worker: &str, now: &str) -> Result<Option<MemoryEvent>> {
        if worker.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "event worker requires a name".to_string(),
            ));
        }
        let lease_cutoff = shift_minutes(now, -EVENT_LEASE_MINUTES);
        let tx = self.conn.transaction()?;
        // A worker that died after the last allowed attempt is parked, not
        // returned to the queue forever.
        tx.execute(
            "UPDATE memory_events SET status = 'dead', locked_at = NULL, locked_by = NULL, \
             last_error = COALESCE(last_error, 'lease expired after max attempts'), updated_at = ?1 \
             WHERE status = 'processing' AND locked_at IS NOT NULL AND locked_at <= ?2 \
               AND attempts >= ?3",
            params![now, lease_cutoff, MAX_EVENT_ATTEMPTS],
        )?;
        tx.execute(
            "UPDATE memory_events SET status = 'pending', locked_at = NULL, \
             locked_by = NULL, available_at = ?1, updated_at = ?1 \
             WHERE status = 'processing' AND locked_at IS NOT NULL AND locked_at <= ?2",
            params![now, lease_cutoff],
        )?;
        let candidate: Option<i64> = tx
            .query_row(
                "SELECT id FROM memory_events \
                 WHERE status IN ('pending', 'failed') AND available_at <= ?1 \
                 ORDER BY id LIMIT 1",
                [now],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = candidate else {
            tx.commit()?;
            return Ok(None);
        };
        let changed = tx.execute(
            "UPDATE memory_events SET status = 'processing', attempts = attempts + 1, \
             locked_at = ?1, locked_by = ?2, updated_at = ?1 \
             WHERE id = ?3 AND status IN ('pending', 'failed')",
            params![now, worker, id],
        )?;
        if changed != 1 {
            tx.commit()?;
            return Ok(None);
        }
        let event = tx.query_row(
            &format!("SELECT {EVENT_COLUMNS} FROM memory_events WHERE id = ?1"),
            [id],
            event_from_row,
        )?;
        tx.commit()?;
        Ok(Some(event))
    }

    /// Mark a claimed event done. Fails if the caller no longer owns it.
    pub fn complete_memory_event(&mut self, id: i64, worker: &str) -> Result<bool> {
        let now = now_rfc3339();
        let changed = self.conn.execute(
            "UPDATE memory_events SET status = 'done', locked_at = NULL, locked_by = NULL, \
             last_error = NULL, processed_at = ?1, updated_at = ?1 \
             WHERE id = ?2 AND status = 'processing' AND locked_by = ?3",
            params![now, id, worker],
        )?;
        Ok(changed == 1)
    }

    /// Record a handler failure and schedule a bounded retry.
    ///
    /// After [`MAX_EVENT_ATTEMPTS`] the event is parked as `dead`; it is never
    /// silently dropped and can be inspected or replayed explicitly.
    pub fn fail_memory_event(
        &mut self,
        id: i64,
        worker: &str,
        error: &str,
        retry_at: Option<&str>,
    ) -> Result<MemoryEvent> {
        let now = now_rfc3339();
        let attempts: i64 = self
            .conn
            .query_row(
                "SELECT attempts FROM memory_events \
                 WHERE id = ?1 AND status = 'processing' AND locked_by = ?2",
                params![id, worker],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                KhemnoraError::Conflict(format!("event {id} is not claimed by {worker}"))
            })?;
        let dead = attempts >= MAX_EVENT_ATTEMPTS;
        let available_at = retry_at
            .map(str::to_string)
            .unwrap_or_else(|| shift_minutes(&now, attempts * attempts));
        self.conn.execute(
            "UPDATE memory_events SET status = ?1, locked_at = NULL, locked_by = NULL, \
             last_error = ?2, available_at = ?3, updated_at = ?4 WHERE id = ?5",
            params![
                if dead { "dead" } else { "failed" },
                error,
                available_at,
                now,
                id
            ],
        )?;
        self.conn
            .query_row(
                &format!("SELECT {EVENT_COLUMNS} FROM memory_events WHERE id = ?1"),
                [id],
                event_from_row,
            )
            .map_err(Into::into)
    }

    /// Events newest first, optionally filtered by status.
    pub fn list_memory_events(
        &self,
        status: Option<MemoryEventStatus>,
        limit: usize,
    ) -> Result<Vec<MemoryEvent>> {
        let limit = limit.min(MAX_COGNITIVE_PAGE) as i64;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM memory_events \
             WHERE (?1 IS NULL OR status = ?1) ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![status.map(|s| s.as_str()), limit], event_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// Run one bounded worker pass over the outbox.
///
/// The embedder is required because `index_requested` handlers must update the
/// derived index; the deterministic [`crate::HashingEmbedder`] works offline.
/// A handler failure is recorded and the loop continues with another event.
pub fn process_memory_events(
    store: &mut Store,
    worker: &str,
    limit: usize,
    embedder: &dyn Embedder,
) -> Result<EventProcessReport> {
    let mut report = EventProcessReport::default();
    let limit = limit.min(MAX_COGNITIVE_PAGE);
    for _ in 0..limit {
        let now = now_rfc3339();
        let Some(event) = store.claim_memory_event(worker, &now)? else {
            break;
        };
        report.claimed += 1;
        let handled = handle_event(store, &event, embedder);
        match handled {
            Ok(indexed) => {
                report.indexed |= indexed;
                if store.complete_memory_event(event.id, worker)? {
                    report.completed += 1;
                }
            }
            Err(error) => {
                let failed = store.fail_memory_event(event.id, worker, &error.to_string(), None)?;
                if failed.status == MemoryEventStatus::Dead {
                    report.dead += 1;
                } else {
                    report.failed += 1;
                }
            }
        }
    }
    Ok(report)
}

/// One idempotent handler. Returns whether it ran the indexer.
fn handle_event(store: &mut Store, event: &MemoryEvent, embedder: &dyn Embedder) -> Result<bool> {
    match event.kind {
        MemoryEventKind::IndexRequested => {
            // Incremental and hash based: a stale event cannot overwrite newer
            // index data because the indexer reads current authoritative rows.
            store.reindex(embedder)?;
            Ok(true)
        }
        MemoryEventKind::MemoryEncoded => {
            if let Some(memory_id) = event.payload.get("memory_id").and_then(Value::as_str) {
                if store.get_memory(memory_id)?.is_none() {
                    return Err(KhemnoraError::Conflict(format!(
                        "event {} references missing memory {memory_id}",
                        event.event_key
                    )));
                }
                let now = now_rfc3339();
                store.conn.execute(
                    "INSERT OR IGNORE INTO memory_usage (memory_id, updated_at) VALUES (?1, ?2)",
                    params![memory_id, now],
                )?;
            }
            Ok(false)
        }
        MemoryEventKind::AssociationSuggested => {
            let left = event
                .payload
                .get("left_id")
                .and_then(Value::as_str)
                .ok_or_else(|| KhemnoraError::Invalid("association missing left_id".into()))?;
            let right = event
                .payload
                .get("right_id")
                .and_then(Value::as_str)
                .ok_or_else(|| KhemnoraError::Invalid("association missing right_id".into()))?;
            if store.get_memory(left)?.is_none() || store.get_memory(right)?.is_none() {
                return Err(KhemnoraError::Conflict(
                    "association references a missing memory".to_string(),
                ));
            }
            store.link_memories(left, right, crate::models::link_type::RELATED, "cognitive")?;
            Ok(false)
        }
        _ => Ok(false),
    }
}

/// Small pause used by callers that poll the outbox in-process.
///
/// Kept here so a CLI or desktop worker does not invent its own cadence.
pub fn worker_pause() {
    std::thread::sleep(Duration::from_millis(25));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;
    use serde_json::json;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn enqueue_is_idempotent_and_claim_is_exclusive() {
        let mut store = store();
        let first = store
            .enqueue_memory_event("index:one", MemoryEventKind::IndexRequested, &json!({}))
            .unwrap();
        let replay = store
            .enqueue_memory_event("index:one", MemoryEventKind::IndexRequested, &json!({}))
            .unwrap();
        assert_eq!(first.id, replay.id);
        assert_eq!(store.list_memory_events(None, 10).unwrap().len(), 1);

        let now = now_rfc3339();
        let claimed = store.claim_memory_event("worker-a", &now).unwrap().unwrap();
        assert_eq!(claimed.status, MemoryEventStatus::Processing);
        assert!(store
            .claim_memory_event("worker-b", &now)
            .unwrap()
            .is_none());
        assert!(!store.complete_memory_event(claimed.id, "worker-b").unwrap());
        assert!(store.complete_memory_event(claimed.id, "worker-a").unwrap());
    }

    #[test]
    fn worker_indexes_memory_and_retries_failures() {
        let mut store = store();
        let memory = store
            .create_memory(
                &crate::models::NewMemory::new(crate::models::MemoryKind::Semantic, "indexed fact"),
                "test",
            )
            .unwrap();
        store
            .enqueue_memory_event(
                &format!("index:{}:{}", memory.id, memory.revision),
                MemoryEventKind::IndexRequested,
                &json!({ "memory_id": memory.id }),
            )
            .unwrap();
        let report =
            process_memory_events(&mut store, "test-worker", 10, &HashingEmbedder::default())
                .unwrap();
        assert_eq!(report.claimed, 1);
        assert_eq!(report.completed, 1);
        assert!(report.indexed);
        assert!(
            store
                .list_memory_events(Some(MemoryEventStatus::Done), 10)
                .unwrap()
                .len()
                == 1
        );

        let event = store
            .enqueue_memory_event(
                "association:missing",
                MemoryEventKind::AssociationSuggested,
                &json!({
                    "left_id": "missing-a", "right_id": "missing-b"
                }),
            )
            .unwrap();
        let now = now_rfc3339();
        let claimed = store.claim_memory_event("worker", &now).unwrap().unwrap();
        assert_eq!(claimed.id, event.id);
        let failed = store
            .fail_memory_event(claimed.id, "worker", "missing memories", Some(&now))
            .unwrap();
        assert_eq!(failed.status, MemoryEventStatus::Failed);
        assert_eq!(failed.attempts, 1);
    }

    #[test]
    fn expired_lease_is_reclaimable() {
        let mut store = store();
        store
            .enqueue_memory_event(
                "lease",
                MemoryEventKind::RetrievalCacheInvalidated,
                &json!({}),
            )
            .unwrap();
        let now = now_rfc3339();
        let claimed = store
            .claim_memory_event("dead-worker", &now)
            .unwrap()
            .unwrap();
        assert_eq!(claimed.status, MemoryEventStatus::Processing);
        // Simulate a worker that claimed the event and died long ago.
        store
            .conn
            .execute(
                "UPDATE memory_events SET locked_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1",
                [claimed.id],
            )
            .unwrap();
        let reclaimed = store
            .claim_memory_event("new-worker", &now)
            .unwrap()
            .unwrap();
        assert_eq!(reclaimed.id, claimed.id);
        assert_eq!(reclaimed.attempts, 2);
    }
}

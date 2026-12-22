//! Durable, bounded, cancellable background memory maintenance.
//!
//! One task is one row. A run claims it, processes at most `max_batches`
//! batches, commits the cursor after each batch, and checks cancellation
//! between batches. Every handler is idempotent: re-running a batch repeats
//! unique relations/proposals instead of duplicating them.

use std::collections::BTreeMap;
use std::str::FromStr;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::knowledge::{KnowledgeRelationKind, KnowledgeSubjectKind, NewKnowledgeRelation};
use crate::models::MemoryPatch;
use crate::notifications::{
    NewNotification, NotificationAction, NotificationCategory, NotificationSeverity,
    NotificationTarget,
};
use crate::now_rfc3339;

use super::{
    memory_is_protected, score_signals, MemoryProposalKind, MemoryScoreSignals, MemoryScoreWeights,
    NewMemoryProposal, ScoreContext,
};

/// Kinds of maintenance work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceKind {
    Embedding,
    GraphAssociations,
    DuplicateScan,
    EpisodeConsolidation,
    StaleKnowledge,
    ContradictionScan,
    ImportanceRecalculation,
    ArchiveRecommendations,
    RetrievalLearning,
    UtilityRecalculation,
    MemoryEvolution,
    WorkingMemoryPrune,
}

impl MaintenanceKind {
    pub const ALL: [MaintenanceKind; 12] = [
        MaintenanceKind::Embedding,
        MaintenanceKind::GraphAssociations,
        MaintenanceKind::DuplicateScan,
        MaintenanceKind::EpisodeConsolidation,
        MaintenanceKind::StaleKnowledge,
        MaintenanceKind::ContradictionScan,
        MaintenanceKind::ImportanceRecalculation,
        MaintenanceKind::ArchiveRecommendations,
        MaintenanceKind::RetrievalLearning,
        MaintenanceKind::UtilityRecalculation,
        MaintenanceKind::MemoryEvolution,
        MaintenanceKind::WorkingMemoryPrune,
    ];

    /// User-facing name for notifications: no internal identifiers.
    pub fn label(self) -> &'static str {
        match self {
            MaintenanceKind::Embedding => "Search index preparation",
            MaintenanceKind::GraphAssociations => "Connection discovery",
            MaintenanceKind::DuplicateScan => "Duplicate scan",
            MaintenanceKind::EpisodeConsolidation => "Episode consolidation",
            MaintenanceKind::StaleKnowledge => "Stale knowledge scan",
            MaintenanceKind::ContradictionScan => "Contradiction scan",
            MaintenanceKind::ImportanceRecalculation => "Importance recalculation",
            MaintenanceKind::ArchiveRecommendations => "Archive recommendations",
            MaintenanceKind::RetrievalLearning => "Retrieval learning",
            MaintenanceKind::UtilityRecalculation => "Utility recalculation",
            MaintenanceKind::MemoryEvolution => "Memory evolution",
            MaintenanceKind::WorkingMemoryPrune => "Working memory cleanup",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MaintenanceKind::Embedding => "embedding",
            MaintenanceKind::GraphAssociations => "graph_associations",
            MaintenanceKind::DuplicateScan => "duplicate_scan",
            MaintenanceKind::EpisodeConsolidation => "episode_consolidation",
            MaintenanceKind::StaleKnowledge => "stale_knowledge",
            MaintenanceKind::ContradictionScan => "contradiction_scan",
            MaintenanceKind::ImportanceRecalculation => "importance_recalculation",
            MaintenanceKind::ArchiveRecommendations => "archive_recommendations",
            MaintenanceKind::RetrievalLearning => "retrieval_learning",
            MaintenanceKind::UtilityRecalculation => "utility_recalculation",
            MaintenanceKind::MemoryEvolution => "memory_evolution",
            MaintenanceKind::WorkingMemoryPrune => "working_memory_prune",
        }
    }
}

impl std::fmt::Display for MaintenanceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MaintenanceKind {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "embedding" | "index" => Ok(MaintenanceKind::Embedding),
            "graph_associations" | "graph" => Ok(MaintenanceKind::GraphAssociations),
            "duplicate_scan" | "duplicates" => Ok(MaintenanceKind::DuplicateScan),
            "episode_consolidation" | "consolidation" => Ok(MaintenanceKind::EpisodeConsolidation),
            "stale_knowledge" | "stale" => Ok(MaintenanceKind::StaleKnowledge),
            "contradiction_scan" | "contradictions" => Ok(MaintenanceKind::ContradictionScan),
            "importance_recalculation" | "importance" => {
                Ok(MaintenanceKind::ImportanceRecalculation)
            }
            "archive_recommendations" | "archive" => Ok(MaintenanceKind::ArchiveRecommendations),
            "retrieval_learning" | "learning" => Ok(MaintenanceKind::RetrievalLearning),
            "utility_recalculation" | "utility" => Ok(MaintenanceKind::UtilityRecalculation),
            "memory_evolution" | "evolution" => Ok(MaintenanceKind::MemoryEvolution),
            "working_memory_prune" | "working_prune" => Ok(MaintenanceKind::WorkingMemoryPrune),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown maintenance kind `{other}`"
            ))),
        }
    }
}

/// Task lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl MaintenanceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MaintenanceStatus::Pending => "pending",
            MaintenanceStatus::Running => "running",
            MaintenanceStatus::Completed => "completed",
            MaintenanceStatus::Failed => "failed",
            MaintenanceStatus::Cancelled => "cancelled",
        }
    }
}

impl FromStr for MaintenanceStatus {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pending" => Ok(MaintenanceStatus::Pending),
            "running" => Ok(MaintenanceStatus::Running),
            "completed" => Ok(MaintenanceStatus::Completed),
            "failed" => Ok(MaintenanceStatus::Failed),
            "cancelled" => Ok(MaintenanceStatus::Cancelled),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown maintenance status `{other}`"
            ))),
        }
    }
}

/// Input for a maintenance task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMaintenanceTask {
    pub kind: MaintenanceKind,
    pub batch_size: usize,
    pub max_batches: usize,
    pub payload: Value,
    pub created_by: String,
}

impl NewMaintenanceTask {
    pub fn new(kind: MaintenanceKind, created_by: impl Into<String>) -> Self {
        Self {
            kind,
            batch_size: 50,
            max_batches: 10,
            payload: json!({}),
            created_by: created_by.into(),
        }
    }

    pub fn with_batch_size(mut self, size: usize) -> Self {
        self.batch_size = size;
        self
    }

    pub fn with_max_batches(mut self, batches: usize) -> Self {
        self.max_batches = batches;
        self
    }

    pub fn with_payload(mut self, payload: Value) -> Self {
        self.payload = payload;
        self
    }

    fn validate(&self) -> Result<()> {
        if self.created_by.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "maintenance task requires a creator".to_string(),
            ));
        }
        if self.batch_size == 0 || self.batch_size > 1_000 {
            return Err(KhemnoraError::Invalid(
                "maintenance batch_size must be 1..=1000".to_string(),
            ));
        }
        if self.max_batches == 0 || self.max_batches > 1_000 {
            return Err(KhemnoraError::Invalid(
                "maintenance max_batches must be 1..=1000".to_string(),
            ));
        }
        if !self.payload.is_object() {
            return Err(KhemnoraError::Invalid(
                "maintenance payload must be a JSON object".to_string(),
            ));
        }
        Ok(())
    }
}

/// One durable task row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaintenanceTask {
    pub id: String,
    pub kind: MaintenanceKind,
    pub status: MaintenanceStatus,
    pub cursor: Option<String>,
    pub processed: i64,
    pub total: Option<i64>,
    pub batch_size: i64,
    pub max_batches: Option<i64>,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub payload: Value,
    pub result: Value,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub cancel_requested_at: Option<String>,
}

/// Outcome of one bounded worker run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MaintenanceRunReport {
    pub task_id: String,
    pub kind: MaintenanceKind,
    pub status: MaintenanceStatus,
    pub batches: usize,
    pub processed: i64,
    pub cancelled: bool,
    pub result: Value,
}

const TASK_COLUMNS: &str = "id, kind, status, cursor, processed, total, batch_size, max_batches, \
     attempts, last_error, payload_json, result_json, created_by, created_at, updated_at, \
     started_at, finished_at, cancel_requested_at";

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<MaintenanceTask> {
    let kind: String = row.get(1)?;
    let status: String = row.get(2)?;
    let payload_json: String = row.get(10)?;
    let result_json: String = row.get(11)?;
    let conversion = |column: usize, error: KhemnoraError| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    Ok(MaintenanceTask {
        id: row.get(0)?,
        kind: MaintenanceKind::from_str(&kind).map_err(|e| conversion(1, e))?,
        status: MaintenanceStatus::from_str(&status).map_err(|e| conversion(2, e))?,
        cursor: row.get(3)?,
        processed: row.get(4)?,
        total: row.get(5)?,
        batch_size: row.get(6)?,
        max_batches: row.get(7)?,
        attempts: row.get(8)?,
        last_error: row.get(9)?,
        payload: serde_json::from_str(&payload_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                10,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        result: serde_json::from_str(&result_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                11,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        created_by: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        started_at: row.get(15)?,
        finished_at: row.get(16)?,
        cancel_requested_at: row.get(17)?,
    })
}

struct BatchOutcome {
    processed: i64,
    cursor: Option<String>,
    done: bool,
    counters: BTreeMap<String, i64>,
    notes: Vec<String>,
}

impl BatchOutcome {
    fn done(processed: i64, counters: BTreeMap<String, i64>, notes: Vec<String>) -> Self {
        Self {
            processed,
            cursor: None,
            done: true,
            counters,
            notes,
        }
    }
}

fn counter(counters: &mut BTreeMap<String, i64>, key: &str, amount: i64) {
    *counters.entry(key.to_string()).or_insert(0) += amount;
}

fn relation_exists(
    store: &Store,
    left: &str,
    right: &str,
    relation: KnowledgeRelationKind,
) -> Result<bool> {
    Ok(store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM knowledge_relations \
         WHERE left_kind = 'memory' AND left_id = ?1 \
           AND right_kind = 'memory' AND right_id = ?2 AND relation = ?3)",
        params![left, right, relation.as_str()],
        |row| row.get(0),
    )?)
}

fn run_graph_batch(
    store: &mut Store,
    cursor: Option<&str>,
    batch_size: usize,
) -> Result<BatchOutcome> {
    let size = batch_size.min(100);
    let ids: Vec<String> = {
        let mut stmt = store.conn.prepare(
            "SELECT id FROM memories WHERE archived_at IS NULL AND id > ?1 \
             ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![cursor.unwrap_or(""), size as i64], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut memories = Vec::new();
    for id in &ids {
        if let Some(memory) = store.get_memory(id)? {
            memories.push(memory);
        }
    }
    let mut counters = BTreeMap::new();
    for i in 0..memories.len() {
        for j in (i + 1)..memories.len() {
            let score = super::overlap(&memories[i].content, &memories[j].content);
            if score < 0.6 {
                continue;
            }
            let relation = if score >= 0.85 {
                KnowledgeRelationKind::NearDuplicate
            } else {
                KnowledgeRelationKind::Related
            };
            if relation_exists(store, &memories[i].id, &memories[j].id, relation)? {
                continue;
            }
            let new = NewKnowledgeRelation::new(
                KnowledgeSubjectKind::Memory,
                memories[i].id.clone(),
                KnowledgeSubjectKind::Memory,
                memories[j].id.clone(),
                relation,
                score,
            )
            .with_reasons(vec![format!("maintenance lexical overlap {score:.2}")]);
            store.record_knowledge_relation(&new)?;
            counter(&mut counters, "relations_recorded", 1);
        }
    }
    counter(&mut counters, "memories_scanned", memories.len() as i64);
    Ok(BatchOutcome {
        processed: memories.len() as i64,
        cursor: ids.last().cloned(),
        done: ids.len() < size,
        counters,
        notes: Vec::new(),
    })
}

fn run_importance_batch(
    store: &mut Store,
    cursor: Option<&str>,
    batch_size: usize,
    weights: &MemoryScoreWeights,
) -> Result<BatchOutcome> {
    let ids: Vec<String> = {
        let mut stmt = store.conn.prepare(
            "SELECT id FROM memories WHERE archived_at IS NULL AND id > ?1 \
             ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![cursor.unwrap_or(""), batch_size as i64], |row| {
            row.get(0)
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut counters = BTreeMap::new();
    let now = now_rfc3339();
    for id in &ids {
        let Some(memory) = store.get_memory(id)? else {
            continue;
        };
        let metrics = store.memory_metrics(id)?;
        let context = ScoreContext {
            now: now.clone(),
            retrieval_count: metrics.retrieval_count,
            positive_feedback: metrics.positive_feedback,
            negative_feedback: metrics.negative_feedback,
            relationship_count: metrics.relationship_count,
            contradiction_count: metrics.contradiction_count,
            ..ScoreContext::default()
        };
        let signals = MemoryScoreSignals::from_memory(&memory, &context);
        let score = score_signals(&signals, weights).score;
        counter(&mut counters, "memories_scored", 1);
        if (score - memory.importance).abs() < 0.15 {
            continue;
        }
        let patch = MemoryPatch {
            importance: Some(score),
            ..MemoryPatch::default()
        };
        let proposal = NewMemoryProposal::new(
            MemoryProposalKind::Update,
            format!(
                "Maintenance recalculation: importance {:.2} -> {:.2}",
                memory.importance, score
            ),
            "maintenance",
        )
        .with_target(&memory.id)
        .with_payload(json!({
            "patch": patch,
            "expected_revision": memory.revision,
        }))
        .with_confidence(score)
        .with_idempotency_key(format!(
            "maintenance:importance:{}:{}:{score:.3}",
            memory.id, memory.revision
        ));
        store.create_memory_proposal(&proposal)?;
        counter(&mut counters, "proposals_created", 1);
    }
    Ok(BatchOutcome {
        processed: ids.len() as i64,
        cursor: ids.last().cloned(),
        done: ids.len() < batch_size,
        counters,
        notes: Vec::new(),
    })
}

fn run_archive_recommendations(store: &mut Store) -> Result<BatchOutcome> {
    let now = now_rfc3339();
    let cutoff = chrono::DateTime::parse_from_rfc3339(&now)
        .map(|instant| {
            (instant - chrono::Duration::days(90))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .unwrap_or_else(|_| now.clone());
    let ids: Vec<String> = {
        let mut stmt = store.conn.prepare(
            "SELECT m.id FROM memories m \
             LEFT JOIN memory_usage u ON u.memory_id = m.id \
             WHERE m.archived_at IS NULL AND m.updated_at < ?1 AND m.importance < 0.3 \
               AND m.verification NOT IN ('user_provided', 'verified') \
               AND COALESCE(u.retrieval_count, 0) = 0 \
             ORDER BY m.updated_at, m.id LIMIT 20",
        )?;
        let rows = stmt.query_map([cutoff], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut counters = BTreeMap::new();
    for id in ids {
        let Some(memory) = store.get_memory(&id)? else {
            continue;
        };
        if memory_is_protected(&memory) {
            counter(&mut counters, "skipped_protected", 1);
            continue;
        }
        counter(&mut counters, "recommended", 1);
        let proposal = NewMemoryProposal::new(
            MemoryProposalKind::Archive,
            "Maintenance: low-importance memory with no recorded use for 90 days",
            "maintenance",
        )
        .with_target(&memory.id)
        .with_payload(json!({ "expected_revision": memory.revision }))
        .with_idempotency_key(format!(
            "maintenance:archive:{}:{}",
            memory.id, memory.revision
        ));
        store.create_memory_proposal(&proposal)?;
        counter(&mut counters, "proposals_created", 1);
    }
    Ok(BatchOutcome::done(0, counters, Vec::new()))
}

fn run_utility_batch(
    store: &mut Store,
    cursor: Option<&str>,
    batch_size: usize,
    actor: &str,
) -> Result<BatchOutcome> {
    let size = batch_size.min(100);
    let ids: Vec<String> = {
        let mut stmt = store.conn.prepare(
            "SELECT id FROM memories WHERE archived_at IS NULL AND id > ?1 \
             ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![cursor.unwrap_or(""), size as i64], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut counters = BTreeMap::new();
    for id in &ids {
        store.refresh_memory_utility(id, "maintenance recalculation", "maintenance", actor)?;
        counter(&mut counters, "memories_recalculated", 1);
    }
    Ok(BatchOutcome {
        processed: ids.len() as i64,
        cursor: ids.last().cloned(),
        done: ids.len() < size,
        counters,
        notes: Vec::new(),
    })
}

fn run_batch(
    store: &mut Store,
    kind: MaintenanceKind,
    cursor: Option<&str>,
    batch_size: usize,
    payload: &Value,
    embedder: &dyn Embedder,
) -> Result<BatchOutcome> {
    match kind {
        MaintenanceKind::Embedding => {
            let report = store.reindex(embedder)?;
            let mut counters = BTreeMap::new();
            counter(
                &mut counters,
                "memories_scanned",
                report.memories_scanned as i64,
            );
            counter(&mut counters, "fts_updated", report.fts_updated as i64);
            counter(
                &mut counters,
                "embeddings_updated",
                report.embeddings_updated as i64,
            );
            Ok(BatchOutcome::done(
                report.memories_scanned as i64,
                counters,
                Vec::new(),
            ))
        }
        MaintenanceKind::GraphAssociations => run_graph_batch(store, cursor, batch_size),
        MaintenanceKind::DuplicateScan => {
            let groups = store.find_duplicate_memories()?;
            let mut counters = BTreeMap::new();
            for group in groups.iter().take(50) {
                counter(&mut counters, "duplicate_groups", 1);
                let Some(target) = group.memories.first() else {
                    continue;
                };
                for member in group.memories.iter().skip(1) {
                    if relation_exists(
                        store,
                        &target.id,
                        &member.id,
                        KnowledgeRelationKind::Duplicate,
                    )? {
                        continue;
                    }
                    let new = NewKnowledgeRelation::new(
                        KnowledgeSubjectKind::Memory,
                        target.id.clone(),
                        KnowledgeSubjectKind::Memory,
                        member.id.clone(),
                        KnowledgeRelationKind::Duplicate,
                        1.0,
                    )
                    .with_reasons(vec!["maintenance exact normalized duplicate".to_string()]);
                    store.record_knowledge_relation(&new)?;
                    counter(&mut counters, "relations_recorded", 1);
                }
            }
            Ok(BatchOutcome::done(0, counters, Vec::new()))
        }
        MaintenanceKind::EpisodeConsolidation => {
            let actor = payload
                .get("actor")
                .and_then(Value::as_str)
                .unwrap_or("maintenance");
            let outcomes = store.propose_episodic_consolidation(batch_size.min(8), actor)?;
            let mut counters = BTreeMap::new();
            counter(&mut counters, "proposals", outcomes.len() as i64);
            Ok(BatchOutcome::done(0, counters, Vec::new()))
        }
        MaintenanceKind::StaleKnowledge => {
            let now = now_rfc3339();
            let mut stmt = store.conn.prepare(
                "SELECT id, content FROM memories WHERE archived_at IS NULL \
                 AND ((valid_to IS NOT NULL AND valid_to <= ?1) OR verification = 'outdated') \
                 ORDER BY updated_at LIMIT 500",
            )?;
            let rows = stmt.query_map([&now], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            let mut counters = BTreeMap::new();
            let mut notes = Vec::new();
            for row in rows {
                let (id, content) = row?;
                counter(&mut counters, "stale", 1);
                if notes.len() < 20 {
                    notes.push(format!(
                        "{id}: {}",
                        content.chars().take(80).collect::<String>()
                    ));
                }
            }
            Ok(BatchOutcome::done(0, counters, notes))
        }
        MaintenanceKind::ContradictionScan => {
            let contradictions = store.find_contradictions()?;
            let mut counters = BTreeMap::new();
            for candidate in contradictions.iter().take(100) {
                if relation_exists(
                    store,
                    &candidate.memory_a.id,
                    &candidate.memory_b.id,
                    KnowledgeRelationKind::Contradicts,
                )? {
                    continue;
                }
                let new = NewKnowledgeRelation::new(
                    KnowledgeSubjectKind::Memory,
                    candidate.memory_a.id.clone(),
                    KnowledgeSubjectKind::Memory,
                    candidate.memory_b.id.clone(),
                    KnowledgeRelationKind::Contradicts,
                    candidate.score,
                )
                .with_reasons(vec![candidate.reason.clone()]);
                store.record_knowledge_relation(&new)?;
                counter(&mut counters, "relations_recorded", 1);
            }
            counter(
                &mut counters,
                "contradictions_found",
                contradictions.len() as i64,
            );
            Ok(BatchOutcome::done(0, counters, Vec::new()))
        }
        MaintenanceKind::ImportanceRecalculation => {
            let weights = store.memory_score_weights()?;
            run_importance_batch(store, cursor, batch_size, &weights)
        }
        MaintenanceKind::ArchiveRecommendations => run_archive_recommendations(store),
        MaintenanceKind::RetrievalLearning => {
            let actor = payload
                .get("actor")
                .and_then(Value::as_str)
                .unwrap_or("maintenance");
            let decayed = store.decay_retrieval_learning(actor)?;
            let mut counters = BTreeMap::new();
            counter(&mut counters, "contexts_decayed", decayed as i64);
            let guard_enabled = payload
                .get("guard")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let mut notes = Vec::new();
            if guard_enabled {
                let settings = store.adaptive_retrieval_settings()?;
                let guard = store.run_learning_guard(
                    embedder,
                    settings.guard_min_recall_delta,
                    settings.guard_min_mrr_delta,
                    actor,
                )?;
                counter(&mut counters, "guard_runs", 1);
                counter(&mut counters, "guard_failures", i64::from(!guard.passed));
                counter(&mut counters, "contexts_reset", guard.contexts_reset as i64);
                notes.push(format!(
                    "guard {}: recall@10 {:+.3}, MRR {:+.3}, action {}",
                    if guard.passed { "passed" } else { "failed" },
                    guard.recall_at_10_delta,
                    guard.mrr_delta,
                    guard.action
                ));
            }
            Ok(BatchOutcome::done(decayed as i64, counters, notes))
        }
        MaintenanceKind::UtilityRecalculation => {
            let actor = payload
                .get("actor")
                .and_then(Value::as_str)
                .unwrap_or("maintenance");
            run_utility_batch(store, cursor, batch_size, actor)
        }
        MaintenanceKind::MemoryEvolution => {
            let actor = payload
                .get("actor")
                .and_then(Value::as_str)
                .unwrap_or("maintenance");
            let mut request = super::EvolutionRequest::new(actor).with_limit(batch_size.min(500));
            if let Some(project) = payload.get("project_id").and_then(Value::as_str) {
                request = request.in_project(project);
            }
            if payload.get("create_proposals").and_then(Value::as_bool) == Some(false) {
                request = request.without_proposals();
            }
            let run = store.run_memory_evolution(&request)?;
            let mut counters = BTreeMap::new();
            counter(&mut counters, "findings", run.findings.len() as i64);
            counter(&mut counters, "proposals", run.proposal_count);
            Ok(BatchOutcome::done(
                0,
                counters,
                vec![format!("evolution run {}", run.id)],
            ))
        }
        MaintenanceKind::WorkingMemoryPrune => {
            let now = now_rfc3339();
            let expired = store.expire_working_sessions(&now)?;
            let pruned = store.prune_working_items(None, &now)?;
            let mut counters = BTreeMap::new();
            counter(&mut counters, "sessions_expired", expired as i64);
            counter(&mut counters, "items_pruned", pruned as i64);
            Ok(BatchOutcome::done(0, counters, Vec::new()))
        }
    }
}

fn merge_result(
    task: &MaintenanceTask,
    counters: &BTreeMap<String, i64>,
    notes: &[String],
) -> Value {
    let mut merged: BTreeMap<String, i64> = task
        .result
        .get("counters")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    for (key, value) in counters {
        *merged.entry(key.clone()).or_insert(0) += value;
    }
    let mut all_notes: Vec<String> = task
        .result
        .get("notes")
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default();
    all_notes.extend(notes.iter().cloned());
    all_notes.truncate(50);
    json!({ "counters": merged, "notes": all_notes })
}

impl Store {
    pub fn create_maintenance_task(&mut self, new: &NewMaintenanceTask) -> Result<MaintenanceTask> {
        new.validate()?;
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let payload = serde_json::to_string(&new.payload)?;
        self.conn.execute(
            "INSERT INTO maintenance_tasks (id, kind, status, batch_size, max_batches, \
             payload_json, created_by, created_at, updated_at) \
             VALUES (?1, ?2, 'pending', ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                id,
                new.kind.as_str(),
                new.batch_size as i64,
                new.max_batches as i64,
                payload,
                new.created_by,
                now
            ],
        )?;
        self.append_audit(
            &new.created_by,
            "memory.maintenance.create",
            "maintenance_task",
            Some(&id),
            json!({ "kind": new.kind.as_str() }),
        )?;
        self.get_maintenance_task(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))
    }

    pub fn get_maintenance_task(&self, id: &str) -> Result<Option<MaintenanceTask>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {TASK_COLUMNS} FROM maintenance_tasks WHERE id = ?1"),
                [id],
                task_from_row,
            )
            .optional()?)
    }

    pub fn list_maintenance_tasks(
        &self,
        status: Option<MaintenanceStatus>,
        limit: usize,
    ) -> Result<Vec<MaintenanceTask>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM maintenance_tasks \
             WHERE (?1 IS NULL OR status = ?1) ORDER BY created_at DESC, id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![
                status.map(|status| status.as_str()),
                limit.min(super::MAX_COGNITIVE_PAGE) as i64
            ],
            task_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Ask a task to stop. A pending task stops immediately; a running one
    /// stops between batches.
    pub fn request_maintenance_cancel(&mut self, id: &str, actor: &str) -> Result<MaintenanceTask> {
        let now = now_rfc3339();
        let changed = self.conn.execute(
            "UPDATE maintenance_tasks SET cancel_requested_at = COALESCE(cancel_requested_at, ?1), \
             status = CASE WHEN status = 'pending' THEN 'cancelled' ELSE status END, \
             finished_at = CASE WHEN status = 'pending' THEN ?1 ELSE finished_at END, \
             updated_at = ?1 WHERE id = ?2 AND status IN ('pending', 'running', 'failed')",
            params![now, id],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::Conflict(format!(
                "maintenance task {id} cannot be cancelled in its current state"
            )));
        }
        self.append_audit(
            actor,
            "memory.maintenance.cancel",
            "maintenance_task",
            Some(id),
            json!({}),
        )?;
        self.get_maintenance_task(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))
    }

    /// Run at most `max_batches` batches of a task.
    pub fn run_maintenance_task(
        &mut self,
        id: &str,
        worker: &str,
        embedder: &dyn Embedder,
    ) -> Result<MaintenanceRunReport> {
        if worker.trim().is_empty() {
            return Err(KhemnoraError::Invalid("worker name is required".into()));
        }
        let now = now_rfc3339();
        let claimed = self.conn.execute(
            "UPDATE maintenance_tasks SET status = 'running', attempts = attempts + 1, \
             started_at = COALESCE(started_at, ?1), updated_at = ?1 \
             WHERE id = ?2 AND status IN ('pending', 'failed') AND cancel_requested_at IS NULL",
            params![now, id],
        )?;
        if claimed == 0 {
            let task = self
                .get_maintenance_task(id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))?;
            return Err(KhemnoraError::Conflict(format!(
                "maintenance task {id} is {} and cannot run",
                task.status.as_str()
            )));
        }

        let mut task = self
            .get_maintenance_task(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))?;
        let max_batches = task.max_batches.unwrap_or(10).max(1) as usize;
        let mut batches = 0usize;
        let mut cancelled = false;
        let mut finished = false;

        for _ in 0..max_batches {
            task = self
                .get_maintenance_task(id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))?;
            if task.cancel_requested_at.is_some() {
                cancelled = true;
                break;
            }
            let outcome = match run_batch(
                self,
                task.kind,
                task.cursor.as_deref(),
                task.batch_size as usize,
                &task.payload,
                embedder,
            ) {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.conn.execute(
                        "UPDATE maintenance_tasks SET status = 'failed', last_error = ?1, \
                         updated_at = ?2 WHERE id = ?3",
                        params![error.to_string(), now_rfc3339(), id],
                    )?;
                    notify_maintenance_outcome(
                        self,
                        id,
                        task.kind,
                        MaintenanceStatus::Failed,
                        batches,
                        Some(&error.to_string()),
                    );
                    return Err(error);
                }
            };
            batches += 1;
            let result = merge_result(&task, &outcome.counters, &outcome.notes);
            let now = now_rfc3339();
            self.conn.execute(
                "UPDATE maintenance_tasks SET cursor = ?1, processed = processed + ?2, \
                 result_json = ?3, updated_at = ?4, last_error = NULL WHERE id = ?5",
                params![
                    outcome.cursor,
                    outcome.processed,
                    serde_json::to_string(&result)?,
                    now,
                    id
                ],
            )?;
            if outcome.done {
                finished = true;
                break;
            }
        }

        let final_task = self
            .get_maintenance_task(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))?;
        let status = if cancelled {
            let now = now_rfc3339();
            self.conn.execute(
                "UPDATE maintenance_tasks SET status = 'cancelled', finished_at = ?1, \
                 updated_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
            MaintenanceStatus::Cancelled
        } else if finished {
            let now = now_rfc3339();
            self.conn.execute(
                "UPDATE maintenance_tasks SET status = 'completed', finished_at = ?1, \
                 updated_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
            MaintenanceStatus::Completed
        } else if final_task.status == MaintenanceStatus::Running {
            self.conn.execute(
                "UPDATE maintenance_tasks SET status = 'pending', updated_at = ?1 WHERE id = ?2",
                params![now_rfc3339(), id],
            )?;
            MaintenanceStatus::Pending
        } else {
            final_task.status
        };
        let task = self
            .get_maintenance_task(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("maintenance task {id}")))?;
        self.append_audit(
            worker,
            "memory.maintenance.run",
            "maintenance_task",
            Some(id),
            json!({ "batches": batches, "status": status.as_str() }),
        )?;
        notify_maintenance_outcome(self, id, task.kind, status, batches, None);
        Ok(MaintenanceRunReport {
            task_id: task.id.clone(),
            kind: task.kind,
            status,
            batches,
            processed: task.processed,
            cancelled,
            result: task.result,
        })
    }
}

/// Best-effort Inbox entry for a terminal maintenance state.
///
/// The maintenance report and audit entry are authoritative; a notification
/// failure must not turn a finished task into an error. Pending (batch budget
/// reached) runs are not announced.
fn notify_maintenance_outcome(
    store: &mut Store,
    task_id: &str,
    kind: MaintenanceKind,
    status: MaintenanceStatus,
    batches: usize,
    error: Option<&str>,
) {
    let (severity, title) = match status {
        MaintenanceStatus::Completed => (
            NotificationSeverity::Success,
            "Background task completed".to_string(),
        ),
        MaintenanceStatus::Failed => (
            NotificationSeverity::Error,
            "Background task failed".to_string(),
        ),
        MaintenanceStatus::Cancelled => (
            NotificationSeverity::Info,
            "Background task cancelled".to_string(),
        ),
        MaintenanceStatus::Pending | MaintenanceStatus::Running => return,
    };
    let detail = match error {
        Some(error) => {
            let short: String = error.chars().take(300).collect();
            format!("{} failed: {short}", kind.label())
        }
        None if status == MaintenanceStatus::Cancelled => {
            format!("{} was cancelled after {batches} batch(es).", kind.label())
        }
        None => format!("{} finished after {batches} batch(es).", kind.label()),
    };
    let Ok(target) = NotificationTarget::parse("activity") else {
        return;
    };
    let new = NewNotification::new(
        NotificationCategory::Task,
        format!("maintenance.{}", status.as_str()),
        severity,
        title,
    )
    .message(detail)
    .source("maintenance")
    .dedup(format!("maintenance:{task_id}:{}", status.as_str()))
    .metadata("task", task_id)
    .metadata("kind", kind.as_str())
    .target(target.clone())
    .action(NotificationAction::navigate(
        "open-activity",
        "Open activity",
        target,
    ));
    let _ = store.notify(&new);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;
    use crate::models::{MemoryKind, NewMemory, VerificationStatus};

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn embedding_task_runs_completes_and_is_listed() {
        let mut store = store();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Thai ความจำ fact"),
                "user",
            )
            .unwrap();
        let task = store
            .create_maintenance_task(
                &NewMaintenanceTask::new(MaintenanceKind::Embedding, "user")
                    .with_batch_size(10)
                    .with_max_batches(2),
            )
            .unwrap();
        let report = store
            .run_maintenance_task(&task.id, "worker", &HashingEmbedder::default())
            .unwrap();
        assert_eq!(report.status, MaintenanceStatus::Completed);
        assert!(report.result["counters"]["fts_updated"].as_i64().unwrap() >= 1);
        assert_eq!(store.list_maintenance_tasks(None, 10).unwrap().len(), 1);
        // The terminal state is also visible in the Notifications Hub.
        let notifications = store
            .list_notifications(&crate::notifications::NotificationFilter::default())
            .unwrap();
        assert!(notifications.iter().any(|entry| {
            entry.category == NotificationCategory::Task
                && entry.severity == NotificationSeverity::Success
                && entry.related_id.is_none()
        }));
    }

    #[test]
    fn graph_task_is_incremental_and_idempotent() {
        let mut store = store();
        store
            .create_memory(
                &NewMemory::new(
                    MemoryKind::Semantic,
                    "Rust ownership prevents data races in memory",
                ),
                "user",
            )
            .unwrap();
        store
            .create_memory(
                &NewMemory::new(
                    MemoryKind::Semantic,
                    "Rust ownership prevents data races in the vault",
                ),
                "user",
            )
            .unwrap();
        let task = store
            .create_maintenance_task(
                &NewMaintenanceTask::new(MaintenanceKind::GraphAssociations, "user")
                    .with_batch_size(10)
                    .with_max_batches(2),
            )
            .unwrap();
        let first = store
            .run_maintenance_task(&task.id, "worker", &HashingEmbedder::default())
            .unwrap();
        let relations = first.result["counters"]["relations_recorded"]
            .as_i64()
            .unwrap();
        assert!(relations >= 1);
        // A second run on the same rows records no second relation.
        let task2 = store
            .create_maintenance_task(
                &NewMaintenanceTask::new(MaintenanceKind::GraphAssociations, "user")
                    .with_batch_size(10),
            )
            .unwrap();
        let second = store
            .run_maintenance_task(&task2.id, "worker", &HashingEmbedder::default())
            .unwrap();
        assert_eq!(
            second.result["counters"]["relations_recorded"]
                .as_i64()
                .unwrap_or(0),
            0
        );
    }

    #[test]
    fn cancellation_is_honoured_and_task_is_inspectable() {
        let mut store = store();
        for index in 0..5 {
            store
                .create_memory(
                    &NewMemory::new(MemoryKind::Semantic, format!("Fact {index}")),
                    "user",
                )
                .unwrap();
        }
        let task = store
            .create_maintenance_task(
                &NewMaintenanceTask::new(MaintenanceKind::ImportanceRecalculation, "user")
                    .with_batch_size(1)
                    .with_max_batches(5),
            )
            .unwrap();
        store.request_maintenance_cancel(&task.id, "user").unwrap();
        let error = store
            .run_maintenance_task(&task.id, "worker", &HashingEmbedder::default())
            .unwrap_err();
        assert!(error.to_string().contains("cannot run"), "{error}");
        let stored = store.get_maintenance_task(&task.id).unwrap().unwrap();
        assert_eq!(stored.status, MaintenanceStatus::Cancelled);
    }

    #[test]
    fn working_memory_prune_expires_sessions_and_items() {
        use crate::cognitive::{NewWorkingItem, NewWorkingSession, WorkingItemRole};

        let mut store = store();
        let session = store
            .create_working_session(&NewWorkingSession::new("agent"))
            .unwrap();
        store
            .add_working_item(
                &session.id,
                &NewWorkingItem::new(WorkingItemRole::Note, "expiring note"),
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE working_sessions SET expires_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1",
                [&session.id],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE working_items SET expires_at = '2000-01-01T00:00:00.000Z' WHERE session_id = ?1",
                [&session.id],
            )
            .unwrap();
        let task = store
            .create_maintenance_task(&NewMaintenanceTask::new(
                MaintenanceKind::WorkingMemoryPrune,
                "user",
            ))
            .unwrap();
        let report = store
            .run_maintenance_task(&task.id, "worker", &HashingEmbedder::default())
            .unwrap();
        assert_eq!(report.status, MaintenanceStatus::Completed);
        assert!(
            report.result["counters"]["sessions_expired"]
                .as_i64()
                .unwrap()
                >= 1
        );
        assert!(report.result["counters"]["items_pruned"].as_i64().unwrap() >= 1);
        let session = store.get_working_session(&session.id).unwrap().unwrap();
        assert_eq!(
            session.status,
            crate::cognitive::WorkingSessionStatus::Expired
        );
        assert!(store
            .list_working_items(&session.id, false, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn archive_recommendations_protect_user_memories() {
        let mut store = store();
        let user_memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "User original"),
                "user",
            )
            .unwrap();
        let mut patch = MemoryPatch {
            verification: Some(VerificationStatus::UserProvided),
            importance: Some(0.1),
            ..MemoryPatch::default()
        };
        store
            .update_memory(&user_memory.id, &patch, "user")
            .unwrap();
        patch.verification = Some(VerificationStatus::Unverified);
        let agent_memory = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "Agent note"), "agent")
            .unwrap();
        store
            .update_memory(&agent_memory.id, &patch, "agent")
            .unwrap();
        // Backdate both so the 90-day rule applies.
        store
            .conn
            .execute(
                "UPDATE memories SET updated_at = '2000-01-01T00:00:00.000Z'",
                [],
            )
            .unwrap();
        let task = store
            .create_maintenance_task(&NewMaintenanceTask::new(
                MaintenanceKind::ArchiveRecommendations,
                "user",
            ))
            .unwrap();
        let report = store
            .run_maintenance_task(&task.id, "worker", &HashingEmbedder::default())
            .unwrap();
        assert_eq!(report.status, MaintenanceStatus::Completed);
        assert!(report.result["counters"]["recommended"].as_i64().unwrap() >= 1);
        let proposals = store.list_memory_proposals(None, None, 20).unwrap();
        assert!(proposals
            .iter()
            .all(|proposal| proposal.target_memory_id.as_deref() != Some(user_memory.id.as_str())));
        assert!(
            proposals
                .iter()
                .any(|proposal| proposal.target_memory_id.as_deref()
                    == Some(agent_memory.id.as_str()))
        );
    }
}

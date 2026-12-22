//! Memory utility evolution, separate from knowledge confidence.
//!
//! Utility answers "how useful was this memory in practice", never "is this
//! true". It combines explicit labels, context-specific usefulness, temporal
//! decay with recovery, confidence-aware shrinkage, redundancy penalties and
//! source reliability. Every applied label stores a before/after snapshot in
//! `memory_utility_history`; the snapshot includes the context label counts so
//! a revert can restore them, not just the displayed number.

use std::collections::BTreeMap;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::intelligence::{temporal_state, TemporalState};
use crate::now_rfc3339;

use super::learning::{
    LearningSignal, RetrievalContextStat, RetrievalLearningUpdate,
    MAX_LEARNING_UPDATES_PER_FEEDBACK,
};
use super::MAX_COGNITIVE_PAGE;

/// Half-life of retrieval relevance, in days.
pub const UTILITY_HALF_LIFE_DAYS: f64 = 180.0;
/// Floor of temporal decay so a later positive signal can recover utility.
pub const UTILITY_DECAY_FLOOR: f64 = 0.35;

/// One context's observed usefulness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextUtility {
    pub value: f64,
    pub positive: i64,
    pub negative: i64,
    pub caution: i64,
    pub updated_at: String,
}

/// Stored utility estimate for one memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryUtilityEstimate {
    pub memory_id: String,
    /// Label-based usefulness before temporal decay.
    pub long_term: f64,
    pub context_utility: BTreeMap<String, ContextUtility>,
    /// How much evidence backs the estimate, `0.0..=1.0`.
    pub confidence: f64,
    /// Temporal relevance in `0.0..=1.0`; recovers when new evidence arrives.
    pub temporal_decay: f64,
    /// Redundancy with near-duplicate memories, `0.0..=1.0`.
    pub redundancy_penalty: f64,
    /// Reliability of the recorded sources, `0.0..=1.0`.
    pub source_reliability: f64,
    pub explanation: Vec<String>,
    pub updated_at: String,
}

impl MemoryUtilityEstimate {
    /// Utility used by retrieval: confidence-shrunk, decayed and penalized.
    pub fn effective_utility(&self, context_key: &str) -> f64 {
        let context = self
            .context_utility
            .get(context_key)
            .map(|entry| entry.value)
            .unwrap_or(self.long_term);
        let blended = self.long_term * 0.75 + context * 0.25;
        let decayed = blended * self.temporal_decay;
        // With no evidence the estimate stays neutral instead of pretending.
        let confident = 0.5 + (decayed - 0.5) * self.confidence;
        let adjusted = confident
            * (1.0 - 0.5 * self.redundancy_penalty)
            * (0.9 + 0.1 * self.source_reliability);
        super::unit(adjusted)
    }

    /// One-line explanation for a retrieval or CLI surface.
    pub fn summary(&self, context_key: &str) -> String {
        format!(
            "utility {:.2} (long-term {:.2}, context {:.2}, confidence {:.2}, decay {:.2}, redundancy {:.2}, source {:.2})",
            self.effective_utility(context_key),
            self.long_term,
            self.context_utility
                .get(context_key)
                .map(|entry| entry.value)
                .unwrap_or(self.long_term),
            self.confidence,
            self.temporal_decay,
            self.redundancy_penalty,
            self.source_reliability
        )
    }
}

/// One reversible utility change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryUtilityHistoryEntry {
    pub id: i64,
    pub memory_id: Option<String>,
    pub before_utility: Option<f64>,
    pub after_utility: Option<f64>,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub reason: String,
    pub source: String,
    pub created_at: String,
    pub reverted_at: Option<String>,
}

/// Result of one applied label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearningLabelOutcome {
    pub memory_id: String,
    pub signal: LearningSignal,
    pub context_key: String,
    pub learning: RetrievalLearningUpdate,
    pub utility: MemoryUtilityEstimate,
    pub utility_history_id: Option<i64>,
}

const ESTIMATE_COLUMNS: &str = "memory_id, long_term, context_utility_json, confidence, \
     temporal_decay, redundancy_penalty, source_reliability, explanation_json, updated_at";

fn estimate_from_row(row: &Row<'_>) -> rusqlite::Result<MemoryUtilityEstimate> {
    let conversion = |column: usize, error: serde_json::Error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    Ok(MemoryUtilityEstimate {
        memory_id: row.get(0)?,
        long_term: row.get(1)?,
        context_utility: serde_json::from_str(&row.get::<_, String>(2)?)
            .map_err(|error| conversion(2, error))?,
        confidence: row.get(3)?,
        temporal_decay: row.get(4)?,
        redundancy_penalty: row.get(5)?,
        source_reliability: row.get(6)?,
        explanation: serde_json::from_str(&row.get::<_, String>(7)?)
            .map_err(|error| conversion(7, error))?,
        updated_at: row.get(8)?,
    })
}

fn history_from_row(row: &Row<'_>) -> rusqlite::Result<MemoryUtilityHistoryEntry> {
    let parse = |column: usize, raw: Option<String>| -> rusqlite::Result<Option<Value>> {
        raw.map(|raw| {
            serde_json::from_str(&raw).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    column,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()
    };
    Ok(MemoryUtilityHistoryEntry {
        id: row.get(0)?,
        memory_id: row.get(1)?,
        before_utility: row.get(2)?,
        after_utility: row.get(3)?,
        before: parse(4, row.get(4)?)?,
        after: parse(5, row.get(5)?)?,
        reason: row.get(6)?,
        source: row.get(7)?,
        created_at: row.get(8)?,
        reverted_at: row.get(9)?,
    })
}

fn days_since(instant: &str, now: &str) -> f64 {
    let parse = |value: &str| chrono::DateTime::parse_from_rfc3339(value).ok();
    match (parse(instant), parse(now)) {
        (Some(then), Some(now)) => (now - then).num_seconds().max(0) as f64 / 86_400.0,
        _ => 0.0,
    }
}

/// Snapshot of the estimate and the context label counts behind it.
fn utility_snapshot(estimate: &MemoryUtilityEstimate, stats: &[RetrievalContextStat]) -> Value {
    let labels: BTreeMap<String, Value> = stats
        .iter()
        .map(|stat| {
            (
                stat.context_key.clone(),
                json!({
                    "positive": stat.positive,
                    "negative": stat.negative,
                    "caution": stat.caution,
                    "utility": stat.utility,
                    "last_labeled_at": stat.last_labeled_at,
                }),
            )
        })
        .collect();
    json!({ "estimate": estimate, "labels": labels })
}

impl Store {
    /// Best-effort current estimate, computed without writing it.
    pub fn memory_utility_estimate(
        &self,
        memory_id: &str,
    ) -> Result<Option<MemoryUtilityEstimate>> {
        if self.get_memory(memory_id)?.is_none() {
            return Ok(None);
        }
        Ok(Some(
            self.compute_memory_utility(memory_id, &now_rfc3339())?,
        ))
    }

    /// Persisted estimate, if one was ever written.
    pub fn stored_memory_utility(&self, memory_id: &str) -> Result<Option<MemoryUtilityEstimate>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {ESTIMATE_COLUMNS} FROM memory_utility_estimates WHERE memory_id = ?1"
                ),
                [memory_id],
                estimate_from_row,
            )
            .optional()?)
    }

    /// Recompute and persist one estimate. History is written only when the
    /// label-based estimate or a context value actually changed.
    pub fn refresh_memory_utility(
        &mut self,
        memory_id: &str,
        reason: &str,
        source: &str,
        actor: &str,
    ) -> Result<MemoryUtilityEstimate> {
        let now = now_rfc3339();
        let before = self.stored_memory_utility(memory_id)?;
        let before_stats = self.retrieval_context_stats(memory_id)?;
        let estimate = self.compute_memory_utility(memory_id, &now)?;
        self.write_memory_utility(&estimate)?;
        let changed = before.as_ref().is_none_or(|before| {
            (before.long_term - estimate.long_term).abs() > 1e-6
                || before.context_utility != estimate.context_utility
        });
        if changed {
            self.insert_utility_history(
                memory_id,
                before.as_ref().map(|entry| entry.long_term),
                Some(estimate.long_term),
                before
                    .as_ref()
                    .map(|entry| utility_snapshot(entry, &before_stats)),
                Some(utility_snapshot(
                    &estimate,
                    &self.retrieval_context_stats(memory_id)?,
                )),
                reason,
                source,
            )?;
        }
        self.append_audit(
            actor,
            "memory.utility.refresh",
            "memory_utility_estimates",
            Some(memory_id),
            json!({ "reason": reason, "source": source, "long_term": estimate.long_term }),
        )?;
        Ok(estimate)
    }

    /// Apply one label to context statistics, learned weights and utility.
    ///
    /// Knowledge confidence and verification are not touched.
    pub fn apply_learning_label(
        &mut self,
        memory_id: &str,
        signal: LearningSignal,
        context_key: &str,
        actor: &str,
    ) -> Result<LearningLabelOutcome> {
        if self.get_memory(memory_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
        }
        let now = now_rfc3339();
        let before_stats = self.retrieval_context_stats(memory_id)?;
        let before = self.stored_memory_utility(memory_id)?;

        self.record_retrieval_label(memory_id, signal, context_key, &now)?;
        let learning = self.apply_retrieval_learning(memory_id, signal, context_key, actor)?;

        let estimate = self.compute_memory_utility(memory_id, &now)?;
        self.write_memory_utility(&estimate)?;
        let after_stats = self.retrieval_context_stats(memory_id)?;
        let history_id = self.insert_utility_history(
            memory_id,
            before.as_ref().map(|entry| entry.long_term),
            Some(estimate.long_term),
            before
                .as_ref()
                .map(|entry| utility_snapshot(entry, &before_stats)),
            Some(utility_snapshot(&estimate, &after_stats)),
            &format!("{} label in {context_key}", signal.as_str()),
            signal.as_str(),
        )?;
        self.append_audit(
            actor,
            "memory.utility.label",
            "memory_utility_estimates",
            Some(memory_id),
            json!({
                "signal": signal.as_str(),
                "context": context_key,
                "long_term": estimate.long_term,
            }),
        )?;
        Ok(LearningLabelOutcome {
            memory_id: memory_id.to_string(),
            signal,
            context_key: context_key.to_string(),
            learning,
            utility: estimate,
            utility_history_id: Some(history_id),
        })
    }

    /// Standalone label: also records the legacy usage counters.
    pub fn record_learning_label(
        &mut self,
        memory_id: &str,
        signal: LearningSignal,
        context_key: &str,
        actor: &str,
    ) -> Result<LearningLabelOutcome> {
        self.record_memory_feedback(memory_id, signal.is_positive(), actor)?;
        self.apply_learning_label(memory_id, signal, context_key, actor)
    }

    pub fn memory_utility_history(
        &self,
        memory_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemoryUtilityHistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, memory_id, before_utility, after_utility, before_json, after_json, \
             reason, source, created_at, reverted_at FROM memory_utility_history \
             WHERE (?1 IS NULL OR memory_id = ?1) ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![memory_id, limit.min(MAX_COGNITIVE_PAGE) as i64],
            history_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Restore the estimate and the context label counts of one history entry.
    ///
    /// Refused when newer labels changed the stored state.
    pub fn revert_memory_utility(
        &mut self,
        history_id: i64,
        actor: &str,
    ) -> Result<MemoryUtilityEstimate> {
        let entry = self
            .conn
            .query_row(
                "SELECT id, memory_id, before_utility, after_utility, before_json, after_json, \
                 reason, source, created_at, reverted_at FROM memory_utility_history \
                 WHERE id = ?1",
                [history_id],
                history_from_row,
            )
            .optional()?
            .ok_or_else(|| KhemnoraError::NotFound(format!("utility history {history_id}")))?;
        if entry.reverted_at.is_some() {
            return Err(KhemnoraError::Conflict(format!(
                "utility history {history_id} was already reverted"
            )));
        }
        let memory_id = entry.memory_id.clone().ok_or_else(|| {
            KhemnoraError::NotFound(format!("memory of utility history {history_id}"))
        })?;
        let after = entry.after.as_ref().ok_or_else(|| {
            KhemnoraError::Invalid("utility history has no after snapshot".into())
        })?;
        let after_estimate: MemoryUtilityEstimate = serde_json::from_value(
            after
                .get("estimate")
                .cloned()
                .ok_or_else(|| KhemnoraError::Invalid("after snapshot lacks estimate".into()))?,
        )?;
        let current = self.compute_memory_utility(&memory_id, &now_rfc3339())?;
        if (current.long_term - after_estimate.long_term).abs() > 1e-6
            || current.context_utility != after_estimate.context_utility
        {
            return Err(KhemnoraError::Conflict(format!(
                "memory {memory_id} changed after utility history {history_id}"
            )));
        }
        let before = entry.before.as_ref();
        let before_estimate: Option<MemoryUtilityEstimate> = before
            .and_then(|value| value.get("estimate").cloned())
            .map(serde_json::from_value)
            .transpose()?;
        let before_labels: BTreeMap<String, Value> = before
            .and_then(|value| value.get("labels").cloned())
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let after_labels: BTreeMap<String, Value> = after
            .get("labels")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let now = now_rfc3339();
        for context in after_labels.keys() {
            let label = before_labels.get(context);
            let positive = label
                .and_then(|value| value.get("positive"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let negative = label
                .and_then(|value| value.get("negative"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let caution = label
                .and_then(|value| value.get("caution"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let utility = label
                .and_then(|value| value.get("utility"))
                .and_then(Value::as_f64)
                .unwrap_or(0.5);
            let last_labeled_at = label
                .and_then(|value| value.get("last_labeled_at"))
                .and_then(Value::as_str);
            self.conn.execute(
                "UPDATE retrieval_context_stats SET positive = ?1, negative = ?2, caution = ?3, \
                 utility = ?4, last_labeled_at = ?5, updated_at = ?6 \
                 WHERE context_key = ?7 AND memory_id = ?8",
                params![
                    positive,
                    negative,
                    caution,
                    utility,
                    last_labeled_at,
                    now,
                    context,
                    memory_id
                ],
            )?;
        }
        let restored = match before_estimate {
            Some(mut estimate) => {
                estimate.memory_id = memory_id.clone();
                estimate.updated_at = now.clone();
                estimate
            }
            None => self.compute_memory_utility(&memory_id, &now)?,
        };
        self.write_memory_utility(&restored)?;
        self.conn.execute(
            "UPDATE memory_utility_history SET reverted_at = ?1 WHERE id = ?2",
            params![now, history_id],
        )?;
        self.append_audit(
            actor,
            "memory.utility.revert",
            "memory_utility_estimates",
            Some(&memory_id),
            json!({ "history_id": history_id }),
        )?;
        Ok(restored)
    }

    /// Credits at most [`MAX_LEARNING_UPDATES_PER_FEEDBACK`] memories from a
    /// session outcome. Extra ids are dropped instead of queued.
    pub fn learn_from_session_outcome(
        &mut self,
        session_id: &str,
        signal: LearningSignal,
        context_key: &str,
        actor: &str,
    ) -> Result<Vec<LearningLabelOutcome>> {
        let items =
            self.list_working_items(session_id, false, MAX_LEARNING_UPDATES_PER_FEEDBACK * 2)?;
        let mut memory_ids: Vec<String> = items
            .into_iter()
            .filter_map(|item| item.memory_id)
            .collect();
        memory_ids.sort();
        memory_ids.dedup();
        memory_ids.truncate(MAX_LEARNING_UPDATES_PER_FEEDBACK);
        let mut outcomes = Vec::new();
        for memory_id in memory_ids {
            outcomes.push(self.apply_learning_label(&memory_id, signal, context_key, actor)?);
        }
        Ok(outcomes)
    }

    /// Persisted estimates, strongest long-term utility first.
    pub fn list_memory_utility_estimates(
        &self,
        limit: usize,
    ) -> Result<Vec<MemoryUtilityEstimate>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {ESTIMATE_COLUMNS} FROM memory_utility_estimates \
             ORDER BY long_term DESC, updated_at DESC, memory_id LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit.min(MAX_COGNITIVE_PAGE) as i64], estimate_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Read the bounded aggregates rather than scanning every memory.
    fn compute_memory_utility(&self, memory_id: &str, now: &str) -> Result<MemoryUtilityEstimate> {
        let memory = self
            .get_memory(memory_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;
        self.compute_memory_utility_for(&memory, now)
    }

    /// Same calculation for a memory the caller already loaded, so retrieval
    /// does not re-read every hit just to score it.
    pub(crate) fn compute_memory_utility_for(
        &self,
        memory: &crate::models::Memory,
        now: &str,
    ) -> Result<MemoryUtilityEstimate> {
        let memory_id = memory.id.as_str();
        let stats = self.retrieval_context_stats(memory_id)?;
        let positive: i64 = stats.iter().map(|stat| stat.positive).sum();
        let negative: i64 = stats.iter().map(|stat| stat.negative).sum();
        let caution: i64 = stats.iter().map(|stat| stat.caution).sum();
        let weighted_negative = negative as f64 + caution as f64 * 0.5;
        let long_term =
            ((positive as f64 + 1.0) / (positive as f64 + weighted_negative + 2.0)).clamp(0.0, 1.0);
        let observations = positive + negative + caution;
        let confidence = (observations as f64 / (observations as f64 + 2.0)).clamp(0.0, 0.95);

        let last_signal = stats
            .iter()
            .filter_map(|stat| stat.last_labeled_at.clone())
            .max()
            .unwrap_or_else(|| memory.updated_at.clone());
        let days = days_since(&last_signal, now);
        let recovered = (-days / UTILITY_HALF_LIFE_DAYS * std::f64::consts::LN_2).exp();
        let temporal_decay = match temporal_state(memory, now) {
            TemporalState::Active => {
                (UTILITY_DECAY_FLOOR + (1.0 - UTILITY_DECAY_FLOOR) * recovered).clamp(0.0, 1.0)
            }
            TemporalState::Future => 0.6,
            TemporalState::Expired | TemporalState::Archived => {
                (UTILITY_DECAY_FLOOR * recovered).clamp(0.0, 1.0)
            }
        };

        let redundancy_relations: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM knowledge_relations WHERE relation IN ('duplicate', 'near_duplicate') \
             AND ((left_kind = 'memory' AND left_id = ?1) OR (right_kind = 'memory' AND right_id = ?1))",
            [memory_id],
            |row| row.get(0),
        )?;
        let redundancy_penalty = (redundancy_relations as f64 / 3.0).clamp(0.0, 0.6);
        let source_reliability = self.memory_source_reliability(memory_id)?;

        let context_utility: BTreeMap<String, ContextUtility> = stats
            .iter()
            .map(|stat| {
                (
                    stat.context_key.clone(),
                    ContextUtility {
                        value: stat.utility.clamp(0.0, 1.0),
                        positive: stat.positive,
                        negative: stat.negative,
                        caution: stat.caution,
                        updated_at: stat
                            .last_labeled_at
                            .clone()
                            .unwrap_or_else(|| stat.updated_at.clone()),
                    },
                )
            })
            .collect();

        let mut explanation = vec![
            format!("{positive} positive, {negative} negative and {caution} caution labels"),
            format!(
                "confidence {confidence:.2} from {} observation(s)",
                observations
            ),
            format!("temporal decay {temporal_decay:.2} ({days:.1} day(s) since evidence)"),
            format!("redundancy penalty {redundancy_penalty:.2}"),
            format!("source reliability {source_reliability:.2}"),
        ];
        if positive == 0 && negative == 0 {
            explanation.push("no explicit evidence: utility stays neutral".to_string());
        }
        Ok(MemoryUtilityEstimate {
            memory_id: memory_id.to_string(),
            long_term,
            context_utility,
            confidence,
            temporal_decay,
            redundancy_penalty,
            source_reliability,
            explanation,
            updated_at: now.to_string(),
        })
    }

    fn memory_source_reliability(&self, memory_id: &str) -> Result<f64> {
        let mut stmt = self.conn.prepare(
            "SELECT sr.reliability FROM memory_sources ms \
             JOIN source_reliability sr ON sr.source_key = ms.document_id \
             WHERE ms.memory_id = ?1 AND ms.document_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([memory_id], |row| row.get::<_, f64>(0))?;
        let values: Vec<f64> = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if values.is_empty() {
            return Ok(0.5);
        }
        Ok((values.iter().sum::<f64>() / values.len() as f64).clamp(0.0, 1.0))
    }

    fn write_memory_utility(&self, estimate: &MemoryUtilityEstimate) -> Result<()> {
        self.conn.execute(
            "INSERT INTO memory_utility_estimates \
             (memory_id, long_term, context_utility_json, confidence, temporal_decay, \
              redundancy_penalty, source_reliability, explanation_json, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(memory_id) DO UPDATE SET \
               long_term = excluded.long_term, \
               context_utility_json = excluded.context_utility_json, \
               confidence = excluded.confidence, \
               temporal_decay = excluded.temporal_decay, \
               redundancy_penalty = excluded.redundancy_penalty, \
               source_reliability = excluded.source_reliability, \
               explanation_json = excluded.explanation_json, \
               updated_at = excluded.updated_at",
            params![
                estimate.memory_id,
                estimate.long_term,
                serde_json::to_string(&estimate.context_utility)?,
                estimate.confidence,
                estimate.temporal_decay,
                estimate.redundancy_penalty,
                estimate.source_reliability,
                serde_json::to_string(&estimate.explanation)?,
                estimate.updated_at,
            ],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_utility_history(
        &self,
        memory_id: &str,
        before_utility: Option<f64>,
        after_utility: Option<f64>,
        before: Option<Value>,
        after: Option<Value>,
        reason: &str,
        source: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO memory_utility_history \
             (memory_id, before_utility, after_utility, before_json, after_json, reason, source, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                memory_id,
                before_utility,
                after_utility,
                before.map(|value| value.to_string()),
                after.map(|value| value.to_string()),
                reason,
                source,
                now_rfc3339(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cognitive::retrieval_context_key;
    use crate::models::{MemoryKind, NewMemory};

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    fn memory(store: &mut Store, content: &str) -> String {
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "user")
            .unwrap()
            .id
    }

    #[test]
    fn labels_move_utility_and_keep_confidence_separate() {
        let mut store = store();
        let id = memory(&mut store, "Useful fact");
        let before = store.get_memory(&id).unwrap().unwrap();
        let outcome = store
            .record_learning_label(&id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        assert!(outcome.utility.long_term > 0.5);
        assert!(outcome.utility.confidence > 0.0);
        // Retrieval utility never verifies knowledge.
        let after = store.get_memory(&id).unwrap().unwrap();
        assert_eq!(before.verification, after.verification);
        assert_eq!(before.confidence, after.confidence);
    }

    #[test]
    fn context_utility_is_separate_from_long_term() {
        let mut store = store();
        let id = memory(&mut store, "Project-specific fact");
        store
            .record_learning_label(&id, LearningSignal::Useful, "project:a", "agent")
            .unwrap();
        store
            .record_learning_label(&id, LearningSignal::Useful, "project:a", "agent")
            .unwrap();
        store
            .record_learning_label(&id, LearningSignal::Irrelevant, "project:b", "agent")
            .unwrap();
        let estimate = store.memory_utility_estimate(&id).unwrap().unwrap();
        assert!(estimate.context_utility["project:a"].value > 0.5);
        assert!(estimate.effective_utility("project:a") > estimate.effective_utility("project:b"));
    }

    #[test]
    fn history_revert_restores_estimate_and_labels() {
        let mut store = store();
        let id = memory(&mut store, "Fact");
        let outcome = store
            .record_learning_label(&id, LearningSignal::Irrelevant, "global", "agent")
            .unwrap();
        assert!(outcome.utility.long_term < 0.5);
        let restored = store
            .revert_memory_utility(outcome.utility_history_id.unwrap(), "user")
            .unwrap();
        assert_eq!(restored.long_term, 0.5);
        assert_eq!(restored.context_utility["global"].negative, 0);
        assert!(store
            .revert_memory_utility(outcome.utility_history_id.unwrap(), "user")
            .is_err());
    }

    #[test]
    fn temporally_old_evidence_decays_but_new_evidence_recovers() {
        let mut store = store();
        let id = memory(&mut store, "Fact");
        store
            .record_learning_label(&id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        let fresh = store.memory_utility_estimate(&id).unwrap().unwrap();
        store
            .conn
            .execute(
                "UPDATE retrieval_context_stats SET last_labeled_at = '2000-01-01T00:00:00.000Z'",
                [],
            )
            .unwrap();
        let old = store.memory_utility_estimate(&id).unwrap().unwrap();
        assert!(old.temporal_decay < fresh.temporal_decay);
        store
            .record_learning_label(&id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        let recovered = store.memory_utility_estimate(&id).unwrap().unwrap();
        assert!(recovered.temporal_decay > old.temporal_decay);
    }

    #[test]
    fn session_outcome_is_bounded_and_uses_retrieved_memories() {
        let mut store = store();
        let mut ids = Vec::new();
        for index in 0..20 {
            ids.push(memory(&mut store, &format!("Fact {index}")));
        }
        let session = store
            .create_working_session(&crate::cognitive::NewWorkingSession::new("agent-a"))
            .unwrap();
        for id in &ids {
            store
                .add_working_item(
                    &session.id,
                    &crate::cognitive::NewWorkingItem::new(
                        crate::cognitive::WorkingItemRole::Retrieved,
                        format!("memory {id}"),
                    )
                    .with_memory(id),
                )
                .unwrap();
        }
        let context = retrieval_context_key(None, Some("task"));
        let outcomes = store
            .learn_from_session_outcome(&session.id, LearningSignal::TaskSuccess, &context, "agent")
            .unwrap();
        assert_eq!(outcomes.len(), MAX_LEARNING_UPDATES_PER_FEEDBACK);
    }
}

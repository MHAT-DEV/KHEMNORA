//! Read-only Memory Intelligence report shared by desktop, CLI and MCP.
//!
//! Everything here is derived from bounded aggregates: utility estimates,
//! co-retrieval pairs, learning rows, recent feedback gaps and reviewable
//! proposals. Nothing is recomputed by scanning the whole vault and nothing is
//! changed by reading the report.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::db::Store;
use crate::error::Result;
use crate::now_rfc3339;

use super::MemoryProposal;

use super::learning::{AdaptiveRetrievalSettings, LearnedRetrievalWeights};
use super::utility::MemoryUtilityEstimate;

/// One memory ranked by practical usefulness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsefulMemory {
    pub memory_id: String,
    pub content: String,
    pub effective_utility: f64,
    pub long_term: f64,
    pub confidence: f64,
    pub retrieval_count: i64,
    pub explanation: Vec<String>,
}

/// A gap reported by task feedback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeGapInsight {
    pub text: String,
    pub occurrences: i64,
}

/// One memory that may be stale or contradictory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySignalInsight {
    pub memory_id: String,
    pub content: String,
    pub reason: String,
}

/// Aggregate learning state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearningProgress {
    pub enabled: bool,
    pub contexts: usize,
    pub samples: i64,
    pub positive_samples: i64,
    pub negative_samples: i64,
    pub updates: i64,
    pub last_updated: Option<String>,
}

/// Complete read-only intelligence view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryIntelligenceReport {
    pub generated_at: String,
    pub adaptive: AdaptiveRetrievalSettings,
    pub progress: LearningProgress,
    pub most_useful: Vec<UsefulMemory>,
    pub underused_valuable: Vec<UsefulMemory>,
    /// Canonical pairs with the contexts and counts that observed them.
    pub frequently_retrieved_together: Vec<serde_json::Value>,
    pub knowledge_gaps: Vec<KnowledgeGapInsight>,
    pub outdated_or_conflicting: Vec<MemorySignalInsight>,
    pub evolution_proposals: Vec<MemoryProposal>,
    pub recent_improvements: Vec<serde_json::Value>,
}

fn snippet(content: &str) -> String {
    content.chars().take(160).collect()
}

fn useful_memory(store: &Store, estimate: &MemoryUtilityEstimate) -> Result<Option<UsefulMemory>> {
    let Some(memory) = store.get_memory(&estimate.memory_id)? else {
        return Ok(None);
    };
    let retrieval_count: i64 = store
        .conn
        .query_row(
            "SELECT retrieval_count FROM memory_usage WHERE memory_id = ?1",
            [&estimate.memory_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    Ok(Some(UsefulMemory {
        memory_id: estimate.memory_id.clone(),
        content: snippet(&memory.content),
        effective_utility: estimate.effective_utility("global"),
        long_term: estimate.long_term,
        confidence: estimate.confidence,
        retrieval_count,
        explanation: estimate.explanation.clone(),
    }))
}

impl Store {
    /// Compact report for the desktop Memory Intelligence panel.
    pub fn memory_intelligence(&self, limit: usize) -> Result<MemoryIntelligenceReport> {
        let limit = limit.clamp(1, super::MAX_COGNITIVE_PAGE);
        let adaptive = self.adaptive_retrieval_settings()?;
        let weights: Vec<LearnedRetrievalWeights> = self.list_learned_retrieval_weights(limit)?;
        let progress = LearningProgress {
            enabled: adaptive.enabled,
            contexts: weights.len(),
            samples: weights.iter().map(|entry| entry.samples).sum(),
            positive_samples: weights.iter().map(|entry| entry.positive_samples).sum(),
            negative_samples: weights.iter().map(|entry| entry.negative_samples).sum(),
            updates: weights.iter().map(|entry| entry.updates).sum(),
            last_updated: weights.iter().map(|entry| entry.updated_at.clone()).max(),
        };

        let estimates = self.list_memory_utility_estimates(limit)?;
        let mut most_useful = Vec::new();
        let mut underused_valuable = Vec::new();
        for estimate in &estimates {
            let Some(entry) = useful_memory(self, estimate)? else {
                continue;
            };
            if entry.retrieval_count <= 1 && entry.long_term >= 0.6 {
                underused_valuable.push(entry.clone());
            }
            if most_useful.len() < limit {
                most_useful.push(entry);
            }
        }

        let mut frequently_retrieved_together = Vec::new();
        for pair in self.retrieval_cooccurrence(None, limit)? {
            let a = pair["memory_a"].as_str().unwrap_or_default().to_string();
            let b = pair["memory_b"].as_str().unwrap_or_default().to_string();
            let content = |id: &str| {
                self.get_memory(id)
                    .ok()
                    .flatten()
                    .map(|memory| snippet(&memory.content))
                    .unwrap_or_default()
            };
            let mut enriched = pair;
            enriched["memory_a_content"] = json!(content(&a));
            enriched["memory_b_content"] = json!(content(&b));
            frequently_retrieved_together.push(enriched);
        }

        let knowledge_gaps: Vec<KnowledgeGapInsight> = {
            let mut stmt = self.conn.prepare(
                "SELECT missing_information_json FROM task_feedback \
                 ORDER BY created_at DESC LIMIT 100",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut counts: BTreeMap<String, i64> = BTreeMap::new();
            for row in rows {
                let values: Vec<String> = serde_json::from_str(&row?).unwrap_or_default();
                for value in values {
                    *counts.entry(value).or_insert(0) += 1;
                }
            }
            let mut gaps: Vec<KnowledgeGapInsight> = counts
                .into_iter()
                .map(|(text, occurrences)| KnowledgeGapInsight { text, occurrences })
                .collect();
            gaps.sort_by(|a, b| {
                b.occurrences
                    .cmp(&a.occurrences)
                    .then_with(|| a.text.cmp(&b.text))
            });
            gaps.truncate(limit);
            gaps
        };

        let outdated_or_conflicting: Vec<MemorySignalInsight> = {
            let now = now_rfc3339();
            let mut stmt = self.conn.prepare(
                "SELECT id, content, verification, valid_to FROM memories \
                 WHERE archived_at IS NULL AND (verification IN ('outdated', 'conflicting') \
                   OR (valid_to IS NOT NULL AND valid_to <= ?1)) \
                 ORDER BY updated_at DESC, id LIMIT ?2",
            )?;
            let rows = stmt.query_map(rusqlite::params![now, limit as i64], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?;
            let mut signals = Vec::new();
            for row in rows {
                let (memory_id, content, verification, valid_to) = row?;
                let reason = if valid_to.is_some() {
                    format!("validity ended ({verification})")
                } else {
                    format!("verification is {verification}")
                };
                signals.push(MemorySignalInsight {
                    memory_id,
                    content: snippet(&content),
                    reason,
                });
            }
            signals
        };

        let evolution_proposals = self.list_memory_proposals(
            Some(super::CognitiveProposalStatus::Proposed),
            None,
            limit,
        )?;

        let mut recent_improvements = Vec::new();
        for entry in self.retrieval_learning_history(None, limit.min(10))? {
            recent_improvements.push(json!({
                "kind": "retrieval_learning",
                "id": entry.id,
                "context": entry.context_key,
                "reason": entry.reason,
                "created_at": entry.created_at,
                "reverted_at": entry.reverted_at,
            }));
        }
        for entry in self.memory_utility_history(None, limit.min(10))? {
            recent_improvements.push(json!({
                "kind": "memory_utility",
                "id": entry.id,
                "memory_id": entry.memory_id,
                "reason": entry.reason,
                "source": entry.source,
                "before": entry.before_utility,
                "after": entry.after_utility,
                "created_at": entry.created_at,
                "reverted_at": entry.reverted_at,
            }));
        }
        recent_improvements.sort_by(|a, b| {
            b["created_at"]
                .as_str()
                .unwrap_or_default()
                .cmp(a["created_at"].as_str().unwrap_or_default())
        });
        recent_improvements.truncate(limit);

        Ok(MemoryIntelligenceReport {
            generated_at: now_rfc3339(),
            adaptive,
            progress,
            most_useful,
            underused_valuable,
            frequently_retrieved_together,
            knowledge_gaps,
            outdated_or_conflicting,
            evolution_proposals,
            recent_improvements,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cognitive::LearningSignal;
    use crate::models::{MemoryKind, NewMemory};

    #[test]
    fn report_is_read_only_and_reflects_bounded_learning() {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Useful Thai ความรู้"),
                "user",
            )
            .unwrap();
        store
            .record_retrieval_features(
                "global",
                &memory.id,
                &super::super::RetrievalFeatureVector::default(),
                &[],
                &now_rfc3339(),
            )
            .unwrap();
        store
            .record_learning_label(&memory.id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        let report = store.memory_intelligence(10).unwrap();
        assert!(report.progress.samples >= 1);
        assert!(!report.most_useful.is_empty());
        assert_eq!(report.most_useful[0].memory_id, memory.id);
        // Reading twice changes nothing.
        let again = store.memory_intelligence(10).unwrap();
        assert_eq!(report.progress, again.progress);
    }

    #[test]
    fn underused_valuable_and_cooccurrence_are_reported() {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        let a = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "Alpha fact"), "user")
            .unwrap();
        let b = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "Beta fact"), "user")
            .unwrap();
        store
            .record_learning_label(&a.id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        let now = now_rfc3339();
        store
            .record_retrieval_features(
                "global",
                &a.id,
                &super::super::RetrievalFeatureVector::default(),
                std::slice::from_ref(&b.id),
                &now,
            )
            .unwrap();
        let report = store.memory_intelligence(10).unwrap();
        assert!(report
            .underused_valuable
            .iter()
            .any(|entry| entry.memory_id == a.id));
        assert!(!report.frequently_retrieved_together.is_empty());
    }
}

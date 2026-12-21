//! Operational memory decision engine.
//!
//! Decisions are deterministic and explainable. A decision may recommend a
//! lifecycle action, but only `Remember` creates a memory, `Enrich` prepares a
//! reviewed update, and `Conflict` never overwrites either side.

use std::collections::BTreeSet;
use std::str::FromStr;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::Result;
use crate::models::Memory;
use crate::now_rfc3339;

use super::{
    score_signals, terms, unit, AttentionScore, Classification, MemoryCandidate, MemoryLayer,
    MemoryScoreBreakdown, MemoryScoreWeights, PolicyDecision, ScoreContext,
};

/// The operational decision for one candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryDecisionKind {
    /// Create a new memory.
    Remember,
    /// Add detail to an existing memory through a reviewed revision.
    Enrich,
    /// Create a memory and link it to related memories.
    Associate,
    /// Record a contradiction candidate; never overwrite.
    Conflict,
    /// Do not store anything.
    Ignore,
}

impl MemoryDecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryDecisionKind::Remember => "remember",
            MemoryDecisionKind::Enrich => "enrich",
            MemoryDecisionKind::Associate => "associate",
            MemoryDecisionKind::Conflict => "conflict",
            MemoryDecisionKind::Ignore => "ignore",
        }
    }
}

impl std::fmt::Display for MemoryDecisionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryDecisionKind {
    type Err = crate::error::KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "remember" => Ok(MemoryDecisionKind::Remember),
            "enrich" => Ok(MemoryDecisionKind::Enrich),
            "associate" => Ok(MemoryDecisionKind::Associate),
            "conflict" => Ok(MemoryDecisionKind::Conflict),
            "ignore" => Ok(MemoryDecisionKind::Ignore),
            other => Err(crate::error::KhemnoraError::Invalid(format!(
                "unknown memory decision `{other}`"
            ))),
        }
    }
}

/// Advisory lifecycle outcome attached to a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleRecommendation {
    Retain,
    Elevate,
    Consolidate,
    Archive,
    ProposeDeletion,
}

impl LifecycleRecommendation {
    pub fn as_str(self) -> &'static str {
        match self {
            LifecycleRecommendation::Retain => "retain",
            LifecycleRecommendation::Elevate => "elevate",
            LifecycleRecommendation::Consolidate => "consolidate",
            LifecycleRecommendation::Archive => "archive",
            LifecycleRecommendation::ProposeDeletion => "propose_deletion",
        }
    }
}

/// Counters used to score an existing memory.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct MemoryMetrics {
    pub retrieval_count: i64,
    pub positive_feedback: i64,
    pub negative_feedback: i64,
    pub relationship_count: i64,
    pub contradiction_count: i64,
}

/// Complete, explainable plan for one candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryDecisionPlan {
    pub decision: MemoryDecisionKind,
    pub layer: MemoryLayer,
    pub duplicate_of: Option<String>,
    pub conflict_ids: Vec<String>,
    pub association_ids: Vec<String>,
    pub importance_delta: f64,
    pub lifecycle: LifecycleRecommendation,
    pub score: MemoryScoreBreakdown,
    pub reasons: Vec<String>,
}

/// Stored decision record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMemoryDecision {
    pub agent_id: String,
    pub project_id: Option<String>,
    pub session_id: Option<String>,
    pub content: String,
    pub decision: MemoryDecisionKind,
    pub layer: Option<MemoryLayer>,
    pub memory_id: Option<String>,
    pub duplicate_of: Option<String>,
    pub proposal_id: Option<String>,
    pub conflict_ids: Vec<String>,
    pub association_ids: Vec<String>,
    pub score: Option<MemoryScoreBreakdown>,
    pub policy: Option<PolicyDecision>,
    pub importance_delta: Option<f64>,
    pub lifecycle: Option<LifecycleRecommendation>,
    pub rationale: String,
}

impl NewMemoryDecision {
    pub fn new(
        agent_id: impl Into<String>,
        content: impl Into<String>,
        decision: MemoryDecisionKind,
        rationale: impl Into<String>,
    ) -> Self {
        Self {
            agent_id: agent_id.into(),
            project_id: None,
            session_id: None,
            content: content.into(),
            decision,
            layer: None,
            memory_id: None,
            duplicate_of: None,
            proposal_id: None,
            conflict_ids: Vec::new(),
            association_ids: Vec::new(),
            score: None,
            policy: None,
            importance_delta: None,
            lifecycle: None,
            rationale: rationale.into(),
        }
    }
}

fn term_set(text: &str) -> BTreeSet<String> {
    terms(text).into_iter().collect()
}

const NEGATIONS: &[&str] = &[
    "not",
    "no",
    "never",
    "none",
    "cannot",
    "can't",
    "isn't",
    "aren't",
    "doesn't",
    "don't",
    "didn't",
    "won't",
    "without",
    "ไม่",
    "ไม่ใช่",
    "ไม่มี",
    "ห้าม",
];

fn has_negation(text: &str) -> bool {
    let lowered = text.to_lowercase();
    NEGATIONS.iter().any(|negation| lowered.contains(negation))
}

fn numbers(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .filter(|token| token.chars().any(|c| c.is_ascii_digit()))
        .map(|token| token.trim_matches([',', '.']).replace(',', ""))
        .collect()
}

/// Heuristic strength that two statements disagree, `0..=1`.
///
/// Shared vocabulary is required before a disagreement counts. A negation on
/// exactly one side, or different numeric values, raises the score. This is a
/// candidate signal for review, never proof of contradiction.
pub fn conflict_score(left: &str, right: &str) -> f64 {
    let shared = super::overlap(left, right);
    if shared < 0.25 {
        return 0.0;
    }
    let mut score = shared * 0.3;
    if has_negation(left) != has_negation(right) {
        score += 0.5;
    }
    let left_numbers = numbers(left);
    let right_numbers = numbers(right);
    if !left_numbers.is_empty() && !right_numbers.is_empty() && left_numbers != right_numbers {
        score += 0.4;
    }
    unit(score)
}

/// Related memories that the candidate may contradict.
pub fn detect_conflicts(content: &str, related: &[Memory]) -> Vec<Memory> {
    related
        .iter()
        .filter(|memory| conflict_score(content, &memory.content) >= 0.5)
        .cloned()
        .collect()
}

/// True when a stored memory is user-protected by metadata, tag or trust state.
pub fn memory_is_protected(memory: &Memory) -> bool {
    let metadata = memory
        .metadata
        .get("protected")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
        || memory
            .metadata
            .pointer("/cognitive/protected")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
    let tagged = memory.tags.iter().any(|tag| {
        matches!(
            tag.to_lowercase().as_str(),
            "protected" | "user-protected" | "pinned"
        )
    });
    metadata
        || tagged
        || matches!(
            memory.verification,
            crate::models::VerificationStatus::UserProvided
                | crate::models::VerificationStatus::Verified
        )
}

/// True when a stored memory is marked sensitive.
pub fn memory_is_sensitive(memory: &Memory) -> bool {
    let metadata = memory
        .metadata
        .get("sensitive")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
        || memory
            .metadata
            .pointer("/cognitive/sensitive")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
    let tagged = memory.tags.iter().any(|tag| {
        matches!(
            tag.to_lowercase().as_str(),
            "sensitive" | "secret" | "private" | "confidential"
        )
    });
    metadata || tagged
}

/// How much new information a candidate adds over an existing memory, `0..=1`.
pub fn enrichment_gain(candidate: &str, existing: &str) -> f64 {
    let candidate_terms = term_set(candidate);
    if candidate_terms.is_empty() {
        return 0.0;
    }
    let existing_terms = term_set(existing);
    let new_terms = candidate_terms.difference(&existing_terms).count() as f64;
    let term_gain = new_terms / candidate_terms.len() as f64;
    let length_gain = ((candidate.chars().count() as f64 - existing.chars().count() as f64)
        / existing.chars().count().max(1) as f64)
        .clamp(0.0, 1.0);
    unit(term_gain * 0.7 + length_gain * 0.3)
}

impl Store {
    /// Counters for one memory, bounded to indexed lookups.
    pub fn memory_metrics(&self, memory_id: &str) -> Result<MemoryMetrics> {
        let usage: Option<(i64, i64, i64)> = self
            .conn
            .query_row(
                "SELECT retrieval_count, positive_feedback, negative_feedback \
                 FROM memory_usage WHERE memory_id = ?1",
                [memory_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let relationships: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_links WHERE from_memory_id = ?1 OR to_memory_id = ?1",
            [memory_id],
            |row| row.get(0),
        )?;
        let contradictions: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM knowledge_relations WHERE relation = 'contradicts' \
             AND ((left_kind = 'memory' AND left_id = ?1) OR (right_kind = 'memory' AND right_id = ?1))",
            [memory_id],
            |row| row.get(0),
        )?;
        let (retrieval_count, positive_feedback, negative_feedback) = usage.unwrap_or((0, 0, 0));
        Ok(MemoryMetrics {
            retrieval_count,
            positive_feedback,
            negative_feedback,
            relationship_count: relationships,
            contradiction_count: contradictions,
        })
    }

    /// Persist one decision record. Returns its id.
    pub fn record_memory_decision(&mut self, record: &NewMemoryDecision) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        let conflict_ids = serde_json::to_string(&record.conflict_ids)?;
        let association_ids = serde_json::to_string(&record.association_ids)?;
        let score_json = serde_json::to_string(&record.score)?;
        let policy_json = serde_json::to_string(&record.policy)?;
        self.conn.execute(
            "INSERT INTO memory_decisions (id, agent_id, project_id, session_id, content, \
             content_key, decision, layer, memory_id, duplicate_of, proposal_id, \
             conflict_ids_json, association_ids_json, score_json, policy_json, \
             importance_delta, lifecycle, rationale, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                id,
                record.agent_id,
                record.project_id,
                record.session_id,
                record.content,
                super::content_key(&record.content),
                record.decision.as_str(),
                record.layer.map(|layer| layer.as_str()),
                record.memory_id,
                record.duplicate_of,
                record.proposal_id,
                conflict_ids,
                association_ids,
                score_json,
                policy_json,
                record.importance_delta,
                record.lifecycle.map(|lifecycle| lifecycle.as_str()),
                record.rationale,
                now_rfc3339(),
            ],
        )?;
        Ok(id)
    }

    /// Recent decisions, newest first, optionally for one agent.
    pub fn list_memory_decisions(
        &self,
        agent_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<NewMemoryDecision>> {
        let mut stmt = self.conn.prepare(
            "SELECT agent_id, project_id, session_id, content, decision, layer, memory_id, \
             duplicate_of, proposal_id, conflict_ids_json, association_ids_json, score_json, \
             policy_json, importance_delta, lifecycle, rationale FROM memory_decisions \
             WHERE (?1 IS NULL OR agent_id = ?1) ORDER BY created_at DESC, id LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![agent_id, limit.min(super::MAX_COGNITIVE_PAGE) as i64],
            |row| {
                let decision: String = row.get(4)?;
                let layer: Option<String> = row.get(5)?;
                let conflict_ids_json: String = row.get(9)?;
                let association_ids_json: String = row.get(10)?;
                let score_json: String = row.get(11)?;
                let policy_json: String = row.get(12)?;
                let lifecycle: Option<String> = row.get(14)?;
                Ok(NewMemoryDecision {
                    agent_id: row.get(0)?,
                    project_id: row.get(1)?,
                    session_id: row.get(2)?,
                    content: row.get(3)?,
                    decision: MemoryDecisionKind::from_str(&decision).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                    layer: layer
                        .map(|layer| layer.parse())
                        .transpose()
                        .map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                5,
                                rusqlite::types::Type::Text,
                                Box::new(error),
                            )
                        })?,
                    memory_id: row.get(6)?,
                    duplicate_of: row.get(7)?,
                    proposal_id: row.get(8)?,
                    conflict_ids: serde_json::from_str(&conflict_ids_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            9,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                    association_ids: serde_json::from_str(&association_ids_json).map_err(
                        |error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                10,
                                rusqlite::types::Type::Text,
                                Box::new(error),
                            )
                        },
                    )?,
                    score: serde_json::from_str(&score_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            11,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                    policy: serde_json::from_str(&policy_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            12,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                    importance_delta: row.get(13)?,
                    lifecycle: lifecycle
                        .map(|value| match value.as_str() {
                            "retain" => Ok(LifecycleRecommendation::Retain),
                            "elevate" => Ok(LifecycleRecommendation::Elevate),
                            "consolidate" => Ok(LifecycleRecommendation::Consolidate),
                            "archive" => Ok(LifecycleRecommendation::Archive),
                            "propose_deletion" => Ok(LifecycleRecommendation::ProposeDeletion),
                            other => Err(crate::error::KhemnoraError::Invalid(format!(
                                "unknown lifecycle `{other}`"
                            ))),
                        })
                        .transpose()
                        .map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                14,
                                rusqlite::types::Type::Text,
                                Box::new(error),
                            )
                        })?,
                    rationale: row.get(15)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// Decide what to do with one candidate.
#[allow(clippy::too_many_arguments)]
pub fn decide_memory(
    store: &Store,
    candidate: &MemoryCandidate,
    classification: &Classification,
    attention: &AttentionScore,
    duplicate: Option<&Memory>,
    conflicts: &[Memory],
    related: &[Memory],
    weights: &MemoryScoreWeights,
    context: &ScoreContext,
) -> Result<MemoryDecisionPlan> {
    let mut context = context.clone();
    if let Some(duplicate) = duplicate {
        let metrics = store.memory_metrics(&duplicate.id)?;
        context.retrieval_count = metrics.retrieval_count;
        context.positive_feedback = metrics.positive_feedback;
        context.negative_feedback = metrics.negative_feedback;
        context.relationship_count = metrics.relationship_count;
        context.contradiction_count = metrics.contradiction_count;
    } else {
        context.relationship_count = related.len() as i64;
        context.contradiction_count = conflicts.len() as i64;
    }
    let signals = super::MemoryScoreSignals::from_candidate(
        candidate,
        attention,
        duplicate,
        classification.layer,
        &context,
    );
    let score = score_signals(&signals, weights);

    let mut reasons = score.reasons.clone();
    let mut association_ids: Vec<String> = related
        .iter()
        .take(3)
        .map(|memory| memory.id.clone())
        .collect();
    let conflict_ids: Vec<String> = conflicts.iter().map(|memory| memory.id.clone()).collect();

    let decision = if !conflict_ids.is_empty() {
        reasons.push(format!(
            "{} possible contradictions; both sides are kept",
            conflict_ids.len()
        ));
        MemoryDecisionKind::Conflict
    } else if let Some(duplicate) = duplicate {
        let gain = enrichment_gain(&candidate.content, &duplicate.content);
        let user_correction = candidate.source == super::CandidateSource::UserAssertion
            && match duplicate.verification {
                crate::models::VerificationStatus::AiGenerated
                | crate::models::VerificationStatus::Inference => true,
                crate::models::VerificationStatus::Unverified => gain > 0.05,
                _ => false,
            };
        if (gain >= 0.25 && score.score >= 0.35) || user_correction {
            reasons.push(format!(
                "existing memory {} can be enriched (gain {gain:.2})",
                duplicate.id
            ));
            MemoryDecisionKind::Enrich
        } else {
            reasons.push(format!(
                "equivalent memory {} already exists; nothing new to store",
                duplicate.id
            ));
            association_ids.clear();
            MemoryDecisionKind::Ignore
        }
    } else if score.score < 0.2 && candidate.source != super::CandidateSource::UserAssertion {
        reasons.push(format!(
            "score {:.2} is below the remember floor",
            score.score
        ));
        MemoryDecisionKind::Ignore
    } else if !association_ids.is_empty() && score.score >= 0.35 {
        reasons.push(format!(
            "{} related memories will be linked",
            association_ids.len()
        ));
        MemoryDecisionKind::Associate
    } else {
        reasons.push("new information is worth remembering".to_string());
        MemoryDecisionKind::Remember
    };

    let metrics = duplicate
        .map(|memory| store.memory_metrics(&memory.id))
        .transpose()?
        .unwrap_or_default();
    let lifecycle = if decision == MemoryDecisionKind::Conflict {
        LifecycleRecommendation::Retain
    } else if let Some(duplicate) = duplicate {
        let expired = duplicate
            .valid_to
            .as_deref()
            .is_some_and(|to| to <= context.now.as_str());
        if (expired && decision == MemoryDecisionKind::Enrich)
            || (metrics.retrieval_count == 0 && score.score < 0.2)
        {
            LifecycleRecommendation::Archive
        } else if matches!(
            duplicate.verification,
            crate::models::VerificationStatus::Outdated
                | crate::models::VerificationStatus::Conflicting
        ) && metrics.retrieval_count == 0
        {
            LifecycleRecommendation::ProposeDeletion
        } else {
            LifecycleRecommendation::Retain
        }
    } else if classification.layer == MemoryLayer::Episodic && related.len() >= 2 {
        LifecycleRecommendation::Consolidate
    } else if score.score >= 0.75 {
        LifecycleRecommendation::Elevate
    } else {
        LifecycleRecommendation::Retain
    };

    let importance_delta = match duplicate {
        Some(duplicate) => score.score - duplicate.importance,
        None => score.score - 0.5,
    };

    Ok(MemoryDecisionPlan {
        decision,
        layer: classification.layer,
        duplicate_of: duplicate.map(|memory| memory.id.clone()),
        conflict_ids,
        association_ids,
        importance_delta,
        lifecycle,
        score,
        reasons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cognitive::{attention_score, classify_candidate, AttentionContext};
    use crate::models::{MemoryKind, NewMemory, VerificationStatus};

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    fn plan(
        store: &Store,
        content: &str,
        duplicate: Option<&Memory>,
        related: &[Memory],
    ) -> MemoryDecisionPlan {
        let candidate =
            MemoryCandidate::new(content, super::super::CandidateSource::AgentObservation);
        let classification = classify_candidate(content, None);
        let attention = attention_score(&candidate, &AttentionContext::default());
        decide_memory(
            store,
            &candidate,
            &classification,
            &attention,
            duplicate,
            &[],
            related,
            &MemoryScoreWeights::default(),
            &ScoreContext::default(),
        )
        .unwrap()
    }

    #[test]
    fn duplicate_is_ignored_unless_it_adds_information() {
        let mut store = store();
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "The vault uses SQLite for storage"),
                "user",
            )
            .unwrap();
        let same = plan(
            &store,
            "The vault uses SQLite for storage",
            Some(&memory),
            &[],
        );
        assert_eq!(same.decision, MemoryDecisionKind::Ignore);
        let richer = plan(
            &store,
            "The vault uses SQLite for storage with WAL mode and foreign keys enabled",
            Some(&memory),
            &[],
        );
        assert_eq!(richer.decision, MemoryDecisionKind::Enrich);
    }

    #[test]
    fn user_correction_can_enrich_ai_content() {
        let mut store = store();
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Deployment happens on Friday"),
                "agent",
            )
            .unwrap();
        let mut patch = crate::models::MemoryPatch {
            verification: Some(VerificationStatus::AiGenerated),
            ..Default::default()
        };
        store.update_memory(&memory.id, &patch, "agent").unwrap();
        patch.verification = Some(VerificationStatus::AiGenerated);
        let memory = store.get_memory(&memory.id).unwrap().unwrap();
        let candidate = MemoryCandidate::new(
            "Deployment happens on Friday",
            super::super::CandidateSource::UserAssertion,
        );
        let classification = classify_candidate(&candidate.content, None);
        let attention = attention_score(&candidate, &AttentionContext::default());
        let decision = decide_memory(
            &store,
            &candidate,
            &classification,
            &attention,
            Some(&memory),
            &[],
            &[],
            &MemoryScoreWeights::default(),
            &ScoreContext::default(),
        )
        .unwrap();
        assert_eq!(decision.decision, MemoryDecisionKind::Enrich);
    }

    #[test]
    fn related_memories_produce_association_and_lifecycle() {
        let mut store = store();
        let a = store
            .create_memory(
                &NewMemory::new(MemoryKind::Episodic, "Rust memory safety episode one"),
                "user",
            )
            .unwrap();
        let b = store
            .create_memory(
                &NewMemory::new(MemoryKind::Episodic, "Rust memory safety episode two"),
                "user",
            )
            .unwrap();
        let decision = plan(
            &store,
            "Rust memory safety in a new episode",
            None,
            &[a.clone(), b],
        );
        assert_eq!(decision.decision, MemoryDecisionKind::Associate);
        assert_eq!(decision.lifecycle, LifecycleRecommendation::Consolidate);
        assert_eq!(decision.association_ids.len(), 2);
    }

    #[test]
    fn decisions_are_persisted_and_listed() {
        let mut store = store();
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Persisted decision fact"),
                "user",
            )
            .unwrap();
        let decision = plan(&store, "Persisted decision fact", Some(&memory), &[]);
        let mut record = NewMemoryDecision::new(
            "agent-a",
            "Persisted decision fact",
            decision.decision,
            decision.reasons.join("; "),
        );
        record.duplicate_of = decision.duplicate_of;
        record.score = Some(decision.score);
        store.record_memory_decision(&record).unwrap();
        let listed = store.list_memory_decisions(Some("agent-a"), 10).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].decision, MemoryDecisionKind::Ignore);
    }
}

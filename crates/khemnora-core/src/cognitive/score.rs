//! Configurable, explainable memory scoring.
//!
//! Eleven signals are normalized to `0.0..=1.0` and combined with persisted
//! weights. Contradiction risk subtracts. Retrieval frequency is deliberately
//! one small input: a memory that is often retrieved cannot become important
//! on that alone.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::intelligence::{temporal_state, verification_reliability, TemporalState};
use crate::models::{Memory, MemoryKind, VerificationStatus};
use crate::now_rfc3339;

use super::{
    overlap, unit, AttentionScore, CandidateSource, MemoryCandidate, MemoryLayer,
    SignalContribution,
};

const SETTINGS_KEY: &str = "score_weights";

/// Relative weight of each scoring signal.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MemoryScoreWeights {
    pub novelty: f64,
    pub goal_relevance: f64,
    pub long_term_usefulness: f64,
    pub recurrence: f64,
    pub user_importance: f64,
    pub source_reliability: f64,
    pub confidence: f64,
    pub temporal_freshness: f64,
    pub retrieval_frequency: f64,
    pub relationship_density: f64,
    /// Subtracted from the score.
    pub contradiction_risk: f64,
}

impl Default for MemoryScoreWeights {
    fn default() -> Self {
        Self {
            novelty: 0.16,
            goal_relevance: 0.14,
            long_term_usefulness: 0.12,
            recurrence: 0.06,
            user_importance: 0.10,
            source_reliability: 0.08,
            confidence: 0.08,
            temporal_freshness: 0.07,
            retrieval_frequency: 0.05,
            relationship_density: 0.06,
            contradiction_risk: 0.08,
        }
    }
}

impl MemoryScoreWeights {
    pub fn fields(&self) -> [(&'static str, f64); 11] {
        [
            ("novelty", self.novelty),
            ("goal_relevance", self.goal_relevance),
            ("long_term_usefulness", self.long_term_usefulness),
            ("recurrence", self.recurrence),
            ("user_importance", self.user_importance),
            ("source_reliability", self.source_reliability),
            ("confidence", self.confidence),
            ("temporal_freshness", self.temporal_freshness),
            ("retrieval_frequency", self.retrieval_frequency),
            ("relationship_density", self.relationship_density),
            ("contradiction_risk", self.contradiction_risk),
        ]
    }

    pub fn validate(&self) -> Result<()> {
        let mut positive = 0.0;
        for (name, value) in self.fields() {
            if !value.is_finite() || value < 0.0 {
                return Err(KhemnoraError::Invalid(format!(
                    "score weight `{name}` must be a finite non-negative number"
                )));
            }
            if name != "contradiction_risk" {
                positive += value;
            }
        }
        if positive <= 0.0 {
            return Err(KhemnoraError::Invalid(
                "at least one positive score weight is required".to_string(),
            ));
        }
        Ok(())
    }

    /// Parse a partial JSON object, keeping defaults for absent fields.
    pub fn from_json(value: &serde_json::Value) -> Result<Self> {
        let mut weights = MemoryScoreWeights::default();
        let object = value.as_object().ok_or_else(|| {
            KhemnoraError::Invalid("score weights must be a JSON object".to_string())
        })?;
        for (name, field) in [
            ("novelty", &mut weights.novelty),
            ("goal_relevance", &mut weights.goal_relevance),
            ("long_term_usefulness", &mut weights.long_term_usefulness),
            ("recurrence", &mut weights.recurrence),
            ("user_importance", &mut weights.user_importance),
            ("source_reliability", &mut weights.source_reliability),
            ("confidence", &mut weights.confidence),
            ("temporal_freshness", &mut weights.temporal_freshness),
            ("retrieval_frequency", &mut weights.retrieval_frequency),
            ("relationship_density", &mut weights.relationship_density),
            ("contradiction_risk", &mut weights.contradiction_risk),
        ] {
            if let Some(value) = object.get(name) {
                *field = value.as_f64().ok_or_else(|| {
                    KhemnoraError::Invalid(format!("score weight `{name}` must be a number"))
                })?;
            }
        }
        weights.validate()?;
        Ok(weights)
    }
}

/// Extra context for scoring one memory or candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreContext {
    pub now: String,
    pub goal: Option<String>,
    pub working_context: Vec<String>,
    pub recurrence: u32,
    pub retrieval_count: i64,
    pub positive_feedback: i64,
    pub negative_feedback: i64,
    pub relationship_count: i64,
    pub contradiction_count: i64,
    /// Recorded source reliability, when it is known.
    pub source_reliability: Option<f64>,
    /// Explicit novelty for a candidate, when the caller measured it.
    pub novelty: Option<f64>,
}

impl Default for ScoreContext {
    fn default() -> Self {
        Self {
            now: now_rfc3339(),
            goal: None,
            working_context: Vec::new(),
            recurrence: 0,
            retrieval_count: 0,
            positive_feedback: 0,
            negative_feedback: 0,
            relationship_count: 0,
            contradiction_count: 0,
            source_reliability: None,
            novelty: None,
        }
    }
}

impl ScoreContext {
    pub fn at(now: impl Into<String>) -> Self {
        Self {
            now: now.into(),
            ..Self::default()
        }
    }

    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }
}

/// The eleven normalized signals.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MemoryScoreSignals {
    pub novelty: f64,
    pub goal_relevance: f64,
    pub long_term_usefulness: f64,
    pub recurrence: f64,
    pub user_importance: f64,
    pub source_reliability: f64,
    pub confidence: f64,
    pub temporal_freshness: f64,
    pub retrieval_frequency: f64,
    pub relationship_density: f64,
    pub contradiction_risk: f64,
}

impl Default for MemoryScoreSignals {
    fn default() -> Self {
        Self {
            novelty: 0.5,
            goal_relevance: 0.0,
            long_term_usefulness: 0.5,
            recurrence: 0.0,
            user_importance: 0.5,
            source_reliability: 0.5,
            confidence: 0.5,
            temporal_freshness: 1.0,
            retrieval_frequency: 0.0,
            relationship_density: 0.0,
            contradiction_risk: 0.0,
        }
    }
}

fn feedback_ratio(positive: i64, negative: i64) -> f64 {
    ((positive + 1) as f64 / (positive + negative + 2) as f64).clamp(0.0, 1.0)
}

fn kind_usefulness(kind: MemoryKind) -> f64 {
    match kind {
        MemoryKind::Procedural => 0.85,
        MemoryKind::Semantic => 0.8,
        MemoryKind::Strategic => 0.8,
        MemoryKind::Project => 0.7,
        MemoryKind::Episodic => 0.55,
        MemoryKind::Working => 0.3,
    }
}

fn context_relevance(content: &str, context: &ScoreContext) -> f64 {
    let goal = context
        .goal
        .as_deref()
        .map(|goal| overlap(goal, content))
        .unwrap_or(0.0);
    context
        .working_context
        .iter()
        .map(|item| overlap(item, content))
        .fold(goal, f64::max)
}

fn temporal_freshness(memory: &Memory, now: &str) -> f64 {
    match temporal_state(memory, now) {
        TemporalState::Active => {
            let days = chrono::DateTime::parse_from_rfc3339(&memory.updated_at)
                .ok()
                .and_then(|then| {
                    chrono::DateTime::parse_from_rfc3339(now)
                        .ok()
                        .map(|now| (now - then).num_seconds().max(0) as f64 / 86_400.0)
                })
                .unwrap_or(0.0);
            (-days / 90.0 * std::f64::consts::LN_2)
                .exp()
                .clamp(0.0, 1.0)
        }
        TemporalState::Future => 0.4,
        TemporalState::Expired | TemporalState::Archived => 0.0,
    }
}

fn contradiction_from_verification(status: VerificationStatus) -> f64 {
    match status {
        VerificationStatus::Conflicting => 1.0,
        VerificationStatus::Outdated => 0.7,
        _ => 0.0,
    }
}

fn retrieval_frequency(count: i64) -> f64 {
    ((count.max(0) as f64 + 1.0).ln() / 101.0_f64.ln()).clamp(0.0, 1.0)
}

impl MemoryScoreSignals {
    /// Signals for an already stored memory.
    pub fn from_memory(memory: &Memory, context: &ScoreContext) -> Self {
        let feedback = feedback_ratio(context.positive_feedback, context.negative_feedback);
        let recurrence = (f64::from(context.recurrence) / 5.0).min(1.0);
        let long_term_usefulness =
            (kind_usefulness(memory.kind) * 0.5 + feedback * 0.3 + recurrence * 0.2)
                .clamp(0.0, 1.0);
        Self {
            novelty: context.novelty.unwrap_or(0.5).clamp(0.0, 1.0),
            goal_relevance: context_relevance(&memory.content, context),
            long_term_usefulness,
            recurrence,
            user_importance: memory.importance.clamp(0.0, 1.0),
            source_reliability: context
                .source_reliability
                .unwrap_or_else(|| verification_reliability(memory.verification))
                .clamp(0.0, 1.0),
            confidence: memory.confidence.clamp(0.0, 1.0),
            temporal_freshness: temporal_freshness(memory, &context.now),
            retrieval_frequency: retrieval_frequency(context.retrieval_count),
            relationship_density: (context.relationship_count.max(0) as f64 / 5.0).min(1.0),
            contradiction_risk: ((context.contradiction_count.max(0) as f64
                + contradiction_from_verification(memory.verification))
                / 3.0)
                .min(1.0),
        }
    }

    /// Signals for a perceived candidate, optionally against its duplicate.
    pub fn from_candidate(
        candidate: &MemoryCandidate,
        attention: &AttentionScore,
        duplicate: Option<&Memory>,
        layer: MemoryLayer,
        context: &ScoreContext,
    ) -> Self {
        let layer_usefulness = match layer {
            MemoryLayer::Semantic => 0.85,
            MemoryLayer::Procedural => 0.9,
            MemoryLayer::Episodic => 0.55,
            MemoryLayer::Working => 0.35,
        };
        let long_term_usefulness = (layer_usefulness * 0.5
            + candidate.source.trust() * 0.2
            + attention.recurrence * 0.15
            + attention.salience * 0.15)
            .clamp(0.0, 1.0);
        let source_reliability = context
            .source_reliability
            .unwrap_or_else(|| candidate.source.trust());
        let confidence = candidate
            .confidence
            .unwrap_or_else(|| (attention.score * 0.6 + 0.2).clamp(0.0, 1.0));
        let temporal_freshness = match (&candidate.valid_from, &candidate.valid_to) {
            (_, Some(to)) if to <= &context.now => 0.0,
            (Some(from), _) if from > &context.now => 0.4,
            _ => 1.0,
        };
        Self {
            novelty: attention.novelty,
            goal_relevance: attention.goal_relevance,
            long_term_usefulness,
            recurrence: attention.recurrence,
            user_importance: candidate
                .importance_hint
                .unwrap_or_else(|| duplicate.map(|memory| memory.importance).unwrap_or(0.5)),
            source_reliability: source_reliability.clamp(0.0, 1.0),
            confidence: confidence.clamp(0.0, 1.0),
            temporal_freshness,
            retrieval_frequency: retrieval_frequency(context.retrieval_count),
            relationship_density: (context.relationship_count.max(0) as f64 / 5.0).min(1.0),
            contradiction_risk: ((context.contradiction_count.max(0) as f64
                + duplicate
                    .map(|memory| contradiction_from_verification(memory.verification))
                    .unwrap_or(0.0))
                / 3.0)
                .min(1.0),
        }
    }
}

/// Weighted result with every signal and contribution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryScoreBreakdown {
    pub score: f64,
    pub signals: MemoryScoreSignals,
    pub weights: MemoryScoreWeights,
    pub contributions: Vec<SignalContribution>,
    /// Strongest contributions first.
    pub reasons: Vec<String>,
}

/// Combine signals with weights. Contradiction risk subtracts.
pub fn score_signals(
    signals: &MemoryScoreSignals,
    weights: &MemoryScoreWeights,
) -> MemoryScoreBreakdown {
    weights.validate().ok();
    let values = [
        ("novelty", signals.novelty, weights.novelty, 1.0),
        (
            "goal_relevance",
            signals.goal_relevance,
            weights.goal_relevance,
            1.0,
        ),
        (
            "long_term_usefulness",
            signals.long_term_usefulness,
            weights.long_term_usefulness,
            1.0,
        ),
        ("recurrence", signals.recurrence, weights.recurrence, 1.0),
        (
            "user_importance",
            signals.user_importance,
            weights.user_importance,
            1.0,
        ),
        (
            "source_reliability",
            signals.source_reliability,
            weights.source_reliability,
            1.0,
        ),
        ("confidence", signals.confidence, weights.confidence, 1.0),
        (
            "temporal_freshness",
            signals.temporal_freshness,
            weights.temporal_freshness,
            1.0,
        ),
        (
            "retrieval_frequency",
            signals.retrieval_frequency,
            weights.retrieval_frequency,
            1.0,
        ),
        (
            "relationship_density",
            signals.relationship_density,
            weights.relationship_density,
            1.0,
        ),
        (
            "contradiction_risk",
            signals.contradiction_risk,
            weights.contradiction_risk,
            -1.0,
        ),
    ];
    let contributions: Vec<SignalContribution> = values
        .iter()
        .map(|(name, value, weight, sign)| {
            let value = unit(*value);
            let contribution = value * weight * sign;
            SignalContribution {
                name: (*name).to_string(),
                value,
                weight: weight * sign,
                contribution,
                reason: format!("{name} {value:.2} x {weight:.2} = {contribution:+.3}"),
            }
        })
        .collect();
    let score = unit(contributions.iter().map(|entry| entry.contribution).sum());
    let mut sorted = contributions.clone();
    sorted.sort_by(|a, b| {
        b.contribution
            .abs()
            .total_cmp(&a.contribution.abs())
            .then_with(|| a.name.cmp(&b.name))
    });
    MemoryScoreBreakdown {
        score,
        signals: *signals,
        weights: *weights,
        contributions,
        reasons: sorted
            .into_iter()
            .take(5)
            .map(|entry| entry.reason)
            .collect(),
    }
}

impl Store {
    /// Persisted score weights, or the default if none were ever written.
    pub fn memory_score_weights(&self) -> Result<MemoryScoreWeights> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM cognitive_settings WHERE key = ?1",
                [SETTINGS_KEY],
                |row| row.get(0),
            )
            .ok();
        match raw {
            Some(raw) => {
                let value: serde_json::Value = serde_json::from_str(&raw)?;
                MemoryScoreWeights::from_json(&value)
            }
            None => Ok(MemoryScoreWeights::default()),
        }
    }

    /// Validate, persist and audit new score weights.
    pub fn set_memory_score_weights(
        &mut self,
        weights: &MemoryScoreWeights,
        actor: &str,
    ) -> Result<()> {
        weights.validate()?;
        let value = serde_json::to_string(weights)?;
        let now = now_rfc3339();
        self.conn.execute(
            "INSERT INTO cognitive_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, \
             updated_at = excluded.updated_at",
            rusqlite::params![SETTINGS_KEY, value, now],
        )?;
        self.append_audit(
            actor,
            "cognitive.weights.update",
            "cognitive_settings",
            Some(SETTINGS_KEY),
            serde_json::json!({ "weights": weights }),
        )?;
        Ok(())
    }

    /// Read one cognitive setting as JSON.
    pub fn cognitive_setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM cognitive_settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .ok();
        raw.map(|raw| serde_json::from_str(&raw).map_err(Into::into))
            .transpose()
    }

    /// Write one cognitive setting as JSON and audit it.
    pub fn set_cognitive_setting(
        &mut self,
        key: &str,
        value: &serde_json::Value,
        actor: &str,
    ) -> Result<()> {
        if key.trim().is_empty() {
            return Err(KhemnoraError::Invalid("setting key is required".into()));
        }
        let raw = serde_json::to_string(value)?;
        let now = now_rfc3339();
        self.conn.execute(
            "INSERT INTO cognitive_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, \
             updated_at = excluded.updated_at",
            rusqlite::params![key, raw, now],
        )?;
        self.append_audit(
            actor,
            "cognitive.setting.update",
            "cognitive_settings",
            Some(key),
            serde_json::json!({ "value": value }),
        )?;
        Ok(())
    }
}

/// Parse a source name used by limits and decisions.
pub fn parse_source(value: &str) -> Result<CandidateSource> {
    CandidateSource::from_str(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::NewMemory;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn retrieval_frequency_cannot_dominate() {
        let weights = MemoryScoreWeights::default();
        let signals = MemoryScoreSignals {
            retrieval_frequency: 1.0,
            confidence: 0.9,
            ..MemoryScoreSignals::default()
        };
        let breakdown = score_signals(&signals, &weights);
        let retrieval = breakdown
            .contributions
            .iter()
            .find(|entry| entry.name == "retrieval_frequency")
            .unwrap();
        let confidence = breakdown
            .contributions
            .iter()
            .find(|entry| entry.name == "confidence")
            .unwrap();
        assert!(retrieval.contribution < confidence.contribution + 0.001);
        assert!(breakdown.score <= 1.0);
    }

    #[test]
    fn contradiction_subtracts_and_is_explained() {
        let weights = MemoryScoreWeights::default();
        let clean = MemoryScoreSignals {
            contradiction_risk: 0.0,
            ..MemoryScoreSignals::default()
        };
        let risky = MemoryScoreSignals {
            contradiction_risk: 1.0,
            ..MemoryScoreSignals::default()
        };
        let a = score_signals(&clean, &weights);
        let b = score_signals(&risky, &weights);
        assert!(b.score < a.score);
        assert!(b
            .contributions
            .iter()
            .any(|entry| { entry.name == "contradiction_risk" && entry.contribution < 0.0 }));
        assert!(!b.reasons.is_empty());
    }

    #[test]
    fn weights_round_trip_and_reject_invalid_values() {
        let mut store = store();
        let loaded = store.memory_score_weights().unwrap();
        assert_eq!(loaded, MemoryScoreWeights::default());
        let mut changed = loaded;
        changed.goal_relevance = 0.5;
        store.set_memory_score_weights(&changed, "user").unwrap();
        assert_eq!(store.memory_score_weights().unwrap(), changed);
        changed.novelty = -1.0;
        assert!(changed.validate().is_err());
        assert!(MemoryScoreWeights::from_json(&serde_json::json!({"goal_relevance":"x"})).is_err());
    }

    #[test]
    fn memory_signals_use_temporal_state_and_feedback() {
        let memory = NewMemory::new(MemoryKind::Semantic, "A fact");
        let mut store = store();
        let memory = store.create_memory(&memory, "user").unwrap();
        let context = ScoreContext {
            retrieval_count: 10,
            positive_feedback: 3,
            relationship_count: 4,
            ..ScoreContext::default()
        };
        let signals = MemoryScoreSignals::from_memory(&memory, &context);
        assert!(signals.retrieval_frequency > 0.0);
        assert!(signals.relationship_density > 0.0);
        assert!(signals.temporal_freshness > 0.0);
        let expired = Memory {
            valid_to: Some("2000-01-01T00:00:00.000Z".to_string()),
            ..memory
        };
        assert_eq!(
            MemoryScoreSignals::from_memory(&expired, &context).temporal_freshness,
            0.0
        );
    }
}

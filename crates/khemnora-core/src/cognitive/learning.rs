//! Bounded, reversible retrieval learning.
//!
//! Learning never retrains an embedding model and never rebuilds the vault.
//! Two bounded aggregates carry the evidence: per `(context, memory)` counts
//! with summed retrieval features, and per-context multipliers over the fixed
//! retrieval signals. Multipliers move only from explicit labels and task
//! outcomes, never from retrieval frequency alone, and every accepted change
//! stores a before/after snapshot that can be reverted.
//!
//! Contexts are `global`, `project:<id>` or `task:<sorted terms>`. A project
//! context only reads and writes its own row, so learning in one project does
//! not silently re-rank another.

use std::collections::BTreeMap;
use std::str::FromStr;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

use super::{terms, MAX_COGNITIVE_PAGE};

pub const ADAPTIVE_SETTINGS_KEY: &str = "adaptive_retrieval";
/// Largest number of context rows kept after pruning.
pub const DEFAULT_MAX_CONTEXTS: u32 = 500;
/// Largest number of co-retrieval pairs kept per context.
pub const MAX_COOCCURRENCE_PAIRS: i64 = 2_000;
/// Memories credited by one feedback event. Extra ids are ignored, not queued.
pub const MAX_LEARNING_UPDATES_PER_FEEDBACK: usize = 16;
/// Retrieval hits whose features are aggregated by one query.
pub const MAX_FEATURE_HITS: usize = 50;
/// Hits paired for co-retrieval by one query.
pub const MAX_COOCCURRENCE_HITS: usize = 10;

/// Names of the retrieval signals a learned multiplier can adjust.
pub const LEARNING_FEATURES: [&str; 11] = [
    "relevance",
    "goal",
    "working",
    "semantic",
    "project",
    "temporal",
    "graph",
    "entity",
    "source",
    "usage",
    "freshness",
];

/// User-controlled adaptive retrieval policy.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdaptiveRetrievalSettings {
    /// When false, learned multipliers are neither applied nor updated.
    pub enabled: bool,
    /// Step size of one label update, in `0.0..=0.5`.
    pub learning_rate: f64,
    /// Multipliers stay within `1.0 +/- max_multiplier_delta`.
    pub max_multiplier_delta: f64,
    /// Positive labels required before multipliers affect ranking.
    pub min_positive: u32,
    /// Negative labels required before multipliers affect ranking.
    pub min_negative: u32,
    /// Daily pull of multipliers back toward the neutral 1.0.
    pub decay_per_day: f64,
    /// Context rows kept; least-used contexts are pruned first.
    pub max_contexts: u32,
    /// Guard fails when adaptive Recall@10 falls below baseline by more.
    pub guard_min_recall_delta: f64,
    /// Guard fails when adaptive MRR falls below baseline by more.
    pub guard_min_mrr_delta: f64,
}

impl Default for AdaptiveRetrievalSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            learning_rate: 0.15,
            max_multiplier_delta: 0.35,
            min_positive: 2,
            min_negative: 2,
            decay_per_day: 0.02,
            max_contexts: DEFAULT_MAX_CONTEXTS,
            guard_min_recall_delta: 0.0,
            guard_min_mrr_delta: -0.02,
        }
    }
}

impl AdaptiveRetrievalSettings {
    pub fn validate(&self) -> Result<()> {
        let bounded = |name: &str, value: f64, max: f64| {
            if !value.is_finite() || value < 0.0 || value > max {
                return Err(KhemnoraError::Invalid(format!(
                    "adaptive retrieval `{name}` must be between 0 and {max}"
                )));
            }
            Ok(())
        };
        bounded("learning_rate", self.learning_rate, 0.5)?;
        bounded("max_multiplier_delta", self.max_multiplier_delta, 0.9)?;
        bounded("decay_per_day", self.decay_per_day, 0.5)?;
        for (name, value) in [
            ("guard_min_recall_delta", self.guard_min_recall_delta),
            ("guard_min_mrr_delta", self.guard_min_mrr_delta),
        ] {
            if !value.is_finite() || !(-1.0..=1.0).contains(&value) {
                return Err(KhemnoraError::Invalid(format!(
                    "adaptive retrieval `{name}` must be between -1 and 1"
                )));
            }
        }
        if self.min_positive == 0 || self.min_negative == 0 {
            return Err(KhemnoraError::Invalid(
                "adaptive retrieval minimum samples must be at least 1".to_string(),
            ));
        }
        if self.min_positive > 100 || self.min_negative > 100 {
            return Err(KhemnoraError::Invalid(
                "adaptive retrieval minimum samples cannot exceed 100".to_string(),
            ));
        }
        if self.max_contexts == 0 || self.max_contexts > 10_000 {
            return Err(KhemnoraError::Invalid(
                "adaptive retrieval max_contexts must be 1..=10000".to_string(),
            ));
        }
        Ok(())
    }
}

/// Stable context key for one project or normalized task.
pub fn retrieval_context_key(project_id: Option<&str>, task_hint: Option<&str>) -> String {
    if let Some(project) = project_id.map(str::trim).filter(|value| !value.is_empty()) {
        return format!("project:{project}");
    }
    let mut tokens: Vec<String> = terms(task_hint.unwrap_or_default());
    tokens.sort();
    tokens.dedup();
    tokens.truncate(8);
    if tokens.is_empty() {
        return "global".to_string();
    }
    let joined = tokens.join("-");
    let joined: String = joined.chars().take(64).collect();
    format!("task:{joined}")
}

/// Evidence of one retrieval, aggregated instead of logged per query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalContextStat {
    pub context_key: String,
    pub memory_id: String,
    pub retrievals: i64,
    pub positive: i64,
    pub negative: i64,
    pub caution: i64,
    pub utility: f64,
    pub last_retrieved_at: Option<String>,
    pub last_labeled_at: Option<String>,
    pub updated_at: String,
}

/// Normalized retrieval signals for one hit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RetrievalFeatureVector {
    pub relevance: f64,
    pub goal: f64,
    pub working: f64,
    pub semantic: f64,
    pub project: f64,
    pub temporal: f64,
    pub graph: f64,
    pub entity: f64,
    pub source: f64,
    pub usage: f64,
    pub freshness: f64,
}

impl Default for RetrievalFeatureVector {
    fn default() -> Self {
        Self {
            relevance: 0.5,
            goal: 0.5,
            working: 0.5,
            semantic: 0.5,
            project: 0.5,
            temporal: 0.5,
            graph: 0.5,
            entity: 0.5,
            source: 0.5,
            usage: 0.5,
            freshness: 0.5,
        }
    }
}

impl RetrievalFeatureVector {
    /// Clamp every feature into `0.0..=1.0` and map onto the fixed names.
    pub fn as_map(&self) -> BTreeMap<String, f64> {
        [
            ("relevance", self.relevance),
            ("goal", self.goal),
            ("working", self.working),
            ("semantic", self.semantic),
            ("project", self.project),
            ("temporal", self.temporal),
            ("graph", self.graph),
            ("entity", self.entity),
            ("source", self.source),
            ("usage", self.usage),
            ("freshness", self.freshness),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), super::unit(value)))
        .collect()
    }
}

/// Learned multipliers for one context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearnedRetrievalWeights {
    pub context_key: String,
    pub multipliers: BTreeMap<String, f64>,
    pub samples: i64,
    pub positive_samples: i64,
    pub negative_samples: i64,
    pub updates: i64,
    pub enabled: bool,
    pub updated_at: String,
}

impl LearnedRetrievalWeights {
    fn neutral(context_key: &str, now: &str) -> Self {
        Self {
            context_key: context_key.to_string(),
            multipliers: LEARNING_FEATURES
                .iter()
                .map(|name| ((*name).to_string(), 1.0))
                .collect(),
            samples: 0,
            positive_samples: 0,
            negative_samples: 0,
            updates: 0,
            enabled: true,
            updated_at: now.to_string(),
        }
    }

    /// Multiplier is exactly 1.0 until both label minimums are met.
    pub fn activation(&self, settings: &AdaptiveRetrievalSettings) -> f64 {
        if !settings.enabled
            || !self.enabled
            || self.positive_samples < i64::from(settings.min_positive)
            || self.negative_samples < i64::from(settings.min_negative)
        {
            return 0.0;
        }
        1.0
    }

    /// Effective multiplier after activation gating.
    pub fn multiplier(&self, feature: &str, settings: &AdaptiveRetrievalSettings) -> f64 {
        let raw = self.multipliers.get(feature).copied().unwrap_or(1.0).clamp(
            1.0 - settings.max_multiplier_delta,
            1.0 + settings.max_multiplier_delta,
        );
        let activation = self.activation(settings);
        1.0 + (raw - 1.0) * activation
    }
}

/// One stored before/after learning change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalLearningHistoryEntry {
    pub id: i64,
    pub context_key: String,
    pub before: Value,
    pub after: Value,
    pub sample_count: i64,
    pub reason: String,
    pub actor: String,
    pub created_at: String,
    pub reverted_at: Option<String>,
}

/// What one label did to learned weights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalLearningUpdate {
    pub context_key: String,
    pub memory_id: String,
    pub signal: LearningSignal,
    pub applied: bool,
    pub history_id: Option<i64>,
    pub reason: String,
    pub before_multipliers: BTreeMap<String, f64>,
    pub after_multipliers: BTreeMap<String, f64>,
}

/// Local health of one learned context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearningHealth {
    pub context_key: String,
    pub activation: f64,
    pub healthy: bool,
    pub reason: String,
    /// Features whose multiplier sits at a clamp.
    pub at_clamp: usize,
    pub max_deviation: f64,
    pub mean_multiplier: f64,
}

/// Result of the representative-query quality guard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LearningGuardReport {
    pub dataset: String,
    pub baseline_recall_at_10: f64,
    pub adaptive_recall_at_10: f64,
    pub baseline_mrr: f64,
    pub adaptive_mrr: f64,
    pub recall_at_10_delta: f64,
    pub mrr_delta: f64,
    pub min_recall_delta: f64,
    pub min_mrr_delta: f64,
    pub passed: bool,
    /// `kept`, `reset_and_disabled` or `reported_only`.
    pub action: String,
    pub contexts_reset: usize,
}

/// Explicit signal from feedback, a task outcome or a correction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LearningSignal {
    Useful,
    Irrelevant,
    Outdated,
    ProcedureSuccess,
    ProcedureFailure,
    Corrected,
    Expanded,
    TaskSuccess,
    TaskFailure,
    Caution,
}

impl LearningSignal {
    pub const ALL: [LearningSignal; 10] = [
        LearningSignal::Useful,
        LearningSignal::Irrelevant,
        LearningSignal::Outdated,
        LearningSignal::ProcedureSuccess,
        LearningSignal::ProcedureFailure,
        LearningSignal::Corrected,
        LearningSignal::Expanded,
        LearningSignal::TaskSuccess,
        LearningSignal::TaskFailure,
        LearningSignal::Caution,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LearningSignal::Useful => "useful",
            LearningSignal::Irrelevant => "irrelevant",
            LearningSignal::Outdated => "outdated",
            LearningSignal::ProcedureSuccess => "procedure_success",
            LearningSignal::ProcedureFailure => "procedure_failure",
            LearningSignal::Corrected => "corrected",
            LearningSignal::Expanded => "expanded",
            LearningSignal::TaskSuccess => "task_success",
            LearningSignal::TaskFailure => "task_failure",
            LearningSignal::Caution => "caution",
        }
    }

    /// Signed strength used by the multiplicative update.
    pub fn label(self) -> f64 {
        match self {
            LearningSignal::Useful | LearningSignal::ProcedureSuccess => 1.0,
            LearningSignal::Irrelevant | LearningSignal::Outdated | LearningSignal::Corrected => {
                -1.0
            }
            LearningSignal::Expanded | LearningSignal::TaskSuccess => 0.5,
            LearningSignal::ProcedureFailure | LearningSignal::TaskFailure => -0.5,
            LearningSignal::Caution => -0.5,
        }
    }

    pub fn is_positive(self) -> bool {
        self.label() > 0.0
    }
}

impl std::fmt::Display for LearningSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LearningSignal {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "useful" | "helpful" => Ok(LearningSignal::Useful),
            "irrelevant" | "not_useful" => Ok(LearningSignal::Irrelevant),
            "outdated" | "stale" => Ok(LearningSignal::Outdated),
            "procedure_success" => Ok(LearningSignal::ProcedureSuccess),
            "procedure_failure" => Ok(LearningSignal::ProcedureFailure),
            "corrected" | "correction" => Ok(LearningSignal::Corrected),
            "expanded" | "expansion" => Ok(LearningSignal::Expanded),
            "task_success" | "success" => Ok(LearningSignal::TaskSuccess),
            "task_failure" | "failure" => Ok(LearningSignal::TaskFailure),
            "caution" => Ok(LearningSignal::Caution),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown learning signal `{other}`"
            ))),
        }
    }
}

fn stat_from_row(row: &Row<'_>) -> rusqlite::Result<RetrievalContextStat> {
    Ok(RetrievalContextStat {
        context_key: row.get(0)?,
        memory_id: row.get(1)?,
        retrievals: row.get(2)?,
        positive: row.get(3)?,
        negative: row.get(4)?,
        caution: row.get(5)?,
        utility: row.get(6)?,
        last_retrieved_at: row.get(7)?,
        last_labeled_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

const STAT_COLUMNS: &str = "context_key, memory_id, retrievals, positive, negative, caution, \
     utility, last_retrieved_at, last_labeled_at, updated_at";

fn weights_from_row(row: &Row<'_>) -> rusqlite::Result<LearnedRetrievalWeights> {
    let raw: String = row.get(1)?;
    let multipliers: BTreeMap<String, f64> = serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(LearnedRetrievalWeights {
        context_key: row.get(0)?,
        multipliers,
        samples: row.get(2)?,
        positive_samples: row.get(3)?,
        negative_samples: row.get(4)?,
        updates: row.get(5)?,
        enabled: row.get::<_, i64>(6)? != 0,
        updated_at: row.get(7)?,
    })
}

const WEIGHTS_COLUMNS: &str =
    "context_key, weights_json, samples, positive_samples, negative_samples, updates, enabled, updated_at";

fn history_from_row(row: &Row<'_>) -> rusqlite::Result<RetrievalLearningHistoryEntry> {
    let parse = |column: usize, raw: String| -> rusqlite::Result<Value> {
        serde_json::from_str(&raw).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                column,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
    };
    Ok(RetrievalLearningHistoryEntry {
        id: row.get(0)?,
        context_key: row.get(1)?,
        before: parse(2, row.get(2)?)?,
        after: parse(3, row.get(3)?)?,
        sample_count: row.get(4)?,
        reason: row.get(5)?,
        actor: row.get(6)?,
        created_at: row.get(7)?,
        reverted_at: row.get(8)?,
    })
}

fn days_since(instant: &str, now: &str) -> f64 {
    let parse = |value: &str| chrono::DateTime::parse_from_rfc3339(value).ok();
    match (parse(instant), parse(now)) {
        (Some(then), Some(now)) => (now - then).num_seconds().max(0) as f64 / 86_400.0,
        _ => 0.0,
    }
}

impl Store {
    pub fn adaptive_retrieval_settings(&self) -> Result<AdaptiveRetrievalSettings> {
        let settings = match self.cognitive_setting(ADAPTIVE_SETTINGS_KEY)? {
            Some(value) => serde_json::from_value(value)
                .map_err(|error| KhemnoraError::Invalid(format!("adaptive_retrieval: {error}")))?,
            None => AdaptiveRetrievalSettings::default(),
        };
        settings.validate()?;
        Ok(settings)
    }

    pub fn set_adaptive_retrieval_settings(
        &mut self,
        settings: &AdaptiveRetrievalSettings,
        actor: &str,
    ) -> Result<()> {
        settings.validate()?;
        self.set_cognitive_setting(
            ADAPTIVE_SETTINGS_KEY,
            &serde_json::to_value(settings)?,
            actor,
        )
    }

    /// Enable or disable learned re-ranking without discarding what was learned.
    pub fn set_adaptive_retrieval_enabled(&mut self, enabled: bool, actor: &str) -> Result<()> {
        let mut settings = self.adaptive_retrieval_settings()?;
        settings.enabled = enabled;
        self.set_adaptive_retrieval_settings(&settings, actor)
    }

    /// Detect local ranking collapse or one-sided feedback for one context.
    pub fn retrieval_learning_health(&self, context_key: &str) -> Result<LearningHealth> {
        let settings = self.adaptive_retrieval_settings()?;
        let weights = self.learned_retrieval_weights(context_key)?;
        let activation = weights.activation(&settings);
        let deviations: Vec<f64> = weights
            .multipliers
            .values()
            .map(|value| value - 1.0)
            .collect();
        let max_deviation = deviations
            .iter()
            .fold(0.0f64, |max, value| max.max(value.abs()));
        let mean_multiplier =
            weights.multipliers.values().sum::<f64>() / weights.multipliers.len().max(1) as f64;
        let clamp = settings.max_multiplier_delta - 1e-9;
        let at_clamp = deviations
            .iter()
            .filter(|value| value.abs() >= clamp)
            .count();
        let all_up = deviations.iter().all(|value| *value >= -1e-9);
        let all_down = deviations.iter().all(|value| *value <= 1e-9);
        let collapse = at_clamp >= 6 && max_deviation > 0.0 && (all_up || all_down);
        let negative_dominance = weights.negative_samples >= 4
            && weights.negative_samples as f64 >= 2.0 * weights.positive_samples.max(1) as f64;
        let (healthy, reason) = if collapse {
            (
                false,
                format!("ranking collapse: {at_clamp} multipliers at a clamp in one direction"),
            )
        } else if negative_dominance && activation > 0.0 {
            (
                false,
                format!(
                    "negative evidence dominates ({} negative vs {} positive)",
                    weights.negative_samples, weights.positive_samples
                ),
            )
        } else {
            (
                true,
                "bounded multipliers and balanced evidence".to_string(),
            )
        };
        Ok(LearningHealth {
            context_key: context_key.to_string(),
            activation,
            healthy,
            reason,
            at_clamp,
            max_deviation,
            mean_multiplier,
        })
    }

    /// Re-run the representative evaluation and fall back to baseline when the
    /// configured quality thresholds regress.
    pub fn run_learning_guard(
        &mut self,
        embedder: &dyn Embedder,
        min_recall_delta: f64,
        min_mrr_delta: f64,
        actor: &str,
    ) -> Result<LearningGuardReport> {
        let dataset = super::evaluation::builtin_evaluation_dataset();
        let comparison = super::evaluation::evaluate_retrieval_learning(&dataset, embedder)?;
        let passed = comparison.recall_at_10_delta + 1e-9 >= min_recall_delta
            && comparison.mrr_delta + 1e-9 >= min_mrr_delta;
        let has_contexts = !self.list_learned_retrieval_weights(1)?.is_empty();
        let (action, contexts_reset) = if passed {
            ("kept", 0)
        } else if has_contexts {
            let reset = self.reset_retrieval_learning(None, actor)?;
            self.set_adaptive_retrieval_enabled(false, actor)?;
            ("reset_and_disabled", reset)
        } else {
            ("reported_only", 0)
        };
        self.append_audit(
            actor,
            "memory.learning.guard",
            "retrieval_learning_weights",
            None,
            serde_json::json!({
                "passed": passed,
                "recall_at_10_delta": comparison.recall_at_10_delta,
                "mrr_delta": comparison.mrr_delta,
                "action": action,
            }),
        )?;
        Ok(LearningGuardReport {
            dataset: comparison.dataset,
            baseline_recall_at_10: comparison.baseline.recall_at_10,
            adaptive_recall_at_10: comparison.adaptive.recall_at_10,
            baseline_mrr: comparison.baseline.mrr,
            adaptive_mrr: comparison.adaptive.mrr,
            recall_at_10_delta: comparison.recall_at_10_delta,
            mrr_delta: comparison.mrr_delta,
            min_recall_delta,
            min_mrr_delta,
            passed,
            action: action.to_string(),
            contexts_reset,
        })
    }

    pub fn learned_retrieval_weights(&self, context_key: &str) -> Result<LearnedRetrievalWeights> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {WEIGHTS_COLUMNS} FROM retrieval_learning_weights WHERE context_key = ?1"
                ),
                [context_key],
                weights_from_row,
            )
            .optional()?
            .unwrap_or_else(|| LearnedRetrievalWeights::neutral(context_key, &now_rfc3339())))
    }

    pub fn list_learned_retrieval_weights(
        &self,
        limit: usize,
    ) -> Result<Vec<LearnedRetrievalWeights>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {WEIGHTS_COLUMNS} FROM retrieval_learning_weights \
             ORDER BY updated_at DESC, context_key LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit.min(MAX_COGNITIVE_PAGE) as i64], weights_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Aggregate one retrieval. Retrieval alone changes counts and features,
    /// never a multiplier or a utility estimate.
    pub fn record_retrieval_features(
        &mut self,
        context_key: &str,
        memory_id: &str,
        features: &RetrievalFeatureVector,
        co_retrieved: &[String],
        now: &str,
    ) -> Result<()> {
        record_retrieval_features(
            &self.conn,
            context_key,
            memory_id,
            features,
            co_retrieved,
            now,
        )
    }

    /// Aggregate stats for one memory, strongest context first.
    pub fn retrieval_context_stats(&self, memory_id: &str) -> Result<Vec<RetrievalContextStat>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {STAT_COLUMNS} FROM retrieval_context_stats WHERE memory_id = ?1 \
             ORDER BY utility DESC, retrievals DESC, context_key LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![memory_id, MAX_COGNITIVE_PAGE as i64], stat_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Record one label against a memory and update the context multipliers.
    pub fn apply_retrieval_learning(
        &mut self,
        memory_id: &str,
        signal: LearningSignal,
        context_key: &str,
        actor: &str,
    ) -> Result<RetrievalLearningUpdate> {
        if self.get_memory(memory_id)?.is_none() {
            return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
        }
        let settings = self.adaptive_retrieval_settings()?;
        let mut before = self.learned_retrieval_weights(context_key)?;
        if !settings.enabled {
            return Ok(RetrievalLearningUpdate {
                context_key: context_key.to_string(),
                memory_id: memory_id.to_string(),
                signal,
                applied: false,
                history_id: None,
                reason: "adaptive retrieval is disabled".to_string(),
                before_multipliers: before.multipliers.clone(),
                after_multipliers: before.multipliers,
            });
        }

        let stats: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT retrievals, feature_sums_json FROM retrieval_context_stats \
                 WHERE context_key = ?1 AND memory_id = ?2",
                params![context_key, memory_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((retrievals, _)) = stats else {
            return Ok(RetrievalLearningUpdate {
                context_key: context_key.to_string(),
                memory_id: memory_id.to_string(),
                signal,
                applied: false,
                history_id: None,
                reason: "no retrieval evidence in this context".to_string(),
                before_multipliers: before.multipliers.clone(),
                after_multipliers: before.multipliers,
            });
        };
        if retrievals <= 0 {
            return Ok(RetrievalLearningUpdate {
                context_key: context_key.to_string(),
                memory_id: memory_id.to_string(),
                signal,
                applied: false,
                history_id: None,
                reason: "no retrieval evidence in this context".to_string(),
                before_multipliers: before.multipliers.clone(),
                after_multipliers: before.multipliers,
            });
        }

        // Pairwise ranking evidence: average features of memories that earned
        // positive labels against those that earned negative or caution labels
        // in this context. A single-sided history cannot move a multiplier, so
        // repeated retrieval alone still changes nothing.
        let mut positive_sum: BTreeMap<String, f64> = BTreeMap::new();
        let mut negative_sum: BTreeMap<String, f64> = BTreeMap::new();
        let mut positive_weight = 0.0f64;
        let mut negative_weight = 0.0f64;
        {
            let mut stmt = self.conn.prepare(
                "SELECT feature_sums_json, retrievals, positive, negative, caution \
                 FROM retrieval_context_stats WHERE context_key = ?1 \
                   AND (positive > 0 OR negative > 0 OR caution > 0) \
                 ORDER BY memory_id LIMIT 500",
            )?;
            let rows = stmt.query_map([context_key], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (sums, retrievals, positive, negative, caution) = row?;
                if retrievals <= 0 {
                    continue;
                }
                let sums: BTreeMap<String, f64> = serde_json::from_str(&sums).unwrap_or_default();
                let positive_count = positive as f64;
                let negative_count = negative as f64 + caution as f64 * 0.5;
                for name in LEARNING_FEATURES {
                    let average = sums.get(name).copied().unwrap_or(0.0) / retrievals as f64;
                    let average = super::unit(average);
                    if positive_count > 0.0 {
                        *positive_sum.entry(name.to_string()).or_insert(0.0) +=
                            average * positive_count;
                    }
                    if negative_count > 0.0 {
                        *negative_sum.entry(name.to_string()).or_insert(0.0) +=
                            average * negative_count;
                    }
                }
                positive_weight += positive_count;
                negative_weight += negative_count;
            }
        }
        let paired = positive_weight > 0.0 && negative_weight > 0.0;
        let before_snapshot = before.clone();
        if paired {
            for name in LEARNING_FEATURES {
                let positive = positive_sum.get(name).copied().unwrap_or(0.0) / positive_weight;
                let negative = negative_sum.get(name).copied().unwrap_or(0.0) / negative_weight;
                let difference = (positive - negative).clamp(-1.0, 1.0);
                if difference.abs() < 1e-9 {
                    continue;
                }
                let old = before.multipliers.get(name).copied().unwrap_or(1.0);
                let raw = old * (settings.learning_rate * difference * 2.0).exp();
                let new = raw.clamp(
                    1.0 - settings.max_multiplier_delta,
                    1.0 + settings.max_multiplier_delta,
                );
                before.multipliers.insert(name.to_string(), new);
            }
        }
        before.samples += 1;
        if signal.is_positive() {
            before.positive_samples += 1;
        } else {
            before.negative_samples += 1;
        }
        before.updates += 1;
        before.updated_at = now_rfc3339();
        self.write_learned_weights(&before)?;
        let history_id = self.insert_learning_history(
            context_key,
            &before_snapshot,
            &before,
            retrievals,
            &format!(
                "{} label; pairwise evidence from {positive_weight:.0} positive and \
                 {negative_weight:.0} negative memory label(s)",
                signal.as_str()
            ),
            actor,
        )?;
        let health = self.retrieval_learning_health(context_key)?;
        let mut reason = format!("multipliers updated from {} label", signal.as_str());
        if !health.healthy && before.enabled {
            let mut disabled = before.clone();
            disabled.enabled = false;
            disabled.updated_at = now_rfc3339();
            self.write_learned_weights(&disabled)?;
            self.insert_learning_history(
                context_key,
                &before,
                &disabled,
                retrievals,
                &format!("automatic fallback: {}", health.reason),
                actor,
            )?;
            reason.push_str(&format!("; auto-disabled: {}", health.reason));
        }
        self.prune_learning_contexts(settings.max_contexts)?;
        self.append_audit(
            actor,
            "memory.learning.apply",
            "retrieval_learning_weights",
            Some(context_key),
            serde_json::json!({
                "memory_id": memory_id,
                "signal": signal.as_str(),
                "history_id": history_id,
            }),
        )?;
        Ok(RetrievalLearningUpdate {
            context_key: context_key.to_string(),
            memory_id: memory_id.to_string(),
            signal,
            applied: true,
            history_id: Some(history_id),
            reason,
            before_multipliers: before_snapshot.multipliers,
            after_multipliers: before.multipliers,
        })
    }

    /// Record a positive, negative or caution label on a memory/context pair.
    ///
    /// This is the aggregate evidence the learner reads. It does not change
    /// knowledge confidence or verification.
    pub fn record_retrieval_label(
        &mut self,
        memory_id: &str,
        signal: LearningSignal,
        context_key: &str,
        now: &str,
    ) -> Result<()> {
        let (positive, negative, caution) = if signal.is_positive() {
            (1, 0, 0)
        } else if signal == LearningSignal::Caution {
            (0, 0, 1)
        } else {
            (0, 1, 0)
        };
        let initial_utility =
            (i64::from(positive) as f64 + 1.0) / (i64::from(positive + negative) as f64 + 2.0);
        self.conn.execute(
            "INSERT INTO retrieval_context_stats \
             (context_key, memory_id, positive, negative, caution, utility, last_labeled_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7) \
             ON CONFLICT(context_key, memory_id) DO UPDATE SET \
               positive = retrieval_context_stats.positive + excluded.positive, \
               negative = retrieval_context_stats.negative + excluded.negative, \
               caution = retrieval_context_stats.caution + excluded.caution, \
               utility = ((retrieval_context_stats.positive + excluded.positive) + 1.0) / \
                         ((retrieval_context_stats.positive + excluded.positive) + \
                          (retrieval_context_stats.negative + excluded.negative) + 2.0), \
               last_labeled_at = excluded.last_labeled_at, \
               updated_at = excluded.updated_at",
            params![context_key, memory_id, positive, negative, caution, initial_utility, now],
        )?;
        Ok(())
    }

    pub fn retrieval_learning_history(
        &self,
        context_key: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RetrievalLearningHistoryEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, context_key, before_json, after_json, sample_count, reason, actor, \
             created_at, reverted_at FROM retrieval_learning_history \
             WHERE (?1 IS NULL OR context_key = ?1) ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![context_key, limit.min(MAX_COGNITIVE_PAGE) as i64],
            history_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Restore the snapshot before one history entry, if nothing changed since.
    pub fn revert_retrieval_learning(
        &mut self,
        history_id: i64,
        actor: &str,
    ) -> Result<LearnedRetrievalWeights> {
        let entry: (String, String, String, Option<String>) = self
            .conn
            .query_row(
                "SELECT context_key, before_json, after_json, reverted_at \
                 FROM retrieval_learning_history WHERE id = ?1",
                [history_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(|_| KhemnoraError::NotFound(format!("learning history {history_id}")))?;
        if entry.3.is_some() {
            return Err(KhemnoraError::Conflict(format!(
                "learning history {history_id} was already reverted"
            )));
        }
        let before: LearnedRetrievalWeights = serde_json::from_str(&entry.1)?;
        let after: LearnedRetrievalWeights = serde_json::from_str(&entry.2)?;
        let current = self.learned_retrieval_weights(&entry.0)?;
        if current.multipliers != after.multipliers
            || current.samples != after.samples
            || current.updates != after.updates
        {
            return Err(KhemnoraError::Conflict(format!(
                "context {} changed after history {history_id}; revert the newer change first",
                entry.0
            )));
        }
        let mut restore = before;
        restore.context_key = entry.0.clone();
        restore.updated_at = now_rfc3339();
        self.write_learned_weights(&restore)?;
        self.conn.execute(
            "UPDATE retrieval_learning_history SET reverted_at = ?1 WHERE id = ?2",
            params![restore.updated_at, history_id],
        )?;
        self.append_audit(
            actor,
            "memory.learning.revert",
            "retrieval_learning_weights",
            Some(&entry.0),
            serde_json::json!({ "history_id": history_id }),
        )?;
        Ok(restore)
    }

    /// Reset one context or every learned context to neutral multipliers.
    ///
    /// The before snapshot is kept in history, so a reset is itself reversible.
    pub fn reset_retrieval_learning(
        &mut self,
        context_key: Option<&str>,
        actor: &str,
    ) -> Result<usize> {
        let contexts: Vec<String> = match context_key {
            Some(key) => vec![key.to_string()],
            None => self
                .list_learned_retrieval_weights(MAX_COGNITIVE_PAGE)?
                .into_iter()
                .map(|weights| weights.context_key)
                .collect(),
        };
        let now = now_rfc3339();
        let mut reset = 0usize;
        for context in contexts {
            let before = self.learned_retrieval_weights(&context)?;
            if before
                .multipliers
                .values()
                .all(|value| (*value - 1.0).abs() < 1e-9)
                && before.samples == 0
            {
                continue;
            }
            let mut neutral = LearnedRetrievalWeights::neutral(&context, &now);
            neutral.enabled = before.enabled;
            neutral.updated_at = now.clone();
            self.write_learned_weights(&neutral)?;
            self.insert_learning_history(
                &context,
                &before,
                &neutral,
                before.samples,
                "reset to neutral multipliers",
                actor,
            )?;
            reset += 1;
        }
        self.append_audit(
            actor,
            "memory.learning.reset",
            "retrieval_learning_weights",
            context_key,
            serde_json::json!({ "contexts_reset": reset }),
        )?;
        Ok(reset)
    }

    /// Pull multipliers toward neutral after idle days. Bounded by the stored
    /// context count and driven by the configured decay rate.
    pub fn decay_retrieval_learning(&mut self, actor: &str) -> Result<usize> {
        let settings = self.adaptive_retrieval_settings()?;
        if settings.decay_per_day <= 0.0 {
            return Ok(0);
        }
        let now = now_rfc3339();
        let contexts = self.list_learned_retrieval_weights(settings.max_contexts as usize)?;
        let mut decayed = 0usize;
        for mut weights in contexts {
            let days = days_since(&weights.updated_at, &now);
            if days < 1.0 {
                continue;
            }
            let before = weights.clone();
            let factor = (-settings.decay_per_day * days).exp();
            let mut changed = false;
            for value in weights.multipliers.values_mut() {
                let next = 1.0 + (*value - 1.0) * factor;
                if (next - *value).abs() > 1e-6 {
                    *value = next;
                    changed = true;
                }
            }
            if !changed {
                continue;
            }
            weights.updated_at = now.clone();
            self.write_learned_weights(&weights)?;
            self.insert_learning_history(
                &weights.context_key,
                &before,
                &weights,
                weights.samples,
                "time decay toward neutral multipliers",
                actor,
            )?;
            decayed += 1;
        }
        Ok(decayed)
    }

    /// Bounded "retrieved together" pairs for insights.
    pub fn retrieval_cooccurrence(
        &self,
        context_key: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Value>> {
        let mut stmt = self.conn.prepare(
            "SELECT context_key, memory_a, memory_b, count, last_at FROM retrieval_cooccurrence \
             WHERE (?1 IS NULL OR context_key = ?1) \
             ORDER BY count DESC, last_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![context_key, limit.min(MAX_COGNITIVE_PAGE) as i64],
            |row| {
                Ok(serde_json::json!({
                    "context_key": row.get::<_, String>(0)?,
                    "memory_a": row.get::<_, String>(1)?,
                    "memory_b": row.get::<_, String>(2)?,
                    "count": row.get::<_, i64>(3)?,
                    "last_at": row.get::<_, String>(4)?,
                }))
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn write_learned_weights(&self, weights: &LearnedRetrievalWeights) -> Result<()> {
        self.conn.execute(
            "INSERT INTO retrieval_learning_weights \
             (context_key, weights_json, samples, positive_samples, negative_samples, updates, \
              enabled, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(context_key) DO UPDATE SET \
               weights_json = excluded.weights_json, samples = excluded.samples, \
               positive_samples = excluded.positive_samples, \
               negative_samples = excluded.negative_samples, updates = excluded.updates, \
               enabled = excluded.enabled, updated_at = excluded.updated_at",
            params![
                weights.context_key,
                serde_json::to_string(&weights.multipliers)?,
                weights.samples,
                weights.positive_samples,
                weights.negative_samples,
                weights.updates,
                i64::from(weights.enabled),
                weights.updated_at,
            ],
        )?;
        Ok(())
    }

    fn insert_learning_history(
        &self,
        context_key: &str,
        before: &LearnedRetrievalWeights,
        after: &LearnedRetrievalWeights,
        sample_count: i64,
        reason: &str,
        actor: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO retrieval_learning_history \
             (context_key, before_json, after_json, sample_count, reason, actor, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                context_key,
                serde_json::to_string(before)?,
                serde_json::to_string(after)?,
                sample_count,
                reason,
                actor,
                now_rfc3339(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    fn prune_learning_contexts(&self, max_contexts: u32) -> Result<()> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM retrieval_learning_weights WHERE context_key != 'global'",
            [],
            |row| row.get(0),
        )?;
        let excess = count - i64::from(max_contexts);
        if excess > 0 {
            self.conn.execute(
                "DELETE FROM retrieval_learning_weights WHERE context_key IN \
                 (SELECT context_key FROM retrieval_learning_weights WHERE context_key != 'global' \
                  ORDER BY samples ASC, updated_at ASC LIMIT ?1)",
                [excess],
            )?;
        }
        Ok(())
    }
}

/// Connection-scoped form of [`Store::record_retrieval_features`], so a
/// caller recording several hits can run them in one transaction.
pub(crate) fn record_retrieval_features(
    conn: &rusqlite::Connection,
    context_key: &str,
    memory_id: &str,
    features: &RetrievalFeatureVector,
    co_retrieved: &[String],
    now: &str,
) -> Result<()> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT feature_sums_json FROM retrieval_context_stats \
             WHERE context_key = ?1 AND memory_id = ?2",
            params![context_key, memory_id],
            |row| row.get(0),
        )
        .optional()?;
    let mut sums: BTreeMap<String, f64> = existing
        .as_deref()
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    for (name, value) in features.as_map() {
        *sums.entry(name).or_insert(0.0) += value;
    }
    let sums = serde_json::to_string(&sums)?;
    // The statement cache keeps the SQL text parsed across the hundreds of
    // writes one retrieval performs.
    conn.prepare_cached(
        "INSERT INTO retrieval_context_stats \
         (context_key, memory_id, retrievals, feature_sums_json, last_retrieved_at, updated_at) \
         VALUES (?1, ?2, 1, ?3, ?4, ?4) \
         ON CONFLICT(context_key, memory_id) DO UPDATE SET \
           retrievals = retrieval_context_stats.retrievals + 1, \
           feature_sums_json = excluded.feature_sums_json, \
           last_retrieved_at = excluded.last_retrieved_at, \
           updated_at = excluded.updated_at",
    )?
    .execute(params![context_key, memory_id, sums, now])?;

    let mut ids: Vec<String> = co_retrieved.to_vec();
    ids.push(memory_id.to_string());
    ids.retain(|id| !id.trim().is_empty());
    ids.sort();
    ids.dedup();
    ids.truncate(MAX_COOCCURRENCE_HITS);
    for i in 0..ids.len() {
        for j in (i + 1)..ids.len() {
            let (a, b) = if ids[i] < ids[j] {
                (&ids[i], &ids[j])
            } else {
                (&ids[j], &ids[i])
            };
            conn.prepare_cached(
                "INSERT INTO retrieval_cooccurrence (context_key, memory_a, memory_b, count, last_at) \
                 VALUES (?1, ?2, ?3, 1, ?4) \
                 ON CONFLICT(context_key, memory_a, memory_b) DO UPDATE SET \
                   count = retrieval_cooccurrence.count + 1, last_at = excluded.last_at",
            )?
            .execute(params![context_key, a, b, now])?;
        }
    }
    conn.prepare_cached(
        "DELETE FROM retrieval_cooccurrence WHERE context_key = ?1 AND rowid NOT IN \
         (SELECT rowid FROM retrieval_cooccurrence WHERE context_key = ?1 \
          ORDER BY count DESC, last_at DESC LIMIT ?2)",
    )?
    .execute(params![context_key, MAX_COOCCURRENCE_PAIRS])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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

    fn features(relevance: f64, usage: f64) -> RetrievalFeatureVector {
        RetrievalFeatureVector {
            relevance,
            usage,
            ..RetrievalFeatureVector::default()
        }
    }

    #[test]
    fn context_keys_are_stable_and_project_scoped() {
        assert_eq!(
            retrieval_context_key(None, Some("Fix Rust Bug")),
            retrieval_context_key(None, Some("bug rust fix"))
        );
        assert_eq!(
            retrieval_context_key(Some("p1"), Some("anything")),
            "project:p1"
        );
        assert_eq!(retrieval_context_key(None, None), "global");
        assert_eq!(
            retrieval_context_key(None, Some("ความจำ ภาษาไทย")),
            retrieval_context_key(None, Some("ภาษาไทย ความจำ"))
        );
    }

    #[test]
    fn repeated_retrieval_never_moves_multipliers() {
        let mut store = store();
        let id = memory(&mut store, "Rust ownership prevents data races");
        let now = now_rfc3339();
        for _ in 0..20 {
            store
                .record_retrieval_features("global", &id, &features(0.9, 0.8), &[], &now)
                .unwrap();
        }
        let weights = store.learned_retrieval_weights("global").unwrap();
        assert!(weights
            .multipliers
            .values()
            .all(|value| (*value - 1.0).abs() < 1e-9));
        assert_eq!(weights.samples, 0);
        let stats = store.retrieval_context_stats(&id).unwrap();
        assert_eq!(stats[0].retrievals, 20);
    }

    #[test]
    fn labels_move_weights_only_after_the_activation_minimum() {
        let mut store = store();
        let good = memory(&mut store, "Useful fact");
        let bad = memory(&mut store, "Noisy fact");
        let now = now_rfc3339();
        store
            .record_retrieval_features("global", &good, &features(1.0, 1.0), &[], &now)
            .unwrap();
        store
            .record_retrieval_features("global", &bad, &features(0.0, 0.0), &[], &now)
            .unwrap();
        let mut settings = store.adaptive_retrieval_settings().unwrap();
        settings.min_positive = 2;
        settings.min_negative = 1;
        store
            .set_adaptive_retrieval_settings(&settings, "user")
            .unwrap();

        store
            .record_retrieval_label(&good, LearningSignal::Useful, "global", &now)
            .unwrap();
        store
            .apply_retrieval_learning(&good, LearningSignal::Useful, "global", "agent")
            .unwrap();
        let weights = store.learned_retrieval_weights("global").unwrap();
        assert_eq!(weights.activation(&settings), 0.0);
        assert_eq!(weights.multiplier("relevance", &settings), 1.0);

        store
            .record_retrieval_label(&good, LearningSignal::Useful, "global", &now)
            .unwrap();
        store
            .record_retrieval_label(&bad, LearningSignal::Irrelevant, "global", &now)
            .unwrap();
        for (id, signal) in [
            (good.as_str(), LearningSignal::Useful),
            (bad.as_str(), LearningSignal::Irrelevant),
        ] {
            store
                .apply_retrieval_learning(id, signal, "global", "agent")
                .unwrap();
        }
        let weights = store.learned_retrieval_weights("global").unwrap();
        assert_eq!(weights.activation(&settings), 1.0);
        assert!(weights.multiplier("relevance", &settings) > 1.0);
        assert!(weights
            .multipliers
            .values()
            .all(|value| *value <= 1.0 + settings.max_multiplier_delta + 1e-9));
    }

    #[test]
    fn updates_are_reversible_and_resettable() {
        let mut store = store();
        let good = memory(&mut store, "Fact");
        let bad = memory(&mut store, "Other fact");
        let now = now_rfc3339();
        store
            .record_retrieval_features("project:p", &good, &features(1.0, 1.0), &[], &now)
            .unwrap();
        store
            .record_retrieval_features("project:p", &bad, &features(0.0, 0.0), &[], &now)
            .unwrap();
        store
            .record_retrieval_label(&good, LearningSignal::Useful, "project:p", &now)
            .unwrap();
        store
            .record_retrieval_label(&bad, LearningSignal::Irrelevant, "project:p", &now)
            .unwrap();
        let update = store
            .apply_retrieval_learning(&good, LearningSignal::Useful, "project:p", "agent")
            .unwrap();
        assert!(update.applied);
        let learned = store.learned_retrieval_weights("project:p").unwrap();
        assert!(learned.multipliers["relevance"] > 1.0);
        assert!(learned.multipliers["usage"] > 1.0);

        let restored = store
            .revert_retrieval_learning(update.history_id.unwrap(), "user")
            .unwrap();
        assert_eq!(restored.multipliers["relevance"], 1.0);
        assert!(store
            .revert_retrieval_learning(update.history_id.unwrap(), "user")
            .is_err());

        store
            .apply_retrieval_learning(&good, LearningSignal::Useful, "project:p", "agent")
            .unwrap();
        assert_eq!(
            store
                .reset_retrieval_learning(Some("project:p"), "user")
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .learned_retrieval_weights("project:p")
                .unwrap()
                .multipliers["relevance"],
            1.0
        );
    }

    #[test]
    fn contexts_are_isolated_and_disabling_stops_updates() {
        let mut store = store();
        let good = memory(&mut store, "Fact");
        let bad = memory(&mut store, "Noise");
        let now = now_rfc3339();
        for context in ["project:a", "project:b"] {
            store
                .record_retrieval_features(context, &good, &features(1.0, 1.0), &[], &now)
                .unwrap();
            store
                .record_retrieval_features(context, &bad, &features(0.0, 0.0), &[], &now)
                .unwrap();
        }
        store
            .record_retrieval_label(&good, LearningSignal::Useful, "project:a", &now)
            .unwrap();
        store
            .record_retrieval_label(&bad, LearningSignal::Irrelevant, "project:a", &now)
            .unwrap();
        store
            .apply_retrieval_learning(&good, LearningSignal::Useful, "project:a", "agent")
            .unwrap();
        assert!(
            store
                .learned_retrieval_weights("project:a")
                .unwrap()
                .multipliers["relevance"]
                > 1.0
        );
        assert_eq!(
            store
                .learned_retrieval_weights("project:b")
                .unwrap()
                .multipliers["relevance"],
            1.0
        );

        store.set_adaptive_retrieval_enabled(false, "user").unwrap();
        let update = store
            .apply_retrieval_learning(&good, LearningSignal::Useful, "project:a", "agent")
            .unwrap();
        assert!(!update.applied);
        assert!(update.reason.contains("disabled"));
    }

    #[test]
    fn cooccurrence_is_canonical_and_bounded() {
        let mut store = store();
        let a = memory(&mut store, "A");
        let b = memory(&mut store, "B");
        let now = now_rfc3339();
        store
            .record_retrieval_features(
                "global",
                &a,
                &features(0.5, 0.5),
                std::slice::from_ref(&b),
                &now,
            )
            .unwrap();
        store
            .record_retrieval_features(
                "global",
                &a,
                &features(0.5, 0.5),
                std::slice::from_ref(&b),
                &now,
            )
            .unwrap();
        let pairs = store.retrieval_cooccurrence(Some("global"), 10).unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0]["count"], 2);
        assert!(pairs[0]["memory_a"].as_str().unwrap() < pairs[0]["memory_b"].as_str().unwrap());
    }

    #[test]
    fn health_detects_collapse_and_guard_falls_back_on_regression() {
        use crate::embedding::HashingEmbedder;

        let mut store = store();
        let id = memory(&mut store, "Fact");
        let now = now_rfc3339();
        store
            .record_retrieval_features("global", &id, &features(1.0, 1.0), &[], &now)
            .unwrap();
        store
            .apply_retrieval_learning(&id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        let mut collapsed = store.learned_retrieval_weights("global").unwrap();
        for value in collapsed.multipliers.values_mut() {
            *value = 1.35;
        }
        collapsed.samples = 10;
        collapsed.positive_samples = 2;
        collapsed.negative_samples = 2;
        collapsed.updates = 10;
        store.write_learned_weights(&collapsed).unwrap();
        let health = store.retrieval_learning_health("global").unwrap();
        assert!(!health.healthy);
        assert!(health.reason.contains("collapse"), "{}", health.reason);
        assert!(health.at_clamp >= 6);

        // A guard run measures honestly and keeps a non-regressing learner.
        let kept = store
            .run_learning_guard(&HashingEmbedder::default(), 0.0, -0.02, "user")
            .unwrap();
        assert!(kept.passed, "{kept:?}");
        assert_eq!(kept.action, "kept");

        // An impossible threshold forces the documented fallback.
        let failed = store
            .run_learning_guard(&HashingEmbedder::default(), 1.0, 1.0, "user")
            .unwrap();
        assert!(!failed.passed);
        assert_eq!(failed.action, "reset_and_disabled");
        assert!(!store.adaptive_retrieval_settings().unwrap().enabled);
        assert_eq!(
            store
                .learned_retrieval_weights("global")
                .unwrap()
                .multipliers["relevance"],
            1.0
        );
    }

    #[test]
    fn collapsed_context_is_automatically_disabled() {
        let mut store = store();
        let good = memory(&mut store, "Good");
        let bad = memory(&mut store, "Bad");
        let now = now_rfc3339();
        for id in [&good, &bad] {
            store
                .record_retrieval_features("global", id, &features(0.5, 0.5), &[], &now)
                .unwrap();
        }
        store
            .record_retrieval_label(&good, LearningSignal::Useful, "global", &now)
            .unwrap();
        store
            .record_retrieval_label(&bad, LearningSignal::Irrelevant, "global", &now)
            .unwrap();
        let mut collapsed = store.learned_retrieval_weights("global").unwrap();
        for value in collapsed.multipliers.values_mut() {
            *value = 1.35;
        }
        collapsed.samples = 10;
        collapsed.positive_samples = 2;
        collapsed.negative_samples = 2;
        collapsed.updates = 10;
        store.write_learned_weights(&collapsed).unwrap();

        let update = store
            .apply_retrieval_learning(&good, LearningSignal::Useful, "global", "agent")
            .unwrap();
        assert!(update.reason.contains("auto-disabled"), "{}", update.reason);
        let weights = store.learned_retrieval_weights("global").unwrap();
        assert!(!weights.enabled);
        assert_eq!(
            weights.multiplier("relevance", &store.adaptive_retrieval_settings().unwrap()),
            1.0
        );
    }
}

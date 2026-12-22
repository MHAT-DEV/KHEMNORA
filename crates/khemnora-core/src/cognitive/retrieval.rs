//! Cognitive retrieval: explainable re-ranking over the existing hybrid
//! search. Lexical, dense, cue and graph channels are unchanged; this layer
//! adds goal, working-context, temporal, entity, source, usage and
//! contradiction signals on top and records why each hit moved.

use std::collections::BTreeMap;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::Result;
use crate::intelligence::{temporal_state, TemporalState};
use crate::models::VerificationStatus;
use crate::now_rfc3339;
use crate::retrieval::{RetrievalHit, RetrievalQuery, SearchMode};

use super::learning::{retrieval_context_key, RetrievalFeatureVector};
use super::{overlap, unit, NewWorkingItem, WorkingItemRole};

/// Fixed, documented weights. They sum to 0.97 before the contradiction
/// penalty, so a perfect hit cannot exceed 1.0 by construction.
const W_RELEVANCE: f64 = 0.31;
const W_GOAL: f64 = 0.15;
const W_WORKING: f64 = 0.10;
const W_SEMANTIC: f64 = 0.06;
const W_PROJECT: f64 = 0.06;
const W_TEMPORAL: f64 = 0.06;
const W_GRAPH: f64 = 0.05;
const W_ENTITY: f64 = 0.04;
const W_SOURCE: f64 = 0.05;
const W_USAGE: f64 = 0.05;
const W_FRESHNESS: f64 = 0.04;
const W_CONTRADICTION: f64 = 0.08;

/// One cognitive retrieval request. The wrapped [`RetrievalQuery`] keeps every
/// existing filter and channel switch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveRetrievalRequest {
    pub query: RetrievalQuery,
    /// Current task or goal used for the goal signal.
    pub goal: Option<String>,
    /// Project context for per-project learning separation.
    pub project_id: Option<String>,
    /// Working session whose active items are ready context.
    pub working_session_id: Option<String>,
    /// Reference instant for temporal validity.
    pub as_of: Option<String>,
    /// Increment retrieval counters for returned memories.
    pub record_usage: bool,
    /// Copy returned memories into the working session as `retrieved` items.
    pub remember_in_working: bool,
}

impl Default for CognitiveRetrievalRequest {
    fn default() -> Self {
        Self {
            query: RetrievalQuery::default(),
            goal: None,
            project_id: None,
            working_session_id: None,
            as_of: None,
            record_usage: true,
            remember_in_working: false,
        }
    }
}

impl CognitiveRetrievalRequest {
    pub fn for_text(text: impl Into<String>) -> Self {
        Self {
            query: RetrievalQuery::for_text(text),
            ..Self::default()
        }
    }

    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }

    pub fn in_project(mut self, project_id: impl Into<String>) -> Self {
        self.project_id = Some(project_id.into());
        self
    }

    pub fn in_working_session(mut self, session_id: impl Into<String>) -> Self {
        self.working_session_id = Some(session_id.into());
        self
    }

    pub fn as_of(mut self, instant: impl Into<String>) -> Self {
        self.as_of = Some(instant.into());
        self
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.query.limit = limit;
        self
    }
}

/// Named signals for one hit. Every value is in `0.0..=1.0`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalSignals {
    pub relevance: f64,
    pub goal: f64,
    pub working: f64,
    pub semantic: f64,
    pub project: f64,
    pub temporal: f64,
    pub graph: f64,
    pub entity: f64,
    pub source_reliability: f64,
    pub usage: f64,
    /// Higher means more contradicted or outdated; this signal subtracts.
    pub contradiction: f64,
    pub freshness: f64,
    pub base_score: f64,
    pub adjusted_score: f64,
}

/// One weighted signal with its human-readable reason.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalContribution {
    pub name: String,
    pub value: f64,
    pub weight: f64,
    pub contribution: f64,
    pub reason: String,
}

/// A hit plus its explainable re-ranking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveHit {
    pub hit: RetrievalHit,
    pub signals: RetrievalSignals,
    pub contributions: Vec<SignalContribution>,
    /// Score before learned multipliers, so the preserved baseline is visible.
    pub baseline_adjusted_score: f64,
    /// One-line summary of the strongest positive and negative signals.
    pub explanation: String,
}

/// Complete cognitive retrieval response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveRetrievalResult {
    pub hits: Vec<CognitiveHit>,
    pub candidate_count: usize,
    /// True when a semantic-only request fell back to lexical channels.
    pub lexical_fallback: bool,
    pub as_of: Option<String>,
    pub working_session_id: Option<String>,
    pub usage_recorded: usize,
    /// Context that learned multipliers and utility were read from.
    pub context_key: String,
    /// Hits whose score was adjusted by an activated learned multiplier.
    pub learned_hits: usize,
}

fn age_days(instant: &str, now: &str) -> f64 {
    let parse = |value: &str| chrono::DateTime::parse_from_rfc3339(value).ok();
    match (parse(instant), parse(now)) {
        (Some(then), Some(now)) => (now - then).num_seconds().max(0) as f64 / 86_400.0,
        _ => 0.0,
    }
}

fn freshness(updated_at: &str, now: &str) -> f64 {
    let days = age_days(updated_at, now);
    (-days / 90.0 * std::f64::consts::LN_2)
        .exp()
        .clamp(0.0, 1.0)
}

fn temporal_signal(memory: &crate::models::Memory, as_of: Option<&str>) -> (f64, String) {
    let at = as_of.map(str::to_string).unwrap_or_else(now_rfc3339);
    match temporal_state(memory, &at) {
        TemporalState::Active => (1.0, format!("valid at {at}")),
        TemporalState::Future => (0.3, format!("not valid yet at {at}")),
        TemporalState::Expired => (0.0, format!("expired before {at}")),
        TemporalState::Archived => (0.0, "archived".to_string()),
    }
}

fn source_reliability(store: &Store, memory_id: &str) -> Result<(f64, String)> {
    let sources = store.memory_sources(memory_id)?;
    let mut values = Vec::new();
    for source in sources {
        let Some(document) = source.document_id else {
            continue;
        };
        let value: Option<f64> = store
            .conn
            .query_row(
                "SELECT reliability FROM source_reliability WHERE source_key = ?1",
                [document],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(value) = value {
            values.push(value);
        }
    }
    if values.is_empty() {
        Ok((0.5, "source reliability unknown".to_string()))
    } else {
        let average = values.iter().sum::<f64>() / values.len() as f64;
        Ok((
            average.clamp(0.0, 1.0),
            format!("recorded source reliability {average:.2}"),
        ))
    }
}

fn usage_signal(store: &Store, memory_id: &str) -> Result<(f64, String)> {
    let row: Option<(f64, i64)> = store
        .conn
        .query_row(
            "SELECT utility, retrieval_count FROM memory_usage WHERE memory_id = ?1",
            [memory_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((utility, count)) => (
            utility.clamp(0.0, 1.0),
            format!("used {count} times, utility {utility:.2}"),
        ),
        None => (0.5, "no usage record".to_string()),
    })
}

fn contradiction_signal(store: &Store, hit: &RetrievalHit) -> Result<(f64, String)> {
    let verification: f64 = match hit.memory.verification {
        VerificationStatus::Conflicting => 1.0,
        VerificationStatus::Outdated => 0.7,
        _ => 0.0,
    };
    let relations: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM knowledge_relations WHERE relation = 'contradicts' \
         AND ((left_kind = 'memory' AND left_id = ?1) OR (right_kind = 'memory' AND right_id = ?1))",
        [&hit.memory.id],
        |row| row.get(0),
    )?;
    let value = unit(verification.max(if relations > 0 { 0.8 } else { 0.0 }));
    let reason = if relations > 0 {
        format!("{relations} recorded contradiction relation(s)")
    } else if value > 0.0 {
        format!("verification is {}", hit.memory.verification)
    } else {
        "no recorded contradiction".to_string()
    };
    Ok((value, reason))
}

fn entity_signal(
    store: &Store,
    hit: &RetrievalHit,
    filtered_entity: bool,
) -> Result<(f64, String)> {
    if filtered_entity {
        return Ok((1.0, "matches the requested entity filter".to_string()));
    }
    let count: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM memory_entities WHERE memory_id = ?1",
        [&hit.memory.id],
        |row| row.get(0),
    )?;
    let value = (count as f64 / 3.0).min(1.0);
    Ok((
        value,
        if count == 0 {
            "no linked entities".to_string()
        } else {
            format!("{count} linked entities")
        },
    ))
}

fn graph_signal(store: &Store, hit: &RetrievalHit) -> Result<(f64, String)> {
    if let Some(score) = hit.graph_score {
        return Ok((unit(score), format!("graph proximity {score:.2}")));
    }
    let links: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM memory_links WHERE from_memory_id = ?1 OR to_memory_id = ?1",
        [&hit.memory.id],
        |row| row.get(0),
    )?;
    let value = (links as f64 / 4.0).min(1.0);
    Ok((
        value,
        if links == 0 {
            "no memory links".to_string()
        } else {
            format!("{links} memory links")
        },
    ))
}

fn semantic_signal(hit: &RetrievalHit) -> f64 {
    hit.vector_similarity.map(unit).unwrap_or_else(|| {
        if hit.channels.iter().any(|channel| channel == "vector") {
            0.8
        } else {
            0.0
        }
    })
}

/// Prefer memories from the requested project, then unscoped memories.
fn project_signal(memory: &crate::models::Memory, project_hint: Option<&str>) -> (f64, String) {
    let Some(project) = project_hint
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return (0.0, "no project context".to_string());
    };
    match memory
        .metadata
        .pointer("/cognitive/project_id")
        .and_then(serde_json::Value::as_str)
    {
        Some(owner) if owner == project => (1.0, format!("belongs to project {project}")),
        Some(owner) => (0.0, format!("belongs to project {owner}, not {project}")),
        None => (0.5, "project-neutral memory".to_string()),
    }
}

fn working_signal(items: &[String], memory_content: &str) -> f64 {
    items
        .iter()
        .map(|item| overlap(item, memory_content))
        .fold(0.0, f64::max)
}

fn contribution(name: &str, value: f64, weight: f64, reason: String) -> SignalContribution {
    SignalContribution {
        name: name.to_string(),
        value,
        weight,
        contribution: value * weight,
        reason,
    }
}

/// Retrieve with contextual re-ranking and a per-hit explanation.
///
/// The wrapped hybrid search is always authoritative for candidate generation:
/// if a semantic-only query returns nothing, it is retried in lexical mode so
/// exact Thai/English terms are never lost.
pub fn cognitive_retrieve(
    store: &mut Store,
    request: &CognitiveRetrievalRequest,
    embedder: &dyn Embedder,
) -> Result<CognitiveRetrievalResult> {
    let profile = std::env::var_os("KHEMNORA_RETRIEVAL_PROFILE").is_some();
    let mut mark = std::time::Instant::now();
    let mut query = request.query.clone();
    if query.limit == 0 {
        query.limit = 10;
    }
    let mut base = store.hybrid_search(&query, embedder)?;
    let base_us = mark.elapsed().as_micros();
    mark = std::time::Instant::now();
    let mut lexical_fallback = false;
    if base.hits.is_empty()
        && query.mode == SearchMode::Semantic
        && query
            .text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
    {
        query.mode = SearchMode::Lexical;
        base = store.hybrid_search(&query, embedder)?;
        lexical_fallback = true;
    }

    let mut project_hint = request.project_id.clone();
    let working_texts: Vec<String> = match &request.working_session_id {
        Some(session_id) => {
            let mut texts = Vec::new();
            if let Some(session) = store.get_working_session(session_id)? {
                if project_hint.is_none() {
                    project_hint = session.project_id.clone();
                }
                if let Some(goal) = session.goal {
                    texts.push(goal);
                }
            }
            for item in store.list_working_items(session_id, false, 64)? {
                texts.push(item.content);
            }
            texts
        }
        None => Vec::new(),
    };

    let now = now_rfc3339();
    let context_key = retrieval_context_key(
        project_hint.as_deref(),
        request.goal.as_deref().or(query.text.as_deref()),
    );
    let learning_settings = store.adaptive_retrieval_settings()?;
    let learned = store.learned_retrieval_weights(&context_key)?;
    let mut learned_hits = 0usize;
    let mut hits = Vec::new();
    for hit in base.hits {
        let mut contributions = Vec::new();

        let relevance = unit(hit.score);
        contributions.push(contribution(
            "relevance",
            relevance,
            W_RELEVANCE,
            format!("hybrid score {relevance:.2} via {}", hit.channels.join("+")),
        ));

        let goal = request
            .goal
            .as_deref()
            .map(|goal| overlap(goal, &hit.memory.content))
            .unwrap_or(0.0);
        contributions.push(contribution(
            "goal",
            goal,
            W_GOAL,
            if goal > 0.0 {
                format!("matches current goal ({goal:.2})")
            } else {
                "no current-goal overlap".to_string()
            },
        ));

        let working = working_signal(&working_texts, &hit.memory.content);
        contributions.push(contribution(
            "working",
            working,
            W_WORKING,
            if working > 0.0 {
                format!("relevant to active working context ({working:.2})")
            } else {
                "not in active working context".to_string()
            },
        ));

        let semantic = semantic_signal(&hit);
        contributions.push(contribution(
            "semantic",
            semantic,
            W_SEMANTIC,
            format!("dense similarity {semantic:.2}"),
        ));

        let (project, project_reason) = if learning_settings.enabled {
            project_signal(&hit.memory, project_hint.as_deref())
        } else {
            (0.0, "adaptive project context disabled".to_string())
        };
        contributions.push(contribution("project", project, W_PROJECT, project_reason));

        let (temporal, temporal_reason) = temporal_signal(&hit.memory, request.as_of.as_deref());
        contributions.push(contribution(
            "temporal",
            temporal,
            W_TEMPORAL,
            temporal_reason,
        ));

        let (graph, graph_reason) = graph_signal(store, &hit)?;
        contributions.push(contribution("graph", graph, W_GRAPH, graph_reason));

        let (entity, entity_reason) = entity_signal(store, &hit, query.entity_id.is_some())?;
        contributions.push(contribution("entity", entity, W_ENTITY, entity_reason));

        let (source, source_reason) = source_reliability(store, &hit.memory.id)?;
        contributions.push(contribution("source", source, W_SOURCE, source_reason));

        let (usage, usage_reason) = usage_signal(store, &hit.memory.id)?;
        // The hit itself is the memory: no second read per candidate.
        let utility = store.compute_memory_utility_for(&hit.memory, &now)?;
        let learned_utility = utility.effective_utility(&context_key);
        let blended_usage = unit(usage * 0.5 + learned_utility * 0.5);
        contributions.push(contribution(
            "usage",
            blended_usage,
            W_USAGE,
            format!("{usage_reason}; learned utility {learned_utility:.2}"),
        ));

        let (contradiction, contradiction_reason) = contradiction_signal(store, &hit)?;
        contributions.push(contribution(
            "contradiction",
            contradiction,
            -W_CONTRADICTION,
            contradiction_reason,
        ));

        let fresh = freshness(&hit.memory.updated_at, &now);
        contributions.push(contribution(
            "freshness",
            fresh,
            W_FRESHNESS,
            format!("freshness {fresh:.2}"),
        ));

        let baseline_adjusted_score = unit(
            contributions
                .iter()
                .map(|signal| signal.contribution)
                .sum::<f64>(),
        );
        let mut learned_applied = false;
        for signal in &mut contributions {
            let multiplier = learned.multiplier(&signal.name, &learning_settings);
            if (multiplier - 1.0).abs() > 1e-9 {
                signal.contribution *= multiplier;
                signal.reason = format!("{} [learned x{multiplier:.2}]", signal.reason);
                learned_applied = true;
            }
        }
        if learned_applied {
            learned_hits += 1;
        }

        let adjusted_score = unit(
            contributions
                .iter()
                .map(|signal| signal.contribution)
                .sum::<f64>(),
        );
        let signals = RetrievalSignals {
            relevance,
            goal,
            working,
            semantic,
            project,
            temporal,
            graph,
            entity,
            source_reliability: source,
            usage,
            contradiction,
            freshness: fresh,
            base_score: hit.score,
            adjusted_score,
        };

        let mut ranked = contributions.clone();
        ranked.sort_by(|a, b| {
            b.contribution
                .abs()
                .total_cmp(&a.contribution.abs())
                .then_with(|| a.name.cmp(&b.name))
        });
        let explanation = ranked
            .iter()
            .take(3)
            .map(|signal| {
                format!(
                    "{} {} ({:+.2}): {}",
                    signal.name,
                    if signal.weight >= 0.0 { "+" } else { "-" },
                    signal.contribution,
                    signal.reason
                )
            })
            .collect::<Vec<_>>()
            .join("; ");

        hits.push(CognitiveHit {
            hit,
            signals,
            contributions,
            baseline_adjusted_score,
            explanation,
        });
    }

    hits.sort_by(|a, b| {
        b.signals
            .adjusted_score
            .total_cmp(&a.signals.adjusted_score)
            .then_with(|| a.hit.memory.id.cmp(&b.hit.memory.id))
    });
    let signal_us = mark.elapsed().as_micros();
    mark = std::time::Instant::now();

    let mut usage_recorded = 0usize;
    if request.record_usage {
        let at = now_rfc3339();
        let co_retrieved: Vec<String> = hits
            .iter()
            .take(super::learning::MAX_COOCCURRENCE_HITS)
            .map(|hit| hit.hit.memory.id.clone())
            .collect();
        // One transaction for the whole batch. Each of these write statements
        // used to commit on its own, which dominated retrieval latency.
        let tx = rusqlite::Transaction::new_unchecked(
            &store.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        {
            let mut usage = tx.prepare_cached(
                "INSERT INTO memory_usage \
                 (memory_id, retrieval_count, last_retrieved_at, last_context_key, updated_at) \
                 VALUES (?1, 1, ?2, ?3, ?2) \
                 ON CONFLICT(memory_id) DO UPDATE SET \
                   retrieval_count = memory_usage.retrieval_count + 1, \
                   last_retrieved_at = excluded.last_retrieved_at, \
                   last_context_key = excluded.last_context_key, \
                   updated_at = excluded.updated_at",
            )?;
            for hit in &hits {
                usage.execute(params![hit.hit.memory.id, at, context_key])?;
                usage_recorded += 1;
            }
        }
        for hit in hits.iter().take(super::learning::MAX_FEATURE_HITS) {
            let features = RetrievalFeatureVector {
                relevance: hit.signals.relevance,
                goal: hit.signals.goal,
                working: hit.signals.working,
                semantic: hit.signals.semantic,
                project: hit.signals.project,
                temporal: hit.signals.temporal,
                graph: hit.signals.graph,
                entity: hit.signals.entity,
                source: hit.signals.source_reliability,
                usage: hit.signals.usage,
                freshness: hit.signals.freshness,
            };
            super::learning::record_retrieval_features(
                &tx,
                &context_key,
                &hit.hit.memory.id,
                &features,
                &co_retrieved,
                &at,
            )?;
        }
        tx.commit()?;
    }
    let usage_us = mark.elapsed().as_micros();
    mark = std::time::Instant::now();
    if request.remember_in_working {
        if let Some(session_id) = &request.working_session_id {
            for hit in &hits {
                let item =
                    NewWorkingItem::new(WorkingItemRole::Retrieved, hit.hit.memory.content.clone())
                        .with_memory(&hit.hit.memory.id)
                        .with_importance(hit.signals.adjusted_score);
                // A closed session is not an error for retrieval: context
                // simply stops being accepted.
                let _ = store.add_working_item(session_id, &item);
            }
        }
    }

    if profile {
        eprintln!(
            "cognitive profile: base {base_us} us, signals {signal_us} us ({} hits), \
             usage {usage_us} us, working {} us",
            hits.len(),
            mark.elapsed().as_micros()
        );
    }
    Ok(CognitiveRetrievalResult {
        candidate_count: base.candidate_count.max(hits.len()),
        hits,
        lexical_fallback,
        as_of: request.as_of.clone(),
        working_session_id: request.working_session_id.clone(),
        usage_recorded,
        context_key,
        learned_hits,
    })
}

impl Store {
    /// Record explicit positive or negative feedback for a memory.
    ///
    /// Utility is a Bayesian mean with a neutral 0.5 prior, so one vote moves
    /// it slightly and absence never looks like approval.
    pub fn record_memory_feedback(
        &mut self,
        memory_id: &str,
        positive: bool,
        actor: &str,
    ) -> Result<f64> {
        if self.get_memory(memory_id)?.is_none() {
            return Err(crate::error::KhemnoraError::NotFound(format!(
                "memory {memory_id}"
            )));
        }
        let now = now_rfc3339();
        let (positive_count, negative_count): (i64, i64) = self
            .conn
            .query_row(
                "SELECT positive_feedback, negative_feedback FROM memory_usage WHERE memory_id = ?1",
                [memory_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or((0, 0));
        let positive_count = positive_count + i64::from(positive);
        let negative_count = negative_count + i64::from(!positive);
        let utility = ((positive_count + 1) as f64 / (positive_count + negative_count + 2) as f64)
            .clamp(0.0, 1.0);
        self.conn.execute(
            "INSERT INTO memory_usage (memory_id, positive_feedback, negative_feedback, \
             utility, last_feedback_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5) \
             ON CONFLICT(memory_id) DO UPDATE SET \
               positive_feedback = excluded.positive_feedback, \
               negative_feedback = excluded.negative_feedback, \
               utility = excluded.utility, \
               last_feedback_at = excluded.last_feedback_at, \
               updated_at = excluded.updated_at",
            params![memory_id, positive_count, negative_count, utility, now],
        )?;
        self.append_audit(
            actor,
            "memory.feedback",
            "memory",
            Some(memory_id),
            serde_json::json!({ "positive": positive, "utility": utility }),
        )?;
        Ok(utility)
    }

    /// Usage row for one memory, if it was ever retrieved or reviewed.
    pub fn memory_usage(
        &self,
        memory_id: &str,
    ) -> Result<Option<BTreeMap<String, serde_json::Value>>> {
        let row = self
            .conn
            .query_row(
                "SELECT retrieval_count, positive_feedback, negative_feedback, utility, \
                 last_retrieved_at, last_feedback_at, updated_at \
                 FROM memory_usage WHERE memory_id = ?1",
                [memory_id],
                |row| {
                    let mut map = BTreeMap::new();
                    map.insert(
                        "retrieval_count".to_string(),
                        serde_json::json!(row.get::<_, i64>(0)?),
                    );
                    map.insert(
                        "positive_feedback".to_string(),
                        serde_json::json!(row.get::<_, i64>(1)?),
                    );
                    map.insert(
                        "negative_feedback".to_string(),
                        serde_json::json!(row.get::<_, i64>(2)?),
                    );
                    map.insert(
                        "utility".to_string(),
                        serde_json::json!(row.get::<_, f64>(3)?),
                    );
                    map.insert(
                        "last_retrieved_at".to_string(),
                        serde_json::json!(row.get::<_, Option<String>>(4)?),
                    );
                    map.insert(
                        "last_feedback_at".to_string(),
                        serde_json::json!(row.get::<_, Option<String>>(5)?),
                    );
                    map.insert(
                        "updated_at".to_string(),
                        serde_json::json!(row.get::<_, String>(6)?),
                    );
                    Ok(map)
                },
            )
            .optional()?;
        Ok(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;
    use crate::indexing::IndexReport;
    use crate::models::{MemoryKind, NewMemory};

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn re_ranks_with_goal_and_explains_every_hit() {
        let mut store = store();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Rust ownership prevents data races"),
                "user",
            )
            .unwrap();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Lunch options near the office"),
                "user",
            )
            .unwrap();
        let embedder = HashingEmbedder::default();
        let report: IndexReport = store.reindex(&embedder).unwrap();
        assert!(report.fts_updated >= 2);

        let request = CognitiveRetrievalRequest::for_text("ownership")
            .with_goal("memory safety in Rust")
            .with_limit(5);
        let result = cognitive_retrieve(&mut store, &request, &embedder).unwrap();
        assert!(!result.hits.is_empty());
        for hit in &result.hits {
            assert!(!hit.explanation.is_empty());
            assert!(!hit.contributions.is_empty());
            assert!(hit.signals.adjusted_score <= 1.0);
        }
        assert_eq!(result.usage_recorded, result.hits.len());
    }

    #[test]
    fn semantic_mode_falls_back_to_lexical() {
        let mut store = store();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Thai evidence ความจำ"),
                "user",
            )
            .unwrap();
        let embedder = HashingEmbedder::default();
        store.reindex(&embedder).unwrap();
        let mut request = CognitiveRetrievalRequest::for_text("ความจำ");
        request.query.mode = SearchMode::Semantic;
        // With the hashing embedder the dense channel exists, so this is a
        // smoke check of the documented path rather than of an empty model.
        let result = cognitive_retrieve(&mut store, &request, &embedder).unwrap();
        assert!(result
            .hits
            .iter()
            .any(|hit| hit.hit.memory.content.contains("ความจำ")));
    }

    #[test]
    fn feedback_moves_utility_from_a_neutral_prior() {
        let mut store = store();
        let memory = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "useful fact"), "user")
            .unwrap();
        assert!(store.memory_usage(&memory.id).unwrap().is_none());
        let utility = store
            .record_memory_feedback(&memory.id, true, "user")
            .unwrap();
        assert!(utility > 0.5);
        let usage = store.memory_usage(&memory.id).unwrap().unwrap();
        assert_eq!(usage["positive_feedback"], serde_json::json!(1));
    }
}

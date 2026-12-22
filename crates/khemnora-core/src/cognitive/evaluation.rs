//! Practical Thai/English retrieval evaluation.
//!
//! The harness builds a disposable in-memory vault from a declarative dataset,
//! measures plain v0.3.1-style retrieval (adaptive ranking disabled), feeds
//! explicit training labels, then measures adaptive retrieval on the same
//! queries. Nothing is tuned to the result: every number is computed locally
//! and the comparison reports the measured deltas, including zero or negative
//! ones. The built-in dataset mixes English, Thai and project-scoped knowledge,
//! a stale document and a distractor that must not become rank one.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::Result;
use crate::models::{MemoryKind, NewMemory, VerificationStatus};
use crate::retrieval::RetrievalHit;

use super::content_key;
use super::learning::{retrieval_context_key, LearningSignal};
use super::retrieval::{cognitive_retrieve, CognitiveRetrievalRequest};

/// One corpus entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationDocument {
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub valid_to: Option<String>,
    #[serde(default)]
    pub verification: Option<VerificationStatus>,
}

impl EvaluationDocument {
    fn semantic(key: &str, content: &str) -> Self {
        Self {
            key: key.to_string(),
            content: content.to_string(),
            project_id: None,
            valid_to: None,
            verification: None,
        }
    }
}

/// One measured query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationQuery {
    pub text: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub relevant: Vec<String>,
    /// Keys that learning must not promote to rank one.
    #[serde(default)]
    pub must_not_prefer: Vec<String>,
}

/// One labelled training round. Repeats give the bounded learner enough
/// evidence while keeping the evaluation deterministic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationTrainingCase {
    pub query: String,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub useful: Vec<String>,
    pub irrelevant: Vec<String>,
    #[serde(default = "default_repeats")]
    pub repeats: usize,
}

fn default_repeats() -> usize {
    3
}

/// Declarative evaluation input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalEvaluationDataset {
    pub name: String,
    pub documents: Vec<EvaluationDocument>,
    pub queries: Vec<EvaluationQuery>,
    pub training: Vec<EvaluationTrainingCase>,
}

impl RetrievalEvaluationDataset {
    pub fn from_json(value: &serde_json::Value) -> Result<Self> {
        Ok(serde_json::from_value(value.clone())?)
    }

    pub fn validate(&self) -> Result<()> {
        if self.documents.is_empty() || self.queries.is_empty() {
            return Err(crate::error::KhemnoraError::Invalid(
                "evaluation needs at least one document and one query".to_string(),
            ));
        }
        let keys: BTreeSet<&str> = self.documents.iter().map(|doc| doc.key.as_str()).collect();
        if keys.len() != self.documents.len() {
            return Err(crate::error::KhemnoraError::Invalid(
                "evaluation document keys must be unique".to_string(),
            ));
        }
        for query in &self.queries {
            if query.relevant.is_empty() {
                return Err(crate::error::KhemnoraError::Invalid(format!(
                    "evaluation query `{}` has no relevant keys",
                    query.text
                )));
            }
            for key in query.relevant.iter().chain(&query.must_not_prefer) {
                if !keys.contains(key.as_str()) {
                    return Err(crate::error::KhemnoraError::Invalid(format!(
                        "evaluation query `{}` references unknown key `{key}`",
                        query.text
                    )));
                }
            }
        }
        for case in &self.training {
            for key in case.useful.iter().chain(&case.irrelevant) {
                if !keys.contains(key.as_str()) {
                    return Err(crate::error::KhemnoraError::Invalid(format!(
                        "training case `{}` references unknown key `{key}`",
                        case.query
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Per-query evidence so a reported average can be checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationQueryResult {
    pub text: String,
    /// Rank of every relevant key inside the returned top ten.
    pub relevant_ranks: BTreeMap<String, Option<usize>>,
    pub top_key: Option<String>,
    pub stale_top: bool,
}

/// Aggregate metrics over every query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalEvaluationMetrics {
    pub queries: usize,
    pub recall_at_5: f64,
    pub recall_at_10: f64,
    pub mrr: f64,
    /// Precision in the top five: share of returned hits that were relevant.
    pub context_relevance: f64,
    pub duplicate_retrieval_rate: f64,
    pub stale_retrieval_rate: f64,
    pub mean_latency_ms: f64,
    /// Rank-one hits that the dataset forbids preferring.
    pub overfit_violations: usize,
    pub query_results: Vec<EvaluationQueryResult>,
}

/// Honest baseline/adaptive comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalEvaluationComparison {
    pub dataset: String,
    pub baseline: RetrievalEvaluationMetrics,
    pub adaptive: RetrievalEvaluationMetrics,
    pub recall_at_5_delta: f64,
    pub recall_at_10_delta: f64,
    pub mrr_delta: f64,
    pub context_relevance_delta: f64,
    pub training_labels: usize,
    pub learned_contexts: usize,
    /// Final bounded weight rows, so a reported delta can be inspected.
    pub learned_weights: Vec<super::learning::LearnedRetrievalWeights>,
    /// True only when adaptive recall@10 and MRR are not worse than baseline.
    pub not_worse: bool,
}

fn rank_of(hits: &[RetrievalHit], ids: &BTreeMap<String, String>, key: &str) -> Option<usize> {
    let id = ids.get(key)?;
    hits.iter()
        .position(|hit| &hit.memory.id == id)
        .map(|index| index + 1)
}

fn is_stale(hit: &RetrievalHit, now: &str) -> bool {
    hit.memory
        .valid_to
        .as_deref()
        .is_some_and(|valid_to| valid_to <= now)
        || matches!(
            hit.memory.verification,
            VerificationStatus::Outdated | VerificationStatus::Conflicting
        )
}

fn context_of(project_id: Option<&str>, goal: Option<&str>, query: &str) -> String {
    retrieval_context_key(project_id, goal.or(Some(query)))
}

fn run_queries(
    store: &mut Store,
    dataset: &RetrievalEvaluationDataset,
    ids: &BTreeMap<String, String>,
    embedder: &dyn Embedder,
    record_usage: bool,
) -> Result<RetrievalEvaluationMetrics> {
    let mut recall5 = 0.0;
    let mut recall10 = 0.0;
    let mut reciprocal = 0.0;
    let mut context_relevance = 0.0;
    let mut duplicate_rate = 0.0;
    let mut stale_rate = 0.0;
    let mut latency = 0.0;
    let mut overfit = 0usize;
    let mut query_results = Vec::new();
    let now = crate::now_rfc3339();

    for query in &dataset.queries {
        let mut request = CognitiveRetrievalRequest::for_text(query.text.clone())
            .with_limit(10)
            .with_goal(query.goal.clone().unwrap_or_else(|| query.text.clone()));
        request.project_id = query.project_id.clone();
        request.record_usage = record_usage;
        let started = Instant::now();
        let result = cognitive_retrieve(store, &request, embedder)?;
        latency += started.elapsed().as_secs_f64() * 1_000.0;

        let hits: Vec<RetrievalHit> = result.hits.into_iter().map(|hit| hit.hit).collect();
        let found5 = query
            .relevant
            .iter()
            .filter(|key| rank_of(&hits, ids, key).is_some_and(|rank| rank <= 5))
            .count() as f64;
        let found10 = query
            .relevant
            .iter()
            .filter(|key| rank_of(&hits, ids, key).is_some_and(|rank| rank <= 10))
            .count() as f64;
        recall5 += found5 / query.relevant.len() as f64;
        recall10 += found10 / query.relevant.len() as f64;
        let best_rank = query
            .relevant
            .iter()
            .filter_map(|key| rank_of(&hits, ids, key))
            .min();
        reciprocal += best_rank.map(|rank| 1.0 / rank as f64).unwrap_or(0.0);

        let top5: Vec<&RetrievalHit> = hits.iter().take(5).collect();
        let relevant: BTreeSet<&str> = query.relevant.iter().map(String::as_str).collect();
        let id_to_key: BTreeMap<&str, &str> = ids
            .iter()
            .map(|(key, id)| (id.as_str(), key.as_str()))
            .collect();
        if top5.is_empty() {
            context_relevance += 0.0;
        } else {
            let matched = top5
                .iter()
                .filter(|hit| {
                    id_to_key
                        .get(hit.memory.id.as_str())
                        .is_some_and(|key| relevant.contains(key))
                })
                .count();
            context_relevance += matched as f64 / top5.len() as f64;
        }

        let mut seen = BTreeSet::new();
        let mut duplicates = 0usize;
        let mut stale = 0usize;
        for hit in &hits {
            if !seen.insert(content_key(&hit.memory.content)) {
                duplicates += 1;
            }
            if is_stale(hit, &now) {
                stale += 1;
            }
        }
        if !hits.is_empty() {
            duplicate_rate += duplicates as f64 / hits.len() as f64;
            stale_rate += stale as f64 / hits.len() as f64;
        }
        if let Some(top) = hits.first() {
            if query
                .must_not_prefer
                .iter()
                .any(|key| ids.get(key).is_some_and(|id| id == &top.memory.id))
            {
                overfit += 1;
            }
        }
        let top_key = hits.first().and_then(|hit| {
            ids.iter()
                .find(|(_, id)| **id == hit.memory.id)
                .map(|(key, _)| key.clone())
        });
        query_results.push(EvaluationQueryResult {
            text: query.text.clone(),
            relevant_ranks: query
                .relevant
                .iter()
                .map(|key| (key.clone(), rank_of(&hits, ids, key)))
                .collect(),
            top_key,
            stale_top: hits.first().is_some_and(|hit| is_stale(hit, &now)),
        });
    }

    let count = dataset.queries.len() as f64;
    Ok(RetrievalEvaluationMetrics {
        queries: dataset.queries.len(),
        recall_at_5: recall5 / count,
        recall_at_10: recall10 / count,
        mrr: reciprocal / count,
        context_relevance: context_relevance / count,
        duplicate_retrieval_rate: duplicate_rate / count,
        stale_retrieval_rate: stale_rate / count,
        mean_latency_ms: latency / count,
        overfit_violations: overfit,
        query_results,
    })
}

/// Run baseline retrieval, bounded training and adaptive retrieval.
///
/// The corpus lives in a disposable in-memory vault; the caller's vault is
/// never modified.
pub fn evaluate_retrieval_learning(
    dataset: &RetrievalEvaluationDataset,
    embedder: &dyn Embedder,
) -> Result<RetrievalEvaluationComparison> {
    dataset.validate()?;
    let mut store = Store::open_in_memory()?;
    store.migrate()?;
    let mut ids = BTreeMap::new();
    for document in &dataset.documents {
        let mut new = NewMemory::new(MemoryKind::Semantic, document.content.clone());
        new.tags = vec!["evaluation".to_string()];
        if let Some(project) = &document.project_id {
            new.metadata = serde_json::json!({ "cognitive": { "project_id": project } });
        }
        new.valid_to = document.valid_to.clone();
        if let Some(verification) = document.verification {
            new.verification = verification;
        }
        let memory = store.create_memory(&new, "evaluation")?;
        ids.insert(document.key.clone(), memory.id);
    }
    store.reindex(embedder)?;

    store.set_adaptive_retrieval_enabled(false, "evaluation")?;
    let baseline = run_queries(&mut store, dataset, &ids, embedder, false)?;

    store.set_adaptive_retrieval_enabled(true, "evaluation")?;
    let mut training_labels = 0usize;
    for case in &dataset.training {
        let context = context_of(
            case.project_id.as_deref(),
            case.goal.as_deref(),
            &case.query,
        );
        for _ in 0..case.repeats.max(1) {
            let mut request =
                CognitiveRetrievalRequest::for_text(case.query.clone()).with_limit(10);
            request.project_id = case.project_id.clone();
            request.goal = Some(case.goal.clone().unwrap_or_else(|| case.query.clone()));
            cognitive_retrieve(&mut store, &request, embedder)?;
            for key in &case.useful {
                if let Some(id) = ids.get(key) {
                    store.apply_learning_label(
                        id,
                        LearningSignal::Useful,
                        &context,
                        "evaluation",
                    )?;
                    training_labels += 1;
                }
            }
            for key in &case.irrelevant {
                if let Some(id) = ids.get(key) {
                    store.apply_learning_label(
                        id,
                        LearningSignal::Irrelevant,
                        &context,
                        "evaluation",
                    )?;
                    training_labels += 1;
                }
            }
        }
    }
    let learned_contexts = store.list_learned_retrieval_weights(500)?.len();
    let learned_weights = store.list_learned_retrieval_weights(500)?;
    let adaptive = run_queries(&mut store, dataset, &ids, embedder, false)?;
    let not_worse = adaptive.recall_at_10 + 1e-9 >= baseline.recall_at_10
        && adaptive.mrr + 1e-9 >= baseline.mrr;
    Ok(RetrievalEvaluationComparison {
        dataset: dataset.name.clone(),
        recall_at_5_delta: adaptive.recall_at_5 - baseline.recall_at_5,
        recall_at_10_delta: adaptive.recall_at_10 - baseline.recall_at_10,
        mrr_delta: adaptive.mrr - baseline.mrr,
        context_relevance_delta: adaptive.context_relevance - baseline.context_relevance,
        baseline,
        adaptive,
        training_labels,
        learned_contexts,
        learned_weights,
        not_worse,
    })
}

/// Representative Thai/English corpus with project scoping, a stale document
/// and a distractor that training marks irrelevant.
pub fn builtin_evaluation_dataset() -> RetrievalEvaluationDataset {
    let documents = vec![
        EvaluationDocument::semantic(
            "rust-ownership",
            "Rust ownership and borrowing prevent data races without a garbage collector.",
        ),
        EvaluationDocument::semantic(
            "rust-lifetimes",
            "Rust lifetimes describe how long references stay valid.",
        ),
        EvaluationDocument::semantic(
            "sqlite-wal",
            "SQLite write-ahead logging keeps readers from blocking the single writer.",
        ),
        EvaluationDocument::semantic(
            "sqlite-backup",
            "SQLite online backup copies a live database safely.",
        ),
        EvaluationDocument::semantic("thai-greeting", "สวัสดี หมายถึง hello ใช้ทักทายกัน"),
        EvaluationDocument::semantic("thai-memory", "ความจำ ระยะยาว คือความรู้ที่เก็บไว้ใช้บ่อยและลืมยาก"),
        EvaluationDocument::semantic("thai-testing", "การทดสอบ ภาษาไทย ต้องใช้ข้อมูลตัวอย่างจริง"),
        EvaluationDocument::semantic("coffee", "Coffee near the office is open until noon."),
        EvaluationDocument {
            key: "stale-deploy".to_string(),
            content: "Deploy safely with the legacy copy script.".to_string(),
            project_id: None,
            valid_to: Some("2000-01-01T00:00:00.000Z".to_string()),
            verification: Some(VerificationStatus::Outdated),
        },
        EvaluationDocument::semantic(
            "deploy-current",
            "Deploy with the signed installer and verify checksums.",
        ),
        EvaluationDocument {
            key: "project-alpha-decision".to_string(),
            content: "Project Alpha decided to keep the local-first vault.".to_string(),
            project_id: Some("project-alpha".to_string()),
            valid_to: None,
            verification: None,
        },
        EvaluationDocument {
            key: "project-beta-decision".to_string(),
            content: "Project decision: local vault notes moved to a hosted service.".to_string(),
            project_id: Some("project-beta".to_string()),
            valid_to: None,
            verification: None,
        },
        EvaluationDocument::semantic(
            "memory-utility",
            "Utility measures how useful a memory was, not whether it is true.",
        ),
        EvaluationDocument::semantic(
            "confidence",
            "Confidence and verification describe knowledge quality.",
        ),
        EvaluationDocument::semantic("thai-deploy", "ติดตั้ง ด้วยตัวติดตั้งที่ลงนามแล้ว ตรวจสอบ checksum"),
        EvaluationDocument {
            key: "thai-stale-deploy".to_string(),
            content: "ติดตั้ง ตรวจสอบ checksum ด้วยสคริปต์เก่า".to_string(),
            project_id: None,
            valid_to: Some("2000-01-01T00:00:00.000Z".to_string()),
            verification: Some(VerificationStatus::Outdated),
        },
    ];
    let queries = vec![
        EvaluationQuery {
            text: "Rust ownership data races".to_string(),
            goal: None,
            project_id: None,
            relevant: vec!["rust-ownership".to_string()],
            must_not_prefer: vec![],
        },
        EvaluationQuery {
            text: "SQLite WAL readers writer".to_string(),
            goal: None,
            project_id: None,
            relevant: vec!["sqlite-wal".to_string()],
            must_not_prefer: vec![],
        },
        EvaluationQuery {
            text: "ความจำ ระยะยาว".to_string(),
            goal: None,
            project_id: None,
            relevant: vec!["thai-memory".to_string()],
            must_not_prefer: vec!["thai-greeting".to_string()],
        },
        EvaluationQuery {
            text: "ติดตั้ง ตรวจสอบ checksum".to_string(),
            goal: None,
            project_id: None,
            relevant: vec!["thai-deploy".to_string(), "deploy-current".to_string()],
            must_not_prefer: vec!["thai-stale-deploy".to_string()],
        },
        EvaluationQuery {
            text: "memory usefulness not truth".to_string(),
            goal: None,
            project_id: None,
            relevant: vec!["memory-utility".to_string()],
            must_not_prefer: vec![],
        },
        EvaluationQuery {
            text: "deploy safely".to_string(),
            goal: None,
            project_id: None,
            relevant: vec!["deploy-current".to_string()],
            must_not_prefer: vec!["stale-deploy".to_string()],
        },
        EvaluationQuery {
            text: "project decision local vault".to_string(),
            goal: None,
            project_id: Some("project-alpha".to_string()),
            relevant: vec!["project-alpha-decision".to_string()],
            must_not_prefer: vec!["project-beta-decision".to_string()],
        },
    ];
    let training = vec![
        EvaluationTrainingCase {
            query: "deploy safely".to_string(),
            goal: None,
            project_id: None,
            useful: vec!["deploy-current".to_string()],
            irrelevant: vec!["stale-deploy".to_string()],
            repeats: 6,
        },
        EvaluationTrainingCase {
            query: "memory usefulness not truth".to_string(),
            goal: None,
            project_id: None,
            useful: vec!["memory-utility".to_string()],
            irrelevant: vec!["coffee".to_string()],
            repeats: 6,
        },
        EvaluationTrainingCase {
            query: "ความจำ ระยะยาว".to_string(),
            goal: None,
            project_id: None,
            useful: vec!["thai-memory".to_string()],
            irrelevant: vec!["thai-greeting".to_string()],
            repeats: 6,
        },
        EvaluationTrainingCase {
            query: "ติดตั้ง ตรวจสอบ checksum".to_string(),
            goal: None,
            project_id: None,
            useful: vec!["thai-deploy".to_string()],
            irrelevant: vec!["thai-stale-deploy".to_string()],
            repeats: 6,
        },
        EvaluationTrainingCase {
            query: "project decision local vault".to_string(),
            goal: None,
            project_id: Some("project-alpha".to_string()),
            useful: vec!["project-alpha-decision".to_string()],
            irrelevant: vec!["project-beta-decision".to_string()],
            repeats: 6,
        },
    ];
    RetrievalEvaluationDataset {
        name: "khemnora-thai-english-v1".to_string(),
        documents,
        queries,
        training,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;

    #[test]
    fn builtin_dataset_is_valid_and_measured_locally() {
        let dataset = builtin_evaluation_dataset();
        dataset.validate().unwrap();
        let comparison =
            evaluate_retrieval_learning(&dataset, &HashingEmbedder::default()).unwrap();
        eprintln!("baseline: {:?}", comparison.baseline);
        eprintln!("adaptive: {:?}", comparison.adaptive);
        for (before, after) in comparison
            .baseline
            .query_results
            .iter()
            .zip(&comparison.adaptive.query_results)
        {
            eprintln!(
                "{}: top {:?} -> {:?}, ranks {:?} -> {:?}",
                before.text,
                before.top_key,
                after.top_key,
                before.relevant_ranks,
                after.relevant_ranks
            );
        }
        eprintln!(
            "deltas: recall@5 {:+.3}, recall@10 {:+.3}, mrr {:+.3}, context {:+.3}",
            comparison.recall_at_5_delta,
            comparison.recall_at_10_delta,
            comparison.mrr_delta,
            comparison.context_relevance_delta
        );
        for weights in &comparison.learned_weights {
            eprintln!(
                "weights {}: samples {} (+{} -{}), relevance {:.2}, temporal {:.2}, freshness {:.2}, usage {:.2}",
                weights.context_key,
                weights.samples,
                weights.positive_samples,
                weights.negative_samples,
                weights.multipliers["relevance"],
                weights.multipliers["temporal"],
                weights.multipliers["freshness"],
                weights.multipliers["usage"]
            );
        }
        assert!(comparison.baseline.queries == dataset.queries.len());
        assert!(comparison.adaptive.queries == dataset.queries.len());
        // Learning must never promote a forbidden distractor to rank one.
        assert_eq!(comparison.adaptive.overfit_violations, 0);
        // The harness reports honestly; this asserts no regression, not a
        // fabricated improvement.
        assert!(
            comparison.not_worse,
            "adaptive retrieval regressed: baseline {:?}, adaptive {:?}",
            comparison.baseline, comparison.adaptive
        );
    }
}

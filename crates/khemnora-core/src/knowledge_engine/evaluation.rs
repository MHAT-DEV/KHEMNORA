//! Reproducible retrieval-quality evaluation for the read-only knowledge
//! engine.
//!
//! Metrics are computed from real engine searches over a caller-supplied
//! ground-truth dataset. Nothing in this module invents scores or substitutes
//! synthetic relevance for actual hits.

use std::collections::HashSet;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::knowledge_engine::types::{KnowledgeSearchQuery, KnowledgeSearchResult};
use crate::knowledge_engine::KnowledgeEngine;

/// One curated query with expected relevant documents and/or symbols.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeEvaluationCase {
    pub id: String,
    pub query: KnowledgeSearchQuery,
    /// Repository-relative paths considered relevant for this query.
    #[serde(default)]
    pub expected_paths: Vec<String>,
    /// Symbol names expected in the top-k exact-symbol channel.
    #[serde(default)]
    pub expected_symbols: Vec<String>,
    /// True for queries that should return no relevant hits.
    #[serde(default)]
    pub negative: bool,
    #[serde(default)]
    pub description: String,
}

/// Ground-truth evaluation dataset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeEvaluationDataset {
    pub name: String,
    pub cases: Vec<KnowledgeEvaluationCase>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeEvaluatedHit {
    pub source_id: String,
    pub path: String,
    pub start_line: u32,
    pub score: f64,
    pub exact_symbol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeEvaluationCaseResult {
    pub id: String,
    pub negative: bool,
    pub passed: bool,
    pub matched_paths: Vec<String>,
    pub missed_paths: Vec<String>,
    pub expected_symbols_found: Vec<String>,
    pub expected_symbols_missed: Vec<String>,
    pub first_relevant_rank: Option<usize>,
    pub precision_at_k: f64,
    pub recall_at_k: f64,
    pub reciprocal_rank: f64,
    pub ndcg_at_k: f64,
    pub provenance_ok: bool,
    pub duplicate_hits: usize,
    pub hit_count: usize,
    pub latency_ms: f64,
    pub top_hits: Vec<KnowledgeEvaluatedHit>,
}

/// Aggregate evaluation metrics plus per-case evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeEvaluationReport {
    pub dataset: String,
    pub k: usize,
    pub case_count: usize,
    pub positive_cases: usize,
    pub negative_cases: usize,
    pub precision_at_k: f64,
    pub recall_at_k: f64,
    pub mrr: f64,
    pub ndcg_at_k: f64,
    pub exact_symbol_accuracy: f64,
    pub provenance_accuracy: f64,
    pub duplicate_rate: f64,
    pub source_coverage: f64,
    pub negative_accuracy: f64,
    pub mean_latency_ms: f64,
    pub max_latency_ms: f64,
    pub cases: Vec<KnowledgeEvaluationCaseResult>,
}

impl KnowledgeEvaluationReport {
    /// Compact JSON-safe summary without per-case details.
    pub fn summary_json(&self) -> serde_json::Value {
        serde_json::json!({
            "dataset": self.dataset,
            "k": self.k,
            "case_count": self.case_count,
            "positive_cases": self.positive_cases,
            "negative_cases": self.negative_cases,
            "precision_at_k": self.precision_at_k,
            "recall_at_k": self.recall_at_k,
            "mrr": self.mrr,
            "ndcg_at_k": self.ndcg_at_k,
            "exact_symbol_accuracy": self.exact_symbol_accuracy,
            "provenance_accuracy": self.provenance_accuracy,
            "duplicate_rate": self.duplicate_rate,
            "source_coverage": self.source_coverage,
            "negative_accuracy": self.negative_accuracy,
            "mean_latency_ms": self.mean_latency_ms,
            "max_latency_ms": self.max_latency_ms,
        })
    }
}

pub fn evaluate_dataset(
    engine: &KnowledgeEngine,
    dataset: &KnowledgeEvaluationDataset,
    k: usize,
) -> Result<KnowledgeEvaluationReport> {
    let k = k.max(1);
    let mut results = Vec::with_capacity(dataset.cases.len());
    let mut positive_cases = 0usize;
    let mut negative_cases = 0usize;

    for case in &dataset.cases {
        let mut query = case.query.clone();
        query.limit = k;
        let started = Instant::now();
        let result = engine.search(&query)?;
        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        let evaluated = evaluate_case(engine, case, &result, k, latency_ms)?;
        if case.negative || (case.expected_paths.is_empty() && case.expected_symbols.is_empty()) {
            negative_cases += 1;
        } else {
            positive_cases += 1;
        }
        results.push(evaluated);
    }

    let count = results.len().max(1) as f64;
    let positive_only = results
        .iter()
        .filter(|case| !case.negative)
        .collect::<Vec<_>>();
    let positive_denominator = positive_only.len().max(1) as f64;
    let positive_metric = |extract: fn(&KnowledgeEvaluationCaseResult) -> f64| -> f64 {
        if positive_only.is_empty() {
            0.0
        } else {
            positive_only.iter().map(|case| extract(case)).sum::<f64>() / positive_denominator
        }
    };
    let negative_only = results
        .iter()
        .filter(|case| case.negative)
        .collect::<Vec<_>>();
    let negative_accuracy = if negative_only.is_empty() {
        1.0
    } else {
        negative_only.iter().filter(|case| case.passed).count() as f64 / negative_only.len() as f64
    };
    let total_hits: usize = results.iter().map(|case| case.hit_count).sum();
    let total_duplicates: usize = results.iter().map(|case| case.duplicate_hits).sum();
    let provenance_ok = results.iter().filter(|case| case.provenance_ok).count() as f64;

    let symbol_cases: Vec<&KnowledgeEvaluationCaseResult> = results
        .iter()
        .filter(|case| {
            !case.negative
                && !(case.expected_symbols_found.is_empty()
                    && case.expected_symbols_missed.is_empty())
        })
        .collect();
    let exact_symbol_accuracy = if symbol_cases.is_empty() {
        0.0
    } else {
        symbol_cases
            .iter()
            .map(|case| {
                let total = case.expected_symbols_found.len() + case.expected_symbols_missed.len();
                if total == 0 {
                    0.0
                } else {
                    case.expected_symbols_found.len() as f64 / total as f64
                }
            })
            .sum::<f64>()
            / symbol_cases.len() as f64
    };

    let mean_latency_ms = results.iter().map(|case| case.latency_ms).sum::<f64>() / count;
    let max_latency_ms = results
        .iter()
        .map(|case| case.latency_ms)
        .fold(0.0_f64, f64::max);

    Ok(KnowledgeEvaluationReport {
        dataset: dataset.name.clone(),
        k,
        case_count: results.len(),
        positive_cases,
        negative_cases,
        precision_at_k: positive_metric(|case| case.precision_at_k),
        recall_at_k: positive_metric(|case| case.recall_at_k),
        mrr: positive_metric(|case| case.reciprocal_rank),
        ndcg_at_k: positive_metric(|case| case.ndcg_at_k),
        exact_symbol_accuracy,
        provenance_accuracy: provenance_ok / count,
        duplicate_rate: if total_hits == 0 {
            0.0
        } else {
            total_duplicates as f64 / total_hits as f64
        },
        source_coverage: positive_metric(|case| case.recall_at_k),
        negative_accuracy,
        mean_latency_ms,
        max_latency_ms,
        cases: results,
    })
}

fn evaluate_case(
    engine: &KnowledgeEngine,
    case: &KnowledgeEvaluationCase,
    result: &KnowledgeSearchResult,
    k: usize,
    latency_ms: f64,
) -> Result<KnowledgeEvaluationCaseResult> {
    let hits = result.hits.iter().take(k).collect::<Vec<_>>();
    let expected_paths: HashSet<&str> = case.expected_paths.iter().map(String::as_str).collect();
    let matched_paths = hits
        .iter()
        .filter(|hit| expected_paths.contains(hit.provenance.path.as_str()))
        .map(|hit| hit.provenance.path.clone())
        .collect::<HashSet<_>>();
    let matched_paths: Vec<String> = {
        let mut values = matched_paths.into_iter().collect::<Vec<_>>();
        values.sort();
        values
    };
    let missed_paths = case
        .expected_paths
        .iter()
        .filter(|path| !matched_paths.contains(path))
        .cloned()
        .collect::<Vec<_>>();

    let expected_symbols: HashSet<&str> =
        case.expected_symbols.iter().map(String::as_str).collect();
    let found_symbols: HashSet<String> = hits
        .iter()
        .flat_map(|hit| {
            let mut names: Vec<String> = hit
                .symbols
                .iter()
                .map(|symbol| symbol.name.clone())
                .collect();
            if let Some(symbol) = &hit.exact_symbol {
                names.push(symbol.clone());
            }
            names
        })
        .filter(|symbol| expected_symbols.contains(symbol.as_str()))
        .collect();
    let mut found_symbols = found_symbols.into_iter().collect::<Vec<_>>();
    found_symbols.sort();
    let expected_symbols_missed = case
        .expected_symbols
        .iter()
        .filter(|symbol| !found_symbols.contains(symbol))
        .cloned()
        .collect::<Vec<_>>();

    let mut first_relevant_rank = None;
    let mut dcg = 0.0_f64;
    for (index, hit) in hits.iter().enumerate() {
        let relevant = expected_paths.contains(hit.provenance.path.as_str());
        if relevant && first_relevant_rank.is_none() {
            first_relevant_rank = Some(index + 1);
        }
        if relevant {
            dcg += 1.0 / ((index as f64 + 2.0).log2());
        }
    }
    let ideal_relevant = case.expected_paths.len().min(hits.len()).min(k);
    let idcg = (0..ideal_relevant)
        .map(|index| 1.0 / ((index as f64 + 2.0).log2()))
        .sum::<f64>();
    let ndcg_at_k = if idcg > 0.0 {
        (dcg / idcg).min(1.0)
    } else {
        0.0
    };
    let precision_at_k = if k == 0 {
        0.0
    } else {
        matched_paths.len() as f64 / k as f64
    };
    let recall_at_k = if case.expected_paths.is_empty() {
        0.0
    } else {
        matched_paths.len() as f64 / case.expected_paths.len() as f64
    };
    let reciprocal_rank = first_relevant_rank
        .map(|rank| 1.0 / rank as f64)
        .unwrap_or(0.0);

    let mut seen = HashSet::new();
    let mut duplicate_hits = 0usize;
    for hit in &hits {
        let key = (
            hit.provenance.source_id.clone(),
            hit.provenance.path.clone(),
            hit.line_start,
        );
        if !seen.insert(key) {
            duplicate_hits += 1;
        }
    }
    let mut provenance_ok = true;
    for hit in &hits {
        if hit.provenance.source_id.is_empty()
            || hit.provenance.path.is_empty()
            || hit.provenance.revision.is_empty()
            || hit.provenance.index_revision.is_empty()
        {
            provenance_ok = false;
            break;
        }
        match engine.read_document(&hit.provenance.source_id, &hit.provenance.path) {
            Ok(document) => {
                if document.provenance.path != hit.provenance.path
                    || document.provenance.revision != hit.provenance.revision
                    || document.provenance.content_hash != hit.provenance.content_hash
                {
                    provenance_ok = false;
                    break;
                }
            }
            Err(_) => {
                provenance_ok = false;
                break;
            }
        }
    }

    let passed = if case.negative {
        hits.is_empty()
    } else if case.expected_paths.is_empty() {
        !case.expected_symbols.is_empty() && expected_symbols_missed.is_empty()
    } else {
        missed_paths.is_empty()
    };

    Ok(KnowledgeEvaluationCaseResult {
        id: case.id.clone(),
        negative: case.negative,
        passed,
        matched_paths,
        missed_paths,
        expected_symbols_found: found_symbols,
        expected_symbols_missed,
        first_relevant_rank,
        precision_at_k,
        recall_at_k,
        reciprocal_rank,
        ndcg_at_k,
        provenance_ok,
        duplicate_hits,
        hit_count: hits.len(),
        latency_ms,
        top_hits: hits
            .iter()
            .map(|hit| KnowledgeEvaluatedHit {
                source_id: hit.provenance.source_id.clone(),
                path: hit.provenance.path.clone(),
                start_line: hit.line_start,
                score: hit.score,
                exact_symbol: hit.exact_symbol.clone(),
            })
            .collect(),
    })
}

/// Helper for comparing multiple engines on the same dataset and returning
/// labelled reports in caller order.
pub fn compare_engines(
    engines: &[(&str, &KnowledgeEngine)],
    dataset: &KnowledgeEvaluationDataset,
    k: usize,
) -> Result<Vec<(String, KnowledgeEvaluationReport)>> {
    let mut reports = Vec::with_capacity(engines.len());
    for (label, engine) in engines {
        reports.push(((*label).to_string(), evaluate_dataset(engine, dataset, k)?));
    }
    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge_engine::types::{KnowledgeHit, KnowledgeSearchResult, Provenance};

    fn hit(path: &str, line: u32) -> KnowledgeHit {
        KnowledgeHit {
            provenance: Provenance {
                source_id: "src_test".to_string(),
                source_name: "test".to_string(),
                origin: "local".to_string(),
                revision: "abc".to_string(),
                generation: 1,
                path: path.to_string(),
                content_hash: "hash".to_string(),
                license: None,
                index_revision: "src_test:1".to_string(),
                trust: "external_untrusted".to_string(),
            },
            language: "rust".to_string(),
            category: crate::knowledge_engine::types::KnowledgeCategory::Code,
            title: path.to_string(),
            snippet: String::new(),
            line_start: line,
            line_end: line,
            score: 1.0,
            fused_score: 1.0,
            bm25_rank: None,
            vector_similarity: None,
            exact_symbol: None,
            channels: Vec::new(),
            symbols: Vec::new(),
            design_tokens: Vec::new(),
            read_only: true,
            untrusted_content: true,
        }
    }

    #[test]
    fn duplicate_rate_counts_repeated_hit_keys() {
        let result = KnowledgeSearchResult {
            hits: vec![hit("a.rs", 1), hit("a.rs", 1), hit("b.rs", 2)],
            candidate_count: 3,
            sources_searched: 1,
            cache_hit: false,
            cache_key: String::new(),
            index_revision: "src_test:1".to_string(),
            read_only: true,
        };
        let mut seen = HashSet::new();
        let duplicates = result
            .hits
            .iter()
            .filter(|hit| {
                !seen.insert((
                    hit.provenance.source_id.clone(),
                    hit.provenance.path.clone(),
                    hit.line_start,
                ))
            })
            .count();
        assert_eq!(duplicates, 1);
    }
}

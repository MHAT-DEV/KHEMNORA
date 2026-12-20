//! Measurement of context strategies: full history versus selective and
//! hybrid retrieval, by tokens spent and relevant evidence recovered.
//!
//! Also provides standard ranked-retrieval metrics (Recall@k, Precision@k, MRR,
//! NDCG@k) over reproducible ground-truth cases.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::Result;
use crate::models::{Memory, MemoryFilter};
use crate::retrieval::RetrievalQuery;
use crate::tokens::Tokenizer;

/// Retrieval depth used by the two retrieval-based strategies.
const RETRIEVAL_LIMIT: usize = 50;
/// Effectively unbounded listing limit for full history.
const FULL_HISTORY_LIMIT: usize = 1_000_000;

/// Context strategy being measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextStrategy {
    /// Every active memory, most important first, until the budget is full.
    FullHistory,
    /// Hybrid retrieval hits only.
    Selective,
    /// Hybrid retrieval with graph expansion, adaptivity and reranking.
    Hybrid,
}

/// One evaluation case with ground-truth relevant memories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationCase {
    pub name: String,
    pub query: RetrievalQuery,
    pub relevant_memory_ids: Vec<String>,
}

impl EvaluationCase {
    pub fn new(
        name: impl Into<String>,
        query: RetrievalQuery,
        relevant_memory_ids: Vec<String>,
    ) -> Self {
        Self {
            name: name.into(),
            query,
            relevant_memory_ids,
        }
    }
}

/// Measured outcome of one strategy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrategyMetrics {
    pub strategy: ContextStrategy,
    pub tokens_used: usize,
    pub memories_included: usize,
    pub relevant_found: usize,
    pub relevant_total: usize,
    /// Relevant found divided by memories included (0 when nothing included).
    pub precision: f64,
    /// Relevant found divided by relevant total.
    pub recall: f64,
}

/// Side-by-side comparison for one case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub case: String,
    pub token_budget: usize,
    pub metrics: Vec<StrategyMetrics>,
}

impl Store {
    /// Compare full-history, selective and hybrid context strategies for one
    /// case under the same token budget.
    ///
    /// Recall is `0.0` when the case has no relevant memories, and precision is
    /// `0.0` when a strategy includes nothing.
    pub fn evaluate_context_strategies(
        &self,
        case: &EvaluationCase,
        token_budget: usize,
        tokenizer: &dyn Tokenizer,
        embedder: &dyn Embedder,
    ) -> Result<EvaluationReport> {
        let relevant: HashSet<&str> = case
            .relevant_memory_ids
            .iter()
            .map(String::as_str)
            .collect();
        let relevant_total = case.relevant_memory_ids.len();

        // Full history: every active memory, most important then most recent.
        let full_history = {
            let filter = MemoryFilter {
                include_archived: false,
                limit: FULL_HISTORY_LIMIT,
                ..MemoryFilter::default()
            };
            let mut memories = self.list_memories(&filter)?;
            memories.sort_by(|a, b| {
                b.importance
                    .total_cmp(&a.importance)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
                    .then_with(|| a.id.cmp(&b.id))
            });
            memories
        };

        // Selective: plain hybrid retrieval with the case query.
        let selective = self
            .hybrid_search(
                &RetrievalQuery {
                    limit: RETRIEVAL_LIMIT,
                    ..case.query.clone()
                },
                embedder,
            )?
            .hits
            .into_iter()
            .map(|hit| hit.memory)
            .collect::<Vec<_>>();

        // Hybrid: graph expansion, adaptivity and reranking on top.
        let hybrid = self
            .hybrid_search(
                &RetrievalQuery {
                    graph_expand: true,
                    adaptive: true,
                    rerank: true,
                    limit: RETRIEVAL_LIMIT,
                    ..case.query.clone()
                },
                embedder,
            )?
            .hits
            .into_iter()
            .map(|hit| hit.memory)
            .collect::<Vec<_>>();

        let metrics = vec![
            measure_memories(
                ContextStrategy::FullHistory,
                &full_history,
                token_budget,
                tokenizer,
                &relevant,
                relevant_total,
            ),
            measure_memories(
                ContextStrategy::Selective,
                &selective,
                token_budget,
                tokenizer,
                &relevant,
                relevant_total,
            ),
            measure_memories(
                ContextStrategy::Hybrid,
                &hybrid,
                token_budget,
                tokenizer,
                &relevant,
                relevant_total,
            ),
        ];

        Ok(EvaluationReport {
            case: case.name.clone(),
            token_budget,
            metrics,
        })
    }
}

/// Pack memories into a budget in order and score how many relevant ones fit.
fn measure_memories(
    strategy: ContextStrategy,
    memories: &[Memory],
    token_budget: usize,
    tokenizer: &dyn Tokenizer,
    relevant: &HashSet<&str>,
    relevant_total: usize,
) -> StrategyMetrics {
    let mut tokens_used = 0usize;
    let mut memories_included = 0usize;
    let mut relevant_found = 0usize;

    for memory in memories {
        if tokens_used >= token_budget {
            break;
        }
        let remaining = token_budget - tokens_used;
        let count = tokenizer.count(&memory.content);
        if count > remaining {
            // Last memory: keep whatever prefix fits, then stop.
            let truncated = tokenizer.truncate(&memory.content, remaining);
            let truncated_count = tokenizer.count(&truncated);
            if truncated_count > 0 {
                tokens_used += truncated_count;
                memories_included += 1;
                if relevant.contains(memory.id.as_str()) {
                    relevant_found += 1;
                }
            }
            break;
        }
        if count == 0 {
            continue;
        }
        tokens_used += count;
        memories_included += 1;
        if relevant.contains(memory.id.as_str()) {
            relevant_found += 1;
        }
    }

    let precision = if memories_included == 0 {
        0.0
    } else {
        relevant_found as f64 / memories_included as f64
    };
    let recall = if relevant_total == 0 {
        0.0
    } else {
        relevant_found as f64 / relevant_total as f64
    };

    StrategyMetrics {
        strategy,
        tokens_used,
        memories_included,
        relevant_found,
        relevant_total,
        precision,
        recall,
    }
}

// ------------------------------------------------------- ranked retrieval

/// Standard metrics for one ranked list against ground truth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankingMetrics {
    pub k: usize,
    /// Relevant items found in the top k divided by all relevant items.
    pub recall: f64,
    /// Relevant items found in the top k divided by k.
    pub precision: f64,
    /// Reciprocal rank of the first relevant item (0 when none).
    pub mrr: f64,
    /// Normalized discounted cumulative gain over binary relevance.
    pub ndcg: f64,
}

/// Compute Recall@k, Precision@k, MRR and NDCG@k.
///
/// Duplicate ranked ids count once (first position wins). An empty ground truth
/// yields zero recall and NDCG, and `k = 0` yields all-zero metrics.
pub fn ranking_metrics(ranked_ids: &[String], relevant_ids: &[String], k: usize) -> RankingMetrics {
    let relevant: HashSet<&str> = relevant_ids.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let ranked: Vec<&str> = ranked_ids
        .iter()
        .map(String::as_str)
        .filter(|id| seen.insert(*id))
        .take(k)
        .collect();

    if k == 0 || ranked.is_empty() {
        return RankingMetrics {
            k,
            recall: 0.0,
            precision: 0.0,
            mrr: 0.0,
            ndcg: 0.0,
        };
    }

    let hits = ranked.iter().filter(|id| relevant.contains(*id)).count();
    let recall = if relevant.is_empty() {
        0.0
    } else {
        hits as f64 / relevant.len() as f64
    };
    let precision = hits as f64 / k as f64;
    let mrr = ranked
        .iter()
        .position(|id| relevant.contains(id))
        .map(|index| 1.0 / (index + 1) as f64)
        .unwrap_or(0.0);

    let dcg: f64 = ranked
        .iter()
        .enumerate()
        .filter(|(_, id)| relevant.contains(*id))
        .map(|(index, _)| 1.0 / ((index + 2) as f64).log2())
        .sum();
    let ideal_hits = relevant.len().min(k);
    let idcg: f64 = (0..ideal_hits)
        .map(|index| 1.0 / ((index + 2) as f64).log2())
        .sum();
    let ndcg = if idcg > 0.0 { dcg / idcg } else { 0.0 };

    RankingMetrics {
        k,
        recall,
        precision,
        mrr,
        ndcg,
    }
}

/// Ranked metrics for one named case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseRanking {
    pub case: String,
    pub metrics: RankingMetrics,
}

/// Aggregate retrieval quality over a reproducible case set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalEvaluationReport {
    pub k: usize,
    pub cases: Vec<CaseRanking>,
    pub mean_recall: f64,
    pub mean_mrr: f64,
    pub mean_ndcg: f64,
}

impl Store {
    /// Run hybrid retrieval for every case and report ranked metrics.
    ///
    /// The case set is caller-supplied so an evaluation is reproducible from
    /// stored ground truth instead of hidden heuristics.
    pub fn evaluate_retrieval(
        &self,
        cases: &[EvaluationCase],
        embedder: &dyn Embedder,
        k: usize,
    ) -> Result<RetrievalEvaluationReport> {
        let mut rankings = Vec::with_capacity(cases.len());
        for case in cases {
            let result = self.hybrid_search(
                &RetrievalQuery {
                    limit: k.max(1),
                    candidate_pool: k.max(200),
                    ..case.query.clone()
                },
                embedder,
            )?;
            let ranked_ids: Vec<String> =
                result.hits.into_iter().map(|hit| hit.memory.id).collect();
            rankings.push(CaseRanking {
                case: case.name.clone(),
                metrics: ranking_metrics(&ranked_ids, &case.relevant_memory_ids, k),
            });
        }
        let count = rankings.len().max(1) as f64;
        let mean_recall = rankings.iter().map(|r| r.metrics.recall).sum::<f64>() / count;
        let mean_mrr = rankings.iter().map(|r| r.metrics.mrr).sum::<f64>() / count;
        let mean_ndcg = rankings.iter().map(|r| r.metrics.ndcg).sum::<f64>() / count;
        Ok(RetrievalEvaluationReport {
            k,
            cases: rankings,
            mean_recall,
            mean_mrr,
            mean_ndcg,
        })
    }
}

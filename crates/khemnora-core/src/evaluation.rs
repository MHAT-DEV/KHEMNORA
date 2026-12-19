//! Measurement of context strategies: full history versus selective and
//! hybrid retrieval, by tokens spent and relevant evidence recovered.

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

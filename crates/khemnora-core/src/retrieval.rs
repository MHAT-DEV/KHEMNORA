//! Hybrid retrieval over memories: FTS5/BM25, dense vectors, cue anchors,
//! metadata filters and graph expansion, fused into one ranked result.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::db::{memory_sources_for, read_memories, Store};
use crate::embedding::{CosineScorer, Embedder};
use crate::error::Result;
use crate::intelligence::{temporal_state, TemporalState};
use crate::models::{Memory, MemoryKind, MemorySource, VerificationStatus};

/// Reciprocal-rank-fusion smoothing constant.
const RRF_K: f64 = 60.0;
/// Hard cap on any candidate pool, whatever the caller asks for.
const MAX_POOL: usize = 5000;
/// Maximum distinct tokens kept in one FTS5 MATCH expression.
const MAX_FTS_TOKENS: usize = 16;
/// Maximum entities visited by one graph expansion.
const MAX_GRAPH_ENTITIES: usize = 1000;
/// How many fused hits may seed graph expansion.
const MAX_SEED_HITS: usize = 10;
/// Maximum entity rows examined for one query-entity match.
const MAX_QUERY_ENTITY_SCAN: usize = 10_000;
/// Maximum alias rows examined for one query-entity match.
const MAX_QUERY_ALIAS_SCAN: usize = 20_000;
/// Maximum matched entities that may contribute memories to one search.
const MAX_ENTITY_MATCHES: usize = 32;
/// Weight of the entity/alias channel in reciprocal-rank fusion. A named
/// entity match is strong evidence, but it must not outrank a direct lexical
/// or dense hit by itself. It stays below the lexical weight (0.6); a
/// controlled test pins that ordering instead of relying on the comment.
const ENTITY_CHANNEL_WEIGHT: f64 = 0.5;
/// Metadata-filter predicate over `memories m`, with positional parameters
/// starting at `start`.
///
/// Only requested filters are emitted. The previous `? IS NULL OR EXISTS(...)`
/// form made SQLite evaluate correlated subqueries for every row even when the
/// filter was unset, which was the dominant cost of a large-vault search.
pub(crate) fn filter_clause(
    query: &RetrievalQuery,
    start: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    let mut clauses = vec!["1=1".to_string()];
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    let push = |clauses: &mut Vec<String>,
                values: &mut Vec<rusqlite::types::Value>,
                column: &str,
                value: rusqlite::types::Value| {
        values.push(value);
        clauses.push(format!("{column} = ?{}", start + values.len() - 1));
    };

    if !query.include_archived {
        clauses.push("m.archived_at IS NULL".to_string());
    }
    if let Some(kind) = query.kind {
        push(
            &mut clauses,
            &mut values,
            "m.kind",
            rusqlite::types::Value::Text(kind.as_str().to_string()),
        );
    }
    if let Some(verification) = query.verification {
        push(
            &mut clauses,
            &mut values,
            "m.verification",
            rusqlite::types::Value::Text(verification.as_str().to_string()),
        );
    }
    if let Some(tag) = &query.tag {
        values.push(rusqlite::types::Value::Text(tag.clone()));
        clauses.push(format!(
            "EXISTS (SELECT 1 FROM memory_tags mt JOIN tags t ON t.id = mt.tag_id \
             WHERE mt.memory_id = m.id AND t.name = ?{})",
            start + values.len() - 1
        ));
    }
    if let Some(entity) = &query.entity_id {
        values.push(rusqlite::types::Value::Text(entity.clone()));
        clauses.push(format!(
            "EXISTS (SELECT 1 FROM memory_entities me \
             WHERE me.memory_id = m.id AND me.entity_id = ?{})",
            start + values.len() - 1
        ));
    }
    if let Some(valid_at) = &query.valid_at {
        values.push(rusqlite::types::Value::Text(valid_at.clone()));
        let placeholder = start + values.len() - 1;
        clauses.push(format!(
            "(COALESCE(m.valid_from, '') <= ?{placeholder} \
             AND (m.valid_to IS NULL OR m.valid_to >= ?{placeholder}))"
        ));
    }
    (clauses.join(" AND "), values)
}

/// Which relevance channels a search may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    /// Lexical, dense, cue and graph channels fused together.
    #[default]
    Hybrid,
    /// FTS5/BM25, cue and graph only. Works without any embedding model.
    Lexical,
    /// Dense vectors, cue and graph only. Best for paraphrase and cross-lingual
    /// queries when a multilingual model is installed.
    Semantic,
}

impl SearchMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "hybrid" | "" => Some(SearchMode::Hybrid),
            "lexical" | "fts" | "keyword" => Some(SearchMode::Lexical),
            "semantic" | "vector" | "neural" => Some(SearchMode::Semantic),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SearchMode::Hybrid => "hybrid",
            SearchMode::Lexical => "lexical",
            SearchMode::Semantic => "semantic",
        }
    }
}

/// One retrieval request. All filters are optional and combine with AND.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalQuery {
    /// Free-text query, matched by FTS5 and dense vector search.
    pub text: Option<String>,
    pub kind: Option<MemoryKind>,
    pub verification: Option<VerificationStatus>,
    /// Exact tag name.
    pub tag: Option<String>,
    /// Restrict to memories linked to this entity.
    pub entity_id: Option<String>,
    /// Match a cue anchor exactly (case-insensitive).
    pub cue: Option<String>,
    /// RFC 3339 instant; keeps memories valid at that time.
    pub valid_at: Option<String>,
    pub include_archived: bool,
    /// Expand results through entities of the top hits.
    pub graph_expand: bool,
    /// Expand only when the first pass returns fewer than `limit` hits.
    pub adaptive: bool,
    /// Attach evidence sources to each hit.
    pub include_sources: bool,
    /// Apply provenance/confidence/importance weighting after fusion.
    pub rerank: bool,
    /// Maximum hits returned.
    pub limit: usize,
    /// Maximum per-channel candidate pool.
    pub candidate_pool: usize,
    /// Use the ANN dense channel when a consistent index exists. Exact search
    /// is always the fallback.
    ///
    /// Off by default: Phase 10 measured ANN generation as slower than the
    /// bounded exact path at 10K, 100K and 1M. Callers opt in explicitly.
    #[serde(default = "default_false")]
    pub use_ann: bool,
    /// Relevance channels to use.
    #[serde(default)]
    pub mode: SearchMode,
    /// Cosine floor for the dense channel. `None` keeps every positive match.
    #[serde(default)]
    pub min_similarity: Option<f64>,
    /// Drop hits whose normalized content repeats an earlier hit.
    #[serde(default)]
    pub deduplicate: bool,
    /// Diversify the final ranking with maximal marginal relevance over
    /// content overlap, so near-identical memories do not fill the page.
    #[serde(default)]
    pub diversify: bool,
}

fn default_false() -> bool {
    false
}

impl Default for RetrievalQuery {
    fn default() -> Self {
        Self {
            text: None,
            kind: None,
            verification: None,
            tag: None,
            entity_id: None,
            cue: None,
            valid_at: None,
            include_archived: false,
            graph_expand: false,
            adaptive: false,
            include_sources: false,
            rerank: false,
            limit: 10,
            candidate_pool: 200,
            use_ann: false,
            mode: SearchMode::Hybrid,
            min_similarity: None,
            deduplicate: false,
            diversify: false,
        }
    }
}

impl RetrievalQuery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn for_text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
}

/// One ranked memory with its channel contributions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalHit {
    pub memory: Memory,
    /// Normalized fused score in `0.0..=1.0` (best hit is 1.0 before rerank).
    pub score: f64,
    /// Contributing channels: `fts`, `vector`, `cue`, `graph`, `filter`.
    pub channels: Vec<String>,
    /// Raw FTS5 BM25 rank (lower is better).
    pub fts_rank: Option<f64>,
    /// Cosine similarity from the dense vector channel.
    pub vector_similarity: Option<f64>,
    /// Graph proximity score.
    pub graph_score: Option<f64>,
    /// Entity names or aliases from the query that are linked to this memory.
    #[serde(default)]
    pub entity_matches: Vec<String>,
    /// Evidence sources, populated when `include_sources` is set.
    pub sources: Vec<MemorySource>,
}

impl RetrievalHit {
    /// Human-readable reasons for this hit's rank.
    ///
    /// It reports only measured channel contributions and stored facts about
    /// the memory; it never invents a reranker, a model score or a confidence.
    pub fn explanation(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if let Some(rank) = self.fts_rank {
            reasons.push(format!("keyword match (BM25 rank {rank:.2})"));
        }
        if let Some(similarity) = self.vector_similarity {
            reasons.push(format!("semantic similarity {similarity:.3}"));
        }
        if !self.entity_matches.is_empty() {
            reasons.push(format!(
                "shared entities: {}",
                self.entity_matches.join(", ")
            ));
        }
        if let Some(score) = self.graph_score {
            reasons.push(format!("knowledge graph proximity {score:.2}"));
        }
        match temporal_state(&self.memory, &crate::now_rfc3339()) {
            TemporalState::Archived => reasons.push("archived".to_string()),
            TemporalState::Future => reasons.push(
                self.memory
                    .valid_from
                    .as_deref()
                    .map(|from| format!("not valid yet (valid from {from})"))
                    .unwrap_or_else(|| "not valid yet".to_string()),
            ),
            TemporalState::Expired => reasons.push(
                self.memory
                    .valid_to
                    .as_deref()
                    .map(|to| format!("expired (valid until {to})"))
                    .unwrap_or_else(|| "expired".to_string()),
            ),
            TemporalState::Active => {
                if self.memory.valid_from.is_some() || self.memory.valid_to.is_some() {
                    reasons.push("currently valid".to_string());
                }
            }
        }
        match self.memory.verification {
            VerificationStatus::Verified => reasons.push("verification: verified".to_string()),
            VerificationStatus::UserProvided => {
                reasons.push("verification: user-provided".to_string())
            }
            VerificationStatus::Conflicting => {
                reasons.push("verification: conflicting (sources disagree)".to_string())
            }
            VerificationStatus::Outdated => reasons.push("verification: outdated".to_string()),
            VerificationStatus::Inference
            | VerificationStatus::AiGenerated
            | VerificationStatus::Unverified => {}
        }
        if !self.sources.is_empty() {
            reasons.push(format!(
                "{} attached evidence source(s)",
                self.sources.len()
            ));
        }
        if self.channels.iter().any(|channel| channel == "cue") {
            reasons.push("matched a cue anchor".to_string());
        }
        if self.channels.iter().any(|channel| channel == "filter") {
            reasons.push("matched the metadata filter".to_string());
        }
        if reasons.is_empty() {
            reasons.push("ranked by the fused candidate score".to_string());
        }
        reasons.push(format!("fused score {:.3}", self.score));
        reasons
    }
}

/// Complete retrieval response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalResult {
    pub hits: Vec<RetrievalHit>,
    /// Number of memories that passed the metadata filters.
    pub candidate_count: usize,
    /// Entity ids used for graph expansion.
    pub expanded_entities: Vec<String>,
    /// True when adaptive mode triggered a second pass.
    pub adaptive_expanded: bool,
    /// The dense channel was served by the ANN index.
    #[serde(default)]
    pub ann_used: bool,
    /// Why the exact dense scan was used instead, when ANN was requested.
    #[serde(default)]
    pub ann_fallback: Option<String>,
    /// Vectors examined by the ANN dense channel.
    #[serde(default)]
    pub ann_scanned: usize,
    /// Centroid lists probed by the ANN dense channel.
    #[serde(default)]
    pub ann_nprobe: usize,
    /// New candidate ids contributed by ANN beyond the other channels.
    #[serde(default)]
    pub ann_added: usize,
    /// Wall time spent in ANN candidate generation.
    #[serde(default)]
    pub ann_ms: u64,
}

#[derive(Debug, Default)]
struct AnnDiagnostics {
    used: bool,
    fallback: Option<String>,
    scanned: usize,
    nprobe: usize,
    added: usize,
    ms: u64,
}

/// Output of the entity/alias channel: scored memories and the matched entity
/// labels per memory.
type EntityChannel = (Vec<(String, f64)>, HashMap<String, Vec<String>>);

/// Output of the graph channel: scored memories and the entities visited.
struct GraphChannelOutput {
    entries: Vec<(String, f64)>,
    visited_entities: Vec<String>,
}

/// Accumulated per-memory fusion state.
#[derive(Debug, Default)]
struct FusedEntry {
    /// Raw reciprocal-rank-fusion score.
    score: f64,
    channels: BTreeSet<&'static str>,
    fts_rank: Option<f64>,
    vector_similarity: Option<f64>,
    graph_score: Option<f64>,
}

impl Store {
    /// Run a hybrid retrieval query. The search index should be fresh; call
    /// [`Store::reindex`] first when authoritative memories changed.
    pub fn hybrid_search(
        &self,
        query: &RetrievalQuery,
        embedder: &dyn Embedder,
    ) -> Result<RetrievalResult> {
        let pool = query.limit.max(query.candidate_pool).clamp(1, MAX_POOL);
        let profile = std::env::var_os("KHEMNORA_RETRIEVAL_PROFILE").is_some();
        let mut mark = std::time::Instant::now();
        let mut timings: Vec<(&str, u128)> = Vec::new();
        let lap =
            |name: &'static str, mark: &mut std::time::Instant, timings: &mut Vec<(&str, u128)>| {
                if profile {
                    timings.push((name, mark.elapsed().as_micros()));
                    *mark = std::time::Instant::now();
                }
            };

        // 1. Base candidate set: metadata filters only, never full contents.
        //    The recency-ordered base is bounded, so lexical, cue and ANN
        //    matches are added from their own indexed queries below. Otherwise
        //    an older memory that matches perfectly could never be retrieved
        //    once the vault outgrows the pool.
        let lexical = query.mode != SearchMode::Semantic;
        let semantic = query.mode != SearchMode::Lexical;
        let fts_entries = match query.text.as_deref() {
            Some(text) if lexical => self.fts_scope_channel(text, query, pool)?,
            _ => Vec::new(),
        };
        lap("fts", &mut mark, &mut timings);
        let cue_entries = match query.cue.as_deref() {
            Some(cue) => self.cue_scope_channel(cue, query, pool)?,
            None => Vec::new(),
        };
        let (ann_ids, mut ann) = match query.text.as_deref() {
            Some(text) if query.use_ann && semantic => {
                self.ann_candidates(text, query, embedder, pool)
            }
            _ => (Vec::new(), AnnDiagnostics::default()),
        };
        lap("ann", &mut mark, &mut timings);

        let mut candidates = self.retrieval_candidates(query, pool)?;
        lap("base candidates", &mut mark, &mut timings);
        let mut seen: HashSet<String> = candidates.iter().cloned().collect();
        for id in fts_entries
            .iter()
            .chain(cue_entries.iter())
            .map(|(id, _)| id)
        {
            if seen.insert(id.clone()) {
                candidates.push(id.clone());
            }
        }
        for id in &ann_ids {
            if seen.insert(id.clone()) {
                candidates.push(id.clone());
                ann.added += 1;
            }
        }
        let candidate_count = candidates.len();
        if candidates.is_empty() || query.limit == 0 {
            return Ok(RetrievalResult {
                hits: Vec::new(),
                candidate_count,
                expanded_entities: Vec::new(),
                adaptive_expanded: false,
                ann_used: ann.used,
                ann_fallback: ann.fallback,
                ann_scanned: ann.scanned,
                ann_nprobe: ann.nprobe,
                ann_added: ann.added,
                ann_ms: ann.ms,
            });
        }
        let candidate_set: HashSet<&str> = candidates.iter().map(String::as_str).collect();

        // Entity/alias channel: a query that names an entity, or one of its
        // aliases, also retrieves the memories linked to it. It needs no
        // embedding model and never merges or invents entities.
        let (entity_entries, entity_labels) = match query.text.as_deref() {
            Some(text) => self.entity_query_channel(text, query, pool)?,
            None => (Vec::new(), HashMap::new()),
        };

        // 2-4. Lexical, exact dense and cue channels. ANN only proposes
        // candidates; the dense score is always exact cosine over them.
        let mut channels: Vec<(&'static str, Vec<(String, f64)>)> = Vec::new();
        if let Some(text) = query.text.as_deref() {
            if lexical {
                channels.push(("fts", fts_entries));
            }
            if semantic {
                channels.push((
                    "vector",
                    self.vector_channel(
                        text,
                        embedder,
                        &candidate_set,
                        pool,
                        query.min_similarity,
                    )?,
                ));
            }
        }
        lap("vector", &mut mark, &mut timings);
        if query.cue.is_some() {
            channels.push(("cue", cue_entries));
        }
        if !entity_entries.is_empty() {
            channels.push(("entity", entity_entries));
        }
        let filter_only = query.text.is_none() && query.cue.is_none() && query.entity_id.is_none();
        if filter_only {
            channels.push((
                "filter",
                candidates.iter().map(|id| (id.clone(), 0.0f64)).collect(),
            ));
        }

        // First pass fusion, needed to decide graph seeding and adaptivity.
        let mut fused: HashMap<String, FusedEntry> = HashMap::new();
        for (name, entries) in &channels {
            fuse_channel(&mut fused, name, entries);
        }

        // 5. Graph channel.
        let mut expanded_entities: Vec<String> = Vec::new();
        let mut adaptive_expanded = false;
        let first_pass_count = fused.len();
        let mut seed_entities: BTreeSet<String> = BTreeSet::new();
        let mut graph_depth = 1usize;
        match query.entity_id.as_deref() {
            Some(entity_id) => {
                seed_entities.insert(entity_id.to_string());
            }
            None => {
                let adaptive_trigger = query.adaptive && first_pass_count < query.limit;
                if adaptive_trigger {
                    graph_depth = 2;
                }
                if query.graph_expand || adaptive_trigger {
                    let seed_count = MAX_SEED_HITS.min(query.limit.max(1));
                    for memory_id in top_fused_ids(&fused, seed_count) {
                        for entity in self.memory_entities(&memory_id)? {
                            seed_entities.insert(entity.id);
                        }
                    }
                }
                // Only report the second pass when it actually runs.
                if adaptive_trigger && !seed_entities.is_empty() {
                    adaptive_expanded = true;
                }
            }
        }
        if !seed_entities.is_empty() {
            let seeds: Vec<String> = seed_entities.into_iter().collect();
            let output = self.graph_channel(&seeds, graph_depth, &candidate_set, pool)?;
            expanded_entities.extend(output.visited_entities);
            fuse_channel(&mut fused, "graph", &output.entries);
        }
        expanded_entities.sort();
        expanded_entities.dedup();

        if fused.is_empty() {
            return Ok(RetrievalResult {
                hits: Vec::new(),
                candidate_count,
                expanded_entities,
                adaptive_expanded,
                ann_used: ann.used,
                ann_fallback: ann.fallback,
                ann_scanned: ann.scanned,
                ann_nprobe: ann.nprobe,
                ann_added: ann.added,
                ann_ms: ann.ms,
            });
        }

        // 6. Normalize fused scores against the best hit.
        let best = fused
            .values()
            .map(|entry| entry.score)
            .fold(0.0f64, f64::max);
        let normalize = |score: f64| if best > 0.0 { score / best } else { 0.0 };

        let mut ranked: Vec<(String, FusedEntry)> = fused.into_iter().collect();
        ranked.sort_by(|a, b| {
            normalize(b.1.score)
                .total_cmp(&normalize(a.1.score))
                .then_with(|| a.0.cmp(&b.0))
        });
        if !query.rerank {
            // Deduplication and diversification need spare candidates to
            // backfill the page after dropping near-identical hits.
            let materialize = if query.deduplicate || query.diversify {
                query.limit.saturating_mul(3).max(query.limit)
            } else {
                query.limit
            };
            ranked.truncate(materialize);
        }

        // 7-9. Materialize hits, rerank when asked, attach sources.
        // Reranking inspects every fused candidate, so rows are loaded in
        // batches rather than one query per id.
        let ids: Vec<String> = ranked
            .iter()
            .map(|(memory_id, _)| memory_id.clone())
            .collect();
        let mut loaded = read_memories(&self.conn, &ids)?;
        let mut sources_by_memory = if query.include_sources {
            memory_sources_for(&self.conn, &ids)?
        } else {
            HashMap::new()
        };
        let mut hits = Vec::new();
        for (memory_id, entry) in ranked {
            let Some(memory) = loaded.remove(&memory_id) else {
                continue;
            };
            let mut score = normalize(entry.score);
            if query.rerank {
                score = (score * trust_factor(&memory)).clamp(0.0, 1.0);
            }
            let sources = sources_by_memory.remove(&memory_id).unwrap_or_default();
            hits.push(RetrievalHit {
                memory,
                score,
                channels: entry.channels.iter().map(|c| (*c).to_string()).collect(),
                fts_rank: entry.fts_rank,
                vector_similarity: entry.vector_similarity,
                graph_score: entry.graph_score,
                entity_matches: entity_labels.get(&memory_id).cloned().unwrap_or_default(),
                sources,
            });
        }
        if query.rerank {
            hits.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.memory.id.cmp(&b.memory.id))
            });
        }
        hits = refine_hits(hits, query.limit, query.deduplicate, query.diversify);
        lap("materialize", &mut mark, &mut timings);
        if profile {
            eprintln!("retrieval profile: {timings:?}");
        }

        Ok(RetrievalResult {
            hits,
            candidate_count,
            expanded_entities,
            adaptive_expanded,
            ann_used: ann.used,
            ann_fallback: ann.fallback,
            ann_scanned: ann.scanned,
            ann_nprobe: ann.nprobe,
            ann_added: ann.added,
            ann_ms: ann.ms,
        })
    }

    /// ANN candidate generation. Never fails the search: an unavailable index
    /// returns no ids plus a diagnostic reason, and the exact channels continue.
    fn ann_candidates(
        &self,
        text: &str,
        query: &RetrievalQuery,
        embedder: &dyn Embedder,
        pool: usize,
    ) -> (Vec<String>, AnnDiagnostics) {
        let mut diagnostics = AnnDiagnostics::default();
        let started = std::time::Instant::now();
        let outcome = crate::ann::search(&self.conn, embedder, text, query, pool, None);
        diagnostics.ms = started.elapsed().as_millis() as u64;
        match outcome {
            Ok(crate::ann::AnnSearch::Hits {
                ids,
                scanned_vectors,
                nprobe,
            }) => {
                diagnostics.used = true;
                diagnostics.scanned = scanned_vectors;
                diagnostics.nprobe = nprobe;
                // Adaptive widening: probe more lists when the first pass is
                // short. The first result is kept if the retry cannot improve.
                if query.adaptive && ids.len() < query.limit {
                    if let Ok(crate::ann::AnnSearch::Hits {
                        ids: wider,
                        scanned_vectors,
                        nprobe,
                    }) = crate::ann::search(
                        &self.conn,
                        embedder,
                        text,
                        query,
                        pool,
                        Some(nprobe.saturating_mul(2)),
                    ) {
                        if wider.len() > ids.len() {
                            return (
                                wider,
                                AnnDiagnostics {
                                    used: true,
                                    fallback: None,
                                    scanned: scanned_vectors,
                                    nprobe,
                                    added: 0,
                                    ms: diagnostics.ms,
                                },
                            );
                        }
                    }
                }
                (ids, diagnostics)
            }
            Ok(crate::ann::AnnSearch::Unavailable(reason)) => {
                diagnostics.fallback = Some(reason);
                (Vec::new(), diagnostics)
            }
            Err(error) => {
                diagnostics.fallback = Some(format!("ANN error: {error}"));
                (Vec::new(), diagnostics)
            }
        }
    }

    /// Filtered memory ids ordered by importance then recency.
    fn retrieval_candidates(&self, query: &RetrievalQuery, pool: usize) -> Result<Vec<String>> {
        let (filter, mut values) = filter_clause(query, 1);
        let limit_placeholder = values.len() + 1;
        values.push(rusqlite::types::Value::Integer(pool as i64));
        // The planner prefers the archived index and then sorts the vault.
        // The partial index is guaranteed by migration v6 and matches this
        // ordering exactly, so name it for the active-only case.
        let selective = query.kind.is_some()
            || query.verification.is_some()
            || query.tag.is_some()
            || query.entity_id.is_some()
            || query.valid_at.is_some();
        let index_hint = if query.include_archived || selective {
            ""
        } else {
            " INDEXED BY idx_memories_active_importance"
        };
        let sql = format!(
            "SELECT m.id FROM memories m{index_hint} WHERE {filter} \
             ORDER BY m.importance DESC, m.updated_at DESC, m.id \
             LIMIT ?{limit_placeholder}"
        );
        if std::env::var_os("KHEMNORA_RETRIEVAL_PROFILE").is_some() {
            let plan_sql = format!("EXPLAIN QUERY PLAN {sql}");
            let mut plan_stmt = self.conn.prepare(&plan_sql)?;
            let plan: Vec<String> = plan_stmt
                .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                    row.get::<_, String>(3)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            eprintln!("base candidate plan: {plan:?}");
        }
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, String>(0)
        })?;
        let mut ids = Vec::new();
        for row in rows {
            ids.push(row?);
        }
        Ok(ids)
    }

    /// FTS5/BM25 channel over the whole filtered scope, independent of the
    /// recency-bounded base candidate set. Returns `(memory_id, rank)` best-first.
    fn fts_scope_channel(
        &self,
        text: &str,
        query: &RetrievalQuery,
        pool: usize,
    ) -> Result<Vec<(String, f64)>> {
        let Some(expression) = fts_match_expression(text) else {
            return Ok(Vec::new());
        };
        // First pass: rank the FTS matches (cheap), then apply metadata filters
        // to that bounded set. Filtering all matches first made this channel
        // grow with the number of matches, not with the result size.
        let run = |bounded: bool| -> Result<Vec<(String, f64)>> {
            let (filter, mut values) = filter_clause(query, 1);
            let expression_placeholder = values.len() + 1;
            values.push(rusqlite::types::Value::Text(expression.clone()));
            let limit_placeholder = values.len() + 1;
            values.push(rusqlite::types::Value::Integer(pool as i64));
            let sql = if bounded {
                format!(
                    "WITH matched AS (SELECT memory_id, rank FROM memory_fts \
                     WHERE memory_fts MATCH ?{expression_placeholder} \
                     ORDER BY rank, memory_id LIMIT ?{limit_placeholder}) \
                     SELECT matched.memory_id, matched.rank FROM matched \
                     JOIN memories m ON m.id = matched.memory_id WHERE {filter}"
                )
            } else {
                format!(
                    "SELECT memory_fts.memory_id, memory_fts.rank FROM memory_fts \
                     JOIN memories m ON m.id = memory_fts.memory_id \
                     WHERE memory_fts MATCH ?{expression_placeholder} AND {filter} \
                     ORDER BY memory_fts.rank, memory_fts.memory_id LIMIT ?{limit_placeholder}"
                )
            };
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
            })?;
            let mut seen = HashSet::new();
            let mut entries = Vec::new();
            for row in rows {
                let (memory_id, rank) = row?;
                if seen.insert(memory_id.clone()) {
                    entries.push((memory_id, rank));
                }
            }
            Ok(entries)
        };

        let mut entries = run(true)?;
        // Selective filters can remove most of the top matches; fall back to
        // the full join only when the bounded pass is short.
        if entries.len() < query.limit.min(pool) {
            let full = run(false)?;
            if full.len() > entries.len() {
                entries = full;
            }
        }
        Ok(entries)
    }

    /// Dense vector channel. Returns `(memory_id, cosine similarity)` best-first.
    fn vector_channel(
        &self,
        text: &str,
        embedder: &dyn Embedder,
        candidates: &HashSet<&str>,
        pool: usize,
        min_similarity: Option<f64>,
    ) -> Result<Vec<(String, f64)>> {
        let profile = std::env::var_os("KHEMNORA_RETRIEVAL_PROFILE").is_some();
        let mut mark = std::time::Instant::now();
        // Asymmetric models (E5, Nomic) need their query instruction here.
        let query_vector = embedder.embed_query(text);
        let embed_us = mark.elapsed().as_micros();
        let floor = min_similarity.unwrap_or(0.0).max(0.0);
        mark = std::time::Instant::now();
        if query_vector.is_empty() || candidates.is_empty() {
            return Ok(Vec::new());
        }
        // Materialize the bounded candidate set so SQLite reads only those
        // embedding blobs. Scanning every stored vector and discarding
        // non-candidates afterwards was the dominant 1M cost in Phase 9.
        self.conn.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS retrieval_candidates_tmp (id TEXT PRIMARY KEY);
             DELETE FROM retrieval_candidates_tmp;",
        )?;
        {
            // One multi-row insert instead of one autocommit statement per id.
            let placeholders = (1..=candidates.len())
                .map(|index| format!("(?{index})"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut insert = self.conn.prepare(&format!(
                "INSERT OR IGNORE INTO retrieval_candidates_tmp (id) VALUES {placeholders}"
            ))?;
            insert.execute(rusqlite::params_from_iter(candidates.iter().copied()))?;
        }
        let temp_us = mark.elapsed().as_micros();
        mark = std::time::Instant::now();
        let vector_sql = "SELECT e.memory_id, e.dim, e.vector FROM retrieval_candidates_tmp c \
             CROSS JOIN memory_embeddings e \
             WHERE e.memory_id = c.id AND e.model = ?1";
        if profile {
            let mut plan_stmt = self
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {vector_sql}"))?;
            let plan: Vec<String> = plan_stmt
                .query_map(params![embedder.model_id()], |row| row.get::<_, String>(3))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            eprintln!("vector plan: {plan:?}");
        }
        let mut stmt = self.conn.prepare(vector_sql)?;
        let mut rows = stmt.query(params![embedder.model_id()])?;
        let scorer = CosineScorer::new(&query_vector);
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let dim: i64 = row.get(1)?;
            if dim.max(0) as usize != query_vector.len() {
                continue;
            }
            // Borrow the blob from SQLite and score it without a copy.
            let similarity = scorer.similarity_le_bytes(crate::db::blob_column(row, 2)?);
            if similarity > 0.0 && similarity >= floor {
                entries.push((row.get::<_, String>(0)?, similarity));
            }
        }
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries.truncate(pool);
        if profile {
            eprintln!(
                "vector profile: embed {embed_us} us, temp {temp_us} us, score {} us ({} candidates, {} entries)",
                mark.elapsed().as_micros(),
                candidates.len(),
                entries.len()
            );
        }
        Ok(entries)
    }

    /// Cue-anchor channel over the whole filtered scope, most important first.
    fn cue_scope_channel(
        &self,
        cue: &str,
        query: &RetrievalQuery,
        pool: usize,
    ) -> Result<Vec<(String, f64)>> {
        let (filter, mut values) = filter_clause(query, 1);
        let cue_placeholder = values.len() + 1;
        values.push(rusqlite::types::Value::Text(cue.to_string()));
        let limit_placeholder = values.len() + 1;
        values.push(rusqlite::types::Value::Integer(pool as i64));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.id FROM memories m \
             WHERE EXISTS (SELECT 1 FROM json_each(m.cue_anchors_json) \
                           WHERE lower(value) = lower(?{cue_placeholder})) AND {filter} \
             ORDER BY m.importance DESC, m.updated_at DESC, m.id \
             LIMIT ?{limit_placeholder}"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            row.get::<_, String>(0)
        })?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|id| (id, 0.0))
            .collect())
    }

    /// Graph channel. Walks `depth` hops from the seeds and scores linked
    /// memories by proximity (`1 / (1 + distance)`), keeping the best score per
    /// memory. Returns the scored entries and every entity visited.
    fn graph_channel(
        &self,
        seeds: &[String],
        depth: usize,
        candidates: &HashSet<&str>,
        pool: usize,
    ) -> Result<GraphChannelOutput> {
        let mut visited: BTreeSet<String> = BTreeSet::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        for seed in seeds {
            if visited.insert(seed.clone()) {
                queue.push_back((seed.clone(), 0));
            }
        }

        let mut scores: HashMap<String, f64> = HashMap::new();
        // Candidates already encode the archive policy, so graph expansion must
        // not apply a second, stricter one (entity_memories excludes archived).
        let mut linked = self
            .conn
            .prepare("SELECT DISTINCT memory_id FROM memory_entities WHERE entity_id = ?1")?;
        while let Some((entity_id, distance)) = queue.pop_front() {
            let proximity = 1.0 / (1.0 + distance as f64);
            let rows = linked.query_map([&entity_id], |row| row.get::<_, String>(0))?;
            for row in rows {
                let memory_id = row?;
                if !candidates.contains(memory_id.as_str()) {
                    continue;
                }
                let entry = scores.entry(memory_id).or_insert(0.0);
                if proximity > *entry {
                    *entry = proximity;
                }
            }
            if distance >= depth {
                continue;
            }
            for relationship in self.relationships_for(&entity_id)? {
                let other = if relationship.from_entity_id == entity_id {
                    relationship.to_entity_id
                } else {
                    relationship.from_entity_id
                };
                if !visited.contains(&other) && visited.len() < MAX_GRAPH_ENTITIES {
                    visited.insert(other.clone());
                    queue.push_back((other, distance + 1));
                }
            }
        }

        let mut entries: Vec<(String, f64)> = scores.into_iter().collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries.truncate(pool);
        Ok(GraphChannelOutput {
            entries,
            visited_entities: visited.into_iter().collect(),
        })
    }

    /// Entity/alias channel: memories linked to entities named in the query.
    ///
    /// The entity and alias scans are bounded and deterministic, merged entities
    /// are skipped (their memories belong to the redirect target), and the
    /// returned labels are the matched names for the hit explanation. It works
    /// without an embedding model.
    fn entity_query_channel(
        &self,
        text: &str,
        query: &RetrievalQuery,
        pool: usize,
    ) -> Result<EntityChannel> {
        let folded = crate::knowledge::fold_for_match(text);
        if folded.trim().is_empty() || pool == 0 {
            return Ok((Vec::new(), HashMap::new()));
        }

        // Longest matched term per entity: a specific name beats a shorter
        // alias, and the label shown to the user is the term that matched.
        let mut best: HashMap<String, (String, usize)> = HashMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT id, name FROM entities WHERE merged_into IS NULL \
                 ORDER BY id LIMIT ?1",
            )?;
            let rows = stmt.query_map([MAX_QUERY_ENTITY_SCAN as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, name) = row?;
                if let Some(length) = matched_term_length(&folded, &name) {
                    match best.get_mut(&id) {
                        Some(entry) if entry.1 >= length => {}
                        Some(entry) => *entry = (name, length),
                        None => {
                            best.insert(id, (name, length));
                        }
                    }
                }
            }
        }
        {
            let mut stmt = self.conn.prepare(
                "SELECT a.entity_id, a.alias FROM entity_aliases a \
                 JOIN entities e ON e.id = a.entity_id \
                 WHERE e.merged_into IS NULL \
                 ORDER BY a.entity_id, a.normalized_alias LIMIT ?1",
            )?;
            let rows = stmt.query_map([MAX_QUERY_ALIAS_SCAN as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, alias) = row?;
                if let Some(length) = matched_term_length(&folded, &alias) {
                    match best.get_mut(&id) {
                        Some(entry) if entry.1 >= length => {}
                        Some(entry) => *entry = (alias, length),
                        None => {
                            best.insert(id, (alias, length));
                        }
                    }
                }
            }
        }
        if best.is_empty() {
            return Ok((Vec::new(), HashMap::new()));
        }

        let mut matched: Vec<(String, String, usize)> = best
            .into_iter()
            .map(|(id, (label, length))| (id, label, length))
            .collect();
        matched.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        matched.truncate(MAX_ENTITY_MATCHES);

        // Entity ids occupy ?1..?n, so the filter clause starts after them and
        // its values must be bound in that same order.
        let (filter, filter_values) = filter_clause(query, matched.len() + 1);
        let placeholders = (1..=matched.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut values: Vec<rusqlite::types::Value> = matched
            .iter()
            .map(|(entity_id, _, _)| rusqlite::types::Value::Text(entity_id.clone()))
            .collect();
        values.extend(filter_values);
        let limit_placeholder = values.len() + 1;
        values.push(rusqlite::types::Value::Integer(pool as i64));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT m.id FROM memories m WHERE EXISTS (\
               SELECT 1 FROM memory_entities me \
               WHERE me.memory_id = m.id AND me.entity_id IN ({placeholders})\
             ) AND {filter} \
             ORDER BY m.importance DESC, m.updated_at DESC, m.id \
             LIMIT ?{limit_placeholder}"
        ))?;
        let memory_ids: Vec<String> = stmt
            .query_map(rusqlite::params_from_iter(values), |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if memory_ids.is_empty() {
            return Ok((Vec::new(), HashMap::new()));
        }

        let mut labels: HashMap<String, BTreeSet<String>> = HashMap::new();
        {
            let entity_placeholders = (1..=matched.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            let memory_start = matched.len() + 1;
            let memory_placeholders = (memory_start..memory_start + memory_ids.len())
                .map(|index| format!("?{index}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut params_values: Vec<rusqlite::types::Value> = matched
                .iter()
                .map(|(entity_id, _, _)| rusqlite::types::Value::Text(entity_id.clone()))
                .collect();
            params_values.extend(memory_ids.iter().cloned().map(rusqlite::types::Value::Text));
            let mut stmt = self.conn.prepare(&format!(
                "SELECT memory_id, entity_id FROM memory_entities \
                 WHERE entity_id IN ({entity_placeholders}) \
                 AND memory_id IN ({memory_placeholders})"
            ))?;
            let labels_by_entity: HashMap<&str, &str> = matched
                .iter()
                .map(|(id, label, _)| (id.as_str(), label.as_str()))
                .collect();
            let rows = stmt.query_map(rusqlite::params_from_iter(params_values), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (memory_id, entity_id) = row?;
                if let Some(label) = labels_by_entity.get(entity_id.as_str()) {
                    labels
                        .entry(memory_id)
                        .or_default()
                        .insert((*label).to_string());
                }
            }
        }

        let mut entries: Vec<(String, f64)> = memory_ids
            .into_iter()
            .map(|memory_id| {
                let count = labels.get(&memory_id).map(|set| set.len()).unwrap_or(0) as f64;
                (memory_id, count)
            })
            .collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let labels: HashMap<String, Vec<String>> = labels
            .into_iter()
            .map(|(memory_id, set)| (memory_id, set.into_iter().take(3).collect()))
            .collect();
        Ok((entries, labels))
    }
}

/// Length of `term` when it occurs in `haystack` as a meaningful match.
///
/// ASCII terms respect word boundaries so `AI` never matches inside `said`;
/// unspaced scripts (Thai, CJK) are matched as substrings, which is the only
/// available boundary there. One-character terms are ignored as noise.
fn matched_term_length(haystack: &str, term: &str) -> Option<usize> {
    let normalized = crate::knowledge::fold_for_match(term);
    let normalized = normalized.trim();
    if normalized.chars().count() < 2 {
        return None;
    }
    if normalized.is_ascii() {
        contains_ascii_term(haystack, normalized).then_some(normalized.len())
    } else if haystack.contains(normalized) {
        Some(normalized.chars().count())
    } else {
        None
    }
}

/// ASCII term match that respects word boundaries.
fn contains_ascii_term(haystack: &str, term: &str) -> bool {
    let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
    let mut start = 0usize;
    while let Some(position) = haystack[start..].find(term) {
        let absolute = start + position;
        let before = haystack[..absolute].chars().next_back();
        let after = haystack[absolute + term.len()..].chars().next();
        if boundary(before) && boundary(after) {
            return true;
        }
        start = absolute + term.len().max(1);
    }
    false
}

/// Content units for overlap comparison: words plus Thai bigram phrases.
fn content_units(text: &str) -> HashSet<String> {
    crate::text::search_units(text)
        .into_iter()
        .map(|unit| match unit {
            crate::text::SearchUnit::Token(token) => token.to_lowercase(),
            crate::text::SearchUnit::Prefix(token) => token.to_lowercase(),
            crate::text::SearchUnit::Phrase(tokens) => tokens.join("").to_lowercase(),
            crate::text::SearchUnit::Balanced(groups) => groups
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("")
                .to_lowercase(),
        })
        .collect()
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        intersection / union
    }
}

/// Optional near-duplicate removal and maximal-marginal-relevance selection.
///
/// Both are deterministic: ties keep the higher original rank, then the lower
/// memory id. With neither flag set this is a plain truncation.
fn refine_hits(
    hits: Vec<RetrievalHit>,
    limit: usize,
    deduplicate: bool,
    diversify: bool,
) -> Vec<RetrievalHit> {
    if limit == 0 {
        return Vec::new();
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut pool: Vec<RetrievalHit> = Vec::new();
    for hit in hits {
        let key = hit
            .memory
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if deduplicate && !seen.insert(key) {
            continue;
        }
        pool.push(hit);
    }
    if !diversify {
        pool.truncate(limit);
        return pool;
    }

    let units: Vec<HashSet<String>> = pool
        .iter()
        .map(|hit| content_units(&hit.memory.content))
        .collect();
    let scores: Vec<f64> = pool.iter().map(|hit| hit.score).collect();
    let mut slots: Vec<Option<RetrievalHit>> = pool.into_iter().map(Some).collect();
    let mut remaining: Vec<usize> = (0..slots.len()).collect();
    let mut chosen: Vec<usize> = Vec::new();
    while chosen.len() < limit && !remaining.is_empty() {
        let mut best_position = 0usize;
        let mut best_score = f64::NEG_INFINITY;
        for (position, index) in remaining.iter().enumerate() {
            let redundancy = chosen
                .iter()
                .map(|chosen| jaccard(&units[*index], &units[*chosen]))
                .fold(0.0f64, f64::max);
            let score = 0.7 * scores[*index] - 0.3 * redundancy;
            let better = score > best_score + 1e-12
                || ((score - best_score).abs() <= 1e-12 && *index < remaining[best_position]);
            if better {
                best_score = score;
                best_position = position;
            }
        }
        let index = remaining.remove(best_position);
        chosen.push(index);
    }
    chosen
        .into_iter()
        .filter_map(|index| slots[index].take())
        .collect()
}

/// Add one ranked channel to the fusion map using reciprocal rank fusion.
fn fuse_channel(
    fused: &mut HashMap<String, FusedEntry>,
    name: &'static str,
    entries: &[(String, f64)],
) {
    for (index, (memory_id, value)) in entries.iter().enumerate() {
        let entry = fused.entry(memory_id.clone()).or_default();
        // An OR-joined FTS query returns every memory sharing one token, so its
        // tail is weaker evidence than a dense neighbor. Weighting the lexical
        // channel below the dense one keeps exact matches strong without
        // letting weak keyword overlap outrank a semantic hit.
        let weight = match name {
            "fts" => 0.6,
            "entity" => ENTITY_CHANNEL_WEIGHT,
            _ => 1.0,
        };
        entry.score += weight / (RRF_K + index as f64 + 1.0);
        entry.channels.insert(name);
        match name {
            "fts" => entry.fts_rank = Some(*value),
            "vector" => entry.vector_similarity = Some(*value),
            "graph" => {
                let current = entry.graph_score;
                entry.graph_score = Some(current.map_or(*value, |old| old.max(*value)));
            }
            _ => {}
        }
    }
}

/// Best fused memory ids, deterministic on ties.
fn top_fused_ids(fused: &HashMap<String, FusedEntry>, count: usize) -> Vec<String> {
    let mut entries: Vec<(&String, &FusedEntry)> = fused.iter().collect();
    entries.sort_by(|a, b| b.1.score.total_cmp(&a.1.score).then_with(|| a.0.cmp(b.0)));
    entries
        .into_iter()
        .take(count)
        .map(|(memory_id, _)| memory_id.clone())
        .collect()
}

/// English function words that add recall noise to an OR-joined FTS query.
/// Thai bigram phrases are never filtered: they are already content-bearing.
const FTS_STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "but", "by", "can", "do", "does", "for",
    "from", "had", "has", "have", "how", "i", "if", "in", "into", "is", "it", "its", "may", "not",
    "of", "on", "or", "our", "should", "so", "than", "that", "the", "their", "then", "there",
    "these", "they", "this", "to", "was", "we", "were", "what", "when", "where", "which", "who",
    "why", "will", "with", "would", "you", "your",
];

fn is_fts_stopword(token: &str) -> bool {
    FTS_STOPWORDS
        .binary_search(&token.to_ascii_lowercase().as_str())
        .is_ok()
}

/// Turn arbitrary user input into a safe FTS5 MATCH expression.
///
/// English words become quoted tokens; Thai runs become quoted bigram phrases
/// (see [`crate::text`]). Groups are OR-joined, deduped and capped. Common
/// English function words are dropped so a single shared "the" cannot make an
/// unrelated memory a lexical hit; when every token is a stopword they are
/// kept. Returns `None` when the input has no usable token.
fn fts_match_expression(input: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let mut groups: Vec<String> = Vec::new();
    let mut content_groups: Vec<String> = Vec::new();
    let mut token_count = 0usize;

    for unit in crate::text::search_units(input) {
        if token_count >= MAX_FTS_TOKENS {
            break;
        }
        let (key, expression, count, content) = match unit {
            crate::text::SearchUnit::Token(token) => {
                let escaped = token.replace('"', "\"\"");
                (
                    token.clone(),
                    format!("\"{escaped}\""),
                    1,
                    !is_fts_stopword(&token),
                )
            }
            crate::text::SearchUnit::Prefix(token) => {
                let escaped = token.replace('"', "\"\"");
                (
                    format!("prefix:{token}"),
                    format!("\"{escaped}\"*"),
                    1,
                    !is_fts_stopword(&token),
                )
            }
            crate::text::SearchUnit::Phrase(mut tokens) => {
                tokens.truncate(MAX_FTS_TOKENS - token_count);
                if tokens.is_empty() {
                    break;
                }
                let quoted: Vec<String> = tokens
                    .iter()
                    .map(|token| token.replace('"', "\"\""))
                    .collect();
                let key = tokens.join(" ");
                (key, format!("\"{}\"", quoted.join(" ")), quoted.len(), true)
            }
            crate::text::SearchUnit::Balanced(windows) => {
                let mut remaining = MAX_FTS_TOKENS - token_count;
                let mut quoted_windows = Vec::new();
                let mut count = 0usize;
                for window in windows {
                    if window.len() > remaining {
                        break;
                    }
                    remaining -= window.len();
                    count += window.len();
                    let quoted: Vec<String> = window
                        .iter()
                        .map(|token| token.replace('"', "\"\""))
                        .collect();
                    quoted_windows.push(format!("\"{}\"", quoted.join(" ")));
                }
                if quoted_windows.is_empty() {
                    break;
                }
                let key = quoted_windows.join(" ");
                let expression = if quoted_windows.len() < 2 {
                    quoted_windows.join(" OR ")
                } else {
                    let middle = quoted_windows.len() / 2;
                    let left = quoted_windows[..middle].join(" OR ");
                    let right = quoted_windows[middle..].join(" OR ");
                    format!("({left}) AND ({right})")
                };
                (key, expression, count, true)
            }
        };
        if !seen.insert(key) {
            continue;
        }
        token_count += count;
        if content {
            content_groups.push(expression.clone());
        }
        groups.push(expression);
    }

    // If the query is all stopwords, keep the original groups: matching
    // something is better than matching nothing.
    let selected = if content_groups.is_empty() {
        groups
    } else {
        content_groups
    };
    if selected.is_empty() {
        None
    } else {
        Some(selected.join(" OR "))
    }
}

/// Rerank trust multiplier for one memory.
///
/// `(0.6 + 0.2*confidence + 0.1*importance + verification_bonus).clamp(0.1, 1.0)`
///
/// Verified and user-provided memories get a bonus; conflicting and outdated
/// ones are penalized.
fn trust_factor(memory: &Memory) -> f64 {
    let verification_bonus = match memory.verification {
        VerificationStatus::Verified => 0.15,
        VerificationStatus::UserProvided => 0.12,
        VerificationStatus::Inference => 0.0,
        VerificationStatus::AiGenerated => -0.02,
        VerificationStatus::Unverified => 0.0,
        VerificationStatus::Conflicting => -0.15,
        VerificationStatus::Outdated => -0.2,
    };
    (0.6 + 0.2 * memory.confidence + 0.1 * memory.importance + verification_bonus).clamp(0.1, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::{encode_vector, HashingEmbedder};
    use crate::models::{NewEntity, NewMemory, NewRelationship};

    fn setup() -> Store {
        let mut store = Store::open_in_memory().expect("open store");
        store.migrate().expect("migrate");
        store
    }

    /// Seed the derived index by hand: indexing runs concurrently elsewhere.
    fn seed_memory(store: &Store, memory: &Memory, embedder: &dyn Embedder) {
        store
            .conn
            .execute(
                "INSERT INTO memory_fts (memory_id, content, abstraction, tags) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    memory.id,
                    memory.content,
                    memory.abstraction,
                    memory.tags.join(" ")
                ],
            )
            .expect("seed fts");
        let vector = embedder.embed(&memory.content);
        store
            .conn
            .execute(
                "INSERT OR REPLACE INTO memory_embeddings \
                 (memory_id, model, dim, vector, content_hash, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, 'test', ?5)",
                params![
                    memory.id,
                    embedder.model_id(),
                    vector.len() as i64,
                    encode_vector(&vector),
                    crate::now_rfc3339()
                ],
            )
            .expect("seed embedding");
    }

    fn semantic(store: &mut Store, content: &str) -> Memory {
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
            .expect("create memory")
    }

    #[test]
    fn text_query_returns_relevant_memory() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let bangkok = semantic(&mut store, "Bangkok is the capital city of Thailand");
        let rust = semantic(&mut store, "Rust is a systems programming language");
        let cats = semantic(&mut store, "Cats sleep for many hours");
        for memory in [&bangkok, &rust, &cats] {
            seed_memory(&store, memory, &embedder);
        }

        let result = store
            .hybrid_search(
                &RetrievalQuery::for_text("Bangkok capital Thailand"),
                &embedder,
            )
            .expect("search");
        assert_eq!(result.candidate_count, 3);
        assert!(!result.hits.is_empty());
        assert_eq!(result.hits[0].memory.id, bangkok.id);
        assert_eq!(result.hits[0].score, 1.0);
        assert!(result.hits[0].channels.iter().any(|c| c == "fts"));
        assert!(result.hits[0].channels.iter().any(|c| c == "vector"));
        assert!(result.hits[0].fts_rank.is_some());
        assert!(result.hits[0].vector_similarity.is_some());

        // Scores are normalized into 0..=1 and ordered descending.
        let mut previous = f64::MAX;
        for hit in &result.hits {
            assert!((0.0..=1.0).contains(&hit.score));
            assert!(hit.score <= previous);
            previous = hit.score;
        }
    }

    #[test]
    fn thai_unspaced_query_matches_across_word_boundaries() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let id = semantic(&mut store, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
        store.reindex(&embedder).unwrap();
        // The query is one unspaced run and does not occur contiguously in the
        // memory: window phrases must still find the shared words.
        let result = store
            .hybrid_search(&RetrievalQuery::for_text("เมืองหลวงประเทศไทย"), &embedder)
            .expect("search");
        assert!(
            result.hits.iter().any(|hit| hit.memory.id == id.id),
            "expected cross-boundary Thai match, got {:?}",
            result
                .hits
                .iter()
                .map(|hit| hit.memory.content.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn thai_query_matches_via_vector_channel() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let bangkok = semantic(&mut store, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
        let greeting = semantic(&mut store, "สวัสดีชาวโลก");
        seed_memory(&store, &bangkok, &embedder);
        seed_memory(&store, &greeting, &embedder);

        let result = store
            .hybrid_search(&RetrievalQuery::for_text("กรุงเทพ"), &embedder)
            .expect("search");
        assert!(!result.hits.is_empty());
        assert_eq!(result.hits[0].memory.id, bangkok.id);
        assert!(result.hits[0].channels.iter().any(|c| c == "vector"));
    }

    #[test]
    fn thai_substring_query_matches_fts_after_reindex() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let bangkok = semantic(&mut store, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
        semantic(&mut store, "สวัสดีชาวโลก");
        store.reindex(&embedder).unwrap();

        // No spaces in the query or the memory: bigram FTS must bridge them.
        let result = store
            .hybrid_search(&RetrievalQuery::for_text("เมืองหลวง"), &embedder)
            .expect("search");
        assert_eq!(result.hits[0].memory.id, bangkok.id);
        assert!(
            result.hits[0].channels.iter().any(|c| c == "fts"),
            "{:?}",
            result.hits[0].channels
        );
    }

    #[test]
    fn mixed_thai_english_query_matches() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let memory = semantic(&mut store, "ใช้ SQLite เก็บความจำถาวร");
        semantic(&mut store, "unrelated English note");
        store.reindex(&embedder).unwrap();

        let result = store
            .hybrid_search(&RetrievalQuery::for_text("SQLite ความจำ"), &embedder)
            .expect("search");
        assert_eq!(result.hits[0].memory.id, memory.id);
    }

    #[test]
    fn multilingual_queries_retrieve_their_own_memory() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        // Escaped literals keep the fixture readable in any source encoding.
        let memories = [
            // Thai: Krung Thep is the capital.
            "\u{0E01}\u{0E23}\u{0E38}\u{0E07}\u{0E40}\u{0E17}\u{0E1E}\u{0E40}\u{0E1B}\u{0E47}\u{0E19}\u{0E40}\u{0E21}\u{0E37}\u{0E2D}\u{0E07}\u{0E2B}\u{0E25}\u{0E27}\u{0E07}",
            // Japanese: Tokyo is the capital of Japan.
            "\u{6771}\u{4EAC}\u{306F}\u{65E5}\u{672C}\u{306E}\u{9996}\u{90FD}\u{3067}\u{3059}",
            // Korean: Seoul is the capital of Korea.
            "\u{C11C}\u{C6B8}\u{C740} \u{B300}\u{D55C}\u{BBFC}\u{AD6D}\u{C758} \u{C218}\u{B3C4}\u{C785}\u{B2C8}\u{B2E4}",
            // Chinese: Beijing is the capital of China.
            "\u{5317}\u{4EAC}\u{662F}\u{4E2D}\u{56FD}\u{7684}\u{9996}\u{90FD}",
            "Madrid es la capital de Espa\u{F1}a",
            "Berlin ist die Hauptstadt von Deutschland",
            "Paris est la capitale de la France",
        ];
        let ids: Vec<String> = memories
            .iter()
            .map(|content| semantic(&mut store, content).id)
            .collect();
        store.reindex(&embedder).unwrap();

        let queries = [
            // Thai: capital city.
            "\u{0E40}\u{0E21}\u{0E37}\u{0E2D}\u{0E07}\u{0E2B}\u{0E25}\u{0E27}\u{0E07}",
            // Japanese: the capital of Japan.
            "\u{65E5}\u{672C}\u{306E}\u{9996}\u{90FD}",
            // Korean: capital of Korea.
            "\u{B300}\u{D55C}\u{BBFC}\u{AD6D} \u{C218}\u{B3C4}",
            // Chinese: the capital of China (contiguous in the memory).
            "\u{4E2D}\u{56FD}\u{7684}\u{9996}\u{90FD}",
            "capital Espa\u{F1}a",
            "Hauptstadt Deutschland",
            "capitale France",
        ];
        for (query, expected) in queries.iter().zip(&ids) {
            let result = store
                .hybrid_search(&RetrievalQuery::for_text(*query), &embedder)
                .expect("multilingual search");
            assert!(
                result.hits.iter().any(|hit| &hit.memory.id == expected),
                "query {query:?} did not retrieve its memory; got {:?}",
                result
                    .hits
                    .iter()
                    .map(|hit| hit.memory.content.clone())
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn compatibility_forms_match_in_fts_retrieval() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let memory = semantic(&mut store, "\u{FF2B}\u{FF28}\u{FF25}\u{FF2D}\u{FF2E}\u{FF2F}\u{FF32}\u{FF21} \u{FF56}\u{FF41}\u{FF55}\u{FF4C}\u{FF54} note");
        store.reindex(&embedder).unwrap();

        let result = store
            .hybrid_search(&RetrievalQuery::for_text("KHEMNORA vault"), &embedder)
            .expect("search");
        let hit = result
            .hits
            .iter()
            .find(|hit| hit.memory.id == memory.id)
            .expect("full-width memory must be found through its canonical form");
        assert!(
            hit.channels.iter().any(|channel| channel == "fts"),
            "expected the FTS channel, got {:?}",
            hit.channels
        );
    }

    #[test]
    fn single_thai_character_query_is_safe() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        semantic(&mut store, "ประเทศไทย");
        store.reindex(&embedder).unwrap();

        let result = store
            .hybrid_search(&RetrievalQuery::for_text("ท"), &embedder)
            .expect("single character query must not error");
        assert!(!result.hits.is_empty());
    }

    #[test]
    fn metadata_filters_narrow_candidates() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();

        let mut travel = NewMemory::new(MemoryKind::Project, "Bangkok travel plan");
        travel.tags = vec!["travel".into()];
        let travel = store.create_memory(&travel, "test").unwrap();

        let mut food = NewMemory::new(MemoryKind::Semantic, "Bangkok food guide");
        food.tags = vec!["travel".into(), "food".into()];
        store.create_memory(&food, "test").unwrap();

        let mut work = NewMemory::new(MemoryKind::Project, "Bangkok office project");
        work.tags = vec!["work".into()];
        store.create_memory(&work, "test").unwrap();

        let query = RetrievalQuery {
            kind: Some(MemoryKind::Project),
            tag: Some("travel".into()),
            ..RetrievalQuery::default()
        };
        let result = store.hybrid_search(&query, &embedder).expect("search");
        assert_eq!(result.candidate_count, 1);
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].memory.id, travel.id);
        assert!(result.hits[0].channels.iter().any(|c| c == "filter"));
    }

    #[test]
    fn cue_query_matches_anchor_case_insensitively() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let mut new = NewMemory::new(MemoryKind::Episodic, "Trip notes");
        new.cue_anchors = vec!["Bangkok".into(), "Travel".into()];
        let memory = store.create_memory(&new, "test").unwrap();
        semantic(&mut store, "Unrelated memory");

        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    cue: Some("bangkok".into()),
                    ..RetrievalQuery::default()
                },
                &embedder,
            )
            .expect("search");
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.hits[0].memory.id, memory.id);
        assert!(result.hits[0].channels.iter().any(|c| c == "cue"));

        let missing = store
            .hybrid_search(
                &RetrievalQuery {
                    cue: Some("nowhere".into()),
                    ..RetrievalQuery::default()
                },
                &embedder,
            )
            .expect("search");
        assert!(missing.hits.is_empty());
    }

    #[test]
    fn entity_query_returns_linked_memories() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let entity = store
            .create_entity(&NewEntity::new("Bangkok", "place"), "test")
            .unwrap();
        let first = semantic(&mut store, "Bangkok is hot");
        let second = semantic(&mut store, "Bangkok has temples");
        semantic(&mut store, "Unlinked memory");
        store
            .link_memory_entity(&first.id, &entity.id, "mentioned", "test")
            .unwrap();
        store
            .link_memory_entity(&second.id, &entity.id, "mentioned", "test")
            .unwrap();

        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    entity_id: Some(entity.id.clone()),
                    ..RetrievalQuery::default()
                },
                &embedder,
            )
            .expect("search");
        assert_eq!(result.candidate_count, 2);
        assert_eq!(result.hits.len(), 2);
        let ids: Vec<&str> = result.hits.iter().map(|h| h.memory.id.as_str()).collect();
        assert!(ids.contains(&first.id.as_str()));
        assert!(ids.contains(&second.id.as_str()));
        assert!(result.expanded_entities.contains(&entity.id));
        assert!(result.hits.iter().all(|h| h.graph_score.is_some()));
    }

    #[test]
    fn graph_expand_adds_neighbor_memories() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let alpha = store
            .create_entity(&NewEntity::new("Alpha", "project"), "test")
            .unwrap();
        let beta = store
            .create_entity(&NewEntity::new("Beta", "project"), "test")
            .unwrap();
        store
            .create_relationship(
                &NewRelationship::new(&alpha.id, "related_to", &beta.id),
                "test",
            )
            .unwrap();

        let launch = semantic(&mut store, "Alpha launch sequence");
        let retrospective = semantic(&mut store, "Beta retrospective notes");
        store
            .link_memory_entity(&launch.id, &alpha.id, "mentioned", "test")
            .unwrap();
        store
            .link_memory_entity(&retrospective.id, &beta.id, "mentioned", "test")
            .unwrap();
        // Only the seed memory is indexed; the neighbor must come from graph.
        seed_memory(&store, &launch, &embedder);

        let plain = store
            .hybrid_search(&RetrievalQuery::for_text("Alpha launch"), &embedder)
            .expect("search");
        assert_eq!(plain.hits.len(), 1);
        assert_eq!(plain.hits[0].memory.id, launch.id);

        let expanded = store
            .hybrid_search(
                &RetrievalQuery {
                    graph_expand: true,
                    ..RetrievalQuery::for_text("Alpha launch")
                },
                &embedder,
            )
            .expect("search");
        let ids: Vec<&str> = expanded.hits.iter().map(|h| h.memory.id.as_str()).collect();
        assert!(ids.contains(&launch.id.as_str()));
        assert!(ids.contains(&retrospective.id.as_str()));
        assert!(expanded.expanded_entities.contains(&alpha.id));
        assert!(expanded.expanded_entities.contains(&beta.id));
        assert!(!expanded.adaptive_expanded);
    }

    #[test]
    fn adaptive_expands_only_when_first_pass_is_short() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let alpha = store
            .create_entity(&NewEntity::new("Alpha", "project"), "test")
            .unwrap();
        let beta = store
            .create_entity(&NewEntity::new("Beta", "project"), "test")
            .unwrap();
        store
            .create_relationship(
                &NewRelationship::new(&alpha.id, "related_to", &beta.id),
                "test",
            )
            .unwrap();
        let launch = semantic(&mut store, "Alpha launch sequence");
        let retrospective = semantic(&mut store, "Beta retrospective notes");
        store
            .link_memory_entity(&launch.id, &alpha.id, "mentioned", "test")
            .unwrap();
        store
            .link_memory_entity(&retrospective.id, &beta.id, "mentioned", "test")
            .unwrap();
        seed_memory(&store, &launch, &embedder);

        let adaptive = store
            .hybrid_search(
                &RetrievalQuery {
                    adaptive: true,
                    ..RetrievalQuery::for_text("Alpha launch")
                },
                &embedder,
            )
            .expect("search");
        assert!(adaptive.adaptive_expanded);
        assert!(adaptive
            .hits
            .iter()
            .any(|h| h.memory.id == retrospective.id));

        // Plenty of hits: no second pass.
        let enough = store
            .hybrid_search(
                &RetrievalQuery {
                    adaptive: true,
                    ..RetrievalQuery::default().with_limit(1)
                },
                &embedder,
            )
            .expect("search");
        assert!(!enough.adaptive_expanded);
    }

    #[test]
    fn include_sources_attaches_evidence() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let memory = semantic(&mut store, "Sourced fact");
        store
            .attach_source(&memory.id, None, Some("page 3"), Some("the quote"), "test")
            .unwrap();

        let with_sources = store
            .hybrid_search(
                &RetrievalQuery {
                    include_sources: true,
                    ..RetrievalQuery::default()
                },
                &embedder,
            )
            .expect("search");
        assert_eq!(with_sources.hits.len(), 1);
        assert_eq!(with_sources.hits[0].sources.len(), 1);
        assert_eq!(
            with_sources.hits[0].sources[0].locator.as_deref(),
            Some("page 3")
        );

        let plain = store
            .hybrid_search(&RetrievalQuery::default(), &embedder)
            .expect("search");
        assert!(plain.hits[0].sources.is_empty());
    }

    #[test]
    fn archived_memories_are_excluded_by_default() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let memory = semantic(&mut store, "Archived secret");
        store.archive_memory(&memory.id, "test").unwrap();
        seed_memory(
            &store,
            &store.get_memory(&memory.id).unwrap().unwrap(),
            &embedder,
        );

        let default = store
            .hybrid_search(&RetrievalQuery::for_text("Archived secret"), &embedder)
            .expect("search");
        assert!(default.hits.is_empty());
        assert_eq!(default.candidate_count, 0);

        let included = store
            .hybrid_search(
                &RetrievalQuery {
                    include_archived: true,
                    ..RetrievalQuery::for_text("Archived secret")
                },
                &embedder,
            )
            .expect("search");
        assert_eq!(included.hits.len(), 1);
        assert_eq!(included.hits[0].memory.id, memory.id);
    }

    #[test]
    fn empty_index_returns_empty_result() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let empty = store
            .hybrid_search(&RetrievalQuery::for_text("anything"), &embedder)
            .expect("search");
        assert!(empty.hits.is_empty());
        assert_eq!(empty.candidate_count, 0);

        // Memories exist but no index rows: still no error, no hits.
        semantic(&mut store, "Not indexed yet");
        let unindexed = store
            .hybrid_search(&RetrievalQuery::for_text("anything"), &embedder)
            .expect("search");
        assert!(unindexed.hits.is_empty());
        assert_eq!(unindexed.candidate_count, 1);
    }

    #[test]
    fn rerank_prefers_trusted_memory() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();

        let mut less = NewMemory::new(MemoryKind::Semantic, "Less trusted memory");
        less.importance = 0.9;
        less.confidence = 0.5;
        less.verification = VerificationStatus::Outdated;
        let less = store.create_memory(&less, "test").unwrap();

        let mut more = NewMemory::new(MemoryKind::Semantic, "Trusted memory");
        more.importance = 0.1;
        more.confidence = 1.0;
        more.verification = VerificationStatus::Verified;
        let more = store.create_memory(&more, "test").unwrap();

        let base = store
            .hybrid_search(&RetrievalQuery::default(), &embedder)
            .expect("search");
        assert_eq!(base.hits[0].memory.id, less.id);

        let reranked = store
            .hybrid_search(
                &RetrievalQuery {
                    rerank: true,
                    ..RetrievalQuery::default()
                },
                &embedder,
            )
            .expect("search");
        assert_eq!(reranked.hits[0].memory.id, more.id);
        assert!(reranked.hits.iter().all(|h| (0.0..=1.0).contains(&h.score)));
    }

    #[test]
    fn zero_limit_returns_no_hits() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        semantic(&mut store, "Some memory");
        let result = store
            .hybrid_search(&RetrievalQuery::default().with_limit(0), &embedder)
            .expect("search");
        assert!(result.hits.is_empty());
    }

    #[test]
    fn fts_expression_is_sanitized() {
        let expression =
            fts_match_expression("Hello, WORLD! hello \"quoted\" -- DROP TABLE").unwrap();
        assert_eq!(
            expression,
            "\"hello\" OR \"world\" OR \"quoted\" OR \"drop\" OR \"table\""
        );
        assert!(fts_match_expression("!!! ??? ---").is_none());
        assert_eq!(
            fts_match_expression("กรุงเทพ").unwrap(),
            "\"กร รุ ุง งเ\" OR \"รุ ุง งเ เท\" OR \"ุง งเ เท ทพ\""
        );
        assert_eq!(fts_match_expression("ก").unwrap(), "\"ก\"*");

        let many: String = (0..20).map(|i| format!("token{i} ")).collect();
        let capped = fts_match_expression(&many).unwrap();
        assert_eq!(capped.matches(" OR ").count(), MAX_FTS_TOKENS - 1);
    }

    #[test]
    fn stopword_list_is_sorted_for_binary_search() {
        let mut sorted = FTS_STOPWORDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, FTS_STOPWORDS.to_vec());
    }

    #[test]
    fn stopwords_are_dropped_but_all_stopword_queries_survive() {
        let expression = fts_match_expression("which city is the capital of Thailand").unwrap();
        assert_eq!(expression, "\"city\" OR \"capital\" OR \"thailand\"");
        // A query made only of stopwords is kept rather than becoming empty.
        assert_eq!(
            fts_match_expression("to be or not to be").unwrap(),
            "\"to\" OR \"be\" OR \"or\" OR \"not\""
        );
    }

    #[test]
    fn shared_stopword_does_not_make_unrelated_memory_a_lexical_hit() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        semantic(&mut store, "The cat sleeps on the warm windowsill");
        store.reindex(&embedder).unwrap();
        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("which city is the capital of Thailand")
                },
                &embedder,
            )
            .expect("search");
        assert!(result.hits.is_empty(), "{:?}", result.hits);
    }

    #[test]
    fn search_modes_select_channels() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let memory = semantic(&mut store, "Bangkok is the capital of Thailand");
        seed_memory(&store, &memory, &embedder);

        let lexical = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("Bangkok capital")
                },
                &embedder,
            )
            .expect("lexical search");
        assert_eq!(lexical.hits[0].memory.id, memory.id);
        assert!(lexical.hits[0].channels.iter().any(|c| c == "fts"));
        assert!(!lexical.hits[0].channels.iter().any(|c| c == "vector"));

        let semantic_only = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Semantic,
                    ..RetrievalQuery::for_text("Bangkok capital")
                },
                &embedder,
            )
            .expect("semantic search");
        assert_eq!(semantic_only.hits[0].memory.id, memory.id);
        assert!(!semantic_only.hits[0].channels.iter().any(|c| c == "fts"));
        assert!(semantic_only.hits[0].channels.iter().any(|c| c == "vector"));
    }

    /// Documents embed to `[1,0]`; the query is configurable. Every stored
    /// memory then has a known cosine against the query.
    #[derive(Debug)]
    struct FixedProbe {
        query: Vec<f32>,
    }

    impl Embedder for FixedProbe {
        fn model_id(&self) -> &str {
            "fixed-probe"
        }
        fn dimensions(&self) -> usize {
            2
        }
        fn embed(&self, _text: &str) -> Vec<f32> {
            vec![1.0, 0.0]
        }
        fn embed_query(&self, _text: &str) -> Vec<f32> {
            self.query.clone()
        }
    }

    fn seed_fixed_embedding(store: &Store, memory: &Memory, vector: &[f32]) {
        store
            .conn
            .execute(
                "INSERT INTO memory_embeddings \
                 (memory_id, model, dim, vector, content_hash, updated_at) \
                 VALUES (?1, 'fixed-probe', 2, ?2, 'test', '2026-01-01T00:00:00Z')",
                params![memory.id, encode_vector(vector)],
            )
            .unwrap();
    }

    #[test]
    fn min_similarity_filters_weak_dense_matches() {
        let mut store = setup();
        let first = semantic(&mut store, "first");
        let second = semantic(&mut store, "second");
        seed_fixed_embedding(&store, &first, &[1.0, 0.0]);
        seed_fixed_embedding(&store, &second, &[0.0, 1.0]);
        let diagonal = std::f32::consts::FRAC_1_SQRT_2;
        let probe = FixedProbe {
            query: vec![diagonal, diagonal],
        };

        let open = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Semantic,
                    min_similarity: Some(0.5),
                    ..RetrievalQuery::for_text("anything")
                },
                &probe,
            )
            .expect("search");
        assert_eq!(open.hits.len(), 2, "both memories sit at cosine 0.707");

        let strict = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Semantic,
                    min_similarity: Some(0.8),
                    ..RetrievalQuery::for_text("anything")
                },
                &probe,
            )
            .expect("search");
        assert!(strict.hits.is_empty(), "{:?}", strict.hits);
    }

    /// Query and document embeddings deliberately differ, so a vector hit
    /// proves that the query-side method was used.
    #[derive(Debug)]
    struct AsymmetricProbe;

    impl Embedder for AsymmetricProbe {
        fn model_id(&self) -> &str {
            "asymmetric-probe"
        }
        fn dimensions(&self) -> usize {
            2
        }
        fn embed(&self, _text: &str) -> Vec<f32> {
            vec![1.0, 0.0]
        }
        fn embed_query(&self, _text: &str) -> Vec<f32> {
            vec![0.0, 1.0]
        }
    }

    #[test]
    fn dense_channel_embeds_queries_with_the_query_method() {
        let mut store = setup();
        let memory = semantic(&mut store, "probe text");
        store
            .conn
            .execute(
                "INSERT INTO memory_embeddings \
                 (memory_id, model, dim, vector, content_hash, updated_at) \
                 VALUES (?1, 'asymmetric-probe', 2, ?2, 'test', '2026-01-01T00:00:00Z')",
                params![memory.id, encode_vector(&[1.0, 0.0])],
            )
            .unwrap();

        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Semantic,
                    ..RetrievalQuery::for_text("probe text")
                },
                &AsymmetricProbe,
            )
            .expect("search");
        // Document vector is [1,0] and the query vector is [0,1]: orthogonal.
        assert!(
            result.hits.iter().all(|hit| hit.memory.id != memory.id),
            "query embedding was not used"
        );
    }

    #[test]
    fn valid_at_filters_by_temporal_window() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let mut old = NewMemory::new(MemoryKind::Semantic, "Old policy");
        old.valid_from = Some("2020-01-01T00:00:00Z".into());
        old.valid_to = Some("2021-01-01T00:00:00Z".into());
        let old = store.create_memory(&old, "test").unwrap();
        let mut current = NewMemory::new(MemoryKind::Semantic, "Current policy");
        current.valid_from = Some("2021-01-01T00:00:00Z".into());
        let current = store.create_memory(&current, "test").unwrap();

        let at = RetrievalQuery {
            valid_at: Some("2022-06-01T00:00:00Z".into()),
            ..RetrievalQuery::default()
        };
        let result = store.hybrid_search(&at, &embedder).expect("search");
        assert_eq!(result.candidate_count, 1);
        assert_eq!(result.hits[0].memory.id, current.id);

        let earlier = RetrievalQuery {
            valid_at: Some("2020-06-01T00:00:00Z".into()),
            ..RetrievalQuery::default()
        };
        let result = store.hybrid_search(&earlier, &embedder).expect("search");
        assert_eq!(result.candidate_count, 1);
        assert_eq!(result.hits[0].memory.id, old.id);
    }

    #[test]
    fn entity_alias_in_query_retrieves_linked_memory_without_lexical_overlap() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let entity = store
            .create_entity(&NewEntity::new("Acme Corporation", "organization"), "test")
            .unwrap();
        store
            .add_entity_alias(&entity.id, "ACME", "abbreviation", None, 0.9, None, "test")
            .unwrap();
        // The memory never contains the word Acme, so only the entity channel
        // can connect the query to it.
        let memory = semantic(&mut store, "Quarterly revenue grew by ten percent");
        let unrelated = semantic(&mut store, "Cats sleep for many hours");
        store
            .link_memory_entity(&memory.id, &entity.id, "subject", "test")
            .unwrap();

        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("what did ACME report")
                },
                &embedder,
            )
            .expect("search");
        let hit = result
            .hits
            .iter()
            .find(|hit| hit.memory.id == memory.id)
            .expect("alias-linked memory is retrieved");
        assert!(hit.channels.iter().any(|channel| channel == "entity"));
        assert_eq!(hit.entity_matches, vec!["ACME".to_string()]);
        assert!(
            hit.explanation()
                .iter()
                .any(|reason| reason.contains("shared entities: ACME")),
            "{:?}",
            hit.explanation()
        );
        assert!(result.hits.iter().all(|hit| hit.memory.id != unrelated.id));
    }

    #[test]
    fn entity_matching_respects_word_boundaries_and_metadata_filters() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let entity = store
            .create_entity(&NewEntity::new("AI", "field"), "test")
            .unwrap();
        let mut new = NewMemory::new(MemoryKind::Project, "Model evaluation notes");
        new.importance = 1.0;
        let memory = store.create_memory(&new, "test").unwrap();
        let semantic = NewMemory::new(MemoryKind::Semantic, "Model evaluation summary");
        let semantic = store.create_memory(&semantic, "test").unwrap();
        for linked in [&memory, &semantic] {
            store
                .link_memory_entity(&linked.id, &entity.id, "subject", "test")
                .unwrap();
        }

        // "said" contains the letters "ai" but not the word AI.
        let inside_word = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("she said nothing")
                },
                &embedder,
            )
            .expect("search");
        assert!(inside_word
            .hits
            .iter()
            .all(|hit| hit.entity_matches.is_empty()));

        let exact = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("AI evaluation")
                },
                &embedder,
            )
            .expect("search");
        assert!(exact
            .hits
            .iter()
            .any(|hit| hit.memory.id == memory.id && hit.entity_matches == vec!["AI".to_string()]));

        // The entity channel applies the same metadata filters as every other
        // channel: a Semantic-only request must keep the linked Semantic memory
        // and drop the linked Project memory.
        let filtered = store
            .hybrid_search(
                &RetrievalQuery {
                    kind: Some(MemoryKind::Semantic),
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("AI evaluation")
                },
                &embedder,
            )
            .expect("search");
        assert!(filtered.hits.iter().all(|hit| hit.memory.id != memory.id));
        assert!(
            filtered.hits.iter().any(|hit| hit.memory.id == semantic.id),
            "the filter must keep the matching memory: {:?}",
            filtered
                .hits
                .iter()
                .map(|hit| hit.memory.id.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn entity_channel_deduplicates_memories_and_skips_merged_entities() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let alpha = store
            .create_entity(&NewEntity::new("Alpha Project", "project"), "test")
            .unwrap();
        let beta = store
            .create_entity(&NewEntity::new("Beta Project", "project"), "test")
            .unwrap();
        let memory = semantic(&mut store, "Shared planning document");
        store
            .link_memory_entity(&memory.id, &alpha.id, "mentioned", "test")
            .unwrap();
        store
            .link_memory_entity(&memory.id, &beta.id, "mentioned", "test")
            .unwrap();

        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("Alpha Project and Beta Project status")
                },
                &embedder,
            )
            .expect("search");
        let matches: Vec<&RetrievalHit> = result
            .hits
            .iter()
            .filter(|hit| hit.memory.id == memory.id)
            .collect();
        assert_eq!(matches.len(), 1, "one memory, not one hit per entity");
        assert_eq!(
            matches[0].entity_matches,
            vec!["Alpha Project".to_string(), "Beta Project".to_string()]
        );

        // A merged entity is a redirect, not a live identity: its name must not
        // seed the channel even if rows still reference it.
        store
            .conn
            .execute(
                "UPDATE entities SET merged_into = ?1 WHERE id = ?2",
                params![alpha.id, beta.id],
            )
            .unwrap();
        let after_merge = store
            .hybrid_search(
                &RetrievalQuery {
                    mode: SearchMode::Lexical,
                    ..RetrievalQuery::for_text("Beta Project status")
                },
                &embedder,
            )
            .expect("search");
        assert!(after_merge
            .hits
            .iter()
            .all(|hit| hit.entity_matches.is_empty()));
    }

    #[test]
    fn explanation_reports_temporal_and_evidence_facts() {
        let mut store = setup();
        let embedder = HashingEmbedder::default();
        let mut new = NewMemory::new(MemoryKind::Semantic, "Retired policy text");
        new.valid_from = Some("2020-01-01T00:00:00Z".into());
        new.valid_to = Some("2021-01-01T00:00:00Z".into());
        new.verification = VerificationStatus::Verified;
        let memory = store.create_memory(&new, "test").unwrap();
        store
            .attach_source(&memory.id, None, Some("page 2"), Some("quote"), "test")
            .unwrap();

        // No text query: the metadata/filter channel materializes every
        // candidate, so the explanation can be inspected in isolation.
        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    include_sources: true,
                    ..RetrievalQuery::default()
                },
                &embedder,
            )
            .expect("search");
        let hit = result
            .hits
            .iter()
            .find(|hit| hit.memory.id == memory.id)
            .expect("hit");
        let explanation = hit.explanation();
        assert!(
            explanation
                .iter()
                .any(|reason| reason.starts_with("expired")),
            "{explanation:?}"
        );
        assert!(explanation
            .iter()
            .any(|reason| reason == "verification: verified"));
        assert!(explanation
            .iter()
            .any(|reason| reason == "1 attached evidence source(s)"));
    }

    #[test]
    fn ascii_term_matching_never_matches_inside_words() {
        // Callers fold both sides; this helper only decides boundaries.
        assert!(contains_ascii_term("use the ai model", "ai"));
        assert!(!contains_ascii_term("she said nothing", "ai"));
        assert!(!contains_ascii_term("trust the result", "rust"));
        assert!(contains_ascii_term("rust and sqlite", "rust"));
        assert!(contains_ascii_term("(ai)", "ai"));
    }
}

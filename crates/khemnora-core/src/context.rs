//! Task-aware context assembly: turn a retrieval request into a compact,
//! budgeted, evidence-grounded context block for an LLM.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::models::MemorySource;
use crate::retrieval::{RetrievalHit, RetrievalQuery};
use crate::tokens::Tokenizer;

/// Minimum retrieval candidate pool for context assembly. Context never asks
/// retrieval to consider the whole vault.
const MIN_CANDIDATE_POOL: usize = 200;
/// Label of a section carrying a memory.
const MEMORY_LABEL: &str = "memory";
/// Label of a section carrying evidence for a memory.
const SOURCE_LABEL: &str = "source";

/// How much context to assemble by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextProfile {
    /// Tight budget for a focused question.
    Minimal,
    /// Default working context.
    Balanced,
    /// Broad context for exploration or handoff.
    Comprehensive,
}

impl ContextProfile {
    pub fn default_budget(&self) -> usize {
        match self {
            ContextProfile::Minimal => 800,
            ContextProfile::Balanced => 2_000,
            ContextProfile::Comprehensive => 6_000,
        }
    }

    pub fn max_memories(&self) -> usize {
        match self {
            ContextProfile::Minimal => 4,
            ContextProfile::Balanced => 12,
            ContextProfile::Comprehensive => 40,
        }
    }

    pub fn include_sources(&self) -> bool {
        !matches!(self, ContextProfile::Minimal)
    }

    pub fn graph_expand(&self) -> bool {
        matches!(self, ContextProfile::Comprehensive)
    }
}

/// A context assembly request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextRequest {
    /// What the context is for. Also the default retrieval text.
    pub task: String,
    pub query: RetrievalQuery,
    pub profile: ContextProfile,
    /// Hard cap on tokens used by the rendered context.
    pub token_budget: usize,
    /// Hard cap on memory sections.
    pub max_memories: usize,
    /// Attach evidence sources when they fit the budget.
    pub include_sources: bool,
    /// Retry with graph/adaptive retrieval when the first pass is short.
    pub progressive: bool,
    /// Trust-weight retrieval hits.
    pub rerank: bool,
}

impl Default for ContextRequest {
    fn default() -> Self {
        let profile = ContextProfile::Balanced;
        Self {
            task: String::new(),
            query: RetrievalQuery::default(),
            profile,
            token_budget: profile.default_budget(),
            max_memories: profile.max_memories(),
            include_sources: profile.include_sources(),
            progressive: true,
            rerank: true,
        }
    }
}

impl ContextRequest {
    /// Build a request for `task`, using it as the retrieval text.
    pub fn new(task: impl Into<String>) -> Self {
        let task = task.into();
        Self {
            query: RetrievalQuery::for_text(task.clone()),
            task,
            ..Self::default()
        }
    }

    pub fn with_query(mut self, query: RetrievalQuery) -> Self {
        self.query = query;
        self
    }

    pub fn with_budget(mut self, token_budget: usize) -> Self {
        self.token_budget = token_budget;
        self
    }

    /// Select a profile and reset its derived defaults (budget, caps, sources).
    pub fn with_profile(mut self, profile: ContextProfile) -> Self {
        self.profile = profile;
        self.token_budget = profile.default_budget();
        self.max_memories = profile.max_memories();
        self.include_sources = profile.include_sources();
        self
    }
}

/// One piece of rendered context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextSection {
    /// `memory` or `source`.
    pub label: String,
    pub memory_id: Option<String>,
    pub document_id: Option<String>,
    pub content: String,
    pub tokens: usize,
    pub score: f64,
    /// True when the original evidence was shortened to fit.
    pub truncated: bool,
    /// Retrieval channels that produced the underlying memory.
    pub channels: Vec<String>,
}

/// Result of one context assembly pass.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssembledContext {
    pub task: String,
    pub profile: ContextProfile,
    pub token_budget: usize,
    /// Tokens used by the rendered output, including the task header.
    pub tokens_used: usize,
    pub tokenizer: String,
    /// False when token counts are heuristic estimates.
    pub exact_tokens: bool,
    /// Evidence sections only; the task header is rendered separately.
    pub sections: Vec<ContextSection>,
    pub memories_considered: usize,
    pub memories_included: usize,
    pub memories_dropped: usize,
    pub sources_included: usize,
    pub duplicates_removed: usize,
    /// True when progressive retrieval ran a second pass.
    pub progressive_expanded: bool,
    /// True when graph expansion contributed memories.
    pub graph_expanded: bool,
}

impl AssembledContext {
    /// Deterministic Markdown rendering of the context: the task header
    /// followed by one block per section. Order is the section order; no
    /// timestamps or randomness are involved.
    pub fn render(&self) -> String {
        // A zero budget means an intentionally empty context.
        if self.token_budget == 0 {
            return String::new();
        }
        let mut out = context_header(&self.task);
        for section in &self.sections {
            out.push_str(&section.render_block());
        }
        out
    }

    /// Memory ids included in the context, in rendered order.
    pub fn memory_ids(&self) -> Vec<String> {
        self.sections
            .iter()
            .filter(|section| section.label == MEMORY_LABEL)
            .filter_map(|section| section.memory_id.clone())
            .collect()
    }
}

impl ContextSection {
    /// Stable id shown in the rendered block. Source sections identify their
    /// document first; memory sections identify the memory.
    fn display_id(&self) -> &str {
        match self.label.as_str() {
            SOURCE_LABEL => self
                .document_id
                .as_deref()
                .or(self.memory_id.as_deref())
                .unwrap_or("source"),
            _ => self
                .memory_id
                .as_deref()
                .or(self.document_id.as_deref())
                .unwrap_or("memory"),
        }
    }

    /// One deterministic Markdown block. Section token counts are measured on
    /// exactly this text, so `tokens_used` equals the header plus the sum of
    /// section tokens.
    fn render_block(&self) -> String {
        format!(
            "## {}: {} (score {:.3})\n{}\n",
            self.label,
            self.display_id(),
            self.score,
            self.content
        )
    }
}

impl Store {
    /// Retrieve, deduplicate, compress and budget memories into a compact
    /// context for `request.task`.
    ///
    /// Counters:
    /// - `memories_considered`: retrieval hits gathered across all passes,
    ///   before deduplication (the same memory may be counted twice when both
    ///   passes return it).
    /// - `duplicates_removed`: hits dropped by memory-id deduplication or by
    ///   normalized-content deduplication.
    /// - `memories_included`: memory sections that fit the cap and the budget.
    /// - `memories_dropped`: distinct memory ids (after id deduplication) that
    ///   were not included, whether due to content duplication, `max_memories`
    ///   or the token budget.
    pub fn assemble_context(
        &self,
        request: &ContextRequest,
        tokenizer: &dyn Tokenizer,
        embedder: &dyn Embedder,
    ) -> Result<AssembledContext> {
        if request.task.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "context task must not be empty".to_string(),
            ));
        }
        let header = context_header(&request.task);
        let header_tokens = tokenizer.count(&header);

        // A zero budget is an explicit empty request, not an error.
        if request.token_budget == 0 {
            return Ok(empty_context(request, tokenizer, 0));
        }
        if request.token_budget < header_tokens {
            return Err(KhemnoraError::Invalid(format!(
                "token budget {} is smaller than the task header ({header_tokens} tokens)",
                request.token_budget
            )));
        }

        // 1. Retrieval: bounded candidate pool, no source loading here.
        let max_memories = request.max_memories;
        let mut query = request.query.clone();
        query.limit = max_memories.saturating_mul(2).max(max_memories);
        query.candidate_pool = query.candidate_pool.max(MIN_CANDIDATE_POOL);
        query.include_sources = false;
        query.rerank = request.rerank;

        let first = self.hybrid_search(&query, embedder)?;
        let first_distinct = distinct_ids(&first.hits);
        let mut raw_hits: Vec<RetrievalHit> = first.hits;

        // 2. Progressive retrieval: only when the first pass came up short.
        let mut progressive_expanded = false;
        if request.progressive && first_distinct < max_memories {
            let mut expanded_query = query.clone();
            expanded_query.graph_expand = true;
            expanded_query.adaptive = true;
            let second = self.hybrid_search(&expanded_query, embedder)?;
            progressive_expanded = true;
            raw_hits.extend(second.hits);
        }
        let memories_considered = raw_hits.len();

        // 3. Deduplicate by memory id, keeping the best score and all channels.
        let mut merged: BTreeMap<String, RetrievalHit> = BTreeMap::new();
        let mut id_duplicates = 0usize;
        for hit in raw_hits {
            match merged.entry(hit.memory.id.clone()) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(hit);
                }
                std::collections::btree_map::Entry::Occupied(mut slot) => {
                    id_duplicates += 1;
                    merge_hit(slot.get_mut(), hit);
                }
            }
        }
        let distinct_candidates = merged.len();

        // 4. Rank, then deduplicate by normalized content.
        let mut ranked: Vec<RetrievalHit> = merged.into_values().collect();
        ranked.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.memory.id.cmp(&b.memory.id))
        });
        let mut seen_content: HashSet<String> = HashSet::new();
        let mut unique: Vec<RetrievalHit> = Vec::new();
        let mut content_duplicates = 0usize;
        for hit in ranked {
            if seen_content.insert(normalize_content(&hit.memory.content)) {
                unique.push(hit);
            } else {
                content_duplicates += 1;
            }
        }
        let duplicates_removed = id_duplicates + content_duplicates;

        // 5. Compression: fill the budget in ranked order.
        let terms = query_terms(request);
        let mut remaining = request.token_budget - header_tokens;
        let mut sections: Vec<ContextSection> = Vec::new();
        let mut memories_included = 0usize;
        for hit in unique {
            if memories_included >= max_memories {
                break;
            }
            let section = fit_section(
                MEMORY_LABEL,
                Some(hit.memory.id.clone()),
                None,
                hit.score,
                hit.channels.clone(),
                &hit.memory.content,
                remaining,
                &terms,
                tokenizer,
            );
            let Some(section) = section else {
                continue;
            };
            remaining -= section.tokens;
            sections.push(section);
            memories_included += 1;
        }

        // 6. Source expansion: evidence only while it fits.
        let mut sources_included = 0usize;
        if request.include_sources {
            let included: Vec<(String, f64)> = sections
                .iter()
                .filter(|section| section.label == MEMORY_LABEL)
                .filter_map(|section| section.memory_id.clone().map(|id| (id, section.score)))
                .collect();
            'sources: for (memory_id, score) in included {
                for source in self.memory_sources(&memory_id)? {
                    let content = source_content(&source);
                    let section = fit_section(
                        SOURCE_LABEL,
                        Some(memory_id.clone()),
                        source.document_id.clone(),
                        score,
                        Vec::new(),
                        &content,
                        remaining,
                        &terms,
                        tokenizer,
                    );
                    let Some(section) = section else {
                        break 'sources;
                    };
                    remaining -= section.tokens;
                    sections.push(section);
                    sources_included += 1;
                }
            }
        }

        // 7. Counters and result.
        let graph_expanded = sections.iter().any(|section| {
            section.label == MEMORY_LABEL && section.channels.iter().any(|c| c == "graph")
        });
        let tokens_used =
            header_tokens + sections.iter().map(|section| section.tokens).sum::<usize>();
        Ok(AssembledContext {
            task: request.task.clone(),
            profile: request.profile,
            token_budget: request.token_budget,
            tokens_used,
            tokenizer: tokenizer.name().to_string(),
            exact_tokens: tokenizer.is_exact(),
            sections,
            memories_considered,
            memories_included,
            memories_dropped: distinct_candidates.saturating_sub(memories_included),
            sources_included,
            duplicates_removed,
            progressive_expanded,
            graph_expanded,
        })
    }
}

/// The deterministic task header. It is the only text outside sections.
fn context_header(task: &str) -> String {
    format!("# Context: {task}\n")
}

/// An empty assembled context (zero budget, or no evidence at all).
fn empty_context(
    request: &ContextRequest,
    tokenizer: &dyn Tokenizer,
    tokens_used: usize,
) -> AssembledContext {
    AssembledContext {
        task: request.task.clone(),
        profile: request.profile,
        token_budget: request.token_budget,
        tokens_used,
        tokenizer: tokenizer.name().to_string(),
        exact_tokens: tokenizer.is_exact(),
        sections: Vec::new(),
        memories_considered: 0,
        memories_included: 0,
        memories_dropped: 0,
        sources_included: 0,
        duplicates_removed: 0,
        progressive_expanded: false,
        graph_expanded: false,
    }
}

/// Number of distinct memory ids in a hit list.
fn distinct_ids(hits: &[RetrievalHit]) -> usize {
    hits.iter()
        .map(|hit| hit.memory.id.as_str())
        .collect::<HashSet<_>>()
        .len()
}

/// Fold `incoming` into `existing`: best score wins, channels are unioned.
fn merge_hit(existing: &mut RetrievalHit, incoming: RetrievalHit) {
    let mut channels: BTreeSet<String> = existing.channels.iter().cloned().collect();
    channels.extend(incoming.channels.iter().cloned());
    if incoming.score > existing.score {
        *existing = incoming;
    }
    existing.channels = channels.into_iter().collect();
}

/// Deduplication key for content: lowercase with whitespace collapsed.
fn normalize_content(content: &str) -> String {
    content
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lowercase alphanumeric terms of the retrieval text (or the task when the
/// query has no text). Used to prefer relevant sentences when compressing.
fn query_terms(request: &ContextRequest) -> HashSet<String> {
    let text = request.query.text.as_deref().unwrap_or(&request.task);
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Split content into sentences, keeping each terminator with its sentence.
/// Works for English and for Thai text that uses spaces or newlines.
fn split_sentences(content: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    for ch in content.chars() {
        current.push(ch);
        if matches!(ch, '.' | '!' | '?' | ';' | '\n' | '。' | '！' | '？') {
            sentences.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        sentences.push(current);
    }
    sentences
}

/// True when a sentence contains any query term.
fn sentence_matches(sentence: &str, terms: &HashSet<String>) -> bool {
    let lowered = sentence.to_lowercase();
    terms.iter().any(|term| lowered.contains(term))
}

/// Compress `content` to at most `available` tokens.
///
/// Sentence-aware: sentences containing query terms are preferred, then the
/// remaining sentences in document order. When a sentence alone exceeds the
/// remainder, [`Tokenizer::truncate`] shortens it. A final truncate guarantees
/// the returned text never exceeds `available`.
fn compress_content(
    content: &str,
    available: usize,
    terms: &HashSet<String>,
    tokenizer: &dyn Tokenizer,
) -> String {
    if available == 0 {
        return String::new();
    }
    if tokenizer.count(content) <= available {
        return content.to_string();
    }
    let sentences = split_sentences(content);
    if sentences.is_empty() {
        return tokenizer.truncate(content, available);
    }

    let mut order: Vec<usize> = (0..sentences.len()).collect();
    order.sort_by(|&a, &b| {
        sentence_matches(&sentences[b], terms)
            .cmp(&sentence_matches(&sentences[a], terms))
            .then_with(|| a.cmp(&b))
    });

    let mut selected: BTreeSet<usize> = BTreeSet::new();
    let mut used = 0usize;
    for index in order {
        let sentence = sentences[index].trim();
        if sentence.is_empty() {
            continue;
        }
        let cost = tokenizer.count(sentence);
        if used + cost <= available {
            selected.insert(index);
            used += cost;
        } else if selected.is_empty() {
            let truncated = tokenizer.truncate(sentence, available);
            if !truncated.is_empty() {
                return truncated;
            }
        }
    }

    let assembled = selected
        .iter()
        .map(|&index| sentences[index].trim())
        .filter(|sentence| !sentence.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if assembled.is_empty() {
        return tokenizer.truncate(content, available);
    }
    if tokenizer.count(&assembled) > available {
        return tokenizer.truncate(&assembled, available);
    }
    assembled
}

/// Build one section when it fits in `remaining` tokens, compressing its
/// content as needed. Returns `None` when even the block overhead does not fit
/// or nothing meaningful remains.
#[allow(clippy::too_many_arguments)]
fn fit_section(
    label: &str,
    memory_id: Option<String>,
    document_id: Option<String>,
    score: f64,
    channels: Vec<String>,
    content: &str,
    remaining: usize,
    terms: &HashSet<String>,
    tokenizer: &dyn Tokenizer,
) -> Option<ContextSection> {
    let mut section = ContextSection {
        label: label.to_string(),
        memory_id,
        document_id,
        content: String::new(),
        tokens: 0,
        score,
        truncated: false,
        channels,
    };
    let overhead = tokenizer.count(&section.render_block());
    if overhead > remaining {
        return None;
    }
    let mut allowance = remaining - overhead;
    loop {
        section.content = compress_content(content, allowance, terms, tokenizer);
        section.truncated = section.content != content;
        section.tokens = tokenizer.count(&section.render_block());
        if section.tokens <= remaining || allowance == 0 {
            break;
        }
        // Non-additive tokenizers can overshoot: shrink and retry.
        let excess = section.tokens - remaining;
        allowance = allowance.saturating_sub(excess.max(1));
    }
    if section.tokens > remaining {
        return None;
    }
    if section.content.trim().is_empty() && !content.trim().is_empty() {
        return None;
    }
    Some(section)
}

/// Evidence text for a source: quote, else locator, else document id, else a
/// stable fallback naming the source row.
fn source_content(source: &MemorySource) -> String {
    let quote = source
        .quote
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(quote) = quote {
        return quote.to_string();
    }
    let locator = source
        .locator
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(locator) = locator {
        return locator.to_string();
    }
    let document = source
        .document_id
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(document) = document {
        return document.to_string();
    }
    format!("source {}", source.id)
}

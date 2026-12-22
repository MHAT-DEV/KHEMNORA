//! Adaptive context package: working memory plus ranked, compressed,
//! provenance-carrying retrieval under one token budget.
//!
//! Compression never removes the memory id or its source references. Omitted
//! items and an explicit expansion request tell the agent what it could ask for
//! next instead of silently pretending the context is complete.

use serde::{Deserialize, Serialize};

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::models::MemoryKind;
use crate::retrieval::RetrievalQuery;
use crate::tokens::{HeuristicTokenizer, Tokenizer};

use super::{
    cognitive_retrieve, CognitiveRetrievalRequest, MemoryLayer, RetrievalSignals, WorkingContext,
    WorkingContextItem,
};

/// Maximum memories considered for one package.
const MAX_PACKAGE_ITEMS: usize = 64;
/// Fraction of the budget reserved for working memory.
const WORKING_BUDGET_DIVISOR: usize = 3;
/// Largest working-memory reservation.
const MAX_WORKING_BUDGET: usize = 700;

/// One context package request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPackageRequest {
    pub task: String,
    pub query: RetrievalQuery,
    pub session_id: Option<String>,
    pub goal: Option<String>,
    pub as_of: Option<String>,
    pub token_budget: usize,
    pub max_items: usize,
    /// Empty means every layer.
    pub layers: Vec<MemoryLayer>,
    pub include_episodes: bool,
    pub include_procedures: bool,
}

impl Default for ContextPackageRequest {
    fn default() -> Self {
        Self {
            task: String::new(),
            query: RetrievalQuery::default(),
            session_id: None,
            goal: None,
            as_of: None,
            token_budget: 2_000,
            max_items: 12,
            layers: Vec::new(),
            include_episodes: true,
            include_procedures: true,
        }
    }
}

impl ContextPackageRequest {
    pub fn new(task: impl Into<String>) -> Self {
        let task = task.into();
        Self {
            query: RetrievalQuery::for_text(task.clone()),
            task,
            ..Self::default()
        }
    }

    pub fn with_budget(mut self, tokens: usize) -> Self {
        self.token_budget = tokens;
        self
    }

    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }

    pub fn as_of(mut self, instant: impl Into<String>) -> Self {
        self.as_of = Some(instant.into());
        self
    }

    pub fn only_layers(mut self, layers: Vec<MemoryLayer>) -> Self {
        self.layers = layers;
        self
    }

    pub fn validate(&self) -> Result<()> {
        if self.task.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "context task cannot be empty".to_string(),
            ));
        }
        if self.max_items == 0 {
            return Err(KhemnoraError::Invalid(
                "context max_items must be positive".to_string(),
            ));
        }
        Ok(())
    }
}

/// One included memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPackageItem {
    pub memory_id: String,
    pub layer: MemoryLayer,
    pub content: String,
    pub tokens: usize,
    pub full_tokens: usize,
    pub truncated: bool,
    pub score: f64,
    pub signals: RetrievalSignals,
    /// Source document and claim references kept even when content is compressed.
    pub provenance: Vec<String>,
    pub explanation: String,
}

/// One ranked item that did not fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OmittedContextItem {
    pub memory_id: String,
    pub layer: MemoryLayer,
    pub score: f64,
    pub reason: String,
}

/// What the agent can ask for next.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ContextExpansionRequest {
    pub can_expand: bool,
    pub remaining_budget: usize,
    pub omitted_count: usize,
    pub suggested_queries: Vec<String>,
}

/// Complete, budgeted context package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPackage {
    pub task: String,
    pub goal: Option<String>,
    pub session_id: Option<String>,
    pub token_budget: usize,
    pub tokens_used: usize,
    pub tokenizer: String,
    pub exact_tokens: bool,
    pub working: Option<WorkingContext>,
    pub items: Vec<ContextPackageItem>,
    pub omitted: Vec<OmittedContextItem>,
    pub expansion: ContextExpansionRequest,
    pub lexical_fallback: bool,
}

impl ContextPackage {
    /// Deterministic Markdown rendering. Memory ids are always present.
    pub fn render(&self) -> String {
        let mut out = format!("# Context package: {}\n", self.task);
        if let Some(goal) = &self.goal {
            out.push_str(&format!("goal: {goal}\n"));
        }
        if let Some(working) = &self.working {
            out.push_str(&working.render());
        }
        for item in &self.items {
            out.push_str(&format!(
                "## {} {} (score {:.3}{})\n{}\n",
                item.layer,
                item.memory_id,
                item.score,
                if item.truncated { ", compressed" } else { "" },
                item.content
            ));
        }
        if !self.omitted.is_empty() {
            out.push_str(&format!(
                "# Omitted: {} item(s); expand with: {}\n",
                self.omitted.len(),
                self.expansion.suggested_queries.join(" | ")
            ));
        }
        out
    }
}

fn layer_allowed(request: &ContextPackageRequest, layer: MemoryLayer) -> bool {
    if !request.layers.is_empty() && !request.layers.contains(&layer) {
        return false;
    }
    if !request.include_episodes && layer == MemoryLayer::Episodic {
        return false;
    }
    if !request.include_procedures && layer == MemoryLayer::Procedural {
        return false;
    }
    true
}

/// Assemble a context package with the transparent heuristic tokenizer.
pub fn assemble_context_package(
    store: &mut Store,
    request: &ContextPackageRequest,
    embedder: &dyn Embedder,
) -> Result<ContextPackage> {
    assemble_context_package_with_tokenizer(store, request, embedder, &HeuristicTokenizer)
}

/// Assemble with an explicit tokenizer (for exact provider vocabularies).
pub fn assemble_context_package_with_tokenizer(
    store: &mut Store,
    request: &ContextPackageRequest,
    embedder: &dyn Embedder,
    tokenizer: &dyn Tokenizer,
) -> Result<ContextPackage> {
    request.validate()?;
    let working_budget = (request.token_budget / WORKING_BUDGET_DIVISOR).min(MAX_WORKING_BUDGET);
    let working = match &request.session_id {
        Some(session_id) if working_budget > 0 => {
            Some(store.assemble_working_context(session_id, working_budget, tokenizer)?)
        }
        _ => None,
    };
    let mut remaining = request.token_budget.saturating_sub(
        working
            .as_ref()
            .map(|context| tokenizer.count(&context.render()))
            .unwrap_or(0),
    );

    let mut retrieval_request = CognitiveRetrievalRequest {
        query: request.query.clone(),
        goal: request.goal.clone(),
        project_id: None,
        working_session_id: request.session_id.clone(),
        as_of: request.as_of.clone(),
        record_usage: false,
        remember_in_working: false,
    };
    retrieval_request.query.limit = request.max_items.saturating_mul(3).min(MAX_PACKAGE_ITEMS);
    let retrieval = cognitive_retrieve(store, &retrieval_request, embedder)?;

    // Do not repeat memories already rendered by working memory.
    let working_memory_ids: std::collections::BTreeSet<String> = working
        .as_ref()
        .map(|context| {
            context
                .items
                .iter()
                .filter_map(|item: &WorkingContextItem| item.memory_id.clone())
                .collect()
        })
        .unwrap_or_default();

    let mut items = Vec::new();
    let mut omitted = Vec::new();
    for hit in retrieval.hits {
        let layer = MemoryLayer::from_kind(hit.hit.memory.kind);
        if !layer_allowed(request, layer) {
            omitted.push(OmittedContextItem {
                memory_id: hit.hit.memory.id.clone(),
                layer,
                score: hit.signals.adjusted_score,
                reason: format!("layer {layer} is excluded by this request"),
            });
            continue;
        }
        if working_memory_ids.contains(&hit.hit.memory.id) {
            omitted.push(OmittedContextItem {
                memory_id: hit.hit.memory.id.clone(),
                layer,
                score: hit.signals.adjusted_score,
                reason: "already present in working memory".to_string(),
            });
            continue;
        }
        if items.len() >= request.max_items {
            omitted.push(OmittedContextItem {
                memory_id: hit.hit.memory.id.clone(),
                layer,
                score: hit.signals.adjusted_score,
                reason: "max_items reached".to_string(),
            });
            continue;
        }
        let header = format!("## {} {} (score 0.000)\n", layer, hit.hit.memory.id);
        let overhead = tokenizer.count(&header);
        if overhead >= remaining {
            omitted.push(OmittedContextItem {
                memory_id: hit.hit.memory.id.clone(),
                layer,
                score: hit.signals.adjusted_score,
                reason: "token budget exhausted".to_string(),
            });
            continue;
        }
        let allowance = remaining - overhead;
        let full_tokens = tokenizer.count(&hit.hit.memory.content);
        let content = if full_tokens <= allowance {
            hit.hit.memory.content.clone()
        } else {
            tokenizer.truncate(&hit.hit.memory.content, allowance)
        };
        if content.trim().is_empty() {
            omitted.push(OmittedContextItem {
                memory_id: hit.hit.memory.id.clone(),
                layer,
                score: hit.signals.adjusted_score,
                reason: "no content fits the remaining budget".to_string(),
            });
            continue;
        }
        let tokens = overhead + tokenizer.count(&content);
        if tokens > remaining {
            omitted.push(OmittedContextItem {
                memory_id: hit.hit.memory.id.clone(),
                layer,
                score: hit.signals.adjusted_score,
                reason: "token budget exhausted".to_string(),
            });
            continue;
        }
        remaining -= tokens;

        let mut provenance = Vec::new();
        for source in store.memory_sources(&hit.hit.memory.id)? {
            if let Some(document) = source.document_id {
                provenance.push(format!("document:{document}"));
            }
            if let Some(locator) = source.locator {
                provenance.push(format!("locator:{locator}"));
            }
        }
        for claim in store
            .claims_for_memory(&hit.hit.memory.id)?
            .into_iter()
            .take(3)
        {
            provenance.push(format!("claim:{}", claim.id));
        }
        provenance.push(format!("memory:{}", hit.hit.memory.id));

        items.push(ContextPackageItem {
            memory_id: hit.hit.memory.id.clone(),
            layer,
            content,
            tokens,
            full_tokens,
            truncated: full_tokens > allowance,
            score: hit.signals.adjusted_score,
            signals: hit.signals,
            provenance,
            explanation: hit.explanation,
        });
    }

    let mut suggested_queries = Vec::new();
    let task = request.task.trim();
    if omitted
        .iter()
        .any(|item| item.layer == MemoryLayer::Episodic)
    {
        suggested_queries.push(format!("past episodes related to {task}"));
    }
    if omitted
        .iter()
        .any(|item| item.layer == MemoryLayer::Procedural)
    {
        suggested_queries.push(format!("procedures for {task}"));
    }
    if items.is_empty() {
        suggested_queries.push(task.to_string());
    }
    if let Some(session_id) = &request.session_id {
        suggested_queries.push(format!("open questions in working session {session_id}"));
    }
    if !omitted.is_empty() && suggested_queries.is_empty() {
        suggested_queries.push(task.to_string());
    }
    suggested_queries.sort();
    suggested_queries.dedup();
    suggested_queries.truncate(3);

    let expansion = ContextExpansionRequest {
        can_expand: !omitted.is_empty() && remaining > 20,
        remaining_budget: remaining,
        omitted_count: omitted.len(),
        suggested_queries,
    };

    let working_tokens = working
        .as_ref()
        .map(|context| tokenizer.count(&context.render()))
        .unwrap_or(0);
    Ok(ContextPackage {
        task: request.task.clone(),
        goal: request.goal.clone(),
        session_id: request.session_id.clone(),
        token_budget: request.token_budget,
        tokens_used: working_tokens + items.iter().map(|item| item.tokens).sum::<usize>(),
        tokenizer: tokenizer.name().to_string(),
        exact_tokens: tokenizer.is_exact(),
        working,
        items,
        omitted,
        expansion,
        lexical_fallback: retrieval.lexical_fallback,
    })
}

/// Convenience for interfaces that only have a layer name.
pub fn layer_from_kind_name(kind: &str) -> Option<MemoryLayer> {
    kind.parse::<MemoryKind>().ok().map(MemoryLayer::from_kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;
    use crate::indexing::IndexReport;
    use crate::models::NewMemory;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn package_respects_budget_keeps_ids_and_reports_omissions() {
        let mut store = store();
        let embedder = HashingEmbedder::default();
        for index in 0..6 {
            store
                .create_memory(
                    &NewMemory::new(
                        MemoryKind::Semantic,
                        format!(
                            "Rust ownership fact number {index} with a fairly long explanation about memory safety and data races"
                        ),
                    ),
                    "user",
                )
                .unwrap();
        }
        let report: IndexReport = store.reindex(&embedder).unwrap();
        assert!(report.fts_updated >= 6);
        let request = ContextPackageRequest::new("Rust ownership memory safety")
            .with_budget(90)
            .with_goal("explain ownership");
        let package = assemble_context_package_with_tokenizer(
            &mut store,
            &request,
            &embedder,
            &HeuristicTokenizer,
        )
        .unwrap();
        assert!(package.tokens_used <= package.token_budget, "{package:?}");
        assert!(!package.items.is_empty());
        for item in &package.items {
            assert!(!item.memory_id.is_empty());
            assert!(item
                .provenance
                .iter()
                .any(|entry| entry.starts_with("memory:")));
        }
        assert!(!package.omitted.is_empty());
        assert!(
            !package.expansion.can_expand || package.expansion.remaining_budget > 20,
            "{package:?}"
        );
        assert!(!package.expansion.suggested_queries.is_empty());
        assert!(package.render().contains(&package.items[0].memory_id));
    }

    #[test]
    fn layer_filters_are_explained_and_working_memory_is_included() {
        let mut store = store();
        let embedder = HashingEmbedder::default();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Episodic, "Yesterday we discussed the vault"),
                "user",
            )
            .unwrap();
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "The vault is SQLite"),
                "user",
            )
            .unwrap();
        store.reindex(&embedder).unwrap();
        let session = store
            .create_working_session(
                &super::super::NewWorkingSession::new("agent-a").with_goal("vault design"),
            )
            .unwrap();
        store
            .add_working_item(
                &session.id,
                &super::super::NewWorkingItem::new(
                    super::super::WorkingItemRole::Decision,
                    "Use SQLite",
                ),
            )
            .unwrap();
        let request = ContextPackageRequest::new("vault")
            .with_session(&session.id)
            .only_layers(vec![MemoryLayer::Semantic]);
        let package = assemble_context_package(&mut store, &request, &embedder).unwrap();
        assert!(package.working.is_some());
        assert!(package
            .items
            .iter()
            .all(|item| item.layer == MemoryLayer::Semantic));
        assert!(package
            .omitted
            .iter()
            .any(|item| item.reason.contains("excluded")));
    }
}

//! Shared retrieval integration between the primary AI Brain memory store and
//! the read-only external knowledge engine.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::db::Store;
use crate::embedding::Embedder;
use crate::error::{KhemnoraError, Result};
use crate::knowledge_engine::types::{
    KnowledgeHit, KnowledgeSearchQuery, KnowledgeSearchResult, Provenance,
};
use crate::knowledge_engine::KnowledgeEngine;
use crate::models::{Memory, MemoryKind, NewMemory, VerificationStatus};
use crate::retrieval::{RetrievalHit, RetrievalQuery};

const BRAIN_RRF_K: f64 = 60.0;

/// A combined retrieval request. Memory and external knowledge retain their
/// own typed result sets and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrainRetrievalRequest {
    pub text: String,
    pub limit: usize,
    #[serde(default = "default_true")]
    pub include_memories: bool,
    #[serde(default = "default_true")]
    pub include_knowledge: bool,
    #[serde(default)]
    pub memory_query: RetrievalQuery,
    #[serde(default)]
    pub knowledge_query: KnowledgeSearchQuery,
}

fn default_true() -> bool {
    true
}

impl BrainRetrievalRequest {
    pub fn new(text: impl Into<String>, limit: usize) -> Self {
        let text = text.into();
        let limit = limit.clamp(1, 100);
        let memory_query = RetrievalQuery {
            limit,
            ..RetrievalQuery::default()
        };
        let knowledge_query = KnowledgeSearchQuery {
            limit,
            ..KnowledgeSearchQuery::default()
        };
        Self {
            text,
            limit,
            include_memories: true,
            include_knowledge: true,
            memory_query,
            knowledge_query,
        }
    }

    pub fn memories_only(mut self) -> Self {
        self.include_knowledge = false;
        self
    }

    pub fn knowledge_only(mut self) -> Self {
        self.include_memories = false;
        self
    }
}

/// Distinguishes user-authored memory evidence from external repository data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    UserMemory,
    ExternalKnowledge,
}

/// One ranked piece of evidence. External knowledge is explicitly tagged and
/// marked untrusted; it is never merged into a user memory record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrainEvidence {
    pub kind: EvidenceKind,
    /// Reciprocal-rank-fusion score normalized against the best fused result.
    pub score: f64,
    pub fused_score: f64,
    pub memory: Option<RetrievalHit>,
    pub knowledge: Option<KnowledgeHit>,
    pub read_only: bool,
    /// True when this evidence came from imported repository content.
    pub untrusted_external: bool,
}

/// Combined result with separate channels preserved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrainRetrievalResult {
    pub text: String,
    pub memories: Vec<RetrievalHit>,
    pub knowledge: KnowledgeSearchResult,
    pub combined: Vec<BrainEvidence>,
    pub memory_count: usize,
    pub knowledge_count: usize,
    pub knowledge_read_only: bool,
    /// Always true: retrieval itself never promotes external content.
    pub automatic_promotion: bool,
}

impl KnowledgeEngine {
    /// Retrieve across primary memories and read-only external knowledge.
    ///
    /// Rankings from the two channels are fused with reciprocal rank fusion
    /// (`k = 60`). Channel membership and provenance remain intact in every
    /// combined evidence item. External content is never promoted to memory.
    pub fn combined_search(
        &self,
        store: &Store,
        embedder: &dyn Embedder,
        request: &BrainRetrievalRequest,
    ) -> Result<BrainRetrievalResult> {
        let limit = request.limit.clamp(1, 100);
        let text = request.text.trim();
        if text.is_empty() {
            return Err(KhemnoraError::Invalid(
                "combined retrieval text must not be empty".to_string(),
            ));
        }
        let memories = if request.include_memories {
            let mut query = request.memory_query.clone();
            query.text = Some(text.to_string());
            query.limit = limit;
            store.hybrid_search(&query, embedder)?.hits
        } else {
            Vec::new()
        };
        let knowledge = if request.include_knowledge {
            let mut query = request.knowledge_query.clone();
            if query
                .text
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                query.text = Some(text.to_string());
            }
            if query
                .exact_symbol
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                query.exact_symbol = None;
            }
            query.limit = limit;
            self.search(&query)?
        } else {
            KnowledgeSearchResult {
                hits: Vec::new(),
                candidate_count: 0,
                sources_searched: 0,
                cache_hit: false,
                cache_key: String::new(),
                index_revision: String::new(),
                read_only: true,
            }
        };

        let mut combined = Vec::with_capacity(memories.len() + knowledge.hits.len());
        for (rank, hit) in memories.iter().enumerate() {
            let fused = 1.0 / (BRAIN_RRF_K + rank as f64 + 1.0);
            combined.push(BrainEvidence {
                kind: EvidenceKind::UserMemory,
                score: fused,
                fused_score: fused,
                memory: Some(hit.clone()),
                knowledge: None,
                read_only: false,
                untrusted_external: false,
            });
        }
        for (rank, hit) in knowledge.hits.iter().enumerate() {
            let fused = 1.0 / (BRAIN_RRF_K + rank as f64 + 1.0);
            combined.push(BrainEvidence {
                kind: EvidenceKind::ExternalKnowledge,
                score: fused,
                fused_score: fused,
                memory: None,
                knowledge: Some(hit.clone()),
                read_only: true,
                untrusted_external: true,
            });
        }
        let max_fused = combined
            .iter()
            .map(|evidence| evidence.fused_score)
            .fold(0.0f64, f64::max);
        if max_fused > 0.0 {
            for evidence in &mut combined {
                evidence.score = (evidence.fused_score / max_fused).clamp(0.0, 1.0);
            }
        }
        combined.sort_by(|left, right| {
            right
                .fused_score
                .partial_cmp(&left.fused_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| evidence_rank(left.kind).cmp(&evidence_rank(right.kind)))
                .then_with(|| evidence_key(left).cmp(&evidence_key(right)))
        });
        combined.truncate(limit.saturating_mul(2).max(limit));

        Ok(BrainRetrievalResult {
            text: text.to_string(),
            memory_count: memories.len(),
            knowledge_count: knowledge.hits.len(),
            knowledge_read_only: knowledge.read_only,
            automatic_promotion: false,
            memories,
            knowledge,
            combined,
        })
    }
}

fn evidence_rank(kind: EvidenceKind) -> u8 {
    match kind {
        EvidenceKind::UserMemory => 0,
        EvidenceKind::ExternalKnowledge => 1,
    }
}

fn evidence_key(evidence: &BrainEvidence) -> String {
    if let Some(memory) = &evidence.memory {
        return memory.memory.id.clone();
    }
    if let Some(knowledge) = &evidence.knowledge {
        return format!(
            "{}:{}",
            knowledge.provenance.source_id, knowledge.provenance.path
        );
    }
    String::new()
}

/// Explicit, caller-driven promotion of one external hit into the user vault.
///
/// This is the only path provided for turning external knowledge into a user
/// memory. Retrieval never calls it. The resulting memory is unverified, keeps
/// complete external provenance in metadata and is tagged so it remains
/// distinguishable from user-authored knowledge.
pub fn promote_knowledge_hit(
    store: &mut Store,
    hit: &KnowledgeHit,
    actor: &str,
    promoted_content: Option<&str>,
) -> Result<Memory> {
    let content = promoted_content
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| hit.snippet.trim());
    if content.is_empty() {
        return Err(KhemnoraError::Invalid(
            "cannot promote an empty knowledge snippet".to_string(),
        ));
    }
    let provenance = &hit.provenance;
    let content = format!(
        "{content}\n\n[External reference: {} @ {} ({})]",
        provenance.source_name,
        provenance.revision.chars().take(12).collect::<String>(),
        provenance.path
    );
    let new_memory = NewMemory {
        kind: MemoryKind::Semantic,
        content,
        abstraction: Some(hit.title.clone()),
        cue_anchors: Vec::new(),
        confidence: 0.5,
        verification: VerificationStatus::Unverified,
        importance: 0.5,
        valid_from: None,
        valid_to: None,
        tags: vec![
            "external-knowledge".to_string(),
            format!("source:{}", provenance.source_id),
        ],
        metadata: json!({
            "origin": "external_knowledge",
            "promotion": "explicit_user_action",
            "source_untrusted": true,
            "provenance": provenance_json(provenance),
            "license": provenance.license,
            "repository": provenance.origin,
            "revision": provenance.revision,
            "path": provenance.path,
            "content_hash": provenance.content_hash,
            "generation": provenance.generation,
            "index_revision": provenance.index_revision,
            "read_only_snapshot": true
        }),
    };
    store.create_memory(&new_memory, actor)
}

fn provenance_json(provenance: &Provenance) -> serde_json::Value {
    serde_json::to_value(provenance).unwrap_or_else(|_| json!({}))
}

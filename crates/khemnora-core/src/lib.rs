//! KHEMNORA core: authoritative knowledge storage, memory records and knowledge operations.

pub mod agent;
pub mod ai;
pub mod backup;
pub mod config;
pub mod context;
pub mod db;
pub mod embedding;
pub mod error;
pub mod evaluation;
pub mod graph;
pub mod handoff;
pub mod indexing;
pub mod intelligence;
pub mod lifecycle;
pub mod mcp;
pub mod migrations;
pub mod models;
pub mod provider;
pub mod retrieval;
pub mod security;
pub mod tokens;

mod text;

pub use agent::{AgentApi, AgentIdentity, RememberOutcome};
pub use ai::{
    analyze_contradictions, consolidate_memories, extract_memories, suggest_relationships,
    summarize_memory, ConsolidationPlan, ContradictionAnalysis, ExtractedMemory, ExtractionResult,
    RelationshipSuggestion,
};
pub use config::{AiConfig, Config};
pub use context::{AssembledContext, ContextProfile, ContextRequest, ContextSection};
pub use db::Store;
pub use embedding::{Embedder, HashingEmbedder};
pub use error::{KhemnoraError, Result};
pub use evaluation::{
    ranking_metrics, CaseRanking, ContextStrategy, EvaluationCase, EvaluationReport,
    RankingMetrics, RetrievalEvaluationReport, StrategyMetrics,
};
pub use graph::{normalize_entity_type, normalize_name, normalize_relation_type};
pub use handoff::{HandoffEvidence, HandoffPackage, HandoffRequest};
pub use indexing::IndexReport;
pub use intelligence::{
    calibrate_confidence, score_memory, supersede_memory, temporal_state, DecayAction, DecayPolicy,
    DecayRecommendation, EvidenceQuality, MemoryExplanation, MemoryScore, MemorySynthesis,
    NearDuplicatePair, ScoringPolicy, SynthesisClaim, TemporalState,
};
pub use lifecycle::normalize_link_type;
pub use mcp::{serve_stdio, McpServer};
pub use models::{
    AuditEntry, ContradictionCandidate, Document, DuplicateGroup, Entity, GraphIssue,
    GraphNeighborhood, Memory, MemoryFilter, MemoryKind, MemoryLink, MemoryPatch, MemoryRevision,
    MemorySource, NewDocument, NewEntity, NewMemory, NewRelationship, Relationship, Stats,
    VerificationStatus,
};
pub use provider::{
    provider_from_config, CompletionRequest, CompletionResponse, LanguageProvider,
    OpenAICompatibleProvider, API_KEY_ENV,
};
pub use retrieval::{RetrievalHit, RetrievalQuery, RetrievalResult};
pub use security::{resolve_within, validate_relative_path, Capability, PermissionPolicy};
pub use tokens::{estimate, HeuristicTokenizer, TokenEstimate, Tokenizer};

/// RFC 3339 timestamp in UTC, millisecond precision.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

//! KHEMNORA core: authoritative knowledge storage, memory records and knowledge operations.

// The native SQLite library (with encryption) is supplied by this crate.
use khemnora_sqlite as _;

pub mod agent;
pub mod ai;
pub mod audit;
pub mod auth;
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
pub mod vault;

mod text;

pub use agent::{AgentApi, AgentIdentity, RememberOutcome};
pub use ai::{
    analyze_contradictions, consolidate_memories, extract_memories, suggest_relationships,
    summarize_memory, ConsolidationPlan, ContradictionAnalysis, ExtractedMemory, ExtractionResult,
    RelationshipSuggestion,
};
pub use audit::{AuditCheckpoint, AuditVerification, CheckpointState};
pub use auth::{
    authenticate, create_client, list_clients, revalidate, revoke_client, rotate_token,
    set_capabilities, AuthLimiter, ClientRecord, IssuedClient, McpPrincipal, MCP_TASK_ENV,
    MCP_TOKEN_ENV, MCP_TOKEN_FILE_ENV,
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
pub use mcp::{serve_stdio, serve_stdio_authenticated, McpServer};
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
pub use vault::{
    database_is_encrypted, format_recovery_key, open_session, CreatedVault, UnlockSource, Vault,
    VaultKeyEnvelope, VaultSecret,
};

/// RFC 3339 timestamp in UTC, millisecond precision.
pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

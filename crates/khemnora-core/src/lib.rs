//! KHEMNORA core: authoritative knowledge storage, memory records and knowledge operations.

// The native SQLite library (with encryption) is supplied by this crate.
use khemnora_sqlite as _;

pub mod agent;
pub mod ai;
pub mod ann;
pub mod audit;
pub mod auth;
pub mod backup;
pub mod cognitive;
pub mod components;
pub mod config;
pub mod context;
pub mod db;
pub mod diagnostics;
pub mod embedding;
pub mod embedding_model;
pub mod entity_intelligence;
pub mod error;
pub mod evaluation;
pub mod generation;
pub mod graph;
pub mod handoff;
pub mod indexing;
pub mod intelligence;
pub mod knowledge;
pub mod knowledge_engine;
pub mod knowledge_integrity;
pub mod lifecycle;
pub mod mcp;
pub mod memory_ai;
pub mod migrations;
pub mod model_capability;
pub mod model_hub;
pub mod model_runtime;
pub mod models;
#[cfg(feature = "neural")]
pub mod neural;
pub mod notifications;
pub mod organization;
pub mod portability;
pub mod provenance;
pub mod provider;
pub mod quality_metrics;
pub mod quality_review;
pub mod retrieval;
pub mod retrieval_evaluation;
pub mod security;
pub mod tokens;
pub mod topic_summary;
pub mod vault;

mod text;

pub use agent::{AgentApi, AgentIdentity, RememberOutcome};
pub use ai::{
    analyze_contradictions, consolidate_memories, extract_memories, suggest_relationships,
    summarize_memory, ConsolidationPlan, ContradictionAnalysis, ExtractedMemory, ExtractionResult,
    RelationshipSuggestion,
};
pub use ann::{AnnBuildReport, AnnMeta, AnnSearch, AnnStatus, AnnVerification};
pub use audit::{AuditCheckpoint, AuditVerification, CheckpointState};
pub use auth::{
    authenticate, create_client, list_clients, revalidate, revoke_client, rotate_token,
    set_capabilities, AuthLimiter, ClientRecord, IssuedClient, McpPrincipal, MCP_TASK_ENV,
    MCP_TOKEN_ENV, MCP_TOKEN_FILE_ENV,
};
pub use cognitive::{
    assemble_context_package, score_signals, ContextExpansionRequest, ContextPackage,
    ContextPackageItem, ContextPackageRequest, FeedbackAdjustment, FeedbackOutcome,
    LifecycleRecommendation, LimitDecision, LimitScope, LimitScopeKind, MaintenanceKind,
    MaintenanceRunReport, MaintenanceStatus, MaintenanceTask, MemoryDecisionKind,
    MemoryDecisionPlan, MemoryLimits, MemoryLimitsInput, MemoryMetrics, NewMaintenanceTask,
    NewMemoryDecision, OmittedContextItem, TaskFeedback, TaskFeedbackInput,
};
pub use cognitive::{
    builtin_evaluation_dataset, evaluate_retrieval_learning, retrieval_context_key, TaskOutcome,
};
pub use cognitive::{
    cognitive_retrieve, decide_policy, default_cognitive_policy, inspect_memory_cognition, observe,
    process_memory_events, reflect, AttentionContext, AttentionScore, AutonomyLevel,
    AutonomyPolicy, AutonomyPolicyInput, CandidateSource, Classification, CognitiveHit,
    CognitiveOverview, CognitiveProposalStatus, CognitiveRetrievalRequest,
    CognitiveRetrievalResult, ConsolidationCandidate, EncodePlan, EpisodicSynthesisOutcome,
    EventProcessReport, EvolutionRequest, LearningSignal, MemoryCandidate, MemoryEvent,
    MemoryEventKind, MemoryEventStatus, MemoryLayer, MemoryOperation, MemoryProposal,
    MemoryProposalKind, MemoryScoreBreakdown, MemoryScoreSignals, MemoryScoreWeights,
    NewMemoryProposal, NewWorkingItem, NewWorkingSession, ObserveOutcome, ObserveRequest,
    PolicyAction, PolicyDecision, PolicyScope, PolicyScopeKind, ReflectionFinding,
    ReflectionFindingKind, ReflectionReport, RetrievalEvaluationDataset, RetrievalSignals,
    ScoreContext, SignalContribution, WorkingContext, WorkingContextItem, WorkingItem,
    WorkingItemRole, WorkingSession, WorkingSessionStatus,
};
pub use components::{
    component_status, ComponentOverall, ComponentReport, ComponentState, ComponentStatus,
};
pub use config::{AiConfig, Config};
pub use context::{AssembledContext, ContextProfile, ContextRequest, ContextSection};
pub use db::Store;
pub use diagnostics::{
    list_backups, summarize_clients, vault_checks, vault_diagnostics, AuditSummary, BackupFile,
    CheckState, ClientSummary, DiagnosticCheck, VaultDiagnostics,
};
pub use embedding::{Embedder, HashingEmbedder};
pub use embedding_model::{
    embedding_architecture, embedding_capability, multilingual_embedding, EmbeddingCapability,
    EmbeddingConfig, EmbeddingPlan, EmbeddingProvider, InstalledModel, LoadedEmbedder, ModelSpec,
    KNOWN_MODELS, MODEL_DIR_ENV, MODEL_FILE_ENV,
};
pub use entity_intelligence::{
    EntityAliasRecord, EntityCandidate, EntityMatchKind, EntityMergeOutcome, EntityMergeRecord,
    EntityResolution, EntityValidationIssue, MemoryEntityLink,
};
pub use error::{KhemnoraError, Result};
pub use evaluation::{
    ranking_metrics, CaseRanking, ContextStrategy, EvaluationCase, EvaluationReport,
    RankingMetrics, RetrievalEvaluationReport, StrategyMetrics,
};
pub use generation::{
    CancelToken, GenerationConfig, GenerationFinish, GenerationOutcome, Utf8Stream,
};
pub use graph::{
    normalize_entity_type, normalize_name, normalize_relation_type, ConnectionStep, ConnectionVia,
    EntityCluster, MemoryConnection,
};
pub use handoff::{HandoffEvidence, HandoffPackage, HandoffRequest};
pub use indexing::{EmbeddingStatus, IndexReport, StoredEmbeddingModel};
pub use intelligence::{
    calibrate_confidence, score_memory, supersede_memory, temporal_state, ClaimSupport,
    DecayAction, DecayPolicy, DecayRecommendation, EvidenceQuality, MemoryExplanation, MemoryScore,
    MemorySynthesis, NearDuplicatePair, ScoringPolicy, SynthesisClaim, TemporalState,
};
pub use knowledge::{
    canonical_pair, canonical_scope, claim_content_key, evaluate_claim_confidence, fold_for_match,
    normalize_entity_name, normalize_predicate, normalize_unit, parse_instant, Claim,
    ClaimConfidence, ClaimConfidenceInputs, ClaimEvidence, ClaimStatus, ConsolidationHistoryEntry,
    ConsolidationKind, ConsolidationPreview, ConsolidationProposal, EvidenceReliability,
    KnowledgeJob, KnowledgeJobKind, KnowledgeJobStatus, KnowledgeRelation, KnowledgeRelationFilter,
    KnowledgeRelationKind, KnowledgeSubjectKind, NewClaim, NewConsolidationProposal,
    NewKnowledgeRelation, ProposalStatus, RelationStatus, SourceReliability, TemporalRelation,
    TimeInterval,
};
pub use knowledge_engine::ast::{
    supported_languages, AstExtraction, AstOutcome, ExtractedImport, ExtractedReference,
    ExtractedSymbol, PARSER_REGISTRY_VERSION,
};
pub use knowledge_engine::brain::{
    promote_knowledge_hit, BrainEvidence, BrainRetrievalRequest, BrainRetrievalResult, EvidenceKind,
};
pub use knowledge_engine::embedding_provider::{
    EmbeddingBackendInfo, EmbeddingProviderConfig, EmbeddingProviderInfo,
    KnowledgeEmbeddingProvider,
};
pub use knowledge_engine::evaluation::{
    compare_engines, evaluate_dataset, KnowledgeEvaluatedHit, KnowledgeEvaluationCase,
    KnowledgeEvaluationCaseResult, KnowledgeEvaluationDataset, KnowledgeEvaluationReport,
};
pub use knowledge_engine::indexer::IndexLimits;
pub use knowledge_engine::types::{
    CacheStatus, CodeImport, CodeReference, DocumentView, EngineStatus, IndexStats,
    KnowledgeCategory, KnowledgeHit, KnowledgePackView, KnowledgeSearchMode, KnowledgeSearchQuery,
    KnowledgeSearchResult, PackMetadata, PackRequest, PinRequest, Provenance, RecoverySummary,
    SnapshotSummary, SourceKind, SourceManifest, SourceOperation, SourceRequest, SourceStatusView,
    SymbolMatch, VerificationReport,
};
pub use knowledge_engine::KnowledgeEngine;
pub use knowledge_integrity::{
    claim_relation_summary, ClaimRelationCandidate, IntegrityScanReport, NearDuplicateCandidate,
    MAX_INTEGRITY_CLAIMS, MAX_INTEGRITY_MEMORIES, MAX_NEAR_DUPLICATE_PAIRS,
};
pub use lifecycle::normalize_link_type;
pub use mcp::{
    protocol_version, serve_jsonrpc, serve_stdio, serve_stdio_authenticated, tool_catalog,
    tools_without_capability, McpServer, McpToolInfo,
};
pub use memory_ai::{
    enrich_memory, extract_structured_knowledge, persist_extraction, related_memories,
    summarize_memories, summarize_text, AiEntity, AiFact, AiRelationship, CollectionSummary,
    DuplicateCandidate, FactOrigin, MemoryEnrichment, StructuredExtraction, SummaryOptions,
};
pub use migrations::{MigrationOutcome, MigrationStatus, PendingMigration};
pub use model_hub::{
    acceleration_backend, acceleration_note, assess, cuda_toolkit_present, hardware_profile,
    hf_connect_user, hf_disconnect_user, hf_identity_status, Compatibility, DownloadControl,
    DownloadOutcome, GpuInfo, HardwareProfile, HfClient, HfIdentity, HfModelInfo, IntegrityStatus,
    ModelAssessment, ModelDownloadOutcome, ModelFeature, ModelFile, ModelRecommendation,
};
pub use model_runtime::{
    backend_version, generation_evidence_path, generation_runtime_status, load_evidence,
    load_generation_evidence, runtime_status, verify_embedding_model, verify_generation_model,
    RuntimeEvidence, RuntimeStatus, GENERATION_EVIDENCE_SUFFIX,
};
pub use models::{
    AuditEntry, ContradictionCandidate, Document, DuplicateGroup, Entity, GraphIssue,
    GraphNeighborhood, Memory, MemoryFilter, MemoryKind, MemoryLink, MemoryPatch, MemoryRevision,
    MemorySource, NewDocument, NewEntity, NewMemory, NewRelationship, Relationship, Stats,
    VerificationStatus,
};
#[cfg(feature = "neural")]
pub use neural::{Generator, NeuralConfig, NeuralEmbedder, Pooling};
pub use notifications::{
    NewNotification, Notification, NotificationAction, NotificationCategory, NotificationFilter,
    NotificationPolicy, NotificationProgress, NotificationSeverity, NotificationSummary,
    NotificationTarget, MAX_NOTIFICATION_PAGE,
};
pub use portability::{
    ExportedEntityLink, ExportedMemory, ExportedMemoryLink, ImportOptions, ImportReport,
    ImportSkip, MemoryExport, EXPORT_FORMAT, EXPORT_VERSION, MAX_IMPORT_BYTES,
    MAX_PORTABILITY_MEMORIES,
};
pub use provenance::{
    ConsolidationOutcome, DocumentEvidence, EvidenceLineage, MAX_JOB_BATCHES, MAX_JOB_BATCH_SIZE,
};
pub use provider::{
    provider_for_vault, provider_for_vault_with_cancel, provider_from_config, CompletionRequest,
    CompletionResponse, LanguageProvider, LocalProvider, OpenAICompatibleProvider, API_KEY_ENV,
    LOCAL_PROVIDER,
};
pub use retrieval::{RetrievalHit, RetrievalQuery, RetrievalResult, SearchMode};
pub use retrieval_evaluation::{
    builtin_knowledge_maintenance_benchmark, builtin_paraphrase_benchmark,
    builtin_thai_english_benchmark, evaluate_retrieval_benchmark,
    evaluate_retrieval_benchmark_with, MissReason, RetrievalBenchmark, RetrievalBenchmarkCase,
    RetrievalBenchmarkDocument, RetrievalBenchmarkMetrics, RetrievalBenchmarkMiss,
    RetrievalBenchmarkOptions, RetrievalBenchmarkReport,
};
pub use security::{resolve_within, validate_relative_path, Capability, PermissionPolicy};
pub use tokens::{estimate, HeuristicTokenizer, TokenEstimate, Tokenizer};
pub use vault::{
    database_is_encrypted, format_recovery_key, open_session, CreatedVault, UnlockSource, Vault,
    VaultKeyEnvelope, VaultSecret,
};

/// RFC 3339 timestamp in UTC, millisecond precision.
pub fn now_rfc3339() -> String {
    format_rfc3339_millis(jiff::Timestamp::now())
}

/// Format an instant as RFC 3339 in UTC with millisecond precision.
pub fn format_rfc3339_millis(timestamp: jiff::Timestamp) -> String {
    timestamp.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Parse an RFC 3339 instant. Returns `None` instead of guessing on bad input.
pub fn parse_rfc3339(value: &str) -> Option<jiff::Timestamp> {
    value.trim().parse().ok()
}

/// Shift an RFC 3339 instant, keeping the persisted millisecond UTC format.
pub fn shift_rfc3339(value: &str, duration: jiff::SignedDuration) -> Option<String> {
    parse_rfc3339(value).map(|timestamp| format_rfc3339_millis(timestamp + duration))
}

//! Multi-layered cognitive and agentic memory.
//!
//! The cognitive layer sits on top of the existing authoritative storage. It
//! does not introduce a second database or a parallel graph: memories remain
//! rows in `memories`, associations use `memory_links` and the entity graph,
//! reviewable knowledge changes use the existing proposal machinery, and the
//! new tables only hold cognitive state that had no home before (working
//! memory, autonomy policy, agent proposals, a durable event outbox, usage
//! signals and reflection runs).
//!
//! Determinism is the default. Classification, attention, deduplication,
//! consolidation summaries and retrieval explanations are local algorithms.
//! An optional [`crate::provider::LanguageProvider`] can refine a proposal, but
//! no operation requires one and a provider failure never mutates a memory.

use std::collections::BTreeMap;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{KhemnoraError, Result};
use crate::models::{MemoryKind, VerificationStatus};

pub mod attention;
pub mod consolidation;
pub mod context_package;
pub mod decision;
pub mod engine;
pub mod evaluation;
pub mod events;
pub mod evolution;
pub mod feedback;
pub mod insights;
pub mod learning;
pub mod limits;
pub mod maintenance;
pub mod policy;
pub mod proposals;
pub mod reflection;
pub mod retrieval;
pub mod score;
pub mod utility;
pub mod working;

pub use attention::{
    attention_score, classify_candidate, encode_candidate, extract_candidates, extract_entities,
};
pub use consolidation::{
    ConsolidationCandidate, EpisodicSynthesisOutcome, ReflectionConsolidationSummary,
};
pub use context_package::{
    assemble_context_package, assemble_context_package_with_tokenizer, ContextExpansionRequest,
    ContextPackage, ContextPackageItem, ContextPackageRequest, OmittedContextItem,
};
pub use decision::{
    conflict_score, decide_memory, detect_conflicts, enrichment_gain, memory_is_protected,
    memory_is_sensitive, LifecycleRecommendation, MemoryDecisionKind, MemoryDecisionPlan,
    MemoryMetrics, NewMemoryDecision,
};
pub use engine::{
    inspect_memory_cognition, observe, CognitiveInspection, CognitiveOverview, ObserveOutcome,
    ObserveRequest, ObservedCandidate, ObservedDecision,
};
pub use evaluation::{
    builtin_evaluation_dataset, evaluate_retrieval_learning, EvaluationDocument, EvaluationQuery,
    EvaluationTrainingCase, RetrievalEvaluationComparison, RetrievalEvaluationDataset,
    RetrievalEvaluationMetrics,
};
pub use events::{
    process_memory_events, EventProcessReport, MemoryEvent, MemoryEventKind, MemoryEventStatus,
};
pub use evolution::{
    EvolutionFinding, EvolutionFindingKind, EvolutionRequest, EvolutionStatus, MemoryEvolutionRun,
};
pub use feedback::{
    FeedbackAdjustment, FeedbackOutcome, TaskFeedback, TaskFeedbackInput, TaskOutcome,
};
pub use insights::{
    KnowledgeGapInsight, LearningProgress, MemoryIntelligenceReport, MemorySignalInsight,
    UsefulMemory,
};
pub use learning::{
    retrieval_context_key, AdaptiveRetrievalSettings, LearnedRetrievalWeights, LearningGuardReport,
    LearningHealth, LearningSignal, RetrievalContextStat, RetrievalFeatureVector,
    RetrievalLearningHistoryEntry, RetrievalLearningUpdate,
};
pub use limits::{LimitDecision, LimitScope, LimitScopeKind, MemoryLimits, MemoryLimitsInput};
pub use maintenance::{
    MaintenanceKind, MaintenanceRunReport, MaintenanceStatus, MaintenanceTask, NewMaintenanceTask,
};
pub use policy::{
    decide_policy, default_cognitive_policy, AutonomyLevel, AutonomyPolicy, AutonomyPolicyInput,
    MemoryOperation, PolicyAction, PolicyDecision, PolicyScope, PolicyScopeKind,
};
pub use proposals::{
    CognitiveProposalStatus, MemoryProposal, MemoryProposalHistoryEntry, MemoryProposalKind,
    NewMemoryProposal,
};
pub use reflection::{reflect, ReflectionFinding, ReflectionFindingKind, ReflectionReport};
pub use retrieval::{
    cognitive_retrieve, CognitiveHit, CognitiveRetrievalRequest, CognitiveRetrievalResult,
    RetrievalSignals, SignalContribution,
};
pub use score::{
    score_signals, MemoryScoreBreakdown, MemoryScoreSignals, MemoryScoreWeights, ScoreContext,
};
pub use utility::{
    ContextUtility, LearningLabelOutcome, MemoryUtilityEstimate, MemoryUtilityHistoryEntry,
    UTILITY_DECAY_FLOOR, UTILITY_HALF_LIFE_DAYS,
};
pub use working::{
    NewWorkingItem, NewWorkingSession, WorkingContext, WorkingContextItem, WorkingItem,
    WorkingItemRole, WorkingSession, WorkingSessionStatus,
};

/// Largest number of candidates extracted from one observation.
pub const MAX_CANDIDATES_PER_OBSERVATION: usize = 16;
/// Largest candidate pool examined by one attention/deduplication pass.
pub const MAX_ATTENTION_MEMORIES: usize = 200;
/// Default working-session lifetime in minutes.
pub const DEFAULT_WORKING_TTL_MINUTES: i64 = 240;
/// Hard cap on items returned from one working session.
pub const MAX_WORKING_ITEMS: usize = 500;
/// Hard cap on items assembled into one working context.
pub const MAX_WORKING_CONTEXT_ITEMS: usize = 128;
/// Attempts before an event is parked as `dead`.
pub const MAX_EVENT_ATTEMPTS: i64 = 5;
/// Lease length for a claimed event, in minutes.
pub const EVENT_LEASE_MINUTES: i64 = 5;
/// Largest page of proposals or events returned at once.
pub const MAX_COGNITIVE_PAGE: usize = 200;
/// Memories examined by one reflection run.
pub const MAX_REFLECTION_MEMORIES: usize = 500;
/// Members allowed in one episodic consolidation cluster.
pub const MAX_CONSOLIDATION_CLUSTER: usize = 24;

/// The four cognitive memory layers.
///
/// Existing [`MemoryKind`] values map onto these layers: `project` and
/// `strategic` memories are semantic knowledge with a context tag, so no
/// stored kind changes when the cognitive view is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLayer {
    Working,
    Episodic,
    Semantic,
    Procedural,
}

impl MemoryLayer {
    pub const ALL: [MemoryLayer; 4] = [
        MemoryLayer::Working,
        MemoryLayer::Episodic,
        MemoryLayer::Semantic,
        MemoryLayer::Procedural,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MemoryLayer::Working => "working",
            MemoryLayer::Episodic => "episodic",
            MemoryLayer::Semantic => "semantic",
            MemoryLayer::Procedural => "procedural",
        }
    }

    /// Cognitive layer of a stored memory kind.
    pub fn from_kind(kind: MemoryKind) -> Self {
        match kind {
            MemoryKind::Working => MemoryLayer::Working,
            MemoryKind::Episodic => MemoryLayer::Episodic,
            MemoryKind::Procedural => MemoryLayer::Procedural,
            MemoryKind::Semantic | MemoryKind::Project | MemoryKind::Strategic => {
                MemoryLayer::Semantic
            }
        }
    }

    /// Stored kind used when this layer creates a memory.
    pub fn to_kind(self) -> MemoryKind {
        match self {
            MemoryLayer::Working => MemoryKind::Working,
            MemoryLayer::Episodic => MemoryKind::Episodic,
            MemoryLayer::Semantic => MemoryKind::Semantic,
            MemoryLayer::Procedural => MemoryKind::Procedural,
        }
    }
}

impl std::fmt::Display for MemoryLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryLayer {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "working" | "working_memory" => Ok(MemoryLayer::Working),
            "episodic" | "episode" => Ok(MemoryLayer::Episodic),
            "semantic" | "fact" | "knowledge" => Ok(MemoryLayer::Semantic),
            "procedural" | "procedure" | "skill" => Ok(MemoryLayer::Procedural),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown memory layer `{other}` (expected one of: working, episodic, semantic, procedural)"
            ))),
        }
    }
}

/// Where a candidate memory came from. The source controls the trust ceiling
/// and the default verification state; it is never silently upgraded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateSource {
    /// Direct statement by the user.
    UserAssertion,
    /// Observation made by an agent, possibly through a model.
    AgentObservation,
    /// Output of an executed tool or command.
    ToolResult,
    /// Passage read from a stored document.
    RetrievedDocument,
    /// Conclusion derived by reasoning rather than observed.
    Inference,
}

impl CandidateSource {
    pub fn as_str(self) -> &'static str {
        match self {
            CandidateSource::UserAssertion => "user_assertion",
            CandidateSource::AgentObservation => "agent_observation",
            CandidateSource::ToolResult => "tool_result",
            CandidateSource::RetrievedDocument => "retrieved_document",
            CandidateSource::Inference => "inference",
        }
    }

    /// Verification state a newly encoded memory starts with.
    pub fn default_verification(self) -> VerificationStatus {
        match self {
            CandidateSource::UserAssertion => VerificationStatus::UserProvided,
            CandidateSource::AgentObservation => VerificationStatus::AiGenerated,
            CandidateSource::ToolResult | CandidateSource::RetrievedDocument => {
                VerificationStatus::Unverified
            }
            CandidateSource::Inference => VerificationStatus::Inference,
        }
    }

    /// Prior trust in `0.0..=1.0` used by attention and retrieval.
    pub fn trust(self) -> f64 {
        match self {
            CandidateSource::UserAssertion => 0.9,
            CandidateSource::ToolResult => 0.75,
            CandidateSource::RetrievedDocument => 0.6,
            CandidateSource::AgentObservation => 0.55,
            CandidateSource::Inference => 0.45,
        }
    }
}

impl std::fmt::Display for CandidateSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CandidateSource {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "user_assertion" | "user" => Ok(CandidateSource::UserAssertion),
            "agent_observation" | "agent" => Ok(CandidateSource::AgentObservation),
            "tool_result" | "tool" => Ok(CandidateSource::ToolResult),
            "retrieved_document" | "document" => Ok(CandidateSource::RetrievedDocument),
            "inference" => Ok(CandidateSource::Inference),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown candidate source `{other}` (expected one of: user_assertion, agent_observation, tool_result, retrieved_document, inference)"
            ))),
        }
    }
}

/// One thing an agent perceives that might deserve memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryCandidate {
    pub content: String,
    pub layer_hint: Option<MemoryLayer>,
    pub source: CandidateSource,
    pub confidence: Option<f64>,
    pub importance_hint: Option<f64>,
    pub tags: Vec<String>,
    pub entity_names: Vec<String>,
    pub cue_anchors: Vec<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub metadata: Value,
    pub rationale: Option<String>,
}

impl MemoryCandidate {
    pub fn new(content: impl Into<String>, source: CandidateSource) -> Self {
        Self {
            content: content.into(),
            layer_hint: None,
            source,
            confidence: None,
            importance_hint: None,
            tags: Vec::new(),
            entity_names: Vec::new(),
            cue_anchors: Vec::new(),
            valid_from: None,
            valid_to: None,
            metadata: Value::Object(Default::default()),
            rationale: None,
        }
    }

    pub fn with_layer(mut self, layer: MemoryLayer) -> Self {
        self.layer_hint = Some(layer);
        self
    }

    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    pub fn with_entities(mut self, entities: Vec<String>) -> Self {
        self.entity_names = entities;
        self
    }

    pub fn with_importance(mut self, importance: f64) -> Self {
        self.importance_hint = Some(importance.clamp(0.0, 1.0));
        self
    }
}

/// Deterministic layer classification with its evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Classification {
    pub layer: MemoryLayer,
    pub confidence: f64,
    /// Per-layer score in `0.0..=1.0`; ties are broken by [`MemoryLayer::ALL`].
    pub scores: BTreeMap<MemoryLayer, f64>,
    pub reasons: Vec<String>,
    /// Other plausible layers, best first. Never presented as a decision.
    pub alternatives: Vec<MemoryLayer>,
}

/// Inputs available when scoring attention.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttentionContext {
    /// Reference instant, so scoring is reproducible in tests.
    pub now: String,
    /// Current goal or task text.
    pub goal: Option<String>,
    /// Text already active in working memory.
    pub active_context: Vec<String>,
    /// Recorded reliability of the originating source, `0.0..=1.0`.
    pub source_reliability: f64,
    /// Best similarity to an existing memory, `0.0..=1.0`.
    pub max_similarity: f64,
    /// How often this content was observed before.
    pub recurrence: u32,
    /// User-protected or sensitive content.
    pub protected: bool,
}

impl Default for AttentionContext {
    fn default() -> Self {
        Self {
            now: crate::now_rfc3339(),
            goal: None,
            active_context: Vec::new(),
            source_reliability: 0.5,
            max_similarity: 0.0,
            recurrence: 0,
            protected: false,
        }
    }
}

/// Explainable importance score for a candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttentionScore {
    pub score: f64,
    pub novelty: f64,
    pub goal_relevance: f64,
    pub source_trust: f64,
    pub salience: f64,
    pub recurrence: f64,
    pub reasons: Vec<String>,
}

/// A candidate after classification, attention and duplicate checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncodePlan {
    pub normalized_content: String,
    pub content_key: String,
    pub classification: Classification,
    pub attention: AttentionScore,
    pub verification: VerificationStatus,
    pub confidence: f64,
    pub importance: f64,
    pub tags: Vec<String>,
    pub cue_anchors: Vec<String>,
    /// Existing memory with equivalent normalized content, if any.
    pub duplicate_of: Option<String>,
    /// Memories associated with this candidate by retrieval or entities.
    pub related_memory_ids: Vec<String>,
    pub rationale: Vec<String>,
}

impl EncodePlan {
    /// Proposed stored kind for this plan.
    pub fn kind(&self) -> MemoryKind {
        self.classification.layer.to_kind()
    }
}

/// Normalize candidate text: trim and collapse whitespace, preserving script.
///
/// No transliteration and no case folding happen here: the authoritative text
/// keeps its language and case. [`content_key`] is the case-folded identity.
pub fn normalize_content(content: &str) -> String {
    content.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Identity key for duplicate detection: folded, whitespace-collapsed text.
pub fn content_key(content: &str) -> String {
    crate::knowledge::fold_for_match(&normalize_content(content))
}

/// Clamp helper shared by policies and scores.
pub fn unit(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Lowercase alphanumeric terms of `text`, keeping Thai and other scripts.
pub(crate) fn terms(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Overlap coefficient in `0.0..=1.0` between two texts (Jaccard-like but
/// normalized by the smaller term set, so a short goal can match a long memory).
pub(crate) fn overlap(left: &str, right: &str) -> f64 {
    let left: std::collections::BTreeSet<String> = terms(left).into_iter().collect();
    let right: std::collections::BTreeSet<String> = terms(right).into_iter().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let shared = left.intersection(&right).count() as f64;
    shared / left.len().min(right.len()) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_mapping_preserves_every_existing_kind() {
        for kind in MemoryKind::ALL {
            let layer = MemoryLayer::from_kind(kind);
            assert!(!layer.as_str().is_empty());
        }
        assert_eq!(
            MemoryLayer::from_kind(MemoryKind::Project),
            MemoryLayer::Semantic
        );
        assert_eq!(
            MemoryLayer::from_kind(MemoryKind::Strategic),
            MemoryLayer::Semantic
        );
    }

    #[test]
    fn content_identity_handles_case_and_thai() {
        assert_eq!(content_key("  Hello \n World "), content_key("hello world"));
        assert_eq!(
            content_key("ความจำ ระยะยาว"),
            content_key("  ความจำ   ระยะยาว  ")
        );
        assert_ne!(content_key("hello"), content_key("hello there"));
    }

    #[test]
    fn overlap_is_bounded_and_script_neutral() {
        assert_eq!(overlap("", "anything"), 0.0);
        assert!((overlap("rust memory", "memory in rust") - 1.0).abs() < f64::EPSILON);
        assert!(overlap("ความจำ ภาษาไทย", "ภาษาไทย") > 0.0);
    }
}

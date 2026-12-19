use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{KhemnoraError, Result};

/// Category of a memory record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    /// Something that happened, tied to a time and place.
    Episodic,
    /// Durable facts and concepts.
    Semantic,
    /// How to perform a task or skill.
    Procedural,
    /// Short-lived scratch memory for the current task.
    Working,
    /// Knowledge scoped to a project.
    Project,
    /// Long-term direction, goals and strategy.
    Strategic,
}

impl MemoryKind {
    pub const ALL: [MemoryKind; 6] = [
        MemoryKind::Episodic,
        MemoryKind::Semantic,
        MemoryKind::Procedural,
        MemoryKind::Working,
        MemoryKind::Project,
        MemoryKind::Strategic,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryKind::Episodic => "episodic",
            MemoryKind::Semantic => "semantic",
            MemoryKind::Procedural => "procedural",
            MemoryKind::Working => "working",
            MemoryKind::Project => "project",
            MemoryKind::Strategic => "strategic",
        }
    }
}

impl std::fmt::Display for MemoryKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryKind {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "episodic" => Ok(MemoryKind::Episodic),
            "semantic" => Ok(MemoryKind::Semantic),
            "procedural" => Ok(MemoryKind::Procedural),
            "working" => Ok(MemoryKind::Working),
            "project" => Ok(MemoryKind::Project),
            "strategic" => Ok(MemoryKind::Strategic),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown memory kind `{other}` (expected one of: episodic, semantic, procedural, working, project, strategic)"
            ))),
        }
    }
}

/// Provenance / trust state of a memory record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    /// Not yet checked.
    Unverified,
    /// Checked against evidence.
    Verified,
    /// Stated directly by the user.
    UserProvided,
    /// Produced by an AI model.
    AiGenerated,
    /// Derived by reasoning rather than observed.
    Inference,
    /// Contradicted by other knowledge.
    Conflicting,
    /// Superseded or no longer valid.
    Outdated,
}

impl VerificationStatus {
    pub const ALL: [VerificationStatus; 7] = [
        VerificationStatus::Unverified,
        VerificationStatus::Verified,
        VerificationStatus::UserProvided,
        VerificationStatus::AiGenerated,
        VerificationStatus::Inference,
        VerificationStatus::Conflicting,
        VerificationStatus::Outdated,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            VerificationStatus::Unverified => "unverified",
            VerificationStatus::Verified => "verified",
            VerificationStatus::UserProvided => "user_provided",
            VerificationStatus::AiGenerated => "ai_generated",
            VerificationStatus::Inference => "inference",
            VerificationStatus::Conflicting => "conflicting",
            VerificationStatus::Outdated => "outdated",
        }
    }
}

impl std::fmt::Display for VerificationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for VerificationStatus {
    type Err = KhemnoraError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "unverified" => Ok(VerificationStatus::Unverified),
            "verified" => Ok(VerificationStatus::Verified),
            "user_provided" | "user-provided" => Ok(VerificationStatus::UserProvided),
            "ai_generated" | "ai-generated" => Ok(VerificationStatus::AiGenerated),
            "inference" => Ok(VerificationStatus::Inference),
            "conflicting" => Ok(VerificationStatus::Conflicting),
            "outdated" => Ok(VerificationStatus::Outdated),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown verification status `{other}` (expected one of: unverified, verified, user_provided, ai_generated, inference, conflicting, outdated)"
            ))),
        }
    }
}

/// A stored memory record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub id: String,
    pub kind: MemoryKind,
    pub content: String,
    pub abstraction: Option<String>,
    pub cue_anchors: Vec<String>,
    pub confidence: f64,
    pub verification: VerificationStatus,
    pub importance: f64,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub archived_at: Option<String>,
    pub revision: i64,
    pub tags: Vec<String>,
    pub metadata: Value,
}

/// Input for creating a memory record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewMemory {
    pub kind: MemoryKind,
    pub content: String,
    pub abstraction: Option<String>,
    pub cue_anchors: Vec<String>,
    pub confidence: f64,
    pub verification: VerificationStatus,
    pub importance: f64,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub tags: Vec<String>,
    pub metadata: Value,
}

impl NewMemory {
    pub fn new(kind: MemoryKind, content: impl Into<String>) -> Self {
        Self {
            kind,
            content: content.into(),
            abstraction: None,
            cue_anchors: Vec::new(),
            confidence: 0.5,
            verification: VerificationStatus::Unverified,
            importance: 0.5,
            valid_from: None,
            valid_to: None,
            tags: Vec::new(),
            metadata: Value::Object(Default::default()),
        }
    }
}

/// Partial update applied to an existing memory record.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemoryPatch {
    pub content: Option<String>,
    pub abstraction: Option<String>,
    pub cue_anchors: Option<Vec<String>>,
    pub confidence: Option<f64>,
    pub verification: Option<VerificationStatus>,
    pub importance: Option<f64>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    /// Replace the tag set when present.
    pub tags: Option<Vec<String>>,
    pub metadata: Option<Value>,
    pub archive: bool,
    pub restore: bool,
    /// Free-form note stored with the revision entry.
    pub change_note: Option<String>,
}

impl MemoryPatch {
    /// True when the patch would not change anything.
    pub fn is_empty(&self) -> bool {
        self.content.is_none()
            && self.abstraction.is_none()
            && self.cue_anchors.is_none()
            && self.confidence.is_none()
            && self.verification.is_none()
            && self.importance.is_none()
            && self.valid_from.is_none()
            && self.valid_to.is_none()
            && self.tags.is_none()
            && self.metadata.is_none()
            && !self.archive
            && !self.restore
    }
}

/// Filter for listing memory records.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryFilter {
    pub kind: Option<MemoryKind>,
    pub verification: Option<VerificationStatus>,
    pub tag: Option<String>,
    pub include_archived: bool,
    pub limit: usize,
    pub offset: usize,
}

impl Default for MemoryFilter {
    fn default() -> Self {
        Self {
            kind: None,
            verification: None,
            tag: None,
            include_archived: false,
            limit: 50,
            offset: 0,
        }
    }
}

/// A raw source document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Document {
    pub id: String,
    pub title: String,
    pub media_type: String,
    pub origin: Option<String>,
    pub content: String,
    pub content_hash: String,
    pub created_at: String,
    pub updated_at: String,
    pub metadata: Value,
}

/// Input for storing a source document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewDocument {
    pub title: String,
    pub media_type: String,
    pub origin: Option<String>,
    pub content: String,
    pub metadata: Value,
}

impl NewDocument {
    pub fn new(title: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            media_type: "text/plain".to_string(),
            origin: None,
            content: content.into(),
            metadata: Value::Object(Default::default()),
        }
    }
}

/// Link between a memory and the evidence it came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySource {
    pub id: i64,
    pub memory_id: String,
    pub document_id: Option<String>,
    pub locator: Option<String>,
    pub quote: Option<String>,
    pub created_at: String,
}

/// Historical snapshot of a memory record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRevision {
    pub memory_id: String,
    pub revision: i64,
    pub change_kind: String,
    pub note: Option<String>,
    pub snapshot: Memory,
    pub changed_at: String,
}

/// Aggregate counts for a vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub memories_total: i64,
    pub memories_active: i64,
    pub memories_archived: i64,
    pub documents: i64,
    pub tags: i64,
    pub revisions: i64,
    pub audit_entries: i64,
}

/// One entry of the audit log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub at: String,
    pub actor: String,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    pub detail: Value,
}

pub(crate) fn validate_unit(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(KhemnoraError::Invalid(format!(
            "{name} must be between 0 and 1, got {value}"
        )));
    }
    Ok(())
}

pub(crate) fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = tags
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

// ------------------------------------------------------------ entities & graph

/// Well-known memory link types.
pub mod link_type {
    pub const RELATED: &str = "related";
    pub const CONTRADICTS: &str = "contradicts";
    pub const SUPERSEDES: &str = "supersedes";
    pub const DERIVED_FROM: &str = "derived_from";
    pub const MERGED_INTO: &str = "merged_into";
}

/// An entity mentioned by memories and connected by relationships.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entity {
    pub id: String,
    pub name: String,
    pub entity_type: String,
    pub description: Option<String>,
    pub aliases: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub metadata: Value,
}

/// Input for creating an entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewEntity {
    pub name: String,
    pub entity_type: String,
    pub description: Option<String>,
    pub aliases: Vec<String>,
    pub metadata: Value,
}

impl NewEntity {
    pub fn new(name: impl Into<String>, entity_type: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            entity_type: entity_type.into(),
            description: None,
            aliases: Vec::new(),
            metadata: Value::Object(Default::default()),
        }
    }
}

/// A typed, directed relationship between two entities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Relationship {
    pub id: String,
    pub from_entity_id: String,
    pub to_entity_id: String,
    pub relation_type: String,
    pub confidence: f64,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub source_memory_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub metadata: Value,
}

/// Input for creating a relationship.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewRelationship {
    pub from_entity_id: String,
    pub to_entity_id: String,
    pub relation_type: String,
    pub confidence: f64,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub source_memory_id: Option<String>,
    pub metadata: Value,
}

impl NewRelationship {
    pub fn new(
        from_entity_id: impl Into<String>,
        relation_type: impl Into<String>,
        to_entity_id: impl Into<String>,
    ) -> Self {
        Self {
            from_entity_id: from_entity_id.into(),
            to_entity_id: to_entity_id.into(),
            relation_type: relation_type.into(),
            confidence: 0.5,
            valid_from: None,
            valid_to: None,
            source_memory_id: None,
            metadata: Value::Object(Default::default()),
        }
    }
}

/// Directed link between two memories.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryLink {
    pub from_memory_id: String,
    pub to_memory_id: String,
    pub link_type: String,
    pub created_at: String,
}

/// Entities and relationships reached from a root entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNeighborhood {
    pub root: String,
    pub depth: usize,
    pub entities: Vec<Entity>,
    pub relationships: Vec<Relationship>,
}

/// One consistency problem found in the graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphIssue {
    pub kind: String,
    pub detail: String,
}

/// Memories that normalize to the same content.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub normalized: String,
    pub memories: Vec<Memory>,
}

/// A possible contradiction between two memories. Advisory, needs review.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContradictionCandidate {
    pub memory_a: Memory,
    pub memory_b: Memory,
    pub reason: String,
    pub score: f64,
}

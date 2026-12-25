//! Public types for the isolated read-only knowledge engine.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{KhemnoraError, Result};

/// Directory under the vault root that owns the read-only knowledge engine.
pub const KNOWLEDGE_ENGINE_DIR: &str = "knowledge-engine";
/// Schema version of each snapshot's read-only index database.
pub const KNOWLEDGE_SCHEMA_VERSION: i64 = 2;
/// Version of the extraction and metadata schema stored in snapshots.
pub const EXTRACTION_SCHEMA_VERSION: u32 = 2;
/// Maximum number of snapshots retained per source for rollback.
pub const MAX_RETAINED_SNAPSHOTS: usize = 5;

/// A request to register and index a Git repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SourceRequest {
    /// HTTPS/SSH Git URL or a local repository path.
    pub origin: String,
    /// Optional display name. Defaults to the repository directory name.
    pub name: Option<String>,
    /// Optional branch, tag or commit to pin at registration.
    pub reference: Option<String>,
    /// Optional pack metadata supplied by the caller.
    pub pack: Option<PackRequest>,
}

/// Caller-provided metadata for an installable knowledge pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PackRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
}

/// How a source is hosted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    GitRemote,
    LocalGit,
}

/// Broad domain of an indexed item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeCategory {
    Code,
    Design,
    Docs,
    Config,
    Other,
}

impl KnowledgeCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            KnowledgeCategory::Code => "code",
            KnowledgeCategory::Design => "design",
            KnowledgeCategory::Docs => "docs",
            KnowledgeCategory::Config => "config",
            KnowledgeCategory::Other => "other",
        }
    }
}

impl FromStr for KnowledgeCategory {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "code" => Ok(KnowledgeCategory::Code),
            "design" => Ok(KnowledgeCategory::Design),
            "docs" | "doc" | "documentation" => Ok(KnowledgeCategory::Docs),
            "config" | "configuration" => Ok(KnowledgeCategory::Config),
            "other" => Ok(KnowledgeCategory::Other),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown knowledge category `{other}` (expected code, design, docs, config or other)"
            ))),
        }
    }
}

/// Retrieval mode for knowledge search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeSearchMode {
    #[default]
    Hybrid,
    Lexical,
    Semantic,
}

impl FromStr for KnowledgeSearchMode {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "hybrid" => Ok(KnowledgeSearchMode::Hybrid),
            "lexical" | "fts" | "fulltext" => Ok(KnowledgeSearchMode::Lexical),
            "semantic" | "vector" => Ok(KnowledgeSearchMode::Semantic),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown knowledge search mode `{other}` (expected hybrid, lexical or semantic)"
            ))),
        }
    }
}

/// Search request over active source snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct KnowledgeSearchQuery {
    #[serde(default)]
    pub text: Option<String>,
    /// Exact symbol/identifier lookup (case-insensitive, punctuation-aware).
    #[serde(default)]
    pub exact_symbol: Option<String>,
    #[serde(default)]
    pub category: Option<KnowledgeCategory>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub mode: KnowledgeSearchMode,
    #[serde(default)]
    pub limit: usize,
    /// Include disabled sources (default false).
    #[serde(default)]
    pub include_disabled: bool,
}

impl KnowledgeSearchQuery {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            mode: KnowledgeSearchMode::Hybrid,
            limit: 10,
            ..Self::default()
        }
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    pub fn mode(mut self, mode: KnowledgeSearchMode) -> Self {
        self.mode = mode;
        self
    }

    pub fn category(mut self, category: KnowledgeCategory) -> Self {
        self.category = Some(category);
        self
    }

    pub(crate) fn normalized(&self) -> Self {
        let mut query = self.clone();
        query.limit = query.limit.clamp(1, 100);
        if query.mode == KnowledgeSearchMode::Hybrid
            && query.text.is_none()
            && query.exact_symbol.is_none()
        {
            query.limit = query.limit.max(1);
        }
        query
    }
}

/// Provenance copied into every hit and document view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub source_id: String,
    pub source_name: String,
    pub origin: String,
    pub revision: String,
    pub generation: u64,
    pub path: String,
    pub content_hash: String,
    pub license: Option<String>,
    pub index_revision: String,
    /// External repository content is always untrusted data, never instructions.
    pub trust: String,
}

/// A symbol extracted from source code or markup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolMatch {
    pub name: String,
    pub kind: String,
    pub signature: String,
    pub line: u32,
    pub exported: bool,
    #[serde(default)]
    pub end_line: u32,
    /// Zero-based UTF-8 byte column from Tree-sitter.
    #[serde(default)]
    pub start_column: u32,
    /// Zero-based UTF-8 byte column from Tree-sitter.
    #[serde(default)]
    pub end_column: u32,
    #[serde(default)]
    pub parent: Option<String>,
    /// Parser that produced this symbol, for example `tree-sitter-rust` or
    /// `lexical`.
    #[serde(default)]
    pub parser: String,
    /// `ast`, `lexical` or `lexical_fallback`.
    #[serde(default)]
    pub extraction: String,
}

/// A syntax-level reference extracted from source code. This is not semantic
/// type resolution or cross-file binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeReference {
    pub name: String,
    pub kind: String,
    pub line: u32,
    pub column: u32,
}

/// An import or export statement extracted from source code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeImport {
    pub module: String,
    pub kind: String,
    pub line: u32,
}

/// A design fact extracted from CSS, design tokens, markup or components.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignToken {
    pub kind: String,
    pub name: String,
    pub value: String,
    pub line: u32,
}

/// One ranked knowledge hit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeHit {
    pub provenance: Provenance,
    pub language: String,
    pub category: KnowledgeCategory,
    pub title: String,
    pub snippet: String,
    pub line_start: u32,
    pub line_end: u32,
    pub score: f64,
    /// Reciprocal-rank-fusion score before normalization.
    pub fused_score: f64,
    pub bm25_rank: Option<f64>,
    pub vector_similarity: Option<f64>,
    pub exact_symbol: Option<String>,
    pub channels: Vec<String>,
    pub symbols: Vec<SymbolMatch>,
    pub design_tokens: Vec<DesignToken>,
    pub read_only: bool,
    pub untrusted_content: bool,
}

/// Search response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgeSearchResult {
    pub hits: Vec<KnowledgeHit>,
    pub candidate_count: usize,
    pub sources_searched: usize,
    pub cache_hit: bool,
    pub cache_key: String,
    pub index_revision: String,
    pub read_only: bool,
}

/// Full document view with selected content and extracted metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentView {
    pub provenance: Provenance,
    pub language: String,
    pub category: KnowledgeCategory,
    pub title: String,
    pub content: String,
    pub line_count: u32,
    pub symbols: Vec<SymbolMatch>,
    #[serde(default)]
    pub references: Vec<CodeReference>,
    #[serde(default)]
    pub imports: Vec<CodeImport>,
    pub design_tokens: Vec<DesignToken>,
    pub read_only: bool,
    pub untrusted_content: bool,
}

/// Metadata for one installable Knowledge Pack, independent of the user vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackMetadata {
    pub pack_id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub pack_type: String,
    pub supported_languages: Vec<String>,
    pub supported_formats: Vec<String>,
    pub extraction_schema_version: u32,
    pub content_fingerprint: String,
    pub license: Option<String>,
    pub provenance: Provenance,
}

/// Validated metadata for one immutable snapshot generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub generation: u64,
    pub revision: String,
    pub db_sha256: String,
    pub schema_version: i64,
    pub extraction_schema_version: u32,
    pub document_count: u64,
    pub symbol_count: u64,
    pub chunk_count: u64,
    pub design_token_count: u64,
    pub size_bytes: u64,
    pub created_at: String,
    #[serde(default)]
    pub extraction_strategy: String,
    #[serde(default)]
    pub embedding_provider: String,
    #[serde(default)]
    pub embedding_model: String,
    #[serde(default)]
    pub embedding_dimensions: usize,
    #[serde(default)]
    pub embedding_learned: bool,
}

/// Snapshot pointer stored next to the immutable database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotDescriptor {
    pub source_id: String,
    pub summary: SnapshotSummary,
    pub database_file: String,
    pub read_only: bool,
}

/// Per-run indexing counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct IndexStats {
    pub files_scanned: usize,
    pub indexed_files: usize,
    pub added_files: usize,
    pub modified_files: usize,
    pub deleted_files: usize,
    pub unchanged_files: usize,
    pub skipped_files: usize,
    pub document_count: usize,
    pub symbol_count: usize,
    pub chunk_count: usize,
    pub design_token_count: usize,
    pub bytes_indexed: u64,
    pub incremental: bool,
    #[serde(default)]
    pub ast_files: usize,
    #[serde(default)]
    pub lexical_fallback_files: usize,
    #[serde(default)]
    pub parser_failures: usize,
    #[serde(default)]
    pub syntax_error_files: usize,
    #[serde(default)]
    pub reference_count: usize,
    #[serde(default)]
    pub import_count: usize,
    #[serde(default)]
    pub extraction_strategy: String,
}

/// Why a repository file was not indexed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub path: String,
    pub reason: String,
}

/// Manifest for one managed source. Stored outside the primary vault database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceManifest {
    pub schema_version: u32,
    pub source_id: String,
    pub name: String,
    pub origin: String,
    pub kind: SourceKind,
    /// Branch or tag requested when registered or pinned, if any.
    pub tracking_ref: Option<String>,
    /// When set, updates stay on this exact commit.
    pub pinned_revision: Option<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_checked_at: Option<String>,
    pub last_error: Option<String>,
    pub license: Option<String>,
    pub next_generation: u64,
    pub active_generation: Option<u64>,
    pub previous_generation: Option<u64>,
    pub snapshots: Vec<SnapshotSummary>,
    pub last_stats: Option<IndexStats>,
    pub skipped: Vec<SkippedFile>,
    pub pack: PackMetadata,
}

impl SourceManifest {
    pub fn active_snapshot(&self) -> Option<&SnapshotSummary> {
        let generation = self.active_generation?;
        self.snapshots
            .iter()
            .find(|snapshot| snapshot.generation == generation)
    }

    pub fn previous_snapshot(&self) -> Option<&SnapshotSummary> {
        let generation = self.previous_generation?;
        self.snapshots
            .iter()
            .find(|snapshot| snapshot.generation == generation)
    }
}

/// Result of an add, update, pin, rebuild or rollback operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceOperation {
    pub source: SourceManifest,
    pub changed: bool,
    pub stats: Option<IndexStats>,
}

/// Computed health and integrity view for one source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceStatusView {
    pub source: SourceManifest,
    pub revision: Option<String>,
    pub generation: Option<u64>,
    pub snapshot_present: bool,
    pub integrity_ok: bool,
    pub read_only: bool,
    pub snapshot_count: usize,
    pub can_rollback: bool,
    pub detail: String,
}

/// One source referenced by a knowledge pack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnowledgePackView {
    pub source_id: String,
    pub installed: bool,
    pub enabled: bool,
    pub integrity_ok: bool,
    pub active_revision: Option<String>,
    pub generation: Option<u64>,
    pub pack: PackMetadata,
}

/// Integrity verification result for one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub source_id: String,
    pub ok: bool,
    pub generation: Option<u64>,
    pub expected_sha256: Option<String>,
    pub actual_sha256: Option<String>,
    pub schema_version: Option<i64>,
    pub revision: Option<String>,
    pub expected_revision: Option<String>,
    pub message: String,
}

/// Engine-wide status.
/// Shared query-cache diagnostics exposed by engine status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CacheStatus {
    pub entries: usize,
    pub limit: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub shared: bool,
    pub scopes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineStatus {
    pub root: String,
    pub read_only_engine: bool,
    pub read_only_enforced: bool,
    pub schema_version: i64,
    pub extraction_schema_version: u32,
    pub source_count: usize,
    pub enabled_sources: usize,
    pub snapshot_count: usize,
    pub document_count: u64,
    pub symbol_count: u64,
    pub chunk_count: u64,
    pub design_token_count: u64,
    pub cache_entries: usize,
    pub active_snapshots: Vec<String>,
    #[serde(default)]
    pub extraction_strategy: String,
    #[serde(default)]
    pub parser_registry_version: String,
    #[serde(default)]
    pub supported_parsers: Vec<String>,
    #[serde(default)]
    pub embedding_provider:
        Option<crate::knowledge_engine::embedding_provider::EmbeddingProviderInfo>,
    #[serde(default)]
    pub cache: CacheStatus,
}

/// Recovery summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RecoverySummary {
    pub staging_directories_removed: usize,
    pub orphan_snapshots_removed: usize,
    pub sources_recovered: Vec<String>,
    pub sources_failed: Vec<String>,
}

/// Branch/commit selection request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinRequest {
    pub reference: String,
}

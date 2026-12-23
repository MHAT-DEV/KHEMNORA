//! Vault lifecycle and command logic for the desktop backend.
//!
//! Everything here is independent of Tauri so it can be tested directly:
//! `lib.rs` only wraps these methods in `#[tauri::command]` functions.
//!
//! Startup policy: the app always starts. If the default vault cannot be
//! opened, the shared state starts empty and every vault command returns a
//! clear error until `open_vault` points at a usable directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use khemnora_core::organization::{
    Collection, CollectionDeletion, CollectionItems, CollectionMember, CollectionMove,
    CollectionPatch, MembershipView, SavedView, Space, SpaceDeletion, SpacePatch, TagUsage,
};
use khemnora_core::{
    AssembledContext, AuditEntry, Claim, ClaimConfidence, ClaimEvidence, ClaimRelationCandidate,
    Config, ConsolidationPreview, ConsolidationProposal, ContextProfile, ContextRequest, Document,
    Embedder, EmbeddingCapability, EmbeddingPlan, EmbeddingStatus, Entity, EntityAliasRecord,
    EntityCandidate, EntityMergeOutcome, EntityMergeRecord, GraphNeighborhood, HandoffPackage,
    HandoffRequest, HeuristicTokenizer, IndexReport, KhemnoraError, LoadedEmbedder, Memory,
    MemoryFilter, MemoryKind, MemoryPatch, MemoryRevision, MemorySource, NewDocument, NewMemory,
    ProposalStatus, Relationship, RetrievalQuery, RetrievalResult, SearchMode, Stats, Store,
    VerificationStatus,
};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Actor recorded for every write that originates in the desktop UI.
pub const DESKTOP_ACTOR: &str = "desktop";

/// Per-channel candidate pool used by UI searches.
const SEARCH_CANDIDATE_POOL: usize = 200;

// ----------------------------------------------------------- response types

/// Active vault summary returned by `open_vault` and `vault_info`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultInfo {
    pub vault_dir: String,
    pub database_path: String,
    pub schema_version: i64,
    pub encrypted: bool,
    pub stats: Stats,
}

/// Safe configuration view. API keys are never read into or returned from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub vault_dir: String,
    pub ai_configured: bool,
    pub ai_model: Option<String>,
    /// Configured embedding provider: neural, hashing or auto.
    pub embedding_provider: String,
    /// Model name or file stem.
    pub embedding_model: String,
    /// True when a local model file exists and will be used.
    pub embedding_installed: bool,
}

/// A memory together with its evidence sources and revision history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDetail {
    pub memory: Memory,
    pub sources: Vec<MemorySource>,
    pub revisions: Vec<MemoryRevision>,
}

/// Cross-process change token for the open vault.
///
/// `digest` is opaque: the frontend compares it for equality to detect changes
/// made by the CLI, MCP clients, indexing or maintenance. `sequence` is the
/// audit chain head for diagnostics and event ordering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRevision {
    pub vault: String,
    pub schema_version: i64,
    pub sequence: i64,
    pub digest: String,
}

// -------------------------------------------------------------- command args

/// `MemoryListFilter` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryListFilterArgs {
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub verification: Option<VerificationStatus>,
    #[serde(default)]
    pub tag: Option<String>,
    pub include_archived: bool,
    pub limit: usize,
    pub offset: usize,
}

/// `SearchArgs` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchArgs {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub verification: Option<VerificationStatus>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub entity_id: Option<String>,
    #[serde(default)]
    pub cue: Option<String>,
    #[serde(default)]
    pub valid_at: Option<String>,
    pub include_archived: bool,
    pub graph_expand: bool,
    pub adaptive: bool,
    pub include_sources: bool,
    pub rerank: bool,
    pub limit: usize,
    /// hybrid, lexical or semantic.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub min_similarity: Option<f64>,
    /// Drop repeated content from the result page.
    #[serde(default)]
    pub deduplicate: bool,
    /// Diversify the result page with maximal marginal relevance.
    #[serde(default)]
    pub diversify: bool,
}

/// `TimelineArgs` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineArgs {
    pub limit: usize,
    pub offset: usize,
    pub include_archived: bool,
}

/// `ContextArgs` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextArgs {
    pub task: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub budget: Option<usize>,
    #[serde(default)]
    pub max_memories: Option<usize>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub entity_id: Option<String>,
    pub include_sources: bool,
}

/// `HandoffArgs` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffArgs {
    pub task: String,
    pub budget: usize,
    pub max_items: usize,
}

/// `NewMemoryArgs` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMemoryArgs {
    pub kind: MemoryKind,
    pub content: String,
    #[serde(default)]
    pub abstraction: Option<String>,
    pub tags: Vec<String>,
    pub cue_anchors: Vec<String>,
    pub confidence: f64,
    pub verification: VerificationStatus,
    pub importance: f64,
    /// Optional provenance metadata (origin, model, source ids).
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
}

/// `MemoryPatchArgs` from `types.ts`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryPatchArgs {
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub abstraction: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub cue_anchors: Option<Vec<String>>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub verification: Option<VerificationStatus>,
    #[serde(default)]
    pub importance: Option<f64>,
    #[serde(default)]
    pub archive: bool,
    #[serde(default)]
    pub restore: bool,
    #[serde(default)]
    pub note: Option<String>,
    /// Revision the edit started from. When set, the update is rejected if
    /// the memory changed in the meantime instead of overwriting newer data.
    #[serde(default)]
    pub expected_revision: Option<i64>,
}

// ------------------------------------------------------------ shared state

/// Tauri-managed state. The mutex serializes access to the one active vault.
pub struct AppState {
    vault: Mutex<Option<VaultState>>,
}

impl AppState {
    /// Open the default vault eagerly. A failure leaves the state empty so the
    /// window can still start and recover through `open_vault`.
    pub fn from_default_vault() -> Self {
        let vault = match VaultState::open(None) {
            Ok(vault) => Some(vault),
            Err(error) => {
                eprintln!("KHEMNORA: default vault unavailable: {error}");
                None
            }
        };
        Self {
            vault: Mutex::new(vault),
        }
    }

    /// Whether the default vault opened at startup.
    pub fn is_open(&self) -> bool {
        self.vault
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }

    /// Run `f` with the active vault under a single lock.
    pub fn with_vault<T>(
        &self,
        f: impl FnOnce(&mut VaultState) -> Result<T, KhemnoraError>,
    ) -> Result<T, String> {
        let mut guard = self.lock()?;
        let vault = guard
            .as_mut()
            .ok_or_else(|| "no vault is open; call open_vault first".to_string())?;
        f(vault).map_err(|error| error.to_string())
    }

    /// Run `f` with the active vault when one is open, or with `None`.
    ///
    /// Used by screens such as system health that must still render an
    /// actionable state when the vault cannot be opened.
    pub fn with_optional_vault<T>(
        &self,
        f: impl FnOnce(Option<&mut VaultState>) -> T,
    ) -> Result<T, String> {
        let mut guard = self.lock()?;
        Ok(f(guard.as_mut()))
    }

    /// Directory of the open vault, if any.
    pub fn vault_dir(&self) -> Option<PathBuf> {
        self.vault
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|vault| vault.config.vault_dir.clone()))
    }

    /// Open (or create), persist and activate a vault. `None` uses the default.
    pub fn open_vault(&self, vault_path: Option<String>) -> Result<VaultInfo, String> {
        let vault = VaultState::open(normalize_vault_path(vault_path))
            .map_err(|error| error.to_string())?;
        vault.config.save().map_err(|error| error.to_string())?;
        let info = vault.info().map_err(|error| error.to_string())?;
        let mut guard = self.lock()?;
        *guard = Some(vault);
        Ok(info)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Option<VaultState>>, String> {
        self.vault
            .lock()
            .map_err(|_| "vault state lock poisoned; restart KHEMNORA".to_string())
    }

    /// Non-blocking vault lock for shutdown coordination. `Ok(None)` means a
    /// command is still using the vault, so a restart must wait.
    pub fn try_lock_vault(&self) -> Result<Option<MutexGuard<'_, Option<VaultState>>>, String> {
        match self.vault.try_lock() {
            Ok(guard) => Ok(Some(guard)),
            Err(std::sync::TryLockError::WouldBlock) => Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                Err("vault state lock poisoned; restart KHEMNORA".to_string())
            }
        }
    }
}

fn normalize_vault_path(vault_path: Option<String>) -> Option<PathBuf> {
    vault_path.and_then(|value| {
        if value.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(value))
        }
    })
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// ---------------------------------------------------------------- vault

/// Embedding health shown in Settings and search diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingInfo {
    pub configured_provider: String,
    pub configured_model: String,
    pub model_path: Option<String>,
    pub installed: bool,
    pub fallback: Option<String>,
    pub status: EmbeddingStatus,
    /// Architecture and multilingual check; never downloads or changes a model.
    pub capability: EmbeddingCapability,
}

/// Lazily loaded embedding provider for one vault session.
///
/// Loading an 80 MB model on every command would make the desktop sluggish,
/// so the first operation that needs vectors pays the cost once.
struct EmbeddingRuntime {
    plan: EmbeddingPlan,
    loaded: OnceLock<LoadedEmbedder>,
}

impl EmbeddingRuntime {
    fn new(config: &Config) -> Self {
        Self {
            plan: EmbeddingPlan::resolve(config),
            loaded: OnceLock::new(),
        }
    }

    fn loaded(&self) -> &LoadedEmbedder {
        self.loaded.get_or_init(|| self.plan.load())
    }

    fn embedder(&self) -> &dyn Embedder {
        self.loaded().as_ref()
    }
}

/// One opened vault: its configuration and authoritative store.
pub struct VaultState {
    pub config: Config,
    pub store: Store,
    /// Unlocked key material when the vault is encrypted. Never exposed across
    /// the Tauri boundary; used for audit verification and vault diagnostics.
    pub vault: Option<khemnora_core::vault::Vault>,
    embeddings: EmbeddingRuntime,
}

impl VaultState {
    /// Load configuration, create the vault directory, open and migrate.
    pub fn open(vault_path: Option<PathBuf>) -> Result<Self, KhemnoraError> {
        let config = Config::load(vault_path)?;
        fs::create_dir_all(&config.vault_dir)?;
        // Unlocks an encrypted vault through the OS credential store or
        // KHEMNORA_MASTER_KEY; plaintext vaults keep opening unchanged.
        let (mut store, vault) = khemnora_core::vault::open_session(&config)?;
        store.migrate()?;
        let embeddings = EmbeddingRuntime::new(&config);
        Ok(Self {
            config,
            store,
            vault,
            embeddings,
        })
    }

    /// Vault diagnostics from live data. The audit key stays in this process.
    pub fn diagnostics(&self) -> Result<khemnora_core::VaultDiagnostics, KhemnoraError> {
        let audit_key = self.vault.as_ref().map(|vault| vault.audit_key());
        let checkpoint = khemnora_core::audit::checkpoint_path(&self.config.vault_dir);
        khemnora_core::diagnostics::vault_diagnostics(
            &self.store,
            &self.config.vault_dir,
            audit_key.as_deref(),
            Some(&checkpoint),
        )
    }

    pub fn info(&self) -> Result<VaultInfo, KhemnoraError> {
        Ok(VaultInfo {
            vault_dir: path_string(&self.config.vault_dir),
            database_path: path_string(&self.config.database_path()),
            schema_version: self.store.schema_version()?,
            encrypted: self.store.is_encrypted(),
            stats: self.store.stats()?,
        })
    }

    /// Durable change token used by the Desktop to reconcile after missed
    /// events. Cheap enough for a bounded background check.
    pub fn revision(&self) -> Result<VaultRevision, KhemnoraError> {
        Ok(VaultRevision {
            vault: path_string(&self.config.vault_dir),
            schema_version: self.store.schema_version()?,
            sequence: self.store.audit_head()?,
            digest: self.store.change_token()?,
        })
    }

    /// Safe configuration view: never includes an API key.
    pub fn app_config(&self) -> AppConfig {
        let plan = EmbeddingPlan::resolve(&self.config);
        AppConfig {
            vault_dir: path_string(&self.config.vault_dir),
            ai_configured: self.config.ai.is_some(),
            ai_model: self.config.ai.as_ref().map(|ai| ai.model.clone()),
            embedding_provider: plan.provider.as_str().to_string(),
            embedding_model: plan.model.clone(),
            embedding_installed: plan
                .model_path
                .as_ref()
                .map(|path| path.is_file())
                .unwrap_or(false),
        }
    }

    /// Embedding provider, model file and stored vector health.
    pub fn embedding_info(&self) -> Result<EmbeddingInfo, KhemnoraError> {
        let loaded = self.embeddings.loaded();
        let status = self.store.embedding_status(loaded.as_ref())?;
        Ok(EmbeddingInfo {
            configured_provider: self.embeddings.plan.provider.as_str().to_string(),
            configured_model: self.embeddings.plan.model.clone(),
            model_path: self
                .embeddings
                .plan
                .model_path
                .as_ref()
                .map(|path| path_string(path)),
            installed: self
                .embeddings
                .plan
                .model_path
                .as_ref()
                .map(|path| path.is_file())
                .unwrap_or(false),
            fallback: loaded.fallback.clone(),
            status,
            capability: khemnora_core::embedding_capability(&self.config),
        })
    }

    /// Install and select a GGUF model, then re-embed the vault.
    pub fn embedding_configure(&mut self, path: &str) -> Result<IndexReport, KhemnoraError> {
        use khemnora_core::embedding_model::{configure_model, known_model};
        let source = std::path::Path::new(path);
        if !source.is_file() {
            return Err(KhemnoraError::NotFound(format!("model file {path}")));
        }
        let spec = known_model(
            source
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .as_deref()
                .unwrap_or(""),
        );
        let mut updated = self.config.clone();
        configure_model(&mut updated, source, spec)?;
        let plan = EmbeddingPlan::resolve(&updated);
        let loaded = plan.load();
        if let Some(reason) = &loaded.fallback {
            return Err(KhemnoraError::Provider(format!(
                "model did not load: {reason}"
            )));
        }
        updated.save()?;
        self.config = updated;
        self.embeddings = EmbeddingRuntime::new(&self.config);
        let report = self.store.reindex(self.embeddings.embedder())?;
        Ok(report)
    }

    /// Drop and rebuild the active model's vectors.
    pub fn embedding_rebuild(&mut self) -> Result<IndexReport, KhemnoraError> {
        self.store.rebuild_index(self.embeddings.embedder())
    }

    /// Run the built-in Thai/English benchmark with the active embedder.
    ///
    /// The benchmark uses a disposable in-memory vault, so the user's index is
    /// untouched and the result records which embedder produced it.
    pub fn retrieval_benchmark(
        &self,
        mode: khemnora_core::retrieval::SearchMode,
        deduplicate: bool,
        diversify: bool,
    ) -> Result<khemnora_core::retrieval_evaluation::RetrievalBenchmarkReport, KhemnoraError> {
        let options = khemnora_core::retrieval_evaluation::RetrievalBenchmarkOptions {
            deduplicate,
            diversify,
            ..Default::default()
        };
        khemnora_core::retrieval_evaluation::evaluate_retrieval_benchmark_with(
            &khemnora_core::retrieval_evaluation::builtin_thai_english_benchmark(),
            self.embeddings.embedder(),
            mode,
            &options,
        )
    }

    // ------------------------------------------------------------- memories

    pub fn stats(&self) -> Result<Stats, KhemnoraError> {
        self.store.stats()
    }

    pub fn list_memories(
        &self,
        filter: MemoryListFilterArgs,
    ) -> Result<Vec<Memory>, KhemnoraError> {
        self.store.list_memories(&MemoryFilter {
            kind: filter.kind,
            verification: filter.verification,
            tag: filter.tag,
            include_archived: filter.include_archived,
            limit: filter.limit,
            offset: filter.offset,
        })
    }

    pub fn get_memory(&self, id: &str) -> Result<MemoryDetail, KhemnoraError> {
        let memory = self
            .store
            .get_memory(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
        Ok(MemoryDetail {
            memory,
            sources: self.store.memory_sources(id)?,
            revisions: self.store.memory_revisions(id)?,
        })
    }

    /// Refresh the derived index, then run hybrid retrieval.
    pub fn search(&mut self, args: SearchArgs) -> Result<RetrievalResult, KhemnoraError> {
        let mode = args
            .mode
            .as_deref()
            .and_then(SearchMode::parse)
            .unwrap_or_default();
        self.store.reindex(self.embeddings.embedder())?;
        self.store.hybrid_search(
            &RetrievalQuery {
                text: args.text,
                kind: args.kind,
                verification: args.verification,
                tag: args.tag,
                entity_id: args.entity_id,
                cue: args.cue,
                valid_at: args.valid_at,
                include_archived: args.include_archived,
                graph_expand: args.graph_expand,
                adaptive: args.adaptive,
                include_sources: args.include_sources,
                rerank: args.rerank,
                limit: args.limit,
                candidate_pool: SEARCH_CANDIDATE_POOL,
                use_ann: true,
                mode,
                min_similarity: args
                    .min_similarity
                    .or(Some(self.embeddings.plan.min_similarity).filter(|value| *value > 0.0)),
                deduplicate: args.deduplicate,
                diversify: args.diversify,
            },
            self.embeddings.embedder(),
        )
    }

    pub fn create_memory(&mut self, input: NewMemoryArgs) -> Result<Memory, KhemnoraError> {
        let mut new = NewMemory::new(input.kind, input.content);
        new.abstraction = input.abstraction;
        new.tags = input.tags;
        new.cue_anchors = input.cue_anchors;
        new.confidence = input.confidence;
        new.verification = input.verification;
        new.importance = input.importance;
        if let Some(metadata) = input.metadata {
            new.metadata = metadata;
        }
        self.store.create_memory(&new, DESKTOP_ACTOR)
    }

    pub fn update_memory(
        &mut self,
        id: &str,
        patch: MemoryPatchArgs,
    ) -> Result<Memory, KhemnoraError> {
        let expected = patch.expected_revision;
        let memory_patch = MemoryPatch {
            content: patch.content,
            abstraction: patch.abstraction,
            tags: patch.tags,
            cue_anchors: patch.cue_anchors,
            confidence: patch.confidence,
            verification: patch.verification,
            importance: patch.importance,
            archive: patch.archive,
            restore: patch.restore,
            change_note: patch.note,
            ..MemoryPatch::default()
        };
        match expected {
            Some(expected) => {
                self.store
                    .update_memory_checked(id, &memory_patch, expected, DESKTOP_ACTOR)
            }
            None => self.store.update_memory(id, &memory_patch, DESKTOP_ACTOR),
        }
    }

    pub fn archive_memory(&mut self, id: &str) -> Result<Memory, KhemnoraError> {
        self.store.archive_memory(id, DESKTOP_ACTOR)
    }

    /// Permanent delete; requires an explicit confirmation flag.
    pub fn delete_memory(&mut self, id: &str, confirm: bool) -> Result<bool, KhemnoraError> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "delete_memory is destructive: pass confirm: true to delete permanently"
                    .to_string(),
            ));
        }
        self.store.delete_memory(id, DESKTOP_ACTOR)
    }

    /// Newest first by `updated_at`, the core list order.
    pub fn timeline(&self, args: TimelineArgs) -> Result<Vec<Memory>, KhemnoraError> {
        self.store.list_memories(&MemoryFilter {
            include_archived: args.include_archived,
            limit: args.limit,
            offset: args.offset,
            ..MemoryFilter::default()
        })
    }

    // ------------------------------------------------------------ documents

    pub fn list_documents(
        &self,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Document>, KhemnoraError> {
        self.store.list_documents(limit, offset)
    }

    pub fn get_document(&self, id: &str) -> Result<Option<Document>, KhemnoraError> {
        self.store.get_document(id)
    }

    pub fn add_document(
        &mut self,
        title: String,
        content: String,
        origin: Option<String>,
    ) -> Result<Document, KhemnoraError> {
        let mut new = NewDocument::new(title, content);
        new.origin = origin.filter(|value| !value.trim().is_empty());
        self.store.add_document(&new, DESKTOP_ACTOR)
    }

    // --------------------------------------------------------------- graph

    pub fn list_entities(&self, limit: usize, offset: usize) -> Result<Vec<Entity>, KhemnoraError> {
        self.store.list_entities(None, limit, offset)
    }

    pub fn resolve_entity(
        &mut self,
        name: String,
        entity_type: String,
    ) -> Result<Entity, KhemnoraError> {
        self.store
            .resolve_entity(&name, Some(entity_type.as_str()), DESKTOP_ACTOR)
    }

    pub fn graph(&self, entity_id: &str, depth: usize) -> Result<GraphNeighborhood, KhemnoraError> {
        self.store.graph_neighborhood(entity_id, depth)
    }

    pub fn relationships(&self, entity_id: &str) -> Result<Vec<Relationship>, KhemnoraError> {
        self.store.relationships_for(entity_id)
    }

    pub fn delete_relationship(&mut self, id: &str) -> Result<bool, KhemnoraError> {
        self.store.delete_relationship(id, DESKTOP_ACTOR)
    }

    // ------------------------------------------------------ claims & merges

    /// Claims for the history browser. `status` is an optional lifecycle name.
    pub fn list_claims(
        &self,
        status: Option<String>,
        limit: usize,
    ) -> Result<Vec<Claim>, KhemnoraError> {
        let status = status.as_deref().map(str::parse).transpose()?;
        self.store.list_claims(status, limit)
    }

    pub fn claim_history(&self, id: &str) -> Result<Vec<Claim>, KhemnoraError> {
        self.store.claim_history(id)
    }

    pub fn explain_claim_pair(
        &self,
        left_id: &str,
        right_id: &str,
    ) -> Result<ClaimRelationCandidate, KhemnoraError> {
        self.store.explain_claim_pair(left_id, right_id)
    }

    pub fn claim_evidence(&self, claim_id: &str) -> Result<Vec<ClaimEvidence>, KhemnoraError> {
        self.store.claim_evidence(claim_id)
    }

    pub fn explain_claim_confidence(
        &self,
        claim_id: &str,
    ) -> Result<ClaimConfidence, KhemnoraError> {
        self.store.explain_claim_confidence(claim_id)
    }

    /// Reopen a superseded claim. The previous closure stays in the audit log.
    pub fn undo_claim_supersession(
        &mut self,
        id: &str,
        note: Option<String>,
        confirm: bool,
    ) -> Result<Claim, KhemnoraError> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "undo_claim_supersession changes claim history: pass confirm: true".to_string(),
            ));
        }
        self.store
            .undo_claim_supersession(id, DESKTOP_ACTOR, note.as_deref())
    }

    pub fn entity_aliases(&self, entity_id: &str) -> Result<Vec<EntityAliasRecord>, KhemnoraError> {
        self.store.entity_aliases_detailed(entity_id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_entity_alias(
        &mut self,
        entity_id: &str,
        alias: &str,
        kind: &str,
        language: Option<String>,
        confidence: f64,
        source_memory_id: Option<String>,
    ) -> Result<bool, KhemnoraError> {
        self.store.add_entity_alias(
            entity_id,
            alias,
            kind,
            language.as_deref(),
            confidence,
            source_memory_id.as_deref(),
            DESKTOP_ACTOR,
        )
    }

    pub fn remove_entity_alias(
        &mut self,
        entity_id: &str,
        alias: &str,
        confirm: bool,
    ) -> Result<bool, KhemnoraError> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "remove_entity_alias deletes reviewed metadata: pass confirm: true".to_string(),
            ));
        }
        self.store
            .remove_entity_alias(entity_id, alias, DESKTOP_ACTOR)
    }

    pub fn resolve_entity_candidates(
        &self,
        name: &str,
        entity_type: Option<String>,
        limit: usize,
    ) -> Result<Vec<EntityCandidate>, KhemnoraError> {
        self.store
            .resolve_entity_candidates(name, entity_type.as_deref(), limit)
    }

    pub fn preview_entity_merge(
        &self,
        source_id: &str,
        target_id: &str,
    ) -> Result<ConsolidationPreview, KhemnoraError> {
        self.store.preview_entity_merge(source_id, target_id)
    }

    /// Record a reviewed proposal. Nothing is merged until it is approved and
    /// then explicitly applied.
    pub fn propose_entity_merge(
        &mut self,
        source_id: &str,
        target_id: &str,
        rationale: &str,
    ) -> Result<ConsolidationProposal, KhemnoraError> {
        self.store
            .propose_entity_merge(source_id, target_id, rationale, DESKTOP_ACTOR)
    }

    pub fn consolidation_proposals(
        &self,
        status: Option<String>,
        limit: usize,
    ) -> Result<Vec<ConsolidationProposal>, KhemnoraError> {
        let status: Option<ProposalStatus> = status.as_deref().map(str::parse).transpose()?;
        self.store.list_consolidation_proposals(status, limit)
    }

    pub fn review_entity_merge(
        &mut self,
        proposal_id: &str,
        approve: bool,
    ) -> Result<ConsolidationProposal, KhemnoraError> {
        self.store
            .review_consolidation_proposal(proposal_id, approve, DESKTOP_ACTOR)
    }

    pub fn apply_entity_merge(
        &mut self,
        proposal_id: &str,
        confirm: bool,
    ) -> Result<EntityMergeOutcome, KhemnoraError> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "apply_entity_merge moves aliases, links and claims: pass confirm: true"
                    .to_string(),
            ));
        }
        self.store.apply_entity_merge(proposal_id, DESKTOP_ACTOR)
    }

    pub fn revert_entity_merge(
        &mut self,
        proposal_id: &str,
        confirm: bool,
    ) -> Result<EntityMergeOutcome, KhemnoraError> {
        if !confirm {
            return Err(KhemnoraError::Invalid(
                "revert_entity_merge restores a recorded snapshot: pass confirm: true".to_string(),
            ));
        }
        self.store.revert_entity_merge(proposal_id, DESKTOP_ACTOR)
    }

    pub fn entity_merge_history(
        &self,
        entity_id: &str,
    ) -> Result<Vec<EntityMergeRecord>, KhemnoraError> {
        self.store.entity_merge_history(entity_id)
    }

    // ------------------------------------------------------- audit & context

    pub fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, KhemnoraError> {
        self.store.audit_entries(limit)
    }

    pub fn assemble_context(
        &mut self,
        args: ContextArgs,
    ) -> Result<AssembledContext, KhemnoraError> {
        // Keep the derived index fresh before retrieval.
        self.store.reindex(self.embeddings.embedder())?;
        let mut request = ContextRequest::new(args.task);
        if let Some(raw) = args.profile.as_deref() {
            if !raw.trim().is_empty() {
                request = request.with_profile(parse_profile(raw)?);
            }
        }
        if let Some(budget) = args.budget {
            request.token_budget = budget;
        }
        if let Some(max_memories) = args.max_memories {
            request.max_memories = max_memories;
        }
        request.query.tag = args.tag;
        request.query.entity_id = args.entity_id;
        request.include_sources = args.include_sources;
        self.store
            .assemble_context(&request, &HeuristicTokenizer, self.embeddings.embedder())
    }

    pub fn build_handoff(&mut self, args: HandoffArgs) -> Result<HandoffPackage, KhemnoraError> {
        // Keep the derived index fresh before retrieval.
        self.store.reindex(self.embeddings.embedder())?;
        let mut request = HandoffRequest::new(args.task).with_budget(args.budget);
        request.max_items = args.max_items;
        self.store
            .build_handoff(&request, &HeuristicTokenizer, self.embeddings.embedder())
    }

    // --------------------------------------------------------------- index

    pub fn reindex(&mut self, rebuild: bool) -> Result<IndexReport, KhemnoraError> {
        let embedder = self.embeddings.embedder();
        if rebuild {
            self.store.rebuild_index(embedder)
        } else {
            self.store.reindex(embedder)
        }
    }

    // ---------------------------------------------------- organization

    pub fn spaces(&self, include_archived: bool) -> Result<Vec<Space>, KhemnoraError> {
        self.store.list_spaces(include_archived)
    }

    pub fn space_create(
        &mut self,
        name: String,
        description: Option<String>,
    ) -> Result<Space, KhemnoraError> {
        self.store
            .create_space(&name, description.as_deref(), DESKTOP_ACTOR)
    }

    pub fn space_update(&mut self, id: &str, patch: SpacePatch) -> Result<Space, KhemnoraError> {
        self.store.update_space(id, patch, DESKTOP_ACTOR)
    }

    pub fn space_delete(
        &mut self,
        id: &str,
        confirm: bool,
    ) -> Result<SpaceDeletion, KhemnoraError> {
        self.store.delete_space(id, confirm, DESKTOP_ACTOR)
    }

    pub fn collections(
        &self,
        space_id: Option<String>,
        include_archived: bool,
    ) -> Result<Vec<Collection>, KhemnoraError> {
        self.store
            .list_collections(space_id.as_deref(), include_archived)
    }

    pub fn collection_create(
        &mut self,
        space_id: String,
        parent_id: Option<String>,
        name: String,
        description: Option<String>,
    ) -> Result<Collection, KhemnoraError> {
        self.store.create_collection(
            &space_id,
            parent_id.as_deref(),
            &name,
            description.as_deref(),
            DESKTOP_ACTOR,
        )
    }

    pub fn collection_update(
        &mut self,
        id: &str,
        patch: CollectionPatch,
    ) -> Result<Collection, KhemnoraError> {
        self.store.update_collection(id, patch, DESKTOP_ACTOR)
    }

    pub fn collection_move(
        &mut self,
        id: &str,
        change: CollectionMove,
    ) -> Result<Collection, KhemnoraError> {
        self.store.move_collection(id, change, DESKTOP_ACTOR)
    }

    pub fn collection_delete(
        &mut self,
        id: &str,
        confirm: bool,
    ) -> Result<CollectionDeletion, KhemnoraError> {
        self.store.delete_collection(id, confirm, DESKTOP_ACTOR)
    }

    pub fn collection_member_add(
        &mut self,
        collection_id: &str,
        item_kind: &str,
        item_id: &str,
        primary: bool,
    ) -> Result<CollectionMember, KhemnoraError> {
        self.store
            .add_to_collection(collection_id, item_kind, item_id, primary, DESKTOP_ACTOR)
    }

    pub fn collection_member_remove(
        &mut self,
        collection_id: &str,
        item_kind: &str,
        item_id: &str,
    ) -> Result<bool, KhemnoraError> {
        self.store
            .remove_from_collection(collection_id, item_kind, item_id, DESKTOP_ACTOR)
    }

    pub fn collection_primary_set(
        &mut self,
        item_kind: &str,
        item_id: &str,
        collection_id: Option<String>,
    ) -> Result<(), KhemnoraError> {
        self.store.set_primary_collection(
            item_kind,
            item_id,
            collection_id.as_deref(),
            DESKTOP_ACTOR,
        )
    }

    pub fn item_memberships(
        &self,
        item_kind: &str,
        item_id: &str,
    ) -> Result<Vec<MembershipView>, KhemnoraError> {
        self.store.item_memberships(item_kind, item_id)
    }

    pub fn collection_items(
        &self,
        collection_id: &str,
        limit: usize,
        offset: usize,
    ) -> Result<CollectionItems, KhemnoraError> {
        self.store.collection_items(collection_id, limit, offset)
    }

    pub fn tags_usage(&self) -> Result<Vec<TagUsage>, KhemnoraError> {
        self.store.tags_usage()
    }

    pub fn tag_rename(&mut self, from: String, to: String) -> Result<TagUsage, KhemnoraError> {
        self.store.tag_rename(&from, &to, DESKTOP_ACTOR)
    }

    pub fn tag_merge(&mut self, from: String, into: String) -> Result<TagUsage, KhemnoraError> {
        self.store.tag_merge(&from, &into, DESKTOP_ACTOR)
    }

    pub fn tag_delete(&mut self, name: String) -> Result<bool, KhemnoraError> {
        self.store.tag_delete(&name, DESKTOP_ACTOR)
    }

    pub fn saved_views(&self, scope: Option<String>) -> Result<Vec<SavedView>, KhemnoraError> {
        self.store.list_saved_views(scope.as_deref())
    }

    pub fn saved_view_create(
        &mut self,
        name: String,
        scope: String,
        config: serde_json::Value,
    ) -> Result<SavedView, KhemnoraError> {
        self.store
            .create_saved_view(&name, &scope, config, DESKTOP_ACTOR)
    }

    pub fn saved_view_update(
        &mut self,
        id: &str,
        name: Option<String>,
        config: Option<serde_json::Value>,
    ) -> Result<SavedView, KhemnoraError> {
        self.store
            .update_saved_view(id, name.as_deref(), config, DESKTOP_ACTOR)
    }

    pub fn saved_view_delete(&mut self, id: &str) -> Result<bool, KhemnoraError> {
        self.store.delete_saved_view(id, DESKTOP_ACTOR)
    }
}

fn parse_profile(raw: &str) -> Result<ContextProfile, KhemnoraError> {
    match raw.trim() {
        "minimal" => Ok(ContextProfile::Minimal),
        "balanced" => Ok(ContextProfile::Balanced),
        "comprehensive" => Ok(ContextProfile::Comprehensive),
        other => Err(KhemnoraError::Invalid(format!(
            "unknown context profile `{other}` (expected minimal, balanced or comprehensive)"
        ))),
    }
}

// ------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn test_vault() -> (tempfile::TempDir, VaultState) {
        let dir = tempfile::tempdir().expect("temp dir");
        let vault = VaultState::open(Some(dir.path().join("vault"))).expect("open vault");
        (dir, vault)
    }

    fn memory_input(content: &str, tags: &[&str]) -> NewMemoryArgs {
        NewMemoryArgs {
            kind: MemoryKind::Semantic,
            content: content.to_string(),
            abstraction: None,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            cue_anchors: vec!["ownership".to_string()],
            confidence: 0.9,
            verification: VerificationStatus::UserProvided,
            importance: 0.7,
            metadata: None,
        }
    }

    #[test]
    fn embedding_info_reports_the_lexical_fallback() {
        let (_dir, vault) = test_vault();
        let info = vault.embedding_info().expect("embedding info");
        assert_eq!(info.status.provider, "hashing");
        assert_eq!(info.status.dimensions, 256);
        assert!(!info.installed);
        assert!(info.status.stored_models.is_empty());
    }

    #[test]
    fn vault_lifecycle_round_trip() {
        let (_dir, mut vault) = test_vault();

        let info = vault.info().expect("info");
        assert!(info.schema_version > 0);
        assert_eq!(info.stats.memories_total, 0);

        let created = vault
            .create_memory(memory_input(
                "Rust ownership ties every value to a single owner",
                &["rust"],
            ))
            .expect("create memory");
        assert_eq!(created.revision, 1);

        let listed = vault
            .list_memories(MemoryListFilterArgs {
                kind: None,
                verification: None,
                tag: Some("rust".to_string()),
                include_archived: true,
                limit: 10,
                offset: 0,
            })
            .expect("list memories");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);

        let detail = vault.get_memory(&created.id).expect("memory detail");
        assert_eq!(detail.memory.id, created.id);
        assert_eq!(detail.revisions.len(), 1);
        assert!(detail.sources.is_empty());

        let result = vault
            .search(SearchArgs {
                text: Some("ownership".to_string()),
                kind: None,
                verification: None,
                tag: None,
                entity_id: None,
                cue: None,
                valid_at: None,
                include_archived: false,
                graph_expand: false,
                adaptive: false,
                include_sources: true,
                rerank: true,
                limit: 10,
                mode: None,
                min_similarity: None,
                deduplicate: false,
                diversify: false,
            })
            .expect("search");
        assert!(result.hits.iter().any(|hit| hit.memory.id == created.id));

        let entity = vault
            .resolve_entity("Rust".to_string(), "language".to_string())
            .expect("resolve entity");
        let neighborhood = vault.graph(&entity.id, 1).expect("graph");
        assert_eq!(neighborhood.root, entity.id);
        assert!(neighborhood
            .entities
            .iter()
            .any(|candidate| candidate.id == entity.id));

        let context = vault
            .assemble_context(ContextArgs {
                task: "Explain Rust ownership".to_string(),
                profile: Some("minimal".to_string()),
                budget: Some(800),
                max_memories: Some(4),
                tag: None,
                entity_id: None,
                include_sources: false,
            })
            .expect("assemble context");
        assert_eq!(context.token_budget, 800);
        assert!(context.memories_considered >= 1);

        // Project scope must constrain context assembly, not only the list.
        let out_of_scope = vault
            .create_memory(memory_input(
                "Rust borrowing rules keep references valid",
                &["borrowing"],
            ))
            .expect("create out-of-scope memory");
        let scoped = vault
            .assemble_context(ContextArgs {
                task: "Explain Rust ownership".to_string(),
                profile: Some("minimal".to_string()),
                budget: Some(800),
                max_memories: Some(4),
                tag: Some("rust".to_string()),
                entity_id: None,
                include_sources: false,
            })
            .expect("assemble scoped context");
        assert!(scoped.memory_ids().contains(&created.id));
        assert!(!scoped.memory_ids().contains(&out_of_scope.id));

        let handoff = vault
            .build_handoff(HandoffArgs {
                task: "Continue the ownership explanation".to_string(),
                budget: 500,
                max_items: 5,
            })
            .expect("handoff");
        assert_eq!(handoff.token_budget, 500);

        let report = vault.reindex(true).expect("rebuild index");
        assert!(report.memories_scanned >= 1);

        let updated = vault
            .update_memory(
                &created.id,
                MemoryPatchArgs {
                    content: Some("Rust ownership allows one owner at a time".to_string()),
                    abstraction: None,
                    tags: None,
                    cue_anchors: None,
                    confidence: None,
                    verification: None,
                    importance: None,
                    archive: false,
                    restore: false,
                    note: Some("tightened wording".to_string()),
                    expected_revision: None,
                },
            )
            .expect("update memory");
        assert_eq!(updated.revision, 2);

        let archived = vault.archive_memory(&created.id).expect("archive");
        assert!(archived.archived_at.is_some());

        assert!(vault.delete_memory(&created.id, false).is_err());
        assert!(vault.delete_memory(&created.id, true).expect("delete"));
        assert!(vault.get_memory(&created.id).is_err());
    }

    fn content_patch(content: &str, expected_revision: Option<i64>) -> MemoryPatchArgs {
        MemoryPatchArgs {
            content: Some(content.to_string()),
            abstraction: None,
            tags: None,
            cue_anchors: None,
            confidence: None,
            verification: None,
            importance: None,
            archive: false,
            restore: false,
            note: None,
            expected_revision,
        }
    }

    #[test]
    fn revision_is_stable_between_writes_and_changes_after_each_one() {
        let (_dir, mut vault) = test_vault();
        let first = vault.revision().expect("revision");
        assert_eq!(first, vault.revision().expect("revision again"));

        let memory = vault
            .create_memory(memory_input("Revision tracking", &["sync"]))
            .expect("create");
        let after_create = vault.revision().expect("revision");
        assert_ne!(first.digest, after_create.digest);
        assert!(after_create.sequence > first.sequence);

        vault
            .update_memory(&memory.id, content_patch("Revision tracking, edited", None))
            .expect("update");
        let after_update = vault.revision().expect("revision");
        assert_ne!(after_create.digest, after_update.digest);

        vault.delete_memory(&memory.id, true).expect("delete");
        let after_delete = vault.revision().expect("revision");
        assert_ne!(after_update.digest, after_delete.digest);
    }

    #[test]
    fn revision_sees_writes_from_another_connection() {
        let (_dir, desktop) = test_vault();
        let before = desktop.revision().expect("revision");

        // A second connection stands in for the CLI or an MCP server.
        let mut external =
            VaultState::open(Some(desktop.config.vault_dir.clone())).expect("second connection");
        external
            .create_memory(memory_input("Written outside the desktop", &["cli"]))
            .expect("create");

        let after = desktop.revision().expect("revision");
        assert_ne!(before.digest, after.digest);
        assert!(after.sequence > before.sequence);
        assert_eq!(desktop.stats().expect("stats").memories_total, 1);
    }

    #[test]
    fn stale_edits_are_rejected_instead_of_overwriting_newer_data() {
        let (_dir, mut vault) = test_vault();
        let memory = vault
            .create_memory(memory_input("Original", &[]))
            .expect("create");
        let newer = vault
            .update_memory(&memory.id, content_patch("Newer", None))
            .expect("first update");
        assert_eq!(newer.revision, 2);

        let stale = vault.update_memory(&memory.id, content_patch("Stale overwrite", Some(1)));
        assert!(matches!(stale, Err(KhemnoraError::Conflict(_))));
        assert_eq!(
            vault.get_memory(&memory.id).expect("get").memory.content,
            "Newer"
        );

        let applied = vault
            .update_memory(&memory.id, content_patch("Fresh", Some(2)))
            .expect("fresh update");
        assert_eq!(applied.revision, 3);
        assert_eq!(applied.content, "Fresh");
    }

    #[test]
    fn organization_commands_round_trip_through_the_vault() {
        let (_dir, mut vault) = test_vault();
        let memory = vault
            .create_memory(memory_input("Organized knowledge", &[]))
            .expect("memory");
        let space = vault.space_create("Work".to_string(), None).expect("space");
        let collection = vault
            .collection_create(space.id.clone(), None, "Inbox".to_string(), None)
            .expect("collection");

        vault
            .collection_member_add(&collection.id, "memory", &memory.id, true)
            .expect("add member");
        let memberships = vault
            .item_memberships("memory", &memory.id)
            .expect("memberships");
        assert_eq!(memberships.len(), 1);
        assert!(memberships[0].is_primary);

        let page = vault
            .collection_items(&collection.id, 10, 0)
            .expect("collection items");
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].item_id, memory.id);

        let deletion = vault.space_delete(&space.id, true).expect("delete space");
        assert_eq!(deletion.memberships_removed, 1);
        // Organization is gone; the knowledge remains.
        assert_eq!(
            vault.get_memory(&memory.id).expect("get").memory.id,
            memory.id
        );
        assert!(vault
            .item_memberships("memory", &memory.id)
            .expect("memberships")
            .is_empty());
    }

    #[test]
    fn vault_info_serializes_camel_case() {
        let (_dir, vault) = test_vault();
        let value = serde_json::to_value(vault.info().expect("info")).expect("serialize");
        assert!(value.get("vaultDir").is_some());
        assert!(value.get("databasePath").is_some());
        assert!(value.get("schemaVersion").is_some());
        assert!(value.get("encrypted").is_some());
        assert!(value.get("stats").is_some());
        assert!(value.get("vault_dir").is_none());
    }

    #[test]
    fn app_config_exposes_model_but_never_api_keys() {
        let (_dir, mut vault) = test_vault();
        vault.config.ai = Some(khemnora_core::AiConfig {
            provider: "openai-compatible".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: "local-model".to_string(),
        });

        let config = vault.app_config();
        assert!(config.ai_configured);
        assert_eq!(config.ai_model.as_deref(), Some("local-model"));
        assert_eq!(config.vault_dir, path_string(&vault.config.vault_dir));

        let value = serde_json::to_value(&config).expect("serialize app config");
        let object = value.as_object().expect("object");
        assert_eq!(object.len(), 6);
        assert!(object.get("vaultDir").is_some());
        assert!(object.get("aiConfigured").is_some());
        assert!(object.get("embeddingProvider").is_some());
        assert!(object.get("embeddingModel").is_some());
        assert!(object.get("embeddingInstalled").is_some());
        assert_eq!(
            object.get("aiModel").and_then(|model| model.as_str()),
            Some("local-model")
        );
        assert!(!object.contains_key("apiKey"));
        assert!(!object.contains_key("api_key"));
    }

    #[test]
    fn app_state_opens_a_vault_on_demand() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = AppState {
            vault: Mutex::new(None),
        };
        assert!(state.with_vault(|vault| vault.info()).is_err());

        let path = dir.path().join("vault");
        let info = state
            .open_vault(Some(path.to_string_lossy().into_owned()))
            .expect("open vault");
        assert!(info.schema_version > 0);
        assert!(path.join("config.toml").exists());

        let reloaded = state.with_vault(|vault| vault.info()).expect("vault info");
        assert_eq!(reloaded.vault_dir, path.display().to_string());
    }

    #[test]
    fn try_lock_vault_reports_a_running_command() {
        let state = AppState {
            vault: Mutex::new(None),
        };
        let held = state
            .try_lock_vault()
            .expect("try lock")
            .expect("vault is free");
        assert!(state.try_lock_vault().expect("try lock").is_none());
        drop(held);
        assert!(state.try_lock_vault().expect("try lock").is_some());
    }
}

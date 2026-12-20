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

use khemnora_core::{
    AssembledContext, AuditEntry, Config, ContextProfile, ContextRequest, Document, Entity,
    GraphNeighborhood, HandoffPackage, HandoffRequest, HashingEmbedder, HeuristicTokenizer,
    IndexReport, KhemnoraError, Memory, MemoryFilter, MemoryKind, MemoryPatch, MemoryRevision,
    MemorySource, NewDocument, NewMemory, Relationship, RetrievalQuery, RetrievalResult, Stats,
    Store, VerificationStatus,
};
use serde::{Deserialize, Serialize};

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
    pub stats: Stats,
}

/// Safe configuration view. API keys are never read into or returned from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub vault_dir: String,
    pub ai_configured: bool,
    pub ai_model: Option<String>,
}

/// A memory together with its evidence sources and revision history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryDetail {
    pub memory: Memory,
    pub sources: Vec<MemorySource>,
    pub revisions: Vec<MemoryRevision>,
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

/// One opened vault: its configuration and authoritative store.
pub struct VaultState {
    pub config: Config,
    pub store: Store,
}

impl VaultState {
    /// Load configuration, create the vault directory, open and migrate.
    pub fn open(vault_path: Option<PathBuf>) -> Result<Self, KhemnoraError> {
        let config = Config::load(vault_path)?;
        fs::create_dir_all(&config.vault_dir)?;
        // Unlocks an encrypted vault through the OS credential store or
        // KHEMNORA_MASTER_KEY; plaintext vaults keep opening unchanged.
        let (mut store, _vault) = khemnora_core::vault::open_session(&config)?;
        store.migrate()?;
        Ok(Self { config, store })
    }

    pub fn info(&self) -> Result<VaultInfo, KhemnoraError> {
        Ok(VaultInfo {
            vault_dir: path_string(&self.config.vault_dir),
            database_path: path_string(&self.config.database_path()),
            schema_version: self.store.schema_version()?,
            stats: self.store.stats()?,
        })
    }

    /// Safe configuration view: never includes an API key.
    pub fn app_config(&self) -> AppConfig {
        AppConfig {
            vault_dir: path_string(&self.config.vault_dir),
            ai_configured: self.config.ai.is_some(),
            ai_model: self.config.ai.as_ref().map(|ai| ai.model.clone()),
        }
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
        let embedder = HashingEmbedder::default();
        self.store.reindex(&embedder)?;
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
            },
            &embedder,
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
        self.store.create_memory(&new, DESKTOP_ACTOR)
    }

    pub fn update_memory(
        &mut self,
        id: &str,
        patch: MemoryPatchArgs,
    ) -> Result<Memory, KhemnoraError> {
        self.store.update_memory(
            id,
            &MemoryPatch {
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
            },
            DESKTOP_ACTOR,
        )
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

    // ------------------------------------------------------- audit & context

    pub fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, KhemnoraError> {
        self.store.audit_entries(limit)
    }

    pub fn assemble_context(
        &mut self,
        args: ContextArgs,
    ) -> Result<AssembledContext, KhemnoraError> {
        // Keep the derived index fresh before retrieval.
        self.reindex(false)?;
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
        request.include_sources = args.include_sources;
        self.store
            .assemble_context(&request, &HeuristicTokenizer, &HashingEmbedder::default())
    }

    pub fn build_handoff(&mut self, args: HandoffArgs) -> Result<HandoffPackage, KhemnoraError> {
        // Keep the derived index fresh before retrieval.
        self.reindex(false)?;
        let mut request = HandoffRequest::new(args.task).with_budget(args.budget);
        request.max_items = args.max_items;
        self.store
            .build_handoff(&request, &HeuristicTokenizer, &HashingEmbedder::default())
    }

    // --------------------------------------------------------------- index

    pub fn reindex(&mut self, rebuild: bool) -> Result<IndexReport, KhemnoraError> {
        let embedder = HashingEmbedder::default();
        if rebuild {
            self.store.rebuild_index(&embedder)
        } else {
            self.store.reindex(&embedder)
        }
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
        }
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
                include_sources: false,
            })
            .expect("assemble context");
        assert_eq!(context.token_budget, 800);
        assert!(context.memories_considered >= 1);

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

    #[test]
    fn vault_info_serializes_camel_case() {
        let (_dir, vault) = test_vault();
        let value = serde_json::to_value(vault.info().expect("info")).expect("serialize");
        assert!(value.get("vaultDir").is_some());
        assert!(value.get("databasePath").is_some());
        assert!(value.get("schemaVersion").is_some());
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
        assert_eq!(object.len(), 3);
        assert!(object.get("vaultDir").is_some());
        assert!(object.get("aiConfigured").is_some());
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
}

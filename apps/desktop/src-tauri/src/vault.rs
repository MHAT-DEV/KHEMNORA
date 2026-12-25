//! Vault lifecycle and command logic for the desktop backend.
//!
//! Everything here is independent of Tauri so it can be tested directly:
//! `lib.rs` only wraps these methods in `#[tauri::command]` functions.
//!
//! Startup policy: the app always starts. If the default vault cannot be
//! opened, the shared state starts empty and every vault command returns a
//! clear error until `open_vault` points at a usable directory.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use khemnora_core::organization::{
    Collection, CollectionDeletion, CollectionItems, CollectionMember, CollectionMove,
    CollectionPatch, MembershipView, SavedView, Space, SpaceDeletion, SpacePatch, TagUsage,
};
use khemnora_core::vault::{
    self as core_vault, Vault, VaultKeyEnvelope, VaultRecovery as CoreVaultRecovery, VaultSecret,
};
use khemnora_core::{
    AssembledContext, AuditEntry, BrainRetrievalRequest, BrainRetrievalResult, Claim,
    ClaimConfidence, ClaimEvidence, ClaimRelationCandidate, Config, ConsolidationPreview,
    ConsolidationProposal, ContextProfile, ContextRequest, Document, Embedder, EmbeddingCapability,
    EmbeddingPlan, EmbeddingStatus, Entity, EntityAliasRecord, EntityCandidate, EntityMergeOutcome,
    EntityMergeRecord, GraphNeighborhood, HandoffPackage, HandoffRequest, HeuristicTokenizer,
    IndexReport, KhemnoraError, KnowledgeEngine, LoadedEmbedder, Memory, MemoryFilter, MemoryKind,
    MemoryPatch, MemoryRevision, MemorySource, NewDocument, NewMemory, ProposalStatus,
    Relationship, RetrievalQuery, RetrievalResult, SearchMode, Stats, Store, VerificationStatus,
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

/// Security state of a vault directory before it is opened.
///
/// The desktop UI uses this to decide between first-launch setup, unlock,
/// legacy-plaintext warning and recovery. It is derived from the files on
/// disk, never from a UI flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultLifecycleState {
    /// No database and no key material: a real first launch.
    Uninitialized,
    /// Encrypted database with a key envelope.
    Encrypted,
    /// Existing plaintext database without a key envelope (legacy install).
    PlaintextLegacy,
    /// A pending envelope or temporary database from an interrupted migration.
    Interrupted,
    /// Files disagree (missing envelope, missing database, key without ciphertext).
    NeedsRecovery,
}

/// Non-secret lifecycle report for one vault directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultLifecycleStatus {
    pub vault_dir: String,
    pub database_path: String,
    pub state: VaultLifecycleState,
    pub database_exists: bool,
    pub database_encrypted: bool,
    pub key_envelope: bool,
    pub pending_envelope: bool,
    pub audit_checkpoint: bool,
    pub config_exists: bool,
    /// True when this process has the vault open.
    pub active: bool,
    /// Actionable explanation for interrupted or inconsistent states.
    pub detail: Option<String>,
}

/// Result of creating or converting a vault.
///
/// `recovery_key` is returned exactly once. It is never stored by the backend
/// and never written to logs; the UI must show it before continuing.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCreation {
    /// Open vault info when the new vault opened successfully.
    pub info: Option<VaultInfo>,
    /// One-time recovery key, only for encrypted vaults.
    pub recovery_key: Option<String>,
    /// Verified plaintext backup made before a conversion.
    pub backup: Option<String>,
    /// Original vault kept by a conversion.
    pub preserved: Option<String>,
    /// Set when key material was created but the vault could not be reopened.
    pub warning: Option<String>,
}

impl fmt::Debug for VaultCreation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultCreation")
            .field("info", &self.info)
            .field(
                "recovery_key",
                &self.recovery_key.as_ref().map(|_| "<redacted>"),
            )
            .field("backup", &self.backup)
            .field("preserved", &self.preserved)
            .field("warning", &self.warning)
            .finish()
    }
}

/// Which credential unlocks an encrypted vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VaultCredential {
    /// User-held recovery key, shown once at creation.
    Recovery,
    /// Master key normally kept in the OS credential store.
    Master,
}

/// Outcome of a recovery attempt, including the state after it ran.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultRecoveryOutcome {
    pub action: String,
    pub detail: Option<String>,
    pub status: VaultLifecycleStatus,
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
    /// Open the default vault eagerly only when it is an encrypted vault.
    ///
    /// A genuine first launch, a legacy plaintext vault and inconsistent
    /// migration leftovers are left closed so the first-launch screen can
    /// explain the state and ask before opening or converting anything. A
    /// locked encrypted vault is attempted; if unlocking fails the state stays
    /// empty and the UI offers recovery-key unlock.
    pub fn from_default_vault() -> Self {
        Self::from_vault_path(None)
    }

    fn from_vault_path(path: Option<PathBuf>) -> Self {
        let vault = match VaultState::status(path.clone()) {
            Ok(status) if status.state == VaultLifecycleState::Encrypted => {
                match VaultState::open(path) {
                    Ok(vault) => Some(vault),
                    Err(error) => {
                        eprintln!("KHEMNORA: default vault unavailable: {error}");
                        None
                    }
                }
            }
            Ok(_) => None,
            Err(error) => {
                eprintln!("KHEMNORA: cannot inspect the default vault: {error}");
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

    /// Open an existing vault and activate it. `None` uses the default path.
    /// This never creates a vault; use `create_encrypted_vault` for that.
    pub fn open_vault(&self, vault_path: Option<String>) -> Result<VaultInfo, String> {
        let vault = VaultState::open(normalize_vault_path(vault_path))
            .map_err(|error| error.to_string())?;
        self.activate(vault)
    }

    fn activate(&self, vault: VaultState) -> Result<VaultInfo, String> {
        let info = vault.info().map_err(|error| error.to_string())?;
        vault.config.save().map_err(|error| error.to_string())?;
        let mut guard = self.lock()?;
        *guard = Some(vault);
        Ok(info)
    }

    fn activate_creation(&self, outcome: VaultCreationOutcome) -> Result<VaultCreation, String> {
        let VaultCreationOutcome { creation, state } = outcome;
        if let Some(vault) = state {
            let mut guard = self.lock()?;
            *guard = Some(vault);
        }
        Ok(creation)
    }

    /// Security state of a vault directory, without creating or opening it.
    pub fn vault_status(&self, vault_path: Option<String>) -> Result<VaultLifecycleStatus, String> {
        let mut status = VaultState::status(normalize_vault_path(vault_path))
            .map_err(|error| error.to_string())?;
        if let Ok(guard) = self.vault.lock() {
            if let Some(active) = guard.as_ref() {
                if path_string(&active.config.vault_dir) == status.vault_dir {
                    status.active = true;
                }
            }
        }
        Ok(status)
    }

    /// Create an encrypted vault (the primary first-launch path).
    pub fn create_encrypted_vault(
        &self,
        vault_path: Option<String>,
    ) -> Result<VaultCreation, String> {
        let master = master_from_env().map_err(|error| error.to_string())?;
        let outcome =
            VaultState::create_encrypted(normalize_vault_path(vault_path), master.as_ref())
                .map_err(|error| error.to_string())?;
        self.activate_creation(outcome)
    }

    /// Create a plaintext vault. Requires explicit confirmation.
    pub fn create_plaintext_vault(
        &self,
        vault_path: Option<String>,
        confirmed: bool,
    ) -> Result<VaultCreation, String> {
        let outcome = VaultState::create_plaintext(normalize_vault_path(vault_path), confirmed)
            .map_err(|error| error.to_string())?;
        self.activate_creation(outcome)
    }

    /// Unlock an encrypted vault with a recovery/master key, or with the OS
    /// credential store when no key is supplied.
    pub fn unlock_vault(
        &self,
        vault_path: Option<String>,
        key: Option<String>,
        credential: VaultCredential,
    ) -> Result<VaultInfo, String> {
        let config =
            Config::load(normalize_vault_path(vault_path)).map_err(|error| error.to_string())?;
        let supplied = key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let vault = match supplied {
            Some(raw) => {
                let key = parse_credential_key(raw).map_err(|error| error.to_string())?;
                VaultState::open_with_key(config, &key, credential)
                    .map_err(|error| error.to_string())?
            }
            None => {
                if credential == VaultCredential::Recovery {
                    return Err("a recovery key is required".to_string());
                }
                VaultState::open_config(config).map_err(|error| error.to_string())?
            }
        };
        self.activate(vault)
    }

    /// Convert an existing plaintext vault to encrypted storage.
    pub fn convert_vault(
        &self,
        vault_path: Option<String>,
        confirmed: bool,
    ) -> Result<VaultCreation, String> {
        let master = master_from_env().map_err(|error| error.to_string())?;
        let outcome = VaultState::convert_to_encrypted(
            normalize_vault_path(vault_path),
            master.as_ref(),
            confirmed,
        )
        .map_err(|error| error.to_string())?;
        self.activate_creation(outcome)
    }

    /// Recover an interrupted migration and report the resulting state.
    pub fn recover_vault(
        &self,
        vault_path: Option<String>,
    ) -> Result<VaultRecoveryOutcome, String> {
        let (outcome, mut status) = VaultState::recover(normalize_vault_path(vault_path))
            .map_err(|error| error.to_string())?;
        if let Ok(guard) = self.vault.lock() {
            if let Some(active) = guard.as_ref() {
                if path_string(&active.config.vault_dir) == status.vault_dir {
                    status.active = true;
                }
            }
        }
        let (action, detail) = match outcome {
            CoreVaultRecovery::NothingToDo => ("nothingToDo".to_string(), None),
            CoreVaultRecovery::RestoredOriginal { preserved } => (
                "restoredOriginal".to_string(),
                Some(format!("The original vault was restored from {}.", preserved.display())),
            ),
            CoreVaultRecovery::CompletedEncryption => (
                "completedEncryption".to_string(),
                Some("The encrypted database was already published; its key envelope was promoted.".to_string()),
            ),
            CoreVaultRecovery::RetiredPendingEnvelope => (
                "retiredPendingEnvelope".to_string(),
                Some("A pending envelope from an unfinished migration was retired; the original vault is untouched.".to_string()),
            ),
            CoreVaultRecovery::NeedsAttention { detail } => ("needsAttention".to_string(), Some(detail)),
        };
        Ok(VaultRecoveryOutcome {
            action,
            detail,
            status,
        })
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

impl fmt::Debug for VaultState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultState")
            .field("vault_dir", &self.config.vault_dir)
            .field("encrypted", &self.store.is_encrypted())
            .finish_non_exhaustive()
    }
}

impl VaultState {
    /// Open an existing vault and migrate it. Never creates a vault.
    pub fn open(vault_path: Option<PathBuf>) -> Result<Self, KhemnoraError> {
        let config = Config::load(vault_path)?;
        Self::open_config(config)
    }

    fn open_config(config: Config) -> Result<Self, KhemnoraError> {
        // Unlocks an encrypted vault through the OS credential store or
        // KHEMNORA_MASTER_KEY; plaintext vaults keep opening unchanged. A
        // missing vault is an error, never an empty plaintext database.
        let (mut store, vault) = core_vault::open_session(&config)?;
        store.migrate()?;
        Ok(Self::from_parts(config, store, vault))
    }

    fn open_with_key(
        config: Config,
        key: &VaultSecret,
        credential: VaultCredential,
    ) -> Result<Self, KhemnoraError> {
        let vault = match credential {
            VaultCredential::Recovery => Vault::open_with_recovery(&config.vault_dir, key)?,
            VaultCredential::Master => Vault::open_with_master(&config.vault_dir, key)?,
        };
        let mut store = vault.open_store(&config.database_path())?;
        store.migrate()?;
        Ok(Self::from_parts(config, store, Some(vault)))
    }

    fn from_parts(config: Config, store: Store, vault: Option<Vault>) -> Self {
        let embeddings = EmbeddingRuntime::new(&config);
        Self {
            config,
            store,
            vault,
            embeddings,
        }
    }

    /// Inspect a vault directory without creating or opening anything.
    pub fn status(vault_path: Option<PathBuf>) -> Result<VaultLifecycleStatus, KhemnoraError> {
        let config = Config::load(vault_path)?;
        Self::status_for_config(&config)
    }

    fn status_for_config(config: &Config) -> Result<VaultLifecycleStatus, KhemnoraError> {
        let status = core_vault::status(&config.vault_dir)?;
        let (state, detail) = classify_vault_state(
            status.database_exists,
            status.database_encrypted,
            status.envelope_exists,
            status.pending_envelope_exists,
        );
        Ok(VaultLifecycleStatus {
            vault_dir: path_string(&config.vault_dir),
            database_path: path_string(&config.database_path()),
            state,
            database_exists: status.database_exists,
            database_encrypted: status.database_encrypted,
            key_envelope: status.envelope_exists,
            pending_envelope: status.pending_envelope_exists,
            audit_checkpoint: status.checkpoint_exists,
            config_exists: config.config_path().is_file(),
            active: false,
            detail,
        })
    }

    /// Create a new encrypted vault. The key envelope exists before the
    /// database is written, so no knowledge can be stored in plaintext.
    pub fn create_encrypted(
        vault_path: Option<PathBuf>,
        master: Option<&VaultSecret>,
    ) -> Result<VaultCreationOutcome, KhemnoraError> {
        let config = Config::load(vault_path)?;
        require_new_vault_location(&config)?;
        config.save()?;
        let created = match master {
            Some(master) => Vault::create_with_master(&config.vault_dir, master, "explicit")?,
            None => Vault::create(&config.vault_dir)?,
        };
        let recovery_key = Some(created.recovery_key);
        let opened = created
            .vault
            .open_store(&config.database_path())
            .and_then(|mut store| {
                store.migrate()?;
                Ok(store)
            });
        match opened {
            Ok(store) => {
                let state = Self::from_parts(config, store, Some(created.vault));
                let info = state.info()?;
                Ok(VaultCreationOutcome {
                    creation: VaultCreation {
                        info: Some(info),
                        recovery_key,
                        backup: None,
                        preserved: None,
                        warning: None,
                    },
                    state: Some(state),
                })
            }
            Err(error) => Ok(VaultCreationOutcome {
                creation: VaultCreation {
                    info: None,
                    recovery_key,
                    backup: None,
                    preserved: None,
                    warning: Some(format!(
                        "The encrypted vault was created but could not be opened: {error}. \
                         Keep the recovery key and retry opening the vault."
                    )),
                },
                state: None,
            }),
        }
    }

    /// Create a plaintext vault. Only an explicit, confirmed user choice may
    /// reach this; it is never a first-launch default.
    pub fn create_plaintext(
        vault_path: Option<PathBuf>,
        confirmed: bool,
    ) -> Result<VaultCreationOutcome, KhemnoraError> {
        if !confirmed {
            return Err(KhemnoraError::Permission(
                "creating an unencrypted vault requires explicit confirmation".to_string(),
            ));
        }
        let config = Config::load(vault_path)?;
        require_new_vault_location(&config)?;
        config.save()?;
        let mut store = Store::open(&config.database_path())?;
        store.migrate()?;
        let state = Self::from_parts(config, store, None);
        let info = state.info()?;
        Ok(VaultCreationOutcome {
            creation: VaultCreation {
                info: Some(info),
                recovery_key: None,
                backup: None,
                preserved: None,
                warning: None,
            },
            state: Some(state),
        })
    }

    /// Convert an existing plaintext vault to encrypted storage.
    ///
    /// The core migration keeps both a verified plaintext backup and the
    /// original vault; nothing is deleted here. The recovery key is returned
    /// even when reopening the converted vault fails, so it cannot be lost.
    pub fn convert_to_encrypted(
        vault_path: Option<PathBuf>,
        master: Option<&VaultSecret>,
        confirmed: bool,
    ) -> Result<VaultCreationOutcome, KhemnoraError> {
        if !confirmed {
            return Err(KhemnoraError::Permission(
                "encrypting an existing vault requires explicit confirmation".to_string(),
            ));
        }
        let config = Config::load(vault_path)?;
        let status = core_vault::status(&config.vault_dir)?;
        if status.envelope_exists || status.pending_envelope_exists {
            return Err(KhemnoraError::Conflict(
                "the vault already has key material; open it instead of converting it".to_string(),
            ));
        }
        if !status.database_exists {
            return Err(KhemnoraError::NotFound(format!(
                "no vault database at {}",
                config.database_path().display()
            )));
        }
        if status.database_encrypted {
            return Err(KhemnoraError::Conflict(
                "the database is already encrypted but has no key envelope; run recovery"
                    .to_string(),
            ));
        }
        let migration = core_vault::encrypt_existing_vault(&config.vault_dir, master)?;
        let recovery_key = Some(migration.recovery_key.clone());
        let opened = match master {
            Some(master) => Self::open_with_key(config, master, VaultCredential::Master),
            None => Self::open_config(config),
        };
        match opened {
            Ok(state) => {
                let mut warning = None;
                if let Err(error) = state.store.append_audit(
                    DESKTOP_ACTOR,
                    "vault.encrypted",
                    "vault",
                    None,
                    serde_json::json!({
                        "backup": migration.backup,
                        "preserved": migration.preserved,
                    }),
                ) {
                    warning = Some(format!(
                        "The vault is encrypted, but recording the conversion in the audit log failed: {error}"
                    ));
                }
                let info = state.info()?;
                Ok(VaultCreationOutcome {
                    creation: VaultCreation {
                        info: Some(info),
                        recovery_key,
                        backup: Some(path_string(&migration.backup)),
                        preserved: Some(path_string(&migration.preserved)),
                        warning,
                    },
                    state: Some(state),
                })
            }
            Err(error) => Ok(VaultCreationOutcome {
                creation: VaultCreation {
                    info: None,
                    recovery_key,
                    backup: Some(path_string(&migration.backup)),
                    preserved: Some(path_string(&migration.preserved)),
                    warning: Some(format!(
                        "The vault was encrypted but could not be reopened: {error}. \
                         Keep the recovery key and retry opening the vault."
                    )),
                },
                state: None,
            }),
        }
    }

    /// Recover an interrupted migration. Never deletes a database.
    pub fn recover(
        vault_path: Option<PathBuf>,
    ) -> Result<(CoreVaultRecovery, VaultLifecycleStatus), KhemnoraError> {
        let config = Config::load(vault_path)?;
        let outcome = core_vault::recover_interrupted(&config.vault_dir)?;
        let status = Self::status_for_config(&config)?;
        Ok((outcome, status))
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

    /// Combined AI Brain retrieval: primary memories plus read-only external
    /// knowledge. External hits are never promoted to memory.
    pub fn brain_retrieve(
        &mut self,
        request: BrainRetrievalRequest,
    ) -> Result<BrainRetrievalResult, KhemnoraError> {
        self.store.reindex(self.embeddings.embedder())?;
        let engine = KnowledgeEngine::for_config(&self.config);
        engine.combined_search(&self.store, self.embeddings.embedder(), &request)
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

/// Internal result: the serializable creation report plus, when it opened,
/// the live vault state so the caller can activate it without reopening.
pub struct VaultCreationOutcome {
    pub creation: VaultCreation,
    pub state: Option<VaultState>,
}

impl fmt::Debug for VaultCreationOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultCreationOutcome")
            .field("creation", &self.creation)
            .field("state", &self.state)
            .finish()
    }
}

fn classify_vault_state(
    database_exists: bool,
    database_encrypted: bool,
    key_envelope: bool,
    pending_envelope: bool,
) -> (VaultLifecycleState, Option<String>) {
    if pending_envelope && !key_envelope {
        return (
            VaultLifecycleState::Interrupted,
            Some(
                "An earlier encryption migration was interrupted. Run recovery before opening the vault."
                    .to_string(),
            ),
        );
    }
    if key_envelope && !database_exists {
        return (
            VaultLifecycleState::NeedsRecovery,
            Some(
                "Key material exists but the vault database is missing. Restore a backup or run recovery."
                    .to_string(),
            ),
        );
    }
    if key_envelope && database_exists && !database_encrypted {
        return (
            VaultLifecycleState::NeedsRecovery,
            Some(
                "A key envelope exists but the database is plaintext. Inspect the vault before removing anything."
                    .to_string(),
            ),
        );
    }
    if !key_envelope && database_exists && database_encrypted {
        return (
            VaultLifecycleState::NeedsRecovery,
            Some(
                "The database is encrypted but its key envelope is missing. Restore the envelope or a backup."
                    .to_string(),
            ),
        );
    }
    if key_envelope && database_exists && database_encrypted {
        return (VaultLifecycleState::Encrypted, None);
    }
    if !key_envelope && database_exists && !database_encrypted {
        return (
            VaultLifecycleState::PlaintextLegacy,
            Some(
                "This vault is stored unencrypted. Open it to keep working, or convert it to encrypted storage."
                    .to_string(),
            ),
        );
    }
    if !database_exists && !key_envelope {
        return (VaultLifecycleState::Uninitialized, None);
    }
    (
        VaultLifecycleState::NeedsRecovery,
        Some(
            "The vault files are in an unexpected state. Run recovery and inspect the directory."
                .to_string(),
        ),
    )
}

/// Refuse to create a vault where any vault artifact already exists.
///
/// This is the guard against silently replacing, migrating or deleting an
/// existing vault (including a preserved original from an earlier migration).
fn require_new_vault_location(config: &Config) -> Result<(), KhemnoraError> {
    let directory = &config.vault_dir;
    if config.database_path().exists() {
        return Err(KhemnoraError::Conflict(format!(
            "a vault database already exists at {}; open it instead of creating a new vault",
            config.database_path().display()
        )));
    }
    if VaultKeyEnvelope::exists(directory) || VaultKeyEnvelope::pending_path(directory).exists() {
        return Err(KhemnoraError::Conflict(format!(
            "key material already exists in {}; open or recover that vault instead",
            directory.display()
        )));
    }
    if directory.is_dir() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("khemnora.db") || name.starts_with("khemnora.key") {
                return Err(KhemnoraError::Conflict(format!(
                    "vault artifacts already exist in {} ({name}); open or recover that vault instead of creating a new one",
                    directory.display()
                )));
            }
        }
    }
    Ok(())
}

/// Master key from the environment, matching CLI/headless unlock behavior.
fn master_from_env() -> Result<Option<VaultSecret>, KhemnoraError> {
    match std::env::var(core_vault::MASTER_KEY_ENV) {
        Ok(value) if !value.trim().is_empty() => Ok(Some(VaultSecret::from_hex(value.trim())?)),
        _ => Ok(None),
    }
}

/// Parse a recovery or master key: 64 hex characters, grouped or not.
fn parse_credential_key(raw: &str) -> Result<VaultSecret, KhemnoraError> {
    let cleaned: String = raw
        .chars()
        .filter(|character| !matches!(character, '-' | ' ' | '\t' | '\r' | '\n'))
        .collect();
    if cleaned.len() != 64
        || !cleaned
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err(KhemnoraError::Invalid(
            "the key must be 64 hexadecimal characters (dashes and spaces are ignored)".to_string(),
        ));
    }
    VaultSecret::from_hex(&cleaned)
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
        let master = VaultSecret::from_bytes([7u8; 32]);
        let outcome = VaultState::create_encrypted(Some(dir.path().join("vault")), Some(&master))
            .expect("create encrypted vault");
        let vault = outcome.state.expect("vault opened");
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
        let master = VaultSecret::from_bytes([7u8; 32]);
        let mut external = VaultState::open_with_key(
            Config::load(Some(desktop.config.vault_dir.clone())).expect("config"),
            &master,
            VaultCredential::Master,
        )
        .expect("second connection");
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
    fn app_state_opens_an_existing_vault_on_demand() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state = AppState {
            vault: Mutex::new(None),
        };
        assert!(state.with_vault(|vault| vault.info()).is_err());

        let path = dir.path().join("vault");
        VaultState::create_plaintext(Some(path.clone()), true).expect("create plaintext vault");
        let info = state
            .open_vault(Some(path.to_string_lossy().into_owned()))
            .expect("open vault");
        assert!(info.schema_version > 0);
        assert!(path.join("config.toml").exists());

        let reloaded = state.with_vault(|vault| vault.info()).expect("vault info");
        assert_eq!(reloaded.vault_dir, path.display().to_string());
    }

    #[test]
    fn startup_does_not_open_or_create_a_plaintext_vault() {
        let dir = tempfile::tempdir().expect("temp dir");
        let uninitialized = dir.path().join("new");
        let state = AppState::from_vault_path(Some(uninitialized.clone()));
        assert!(!state.is_open());
        assert!(!uninitialized.exists());

        let legacy = dir.path().join("legacy");
        VaultState::create_plaintext(Some(legacy.clone()), true).expect("plaintext vault");
        let state = AppState::from_vault_path(Some(legacy));
        assert!(
            !state.is_open(),
            "a plaintext vault must be opened explicitly"
        );
    }

    #[test]
    fn first_launch_is_uninitialized_and_creates_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");

        let status = VaultState::status(Some(path.clone())).expect("status");
        assert_eq!(status.state, VaultLifecycleState::Uninitialized);
        assert!(!status.database_exists);
        assert!(!status.key_envelope);
        assert!(!path.exists(), "status must not create the vault directory");

        let error = VaultState::open(Some(path.clone())).expect_err("must not create a vault");
        assert!(matches!(error, KhemnoraError::NotFound(_)), "{error}");
        assert!(!path.join("khemnora.db").exists());
        assert!(!VaultKeyEnvelope::exists(&path));
    }

    #[test]
    fn encrypted_creation_writes_ciphertext_and_returns_a_recovery_key() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        let master = VaultSecret::from_bytes([7u8; 32]);

        let outcome = VaultState::create_encrypted(Some(path.clone()), Some(&master))
            .expect("create encrypted vault");
        assert!(outcome.creation.info.is_some());
        let recovery_key = outcome.creation.recovery_key.clone().expect("recovery key");
        assert_eq!(recovery_key.replace('-', "").len(), 64);
        assert!(!format!("{:?}", outcome.creation).contains(&recovery_key));

        let database = path.join("khemnora.db");
        assert!(database.is_file());
        assert!(VaultKeyEnvelope::exists(&path));
        assert!(core_vault::database_is_encrypted(&database).expect("header"));
        // The plaintext opener refuses an encrypted database.
        assert!(Store::open(&database).is_err());

        let state = outcome.state.expect("vault opened");
        assert!(state.store.is_encrypted());
        assert!(state.vault.is_some());
        assert_eq!(state.info().expect("info").schema_version, 13);
    }

    #[test]
    fn wrong_key_is_rejected_and_the_recovery_key_opens_the_vault() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        let master = VaultSecret::from_bytes([7u8; 32]);
        let outcome = VaultState::create_encrypted(Some(path.clone()), Some(&master))
            .expect("create encrypted vault");
        let recovery_key = outcome.creation.recovery_key.expect("recovery key");
        drop(outcome.state);

        let config = Config::load(Some(path)).expect("config");
        let wrong = VaultSecret::from_bytes([9u8; 32]);
        let error = VaultState::open_with_key(config.clone(), &wrong, VaultCredential::Master)
            .expect_err("wrong key");
        assert!(error.to_string().contains("not valid"), "{error}");

        let recovery = parse_credential_key(&recovery_key).expect("recovery key parses");
        let opened = VaultState::open_with_key(config, &recovery, VaultCredential::Recovery)
            .expect("recovery unlock");
        assert!(opened.store.is_encrypted());
    }

    #[test]
    fn plaintext_legacy_is_identified_and_cannot_be_opened_with_a_key() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        VaultState::create_plaintext(Some(path.clone()), true).expect("create plaintext");

        let status = VaultState::status(Some(path.clone())).expect("status");
        assert_eq!(status.state, VaultLifecycleState::PlaintextLegacy);
        assert!(status.database_exists);
        assert!(!status.database_encrypted);
        assert!(!status.key_envelope);
        assert!(status.detail.is_some());

        let state = VaultState::open(Some(path.clone())).expect("legacy vault opens");
        assert!(!state.store.is_encrypted());
        drop(state);

        let config = Config::load(Some(path)).expect("config");
        let key = VaultSecret::from_bytes([3u8; 32]);
        assert!(VaultState::open_with_key(config, &key, VaultCredential::Master).is_err());
    }

    #[test]
    fn plaintext_creation_requires_explicit_confirmation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        let error = VaultState::create_plaintext(Some(path.clone()), false)
            .expect_err("unconfirmed plaintext");
        assert!(matches!(error, KhemnoraError::Permission(_)), "{error}");
        assert!(!path.join("khemnora.db").exists());
    }

    #[test]
    fn creation_refuses_to_replace_an_existing_vault() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        let master = VaultSecret::from_bytes([7u8; 32]);
        VaultState::create_encrypted(Some(path.clone()), Some(&master)).expect("first vault");

        let second = VaultSecret::from_bytes([8u8; 32]);
        let error = VaultState::create_encrypted(Some(path.clone()), Some(&second))
            .expect_err("must not replace");
        assert!(matches!(error, KhemnoraError::Conflict(_)), "{error}");

        let config = Config::load(Some(path)).expect("config");
        VaultState::open_with_key(config, &master, VaultCredential::Master)
            .expect("original still opens");
    }

    #[test]
    fn conversion_preserves_data_and_keeps_backup_and_original() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        let outcome = VaultState::create_plaintext(Some(path.clone()), true).expect("plaintext");
        let mut state = outcome.state.expect("open");
        state
            .create_memory(memory_input("Convert me without losing me", &["legacy"]))
            .expect("memory");
        drop(state);

        let master = VaultSecret::from_bytes([5u8; 32]);
        let converted = VaultState::convert_to_encrypted(Some(path.clone()), Some(&master), true)
            .expect("convert");
        let creation = converted.creation;
        assert!(creation.recovery_key.is_some());
        let backup = PathBuf::from(creation.backup.clone().expect("backup"));
        let preserved = PathBuf::from(creation.preserved.clone().expect("preserved"));
        let state = converted.state.expect("converted vault opens");
        assert!(state.store.is_encrypted());
        assert_eq!(state.stats().expect("stats").memories_total, 1);

        // Both safety copies are plaintext and still contain the data.
        assert_eq!(
            Store::open(&backup)
                .expect("backup")
                .stats()
                .expect("stats")
                .memories_total,
            1
        );
        assert_eq!(
            Store::open(&preserved)
                .expect("preserved")
                .stats()
                .expect("stats")
                .memories_total,
            1
        );
        assert!(core_vault::database_is_encrypted(&path.join("khemnora.db")).expect("header"));
    }

    #[test]
    fn conversion_requires_confirmation() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        VaultState::create_plaintext(Some(path.clone()), true).expect("plaintext");
        let master = VaultSecret::from_bytes([5u8; 32]);
        let error = VaultState::convert_to_encrypted(Some(path.clone()), Some(&master), false)
            .expect_err("unconfirmed");
        assert!(matches!(error, KhemnoraError::Permission(_)), "{error}");
        assert!(
            VaultState::status(Some(path))
                .expect("status")
                .database_exists
        );
    }

    #[test]
    fn interrupted_conversion_keeps_the_original_vault_usable() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("legacy");
        let outcome = VaultState::create_plaintext(Some(path.clone()), true).expect("plaintext");
        let mut state = outcome.state.expect("open");
        state
            .create_memory(memory_input("Survives an interrupted conversion", &[]))
            .expect("memory");
        drop(state);

        // Simulate the artifacts of a crash halfway through a migration: a
        // valid pending envelope and a partial encrypted copy.
        let keys = tempfile::tempdir().expect("key dir");
        let master = VaultSecret::from_bytes([4u8; 32]);
        Vault::create_with_master(keys.path(), &master, "explicit").expect("envelope source");
        let envelope = VaultKeyEnvelope::load(keys.path()).expect("envelope");
        envelope.save_pending(&path).expect("pending envelope");
        fs::write(path.join("khemnora.db.encrypted-tmp"), b"partial").expect("partial copy");

        let (outcome, status) = VaultState::recover(Some(path.clone())).expect("recover");
        assert_eq!(outcome, CoreVaultRecovery::RetiredPendingEnvelope);
        assert!(!status.pending_envelope);
        assert!(status.database_exists);

        let reopened = VaultState::open(Some(path)).expect("original still opens");
        assert_eq!(reopened.stats().expect("stats").memories_total, 1);
    }

    #[test]
    fn status_flags_an_encrypted_database_without_its_envelope() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("vault");
        let master = VaultSecret::from_bytes([7u8; 32]);
        VaultState::create_encrypted(Some(path.clone()), Some(&master)).expect("create");
        fs::remove_file(VaultKeyEnvelope::path(&path)).expect("remove envelope");

        let status = VaultState::status(Some(path)).expect("status");
        assert_eq!(status.state, VaultLifecycleState::NeedsRecovery);
        assert!(status.database_encrypted);
        assert!(!status.key_envelope);
        assert!(status.detail.is_some());
    }

    #[test]
    fn credential_keys_are_validated_before_use() {
        assert!(parse_credential_key("not-a-key").is_err());
        assert!(parse_credential_key(&"z".repeat(64)).is_err());
        assert!(parse_credential_key(&"a".repeat(63)).is_err());
        let grouped = "00112233-44556677-8899AABB-CCDDEEFF-00112233-44556677-8899AABB-CCDDEEFF";
        let key = parse_credential_key(grouped).expect("grouped key");
        assert_eq!(key.to_hex().len(), 64);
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

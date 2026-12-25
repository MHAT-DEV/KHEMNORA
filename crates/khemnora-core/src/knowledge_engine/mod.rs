//! Dedicated high-performance read-only knowledge engine.
//!
//! The engine owns a storage root separate from the primary user vault. Every
//! published snapshot is immutable, hash-addressed in its manifest and opened
//! with SQLite read-only flags plus `PRAGMA query_only`. Repository scripts are
//! never executed and repository text is always treated as untrusted data.

pub mod ast;
pub mod brain;
pub mod embedding_provider;
pub mod evaluation;
pub mod git;
pub mod indexer;
pub mod search;
pub mod storage;
pub mod types;

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::config::Config;
use crate::error::{KhemnoraError, Result};
use crate::knowledge_engine::embedding_provider::{
    EmbeddingProviderConfig, EmbeddingProviderInfo, KnowledgeEmbeddingProvider,
};
use crate::knowledge_engine::git::{
    checkout_repository, clone_repository, default_remote_commit, fetch_repository, head_revision,
    resolve_commit, run_git, validate_origin, validate_reference, GitLimits,
};
use crate::knowledge_engine::indexer::{
    build_snapshot, make_pack_metadata, BuildOutcome, IndexLimits,
};
use crate::knowledge_engine::search::{
    cache_scope, cache_status, execute_search, probe_read_only, read_document, shared_cache,
};
use crate::knowledge_engine::storage::{
    check_active_snapshot_identity, ensure_layout, list_manifests, manifest_path, read_manifest,
    remove_snapshot, sha256_file, snapshot_dir, source_id_for, source_workspace, verify_snapshot,
    write_manifest,
};
use crate::knowledge_engine::types::{
    EngineStatus, KnowledgeHit, KnowledgePackView, KnowledgeSearchQuery, KnowledgeSearchResult,
    PackMetadata, PinRequest, Provenance, RecoverySummary, SourceKind, SourceManifest,
    SourceOperation, SourceRequest, SourceStatusView, VerificationReport,
    EXTRACTION_SCHEMA_VERSION, KNOWLEDGE_SCHEMA_VERSION, MAX_RETAINED_SNAPSHOTS,
};

/// What an update should resolve.
#[derive(Debug, Clone)]
enum RefreshTarget {
    RemoteDefault,
    Pin(String),
    LocalHead,
}

/// Owns the knowledge engine storage root, limits, extraction mode and
/// embedding provider. Query results are cached in the process-wide bounded
/// shared cache, keyed by root scope and index generation.
#[derive(Debug, Clone)]
pub struct KnowledgeEngine {
    root: PathBuf,
    limits: IndexLimits,
    git_timeout: Duration,
    provider: KnowledgeEmbeddingProvider,
    ast_enabled: bool,
}

impl KnowledgeEngine {
    /// Create an engine rooted at an explicit directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            limits: IndexLimits::default(),
            git_timeout: Duration::from_secs(120),
            provider: KnowledgeEmbeddingProvider::hashed(256),
            ast_enabled: true,
        }
    }

    /// Create an engine using the vault's conventional knowledge directory and
    /// the `KHEMNORA_KNOWLEDGE_EMBEDDING_*` environment configuration.
    pub fn for_config(config: &Config) -> Self {
        Self::new(config.knowledge_dir()).with_embedding_config_from_env()
    }

    /// Create an engine under a vault directory using the environment provider
    /// configuration.
    pub fn for_vault(vault_dir: impl Into<PathBuf>) -> Self {
        let vault_dir = vault_dir.into();
        Self::new(vault_dir.join(crate::knowledge_engine::types::KNOWLEDGE_ENGINE_DIR))
            .with_embedding_config_from_env()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn with_limits(mut self, limits: IndexLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_git_timeout(mut self, timeout: Duration) -> Self {
        self.git_timeout = timeout;
        self
    }

    /// Configure the embedding provider. Existing snapshots whose embedding
    /// identity differs must be rebuilt before semantic search.
    pub fn with_embedding_config(mut self, config: EmbeddingProviderConfig) -> Self {
        self.provider = KnowledgeEmbeddingProvider::new(config);
        self
    }

    /// Configure the embedding provider from `KHEMNORA_KNOWLEDGE_EMBEDDING_*`
    /// environment variables.
    pub fn with_embedding_config_from_env(self) -> Self {
        self.with_embedding_config(EmbeddingProviderConfig::from_env())
    }

    /// Enable or disable Tree-sitter extraction. Disabling AST extraction is
    /// intended for baseline evaluation and lexical fallback testing.
    pub fn with_ast_extraction(mut self, enabled: bool) -> Self {
        self.ast_enabled = enabled;
        self
    }

    /// Current embedding provider status without forcing a lazy model load.
    pub fn embedding_provider_info(&self) -> EmbeddingProviderInfo {
        self.provider.info()
    }

    fn git_limits(&self) -> GitLimits {
        GitLimits {
            timeout: self.git_timeout,
            ..GitLimits::default()
        }
    }

    pub fn ensure_layout(&self) -> Result<()> {
        ensure_layout(&self.root)
    }

    fn clear_cache(&self) {
        if let Ok(mut cache) = shared_cache().lock() {
            cache.clear_scope(&cache_scope(&self.root));
        }
    }

    fn lock_file(&self, create_root: bool) -> Result<Option<File>> {
        if create_root {
            ensure_layout(&self.root)?;
        } else if !self.root.is_dir() {
            return Ok(None);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.root.join(".engine.lock"))?;
        Ok(Some(file))
    }

    /// Exclusive advisory lock for every manifest/snapshot mutation.
    fn mutation_lock(&self) -> Result<EngineLock> {
        let file = self.lock_file(true)?.ok_or_else(|| {
            KhemnoraError::Invalid("knowledge engine lock unavailable".to_string())
        })?;
        file.lock()?;
        Ok(EngineLock { _file: Some(file) })
    }

    /// Shared advisory lock held for the duration of reads so a concurrently
    /// retired snapshot is never removed under an open query.
    fn read_lock(&self) -> Result<EngineLock> {
        let file = self.lock_file(false)?;
        if let Some(file) = &file {
            file.lock_shared()?;
        }
        Ok(EngineLock { _file: file })
    }

    // -------------------------------------------------------------- sources

    /// Register, clone and index a repository as a new read-only knowledge source.
    pub fn add_source(&self, request: SourceRequest) -> Result<SourceManifest> {
        let origin = validate_origin(&request.origin)?;
        if origin.kind == SourceKind::LocalGit {
            // Confirm this is actually a Git repository before cloning.
            let probe = fs::canonicalize(&origin.normalized)?;
            let work = self
                .root
                .join("staging")
                .join(format!("probe-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&work)?;
            let _guard = StagingGuard(work.clone());
            let probe_args = vec!["rev-parse".to_string(), "--git-dir".to_string()];
            run_git(&probe_args, Some(&probe), &work, self.git_limits()).map_err(|error| {
                KhemnoraError::Invalid(format!(
                    "local path `{}` is not a readable Git repository: {error}",
                    origin.normalized
                ))
            })?;
            let _ = fs::remove_dir_all(&work);
        }
        let _lock = self.mutation_lock()?;
        let source_id = source_id_for(&origin.normalized);
        let manifest_file = manifest_path(&self.root, &source_id)?;
        if manifest_file.exists() {
            return Err(KhemnoraError::Conflict(format!(
                "knowledge source `{source_id}` is already registered"
            )));
        }
        let name = validate_display_text(
            request.name.as_deref().unwrap_or(&origin.display_name),
            "source name",
            120,
            false,
        )?;
        validate_pack_request(request.pack.as_ref())?;

        let job = self
            .root
            .join("staging")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&job)?;
        let guard = StagingGuard(job.clone());
        let staged_repo = job.join("repo");
        let git_log = job.join("git");
        clone_repository(
            &origin.normalized,
            &staged_repo,
            &git_log,
            self.git_limits(),
        )?;

        let mut tracking_ref = None;
        let mut pinned_revision = None;
        let revision = if let Some(reference) = request.reference.as_deref() {
            let label = validate_reference(reference)?;
            let resolved = resolve_commit(&staged_repo, &label, &git_log, self.git_limits())?;
            checkout_repository(&staged_repo, &resolved, &git_log, self.git_limits())?;
            tracking_ref = Some(label);
            pinned_revision = Some(resolved.clone());
            resolved
        } else {
            head_revision(&staged_repo, &git_log, self.git_limits())?
        };

        let now = crate::now_rfc3339();
        let generation = 1u64;
        let placeholder_pack = PackMetadata {
            pack_id: format!("pack_{}", source_id.trim_start_matches("src_")),
            name: name.clone(),
            description: String::new(),
            category: "general".to_string(),
            pack_type: "code".to_string(),
            supported_languages: Vec::new(),
            supported_formats: Vec::new(),
            extraction_schema_version: EXTRACTION_SCHEMA_VERSION,
            content_fingerprint: String::new(),
            license: None,
            provenance: Provenance {
                source_id: source_id.clone(),
                source_name: name.clone(),
                origin: origin.normalized.clone(),
                revision: revision.clone(),
                generation,
                path: ".".to_string(),
                content_hash: String::new(),
                license: None,
                index_revision: format!("{source_id}:{generation}"),
                trust: "external_untrusted".to_string(),
            },
        };
        let mut manifest = SourceManifest {
            schema_version: 1,
            source_id: source_id.clone(),
            name: name.clone(),
            origin: origin.normalized.clone(),
            kind: origin.kind,
            tracking_ref,
            pinned_revision,
            enabled: true,
            created_at: now.clone(),
            updated_at: now.clone(),
            last_checked_at: Some(now),
            last_error: None,
            license: None,
            next_generation: generation + 1,
            active_generation: Some(generation),
            previous_generation: None,
            snapshots: Vec::new(),
            last_stats: None,
            skipped: Vec::new(),
            pack: placeholder_pack,
        };

        let built = build_snapshot(
            &self.root,
            &manifest,
            &revision,
            &staged_repo,
            generation,
            None,
            &self.limits,
            &self.provider,
            self.ast_enabled,
            false,
        );
        let outcome = match built {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = remove_snapshot(&self.root, &source_id, generation);
                return Err(error);
            }
        };
        manifest.snapshots = vec![outcome.summary.clone()];
        if let Err(error) = self.validate_built_snapshot(&manifest, generation) {
            let _ = remove_snapshot(&self.root, &source_id, generation);
            return Err(error);
        }
        self.finish_manifest_from_outcome(&mut manifest, &outcome, request.pack.as_ref(), None);
        manifest.license = outcome.license.clone();
        manifest.last_stats = Some(outcome.stats.clone());
        manifest.skipped = outcome.skipped.clone();

        let final_source_parent = self.root.join("sources").join(&source_id);
        fs::create_dir_all(&final_source_parent)?;
        let final_repo = source_workspace(&self.root, &source_id)?;
        if let Err(error) = fs::rename(&staged_repo, &final_repo) {
            let _ = remove_snapshot(&self.root, &source_id, generation);
            return Err(error.into());
        }
        if let Err(error) = write_manifest(&self.root, &manifest) {
            let _ = fs::remove_dir_all(&final_source_parent);
            let _ = remove_snapshot(&self.root, &source_id, generation);
            return Err(error);
        }
        drop(guard);
        self.clear_cache();
        Ok(manifest)
    }

    fn validate_built_snapshot(&self, manifest: &SourceManifest, generation: u64) -> Result<()> {
        let report = verify_snapshot(&self.root, manifest, generation);
        if report.ok {
            Ok(())
        } else {
            Err(KhemnoraError::Invalid(format!(
                "knowledge snapshot validation failed: {}",
                report.message
            )))
        }
    }

    fn finish_manifest_from_outcome(
        &self,
        manifest: &mut SourceManifest,
        outcome: &BuildOutcome,
        request: Option<&crate::knowledge_engine::types::PackRequest>,
        existing: Option<&PackMetadata>,
    ) {
        let hint = outcome.pack_hint.as_ref();
        let mut pack = make_pack_metadata(manifest, outcome, request);
        if let Some(existing) = existing {
            if request.and_then(|req| req.name.as_ref()).is_none()
                && hint.and_then(|hint| hint.name.as_ref()).is_none()
            {
                pack.name = existing.name.clone();
            }
            if request.and_then(|req| req.description.as_ref()).is_none()
                && hint.and_then(|hint| hint.description.as_ref()).is_none()
            {
                pack.description = existing.description.clone();
            }
            if request.and_then(|req| req.category.as_ref()).is_none()
                && hint.and_then(|hint| hint.category.as_ref()).is_none()
            {
                pack.category = existing.category.clone();
            }
        }
        manifest.pack = pack;
    }

    pub fn list_sources(&self) -> Result<Vec<SourceManifest>> {
        let _read = self.read_lock()?;
        list_manifests(&self.root)
    }

    pub fn get_source(&self, source_id: &str) -> Result<SourceManifest> {
        let _read = self.read_lock()?;
        read_manifest(&self.root, source_id)
    }

    pub fn source_status(&self, source_id: Option<&str>) -> Result<Vec<SourceStatusView>> {
        let _read = self.read_lock()?;
        let manifests = match source_id {
            Some(id) => vec![read_manifest(&self.root, id)?],
            None => list_manifests(&self.root)?,
        };
        Ok(manifests
            .into_iter()
            .map(|manifest| self.status_view(manifest))
            .collect())
    }

    fn status_view(&self, manifest: SourceManifest) -> SourceStatusView {
        let generation = manifest.active_generation;
        let summary = manifest.active_snapshot().cloned();
        let snapshot_present = summary
            .as_ref()
            .and_then(|summary| {
                snapshot_dir(&self.root, &manifest.source_id, summary.generation).ok()
            })
            .map(|dir| dir.join("knowledge.db").is_file())
            .unwrap_or(false);
        let (integrity_ok, detail) = match generation {
            Some(generation) => {
                let report = verify_snapshot(&self.root, &manifest, generation);
                (report.ok, report.message)
            }
            None => (false, "no active snapshot".to_string()),
        };
        let read_only = summary
            .as_ref()
            .and_then(|summary| {
                storage::snapshot_db_path(&self.root, &manifest.source_id, summary.generation).ok()
            })
            .filter(|path| path.is_file())
            .map(|path| probe_read_only(&path).unwrap_or(false))
            .unwrap_or(true);
        SourceStatusView {
            revision: summary.as_ref().map(|summary| summary.revision.clone()),
            generation,
            snapshot_present,
            integrity_ok,
            read_only,
            snapshot_count: manifest.snapshots.len(),
            can_rollback: manifest.previous_snapshot().is_some(),
            detail,
            source: manifest,
        }
    }

    pub fn verify_source(&self, source_id: &str) -> Result<VerificationReport> {
        let _read = self.read_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        let Some(generation) = manifest.active_generation else {
            return Ok(VerificationReport {
                source_id: manifest.source_id,
                ok: false,
                generation: None,
                expected_sha256: None,
                actual_sha256: None,
                schema_version: None,
                revision: None,
                expected_revision: None,
                message: "source has no active snapshot".to_string(),
            });
        };
        Ok(verify_snapshot(&self.root, &manifest, generation))
    }

    pub fn verify_all(&self) -> Result<Vec<VerificationReport>> {
        let _read = self.read_lock()?;
        let mut reports = Vec::new();
        for manifest in list_manifests(&self.root)? {
            if let Some(generation) = manifest.active_generation {
                reports.push(verify_snapshot(&self.root, &manifest, generation));
            } else {
                reports.push(VerificationReport {
                    source_id: manifest.source_id,
                    ok: false,
                    generation: None,
                    expected_sha256: None,
                    actual_sha256: None,
                    schema_version: None,
                    revision: None,
                    expected_revision: None,
                    message: "source has no active snapshot".to_string(),
                });
            }
        }
        Ok(reports)
    }

    /// Fetch and update an enabled/disabled source while preserving the active
    /// snapshot if any step fails.
    pub fn update_source(&self, source_id: &str) -> Result<SourceOperation> {
        let _lock = self.mutation_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        self.refresh_source(manifest, RefreshTarget::RemoteDefault, None)
    }

    /// Pin a source to a branch, tag or commit and reindex that revision.
    pub fn pin_source(&self, source_id: &str, request: PinRequest) -> Result<SourceOperation> {
        let _lock = self.mutation_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        let reference = validate_reference(&request.reference)?;
        self.refresh_source(manifest, RefreshTarget::Pin(reference), None)
    }

    /// Rebuild the active source from the current managed workspace without
    /// fetching remote changes. Incremental copying is disabled so corrupt or
    /// uncertain indexes can be recovered from repository files.
    pub fn rebuild_source(&self, source_id: &str) -> Result<SourceOperation> {
        let _lock = self.mutation_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        self.refresh_source(manifest, RefreshTarget::LocalHead, None)
    }

    fn refresh_source(
        &self,
        mut manifest: SourceManifest,
        target: RefreshTarget,
        request: Option<crate::knowledge_engine::types::PackRequest>,
    ) -> Result<SourceOperation> {
        let original_manifest = manifest.clone();
        let source_id = manifest.source_id.clone();
        let repo = source_workspace(&self.root, &source_id)?;
        let job = self
            .root
            .join("staging")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&job)?;
        let _guard = StagingGuard(job.clone());
        let git_log = job.join("git");

        let result = (|| -> Result<SourceOperation> {
            if !repo.is_dir() {
                return Err(KhemnoraError::NotFound(format!(
                    "managed Git workspace for `{source_id}` is missing; remove and re-add the source"
                )));
            }
            let revision = match &target {
                RefreshTarget::RemoteDefault => {
                    fetch_repository(&repo, &git_log, self.git_limits())?;
                    if let Some(pinned) = manifest.pinned_revision.as_deref() {
                        checkout_repository(&repo, pinned, &git_log, self.git_limits())?;
                    } else {
                        let remote = default_remote_commit(&repo, &git_log, self.git_limits())?;
                        checkout_repository(&repo, &remote, &git_log, self.git_limits())?;
                    }
                    head_revision(&repo, &git_log, self.git_limits())?
                }
                RefreshTarget::Pin(reference) => {
                    fetch_repository(&repo, &git_log, self.git_limits())?;
                    let resolved = resolve_commit(&repo, reference, &git_log, self.git_limits())?;
                    checkout_repository(&repo, &resolved, &git_log, self.git_limits())?;
                    resolved
                }
                RefreshTarget::LocalHead => head_revision(&repo, &git_log, self.git_limits())?,
            };
            let now = crate::now_rfc3339();
            let active_revision = manifest
                .active_snapshot()
                .map(|summary| summary.revision.clone());
            let is_rebuild = matches!(target, RefreshTarget::LocalHead);
            if !is_rebuild
                && active_revision.as_deref() == Some(revision.as_str())
                && manifest.last_error.is_none()
            {
                manifest.last_checked_at = Some(now.clone());
                manifest.updated_at = now;
                write_manifest(&self.root, &manifest)?;
                return Ok(SourceOperation {
                    source: manifest,
                    changed: false,
                    stats: None,
                });
            }
            let generation = manifest
                .next_generation
                .max(
                    manifest
                        .snapshots
                        .iter()
                        .map(|snapshot| snapshot.generation)
                        .max()
                        .unwrap_or(0)
                        + 1,
                )
                .max(1);
            let previous_generation = manifest.active_generation;
            let outcome = build_snapshot(
                &self.root,
                &manifest,
                &revision,
                &repo,
                generation,
                previous_generation,
                &self.limits,
                &self.provider,
                self.ast_enabled,
                !is_rebuild,
            )?;
            let mut candidate = manifest.clone();
            candidate.snapshots.push(outcome.summary.clone());
            candidate.active_generation = Some(generation);
            if let Err(error) = self.validate_built_snapshot(&candidate, generation) {
                let _ = remove_snapshot(&self.root, &source_id, generation);
                return Err(error);
            }
            let existing_pack = manifest.pack.clone();
            self.finish_manifest_from_outcome(
                &mut candidate,
                &outcome,
                request.as_ref(),
                Some(&existing_pack),
            );
            candidate.previous_generation = previous_generation;
            candidate.next_generation = generation + 1;
            candidate.updated_at = now.clone();
            candidate.last_checked_at = Some(now);
            candidate.last_error = None;
            candidate.license = outcome.license.clone();
            candidate.last_stats = Some(outcome.stats.clone());
            candidate.skipped = outcome.skipped.clone();
            match target {
                RefreshTarget::Pin(reference) => {
                    candidate.tracking_ref = Some(reference.clone());
                    candidate.pinned_revision = Some(revision.clone());
                }
                RefreshTarget::RemoteDefault => {}
                RefreshTarget::LocalHead => {}
            }
            let retired = trim_snapshot_history(&mut candidate);
            write_manifest(&self.root, &candidate)?;
            for retired_generation in retired {
                let _ = remove_snapshot(&self.root, &source_id, retired_generation);
            }
            self.clear_cache();
            Ok(SourceOperation {
                source: candidate,
                changed: true,
                stats: Some(outcome.stats.clone()),
            })
        })();

        if let Err(error) = &result {
            // The active snapshot pointer, history and revision are untouched.
            let mut failed = original_manifest;
            failed.last_error = Some(safe_error_text(error));
            failed.last_checked_at = Some(crate::now_rfc3339());
            failed.updated_at = crate::now_rfc3339();
            let _ = write_manifest(&self.root, &failed);
        }
        result
    }

    /// Switch back to the previous validated snapshot generation.
    pub fn rollback_source(&self, source_id: &str) -> Result<SourceOperation> {
        let _lock = self.mutation_lock()?;
        let mut manifest = read_manifest(&self.root, source_id)?;
        let current = manifest.active_generation;
        let Some(previous) = manifest.previous_generation else {
            return Err(KhemnoraError::NotFound(format!(
                "knowledge source `{source_id}` has no previous snapshot to roll back to"
            )));
        };
        let report = verify_snapshot(&self.root, &manifest, previous);
        if !report.ok {
            manifest.last_error = Some(format!(
                "rollback snapshot failed verification: {}",
                report.message
            ));
            manifest.updated_at = crate::now_rfc3339();
            write_manifest(&self.root, &manifest)?;
            return Err(KhemnoraError::Invalid(format!(
                "previous snapshot for `{source_id}` failed verification: {}",
                report.message
            )));
        }
        manifest.active_generation = Some(previous);
        manifest.previous_generation = current;
        manifest.updated_at = crate::now_rfc3339();
        manifest.last_error = None;
        write_manifest(&self.root, &manifest)?;
        self.clear_cache();
        Ok(SourceOperation {
            source: manifest,
            changed: true,
            stats: None,
        })
    }

    pub fn set_source_enabled(&self, source_id: &str, enabled: bool) -> Result<SourceManifest> {
        let _lock = self.mutation_lock()?;
        let mut manifest = read_manifest(&self.root, source_id)?;
        if manifest.enabled != enabled {
            manifest.enabled = enabled;
            manifest.updated_at = crate::now_rfc3339();
            write_manifest(&self.root, &manifest)?;
            self.clear_cache();
        }
        Ok(manifest)
    }

    /// Remove one source, its snapshots and its managed Git workspace only.
    /// Nothing outside `knowledge-engine/{sources,snapshots,manifests}` is touched.
    pub fn remove_source(&self, source_id: &str) -> Result<SourceManifest> {
        let _lock = self.mutation_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        let root_canonical = fs::canonicalize(&self.root)?;
        // Unregister first so concurrent readers stop resolving the manifests.
        let manifest_file = manifest_path(&self.root, source_id)?;
        if manifest_file.exists() {
            fs::remove_file(&manifest_file)?;
        }
        let targets = [
            self.root.join("snapshots").join(&manifest.source_id),
            self.root.join("sources").join(&manifest.source_id),
        ];
        for target in targets {
            if !target.exists() {
                continue;
            }
            let canonical = fs::canonicalize(&target)?;
            let snapshots_root = root_canonical.join("snapshots");
            let sources_root = root_canonical.join("sources");
            if !canonical.starts_with(&snapshots_root) && !canonical.starts_with(&sources_root) {
                return Err(KhemnoraError::Permission(
                    "refusing to remove a path outside the knowledge engine storage".to_string(),
                ));
            }
            fs::remove_dir_all(&canonical)?;
        }
        self.clear_cache();
        Ok(manifest)
    }

    // ---------------------------------------------------------------- packs

    pub fn list_packs(&self) -> Result<Vec<KnowledgePackView>> {
        let _read = self.read_lock()?;
        let mut packs = Vec::new();
        for manifest in list_manifests(&self.root)? {
            let integrity_ok = manifest
                .active_generation
                .map(|generation| verify_snapshot(&self.root, &manifest, generation).ok)
                .unwrap_or(false);
            let view = KnowledgePackView {
                source_id: manifest.source_id.clone(),
                installed: true,
                enabled: manifest.enabled,
                integrity_ok,
                active_revision: manifest
                    .active_snapshot()
                    .map(|summary| summary.revision.clone()),
                generation: manifest.active_generation,
                pack: manifest.pack.clone(),
            };
            packs.push(view);
        }
        Ok(packs)
    }

    pub fn get_pack(&self, source_id: &str) -> Result<KnowledgePackView> {
        let _read = self.read_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        let integrity_ok = manifest
            .active_generation
            .map(|generation| verify_snapshot(&self.root, &manifest, generation).ok)
            .unwrap_or(false);
        Ok(KnowledgePackView {
            source_id: manifest.source_id.clone(),
            installed: true,
            enabled: manifest.enabled,
            integrity_ok,
            active_revision: manifest
                .active_snapshot()
                .map(|summary| summary.revision.clone()),
            generation: manifest.active_generation,
            pack: manifest.pack,
        })
    }

    // ------------------------------------------------------------- retrieval

    pub fn search(&self, query: &KnowledgeSearchQuery) -> Result<KnowledgeSearchResult> {
        let _read = self.read_lock()?;
        let manifests = list_manifests(&self.root)?;
        execute_search(&self.root, manifests, query, &self.provider)
    }

    pub fn symbol(
        &self,
        source_id: Option<&str>,
        symbol: &str,
        limit: usize,
    ) -> Result<Vec<KnowledgeHit>> {
        let query = KnowledgeSearchQuery {
            exact_symbol: Some(symbol.to_string()),
            source_id: source_id.map(str::to_string),
            mode: crate::knowledge_engine::types::KnowledgeSearchMode::Lexical,
            limit,
            ..KnowledgeSearchQuery::default()
        };
        Ok(self.search(&query)?.hits)
    }

    pub fn read_document(
        &self,
        source_id: &str,
        path: &str,
    ) -> Result<crate::knowledge_engine::types::DocumentView> {
        let _read = self.read_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        read_document(&self.root, &manifest, path)
    }

    /// Run a read-only SQLite enforcement probe against the active snapshot.
    pub fn probe_read_only(&self, source_id: &str) -> Result<bool> {
        let _read = self.read_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        let (summary, db_path) = check_active_snapshot_identity(&self.root, &manifest)?;
        let _ = summary;
        probe_read_only(&db_path)
    }

    // ---------------------------------------------------------- status/recovery

    pub fn status(&self) -> Result<EngineStatus> {
        let _read = self.read_lock()?;
        let manifests = list_manifests(&self.root)?;
        let cache = cache_status();
        let mut status = EngineStatus {
            root: self.root.to_string_lossy().into_owned(),
            read_only_engine: true,
            read_only_enforced: true,
            schema_version: KNOWLEDGE_SCHEMA_VERSION,
            extraction_schema_version: EXTRACTION_SCHEMA_VERSION,
            source_count: manifests.len(),
            enabled_sources: 0,
            snapshot_count: 0,
            document_count: 0,
            symbol_count: 0,
            chunk_count: 0,
            design_token_count: 0,
            cache_entries: cache.entries,
            active_snapshots: Vec::new(),
            extraction_strategy: if self.ast_enabled {
                crate::knowledge_engine::indexer::EXTRACTION_STRATEGY_AST.to_string()
            } else {
                crate::knowledge_engine::indexer::EXTRACTION_STRATEGY_LEXICAL.to_string()
            },
            parser_registry_version: crate::knowledge_engine::ast::PARSER_REGISTRY_VERSION
                .to_string(),
            supported_parsers: crate::knowledge_engine::ast::supported_languages()
                .iter()
                .map(|language| language.to_string())
                .collect(),
            embedding_provider: Some(self.provider.info()),
            cache,
        };
        for manifest in manifests {
            if manifest.enabled {
                status.enabled_sources += 1;
            }
            status.snapshot_count += manifest.snapshots.len();
            if let Some(summary) = manifest.active_snapshot() {
                status.document_count += summary.document_count;
                status.symbol_count += summary.symbol_count;
                status.chunk_count += summary.chunk_count;
                status.design_token_count += summary.design_token_count;
                status.active_snapshots.push(format!(
                    "{}@{}:{}",
                    manifest.source_id, summary.generation, summary.revision
                ));
                if let Ok(path) =
                    storage::snapshot_db_path(&self.root, &manifest.source_id, summary.generation)
                {
                    if path.is_file() && !probe_read_only(&path).unwrap_or(false) {
                        status.read_only_enforced = false;
                    }
                }
            }
        }
        Ok(status)
    }

    /// Recover from interrupted staging/publication without touching valid
    /// snapshots or primary vault data.
    pub fn recover(&self) -> Result<RecoverySummary> {
        let _lock = self.mutation_lock()?;
        let mut summary = RecoverySummary::default();
        let staging = self.root.join("staging");
        if staging.is_dir() {
            for entry in fs::read_dir(&staging)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    fs::remove_dir_all(entry.path())?;
                    summary.staging_directories_removed += 1;
                }
            }
        }
        let snapshots_root = self.root.join("snapshots");
        let mut manifests = Vec::new();
        if snapshots_root.is_dir() {
            for source_entry in fs::read_dir(&snapshots_root)? {
                let source_entry = source_entry?;
                if !source_entry.file_type()?.is_dir() {
                    continue;
                }
                let source_id = source_entry.file_name().to_string_lossy().into_owned();
                let manifest = read_manifest(&self.root, &source_id).ok();
                for generation_entry in fs::read_dir(source_entry.path())? {
                    let generation_entry = generation_entry?;
                    if !generation_entry.file_type()?.is_dir() {
                        continue;
                    }
                    let generation = generation_entry
                        .file_name()
                        .to_string_lossy()
                        .parse::<u64>()
                        .unwrap_or(u64::MAX);
                    let referenced = manifest
                        .as_ref()
                        .map(|manifest| {
                            manifest
                                .snapshots
                                .iter()
                                .any(|snapshot| snapshot.generation == generation)
                        })
                        .unwrap_or(false);
                    if !referenced {
                        fs::remove_dir_all(generation_entry.path())?;
                        summary.orphan_snapshots_removed += 1;
                    }
                }
            }
        }
        for manifest in list_manifests(&self.root)? {
            let active_ok = manifest
                .active_generation
                .map(|generation| verify_snapshot(&self.root, &manifest, generation))
                .map(|report| report.ok)
                .unwrap_or(false);
            if active_ok {
                manifests.push(manifest);
                continue;
            }
            let previous_ok = manifest
                .previous_generation
                .map(|generation| verify_snapshot(&self.root, &manifest, generation))
                .map(|report| report.ok)
                .unwrap_or(false);
            if previous_ok {
                let mut recovered = manifest.clone();
                recovered.active_generation = manifest.previous_generation;
                recovered.previous_generation = None;
                recovered.last_error = Some(
                    "recovered: active snapshot failed verification; switched to previous snapshot"
                        .to_string(),
                );
                recovered.updated_at = crate::now_rfc3339();
                write_manifest(&self.root, &recovered)?;
                summary.sources_recovered.push(manifest.source_id);
                manifests.push(recovered);
            } else {
                summary.sources_failed.push(manifest.source_id.clone());
                manifests.push(manifest);
            }
        }
        for manifest in manifests {
            let active_ok = manifest
                .active_generation
                .map(|generation| verify_snapshot(&self.root, &manifest, generation))
                .map(|report| report.ok)
                .unwrap_or(false);
            if !active_ok {
                summary.sources_failed.push(manifest.source_id);
            }
        }
        summary.sources_failed.sort();
        summary.sources_failed.dedup();
        self.clear_cache();
        Ok(summary)
    }

    /// Internal helper used by tests: hash a published database.
    pub fn snapshot_hash(&self, source_id: &str) -> Result<Option<String>> {
        let _read = self.read_lock()?;
        let manifest = read_manifest(&self.root, source_id)?;
        let Some(generation) = manifest.active_generation else {
            return Ok(None);
        };
        let path = storage::snapshot_db_path(&self.root, source_id, generation)?;
        Ok(Some(sha256_file(&path)?.0))
    }
}

struct EngineLock {
    _file: Option<File>,
}

struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn trim_snapshot_history(manifest: &mut SourceManifest) -> Vec<u64> {
    let mut retired = Vec::new();
    manifest
        .snapshots
        .sort_by_key(|snapshot| snapshot.generation);
    manifest
        .snapshots
        .dedup_by_key(|snapshot| snapshot.generation);
    while manifest.snapshots.len() > MAX_RETAINED_SNAPSHOTS {
        let keep_active = manifest.active_generation;
        let keep_previous = manifest.previous_generation;
        let Some(position) = manifest.snapshots.iter().position(|snapshot| {
            Some(snapshot.generation) != keep_active && Some(snapshot.generation) != keep_previous
        }) else {
            break;
        };
        let removed = manifest.snapshots.remove(position);
        retired.push(removed.generation);
    }
    retired
}

fn safe_error_text(error: &KhemnoraError) -> String {
    let text = crate::knowledge_engine::git::sanitize_git_output(&error.to_string());
    if text.len() > 600 {
        let mut end = 600;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &text[..end])
    } else {
        text
    }
}

fn validate_display_text(
    value: &str,
    label: &str,
    max_len: usize,
    allow_empty: bool,
) -> Result<String> {
    let value = value.trim();
    if value.is_empty() && !allow_empty {
        return Err(KhemnoraError::Invalid(format!("{label} must not be empty")));
    }
    if value.len() > max_len || value.chars().any(char::is_control) {
        return Err(KhemnoraError::Invalid(format!(
            "{label} is too long or contains control characters"
        )));
    }
    Ok(value.to_string())
}

fn validate_pack_request(
    request: Option<&crate::knowledge_engine::types::PackRequest>,
) -> Result<()> {
    let Some(request) = request else {
        return Ok(());
    };
    if let Some(name) = request.name.as_deref() {
        validate_display_text(name, "pack name", 120, false)?;
    }
    if let Some(description) = request.description.as_deref() {
        validate_display_text(description, "pack description", 600, true)?;
    }
    if let Some(category) = request.category.as_deref() {
        validate_display_text(category, "pack category", 60, false)?;
    }
    Ok(())
}

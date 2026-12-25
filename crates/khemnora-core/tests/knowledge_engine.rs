//! End-to-end tests for the read-only knowledge engine using isolated local
//! Git repositories and temporary engine roots. Existing user data is never
//! touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use khemnora_core::{
    BrainRetrievalRequest, IndexLimits, KnowledgeEngine, KnowledgeSearchMode, KnowledgeSearchQuery,
    SourceRequest,
};

struct Repo {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp repo");
        let path = dir.path().to_path_buf();
        git(&path, &["init", "-q"]);
        git(&path, &["config", "user.email", "test@example.invalid"]);
        git(&path, &["config", "user.name", "Test"]);
        Self { _dir: dir, path }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, contents).expect("write fixture");
    }

    fn commit(&self, message: &str) -> String {
        git(&self.path, &["add", "-A"]);
        git(&self.path, &["commit", "-q", "-m", message]);
        git(&self.path, &["rev-parse", "HEAD"])
    }

    fn path_string(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "core.hooksPath=", "-c", "protocol.file.allow=always"])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn seeded_repo() -> Repo {
    let repo = Repo::new();
    repo.write(
        "src/lib.rs",
        "pub struct RetrievalCache {\n    entries: usize,\n}\n\npub fn hybrid_search(query: &str) -> usize {\n    query.len()\n}\n\nfn internal_helper() {}\n",
    );
    repo.write(
        "design/tokens.css",
        ":root {\n  --color-accent: #ff5500;\n  --space-unit: 8px;\n  --font-display: \"Inter\", sans-serif;\n  --radius-card: 12px;\n}\n@media (min-width: 768px) {\n  .card { gap: 16px; }\n}\n",
    );
    repo.write(
        "design/tokens.json",
        "{\n  \"color\": { \"primary\": \"#123456\", \"surface\": \"#ffffff\" },\n  \"spacing\": { \"large\": 24 },\n  \"font\": { \"body\": \"Inter\" }\n}\n",
    );
    repo.write(
        "docs/guide.md",
        "# Knowledge Engine Guide\n\nRead-only snapshots preserve provenance for every retrieved document.\n",
    );
    repo.write("LICENSE", "MIT License\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\n");
    repo.write(".env", "API_KEY=super-secret-value-1234567890\n");
    repo.write(
        "config/credentials.json",
        "{\"token\": \"ghp_abcdefghijklmnopqrstuvwxyz0123456789\"}\n",
    );
    repo.write(
        "assets/icon.png",
        "\u{89}PNG\r\n\u{1a}\n\u{0}\u{0}\u{0}\rIHDR",
    );
    repo.commit("initial fixture");
    repo
}

fn engine() -> (tempfile::TempDir, KnowledgeEngine, Repo) {
    let repo = seeded_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine = KnowledgeEngine::new(root.path().join("knowledge-engine"));
    (root, engine, repo)
}

fn register(repo: &Repo, engine: &KnowledgeEngine) -> khemnora_core::SourceManifest {
    engine
        .add_source(SourceRequest {
            origin: repo.path_string(),
            name: Some("Fixture Repository".to_string()),
            reference: None,
            pack: None,
        })
        .expect("add source")
}

#[test]
fn add_index_verify_and_read_only_enforcement() {
    let (_root, engine, repo) = engine();
    let manifest = register(&repo, &engine);
    assert_eq!(manifest.active_generation, Some(1));
    assert!(manifest.enabled);
    assert_eq!(manifest.pack.license.as_deref(), Some("MIT"));
    assert!(manifest.pack.provenance.trust == "external_untrusted");

    let status = engine.status().expect("status");
    assert!(status.read_only_engine);
    assert!(status.read_only_enforced);
    assert_eq!(status.source_count, 1);
    assert_eq!(
        status.document_count, 4,
        "sensitive files, binary image and unsupported LICENSE are excluded"
    );
    assert!(status.symbol_count > 0);
    assert!(status.design_token_count > 0);

    let view = engine
        .source_status(Some(&manifest.source_id))
        .expect("source status");
    assert_eq!(view.len(), 1);
    assert!(view[0].integrity_ok);
    assert!(view[0].snapshot_present);
    assert!(view[0].read_only);
    assert!(engine.probe_read_only(&manifest.source_id).expect("probe"));

    let verification = engine.verify_source(&manifest.source_id).expect("verify");
    assert!(verification.ok, "{}", verification.message);

    // Excluded files cannot be read or searched.
    let skipped: Vec<_> = manifest
        .skipped
        .iter()
        .map(|item| item.path.as_str())
        .collect();
    assert!(skipped.contains(&".env"));
    assert!(skipped.contains(&"config/credentials.json"));
    assert!(skipped.contains(&"assets/icon.png"));
    assert!(engine.read_document(&manifest.source_id, ".env").is_err());
    assert!(engine
        .read_document(&manifest.source_id, "../README.md")
        .is_err());
    assert!(engine
        .read_document(&manifest.source_id, "src/lib.rs")
        .is_ok());
}

#[test]
fn hybrid_symbol_design_and_cache_search_with_provenance() {
    let (_root, engine, repo) = engine();
    let manifest = register(&repo, &engine);

    let lexical = engine
        .search(&KnowledgeSearchQuery {
            text: Some("read-only snapshots provenance".to_string()),
            mode: KnowledgeSearchMode::Lexical,
            ..KnowledgeSearchQuery::default()
        })
        .expect("lexical");
    assert!(!lexical.hits.is_empty());
    let top = &lexical.hits[0];
    assert_eq!(top.provenance.path, "docs/guide.md");
    assert_eq!(top.provenance.source_id, manifest.source_id);
    assert_eq!(
        top.provenance.revision,
        manifest.active_snapshot().unwrap().revision
    );
    assert!(top.read_only);
    assert!(top.untrusted_content);
    assert!(top.channels.iter().any(|channel| channel == "lexical"));
    assert!(!top.provenance.content_hash.is_empty());

    let hybrid = engine
        .search(&KnowledgeSearchQuery {
            text: Some("hybrid search retrieval cache".to_string()),
            mode: KnowledgeSearchMode::Hybrid,
            ..KnowledgeSearchQuery::default()
        })
        .expect("hybrid");
    assert!(!hybrid.hits.is_empty());
    assert!(!hybrid.cache_hit);
    let cached = engine
        .search(&KnowledgeSearchQuery {
            text: Some("hybrid search retrieval cache".to_string()),
            mode: KnowledgeSearchMode::Hybrid,
            ..KnowledgeSearchQuery::default()
        })
        .expect("cached");
    assert!(cached.cache_hit);
    assert_eq!(cached.cache_key, hybrid.cache_key);

    let symbol = engine
        .symbol(Some(&manifest.source_id), "hybrid_search", 10)
        .expect("symbol");
    assert!(symbol.iter().any(|hit| hit.provenance.path == "src/lib.rs"));
    let hit = symbol
        .iter()
        .find(|hit| hit.provenance.path == "src/lib.rs")
        .unwrap();
    assert!(hit
        .symbols
        .iter()
        .any(|symbol| symbol.name == "hybrid_search" && symbol.exported));
    assert_eq!(hit.exact_symbol.as_deref(), Some("hybrid_search"));
    assert!(hit.channels.iter().any(|channel| channel == "exact_symbol"));

    let design = engine
        .search(&KnowledgeSearchQuery {
            text: Some("accent color radius".to_string()),
            category: Some(khemnora_core::KnowledgeCategory::Design),
            mode: KnowledgeSearchMode::Hybrid,
            ..KnowledgeSearchQuery::default()
        })
        .expect("design");
    assert!(!design.hits.is_empty());
    let tokens: Vec<_> = design
        .hits
        .iter()
        .flat_map(|hit| hit.design_tokens.iter())
        .collect();
    assert!(tokens.iter().any(|token| token.name == "--color-accent"));
    assert!(tokens.iter().any(|token| token.value == "#ff5500"));
    assert!(tokens.iter().any(|token| token.kind == "breakpoint"));
    let json_design = engine
        .search(&KnowledgeSearchQuery {
            text: Some("primary surface".to_string()),
            language: Some("json".to_string()),
            mode: KnowledgeSearchMode::Lexical,
            ..KnowledgeSearchQuery::default()
        })
        .expect("json design");
    assert!(!json_design.hits.is_empty());
    assert!(json_design.hits[0]
        .design_tokens
        .iter()
        .any(|token| token.kind == "color"));

    let none = engine
        .search(&KnowledgeSearchQuery::default())
        .expect_err("empty query rejected");
    assert!(none.to_string().contains("requires"));
}

#[test]
fn update_rollback_and_failed_pin_preserve_active_snapshot() {
    let (_root, engine, repo) = engine();
    let manifest = register(&repo, &engine);
    assert_eq!(manifest.active_generation, Some(1));
    let first = manifest.active_snapshot().unwrap().clone();

    repo.write(
        "src/new_feature.rs",
        "pub fn incremental_feature() -> bool {\n    true\n}\n",
    );
    let second_revision = repo.commit("add feature");
    let updated = engine.update_source(&manifest.source_id).expect("update");
    assert!(updated.changed);
    assert_eq!(updated.source.active_generation, Some(2));
    assert_eq!(updated.source.previous_generation, Some(1));
    let stats = updated.stats.as_ref().unwrap();
    assert!(stats.incremental);
    assert_eq!(stats.added_files, 1);
    assert_eq!(stats.unchanged_files, 4);
    assert_eq!(
        updated.source.active_snapshot().unwrap().revision,
        second_revision
    );

    let unchanged = engine
        .update_source(&manifest.source_id)
        .expect("no-op update");
    assert!(!unchanged.changed);
    assert_eq!(unchanged.source.active_generation, Some(2));

    // A failing pin records the error but keeps generation 2 active.
    let failed = engine
        .pin_source(
            &manifest.source_id,
            khemnora_core::PinRequest {
                reference: "does-not-exist-ref".to_string(),
            },
        )
        .expect_err("invalid pin fails");
    assert!(!failed.to_string().is_empty());
    let after_failure = engine.get_source(&manifest.source_id).expect("manifest");
    assert_eq!(after_failure.active_generation, Some(2));
    assert!(after_failure.last_error.is_some());
    assert!(engine.verify_source(&manifest.source_id).unwrap().ok);

    let rolled = engine
        .rollback_source(&manifest.source_id)
        .expect("rollback");
    assert_eq!(rolled.source.active_generation, Some(1));
    assert_eq!(
        rolled.source.active_snapshot().unwrap().db_sha256,
        first.db_sha256
    );
    let old_docs = engine
        .search(&KnowledgeSearchQuery {
            exact_symbol: Some("incremental_feature".to_string()),
            mode: KnowledgeSearchMode::Lexical,
            ..KnowledgeSearchQuery::default()
        })
        .expect("old search");
    assert!(old_docs.hits.is_empty());

    let rebuilt = engine.rebuild_source(&manifest.source_id).expect("rebuild");
    assert!(rebuilt.changed);
    assert_eq!(rebuilt.source.active_generation, Some(3));
    assert_eq!(
        rebuilt.source.active_snapshot().unwrap().revision,
        git(&repo.path, &["rev-parse", "HEAD"])
    );
}

#[test]
fn pin_rebuild_enable_disable_and_recovery() {
    let (_root, engine, repo) = engine();
    let manifest = register(&repo, &engine);
    let first_revision = manifest.active_snapshot().unwrap().revision.clone();
    repo.write(
        "docs/changed.md",
        "# Changed\n\nNew documentation content.\n",
    );
    let second_revision = repo.commit("docs change");
    engine.update_source(&manifest.source_id).expect("update");
    assert_eq!(
        engine
            .get_source(&manifest.source_id)
            .unwrap()
            .active_snapshot()
            .unwrap()
            .revision,
        second_revision
    );

    let pinned = engine
        .pin_source(
            &manifest.source_id,
            khemnora_core::PinRequest {
                reference: first_revision.clone(),
            },
        )
        .expect("pin old commit");
    assert_eq!(
        pinned.source.pinned_revision.as_deref(),
        Some(first_revision.as_str())
    );
    assert_eq!(
        pinned.source.active_snapshot().unwrap().revision,
        first_revision
    );
    assert_eq!(
        pinned.source.tracking_ref.as_deref(),
        Some(first_revision.as_str())
    );

    let disabled = engine
        .set_source_enabled(&manifest.source_id, false)
        .expect("disable");
    assert!(!disabled.enabled);
    let disabled_search = engine.search(&KnowledgeSearchQuery {
        text: Some("knowledge".to_string()),
        ..KnowledgeSearchQuery::default()
    });
    // Disabled source is skipped; no candidates is not an error.
    assert!(disabled_search.unwrap().hits.is_empty());
    let explicit = engine.search(&KnowledgeSearchQuery {
        text: Some("knowledge".to_string()),
        source_id: Some(manifest.source_id.clone()),
        ..KnowledgeSearchQuery::default()
    });
    assert!(explicit.is_err());
    engine
        .set_source_enabled(&manifest.source_id, true)
        .expect("enable");

    // Recovery removes stale staging directories and orphan snapshot dirs.
    let staging = engine.root().join("staging").join("interrupted");
    fs::create_dir_all(&staging).unwrap();
    let orphan = engine
        .root()
        .join("snapshots")
        .join(&manifest.source_id)
        .join("999");
    fs::create_dir_all(&orphan).unwrap();
    let recovered = engine.recover().expect("recover");
    assert_eq!(recovered.staging_directories_removed, 1);
    assert!(recovered.orphan_snapshots_removed >= 1);
    assert!(!staging.exists());
    assert!(!orphan.exists());
    assert!(engine.verify_source(&manifest.source_id).unwrap().ok);
}

#[test]
fn security_limits_and_origin_validation() {
    let (_root, engine, repo) = engine();
    // Unsupported remote schemes, embedded credentials and unsafe refs.
    for origin in [
        "http://example.invalid/repo.git",
        "https://user:secret@example.invalid/repo.git",
        "file:///etc/passwd",
        "ext::sh -c id",
    ] {
        let result = engine.add_source(SourceRequest {
            origin: origin.to_string(),
            ..SourceRequest::default()
        });
        assert!(result.is_err(), "origin should be rejected: {origin}");
    }
    let manifest = register(&repo, &engine);
    for reference in ["--upload-pack=evil", "HEAD:refs/heads/x", "a b", "bad\nref"] {
        let result = engine.pin_source(
            &manifest.source_id,
            khemnora_core::PinRequest {
                reference: reference.to_string(),
            },
        );
        assert!(result.is_err(), "reference should be rejected: {reference}");
    }

    // A small file-count ceiling fails cleanly without leaving a registered source.
    let limited_root = tempfile::tempdir().unwrap();
    let limited =
        KnowledgeEngine::new(limited_root.path().join("engine")).with_limits(IndexLimits {
            max_files: 1,
            ..IndexLimits::default()
        });
    let error = limited
        .add_source(SourceRequest {
            origin: repo.path_string(),
            ..SourceRequest::default()
        })
        .expect_err("file limit");
    assert!(error.to_string().contains("file"));
    assert!(limited.list_sources().unwrap().is_empty());

    // A non-repository directory is rejected.
    let plain = tempfile::tempdir().unwrap();
    let result = engine.add_source(SourceRequest {
        origin: plain.path().to_string_lossy().into_owned(),
        ..SourceRequest::default()
    });
    assert!(result.is_err());
}

#[test]
fn remove_source_only_touches_engine_storage() {
    let (_root, engine, repo) = engine();
    let manifest = register(&repo, &engine);
    let source_dir = engine.root().join("sources").join(&manifest.source_id);
    let snapshot_dir = engine
        .root()
        .join("snapshots")
        .join(&manifest.source_id)
        .join("000001");
    let manifest_file = engine
        .root()
        .join("manifests")
        .join(format!("{}.json", manifest.source_id));
    assert!(source_dir.is_dir());
    assert!(snapshot_dir.is_dir());
    assert!(manifest_file.is_file());
    engine.remove_source(&manifest.source_id).expect("remove");
    assert!(!source_dir.exists());
    assert!(!snapshot_dir.exists());
    assert!(!manifest_file.exists());
    assert!(engine.list_sources().unwrap().is_empty());
    // Managed fixture repo is untouched.
    assert!(repo.path.join("src/lib.rs").is_file());
}

#[test]
fn combined_brain_retrieval_separates_channels_and_never_promotes() {
    use khemnora_core::embedding::HashingEmbedder;
    use khemnora_core::{MemoryKind, NewMemory, Store};

    let (_root, engine, repo) = engine();
    register(&repo, &engine);
    let db_dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&db_dir.path().join("vault.db")).unwrap();
    store.migrate().unwrap();
    let memory = store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "Hybrid retrieval combines lexical and vector signals.",
            ),
            "test",
        )
        .unwrap();
    let embedder = HashingEmbedder::new(256);
    store.reindex(&embedder).unwrap();

    let request = BrainRetrievalRequest::new("hybrid retrieval vector", 5);
    let result = engine.combined_search(&store, &embedder, &request).unwrap();
    assert!(!result.memories.is_empty());
    assert!(!result.knowledge.hits.is_empty());
    assert!(result.knowledge.read_only);
    assert!(!result.automatic_promotion);
    assert!(result.memory_count >= 1);
    assert!(result.knowledge_count >= 1);
    assert!(result.combined.iter().any(|item| {
        item.kind == khemnora_core::EvidenceKind::UserMemory
            && item.memory.as_ref().map(|hit| hit.memory.id.as_str()) == Some(memory.id.as_str())
            && !item.untrusted_external
            && !item.read_only
    }));
    assert!(result.combined.iter().any(|item| {
        item.kind == khemnora_core::EvidenceKind::ExternalKnowledge
            && item.knowledge.is_some()
            && item.untrusted_external
            && item.read_only
    }));

    // Retrieval did not create memories.
    assert_eq!(store.stats().unwrap().memories_total, 1);

    // Promotion is explicit and retains untrusted provenance.
    let hit = result.knowledge.hits[0].clone();
    let promoted = khemnora_core::promote_knowledge_hit(&mut store, &hit, "test", None).unwrap();
    assert!(promoted.tags.iter().any(|tag| tag == "external-knowledge"));
    assert!(promoted.tags.iter().any(|tag| tag.starts_with("source:")));
    assert_eq!(promoted.metadata["origin"], "external_knowledge");
    assert_eq!(promoted.metadata["source_untrusted"], true);
    assert_eq!(promoted.metadata["read_only_snapshot"], true);
}

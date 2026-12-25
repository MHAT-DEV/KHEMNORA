//! v0.5.1 development tests: AST code intelligence, pluggable embeddings,
//! shared query cache and retrieval-quality evaluation.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use khemnora_core::{
    compare_engines, evaluate_dataset, EmbeddingProviderConfig, KnowledgeCategory, KnowledgeEngine,
    KnowledgeEvaluationCase, KnowledgeEvaluationDataset, KnowledgeSearchMode, KnowledgeSearchQuery,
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

    fn remove(&self, relative: &str) {
        fs::remove_file(self.path.join(relative)).expect("remove fixture");
    }

    fn rename(&self, from: &str, to: &str) {
        let target = self.path.join(to);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::rename(self.path.join(from), target).expect("rename fixture");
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

fn git(cwd: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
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

fn multi_language_repo() -> Repo {
    let repo = Repo::new();
    repo.write(
        "src/lib.rs",
        "pub struct Engine {\n    limit: usize,\n}\n\nimpl Engine {\n    pub fn search(&self, query: &str) -> usize {\n        query.len()\n    }\n}\n\npub const MAX_LIMIT: usize = 64;\n",
    );
    repo.write(
        "src/use_engine.rs",
        "use crate::Engine;\n\npub fn run() -> usize {\n    Engine { limit: 1 }.search(\"abc\")\n}\n",
    );
    repo.write(
        "web/search.ts",
        "import { readFile } from \"node:fs\";\nexport interface SearchResult { path: string }\nexport function hybridSearch(query: string) {\n  return readFile(query);\n}\nexport class Cache {\n  get(key: string) { return key; }\n}\n",
    );
    repo.write(
        "tools/worker.py",
        "import os\n\nclass Worker:\n    def run(self, task):\n        return helper(task)\n\ndef helper(x):\n    return x\n",
    );
    repo.write("legacy/main.go", "package main\n\nfunc LegacySearch() {}\n");
    repo.write(
        "docs/architecture.md",
        "# Knowledge Engine Architecture\n\nRead-only snapshots preserve provenance and generation metadata.\n",
    );
    repo.write(
        "design/tokens.json",
        "{\n  \"color\": { \"accent\": \"#ff5500\" },\n  \"spacing\": { \"large\": 24 }\n}\n",
    );
    repo.commit("multi-language fixture");
    repo
}

#[test]
fn ast_extracts_accurate_symbols_references_imports_and_metadata() {
    let repo = multi_language_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine = KnowledgeEngine::new(root.path().join("knowledge-engine"));
    let manifest = register(&repo, &engine);

    let status = engine.status().expect("status");
    assert_eq!(
        status.extraction_strategy,
        "tree-sitter-ast-with-lexical-fallback"
    );
    assert_eq!(status.parser_registry_version, "tree-sitter-registry-v1");
    assert!(status.supported_parsers.iter().any(|item| item == "rust"));
    assert!(status.supported_parsers.iter().any(|item| item == "python"));
    let provider = status.embedding_provider.expect("provider status");
    assert_eq!(provider.provider, "hashed");
    assert!(!provider.learned);
    assert!(provider.is_fallback());

    let rust = engine
        .read_document(&manifest.source_id, "src/lib.rs")
        .expect("read rust");
    let engine_symbol = rust
        .symbols
        .iter()
        .find(|symbol| symbol.name == "Engine")
        .expect("Engine symbol");
    assert_eq!(engine_symbol.kind, "struct");
    assert_eq!(engine_symbol.line, 1);
    assert_eq!(engine_symbol.end_line, 3);
    assert_eq!(engine_symbol.start_column, 0);
    assert_eq!(engine_symbol.parser, "tree-sitter-rust");
    assert_eq!(engine_symbol.extraction, "ast");
    assert!(engine_symbol.exported);
    let search = rust
        .symbols
        .iter()
        .find(|symbol| symbol.name == "search")
        .expect("search method");
    assert_eq!(search.kind, "method");
    assert_eq!(search.parent.as_deref(), Some("Engine"));
    assert_eq!(search.line, 6);
    assert_eq!(search.start_column, 4);
    assert!(search.end_column > search.start_column);
    assert!(rust
        .references
        .iter()
        .any(|r| r.name == "len" && r.kind == "call"));
    let use_engine = engine
        .read_document(&manifest.source_id, "src/use_engine.rs")
        .expect("read imports");
    assert!(use_engine
        .imports
        .iter()
        .any(|import| import.kind == "import" && import.module.contains("crate::Engine")));

    let ts = engine
        .read_document(&manifest.source_id, "web/search.ts")
        .expect("read ts");
    assert!(ts.symbols.iter().any(|symbol| {
        symbol.name == "SearchResult"
            && symbol.kind == "interface"
            && symbol.exported
            && symbol.parser == "tree-sitter-typescript"
    }));
    assert!(ts.symbols.iter().any(|symbol| {
        symbol.name == "get" && symbol.kind == "method" && symbol.parent.as_deref() == Some("Cache")
    }));
    assert!(ts.imports.iter().any(|import| import.kind == "import"));
    assert!(ts
        .references
        .iter()
        .any(|reference| reference.name == "readFile"));

    let py = engine
        .read_document(&manifest.source_id, "tools/worker.py")
        .expect("read python");
    assert!(py.symbols.iter().any(|symbol| {
        symbol.name == "run"
            && symbol.kind == "method"
            && symbol.parent.as_deref() == Some("Worker")
            && symbol.parser == "tree-sitter-python"
    }));

    // Unsupported code languages keep a controlled lexical fallback.
    let go = engine
        .read_document(&manifest.source_id, "legacy/main.go")
        .expect("read go");
    assert!(!go.symbols.is_empty());
    assert!(go
        .symbols
        .iter()
        .all(|symbol| symbol.extraction == "lexical_fallback"));
    assert!(go.symbols.iter().all(|symbol| symbol.parser == "lexical"));

    // Documentation and design files use lexical extraction by design.
    let docs = engine
        .read_document(&manifest.source_id, "docs/architecture.md")
        .expect("read docs");
    assert!(docs
        .symbols
        .iter()
        .any(|symbol| symbol.name.contains("Knowledge Engine")));

    // Exact symbol lookup returns the AST provenance and contextual parent.
    let hits = engine
        .search(&KnowledgeSearchQuery {
            exact_symbol: Some("search".to_string()),
            mode: KnowledgeSearchMode::Lexical,
            limit: 5,
            ..KnowledgeSearchQuery::default()
        })
        .expect("exact symbol search");
    let hit = hits
        .hits
        .iter()
        .find(|hit| hit.provenance.path == "src/lib.rs")
        .expect("rust symbol hit");
    assert_eq!(hit.exact_symbol.as_deref(), Some("search"));
    assert!(hit.symbols.iter().any(|symbol| {
        symbol.parent.as_deref() == Some("Engine") && symbol.parser == "tree-sitter-rust"
    }));
}

#[test]
fn incremental_update_rename_delete_syntax_errors_and_unsupported_fallback() {
    let repo = multi_language_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine = KnowledgeEngine::new(root.path().join("knowledge-engine"));
    let manifest = register(&repo, &engine);
    let first = engine
        .source_status(Some(&manifest.source_id))
        .expect("status")[0]
        .clone();
    let first_summary = first
        .source
        .active_snapshot()
        .expect("active snapshot")
        .clone();
    assert!(first_summary.extraction_strategy.contains("tree-sitter"));
    let first_stats = first.source.last_stats.clone().expect("stats");
    assert!(first_stats.ast_files >= 4);
    assert!(first_stats.lexical_fallback_files >= 1);
    assert!(first_stats.reference_count > 0);
    assert!(first_stats.import_count > 0);

    // Modify one file (including a partial syntax error), rename another, delete one.
    repo.write(
        "src/lib.rs",
        "pub struct Engine {\n    limit: usize,\n}\n\nimpl Engine {\n    pub fn search(&self, query: &str) -> usize {\n        query.len()\n    }\n}\n\npub fn incremental_symbol() -> usize { 7 }\npub fn broken_partial( {\n",
    );
    repo.rename("legacy/main.go", "legacy/renamed.go");
    repo.remove("docs/architecture.md");
    repo.commit("incremental edit");
    let operation = engine.update_source(&manifest.source_id).expect("update");
    assert!(
        operation
            .source
            .active_snapshot()
            .expect("snapshot")
            .generation
            > first_summary.generation
    );
    let stats = operation.stats.expect("stats");
    assert!(stats.incremental);
    assert_eq!(stats.modified_files, 1);
    assert_eq!(stats.added_files, 1);
    assert_eq!(stats.deleted_files, 2);
    assert!(stats.unchanged_files > 0);
    assert!(stats.syntax_error_files >= 1);

    let updated = engine
        .read_document(&manifest.source_id, "src/lib.rs")
        .expect("read updated");
    assert!(updated
        .symbols
        .iter()
        .any(|symbol| symbol.name == "incremental_symbol" && symbol.extraction == "ast"));
    assert!(updated
        .symbols
        .iter()
        .any(|symbol| symbol.name == "Engine" && symbol.line == 1));
    assert!(engine
        .read_document(&manifest.source_id, "docs/architecture.md")
        .is_err());
    let renamed = engine
        .read_document(&manifest.source_id, "legacy/renamed.go")
        .expect("renamed go file");
    assert!(renamed
        .symbols
        .iter()
        .all(|symbol| symbol.extraction == "lexical_fallback"));
    assert!(engine
        .read_document(&manifest.source_id, "legacy/main.go")
        .is_err());

    // A stale incremental snapshot is never mixed with a different provider.
    let mock_root = tempfile::tempdir().expect("mock engine root");
    let mock_engine = KnowledgeEngine::new(mock_root.path().join("knowledge-engine"))
        .with_embedding_config(EmbeddingProviderConfig {
            provider: "mock_learned".to_string(),
            dimensions: Some(64),
            ..EmbeddingProviderConfig::default()
        });
    let mock_manifest = register(&repo, &mock_engine);
    let mock_status = mock_engine.status().expect("mock status");
    assert!(
        mock_status
            .embedding_provider
            .as_ref()
            .expect("provider")
            .learned
    );
    let hits = mock_engine
        .search(&KnowledgeSearchQuery::text("incremental_symbol"))
        .expect("mock search");
    assert!(!hits.hits.is_empty());
    let mock_first = mock_engine
        .source_status(Some(&mock_manifest.source_id))
        .expect("status")[0]
        .clone();
    assert_eq!(
        mock_first
            .source
            .active_snapshot()
            .expect("snapshot")
            .embedding_provider,
        "mock_learned"
    );
}

#[test]
fn embedding_provider_mismatch_requires_rebuild_and_missing_model_falls_back() {
    let repo = multi_language_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine_root = root.path().join("knowledge-engine");
    let mock_engine =
        KnowledgeEngine::new(&engine_root).with_embedding_config(EmbeddingProviderConfig {
            provider: "mock_learned".to_string(),
            dimensions: Some(64),
            ..EmbeddingProviderConfig::default()
        });
    let manifest = register(&repo, &mock_engine);
    let mock_hits = mock_engine
        .search(&KnowledgeSearchQuery::text("knowledge engine provenance"))
        .expect("semantic mock search");
    assert!(!mock_hits.hits.is_empty());
    assert_eq!(mock_hits.cache_key.len(), 64);

    // A different provider identity must not silently compare vectors.
    let hashed_engine = KnowledgeEngine::new(&engine_root);
    let error = hashed_engine
        .search(&KnowledgeSearchQuery::text("knowledge engine provenance"))
        .expect_err("embedding mismatch must fail semantic search");
    assert!(error.to_string().contains("embedding identity"));
    // Lexical-only retrieval remains available without comparing vectors.
    let lexical = hashed_engine
        .search(&KnowledgeSearchQuery {
            text: Some("provenance".to_string()),
            mode: KnowledgeSearchMode::Lexical,
            ..KnowledgeSearchQuery::default()
        })
        .expect("lexical search");
    assert!(!lexical.hits.is_empty());

    // Rebuilding under the new provider produces a compatible generation.
    hashed_engine
        .rebuild_source(&manifest.source_id)
        .expect("rebuild under hashed provider");
    let hashed_hits = hashed_engine
        .search(&KnowledgeSearchQuery::text("knowledge engine provenance"))
        .expect("hashed semantic search");
    assert!(!hashed_hits.hits.is_empty());
    let provider = hashed_engine
        .status()
        .expect("status")
        .embedding_provider
        .unwrap();
    assert_eq!(provider.provider, "hashed");
    assert_eq!(provider.dimensions, 256);

    // Missing local model degrades to the explicitly labelled hashed fallback.
    let missing_root = tempfile::tempdir().expect("missing model root");
    let missing_engine = KnowledgeEngine::new(missing_root.path().join("knowledge-engine"))
        .with_embedding_config(EmbeddingProviderConfig {
            provider: "local_model".to_string(),
            model_path: Some(PathBuf::from("missing-model.gguf")),
            dimensions: Some(64),
            ..EmbeddingProviderConfig::default()
        });
    let missing_manifest = register(&repo, &missing_engine);
    let info = missing_engine
        .status()
        .expect("missing status")
        .embedding_provider
        .expect("provider");
    assert!(!info.learned);
    assert_eq!(info.status, "fallback_model_missing");
    assert!(info.fallback_reason.unwrap().contains("not found"));
    assert!(!missing_engine
        .search(&KnowledgeSearchQuery::text("incremental_symbol"))
        .expect("fallback search")
        .hits
        .is_empty());
    assert!(missing_engine
        .read_document(&missing_manifest.source_id, "src/lib.rs")
        .is_ok());
}

#[test]
fn shared_cache_is_cross_instance_bounded_and_invalidates_on_update_and_recovery() {
    let repo = multi_language_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine_root = root.path().join("knowledge-engine");
    let engine_a = KnowledgeEngine::new(&engine_root);
    let manifest = register(&repo, &engine_a);
    let query = KnowledgeSearchQuery {
        text: Some("read-only provenance snapshots".to_string()),
        mode: KnowledgeSearchMode::Lexical,
        limit: 5,
        ..KnowledgeSearchQuery::default()
    };
    let cold = engine_a.search(&query).expect("cold search");
    assert!(!cold.cache_hit);

    // A second engine instance on the same root shares the cache.
    let engine_b = KnowledgeEngine::new(&engine_root);
    let warm = engine_b.search(&query).expect("warm search");
    assert!(warm.cache_hit);
    assert_eq!(cold.cache_key, warm.cache_key);
    assert_eq!(cold.hits.len(), warm.hits.len());

    let status = engine_b.status().expect("status");
    assert!(status.cache.shared);
    assert!(status.cache.limit > 0);
    assert!(status.cache.entries <= status.cache.limit);
    assert!(status.cache.hits >= 1);

    // Updating the source invalidates the generation and returns fresh data.
    repo.write(
        "docs/architecture.md",
        "# Knowledge Engine Architecture\n\nUpdated generation preserves provenance after cache invalidation.\n",
    );
    repo.commit("update docs");
    engine_a.update_source(&manifest.source_id).expect("update");
    let refreshed = engine_b.search(&query).expect("search after update");
    assert!(!refreshed.cache_hit);
    assert!(refreshed
        .hits
        .iter()
        .any(|hit| hit.snippet.contains("Updated generation")
            || hit.provenance.path == "docs/architecture.md"));

    // Recovery clears the engine scope without corrupting other entries.
    let staging = engine_root.join("staging").join("interrupted-build");
    fs::create_dir_all(&staging).expect("staging");
    fs::write(staging.join("partial.db"), b"partial").expect("partial");
    let recovery = engine_b.recover().expect("recover");
    assert!(recovery.staging_directories_removed >= 1);
    let after_recovery = engine_a.search(&query).expect("search after recovery");
    assert!(!after_recovery.cache_hit);

    // A different engine root never shares results or keys.
    let other_root = tempfile::tempdir().expect("other root");
    let other_engine = KnowledgeEngine::new(other_root.path().join("knowledge-engine"));
    let other_manifest = register(&repo, &other_engine);
    let other = other_engine.search(&query).expect("other root search");
    assert!(!other.cache_hit);
    assert_ne!(cold.cache_key, other.cache_key);
    assert_eq!(other.hits[0].provenance.source_id, other_manifest.source_id);
}

#[test]
fn brain_memory_retrieval_curated_metrics_and_provenance() {
    use khemnora_core::embedding::HashingEmbedder;
    use khemnora_core::{BrainRetrievalRequest, MemoryKind, NewMemory, Store};

    let repo = multi_language_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine = KnowledgeEngine::new(root.path().join("knowledge-engine"));
    register(&repo, &engine);
    let db_dir = tempfile::tempdir().expect("store dir");
    let mut store = Store::open(&db_dir.path().join("vault.db")).expect("store");
    store.migrate().expect("migrate");
    let memories = [
        (
            MemoryKind::Semantic,
            "Hybrid retrieval combines lexical BM25 and dense vector signals.",
            "hybrid retrieval vector signals",
        ),
        (
            MemoryKind::Procedural,
            "Run cargo test for the knowledge engine workspace before release.",
            "cargo test knowledge engine workspace",
        ),
        (
            MemoryKind::Semantic,
            "Thai localization strings live in message files with English fallback.",
            "Thai localization strings message files",
        ),
    ];
    let mut created = Vec::new();
    for (kind, content, query) in memories {
        let memory = store
            .create_memory(&NewMemory::new(kind, content), "eval")
            .expect("memory");
        created.push((memory.id.clone(), query));
    }
    let embedder = HashingEmbedder::new(256);
    store.reindex(&embedder).expect("reindex");
    let total_before = store.stats().expect("stats").memories_total;

    let mut reciprocal_ranks = Vec::new();
    let mut hits_at_3 = 0usize;
    let mut provenance_ok = true;
    for (memory_id, query) in &created {
        let request = BrainRetrievalRequest::new(*query, 3);
        let result = engine
            .combined_search(&store, &embedder, &request)
            .expect("combined search");
        assert!(!result.automatic_promotion);
        assert!(result.knowledge_read_only);
        let rank = result
            .memories
            .iter()
            .position(|hit| hit.memory.id == *memory_id)
            .map(|index| index + 1);
        if let Some(rank) = rank {
            reciprocal_ranks.push(1.0 / rank as f64);
            if rank <= 3 {
                hits_at_3 += 1;
            }
        } else {
            reciprocal_ranks.push(0.0);
        }
        for hit in &result.knowledge.hits {
            if engine
                .read_document(&hit.provenance.source_id, &hit.provenance.path)
                .is_err()
            {
                provenance_ok = false;
            }
        }
        assert!(result
            .combined
            .iter()
            .any(|item| item.kind == khemnora_core::EvidenceKind::UserMemory));
        assert!(result
            .combined
            .iter()
            .any(|item| item.kind == khemnora_core::EvidenceKind::ExternalKnowledge));
    }
    let mrr = reciprocal_ranks.iter().sum::<f64>() / reciprocal_ranks.len() as f64;
    let recall_at_3 = hits_at_3 as f64 / created.len() as f64;
    assert_eq!(store.stats().expect("stats").memories_total, total_before);
    assert!(provenance_ok, "knowledge provenance re-verification");
    assert!(recall_at_3 >= 0.66, "brain recall@3 {recall_at_3}");
    assert!(mrr >= 0.5, "brain MRR {mrr}");
    println!(
        "{}",
        serde_json::json!({
            "dataset": "brain-memory-curated-3",
            "cases": created.len(),
            "recall_at_3": recall_at_3,
            "mrr": mrr,
            "provenance_accuracy": if provenance_ok { 1.0 } else { 0.0 },
            "automatic_promotion": false,
        })
    );
}

#[test]
fn cache_benchmark_prints_cold_warm_and_cross_instance_latency() {
    use std::time::Instant;
    let repo = multi_language_repo();
    let root = tempfile::tempdir().expect("engine root");
    let engine_root = root.path().join("knowledge-engine");
    let engine_a = KnowledgeEngine::new(&engine_root);
    register(&repo, &engine_a);
    let engine_b = KnowledgeEngine::new(&engine_root);
    let query = KnowledgeSearchQuery {
        text: Some("hybrid cache benchmark provenance generation".to_string()),
        mode: KnowledgeSearchMode::Lexical,
        limit: 5,
        ..KnowledgeSearchQuery::default()
    };
    let cold_started = Instant::now();
    let cold = engine_a.search(&query).expect("cold");
    let cold_ms = cold_started.elapsed().as_secs_f64() * 1000.0;
    assert!(!cold.cache_hit);

    let mut same_instance = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        let result = engine_a.search(&query).expect("warm same instance");
        same_instance.push(started.elapsed().as_secs_f64() * 1000.0);
        assert!(result.cache_hit);
    }
    let mut cross_instance = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        let result = engine_b.search(&query).expect("warm cross instance");
        cross_instance.push(started.elapsed().as_secs_f64() * 1000.0);
        assert!(result.cache_hit);
    }
    let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len().max(1) as f64;
    println!(
        "{}",
        serde_json::json!({
            "cold_ms": cold_ms,
            "warm_same_instance_mean_ms": mean(&same_instance),
            "warm_cross_instance_mean_ms": mean(&cross_instance),
            "warm_same_instance_hits": same_instance.len(),
            "warm_cross_instance_hits": cross_instance.len(),
            "shared_cache_limit": engine_a.status().expect("status").cache.limit,
        })
    );
}

fn evaluation_fixture() -> Repo {
    let repo = Repo::new();
    repo.write(
        "src/retrieval.rs",
        "pub struct HybridRetriever {\n    pub limit: usize,\n}\n\nimpl HybridRetriever {\n    pub fn rank(&self, query: &str) -> Vec<String> {\n        vec![query.to_string()]\n    }\n}\n\npub fn reciprocal_rank_fusion(scores: &[f64]) -> f64 {\n    scores.iter().sum()\n}\n",
    );
    repo.write(
        "src/cache.rs",
        "pub struct QueryCache {\n    entries: usize,\n}\n\nimpl QueryCache {\n    pub fn get(&self, key: &str) -> Option<String> {\n        Some(key.to_string())\n    }\n}\n",
    );
    repo.write(
        "web/ui.ts",
        "export function renderSearchPanel(query: string) {\n  return `<section>${query}</section>`;\n}\nexport class ThemeToggle {\n  toggle() { return true; }\n}\n",
    );
    repo.write(
        "tools/eval.py",
        "class RetrievalEvaluator:\n    def score(self, expected, actual):\n        return expected == actual\n\ndef normalize_query(text):\n    return text.lower()\n",
    );
    repo.write(
        "docs/architecture.md",
        "# Retrieval Architecture\n\nThe hybrid retriever fuses BM25 lexical results with dense semantic vectors using reciprocal rank fusion. Query results carry provenance and a generation-bound cache key.\n",
    );
    repo.write(
        "docs/design-system.md",
        "# Design System\n\nAccessible contrast tokens, spacing scale and keyboard navigation rules for the search panel.\n",
    );
    repo.write(
        "design/tokens.json",
        "{\n  \"color\": { \"accent\": \"#ff5500\", \"surface\": \"#ffffff\" },\n  \"spacing\": { \"large\": 24 }\n}\n",
    );
    repo.commit("evaluation fixture");
    repo
}

fn evaluation_dataset() -> KnowledgeEvaluationDataset {
    KnowledgeEvaluationDataset {
        name: "knowledge-engine-v051-curated".to_string(),
        cases: vec![
            KnowledgeEvaluationCase {
                id: "exact-symbol-rank".to_string(),
                query: KnowledgeSearchQuery {
                    exact_symbol: Some("rank".to_string()),
                    mode: KnowledgeSearchMode::Lexical,
                    ..KnowledgeSearchQuery::default()
                },
                expected_paths: vec!["src/retrieval.rs".to_string()],
                expected_symbols: vec!["rank".to_string()],
                negative: false,
                description: "Exact method lookup".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "exact-symbol-cache-get".to_string(),
                query: KnowledgeSearchQuery {
                    exact_symbol: Some("get".to_string()),
                    mode: KnowledgeSearchMode::Lexical,
                    ..KnowledgeSearchQuery::default()
                },
                expected_paths: vec!["src/cache.rs".to_string()],
                expected_symbols: vec!["get".to_string()],
                negative: false,
                description: "Exact method lookup in another module".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "code-structure-fusion".to_string(),
                query: KnowledgeSearchQuery::text("reciprocal rank fusion scores"),
                expected_paths: vec!["src/retrieval.rs".to_string()],
                expected_symbols: vec!["reciprocal_rank_fusion".to_string()],
                negative: false,
                description: "Code structure and symbol semantics".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "docs-architecture".to_string(),
                query: KnowledgeSearchQuery::text("hybrid retriever fuses BM25 with dense vectors"),
                expected_paths: vec!["docs/architecture.md".to_string()],
                expected_symbols: vec![],
                negative: false,
                description: "Documentation retrieval".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "design-pattern".to_string(),
                query: KnowledgeSearchQuery::text(
                    "accessible contrast spacing tokens search panel",
                ),
                expected_paths: vec!["docs/design-system.md".to_string()],
                expected_symbols: vec![],
                negative: false,
                description: "Design pattern retrieval".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "design-token-json".to_string(),
                query: KnowledgeSearchQuery {
                    text: Some("accent color token".to_string()),
                    category: Some(KnowledgeCategory::Design),
                    mode: KnowledgeSearchMode::Hybrid,
                    ..KnowledgeSearchQuery::default()
                },
                expected_paths: vec!["design/tokens.json".to_string()],
                expected_symbols: vec![],
                negative: false,
                description: "Design token retrieval".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "cross-file-cache".to_string(),
                query: KnowledgeSearchQuery::text("query results cache key provenance"),
                expected_paths: vec![
                    "docs/architecture.md".to_string(),
                    "src/cache.rs".to_string(),
                ],
                expected_symbols: vec![],
                negative: false,
                description: "Cross-file relationship".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "conceptual-semantic".to_string(),
                query: KnowledgeSearchQuery::text("combining keyword and vector ranking"),
                expected_paths: vec!["docs/architecture.md".to_string()],
                expected_symbols: vec![],
                negative: false,
                description: "Conceptual semantic search".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "typescript-ui".to_string(),
                query: KnowledgeSearchQuery::text("render search panel theme toggle"),
                expected_paths: vec!["web/ui.ts".to_string()],
                expected_symbols: vec!["renderSearchPanel".to_string()],
                negative: false,
                description: "TypeScript code retrieval".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "python-evaluator".to_string(),
                query: KnowledgeSearchQuery::text("retrieval evaluator score expected actual"),
                expected_paths: vec!["tools/eval.py".to_string()],
                expected_symbols: vec!["score".to_string()],
                negative: false,
                description: "Python code retrieval".to_string(),
            },
            KnowledgeEvaluationCase {
                id: "negative-nonsense".to_string(),
                query: KnowledgeSearchQuery::text("zzzz-unrelated-token-987654321"),
                expected_paths: vec![],
                expected_symbols: vec![],
                negative: true,
                description: "Negative query".to_string(),
            },
        ],
    }
}

#[test]
fn retrieval_quality_evaluation_reports_reproducible_metrics_and_comparisons() {
    let repo = evaluation_fixture();
    let dataset = evaluation_dataset();

    let baseline_root = tempfile::tempdir().expect("baseline root");
    let baseline = KnowledgeEngine::new(baseline_root.path().join("knowledge-engine"))
        .with_ast_extraction(false);
    register(&repo, &baseline);

    let ast_root = tempfile::tempdir().expect("ast root");
    let ast = KnowledgeEngine::new(ast_root.path().join("knowledge-engine"));
    register(&repo, &ast);

    let mock_root = tempfile::tempdir().expect("mock root");
    let mock = KnowledgeEngine::new(mock_root.path().join("knowledge-engine"))
        .with_embedding_config(EmbeddingProviderConfig {
            provider: "mock_learned".to_string(),
            dimensions: Some(64),
            ..EmbeddingProviderConfig::default()
        });
    register(&repo, &mock);

    let reports = compare_engines(
        &[
            ("lexical-baseline", &baseline),
            ("ast-hashed", &ast),
            ("ast-mock-learned", &mock),
        ],
        &dataset,
        5,
    )
    .expect("evaluate");
    assert_eq!(reports.len(), 3);
    for (label, report) in &reports {
        assert_eq!(report.case_count, dataset.cases.len());
        assert!(report.provenance_accuracy >= 0.99, "{label} provenance");
        assert!(report.duplicate_rate <= 0.01, "{label} duplicates");
        assert!(report.exact_symbol_accuracy >= 0.0, "{label} exact symbols");
        assert!(report.negative_accuracy >= 0.0);
        assert!(report.mean_latency_ms >= 0.0);
        assert!(report.ndcg_at_k >= 0.0 && report.ndcg_at_k <= 1.0);
    }
    let baseline_report = &reports[0].1;
    let ast_report = &reports[1].1;
    assert!(
        ast_report.exact_symbol_accuracy >= baseline_report.exact_symbol_accuracy,
        "AST exact symbol accuracy should not regress below lexical baseline"
    );
    assert!(
        ast_report.exact_symbol_accuracy >= 0.99,
        "AST exact symbol accuracy {:?}",
        ast_report.exact_symbol_accuracy
    );
    assert!(
        ast_report.recall_at_k > 0.4,
        "ast recall {:?}",
        ast_report.recall_at_k
    );
    assert!(ast_report.mrr > 0.4, "ast mrr {:?}", ast_report.mrr);

    // Same configuration and dataset are deterministic for quality metrics.
    let repeat = evaluate_dataset(&ast, &dataset, 5).expect("repeat");
    assert_eq!(repeat.precision_at_k, ast_report.precision_at_k);
    assert_eq!(repeat.recall_at_k, ast_report.recall_at_k);
    assert_eq!(repeat.mrr, ast_report.mrr);
    assert_eq!(repeat.ndcg_at_k, ast_report.ndcg_at_k);
    assert_eq!(
        repeat.exact_symbol_accuracy,
        ast_report.exact_symbol_accuracy
    );

    for (label, report) in &reports {
        println!("{} {}", label, report.summary_json());
        for case in &report.cases {
            if !case.passed || !case.missed_paths.is_empty() {
                println!(
                    "  case {} passed={} missed={:?} top={:?}",
                    case.id,
                    case.passed,
                    case.missed_paths,
                    case.top_hits
                        .iter()
                        .take(2)
                        .map(|hit| (&hit.path, hit.exact_symbol.as_deref()))
                        .collect::<Vec<_>>()
                );
            }
        }
    }
}

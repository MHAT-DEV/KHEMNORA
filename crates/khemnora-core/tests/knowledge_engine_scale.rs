//! Scale, concurrency and resilience tests for the v0.5.1 knowledge engine.
//! Uses synthetic repositories only; never touches user vault data.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use khemnora_core::{KnowledgeEngine, KnowledgeSearchMode, KnowledgeSearchQuery, SourceRequest};

struct Repo {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp repo");
        let path = dir.path().to_path_buf();
        git(&path, &["init", "-q"]);
        git(&path, &["config", "user.email", "scale@example.invalid"]);
        git(&path, &["config", "user.name", "Scale Test"]);
        Self { _dir: dir, path }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent");
        }
        fs::write(path, contents).expect("write");
    }

    fn commit(&self, message: &str) {
        git(&self.path, &["add", "-A"]);
        git(&self.path, &["commit", "-q", "-m", message]);
    }
}

fn git(cwd: &Path, args: &[&str]) {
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
}

fn build_synthetic_repo(file_count: usize) -> Repo {
    let repo = Repo::new();
    for index in 0..file_count {
        let depth = index % 6;
        let dirs = (0..depth)
            .map(|level| format!("layer{level}"))
            .collect::<Vec<_>>()
            .join("/");
        let prefix = if dirs.is_empty() {
            "src".to_string()
        } else {
            format!("src/{dirs}")
        };
        match index % 5 {
            0 => repo.write(
                &format!("{prefix}/module_{index}.rs"),
                &format!(
                    "pub struct Module{index} {{\n    value: usize,\n}}\n\nimpl Module{index} {{\n    pub fn compute_{index}(&self, input: &str) -> usize {{\n        input.len() + {index}\n    }}\n}}\n\npub fn helper_{index}() -> usize {{ {index} }}\n"
                ),
            ),
            1 => repo.write(
                &format!("{prefix}/component_{index}.ts"),
                &format!(
                    "import {{ readFile }} from \"node:fs\";\nexport interface Props{index} {{ id: string }}\nexport function render_{index}(id: string) {{\n  return readFile(id);\n}}\nexport class Store{index} {{\n  get_{index}(key: string) {{ return key; }}\n}}\n"
                ),
            ),
            2 => repo.write(
                &format!("{prefix}/worker_{index}.py"),
                &format!(
                    "import os\nclass Worker{index}:\n    def run_{index}(self, task):\n        return helper_{index}(task)\ndef helper_{index}(x):\n    return x\n"
                ),
            ),
            3 => repo.write(
                &format!("{prefix}/doc_{index}.md"),
                &format!(
                    "# Architecture Note {index}\n\nDocumentation for module {index}, provenance and generation {index}.\n"
                ),
            ),
            _ => repo.write(
                &format!("{prefix}/tokens_{index}.json"),
                &format!("{{\n  \"color\": {{ \"accent_{index}\": \"#ff5500\" }},\n  \"spacing\": {{ \"large\": 24 }}\n}}\n"),
            ),
        }
    }
    // Deep directory and a larger source file (still within default limits).
    repo.write(
        "deep/a/b/c/d/e/f/g/leaf.rs",
        "pub fn deep_leaf() -> usize { 42 }\n",
    );
    let mut large = String::from("// synthetic large file\n");
    for index in 0..1200 {
        large.push_str(&format!(
            "pub fn large_symbol_{index}(value: usize) -> usize {{ value + {index} }}\n"
        ));
    }
    repo.write("src/large.rs", &large);
    repo.commit("synthetic scale fixture");
    repo
}

#[test]
fn scale_incremental_concurrency_recovery_and_missing_source() {
    let repo = build_synthetic_repo(240);
    let root = tempfile::tempdir().expect("engine root");
    let engine_root = root.path().join("knowledge-engine");
    let engine = KnowledgeEngine::new(&engine_root);

    let initial_started = Instant::now();
    let manifest = engine
        .add_source(SourceRequest {
            origin: repo.path.to_string_lossy().into_owned(),
            name: Some("Synthetic Scale".to_string()),
            reference: None,
            pack: None,
        })
        .expect("add source");
    let initial_ms = initial_started.elapsed().as_secs_f64() * 1000.0;
    let status = engine.status().expect("status");
    assert!(status.document_count >= 240);
    assert!(status.symbol_count > 1000);
    assert!(status.read_only_enforced);
    assert!(engine.probe_read_only(&manifest.source_id).expect("probe"));

    let first = engine
        .source_status(Some(&manifest.source_id))
        .expect("status")[0]
        .clone();
    let first_summary = first.source.active_snapshot().expect("snapshot").clone();
    let db_path = engine_root
        .join("snapshots")
        .join(&manifest.source_id)
        .join(format!("{:06}", first_summary.generation))
        .join("knowledge.db");
    let initial_index_bytes = fs::metadata(&db_path).expect("index metadata").len();
    let first_stats = first.source.last_stats.clone().expect("stats");
    assert!(first_stats.ast_files > 0);
    assert!(first_stats.reference_count > 0);

    // Incremental update changes exactly one file and preserves the rest.
    let repo_file = repo.path.join("src/module_0.rs");
    let mut updated = fs::read_to_string(&repo_file).expect("read fixture");
    updated.push_str("\npub fn incremental_marker() -> usize { 999 }\n");
    fs::write(&repo_file, updated).expect("write updated fixture");
    repo.commit("incremental change");
    let incremental_started = Instant::now();
    let operation = engine
        .update_source(&manifest.source_id)
        .expect("incremental update");
    let incremental_ms = incremental_started.elapsed().as_secs_f64() * 1000.0;
    let incremental_stats = operation.stats.expect("stats");
    assert!(incremental_stats.incremental);
    assert_eq!(incremental_stats.modified_files, 1);
    assert_eq!(incremental_stats.deleted_files, 0);
    assert!(incremental_stats.unchanged_files >= 200);
    assert!(engine
        .search(&KnowledgeSearchQuery {
            exact_symbol: Some("incremental_marker".to_string()),
            mode: KnowledgeSearchMode::Lexical,
            ..KnowledgeSearchQuery::default()
        })
        .expect("symbol search")
        .hits
        .iter()
        .any(|hit| hit.provenance.path == "src/module_0.rs"));

    // Concurrent queries from cloned engine instances are safe and share cache.
    let shared = Arc::new(engine.clone());
    let mut handles = Vec::new();
    for thread in 0..4 {
        let engine = Arc::clone(&shared);
        handles.push(std::thread::spawn(move || {
            let mut latencies = Vec::new();
            for index in 0..8 {
                let started = Instant::now();
                let result = engine
                    .search(&KnowledgeSearchQuery {
                        text: Some(format!(
                            "module {} provenance generation",
                            (thread * 8 + index) % 50
                        )),
                        mode: KnowledgeSearchMode::Lexical,
                        limit: 5,
                        ..KnowledgeSearchQuery::default()
                    })
                    .expect("concurrent search");
                latencies.push(started.elapsed().as_secs_f64() * 1000.0);
                assert!(result.read_only);
            }
            latencies
        }));
    }
    let mut all_latencies = Vec::new();
    for handle in handles {
        all_latencies.extend(handle.join().expect("join query thread"));
    }
    let concurrent_mean_ms = all_latencies.iter().sum::<f64>() / all_latencies.len().max(1) as f64;
    let concurrent_max_ms = all_latencies.iter().copied().fold(0.0_f64, f64::max);

    // Corrupt the active snapshot; recovery must fall back to the previous one.
    let active_generation = engine
        .source_status(Some(&manifest.source_id))
        .expect("status")[0]
        .source
        .active_snapshot()
        .expect("active")
        .generation;
    let active_db = engine_root
        .join("snapshots")
        .join(&manifest.source_id)
        .join(format!("{active_generation:06}"))
        .join("knowledge.db");
    fs::write(&active_db, b"corrupted index bytes").expect("corrupt index");
    let verification = engine.verify_source(&manifest.source_id).expect("verify");
    assert!(!verification.ok);
    let recovery_started = Instant::now();
    let recovery = engine.recover().expect("recover");
    let recovery_ms = recovery_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(recovery.sources_recovered.len(), 1);
    let recovered = engine
        .search(&KnowledgeSearchQuery::text("module provenance"))
        .expect("search after recovery");
    assert!(recovered.read_only);
    assert!(!recovered.hits.is_empty());

    // Interrupted staging and orphan snapshot directories are cleaned up.
    let staging = engine_root.join("staging").join("interrupted");
    fs::create_dir_all(&staging).expect("staging");
    fs::write(staging.join("partial.db"), b"partial").expect("partial");
    let orphan = engine_root
        .join("snapshots")
        .join(&manifest.source_id)
        .join("999999");
    fs::create_dir_all(&orphan).expect("orphan");
    let cleanup = engine.recover().expect("cleanup recover");
    assert!(cleanup.staging_directories_removed >= 1);
    assert!(cleanup.orphan_snapshots_removed >= 1);

    // Missing Git source: refresh fails closed while the active snapshot remains.
    let moved = repo.path.with_file_name("moved-source-repo");
    fs::rename(&repo.path, &moved).expect("move source repo");
    let failed = engine.update_source(&manifest.source_id);
    assert!(failed.is_err());
    let after_failure = engine
        .search(&KnowledgeSearchQuery::text("module provenance"))
        .expect("active snapshot still searchable");
    assert!(!after_failure.hits.is_empty());
    let verified_after_failure = engine.verify_source(&manifest.source_id).expect("verify");
    assert!(verified_after_failure.ok);
    fs::rename(&moved, &repo.path).expect("restore source repo");

    let final_status = engine.status().expect("final status");
    assert!(final_status.read_only_enforced);
    assert_eq!(final_status.extraction_schema_version, 2);
    println!(
        "{}",
        serde_json::json!({
            "fixture_files": 240,
            "initial_index_ms": initial_ms,
            "incremental_update_ms": incremental_ms,
            "initial_index_bytes": initial_index_bytes,
            "concurrent_queries": all_latencies.len(),
            "concurrent_mean_ms": concurrent_mean_ms,
            "concurrent_max_ms": concurrent_max_ms,
            "recovery_ms": recovery_ms,
            "documents": final_status.document_count,
            "symbols": final_status.symbol_count,
            "chunks": final_status.chunk_count,
            "cache": final_status.cache,
            "peak_memory": "NOT TESTED (not instrumented in this test)",
        })
    );
    assert!(initial_ms > 0.0);
    assert!(incremental_ms > 0.0);
}

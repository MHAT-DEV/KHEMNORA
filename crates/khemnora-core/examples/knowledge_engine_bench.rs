//! Reproducible micro-benchmark for the read-only knowledge engine.
//!
//! Run with:
//! `cargo run --release -p khemnora-core --example knowledge_engine_bench`
//!
//! It builds a synthetic local Git repository in a temporary directory and
//! prints one JSON object with timings, counts and environment metadata. It
//! never opens a user vault.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use khemnora_core::{KnowledgeEngine, KnowledgeSearchMode, KnowledgeSearchQuery, SourceRequest};
use serde_json::{json, Value};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "core.hooksPath=",
            "-c",
            "user.name=KHEMNORA Benchmark",
            "-c",
            "user.email=benchmark@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn write_fixture(repo: &Path, files: usize) {
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("ui")).unwrap();
    fs::create_dir_all(repo.join("docs")).unwrap();
    for index in 0..files {
        let body = match index % 4 {
            0 => format!(
                "pub fn bench_symbol_{index:03}(input: &str) -> usize {{\n    // hybrid lexical vector search benchmark fixture\n    input.len()\n}}\n\n#[cfg(test)]\nmod tests_{index:03} {{\n    use super::*;\n    #[test]\n    fn length_is_stable() {{ assert_eq!(bench_symbol_{index:03}(\"abc\"), 3); }}\n}}\n"
            ),
            1 => format!(
                "export interface Fixture{index:03} {{ id: string; value: number; }}\nexport function benchSymbol{index:03}(value: Fixture{index:03}): string {{\n  // hybrid semantic retrieval benchmark component\n  return \"ok\";\n}}\n"
            ),
            2 => format!(
                ":root {{ --fixture-{index:03}-color: #1a2b3c; --fixture-{index:03}-space: {}px; }}\n.fixture-{index:03} {{ color: var(--fixture-{index:03}-color); }}\n",
                4 + index % 12
            ),
            _ => format!(
                "# Fixture module {index:03}\n\nThe hybrid retrieval benchmark combines lexical and vector signals.\nSymbol `bench_symbol_{index:03}` lives in the fixture repository.\n"
            ),
        };
        let (directory, file) = match index % 4 {
            0 => ("src", format!("lib_{index:03}.rs")),
            1 => ("ui", format!("Component{index:03}.ts")),
            2 => ("ui", format!("theme_{index:03}.css")),
            _ => ("docs", format!("guide_{index:03}.md")),
        };
        fs::write(repo.join(directory).join(file), body).unwrap();
    }
    fs::write(
        repo.join("LICENSE"),
        "MIT License\n\nPermission is hereby granted, free of charge, to any person obtaining a copy.\n",
    )
    .unwrap();
    git(repo, &["init", "-q"]);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", "benchmark fixture"]);
}

fn duration_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn benchmark(files: usize, cold_queries: usize, warm_queries: usize) -> Value {
    let root = tempfile::tempdir().expect("temporary benchmark root");
    let vault_dir = root.path().join("vault");
    fs::create_dir_all(&vault_dir).unwrap();
    let repo = root.path().join("fixture-repo");
    write_fixture(&repo, files);

    let engine = KnowledgeEngine::for_vault(&vault_dir);
    let started = Instant::now();
    let manifest = engine
        .add_source(SourceRequest {
            origin: repo.to_string_lossy().into_owned(),
            name: Some("Benchmark Fixture".to_string()),
            ..SourceRequest::default()
        })
        .expect("add source");
    let initial_index_ms = duration_ms(started);
    let initial_stats = manifest.last_stats.clone().expect("initial stats");

    let q = |symbol: String| KnowledgeSearchQuery {
        text: Some("hybrid retrieval benchmark".to_string()),
        exact_symbol: Some(symbol),
        mode: KnowledgeSearchMode::Hybrid,
        limit: 10,
        ..KnowledgeSearchQuery::default()
    };

    // One warm-up search so opening/statement preparation is not counted as cold.
    let first = engine
        .search(&q("bench_symbol_000".to_string()))
        .expect("warmup search");
    assert!(!first.hits.is_empty(), "benchmark query must return hits");

    let cold_started = Instant::now();
    for index in 0..cold_queries {
        let symbol = format!("bench_symbol_{:03}", (index * 4) % files.max(1));
        let result = engine.search(&q(symbol)).expect("cold search");
        assert!(!result.hits.is_empty());
    }
    let cold_search_ms = duration_ms(cold_started);

    let warm_query = q("bench_symbol_000".to_string());
    let warmup = engine.search(&warm_query).expect("warm cache");
    let _ = warmup;
    let warm_started = Instant::now();
    for _ in 0..warm_queries {
        let result = engine.search(&warm_query).expect("warm search");
        assert!(
            result.cache_hit,
            "repeated query must hit the generation-bound cache"
        );
    }
    let warm_search_ms = duration_ms(warm_started);
    let status_after_initial = engine.status().expect("status");

    // Incremental update: change one file, add one file, delete one file.
    fs::write(
        repo.join("src/lib_000.rs"),
        "pub fn bench_symbol_000(input: &str) -> usize {\n    // modified for incremental benchmark\n    input.len() + 1\n}\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/incremental.rs"),
        "pub fn incremental_bench_symbol(input: &str) -> usize { input.len() }\n",
    )
    .unwrap();
    fs::remove_file(repo.join("docs/guide_003.md")).unwrap();
    git(&repo, &["add", "-A"]);
    git(
        &repo,
        &["commit", "-q", "-m", "incremental benchmark change"],
    );

    let update_started = Instant::now();
    let update = engine
        .update_source(&manifest.source_id)
        .expect("incremental update");
    let incremental_update_ms = duration_ms(update_started);
    let incremental_stats = update.stats.clone().expect("incremental stats");
    assert!(incremental_stats.incremental, "update must be incremental");
    assert_eq!(incremental_stats.added_files, 1);
    assert_eq!(incremental_stats.modified_files, 1);
    assert_eq!(incremental_stats.deleted_files, 1);
    assert!(incremental_stats.unchanged_files > 0);
    assert_eq!(update.source.active_generation, Some(2));
    let verify = engine.verify_source(&manifest.source_id).expect("verify");
    assert!(verify.ok);

    let pro_after_update = engine.status().expect("status after update");

    json!({
        "benchmark": "knowledge_engine_bench",
        "platform": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "fixture_files_on_disk": files,
        "initial_index_ms": initial_index_ms,
        "initial_stats": initial_stats,
        "status_after_initial": status_after_initial,
        "cold_queries": cold_queries,
        "cold_search_total_ms": cold_search_ms,
        "cold_search_mean_ms": cold_search_ms / cold_queries as f64,
        "warm_queries": warm_queries,
        "warm_search_total_ms": warm_search_ms,
        "warm_search_mean_ms": warm_search_ms / warm_queries as f64,
        "warm_cache_hit": true,
        "incremental_update_ms": incremental_update_ms,
        "incremental_stats": incremental_stats,
        "generation_after_update": update.source.active_generation,
        "status_after_update": pro_after_update,
        "verified_after_update": verify.ok,
        "read_only_probe": engine.probe_read_only(&manifest.source_id).unwrap_or(false),
        "notes": [
            "Cold queries are unique exact-symbol + hybrid text queries against the same engine instance.",
            "Warm queries repeat one identical query on the same engine instance and assert cache_hit=true.",
            "Timings include local Git plumbing for add/update and exclude fixture creation and git commit.",
            "Synthetic fixture; not a claim about arbitrary real repositories."
        ]
    })
}

fn main() {
    let json = benchmark(240, 30, 80);
    println!("{}", serde_json::to_string_pretty(&json).expect("json"));
}

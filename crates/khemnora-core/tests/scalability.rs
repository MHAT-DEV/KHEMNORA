//! Phase 8 scalability and concurrency tests: index migration, pagination
//! completeness, concurrent writers, bounded retrieval and a 10K stress run.

use std::collections::HashSet;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{MemoryFilter, MemoryKind, NewMemory, RetrievalQuery, Store};
use rusqlite::Connection;
use tempfile::TempDir;

fn vault_path(dir: &TempDir) -> std::path::PathBuf {
    dir.path().join("vault").join("khemnora.db")
}

fn integrity_is_clean(path: &std::path::Path) {
    let conn = Connection::open(path).expect("open for integrity check");
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(check, "ok");
    let mut stmt = conn
        .prepare("PRAGMA foreign_key_check")
        .expect("prepare fk");
    let mut rows = stmt.query([]).expect("run fk check");
    assert!(
        rows.next().expect("fk row").is_none(),
        "foreign key violation"
    );
}

#[test]
fn schema_v4_indexes_exist_and_integrity_is_clean() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = Store::open(&path).expect("open store");
    let outcome = store.migrate().expect("migrate");
    assert_eq!(outcome.current_version, 4);
    assert_eq!(outcome.applied, vec![1, 2, 3, 4]);

    let conn = Connection::open(&path).expect("inspect schema");
    for index in [
        "idx_memories_active_updated",
        "idx_memories_kind_archived",
        "idx_memories_verification_archived",
        "idx_memories_temporal",
        "idx_memory_tags_covering",
        "idx_memory_links_type",
        "idx_relationships_source_memory",
    ] {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                [index],
                |row| row.get(0),
            )
            .expect("query index");
        assert!(exists, "missing index {index}");
    }
    drop(conn);
    integrity_is_clean(&path);

    // The v4 index is actually selected for the active-listing query.
    let conn = Connection::open(&path).expect("plan connection");
    let mut stmt = conn
        .prepare(
            "EXPLAIN QUERY PLAN \
             SELECT id FROM memories WHERE archived_at IS NULL \
             ORDER BY updated_at DESC LIMIT 10",
        )
        .expect("prepare plan");
    let plan: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(3))
        .expect("plan rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("plan detail");
    assert!(
        plan.iter()
            .any(|detail| detail.contains("idx_memories_active_updated")),
        "active listing did not use the v4 index: {plan:?}"
    );
}

#[test]
fn pagination_is_complete_disjoint_and_stable() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    for index in 0..250 {
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, format!("paged memory {index}")),
                "test",
            )
            .expect("seed");
    }

    let mut seen = HashSet::new();
    let mut offset = 0;
    loop {
        let page = store
            .list_memories(&MemoryFilter {
                limit: 37,
                offset,
                ..MemoryFilter::default()
            })
            .expect("list page");
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 37);
        for memory in page {
            assert!(seen.insert(memory.id), "duplicate across pages at {offset}");
        }
        offset += 37;
    }
    assert_eq!(seen.len(), 250);
    assert_eq!(offset, 37 * 7);
    integrity_is_clean(&path);
}

#[test]
fn concurrent_writers_preserve_every_record() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    {
        let mut store = Store::open(&path).expect("open store");
        store.migrate().expect("migrate");
    }

    let writers = 4;
    let per_writer = 10;
    let barrier = Arc::new(Barrier::new(writers));
    let mut handles = Vec::new();
    for writer in 0..writers {
        let path = path.clone();
        let barrier = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut store = Store::open(&path).expect("open writer store");
            barrier.wait();
            for index in 0..per_writer {
                store
                    .create_memory(
                        &NewMemory::new(
                            MemoryKind::Semantic,
                            format!("writer {writer} memory {index}"),
                        ),
                        &format!("writer-{writer}"),
                    )
                    .expect("concurrent create");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("writer thread");
    }

    let store = Store::open(&path).expect("reopen");
    assert_eq!(store.stats().expect("stats").memories_total, 40);
    integrity_is_clean(&path);
}

#[test]
fn tag_cleanup_is_local_and_removes_only_orphans() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");

    let mut new = NewMemory::new(MemoryKind::Semantic, "tagged memory");
    new.tags = vec!["alpha".to_string(), "beta".to_string()];
    let memory = store.create_memory(&new, "test").expect("create");
    assert_eq!(store.stats().expect("stats").tags, 2);

    // Replacing the tag set drops both old tags once they are unreferenced.
    store
        .update_memory(
            &memory.id,
            &khemnora_core::MemoryPatch {
                tags: Some(vec!["gamma".to_string()]),
                ..Default::default()
            },
            "test",
        )
        .expect("update tags");
    let stats = store.stats().expect("stats");
    assert_eq!(stats.tags, 1, "orphaned tags survived: {stats:?}");

    // A tag shared with another memory is not removed.
    let mut shared = NewMemory::new(MemoryKind::Semantic, "shares gamma");
    shared.tags = vec!["gamma".to_string()];
    let other = store.create_memory(&shared, "test").expect("create other");
    store
        .update_memory(
            &memory.id,
            &khemnora_core::MemoryPatch {
                tags: Some(Vec::new()),
                ..Default::default()
            },
            "test",
        )
        .expect("clear tags");
    assert_eq!(store.stats().expect("stats").tags, 1);
    assert_eq!(
        store.get_memory(&other.id).unwrap().unwrap().tags,
        vec!["gamma".to_string()]
    );
}

#[test]
fn retrieval_caps_the_candidate_pool_and_result_count() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    for index in 0..40 {
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, format!("bounded retrieval {index}")),
                "test",
            )
            .expect("seed");
    }
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");

    let result = store
        .hybrid_search(
            &RetrievalQuery {
                limit: 5,
                candidate_pool: usize::MAX,
                ..RetrievalQuery::for_text("bounded retrieval")
            },
            &embedder,
        )
        .expect("search");
    assert!(result.hits.len() <= 5);
    // MAX_POOL is a documented hard cap of 5000 candidates.
    assert!(result.candidate_count <= 5_000);
}

/// 10K-memory stress harness (override the count with
/// `KHEMNORA_STRESS_MEMORIES`). Ignored by default; run with
/// `cargo test -p khemnora-core --test scalability -- --ignored --nocapture`.
#[test]
#[ignore = "stress harness for 10K memories"]
fn ten_thousand_memory_stress_harness() {
    let count: usize = std::env::var("KHEMNORA_STRESS_MEMORIES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(10_000);
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    let embedder = HashingEmbedder::default();

    let insert_started = Instant::now();
    for index in 0..count {
        store
            .create_memory(
                &NewMemory::new(
                    MemoryKind::Semantic,
                    format!("stress memory {index} about SQLite retrieval and Thai ภาษาไทย"),
                ),
                "stress",
            )
            .expect("seed");
    }
    let insert_ms = insert_started.elapsed().as_secs_f64() * 1_000.0;

    let index_started = Instant::now();
    let report = store.reindex(&embedder).expect("reindex");
    let index_ms = index_started.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(report.memories_scanned, count);

    let mut latencies = Vec::new();
    for query in [
        "SQLite retrieval",
        "stress memory 42",
        "ภาษาไทย",
        "concurrent readers",
        "vector ranking",
    ] {
        let started = Instant::now();
        let result = store
            .hybrid_search(&RetrievalQuery::for_text(query).with_limit(10), &embedder)
            .expect("search");
        assert!(result.hits.len() <= 10);
        latencies.push(started.elapsed().as_secs_f64() * 1_000.0);
    }
    latencies.sort_by(|a, b| a.total_cmp(b));
    let p = |fraction: f64| latencies[((latencies.len() - 1) as f64 * fraction).round() as usize];

    let backup_started = Instant::now();
    let backup_path = dir.path().join("stress-backup.db");
    store.backup(&backup_path).expect("backup");
    let backup_ms = backup_started.elapsed().as_secs_f64() * 1_000.0;
    integrity_is_clean(&backup_path);

    println!("--- KHEMNORA Phase 8 {count}-memory stress harness ---");
    println!("insert {count} memories: {insert_ms:.1} ms");
    println!("first reindex:         {index_ms:.1} ms");
    println!("search p50:            {:.1} ms", p(0.5));
    println!("search p95:            {:.1} ms", p(0.95));
    println!("search p99:            {:.1} ms", p(0.99));
    println!("backup:                {backup_ms:.1} ms");
}

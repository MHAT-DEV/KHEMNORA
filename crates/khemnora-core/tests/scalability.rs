//! Phase 8 scalability and concurrency tests: index migration, pagination
//! completeness, concurrent writers, bounded retrieval and a 10K stress run.

use std::collections::HashSet;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

use khemnora_core::embedding::{Embedder, HashingEmbedder};
use khemnora_core::evaluation::ranking_metrics;
use khemnora_core::{
    MemoryFilter, MemoryKind, MemoryPatch, NewEntity, NewMemory, NewRelationship, RetrievalQuery,
    Store,
};
use rusqlite::Connection;
use sysinfo::{ProcessesToUpdate, System};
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
    let latest = khemnora_core::migrations::latest_version();
    assert_eq!(outcome.current_version, latest);
    assert_eq!(outcome.applied, (1..=latest).collect::<Vec<_>>());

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

// ---------------------------------------------------------------------------
// Phase 9 scale harness
// ---------------------------------------------------------------------------

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index]
}

fn millis(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1_000.0
}

/// Raw inspection connection that carries the vault key when the harness is
/// running against an encrypted store.
fn open_raw(path: &std::path::Path, encrypted: bool, key: &[u8; 32]) -> Connection {
    let conn = Connection::open(path).expect("raw connection");
    if encrypted {
        conn.execute_batch("PRAGMA cipher = 'sqlcipher'; PRAGMA legacy = 4;")
            .expect("cipher settings");
        let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
            .expect("raw key");
    }
    conn
}

fn process_memory_bytes() -> Option<u64> {
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::All, true);
    let pid = sysinfo::get_current_pid().ok()?;
    system.process(pid).map(|process| process.memory())
}

/// Kernel plus user CPU time of this process, in milliseconds.
#[cfg(windows)]
fn process_cpu_ms() -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    fn ticks(filetime: FILETIME) -> u64 {
        (u64::from(filetime.dwHighDateTime) << 32) | u64::from(filetime.dwLowDateTime)
    }
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    // FILETIME units are 100 ns.
    Some((ticks(kernel) + ticks(user)) / 10_000)
}

#[cfg(not(windows))]
fn process_cpu_ms() -> Option<u64> {
    None
}

/// Known-needle retrieval quality for one mode (ANN or exact).
fn measure_quality(
    store: &Store,
    embedder: &dyn Embedder,
    ids: &[String],
    count: usize,
    use_ann: bool,
) -> (f64, f64, f64, f64) {
    let samples = 20usize.min(count);
    let (mut recall5, mut recall10, mut mrr, mut ndcg10) = (0.0, 0.0, 0.0, 0.0);
    for sample in 0..samples {
        let index = sample * count / samples.max(1);
        let target = ids[index].clone();
        let result = store
            .hybrid_search(
                &RetrievalQuery {
                    use_ann,
                    ..RetrievalQuery::for_text(format!("needle{index}")).with_limit(10)
                },
                embedder,
            )
            .expect("quality search");
        let ranked: Vec<String> = result
            .hits
            .iter()
            .map(|hit| hit.memory.id.clone())
            .collect();
        let relevant = vec![target];
        recall5 += ranking_metrics(&ranked, &relevant, 5).recall;
        let at10 = ranking_metrics(&ranked, &relevant, 10);
        recall10 += at10.recall;
        mrr += at10.mrr;
        ndcg10 += at10.ndcg;
    }
    let samples = samples as f64;
    (
        recall5 / samples,
        recall10 / samples,
        mrr / samples,
        ndcg10 / samples,
    )
}

/// A second embedding model id over the same vectors, to measure model-version
/// coexistence without inventing a neural model.
#[derive(Debug, Clone)]
struct AlternateModel {
    inner: HashingEmbedder,
}

impl Embedder for AlternateModel {
    fn model_id(&self) -> &str {
        "khemnora-hash-v1-256-alt-version"
    }

    fn dimensions(&self) -> usize {
        self.inner.dimensions()
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        self.inner.embed(text)
    }
}

const BENCH_EN: &[&str] = &[
    "Rust ownership keeps memory safe without a garbage collector",
    "SQLite stores relational data in one portable file",
    "hybrid retrieval fuses text and vector candidates",
    "a project decision was recorded after the review",
    "context assembly selects evidence under a token budget",
];
const BENCH_TH: &[&str] = &[
    "กรุงเทพเป็นเมืองหลวงของประเทศไทย",
    "ภาษาไทยเขียนโดยไม่มีช่องว่างระหว่างคำ",
    "ความจำระยะยาวช่วยให้บริบทของงานคงอยู่",
];
const BENCH_ZH: &[&str] = &[
    "记忆系统保存长期知识",
    "混合检索结合全文和向量",
    "数据库加密保护静态数据",
];

fn bench_content(index: usize) -> String {
    let base = match index % 3 {
        0 => BENCH_EN[index % BENCH_EN.len()],
        1 => BENCH_TH[index % BENCH_TH.len()],
        _ => BENCH_ZH[index % BENCH_ZH.len()],
    };
    // Long memories, repeated terms and an ambiguous shared phrase.
    let long = if index.is_multiple_of(97) {
        format!(" {}", base.repeat(12))
    } else {
        String::new()
    };
    let ambiguous = if index.is_multiple_of(7) {
        " shared ambiguous phrase"
    } else {
        ""
    };
    format!(
        "{base} needle{index} topic{} lang{}{ambiguous}{long}",
        index % 32,
        index % 3
    )
}

/// Reproducible multilingual scale harness.
///
/// Environment:
/// - `KHEMNORA_BENCH_MEMORIES` (default 10_000): 1_000, 10_000, 100_000 or 1_000_000
/// - `KHEMNORA_BENCH_REPEATS` (default 5): query repetitions for percentiles
/// - `KHEMNORA_BENCH_ENCRYPTED=1`: use an encrypted vault with a fixed test key
/// - `KHEMNORA_BENCH_MODEL_SWITCH=1`: also measure a second embedding model id
/// - `KHEMNORA_BENCH_ANN=1`: build the ANN index and measure it against the
///   exact baseline in the same run
///
/// Ignored by default. Run:
/// `cargo test --release -p khemnora-core --test scalability -- --ignored --nocapture`
#[test]
#[ignore = "Phase 9 scale harness (1K/10K/100K/1M)"]
fn scale_stress_harness() {
    let count = env_usize("KHEMNORA_BENCH_MEMORIES", 10_000);
    let repeats = env_usize("KHEMNORA_BENCH_REPEATS", 5).max(1);
    let encrypted = env_flag("KHEMNORA_BENCH_ENCRYPTED");
    let model_switch = env_flag("KHEMNORA_BENCH_MODEL_SWITCH");
    let ann_enabled = env_flag("KHEMNORA_BENCH_ANN");
    let key = [7u8; 32];

    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = if encrypted {
        Store::open_with_key(&path, &key).expect("open encrypted store")
    } else {
        Store::open(&path).expect("open store")
    };
    store.migrate().expect("migrate");
    let embedder = HashingEmbedder::default();

    let insert_started = Instant::now();
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        let mut new = NewMemory::new(
            MemoryKind::ALL[index % MemoryKind::ALL.len()],
            bench_content(index),
        );
        new.tags = vec![
            format!("topic-{}", index % 32),
            format!("lang-{}", index % 3),
        ];
        new.importance = (index % 10) as f64 / 9.0;
        if index % 10 == 0 {
            new.valid_from = Some("2024-01-01T00:00:00Z".to_string());
        }
        if index % 10 == 1 {
            new.valid_to = Some("2000-01-01T00:00:00Z".to_string());
        }
        let memory = store.create_memory(&new, "bench").expect("seed memory");
        ids.push(memory.id);
        if count >= 10_000 && index > 0 && index % (count / 10) == 0 {
            eprintln!("  inserted {index}/{count}");
        }
    }
    let insert_ms = millis(insert_started);

    // Graph: a chain of entities with a memory link every 500 records.
    let entity_started = Instant::now();
    let mut entities = Vec::new();
    for index in 0..50 {
        entities.push(
            store
                .create_entity(&NewEntity::new(format!("Entity {index}"), "bench"), "bench")
                .expect("entity"),
        );
    }
    for index in 1..entities.len() {
        store
            .create_relationship(
                &NewRelationship::new(&entities[index - 1].id, "related_to", &entities[index].id),
                "bench",
            )
            .expect("relationship");
    }
    for (index, id) in ids.iter().enumerate().step_by(500) {
        store
            .link_memory_entity(id, &entities[index % entities.len()].id, "subject", "bench")
            .expect("link");
    }
    let graph_ms = millis(entity_started);

    let first_index_started = Instant::now();
    let first_report = store.reindex(&embedder).expect("first reindex");
    let first_index_ms = millis(first_index_started);
    assert_eq!(first_report.memories_scanned, count);

    let noop_started = Instant::now();
    let noop = store.reindex(&embedder).expect("no-op reindex");
    let noop_ms = millis(noop_started);
    assert_eq!(noop.memories_scanned, 0);

    // Incremental indexing after 100 updates.
    for id in ids.iter().take(100) {
        store
            .update_memory(
                id,
                &MemoryPatch {
                    content: Some("updated content for incremental indexing".to_string()),
                    ..Default::default()
                },
                "bench",
            )
            .expect("update");
    }
    let incremental_started = Instant::now();
    let incremental = store.reindex(&embedder).expect("incremental reindex");
    let incremental_ms = millis(incremental_started);
    assert_eq!(incremental.memories_scanned, 100);

    let queries = [
        "SQLite retrieval",
        "Bangkok street food",
        "memory index",
        "ภาษาไทย",
        "记忆检索",
        "mixed language SQLite",
        "vector ranking",
        "project decision review",
        "context token budget",
        "shared ambiguous phrase",
    ];
    let mut cold = Vec::new();
    for query in queries {
        let started = Instant::now();
        store
            .hybrid_search(&RetrievalQuery::for_text(query).with_limit(10), &embedder)
            .expect("cold search");
        cold.push(millis(started));
    }
    let cold_p50 = percentile(
        &{
            let mut sorted = cold.clone();
            sorted.sort_by(|a, b| a.total_cmp(b));
            sorted
        },
        0.5,
    );

    let mut latencies = Vec::new();
    for _ in 0..repeats {
        for query in queries {
            let started = Instant::now();
            let result = store
                .hybrid_search(&RetrievalQuery::for_text(query).with_limit(10), &embedder)
                .expect("search");
            assert!(result.hits.len() <= 10);
            latencies.push(millis(started));
        }
    }
    let samples = latencies.len();
    latencies.sort_by(|a, b| a.total_cmp(b));

    let mut rerank_latencies = Vec::new();
    for &query in queries.iter().take(5) {
        let started = Instant::now();
        store
            .hybrid_search(
                &RetrievalQuery {
                    rerank: true,
                    ..RetrievalQuery::for_text(query)
                },
                &embedder,
            )
            .expect("rerank search");
        rerank_latencies.push(millis(started));
    }
    rerank_latencies.sort_by(|a, b| a.total_cmp(b));

    let mut graph_latencies = Vec::new();
    for &query in queries.iter().take(5) {
        let started = Instant::now();
        store
            .hybrid_search(
                &RetrievalQuery {
                    graph_expand: true,
                    ..RetrievalQuery::for_text(query)
                },
                &embedder,
            )
            .expect("graph search");
        graph_latencies.push(millis(started));
    }
    graph_latencies.sort_by(|a, b| a.total_cmp(b));

    // Retrieval quality against known needles, using the same metrics as the
    // evaluation suite. This is the exact baseline, measured before any ANN
    // index exists.
    let (recall5, recall10, mrr, ndcg10) = measure_quality(&store, &embedder, &ids, count, false);

    // ANN build and the same query/quality set afterwards.
    let ann_metrics = if ann_enabled {
        eprintln!("  building ANN index…");
        let build = store.rebuild_ann(&embedder).expect("ANN build");
        let status = store.ann_status(&embedder).expect("ANN status");
        assert!(status.consistent, "{status:?}");
        assert!(!status.stale, "ANN stale right after build: {status:?}");
        let verification = store.verify_ann(&embedder).expect("ANN verify");
        assert!(verification.ok, "{verification:?}");

        let mut ann_latencies = Vec::new();
        let mut last = None;
        for _ in 0..repeats {
            for query in queries {
                let started = Instant::now();
                last = Some(
                    store
                        .hybrid_search(
                            &RetrievalQuery {
                                use_ann: true,
                                ..RetrievalQuery::for_text(query).with_limit(10)
                            },
                            &embedder,
                        )
                        .expect("ANN search"),
                );
                ann_latencies.push(millis(started));
            }
        }
        ann_latencies.sort_by(|a, b| a.total_cmp(b));
        let last = last.expect("at least one ANN query");
        let (ann_recall5, ann_recall10, ann_mrr, ann_ndcg10) =
            measure_quality(&store, &embedder, &ids, count, true);
        Some((
            build,
            ann_latencies,
            ann_recall5,
            ann_recall10,
            ann_mrr,
            ann_ndcg10,
            last.ann_scanned,
            last.ann_added,
            last.ann_nprobe,
            last.ann_ms,
            last.ann_fallback.clone(),
        ))
    } else {
        None
    };

    // Isolated channel measurements: FTS5/BM25 alone and the dense scan alone,
    // clearly separated from the application-level hybrid numbers above.
    let (fts_only, dense_only) = {
        let raw = open_raw(&path, encrypted, &key);
        let english = [
            "SQLite retrieval",
            "memory index",
            "vector ranking",
            "project decision review",
            "context token budget",
        ];
        let mut fts_latencies = Vec::new();
        {
            let mut stmt = raw
                .prepare(
                    "SELECT memory_id FROM memory_fts WHERE memory_fts MATCH ?1 \
                     ORDER BY rank LIMIT 10",
                )
                .expect("prepare fts");
            for _ in 0..repeats.min(3) {
                for query in english {
                    let expression = query
                        .split_whitespace()
                        .map(|token| format!("\"{token}\""))
                        .collect::<Vec<_>>()
                        .join(" OR ");
                    let started = Instant::now();
                    let rows = stmt
                        .query_map([&expression], |row| row.get::<_, String>(0))
                        .expect("fts rows")
                        .count();
                    std::hint::black_box(rows);
                    fts_latencies.push(millis(started));
                }
            }
        }
        let query_vector = embedder.embed("SQLite retrieval memory ranking");
        let mut dense_latencies = Vec::new();
        {
            let mut stmt = raw
                .prepare("SELECT vector FROM memory_embeddings WHERE model = ?1")
                .expect("prepare dense");
            for _ in 0..3 {
                let started = Instant::now();
                let mut score = 0.0f64;
                let rows = stmt
                    .query_map([embedder.model_id()], |row| row.get::<_, Vec<u8>>(0))
                    .expect("dense rows");
                for blob in rows {
                    let blob = blob.expect("blob");
                    for (chunk, query) in blob.chunks(4).zip(query_vector.iter()) {
                        let value = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        score += f64::from(value) * f64::from(*query);
                    }
                }
                std::hint::black_box(score);
                dense_latencies.push(millis(started));
            }
        }
        fts_latencies.sort_by(|a, b| a.total_cmp(b));
        dense_latencies.sort_by(|a, b| a.total_cmp(b));
        (fts_latencies, dense_latencies)
    };

    let index_sizes = {
        let raw = open_raw(&path, encrypted, &key);
        let mut stmt = raw
            .prepare("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name")
            .expect("prepare dbstat");
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .expect("dbstat rows");
        let (mut fts, mut embeddings, mut audit_bytes, mut ledger, mut ann_bytes) =
            (0i64, 0i64, 0i64, 0i64, 0i64);
        for row in rows {
            let (name, size) = row.expect("dbstat row");
            if name.starts_with("memory_fts") {
                fts += size;
            } else if name == "memory_embeddings" {
                embeddings += size;
            } else if name == "audit_log" || name.starts_with("idx_audit") {
                audit_bytes += size;
            } else if name == "search_index" || name.starts_with("idx_search") {
                ledger += size;
            } else if name.starts_with("ann_") || name == "idx_ann_assignments_list" {
                ann_bytes += size;
            }
        }
        (fts, embeddings, audit_bytes, ledger, ann_bytes)
    };

    let integrity_started = Instant::now();
    let check = store.quick_check().expect("quick check");
    let integrity_ms = millis(integrity_started);
    assert_eq!(check, "ok");

    let backup_path = dir.path().join("scale-backup.db");
    let backup_started = Instant::now();
    store.backup(&backup_path).expect("backup");
    let backup_ms = millis(backup_started);
    let backup_size = std::fs::metadata(&backup_path)
        .map(|m| m.len())
        .unwrap_or(0);
    if encrypted {
        khemnora_core::backup::verify_backup_with_key(&backup_path, &key).expect("verify backup");
    } else {
        khemnora_core::backup::verify_backup(&backup_path).expect("verify backup");
    }

    let cpu_ms = process_cpu_ms();
    let database_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let wal_size = std::fs::metadata(vault_path(&dir).with_extension("db-wal"))
        .map(|m| m.len())
        .unwrap_or(0);
    let memory = process_memory_bytes();

    let mut system = System::new_all();
    system.refresh_all();
    let platform = format!(
        "{} {} / {} logical CPUs / {} GiB RAM",
        System::name().unwrap_or_default(),
        System::cpu_arch(),
        system.cpus().len(),
        system.total_memory() / (1024 * 1024 * 1024)
    );

    let model_switch_result = if model_switch {
        let alternate = AlternateModel {
            inner: HashingEmbedder::default(),
        };
        let started = Instant::now();
        let report = store.reindex(&alternate).expect("alternate model reindex");
        Some((millis(started), report.embeddings_updated))
    } else {
        None
    };

    println!("--- KHEMNORA Phase 9 scale harness ---");
    println!("platform:              {platform}");
    println!(
        "build:                 {}{}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        if encrypted {
            ", encrypted vault"
        } else {
            ", plaintext vault"
        }
    );
    println!("memories:              {count}");
    println!(
        "insert:                {insert_ms:.1} ms ({:.0}/s)",
        count as f64 / (insert_ms / 1_000.0)
    );
    println!("graph seed:            {graph_ms:.1} ms");
    println!("first reindex:         {first_index_ms:.1} ms");
    println!("no-op reindex:         {noop_ms:.1} ms");
    println!("incremental (100):     {incremental_ms:.1} ms");
    println!("search cold p50:       {cold_p50:.1} ms");
    println!("search samples:        {samples}");
    println!(
        "search p50:            {:.1} ms",
        percentile(&latencies, 0.50)
    );
    println!(
        "search p95:            {:.1} ms",
        percentile(&latencies, 0.95)
    );
    println!(
        "search p99:            {:.1} ms",
        percentile(&latencies, 0.99)
    );
    println!(
        "rerank p50:            {:.1} ms",
        percentile(&rerank_latencies, 0.50)
    );
    println!(
        "graph expand p50:      {:.1} ms",
        percentile(&graph_latencies, 0.50)
    );
    println!(
        "FTS-only p50:          {:.1} ms ({} samples)",
        percentile(&fts_only, 0.50),
        fts_only.len()
    );
    println!(
        "dense-only p50:        {:.1} ms ({} samples)",
        percentile(&dense_only, 0.50),
        dense_only.len()
    );
    println!("quality Recall@5:      {recall5:.4}");
    println!("quality Recall@10:     {recall10:.4}");
    println!("quality MRR:           {mrr:.4}");
    println!("quality NDCG@10:       {ndcg10:.4}");
    if let Some((
        build,
        ann_latencies,
        ann_recall5,
        ann_recall10,
        ann_mrr,
        ann_ndcg10,
        scanned,
        added,
        nprobe,
        generation_ms,
        last_ann_fallback,
    )) = &ann_metrics
    {
        println!(
            "ANN build:             {} ms ({} vectors, {} lists, nprobe {})",
            build.build_ms, build.vectors, build.nlist, build.nprobe
        );
        println!(
            "ANN search p50/95/99:  {:.1} / {:.1} / {:.1} ms",
            percentile(ann_latencies, 0.50),
            percentile(ann_latencies, 0.95),
            percentile(ann_latencies, 0.99)
        );
        println!("ANN quality Recall@5:  {ann_recall5:.4}");
        println!("ANN quality Recall@10: {ann_recall10:.4}");
        println!("ANN quality MRR:       {ann_mrr:.4}");
        println!("ANN quality NDCG@10:   {ann_ndcg10:.4}");
        println!(
            "ANN last gen/scanned:  {generation_ms} ms / {scanned} vectors ({added} new ids, nprobe {nprobe}, fallback {:?})",
            last_ann_fallback
        );
    }
    println!("integrity check:       {integrity_ms:.1} ms ({check})");
    println!("backup:                {backup_ms:.1} ms ({backup_size} bytes)");
    println!("database size:         {database_size} bytes (+{wal_size} WAL)");
    println!(
        "index size:            fts {} bytes, embeddings {} bytes, search ledger {} bytes, audit {} bytes, ANN {} bytes",
        index_sizes.0, index_sizes.1, index_sizes.3, index_sizes.2, index_sizes.4
    );
    println!(
        "process CPU:           {}",
        cpu_ms
            .map(|ms| format!("{:.1} s", ms as f64 / 1_000.0))
            .unwrap_or_else(|| "unavailable".to_string())
    );
    println!(
        "process memory:        {}",
        memory
            .map(|bytes| format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0)))
            .unwrap_or_else(|| "unavailable".to_string())
    );
    if let Some((ms, updated)) = model_switch_result {
        println!("model switch reindex:  {ms:.1} ms ({updated} embeddings)");
    }
    if count >= 1_000_000 {
        println!("1M target:             completed");
    } else {
        println!("1M target:             not requested (run with KHEMNORA_BENCH_MEMORIES=1000000)");
    }
}

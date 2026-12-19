//! Phase 7 performance measurements on a 1,000-memory file-backed vault:
//! insert, reindex (full and no-op), hybrid search latency, context assembly,
//! graph neighborhood, pagination, stats and backup verification.
//!
//! Timing assertions are deliberately generous ceilings; the printed table is
//! the measurement, the assertions only guard against pathological slowdowns.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use khemnora_core::backup::verify_backup;
use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    ContextRequest, HeuristicTokenizer, MemoryFilter, MemoryKind, NewEntity, NewMemory,
    NewRelationship, RetrievalQuery, Store,
};
use tempfile::TempDir;

const MEMORY_COUNT: usize = 1_000;
const TOPIC_TAG_COUNT: usize = 17;

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index]
}

fn kinds() -> [MemoryKind; 5] {
    [
        MemoryKind::Episodic,
        MemoryKind::Semantic,
        MemoryKind::Procedural,
        MemoryKind::Project,
        MemoryKind::Strategic,
    ]
}

const ENGLISH: &[&str] = &[
    "Rust ownership keeps memory safe without a garbage collector",
    "Bangkok street food is famous for noodles and sticky rice",
    "SQLite stores relational data in a single portable file",
    "KHEMNORA assembles task context from ranked memories",
    "The retrieval index fuses full-text and vector channels",
];

const THAI: &[&str] = &[
    "กรุงเทพเป็นเมืองหลวงของประเทศไทย",
    "ภาษาไทยเขียนโดยไม่มีช่องว่างระหว่างคำ",
    "ความจำระยะยาวช่วยให้บริบทของงานคงอยู่",
];

fn memory_content(index: usize) -> String {
    if index.is_multiple_of(4) {
        format!(
            "บันทึกที่ {index}: {} และมีรายละเอียดเพิ่มเติมสำหรับการค้นหา",
            THAI[index % THAI.len()]
        )
    } else {
        format!(
            "Record {index}: {}. Extra detail keeps the indexed text realistic.",
            ENGLISH[index % ENGLISH.len()]
        )
    }
}

#[test]
fn thousand_memory_harness_reports_metrics() {
    let harness_started = Instant::now();
    let directory = TempDir::new().expect("tempdir");
    let vault_path = directory.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&vault_path).expect("open store");
    store.migrate().expect("migrate");
    let embedder = HashingEmbedder::default();
    let kinds = kinds();

    // ---------------------------------------------------------------- seeding
    let insert_started = Instant::now();
    let mut ids = Vec::with_capacity(MEMORY_COUNT);
    for index in 0..MEMORY_COUNT {
        let mut new = NewMemory::new(kinds[index % kinds.len()], memory_content(index));
        new.tags = vec![
            format!("topic-{}", index % TOPIC_TAG_COUNT),
            "perf".to_string(),
        ];
        new.importance = (index % 10) as f64 / 9.0;
        new.confidence = 0.8;
        let memory = store
            .create_memory(&new, "performance")
            .expect("seed memory");
        ids.push(memory.id);
    }
    let insert_ms = millis(insert_started.elapsed());
    assert_eq!(ids.len(), MEMORY_COUNT);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), MEMORY_COUNT);
    assert!(insert_ms < 30_000.0, "insert took {insert_ms:.1} ms");

    // ---------------------------------------------------------------- reindex
    let reindex_started = Instant::now();
    let first = store.reindex(&embedder).expect("first reindex");
    let first_reindex_ms = millis(reindex_started.elapsed());
    assert_eq!(first.memories_scanned, MEMORY_COUNT);
    assert_eq!(first.fts_updated, MEMORY_COUNT);
    assert_eq!(first.embeddings_updated, MEMORY_COUNT);
    assert!(
        first_reindex_ms < 30_000.0,
        "first reindex took {first_reindex_ms:.1} ms"
    );

    let noop_started = Instant::now();
    let noop = store.reindex(&embedder).expect("no-op reindex");
    let noop_reindex_ms = millis(noop_started.elapsed());
    assert_eq!(noop.memories_scanned, MEMORY_COUNT);
    assert_eq!(noop.fts_updated, 0);
    assert_eq!(noop.embeddings_updated, 0);
    assert!(
        noop_reindex_ms < 10_000.0,
        "no-op reindex took {noop_reindex_ms:.1} ms"
    );

    // ------------------------------------------------------------ 20 searches
    let texts = [
        "Rust ownership memory",
        "Bangkok street food",
        "SQLite relational storage",
        "KHEMNORA context retrieval",
        "ภาษาไทย เมืองหลวง",
        "agent handoff context",
        "backup portable file",
        "vector index ranking",
    ];
    let mut search_latencies = Vec::with_capacity(20);
    for index in 0..20 {
        let text = texts[index % texts.len()];
        let query = match index % 4 {
            0 => RetrievalQuery::for_text(text).with_limit(10),
            1 => RetrievalQuery {
                tag: Some(format!("topic-{}", index % TOPIC_TAG_COUNT)),
                ..RetrievalQuery::default()
            },
            2 => RetrievalQuery {
                kind: Some(kinds[index % kinds.len()]),
                ..RetrievalQuery::for_text(text)
            },
            _ => RetrievalQuery {
                rerank: true,
                ..RetrievalQuery::for_text(text)
            },
        };
        let started = Instant::now();
        let result = store.hybrid_search(&query, &embedder).expect("search");
        let elapsed_ms = millis(started.elapsed());
        search_latencies.push(elapsed_ms);
        assert!(
            elapsed_ms < 3_000.0,
            "search {index} took {elapsed_ms:.1} ms"
        );
        assert!(result.hits.len() <= 10);
    }
    let mut sorted_latencies = search_latencies.clone();
    sorted_latencies.sort_by(|a, b| a.total_cmp(b));

    // ------------------------------------------------------ context assembly
    let context_request = ContextRequest::new("Rust ownership and SQLite storage").with_budget(500);
    let context_started = Instant::now();
    let context = store
        .assemble_context(&context_request, &HeuristicTokenizer, &embedder)
        .expect("assemble context");
    let context_ms = millis(context_started.elapsed());
    assert!(context.tokens_used <= 500);
    assert!(!context.sections.is_empty());
    assert!(
        context_ms < 3_000.0,
        "context assembly took {context_ms:.1} ms"
    );

    // ---------------------------------------------------------- pagination/stats
    let page = |limit: usize, offset: usize| -> Vec<String> {
        store
            .list_memories(&MemoryFilter {
                limit,
                offset,
                ..MemoryFilter::default()
            })
            .expect("list page")
            .into_iter()
            .map(|memory| memory.id)
            .collect()
    };
    assert_eq!(page(100, 0).len(), 100);
    assert_eq!(page(100, 900).len(), 100);
    assert_eq!(page(100, 950).len(), 50);
    assert_eq!(page(100, MEMORY_COUNT).len(), 0);
    assert_eq!(page(7, 3).len(), 7);
    let first_page: HashSet<String> = page(100, 0).into_iter().collect();
    let second_page: HashSet<String> = page(100, 100).into_iter().collect();
    assert!(first_page.is_disjoint(&second_page));

    let stats = store.stats().expect("stats");
    assert_eq!(stats.memories_total, MEMORY_COUNT as i64);
    assert_eq!(stats.memories_active, MEMORY_COUNT as i64);
    assert_eq!(stats.memories_archived, 0);
    assert_eq!(stats.documents, 0);
    assert_eq!(stats.revisions, MEMORY_COUNT as i64);
    assert_eq!(stats.tags, (TOPIC_TAG_COUNT + 1) as i64);
    assert_eq!(stats.audit_entries, MEMORY_COUNT as i64);

    // ----------------------------------------------------------- graph query
    let alpha = store
        .create_entity(&NewEntity::new("Alpha", "project"), "performance")
        .expect("alpha");
    let beta = store
        .create_entity(&NewEntity::new("Beta", "project"), "performance")
        .expect("beta");
    let gamma = store
        .create_entity(&NewEntity::new("Gamma", "project"), "performance")
        .expect("gamma");
    store
        .create_relationship(
            &NewRelationship::new(&alpha.id, "related_to", &beta.id),
            "performance",
        )
        .expect("alpha beta");
    store
        .create_relationship(
            &NewRelationship::new(&beta.id, "related_to", &gamma.id),
            "performance",
        )
        .expect("beta gamma");

    let graph_started = Instant::now();
    let neighborhood = store
        .graph_neighborhood(&alpha.id, 2)
        .expect("neighborhood");
    let graph_ms = millis(graph_started.elapsed());
    assert_eq!(neighborhood.entities.len(), 3);
    assert_eq!(neighborhood.relationships.len(), 2);
    assert!(
        graph_ms < 1_000.0,
        "graph neighborhood took {graph_ms:.1} ms"
    );

    // ------------------------------------------------------------------ backup
    let backup_path = directory.path().join("backups").join("khemnora-backup.db");
    let backup_started = Instant::now();
    let backup_bytes = store.backup(&backup_path).expect("backup");
    let backup_ms = millis(backup_started.elapsed());
    assert!(backup_bytes > 0);
    verify_backup(&backup_path).expect("verify backup");
    let restored = Store::open(&backup_path).expect("open backup");
    assert_eq!(
        restored.stats().expect("backup stats").memories_total,
        MEMORY_COUNT as i64
    );

    // ---------------------------------------------------------------- metrics
    println!("--- KHEMNORA Phase 7 performance metrics ({MEMORY_COUNT} memories) ---");
    println!("{:<32}{:>14}", "metric", "value");
    println!(
        "{:<32}{:>14}",
        "insert 1000 memories",
        format!("{insert_ms:.1} ms")
    );
    println!(
        "{:<32}{:>14}",
        "first reindex",
        format!("{first_reindex_ms:.1} ms")
    );
    println!(
        "{:<32}{:>14}",
        "incremental no-op reindex",
        format!("{noop_reindex_ms:.1} ms")
    );
    println!(
        "{:<32}{:>14}",
        "search min",
        format!("{:.1} ms", sorted_latencies[0])
    );
    println!(
        "{:<32}{:>14}",
        "search median",
        format!("{:.1} ms", percentile(&sorted_latencies, 0.5))
    );
    println!(
        "{:<32}{:>14}",
        "search p95",
        format!("{:.1} ms", percentile(&sorted_latencies, 0.95))
    );
    println!(
        "{:<32}{:>14}",
        "search max",
        format!("{:.1} ms", sorted_latencies[sorted_latencies.len() - 1])
    );
    println!(
        "{:<32}{:>14}",
        "context assembly (500 budget)",
        format!("{context_ms:.1} ms, {} tokens", context.tokens_used)
    );
    println!(
        "{:<32}{:>14}",
        "graph neighborhood (depth 2)",
        format!("{graph_ms:.1} ms")
    );
    println!(
        "{:<32}{:>14}",
        "backup 1000 memories",
        format!("{backup_ms:.1} ms, {backup_bytes} bytes")
    );
    let total_ms = millis(harness_started.elapsed());
    println!("{:<32}{:>14}", "total harness", format!("{total_ms:.1} ms"));

    assert!(
        harness_started.elapsed() < Duration::from_secs(60),
        "harness took {total_ms:.1} ms, over the 60 s budget"
    );
}

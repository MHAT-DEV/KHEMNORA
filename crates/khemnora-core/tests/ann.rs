//! ANN index correctness, lifecycle, fallback and retrieval-quality tests.

use khemnora_core::ann::MIN_VECTORS;
use khemnora_core::embedding::Embedder;
use khemnora_core::evaluation::ranking_metrics;
use khemnora_core::{HashingEmbedder, MemoryKind, NewMemory, RetrievalQuery, Store};
use rusqlite::Connection;
use tempfile::TempDir;

fn store() -> Store {
    let mut store = Store::open_in_memory().expect("open");
    store.migrate().expect("migrate");
    store
}

/// ANN is opt-in; tests that exercise it say so explicitly.
fn ann_text(text: impl Into<String>) -> RetrievalQuery {
    RetrievalQuery {
        use_ann: true,
        ..RetrievalQuery::for_text(text)
    }
}

fn seed(store: &mut Store, count: usize) -> Vec<String> {
    let mut ids = Vec::with_capacity(count);
    let languages = [
        "SQLite vector retrieval memory",
        "ภาษาไทย ความจำ การค้นหา",
        "记忆 检索 向量 数据库",
        "mixed Thai ภาษาไทย and English retrieval",
    ];
    for index in 0..count {
        let mut new = NewMemory::new(
            MemoryKind::ALL[index % MemoryKind::ALL.len()],
            format!(
                "{} needle{index} topic{}",
                languages[index % languages.len()],
                index % 17
            ),
        );
        new.tags = vec![format!("topic-{}", index % 17), "ann".to_string()];
        ids.push(store.create_memory(&new, "test").expect("memory").id);
    }
    ids
}

#[test]
fn build_search_and_verify() {
    let mut store = store();
    seed(&mut store, 2_000);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");

    let before = store.ann_status(&embedder).expect("status");
    assert!(!before.present);
    // The default is the exact scan, with no ANN attempt at all.
    let default_result = store
        .hybrid_search(&RetrievalQuery::for_text("SQLite retrieval"), &embedder)
        .expect("default search");
    assert!(!default_result.ann_used);
    assert!(default_result.ann_fallback.is_none());

    // Explicitly requesting ANN without an index falls back to exact.
    let result = store
        .hybrid_search(&ann_text("SQLite retrieval"), &embedder)
        .expect("search without ANN");
    assert!(!result.ann_used);
    assert!(result.ann_fallback.is_some());

    let report = store.rebuild_ann(&embedder).expect("build");
    assert!(report.built);
    assert!(report.nlist >= 16);
    let status = store.ann_status(&embedder).expect("status");
    assert!(
        status.present && status.consistent && !status.stale,
        "{status:?}"
    );

    let verification = store.verify_ann(&embedder).expect("verify");
    assert!(verification.ok, "{verification:?}");
    assert!(verification.sampled > 0);

    let result = store
        .hybrid_search(&ann_text("SQLite retrieval"), &embedder)
        .expect("ANN search");
    assert!(result.ann_used, "{result:?}");
    assert!(result.ann_nprobe >= 1);
    assert!(result.ann_scanned > 0);
    assert!(result.ann_scanned < 2_000, "ANN scanned everything");
}

#[test]
fn ann_does_not_bypass_metadata_filters() {
    let mut store = store();
    seed(&mut store, 1_000);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");

    let result = store
        .hybrid_search(
            &RetrievalQuery {
                tag: Some("topic-3".to_string()),
                use_ann: true,
                ..RetrievalQuery::for_text("memory retrieval")
            },
            &embedder,
        )
        .expect("filtered ANN search");
    assert!(result.ann_used);
    for hit in &result.hits {
        assert!(
            hit.memory.tags.iter().any(|tag| tag == "topic-3"),
            "ANN returned a memory outside the tag filter: {}",
            hit.memory.id
        );
    }
}

#[test]
fn stale_missing_and_corrupt_indexes_fall_back_to_exact() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    seed(&mut store, MIN_VECTORS + 200);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");

    // Stale: a new memory is pending in the dirty set.
    store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "fresh memory"),
            "test",
        )
        .expect("memory");
    let stale = store
        .hybrid_search(&ann_text("retrieval"), &embedder)
        .expect("search");
    assert!(!stale.ann_used);
    assert!(stale.ann_fallback.unwrap_or_default().contains("pending"));

    store.reindex(&embedder).expect("reindex");
    assert!(
        store
            .hybrid_search(&ann_text("retrieval"), &embedder)
            .expect("search")
            .ann_used
    );

    // Corrupt one centroid: the query must still work through the exact scan.
    {
        let raw = Connection::open(&path).expect("raw connection");
        raw.execute(
            "UPDATE ann_centroids SET vector = x'00' WHERE list_id = 1",
            [],
        )
        .expect("corrupt");
    }
    let corrupted = store
        .hybrid_search(&ann_text("retrieval"), &embedder)
        .expect("search");
    assert!(!corrupted.ann_used);
    assert!(!store.verify_ann(&embedder).expect("verify").ok);

    // Missing index after an explicit drop.
    store.drop_ann().expect("drop");
    let missing = store
        .hybrid_search(&ann_text("retrieval"), &embedder)
        .expect("search");
    assert!(!missing.ann_used);
    assert!(missing.ann_fallback.unwrap_or_default().contains("no ANN"));
}

#[test]
fn updates_and_deletes_keep_assignments_consistent() {
    let mut store = store();
    seed(&mut store, 600);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");
    let meta = store.ann_status(&embedder).unwrap().meta.unwrap();

    // Update one memory, then reindex: one assignment is rewritten.
    let id = store
        .list_memories(&khemnora_core::MemoryFilter {
            limit: 1,
            ..Default::default()
        })
        .unwrap()[0]
        .id
        .clone();
    store
        .update_memory(
            &id,
            &khemnora_core::MemoryPatch {
                content: Some("completely different content about submarines".to_string()),
                ..Default::default()
            },
            "test",
        )
        .unwrap();
    store.reindex(&embedder).expect("incremental");
    let status = store.ann_status(&embedder).expect("status");
    assert!(status.consistent, "{status:?}");

    // Delete one memory: the assignment cascades.
    store.delete_memory(&id, "test").expect("delete");
    store.reindex(&embedder).expect("reindex delete");
    let status = store.ann_status(&embedder).expect("status");
    assert!(status.consistent, "{status:?}");
    assert_eq!(status.meta.unwrap().generation, meta.generation);
}

#[test]
fn model_mismatch_and_failed_rebuild_leave_the_old_index() {
    #[derive(Debug)]
    struct OtherModel(HashingEmbedder);
    impl Embedder for OtherModel {
        fn model_id(&self) -> &str {
            "other-model-v9"
        }
        fn dimensions(&self) -> usize {
            self.0.dimensions()
        }
        fn embed(&self, text: &str) -> Vec<f32> {
            self.0.embed(text)
        }
    }
    #[derive(Debug)]
    struct ZeroEmbedder;
    impl Embedder for ZeroEmbedder {
        fn model_id(&self) -> &str {
            "zero"
        }
        fn dimensions(&self) -> usize {
            0
        }
        fn embed(&self, _text: &str) -> Vec<f32> {
            Vec::new()
        }
    }

    let mut store = store();
    seed(&mut store, 500);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");
    let generation = store
        .ann_status(&embedder)
        .unwrap()
        .meta
        .unwrap()
        .generation;

    let other = OtherModel(HashingEmbedder::default());
    let mismatch = store
        .hybrid_search(&ann_text("retrieval"), &other)
        .expect("search");
    assert!(!mismatch.ann_used);

    // A rejected rebuild fails before the transaction; the old index stays.
    assert!(store.rebuild_ann(&ZeroEmbedder).is_err());
    let status = store.ann_status(&embedder).expect("status");
    assert!(status.consistent, "{status:?}");
    assert_eq!(status.meta.unwrap().generation, generation);

    // A successful rebuild advances the generation.
    store.rebuild_ann(&embedder).expect("rebuild");
    let rebuilt = store.ann_status(&embedder).unwrap().meta.unwrap();
    assert_eq!(rebuilt.generation, generation + 1);
}

#[test]
fn a_mid_rebuild_failure_rolls_back_to_the_previous_index() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    seed(&mut store, 600);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");
    let generation = store
        .ann_status(&embedder)
        .unwrap()
        .meta
        .unwrap()
        .generation;

    // Corrupt one stored vector so assignment cannot cover every embedding.
    {
        let raw = Connection::open(&path).expect("raw connection");
        raw.execute(
            "UPDATE memory_embeddings SET vector = x'00' \
             WHERE rowid = (SELECT MIN(rowid) FROM memory_embeddings)",
            [],
        )
        .expect("corrupt embedding");
    }
    assert!(
        store.rebuild_ann(&embedder).is_err(),
        "rebuild accepted a short vector"
    );
    let status = store.ann_status(&embedder).expect("status");
    assert!(status.present, "the previous index was lost: {status:?}");
    assert_eq!(status.meta.unwrap().generation, generation);
}

#[test]
fn backup_and_restore_keep_the_ann_index_usable() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let backup = dir.path().join("backup.db");
    let target = dir.path().join("restored").join("vault.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    seed(&mut store, 600);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");
    store.backup(&backup).expect("backup");
    drop(store);

    khemnora_core::backup::restore_database(&target, &backup).expect("restore");
    let mut restored = Store::open(&target).expect("open restored");
    restored.migrate().expect("migrate restored");
    let status = restored.ann_status(&embedder).expect("status");
    assert!(status.consistent, "{status:?}");
    let result = restored
        .hybrid_search(&ann_text("memory retrieval"), &embedder)
        .expect("search restored");
    assert!(result.ann_used);
}

#[test]
fn encrypted_vault_can_build_and_query_ann() {
    let key = [9u8; 32];
    let dir = TempDir::new().expect("tempdir");
    let mut store =
        Store::open_with_key(&dir.path().join("vault.db"), &key).expect("open encrypted");
    store.migrate().expect("migrate");
    seed(&mut store, 500);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");
    let result = store
        .hybrid_search(&ann_text("ภาษาไทย ความจำ"), &embedder)
        .expect("search");
    assert!(result.ann_used);
    assert!(!result.hits.is_empty());
}

#[test]
fn ann_recall_against_known_needles() {
    let mut store = store();
    let ids = seed(&mut store, 2_000);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");

    let mut exact_recall = 0.0;
    let mut ann_recall = 0.0;
    let mut agreement = 0.0;
    let samples = 20;
    for sample in 0..samples {
        let index = sample * ids.len() / samples;
        let relevant = vec![ids[index].clone()];
        let query = format!("needle{index}");
        let exact = store
            .hybrid_search(
                &RetrievalQuery {
                    use_ann: false,
                    ..RetrievalQuery::for_text(&query).with_limit(10)
                },
                &embedder,
            )
            .expect("exact");
        let approximate = store
            .hybrid_search(&ann_text(&query).with_limit(10), &embedder)
            .expect("ann");
        assert!(approximate.ann_used, "{approximate:?}");
        let exact_ids: Vec<String> = exact.hits.iter().map(|hit| hit.memory.id.clone()).collect();
        let ann_ids: Vec<String> = approximate
            .hits
            .iter()
            .map(|hit| hit.memory.id.clone())
            .collect();
        exact_recall += ranking_metrics(&exact_ids, &relevant, 10).recall;
        ann_recall += ranking_metrics(&ann_ids, &relevant, 10).recall;
        agreement += ranking_metrics(&ann_ids, &exact_ids, 10).recall;
    }
    exact_recall /= samples as f64;
    ann_recall /= samples as f64;
    agreement /= samples as f64;
    println!(
        "needle recall@10: exact {exact_recall:.3}, ANN {ann_recall:.3}, agreement {agreement:.3}"
    );
    assert!(
        ann_recall + 0.05 >= exact_recall,
        "ANN recall regressed against exact: {ann_recall} vs {exact_recall}"
    );
    assert!(ann_recall >= 0.9, "ANN recall@10 is too low: {ann_recall}");
}

#[test]
fn recall_tuning_across_nprobe() {
    let mut store = store();
    seed(&mut store, 2_000);
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    store.rebuild_ann(&embedder).expect("build");
    let nlist = store.ann_status(&embedder).unwrap().meta.unwrap().nlist as usize;

    let queries = [
        "SQLite vector retrieval",
        "ภาษาไทย ความจำ",
        "记忆 检索",
        "mixed English and Thai",
        "needle1234",
        "topic7 memory",
    ];
    let exact: Vec<Vec<String>> = queries
        .iter()
        .map(|query| {
            store
                .hybrid_search(
                    &RetrievalQuery {
                        use_ann: false,
                        ..RetrievalQuery::for_text(*query).with_limit(10)
                    },
                    &embedder,
                )
                .unwrap()
                .hits
                .iter()
                .map(|hit| hit.memory.id.clone())
                .collect()
        })
        .collect();

    for nprobe in [2, 4, 6, 8, 12, 16, nlist / 4, nlist / 2] {
        store.set_ann_nprobe(nprobe.max(1)).expect("nprobe");
        let mut recall = 0.0;
        for (query, relevant) in queries.iter().zip(exact.iter()) {
            let result = store
                .hybrid_search(&ann_text(*query).with_limit(10), &embedder)
                .expect("ann");
            let ranked: Vec<String> = result
                .hits
                .iter()
                .map(|hit| hit.memory.id.clone())
                .collect();
            recall += ranking_metrics(&ranked, relevant, 10).recall;
        }
        recall /= queries.len() as f64;
        let last = store
            .hybrid_search(&ann_text(queries[0]).with_limit(10), &embedder)
            .expect("ann");
        println!(
            "nprobe {nprobe:>3} of {nlist}: recall@10 {recall:.3} \
             (used {}, scanned {}, added {}, fallback {:?})",
            last.ann_used, last.ann_scanned, last.ann_added, last.ann_fallback
        );
    }
}

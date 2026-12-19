use khemnora_core::{HashingEmbedder, IndexReport, MemoryKind, NewMemory, Store};
use tempfile::TempDir;

fn open_temp_store() -> (TempDir, Store) {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    (dir, store)
}

fn create(store: &mut Store, content: &str) {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory");
}

#[test]
fn empty_vault_indexes_to_zero() {
    let (_dir, mut store) = open_temp_store();
    let embedder = HashingEmbedder::default();
    assert_eq!(store.reindex(&embedder).unwrap(), IndexReport::default());
    assert_eq!(
        store.rebuild_index(&embedder).unwrap(),
        IndexReport::default()
    );
}

#[test]
fn reindex_is_incremental_across_calls() {
    let (_dir, mut store) = open_temp_store();
    create(&mut store, "Rust ownership prevents data races");
    create(&mut store, "SQLite FTS5 powers search");
    create(&mut store, "memory persists across sessions");
    let embedder = HashingEmbedder::default();

    let first = store.reindex(&embedder).unwrap();
    assert_eq!(
        first,
        IndexReport {
            memories_scanned: 3,
            fts_updated: 3,
            embeddings_updated: 3,
        }
    );

    let second = store.reindex(&embedder).unwrap();
    assert_eq!(
        second,
        IndexReport {
            memories_scanned: 3,
            fts_updated: 0,
            embeddings_updated: 0,
        }
    );

    let rebuilt = store.rebuild_index(&embedder).unwrap();
    assert_eq!(
        rebuilt,
        IndexReport {
            memories_scanned: 3,
            fts_updated: 3,
            embeddings_updated: 3,
        }
    );
}

#[test]
fn archived_memories_are_scanned() {
    let (_dir, mut store) = open_temp_store();
    create(&mut store, "active memory");
    let archived = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "archived memory"),
            "test",
        )
        .expect("create memory");
    store.archive_memory(&archived.id, "test").expect("archive");

    let report = store.reindex(&HashingEmbedder::default()).unwrap();
    assert_eq!(report.memories_scanned, 2);
    assert_eq!(report.fts_updated, 2);
    assert_eq!(report.embeddings_updated, 2);
}

//! Bounded operational stress and recovery checks.
//!
//! These are short, deterministic tests of connection lifecycle, interrupted
//! transactions, WAL hygiene and sustained local work. They are not a substitute
//! for an hours-long soak test; the release report says so explicitly.

use khemnora_core::{MemoryFilter, MemoryKind, MemoryPatch, NewMemory, Store, VerificationStatus};
use tempfile::TempDir;

fn memory(content: &str) -> NewMemory {
    NewMemory::new(MemoryKind::Semantic, content)
}

#[test]
fn uncommitted_wal_transaction_rolls_back_and_vault_reopens() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    let memory = store
        .create_memory(&memory("survives an interrupted writer"), "user")
        .expect("memory");
    drop(store);

    // A second process starts a write and disappears without COMMIT.
    {
        let conn = rusqlite::Connection::open(&path).expect("raw connection");
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             BEGIN IMMEDIATE;
             CREATE TABLE crash_probe (id INTEGER);
             INSERT INTO crash_probe VALUES (1);",
        )
        .expect("uncommitted write");
        // Dropping without commit is what recovery sees after a crash.
    }

    let mut reopened = Store::open(&path).expect("reopen");
    reopened.migrate().expect("migrate after interruption");
    assert_eq!(reopened.quick_check().unwrap(), "ok");
    let raw = rusqlite::Connection::open(&path).expect("read connection");
    let probe: bool = raw
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'crash_probe')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!probe, "uncommitted table must not survive");
    assert_eq!(
        reopened.get_memory(&memory.id).unwrap().unwrap().content,
        "survives an interrupted writer"
    );
    assert!(reopened.audit_head().unwrap() > 0);
}

#[test]
fn repeated_open_write_checkpoint_close_is_bounded() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    {
        let mut store = Store::open(&path).expect("open");
        store.migrate().expect("migrate");
    }
    for index in 0..25 {
        let mut store = Store::open(&path).expect("reopen");
        store
            .create_memory(&memory(&format!("connection cycle {index}")), "user")
            .expect("write");
        if index % 5 == 0 {
            let (busy, _, _) = store.checkpoint_wal().expect("checkpoint");
            assert_eq!(busy, 0, "no other reader, checkpoint must not be busy");
        }
    }
    let store = Store::open(&path).expect("final open");
    let count = store
        .list_memories(&MemoryFilter {
            limit: 100,
            ..MemoryFilter::default()
        })
        .unwrap()
        .len();
    assert_eq!(count, 25);
    assert_eq!(store.quick_check().unwrap(), "ok");
}

#[test]
fn bounded_soak_keeps_revisions_and_search_consistent() {
    let mut store = Store::open_in_memory().expect("store");
    store.migrate().expect("migrate");
    let mut created = Vec::new();
    for index in 0..300 {
        let mut new = memory(&format!("sustained fact {index} shared"));
        if index % 7 == 0 {
            new.verification = VerificationStatus::UserProvided;
        }
        created.push(store.create_memory(&new, "user").expect("create").id);
    }
    for (index, id) in created.iter().enumerate().take(300) {
        if index % 5 == 0 {
            store
                .update_memory(
                    id,
                    &MemoryPatch {
                        importance: Some(0.4),
                        change_note: Some("bounded soak update".to_string()),
                        ..MemoryPatch::default()
                    },
                    "user",
                )
                .expect("update");
        }
        let hits = store.search_memories("shared", 5).expect("search");
        assert!(!hits.is_empty());
    }
    let stats = store.stats().unwrap();
    assert_eq!(stats.memories_total, 300);
    assert_eq!(stats.revisions, 300 + 60);
    assert_eq!(store.quick_check().unwrap(), "ok");
    let revisions = store.memory_revisions(&created[0]).unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].change_kind, "update");
}

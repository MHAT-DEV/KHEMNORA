//! Phase 11 schema, encryption, backup and concurrency compatibility.
//!
//! These tests use only public APIs plus a raw SQLite connection to inspect the
//! migrated schema. They assert that the additive migration preserves the
//! Phase 1-10 tables and that Phase 11 data survives encryption and restore.

use std::sync::{Arc, Barrier};
use std::thread;

use khemnora_core::{
    backup, migrations, MemoryKind, NewClaim, NewEntity, NewMemory, Store, VerificationStatus,
};
use rusqlite::Connection;
use tempfile::TempDir;

fn vault_path(dir: &TempDir) -> std::path::PathBuf {
    dir.path().join("vault").join("khemnora.db")
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
    .expect("query table")
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("prepare table_info");
    let mut rows = stmt.query([]).expect("query table_info");
    while let Some(row) = rows.next().expect("table_info row") {
        let name: String = row.get(1).expect("column name");
        if name == column {
            return true;
        }
    }
    false
}

fn integrity_is_clean(conn: &Connection) {
    let check: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .expect("quick_check");
    assert_eq!(check, "ok");
    let mut stmt = conn
        .prepare("PRAGMA foreign_key_check")
        .expect("prepare fk");
    let mut rows = stmt.query([]).expect("run fk");
    assert!(
        rows.next().expect("fk row").is_none(),
        "foreign key violation"
    );
}

#[test]
fn migration_v7_is_additive_and_keeps_existing_tables() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let mut store = Store::open(&path).expect("open");
    let outcome = store.migrate().expect("migrate");
    assert_eq!(outcome.current_version, migrations::latest_version());
    // Later migrations (Evolution adds v8) must keep the v7 schema intact.
    assert!(migrations::latest_version() >= 7);

    // Existing Phase 1-10 APIs still work on the new schema.
    let mut memory = NewMemory::new(MemoryKind::Semantic, "Acme had 120 employees in 2024");
    memory.verification = VerificationStatus::UserProvided;
    let memory = store.create_memory(&memory, "test").expect("memory");
    let entity = store
        .create_entity(&NewEntity::new("Acme", "organization"), "test")
        .expect("entity");
    store
        .link_memory_entity(&memory.id, &entity.id, "subject", "test")
        .expect("link");
    store
        .add_claim(
            &NewClaim::new("Acme", "employees", "120")
                .with_memory(&memory.id)
                .with_entity_subject(&entity.id)
                .with_number(120.0, "people"),
            "test",
        )
        .expect("claim");
    drop(store);

    let conn = Connection::open(&path).expect("inspect");
    for table in [
        "documents",
        "memories",
        "memory_sources",
        "memory_revisions",
        "audit_log",
        "entities",
        "entity_aliases",
        "memory_entities",
        "relationships",
        "memory_links",
        "claims",
        "claim_evidence",
        "source_reliability",
        "knowledge_relations",
        "consolidation_proposals",
        "consolidation_history",
        "entity_merge_history",
        "knowledge_jobs",
    ] {
        assert!(table_exists(&conn, table), "missing table {table}");
    }
    for (table, column) in [
        ("entities", "merged_into"),
        ("entities", "merged_at"),
        ("entity_aliases", "alias_kind"),
        ("entity_aliases", "language"),
        ("entity_aliases", "confidence"),
        ("entity_aliases", "source_memory_id"),
        ("memory_entities", "confidence"),
        ("memory_entities", "provenance_json"),
        ("claims", "valid_from"),
        ("claims", "valid_to"),
        ("claims", "tx_from"),
        ("claims", "tx_to"),
        ("claims", "subject_key"),
    ] {
        assert!(
            column_exists(&conn, table, column),
            "missing column {table}.{column}"
        );
    }
    integrity_is_clean(&conn);
}

#[test]
fn encrypted_vault_stores_and_reopens_phase11_data() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let key = [7u8; 32];

    let claim_id = {
        let mut store = Store::open_with_key(&path, &key).expect("encrypted open");
        store.migrate().expect("migrate");
        let claim = store
            .add_claim(
                &NewClaim::new("Bangkok", "population", "10 million"),
                "test",
            )
            .expect("claim");
        store
            .set_source_reliability("document:census", 0.9, "official census", 1, "test")
            .expect("reliability");
        claim.id
    };

    let store = Store::open_with_key(&path, &key).expect("reopen encrypted");
    let claim = store
        .get_claim(&claim_id)
        .expect("read claim")
        .expect("claim exists");
    assert_eq!(claim.subject_text, "Bangkok");
    let (reliability, basis) = store
        .effective_source_reliability("document:census")
        .expect("reliability");
    assert_eq!(reliability, Some(0.9));
    assert_eq!(basis, "official census");
    let (unknown, basis) = store
        .effective_source_reliability("document:unknown")
        .expect("unknown reliability");
    assert_eq!(unknown, None);
    assert_eq!(basis, "unknown");
}

#[test]
fn backup_and_restore_preserve_phase11_data() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    let backup_path = dir.path().join("vault.backup.db");
    let restored_path = dir.path().join("restored").join("khemnora.db");
    let key = [9u8; 32];

    let claim_id = {
        let mut store = Store::open_with_key(&path, &key).expect("open");
        store.migrate().expect("migrate");
        let claim = store
            .add_claim(&NewClaim::new("Acme", "employees", "120"), "test")
            .expect("claim");
        store.backup(&backup_path).expect("backup");
        store.verify_backup(&backup_path).expect("verify backup");
        claim.id
    };

    let outcome =
        backup::restore_database_with_key(&restored_path, &backup_path, &key).expect("restore");
    assert_eq!(outcome.schema_version, migrations::latest_version());
    let store = Store::open_with_key(&restored_path, &key).expect("open restored");
    assert!(store.get_claim(&claim_id).expect("read").is_some());
}

#[test]
fn concurrent_writers_append_claims_without_loss() {
    let dir = TempDir::new().expect("tempdir");
    let path = vault_path(&dir);
    {
        let mut store = Store::open(&path).expect("open");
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
            let mut store = Store::open(&path).expect("thread open");
            barrier.wait();
            for index in 0..per_writer {
                store
                    .add_claim(
                        &NewClaim::new(format!("subject-{writer}"), "index", format!("{index}")),
                        "test",
                    )
                    .expect("concurrent claim");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("writer");
    }

    let store = Store::open(&path).expect("reopen");
    let claims = store.list_claims(None, 1000).expect("list");
    assert_eq!(claims.len(), writers * per_writer);
}

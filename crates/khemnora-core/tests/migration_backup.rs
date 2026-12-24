//! Migration validation and backup/restore integration tests.
//!
//! Legacy vaults are built with raw SQL from the historical migration files,
//! then opened through the public `Store` API to prove that the upgrade path
//! preserves authoritative data and that derived indexes can be rebuilt.

use std::path::{Path, PathBuf};

use khemnora_core::backup;
use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    IndexReport, KhemnoraError, MemoryFilter, MemoryKind, MemoryPatch, NewDocument, NewEntity,
    NewMemory, NewRelationship, RetrievalQuery, Store,
};
use rusqlite::{params, Connection};
use tempfile::TempDir;

const MIGRATION_0001: &str = include_str!("../migrations/0001_initial.sql");
const MIGRATION_0002: &str = include_str!("../migrations/0002_entities_graph.sql");
const MIGRATION_0003: &str = include_str!("../migrations/0003_search_index.sql");

/// Build a legacy vault by applying historical SQL directly and recording the
/// versions a real database of that era would have in `schema_migrations`.
fn legacy_vault(
    dir: &TempDir,
    scripts: &[&str],
    versions: &[(i64, &str)],
    seed: impl FnOnce(&Connection),
) -> PathBuf {
    let path = dir.path().join("legacy.db");
    let conn = Connection::open(&path).expect("open legacy database");
    for script in scripts {
        conn.execute_batch(script).expect("apply legacy migration");
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            name       TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )
    .expect("create schema_migrations");
    for (version, name) in versions {
        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
            params![version, name, "2025-01-01T00:00:00.000Z"],
        )
        .expect("record legacy migration");
    }
    seed(&conn);
    drop(conn);
    path
}

fn table_exists(path: &Path, name: &str) -> bool {
    let conn = Connection::open(path).expect("inspect schema");
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master \
         WHERE type IN ('table', 'view') AND name = ?1)",
        [name],
        |row| row.get(0),
    )
    .expect("query sqlite_master")
}

fn row_count(path: &Path, table: &str) -> i64 {
    let conn = Connection::open(path).expect("inspect rows");
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("count rows")
}

// ---------------------------------------------------------------- migrations

#[test]
fn migration_v1_to_v3_preserves_memories() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(&dir, &[MIGRATION_0001], &[(1, "initial_schema")], |conn| {
        conn.execute_batch(
                "INSERT INTO memories (id, kind, content, abstraction, cue_anchors_json, \
                     confidence, verification, importance, created_at, updated_at, revision, \
                     metadata_json) \
                 VALUES ('legacy-memory-1', 'semantic', 'Legacy memory about Bangkok', \
                     'Bangkok legacy', '[\"legacy-cue\"]', 0.9, 'user_provided', 0.8, \
                     '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z', 1, \
                     '{\"origin\":\"legacy\"}'); \
                 INSERT INTO tags (name) VALUES ('legacy-tag'); \
                 INSERT INTO memory_tags (memory_id, tag_id) \
                     SELECT 'legacy-memory-1', id FROM tags WHERE name = 'legacy-tag'; \
                 INSERT INTO memory_revisions \
                     (memory_id, revision, change_kind, note, snapshot_json, changed_at) \
                 VALUES ('legacy-memory-1', 1, 'create', NULL, \
                     '{\"id\":\"legacy-memory-1\",\"kind\":\"semantic\",\
                     \"content\":\"Legacy memory about Bangkok\",\"abstraction\":\"Bangkok legacy\",\
                     \"cue_anchors\":[\"legacy-cue\"],\"confidence\":0.9,\
                     \"verification\":\"user_provided\",\"importance\":0.8,\
                     \"valid_from\":null,\"valid_to\":null,\
                     \"created_at\":\"2025-01-01T00:00:00.000Z\",\
                     \"updated_at\":\"2025-01-01T00:00:00.000Z\",\"archived_at\":null,\
                     \"revision\":1,\"tags\":[\"legacy-tag\"],\"metadata\":{\"origin\":\"legacy\"}}', \
                     '2025-01-01T00:00:00.000Z');",
            )
            .expect("seed v1 data");
    });

    let mut store = Store::open(&path).expect("open legacy vault");
    let outcome = store.migrate().expect("migrate v1 to latest");
    let latest = khemnora_core::migrations::latest_version();
    assert_eq!(outcome.applied, (2..=latest).collect::<Vec<_>>());
    assert_eq!(outcome.current_version, latest);
    assert_eq!(store.schema_version().unwrap(), latest);

    // Authoritative data survived untouched.
    let memory = store
        .get_memory("legacy-memory-1")
        .expect("read legacy memory")
        .expect("legacy memory exists");
    assert_eq!(memory.content, "Legacy memory about Bangkok");
    assert_eq!(memory.abstraction.as_deref(), Some("Bangkok legacy"));
    assert_eq!(memory.tags, vec!["legacy-tag".to_string()]);
    assert_eq!(memory.cue_anchors, vec!["legacy-cue".to_string()]);
    assert_eq!(memory.revision, 1);
    assert_eq!(memory.metadata["origin"], "legacy");
    let revisions = store.memory_revisions("legacy-memory-1").unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].revision, 1);

    // Tables introduced by migrations 2 and 3 now exist.
    for table in [
        "entities",
        "memory_fts",
        "memory_embeddings",
        "search_index",
    ] {
        assert!(table_exists(&path, table), "missing table {table}");
    }

    // Derived indexes rebuild from the preserved memory.
    let embedder = HashingEmbedder::default();
    let report = store.reindex(&embedder).expect("reindex after upgrade");
    assert_eq!(
        report,
        IndexReport {
            memories_scanned: 1,
            fts_updated: 1,
            embeddings_updated: 1,
        }
    );
    assert_eq!(row_count(&path, "memory_fts"), 1);
    assert_eq!(row_count(&path, "memory_embeddings"), 1);

    let result = store
        .hybrid_search(&RetrievalQuery::for_text("Bangkok"), &embedder)
        .expect("retrieve after upgrade");
    assert!(result.hits.iter().any(|hit| hit.memory.id == memory.id));
}

#[test]
fn migration_v2_to_v3_preserves_graph() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(
        &dir,
        &[MIGRATION_0001, MIGRATION_0002],
        &[(1, "initial_schema"), (2, "entities_graph")],
        |conn| {
            conn.execute_batch(
                "INSERT INTO memories (id, kind, content, created_at, updated_at) \
                 VALUES ('legacy-memory-2', 'project', 'Upgrade keeps graph edges', \
                     '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z'); \
                 INSERT INTO entities (id, name, normalized_name, entity_type, created_at, \
                     updated_at) VALUES \
                     ('legacy-entity-1', 'Bangkok', 'bangkok', 'place', \
                         '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z'), \
                     ('legacy-entity-2', 'Thailand', 'thailand', 'place', \
                         '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z'); \
                 INSERT INTO relationships (id, from_entity_id, to_entity_id, relation_type, \
                     confidence, source_memory_id, created_at, updated_at) \
                 VALUES ('legacy-rel-1', 'legacy-entity-2', 'legacy-entity-1', 'contains', 0.9, \
                     'legacy-memory-2', '2025-01-01T00:00:00.000Z', \
                     '2025-01-01T00:00:00.000Z'); \
                 INSERT INTO memory_entities (memory_id, entity_id, role) \
                 VALUES ('legacy-memory-2', 'legacy-entity-1', 'subject');",
            )
            .expect("seed v2 data");
        },
    );

    let mut store = Store::open(&path).expect("open legacy vault");
    let outcome = store.migrate().expect("migrate v2 to latest");
    let latest = khemnora_core::migrations::latest_version();
    assert_eq!(outcome.applied, (3..=latest).collect::<Vec<_>>());
    assert_eq!(outcome.current_version, latest);

    let bangkok = store
        .get_entity("legacy-entity-1")
        .expect("read entity")
        .expect("entity exists");
    assert_eq!(bangkok.name, "Bangkok");
    let relationships = store.relationships_for(&bangkok.id).unwrap();
    assert_eq!(relationships.len(), 1);
    assert_eq!(relationships[0].relation_type, "contains");
    assert_eq!(
        relationships[0].source_memory_id.as_deref(),
        Some("legacy-memory-2")
    );

    let neighborhood = store.graph_neighborhood(&bangkok.id, 2).unwrap();
    assert!(neighborhood
        .entities
        .iter()
        .any(|e| e.id == "legacy-entity-2"));
    assert_eq!(neighborhood.relationships.len(), 1);

    let linked = store.memory_entities("legacy-memory-2").unwrap();
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].id, bangkok.id);
    let memories = store.entity_memories(&bangkok.id, 10).unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0].id, "legacy-memory-2");

    assert!(store.validate_graph().unwrap().is_empty());
    assert!(table_exists(&path, "memory_fts"));

    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex after upgrade");
    let result = store
        .hybrid_search(&RetrievalQuery::for_text("graph"), &embedder)
        .expect("retrieve after upgrade");
    assert!(result
        .hits
        .iter()
        .any(|hit| hit.memory.id == "legacy-memory-2"));
}

#[test]
fn migration_v3_to_v4_adds_indexes_without_touching_data() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(
        &dir,
        &[MIGRATION_0001, MIGRATION_0002, MIGRATION_0003],
        &[
            (1, "initial_schema"),
            (2, "entities_graph"),
            (3, "search_index"),
        ],
        |conn| {
            conn.execute_batch(
                "INSERT INTO memories (id, kind, content, created_at, updated_at, revision) \
                 VALUES ('v3-memory', 'semantic', 'Survives the index migration', \
                     '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z', 1); \
                 INSERT INTO memory_revisions \
                     (memory_id, revision, change_kind, note, snapshot_json, changed_at) \
                 VALUES ('v3-memory', 1, 'create', NULL, \
                     '{\"id\":\"v3-memory\",\"kind\":\"semantic\",\
                     \"content\":\"Survives the index migration\",\"abstraction\":null,\
                     \"cue_anchors\":[],\"confidence\":0.5,\"verification\":\"unverified\",\
                     \"importance\":0.5,\"valid_from\":null,\"valid_to\":null,\
                     \"created_at\":\"2025-01-01T00:00:00.000Z\",\
                     \"updated_at\":\"2025-01-01T00:00:00.000Z\",\"archived_at\":null,\
                     \"revision\":1,\"tags\":[],\"metadata\":{}}', \
                     '2025-01-01T00:00:00.000Z');",
            )
            .expect("seed v3 data");
        },
    );

    let mut store = Store::open(&path).expect("open v3 vault");
    let outcome = store.migrate().expect("migrate v3 to latest");
    let latest = khemnora_core::migrations::latest_version();
    assert_eq!(outcome.applied, (4..=latest).collect::<Vec<_>>());
    assert_eq!(outcome.current_version, latest);

    // Authoritative records and history are untouched.
    let memory = store
        .get_memory("v3-memory")
        .expect("read memory")
        .expect("memory exists");
    assert_eq!(memory.content, "Survives the index migration");
    assert_eq!(store.memory_revisions("v3-memory").unwrap().len(), 1);
    assert_eq!(memory.revision, 1);

    // The new indexes exist.
    let conn = Connection::open(&path).expect("inspect schema");
    let index_exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master \
             WHERE type = 'index' AND name = 'idx_memories_active_updated')",
            [],
            |row| row.get(0),
        )
        .expect("query index");
    assert!(index_exists);

    // Rollback is a plain DROP INDEX: no data is involved.
    conn.execute_batch("DROP INDEX idx_memories_active_updated;")
        .expect("drop index");
    drop(conn);
    let reopened = Store::open(&path).expect("reopen after rollback");
    assert!(reopened.get_memory("v3-memory").unwrap().is_some());
    assert_eq!(
        reopened.schema_version().unwrap(),
        khemnora_core::migrations::latest_version()
    );
}

#[test]
fn migration_is_idempotent() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open store");

    let first = store.migrate().expect("first migrate");
    let latest = khemnora_core::migrations::latest_version();
    assert_eq!(first.applied, (1..=latest).collect::<Vec<_>>());
    assert_eq!(first.current_version, latest);

    let second = store.migrate().expect("second migrate");
    assert!(second.applied.is_empty());
    assert_eq!(second.current_version, latest);
    assert_eq!(store.schema_version().unwrap(), latest);
}

#[test]
fn migration_fresh_database_reaches_latest_in_one_pass() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("nested").join("vault.db");
    let mut store = Store::open(&path).expect("open fresh store");
    assert_eq!(store.schema_version().unwrap(), 0);

    let outcome = store.migrate().expect("migrate fresh database");
    let latest = khemnora_core::migrations::latest_version();
    assert_eq!(outcome.applied, (1..=latest).collect::<Vec<_>>());
    assert_eq!(outcome.current_version, latest);
    assert_eq!(store.schema_version().unwrap(), latest);
}

// ------------------------------------------------------------ backup/restore

fn tagged_memory(content: &str, tags: &[&str]) -> NewMemory {
    let mut memory = NewMemory::new(MemoryKind::Project, content);
    memory.tags = tags.iter().map(|tag| tag.to_string()).collect();
    memory.abstraction = Some(format!("summary: {content}"));
    memory
}

#[test]
fn backup_and_restore_preserve_vault_contents() {
    let dir = TempDir::new().expect("tempdir");
    let vault_path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&vault_path).expect("open vault");
    store.migrate().expect("migrate");

    let memory = store
        .create_memory(
            &tagged_memory("backed up memory", &["alpha", "beta"]),
            "test",
        )
        .expect("create memory");
    let patched = store
        .update_memory(
            &memory.id,
            &MemoryPatch {
                content: Some("backed up memory, revised".to_string()),
                change_note: Some("revision before backup".to_string()),
                ..Default::default()
            },
            "test",
        )
        .expect("update memory");

    let document = store
        .add_document(
            &NewDocument::new("notes", "source text for the memory"),
            "test",
        )
        .expect("add document");
    store
        .attach_source(
            &memory.id,
            Some(&document.id),
            Some("line 1"),
            Some("quote"),
            "test",
        )
        .expect("attach source");

    let bangkok = store
        .create_entity(&NewEntity::new("Bangkok", "place"), "test")
        .expect("create entity");
    let thailand = store
        .create_entity(&NewEntity::new("Thailand", "place"), "test")
        .expect("create entity");
    store
        .create_relationship(
            &NewRelationship::new(&thailand.id, "contains", &bangkok.id),
            "test",
        )
        .expect("create relationship");
    store
        .link_memory_entity(&memory.id, &bangkok.id, "subject", "test")
        .expect("link memory");

    let original_stats = store.stats().expect("stats before backup");
    let backup_path = dir.path().join("backups").join("snapshot.db");
    let bytes = store.backup(&backup_path).expect("backup vault");
    assert!(bytes > 0);
    backup::verify_backup(&backup_path).expect("verify backup");

    // Open the backup directly as a vault.
    {
        let restored = Store::open(&backup_path).expect("open backup as vault");
        let restored_stats = restored.stats().expect("stats after restore");
        assert_eq!(restored_stats, original_stats);

        let restored_memory = restored
            .get_memory(&memory.id)
            .expect("read restored memory")
            .expect("restored memory exists");
        assert_eq!(restored_memory.content, patched.content);
        assert_eq!(restored_memory.tags, vec!["alpha", "beta"]);
        assert_eq!(restored_memory.revision, 2);
        let revisions = restored.memory_revisions(&memory.id).unwrap();
        assert_eq!(revisions.len(), 2);
        assert_eq!(revisions[0].revision, 2);

        let sources = restored.memory_sources(&memory.id).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(
            sources[0].document_id.as_deref(),
            Some(document.id.as_str())
        );

        let relationships = restored.relationships_for(&bangkok.id).unwrap();
        assert_eq!(relationships.len(), 1);
        let entities = restored.memory_entities(&memory.id).unwrap();
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0].id, bangkok.id);
    }

    // Copy the backup to a different vault path and reopen it there.
    let copied_path = dir.path().join("restored").join("vault.db");
    std::fs::create_dir_all(copied_path.parent().unwrap()).unwrap();
    std::fs::copy(&backup_path, &copied_path).expect("copy backup");
    let copied = Store::open(&copied_path).expect("open copied vault");
    assert_eq!(copied.stats().unwrap(), original_stats);
    assert_eq!(
        copied.get_memory(&memory.id).unwrap().unwrap().content,
        patched.content
    );

    let filter = MemoryFilter {
        tag: Some("beta".to_string()),
        ..Default::default()
    };
    let tagged = copied.list_memories(&filter).unwrap();
    assert_eq!(tagged.len(), 1);
    assert_eq!(tagged[0].id, memory.id);
}

#[test]
fn backup_refuses_to_overwrite_existing_destination() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open vault");
    store.migrate().expect("migrate");
    store
        .create_memory(&tagged_memory("only once", &["tag"]), "test")
        .unwrap();

    let destination = dir.path().join("backup.db");
    let bytes = store.backup(&destination).expect("first backup");
    assert!(bytes > 0);

    let error = store
        .backup(&destination)
        .expect_err("second backup must refuse to overwrite");
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(std::fs::metadata(&destination).unwrap().len(), bytes);
}

#[test]
fn backup_while_another_connection_is_open_is_consistent() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open vault");
    store.migrate().expect("migrate");
    let first = store
        .create_memory(
            &tagged_memory("written by first connection", &["shared"]),
            "test",
        )
        .unwrap();

    // Second connection stays open for the whole backup, exercising WAL.
    let mut second = Store::open(&path).expect("open second connection");
    let second_memory = second
        .create_memory(
            &tagged_memory("written by second connection", &["shared"]),
            "test",
        )
        .unwrap();

    let destination = dir.path().join("wal-backup.db");
    let bytes = store.backup(&destination).expect("backup under WAL");
    assert!(bytes > 0);

    // The second connection is still usable after the snapshot.
    assert!(second.get_memory(&second_memory.id).unwrap().is_some());
    drop(second);

    backup::verify_backup(&destination).expect("verify WAL backup");
    let restored = Store::open(&destination).expect("open WAL backup");
    assert_eq!(restored.stats().unwrap().memories_total, 2);
    for memory in [&first, &second_memory] {
        let restored_memory = restored
            .get_memory(&memory.id)
            .expect("read restored memory")
            .expect("restored memory exists");
        assert_eq!(restored_memory.content, memory.content);
        assert_eq!(restored_memory.tags, vec!["shared".to_string()]);
    }
}

// --------------------------------------------------- backup/restore hardening

fn vault_with_memory(dir: &TempDir, name: &str, content: &str) -> (PathBuf, String) {
    let path = dir.path().join(name).join("khemnora.db");
    let mut store = Store::open(&path).expect("open vault");
    store.migrate().expect("migrate");
    let memory = store
        .create_memory(&tagged_memory(content, &["audit"]), "test")
        .expect("create memory");
    (path, memory.id)
}

#[test]
fn backup_publishes_atomically_and_leaves_no_temporary_file() {
    let dir = TempDir::new().expect("tempdir");
    let (vault, _) = vault_with_memory(&dir, "vault", "atomic backup");
    let store = Store::open(&vault).expect("open vault");
    let destination = dir.path().join("backups").join("snapshot.db");

    // A stale temporary file from an interrupted earlier backup must not block
    // or corrupt the next attempt.
    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
    std::fs::write(
        destination
            .parent()
            .unwrap()
            .join(".snapshot.db.backup-tmp-stale"),
        b"partial",
    )
    .unwrap();

    let bytes = store.backup(&destination).expect("backup");
    assert!(bytes > 0);
    backup::verify_backup(&destination).expect("verify published backup");

    let leftovers: Vec<_> = std::fs::read_dir(destination.parent().unwrap())
        .unwrap()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".snapshot.db.backup-tmp-")
                && entry.file_name().to_string_lossy() != ".snapshot.db.backup-tmp-stale"
        })
        .collect();
    assert!(leftovers.is_empty(), "temporary backup files remain");
}

#[test]
fn incomplete_or_corrupt_backup_is_rejected() {
    let dir = TempDir::new().expect("tempdir");
    let (vault, _) = vault_with_memory(&dir, "vault", "source of a good backup");
    let store = Store::open(&vault).expect("open vault");
    let good = dir.path().join("good.db");
    store.backup(&good).expect("good backup");

    let corrupt = dir.path().join("corrupt.db");
    std::fs::write(&corrupt, b"this is not sqlite").unwrap();
    assert!(backup::verify_backup(&corrupt).is_err());

    let incomplete = dir.path().join("incomplete.db");
    let bytes = std::fs::read(&good).unwrap();
    std::fs::write(&incomplete, &bytes[..bytes.len() / 2]).unwrap();
    assert!(backup::verify_backup(&incomplete).is_err());
}

#[test]
fn restore_replaces_vault_and_preserves_previous_one() {
    let dir = TempDir::new().expect("tempdir");
    let (source_vault, restored_id) = vault_with_memory(&dir, "source", "memory from backup");
    let source = Store::open(&source_vault).expect("open source");
    let backup_path = dir.path().join("restore-me.db");
    source.backup(&backup_path).expect("backup source");
    drop(source);

    let (target_vault, previous_id) = vault_with_memory(&dir, "target", "memory to be replaced");

    let outcome = backup::restore_database(&target_vault, &backup_path).expect("restore");
    assert_eq!(
        outcome.schema_version,
        khemnora_core::migrations::latest_version()
    );
    let preserved = outcome.preserved.expect("previous vault preserved");
    assert!(preserved.exists());

    let restored = Store::open(&target_vault).expect("open restored vault");
    assert!(restored.get_memory(&restored_id).unwrap().is_some());
    assert!(restored.get_memory(&previous_id).unwrap().is_none());

    let old = Store::open(&preserved).expect("open preserved vault");
    assert!(old.get_memory(&previous_id).unwrap().is_some());
    assert!(old.get_memory(&restored_id).unwrap().is_none());
}

#[test]
fn restore_into_a_fresh_vault_preserves_data_and_audit_chain() {
    let dir = TempDir::new().expect("tempdir");
    let (source_vault, restored_id) = vault_with_memory(&dir, "source", "audit survives restore");
    let source = Store::open(&source_vault).expect("open source");
    let source_stats = source.stats().expect("source stats");
    let backup_path = dir.path().join("fresh-restore.db");
    source.backup(&backup_path).expect("backup source");
    drop(source);

    // No database exists at the destination: this is a fresh-vault restore,
    // not a replacement, so there is nothing to preserve.
    let fresh = dir.path().join("fresh").join("khemnora.db");
    let outcome = backup::restore_database(&fresh, &backup_path).expect("restore fresh");
    assert!(outcome.preserved.is_none());
    assert_eq!(
        outcome.schema_version,
        khemnora_core::migrations::latest_version()
    );

    let restored = Store::open(&fresh).expect("open restored");
    assert!(restored.get_memory(&restored_id).unwrap().is_some());
    assert_eq!(
        restored.stats().unwrap().memories_total,
        source_stats.memories_total
    );
    let audit = restored.verify_audit(None, None).expect("verify audit");
    assert!(audit.ok, "{audit:?}");
}

#[test]
fn restore_rejects_bad_backup_without_touching_vault() {
    let dir = TempDir::new().expect("tempdir");
    let (target_vault, previous_id) = vault_with_memory(&dir, "target", "must survive");

    let corrupt = dir.path().join("corrupt.db");
    std::fs::write(&corrupt, b"not a database").unwrap();
    assert!(backup::restore_database(&target_vault, &corrupt).is_err());

    let store = Store::open(&target_vault).expect("vault still opens");
    assert!(store.get_memory(&previous_id).unwrap().is_some());
}

#[test]
fn restore_rejects_backup_from_a_newer_schema() {
    let dir = TempDir::new().expect("tempdir");
    let (target_vault, previous_id) = vault_with_memory(&dir, "target", "must survive newer");

    let newer = dir.path().join("newer.db");
    {
        let conn = Connection::open(&newer).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);
             CREATE TABLE memories (id TEXT PRIMARY KEY);
             INSERT INTO schema_migrations VALUES (99, 'future', '2030-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    let error = backup::restore_database(&target_vault, &newer).expect_err("newer schema refused");
    assert!(error.to_string().contains("newer"), "{error}");

    let store = Store::open(&target_vault).expect("vault still opens");
    assert!(store.get_memory(&previous_id).unwrap().is_some());
}

#[test]
fn restore_migrates_an_older_backup() {
    let dir = TempDir::new().expect("tempdir");
    let legacy = legacy_vault(
        &dir,
        &[MIGRATION_0001, MIGRATION_0002],
        &[(1, "initial_schema"), (2, "entities_graph")],
        |conn| {
            conn.execute_batch(
                "INSERT INTO memories (id, kind, content, created_at, updated_at) \
                 VALUES ('legacy-restore', 'semantic', 'restored from v2', \
                     '2025-01-01T00:00:00.000Z', '2025-01-01T00:00:00.000Z');",
            )
            .expect("seed legacy memory");
        },
    );
    let (target_vault, previous_id) = vault_with_memory(&dir, "target", "replaced by legacy");

    let outcome = backup::restore_database(&target_vault, &legacy).expect("restore legacy");
    assert_eq!(
        outcome.schema_version,
        khemnora_core::migrations::latest_version()
    );
    assert!(outcome.preserved.is_some());

    let restored = Store::open(&target_vault).expect("open migrated restore");
    assert!(restored.get_memory("legacy-restore").unwrap().is_some());
    assert!(restored.get_memory(&previous_id).unwrap().is_none());
    assert_eq!(
        restored.schema_version().unwrap(),
        khemnora_core::migrations::latest_version()
    );
}

#[test]
fn failed_restore_puts_the_previous_vault_back() {
    let dir = TempDir::new().expect("tempdir");
    let (target_vault, previous_id) = vault_with_memory(&dir, "target", "survives failed restore");

    // A structurally valid backup whose recorded schema is v2, but which
    // already contains the v3 FTS table: applying migration 3 must fail.
    let broken = dir.path().join("broken.db");
    {
        let conn = Connection::open(&broken).unwrap();
        conn.execute_batch(MIGRATION_0001).unwrap();
        conn.execute_batch(MIGRATION_0002).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);
             INSERT INTO schema_migrations VALUES (1, 'initial_schema', '2025-01-01T00:00:00Z');
             INSERT INTO schema_migrations VALUES (2, 'entities_graph', '2025-01-01T00:00:00Z');
             CREATE VIRTUAL TABLE memory_fts USING fts5(
                 memory_id UNINDEXED, content, abstraction, tags,
                 tokenize = 'unicode61 remove_diacritics 2');",
        )
        .unwrap();
    }

    let error = backup::restore_database(&target_vault, &broken).expect_err("restore must fail");
    assert!(
        error.to_string().contains("previous vault was put back"),
        "{error}"
    );

    let store = Store::open(&target_vault).expect("previous vault still opens");
    assert!(store.get_memory(&previous_id).unwrap().is_some());
}

#[test]
fn restore_refuses_while_another_connection_holds_the_vault() {
    let dir = TempDir::new().expect("tempdir");
    let (target_vault, previous_id) = vault_with_memory(&dir, "target", "held open");
    let (source_vault, _) = vault_with_memory(&dir, "source", "restore source");
    let source = Store::open(&source_vault).expect("open source");
    let backup_path = dir.path().join("in-use-backup.db");
    source.backup(&backup_path).expect("backup source");
    drop(source);

    let reader = Connection::open(&target_vault).expect("open reader");
    reader
        .execute_batch("BEGIN; SELECT COUNT(*) FROM memories;")
        .expect("hold a read transaction");

    let error = backup::restore_database(&target_vault, &backup_path)
        .expect_err("restore must refuse while the vault is open");
    assert!(error.to_string().contains("in use"), "{error}");

    reader.execute_batch("ROLLBACK").expect("release reader");
    drop(reader);

    let store = Store::open(&target_vault).expect("vault still opens");
    assert!(store.get_memory(&previous_id).unwrap().is_some());
}

#[test]
fn restore_refuses_an_orphan_wal_without_a_database() {
    let dir = TempDir::new().expect("tempdir");
    let (source_vault, _) = vault_with_memory(&dir, "source", "backup content");
    let source = Store::open(&source_vault).expect("open source");
    let backup_path = dir.path().join("orphan-backup.db");
    source.backup(&backup_path).expect("backup source");
    drop(source);

    let target_vault = dir.path().join("empty").join("khemnora.db");
    std::fs::create_dir_all(target_vault.parent().unwrap()).unwrap();
    std::fs::write(
        target_vault.with_file_name("khemnora.db-wal"),
        b"stray wal bytes",
    )
    .unwrap();

    let error = backup::restore_database(&target_vault, &backup_path)
        .expect_err("orphan sidecar must be refused");
    assert!(error.to_string().contains("sidecar"), "{error}");
    assert!(!target_vault.exists());
}

// --------------------------------------------------------- migration safety

#[test]
fn migration_refuses_a_vault_from_a_newer_build() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("newer.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (
                 version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);
             INSERT INTO schema_migrations VALUES (99, 'future', '2030-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    let error = Store::open(&path)
        .err()
        .expect("newer schema must be refused at open");
    assert!(error.to_string().contains("newer"), "{error}");
    let after = std::fs::read(&path).unwrap();
    assert_eq!(
        before, after,
        "an older build must not mutate a newer vault"
    );
    assert!(!path.with_file_name("newer.db-wal").exists());
}

#[test]
fn migration_refuses_a_corrupt_pre_migration_snapshot() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(&dir, &[MIGRATION_0001], &[(1, "initial_schema")], |_| {});
    let snapshot = path.with_file_name("legacy.db.pre-migrate-v1.bak");
    std::fs::write(&snapshot, b"not a database").unwrap();

    let mut store = Store::open(&path).expect("open legacy vault");
    let error = store.migrate().expect_err("corrupt snapshot must block");
    assert!(error.to_string().contains("not usable"), "{error}");
    assert_eq!(store.schema_version().unwrap(), 1);
    assert_eq!(std::fs::read(&snapshot).unwrap(), b"not a database");
}

#[test]
fn migration_refuses_a_pre_migration_snapshot_of_the_wrong_schema() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(&dir, &[MIGRATION_0001], &[(1, "initial_schema")], |_| {});
    let snapshot = path.with_file_name("legacy.db.pre-migrate-v1.bak");
    std::fs::copy(&path, &snapshot).unwrap();
    let conn = Connection::open(&snapshot).unwrap();
    conn.execute_batch("DELETE FROM schema_migrations;")
        .unwrap();
    drop(conn);

    let mut store = Store::open(&path).expect("open legacy vault");
    let error = store.migrate().expect_err("mismatched snapshot must block");
    assert!(error.to_string().contains("not the v1"), "{error}");
    assert_eq!(store.schema_version().unwrap(), 1);
}

#[test]
fn open_refuses_to_create_a_vault_over_an_interrupted_restore() {
    let dir = TempDir::new().expect("tempdir");
    let (vault, _) = vault_with_memory(&dir, "vault", "survives a crash");
    let preserved = vault.with_file_name("khemnora.db.pre-restore-crash");
    std::fs::copy(&vault, &preserved).unwrap();
    std::fs::remove_file(&vault).unwrap();
    let _ = std::fs::remove_file(vault.with_file_name("khemnora.db-wal"));
    let _ = std::fs::remove_file(vault.with_file_name("khemnora.db-shm"));

    let error = Store::open(&vault)
        .err()
        .expect("missing database after a restore must be refused");
    assert!(error.to_string().contains("interrupted restore"), "{error}");
    assert!(
        preserved.exists(),
        "the preserved vault must never be deleted"
    );
    assert!(!vault.exists(), "no empty vault may be created");
}

#[test]
fn open_refuses_to_create_a_vault_over_a_restore_journal() {
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("journal").join("khemnora.db");
    std::fs::create_dir_all(vault.parent().unwrap()).unwrap();
    let preserved = vault.with_file_name("khemnora.db.pre-restore-journal");
    let journal = vault.with_file_name("khemnora.db.restore-journal.json");
    std::fs::write(
        &journal,
        serde_json::json!({
            "schema": 1,
            "source": "backup.db",
            "preserved": preserved.display().to_string(),
            "started_at": "2026-01-01T00:00:00Z",
        })
        .to_string(),
    )
    .unwrap();

    let error = Store::open(&vault)
        .err()
        .expect("journal without a database must be refused");
    assert!(error.to_string().contains("interrupted restore"), "{error}");
    assert!(
        error.to_string().contains(&preserved.display().to_string()),
        "{error}"
    );
    assert!(!vault.exists());
}

#[test]
fn failed_restore_puts_the_vault_back_and_clears_the_journal() {
    let dir = TempDir::new().expect("tempdir");
    let (target, memory_id) = vault_with_memory(&dir, "target", "must survive");
    let broken = dir.path().join("broken").join("khemnora.db");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    {
        let conn = Connection::open(&broken).unwrap();
        conn.execute_batch(MIGRATION_0001).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                 version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);
             INSERT INTO schema_migrations VALUES (1, 'initial_schema', '2025-01-01T00:00:00Z');
             INSERT INTO schema_migrations VALUES (3, 'search_index', '2025-01-01T00:00:00Z');",
        )
        .unwrap();
    }

    let error = backup::restore_database(&target, &broken).expect_err("gap must abort");
    assert!(error.to_string().contains("put back"), "{error}");
    let store = Store::open(&target).expect("vault still opens");
    assert!(store.get_memory(&memory_id).unwrap().is_some());
    assert!(!target
        .with_file_name("khemnora.db.restore-journal.json")
        .exists());
}

#[test]
fn repeated_restore_keeps_every_preserved_vault() {
    let dir = TempDir::new().expect("tempdir");
    let (target, _) = vault_with_memory(&dir, "target", "first");
    let (source, source_memory) = vault_with_memory(&dir, "source", "second");
    let backup_path = dir.path().join("source-backup.db");
    Store::open(&source)
        .unwrap()
        .backup(&backup_path)
        .expect("backup");

    backup::restore_database(&target, &backup_path).expect("first restore");
    backup::restore_database(&target, &backup_path).expect("second restore");

    let store = Store::open(&target).unwrap();
    assert!(store.get_memory(&source_memory).unwrap().is_some());
    let preserved = backup::preserved_vaults(&target);
    assert!(preserved.len() >= 2, "preserved vaults: {preserved:?}");
    assert!(!target
        .with_file_name("khemnora.db.restore-journal.json")
        .exists());
}

#[test]
fn migration_rejects_a_gap_in_history() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(
        &dir,
        &[MIGRATION_0001],
        &[(1, "initial_schema"), (3, "search_index")],
        |_| {},
    );
    let mut store = Store::open(&path).expect("open gapped vault");
    let error = store.migrate().expect_err("gap must be refused");
    assert!(error.to_string().contains("gap"), "{error}");
}

#[test]
fn migration_rolls_back_when_foreign_keys_are_broken() {
    let dir = TempDir::new().expect("tempdir");
    let path = legacy_vault(
        &dir,
        &[MIGRATION_0001, MIGRATION_0002],
        &[(1, "initial_schema"), (2, "entities_graph")],
        |conn| {
            // Foreign keys are off by default on this raw connection, so this
            // orphan can exist in a damaged legacy vault.
            conn.pragma_update(None, "foreign_keys", "OFF").unwrap();
            conn.execute(
                "INSERT INTO memory_sources (memory_id, created_at) \
                 VALUES ('missing-memory', '2025-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
        },
    );
    let mut store = Store::open(&path).expect("open damaged vault");
    let error = store.migrate().expect_err("orphan must block migration");
    assert!(error.to_string().contains("foreign-key"), "{error}");
    assert_eq!(store.schema_version().unwrap(), 2);
    assert!(!table_exists(&path, "memory_fts"));
}

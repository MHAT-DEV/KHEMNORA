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
    let outcome = store.migrate().expect("migrate v1 to v3");
    assert_eq!(outcome.applied, vec![2, 3]);
    assert_eq!(outcome.current_version, 3);
    assert_eq!(store.schema_version().unwrap(), 3);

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
    let outcome = store.migrate().expect("migrate v2 to v3");
    assert_eq!(outcome.applied, vec![3]);
    assert_eq!(outcome.current_version, 3);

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
fn migration_is_idempotent() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open store");

    let first = store.migrate().expect("first migrate");
    assert_eq!(first.applied, vec![1, 2, 3]);
    assert_eq!(first.current_version, 3);

    let second = store.migrate().expect("second migrate");
    assert!(second.applied.is_empty());
    assert_eq!(second.current_version, 3);
    assert_eq!(store.schema_version().unwrap(), 3);
}

#[test]
fn migration_fresh_database_reaches_v3_in_one_pass() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("nested").join("vault.db");
    let mut store = Store::open(&path).expect("open fresh store");
    assert_eq!(store.schema_version().unwrap(), 0);

    let outcome = store.migrate().expect("migrate fresh database");
    assert_eq!(outcome.applied, vec![1, 2, 3]);
    assert_eq!(
        outcome.current_version,
        khemnora_core::migrations::latest_version()
    );
    assert_eq!(store.schema_version().unwrap(), 3);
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

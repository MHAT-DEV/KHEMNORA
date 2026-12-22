use khemnora_core::{
    backup, Config, MemoryFilter, MemoryKind, MemoryPatch, NewDocument, NewMemory, Store,
    VerificationStatus,
};
use tempfile::TempDir;

fn memory(content: &str) -> NewMemory {
    NewMemory::new(MemoryKind::Semantic, content)
}

fn open_temp_store() -> (TempDir, Store) {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let store = Store::open(&path).expect("open store");
    (dir, store)
}

#[test]
fn migrations_are_idempotent() {
    let (_dir, mut store) = open_temp_store();
    let latest = khemnora_core::migrations::latest_version();
    let first = store.migrate().expect("migrate");
    assert_eq!(first.applied, (1..=latest).collect::<Vec<_>>());
    assert_eq!(first.current_version, latest);
    assert_eq!(store.schema_version().unwrap(), latest);

    let second = store.migrate().expect("migrate again");
    assert!(second.applied.is_empty());
    assert_eq!(second.current_version, latest);
}

#[test]
fn stale_revision_is_rejected_and_history_is_preserved() {
    let (_dir, mut store) = open_temp_store();
    store.migrate().unwrap();
    let memory = store
        .create_memory(&memory("Concurrency-safe fact"), "user")
        .unwrap();
    let patch = MemoryPatch {
        content: Some("Concurrency-safe fact, corrected".to_string()),
        ..MemoryPatch::default()
    };
    let updated = store
        .update_memory_checked(&memory.id, &patch, memory.revision, "user")
        .unwrap();
    assert_eq!(updated.revision, memory.revision + 1);
    let error = store
        .update_memory_checked(&memory.id, &patch, memory.revision, "user")
        .unwrap_err();
    assert!(error.to_string().contains("expected"), "{error}");
    // The rejected write left no revision and no content change behind.
    let stored = store.get_memory(&memory.id).unwrap().unwrap();
    assert_eq!(stored.revision, updated.revision);
    assert_eq!(stored.content, "Concurrency-safe fact, corrected");
    assert_eq!(store.memory_revisions(&memory.id).unwrap().len(), 2);
}

#[test]
fn concurrent_writers_cannot_overwrite_each_other() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    let memory = store
        .create_memory(&memory("Shared memory"), "user")
        .expect("memory");
    let expected = memory.revision;
    let id = memory.id.clone();
    let initial_audit = store.audit_head().unwrap();

    // Each thread owns its own connection, exactly like separate agent
    // processes. All start from the same revision and race to update.
    let mut stores = Vec::new();
    for _ in 0..4 {
        stores.push(Store::open(&path).expect("second connection"));
    }
    let outcomes: Vec<bool> = std::thread::scope(|scope| {
        let handles: Vec<_> = stores
            .into_iter()
            .enumerate()
            .map(|(index, mut writer)| {
                let id = id.clone();
                scope.spawn(move || {
                    let patch = MemoryPatch {
                        content: Some(format!("Shared memory, writer {index}")),
                        ..MemoryPatch::default()
                    };
                    writer
                        .update_memory_checked(&id, &patch, expected, "agent")
                        .is_ok()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("writer thread"))
            .collect()
    });
    assert_eq!(outcomes.iter().filter(|success| **success).count(), 1);
    drop(store);

    let reopened = Store::open(&path).expect("reopen");
    let stored = reopened.get_memory(&id).unwrap().unwrap();
    assert_eq!(stored.revision, expected + 1);
    assert_eq!(reopened.memory_revisions(&id).unwrap().len(), 2);
    assert!(reopened.audit_head().unwrap() > initial_audit);
    assert_eq!(reopened.quick_check().unwrap(), "ok");
}

#[test]
fn memory_crud_and_revision_history() {
    let (_dir, mut store) = open_temp_store();
    store.migrate().unwrap();

    let mut new = memory("Rust ownership prevents data races");
    new.tags = vec!["rust".into(), "memory-safety".into(), "rust".into()];
    new.verification = VerificationStatus::UserProvided;
    new.confidence = 0.9;
    let created = store.create_memory(&new, "test").unwrap();
    assert_eq!(created.revision, 1);
    assert_eq!(created.tags, vec!["memory-safety", "rust"]);

    let fetched = store.get_memory(&created.id).unwrap().unwrap();
    assert_eq!(fetched, created);

    let patch = MemoryPatch {
        content: Some("Rust ownership prevents data races at compile time".into()),
        confidence: Some(0.95),
        tags: Some(vec!["rust".into()]),
        change_note: Some("clarified".into()),
        ..Default::default()
    };
    let updated = store.update_memory(&created.id, &patch, "test").unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.confidence, 0.95);
    assert_eq!(updated.tags, vec!["rust"]);

    let revisions = store.memory_revisions(&created.id).unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].revision, 2);
    assert_eq!(revisions[0].change_kind, "update");
    assert_eq!(revisions[0].note.as_deref(), Some("clarified"));
    assert_eq!(revisions[1].revision, 1);
    assert_eq!(revisions[1].change_kind, "create");
    assert_eq!(
        revisions[1].snapshot.content,
        "Rust ownership prevents data races"
    );

    let archived = store.archive_memory(&created.id, "test").unwrap();
    assert!(archived.archived_at.is_some());
    assert!(store
        .list_memories(&MemoryFilter::default())
        .unwrap()
        .is_empty());
    let with_archived = MemoryFilter {
        include_archived: true,
        ..Default::default()
    };
    assert_eq!(store.list_memories(&with_archived).unwrap().len(), 1);

    let restored = store.restore_memory(&created.id, "test").unwrap();
    assert!(restored.archived_at.is_none());

    assert!(store.delete_memory(&created.id, "test").unwrap());
    assert!(!store.delete_memory(&created.id, "test").unwrap());
    assert!(store.get_memory(&created.id).unwrap().is_none());
}

#[test]
fn documents_and_source_links() {
    let (_dir, mut store) = open_temp_store();
    store.migrate().unwrap();

    let doc = store
        .add_document(
            &NewDocument::new("notes.txt", "KHEMNORA stores knowledge"),
            "test",
        )
        .unwrap();
    assert_eq!(doc.content_hash.len(), 64);

    let mem = store
        .create_memory(&memory("KHEMNORA stores knowledge"), "test")
        .unwrap();
    let source = store
        .attach_source(
            &mem.id,
            Some(&doc.id),
            Some("line 1"),
            Some("KHEMNORA stores knowledge"),
            "test",
        )
        .unwrap();
    assert_eq!(source.document_id.as_deref(), Some(doc.id.as_str()));

    let sources = store.memory_sources(&mem.id).unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].locator.as_deref(), Some("line 1"));

    // Deleting the document keeps the source row but clears the document reference.
    assert!(store.delete_document(&doc.id, "test").unwrap());
    let sources = store.memory_sources(&mem.id).unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].document_id.is_none());
}

#[test]
fn filters_and_search_support_thai_and_english() {
    let (_dir, mut store) = open_temp_store();
    store.migrate().unwrap();

    let mut fact = memory("The capital of Thailand is Bangkok");
    fact.tags = vec!["geography".into()];
    store.create_memory(&fact, "test").unwrap();

    let mut thai = memory("เมืองหลวงของประเทศไทยคือกรุงเทพมหานคร");
    thai.kind = MemoryKind::Project;
    thai.tags = vec!["ภาษาไทย".into()];
    store.create_memory(&thai, "test").unwrap();

    let by_tag = MemoryFilter {
        tag: Some("geography".into()),
        ..Default::default()
    };
    let results = store.list_memories(&by_tag).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].content, "The capital of Thailand is Bangkok");

    let by_kind = MemoryFilter {
        kind: Some(MemoryKind::Project),
        ..Default::default()
    };
    assert_eq!(store.list_memories(&by_kind).unwrap().len(), 1);

    let english = store.search_memories("bangkok", 10).unwrap();
    assert_eq!(english.len(), 1);
    let thai_hits = store.search_memories("กรุงเทพ", 10).unwrap();
    assert_eq!(thai_hits.len(), 1);
    assert!(store.search_memories("   ", 10).is_err());
}

#[test]
fn validation_rejects_bad_records() {
    let (_dir, mut store) = open_temp_store();
    store.migrate().unwrap();

    assert!(store.create_memory(&memory("   "), "test").is_err());

    let mut bad_confidence = memory("fact");
    bad_confidence.confidence = 1.5;
    assert!(store.create_memory(&bad_confidence, "test").is_err());

    let mut bad_range = memory("fact");
    bad_range.valid_from = Some("2026-01-02T00:00:00Z".into());
    bad_range.valid_to = Some("2026-01-01T00:00:00Z".into());
    assert!(store.create_memory(&bad_range, "test").is_err());
}

#[test]
fn audit_log_records_changes() {
    let (_dir, mut store) = open_temp_store();
    store.migrate().unwrap();
    let mem = store
        .create_memory(&memory("audited fact"), "tester")
        .unwrap();
    store.archive_memory(&mem.id, "tester").unwrap();

    let entries = store.audit_entries(10).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].action, "memory.update");
    assert_eq!(entries[1].action, "memory.create");
    assert_eq!(entries[0].actor, "tester");
}

#[test]
fn backup_is_consistent_and_verifiable() {
    let (dir, mut store) = open_temp_store();
    store.migrate().unwrap();
    let mem = store
        .create_memory(&memory("survives backup"), "test")
        .unwrap();

    let dest = dir.path().join("backups").join("snapshot.db");
    let bytes = store.backup(&dest).unwrap();
    assert!(bytes > 0);
    backup::verify_backup(&dest).unwrap();

    let backup_store = Store::open(&dest).unwrap();
    let restored = backup_store.get_memory(&mem.id).unwrap().unwrap();
    assert_eq!(restored.content, "survives backup");

    // Never overwrite an existing backup.
    assert!(store.backup(&dest).is_err());
}

#[test]
fn data_persists_across_reopen() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("khemnora.db");
    let id = {
        let mut store = Store::open(&path).unwrap();
        store.migrate().unwrap();
        store
            .create_memory(&memory("persistent"), "test")
            .unwrap()
            .id
    };
    let store = Store::open(&path).unwrap();
    let mem = store.get_memory(&id).unwrap().unwrap();
    assert_eq!(mem.content, "persistent");
}

#[test]
fn config_roundtrip() {
    let dir = TempDir::new().unwrap();
    let config = Config {
        vault_dir: dir.path().join("vault"),
        default_actor: "tester".into(),
        ai: None,
        embedding: Default::default(),
        generation: Default::default(),
    };
    config.save().unwrap();
    let loaded = Config::load_from_dir(config.vault_dir.clone()).unwrap();
    assert_eq!(loaded, config);
    assert_eq!(loaded.database_path(), config.vault_dir.join("khemnora.db"));
    assert!(!loaded.is_initialized());
}

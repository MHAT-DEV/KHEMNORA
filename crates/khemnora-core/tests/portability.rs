//! Memory export/import: round-trip fidelity, duplicate handling, conflicts,
//! dry runs and format validation.

use khemnora_core::portability::{ImportOptions, MemoryExport};
use khemnora_core::{
    MemoryKind, MemoryPatch, NewDocument, NewEntity, NewMemory, Store, VerificationStatus,
};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn seeded_store() -> Store {
    let mut store = setup();
    let mut draft = NewMemory::new(MemoryKind::Semantic, "The deploy window is Friday.");
    draft.tags = vec!["ops".into(), "release".into()];
    draft.verification = VerificationStatus::UserProvided;
    let memory = store.create_memory(&draft, "test").expect("memory");
    let document = store
        .add_document(&NewDocument::new("Runbook", "Deploy on Friday."), "test")
        .expect("document");
    store
        .attach_source(
            &memory.id,
            Some(&document.id),
            Some("page 1"),
            Some("Deploy on Friday."),
            "test",
        )
        .expect("source");

    let patch = MemoryPatch {
        content: Some("The deploy window is Friday at noon.".to_string()),
        change_note: Some("clarified".to_string()),
        ..Default::default()
    };
    let memory = store
        .update_memory(&memory.id, &patch, "test")
        .expect("update");

    let entity = store
        .create_entity(&NewEntity::new("Deploy window", "concept"), "test")
        .expect("entity");
    store
        .link_memory_entity(&memory.id, &entity.id, "subject", "test")
        .expect("entity link");
    let other = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Rollback plan"),
            "test",
        )
        .expect("other memory");
    store
        .link_memories(&memory.id, &other.id, "related", "test")
        .expect("memory link");
    store
}

#[test]
fn export_import_round_trip_preserves_supported_provenance() {
    let source = seeded_store();
    let export = source.export_memories(false).expect("export");
    assert_eq!(export.format, "khemnora.memory-export");
    assert_eq!(export.version, 1);
    assert_eq!(export.memories.len(), 2);

    let mut target = setup();
    let report = target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("import");
    assert_eq!(report.imported_memories, 2);
    assert_eq!(report.skipped_total, 0, "{:?}", report.skipped);
    assert!(report.imported_sources >= 1);
    assert!(report.imported_revisions >= 1);
    assert!(report.imported_entity_links >= 1);
    assert!(report.imported_memory_links >= 1);

    let memory = export
        .memories
        .iter()
        .find(|record| record.sources.len() == 1)
        .map(|record| record.memory.clone())
        .expect("seeded memory");
    let imported = target.get_memory(&memory.id).unwrap().expect("imported");
    assert_eq!(imported.content, memory.content);
    assert_eq!(imported.kind, memory.kind);
    assert_eq!(imported.revision, memory.revision);
    assert_eq!(imported.verification, memory.verification);
    let mut expected_tags = memory.tags.clone();
    expected_tags.sort();
    let mut imported_tags = imported.tags.clone();
    imported_tags.sort();
    assert_eq!(imported_tags, expected_tags);

    let sources = target.memory_sources(&memory.id).expect("sources");
    assert_eq!(sources.len(), 1);
    let document_id = sources[0].document_id.as_deref().expect("document id");
    let document = target
        .get_document(document_id)
        .unwrap()
        .expect("document imported");
    assert_eq!(document.content, "Deploy on Friday.");
    assert_eq!(sources[0].locator.as_deref(), Some("page 1"));

    let revisions = target.memory_revisions(&memory.id).expect("revisions");
    assert_eq!(revisions.len(), 2);
    // Newest first.
    assert_eq!(revisions[0].change_kind, "update");
    assert_eq!(revisions[1].change_kind, "create");

    let entity_links = target
        .memory_entity_links(&memory.id)
        .expect("entity links");
    assert_eq!(entity_links.len(), 1);
    assert_eq!(entity_links[0].role, "subject");
    let entity = target
        .get_entity(&entity_links[0].entity_id)
        .unwrap()
        .expect("entity resolved by name");
    assert_eq!(entity.name, "Deploy window");

    let links = target.memory_links(&memory.id).expect("memory links");
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].link_type, "related");

    // Re-importing the same export is a no-op, not a duplicate.
    let again = target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("second import");
    assert_eq!(again.imported_memories, 0);
    assert_eq!(again.duplicate_memories, 2);
    assert_eq!(target.list_memories(&Default::default()).unwrap().len(), 2);
}

#[test]
fn conflicting_ids_are_refused_or_reported_explicitly() {
    let source = seeded_store();
    let mut export = source.export_memories(false).expect("export");
    let mut target = setup();
    target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("seed target");

    let changed = &mut export.memories[0];
    changed.memory.content = "Different content under the same id.".to_string();

    let refused = target.import_memories(&export, &ImportOptions::default(), "test");
    assert!(refused.is_err(), "expected a conflict, got {refused:?}");

    let partial = target
        .import_memories(
            &export,
            &ImportOptions {
                skip_invalid: true,
                dry_run: false,
            },
            "test",
        )
        .expect("partial import reports instead of failing");
    assert!(partial.skipped_total >= 1);
    assert!(partial
        .skipped
        .iter()
        .any(|skip| skip.reason.contains("different content")));
    // The existing record was never overwritten.
    let stored = target
        .get_memory(&export.memories[0].memory.id)
        .unwrap()
        .unwrap();
    assert_ne!(stored.content, "Different content under the same id.");
}

#[test]
fn a_dry_run_writes_nothing() {
    let source = seeded_store();
    let export = source.export_memories(false).expect("export");
    let mut target = setup();
    let report = target
        .import_memories(
            &export,
            &ImportOptions {
                dry_run: true,
                skip_invalid: false,
            },
            "test",
        )
        .expect("dry run");
    assert!(report.dry_run);
    assert_eq!(report.imported_memories, 2);
    assert!(target
        .list_memories(&Default::default())
        .unwrap()
        .is_empty());
}

#[test]
fn archived_memories_are_exported_only_when_requested() {
    let mut store = seeded_store();
    let memory = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "Old note"), "test")
        .unwrap();
    store.archive_memory(&memory.id, "test").unwrap();

    let active = store.export_memories(false).expect("active export");
    assert!(active
        .memories
        .iter()
        .all(|record| record.memory.id != memory.id));
    let everything = store.export_memories(true).expect("full export");
    assert!(everything
        .memories
        .iter()
        .any(|record| record.memory.id == memory.id));
}

#[test]
fn a_document_id_collision_never_overwrites_the_existing_document() {
    let source = seeded_store();
    let mut export = source.export_memories(false).expect("export");
    let mut target = setup();
    target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("first import");

    // Same document id, different content, hash left empty so the importer
    // computes the real one. It must create a second document, not overwrite.
    export.documents[0].content = "A different runbook.".to_string();
    export.documents[0].content_hash = String::new();
    let report = target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("second import");
    assert_eq!(report.duplicate_memories, 2);
    assert!(report.imported_documents >= 1);
    assert_eq!(
        target
            .get_document(&export.documents[0].id)
            .unwrap()
            .unwrap()
            .content,
        "Deploy on Friday."
    );
    assert_eq!(target.list_documents(10, 0).unwrap().len(), 2);
}

#[test]
fn invalid_headers_and_records_are_rejected_before_writing() {
    let source = seeded_store();
    let export = source.export_memories(false).expect("export");
    let text = serde_json::to_string(&export).unwrap();

    let mut wrong_format = export.clone();
    wrong_format.format = "something-else".to_string();
    assert!(MemoryExport::from_json(&serde_json::to_string(&wrong_format).unwrap()).is_err());

    let mut newer = export.clone();
    newer.version = 2;
    assert!(MemoryExport::from_json(&serde_json::to_string(&newer).unwrap()).is_err());

    assert!(MemoryExport::from_json("not json").is_err());
    assert!(MemoryExport::from_json(&text).is_ok());

    let mut invalid = export.clone();
    invalid.memories[0].memory.confidence = 2.0;
    let mut target = setup();
    let refused = target.import_memories(&invalid, &ImportOptions::default(), "test");
    assert!(refused.is_err());
    assert!(target
        .list_memories(&Default::default())
        .unwrap()
        .is_empty());

    // The same file is accepted in the explicit partial mode, but the invalid
    // record is reported and not written.
    let partial = target
        .import_memories(
            &invalid,
            &ImportOptions {
                skip_invalid: true,
                dry_run: false,
            },
            "test",
        )
        .expect("partial import");
    assert!(partial.skipped_total >= 1);
    assert_eq!(partial.imported_memories, 1);
}

#[test]
fn malformed_references_and_revisions_abort_then_report_in_partial_mode() {
    let source = seeded_store();
    let mut export = source.export_memories(false).expect("export");
    let record = export
        .memories
        .iter_mut()
        .find(|record| !record.sources.is_empty() && !record.revisions.is_empty())
        .expect("record with provenance");
    record.sources[0].document_id = Some("missing-document".to_string());
    record.revisions[0].memory_id = "another-memory".to_string();

    let mut target = setup();
    let refused = target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect_err("malformed record must abort strict import");
    assert!(refused.to_string().contains("invalid record"), "{refused}");
    assert!(target
        .list_memories(&Default::default())
        .unwrap()
        .is_empty());

    let partial = target
        .import_memories(
            &export,
            &ImportOptions {
                dry_run: false,
                skip_invalid: true,
            },
            "test",
        )
        .expect("partial import reports instead of writing the bad record");
    assert!(partial
        .skipped
        .iter()
        .any(|skip| skip.reason.contains("belongs to another memory")));
    assert_eq!(partial.imported_memories, 1);
}

#[test]
fn missing_link_endpoints_are_reported_and_never_inserted() {
    let source = seeded_store();
    let mut export = source.export_memories(false).expect("export");
    let record = export
        .memories
        .iter_mut()
        .find(|record| !record.links.is_empty())
        .expect("linked record");
    let memory_id = record.memory.id.clone();
    record
        .links
        .push(khemnora_core::portability::ExportedMemoryLink {
            from_memory_id: memory_id.clone(),
            to_memory_id: "missing-memory".to_string(),
            link_type: "related".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

    let mut target = setup();
    let report = target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("import keeps the valid records");
    assert!(report
        .skipped
        .iter()
        .any(|skip| skip.reason.contains("endpoint is not in the vault")));
    assert_eq!(
        target
            .memory_links(&memory_id)
            .expect("links")
            .into_iter()
            .filter(|link| link.to_memory_id == "missing-memory")
            .count(),
        0
    );
}

#[test]
fn path_like_ids_are_opaque_database_keys_not_filesystem_paths() {
    let source = seeded_store();
    let mut export = source.export_memories(false).expect("export");
    let document_id = "../../outside-document".to_string();
    export.documents[0].id = document_id.clone();
    for record in &mut export.memories {
        for source_link in &mut record.sources {
            if source_link.document_id.is_some() {
                source_link.document_id = Some(document_id.clone());
            }
        }
    }
    let entity_id = "../outside-entity".to_string();
    let record = export
        .memories
        .iter_mut()
        .find(|record| !record.entities.is_empty())
        .expect("entity link");
    record.entities[0].entity_id = entity_id.clone();

    let dir = tempfile::TempDir::new().expect("tempdir");
    let vault_path = dir.path().join("vault").join("khemnora.db");
    let mut target = Store::open(&vault_path).expect("open target");
    target.migrate().expect("migrate");
    target
        .import_memories(&export, &ImportOptions::default(), "test")
        .expect("import path-like ids as data");

    assert!(target
        .get_document(&document_id)
        .expect("read document")
        .is_some());
    assert!(target
        .get_entity(&entity_id)
        .expect("read entity")
        .is_some());
    assert!(!dir.path().join("outside-document").exists());
    assert!(!dir.path().join("outside-entity").exists());
    assert!(!dir.path().join("..").join("outside-entity").exists());
}

#[test]
fn repeated_export_is_record_deterministic_and_reimport_is_idempotent() {
    let source = seeded_store();
    let first = source.export_memories(false).expect("first export");
    let second = source.export_memories(false).expect("second export");
    assert_eq!(first.documents, second.documents);
    assert_eq!(first.memories, second.memories);

    let mut target = setup();
    let one = target
        .import_memories(&first, &ImportOptions::default(), "test")
        .expect("first import");
    let two = target
        .import_memories(&second, &ImportOptions::default(), "test")
        .expect("second import");
    assert_eq!(one.imported_memories, 2);
    assert_eq!(two.imported_memories, 0);
    assert_eq!(two.duplicate_memories, 2);
    assert_eq!(target.list_memories(&Default::default()).unwrap().len(), 2);
}

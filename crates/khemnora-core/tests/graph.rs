use khemnora_core::{
    MemoryFilter, MemoryKind, NewDocument, NewEntity, NewMemory, NewRelationship, Store,
};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn memory(content: &str) -> NewMemory {
    NewMemory::new(MemoryKind::Semantic, content)
}

fn entity(store: &mut Store, name: &str, entity_type: &str, aliases: &[&str]) -> String {
    let mut new = NewEntity::new(name, entity_type);
    new.aliases = aliases.iter().map(|a| a.to_string()).collect();
    store.create_entity(&new, "test").unwrap().id
}

#[test]
fn entity_resolution_matches_names_and_aliases() {
    let mut store = setup();
    let bangkok = entity(&mut store, "Bangkok", "place", &["Krung Thep", "BKK"]);

    let by_alias = store.resolve_entity("bkk", None, "test").unwrap();
    assert_eq!(by_alias.id, bangkok);

    let by_name = store
        .resolve_entity("Bangkok", Some("place"), "test")
        .unwrap();
    assert_eq!(by_name.id, bangkok);

    // Same name under another type is a distinct entity.
    let concept = store
        .resolve_entity("Bangkok", Some("concept"), "test")
        .unwrap();
    assert_ne!(concept.id, bangkok);

    // Unknown names are created on resolution.
    let thailand = store
        .resolve_entity("Thailand", Some("place"), "test")
        .unwrap();
    assert_eq!(thailand.name, "Thailand");
    let again = store.resolve_entity("thailand", None, "test").unwrap();
    assert_eq!(again.id, thailand.id);

    // Creating a duplicate name + type is a conflict.
    let dup = NewEntity::new("bangkok", "place");
    assert!(store.create_entity(&dup, "test").is_err());
}

#[test]
fn relationship_crud_and_constraints() {
    let mut store = setup();
    let bangkok = entity(&mut store, "Bangkok", "place", &[]);
    let thailand = entity(&mut store, "Thailand", "place", &[]);

    let relationship = store
        .create_relationship(
            &NewRelationship::new(&thailand, "contains", &bangkok),
            "test",
        )
        .unwrap();
    assert_eq!(relationship.relation_type, "contains");
    assert_eq!(relationship.confidence, 0.5);

    // Duplicate triple is rejected.
    assert!(store
        .create_relationship(
            &NewRelationship::new(&thailand, "contains", &bangkok),
            "test"
        )
        .is_err());

    // Self relationships and missing entities are rejected.
    assert!(store
        .create_relationship(
            &NewRelationship::new(&bangkok, "contains", &bangkok),
            "test"
        )
        .is_err());
    assert!(store
        .create_relationship(
            &NewRelationship::new(&bangkok, "contains", "missing"),
            "test"
        )
        .is_err());

    let touching = store.relationships_for(&bangkok).unwrap();
    assert_eq!(touching.len(), 1);
    assert_eq!(touching[0].id, relationship.id);

    assert!(store.delete_relationship(&relationship.id, "test").unwrap());
    assert!(!store.delete_relationship(&relationship.id, "test").unwrap());
}

#[test]
fn graph_traversal_respects_depth() {
    let mut store = setup();
    let a = entity(&mut store, "A", "node", &[]);
    let b = entity(&mut store, "B", "node", &[]);
    let c = entity(&mut store, "C", "node", &[]);
    let d = entity(&mut store, "D", "node", &[]);
    store
        .create_relationship(&NewRelationship::new(&a, "next", &b), "test")
        .unwrap();
    store
        .create_relationship(&NewRelationship::new(&b, "next", &c), "test")
        .unwrap();
    store
        .create_relationship(&NewRelationship::new(&c, "next", &d), "test")
        .unwrap();

    let depth1 = store.graph_neighborhood(&a, 1).unwrap();
    assert_eq!(depth1.entities.len(), 2);
    assert_eq!(depth1.relationships.len(), 1);

    let depth2 = store.graph_neighborhood(&a, 2).unwrap();
    assert_eq!(depth2.entities.len(), 3);
    assert_eq!(depth2.relationships.len(), 2);

    let depth3 = store.graph_neighborhood(&a, 3).unwrap();
    assert_eq!(depth3.entities.len(), 4);
    assert_eq!(depth3.relationships.len(), 3);

    // Directions do not matter for traversal.
    let from_d = store.graph_neighborhood(&d, 3).unwrap();
    assert_eq!(from_d.entities.len(), 4);

    assert!(store.graph_neighborhood("missing", 1).is_err());
}

#[test]
fn memory_entity_links() {
    let mut store = setup();
    let mem = store
        .create_memory(&memory("Bangkok is the capital"), "test")
        .unwrap();
    let bangkok = entity(&mut store, "Bangkok", "place", &[]);

    assert!(store
        .link_memory_entity(&mem.id, &bangkok, "subject", "test")
        .unwrap());
    // Second identical link is a no-op.
    assert!(!store
        .link_memory_entity(&mem.id, &bangkok, "subject", "test")
        .unwrap());

    let entities = store.memory_entities(&mem.id).unwrap();
    assert_eq!(entities.len(), 1);
    assert_eq!(entities[0].id, bangkok);

    let memories = store.entity_memories(&bangkok, 10).unwrap();
    assert_eq!(memories.len(), 1);
    assert_eq!(memories[0].id, mem.id);

    assert!(store
        .unlink_memory_entity(&mem.id, &bangkok, "subject", "test")
        .unwrap());
    assert!(store.memory_entities(&mem.id).unwrap().is_empty());
}

#[test]
fn merge_memories_preserves_evidence() {
    let mut store = setup();
    let mut target_new = memory("KHEMNORA is a knowledge OS");
    target_new.tags = vec!["project".into()];
    let target = store.create_memory(&target_new, "test").unwrap();

    let mut source_new = memory("KHEMNORA is a knowledge operating system");
    source_new.tags = vec!["naming".into(), "project".into()];
    let source = store.create_memory(&source_new, "test").unwrap();

    // Evidence and graph links attached to the source.
    let document = store
        .add_document(&NewDocument::new("naming notes", "the source text"), "test")
        .unwrap();
    store
        .attach_source(
            &source.id,
            Some(&document.id),
            Some("line 4"),
            Some("quote"),
            "test",
        )
        .unwrap();
    let entity_id = entity(&mut store, "KHEMNORA", "project", &[]);
    store
        .link_memory_entity(&source.id, &entity_id, "subject", "test")
        .unwrap();

    let merged = store
        .merge_memories(&source.id, &target.id, Some("consolidated"), "test")
        .unwrap();
    assert_eq!(merged.id, target.id);
    assert_eq!(merged.tags, vec!["naming", "project"]);

    // The surviving memory owns the source's provenance, and the archived
    // source still keeps its own rows.
    let target_sources = store.memory_sources(&target.id).unwrap();
    assert_eq!(target_sources.len(), 1);
    assert_eq!(
        target_sources[0].document_id.as_deref(),
        Some(document.id.as_str())
    );
    assert_eq!(store.memory_sources(&source.id).unwrap().len(), 1);
    let target_entities = store.memory_entities(&target.id).unwrap();
    assert!(target_entities.iter().any(|entity| entity.id == entity_id));

    let archived_source = store.get_memory(&source.id).unwrap().unwrap();
    assert!(archived_source.archived_at.is_some());
    assert_eq!(archived_source.revision, 2);

    let links = store.memory_links(&source.id).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].link_type, "merged_into");
    assert_eq!(links[0].to_memory_id, target.id);

    let revisions = store.memory_revisions(&source.id).unwrap();
    assert_eq!(revisions[0].change_kind, "merge");
    assert_eq!(revisions[0].note.as_deref(), Some("consolidated"));

    // Merging into itself is rejected.
    assert!(store
        .merge_memories(&target.id, &target.id, None, "test")
        .is_err());
}

#[test]
fn duplicate_detection_normalizes_content() {
    let mut store = setup();
    store
        .create_memory(&memory("Hello   World"), "test")
        .unwrap();
    store.create_memory(&memory("hello world"), "test").unwrap();
    store
        .create_memory(&memory("unrelated fact"), "test")
        .unwrap();

    let groups = store.find_duplicate_memories().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].memories.len(), 2);
    assert_eq!(groups[0].normalized, "hello world");
}

#[test]
fn repeated_memory_link_is_idempotent_and_audited_once() {
    let mut store = setup();
    let a = store.create_memory(&memory("first fact"), "test").unwrap();
    let b = store.create_memory(&memory("second fact"), "test").unwrap();

    let first = store
        .link_memories(&a.id, &b.id, "related", "test")
        .unwrap();
    let second = store
        .link_memories(&b.id, &a.id, "related", "test")
        .unwrap();

    // Symmetric links are canonicalized, so the same pair is stored once.
    assert_eq!(first.from_memory_id, second.from_memory_id);
    assert_eq!(first.created_at, second.created_at);
    assert_eq!(store.memory_links(&a.id).unwrap().len(), 1);
    let link_audits = store
        .audit_entries(100)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.action == "memory.link")
        .count();
    assert_eq!(link_audits, 1);
}

#[test]
fn contradiction_detection_finds_negation_and_explicit_links() {
    let mut store = setup();
    let positive = store
        .create_memory(&memory("The sky is blue"), "test")
        .unwrap();
    let negative = store
        .create_memory(&memory("The sky is not blue"), "test")
        .unwrap();

    let candidates = store.find_contradictions().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].score, 1.0);
    let ids = [&candidates[0].memory_a.id, &candidates[0].memory_b.id];
    assert!(ids.contains(&&positive.id));
    assert!(ids.contains(&&negative.id));

    // Explicit links are reported even without lexical overlap.
    let cats = store
        .create_memory(&memory("Cats sleep a lot"), "test")
        .unwrap();
    let dogs = store
        .create_memory(&memory("Dogs bark loudly"), "test")
        .unwrap();
    store
        .link_memories(&cats.id, &dogs.id, "contradicts", "test")
        .unwrap();
    let candidates = store.find_contradictions().unwrap();
    assert!(candidates.iter().any(|c| {
        c.reason == "explicit contradicts link"
            && ((c.memory_a.id == cats.id && c.memory_b.id == dogs.id)
                || (c.memory_a.id == dogs.id && c.memory_b.id == cats.id))
    }));
}

#[test]
fn graph_validation_reports_ambiguous_aliases() {
    let mut store = setup();
    entity(&mut store, "Sam", "person", &["sam"]);
    entity(&mut store, "Sam Project", "project", &["SAM"]);
    entity(&mut store, "Bangkok", "place", &[]);

    let issues = store.validate_graph().unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].kind, "ambiguous_alias");
    assert!(issues[0].detail.contains("sam"));

    // A clean graph validates without issues.
    let mut clean = setup();
    let a = entity(&mut clean, "A", "node", &[]);
    let b = entity(&mut clean, "B", "node", &[]);
    clean
        .create_relationship(&NewRelationship::new(&a, "next", &b), "test")
        .unwrap();
    assert!(clean.validate_graph().unwrap().is_empty());
}

#[test]
fn deleting_entity_cascades_links_and_relationships() {
    let mut store = setup();
    let mem = store
        .create_memory(&memory("linked memory"), "test")
        .unwrap();
    let a = entity(&mut store, "A", "node", &[]);
    let b = entity(&mut store, "B", "node", &[]);
    store
        .create_relationship(&NewRelationship::new(&a, "next", &b), "test")
        .unwrap();
    store
        .link_memory_entity(&mem.id, &a, "mentioned", "test")
        .unwrap();

    assert!(store.delete_entity(&a, "test").unwrap());
    assert!(store.get_entity(&a).unwrap().is_none());
    assert!(store.relationships_for(&b).unwrap().is_empty());
    assert!(store.memory_entities(&mem.id).unwrap().is_empty());
    assert!(store.validate_graph().unwrap().is_empty());
}

#[test]
fn archived_memories_are_excluded_from_entity_memory_lists() {
    let mut store = setup();
    let mem = store
        .create_memory(&memory("archived fact"), "test")
        .unwrap();
    let a = entity(&mut store, "A", "node", &[]);
    store
        .link_memory_entity(&mem.id, &a, "mentioned", "test")
        .unwrap();
    store.archive_memory(&mem.id, "test").unwrap();

    assert!(store.entity_memories(&a, 10).unwrap().is_empty());
    let filter = MemoryFilter {
        include_archived: true,
        ..Default::default()
    };
    assert_eq!(store.list_memories(&filter).unwrap().len(), 1);
}

#[test]
fn memory_connection_explains_a_path_and_respects_caps() {
    let mut store = setup();
    let shared = entity(&mut store, "Release train", "concept", &[]);
    let other = entity(&mut store, "Northern line", "concept", &[]);
    let left = store
        .create_memory(&memory("The train departs Friday."), "test")
        .unwrap();
    let middle = store
        .create_memory(&memory("The northern line serves the station."), "test")
        .unwrap();
    let right = store
        .create_memory(&memory("Friday departures leave from four."), "test")
        .unwrap();
    for (memory_id, entity_id) in [
        (&left.id, &shared),
        (&right.id, &shared),
        (&middle.id, &other),
    ] {
        store
            .link_memory_entity(memory_id, entity_id, "mentioned", "test")
            .unwrap();
    }

    let connection = store
        .memory_connection(&left.id, &right.id, None, None)
        .unwrap();
    assert!(connection.found);
    assert_eq!(connection.shared_entities, vec!["Release train"]);
    assert_eq!(connection.path.first().unwrap().node, "memory");
    assert_eq!(connection.path.last().unwrap().node, "memory");
    assert!(connection
        .path
        .iter()
        .any(|step| step.label == "Release train"));
    assert!(!connection.bounded);

    let disconnected = store
        .memory_connection(&left.id, &middle.id, Some(1), None)
        .unwrap();
    assert!(!disconnected.found);
    assert!(disconnected.bounded);

    let missing = store
        .memory_connection(&left.id, "ghost", None, None)
        .unwrap_err();
    assert!(missing.to_string().contains("ghost"), "{missing}");
}

#[test]
fn isolated_memories_and_entity_clusters_report_graph_reach() {
    let mut store = setup();
    let topic = entity(&mut store, "Release train", "concept", &[]);
    let linked = store
        .create_memory(&memory("The train departs Friday."), "test")
        .unwrap();
    store
        .link_memory_entity(&linked.id, &topic, "mentioned", "test")
        .unwrap();
    let isolated = store
        .create_memory(&memory("Espresso needs a fine grind."), "test")
        .unwrap();

    let isolated_rows = store.isolated_memories(10).unwrap();
    assert_eq!(
        isolated_rows
            .iter()
            .map(|memory| &memory.id)
            .collect::<Vec<_>>(),
        vec![&isolated.id]
    );
    let clusters = store.entity_clusters(10).unwrap();
    let cluster = clusters
        .iter()
        .find(|cluster| cluster.entity.id == topic)
        .expect("topic cluster");
    assert_eq!(cluster.memory_count, 1);
}

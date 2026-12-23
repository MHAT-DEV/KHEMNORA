//! Real-world knowledge-graph fixtures for the Explorer connection search.
//!
//! Every expected path is checked against the stored rows, not against a
//! hand-written label: the tests read the relationship/link they created and
//! require the explanation to name exactly that record.

use khemnora_core::{MemoryKind, NewEntity, NewMemory, NewRelationship, Store};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn add_memory(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
        .id
}

fn entity(store: &mut Store, name: &str, entity_type: &str) -> String {
    store
        .create_entity(&NewEntity::new(name, entity_type), "test")
        .expect("create entity")
        .id
}

fn link(store: &mut Store, memory_id: &str, entity_id: &str) {
    store
        .link_memory_entity(memory_id, entity_id, "mentioned", "test")
        .expect("link memory entity");
}

fn path_nodes(connection: &khemnora_core::MemoryConnection) -> Vec<String> {
    connection
        .path
        .iter()
        .map(|step| format!("{}:{}", step.node, step.id))
        .collect()
}

#[test]
fn direct_shared_entity_explains_every_step() {
    let mut store = setup();
    let shared = entity(&mut store, "Release train", "concept");
    let left = add_memory(&mut store, "The train departs Friday.");
    let right = add_memory(&mut store, "Friday departures leave from four.");
    link(&mut store, &left, &shared);
    link(&mut store, &right, &shared);

    let connection = store
        .memory_connection(&left, &right, None, None)
        .expect("connection");
    assert!(connection.found);
    assert_eq!(connection.path.len(), 3);
    assert_eq!(connection.shared_entities, vec!["Release train"]);
    assert!(!connection.bounded);
    assert_eq!(
        connection.depth_limit,
        khemnora_core::graph::MAX_CONNECTION_DEPTH
    );
    assert!(connection.notes.is_empty(), "{:?}", connection.notes);

    assert_eq!(connection.path[0].node, "memory");
    assert!(connection.path[0].via.is_none());
    assert_eq!(connection.path[1].node, "entity");
    assert_eq!(connection.path[1].id, shared);
    let first = connection.path[1].via.as_ref().expect("entity via");
    assert_eq!(first.edge, "memory_entity");
    assert_eq!(first.source_memory_id.as_deref(), Some(left.as_str()));
    let second = connection.path[2].via.as_ref().expect("memory via");
    assert_eq!(second.edge, "memory_entity");
    assert_eq!(second.source_memory_id.as_deref(), Some(right.as_str()));
}

#[test]
fn multi_hop_path_uses_the_entity_relationship_in_both_directions() {
    let mut store = setup();
    let source = entity(&mut store, "Deploy window", "concept");
    let target = entity(&mut store, "Maintenance calendar", "concept");
    let left = add_memory(&mut store, "The deploy window is Friday at 10:00.");
    let right = add_memory(&mut store, "The maintenance calendar lists Friday.");
    link(&mut store, &left, &source);
    link(&mut store, &right, &target);
    let mut draft = NewRelationship::new(&source, "relates_to", &target);
    draft.confidence = 0.8;
    draft.source_memory_id = Some(left.clone());
    let relationship = store
        .create_relationship(&draft, "test")
        .expect("relationship");

    let forward = store
        .memory_connection(&left, &right, None, None)
        .expect("forward");
    assert!(forward.found);
    let nodes: Vec<&str> = forward.path.iter().map(|step| step.node.as_str()).collect();
    assert_eq!(nodes, vec!["memory", "entity", "entity", "memory"]);
    let hop = forward
        .path
        .iter()
        .find(|step| step.id == target)
        .expect("target entity step");
    let via = hop.via.as_ref().expect("relationship via");
    assert_eq!(via.edge, "entity_relationship");
    assert_eq!(
        via.relationship_id.as_deref(),
        Some(relationship.id.as_str())
    );
    assert_eq!(via.relation_type.as_deref(), Some("relates_to"));
    assert_eq!(via.direction.as_deref(), Some("forward"));
    assert_eq!(via.source_memory_id.as_deref(), Some(left.as_str()));
    assert_eq!(via.confidence, Some(0.8));

    let reverse = store
        .memory_connection(&right, &left, None, None)
        .expect("reverse");
    assert!(reverse.found);
    let hop = reverse
        .path
        .iter()
        .find(|step| step.id == source)
        .expect("source entity step");
    assert_eq!(
        hop.via.as_ref().unwrap().direction.as_deref(),
        Some("reverse")
    );

    // A depth cap that cannot reach the far memory is reported as bounded, not
    // as a proven disconnection.
    let shallow = store
        .memory_connection(&left, &right, Some(1), None)
        .expect("shallow");
    assert!(!shallow.found);
    assert!(shallow.bounded);
}

#[test]
fn multiple_paths_are_ranked_deterministically_and_shortest_wins() {
    let mut store = setup();
    let left = add_memory(&mut store, "Alpha report.");
    let right = add_memory(&mut store, "Omega report.");
    let left_a = entity(&mut store, "Left A", "concept");
    let left_b = entity(&mut store, "Left B", "concept");
    let right_a = entity(&mut store, "Right A", "concept");
    let right_b = entity(&mut store, "Right B", "concept");
    link(&mut store, &left, &left_a);
    link(&mut store, &left, &left_b);
    link(&mut store, &right, &right_a);
    link(&mut store, &right, &right_b);
    store
        .create_relationship(&NewRelationship::new(&left_a, "path_a", &right_a), "test")
        .expect("path a");
    store
        .create_relationship(&NewRelationship::new(&left_b, "path_b", &right_b), "test")
        .expect("path b");

    let first = store
        .memory_connection(&left, &right, None, None)
        .expect("first");
    assert!(first.found);
    assert_eq!(first.path.len(), 4);
    for _ in 0..5 {
        let again = store
            .memory_connection(&left, &right, None, None)
            .expect("again");
        assert_eq!(path_nodes(&first), path_nodes(&again));
    }

    // A direct shared entity is shorter, so it replaces the multi-hop path.
    let direct = entity(&mut store, "Direct", "concept");
    link(&mut store, &left, &direct);
    link(&mut store, &right, &direct);
    let shorter = store
        .memory_connection(&left, &right, None, None)
        .expect("shorter");
    assert_eq!(shorter.path.len(), 3);
}

#[test]
fn cyclic_graph_terminates_without_repeating_nodes() {
    let mut store = setup();
    let a = entity(&mut store, "Cycle A", "concept");
    let b = entity(&mut store, "Cycle B", "concept");
    let c = entity(&mut store, "Cycle C", "concept");
    for (from, to) in [(&a, &b), (&b, &c), (&c, &a)] {
        store
            .create_relationship(&NewRelationship::new(from, "cycle", to), "test")
            .expect("cycle edge");
    }
    let left = add_memory(&mut store, "Start of the cycle.");
    let right = add_memory(&mut store, "End of the cycle.");
    link(&mut store, &left, &a);
    link(&mut store, &right, &c);

    let connection = store
        .memory_connection(&left, &right, None, None)
        .expect("cycle");
    assert!(connection.found);
    let nodes = path_nodes(&connection);
    let mut unique = nodes.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), nodes.len(), "path repeats a node: {nodes:?}");
    assert!(connection.visited_nodes <= connection.node_limit);
}

#[test]
fn disconnected_clusters_and_isolated_memories_do_not_fabricate_paths() {
    let mut store = setup();
    let left_cluster = entity(&mut store, "Cluster one", "concept");
    let right_cluster = entity(&mut store, "Cluster two", "concept");
    let left = add_memory(&mut store, "Only in cluster one.");
    let right = add_memory(&mut store, "Only in cluster two.");
    link(&mut store, &left, &left_cluster);
    link(&mut store, &right, &right_cluster);

    let connection = store
        .memory_connection(&left, &right, None, None)
        .expect("disconnected");
    assert!(!connection.found);
    assert!(!connection.bounded);
    assert!(connection.path.is_empty());
    assert!(connection.shared_entities.is_empty());

    let isolated_left = add_memory(&mut store, "Nobody links to me.");
    let isolated_right = add_memory(&mut store, "Neither to me.");
    let isolated = store.isolated_memories(50).expect("isolated");
    assert!(isolated.iter().any(|memory| memory.id == isolated_left));
    assert!(isolated.iter().any(|memory| memory.id == isolated_right));

    let none = store
        .memory_connection(&isolated_left, &isolated_right, None, None)
        .expect("isolated");
    assert!(!none.found);
    assert!(!none.bounded);

    let same = store
        .memory_connection(&isolated_left, &isolated_left, None, None)
        .expect("self");
    assert!(same.found);
    assert_eq!(same.path.len(), 1);
}

#[test]
fn ambiguous_entities_are_all_reported_but_one_deterministic_path_is_chosen() {
    let mut store = setup();
    let left = add_memory(&mut store, "Shared topic left.");
    let right = add_memory(&mut store, "Shared topic right.");
    let first = entity(&mut store, "Shared one", "concept");
    let second = entity(&mut store, "Shared two", "concept");
    for memory in [&left, &right] {
        link(&mut store, memory, &first);
        link(&mut store, memory, &second);
    }
    let connection = store
        .memory_connection(&left, &right, None, None)
        .expect("ambiguous");
    assert!(connection.found);
    assert_eq!(connection.shared_entities.len(), 2);
    let expected = if first < second { first } else { second };
    assert_eq!(connection.path[1].id, expected);

    // Same display name, different entity type: distinct nodes, no relation.
    let left_same_name = add_memory(&mut store, "Same name left.");
    let right_same_name = add_memory(&mut store, "Same name right.");
    let concept = entity(&mut store, "Twin", "concept");
    let project = entity(&mut store, "Twin", "project");
    link(&mut store, &left_same_name, &concept);
    link(&mut store, &right_same_name, &project);
    let none = store
        .memory_connection(&left_same_name, &right_same_name, None, None)
        .expect("same name");
    assert!(!none.found, "same label must not imply a shared entity");
}

#[test]
fn memory_links_are_explained_and_paged_entity_lists_have_no_gaps() {
    let mut store = setup();
    let first = add_memory(&mut store, "First record.");
    let second = add_memory(&mut store, "Second record.");
    store
        .link_memories(
            &first,
            &second,
            khemnora_core::models::link_type::RELATED,
            "test",
        )
        .expect("memory link");

    let connection = store
        .memory_connection(&first, &second, None, None)
        .expect("memory link connection");
    assert!(connection.found);
    assert_eq!(connection.path.len(), 2);
    let via = connection.path[1].via.as_ref().expect("link via");
    assert_eq!(via.edge, "memory_link");
    assert_eq!(via.relation_type.as_deref(), Some("related"));

    let topic = entity(&mut store, "Paging", "concept");
    for index in 0..5 {
        let memory = add_memory(&mut store, &format!("Paged record {index}."));
        link(&mut store, &memory, &topic);
    }
    let mut seen = Vec::new();
    for page in 0..3 {
        let rows = store
            .entity_memories_page(&topic, 2, page * 2)
            .expect("page");
        assert_eq!(rows.len(), if page == 2 { 1 } else { 2 });
        seen.extend(rows.into_iter().map(|memory| memory.id));
    }
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 5, "pages duplicated or skipped rows");
    assert_eq!(seen.len(), unique.len());
}

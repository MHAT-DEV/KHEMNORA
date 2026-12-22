//! Organization domain: spaces, collections, memberships, tags and saved views.
//!
//! Every test asserts the central invariant: organizing knowledge never edits,
//! duplicates or deletes the knowledge itself.

use khemnora_core::organization::{CollectionMove, CollectionPatch, SpacePatch, DEFAULT_SPACE_ID};
use khemnora_core::{MemoryKind, NewMemory, Store};
use serde_json::json;
use tempfile::TempDir;

fn open_store() -> (TempDir, Store) {
    let dir = TempDir::new().expect("tempdir");
    let mut store = Store::open(&dir.path().join("vault").join("khemnora.db")).expect("open");
    store.migrate().expect("migrate");
    (dir, store)
}

fn add_memory(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
        .id
}

#[test]
fn default_space_exists_and_spaces_are_managed() {
    let (_dir, mut store) = open_store();

    let spaces = store.list_spaces(false).expect("spaces");
    assert_eq!(spaces.len(), 1);
    assert_eq!(spaces[0].id, DEFAULT_SPACE_ID);
    assert_eq!(spaces[0].name, "General");
    assert!(spaces[0].archived_at.is_none());

    let work = store
        .create_space("Work", Some("  day job  "), "test")
        .expect("create space");
    assert!(work.id.starts_with("space-"));
    assert_eq!(work.description.as_deref(), Some("day job"));

    assert!(store.create_space("Work", None, "test").is_err());

    let renamed = store
        .update_space(
            &work.id,
            SpacePatch {
                name: Some("Job".to_string()),
                description: Some(String::new()),
                archived: Some(true),
            },
            "test",
        )
        .expect("update space");
    assert_eq!(renamed.name, "Job");
    assert_eq!(renamed.description, None);
    assert!(renamed.archived_at.is_some());

    assert_eq!(store.list_spaces(false).expect("spaces").len(), 1);
    assert_eq!(store.list_spaces(true).expect("spaces").len(), 2);

    let restored = store
        .update_space(
            &work.id,
            SpacePatch {
                archived: Some(false),
                ..SpacePatch::default()
            },
            "test",
        )
        .expect("restore space");
    assert!(restored.archived_at.is_none());

    assert!(store.delete_space(&work.id, false, "test").is_err());
    let deletion = store
        .delete_space(&work.id, true, "test")
        .expect("delete space");
    assert_eq!(deletion.space_id, work.id);
    assert_eq!(store.list_spaces(true).expect("spaces").len(), 1);
}

#[test]
fn collection_tree_supports_nesting_moves_and_cycle_rejection() {
    let (_dir, mut store) = open_store();
    let work = store.create_space("Work", None, "test").expect("space");
    let other = store.create_space("Other", None, "test").expect("space");

    let root = store
        .create_collection(&work.id, None, "Roadmap", None, "test")
        .expect("root");
    let child = store
        .create_collection(&work.id, Some(&root.id), "Q1", None, "test")
        .expect("child");
    assert_eq!(child.parent_id.as_deref(), Some(root.id.as_str()));

    // A collection can only nest inside its own space.
    assert!(store
        .move_collection(
            &child.id,
            CollectionMove {
                space_id: Some(other.id.clone()),
                parent_id: Some(root.id.clone()),
                ..CollectionMove::default()
            },
            "test",
        )
        .is_err());

    // Moving a parent under its own child is a cycle.
    assert!(store
        .move_collection(
            &root.id,
            CollectionMove {
                parent_id: Some(child.id.clone()),
                ..CollectionMove::default()
            },
            "test",
        )
        .is_err());

    // Moving to root of another space succeeds and keeps the id.
    let moved = store
        .move_collection(
            &child.id,
            CollectionMove {
                space_id: Some(other.id.clone()),
                to_root: true,
                ..CollectionMove::default()
            },
            "test",
        )
        .expect("move");
    assert_eq!(moved.space_id, other.id);
    assert_eq!(moved.parent_id, None);

    let renamed = store
        .update_collection(
            &moved.id,
            CollectionPatch {
                name: Some("Q1 archive".to_string()),
                archived: Some(true),
                ..CollectionPatch::default()
            },
            "test",
        )
        .expect("update");
    assert_eq!(renamed.name, "Q1 archive");
    assert!(renamed.archived_at.is_some());
    assert_eq!(
        store
            .list_collections(Some(&other.id), false)
            .expect("list")
            .len(),
        0
    );
    assert_eq!(
        store
            .list_collections(Some(&other.id), true)
            .expect("list")
            .len(),
        1
    );
}

#[test]
fn items_can_live_in_many_collections_with_one_primary() {
    let (_dir, mut store) = open_store();
    let space = store.create_space("Work", None, "test").expect("space");
    let first = store
        .create_collection(&space.id, None, "Projects", None, "test")
        .expect("first");
    let second = store
        .create_collection(&space.id, None, "Reading", None, "test")
        .expect("second");
    let memory_id = add_memory(&mut store, "WAL allows concurrent readers");

    store
        .add_to_collection(&first.id, "memory", &memory_id, true, "test")
        .expect("add first");
    store
        .add_to_collection(&second.id, "memory", &memory_id, false, "test")
        .expect("add second");

    let memberships = store
        .item_memberships("memory", &memory_id)
        .expect("memberships");
    assert_eq!(memberships.len(), 2);
    assert_eq!(
        memberships.iter().filter(|entry| entry.is_primary).count(),
        1
    );
    assert_eq!(
        memberships
            .iter()
            .find(|entry| entry.is_primary)
            .map(|entry| entry.collection_id.as_str()),
        Some(first.id.as_str())
    );

    // Promoting the second demotes the first; the unique index is the proof.
    store
        .set_primary_collection("memory", &memory_id, Some(&second.id), "test")
        .expect("set primary");
    let memberships = store
        .item_memberships("memory", &memory_id)
        .expect("memberships");
    assert_eq!(
        memberships
            .iter()
            .find(|entry| entry.is_primary)
            .map(|entry| entry.collection_id.as_str()),
        Some(second.id.as_str())
    );

    // Adding elsewhere as primary flips it again.
    let third = store
        .create_collection(&space.id, None, "Inbox", None, "test")
        .expect("third");
    store
        .add_to_collection(&third.id, "memory", &memory_id, true, "test")
        .expect("add primary");
    let memberships = store
        .item_memberships("memory", &memory_id)
        .expect("memberships");
    assert_eq!(memberships.len(), 3);
    assert_eq!(
        memberships
            .iter()
            .find(|entry| entry.is_primary)
            .map(|entry| entry.collection_id.as_str()),
        Some(third.id.as_str())
    );

    // The item is stored once; each collection only lists it.
    let page = store.collection_items(&first.id, 10, 0).expect("items");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].item_id, memory_id);
    assert!(store.get_memory(&memory_id).expect("get").is_some());

    // Repeating an add is idempotent.
    let again = store
        .add_to_collection(&first.id, "memory", &memory_id, false, "test")
        .expect("repeat");
    assert!(!again.is_primary);

    assert!(store
        .remove_from_collection(&first.id, "memory", &memory_id, "test")
        .expect("remove"));
    assert!(store.get_memory(&memory_id).expect("get").is_some());
    assert_eq!(
        store
            .item_memberships("memory", &memory_id)
            .expect("memberships")
            .len(),
        2
    );
}

#[test]
fn deleting_organization_never_deletes_knowledge() {
    let (_dir, mut store) = open_store();
    let space = store.create_space("Work", None, "test").expect("space");
    let collection = store
        .create_collection(&space.id, None, "Inbox", None, "test")
        .expect("collection");
    let memory_id = add_memory(&mut store, "Keep me");
    store
        .add_to_collection(&collection.id, "memory", &memory_id, true, "test")
        .expect("add");

    let deletion = store
        .delete_space(&space.id, true, "test")
        .expect("delete space");
    assert_eq!(deletion.collections_removed, 1);
    assert_eq!(deletion.memberships_removed, 1);
    assert!(store.get_memory(&memory_id).expect("get").is_some());
    assert!(store
        .item_memberships("memory", &memory_id)
        .expect("memberships")
        .is_empty());

    // A collection delete is equally organization-only.
    let space = store.create_space("Second", None, "test").expect("space");
    let collection = store
        .create_collection(&space.id, None, "Inbox", None, "test")
        .expect("collection");
    store
        .add_to_collection(&collection.id, "memory", &memory_id, false, "test")
        .expect("add");
    let deletion = store
        .delete_collection(&collection.id, true, "test")
        .expect("delete collection");
    assert_eq!(deletion.collections_removed, 1);
    assert_eq!(deletion.memberships_removed, 1);
    assert!(store.get_memory(&memory_id).expect("get").is_some());

    // Deleting the knowledge removes its memberships, not the other way.
    let collection = store
        .create_collection(&space.id, None, "Third", None, "test")
        .expect("collection");
    store
        .add_to_collection(&collection.id, "memory", &memory_id, false, "test")
        .expect("add");
    assert!(store.delete_memory(&memory_id, "test").expect("delete"));
    assert!(store
        .item_memberships("memory", &memory_id)
        .expect("memberships")
        .is_empty());
}

#[test]
fn tag_maintenance_preserves_memories() {
    let (_dir, mut store) = open_store();
    let mut new = NewMemory::new(MemoryKind::Semantic, "Tagged knowledge");
    new.tags = vec!["alpha".to_string(), "beta".to_string()];
    let memory = store.create_memory(&new, "test").expect("memory");

    let usage = store.tags_usage().expect("usage");
    assert_eq!(usage.len(), 2);
    assert!(usage.iter().all(|tag| tag.memories == 1));

    store.tag_rename("alpha", "gamma", "test").expect("rename");
    assert!(store.tag_rename("beta", "gamma", "test").is_err());

    let merged = store.tag_merge("beta", "gamma", "test").expect("merge");
    assert_eq!(merged.name, "gamma");
    assert_eq!(merged.memories, 1);
    assert_eq!(store.tags_usage().expect("usage").len(), 1);

    assert!(store.tag_delete("gamma", "test").expect("delete"));
    assert!(store.tags_usage().expect("usage").is_empty());
    // The memory and its content survive every tag operation.
    let kept = store.get_memory(&memory.id).expect("get").expect("memory");
    assert_eq!(kept.content, "Tagged knowledge");
    assert!(kept.tags.is_empty());
}

#[test]
fn saved_views_round_trip() {
    let (_dir, mut store) = open_store();
    let view = store
        .create_saved_view(
            "Unverified",
            "knowledge",
            json!({ "version": 1, "verification": "unverified" }),
            "test",
        )
        .expect("create");
    assert!(view.id.starts_with("view-"));
    assert_eq!(view.config["verification"], "unverified");

    assert!(store
        .create_saved_view("Unverified", "knowledge", json!({}), "test")
        .is_err());
    assert!(store
        .create_saved_view("Bad scope", "timeline", json!({}), "test")
        .is_err());

    let updated = store
        .update_saved_view(
            &view.id,
            Some("Needs review"),
            Some(json!({ "version": 1, "verification": "conflicting" })),
            "test",
        )
        .expect("update");
    assert_eq!(updated.name, "Needs review");
    assert_eq!(updated.config["verification"], "conflicting");

    assert_eq!(
        store
            .list_saved_views(Some("knowledge"))
            .expect("list")
            .len(),
        1
    );
    assert!(store
        .list_saved_views(Some("graph"))
        .expect("list")
        .is_empty());
    assert!(store.delete_saved_view(&view.id, "test").expect("delete"));
    assert!(store.list_saved_views(None).expect("list").is_empty());
}

#[test]
#[ignore = "organization performance harness (10K items); run with --ignored --nocapture"]
fn organization_queries_at_10k_items() {
    use std::time::Instant;

    let (_dir, mut store) = open_store();
    let space = store.create_space("Scale", None, "test").expect("space");
    let collection = store
        .create_collection(&space.id, None, "Bulk", None, "test")
        .expect("collection");

    let insert = Instant::now();
    let mut first_id = String::new();
    for index in 0..10_000 {
        let id = add_memory(&mut store, &format!("Bulk memory {index}"));
        if index == 0 {
            first_id = id.clone();
        }
        store
            .add_to_collection(&collection.id, "memory", &id, false, "test")
            .expect("membership");
    }
    eprintln!("insert 10K memories + memberships: {:?}", insert.elapsed());

    let page_start = Instant::now();
    let page = store.collection_items(&collection.id, 50, 0).expect("page");
    eprintln!(
        "collection page (50 of {}): {:?}",
        page.total,
        page_start.elapsed()
    );

    let tree_start = Instant::now();
    let tree = store
        .list_collections(Some(&space.id), false)
        .expect("tree");
    eprintln!(
        "collection list: {:?} ({} rows)",
        tree_start.elapsed(),
        tree.len()
    );

    let membership_start = Instant::now();
    let memberships = store
        .item_memberships("memory", &first_id)
        .expect("memberships");
    eprintln!(
        "item memberships: {:?} ({} rows)",
        membership_start.elapsed(),
        memberships.len()
    );
}

#[test]
fn migration_8_is_additive_and_preserves_existing_rows() {
    let (dir, mut store) = open_store();
    let memory_id = add_memory(&mut store, "Written before the organization schema");
    let audit_head_before = store.audit_head().expect("audit");

    // Simulate the v7 shape on this disposable vault: remove the v8, v9 and
    // v10 tables and their migration records, keeping every knowledge row.
    // Re-running migrate must recreate them without touching the memory.
    {
        let conn = rusqlite::Connection::open(dir.path().join("vault").join("khemnora.db"))
            .expect("raw connection");
        conn.execute_batch(
            "DROP TABLE retrieval_cooccurrence;
             DROP TABLE retrieval_context_stats;
             DROP TABLE retrieval_learning_weights;
             DROP TABLE retrieval_learning_history;
             DROP TABLE memory_utility_estimates;
             DROP TABLE memory_utility_history;
             DROP TABLE memory_evolution_runs;
             DROP TABLE collection_members;
             DROP TABLE collections;
             DROP TABLE saved_views;
             DROP TABLE spaces;
             DROP TABLE memory_decisions;
             DROP TABLE memory_proposal_history;
             DROP TABLE feedback_adjustments;
             DROP TABLE task_feedback;
             DROP TABLE working_items;
             DROP TABLE memory_proposals;
             DROP TABLE maintenance_tasks;
             DROP TABLE memory_limits;
             DROP TABLE cognitive_settings;
             DROP TABLE memory_usage;
             DROP TABLE working_sessions;
             DROP TABLE memory_events;
             DROP TABLE reflection_runs;
             DROP TABLE autonomy_policies;
             DROP TABLE memory_quality_decisions;
             DROP TABLE notifications;
             DELETE FROM schema_migrations WHERE version IN (8, 9, 10, 11, 12, 13);",
        )
        .expect("downgrade copy");
    }
    let outcome = store.migrate().expect("migrate again");
    assert_eq!(outcome.applied, vec![8, 9, 10, 11, 12, 13]);
    assert_eq!(
        outcome.current_version,
        khemnora_core::migrations::latest_version()
    );

    let kept = store.get_memory(&memory_id).expect("get").expect("memory");
    assert_eq!(kept.content, "Written before the organization schema");
    assert_eq!(store.audit_head().expect("audit"), audit_head_before);
    assert_eq!(
        store.list_spaces(false).expect("spaces")[0].id,
        DEFAULT_SPACE_ID
    );
}

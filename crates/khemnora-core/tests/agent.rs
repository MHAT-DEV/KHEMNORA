use std::path::PathBuf;
use std::thread;

use khemnora_core::{
    AgentApi, AgentIdentity, KhemnoraError, MemoryFilter, MemoryKind, MemoryPatch, NewMemory, Store,
};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn agent(name: &str) -> AgentIdentity {
    AgentIdentity::new(name)
}

fn draft(content: &str) -> NewMemory {
    NewMemory::new(MemoryKind::Semantic, content)
}

fn active_memories(store: &Store) -> Vec<khemnora_core::Memory> {
    store
        .list_memories(&MemoryFilter::default())
        .expect("list memories")
}

fn all_memories(store: &Store) -> Vec<khemnora_core::Memory> {
    store
        .list_memories(&MemoryFilter {
            include_archived: true,
            limit: 1000,
            ..Default::default()
        })
        .expect("list all memories")
}

fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("vault.db");
    (dir, path)
}

#[test]
fn remember_creates_once_then_reuses_equivalent_content() {
    let mut store = setup();

    let first = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft("Hello   World"))
            .expect("remember first")
    };
    assert!(first.was_created());

    let second = {
        let mut api = AgentApi::new(&mut store, agent("beta"));
        api.remember(&draft("  hello \n\t WORLD  "))
            .expect("remember equivalent")
    };
    assert!(!second.was_created(), "equivalent content must be reused");
    assert_eq!(second.memory().id, first.memory().id);
    assert_eq!(active_memories(&store).len(), 1);
    assert_eq!(all_memories(&store).len(), 1);

    let third = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft("different content"))
            .expect("remember new")
    };
    assert!(third.was_created());
    assert_eq!(active_memories(&store).len(), 2);
}

#[test]
fn remember_ignores_archived_memories() {
    let mut store = setup();
    let original = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft("durable fact"))
            .expect("remember")
            .memory()
            .id
            .clone()
    };
    store.archive_memory(&original, "test").expect("archive");

    let replacement = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft("durable fact"))
            .expect("remember again")
    };
    assert!(replacement.was_created(), "archived memory must not dedupe");
    assert_ne!(replacement.memory().id, original);
    assert_eq!(active_memories(&store).len(), 1);
    assert_eq!(all_memories(&store).len(), 2);
}

#[test]
fn correct_bumps_revision_and_records_reason() {
    let mut store = setup();
    let id = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft("original text"))
            .expect("remember")
            .memory()
            .id
            .clone()
    };

    let reason = "fixed the wording";
    let corrected = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        let patch = MemoryPatch {
            content: Some("corrected text".to_string()),
            ..Default::default()
        };
        api.correct(&id, &patch, reason).expect("correct")
    };
    assert_eq!(corrected.revision, 2);
    assert_eq!(corrected.content, "corrected text");

    let revisions = store.memory_revisions(&id).expect("revisions");
    assert_eq!(revisions[0].revision, 2);
    assert_eq!(revisions[0].note.as_deref(), Some(reason));

    {
        let api = AgentApi::new(&mut store, agent("alpha"));
        assert!(api.verify(&id, 2).is_ok());
        let stale = api
            .verify(&id, 1)
            .expect_err("stale revision must conflict");
        assert!(matches!(stale, KhemnoraError::Conflict(_)));
        let message = stale.to_string();
        assert!(message.contains('2') && message.contains('1'), "{message}");

        let missing = api
            .verify("does-not-exist", 1)
            .expect_err("missing memory must not be found");
        assert!(matches!(missing, KhemnoraError::NotFound(_)));
    }

    {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        let patch = MemoryPatch {
            content: Some("no reason".to_string()),
            ..Default::default()
        };
        let empty_reason = api
            .correct(&id, &patch, "   ")
            .expect_err("empty reason must fail");
        assert!(matches!(empty_reason, KhemnoraError::Invalid(_)));

        let empty_patch = api
            .correct(&id, &MemoryPatch::default(), "reason")
            .expect_err("empty patch must fail");
        assert!(matches!(empty_patch, KhemnoraError::Invalid(_)));
    }
}

#[test]
fn merge_archives_source_and_preserves_tags() {
    let mut store = setup();
    let (source, target) = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        let mut source_draft = draft("source fact");
        source_draft.tags = vec!["source-tag".to_string(), "shared".to_string()];
        let mut target_draft = draft("target fact");
        target_draft.tags = vec!["target-tag".to_string(), "shared".to_string()];
        let source = api
            .remember(&source_draft)
            .expect("remember source")
            .memory()
            .id
            .clone();
        let target = api
            .remember(&target_draft)
            .expect("remember target")
            .memory()
            .id
            .clone();
        (source, target)
    };

    let merged = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.merge(&source, &target, Some("consolidated"))
            .expect("merge")
    };
    assert_eq!(merged.id, target);
    assert_eq!(merged.revision, 2);
    for tag in ["source-tag", "target-tag", "shared"] {
        assert!(merged.tags.iter().any(|t| t == tag), "missing tag {tag}");
    }

    let archived_source = store
        .get_memory(&source)
        .expect("get")
        .expect("source exists");
    assert!(
        archived_source.archived_at.is_some(),
        "source must be archived"
    );
    assert_eq!(
        store
            .get_memory(&target)
            .expect("get")
            .expect("target exists")
            .id,
        target
    );

    let links = store.memory_links(&source).expect("links");
    assert!(links.iter().any(|link| {
        link.link_type == "merged_into"
            && link.from_memory_id == source
            && link.to_memory_id == target
    }));
}

#[test]
fn operations_are_audited_under_the_agent_actor() {
    let mut store = setup();
    let id = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft("audited fact"))
            .expect("remember")
            .memory()
            .id
            .clone()
    };
    {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        let patch = MemoryPatch {
            confidence: Some(0.9),
            ..Default::default()
        };
        api.correct(&id, &patch, "raised confidence")
            .expect("correct");
    }

    let entries = store.audit_entries(50).expect("audit");
    assert!(
        entries
            .iter()
            .any(|entry| entry.actor == "agent:alpha" && entry.action == "memory.create"),
        "missing agent create audit entry"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.actor == "agent:alpha" && entry.action == "memory.update"),
        "missing agent update audit entry"
    );
}

#[test]
fn two_stores_over_one_database_see_each_others_writes() {
    let (_dir, path) = temp_db();
    let mut first = Store::open(&path).expect("open first");
    first.migrate().expect("migrate");
    let mut second = Store::open(&path).expect("open second");

    let id = {
        let mut api = AgentApi::new(&mut first, agent("alpha"));
        api.remember(&draft("shared fact"))
            .expect("remember")
            .memory()
            .id
            .clone()
    };
    let seen = second.get_memory(&id).expect("get from second");
    assert!(seen.is_some(), "second store must see the write");

    let corrected = {
        let mut api = AgentApi::new(&mut second, agent("beta"));
        let patch = MemoryPatch {
            content: Some("shared fact, corrected".to_string()),
            ..Default::default()
        };
        api.correct(&id, &patch, "corrected by beta")
            .expect("correct")
    };
    assert_eq!(corrected.revision, 2);
    let seen = first
        .get_memory(&id)
        .expect("get from first")
        .expect("exists");
    assert_eq!(seen.revision, 2);
    assert_eq!(seen.content, "shared fact, corrected");
}

#[test]
fn concurrent_agents_persist_all_writes() {
    let (_dir, path) = temp_db();
    {
        let mut store = Store::open(&path).expect("open");
        store.migrate().expect("migrate");
    }

    let mut handles = Vec::new();
    for worker in 0..2 {
        let path = path.clone();
        handles.push(thread::spawn(move || {
            let mut store = Store::open(&path).expect("open worker store");
            let mut api = AgentApi::new(&mut store, agent(&format!("worker-{worker}")));
            for index in 0..20 {
                let content = format!("worker {worker} memory {index}");
                api.remember(&draft(&content)).expect("remember");
            }
        }));
    }
    for handle in handles {
        handle.join().expect("worker thread");
    }

    let store = Store::open(&path).expect("reopen");
    let memories = all_memories(&store);
    assert_eq!(memories.len(), 40, "all concurrent writes must persist");
}

#[test]
fn thai_content_round_trips_through_remember() {
    let mut store = setup();
    let content = "ความจำระยะยาวช่วยให้เอเจนต์จำบริบทได้";
    let memory = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft(content)).expect("remember thai")
    };
    assert!(memory.was_created());
    assert_eq!(memory.memory().content, content);

    let spaced = format!("  {content}  ");
    let reused = {
        let mut api = AgentApi::new(&mut store, agent("alpha"));
        api.remember(&draft(&spaced)).expect("remember spaced thai")
    };
    assert!(!reused.was_created());
    assert_eq!(reused.memory().id, memory.memory().id);
    assert_eq!(active_memories(&store).len(), 1);
}

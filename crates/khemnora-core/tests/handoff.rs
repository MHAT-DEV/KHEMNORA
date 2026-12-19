//! Public-API integration tests for compact handoff packages.

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    HandoffPackage, HandoffRequest, KhemnoraError, Memory, MemoryKind, NewDocument, NewMemory,
    RetrievalQuery, Store, Tokenizer,
};

/// Whitespace-word tokenizer: predictable and independent of `tokens.rs`.
#[derive(Debug)]
struct StubTokenizer;

impl Tokenizer for StubTokenizer {
    fn name(&self) -> &str {
        "stub-whitespace"
    }

    fn count(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }

    fn is_exact(&self) -> bool {
        false
    }
}

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn create(
    store: &mut Store,
    kind: MemoryKind,
    content: &str,
    tags: &[&str],
    cues: &[&str],
) -> Memory {
    let mut new = NewMemory::new(kind, content);
    new.tags = tags.iter().map(|tag| tag.to_string()).collect();
    new.cue_anchors = cues.iter().map(|cue| cue.to_string()).collect();
    store.create_memory(&new, "test").expect("create memory")
}

/// Request that retrieves everything through the filter-only channel.
fn request(task: &str) -> HandoffRequest {
    HandoffRequest {
        query: RetrievalQuery::default(),
        ..HandoffRequest::new(task)
    }
}

fn same_content(a: &HandoffPackage, b: &HandoffPackage) -> bool {
    a.task == b.task
        && a.goal == b.goal
        && a.constraints == b.constraints
        && a.decisions == b.decisions
        && a.open_questions == b.open_questions
        && a.next_steps == b.next_steps
        && a.evidence == b.evidence
        && a.token_budget == b.token_budget
        && a.tokens_used == b.tokens_used
        && a.omitted_items == b.omitted_items
}

#[test]
fn buckets_fill_from_tags_cues_and_kinds() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let tokenizer = StubTokenizer;

    let goal = create(
        &mut store,
        MemoryKind::Semantic,
        "Ship the launch",
        &["goal"],
        &[],
    );
    let constraint = create(
        &mut store,
        MemoryKind::Semantic,
        "Budget capped at ten",
        &["constraint"],
        &[],
    );
    let decision = create(
        &mut store,
        MemoryKind::Project,
        "Chose SQLite storage",
        &[],
        &["decided"],
    );
    let question = create(
        &mut store,
        MemoryKind::Working,
        "Which deploy target",
        &["blocker"],
        &[],
    );
    let next = create(
        &mut store,
        MemoryKind::Procedural,
        "Write release notes",
        &["todo"],
        &[],
    );
    let filler = create(
        &mut store,
        MemoryKind::Semantic,
        "Unrelated filler",
        &[],
        &[],
    );

    // Attach evidence to the decision memory.
    let document = store
        .add_document(&NewDocument::new("Plan", "chose sqlite"), "test")
        .expect("add document");
    store
        .attach_source(
            &decision.id,
            Some(&document.id),
            Some("line 1"),
            None,
            "test",
        )
        .expect("attach source");

    let package = store
        .build_handoff(
            &request("plan the launch").with_budget(2_000),
            &tokenizer,
            &embedder,
        )
        .expect("handoff");

    assert_eq!(package.goal.as_deref(), Some("Ship the launch"));
    assert_eq!(package.constraints, vec!["Budget capped at ten"]);
    assert_eq!(package.decisions, vec!["Chose SQLite storage"]);
    assert_eq!(package.open_questions, vec!["Which deploy target"]);
    assert_eq!(package.next_steps, vec!["Write release notes"]);
    assert!(package.tokens_used <= package.token_budget);

    let ids: Vec<&str> = package
        .evidence
        .iter()
        .map(|evidence| evidence.memory_id.as_str())
        .collect();
    for memory in [&goal, &constraint, &decision, &question, &next, &filler] {
        assert!(ids.contains(&memory.id.as_str()));
    }
    let decision_evidence = package
        .evidence
        .iter()
        .find(|evidence| evidence.memory_id == decision.id)
        .expect("decision evidence");
    assert_eq!(
        decision_evidence.source_document_id.as_deref(),
        Some(document.id.as_str())
    );

    let rendered = package.render();
    assert!(rendered.contains("Task: plan the launch"));
    for evidence in &package.evidence {
        assert!(rendered.contains(&evidence.memory_id));
    }
}

#[test]
fn evidence_respects_max_items() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    for index in 0..5 {
        create(
            &mut store,
            MemoryKind::Semantic,
            &format!("Memory number {index}"),
            &[],
            &[],
        );
    }
    let mut handoff = request("everything");
    handoff.max_items = 2;
    handoff.token_budget = 2_000;

    let package = store
        .build_handoff(&handoff, &StubTokenizer, &embedder)
        .expect("handoff");
    assert_eq!(package.evidence.len(), 2);
    assert!(package.evidence.len() <= handoff.max_items);
}

#[test]
fn budget_is_never_exceeded_and_drops_are_counted() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    for index in 0..15 {
        create(
            &mut store,
            MemoryKind::Semantic,
            &format!("Evidence content with several words number {index}"),
            &[],
            &[],
        );
    }
    let handoff = request("tight budget").with_budget(40);

    let package = store
        .build_handoff(&handoff, &StubTokenizer, &embedder)
        .expect("handoff");
    assert!(package.tokens_used <= 40);
    assert_eq!(package.tokens_used, StubTokenizer.count(&package.render()));
    assert!(package.omitted_items > 0);
    assert!(package.evidence.len() + package.omitted_items <= 15);
}

#[test]
fn zero_budget_yields_empty_package() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    create(&mut store, MemoryKind::Semantic, "Anything", &["goal"], &[]);

    let package = store
        .build_handoff(&request("plan").with_budget(0), &StubTokenizer, &embedder)
        .expect("handoff");
    assert_eq!(package.token_budget, 0);
    assert_eq!(package.tokens_used, 0);
    assert_eq!(package.omitted_items, 0);
    assert!(package.goal.is_none());
    assert!(package.constraints.is_empty());
    assert!(package.decisions.is_empty());
    assert!(package.open_questions.is_empty());
    assert!(package.next_steps.is_empty());
    assert!(package.evidence.is_empty());
    assert!(package.render().contains("Task: plan"));
}

#[test]
fn empty_task_is_invalid() {
    let store = setup();
    let error = store
        .build_handoff(&request("   "), &StubTokenizer, &HashingEmbedder::default())
        .expect_err("empty task must fail");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
}

#[test]
fn duplicate_content_is_deduplicated_per_list() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    create(
        &mut store,
        MemoryKind::Semantic,
        "Keep the API stable",
        &["constraint"],
        &[],
    );
    create(
        &mut store,
        MemoryKind::Semantic,
        "Keep the API stable",
        &["constraint"],
        &[],
    );

    let package = store
        .build_handoff(
            &request("api").with_budget(2_000),
            &StubTokenizer,
            &embedder,
        )
        .expect("handoff");
    assert_eq!(package.constraints, vec!["Keep the API stable"]);
}

#[test]
fn output_is_deterministic_apart_from_created_at() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    create(
        &mut store,
        MemoryKind::Project,
        "Project alpha",
        &["goal"],
        &[],
    );
    create(
        &mut store,
        MemoryKind::Working,
        "Open thread",
        &["question"],
        &[],
    );

    let handoff = request("resume").with_budget(500);
    let first = store
        .build_handoff(&handoff, &StubTokenizer, &embedder)
        .expect("first");
    let second = store
        .build_handoff(&handoff, &StubTokenizer, &embedder)
        .expect("second");

    assert!(same_content(&first, &second));
    assert_eq!(first.render(), second.render());
}

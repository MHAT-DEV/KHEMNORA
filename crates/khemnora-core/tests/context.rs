//! Public-API integration tests for task-aware context assembly.
//!
//! `tokens.rs` is implemented independently, so these tests define a tiny
//! whitespace tokenizer instead of depending on the bundled heuristic one.

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    ContextProfile, ContextRequest, KhemnoraError, Memory, MemoryKind, NewEntity, NewMemory,
    NewRelationship, RetrievalQuery, Store, Tokenizer,
};

/// One token per whitespace-separated word. `is_exact` keeps its default false.
#[derive(Debug, Clone, Copy, Default)]
struct StubTokenizer;

impl Tokenizer for StubTokenizer {
    fn name(&self) -> &str {
        "stub-words"
    }

    fn count(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
}

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn semantic(store: &mut Store, content: &str) -> Memory {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
}

fn header_tokens(task: &str) -> usize {
    StubTokenizer.count(&format!("# Context: {task}\n"))
}

#[test]
fn profile_defaults() {
    assert_eq!(ContextProfile::Minimal.default_budget(), 800);
    assert_eq!(ContextProfile::Minimal.max_memories(), 4);
    assert!(!ContextProfile::Minimal.include_sources());
    assert!(!ContextProfile::Minimal.graph_expand());

    assert_eq!(ContextProfile::Balanced.default_budget(), 2_000);
    assert_eq!(ContextProfile::Balanced.max_memories(), 12);
    assert!(ContextProfile::Balanced.include_sources());
    assert!(!ContextProfile::Balanced.graph_expand());

    assert_eq!(ContextProfile::Comprehensive.default_budget(), 6_000);
    assert_eq!(ContextProfile::Comprehensive.max_memories(), 40);
    assert!(ContextProfile::Comprehensive.include_sources());
    assert!(ContextProfile::Comprehensive.graph_expand());

    let default = ContextRequest::default();
    assert_eq!(default.profile, ContextProfile::Balanced);
    assert_eq!(default.token_budget, 2_000);
    assert_eq!(default.max_memories, 12);
    assert!(default.include_sources);
    assert!(default.progressive);
    assert!(default.rerank);

    // Selecting a profile resets its derived defaults.
    let minimal = ContextRequest::new("task").with_profile(ContextProfile::Minimal);
    assert_eq!(minimal.token_budget, 800);
    assert_eq!(minimal.max_memories, 4);
    assert!(!minimal.include_sources);
}

#[test]
fn empty_task_is_invalid() {
    let store = setup();
    let error = store
        .assemble_context(
            &ContextRequest::new("   "),
            &StubTokenizer,
            &HashingEmbedder::default(),
        )
        .expect_err("empty task must fail");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
}

#[test]
fn zero_budget_returns_empty_context() {
    let store = setup();
    let context = store
        .assemble_context(
            &ContextRequest::new("anything").with_budget(0),
            &StubTokenizer,
            &HashingEmbedder::default(),
        )
        .expect("zero budget is not an error");
    assert!(context.sections.is_empty());
    assert_eq!(context.tokens_used, 0);
    assert_eq!(context.memories_included, 0);
    assert_eq!(context.memories_considered, 0);
    // Rendering must not exceed a zero budget either.
    assert_eq!(context.render(), "");
}

#[test]
fn budget_below_header_is_invalid() {
    let store = setup();
    // "# Context: t" is three whitespace tokens.
    let error = store
        .assemble_context(
            &ContextRequest::new("t").with_budget(2),
            &StubTokenizer,
            &HashingEmbedder::default(),
        )
        .expect_err("budget below the header must fail");
    assert!(matches!(error, KhemnoraError::Invalid(_)));
}

#[test]
fn empty_index_returns_header_only() {
    let store = setup();
    let context = store
        .assemble_context(
            &ContextRequest::new("what do I know"),
            &StubTokenizer,
            &HashingEmbedder::default(),
        )
        .expect("assemble");
    assert!(context.sections.is_empty());
    assert_eq!(context.tokens_used, header_tokens("what do I know"));
    assert_eq!(context.memories_considered, 0);
    assert_eq!(context.memories_included, 0);
    assert_eq!(context.memories_dropped, 0);
    assert!(context.memory_ids().is_empty());
    assert!(context.render().contains("what do I know"));
}

#[test]
fn budget_is_never_exceeded() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    semantic(
        &mut store,
        "Rust is fast. Memory is small. Bangkok is warm.",
    );
    semantic(&mut store, "กาแฟไทยอร่อยมาก");
    semantic(&mut store, "SQLite stores structured knowledge");
    store.reindex(&embedder).expect("reindex");

    for budget in [3usize, 4, 8, 20, 100, 2_000] {
        let request = ContextRequest::new("t").with_budget(budget);
        let context = store
            .assemble_context(&request, &StubTokenizer, &embedder)
            .expect("assemble");
        let summed: usize = context.sections.iter().map(|section| section.tokens).sum();
        assert_eq!(
            context.tokens_used,
            header_tokens("t") + summed,
            "budget {budget}: tokens_used must be header + sections"
        );
        assert!(
            context.tokens_used <= budget,
            "budget {budget}: used {}",
            context.tokens_used
        );
        assert!(
            StubTokenizer.count(&context.render()) <= budget,
            "budget {budget}: rendered context must fit"
        );
    }
}

#[test]
fn long_memory_is_truncated_to_the_budget() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi \
                omicron pi rho sigma tau upsilon phi chi psi omega";
    semantic(&mut store, long);
    store.reindex(&embedder).expect("reindex");

    let mut request = ContextRequest::new("alpha beta").with_budget(25);
    request.max_memories = 1;
    request.progressive = false;
    let context = store
        .assemble_context(&request, &StubTokenizer, &embedder)
        .expect("assemble");

    assert_eq!(context.memories_included, 1);
    let section = &context.sections[0];
    assert!(section.truncated, "long content must be marked truncated");
    assert_ne!(section.content, long);
    assert!(!section.content.is_empty());
    assert!(StubTokenizer.count(&section.content) > 0);
    assert!(context.tokens_used <= 25);
}

#[test]
fn duplicate_memories_collapse() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    semantic(&mut store, "Hello   World");
    semantic(&mut store, "hello world");
    store.reindex(&embedder).expect("reindex");

    let mut request = ContextRequest::new("hello world");
    request.progressive = false;
    let context = store
        .assemble_context(&request, &StubTokenizer, &embedder)
        .expect("assemble");

    assert_eq!(context.memories_considered, 2);
    assert_eq!(context.memories_included, 1);
    assert_eq!(context.duplicates_removed, 1);
    assert_eq!(context.memories_dropped, 1);
}

#[test]
fn sources_appear_only_when_requested_and_fitting() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let memory = semantic(&mut store, "Sourced fact");
    store
        .attach_source(
            &memory.id,
            None,
            Some("line 1"),
            Some("the evidence quote"),
            "test",
        )
        .expect("attach source");
    store.reindex(&embedder).expect("reindex");

    let mut plain = ContextRequest::new("sourced fact");
    plain.include_sources = false;
    let plain = store
        .assemble_context(&plain, &StubTokenizer, &embedder)
        .expect("assemble");
    assert_eq!(plain.sources_included, 0);
    assert!(plain
        .sections
        .iter()
        .all(|section| section.label == "memory"));

    let mut with_sources = ContextRequest::new("sourced fact");
    with_sources.include_sources = true;
    let context = store
        .assemble_context(&with_sources, &StubTokenizer, &embedder)
        .expect("assemble");
    assert_eq!(context.sources_included, 1);
    let source = context
        .sections
        .iter()
        .find(|section| section.label == "source")
        .expect("source section");
    assert_eq!(source.content, "the evidence quote");

    // Tight budget: the memory fits, the source does not.
    let mut tight = ContextRequest::new("sourced fact").with_budget(12);
    tight.include_sources = true;
    tight.max_memories = 1;
    tight.progressive = false;
    let context = store
        .assemble_context(&tight, &StubTokenizer, &embedder)
        .expect("assemble");
    assert_eq!(context.memories_included, 1);
    assert_eq!(context.sources_included, 0);
    assert!(context
        .sections
        .iter()
        .all(|section| section.label == "memory"));
}

#[test]
fn progressive_graph_expansion_adds_linked_neighbor() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let alpha = store
        .create_entity(&NewEntity::new("Alpha", "project"), "test")
        .expect("alpha");
    let beta = store
        .create_entity(&NewEntity::new("Beta", "project"), "test")
        .expect("beta");
    store
        .create_relationship(
            &NewRelationship::new(&alpha.id, "related_to", &beta.id),
            "test",
        )
        .expect("relationship");

    let mut seed_new = NewMemory::new(MemoryKind::Semantic, "Alpha launch sequence");
    seed_new.cue_anchors = vec!["alpha-launch".to_string()];
    let seed = store.create_memory(&seed_new, "test").expect("seed");
    let neighbor = semantic(&mut store, "Beta retrospective notes");
    store
        .link_memory_entity(&seed.id, &alpha.id, "mentioned", "test")
        .expect("link seed");
    store
        .link_memory_entity(&neighbor.id, &beta.id, "mentioned", "test")
        .expect("link neighbor");
    store.reindex(&embedder).expect("reindex");

    let query = RetrievalQuery {
        cue: Some("alpha-launch".to_string()),
        ..RetrievalQuery::default()
    };

    let mut plain = ContextRequest::new("alpha launch")
        .with_query(query.clone())
        .with_profile(ContextProfile::Minimal);
    plain.progressive = false;
    let context = store
        .assemble_context(&plain, &StubTokenizer, &embedder)
        .expect("assemble");
    assert_eq!(context.memory_ids(), vec![seed.id.clone()]);
    assert!(!context.progressive_expanded);
    assert!(!context.graph_expanded);

    let mut progressive = ContextRequest::new("alpha launch")
        .with_query(query)
        .with_profile(ContextProfile::Minimal);
    progressive.progressive = true;
    let context = store
        .assemble_context(&progressive, &StubTokenizer, &embedder)
        .expect("assemble");
    assert!(context.progressive_expanded);
    assert!(context.graph_expanded);
    assert!(context.memory_ids().contains(&neighbor.id));
    let neighbor_section = context
        .sections
        .iter()
        .find(|section| section.memory_id.as_deref() == Some(neighbor.id.as_str()))
        .expect("neighbor section");
    assert!(neighbor_section
        .channels
        .iter()
        .any(|channel| channel == "graph"));
}

#[test]
fn render_contains_task_and_ids_in_order() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let first = semantic(&mut store, "context alpha memory");
    let second = semantic(&mut store, "context beta memory");
    let third = semantic(&mut store, "context gamma memory");
    store.reindex(&embedder).expect("reindex");

    let mut request = ContextRequest::new("context memory");
    request.progressive = false;
    let context = store
        .assemble_context(&request, &StubTokenizer, &embedder)
        .expect("assemble");

    let ids = context.memory_ids();
    assert_eq!(ids.len(), 3);
    let expected: Vec<String> = context
        .sections
        .iter()
        .filter(|section| section.label == "memory")
        .filter_map(|section| section.memory_id.clone())
        .collect();
    assert_eq!(ids, expected);

    let known = [&first.id, &second.id, &third.id];
    for id in &ids {
        assert!(known.contains(&id), "unexpected id {id}");
    }

    let render = context.render();
    assert!(render.starts_with("# Context: context memory"));
    let mut position = 0;
    for id in &ids {
        let found = render[position..].find(id).expect("id in render");
        position += found + id.len();
    }
}

#[test]
fn thai_and_english_content_is_preserved() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let thai = semantic(&mut store, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
    semantic(&mut store, "Bangkok is the capital of Thailand");
    store.reindex(&embedder).expect("reindex");

    let mut request = ContextRequest::new("เมืองหลวงของประเทศไทย");
    request.progressive = false;
    let context = store
        .assemble_context(&request, &StubTokenizer, &embedder)
        .expect("assemble");

    assert!(context.memory_ids().contains(&thai.id));
    let section = context
        .sections
        .iter()
        .find(|section| section.memory_id.as_deref() == Some(thai.id.as_str()))
        .expect("thai section");
    assert_eq!(section.content, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
    assert!(context.render().contains("เมืองหลวงของประเทศไทย"));
}

//! Public-API integration tests for context-strategy evaluation.

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    ContextStrategy, EvaluationCase, EvaluationReport, Memory, MemoryKind, NewEntity, NewMemory,
    NewRelationship, RetrievalQuery, Store, Tokenizer,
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

fn create(store: &mut Store, kind: MemoryKind, content: &str) -> Memory {
    store
        .create_memory(&NewMemory::new(kind, content), "test")
        .expect("create memory")
}

fn strategies(report: &EvaluationReport) -> Vec<ContextStrategy> {
    report
        .metrics
        .iter()
        .map(|metric| metric.strategy)
        .collect()
}

#[test]
fn metrics_are_sane_and_full_history_recovers_relevant() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let first = create(
        &mut store,
        MemoryKind::Semantic,
        "Rust memory safety avoids data races",
    );
    let second = create(
        &mut store,
        MemoryKind::Semantic,
        "Rust ownership enforces safety",
    );
    create(
        &mut store,
        MemoryKind::Semantic,
        "Cats sleep for many hours",
    );
    create(
        &mut store,
        MemoryKind::Semantic,
        "Bangkok is the capital of Thailand",
    );
    create(
        &mut store,
        MemoryKind::Semantic,
        "Gardening tips for spring",
    );
    store.reindex(&embedder).expect("reindex");

    let case = EvaluationCase::new(
        "rust context",
        RetrievalQuery::for_text("Rust memory safety ownership"),
        vec![first.id.clone(), second.id.clone()],
    );
    let report = store
        .evaluate_context_strategies(&case, 1_000, &StubTokenizer, &embedder)
        .expect("evaluate");

    assert_eq!(
        strategies(&report),
        vec![
            ContextStrategy::FullHistory,
            ContextStrategy::Selective,
            ContextStrategy::Hybrid
        ]
    );
    assert_eq!(report.case, "rust context");
    assert_eq!(report.token_budget, 1_000);

    for metric in &report.metrics {
        assert!(metric.tokens_used <= 1_000);
        assert_eq!(metric.relevant_total, 2);
        assert!(metric.relevant_found <= metric.relevant_total);
        assert!(metric.precision >= 0.0 && metric.precision <= 1.0);
        assert!(metric.recall >= 0.0 && metric.recall <= 1.0);
    }

    let full = &report.metrics[0];
    assert_eq!(full.strategy, ContextStrategy::FullHistory);
    assert_eq!(full.relevant_found, 2);
    assert_eq!(full.recall, 1.0);
}

#[test]
fn hybrid_expansion_recovers_graph_linked_relevant_memory() {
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

    let launch = create(&mut store, MemoryKind::Semantic, "Alpha launch sequence");
    let retrospective = create(&mut store, MemoryKind::Project, "Beta retrospective notes");
    store
        .link_memory_entity(&launch.id, &alpha.id, "mentioned", "test")
        .expect("link launch");
    store
        .link_memory_entity(&retrospective.id, &beta.id, "mentioned", "test")
        .expect("link retrospective");
    store.reindex(&embedder).expect("reindex");

    let case = EvaluationCase::new(
        "graph recovery",
        RetrievalQuery::for_text("Alpha launch"),
        vec![retrospective.id.clone()],
    );
    let report = store
        .evaluate_context_strategies(&case, 1_000, &StubTokenizer, &embedder)
        .expect("evaluate");

    let selective = &report.metrics[1];
    let hybrid = &report.metrics[2];
    assert_eq!(selective.strategy, ContextStrategy::Selective);
    assert_eq!(hybrid.strategy, ContextStrategy::Hybrid);
    assert_eq!(selective.relevant_found, 0);
    assert_eq!(selective.recall, 0.0);
    assert_eq!(hybrid.relevant_found, 1);
    assert_eq!(hybrid.recall, 1.0);
}

#[test]
fn empty_relevant_list_yields_zero_recall() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    create(&mut store, MemoryKind::Semantic, "Some context");
    store.reindex(&embedder).expect("reindex");

    let case = EvaluationCase::new(
        "no ground truth",
        RetrievalQuery::for_text("context"),
        Vec::new(),
    );
    let report = store
        .evaluate_context_strategies(&case, 100, &StubTokenizer, &embedder)
        .expect("evaluate");

    for metric in &report.metrics {
        assert_eq!(metric.relevant_total, 0);
        assert_eq!(metric.relevant_found, 0);
        assert_eq!(metric.recall, 0.0);
        assert!(metric.precision >= 0.0 && metric.precision <= 1.0);
    }
}

#[test]
fn tiny_budget_is_respected() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    for index in 0..10 {
        create(
            &mut store,
            MemoryKind::Semantic,
            &format!("Context memory with words number {index}"),
        );
    }
    store.reindex(&embedder).expect("reindex");

    let case = EvaluationCase::new(
        "tiny",
        RetrievalQuery::for_text("context memory"),
        Vec::new(),
    );
    let report = store
        .evaluate_context_strategies(&case, 5, &StubTokenizer, &embedder)
        .expect("evaluate");
    for metric in &report.metrics {
        assert!(metric.tokens_used <= 5);
    }
}

#[test]
fn report_is_deterministic() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let memory = create(&mut store, MemoryKind::Semantic, "Deterministic context");
    create(&mut store, MemoryKind::Working, "Another memory");
    store.reindex(&embedder).expect("reindex");

    let case = EvaluationCase::new(
        "determinism",
        RetrievalQuery::for_text("deterministic context"),
        vec![memory.id.clone()],
    );
    let first = store
        .evaluate_context_strategies(&case, 100, &StubTokenizer, &embedder)
        .expect("first");
    let second = store
        .evaluate_context_strategies(&case, 100, &StubTokenizer, &embedder)
        .expect("second");
    assert_eq!(first, second);
}

// ------------------------------------------------------- ranked retrieval

#[test]
fn ranking_metrics_match_hand_computed_values() {
    let ranked: Vec<String> = ["a", "b", "c", "d"]
        .iter()
        .map(|id| id.to_string())
        .collect();
    let relevant: Vec<String> = ["b", "d"].iter().map(|id| id.to_string()).collect();

    let metrics = khemnora_core::ranking_metrics(&ranked, &relevant, 4);
    assert_eq!(metrics.k, 4);
    assert!((metrics.recall - 1.0).abs() < 1e-12);
    assert!((metrics.precision - 0.5).abs() < 1e-12);
    assert!((metrics.mrr - 0.5).abs() < 1e-12);
    let expected_ndcg = (1.0 / 3f64.log2() + 1.0 / 5f64.log2()) / (1.0 + 1.0 / 3f64.log2());
    assert!((metrics.ndcg - expected_ndcg).abs() < 1e-12);

    let top_one = khemnora_core::ranking_metrics(&ranked, &relevant, 1);
    assert_eq!(top_one.recall, 0.0);
    assert_eq!(top_one.mrr, 0.0);
    assert_eq!(top_one.ndcg, 0.0);

    let zero = khemnora_core::ranking_metrics(&ranked, &relevant, 0);
    assert_eq!(
        (zero.recall, zero.precision, zero.mrr, zero.ndcg),
        (0.0, 0.0, 0.0, 0.0)
    );
}

#[test]
fn ranking_metrics_deduplicate_and_handle_empty_ground_truth() {
    let ranked: Vec<String> = ["a", "a", "b"].iter().map(|id| id.to_string()).collect();
    let relevant = vec!["b".to_string()];
    let metrics = khemnora_core::ranking_metrics(&ranked, &relevant, 3);
    assert!((metrics.mrr - 0.5).abs() < 1e-12, "{metrics:?}");

    let empty = khemnora_core::ranking_metrics(&ranked, &[], 3);
    assert_eq!(empty.recall, 0.0);
    assert_eq!(empty.ndcg, 0.0);
}

#[test]
fn multilingual_retrieval_evaluation_has_ground_truth_for_every_case() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let english = create(
        &mut store,
        MemoryKind::Semantic,
        "SQLite WAL allows concurrent readers and writers",
    );
    let thai = create(
        &mut store,
        MemoryKind::Semantic,
        "กรุงเทพเป็นเมืองหลวงของประเทศไทย",
    );
    let chinese = create(&mut store, MemoryKind::Semantic, "北京是中国的首都");
    let mixed = create(
        &mut store,
        MemoryKind::Semantic,
        "KHEMNORA ใช้ SQLite เก็บความจำ",
    );
    create(
        &mut store,
        MemoryKind::Semantic,
        "unrelated gardening notes",
    );
    store.reindex(&embedder).expect("reindex");

    let cases = vec![
        EvaluationCase::new(
            "english",
            RetrievalQuery::for_text("concurrent readers SQLite"),
            vec![english.id.clone()],
        ),
        EvaluationCase::new(
            "thai",
            RetrievalQuery::for_text("เมืองหลวงประเทศไทย"),
            vec![thai.id.clone()],
        ),
        EvaluationCase::new(
            "chinese",
            RetrievalQuery::for_text("中国的首都"),
            vec![chinese.id.clone()],
        ),
        EvaluationCase::new(
            "mixed",
            RetrievalQuery::for_text("SQLite เก็บความจำ"),
            vec![mixed.id.clone()],
        ),
    ];
    let report = store
        .evaluate_retrieval(&cases, &embedder, 5)
        .expect("evaluate");
    for case in &report.cases {
        assert_eq!(
            case.metrics.recall, 1.0,
            "ground truth not retrieved for {}: {:?}",
            case.case, case.metrics
        );
    }
    assert_eq!(report.mean_recall, 1.0);
    assert!(report.mean_mrr > 0.0);
    assert!(report.mean_ndcg > 0.0);
}

#[test]
fn retrieval_evaluation_report_is_reproducible_and_bounded() {
    let mut store = setup();
    let embedder = HashingEmbedder::default();
    let first = create(
        &mut store,
        MemoryKind::Semantic,
        "Rust ownership keeps memory safe",
    );
    let second = create(
        &mut store,
        MemoryKind::Semantic,
        "SQLite WAL allows concurrent readers",
    );
    create(
        &mut store,
        MemoryKind::Semantic,
        "Bangkok street food guide",
    );
    store.reindex(&embedder).expect("reindex");

    let cases = vec![
        EvaluationCase::new(
            "rust",
            RetrievalQuery::for_text("Rust ownership memory"),
            vec![first.id.clone()],
        ),
        EvaluationCase::new(
            "sqlite",
            RetrievalQuery::for_text("SQLite concurrent readers"),
            vec![second.id.clone()],
        ),
    ];
    let report = store
        .evaluate_retrieval(&cases, &embedder, 5)
        .expect("evaluate retrieval");
    assert_eq!(report.k, 5);
    assert_eq!(report.cases.len(), 2);
    assert_eq!(report.cases[0].case, "rust");
    for value in [report.mean_recall, report.mean_mrr, report.mean_ndcg] {
        assert!((0.0..=1.0).contains(&value), "{value}");
    }
    assert!(report.mean_recall > 0.0);
    let repeat = store
        .evaluate_retrieval(&cases, &embedder, 5)
        .expect("repeat");
    assert_eq!(report, repeat);
}

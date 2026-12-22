//! Memory quality review: detection, stable ids, decisions, and the
//! guarantee that a decision never changes memory content.

use khemnora_core::quality_review::{QualityDecisionStatus, QualityIssueKind, QualityScanOptions};
use khemnora_core::{MemoryKind, NewClaim, NewMemory, Store, VerificationStatus};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn add(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
        .id
}

fn add_ai_memory(store: &mut Store, content: &str) -> String {
    let mut memory = NewMemory::new(MemoryKind::Semantic, content);
    memory.verification = VerificationStatus::AiGenerated;
    store.create_memory(&memory, "test").expect("create").id
}

fn claim(store: &mut Store, subject: &str, predicate: &str, object: &str, number: f64) -> String {
    let draft = NewClaim::new(subject, predicate, object).with_number(number, "people");
    store.add_claim(&draft, "test").expect("claim").id
}

#[test]
fn scan_finds_duplicates_similarity_conflicts_and_provenance() {
    let mut store = setup();
    add(&mut store, "Backups run at noon.");
    add(&mut store, "Backups run at noon.");
    add(&mut store, "backups run at noon");
    add(&mut store, "The office is in Bangkok, Thailand.");
    add(&mut store, "The office is in Bangkok.");
    add_ai_memory(&mut store, "A model wrote this with no source.");
    claim(&mut store, "Acme", "employees", "120", 120.0);
    claim(&mut store, "Acme", "employees", "80", 80.0);

    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.3,
            ..Default::default()
        })
        .expect("scan");

    let kinds: Vec<QualityIssueKind> = report.issues.iter().map(|issue| issue.kind).collect();
    assert!(kinds.contains(&QualityIssueKind::Duplicate), "{kinds:?}");
    assert!(
        kinds.contains(&QualityIssueKind::NearDuplicate),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&QualityIssueKind::Contradiction),
        "{kinds:?}"
    );
    assert!(
        kinds.contains(&QualityIssueKind::WeakProvenance),
        "{kinds:?}"
    );
    assert!(report.duplicate_groups >= 1);
    assert!(report.near_pairs >= 1);
    assert!(report.claim_pairs >= 1);
    assert!(!report.bounded);

    for issue in &report.issues {
        assert!(!issue.id.is_empty());
        assert!(!issue.memory_ids.is_empty() || !issue.claim_ids.is_empty());
        assert!(!issue.explanation.is_empty());
        assert!(issue.decision.is_none());
        if issue.certainty == khemnora_core::quality_review::QualityCertainty::Definite {
            assert!(issue.confidence >= 0.9);
        }
    }
}

#[test]
fn scan_is_deterministic() {
    let mut store = setup();
    add(&mut store, "Same text.");
    add(&mut store, "Same text.");
    add(&mut store, "Similar text here.");
    add(&mut store, "Similar text here!");
    claim(&mut store, "Acme", "employees", "120", 120.0);
    claim(&mut store, "Acme", "employees", "80", 80.0);

    let options = QualityScanOptions {
        near_duplicate_threshold: 0.3,
        ..Default::default()
    };
    let first = store.scan_quality_issues(&options).expect("first");
    let second = store.scan_quality_issues(&options).expect("second");
    let first_ids: Vec<&str> = first.issues.iter().map(|issue| issue.id.as_str()).collect();
    let second_ids: Vec<&str> = second
        .issues
        .iter()
        .map(|issue| issue.id.as_str())
        .collect();
    assert_eq!(first_ids, second_ids);
    assert_eq!(first.by_kind, second.by_kind);
}

#[test]
fn decisions_attach_filter_and_never_touch_memories() {
    let mut store = setup();
    let first = add(&mut store, "Duplicate content.");
    let second = add(&mut store, "Duplicate content.");
    let before = store.list_memories(&Default::default()).expect("memories");
    let report = store
        .scan_quality_issues(&Default::default())
        .expect("scan");
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.kind == QualityIssueKind::Duplicate)
        .expect("duplicate issue")
        .clone();

    let decision = store
        .record_quality_decision(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            QualityDecisionStatus::Dismissed,
            Some("intentional repetition"),
            "tester",
        )
        .expect("record");
    assert_eq!(decision.status, QualityDecisionStatus::Dismissed);
    assert_eq!(decision.memory_ids, issue.memory_ids);

    let after = store.list_memories(&Default::default()).expect("memories");
    assert_eq!(before.len(), after.len());
    for id in [&first, &second] {
        let memory = store.get_memory(id).expect("get").expect("exists");
        assert_eq!(memory.content, "Duplicate content.");
    }

    let filtered = store
        .scan_quality_issues(&Default::default())
        .expect("scan");
    assert!(
        !filtered
            .issues
            .iter()
            .any(|candidate| candidate.id == issue.id),
        "dismissed issue should be hidden by default"
    );

    let all = store
        .scan_quality_issues(&QualityScanOptions {
            include_decided: true,
            ..Default::default()
        })
        .expect("scan all");
    let decided = all
        .issues
        .iter()
        .find(|candidate| candidate.id == issue.id)
        .expect("decided issue");
    assert!(decided.decision.is_some());
    assert!(!decided.is_open());
}

#[test]
fn decisions_can_be_replaced_and_cleared() {
    let mut store = setup();
    add(&mut store, "Repeated.");
    add(&mut store, "Repeated.");
    let report = store
        .scan_quality_issues(&Default::default())
        .expect("scan");
    let issue = report.issues.first().expect("issue").clone();

    store
        .record_quality_decision(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            QualityDecisionStatus::Dismissed,
            None,
            "tester",
        )
        .expect("dismiss");
    store
        .record_quality_decision(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            QualityDecisionStatus::Resolved,
            Some("merged manually"),
            "tester",
        )
        .expect("resolve");
    let decision = store
        .quality_decision(&issue.id)
        .expect("read")
        .expect("exists");
    assert_eq!(decision.status, QualityDecisionStatus::Resolved);
    assert_eq!(decision.note.as_deref(), Some("merged manually"));
    assert_eq!(store.quality_decisions().expect("list").len(), 1);

    assert!(store
        .clear_quality_decision(&issue.id, "tester")
        .expect("clear"));
    assert!(store.quality_decision(&issue.id).expect("read").is_none());
    assert!(!store
        .clear_quality_decision(&issue.id, "tester")
        .expect("clear again"));
}

#[test]
fn decisions_survive_reopening_and_migration_is_idempotent() {
    use tempfile::TempDir;

    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    add(&mut store, "Persistent duplicate.");
    add(&mut store, "Persistent duplicate.");
    let report = store
        .scan_quality_issues(&Default::default())
        .expect("scan");
    let issue = report.issues.first().expect("issue").clone();
    store
        .record_quality_decision(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            QualityDecisionStatus::Resolved,
            Some("kept intentionally"),
            "tester",
        )
        .expect("record");
    drop(store);

    let mut reopened = Store::open(&path).expect("reopen");
    let outcome = reopened.migrate().expect("migrate again");
    assert!(outcome.applied.is_empty(), "no pending migration expected");
    let decision = reopened
        .quality_decision(&issue.id)
        .expect("read")
        .expect("kept decision");
    assert_eq!(decision.status, QualityDecisionStatus::Resolved);
    assert_eq!(decision.note.as_deref(), Some("kept intentionally"));
    assert_eq!(
        reopened
            .list_memories(&Default::default())
            .expect("memories")
            .len(),
        2
    );
}

#[test]
fn empty_issue_id_is_rejected() {
    let mut store = setup();
    let error = store
        .record_quality_decision(
            "  ",
            QualityIssueKind::Duplicate,
            &[],
            QualityDecisionStatus::Dismissed,
            None,
            "tester",
        )
        .expect_err("must reject");
    assert!(error.to_string().contains("cannot be empty"));
}

#[test]
fn invalid_threshold_is_rejected() {
    let store = setup();
    let error = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 1.5,
            ..Default::default()
        })
        .expect_err("must reject");
    assert!(error.to_string().contains("between 0 and 1"));
}

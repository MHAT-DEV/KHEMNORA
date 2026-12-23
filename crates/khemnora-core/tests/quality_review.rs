//! Memory quality review: detection, stable ids, decisions, and the
//! guarantee that a decision never changes memory content.

use khemnora_core::quality_review::{QualityDecisionStatus, QualityIssueKind, QualityScanOptions};
use khemnora_core::{
    CompletionRequest, CompletionResponse, KhemnoraError, LanguageProvider, MemoryKind,
    MemoryPatch, NewClaim, NewMemory, Store, VerificationStatus,
};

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

#[test]
fn bounded_scan_counts_every_open_issue_but_returns_one_page() {
    let mut store = setup();
    add(&mut store, "Repeated one.");
    add(&mut store, "Repeated one.");
    add(&mut store, "Repeated two.");
    add(&mut store, "Repeated two.");
    add(&mut store, "Repeated three.");
    add(&mut store, "Repeated three.");
    add_ai_memory(&mut store, "Model text one without a source.");
    add_ai_memory(&mut store, "Model text two without a source.");
    add_ai_memory(&mut store, "Model text three without a source.");
    let report = store
        .scan_quality_issues(&QualityScanOptions {
            limit: 2,
            near_duplicate_threshold: 0.3,
            ..Default::default()
        })
        .expect("scan");
    assert_eq!(report.issues.len(), 2);
    assert!(report.bounded);
    assert!(
        report.open_total > report.issues.len(),
        "open_total={} page={}",
        report.open_total,
        report.issues.len()
    );
}

#[test]
fn pair_lookup_is_re_derived_and_rejects_unknown_or_single_memory_issues() {
    let mut store = setup();
    add(&mut store, "Pair content.");
    let pair_id = add(&mut store, "Pair content.");
    add_ai_memory(&mut store, "A model wrote this with no source.");
    let report = store
        .scan_quality_issues(&Default::default())
        .expect("scan");
    let duplicate = report
        .issues
        .iter()
        .find(|issue| issue.memory_ids.len() == 2)
        .expect("duplicate pair");
    let (issue, left, right) = store
        .quality_pair_memories(&duplicate.id, 0.6)
        .expect("pair");
    assert_eq!(issue.id, duplicate.id);
    assert!(left.id != right.id);
    assert!(left.id == pair_id || right.id == pair_id);

    let single = report
        .issues
        .iter()
        .find(|issue| issue.memory_ids.len() == 1)
        .expect("single-memory issue");
    let error = store
        .quality_pair_memories(&single.id, 0.6)
        .expect_err("reject");
    assert!(
        error.to_string().contains("exactly two memories"),
        "{error}"
    );

    let error = store
        .quality_pair_memories("duplicate:does-not-exist", 0.6)
        .expect_err("unknown");
    assert!(error.to_string().contains("rescan"), "{error}");
}

#[test]
fn pair_lookup_uses_the_same_threshold_as_the_scan() {
    let mut store = setup();
    add(&mut store, "The deployment database is SQLite.");
    add(&mut store, "Our deployment stores its database in SQLite.");
    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.3,
            ..Default::default()
        })
        .expect("scan");
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.kind == QualityIssueKind::NearDuplicate)
        .expect("near duplicate at 0.3");
    assert!(
        store.quality_pair_memories(&issue.id, 0.6).is_err(),
        "a stricter threshold must not silently claim the issue"
    );
    let (found, _, _) = store
        .quality_pair_memories(&issue.id, 0.3)
        .expect("same threshold finds it");
    assert_eq!(found.id, issue.id);
}

#[test]
fn decided_issue_stays_comparable_and_decisions_are_not_memories() {
    let mut store = setup();
    add(&mut store, "Decided pair.");
    add(&mut store, "Decided pair.");
    let report = store
        .scan_quality_issues(&Default::default())
        .expect("scan");
    let issue = report.issues.first().expect("issue").clone();
    let before = store
        .get_memory(&issue.memory_ids[0])
        .expect("get")
        .expect("exists");
    store
        .record_quality_decision(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            QualityDecisionStatus::Resolved,
            None,
            "tester",
        )
        .expect("decide");
    let (decided, left, _) = store.quality_pair_memories(&issue.id, 0.6).expect("pair");
    assert!(decided.decision.is_some());
    assert_eq!(left.content, before.content);
    assert_eq!(left.revision, before.revision);
}

fn claim_with_time(
    store: &mut Store,
    subject: &str,
    predicate: &str,
    object: &str,
    number: f64,
    from: Option<&str>,
    to: Option<&str>,
) -> String {
    let draft = NewClaim::new(subject, predicate, object)
        .with_number(number, "people")
        .with_validity(from.map(str::to_string), to.map(str::to_string));
    store.add_claim(&draft, "test").expect("claim").id
}

fn issue_for_claims(
    report: &khemnora_core::quality_review::QualityScanReport,
    left: &str,
    right: &str,
) -> Option<khemnora_core::quality_review::QualityIssue> {
    report
        .issues
        .iter()
        .find(|issue| {
            issue.claim_ids.iter().any(|id| id == left)
                && issue.claim_ids.iter().any(|id| id == right)
        })
        .cloned()
}

#[test]
fn claim_issues_distinguish_explicit_possible_and_complementary_relations() {
    use khemnora_core::quality_review::QualityAssessment;

    let mut store = setup();
    let explicit_a = claim_with_time(
        &mut store,
        "ExplicitCo",
        "employees",
        "120",
        120.0,
        Some("2024-01-01T00:00:00Z"),
        Some("2024-12-31T00:00:00Z"),
    );
    let explicit_b = claim_with_time(
        &mut store,
        "ExplicitCo",
        "employees",
        "80",
        80.0,
        Some("2024-01-01T00:00:00Z"),
        Some("2024-12-31T00:00:00Z"),
    );
    let possible_a = claim_with_time(
        &mut store,
        "PossibleCo",
        "employees",
        "120",
        120.0,
        None,
        None,
    );
    let possible_b = claim_with_time(
        &mut store,
        "PossibleCo",
        "employees",
        "80",
        80.0,
        None,
        None,
    );
    let old_a = claim_with_time(
        &mut store,
        "OldCo",
        "employees",
        "120",
        120.0,
        Some("2023-01-01T00:00:00Z"),
        Some("2023-12-31T00:00:00Z"),
    );
    let old_b = claim_with_time(
        &mut store,
        "OldCo",
        "employees",
        "80",
        80.0,
        Some("2024-01-01T00:00:00Z"),
        Some("2024-12-31T00:00:00Z"),
    );
    let same_a = claim_with_time(
        &mut store,
        "SameCo",
        "employees",
        "120",
        120.0,
        Some("2023-01-01T00:00:00Z"),
        Some("2023-12-31T00:00:00Z"),
    );
    let same_b = claim_with_time(
        &mut store,
        "SameCo",
        "employees",
        "120 staff",
        120.0,
        Some("2024-01-01T00:00:00Z"),
        Some("2024-12-31T00:00:00Z"),
    );

    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.3,
            ..Default::default()
        })
        .expect("scan");

    let explicit = issue_for_claims(&report, &explicit_a, &explicit_b).expect("explicit issue");
    assert_eq!(
        explicit.assessment,
        QualityAssessment::ExplicitContradiction
    );
    assert_eq!(explicit.kind, QualityIssueKind::Contradiction);

    let possible = issue_for_claims(&report, &possible_a, &possible_b).expect("possible issue");
    assert_eq!(
        possible.assessment,
        QualityAssessment::PossibleContradiction
    );

    let old = issue_for_claims(&report, &old_a, &old_b).expect("supersession issue");
    assert_eq!(old.assessment, QualityAssessment::PossibleSupersession);
    assert_eq!(old.kind, QualityIssueKind::Outdated);
    assert!(old.explanation.contains("not assumed correct"));

    let same_issue = issue_for_claims(&report, &same_a, &same_b);
    assert!(
        same_issue.is_none(),
        "same assertion at different times is complementary, not an issue: {same_issue:?}"
    );
}

#[derive(Debug)]
struct FailingProvider;

impl LanguageProvider for FailingProvider {
    fn name(&self) -> &str {
        "failing"
    }

    fn model(&self) -> &str {
        "failing-1"
    }

    fn complete(&self, _request: &CompletionRequest) -> khemnora_core::Result<CompletionResponse> {
        Err(KhemnoraError::Provider(
            "model response did not contain a JSON object".to_string(),
        ))
    }
}

#[test]
fn a_failed_ai_comparison_writes_nothing() {
    let mut store = setup();
    let left = add(&mut store, "Backups run at noon.");
    let right = add(&mut store, "Backups run at noon.");
    let before_left = store.get_memory(&left).expect("read").expect("exists");
    let before_right = store.get_memory(&right).expect("read").expect("exists");

    let report = store
        .scan_quality_issues(&QualityScanOptions::default())
        .expect("scan");
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.memory_ids.contains(&left) && issue.memory_ids.contains(&right))
        .expect("duplicate pair issue");
    let (_, first, second) = store.quality_pair_memories(&issue.id, 0.6).expect("pair");

    let error = khemnora_core::memory_ai::compare_memory_pair(&FailingProvider, &first, &second)
        .expect_err("provider failure must surface");
    assert!(matches!(error, KhemnoraError::Provider(_)), "{error}");
    assert!(khemnora_core::memory_ai::next_step(&error).contains("JSON"));

    let after_left = store.get_memory(&left).expect("read").expect("exists");
    let after_right = store.get_memory(&right).expect("read").expect("exists");
    assert_eq!(before_left.revision, after_left.revision);
    assert_eq!(before_right.revision, after_right.revision);
    assert_eq!(before_left.content, after_left.content);
    assert_eq!(before_right.content, after_right.content);
    assert!(store.quality_decisions().expect("decisions").is_empty());
}

#[test]
fn related_knowledge_classifies_same_fact_overlap_and_shared_topic() {
    let mut store = setup();
    let base = add(
        &mut store,
        "The release train departs Friday at noon from platform four.",
    );
    let same = add(
        &mut store,
        "The release train departs Friday at noon from platform four.",
    );
    let topic = add(
        &mut store,
        "The release train departs Friday at noon from platform four on the northern line.",
    );
    let unrelated = add(
        &mut store,
        "Espresso needs a fine grind and short extraction.",
    );

    let rows = store.related_knowledge(&base, 10).expect("related");
    let find = |id: &str| rows.iter().find(|row| row.memory_id == id);
    assert_eq!(
        find(&same).expect("identical memory").relation.as_str(),
        "same_fact"
    );
    assert!(
        find(&topic).is_some(),
        "overlapping memory missing: {rows:?}"
    );
    assert!(find(&unrelated).is_none(), "unrelated memory was linked");

    let missing = store
        .related_knowledge("ghost", 5)
        .expect_err("unknown memory");
    assert!(missing.to_string().contains("ghost"), "{missing}");
}

#[test]
fn supersession_links_the_newer_memory_and_never_edits_either_one() {
    let mut store = setup();
    let old = add(&mut store, "The deploy window is Friday at 10:00.");
    let new = add(&mut store, "The deploy window is Friday at 14:00.");
    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.4,
            ..Default::default()
        })
        .expect("scan");
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.memory_ids.contains(&old) && issue.memory_ids.contains(&new))
        .expect("pair issue");
    let before_old = store.get_memory(&old).expect("read").expect("exists");
    let before_new = store.get_memory(&new).expect("read").expect("exists");

    let decision = store
        .record_supersession(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            &old,
            &new,
            Some("moved the window"),
            "test",
        )
        .expect("supersede");
    assert_eq!(decision.status, QualityDecisionStatus::Resolved);
    assert!(decision
        .note
        .as_deref()
        .is_some_and(|note| note.contains("moved the window")));

    let links = store.memory_links(&old).expect("links");
    assert!(links.iter().any(|link| {
        link.link_type == "supersedes" && link.from_memory_id == new && link.to_memory_id == old
    }));
    let after_old = store.get_memory(&old).expect("read").expect("exists");
    let after_new = store.get_memory(&new).expect("read").expect("exists");
    assert_eq!(before_old.revision, after_old.revision);
    assert_eq!(before_old.content, after_old.content);
    assert_eq!(before_new.revision, after_new.revision);
    assert_eq!(before_new.content, after_new.content);

    let error = store
        .record_supersession(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            &old,
            &old,
            None,
            "test",
        )
        .expect_err("self supersession");
    assert!(error.to_string().contains("itself"), "{error}");
}

#[test]
#[ignore = "large-vault timing; run with KHEM_PERF_MEMORIES=10000"]
fn related_knowledge_scales_to_a_large_vault() {
    let count: usize = std::env::var("KHEM_PERF_MEMORIES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1_000);
    let mut store = setup();
    let mut target = String::new();
    for index in 0..count {
        let content = format!(
            "Record {index} about the release train platform {} and the backup window.",
            index % 7
        );
        let id = add(&mut store, &content);
        if index == count / 2 {
            target = id;
        }
    }
    let started = std::time::Instant::now();
    let report = store
        .related_knowledge_page(&target, 20, 0)
        .expect("related");
    let elapsed = started.elapsed();
    println!(
        "memories={count} scanned={} available={} omitted={} bounded={} classified={} elapsed_ms={}",
        report.scanned,
        report.available,
        report.omitted,
        report.bounded,
        report.classified,
        elapsed.as_millis()
    );
    assert_eq!(report.scan_limit, 1000);
    assert!(report.scanned <= report.scan_limit);
    assert_eq!(report.available, count);
    assert_eq!(report.omitted, count.saturating_sub(report.scanned));
    assert_eq!(report.bounded, count > report.scan_limit);
    assert!(!report.snapshot.is_empty());
    assert!(elapsed.as_secs() < 60, "took {elapsed:?}");
}

#[test]
fn undo_supersession_removes_only_the_link_and_the_decision() {
    let mut store = setup();
    let old = add(&mut store, "The deploy window is Friday at 10:00.");
    let new = add(&mut store, "The deploy window is Friday at 14:00.");
    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.4,
            ..Default::default()
        })
        .expect("scan");
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.memory_ids.contains(&old) && issue.memory_ids.contains(&new))
        .expect("pair issue");
    store
        .record_supersession(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            &old,
            &new,
            None,
            "test",
        )
        .expect("supersede");
    let before_old = store.get_memory(&old).expect("read").expect("exists");
    let before_new = store.get_memory(&new).expect("read").expect("exists");

    let removed = store
        .undo_supersession(&issue.id, 0.4, "test")
        .expect("undo");
    assert_eq!(removed.link_type, "supersedes");
    assert_eq!(removed.from_memory_id, new);
    assert_eq!(removed.to_memory_id, old);
    assert!(store.memory_links(&old).expect("links").is_empty());
    assert!(store
        .quality_decision(&issue.id)
        .expect("decision")
        .is_none());
    let after_old = store.get_memory(&old).expect("read").expect("exists");
    let after_new = store.get_memory(&new).expect("read").expect("exists");
    assert_eq!(before_old.revision, after_old.revision);
    assert_eq!(before_old.content, after_old.content);
    assert_eq!(before_new.revision, after_new.revision);
    assert_eq!(before_new.content, after_new.content);

    let error = store
        .undo_supersession(&issue.id, 0.4, "test")
        .expect_err("nothing left to undo");
    assert!(error.to_string().contains("no supersedes link"), "{error}");
}

#[test]
fn undo_supersession_preserves_sources_revisions_and_audit() {
    let mut store = setup();
    let old = add(&mut store, "The deploy window is Friday at 10:00.");
    let new = add(&mut store, "The deploy window is Friday at 14:00.");
    store
        .update_memory(
            &old,
            &MemoryPatch {
                content: Some("The deploy window is Friday at 10:00 sharp.".to_string()),
                change_note: Some("clarified".to_string()),
                ..Default::default()
            },
            "test",
        )
        .expect("update");
    let old_source = store
        .attach_source(&old, None, Some("runbook.md"), Some("window 10:00"), "test")
        .expect("source");
    let new_source = store
        .attach_source(&new, None, None, Some("window 14:00"), "test")
        .expect("source");

    let report = store
        .scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: 0.4,
            ..Default::default()
        })
        .expect("scan");
    let issue = report
        .issues
        .iter()
        .find(|issue| issue.memory_ids.contains(&old) && issue.memory_ids.contains(&new))
        .expect("pair issue");
    store
        .record_supersession(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            &old,
            &new,
            Some("moved the window"),
            "test",
        )
        .expect("supersede");

    let before_old = store.get_memory(&old).expect("read").expect("exists");
    let before_new = store.get_memory(&new).expect("read").expect("exists");
    let before_old_revisions = store.memory_revisions(&old).expect("revisions");
    let before_new_revisions = store.memory_revisions(&new).expect("revisions");
    let before_audit = store.audit_entries(1_000).expect("audit").len();

    store
        .undo_supersession(&issue.id, 0.4, "test")
        .expect("undo");

    assert_eq!(
        store.memory_sources(&old).expect("sources"),
        vec![old_source]
    );
    assert_eq!(
        store.memory_sources(&new).expect("sources"),
        vec![new_source]
    );
    assert_eq!(
        store.memory_revisions(&old).expect("revisions"),
        before_old_revisions
    );
    assert_eq!(
        store.memory_revisions(&new).expect("revisions"),
        before_new_revisions
    );
    let after_old = store.get_memory(&old).expect("read").expect("exists");
    let after_new = store.get_memory(&new).expect("read").expect("exists");
    assert_eq!(before_old, after_old);
    assert_eq!(before_new, after_new);

    let audit = store.audit_entries(1_000).expect("audit");
    assert!(audit.len() > before_audit);
    assert!(audit.iter().any(|entry| entry.action == "memory.unlink"));
    assert!(audit
        .iter()
        .any(|entry| entry.action == "memory.quality.decision.clear"));
}

#[test]
fn related_knowledge_uses_claim_relations_between_different_texts() {
    let mut store = setup();
    let left = add(&mut store, "The API limit is one hundred requests.");
    let right = add(&mut store, "The API limit is two hundred requests.");
    for (memory, object, number) in [(&left, "100", 100.0), (&right, "200", 200.0)] {
        let mut draft = NewClaim::new("API", "rate limit", object).with_number(number, "requests");
        draft.memory_id = Some(memory.clone());
        store.add_claim(&draft, "test").expect("claim");
    }
    let rows = store.related_knowledge(&left, 10).expect("related");
    let row = rows
        .iter()
        .find(|row| row.memory_id == right)
        .expect("claim-related memory");
    assert_eq!(row.relation.as_str(), "possible_conflict");
    assert!(!row.claim_ids.is_empty());
}

#[test]
fn related_knowledge_reports_coverage_and_stable_paging() {
    let mut store = setup();
    let target = add(
        &mut store,
        "The release train departs Friday from platform four.",
    );
    let mut related_ids = Vec::new();
    for index in 0..5 {
        related_ids.push(add(
            &mut store,
            &format!("The release train departs Friday from platform four, variant {index}."),
        ));
    }
    add(&mut store, "Espresso needs a fine grind.");

    let first = store
        .related_knowledge_page(&target, 2, 0)
        .expect("first page");
    assert_eq!(first.scanned, 7);
    assert_eq!(first.available, 7);
    assert_eq!(first.omitted, 0);
    assert!(!first.bounded);
    assert_eq!(
        first.scan_limit,
        khemnora_core::quality_review::MAX_PROVENANCE_MEMORIES
    );
    assert_eq!(first.rows.len(), 2);
    assert_eq!(first.next_offset, Some(2));
    assert!(!first.snapshot.is_empty());

    let mut seen: Vec<String> = first.rows.iter().map(|row| row.memory_id.clone()).collect();
    let mut offset = 2;
    let mut previous = first.snapshot.clone();
    loop {
        let page = store
            .related_knowledge_page_checked(&target, 2, offset, Some(&previous))
            .expect("next page");
        assert!(!page.changed, "unchanged vault must keep the snapshot");
        assert_eq!(page.snapshot, previous);
        seen.extend(page.rows.iter().map(|row| row.memory_id.clone()));
        match page.next_offset {
            Some(next) => {
                offset = next;
                previous = page.snapshot;
            }
            None => break,
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 5, "paging duplicated or skipped rows");

    // A new candidate changes the snapshot: the old next page is not appended.
    add(
        &mut store,
        "The release train departs Friday from platform four, a new record.",
    );
    let stale = store
        .related_knowledge_page_checked(&target, 2, 2, Some(&first.snapshot))
        .expect("stale page");
    assert!(stale.changed);
    assert_ne!(stale.snapshot, first.snapshot);
}

#[test]
fn related_knowledge_deduplicates_a_memory_reachable_many_ways() {
    let mut store = setup();
    let target = add(&mut store, "Deployment checklist for the release train.");
    let other = add(&mut store, "Release train deployment checklist.");
    let topic = store
        .resolve_entity("Release train", Some("concept"), "test")
        .expect("entity");
    for role in ["mentioned", "subject", "context"] {
        store
            .link_memory_entity(&other, &topic.id, role, "test")
            .expect("link");
        store
            .link_memory_entity(&target, &topic.id, role, "test")
            .expect("link");
    }
    let report = store
        .related_knowledge_page(&target, 10, 0)
        .expect("related");
    let matching = report
        .rows
        .iter()
        .filter(|row| row.memory_id == other)
        .count();
    assert_eq!(matching, 1, "one row per neighbour memory");
    assert!(report.classified >= 1);
}

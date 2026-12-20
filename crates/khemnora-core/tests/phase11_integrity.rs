//! Phase 11 knowledge integrity: duplicate categories, temporal claim
//! reasoning, confidence, persistence and bounded scanning.

use std::time::Instant;

use khemnora_core::knowledge::{
    KnowledgeRelationFilter, KnowledgeRelationKind, KnowledgeSubjectKind, ProposalStatus,
};
use khemnora_core::{Claim, Memory, MemoryKind, NewClaim, NewDocument, NewMemory, Store};
use serde_json::json;

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn add_memory(store: &mut Store, content: &str) -> Memory {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
}

#[allow(clippy::too_many_arguments)]
fn claim(
    store: &mut Store,
    subject: &str,
    predicate: &str,
    object: &str,
    unit: Option<&str>,
    valid_from: Option<&str>,
    valid_to: Option<&str>,
    scope: serde_json::Value,
) -> Claim {
    let mut draft = NewClaim::new(subject, predicate, object)
        .with_validity(valid_from.map(str::to_string), valid_to.map(str::to_string));
    if let Some(unit) = unit {
        let number = object.parse::<f64>().unwrap_or(0.0);
        draft = draft.with_number(number, unit);
    }
    draft.scope = scope;
    store.add_claim(&draft, "test").expect("add claim")
}

fn relation_between(store: &Store, left: &Claim, right: &Claim) -> Option<KnowledgeRelationKind> {
    let filter = KnowledgeRelationFilter {
        status: None,
        ..Default::default()
    };
    let relations = store
        .knowledge_relations_for(KnowledgeSubjectKind::Claim, &left.id, &filter)
        .expect("relations");
    relations
        .into_iter()
        .find(|relation| relation.left_id == right.id || relation.right_id == right.id)
        .map(|relation| relation.relation)
}

fn claim_pair(
    pairs: &[khemnora_core::knowledge_integrity::ClaimRelationCandidate],
    left: &Claim,
    right: &Claim,
) -> Option<khemnora_core::knowledge_integrity::ClaimRelationCandidate> {
    pairs
        .iter()
        .find(|pair| {
            (pair.left.id == left.id && pair.right.id == right.id)
                || (pair.left.id == right.id && pair.right.id == left.id)
        })
        .cloned()
}

#[test]
fn duplicate_categories_are_distinct_and_multilingual() {
    let mut store = setup();
    let _exact_a = add_memory(&mut store, "Bangkok is the capital of Thailand");
    let _exact_b = add_memory(&mut store, "Bangkok is the capital of Thailand");
    let _punctuated = add_memory(&mut store, "Bangkok is the capital of Thailand!");
    let _near = add_memory(&mut store, "Bangkok is the capital city of Thailand");
    let _unrelated = add_memory(&mut store, "SQLite uses a write-ahead log");
    let _thai_a = add_memory(&mut store, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
    let _thai_b = add_memory(&mut store, "กรุงเทพเป็นเมืองหลวงของประเทศไทย");
    let _thai_spaced = add_memory(&mut store, "  กรุงเทพเป็นเมืองหลวงของประเทศไทย  ");

    let exact = store.find_exact_duplicate_groups(10).expect("exact");
    assert!(exact
        .iter()
        .any(|group| group.memories.iter().all(|memory| memory
            .content
            .starts_with("Bangkok is the capital of Thailand"))
            && group.memories.len() >= 2));
    assert!(exact.iter().any(|group| group
        .memories
        .iter()
        .all(|memory| memory.content.contains("กรุงเทพ"))));

    let normalized = store
        .find_normalized_duplicate_groups(10)
        .expect("normalized");
    assert!(normalized.iter().any(|group| group
        .memories
        .iter()
        .any(|memory| memory.content.ends_with('!'))));

    let near = store.find_near_duplicate_candidates(0.5, 20).expect("near");
    assert!(near.iter().any(|pair| {
        (pair.memory_a.content.contains("capital city")
            || pair.memory_b.content.contains("capital city"))
            && (pair.memory_a.content.contains("Bangkok")
                || pair.memory_b.content.contains("Bangkok"))
    }));
    assert!(!near.iter().any(|pair| {
        (pair.memory_a.content.contains("SQLite") && pair.memory_b.content.contains("กรุงเทพ"))
            || (pair.memory_b.content.contains("SQLite")
                && pair.memory_a.content.contains("กรุงเทพ"))
    }));
}

#[test]
fn claim_time_units_and_scope_are_classified_separately() {
    let mut store = setup();
    let base = claim(
        &mut store,
        "Acme",
        "employees",
        "120",
        Some("people"),
        Some("2024-01-01T00:00:00Z"),
        Some("2025-01-01T00:00:00Z"),
        json!({"region": "TH"}),
    );
    let later = claim(
        &mut store,
        "Acme",
        "employees",
        "150",
        Some("people"),
        Some("2025-02-01T00:00:00Z"),
        Some("2026-01-01T00:00:00Z"),
        json!({"region": "TH"}),
    );
    let overlapping = claim(
        &mut store,
        "Acme",
        "employees",
        "150",
        Some("people"),
        Some("2024-06-01T00:00:00Z"),
        Some("2024-12-01T00:00:00Z"),
        json!({"region": "TH"}),
    );
    let different_unit = claim(
        &mut store,
        "Acme",
        "employees",
        "150",
        Some("percent"),
        Some("2024-06-01T00:00:00Z"),
        Some("2024-12-01T00:00:00Z"),
        json!({"region": "TH"}),
    );
    let different_scope = claim(
        &mut store,
        "Acme",
        "employees",
        "150",
        Some("people"),
        Some("2024-06-01T00:00:00Z"),
        Some("2024-12-01T00:00:00Z"),
        json!({"region": "US"}),
    );
    let unknown_time = claim(
        &mut store,
        "Acme",
        "employees",
        "150",
        Some("people"),
        None,
        None,
        json!({"region": "TH"}),
    );
    let duplicate = claim(
        &mut store,
        "Acme",
        "employees",
        "120.0",
        Some("people"),
        Some("2024-02-01T00:00:00Z"),
        Some("2024-03-01T00:00:00Z"),
        json!({"region": "TH"}),
    );
    let mut negated = NewClaim::new("Acme", "employees", "120")
        .with_number(120.0, "people")
        .with_validity(
            Some("2024-02-01T00:00:00Z".into()),
            Some("2024-03-01T00:00:00Z".into()),
        );
    negated.scope = json!({"region": "TH"});
    negated.polarity = -1;
    let negated = store.add_claim(&negated, "test").expect("negated claim");

    let pairs = store.analyze_claim_relations(1000).expect("analyze");
    assert_eq!(
        claim_pair(&pairs, &base, &later).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::TemporallyDistinct)
    );
    assert_eq!(
        claim_pair(&pairs, &base, &overlapping).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::Contradicts)
    );
    assert_eq!(
        claim_pair(&pairs, &base, &different_unit).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::Uncertain)
    );
    assert_eq!(
        claim_pair(&pairs, &base, &different_scope).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::Uncertain)
    );
    assert_eq!(
        claim_pair(&pairs, &base, &unknown_time).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::Uncertain)
    );
    assert_eq!(
        claim_pair(&pairs, &base, &duplicate).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::Duplicate)
    );
    assert_eq!(
        claim_pair(&pairs, &base, &negated).map(|pair| pair.relation),
        Some(KnowledgeRelationKind::Contradicts)
    );

    let conflicts = store
        .temporal_conflicts(Some("Acme"), 100)
        .expect("conflicts");
    assert!(!conflicts.is_empty());
    assert!(conflicts.iter().all(|pair| matches!(
        pair.relation,
        KnowledgeRelationKind::Contradicts
            | KnowledgeRelationKind::TemporallyDistinct
            | KnowledgeRelationKind::Uncertain
    )));
}

#[test]
fn claims_at_requires_both_timelines() {
    let mut store = setup();
    let current = claim(
        &mut store,
        "Acme",
        "status",
        "active",
        None,
        Some("2000-01-01T00:00:00Z"),
        Some("2100-01-01T00:00:00Z"),
        json!({}),
    );
    let now = khemnora_core::now_rfc3339();
    let at = store
        .claims_at(&now, Some("Acme"), 10)
        .expect("claims at now");
    assert!(at.iter().any(|claim| claim.id == current.id));

    // A fact about 2024 recorded in 2026 was not believed in 2024.
    let historical = claim(
        &mut store,
        "Acme",
        "status",
        "planned",
        None,
        Some("2024-01-01T00:00:00Z"),
        Some("2024-12-01T00:00:00Z"),
        json!({}),
    );
    let at_2024 = store
        .claims_at("2024-06-01T00:00:00Z", Some("Acme"), 10)
        .expect("claims at 2024");
    assert!(!at_2024.iter().any(|claim| claim.id == historical.id));
}

#[test]
fn supersession_preserves_the_old_claim() {
    let mut store = setup();
    let old = claim(
        &mut store,
        "Acme",
        "employees",
        "120",
        Some("people"),
        Some("2024-01-01T00:00:00Z"),
        Some("2025-01-01T00:00:00Z"),
        json!({}),
    );
    let new = claim(
        &mut store,
        "Acme",
        "employees",
        "125",
        Some("people"),
        Some("2024-01-01T00:00:00Z"),
        Some("2025-01-01T00:00:00Z"),
        json!({}),
    );
    let closed = store
        .supersede_claim(&old.id, &new.id, Some("corrected count"), "test")
        .expect("supersede");
    assert_eq!(closed.status, khemnora_core::ClaimStatus::Superseded);
    assert!(closed.tx_to.is_some());
    assert_eq!(closed.superseded_by.as_deref(), Some(new.id.as_str()));
    // Valid time is history and is not rewritten.
    assert_eq!(closed.valid, old.valid);
    assert_eq!(
        relation_between(&store, &old, &new),
        Some(KnowledgeRelationKind::Supersedes)
    );
    assert!(store.get_claim(&old.id).expect("read").is_some());
}

#[test]
fn persistence_is_idempotent_and_never_changes_memories() {
    let mut store = setup();
    add_memory(&mut store, "KHEMNORA keeps original evidence");
    add_memory(&mut store, "KHEMNORA keeps original evidence");
    add_memory(&mut store, "KHEMNORA keeps original evidence!");
    claim(
        &mut store,
        "Acme",
        "employees",
        "120",
        Some("people"),
        Some("2024-01-01T00:00:00Z"),
        Some("2025-01-01T00:00:00Z"),
        json!({}),
    );
    claim(
        &mut store,
        "Acme",
        "employees",
        "150",
        Some("people"),
        Some("2024-06-01T00:00:00Z"),
        Some("2024-12-01T00:00:00Z"),
        json!({}),
    );
    let before = store
        .list_memories(&khemnora_core::MemoryFilter {
            include_archived: true,
            limit: 100,
            ..Default::default()
        })
        .expect("memories");
    let first = store
        .persist_integrity_candidates(0.5, 100, 0)
        .expect("persist");
    assert!(first.persisted > 0);
    let second = store
        .persist_integrity_candidates(0.5, 100, 0)
        .expect("persist again");
    assert_eq!(first.next_offset, second.next_offset);
    let after = store
        .list_memories(&khemnora_core::MemoryFilter {
            include_archived: true,
            limit: 100,
            ..Default::default()
        })
        .expect("memories after");
    assert_eq!(before.len(), after.len());
    for (a, b) in before.iter().zip(after.iter()) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.content, b.content);
        assert_eq!(a.revision, b.revision);
    }
}

#[test]
fn confidence_is_unknown_or_capped_without_reliability() {
    let mut store = setup();
    let bare = claim(
        &mut store,
        "Acme",
        "employees",
        "120",
        Some("people"),
        None,
        None,
        json!({}),
    );
    let explanation = store.explain_claim_confidence(&bare.id).expect("explain");
    assert_eq!(explanation.value, None);
    assert!(!explanation.unknowns.is_empty());

    let memory = add_memory(&mut store, "Acme reported 120 employees");
    let document = store
        .add_document(
            &NewDocument::new("Acme report", "Acme had 120 employees in 2024"),
            "test",
        )
        .expect("document");
    let mut draft = NewClaim::new("Acme", "employees", "120")
        .with_memory(&memory.id)
        .with_number(120.0, "people");
    draft.confidence = Some(0.9);
    let claim = store.add_claim(&draft, "test").expect("claim");
    store
        .add_claim_evidence(
            &claim.id,
            None,
            Some(&document.id),
            None,
            Some("120 employees"),
            "test",
        )
        .expect("evidence");
    let explanation = store.explain_claim_confidence(&claim.id).expect("explain");
    assert!(explanation.value.unwrap() <= 0.75);
    assert!(explanation
        .unknowns
        .iter()
        .any(|unknown| unknown.contains("unknown")));
}

#[test]
fn near_duplicate_scan_stays_bounded_on_a_larger_set() {
    let mut store = setup();
    for index in 0..300 {
        add_memory(
            &mut store,
            &format!(
                "Project {} note: component {} handles topic {} with detail {}",
                index,
                index % 17,
                index % 31,
                index % 7
            ),
        );
    }
    let started = Instant::now();
    let near = store
        .find_near_duplicate_candidates(0.4, 200)
        .expect("near");
    let elapsed = started.elapsed();
    assert!(near.len() <= 200);
    assert!(elapsed.as_secs() < 30, "bounded scan took {elapsed:?}");
}

#[test]
fn proposal_review_requires_an_explicit_decision() {
    let mut store = setup();
    let target = add_memory(&mut store, "Target memory");
    let member = add_memory(&mut store, "Member memory");
    let proposal = store
        .create_consolidation_proposal(&khemnora_core::NewConsolidationProposal {
            kind: khemnora_core::ConsolidationKind::MemoryMerge,
            target_kind: KnowledgeSubjectKind::Memory,
            target_id: target.id.clone(),
            member_ids: vec![member.id.clone()],
            rationale: Some("test proposal".into()),
            preview: json!({"effects": []}),
            requested_by: "test".into(),
        })
        .expect("proposal");
    assert_eq!(proposal.status, ProposalStatus::Proposed);
    let approved = store
        .review_consolidation_proposal(&proposal.id, true, "reviewer")
        .expect("approve");
    assert_eq!(approved.status, ProposalStatus::Approved);
    let rejected = store.review_consolidation_proposal(&proposal.id, false, "reviewer");
    assert!(rejected.is_err(), "approved proposal cannot be re-reviewed");
}

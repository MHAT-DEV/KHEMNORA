//! Claim lifecycle: supersession history, reversible corrections and
//! pairwise temporal explanations.

use khemnora_core::knowledge::{
    KnowledgeRelationFilter, KnowledgeRelationKind, KnowledgeSubjectKind, RelationStatus,
};
use khemnora_core::{Claim, NewClaim, Store};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn claim(
    store: &mut Store,
    subject: &str,
    predicate: &str,
    object: &str,
    valid_from: Option<&str>,
    valid_to: Option<&str>,
) -> Claim {
    let draft = NewClaim::new(subject, predicate, object)
        .with_validity(valid_from.map(str::to_string), valid_to.map(str::to_string));
    store.add_claim(&draft, "test").expect("add claim")
}

#[test]
fn history_follows_the_supersession_chain_from_any_version() {
    let mut store = setup();
    let first = claim(
        &mut store,
        "Bangkok",
        "population",
        "8 million",
        Some("2020-01-01T00:00:00Z"),
        None,
    );
    let second = claim(
        &mut store,
        "Bangkok",
        "population",
        "9 million",
        Some("2024-01-01T00:00:00Z"),
        None,
    );
    let third = claim(
        &mut store,
        "Bangkok",
        "population",
        "10 million",
        Some("2026-01-01T00:00:00Z"),
        None,
    );
    store
        .supersede_claim(&first.id, &second.id, Some("new census"), "test")
        .expect("supersede first");
    store
        .supersede_claim(&second.id, &third.id, Some("newer census"), "test")
        .expect("supersede second");

    let expected = vec![first.id.clone(), second.id.clone(), third.id.clone()];
    for start in [&first.id, &second.id, &third.id] {
        let history = store.claim_history(start).expect("history");
        let ids: Vec<String> = history.into_iter().map(|claim| claim.id).collect();
        assert_eq!(ids, expected, "history from {start}");
    }

    // Every version keeps its own validity interval and status.
    let history = store.claim_history(&first.id).expect("history");
    assert_eq!(history[0].status.as_str(), "superseded");
    assert_eq!(history[1].status.as_str(), "superseded");
    assert_eq!(history[2].status.as_str(), "asserted");
    assert_eq!(
        history[0].valid.from.as_deref(),
        Some("2020-01-01T00:00:00Z")
    );
    assert!(store.claim_history("missing-claim").is_err());
}

#[test]
fn undo_supersession_restores_the_earlier_claim_and_keeps_audit() {
    let mut store = setup();
    let first = claim(&mut store, "Server", "location", "Berlin", None, None);
    let second = claim(&mut store, "Server", "location", "Frankfurt", None, None);
    store
        .supersede_claim(&first.id, &second.id, Some("moved"), "test")
        .expect("supersede");

    let restored = store
        .undo_claim_supersession(&first.id, "reviewer", Some("wrong correction"))
        .expect("undo");
    assert_eq!(restored.status.as_str(), "asserted");
    assert!(restored.superseded_by.is_none());
    assert!(restored.tx_to.is_none());

    // The recorded relation is rejected, not deleted.
    let relations = store
        .knowledge_relations_for(
            KnowledgeSubjectKind::Claim,
            &first.id,
            &KnowledgeRelationFilter::default(),
        )
        .expect("relations");
    let supersedes = relations
        .iter()
        .find(|relation| relation.relation == KnowledgeRelationKind::Supersedes)
        .expect("supersedes relation");
    assert_eq!(supersedes.status, RelationStatus::Rejected);
    assert_eq!(supersedes.reviewed_by.as_deref(), Some("reviewer"));

    // The undo is auditable and cannot be repeated.
    let audit = store.audit_entries(200).expect("audit");
    assert!(audit
        .iter()
        .any(|entry| entry.action == "claim.undo_supersede"));
    assert!(store
        .undo_claim_supersession(&first.id, "reviewer", None)
        .is_err());

    // The replacement claim is untouched and still current.
    let replacement = store.get_claim(&second.id).unwrap().unwrap();
    assert_eq!(replacement.status.as_str(), "asserted");

    // The undone correction is still inspectable: history follows the
    // rejected relation after the live pointer is gone.
    let history = store.claim_history(&first.id).expect("history after undo");
    let ids: Vec<String> = history.into_iter().map(|claim| claim.id).collect();
    assert_eq!(ids, vec![first.id.clone(), second.id.clone()]);
}

#[test]
fn undo_is_refused_until_the_later_correction_is_undone() {
    let mut store = setup();
    let first = claim(&mut store, "Policy", "version", "1", None, None);
    let second = claim(&mut store, "Policy", "version", "2", None, None);
    let third = claim(&mut store, "Policy", "version", "3", None, None);
    store
        .supersede_claim(&first.id, &second.id, None, "test")
        .unwrap();
    store
        .supersede_claim(&second.id, &third.id, None, "test")
        .unwrap();

    // Undoing the oldest correction first would fork the chain.
    let refused = store.undo_claim_supersession(&first.id, "reviewer", None);
    assert!(refused.is_err(), "expected a conflict, got {refused:?}");

    store
        .undo_claim_supersession(&second.id, "reviewer", None)
        .expect("undo the later correction first");
    store
        .undo_claim_supersession(&first.id, "reviewer", None)
        .expect("then undo the older one");
    for id in [&first.id, &second.id, &third.id] {
        assert_eq!(
            store.get_claim(id).unwrap().unwrap().status.as_str(),
            "asserted"
        );
    }
}

#[test]
fn pair_explanation_classifies_contradiction_and_temporal_difference() {
    let mut store = setup();
    let overlapping = claim(
        &mut store,
        "Bangkok",
        "population",
        "8 million",
        Some("2020-01-01T00:00:00Z"),
        None,
    );
    let contradicts = claim(
        &mut store,
        "Bangkok",
        "population",
        "9 million",
        Some("2021-01-01T00:00:00Z"),
        None,
    );
    let old = claim(
        &mut store,
        "Chiang Mai",
        "population",
        "1 million",
        Some("2010-01-01T00:00:00Z"),
        Some("2015-01-01T00:00:00Z"),
    );
    let newer = claim(
        &mut store,
        "Chiang Mai",
        "population",
        "2 million",
        Some("2020-01-01T00:00:00Z"),
        None,
    );
    let duplicate = claim(
        &mut store,
        "Bangkok",
        "population",
        "8 million",
        Some("2020-01-01T00:00:00Z"),
        None,
    );

    let conflict = store
        .explain_claim_pair(&overlapping.id, &contradicts.id)
        .expect("explain");
    assert_eq!(conflict.relation, KnowledgeRelationKind::Contradicts);
    assert!(conflict
        .reasons
        .iter()
        .any(|reason| reason.contains("contradiction")));

    let temporal = store
        .explain_claim_pair(&old.id, &newer.id)
        .expect("explain");
    assert_eq!(temporal.relation, KnowledgeRelationKind::TemporallyDistinct);
    assert_eq!(temporal.valid_relation.as_str(), "before");

    let same = store
        .explain_claim_pair(&overlapping.id, &duplicate.id)
        .expect("explain");
    assert_eq!(same.relation, KnowledgeRelationKind::Duplicate);

    // Missing time boundaries never become a contradiction.
    let unknown_left = claim(&mut store, "Phuket", "population", "400k", None, None);
    let unknown_right = claim(&mut store, "Phuket", "population", "500k", None, None);
    let uncertain = store
        .explain_claim_pair(&unknown_left.id, &unknown_right.id)
        .expect("explain");
    assert_eq!(uncertain.relation, KnowledgeRelationKind::Uncertain);

    assert!(store
        .explain_claim_pair(&overlapping.id, &overlapping.id)
        .is_err());
    assert!(store
        .explain_claim_pair(&overlapping.id, "missing-claim")
        .is_err());
}

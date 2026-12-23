//! Memory-intelligence regression tests: temporal validity, calibration,
//! scoring, non-destructive decay, near duplicates, synthesis and explanation.

use khemnora_core::{
    calibrate_confidence, score_memory, supersede_memory, temporal_state, ClaimSupport,
    DecayAction, DecayPolicy, EvidenceQuality, MemoryKind, MemoryPatch, NewDocument, NewMemory,
    ScoringPolicy, Store, TemporalState, VerificationStatus,
};

fn migrated() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn seed(store: &mut Store, content: &str) -> khemnora_core::Memory {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
}

#[test]
fn temporal_state_tracks_future_active_expired_and_archived() {
    let mut store = migrated();
    let memory = seed(&mut store, "temporal memory");
    let memory = store
        .update_memory(
            &memory.id,
            &MemoryPatch {
                valid_from: Some("2025-01-01T00:00:00Z".to_string()),
                valid_to: Some("2026-01-01T00:00:00Z".to_string()),
                ..Default::default()
            },
            "test",
        )
        .expect("set validity");

    assert_eq!(
        temporal_state(&memory, "2024-06-01T00:00:00Z"),
        TemporalState::Future
    );
    assert_eq!(
        temporal_state(&memory, "2025-06-01T00:00:00Z"),
        TemporalState::Active
    );
    assert_eq!(
        temporal_state(&memory, "2026-06-01T00:00:00Z"),
        TemporalState::Expired
    );

    let archived = store.archive_memory(&memory.id, "test").expect("archive");
    assert_eq!(
        temporal_state(&archived, "2025-06-01T00:00:00Z"),
        TemporalState::Archived
    );

    // Malformed bounds stay visible instead of hiding data.
    let mut malformed = memory.clone();
    malformed.archived_at = None;
    malformed.valid_from = Some("not-a-date".to_string());
    assert_eq!(
        temporal_state(&malformed, "2025-06-01T00:00:00Z"),
        TemporalState::Active
    );
}

#[test]
fn confidence_calibration_rewards_evidence_and_never_claims_certainty() {
    let base = EvidenceQuality::default();
    let low = calibrate_confidence(0.5, &base);
    let corroborated = calibrate_confidence(
        0.5,
        &EvidenceQuality {
            corroborations: 4,
            independently_verified: true,
            ..base
        },
    );
    let contradicted = calibrate_confidence(
        0.5,
        &EvidenceQuality {
            contradictions: 2,
            ..base
        },
    );

    assert!(corroborated > low, "{corroborated} <= {low}");
    assert!(contradicted < low, "{contradicted} >= {low}");
    assert!(corroborated <= 0.98, "{corroborated}");
    assert!(contradicted >= 0.0, "{contradicted}");
    // A single uncorroborated source is never treated as near-certain.
    assert!(calibrate_confidence(1.0, &base) <= 0.9);
}

#[test]
fn scoring_decays_freshness_with_age_and_explains_components() {
    let mut store = migrated();
    let memory = seed(&mut store, "SQLite WAL allows concurrent readers");
    let policy = ScoringPolicy::at("2026-01-01T00:00:00Z");

    let mut old = memory.clone();
    old.updated_at = "2025-01-01T00:00:00Z".to_string();
    let old_score = score_memory(&old, &policy);
    let fresh_score = score_memory(&memory, &policy);

    assert!(old_score.age_days > 300.0, "{:?}", old_score.age_days);
    assert!(old_score.freshness < 0.1, "{:?}", old_score.freshness);
    assert!(fresh_score.freshness > 0.99, "{:?}", fresh_score.freshness);
    assert!(old_score.utility < fresh_score.utility);
    assert_eq!(old_score.reasons.len(), 4);
    assert!(old_score.reasons[0].contains("freshness"));

    let relevance = score_memory(
        &memory,
        &policy
            .clone()
            .with_reference("concurrent readers in SQLite WAL"),
    );
    assert!(relevance.relevance > 0.0, "{:?}", relevance.relevance);
}

#[test]
fn decay_is_advisory_and_applies_only_explicit_ids() {
    let mut store = migrated();
    let memory = seed(&mut store, "low value scratch note");
    let policy = DecayPolicy {
        scoring: ScoringPolicy::at("2030-01-01T00:00:00Z"),
        review_below: 0.9,
        archive_below: 0.89,
        min_age_days: 0.0,
        limit: 10,
    };

    let recommendations = store.decay_recommendations(&policy).expect("recommend");
    assert_eq!(recommendations.len(), 1);
    assert_eq!(recommendations[0].action, DecayAction::ArchiveCandidate);
    // Advisory only: the memory is still active.
    assert!(store
        .get_memory(&memory.id)
        .expect("get")
        .expect("exists")
        .archived_at
        .is_none());

    let empty = store.apply_decay(&[], "decay", "test");
    assert!(empty.is_err(), "empty ids must be refused");

    let archived = store
        .apply_decay(std::slice::from_ref(&memory.id), "reviewed decay", "test")
        .expect("apply decay");
    assert_eq!(archived.len(), 1);
    assert!(archived[0].archived_at.is_some());
    // Reversible: the record and its history survive.
    assert_eq!(
        store.memory_revisions(&memory.id).expect("revisions").len(),
        2
    );
    store.restore_memory(&memory.id, "test").expect("restore");
    assert!(store
        .get_memory(&memory.id)
        .expect("get")
        .expect("exists")
        .archived_at
        .is_none());
}

#[test]
fn near_duplicates_are_reported_never_merged() {
    let mut store = migrated();
    let first = seed(
        &mut store,
        "SQLite WAL allows concurrent readers and writers",
    );
    let second = seed(&mut store, "SQLite WAL allows concurrent readers");
    let _unrelated = seed(&mut store, "Bangkok street food is famous");

    let pairs = store.find_near_duplicates(0.3).expect("near duplicates");
    assert!(
        pairs.iter().any(|pair| {
            (pair.memory_a.id == first.id && pair.memory_b.id == second.id)
                || (pair.memory_a.id == second.id && pair.memory_b.id == first.id)
        }),
        "{pairs:?}"
    );
    // Detection is read-only.
    assert_eq!(store.list_memories(&Default::default()).unwrap().len(), 3);
    assert!(store.find_near_duplicates(1.5).is_err());
}

#[test]
fn synthesis_is_verbatim_and_reports_provenance_gaps() {
    let mut store = migrated();
    let sourced = seed(&mut store, "KHEMNORA stores memories in SQLite");
    let unsourced = seed(&mut store, "KHEMNORA keeps provenance for every write");
    let document = store
        .add_document(
            &NewDocument::new("design", "authoritative design notes"),
            "test",
        )
        .expect("add document");
    store
        .attach_source(
            &sourced.id,
            Some(&document.id),
            Some("section 1"),
            Some("stores memories in SQLite"),
            "test",
        )
        .expect("attach source");
    store
        .link_memories(&sourced.id, &unsourced.id, "contradicts", "test")
        .expect("link contradiction");

    let synthesis = store
        .synthesize_memories(&[sourced.id.clone(), unsourced.id.clone()])
        .expect("synthesize");
    assert_eq!(synthesis.claims.len(), 2);
    assert_eq!(synthesis.claims[0].content, sourced.content);
    assert_eq!(synthesis.claims[1].content, unsourced.content);
    assert_eq!(synthesis.document_ids, vec![document.id.clone()]);
    assert_eq!(synthesis.missing_provenance, vec![unsourced.id.clone()]);
    assert_eq!(synthesis.conflicts.len(), 1);

    let missing = store.synthesize_memories(&["no-such-memory".to_string()]);
    assert!(missing.is_err(), "missing ids must not be dropped");

    // An explicit contradiction marks both sides, and no side is called true.
    assert!(synthesis
        .claims
        .iter()
        .all(|claim| claim.support == ClaimSupport::Conflicting));
}

#[test]
fn synthesis_classifies_stored_evidence_without_claiming_truth() {
    let mut store = migrated();
    let direct = seed(&mut store, "Directly sourced statement");
    let multiple = seed(&mut store, "Statement with two sources");
    let mut inferred = NewMemory::new(MemoryKind::Semantic, "Inferred statement");
    inferred.verification = VerificationStatus::Inference;
    let inferred = store.create_memory(&inferred, "test").unwrap();
    let mut generated = NewMemory::new(MemoryKind::Semantic, "Model-generated statement");
    generated.verification = VerificationStatus::AiGenerated;
    let generated = store.create_memory(&generated, "test").unwrap();
    let mut user = NewMemory::new(MemoryKind::Semantic, "User statement without a source");
    user.verification = VerificationStatus::UserProvided;
    let user = store.create_memory(&user, "test").unwrap();
    let conflict_a = seed(&mut store, "The backup window ends at 03:00");
    let conflict_b = seed(&mut store, "The backup window ends at 04:00");

    let document = store
        .add_document(&NewDocument::new("runbook", "operations"), "test")
        .unwrap();
    store
        .attach_source(
            &direct.id,
            Some(&document.id),
            Some("page 1"),
            Some("the quoted sentence"),
            "test",
        )
        .unwrap();
    for (locator, quote) in [("page 2", "first quote"), ("page 3", "second quote")] {
        store
            .attach_source(
                &multiple.id,
                Some(&document.id),
                Some(locator),
                Some(quote),
                "test",
            )
            .unwrap();
    }
    store
        .link_memories(&conflict_a.id, &conflict_b.id, "contradicts", "test")
        .unwrap();

    let ids = vec![
        direct.id.clone(),
        multiple.id.clone(),
        inferred.id.clone(),
        generated.id.clone(),
        user.id.clone(),
        conflict_a.id.clone(),
        conflict_b.id.clone(),
    ];
    let synthesis = store.synthesize_memories(&ids).expect("synthesize");
    let support = |id: &str| -> ClaimSupport {
        synthesis
            .claims
            .iter()
            .find(|claim| claim.memory_id == id)
            .map(|claim| claim.support)
            .expect("claim")
    };
    assert_eq!(support(&direct.id), ClaimSupport::Direct);
    assert_eq!(support(&multiple.id), ClaimSupport::MultipleSources);
    assert_eq!(support(&inferred.id), ClaimSupport::Inferred);
    assert_eq!(support(&generated.id), ClaimSupport::Unsupported);
    assert_eq!(support(&user.id), ClaimSupport::Insufficient);
    assert_eq!(support(&conflict_a.id), ClaimSupport::Conflicting);
    assert_eq!(support(&conflict_b.id), ClaimSupport::Conflicting);

    let multiple_claim = synthesis
        .claims
        .iter()
        .find(|claim| claim.memory_id == multiple.id)
        .unwrap();
    assert_eq!(multiple_claim.source_count, 2);
    assert_eq!(
        multiple_claim.source_excerpts,
        vec!["first quote".to_string(), "second quote".to_string()]
    );

    let counts = synthesis.support_counts();
    assert_eq!(counts.get("conflicting"), Some(&2));
    assert_eq!(counts.get("direct"), Some(&1));
    assert_eq!(counts.get("multiple_sources"), Some(&1));
}

#[test]
fn supersede_preserves_history_and_explains_the_transition() {
    let mut store = migrated();
    let old = seed(&mut store, "KHEMNORA 0.1 has no encryption at rest");
    let new = seed(&mut store, "KHEMNORA 0.2 adds optional vault protection");
    let original_content = old.content.clone();

    let superseded = supersede_memory(&mut store, &old.id, &new.id, Some("new release"), "test")
        .expect("supersede");
    assert_eq!(superseded.content, original_content);
    assert_eq!(superseded.verification, VerificationStatus::Outdated);
    assert!(superseded.valid_to.is_some());
    assert_eq!(superseded.revision, 2);

    let revisions = store.memory_revisions(&old.id).expect("revisions");
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0].change_kind, "supersede");
    assert_eq!(revisions[0].note.as_deref(), Some("new release"));

    let explanation = store
        .explain_memory(&old.id, &ScoringPolicy::default())
        .expect("explain")
        .expect("memory exists");
    assert_eq!(explanation.superseded_by.as_deref(), Some(new.id.as_str()));
    assert_eq!(explanation.revision_count, 2);
    assert_eq!(explanation.temporal_state, TemporalState::Expired);
    assert!(explanation
        .links
        .iter()
        .any(|link| link.link_type == "supersedes"));

    // The new memory is untouched.
    assert_eq!(store.get_memory(&new.id).unwrap().unwrap().revision, 1);
    // Self-supersession is rejected.
    assert!(supersede_memory(&mut store, &new.id, &new.id, None, "test").is_err());
}

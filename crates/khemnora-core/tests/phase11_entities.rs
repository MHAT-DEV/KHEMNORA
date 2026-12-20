use serde_json::json;

use khemnora_core::entity_intelligence::{EntityMatchKind, EntityResolution};
use khemnora_core::knowledge::{
    ConsolidationPreview, KnowledgeRelationFilter, KnowledgeSubjectKind, NewClaim, ProposalStatus,
};
use khemnora_core::{KhemnoraError, MemoryKind, NewEntity, NewMemory, NewRelationship, Store};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn entity(store: &mut Store, name: &str, entity_type: &str, aliases: &[&str]) -> String {
    let mut new = NewEntity::new(name, entity_type);
    new.aliases = aliases.iter().map(|alias| alias.to_string()).collect();
    store.create_entity(&new, "test").unwrap().id
}

fn memory(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .unwrap()
        .id
}

fn approve(store: &mut Store, proposal_id: &str) {
    store
        .review_consolidation_proposal(proposal_id, true, "reviewer")
        .unwrap();
}

#[test]
fn multilingual_aliases_are_folded_but_never_transliterated() {
    let mut store = setup();
    let acme = entity(&mut store, "Acme", "company", &[]);

    assert!(store
        .add_entity_alias(
            &acme,
            "บริษัท เอซีเอ็ม",
            "legal_name",
            Some("th"),
            0.9,
            None,
            "test"
        )
        .unwrap());
    assert!(store
        .add_entity_alias(
            &acme,
            "アクメ株式会社",
            "legal_name",
            Some("ja"),
            0.9,
            None,
            "test"
        )
        .unwrap());
    assert!(store
        .add_entity_alias(
            &acme,
            "Москва",
            "translation",
            Some("ru"),
            0.8,
            None,
            "test"
        )
        .unwrap());
    assert!(store
        .add_entity_alias(&acme, "Café Crème", "alias", Some("fr"), 0.8, None, "test")
        .unwrap());

    let aliases = store.entity_aliases_detailed(&acme).unwrap();
    assert_eq!(aliases.len(), 4);

    let thai = aliases
        .iter()
        .find(|row| row.alias == "บริษัท เอซีเอ็ม")
        .expect("thai alias");
    assert_eq!(thai.normalized, "บริษัท เอซีเอ็ม");
    assert_eq!(thai.language.as_deref(), Some("th"));

    let japanese = aliases
        .iter()
        .find(|row| row.alias == "アクメ株式会社")
        .expect("japanese alias");
    assert_eq!(japanese.normalized, "アクメ株式会社");

    let cyrillic = aliases
        .iter()
        .find(|row| row.alias == "Москва")
        .expect("cyrillic alias");
    assert_eq!(cyrillic.normalized, "москва");
    assert_ne!(cyrillic.normalized, "moscow");

    let accented = aliases
        .iter()
        .find(|row| row.alias == "Café Crème")
        .expect("accented alias");
    assert_eq!(accented.normalized, "café crème");
    assert_ne!(accented.normalized, "cafe creme");

    // Same matching key: metadata is upgraded, the row is not duplicated.
    assert!(store
        .add_entity_alias(&acme, "МОСКВА", "alias", None, 0.95, None, "test")
        .unwrap());
    let aliases = store.entity_aliases_detailed(&acme).unwrap();
    assert_eq!(aliases.len(), 4);
    let cyrillic = aliases
        .iter()
        .find(|row| row.normalized == "москва")
        .expect("cyrillic alias");
    assert_eq!(cyrillic.confidence, 0.95);
    assert_eq!(cyrillic.language.as_deref(), Some("ru"));
    assert_eq!(cyrillic.kind, "translation");
}

#[test]
fn alias_add_upgrade_and_remove_are_audited() {
    let mut store = setup();
    let acme = entity(&mut store, "Acme", "company", &[]);
    let source_memory = memory(&mut store, "Acme is also known as Acme GmbH");

    assert!(store
        .add_entity_alias(
            &acme,
            "Acme GmbH",
            "legal_name",
            Some("de"),
            0.6,
            Some(&source_memory),
            "test",
        )
        .unwrap());
    // Identical metadata is a no-op and is not audited again.
    assert!(!store
        .add_entity_alias(
            &acme,
            "Acme GmbH",
            "legal_name",
            Some("de"),
            0.6,
            Some(&source_memory),
            "test",
        )
        .unwrap());
    // Different case, higher confidence: upgrade the existing row.
    assert!(store
        .add_entity_alias(&acme, "ACME GMBH", "alias", None, 0.8, None, "test")
        .unwrap());

    let aliases = store.entity_aliases_detailed(&acme).unwrap();
    assert_eq!(aliases.len(), 1);
    assert_eq!(aliases[0].confidence, 0.8);
    // A non-default kind is never downgraded by the default `alias`.
    assert_eq!(aliases[0].kind, "legal_name");
    assert_eq!(aliases[0].language.as_deref(), Some("de"));
    assert_eq!(
        aliases[0].source_memory_id.as_deref(),
        Some(source_memory.as_str())
    );
    assert!(aliases[0].created_at.is_some());

    let alias_audits = store
        .audit_entries(100)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.action.starts_with("entity.alias."))
        .count();
    assert_eq!(alias_audits, 2);

    assert!(store
        .remove_entity_alias(&acme, "acme gmbh", "test")
        .unwrap());
    assert!(!store
        .remove_entity_alias(&acme, "acme gmbh", "test")
        .unwrap());
    assert!(store.entity_aliases_detailed(&acme).unwrap().is_empty());
}

#[test]
fn explained_resolution_ranks_exactly_and_never_resolves_similarity() {
    let mut store = setup();
    let bangkok = entity(&mut store, "Bangkok", "place", &["Krung Thep"]);

    match store.resolve_entity_explained("  BANGKOK ", None).unwrap() {
        EntityResolution::Unique(candidate) => {
            assert_eq!(candidate.entity.id, bangkok);
            assert_eq!(candidate.match_kind, EntityMatchKind::ExactName);
            assert!(!candidate.reasons.is_empty());
        }
        other => panic!("expected unique exact name, got {other:?}"),
    }
    match store.resolve_entity_explained("krung thep", None).unwrap() {
        EntityResolution::Unique(candidate) => {
            assert_eq!(candidate.entity.id, bangkok);
            assert_eq!(candidate.match_kind, EntityMatchKind::ExactAlias);
        }
        other => panic!("expected unique exact alias, got {other:?}"),
    }

    // One entity named Sam, another aliased sam: two exact matches, no winner.
    entity(&mut store, "Sam", "person", &[]);
    entity(&mut store, "Sam Project", "project", &["sam"]);
    match store.resolve_entity_explained("Sam", None).unwrap() {
        EntityResolution::Ambiguous(candidates) => {
            assert!(candidates.len() >= 2);
            assert!(candidates
                .iter()
                .all(|candidate| candidate.match_kind != EntityMatchKind::TokenOverlap));
        }
        other => panic!("expected ambiguous exact matches, got {other:?}"),
    }

    // Similar but different names stay candidates; nothing is created or merged.
    entity(&mut store, "Acme Corporation", "company", &[]);
    entity(&mut store, "Acme Corp", "company", &[]);
    let before = store.list_entities(None, 100, 0).unwrap().len();
    match store
        .resolve_entity_explained("Acme Corporation Ltd", None)
        .unwrap()
    {
        EntityResolution::Ambiguous(candidates) => {
            assert!(!candidates.is_empty());
            assert!(candidates
                .iter()
                .all(|candidate| candidate.match_kind == EntityMatchKind::TokenOverlap));
        }
        other => panic!("expected ambiguous token overlap, got {other:?}"),
    }
    assert_eq!(store.list_entities(None, 100, 0).unwrap().len(), before);
}

#[test]
fn memory_entity_links_keep_confidence_and_provenance() {
    let mut store = setup();
    let memory_id = memory(&mut store, "Acme owns Beta");
    let acme = entity(&mut store, "Acme", "company", &[]);

    assert!(store
        .link_memory_entity_explained(
            &memory_id,
            &acme,
            " Subject ",
            0.87,
            json!({"document": "d1", "page": 3}),
            "test",
        )
        .unwrap());
    // Identical metadata is a no-op.
    assert!(!store
        .link_memory_entity_explained(
            &memory_id,
            &acme,
            "subject",
            0.87,
            json!({"document": "d1", "page": 3}),
            "test",
        )
        .unwrap());

    let links = store.memory_entity_links(&memory_id).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].entity_id, acme);
    assert_eq!(links[0].role, "subject");
    assert_eq!(links[0].confidence, 0.87);
    assert_eq!(links[0].provenance["page"], 3);

    assert!(store
        .link_memory_entity_explained(
            &memory_id,
            &acme,
            "subject",
            0.95,
            json!({"reviewed": true}),
            "test",
        )
        .unwrap());
    let links = store.memory_entity_links(&memory_id).unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].confidence, 0.95);
    assert_eq!(links[0].provenance["reviewed"], true);
}

#[test]
fn merge_proposal_preview_apply_history_and_revert_round_trip() {
    let mut store = setup();
    let memory_one = memory(&mut store, "Acme Inc is a company");
    let memory_two = memory(&mut store, "Acme Inc owns Beta");

    let source = entity(
        &mut store,
        "Acme Inc",
        "company",
        &["Acme", "Acme Incorporated"],
    );
    let target = entity(&mut store, "Acme Corporation", "company", &["ACME Corp"]);
    let other = entity(&mut store, "Beta", "company", &[]);
    let third = entity(&mut store, "Gamma", "company", &[]);

    store
        .link_memory_entity_explained(
            &memory_one,
            &source,
            "subject",
            0.9,
            json!({"document": "m1"}),
            "test",
        )
        .unwrap();
    store
        .link_memory_entity(&memory_two, &source, "mentioned", "test")
        .unwrap();

    let rel_source_other = store
        .create_relationship(&NewRelationship::new(&source, "owns", &other), "test")
        .unwrap()
        .id;
    let rel_target_other = store
        .create_relationship(&NewRelationship::new(&target, "owns", &other), "test")
        .unwrap()
        .id;
    let rel_source_target = store
        .create_relationship(&NewRelationship::new(&source, "partner", &target), "test")
        .unwrap()
        .id;
    let rel_source_third = store
        .create_relationship(&NewRelationship::new(&source, "employs", &third), "test")
        .unwrap()
        .id;

    let claim = store
        .add_claim(
            &NewClaim::new("Acme Inc", "owns", "Acme Corporation")
                .with_entity_subject(&source)
                .with_entity_object(&target),
            "test",
        )
        .unwrap();

    let proposal = store
        .propose_entity_merge(&source, &target, "same company", "analyst")
        .unwrap();
    assert_eq!(proposal.status, ProposalStatus::Proposed);
    let preview: ConsolidationPreview = serde_json::from_value(proposal.preview.clone()).unwrap();
    assert!(preview.reversible);
    assert!(preview.conflicts.is_empty());
    assert!(preview
        .effects
        .iter()
        .any(|effect| effect.contains("alias")));

    approve(&mut store, &proposal.id);
    let outcome = store.apply_entity_merge(&proposal.id, "applier").unwrap();
    assert_eq!(outcome.proposal.status, ProposalStatus::Applied);
    assert_eq!(outcome.source_id, source);
    assert_eq!(outcome.target_id, target);
    assert_eq!(outcome.aliases_moved, 2);
    assert_eq!(outcome.memory_links_moved, 2);
    assert_eq!(outcome.relationships_moved, 1);
    assert_eq!(outcome.relationships_deduplicated, 2);
    assert_eq!(outcome.claims_repointed, 1);

    assert_eq!(
        store.entity_redirect_target(&source).unwrap(),
        Some(target.clone())
    );
    assert_eq!(store.get_entity(&target).unwrap().unwrap().aliases.len(), 3);
    assert_eq!(store.entity_memories(&target, 10).unwrap().len(), 2);
    assert!(store.entity_memories(&source, 10).unwrap().is_empty());

    // Both claim endpoints were the source and the target; both now point at
    // the surviving entity.
    let merged_claim = store.get_claim(&claim.id).unwrap().unwrap();
    assert_eq!(
        merged_claim.subject_entity_id.as_deref(),
        Some(target.as_str())
    );
    assert_eq!(
        merged_claim.object_entity_id.as_deref(),
        Some(target.as_str())
    );

    assert!(store.get_relationship(&rel_source_other).unwrap().is_none());
    assert!(store
        .get_relationship(&rel_source_target)
        .unwrap()
        .is_none());
    assert!(store.get_relationship(&rel_target_other).unwrap().is_some());
    let moved = store.get_relationship(&rel_source_third).unwrap().unwrap();
    assert_eq!(moved.from_entity_id, target);
    assert_eq!(store.relationships_for(&target).unwrap().len(), 2);

    let related = store
        .knowledge_relations_for(
            KnowledgeSubjectKind::Entity,
            &source,
            &KnowledgeRelationFilter::default(),
        )
        .unwrap();
    assert!(related
        .iter()
        .any(|relation| relation.relation.as_str() == "related"));

    let history = store.entity_merge_history(&source).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(
        history[0].proposal_id.as_deref(),
        Some(proposal.id.as_str())
    );
    assert!(history[0].reverted_at.is_none());

    // ---------------------------------------------------------------- revert
    let reverted = store.revert_entity_merge(&proposal.id, "applier").unwrap();
    assert_eq!(reverted.proposal.status, ProposalStatus::Reverted);
    assert_eq!(store.entity_redirect_target(&source).unwrap(), None);
    assert_eq!(store.get_entity(&source).unwrap().unwrap().aliases.len(), 2);
    assert_eq!(store.get_entity(&target).unwrap().unwrap().aliases.len(), 1);
    assert_eq!(store.entity_memories(&source, 10).unwrap().len(), 2);
    assert!(store.entity_memories(&target, 10).unwrap().is_empty());
    assert_eq!(
        store.memory_entity_links(&memory_one).unwrap()[0].entity_id,
        source
    );
    assert_eq!(
        store.memory_entity_links(&memory_two).unwrap()[0].entity_id,
        source
    );

    assert!(store.get_relationship(&rel_source_other).unwrap().is_some());
    assert!(store.get_relationship(&rel_target_other).unwrap().is_some());
    assert!(store
        .get_relationship(&rel_source_target)
        .unwrap()
        .is_some());
    let restored = store.get_relationship(&rel_source_third).unwrap().unwrap();
    assert_eq!(restored.from_entity_id, source);

    let restored_claim = store.get_claim(&claim.id).unwrap().unwrap();
    assert_eq!(
        restored_claim.subject_entity_id.as_deref(),
        Some(source.as_str())
    );
    assert_eq!(
        restored_claim.object_entity_id.as_deref(),
        Some(target.as_str())
    );

    let history = store.entity_merge_history(&source).unwrap();
    assert!(history[0].reverted_at.is_some());
}

#[test]
fn merge_with_different_entity_types_is_refused() {
    let mut store = setup();
    let person = entity(&mut store, "Ada", "person", &[]);
    let organization = entity(&mut store, "Ada Labs", "organization", &[]);

    let preview = store.preview_entity_merge(&person, &organization).unwrap();
    assert!(!preview.reversible);
    assert!(!preview.conflicts.is_empty());
    assert!(preview.conflicts[0].contains("entity types differ"));

    // A conflicting proposal is stored for review but can never be applied.
    let proposal = store
        .propose_entity_merge(&person, &organization, "wrong", "analyst")
        .unwrap();
    approve(&mut store, &proposal.id);
    let error = store
        .apply_entity_merge(&proposal.id, "applier")
        .unwrap_err();
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(store.entity_redirect_target(&person).unwrap(), None);
}

#[test]
fn revert_is_refused_after_target_was_merged_or_changed() {
    let mut store = setup();
    let source = entity(&mut store, "Source", "company", &["Source Alias"]);
    let target = entity(&mut store, "Target", "company", &[]);
    let third = entity(&mut store, "Third", "company", &[]);

    let first = store
        .propose_entity_merge(&source, &target, "first", "analyst")
        .unwrap();
    approve(&mut store, &first.id);
    store.apply_entity_merge(&first.id, "applier").unwrap();

    // Target is merged into Third: the first merge is no longer directly
    // reversible.
    let second = store
        .propose_entity_merge(&target, &third, "second", "analyst")
        .unwrap();
    approve(&mut store, &second.id);
    store.apply_entity_merge(&second.id, "applier").unwrap();

    let error = store.revert_entity_merge(&first.id, "applier").unwrap_err();
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(
        store
            .get_consolidation_proposal(&first.id)
            .unwrap()
            .unwrap()
            .status,
        ProposalStatus::Applied
    );
    assert_eq!(
        store.entity_redirect_target(&source).unwrap(),
        Some(third.clone())
    );
}

#[test]
fn new_alias_on_target_blocks_revert() {
    let mut store = setup();
    let source = entity(&mut store, "Source", "company", &[]);
    let target = entity(&mut store, "Target", "company", &[]);

    let proposal = store
        .propose_entity_merge(&source, &target, "merge", "analyst")
        .unwrap();
    approve(&mut store, &proposal.id);
    store.apply_entity_merge(&proposal.id, "applier").unwrap();
    store
        .add_entity_alias(&target, "New Alias", "alias", None, 0.7, None, "test")
        .unwrap();

    let error = store
        .revert_entity_merge(&proposal.id, "applier")
        .unwrap_err();
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(
        store.entity_redirect_target(&source).unwrap(),
        Some(target.clone())
    );
    assert_eq!(
        store
            .get_consolidation_proposal(&proposal.id)
            .unwrap()
            .unwrap()
            .status,
        ProposalStatus::Applied
    );
}

#[test]
fn duplicate_apply_is_rejected_without_double_merge() {
    let mut store = setup();
    let source = entity(&mut store, "Source", "company", &[]);
    let target = entity(&mut store, "Target", "company", &[]);
    let proposal = store
        .propose_entity_merge(&source, &target, "merge", "analyst")
        .unwrap();
    approve(&mut store, &proposal.id);
    store.apply_entity_merge(&proposal.id, "applier").unwrap();

    let error = store
        .apply_entity_merge(&proposal.id, "applier")
        .unwrap_err();
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(store.entity_merge_history(&source).unwrap().len(), 1);
}

#[test]
fn second_connection_cannot_apply_the_same_proposal() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("vault.db");
    let mut first = Store::open(&path).unwrap();
    first.migrate().unwrap();

    let source = entity(&mut first, "Source", "company", &[]);
    let target = entity(&mut first, "Target", "company", &[]);
    let proposal = first
        .propose_entity_merge(&source, &target, "merge", "analyst")
        .unwrap();
    approve(&mut first, &proposal.id);

    let mut second = Store::open(&path).unwrap();
    first.apply_entity_merge(&proposal.id, "first").unwrap();
    let error = second
        .apply_entity_merge(&proposal.id, "second")
        .unwrap_err();
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(first.entity_merge_history(&source).unwrap().len(), 1);
}

#[test]
fn relationship_validation_reports_merged_and_duplicate_findings() {
    let mut store = setup();
    let memory_id = memory(&mut store, "Alpha is Beta");
    let alpha = entity(&mut store, "Alpha", "company", &[]);
    let beta = entity(&mut store, "Beta", "company", &[]);
    let gamma = entity(&mut store, "Gamma", "company", &[]);
    let delta = entity(&mut store, "Delta", "company", &[]);

    store
        .create_relationship(&NewRelationship::new(&alpha, "owns", &gamma), "test")
        .unwrap();
    store
        .create_relationship(&NewRelationship::new(&beta, "owns", &gamma), "test")
        .unwrap();

    let proposal = store
        .propose_entity_merge(&alpha, &beta, "same", "analyst")
        .unwrap();
    approve(&mut store, &proposal.id);
    store.apply_entity_merge(&proposal.id, "applier").unwrap();

    // The first relationship was deduplicated by the merge; recreating it
    // against the merged source produces a semantic duplicate.
    store
        .create_relationship(&NewRelationship::new(&alpha, "owns", &gamma), "test")
        .unwrap();
    // Both endpoints redirect to Beta: a self relationship after redirect.
    store
        .create_relationship(&NewRelationship::new(&beta, "peer", &alpha), "test")
        .unwrap();
    // Points directly at a merged entity.
    store
        .create_relationship(&NewRelationship::new(&alpha, "uses", &delta), "test")
        .unwrap();
    // Memory link to a merged entity.
    store
        .link_memory_entity(&memory_id, &alpha, "mentioned", "test")
        .unwrap();
    // Alias colliding with another entity's primary name.
    store
        .add_entity_alias(&beta, "Gamma", "alias", None, 0.5, None, "test")
        .unwrap();

    let issues = store.validate_entity_relationships().unwrap();
    let kinds: std::collections::BTreeSet<&str> =
        issues.iter().map(|issue| issue.kind.as_str()).collect();
    for expected in [
        "relationship_to_merged_entity",
        "self_relationship_after_redirect",
        "duplicate_relationship",
        "memory_link_to_merged_entity",
        "alias_collides_with_name",
    ] {
        assert!(kinds.contains(expected), "missing {expected}: {issues:?}");
    }
}

#[test]
fn merged_entities_are_skipped_by_resolution_and_followed_by_redirect() {
    let mut store = setup();
    let source = entity(&mut store, "Old Name", "company", &["Legacy Alias"]);
    let target = entity(&mut store, "New Name", "company", &[]);
    let proposal = store
        .propose_entity_merge(&source, &target, "renamed", "analyst")
        .unwrap();
    approve(&mut store, &proposal.id);
    store.apply_entity_merge(&proposal.id, "applier").unwrap();

    // The source is still a row, but resolution skips it. Its old primary name
    // only overlaps the target by the shared token `name`, so it stays an
    // advisory ambiguous candidate, never a unique match.
    assert!(store.get_entity(&source).unwrap().is_some());
    match store.resolve_entity_explained("Old Name", None).unwrap() {
        EntityResolution::Ambiguous(candidates) => {
            assert!(candidates
                .iter()
                .all(|candidate| candidate.match_kind == EntityMatchKind::TokenOverlap));
            assert!(candidates
                .iter()
                .all(|candidate| candidate.entity.id != source));
        }
        other => panic!("expected advisory overlap only, got {other:?}"),
    }
    match store
        .resolve_entity_explained("Legacy Alias", None)
        .unwrap()
    {
        EntityResolution::Unique(candidate) => assert_eq!(candidate.entity.id, target),
        other => panic!("expected the target through the moved alias, got {other:?}"),
    }
    assert_eq!(store.entity_redirect_target(&source).unwrap(), Some(target));
}

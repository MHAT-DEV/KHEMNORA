use std::collections::BTreeSet;

use serde_json::json;
use tempfile::TempDir;

use khemnora_core::knowledge::{
    ConsolidationKind, KnowledgeJobKind, KnowledgeJobStatus, KnowledgeSubjectKind, NewClaim,
    ProposalStatus,
};
use khemnora_core::{
    KhemnoraError, MemoryKind, MemoryPatch, NewDocument, NewEntity, NewMemory, Store,
};

fn setup() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn memory(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
        .expect("create memory")
        .id
}

fn memory_with_tags(store: &mut Store, content: &str, tags: &[&str]) -> String {
    let mut new = NewMemory::new(MemoryKind::Semantic, content);
    new.tags = tags.iter().map(|tag| tag.to_string()).collect();
    store.create_memory(&new, "test").expect("create memory").id
}

fn document(store: &mut Store, title: &str) -> String {
    store
        .add_document(&NewDocument::new(title, "source content"), "test")
        .expect("add document")
        .id
}

fn entity(store: &mut Store, name: &str) -> String {
    store
        .create_entity(&NewEntity::new(name, "concept"), "test")
        .expect("create entity")
        .id
}

fn approve(store: &mut Store, proposal_id: &str) {
    store
        .review_consolidation_proposal(proposal_id, true, "reviewer")
        .expect("approve");
}

fn entity_keys(store: &Store, memory_id: &str) -> BTreeSet<(String, String)> {
    store
        .memory_entity_links(memory_id)
        .expect("entity links")
        .into_iter()
        .map(|link| (link.entity_id, link.role))
        .collect()
}

fn links_touching(store: &Store, ids: &[&str]) -> BTreeSet<(String, String, String)> {
    let mut links = BTreeSet::new();
    for id in ids {
        for link in store.memory_links(id).expect("links") {
            links.insert((link.from_memory_id, link.to_memory_id, link.link_type));
        }
    }
    links
}

#[test]
fn consolidation_requires_review_before_apply() {
    let mut store = setup();
    let target = memory(&mut store, "target");
    let member = memory(&mut store, "member");

    let preview = store
        .preview_memory_consolidation(&target, std::slice::from_ref(&member))
        .expect("preview");
    assert_eq!(preview.kind, ConsolidationKind::MemoryMerge);
    assert_eq!(preview.target_id, target);
    assert!(preview.conflicts.is_empty());
    assert!(preview.reversible);
    assert!(!preview.effects.is_empty());
    assert!(!preview.preserved.is_empty());

    let proposal = store
        .propose_memory_consolidation(
            &target,
            std::slice::from_ref(&member),
            "same underlying fact",
            "proposer",
        )
        .expect("propose");
    assert_eq!(proposal.status, ProposalStatus::Proposed);
    assert_eq!(proposal.kind, ConsolidationKind::MemoryMerge);
    assert_eq!(proposal.target_kind, KnowledgeSubjectKind::Memory);
    assert_eq!(proposal.member_ids, vec![member.clone()]);

    // No auto-approval and no auto-apply.
    let error = store
        .apply_consolidation(&proposal.id, "operator")
        .expect_err("apply must require approval");
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert!(store
        .get_memory(&member)
        .expect("read")
        .expect("member")
        .archived_at
        .is_none());

    approve(&mut store, &proposal.id);
    let outcome = store
        .apply_consolidation(&proposal.id, "operator")
        .expect("apply");
    assert_eq!(outcome.proposal.status, ProposalStatus::Applied);
    assert_eq!(outcome.proposal.id, proposal.id);
}

#[test]
fn apply_copies_evidence_and_preserves_member_trail() {
    let mut store = setup();
    let target = memory_with_tags(&mut store, "target", &["shared"]);
    let member = memory_with_tags(&mut store, "member", &["member-tag"]);
    let third = memory(&mut store, "third");
    let doc = document(&mut store, "Evidence Doc");
    store
        .attach_source(&member, Some(&doc), Some("p.1"), Some("quote"), "test")
        .expect("attach source");
    let fact = entity(&mut store, "Acme");
    store
        .link_memory_entity_explained(
            &member,
            &fact,
            "subject",
            0.9,
            json!({"why": "test"}),
            "test",
        )
        .expect("link entity");
    let claim = store
        .add_claim(
            &NewClaim::new("Acme", "employees", "120").with_memory(&member),
            "test",
        )
        .expect("claim");
    store
        .link_memories(&member, &third, "related", "test")
        .expect("outgoing link");
    store
        .link_memories(&third, &member, "supersedes", "test")
        .expect("incoming link");
    store
        .link_memories(&target, &member, "derived_from", "test")
        .expect("target-member link");

    let member_before = store.get_memory(&member).expect("read").expect("member");
    let member_sources_before = store.memory_sources(&member).expect("sources").len();
    let member_claims_before = store.claims_for_memory(&member).expect("claims").len();
    let member_revisions_before = store.memory_revisions(&member).expect("revisions").len();

    let proposal = store
        .propose_memory_consolidation(
            &target,
            std::slice::from_ref(&member),
            "duplicate record",
            "proposer",
        )
        .expect("propose");
    approve(&mut store, &proposal.id);
    let outcome = store
        .apply_consolidation(&proposal.id, "operator")
        .expect("apply");

    assert_eq!(outcome.archived_members, vec![member.clone()]);
    assert!(outcome.copied_sources >= 1);
    assert!(outcome.copied_entity_links >= 1);
    assert!(outcome.re_pointed_links >= 2);

    let target_after = store.get_memory(&target).expect("read").expect("target");
    assert!(target_after.tags.contains(&"shared".to_string()));
    assert!(target_after.tags.contains(&"member-tag".to_string()));
    assert!(store
        .memory_sources(&target)
        .expect("sources")
        .iter()
        .any(|source| source.document_id.as_deref() == Some(doc.as_str())));
    assert!(entity_keys(&store, &target).contains(&(fact.clone(), "subject".to_string())));

    // The member is archived, never deleted, and keeps its own trail.
    let member_after = store.get_memory(&member).expect("read").expect("member");
    assert!(member_after.archived_at.is_some());
    assert_eq!(member_after.revision, member_before.revision + 1);
    assert_eq!(
        store.memory_sources(&member).expect("sources").len(),
        member_sources_before
    );
    assert_eq!(
        store.claims_for_memory(&member).expect("claims").len(),
        member_claims_before
    );
    assert_eq!(
        store.memory_revisions(&member).expect("revisions").len(),
        member_revisions_before + 1
    );
    assert_eq!(
        store
            .get_claim(&claim.id)
            .expect("claim")
            .expect("claim")
            .memory_id,
        Some(member.clone())
    );

    // History and audit are recorded.
    let history = store.consolidation_history(&proposal.id).expect("history");
    assert!(history.iter().any(|entry| entry.action == "memory_merge"));
    assert!(store
        .audit_entries(50)
        .expect("audit")
        .iter()
        .any(|entry| entry.action == "memory.consolidation.apply"));
}

#[test]
fn revert_restores_target_and_members_exactly() {
    let mut store = setup();
    let target = memory_with_tags(&mut store, "target", &["keep"]);
    let member = memory_with_tags(&mut store, "member", &["member-tag"]);
    let third = memory(&mut store, "third");
    let doc = document(&mut store, "Doc");
    store
        .attach_source(&member, Some(&doc), Some("p.2"), None, "test")
        .expect("attach source");
    let fact = entity(&mut store, "Fact");
    store
        .link_memory_entity_explained(&member, &fact, "object", 0.8, json!({}), "test")
        .expect("link entity");
    store
        .link_memories(&member, &third, "related", "test")
        .expect("member link");
    store
        .link_memories(&third, &member, "supersedes", "test")
        .expect("incoming link");
    store
        .link_memories(&target, &member, "derived_from", "test")
        .expect("cross link");

    let target_before = store.get_memory(&target).expect("read").expect("target");
    let member_before = store.get_memory(&member).expect("read").expect("member");
    let target_sources_before: Vec<i64> = store
        .memory_sources(&target)
        .expect("sources")
        .iter()
        .map(|source| source.id)
        .collect();
    let target_entities_before = entity_keys(&store, &target);
    let member_entities_before = entity_keys(&store, &member);
    let links_before = links_touching(&store, &[&target, &member]);

    let proposal = store
        .propose_memory_consolidation(&target, std::slice::from_ref(&member), "merge", "proposer")
        .expect("propose");
    approve(&mut store, &proposal.id);
    store
        .apply_consolidation(&proposal.id, "operator")
        .expect("apply");
    let outcome = store
        .revert_consolidation(&proposal.id, "operator")
        .expect("revert");

    assert_eq!(outcome.proposal.status, ProposalStatus::Reverted);
    assert_eq!(
        store.get_memory(&target).expect("read").expect("target"),
        target_before
    );
    assert_eq!(
        store.get_memory(&member).expect("read").expect("member"),
        member_before
    );
    let target_sources_after: Vec<i64> = store
        .memory_sources(&target)
        .expect("sources")
        .iter()
        .map(|source| source.id)
        .collect();
    assert_eq!(target_sources_after, target_sources_before);
    assert_eq!(entity_keys(&store, &target), target_entities_before);
    assert_eq!(entity_keys(&store, &member), member_entities_before);
    assert_eq!(links_touching(&store, &[&target, &member]), links_before);

    let history = store.consolidation_history(&proposal.id).expect("history");
    assert!(history
        .iter()
        .any(|entry| entry.action == "memory_merge_revert"));
    assert!(store
        .audit_entries(50)
        .expect("audit")
        .iter()
        .any(|entry| entry.action == "memory.consolidation.revert"));
}

#[test]
fn revert_is_refused_after_unrelated_target_update() {
    let mut store = setup();
    let target = memory(&mut store, "target");
    let member = memory(&mut store, "member");
    let proposal = store
        .propose_memory_consolidation(&target, std::slice::from_ref(&member), "merge", "proposer")
        .expect("propose");
    approve(&mut store, &proposal.id);
    store
        .apply_consolidation(&proposal.id, "operator")
        .expect("apply");

    store
        .update_memory(
            &target,
            &MemoryPatch {
                content: Some("changed after merge".to_string()),
                ..Default::default()
            },
            "user",
        )
        .expect("update target");

    let error = store
        .revert_consolidation(&proposal.id, "operator")
        .expect_err("revert must refuse");
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(
        store
            .get_consolidation_proposal(&proposal.id)
            .expect("read")
            .expect("proposal")
            .status,
        ProposalStatus::Applied
    );
    assert!(store
        .get_memory(&member)
        .expect("read")
        .expect("member")
        .archived_at
        .is_some());
}

#[test]
fn double_apply_and_double_revert_are_rejected() {
    let mut store = setup();
    let target = memory(&mut store, "target");
    let member = memory(&mut store, "member");
    let proposal = store
        .propose_memory_consolidation(&target, std::slice::from_ref(&member), "merge", "proposer")
        .expect("propose");
    approve(&mut store, &proposal.id);
    store
        .apply_consolidation(&proposal.id, "operator")
        .expect("apply");
    let error = store
        .apply_consolidation(&proposal.id, "operator")
        .expect_err("double apply");
    assert!(matches!(error, KhemnoraError::Conflict(_)));

    store
        .revert_consolidation(&proposal.id, "operator")
        .expect("revert");
    let error = store
        .revert_consolidation(&proposal.id, "operator")
        .expect_err("double revert");
    assert!(matches!(error, KhemnoraError::Conflict(_)));
}

#[test]
fn evidence_lineage_reports_unknown_and_explicit_reliability() {
    let mut store = setup();
    let memory_id = memory(&mut store, "memory");
    let doc = document(&mut store, "Reliable Doc");
    store
        .attach_source(&memory_id, Some(&doc), None, None, "test")
        .expect("attach source");

    let lineage = store.evidence_lineage(&memory_id).expect("lineage");
    assert_eq!(lineage.memory_id, memory_id);
    assert_eq!(lineage.sources.len(), 1);
    assert_eq!(lineage.documents.len(), 1);
    assert_eq!(lineage.documents[0].document_id, doc);
    assert_eq!(lineage.documents[0].title, "Reliable Doc");
    assert_eq!(lineage.documents[0].source_reliability, None);
    assert_eq!(lineage.documents[0].reliability_basis, "unknown");
    assert!(lineage.claims.is_empty());
    assert!(lineage.derived_from.is_empty());
    assert!(lineage.derived_memories.is_empty());

    store
        .set_source_reliability(&format!("document:{doc}"), 0.9, "reviewed", 3, "test")
        .expect("set reliability");
    let lineage = store.evidence_lineage(&memory_id).expect("lineage");
    assert_eq!(lineage.documents[0].source_reliability, Some(0.9));
    assert_eq!(lineage.documents[0].reliability_basis, "reviewed");

    // Derived-from links are reported in both directions: `A -> B` means A
    // was derived from B.
    let parent = memory(&mut store, "parent");
    let child = memory(&mut store, "child");
    store
        .link_memories(&memory_id, &parent, "derived_from", "test")
        .expect("parent link");
    store
        .link_memories(&child, &memory_id, "derived_from", "test")
        .expect("child link");
    let lineage = store.evidence_lineage(&memory_id).expect("lineage");
    assert_eq!(lineage.derived_from, vec![parent]);
    assert_eq!(lineage.derived_memories, vec![child]);
}

#[test]
fn consolidation_job_pauses_at_batch_cap_and_resumes() {
    let mut store = setup();
    let target = memory(&mut store, "target");
    let mut proposal_ids = Vec::new();
    for index in 0..3 {
        let member = memory(&mut store, &format!("member {index}"));
        let proposal = store
            .propose_memory_consolidation(
                &target,
                std::slice::from_ref(&member),
                "merge",
                "proposer",
            )
            .expect("propose");
        approve(&mut store, &proposal.id);
        proposal_ids.push(proposal.id);
    }
    proposal_ids.sort();

    let job = store
        .create_knowledge_job(KnowledgeJobKind::Consolidation, 1, None, "jobs")
        .expect("create job");
    assert_eq!(job.status, KnowledgeJobStatus::Pending);

    let paused = store
        .run_knowledge_job(&job.id, Some(1), "runner")
        .expect("run one batch");
    assert_eq!(paused.status, KnowledgeJobStatus::Paused);
    assert_eq!(paused.processed, 1);
    assert_eq!(paused.cursor.as_deref(), Some(proposal_ids[0].as_str()));

    let completed = store
        .run_knowledge_job(&job.id, None, "runner")
        .expect("resume");
    assert_eq!(completed.status, KnowledgeJobStatus::Completed);
    assert_eq!(completed.processed, 3);
    assert_eq!(completed.cursor.as_deref(), Some(proposal_ids[2].as_str()));
    for proposal_id in &proposal_ids {
        assert_eq!(
            store
                .get_consolidation_proposal(proposal_id)
                .expect("read")
                .expect("proposal")
                .status,
            ProposalStatus::Applied
        );
    }
}

#[test]
fn integrity_job_follows_next_offset_then_completes() {
    let mut store = setup();
    for index in 0..3 {
        memory(&mut store, &format!("memory {index}"));
    }
    let job = store
        .create_knowledge_job(KnowledgeJobKind::IntegrityScan, 2, None, "jobs")
        .expect("create job");

    let paused = store
        .run_knowledge_job(&job.id, Some(1), "runner")
        .expect("run one batch");
    assert_eq!(paused.status, KnowledgeJobStatus::Paused);
    assert_eq!(paused.cursor.as_deref(), Some("2"));
    assert_eq!(paused.processed, 2);

    let completed = store
        .run_knowledge_job(&job.id, None, "runner")
        .expect("resume");
    assert_eq!(completed.status, KnowledgeJobStatus::Completed);
    assert_eq!(completed.cursor, None);
    assert_eq!(completed.processed, 3);
    assert!(completed.finished_at.is_some());
}

#[test]
fn pending_job_can_be_cancelled_only_once() {
    let mut store = setup();
    let job = store
        .create_knowledge_job(KnowledgeJobKind::IntegrityScan, 10, None, "jobs")
        .expect("create job");
    let cancelled = store
        .cancel_knowledge_job(&job.id, "operator")
        .expect("cancel");
    assert_eq!(cancelled.status, KnowledgeJobStatus::Cancelled);
    assert!(cancelled.finished_at.is_some());

    let error = store
        .cancel_knowledge_job(&job.id, "operator")
        .expect_err("double cancel");
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    let listed = store
        .list_knowledge_jobs(Some(KnowledgeJobStatus::Cancelled), 10)
        .expect("list");
    assert!(listed.iter().any(|row| row.id == job.id));
}

#[test]
fn second_connection_cannot_apply_the_same_proposal() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut first = Store::open(&path).expect("open first");
    first.migrate().expect("migrate");
    let target = memory(&mut first, "target");
    let member = memory(&mut first, "member");
    let proposal = first
        .propose_memory_consolidation(&target, std::slice::from_ref(&member), "merge", "proposer")
        .expect("propose");
    approve(&mut first, &proposal.id);

    let mut second = Store::open(&path).expect("open second");
    first
        .apply_consolidation(&proposal.id, "operator")
        .expect("first apply");
    let error = second
        .apply_consolidation(&proposal.id, "operator")
        .expect_err("second apply");
    assert!(matches!(error, KhemnoraError::Conflict(_)));
    assert_eq!(
        second
            .get_consolidation_proposal(&proposal.id)
            .expect("read")
            .expect("proposal")
            .status,
        ProposalStatus::Applied
    );
}

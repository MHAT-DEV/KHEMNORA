//! Cognitive and agentic memory over the public API.
//!
//! Deterministic integration tests: no network, no sleeping, and explicit
//! instants wherever the API accepts one. They cover the v9 migration, working
//! memory, classification, attention, autonomy policy, proposals, the event
//! outbox, consolidation, reflection and cognitive retrieval.

use std::time::{Duration, Instant};

use khemnora_core::cognitive::{
    attention_score, classify_candidate, content_key, decide_policy, default_cognitive_policy,
    normalize_content, observe, process_memory_events, reflect, AttentionContext, AutonomyLevel,
    AutonomyPolicyInput, CandidateSource, CognitiveProposalStatus, CognitiveRetrievalRequest,
    MemoryCandidate, MemoryEventKind, MemoryEventStatus, MemoryLayer, MemoryOperation,
    MemoryProposalKind, NewMemoryProposal, NewWorkingItem, NewWorkingSession, ObserveRequest,
    ObservedDecision, PolicyAction, PolicyScope, WorkingItemRole, WorkingSessionStatus,
    MAX_EVENT_ATTEMPTS,
};
use khemnora_core::{
    cognitive_retrieve, temporal_state, AgentIdentity, AutonomyPolicy, HashingEmbedder,
    HeuristicTokenizer, Memory, MemoryKind, MemoryPatch, NewMemory, SearchMode, Store,
    TemporalState, VerificationStatus,
};
use serde_json::json;
use tempfile::TempDir;

fn store() -> Store {
    let mut store = Store::open_in_memory().expect("in-memory store");
    store.migrate().expect("migrate");
    store
}

fn agent() -> AgentIdentity {
    AgentIdentity::with_id("agent-a", "Agent A")
}

fn request(content: &str) -> ObserveRequest {
    ObserveRequest::new(agent(), content, CandidateSource::UserAssertion)
}

fn autonomous_agent_policy(store: &mut Store) {
    store
        .set_autonomy_policy(
            &AutonomyPolicyInput::new(PolicyScope::agent("agent-a"), AutonomyLevel::Autonomous)
                .allowing(vec![MemoryOperation::CreateMemory]),
        )
        .expect("autonomy policy");
}

fn episode(store: &mut Store, content: &str, tags: &[&str]) -> Memory {
    let mut new = NewMemory::new(MemoryKind::Episodic, content);
    new.tags = tags.iter().map(|tag| tag.to_string()).collect();
    new.verification = VerificationStatus::UserProvided;
    new.confidence = 0.8;
    store.create_memory(&new, "user").expect("episode")
}

// ------------------------------------------------------------------ migration

#[test]
fn migrations_reapply_additively_and_preserve_memory_and_audit_head() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    let first = store.migrate().expect("migrate");
    assert_eq!(
        first.current_version,
        khemnora_core::migrations::latest_version()
    );

    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "survives the migration upgrades"),
            "test",
        )
        .expect("memory");
    let audit_head = store.audit_head().expect("audit head");

    // Simulate the v9 shape on this disposable vault: remove later objects and
    // their migration records, keeping every knowledge and audit row.
    // Re-running migrate must recreate everything additively.
    {
        let conn = rusqlite::Connection::open(&path).expect("raw connection");
        conn.execute_batch(
            "DROP TABLE memory_quality_decisions;
             DELETE FROM schema_migrations WHERE version = 13;
             DROP TABLE notifications;
             DELETE FROM schema_migrations WHERE version = 12;
             DROP TABLE retrieval_cooccurrence;
             DROP TABLE retrieval_context_stats;
             DROP TABLE retrieval_learning_weights;
             DROP TABLE retrieval_learning_history;
             DROP TABLE memory_utility_estimates;
             DROP TABLE memory_utility_history;
             DROP TABLE memory_evolution_runs;
             ALTER TABLE memory_usage DROP COLUMN caution_marks;
             ALTER TABLE memory_usage DROP COLUMN last_context_key;
             ALTER TABLE memory_usage DROP COLUMN utility_samples;
             DELETE FROM schema_migrations WHERE version = 11;
             DROP TABLE memory_decisions;
             DROP TABLE feedback_adjustments;
             DROP TABLE task_feedback;
             DROP TABLE maintenance_tasks;
             DROP TABLE memory_limits;
             DROP TABLE cognitive_settings;
             DELETE FROM schema_migrations WHERE version = 10;",
        )
        .expect("downgrade to v9 shape");
    }
    assert_eq!(store.schema_version().expect("version"), 9);

    let outcome = store.migrate().expect("migrate again");
    assert_eq!(outcome.applied, vec![10, 11, 12, 13]);
    assert_eq!(
        outcome.current_version,
        khemnora_core::migrations::latest_version()
    );

    let kept = store.get_memory(&memory.id).expect("get").expect("memory");
    assert_eq!(kept.content, "survives the migration upgrades");
    assert_eq!(store.audit_head().expect("audit head"), audit_head);
    assert_eq!(
        store
            .resolve_autonomy_policy(None, None, None)
            .expect("policy")
            .autonomy,
        AutonomyLevel::Assisted
    );
    assert_eq!(
        store
            .resolve_memory_limits(None, None)
            .expect("limits")
            .max_creations_per_hour,
        Some(120)
    );
}

// ------------------------------------------------------------- working memory

#[test]
fn working_memory_prioritizes_context_and_respects_budget() {
    let mut store = store();
    let session = store
        .create_working_session(
            &NewWorkingSession::new("agent-a")
                .with_goal("ship 0.3.0")
                .with_ttl_minutes(60),
        )
        .expect("session");
    assert_eq!(session.status, WorkingSessionStatus::Active);
    assert_eq!(session.goal.as_deref(), Some("ship 0.3.0"));
    assert!(session.expires_at.is_some());

    store
        .add_working_item(
            &session.id,
            &NewWorkingItem::new(WorkingItemRole::Note, "loose note"),
        )
        .expect("note");
    store
        .add_working_item(
            &session.id,
            &NewWorkingItem::new(WorkingItemRole::Decision, "decided to ship").with_importance(0.7),
        )
        .expect("decision");
    store
        .add_working_item(
            &session.id,
            &NewWorkingItem::new(WorkingItemRole::Goal, "finish tests").pinned(true),
        )
        .expect("goal");
    // Same role and equivalent content refreshes instead of duplicating.
    store
        .add_working_item(
            &session.id,
            &NewWorkingItem::new(WorkingItemRole::Note, " loose   note ").with_importance(0.9),
        )
        .expect("refresh");
    assert_eq!(
        store
            .list_working_items(&session.id, false, 10)
            .expect("items")
            .len(),
        3
    );

    let context = store
        .assemble_working_context(&session.id, 200, &HeuristicTokenizer)
        .expect("context");
    assert!(context.tokens_used <= 200);
    assert_eq!(context.token_budget, 200);
    assert_eq!(context.items[0].role, WorkingItemRole::Goal);
    assert!(context.items[0].pinned);
    assert_eq!(context.items[1].role, WorkingItemRole::Decision);
    assert_eq!(
        context.items.iter().map(|item| item.tokens).sum::<usize>(),
        context.tokens_used
    );
    assert!(context.render().contains("Working memory"));

    // A tight budget keeps the total bounded and reports what did not fit.
    let tight = store
        .assemble_working_context(&session.id, 10, &HeuristicTokenizer)
        .expect("tight context");
    assert!(tight.tokens_used <= 10);
    assert!(tight.omitted > 0);
}

#[test]
fn working_memory_expiry_and_closed_sessions_refuse_items() {
    let mut store = store();
    let session = store
        .create_working_session(&NewWorkingSession::new("agent-a"))
        .expect("session");
    let past = "2000-01-01T00:00:00.000Z".to_string();
    store
        .add_working_item(
            &session.id,
            &NewWorkingItem::new(WorkingItemRole::Note, "stale").expiring_at(past.clone()),
        )
        .expect("stale item");
    assert!(store
        .list_working_items(&session.id, false, 10)
        .expect("active")
        .is_empty());
    assert_eq!(
        store
            .list_working_items(&session.id, true, 10)
            .expect("all")
            .len(),
        1
    );
    let context = store
        .assemble_working_context(&session.id, 100, &HeuristicTokenizer)
        .expect("context");
    assert!(context.items.is_empty());
    assert_eq!(context.expired, 1);
    assert_eq!(
        store
            .prune_working_items(Some(&session.id), &past)
            .expect("prune"),
        1
    );
    store
        .close_working_session(&session.id)
        .expect("close first session");

    // A session past its TTL is expired and refuses new context.
    let expiring = store
        .create_working_session(&NewWorkingSession::new("agent-a").with_ttl_minutes(30))
        .expect("expiring session");
    assert_eq!(
        store
            .expire_working_sessions("2100-01-01T00:00:00.000Z")
            .expect("expire"),
        1
    );
    assert_eq!(
        store
            .get_working_session(&expiring.id)
            .expect("get")
            .expect("session")
            .status,
        WorkingSessionStatus::Expired
    );
    let expired_error = store
        .add_working_item(
            &expiring.id,
            &NewWorkingItem::new(WorkingItemRole::Note, "after expiry"),
        )
        .expect_err("expired session must refuse items");
    assert!(
        expired_error.to_string().contains("expired"),
        "{expired_error}"
    );

    let closed = store
        .create_working_session(&NewWorkingSession::new("agent-a"))
        .expect("session");
    store.close_working_session(&closed.id).expect("close");
    let closed_error = store
        .add_working_item(
            &closed.id,
            &NewWorkingItem::new(WorkingItemRole::Note, "after close"),
        )
        .expect_err("closed session must refuse items");
    assert!(
        closed_error.to_string().contains("closed"),
        "{closed_error}"
    );
}

// ------------------------------------------------------------ classification

#[test]
fn classification_covers_layers_languages_and_hints() {
    assert_eq!(
        classify_candidate("How to install the CLI: run cargo build", None).layer,
        MemoryLayer::Procedural
    );
    assert_eq!(
        classify_candidate("ขั้นตอนการติดตั้ง CLI", None).layer,
        MemoryLayer::Procedural
    );
    assert_eq!(
        classify_candidate("Yesterday we decided to ship 0.3.0", None).layer,
        MemoryLayer::Episodic
    );
    assert_eq!(
        classify_candidate("The vault is one SQLite file", None).layer,
        MemoryLayer::Semantic
    );
    let question = classify_candidate("Open question: which index should we use?", None);
    assert_eq!(question.layer, MemoryLayer::Working);
    assert!(question.confidence > 0.0);

    // An explicit hint wins and is explained, never hidden.
    let hinted = classify_candidate(
        "The capital of Thailand is Bangkok",
        Some(MemoryLayer::Episodic),
    );
    assert_eq!(hinted.layer, MemoryLayer::Episodic);
    assert!(hinted.reasons.iter().any(|reason| reason.contains("hint")));
    assert!(!hinted.alternatives.contains(&MemoryLayer::Episodic));
}

// ------------------------------------------------------ attention / encoding

#[test]
fn attention_rewards_goal_relevance_and_content_identity_is_stable() {
    let candidate = MemoryCandidate::new("Rust ownership model", CandidateSource::UserAssertion);
    let base_context = AttentionContext {
        now: "2026-01-01T00:00:00.000Z".to_string(),
        goal: None,
        active_context: Vec::new(),
        source_reliability: 0.5,
        max_similarity: 0.2,
        recurrence: 0,
        protected: false,
    };
    let base = attention_score(&candidate, &base_context);
    let focused_context = AttentionContext {
        goal: Some("Rust ownership".to_string()),
        source_reliability: 0.9,
        ..base_context.clone()
    };
    let focused = attention_score(&candidate, &focused_context);
    assert!(focused.score > base.score);
    assert!(focused.goal_relevance > 0.0);
    assert_eq!(base.goal_relevance, 0.0);
    // Deterministic: the same explicit inputs give the same score.
    assert_eq!(attention_score(&candidate, &focused_context), focused);

    // Identity folds case and whitespace but preserves the script.
    assert_eq!(content_key("  Hello \n World "), content_key("hello world"));
    assert_eq!(
        content_key("ความจำ ระยะยาว"),
        content_key("  ความจำ   ระยะยาว  ")
    );
    assert_ne!(content_key("hello"), content_key("hello there"));
    assert_eq!(
        normalize_content("SQLite  VAULT\tmemory"),
        "SQLite VAULT memory"
    );
}

// ------------------------------------------------------------ agentic observe

#[test]
fn assisted_observation_proposes_without_writing() {
    let mut store = store();
    let outcome =
        observe(&mut store, &request("KHEMNORA is a local-first memory OS")).expect("observe");
    assert_eq!(outcome.candidates.len(), 1);
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
    assert!(outcome.created.is_empty());
    assert_eq!(outcome.proposals.len(), 1);
    assert_eq!(store.stats().expect("stats").memories_total, 0);
    let proposal = store
        .get_memory_proposal(&outcome.proposals[0])
        .expect("proposal")
        .expect("stored");
    assert_eq!(proposal.kind, MemoryProposalKind::Encode);
    assert_eq!(proposal.status, CognitiveProposalStatus::Proposed);
}

#[test]
fn autonomous_observation_creates_related_links_and_events() {
    let mut store = store();
    let seed = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Rust ownership prevents data races"),
            "user",
        )
        .expect("seed");
    autonomous_agent_policy(&mut store);
    let outcome = observe(
        &mut store,
        &request("Rust ownership also makes data-race bugs compile errors"),
    )
    .expect("observe");
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Associated);
    assert_eq!(outcome.created.len(), 1);
    assert_eq!(store.stats().expect("stats").memories_total, 2);

    let created = store
        .get_memory(&outcome.created[0])
        .expect("get")
        .expect("created");
    let links = store.memory_links(&created.id).expect("links");
    assert!(
        links
            .iter()
            .any(|link| link.to_memory_id == seed.id || link.from_memory_id == seed.id),
        "{links:?}"
    );

    assert!(!outcome.events.is_empty());
    let events = store.list_memory_events(None, 50).expect("events");
    assert_eq!(events.len(), outcome.events.len());
    assert!(events
        .iter()
        .any(|event| event.kind == MemoryEventKind::AssociationSuggested));
    assert!(events
        .iter()
        .any(|event| event.kind == MemoryEventKind::IndexRequested));
}

#[test]
fn observe_autonomy_writes_nothing() {
    let mut store = store();
    store
        .set_autonomy_policy(&AutonomyPolicyInput::new(
            PolicyScope::global(),
            AutonomyLevel::Observe,
        ))
        .expect("policy");
    let outcome =
        observe(&mut store, &request("A private observation about the user")).expect("observe");
    assert_eq!(
        outcome.candidates[0].decision,
        ObservedDecision::ObservedOnly
    );
    assert_eq!(store.stats().expect("stats").memories_total, 0);
    assert!(store
        .list_memory_proposals(None, None, 10)
        .expect("proposals")
        .is_empty());
    assert!(store
        .list_memory_events(None, 10)
        .expect("events")
        .is_empty());
}

#[test]
fn policy_escalates_protected_sensitive_and_destructive_operations() {
    let autonomous = AutonomyPolicy {
        autonomy: AutonomyLevel::Autonomous,
        ..default_cognitive_policy()
    };
    let protected = decide_policy(
        &autonomous,
        MemoryOperation::CreateMemory,
        MemoryLayer::Semantic,
        0.1,
        true,
        false,
    );
    assert_eq!(protected.action, PolicyAction::RequireApproval);
    assert!(protected
        .reasons
        .iter()
        .any(|reason| reason.contains("protected")));
    let sensitive = decide_policy(
        &autonomous,
        MemoryOperation::CreateMemory,
        MemoryLayer::Semantic,
        0.1,
        false,
        true,
    );
    assert_eq!(sensitive.action, PolicyAction::RequireApproval);
    let destructive = decide_policy(
        &autonomous,
        MemoryOperation::DeleteMemory,
        MemoryLayer::Semantic,
        0.1,
        false,
        false,
    );
    assert_eq!(destructive.action, PolicyAction::RequireApproval);
}

#[test]
fn protected_and_sensitive_metadata_escalate_autonomous_observations() {
    let mut store = store();
    autonomous_agent_policy(&mut store);

    let mut protected = request("The deployment key rotates every quarter");
    protected.metadata = json!({ "protected": true });
    let outcome = observe(&mut store, &protected).expect("observe");
    assert_eq!(
        outcome.candidates[0].policy.action,
        PolicyAction::RequireApproval,
        "protected metadata must escalate"
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
    assert!(outcome.created.is_empty());

    let mut sensitive = request("The customer list includes private contact data");
    sensitive.metadata = json!({ "sensitive": true });
    let outcome = observe(&mut store, &sensitive).expect("observe");
    assert_eq!(
        outcome.candidates[0].policy.action,
        PolicyAction::RequireApproval,
        "sensitive metadata must escalate"
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
}

#[test]
fn duplicate_observation_returns_existing_without_second_memory() {
    let mut store = store();
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "The vault is one SQLite file"),
            "user",
        )
        .expect("memory");
    let outcome =
        observe(&mut store, &request("  the vault is one SQLite FILE  ")).expect("observe");
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Existing);
    assert_eq!(
        outcome.candidates[0].memory_id.as_deref(),
        Some(memory.id.as_str())
    );
    assert_eq!(store.stats().expect("stats").memories_total, 1);
    assert!(outcome.proposals.is_empty());
}

// -------------------------------------------------------- proposal lifecycle

#[test]
fn proposal_is_approved_applied_and_reverted() {
    let mut store = store();
    let proposal = store
        .create_memory_proposal(
            &NewMemoryProposal::new(MemoryProposalKind::Encode, "durable fact", "agent:test")
                .with_payload(json!({
                    "memory": NewMemory::new(MemoryKind::Semantic, "KHEMNORA runs locally")
                })),
        )
        .expect("proposal");
    // An unapproved proposal never applies.
    assert!(store.apply_memory_proposal(&proposal.id, "agent").is_err());

    let approved = store
        .review_memory_proposal(&proposal.id, true, "user")
        .expect("approve");
    assert_eq!(approved.status, CognitiveProposalStatus::Approved);
    let applied = store
        .apply_memory_proposal(&proposal.id, "agent")
        .expect("apply");
    assert_eq!(applied.status, CognitiveProposalStatus::Applied);

    let history = store
        .memory_proposal_history(&proposal.id)
        .expect("history");
    assert_eq!(history.len(), 1);
    let created: Memory =
        serde_json::from_value(history[0].after.clone().expect("after")["memory"].clone())
            .expect("memory");
    assert_eq!(created.content, "KHEMNORA runs locally");

    let reverted = store
        .revert_memory_proposal(&proposal.id, "user")
        .expect("revert");
    assert_eq!(reverted.status, CognitiveProposalStatus::Reverted);
    let after = store.get_memory(&created.id).expect("get").expect("memory");
    assert!(after.archived_at.is_some());
    assert!(after.revision > created.revision);
}

#[test]
fn stale_expected_revision_blocks_apply() {
    let mut store = store();
    let memory = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "value"), "user")
        .expect("memory");
    let proposal = store
        .create_memory_proposal(
            &NewMemoryProposal::new(MemoryProposalKind::Archive, "stale archive", "agent")
                .with_target(&memory.id)
                .with_payload(json!({ "expected_revision": memory.revision })),
        )
        .expect("proposal");
    store
        .update_memory(
            &memory.id,
            &MemoryPatch {
                importance: Some(0.8),
                ..Default::default()
            },
            "other",
        )
        .expect("external update");
    store
        .review_memory_proposal(&proposal.id, true, "user")
        .expect("approve");

    let error = store
        .apply_memory_proposal(&proposal.id, "agent")
        .expect_err("stale revision must block");
    assert!(error.to_string().contains("expected"), "{error}");
    // Nothing changed and the proposal is still approved, not applied.
    assert!(store
        .get_memory(&memory.id)
        .expect("get")
        .expect("memory")
        .archived_at
        .is_none());
    assert_eq!(
        store
            .get_memory_proposal(&proposal.id)
            .expect("proposal")
            .expect("stored")
            .status,
        CognitiveProposalStatus::Approved
    );
}

#[test]
fn revert_refuses_after_an_external_newer_revision() {
    let mut store = store();
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "original value"),
            "user",
        )
        .expect("memory");
    let proposal = store
        .create_memory_proposal(
            &NewMemoryProposal::new(MemoryProposalKind::Update, "correct it", "agent")
                .with_target(&memory.id)
                .with_payload(json!({
                    "patch": MemoryPatch { content: Some("corrected value".into()), ..Default::default() },
                    "expected_revision": memory.revision,
                })),
        )
        .expect("proposal");
    store
        .review_memory_proposal(&proposal.id, true, "user")
        .expect("approve");
    store
        .apply_memory_proposal(&proposal.id, "agent")
        .expect("apply");
    // Another writer advances the memory after the apply.
    store
        .update_memory(
            &memory.id,
            &MemoryPatch {
                importance: Some(0.9),
                ..Default::default()
            },
            "other",
        )
        .expect("external update");

    let error = store
        .revert_memory_proposal(&proposal.id, "user")
        .expect_err("revert must refuse");
    assert!(error.to_string().contains("changed after apply"), "{error}");
    assert_eq!(
        store
            .get_memory(&memory.id)
            .expect("get")
            .expect("memory")
            .content,
        "corrected value"
    );
}

// --------------------------------------------------------------- event outbox

#[test]
fn event_outbox_is_idempotent_and_processes_index_events() {
    let mut store = store();
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "indexed fact"),
            "test",
        )
        .expect("memory");
    let first = store
        .enqueue_memory_event(
            "index:one",
            MemoryEventKind::IndexRequested,
            &json!({ "memory_id": memory.id }),
        )
        .expect("first");
    let replay = store
        .enqueue_memory_event(
            "index:one",
            MemoryEventKind::IndexRequested,
            &json!({ "memory_id": memory.id }),
        )
        .expect("replay");
    assert_eq!(first.id, replay.id);
    assert_eq!(replay.attempts, 0);
    assert_eq!(store.list_memory_events(None, 10).expect("events").len(), 1);

    let embedder = HashingEmbedder::default();
    let report = process_memory_events(&mut store, "worker", 10, &embedder).expect("process");
    assert_eq!(report.claimed, 1);
    assert_eq!(report.completed, 1);
    assert!(report.indexed);
    let done = store
        .list_memory_events(Some(MemoryEventStatus::Done), 10)
        .expect("done");
    assert_eq!(done.len(), 1);
    assert!(done[0].processed_at.is_some());
}

#[test]
fn failing_association_event_retries_then_dies() {
    let mut store = store();
    store
        .enqueue_memory_event(
            "association:missing",
            MemoryEventKind::AssociationSuggested,
            &json!({ "left_id": "missing-a", "right_id": "missing-b" }),
        )
        .expect("enqueue");
    let embedder = HashingEmbedder::default();
    let report = process_memory_events(&mut store, "worker", 10, &embedder).expect("process");
    assert_eq!(report.claimed, 1);
    assert_eq!(report.failed, 1);
    let mut event = store
        .list_memory_events(None, 10)
        .expect("events")
        .remove(0);
    assert_eq!(event.status, MemoryEventStatus::Failed);
    assert_eq!(event.attempts, 1);
    assert!(event.last_error.is_some());

    // Drive the remaining bounded attempts with explicit instants.
    let far_future = "2100-01-01T00:00:00.000Z";
    let retry_now = "2000-01-01T00:00:00.000Z";
    for _ in 1..MAX_EVENT_ATTEMPTS {
        let claimed = store
            .claim_memory_event("worker", far_future)
            .expect("claim")
            .expect("claimable");
        assert_eq!(claimed.id, event.id);
        event = store
            .fail_memory_event(claimed.id, "worker", "still missing", Some(retry_now))
            .expect("fail");
    }
    assert_eq!(event.status, MemoryEventStatus::Dead);
    assert_eq!(event.attempts, MAX_EVENT_ATTEMPTS);
    // A dead event is never silently reclaimed.
    assert!(store
        .claim_memory_event("worker", far_future)
        .expect("claim")
        .is_none());
}

#[test]
fn expired_lease_is_reclaimed() {
    let mut store = store();
    store
        .enqueue_memory_event(
            "lease",
            MemoryEventKind::RetrievalCacheInvalidated,
            &json!({}),
        )
        .expect("enqueue");
    let first_now = "2100-01-01T00:00:00.000Z";
    let first = store
        .claim_memory_event("dead-worker", first_now)
        .expect("claim")
        .expect("claimed");
    assert_eq!(first.status, MemoryEventStatus::Processing);
    assert!(store
        .claim_memory_event("other-worker", first_now)
        .expect("claim")
        .is_none());

    // Ten minutes later the five-minute lease has expired.
    let reclaimed = store
        .claim_memory_event("new-worker", "2100-01-01T00:10:00.000Z")
        .expect("claim")
        .expect("reclaimed");
    assert_eq!(reclaimed.id, first.id);
    assert_eq!(reclaimed.attempts, 2);
    assert_eq!(reclaimed.locked_by.as_deref(), Some("new-worker"));
}

// ------------------------------------------------------------- consolidation

#[test]
fn consolidation_clusters_episodes_and_revert_archives_only_synthesis() {
    let mut store = store();
    let a = episode(
        &mut store,
        "We decided to use SQLite for the local vault",
        &["architecture"],
    );
    let b = episode(
        &mut store,
        "Decision: the local vault uses SQLite",
        &["architecture"],
    );
    let unrelated = episode(&mut store, "Lunch was noodles", &["misc"]);

    let candidates = store.find_episodic_candidates(10).expect("candidates");
    assert_eq!(candidates.len(), 1, "{candidates:?}");
    let mut members = candidates[0].member_ids.clone();
    members.sort();
    let mut expected = vec![a.id.clone(), b.id.clone()];
    expected.sort();
    assert_eq!(members, expected);

    let proposal = store
        .propose_episodic_synthesis(&candidates[0], "agent")
        .expect("proposal");
    assert_eq!(proposal.kind, MemoryProposalKind::Consolidate);
    let synthesized: NewMemory =
        serde_json::from_value(proposal.payload["memory"].clone()).expect("synthesized");
    assert_eq!(synthesized.verification, VerificationStatus::Inference);
    assert_ne!(synthesized.verification, VerificationStatus::Verified);

    store
        .review_memory_proposal(&proposal.id, true, "user")
        .expect("approve");
    store
        .apply_memory_proposal(&proposal.id, "agent")
        .expect("apply");
    // Originals stay active; one semantic memory links back to each.
    assert!(store
        .get_memory(&a.id)
        .expect("get")
        .expect("a")
        .archived_at
        .is_none());
    assert!(store
        .get_memory(&b.id)
        .expect("get")
        .expect("b")
        .archived_at
        .is_none());
    let history = store
        .memory_proposal_history(&proposal.id)
        .expect("history");
    let created: Memory =
        serde_json::from_value(history[0].after.clone().expect("after")["memory"].clone())
            .expect("memory");
    assert_eq!(created.kind, MemoryKind::Semantic);
    let links = store.memory_links(&created.id).expect("links");
    assert_eq!(links.len(), 2);
    assert!(links.iter().all(|link| link.link_type == "derived_from"));

    store
        .revert_memory_proposal(&proposal.id, "user")
        .expect("revert");
    assert!(store
        .get_memory(&created.id)
        .expect("get")
        .expect("created")
        .archived_at
        .is_some());
    assert!(store
        .get_memory(&a.id)
        .expect("get")
        .expect("a")
        .archived_at
        .is_none());
    assert!(store
        .get_memory(&b.id)
        .expect("get")
        .expect("b")
        .archived_at
        .is_none());
    assert!(store
        .get_memory(&unrelated.id)
        .expect("get")
        .expect("unrelated")
        .archived_at
        .is_none());
    assert!(store.memory_links(&created.id).expect("links").is_empty());
}

// ---------------------------------------------------------------- reflection

#[test]
fn reflection_is_traceable_and_only_proposes() {
    let mut store = store();
    let a = episode(
        &mut store,
        "We chose SQLite for the local vault",
        &["architecture"],
    );
    let b = episode(
        &mut store,
        "SQLite chosen for the local vault",
        &["architecture"],
    );
    let before = store.stats().expect("stats").memories_total;
    let report = reflect(&mut store, "recent", true, "agent:test").expect("reflect");
    assert_eq!(report.status, "completed");
    assert!(!report.findings.is_empty());
    assert!(report
        .findings
        .iter()
        .all(|finding| !finding.summary.is_empty() && !finding.evidence_ids.is_empty()));

    let consolidation: Vec<_> = report
        .findings
        .iter()
        .filter(|finding| {
            finding.kind == khemnora_core::ReflectionFindingKind::ConsolidationCandidate
        })
        .collect();
    assert!(!consolidation.is_empty());
    assert!(consolidation[0].proposal_id.is_some());
    assert_eq!(
        consolidation[0].proposal_kind.as_deref(),
        Some("memory_proposal")
    );

    // Reflection wrote a run record and proposals, never a memory change.
    assert_eq!(store.stats().expect("stats").memories_total, before);
    assert_eq!(
        store
            .cognitive_overview()
            .expect("overview")
            .reflection_runs,
        1
    );
    assert_eq!(
        store.get_memory(&a.id).expect("get").expect("a").revision,
        a.revision
    );
    assert_eq!(
        store.get_memory(&b.id).expect("get").expect("b").revision,
        b.revision
    );
}

// ---------------------------------------------------------------- retrieval

#[test]
fn cognitive_retrieval_explains_bounds_scores_and_records_usage() {
    let mut store = store();
    store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Rust ownership prevents data races"),
            "user",
        )
        .expect("memory");
    store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Lunch options near the office"),
            "user",
        )
        .expect("memory");
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");

    let request = CognitiveRetrievalRequest::for_text("ownership")
        .with_goal("memory safety in Rust")
        .with_limit(5);
    let result = cognitive_retrieve(&mut store, &request, &embedder).expect("retrieve");
    assert!(!result.hits.is_empty());
    for hit in &result.hits {
        assert!(!hit.explanation.is_empty());
        assert!(!hit.contributions.is_empty());
        assert!((0.0..=1.0).contains(&hit.signals.adjusted_score));
        assert!((0.0..=1.0).contains(&hit.signals.relevance));
        assert!(hit
            .contributions
            .iter()
            .all(|signal| (0.0..=1.0).contains(&signal.value)));
    }
    assert_eq!(result.usage_recorded, result.hits.len());
    let memory_id = result.hits[0].hit.memory.id.clone();
    let usage = store
        .memory_usage(&memory_id)
        .expect("usage")
        .expect("recorded");
    assert_eq!(usage["retrieval_count"], json!(1));

    // A second retrieval increments the same counter.
    cognitive_retrieve(&mut store, &request, &embedder).expect("retrieve again");
    let usage = store
        .memory_usage(&memory_id)
        .expect("usage")
        .expect("recorded");
    assert_eq!(usage["retrieval_count"], json!(2));
}

#[test]
fn thai_query_retrieves_thai_memory_after_reindex() {
    let mut store = store();
    let thai = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "ความจำระยะยาวช่วยให้เอเจนต์จำบริบทได้"),
            "user",
        )
        .expect("memory");
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    let result = cognitive_retrieve(
        &mut store,
        &CognitiveRetrievalRequest::for_text("ความจำระยะยาว").with_limit(5),
        &embedder,
    )
    .expect("retrieve");
    assert!(result.hits.iter().any(|hit| hit.hit.memory.id == thai.id));
    assert!(!result.lexical_fallback);
}

#[test]
fn semantic_mode_falls_back_to_lexical_when_no_vectors_match_the_model() {
    let mut store = store();
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Thai evidence ความจำ"),
            "user",
        )
        .expect("memory");
    // Index with the default model, then query with a different (real) model
    // that has no stored vectors yet: the documented dense-empty case.
    store.reindex(&HashingEmbedder::default()).expect("reindex");
    let other_model = HashingEmbedder::new(64);
    let mut request = CognitiveRetrievalRequest::for_text("ความจำ");
    request.query.mode = SearchMode::Semantic;
    let result = cognitive_retrieve(&mut store, &request, &other_model).expect("retrieve");
    assert!(result.lexical_fallback);
    assert!(result.hits.iter().any(|hit| hit.hit.memory.id == memory.id));
}

#[test]
fn temporal_validity_is_visible_to_retrieval_and_as_of() {
    let mut store = store();
    let mut expired_new = NewMemory::new(MemoryKind::Semantic, "old policy detail");
    expired_new.valid_to = Some("2000-01-01T00:00:00.000Z".to_string());
    let expired = store.create_memory(&expired_new, "user").expect("memory");
    let mut future_new = NewMemory::new(MemoryKind::Semantic, "future policy detail");
    future_new.valid_from = Some("2030-01-01T00:00:00.000Z".to_string());
    let future = store.create_memory(&future_new, "user").expect("memory");

    let at = "2026-06-01T00:00:00.000Z";
    assert_eq!(temporal_state(&expired, at), TemporalState::Expired);
    assert_eq!(temporal_state(&future, at), TemporalState::Future);

    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    let request = CognitiveRetrievalRequest::for_text("policy detail")
        .as_of(at)
        .with_limit(10);
    let result = cognitive_retrieve(&mut store, &request, &embedder).expect("retrieve");
    let expired_hit = result
        .hits
        .iter()
        .find(|hit| hit.hit.memory.id == expired.id)
        .expect("expired hit");
    assert_eq!(expired_hit.signals.temporal, 0.0);
    assert!(expired_hit
        .contributions
        .iter()
        .any(|signal| signal.name == "temporal" && signal.reason.contains("expired")));
    let future_hit = result
        .hits
        .iter()
        .find(|hit| hit.hit.memory.id == future.id)
        .expect("future hit");
    assert_eq!(future_hit.signals.temporal, 0.3);
    assert!(future_hit
        .contributions
        .iter()
        .any(|signal| signal.name == "temporal" && signal.reason.contains("not valid yet")));
}

// -------------------------------------------------------------- performance

#[test]
fn performance_smoke_at_one_thousand_memories() {
    let started = Instant::now();
    let mut store = store();
    let insert = Instant::now();
    for index in 0..1_000 {
        let kind = if index % 50 == 0 {
            MemoryKind::Episodic
        } else {
            MemoryKind::Semantic
        };
        let mut new = NewMemory::new(
            kind,
            format!("Memory {index} about local vault performance"),
        );
        if kind == MemoryKind::Episodic {
            new.tags = vec!["perf".to_string()];
        }
        store.create_memory(&new, "test").expect("memory");
    }
    eprintln!("insert 1000 memories: {:?}", insert.elapsed());

    let embedder = HashingEmbedder::default();
    let index = Instant::now();
    store.reindex(&embedder).expect("reindex");
    eprintln!("reindex 1000 memories: {:?}", index.elapsed());

    let retrieve = Instant::now();
    let result = cognitive_retrieve(
        &mut store,
        &CognitiveRetrievalRequest::for_text("local vault performance").with_limit(10),
        &embedder,
    )
    .expect("retrieve");
    eprintln!(
        "cognitive retrieve: {:?} ({} hits)",
        retrieve.elapsed(),
        result.hits.len()
    );

    let consolidate = Instant::now();
    let candidates = store.find_episodic_candidates(10).expect("candidates");
    eprintln!(
        "find episodic candidates: {:?} ({} candidates)",
        consolidate.elapsed(),
        candidates.len()
    );

    let total = started.elapsed();
    eprintln!("total performance smoke: {total:?}");
    assert!(
        total < Duration::from_secs(300),
        "performance smoke exceeded a generous ceiling: {total:?}"
    );
}

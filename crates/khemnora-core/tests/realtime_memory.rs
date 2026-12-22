//! Real-time agentic memory over the public API.
//!
//! Deterministic integration tests for the 0.3.1 engine: explicit instants
//! wherever the API accepts one, no network, no sleeps and no randomness.
//! They cover the additive v9 -> v10 migration, the decision engine, the
//! score model, limits, observe integration, enrichment and conflict
//! handling, context packages, feedback, maintenance recovery, archive
//! recommendations, Thai/English content, provenance and a performance smoke.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use khemnora_core::cognitive::{
    assemble_context_package, attention_score, classify_candidate, content_key, decide_memory,
    detect_conflicts, normalize_content, observe, score_signals, ContextPackageRequest,
    MemoryCandidate, MemoryLimitsInput, MemoryScoreSignals, MemoryScoreWeights, NewMaintenanceTask,
    ObservedDecision, ScoreContext, TaskFeedbackInput,
};
use khemnora_core::models::link_type;
use khemnora_core::{
    cognitive_retrieve, AgentIdentity, AttentionContext, AutonomyLevel, AutonomyPolicyInput,
    CandidateSource, CognitiveProposalStatus, CognitiveRetrievalRequest, HashingEmbedder,
    KnowledgeRelationFilter, LimitScope, MaintenanceKind, MaintenanceStatus, Memory,
    MemoryDecisionKind, MemoryFilter, MemoryKind, MemoryLayer, MemoryOperation, MemoryPatch,
    MemoryProposalKind, NewDocument, NewMemory, NewMemoryProposal, NewWorkingItem,
    NewWorkingSession, ObserveRequest, PolicyAction, PolicyScope, Store, VerificationStatus,
    WorkingItemRole,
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

fn usage_utility(store: &Store, memory_id: &str) -> f64 {
    store
        .memory_usage(memory_id)
        .expect("usage")
        .expect("usage row")["utility"]
        .as_f64()
        .expect("utility")
}

// ------------------------------------------------------------------ migration

#[test]
fn migrations_reapply_additively_and_preserve_memory_audit_and_sources() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    assert_eq!(
        store.migrate().expect("migrate").current_version,
        khemnora_core::migrations::latest_version()
    );

    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "survives the migration upgrades"),
            "test",
        )
        .expect("memory");
    let document = store
        .add_document(
            &NewDocument::new("origin", "the memory came from this document"),
            "test",
        )
        .expect("document");
    store
        .attach_source(
            &memory.id,
            Some(&document.id),
            Some("line 1"),
            Some("the memory came from this document"),
            "test",
        )
        .expect("source");
    let audit_head = store.audit_head().expect("audit head");
    let revisions = store.memory_revisions(&memory.id).expect("revisions").len();
    assert_eq!(
        store.schema_version().expect("version"),
        khemnora_core::migrations::latest_version()
    );
    drop(store);

    // Downgrade this disposable vault to the v9 shape: the v11 and v10
    // objects and migration records go away, the knowledge rows stay.
    {
        let conn = rusqlite::Connection::open(&path).expect("raw connection");
        conn.execute_batch(
            "DROP TABLE retrieval_cooccurrence;
             DROP TABLE retrieval_context_stats;
             DROP TABLE retrieval_learning_weights;
             DROP TABLE retrieval_learning_history;
             DROP TABLE memory_utility_estimates;
             DROP TABLE memory_utility_history;
             DROP TABLE memory_evolution_runs;
             ALTER TABLE memory_usage DROP COLUMN caution_marks;
             ALTER TABLE memory_usage DROP COLUMN last_context_key;
             ALTER TABLE memory_usage DROP COLUMN utility_samples;
             DROP TABLE memory_quality_decisions;
             DROP TABLE notifications;
             DELETE FROM schema_migrations WHERE version IN (11, 12, 13);
             DROP TABLE feedback_adjustments;
             DROP TABLE task_feedback;
             DROP TABLE memory_decisions;
             DROP TABLE maintenance_tasks;
             DROP TABLE memory_limits;
             DROP TABLE cognitive_settings;
             DELETE FROM schema_migrations WHERE version = 10;",
        )
        .expect("downgrade to v9 shape");
        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN \
                 ('memory_decisions','feedback_adjustments','task_feedback', \
                  'maintenance_tasks','memory_limits','cognitive_settings', \
                  'retrieval_context_stats','memory_utility_estimates')",
                [],
                |row| row.get(0),
            )
            .expect("count removed tables");
        assert_eq!(remaining, 0);
    }

    let mut store = Store::open(&path).expect("reopen");
    assert_eq!(store.schema_version().expect("version"), 9);
    let reapplied = store.migrate().expect("migrate again");
    assert_eq!(reapplied.applied, vec![10, 11, 12, 13]);
    assert_eq!(
        reapplied.current_version,
        khemnora_core::migrations::latest_version()
    );

    let kept = store.get_memory(&memory.id).expect("get").expect("memory");
    assert_eq!(kept.content, "survives the migration upgrades");
    assert_eq!(
        store.memory_revisions(&memory.id).expect("revisions").len(),
        revisions
    );
    let sources = store.memory_sources(&memory.id).expect("sources");
    assert_eq!(sources.len(), 1);
    assert_eq!(
        sources[0].document_id.as_deref(),
        Some(document.id.as_str())
    );
    assert_eq!(store.audit_head().expect("audit head"), audit_head);
    // The v10 defaults exist again.
    assert_eq!(
        store.memory_score_weights().expect("weights"),
        MemoryScoreWeights::default()
    );
    assert_eq!(
        store
            .resolve_memory_limits(None, None)
            .expect("limits")
            .max_creations_per_hour,
        Some(120)
    );
}

// ------------------------------------------------------------ decision engine

#[test]
fn decision_engine_prefers_ignore_enrich_associate_and_conflict_correctly() {
    let mut store = store();
    let weights = MemoryScoreWeights::default();
    let context = ScoreContext::default();

    let base = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "The vault uses SQLite for storage"),
            "user",
        )
        .expect("base memory");
    let same = MemoryCandidate::new(
        "The vault uses SQLite for storage",
        CandidateSource::AgentObservation,
    );
    let same_classification = classify_candidate(&same.content, None);
    let same_attention = attention_score(&same, &AttentionContext::default());
    let exact = decide_memory(
        &store,
        &same,
        &same_classification,
        &same_attention,
        Some(&base),
        &[],
        &[],
        &weights,
        &context,
    )
    .expect("exact decision");
    assert_eq!(exact.decision, MemoryDecisionKind::Ignore);
    assert!(exact
        .reasons
        .iter()
        .any(|reason| reason.contains("already exists")));

    let richer = MemoryCandidate::new(
        "The vault uses SQLite for storage with WAL mode and foreign keys enabled",
        CandidateSource::AgentObservation,
    );
    let richer_classification = classify_candidate(&richer.content, None);
    let richer_attention = attention_score(&richer, &AttentionContext::default());
    let enrich = decide_memory(
        &store,
        &richer,
        &richer_classification,
        &richer_attention,
        Some(&base),
        &[],
        &[],
        &weights,
        &context,
    )
    .expect("enrich decision");
    assert_eq!(enrich.decision, MemoryDecisionKind::Enrich);
    assert_eq!(enrich.duplicate_of.as_deref(), Some(base.id.as_str()));

    let episode_a = store
        .create_memory(
            &NewMemory::new(MemoryKind::Episodic, "Rust memory safety episode one"),
            "user",
        )
        .expect("episode a");
    let episode_b = store
        .create_memory(
            &NewMemory::new(MemoryKind::Episodic, "Rust memory safety episode two"),
            "user",
        )
        .expect("episode b");
    let related = MemoryCandidate::new(
        "Rust memory safety in a new episode",
        CandidateSource::AgentObservation,
    );
    let related_classification = classify_candidate(&related.content, None);
    let related_attention = attention_score(&related, &AttentionContext::default());
    let associate = decide_memory(
        &store,
        &related,
        &related_classification,
        &related_attention,
        None,
        &[],
        &[episode_a, episode_b],
        &weights,
        &context,
    )
    .expect("associate decision");
    assert_eq!(associate.decision, MemoryDecisionKind::Associate);
    assert_eq!(associate.association_ids.len(), 2);

    let prior = store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "The deployment happens on Friday at 10",
            ),
            "user",
        )
        .expect("prior");
    let contradicting = MemoryCandidate::new(
        "The deployment never happens on Friday at 10",
        CandidateSource::AgentObservation,
    );
    let contradicting_classification = classify_candidate(&contradicting.content, None);
    let contradicting_attention = attention_score(&contradicting, &AttentionContext::default());
    let conflicts = detect_conflicts(&contradicting.content, std::slice::from_ref(&prior));
    assert_eq!(conflicts.len(), 1);
    let conflict = decide_memory(
        &store,
        &contradicting,
        &contradicting_classification,
        &contradicting_attention,
        None,
        &conflicts,
        std::slice::from_ref(&prior),
        &weights,
        &context,
    )
    .expect("conflict decision");
    assert_eq!(conflict.decision, MemoryDecisionKind::Conflict);
    assert_eq!(conflict.conflict_ids, vec![prior.id.clone()]);
    // A conflict is a recommendation: both memories are still there.
    assert_eq!(
        store
            .get_memory(&prior.id)
            .expect("get")
            .expect("prior")
            .content,
        "The deployment happens on Friday at 10"
    );
    assert_eq!(store.stats().expect("stats").memories_total, 4);
}

// ----------------------------------------------------------------- score model

#[test]
fn score_model_cannot_be_driven_by_retrieval_and_penalizes_contradiction() {
    let weights = MemoryScoreWeights::default();
    let signals = MemoryScoreSignals {
        retrieval_frequency: 1.0,
        confidence: 1.0,
        long_term_usefulness: 1.0,
        ..MemoryScoreSignals::default()
    };
    let breakdown = score_signals(&signals, &weights);
    let contribution = |name: &str| {
        breakdown
            .contributions
            .iter()
            .find(|entry| entry.name == name)
            .expect("signal")
            .contribution
    };
    assert!(contribution("retrieval_frequency") < contribution("confidence"));
    assert!(contribution("retrieval_frequency") < contribution("long_term_usefulness"));
    assert_eq!(breakdown.reasons.len(), 5);
    assert!(breakdown.reasons.iter().all(|reason| !reason.is_empty()));
    assert!(breakdown
        .contributions
        .iter()
        .all(|entry| !entry.reason.is_empty()));

    let frequent = MemoryScoreSignals {
        retrieval_frequency: 1.0,
        confidence: 0.0,
        long_term_usefulness: 0.0,
        ..MemoryScoreSignals::default()
    };
    let trusted = MemoryScoreSignals {
        retrieval_frequency: 0.0,
        confidence: 1.0,
        long_term_usefulness: 1.0,
        ..MemoryScoreSignals::default()
    };
    assert!(score_signals(&trusted, &weights).score > score_signals(&frequent, &weights).score);

    let clean = score_signals(&MemoryScoreSignals::default(), &weights);
    let contradicted = score_signals(
        &MemoryScoreSignals {
            contradiction_risk: 1.0,
            ..MemoryScoreSignals::default()
        },
        &weights,
    );
    assert!(contradicted.score < clean.score);
    assert!(contradicted
        .contributions
        .iter()
        .any(|entry| entry.name == "contradiction_risk" && entry.contribution < 0.0));

    // Weights round-trip through the store and invalid values are rejected.
    let mut store = store();
    assert_eq!(
        store.memory_score_weights().expect("weights"),
        MemoryScoreWeights::default()
    );
    let mut changed = weights;
    changed.goal_relevance = 0.5;
    store
        .set_memory_score_weights(&changed, "user")
        .expect("set weights");
    assert_eq!(store.memory_score_weights().expect("weights"), changed);
    let mut invalid = changed;
    invalid.novelty = -1.0;
    assert!(invalid.validate().is_err());
    assert!(store.set_memory_score_weights(&invalid, "user").is_err());
    assert_eq!(store.memory_score_weights().expect("weights"), changed);
    assert!(MemoryScoreWeights::from_json(&json!({ "goal_relevance": "high" })).is_err());
    let penalty_only = MemoryScoreWeights {
        novelty: 0.0,
        goal_relevance: 0.0,
        long_term_usefulness: 0.0,
        recurrence: 0.0,
        user_importance: 0.0,
        source_reliability: 0.0,
        confidence: 0.0,
        temporal_freshness: 0.0,
        retrieval_frequency: 0.0,
        relationship_density: 0.0,
        contradiction_risk: 0.5,
    };
    assert!(penalty_only.validate().is_err());
}

// ---------------------------------------------------------------------- limits

#[test]
fn limits_project_scope_overrides_agent_and_global() {
    let mut store = store();
    store
        .set_memory_limits(
            &MemoryLimitsInput::new(LimitScope::global())
                .with_creations(5)
                .protecting(vec![
                    MemoryLayer::Semantic,
                    MemoryLayer::Episodic,
                    MemoryLayer::Semantic,
                ]),
        )
        .expect("global limits");
    store
        .set_memory_limits(&MemoryLimitsInput::new(LimitScope::agent("agent-a")).with_creations(3))
        .expect("agent limits");
    store
        .set_memory_limits(
            &MemoryLimitsInput::new(LimitScope::project("project-x")).with_creations(1),
        )
        .expect("project limits");

    assert_eq!(
        store
            .resolve_memory_limits(Some("agent-a"), Some("project-x"))
            .expect("resolved")
            .max_creations_per_hour,
        Some(1)
    );
    assert_eq!(
        store
            .resolve_memory_limits(Some("agent-a"), None)
            .expect("resolved")
            .max_creations_per_hour,
        Some(3)
    );
    assert_eq!(
        store
            .resolve_memory_limits(None, None)
            .expect("resolved")
            .max_creations_per_hour,
        Some(5)
    );
    let global = store
        .get_memory_limits(&LimitScope::global())
        .expect("limits")
        .expect("stored");
    assert_eq!(
        global.protected_kinds,
        vec![MemoryLayer::Episodic, MemoryLayer::Semantic]
    );
}

#[test]
fn limits_block_creation_and_record_a_blocked_observation() {
    let mut store = store();
    autonomous_agent_policy(&mut store);
    store
        .set_memory_limits(&MemoryLimitsInput::new(LimitScope::agent("agent-a")).with_creations(0))
        .expect("limits");

    let outcome = observe(
        &mut store,
        &request("A brand new fact that must be blocked"),
    )
    .expect("observe");
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Blocked);
    assert!(outcome.created.is_empty());
    assert_eq!(store.stats().expect("stats").memories_total, 0);

    let decisions = store
        .list_memory_decisions(Some("agent-a"), 10)
        .expect("decisions");
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].decision, MemoryDecisionKind::Remember);
    assert!(decisions[0].memory_id.is_none());
    assert!(
        decisions[0].rationale.contains("blocked"),
        "{}",
        decisions[0].rationale
    );
}

// ------------------------------------------------------------ observe integration

#[test]
fn observe_autonomous_creates_memory_and_records_a_decision() {
    let mut store = store();
    autonomous_agent_policy(&mut store);
    let outcome = observe(
        &mut store,
        &request("KHEMNORA stores memories in a local SQLite vault"),
    )
    .expect("observe");
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Created);
    assert_eq!(outcome.created.len(), 1);
    assert!(!outcome.candidates[0].decision_record_id.is_empty());

    let decisions = store
        .list_memory_decisions(Some("agent-a"), 10)
        .expect("decisions");
    assert_eq!(decisions.len(), 1);
    let record = &decisions[0];
    assert_eq!(record.decision, MemoryDecisionKind::Remember);
    assert_eq!(
        record.memory_id.as_deref(),
        Some(outcome.created[0].as_str())
    );
    assert!(record.policy.is_some());
    assert!(record.score.is_some());
    assert!(!record.rationale.is_empty());
}

#[test]
fn observe_protected_and_sensitive_metadata_escalate_to_proposals() {
    let mut store = store();
    autonomous_agent_policy(&mut store);

    let mut protected = request("The deployment key rotates every quarter");
    protected.metadata = json!({ "protected": true });
    let outcome = observe(&mut store, &protected).expect("observe");
    assert_eq!(
        outcome.candidates[0].policy.action,
        PolicyAction::RequireApproval
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
    assert!(outcome.created.is_empty());
    assert_eq!(outcome.proposals.len(), 1);
    let proposal = store
        .get_memory_proposal(&outcome.proposals[0])
        .expect("proposal")
        .expect("stored");
    assert_eq!(proposal.kind, MemoryProposalKind::Encode);

    let mut sensitive = request("The customer list includes private contact data");
    sensitive.metadata = json!({ "sensitive": true });
    let outcome = observe(&mut store, &sensitive).expect("observe");
    assert_eq!(
        outcome.candidates[0].policy.action,
        PolicyAction::RequireApproval
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
    assert!(outcome.created.is_empty());
}

// ------------------------------------------------------------------ enrichment

#[test]
fn enrichment_autonomous_advances_revision_and_protected_layer_escalates() {
    let mut store = store();
    store
        .set_autonomy_policy(
            &AutonomyPolicyInput::new(PolicyScope::agent("agent-a"), AutonomyLevel::Autonomous)
                .allowing(vec![
                    MemoryOperation::CreateMemory,
                    MemoryOperation::UpdateContent,
                ]),
        )
        .expect("autonomy policy");
    // No protected layer: the update may execute.
    store
        .set_memory_limits(&MemoryLimitsInput::new(LimitScope::agent("agent-a")))
        .expect("limits");

    let seed = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Deployment happens on Friday"),
            "agent",
        )
        .expect("seed");
    store
        .update_memory(
            &seed.id,
            &MemoryPatch {
                verification: Some(VerificationStatus::AiGenerated),
                ..Default::default()
            },
            "agent",
        )
        .expect("mark ai generated");
    let before = store.get_memory(&seed.id).expect("get").expect("memory");

    let outcome = observe(&mut store, &request("Deployment happens on Friday")).expect("observe");
    assert_eq!(
        outcome.candidates[0].memory_decision,
        MemoryDecisionKind::Enrich
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Enriched);
    assert_eq!(outcome.candidates[0].policy.action, PolicyAction::Execute);
    let after = store.get_memory(&seed.id).expect("get").expect("memory");
    assert!(after.revision > before.revision);
    let revisions = store.memory_revisions(&seed.id).expect("revisions");
    assert!(
        revisions
            .iter()
            .any(|entry| entry.revision == before.revision
                && entry.snapshot.content == before.content)
    );
    assert!(store
        .memory_proposals_for(&seed.id, 10)
        .expect("proposals")
        .is_empty());

    // The same shape with a protected layer must propose, not execute.
    store
        .set_memory_limits(
            &MemoryLimitsInput::new(LimitScope::agent("agent-a"))
                .protecting(vec![MemoryLayer::Semantic]),
        )
        .expect("protected limits");
    let protected_seed = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Backup runs at midnight"),
            "agent",
        )
        .expect("protected seed");
    store
        .update_memory(
            &protected_seed.id,
            &MemoryPatch {
                verification: Some(VerificationStatus::AiGenerated),
                ..Default::default()
            },
            "agent",
        )
        .expect("mark ai generated");
    let protected_before = store
        .get_memory(&protected_seed.id)
        .expect("get")
        .expect("memory");

    let outcome = observe(&mut store, &request("Backup runs at midnight")).expect("observe");
    assert_eq!(
        outcome.candidates[0].policy.action,
        PolicyAction::RequireApproval
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
    assert_eq!(outcome.proposals.len(), 1);
    let proposal = store
        .get_memory_proposal(&outcome.proposals[0])
        .expect("proposal")
        .expect("stored");
    assert_eq!(proposal.kind, MemoryProposalKind::Update);
    assert_eq!(
        proposal.payload["expected_revision"].as_i64(),
        Some(protected_before.revision)
    );
    assert_eq!(
        store
            .get_memory(&protected_seed.id)
            .expect("get")
            .expect("memory")
            .revision,
        protected_before.revision
    );
}

#[test]
fn enrichment_assisted_proposal_carries_expected_revision_and_stale_apply_is_refused() {
    let mut store = store();
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Index rebuild is weekly"),
            "agent",
        )
        .expect("memory");
    store
        .update_memory(
            &memory.id,
            &MemoryPatch {
                verification: Some(VerificationStatus::AiGenerated),
                ..Default::default()
            },
            "agent",
        )
        .expect("mark ai generated");
    let memory = store.get_memory(&memory.id).expect("get").expect("memory");

    let outcome = observe(&mut store, &request("Index rebuild is weekly")).expect("observe");
    assert_eq!(
        outcome.candidates[0].memory_decision,
        MemoryDecisionKind::Enrich
    );
    assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
    assert_eq!(outcome.proposals.len(), 1);
    let proposal = store
        .get_memory_proposal(&outcome.proposals[0])
        .expect("proposal")
        .expect("stored");
    assert_eq!(proposal.kind, MemoryProposalKind::Update);
    assert_eq!(
        proposal.target_memory_id.as_deref(),
        Some(memory.id.as_str())
    );
    assert_eq!(
        proposal.payload["expected_revision"].as_i64(),
        Some(memory.revision)
    );

    // A newer revision makes the proposal stale.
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
    store
        .review_memory_proposal(&proposal.id, true, "user")
        .expect("approve");
    let error = store
        .apply_memory_proposal(&proposal.id, "agent")
        .expect_err("stale revision must be refused");
    assert!(error.to_string().contains("expected"), "{error}");
    assert_eq!(
        store
            .get_memory(&memory.id)
            .expect("get")
            .expect("memory")
            .content,
        "Index rebuild is weekly"
    );
    assert_eq!(
        store
            .get_memory_proposal(&proposal.id)
            .expect("proposal")
            .expect("stored")
            .status,
        CognitiveProposalStatus::Approved
    );
}

// -------------------------------------------------------------------- conflict

#[test]
fn conflict_observation_links_contradiction_and_never_overwrites() {
    let mut store = store();
    autonomous_agent_policy(&mut store);
    let prior = store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "The deployment happens on Friday at 10",
            ),
            "user",
        )
        .expect("prior");
    let prior_before = store.get_memory(&prior.id).expect("get").expect("memory");

    let outcome = observe(
        &mut store,
        &request("The deployment never happens on Friday at 10"),
    )
    .expect("observe");
    assert_eq!(
        outcome.candidates[0].memory_decision,
        MemoryDecisionKind::Conflict
    );
    assert_eq!(
        outcome.candidates[0].decision,
        ObservedDecision::ConflictRecorded
    );
    assert_eq!(outcome.created.len(), 1);

    let kept = store.get_memory(&prior.id).expect("get").expect("memory");
    assert_eq!(kept.content, prior_before.content);
    assert_eq!(kept.revision, prior_before.revision);
    let links = store.memory_links(&outcome.created[0]).expect("links");
    assert!(
        links.iter().any(|link| {
            link.link_type == link_type::CONTRADICTS
                && (link.from_memory_id == prior.id || link.to_memory_id == prior.id)
        }),
        "{links:?}"
    );
}

// ------------------------------------------------------------- context package

#[test]
fn context_package_respects_budget_keeps_provenance_and_explains_omissions() {
    let mut store = store();
    let embedder = HashingEmbedder::default();
    store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Episodic,
                "Yesterday we discussed the vault design and storage tradeoffs in detail",
            ),
            "user",
        )
        .expect("episodic");
    let semantic = store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "The vault is one SQLite file with WAL mode enabled",
            ),
            "user",
        )
        .expect("semantic");
    store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Procedural,
                "How to install the CLI: run cargo build and then cargo install",
            ),
            "user",
        )
        .expect("procedural");
    store.reindex(&embedder).expect("reindex");

    let session = store
        .create_working_session(&NewWorkingSession::new("agent-a").with_goal("vault design"))
        .expect("session");
    store
        .add_working_item(
            &session.id,
            &NewWorkingItem::new(
                WorkingItemRole::Decision,
                "The vault is one SQLite file with WAL mode enabled",
            )
            .with_memory(&semantic.id),
        )
        .expect("working item");

    let request = ContextPackageRequest::new("vault SQLite storage")
        .with_session(&session.id)
        .with_budget(400)
        .with_goal("vault design");
    let package = assemble_context_package(&mut store, &request, &embedder).expect("package");
    assert!(package.tokens_used <= package.token_budget);
    assert!(package.working.is_some());
    assert!(!package.items.is_empty());
    for item in &package.items {
        assert!(!item.memory_id.is_empty());
        assert!(item
            .provenance
            .iter()
            .any(|entry| entry == &format!("memory:{}", item.memory_id)));
        assert!(item.tokens >= 1);
    }
    let working_ids: BTreeSet<&str> = package
        .working
        .as_ref()
        .expect("working")
        .items
        .iter()
        .filter_map(|item| item.memory_id.as_deref())
        .collect();
    assert!(!working_ids.is_empty());
    assert!(package
        .items
        .iter()
        .all(|item| !working_ids.contains(item.memory_id.as_str())));
    assert!(package
        .omitted
        .iter()
        .any(|item| item.reason.contains("working memory")));
    assert_eq!(package.expansion.omitted_count, package.omitted.len());
    assert!(!package.expansion.suggested_queries.is_empty());
    if package.expansion.can_expand {
        assert!(package.expansion.remaining_budget > 20);
    }
    assert!(package.render().contains(&package.items[0].memory_id));

    // Layer filters are stated in the omission reasons.
    let filtered = ContextPackageRequest::new("vault").only_layers(vec![MemoryLayer::Semantic]);
    let filtered_package =
        assemble_context_package(&mut store, &filtered, &embedder).expect("filtered package");
    assert!(filtered_package
        .items
        .iter()
        .all(|item| item.layer == MemoryLayer::Semantic));
    assert!(filtered_package
        .omitted
        .iter()
        .any(|item| { item.layer == MemoryLayer::Episodic && item.reason.contains("excluded") }));
}

// -------------------------------------------------------------------- feedback

#[test]
fn feedback_adjusts_reverts_refuses_after_newer_change_and_ignores_self_evaluation() {
    let mut store = store();
    let useful = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "useful fact"), "user")
        .expect("useful");
    let irrelevant = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "irrelevant fact"),
            "user",
        )
        .expect("irrelevant");
    let outdated = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "outdated fact"),
            "user",
        )
        .expect("outdated");

    let mut input = TaskFeedbackInput::new("answer the question");
    input.agent_id = Some("agent-a".to_string());
    input.useful_memory_ids = vec![useful.id.clone()];
    input.irrelevant_memory_ids = vec![irrelevant.id.clone()];
    input.outdated_memory_ids = vec![outdated.id.clone()];
    input.self_evaluation = Some("the agent thinks this went well".to_string());
    let outcome = store
        .record_task_feedback(&input, true, "agent:test")
        .expect("feedback");
    assert_eq!(outcome.adjustments.len(), 3);
    for adjustment in &outcome.adjustments {
        assert!(adjustment.before_utility.is_none());
        let after = adjustment.after_utility.expect("after");
        match adjustment.signal.as_str() {
            "useful" => assert!(after > 0.5),
            "irrelevant" | "outdated" => assert!(after < 0.5),
            other => panic!("unexpected signal {other}"),
        }
    }
    assert!(usage_utility(&store, &useful.id) > 0.5);
    let listed = store
        .list_task_feedback(Some("agent-a"), 10)
        .expect("listed");
    assert_eq!(listed.len(), 1);
    assert!(listed[0].applied);
    // Self-evaluation is an opinion: verification is untouched.
    assert_eq!(
        store
            .get_memory(&useful.id)
            .expect("get")
            .expect("memory")
            .verification,
        VerificationStatus::Unverified
    );

    assert_eq!(
        store
            .revert_task_feedback(&outcome.feedback.id, "user")
            .expect("revert"),
        3
    );
    for id in [&useful.id, &irrelevant.id, &outdated.id] {
        assert!((usage_utility(&store, id) - 0.5).abs() < f64::EPSILON);
    }
    assert_eq!(
        store
            .revert_task_feedback(&outcome.feedback.id, "user")
            .expect("second revert"),
        0
    );

    // A newer utility change makes the adjustment refuse to revert.
    let mut second = TaskFeedbackInput::new("second task");
    second.irrelevant_memory_ids = vec![useful.id.clone()];
    let second_outcome = store
        .record_task_feedback(&second, true, "agent:test")
        .expect("second feedback");
    store
        .record_memory_feedback(&useful.id, true, "user")
        .expect("newer feedback");
    assert_eq!(
        store
            .revert_task_feedback(&second_outcome.feedback.id, "user")
            .expect("refused revert"),
        0
    );
    let adjustments = store
        .feedback_adjustments(&second_outcome.feedback.id)
        .expect("adjustments");
    assert!(adjustments.iter().all(|entry| entry.reverted_at.is_none()));
}

// --------------------------------------------------------------- maintenance

#[test]
fn maintenance_graph_advances_cursor_and_rerun_is_idempotent() {
    let mut store = store();
    let embedder = HashingEmbedder::default();
    store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "Rust ownership prevents data races in memory",
            ),
            "user",
        )
        .expect("first");
    store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "Rust ownership prevents data races in the vault",
            ),
            "user",
        )
        .expect("second");
    let relations_before = store
        .list_knowledge_relations(&KnowledgeRelationFilter::default())
        .expect("relations")
        .len();

    let task = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::GraphAssociations, "user")
                .with_batch_size(10)
                .with_max_batches(2),
        )
        .expect("task");
    let first = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("run");
    assert_eq!(first.status, MaintenanceStatus::Completed);
    assert!(
        first.result["counters"]["relations_recorded"]
            .as_i64()
            .unwrap()
            >= 1
    );
    let stored = store
        .get_maintenance_task(&task.id)
        .expect("task")
        .expect("stored");
    assert!(stored.cursor.is_some());
    let relations_after = store
        .list_knowledge_relations(&KnowledgeRelationFilter::default())
        .expect("relations")
        .len();
    assert!(relations_after > relations_before);

    // Re-running over the same rows records no second relation.
    let second_task = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::GraphAssociations, "user")
                .with_batch_size(10),
        )
        .expect("second task");
    let second = store
        .run_maintenance_task(&second_task.id, "worker", &embedder)
        .expect("second run");
    assert_eq!(
        second.result["counters"]["relations_recorded"]
            .as_i64()
            .unwrap_or(0),
        0
    );
    assert_eq!(
        store
            .list_knowledge_relations(&KnowledgeRelationFilter::default())
            .expect("relations")
            .len(),
        relations_after
    );
}

#[test]
fn maintenance_importance_is_bounded_then_completes() {
    let mut store = store();
    let embedder = HashingEmbedder::default();
    for index in 0..5 {
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, format!("Importance fact {index}")),
                "user",
            )
            .expect("memory");
    }
    let task = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::ImportanceRecalculation, "user")
                .with_batch_size(2)
                .with_max_batches(1),
        )
        .expect("task");

    let first = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("first run");
    assert_eq!(first.status, MaintenanceStatus::Pending);
    assert_eq!(first.batches, 1);
    assert_eq!(first.processed, 2);
    let cursor = store
        .get_maintenance_task(&task.id)
        .expect("task")
        .expect("stored")
        .cursor;
    assert!(cursor.is_some());

    let second = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("second run");
    assert_eq!(second.status, MaintenanceStatus::Pending);
    assert_eq!(second.processed, 4);

    let third = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("third run");
    assert_eq!(third.status, MaintenanceStatus::Completed);
    assert_eq!(third.processed, 5);
}

#[test]
fn maintenance_cancellation_is_durable() {
    let mut store = store();
    let embedder = HashingEmbedder::default();
    for index in 0..3 {
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, format!("Cancel fact {index}")),
                "user",
            )
            .expect("memory");
    }
    let task = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::ImportanceRecalculation, "user")
                .with_batch_size(1)
                .with_max_batches(1),
        )
        .expect("task");
    let first = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("first run");
    assert_eq!(first.status, MaintenanceStatus::Pending);

    let cancelled = store
        .request_maintenance_cancel(&task.id, "user")
        .expect("cancel");
    assert_eq!(cancelled.status, MaintenanceStatus::Cancelled);
    assert!(cancelled.cancel_requested_at.is_some());

    let error = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect_err("cancelled task cannot run");
    assert!(error.to_string().contains("cannot run"), "{error}");
    assert_eq!(
        store
            .get_maintenance_task(&task.id)
            .expect("task")
            .expect("stored")
            .status,
        MaintenanceStatus::Cancelled
    );
}

#[test]
fn maintenance_failure_records_error_and_can_be_rerun() {
    let mut store = store();
    let embedder = HashingEmbedder::default();
    for index in 0..2 {
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, format!("Retry fact {index}")),
                "user",
            )
            .expect("memory");
    }
    // Corrupt the persisted weights so the handler fails mid-run.
    store
        .set_cognitive_setting("score_weights", &json!({ "novelty": -1.0 }), "user")
        .expect("corrupt weights");
    let task = store
        .create_maintenance_task(&NewMaintenanceTask::new(
            MaintenanceKind::ImportanceRecalculation,
            "user",
        ))
        .expect("task");
    let error = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect_err("handler must fail");
    assert!(error.to_string().contains("score weight"), "{error}");
    let failed = store
        .get_maintenance_task(&task.id)
        .expect("task")
        .expect("stored");
    assert_eq!(failed.status, MaintenanceStatus::Failed);
    assert!(failed
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("score weight"));
    assert_eq!(failed.attempts, 1);

    store
        .set_memory_score_weights(&MemoryScoreWeights::default(), "user")
        .expect("repair weights");
    let retried = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("retry");
    assert_eq!(retried.status, MaintenanceStatus::Completed);
    let stored = store
        .get_maintenance_task(&task.id)
        .expect("task")
        .expect("stored");
    assert_eq!(stored.attempts, 2);
    assert!(stored.last_error.is_none());
}

// ------------------------------------------------------ archive recommendations

#[test]
fn archive_recommendations_skip_user_verified_and_protected() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    let low = |content: &str| {
        let mut new = NewMemory::new(MemoryKind::Semantic, content);
        new.importance = 0.1;
        new
    };

    let user = store
        .create_memory(&low("User provided fact"), "user")
        .expect("user");
    store
        .update_memory(
            &user.id,
            &MemoryPatch {
                verification: Some(VerificationStatus::UserProvided),
                ..Default::default()
            },
            "user",
        )
        .expect("user provided");
    let verified = store
        .create_memory(&low("Verified fact"), "user")
        .expect("verified");
    store
        .update_memory(
            &verified.id,
            &MemoryPatch {
                verification: Some(VerificationStatus::Verified),
                ..Default::default()
            },
            "user",
        )
        .expect("verified");
    let mut protected_new = low("Protected metadata fact");
    protected_new.metadata = json!({ "protected": true });
    let protected = store
        .create_memory(&protected_new, "agent")
        .expect("protected");
    let mut tagged_new = low("Tagged protected fact");
    tagged_new.tags = vec!["pinned".to_string()];
    let tagged = store.create_memory(&tagged_new, "agent").expect("tagged");
    let plain = store
        .create_memory(&low("Plain agent note"), "agent")
        .expect("plain");
    drop(store);

    // Backdate every memory so the 90-day rule applies.
    {
        let conn = rusqlite::Connection::open(&path).expect("raw connection");
        conn.execute(
            "UPDATE memories SET updated_at = '2000-01-01T00:00:00.000Z'",
            [],
        )
        .expect("backdate");
    }
    let mut store = Store::open(&path).expect("reopen");
    let task = store
        .create_maintenance_task(&NewMaintenanceTask::new(
            MaintenanceKind::ArchiveRecommendations,
            "user",
        ))
        .expect("task");
    let report = store
        .run_maintenance_task(&task.id, "worker", &HashingEmbedder::default())
        .expect("run");
    assert_eq!(report.status, MaintenanceStatus::Completed);
    assert!(
        report.result["counters"]["skipped_protected"]
            .as_i64()
            .unwrap()
            >= 2
    );

    let proposals = store
        .list_memory_proposals(None, None, 20)
        .expect("proposals");
    let targets: BTreeSet<&str> = proposals
        .iter()
        .filter_map(|proposal| proposal.target_memory_id.as_deref())
        .collect();
    for skipped in [&user.id, &verified.id, &protected.id, &tagged.id] {
        assert!(
            !targets.contains(skipped.as_str()),
            "archive recommendation targeted protected memory {skipped}"
        );
    }
    assert!(targets.contains(plain.id.as_str()));
}

// ------------------------------------------------------------- Thai and English

#[test]
fn thai_and_english_content_observes_retrieves_and_normalizes() {
    assert_eq!(
        classify_candidate("ขั้นตอนการติดตั้ง: รันคำสั่ง cargo build", None).layer,
        MemoryLayer::Procedural
    );
    assert_eq!(
        classify_candidate("วันนี้เราตัดสินใจใช้ SQLite", None).layer,
        MemoryLayer::Episodic
    );
    assert_eq!(
        classify_candidate("ตอนนี้กำลังรอผลทดสอบ", None).layer,
        MemoryLayer::Working
    );
    assert_eq!(
        classify_candidate("ความจริงคือ vault เก็บข้อมูลในเครื่อง", None).layer,
        MemoryLayer::Semantic
    );

    let mut store = store();
    let embedder = HashingEmbedder::default();
    let thai = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "ความจำระยะยาวช่วยให้เอเจนต์จำบริบทได้"),
            "user",
        )
        .expect("thai memory");
    store.reindex(&embedder).expect("reindex");
    let result = cognitive_retrieve(
        &mut store,
        &CognitiveRetrievalRequest::for_text("ความจำระยะยาว").with_limit(5),
        &embedder,
    )
    .expect("retrieve");
    assert!(result.hits.iter().any(|hit| hit.hit.memory.id == thai.id));
    assert!(!result.lexical_fallback);

    let observed = observe(
        &mut store,
        &ObserveRequest::new(
            agent(),
            "ขั้นตอนการติดตั้ง: รันคำสั่ง cargo build",
            CandidateSource::UserAssertion,
        ),
    )
    .expect("observe thai");
    assert_eq!(
        observed.candidates[0].classification.layer,
        MemoryLayer::Procedural
    );

    // Mixed scripts survive normalization unchanged apart from whitespace.
    let mixed = "  ความจำ  memory\tระบบ  ";
    assert_eq!(normalize_content(mixed), "ความจำ memory ระบบ");
    assert_eq!(content_key(mixed), content_key("ความจำ memory ระบบ"));
    assert!(normalize_content(mixed).contains("ความจำ"));
}

// ------------------------------------------------------------------ provenance

#[test]
fn provenance_proposal_attaches_source_and_revert_keeps_archive() {
    let mut store = store();
    let document = store
        .add_document(
            &NewDocument::new("release notes", "KHEMNORA 0.3.1 adds realtime memory"),
            "user",
        )
        .expect("document");
    let proposal = store
        .create_memory_proposal(
            &NewMemoryProposal::new(MemoryProposalKind::Encode, "encode from document", "agent")
                .with_payload(json!({
                    "memory": NewMemory::new(MemoryKind::Semantic, "KHEMNORA 0.3.1 adds realtime memory"),
                    "document_id": document.id,
                    "quote": "KHEMNORA 0.3.1 adds realtime memory",
                })),
        )
        .expect("proposal");
    store
        .review_memory_proposal(&proposal.id, true, "user")
        .expect("approve");
    store
        .apply_memory_proposal(&proposal.id, "agent")
        .expect("apply");
    let history = store
        .memory_proposal_history(&proposal.id)
        .expect("history");
    let created: Memory =
        serde_json::from_value(history[0].after.clone().expect("after")["memory"].clone())
            .expect("memory");
    let sources = store.memory_sources(&created.id).expect("sources");
    assert_eq!(sources.len(), 1);
    assert_eq!(
        sources[0].document_id.as_deref(),
        Some(document.id.as_str())
    );
    assert_eq!(
        sources[0].quote.as_deref(),
        Some("KHEMNORA 0.3.1 adds realtime memory")
    );

    store
        .revert_memory_proposal(&proposal.id, "user")
        .expect("revert");
    let archived = store.get_memory(&created.id).expect("get").expect("memory");
    assert!(archived.archived_at.is_some());
    assert_eq!(store.memory_sources(&created.id).expect("sources").len(), 1);
    let history = store
        .memory_proposal_history(&proposal.id)
        .expect("history");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].action, "apply");
    assert_eq!(history[1].action, "revert");
}

// ---------------------------------------------------------------- performance

#[test]
fn performance_smoke_at_fifteen_hundred_memories() {
    let started = Instant::now();
    let mut store = store();
    let insert = Instant::now();
    for index in 0..1_500 {
        let content = if index % 150 == 0 {
            format!("Shared vault performance note {index} about retrieval latency")
        } else {
            format!(
                "Unique memory {index} token{index} value{} detail{}",
                index * 7,
                index * 13
            )
        };
        let kind = if index % 100 == 0 {
            MemoryKind::Episodic
        } else {
            MemoryKind::Semantic
        };
        store
            .create_memory(&NewMemory::new(kind, content), "test")
            .expect("memory");
    }
    eprintln!("insert 1500 memories: {:?}", insert.elapsed());

    let embedder = HashingEmbedder::default();
    let index_time = Instant::now();
    store.reindex(&embedder).expect("reindex");
    eprintln!("reindex 1500 memories: {:?}", index_time.elapsed());

    let package_time = Instant::now();
    let package = assemble_context_package(
        &mut store,
        &ContextPackageRequest::new("local vault performance").with_budget(1_000),
        &embedder,
    )
    .expect("package");
    eprintln!(
        "context package: {:?} ({} items)",
        package_time.elapsed(),
        package.items.len()
    );
    assert!(package.tokens_used <= package.token_budget);

    let decision_time = Instant::now();
    let candidate = MemoryCandidate::new(
        "Shared vault performance note 0 about retrieval latency",
        CandidateSource::AgentObservation,
    );
    let classification = classify_candidate(&candidate.content, None);
    let attention = attention_score(&candidate, &AttentionContext::default());
    let related = store
        .list_memories(&MemoryFilter {
            limit: 3,
            ..MemoryFilter::default()
        })
        .expect("related");
    for _ in 0..100 {
        let plan = decide_memory(
            &store,
            &candidate,
            &classification,
            &attention,
            None,
            &[],
            &related,
            &MemoryScoreWeights::default(),
            &ScoreContext::default(),
        )
        .expect("decision");
        assert!(!plan.reasons.is_empty());
    }
    eprintln!("100 decision scans: {:?}", decision_time.elapsed());

    let maintenance_time = Instant::now();
    let task = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::GraphAssociations, "test")
                .with_batch_size(100)
                .with_max_batches(20),
        )
        .expect("task");
    let report = store
        .run_maintenance_task(&task.id, "worker", &embedder)
        .expect("maintenance");
    eprintln!(
        "graph maintenance: {:?} ({} processed)",
        maintenance_time.elapsed(),
        report.processed
    );
    assert_eq!(report.status, MaintenanceStatus::Completed);

    let total = started.elapsed();
    eprintln!("total realtime performance smoke: {total:?}");
    assert!(
        total < Duration::from_secs(300),
        "performance smoke exceeded a generous ceiling: {total:?}"
    );
}

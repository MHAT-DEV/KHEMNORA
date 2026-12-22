//! End-to-end self-learning behaviour over the public API.
//!
//! Deterministic: hashing embeddings, an in-memory vault, no sleeps and no
//! network. The tests prove bounded updates, reversibility, project isolation
//! and the new maintenance kinds without asserting a benchmark gain.

use khemnora_core::cognitive::{
    cognitive_retrieve, CognitiveRetrievalRequest, LearningSignal, MaintenanceKind,
    NewMaintenanceTask, TaskFeedbackInput,
};
use khemnora_core::{
    HashingEmbedder, MaintenanceStatus, MemoryKind, NewMemory, Store, VerificationStatus,
};
use tempfile::TempDir;

fn store() -> (TempDir, Store) {
    let dir = TempDir::new().expect("tempdir");
    let mut store = Store::open(&dir.path().join("vault").join("khemnora.db")).expect("open");
    store.migrate().expect("migrate");
    (dir, store)
}

fn memory(store: &mut Store, content: &str) -> String {
    store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "user")
        .expect("memory")
        .id
}

fn retrieve(
    store: &mut Store,
    query: &str,
    project: &str,
) -> khemnora_core::CognitiveRetrievalResult {
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");
    let request = CognitiveRetrievalRequest::for_text(query)
        .in_project(project)
        .with_limit(10);
    cognitive_retrieve(store, &request, &embedder).expect("retrieve")
}

#[test]
fn repeated_retrieval_never_moves_weights_but_labels_do() {
    let (_dir, mut store) = store();
    let useful = memory(&mut store, "Rust ownership prevents data races");
    let noisy = memory(
        &mut store,
        "Rust ownership prevents data races in the embedded runtime",
    );
    for _ in 0..12 {
        let result = retrieve(&mut store, "rust ownership data races", "p1");
        assert_eq!(result.context_key, "project:p1");
    }
    let untouched = store.learned_retrieval_weights("project:p1").unwrap();
    assert_eq!(untouched.samples, 0);
    assert!(untouched
        .multipliers
        .values()
        .all(|value| (*value - 1.0).abs() < 1e-9));

    let mut feedback = TaskFeedbackInput::new("explain rust ownership");
    feedback.project_id = Some("p1".to_string());
    feedback.agent_id = Some("agent-a".to_string());
    feedback.useful_memory_ids = vec![useful.clone()];
    feedback.irrelevant_memory_ids = vec![noisy.clone()];
    let outcome = store
        .record_task_feedback(&feedback, true, "agent-a")
        .expect("feedback");
    assert!(outcome.feedback.learning_applied);
    assert_eq!(
        outcome.feedback.learning_context_key.as_deref(),
        Some("project:p1")
    );
    assert_eq!(outcome.learning.len(), 2);
    let learned = store.learned_retrieval_weights("project:p1").unwrap();
    assert_eq!(learned.samples, 2);
    assert_eq!(learned.positive_samples, 1);
    assert_eq!(learned.negative_samples, 1);

    let useful_utility = store.memory_utility_estimate(&useful).unwrap().unwrap();
    let noisy_utility = store.memory_utility_estimate(&noisy).unwrap().unwrap();
    assert!(useful_utility.long_term > noisy_utility.long_term);
    // Utility is not verification.
    assert_eq!(
        store.get_memory(&useful).unwrap().unwrap().verification,
        VerificationStatus::Unverified
    );

    // Revert newest first, then the older snapshot, and get neutral weights.
    for entry in outcome.learning.iter().rev() {
        if let Some(history_id) = entry.learning.history_id {
            store.revert_retrieval_learning(history_id, "user").unwrap();
        }
    }
    let restored = store.learned_retrieval_weights("project:p1").unwrap();
    assert!(restored
        .multipliers
        .values()
        .all(|value| (*value - 1.0).abs() < 1e-9));
}

#[test]
fn project_contexts_learn_separately_and_disable_is_honoured() {
    let (_dir, mut store) = store();
    let useful = memory(&mut store, "Project Alpha keeps the local vault");
    let noisy = memory(&mut store, "Project Alpha moved notes to a hosted service");
    retrieve(&mut store, "project alpha decision local vault", "alpha");
    retrieve(&mut store, "project alpha decision local vault", "beta");
    store
        .record_learning_label(&useful, LearningSignal::Useful, "project:alpha", "agent")
        .unwrap();
    store
        .record_learning_label(&noisy, LearningSignal::Irrelevant, "project:alpha", "agent")
        .unwrap();
    assert_eq!(
        store
            .learned_retrieval_weights("project:beta")
            .unwrap()
            .samples,
        0
    );
    store.set_adaptive_retrieval_enabled(false, "user").unwrap();
    let outcome = store
        .record_learning_label(&useful, LearningSignal::Useful, "project:alpha", "agent")
        .unwrap();
    assert!(!outcome.learning.applied);
    assert!(outcome.learning.reason.contains("disabled"));
}

#[test]
fn learning_and_evolution_run_as_bounded_maintenance() {
    let (_dir, mut store) = store();
    memory(&mut store, "Run the migration then verify the schema");
    memory(
        &mut store,
        "Run the migration then verify the schema carefully",
    );
    memory(
        &mut store,
        "Rust ownership prevents data races without a garbage collector",
    );
    let embedder = HashingEmbedder::default();

    let evolution = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::MemoryEvolution, "user")
                .with_batch_size(50)
                .with_max_batches(1),
        )
        .unwrap();
    let report = store
        .run_maintenance_task(&evolution.id, "worker", &embedder)
        .unwrap();
    assert_eq!(report.status, MaintenanceStatus::Completed);
    assert!(report.result["counters"]["findings"].as_i64().unwrap() >= 1);

    let learning = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::RetrievalLearning, "user")
                .with_max_batches(1),
        )
        .unwrap();
    let report = store
        .run_maintenance_task(&learning.id, "worker", &embedder)
        .unwrap();
    assert_eq!(report.status, MaintenanceStatus::Completed);

    let utility = store
        .create_maintenance_task(
            &NewMaintenanceTask::new(MaintenanceKind::UtilityRecalculation, "user")
                .with_batch_size(10)
                .with_max_batches(2),
        )
        .unwrap();
    let report = store
        .run_maintenance_task(&utility.id, "worker", &embedder)
        .unwrap();
    assert_eq!(report.status, MaintenanceStatus::Completed);
    assert!(
        report.result["counters"]["memories_recalculated"]
            .as_i64()
            .unwrap()
            >= 1
    );

    // Evolution prepared reviewable proposals, never direct changes.
    let runs = store.list_memory_evolution_runs(10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].status,
        khemnora_core::cognitive::EvolutionStatus::Completed
    );
}

#[test]
fn oversized_feedback_is_rejected_instead_of_queued() {
    let (_dir, mut store) = store();
    let mut feedback = TaskFeedbackInput::new("too many targets");
    feedback.useful_memory_ids = (0..65).map(|index| format!("memory-{index}")).collect();
    let error = store
        .record_task_feedback(&feedback, false, "agent")
        .unwrap_err();
    assert!(error.to_string().contains("64"), "{error}");
}

#[test]
fn v10_vault_migrates_with_a_verified_snapshot_and_keeps_data() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut store = Store::open(&path).expect("open");
    store.migrate().expect("migrate");
    let memory = store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "written before v11"),
            "user",
        )
        .unwrap();
    let audit = store.audit_head().unwrap();
    // Downgrade this disposable vault to the exact v10 shape.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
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
             ALTER TABLE task_feedback DROP COLUMN learning_applied;
             ALTER TABLE task_feedback DROP COLUMN learning_context_key;
             DELETE FROM cognitive_settings WHERE key = 'adaptive_retrieval';
             DROP TABLE memory_quality_decisions;
             DROP TABLE notifications;
             DELETE FROM schema_migrations WHERE version IN (11, 12, 13);",
        )
        .unwrap();
    }
    let mut reopened = Store::open(&path).expect("reopen");
    assert_eq!(reopened.schema_version().unwrap(), 10);
    let status = reopened.migration_status().unwrap();
    assert_eq!(status.pending.len(), 3);
    assert!(!status.up_to_date());
    let outcome = reopened.migrate().expect("migrate v10 -> v11");
    assert_eq!(outcome.applied, vec![11, 12, 13]);
    assert_eq!(
        outcome.current_version,
        khemnora_core::migrations::latest_version()
    );
    assert!(reopened.migration_status().unwrap().up_to_date());
    assert_eq!(
        reopened.get_memory(&memory.id).unwrap().unwrap().content,
        "written before v11"
    );
    assert_eq!(reopened.audit_head().unwrap(), audit);
    assert_eq!(reopened.quick_check().unwrap(), "ok");
    let snapshot = path.with_file_name("khemnora.db.pre-migrate-v10.bak");
    assert!(snapshot.is_file(), "pre-migration snapshot missing");
    reopened
        .verify_backup(&snapshot)
        .expect("snapshot verifies");
}

#[test]
fn a_reopened_v032_vault_keeps_learning_history_and_settings() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let memory_id;
    {
        let mut store = Store::open(&path).expect("open");
        store.migrate().expect("migrate");
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "learned fact"),
                "user",
            )
            .unwrap();
        memory_id = memory.id.clone();
        let now = khemnora_core::now_rfc3339();
        store
            .record_retrieval_features(
                "global",
                &memory_id,
                &khemnora_core::cognitive::RetrievalFeatureVector::default(),
                &[],
                &now,
            )
            .unwrap();
        store
            .record_learning_label(&memory_id, LearningSignal::Useful, "global", "agent")
            .unwrap();
        store.set_adaptive_retrieval_enabled(false, "user").unwrap();
    }
    let mut reopened = Store::open(&path).expect("reopen");
    reopened.migrate().expect("idempotent migrate");
    assert!(!reopened.adaptive_retrieval_settings().unwrap().enabled);
    let weights = reopened.learned_retrieval_weights("global").unwrap();
    assert_eq!(weights.samples, 1);
    assert!(!reopened
        .retrieval_learning_history(Some("global"), 10)
        .unwrap()
        .is_empty());
    assert!(!reopened
        .memory_utility_history(Some(&memory_id), 10)
        .unwrap()
        .is_empty());
}

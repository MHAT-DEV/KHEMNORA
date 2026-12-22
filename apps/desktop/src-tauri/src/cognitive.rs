//! Cognitive memory commands for the desktop UI.
//!
//! Thin wrappers over the cognitive API of the shared core: working memory,
//! reviewable proposals, autonomy policy, reflection, observation, feedback,
//! memory inspection, memory activity, maintenance, context packages,
//! protection limits and score weights. All state lives in the one open vault,
//! so every command takes [`AppState`] and locks it once through
//! [`AppState::with_vault`].

use std::str::FromStr;
use std::sync::{Mutex, OnceLock};

use khemnora_core::cognitive::{
    assemble_context_package, inspect_memory_cognition, observe, reflect,
    AdaptiveRetrievalSettings, AutonomyLevel, AutonomyPolicy, AutonomyPolicyInput, CandidateSource,
    CognitiveInspection, CognitiveOverview, CognitiveProposalStatus, ContextPackage,
    ContextPackageRequest, EvolutionFinding, EvolutionRequest, FeedbackOutcome,
    LearnedRetrievalWeights, LimitScope, LimitScopeKind, MaintenanceKind, MaintenanceRunReport,
    MaintenanceStatus, MaintenanceTask, MemoryEvolutionRun, MemoryIntelligenceReport, MemoryLayer,
    MemoryLimits, MemoryLimitsInput, MemoryOperation, MemoryProposal, MemoryProposalHistoryEntry,
    MemoryProposalKind, MemoryScoreWeights, MemoryUtilityHistoryEntry, NewMaintenanceTask,
    NewMemoryDecision, NewWorkingItem, NewWorkingSession, ObserveOutcome, ObserveRequest,
    PolicyScope, PolicyScopeKind, ReflectionReport, RetrievalLearningHistoryEntry, TaskFeedback,
    TaskFeedbackInput, WorkingContext, WorkingItem, WorkingItemRole, WorkingSession,
    WorkingSessionStatus, MAX_COGNITIVE_PAGE, MAX_WORKING_ITEMS,
};
use khemnora_core::{
    AgentIdentity, ComponentReport, Embedder, EmbeddingPlan, HeuristicTokenizer, KhemnoraError,
    LoadedEmbedder, MigrationStatus, Store,
};
use serde::Deserialize;
use tauri::State;

use crate::vault::{AppState, VaultState, DESKTOP_ACTOR};

/// Identity recorded for cognitive work started in the desktop UI.
fn desktop_agent() -> AgentIdentity {
    AgentIdentity::with_id("desktop", "desktop")
}

fn parse_optional<T>(raw: Option<&str>) -> Result<Option<T>, String>
where
    T: FromStr<Err = KhemnoraError>,
{
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => value
            .parse::<T>()
            .map(Some)
            .map_err(|error| error.to_string()),
        None => Ok(None),
    }
}

fn parse_list<T>(values: &[String]) -> Result<Vec<T>, String>
where
    T: FromStr<Err = KhemnoraError>,
{
    values
        .iter()
        .map(|value| value.parse::<T>().map_err(|error| error.to_string()))
        .collect()
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Process-wide cache of the loaded embedding provider.
///
/// The vault caches its embedder for ordinary commands, but that runtime is
/// private to `vault.rs`. Cognitive commands resolve the same plan and keep
/// the loaded model here so a context package or maintenance run does not
/// reload an 80 MB GGUF file on every click. The key changes when the
/// configured model changes, so a re-configured vault reloads once.
static EMBEDDER_CACHE: OnceLock<Mutex<Option<(String, LoadedEmbedder)>>> = OnceLock::new();

fn with_vault_embedder<T>(
    vault: &mut VaultState,
    f: impl FnOnce(&mut Store, &dyn Embedder) -> khemnora_core::Result<T>,
) -> khemnora_core::Result<T> {
    let plan = EmbeddingPlan::resolve(&vault.config);
    let key = format!(
        "{}|{}|{:?}",
        plan.provider.as_str(),
        plan.model,
        plan.model_path
    );
    let cache = EMBEDDER_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard
        .as_ref()
        .map(|(cached, _)| cached != &key)
        .unwrap_or(true)
    {
        *guard = Some((key, plan.load()));
    }
    let (_, loaded) = guard.as_ref().expect("embedder cache was just filled");
    f(&mut vault.store, loaded.as_ref())
}

// ---------------------------------------------------------------- overview

#[tauri::command]
pub fn cognitive_overview(state: State<'_, AppState>) -> Result<CognitiveOverview, String> {
    state.with_vault(|vault| vault.store.cognitive_overview())
}

// ---------------------------------------------------------- working memory

#[tauri::command]
pub fn working_sessions(
    state: State<'_, AppState>,
    include_closed: bool,
) -> Result<Vec<WorkingSession>, String> {
    state.with_vault(|vault| {
        let status = if include_closed {
            None
        } else {
            Some(WorkingSessionStatus::Active)
        };
        vault
            .store
            .list_working_sessions(status, MAX_COGNITIVE_PAGE)
    })
}

#[tauri::command]
pub fn working_session_create(
    state: State<'_, AppState>,
    goal: String,
    project_id: Option<String>,
    ttl_minutes: Option<i64>,
) -> Result<WorkingSession, String> {
    let goal = goal.trim().to_string();
    if goal.is_empty() {
        return Err("working session goal cannot be empty".to_string());
    }
    state.with_vault(|vault| {
        let mut new = NewWorkingSession::new("desktop").with_goal(&goal);
        if let Some(project) = non_empty(project_id.as_deref()) {
            new = new.with_project(project);
        }
        if let Some(ttl) = ttl_minutes {
            new = new.with_ttl_minutes(ttl);
        }
        let session = vault.store.create_working_session(&new)?;
        // The goal is the highest-priority context item, so assembly sees it
        // even before anything else is added to the session.
        vault.store.add_working_item(
            &session.id,
            &NewWorkingItem::new(WorkingItemRole::Goal, &goal)
                .pinned(true)
                .with_importance(1.0),
        )?;
        Ok(session)
    })
}

#[tauri::command]
pub fn working_session_close(
    state: State<'_, AppState>,
    id: String,
) -> Result<WorkingSession, String> {
    state.with_vault(|vault| vault.store.close_working_session(&id))
}

#[tauri::command]
pub fn working_items(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<WorkingItem>, String> {
    state.with_vault(|vault| {
        vault
            .store
            .list_working_items(&session_id, false, MAX_WORKING_ITEMS)
    })
}

#[tauri::command]
pub fn working_context(
    state: State<'_, AppState>,
    session_id: String,
    budget: usize,
) -> Result<WorkingContext, String> {
    state.with_vault(|vault| {
        vault
            .store
            .assemble_working_context(&session_id, budget, &HeuristicTokenizer)
    })
}

// --------------------------------------------------------------- proposals

#[tauri::command]
pub fn memory_proposals(
    state: State<'_, AppState>,
    status: Option<String>,
    kind: Option<String>,
    limit: usize,
) -> Result<Vec<MemoryProposal>, String> {
    let status = parse_optional::<CognitiveProposalStatus>(status.as_deref())?;
    let kind = parse_optional::<MemoryProposalKind>(kind.as_deref())?;
    state.with_vault(|vault| vault.store.list_memory_proposals(status, kind, limit))
}

#[tauri::command]
pub fn proposal_review(
    state: State<'_, AppState>,
    id: String,
    approve: bool,
) -> Result<MemoryProposal, String> {
    state.with_vault(|vault| {
        vault
            .store
            .review_memory_proposal(&id, approve, DESKTOP_ACTOR)
    })
}

#[tauri::command]
pub fn proposal_apply(state: State<'_, AppState>, id: String) -> Result<MemoryProposal, String> {
    state.with_vault(|vault| vault.store.apply_memory_proposal(&id, DESKTOP_ACTOR))
}

#[tauri::command]
pub fn proposal_revert(state: State<'_, AppState>, id: String) -> Result<MemoryProposal, String> {
    state.with_vault(|vault| vault.store.revert_memory_proposal(&id, DESKTOP_ACTOR))
}

#[tauri::command]
pub fn proposal_history(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<MemoryProposalHistoryEntry>, String> {
    state.with_vault(|vault| vault.store.memory_proposal_history(&id))
}

// ---------------------------------------------------------------- autonomy

#[tauri::command]
pub fn autonomy_policies(state: State<'_, AppState>) -> Result<Vec<AutonomyPolicy>, String> {
    state.with_vault(|vault| vault.store.list_autonomy_policies(MAX_COGNITIVE_PAGE))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn autonomy_policy_set(
    state: State<'_, AppState>,
    scope_kind: String,
    scope_id: Option<String>,
    autonomy: String,
    allow_operations: Vec<String>,
    allow_kinds: Vec<String>,
    require_approval: Vec<String>,
    max_importance: Option<f64>,
    allow_sensitive: bool,
) -> Result<AutonomyPolicy, String> {
    let kind = PolicyScopeKind::from_str(scope_kind.trim()).map_err(|error| error.to_string())?;
    let id = scope_id.unwrap_or_default().trim().to_string();
    let scope = match kind {
        PolicyScopeKind::Global => PolicyScope::global(),
        PolicyScopeKind::Agent => PolicyScope::agent(id),
        PolicyScopeKind::Project => PolicyScope::project(id),
        PolicyScopeKind::Memory => PolicyScope::memory(id),
    };
    let autonomy = AutonomyLevel::from_str(autonomy.trim()).map_err(|error| error.to_string())?;
    let operations = parse_list::<MemoryOperation>(&allow_operations)?;
    let kinds = parse_list::<MemoryLayer>(&allow_kinds)?;
    let approvals = parse_list::<MemoryOperation>(&require_approval)?;
    let mut input = AutonomyPolicyInput::new(scope, autonomy)
        .allowing(operations)
        .for_kinds(kinds)
        .requiring_approval(approvals);
    if let Some(max) = max_importance {
        input = input.with_max_importance(max);
    }
    input.allow_sensitive = allow_sensitive;
    state.with_vault(|vault| vault.store.set_autonomy_policy(&input))
}

// -------------------------------------------------------------- reflection

#[tauri::command]
pub fn cognitive_reflect(
    state: State<'_, AppState>,
    scope: String,
    propose: bool,
) -> Result<ReflectionReport, String> {
    let scope = scope.trim().to_string();
    if scope.is_empty() {
        return Err("reflection scope cannot be empty".to_string());
    }
    state.with_vault(|vault| reflect(&mut vault.store, &scope, propose, DESKTOP_ACTOR))
}

// ------------------------------------------------------------- observation

#[tauri::command]
pub fn cognitive_observe(
    state: State<'_, AppState>,
    content: String,
    source: String,
    layer: Option<String>,
    session_id: Option<String>,
    project_id: Option<String>,
) -> Result<ObserveOutcome, String> {
    let source = CandidateSource::from_str(&source).map_err(|error| error.to_string())?;
    let layer = parse_optional::<MemoryLayer>(layer.as_deref())?;
    let content = content.trim().to_string();
    if content.is_empty() {
        return Err("observation content cannot be empty".to_string());
    }
    state.with_vault(|vault| {
        let mut request = ObserveRequest::new(desktop_agent(), &content, source);
        if let Some(layer) = layer {
            request = request.with_layer(layer);
        }
        if let Some(session) = non_empty(session_id.as_deref()) {
            request = request.with_session(session);
        }
        if let Some(project) = non_empty(project_id.as_deref()) {
            request = request.with_project(project);
        }
        observe(&mut vault.store, &request)
    })
}

// ------------------------------------------------- feedback and inspection

#[tauri::command]
pub fn memory_feedback(
    state: State<'_, AppState>,
    id: String,
    positive: bool,
) -> Result<f64, String> {
    state.with_vault(|vault| {
        vault
            .store
            .record_memory_feedback(&id, positive, DESKTOP_ACTOR)
    })
}

#[tauri::command]
pub fn memory_inspect(
    state: State<'_, AppState>,
    id: String,
) -> Result<CognitiveInspection, String> {
    state.with_vault(|vault| inspect_memory_cognition(&vault.store, &id))
}

// ---------------------------------------------------------- memory activity

#[tauri::command]
pub fn cognitive_decisions(
    state: State<'_, AppState>,
    agent_id: Option<String>,
    limit: usize,
) -> Result<Vec<NewMemoryDecision>, String> {
    state.with_vault(|vault| {
        vault
            .store
            .list_memory_decisions(non_empty(agent_id.as_deref()), limit)
    })
}

// ------------------------------------------------------------ score weights

#[tauri::command]
pub fn cognitive_score_weights(state: State<'_, AppState>) -> Result<MemoryScoreWeights, String> {
    state.with_vault(|vault| vault.store.memory_score_weights())
}

#[tauri::command]
pub fn cognitive_score_weights_set(
    state: State<'_, AppState>,
    weights: MemoryScoreWeights,
) -> Result<MemoryScoreWeights, String> {
    state.with_vault(|vault| {
        vault
            .store
            .set_memory_score_weights(&weights, DESKTOP_ACTOR)?;
        vault.store.memory_score_weights()
    })
}

// ---------------------------------------------------------------- protection

/// `LimitSetArgs` from `types.ts`; mapped onto [`MemoryLimitsInput`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LimitSetArgs {
    pub scope_kind: String,
    pub scope_id: Option<String>,
    pub max_creations_per_hour: Option<i64>,
    pub max_proposals_per_hour: Option<i64>,
    pub max_open_working_sessions: Option<i64>,
    pub max_reflection_proposals: Option<i64>,
    pub max_events_per_run: Option<i64>,
    pub max_auto_importance: Option<f64>,
    pub protected_kinds: Vec<String>,
}

fn limit_scope(scope_kind: &str, scope_id: Option<&str>) -> Result<LimitScope, String> {
    let kind = LimitScopeKind::from_str(scope_kind.trim()).map_err(|error| error.to_string())?;
    let id = match kind {
        LimitScopeKind::Global => String::new(),
        _ => scope_id.unwrap_or_default().trim().to_string(),
    };
    Ok(LimitScope { kind, id })
}

#[tauri::command]
pub fn cognitive_limits(state: State<'_, AppState>) -> Result<Vec<MemoryLimits>, String> {
    state.with_vault(|vault| vault.store.list_memory_limits(MAX_COGNITIVE_PAGE))
}

#[tauri::command]
pub fn cognitive_limit_set(
    state: State<'_, AppState>,
    input: LimitSetArgs,
) -> Result<MemoryLimits, String> {
    let scope = limit_scope(&input.scope_kind, input.scope_id.as_deref())?;
    let protected_kinds = parse_list::<MemoryLayer>(&input.protected_kinds)?;
    let mut limits = MemoryLimitsInput::new(scope);
    limits.max_creations_per_hour = input.max_creations_per_hour;
    limits.max_proposals_per_hour = input.max_proposals_per_hour;
    limits.max_open_working_sessions = input.max_open_working_sessions;
    limits.max_reflection_proposals = input.max_reflection_proposals;
    limits.max_events_per_run = input.max_events_per_run;
    limits.max_auto_importance = input.max_auto_importance;
    limits.protected_kinds = protected_kinds;
    state.with_vault(|vault| vault.store.set_memory_limits(&limits))
}

#[tauri::command]
pub fn cognitive_limit_delete(
    state: State<'_, AppState>,
    scope_kind: String,
    scope_id: Option<String>,
) -> Result<bool, String> {
    let scope = limit_scope(&scope_kind, scope_id.as_deref())?;
    state.with_vault(|vault| vault.store.delete_memory_limits(&scope))
}

// ------------------------------------------------------------------ feedback

/// `FeedbackRecordArgs` from `types.ts`; mapped onto [`TaskFeedbackInput`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FeedbackRecordArgs {
    pub task: String,
    pub agent_id: Option<String>,
    pub project_id: Option<String>,
    pub useful_memory_ids: Vec<String>,
    pub irrelevant_memory_ids: Vec<String>,
    pub missing_information: Vec<String>,
    pub outdated_memory_ids: Vec<String>,
    pub corrected_memory_ids: Vec<String>,
    pub expanded_memory_ids: Vec<String>,
    pub successful_procedure_ids: Vec<String>,
    pub failed_procedure_ids: Vec<String>,
    pub new_knowledge: Vec<String>,
    pub self_evaluation: Option<String>,
    pub session_id: Option<String>,
    pub task_outcome: Option<String>,
    /// Apply the utility adjustments now (default true) so they can be reverted.
    pub apply: Option<bool>,
}

#[tauri::command]
pub fn cognitive_feedback_record(
    state: State<'_, AppState>,
    input: FeedbackRecordArgs,
) -> Result<FeedbackOutcome, String> {
    let mut feedback = TaskFeedbackInput::new(input.task.trim());
    feedback.agent_id = non_empty(input.agent_id.as_deref()).map(str::to_string);
    feedback.project_id = non_empty(input.project_id.as_deref()).map(str::to_string);
    feedback.useful_memory_ids = input.useful_memory_ids;
    feedback.irrelevant_memory_ids = input.irrelevant_memory_ids;
    feedback.missing_information = input.missing_information;
    feedback.outdated_memory_ids = input.outdated_memory_ids;
    feedback.corrected_memory_ids = input.corrected_memory_ids;
    feedback.expanded_memory_ids = input.expanded_memory_ids;
    feedback.successful_procedure_ids = input.successful_procedure_ids;
    feedback.failed_procedure_ids = input.failed_procedure_ids;
    feedback.new_knowledge = input.new_knowledge;
    feedback.self_evaluation = non_empty(input.self_evaluation.as_deref()).map(str::to_string);
    feedback.session_id = non_empty(input.session_id.as_deref()).map(str::to_string);
    feedback.task_outcome = parse_optional(input.task_outcome.as_deref())?;
    let apply = input.apply.unwrap_or(true);
    state.with_vault(|vault| {
        vault
            .store
            .record_task_feedback(&feedback, apply, DESKTOP_ACTOR)
    })
}

#[tauri::command]
pub fn cognitive_feedback_list(
    state: State<'_, AppState>,
    agent_id: Option<String>,
    limit: usize,
) -> Result<Vec<TaskFeedback>, String> {
    state.with_vault(|vault| {
        vault
            .store
            .list_task_feedback(non_empty(agent_id.as_deref()), limit)
    })
}

#[tauri::command]
pub fn cognitive_feedback_revert(state: State<'_, AppState>, id: String) -> Result<usize, String> {
    state.with_vault(|vault| vault.store.revert_task_feedback(&id, DESKTOP_ACTOR))
}

// --------------------------------------------------------------- maintenance

#[tauri::command]
pub fn cognitive_maintenance_create(
    state: State<'_, AppState>,
    kind: String,
    batch_size: usize,
    max_batches: usize,
    payload: Option<serde_json::Value>,
) -> Result<MaintenanceTask, String> {
    let kind = MaintenanceKind::from_str(kind.trim()).map_err(|error| error.to_string())?;
    let mut task = NewMaintenanceTask::new(kind, DESKTOP_ACTOR)
        .with_batch_size(batch_size)
        .with_max_batches(max_batches);
    if let Some(payload) = payload {
        task = task.with_payload(payload);
    }
    state.with_vault(|vault| vault.store.create_maintenance_task(&task))
}

#[tauri::command]
pub fn cognitive_maintenance_run(
    state: State<'_, AppState>,
    id: String,
) -> Result<MaintenanceRunReport, String> {
    state.with_vault(|vault| {
        with_vault_embedder(vault, |store, embedder| {
            store.run_maintenance_task(&id, DESKTOP_ACTOR, embedder)
        })
    })
}

#[tauri::command]
pub fn cognitive_maintenance_list(
    state: State<'_, AppState>,
    status: Option<String>,
    limit: usize,
) -> Result<Vec<MaintenanceTask>, String> {
    let status = parse_optional::<MaintenanceStatus>(status.as_deref())?;
    state.with_vault(|vault| vault.store.list_maintenance_tasks(status, limit))
}

#[tauri::command]
pub fn cognitive_maintenance_cancel(
    state: State<'_, AppState>,
    id: String,
) -> Result<MaintenanceTask, String> {
    state.with_vault(|vault| vault.store.request_maintenance_cancel(&id, DESKTOP_ACTOR))
}

// ---------------------------------------------------------- context package

/// `ContextPackageArgs` from `types.ts`; mapped onto
/// [`ContextPackageRequest`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPackageArgs {
    pub task: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub as_of: Option<String>,
    #[serde(default)]
    pub token_budget: Option<usize>,
    #[serde(default)]
    pub max_items: Option<usize>,
    #[serde(default)]
    pub layers: Vec<String>,
    #[serde(default)]
    pub include_episodes: Option<bool>,
    #[serde(default)]
    pub include_procedures: Option<bool>,
}

#[tauri::command]
pub fn cognitive_context_package(
    state: State<'_, AppState>,
    args: ContextPackageArgs,
) -> Result<ContextPackage, String> {
    let task = args.task.trim().to_string();
    if task.is_empty() {
        return Err("context package task cannot be empty".to_string());
    }
    let layers = parse_list::<MemoryLayer>(&args.layers)?;
    let mut request = ContextPackageRequest::new(task);
    request.session_id = non_empty(args.session_id.as_deref()).map(str::to_string);
    request.goal = non_empty(args.goal.as_deref()).map(str::to_string);
    request.as_of = non_empty(args.as_of.as_deref()).map(str::to_string);
    if let Some(budget) = args.token_budget {
        request.token_budget = budget;
    }
    if let Some(max_items) = args.max_items {
        request.max_items = max_items;
    }
    request.layers = layers;
    request.include_episodes = args.include_episodes.unwrap_or(true);
    request.include_procedures = args.include_procedures.unwrap_or(true);
    state.with_vault(|vault| {
        with_vault_embedder(vault, |store, embedder| {
            assemble_context_package(store, &request, embedder)
        })
    })
}

// ----------------------------------------------------- memory intelligence

#[tauri::command]
pub fn memory_intelligence(
    state: State<'_, AppState>,
    limit: usize,
) -> Result<MemoryIntelligenceReport, String> {
    state.with_vault(|vault| vault.store.memory_intelligence(limit))
}

#[tauri::command]
pub fn retrieval_learning_settings(
    state: State<'_, AppState>,
) -> Result<AdaptiveRetrievalSettings, String> {
    state.with_vault(|vault| vault.store.adaptive_retrieval_settings())
}

#[tauri::command]
pub fn retrieval_learning_set_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<AdaptiveRetrievalSettings, String> {
    state.with_vault(|vault| {
        vault
            .store
            .set_adaptive_retrieval_enabled(enabled, DESKTOP_ACTOR)?;
        vault.store.adaptive_retrieval_settings()
    })
}

#[tauri::command]
pub fn retrieval_learning_weights(
    state: State<'_, AppState>,
    context: Option<String>,
    limit: usize,
) -> Result<Vec<LearnedRetrievalWeights>, String> {
    state.with_vault(|vault| match non_empty(context.as_deref()) {
        Some(context) => Ok(vec![vault.store.learned_retrieval_weights(context)?]),
        None => vault.store.list_learned_retrieval_weights(limit),
    })
}

#[tauri::command]
pub fn retrieval_learning_history(
    state: State<'_, AppState>,
    context: Option<String>,
    limit: usize,
) -> Result<Vec<RetrievalLearningHistoryEntry>, String> {
    state.with_vault(|vault| {
        vault
            .store
            .retrieval_learning_history(non_empty(context.as_deref()), limit)
    })
}

#[tauri::command]
pub fn retrieval_learning_revert(
    state: State<'_, AppState>,
    history_id: i64,
) -> Result<LearnedRetrievalWeights, String> {
    state.with_vault(|vault| {
        vault
            .store
            .revert_retrieval_learning(history_id, DESKTOP_ACTOR)
    })
}

#[tauri::command]
pub fn retrieval_learning_reset(
    state: State<'_, AppState>,
    context: Option<String>,
) -> Result<usize, String> {
    state.with_vault(|vault| {
        vault
            .store
            .reset_retrieval_learning(non_empty(context.as_deref()), DESKTOP_ACTOR)
    })
}

#[tauri::command]
pub fn memory_utility_history(
    state: State<'_, AppState>,
    memory_id: Option<String>,
    limit: usize,
) -> Result<Vec<MemoryUtilityHistoryEntry>, String> {
    state.with_vault(|vault| {
        vault
            .store
            .memory_utility_history(non_empty(memory_id.as_deref()), limit)
    })
}

#[tauri::command]
pub fn memory_evolution_run(
    state: State<'_, AppState>,
    project_id: Option<String>,
    limit: usize,
    create_proposals: bool,
) -> Result<MemoryEvolutionRun, String> {
    let mut request = EvolutionRequest::new(DESKTOP_ACTOR).with_limit(limit);
    if let Some(project) = non_empty(project_id.as_deref()) {
        request = request.in_project(project);
    }
    if !create_proposals {
        request = request.without_proposals();
    }
    state.with_vault(|vault| vault.store.run_memory_evolution(&request))
}

#[tauri::command]
pub fn memory_evolution_list(
    state: State<'_, AppState>,
    limit: usize,
) -> Result<Vec<MemoryEvolutionRun>, String> {
    state.with_vault(|vault| vault.store.list_memory_evolution_runs(limit))
}

#[tauri::command]
pub fn memory_evolution_findings(
    state: State<'_, AppState>,
    limit: usize,
) -> Result<Vec<EvolutionFinding>, String> {
    state.with_vault(|vault| vault.store.recent_evolution_findings(limit))
}

// --------------------------------------------------------- runtime health

#[tauri::command]
pub fn runtime_components(
    state: State<'_, AppState>,
    refresh: bool,
) -> Result<ComponentReport, String> {
    state.with_vault(|vault| {
        khemnora_core::components::component_status(
            &mut vault.store,
            Some(&vault.config),
            None,
            refresh,
        )
    })
}

#[tauri::command]
pub fn migration_status(state: State<'_, AppState>) -> Result<MigrationStatus, String> {
    state.with_vault(|vault| vault.store.migration_status())
}

//! Cognitive manager: perceive, classify, attend, deduplicate, associate,
//! encode (or propose), and publish durable events.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::AgentIdentity;
use crate::db::Store;
use crate::entity_intelligence::EntityResolution;
use crate::error::{KhemnoraError, Result};
use crate::intelligence::{temporal_state, TemporalState};
use crate::knowledge::Claim;
use crate::models::{
    link_type, Entity, Memory, MemoryFilter, MemoryLink, MemoryPatch, MemorySource, NewDocument,
    NewMemory,
};
use crate::now_rfc3339;

use super::{
    attention_score, classify_candidate, decide_memory, decide_policy, detect_conflicts,
    encode_candidate, extract_candidates, extract_entities, memory_is_protected,
    memory_is_sensitive, AttentionContext, AttentionScore, AutonomyPolicy, CandidateSource,
    Classification, EncodePlan, LifecycleRecommendation, MemoryDecisionKind, MemoryEventKind,
    MemoryLayer, MemoryProposal, MemoryProposalKind, MemoryScoreBreakdown, NewMemoryDecision,
    NewMemoryProposal, NewWorkingItem, PolicyAction, PolicyDecision, ScoreContext, WorkingItemRole,
};

/// Upper bound on active memories used for association scoring in one
/// observation. Exact duplicate detection is a separate full-vault streaming
/// pass; beyond this window only associations are bounded.
const MAX_DEDUP_MEMORIES: usize = 5_000;
/// Maximum associations created per encoded memory.
const MAX_ASSOCIATIONS: usize = 3;

/// One perception request from an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObserveRequest {
    pub agent: AgentIdentity,
    pub project_id: Option<String>,
    pub session_id: Option<String>,
    pub content: String,
    pub source: CandidateSource,
    pub layer_hint: Option<MemoryLayer>,
    pub tags: Vec<String>,
    pub entity_names: Vec<String>,
    pub cue_anchors: Vec<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub metadata: Value,
    /// Raw source persisted before any derived memory work.
    pub document: Option<NewDocument>,
}

impl ObserveRequest {
    pub fn new(agent: AgentIdentity, content: impl Into<String>, source: CandidateSource) -> Self {
        Self {
            agent,
            project_id: None,
            session_id: None,
            content: content.into(),
            source,
            layer_hint: None,
            tags: Vec::new(),
            entity_names: Vec::new(),
            cue_anchors: Vec::new(),
            valid_from: None,
            valid_to: None,
            metadata: Value::Object(Default::default()),
            document: None,
        }
    }

    pub fn with_project(mut self, project: impl Into<String>) -> Self {
        self.project_id = Some(project.into());
        self
    }

    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session_id = Some(session.into());
        self
    }

    pub fn with_layer(mut self, layer: MemoryLayer) -> Self {
        self.layer_hint = Some(layer);
        self
    }

    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    pub fn with_entities(mut self, entities: Vec<String>) -> Self {
        self.entity_names = entities;
        self
    }

    pub fn with_validity(mut self, from: Option<String>, to: Option<String>) -> Self {
        self.valid_from = from;
        self.valid_to = to;
        self
    }

    pub fn with_document(mut self, document: NewDocument) -> Self {
        self.document = Some(document);
        self
    }
}

/// What the engine did with one candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedDecision {
    Created,
    Existing,
    Enriched,
    Associated,
    ConflictRecorded,
    Proposed,
    ObservedOnly,
    SkippedLowAttention,
    Blocked,
}

impl ObservedDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            ObservedDecision::Created => "created",
            ObservedDecision::Existing => "existing",
            ObservedDecision::Enriched => "enriched",
            ObservedDecision::Associated => "associated",
            ObservedDecision::ConflictRecorded => "conflict_recorded",
            ObservedDecision::Proposed => "proposed",
            ObservedDecision::ObservedOnly => "observed_only",
            ObservedDecision::SkippedLowAttention => "skipped_low_attention",
            ObservedDecision::Blocked => "blocked",
        }
    }
}

/// Full trace of one candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedCandidate {
    pub content: String,
    pub source: CandidateSource,
    pub classification: Classification,
    pub attention: AttentionScore,
    pub plan: EncodePlan,
    pub decision: ObservedDecision,
    /// Operational decision that produced this action.
    pub memory_decision: MemoryDecisionKind,
    pub lifecycle: LifecycleRecommendation,
    pub score: MemoryScoreBreakdown,
    /// Id of the persisted `memory_decisions` row.
    pub decision_record_id: String,
    pub policy: PolicyDecision,
    pub memory_id: Option<String>,
    pub proposal_id: Option<String>,
    pub working_item_id: Option<String>,
    pub event_ids: Vec<i64>,
    /// Plain-language notes, including any recoverable partial failure.
    pub explanation: Vec<String>,
}

/// Result of one observation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObserveOutcome {
    pub candidates: Vec<ObservedCandidate>,
    pub created: Vec<String>,
    pub existing: Vec<String>,
    pub proposals: Vec<String>,
    pub events: Vec<i64>,
    pub document_id: Option<String>,
    pub policy: AutonomyPolicy,
}

/// Inspection view of one memory across layers and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveInspection {
    pub memory: Memory,
    pub layer: MemoryLayer,
    pub temporal_state: TemporalState,
    pub usage: Option<BTreeMap<String, Value>>,
    pub entities: Vec<Entity>,
    pub links: Vec<MemoryLink>,
    pub sources: Vec<MemorySource>,
    pub claims: Vec<Claim>,
    pub revision_count: i64,
    pub working_references: i64,
    pub proposals: Vec<MemoryProposal>,
}

/// Compact cognitive state for dashboards and `status` commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CognitiveOverview {
    pub memories_by_layer: BTreeMap<MemoryLayer, i64>,
    pub working_sessions_active: i64,
    pub working_items_active: i64,
    pub proposals_proposed: i64,
    pub proposals_approved: i64,
    pub events_pending: i64,
    pub events_failed: i64,
    pub reflection_runs: i64,
    pub memories_with_usage: i64,
    pub decisions_total: i64,
    pub maintenance_pending: i64,
    pub maintenance_running: i64,
    pub feedback_entries: i64,
    pub memory_limits: i64,
    pub autonomy: AutonomyPolicy,
}

fn flags(metadata: &Value, tags: &[String]) -> (bool, bool) {
    let flag = |name: &str| {
        metadata.get(name).and_then(Value::as_bool).unwrap_or(false)
            || metadata
                .pointer(&format!("/cognitive/{name}"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
    };
    let tag_has = |names: &[&str]| {
        tags.iter().any(|tag| {
            let tag = tag.to_lowercase();
            names.iter().any(|name| tag == *name)
        })
    };
    let protected = flag("protected") || tag_has(&["protected", "user-protected"]);
    let sensitive =
        flag("sensitive") || tag_has(&["sensitive", "secret", "private", "confidential"]);
    (protected, sensitive)
}

fn merged_metadata(
    candidate_metadata: &Value,
    request: &ObserveRequest,
    classification: &Classification,
    attention: &AttentionScore,
    document_id: Option<&str>,
) -> Value {
    let mut metadata = candidate_metadata.clone();
    if !metadata.is_object() {
        metadata = json!({ "value": metadata });
    }
    let map = metadata.as_object_mut().expect("object inserted above");
    map.insert(
        "cognitive".to_string(),
        json!({
            "architecture": "khemnora-cognitive-v1",
            "layer": classification.layer.as_str(),
            "agent_id": request.agent.id,
            "agent_name": request.agent.name,
            "project_id": request.project_id,
            "session_id": request.session_id,
            "source": request.source.as_str(),
            "classification_confidence": classification.confidence,
            "attention_score": attention.score,
            "document_id": document_id,
        }),
    );
    metadata
}

fn build_new_memory(
    request: &ObserveRequest,
    plan: &EncodePlan,
    candidate_tags: &[String],
    document_id: Option<&str>,
) -> NewMemory {
    let mut new = NewMemory::new(plan.kind(), plan.normalized_content.clone());
    new.confidence = plan.confidence;
    new.verification = plan.verification;
    new.importance = plan.importance;
    new.valid_from = request.valid_from.clone();
    new.valid_to = request.valid_to.clone();
    new.cue_anchors = plan.cue_anchors.clone();
    let mut tags: BTreeSet<String> = plan.tags.iter().cloned().collect();
    tags.extend(candidate_tags.iter().cloned());
    new.tags = tags.into_iter().collect();
    new.metadata = merged_metadata(
        &request.metadata,
        request,
        &plan.classification,
        &plan.attention,
        document_id,
    );
    new
}

fn enriched_content(existing: &str, candidate: &str) -> String {
    let existing_folded = existing.to_lowercase();
    let candidate_folded = candidate.to_lowercase();
    if candidate_folded.contains(&existing_folded) && candidate.len() > existing.len() {
        candidate.to_string()
    } else if existing_folded.contains(&candidate_folded) {
        existing.to_string()
    } else {
        format!("{}\n{}", existing.trim(), candidate.trim())
    }
}

fn known_entity_ids_for(
    store: &Store,
    request: &ObserveRequest,
    candidate: &super::MemoryCandidate,
    known_entities: &[Entity],
) -> Vec<String> {
    let mut ids: BTreeSet<String> = extract_entities(&candidate.content, known_entities)
        .into_iter()
        .collect();
    for name in request
        .entity_names
        .iter()
        .chain(candidate.entity_names.iter())
    {
        if let Ok(EntityResolution::Unique(found)) = store.resolve_entity_explained(name, None) {
            ids.insert(found.entity.id);
        }
    }
    ids.into_iter().collect()
}

fn enqueue(
    store: &mut Store,
    key: String,
    kind: MemoryEventKind,
    payload: Value,
    event_ids: &mut Vec<i64>,
    explanation: &mut Vec<String>,
) {
    match store.enqueue_memory_event(&key, kind, &payload) {
        Ok(event) => event_ids.push(event.id),
        Err(error) => explanation.push(format!("event `{key}` not enqueued: {error}")),
    }
}

#[allow(clippy::too_many_arguments)]
fn publish_encoded_events(
    store: &mut Store,
    memory: &Memory,
    related: &[String],
    event_ids: &mut Vec<i64>,
    explanation: &mut Vec<String>,
) {
    enqueue(
        store,
        format!("memory:{}:{}", memory.id, memory.revision),
        MemoryEventKind::MemoryEncoded,
        json!({ "memory_id": memory.id, "revision": memory.revision }),
        event_ids,
        explanation,
    );
    enqueue(
        store,
        format!("index:{}:{}", memory.id, memory.revision),
        MemoryEventKind::IndexRequested,
        json!({ "memory_id": memory.id, "revision": memory.revision }),
        event_ids,
        explanation,
    );
    enqueue(
        store,
        format!("cache:{}:{}", memory.id, memory.revision),
        MemoryEventKind::RetrievalCacheInvalidated,
        json!({ "memory_id": memory.id, "revision": memory.revision }),
        event_ids,
        explanation,
    );
    for other in related {
        let (left, right) = if memory.id < *other {
            (memory.id.clone(), other.clone())
        } else {
            (other.clone(), memory.id.clone())
        };
        enqueue(
            store,
            format!("association:{left}:{right}:related"),
            MemoryEventKind::AssociationSuggested,
            json!({ "left_id": left, "right_id": right }),
            event_ids,
            explanation,
        );
    }
}

/// Perceive one input and run the cognitive pipeline.
///
/// Order matters: an optional source document is persisted first, then a
/// canonical memory (or a reviewable proposal), then associations, then the
/// durable event outbox. A failure after the memory commit is reported in the
/// candidate explanation, never by pretending the memory was not written.
pub fn observe(store: &mut Store, request: &ObserveRequest) -> Result<ObserveOutcome> {
    if request.content.trim().is_empty() {
        return Err(KhemnoraError::Invalid(
            "observation content cannot be empty".to_string(),
        ));
    }
    let actor = request.agent.actor();
    let document_id = match &request.document {
        Some(document) => Some(store.add_document(document, &actor)?.id),
        None => None,
    };
    let policy = store.resolve_autonomy_policy(
        Some(&request.agent.id),
        request.project_id.as_deref(),
        None,
    )?;
    let weights = store.memory_score_weights()?;
    let session_goal = request.session_id.as_deref().and_then(|session_id| {
        store
            .get_working_session(session_id)
            .ok()
            .flatten()
            .and_then(|session| session.goal)
    });
    let working_texts: Vec<String> = match &request.session_id {
        Some(session_id) => store
            .list_working_items(session_id, false, 32)
            .unwrap_or_default()
            .into_iter()
            .map(|item| item.content)
            .collect(),
        None => Vec::new(),
    };

    // One bounded read serves association scoring for all candidates. Exact
    // duplicate keys are additionally checked against the whole active vault
    // in one streaming pass below, so an old duplicate is never re-created
    // just because it fell outside the recent window.
    let active = store.list_memories(&MemoryFilter {
        include_archived: false,
        limit: MAX_DEDUP_MEMORIES,
        ..MemoryFilter::default()
    })?;
    let known_entities = store.list_entities(None, 500, 0)?;

    // Entity names are resolved only when a candidate is actually written or
    // prepared as a proposal; an observe-only pass must not create entities.

    let candidates = extract_candidates(&request.content, request.source);
    if candidates.is_empty() {
        return Err(KhemnoraError::Invalid(
            "no memory-worthy segment found in observation".to_string(),
        ));
    }

    let candidate_keys: BTreeSet<String> = candidates
        .iter()
        .map(|candidate| super::content_key(&candidate.content))
        .collect();
    let mut exact_duplicates: BTreeMap<String, String> = BTreeMap::new();
    {
        let mut stmt = store
            .conn
            .prepare("SELECT id, content FROM memories WHERE archived_at IS NULL ORDER BY updated_at DESC, id")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, content) = row?;
            let key = super::content_key(&content);
            if candidate_keys.contains(&key) {
                exact_duplicates.entry(key).or_insert(id);
            }
        }
    }

    let mut outcome = ObserveOutcome {
        candidates: Vec::new(),
        created: Vec::new(),
        existing: Vec::new(),
        proposals: Vec::new(),
        events: Vec::new(),
        document_id: document_id.clone(),
        policy: policy.clone(),
    };
    // Decisions are persisted after each candidate, but a multi-candidate
    // observation must not exceed the hourly creation limit within itself.
    let mut creations_this_call: i64 = 0;

    for candidate in candidates {
        let classification = classify_candidate(
            &candidate.content,
            candidate.layer_hint.or(request.layer_hint),
        );
        let key = super::content_key(&candidate.content);
        let duplicate: Option<String> = exact_duplicates.get(&key).cloned();
        let max_similarity = active
            .iter()
            .map(|memory| super::overlap(&candidate.content, &memory.content))
            .fold(0.0, f64::max);
        let mut related: Vec<(f64, String)> = active
            .iter()
            .filter(|memory| Some(&memory.id) != duplicate.as_ref())
            .map(|memory| {
                (
                    super::overlap(&candidate.content, &memory.content),
                    memory.id.clone(),
                )
            })
            .filter(|(score, _)| *score >= 0.35)
            .collect();
        related.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        related.truncate(MAX_ASSOCIATIONS);
        let related_ids: Vec<String> = related.into_iter().map(|(_, id)| id).collect();

        let attention = attention_score(
            &candidate,
            &AttentionContext {
                goal: request.session_id.as_deref().and_then(|session_id| {
                    store
                        .get_working_session(session_id)
                        .ok()
                        .flatten()
                        .and_then(|session| session.goal)
                }),
                source_reliability: request.source.trust(),
                max_similarity,
                ..AttentionContext::default()
            },
        );
        let plan = encode_candidate(
            &candidate,
            classification.clone(),
            attention.clone(),
            duplicate.clone(),
            related_ids.clone(),
        );

        let duplicate_memory = match &duplicate {
            Some(id) => store.get_memory(id)?,
            None => None,
        };
        let related_memories: Vec<Memory> = related_ids
            .iter()
            .filter_map(|id| store.get_memory(id).ok().flatten())
            .collect();
        let conflicts = detect_conflicts(&candidate.content, &related_memories);
        let decision_plan = decide_memory(
            store,
            &candidate,
            &classification,
            &attention,
            duplicate_memory.as_ref(),
            &conflicts,
            &related_memories,
            &weights,
            &ScoreContext {
                now: now_rfc3339(),
                goal: session_goal.clone(),
                working_context: working_texts.clone(),
                recurrence: related_memories.len() as u32,
                ..ScoreContext::default()
            },
        )?;

        let (request_protected, request_sensitive) = flags(&request.metadata, &request.tags);
        let target_protected = duplicate_memory.as_ref().is_some_and(memory_is_protected)
            || conflicts.iter().any(memory_is_protected);
        let target_sensitive = duplicate_memory.as_ref().is_some_and(memory_is_sensitive)
            || conflicts.iter().any(memory_is_sensitive);
        let protected = request_protected || target_protected;
        let sensitive = request_sensitive || target_sensitive;
        let operation = match decision_plan.decision {
            MemoryDecisionKind::Enrich => super::MemoryOperation::UpdateContent,
            MemoryDecisionKind::Conflict => super::MemoryOperation::CreateMemory,
            _ => super::MemoryOperation::CreateMemory,
        };
        let mut policy_decision = decide_policy(
            &policy,
            operation,
            classification.layer,
            decision_plan.score.score.max(plan.importance),
            protected,
            sensitive,
        );
        let limits =
            store.resolve_memory_limits(Some(&request.agent.id), request.project_id.as_deref())?;
        if policy_decision.action == PolicyAction::Execute {
            if let Some(max) = limits.max_auto_importance {
                if decision_plan.score.score > max {
                    policy_decision.action = PolicyAction::RequireApproval;
                    policy_decision.reasons.push(format!(
                        "score {:.2} exceeds the autonomous importance cap {max:.2}",
                        decision_plan.score.score
                    ));
                }
            }
            if target_protected
                && (operation != super::MemoryOperation::CreateMemory || !conflicts.is_empty())
            {
                policy_decision.action = PolicyAction::RequireApproval;
                policy_decision
                    .reasons
                    .push("target memory is user-protected".to_string());
            }
            if limits.protected_kinds.contains(&classification.layer)
                && operation != super::MemoryOperation::CreateMemory
            {
                policy_decision.action = PolicyAction::RequireApproval;
                policy_decision.reasons.push(format!(
                    "layer {} is protected by the active limits",
                    classification.layer
                ));
            }
        }

        let mut blocked_reason: Option<String> = None;
        if policy_decision.action != PolicyAction::ObserveOnly
            && decision_plan.decision != MemoryDecisionKind::Ignore
        {
            let creates_memory = matches!(
                decision_plan.decision,
                MemoryDecisionKind::Remember
                    | MemoryDecisionKind::Associate
                    | MemoryDecisionKind::Conflict
            );
            if policy_decision.action == PolicyAction::Execute && creates_memory {
                let limit = store
                    .evaluate_creation_limit(&request.agent.id, request.project_id.as_deref())?;
                let exceeded = limit
                    .limit
                    .is_some_and(|max| limit.used + creations_this_call >= max);
                if !limit.allowed || exceeded {
                    blocked_reason = Some(limit.reasons.join("; "));
                }
            }
            if policy_decision.action == PolicyAction::RequireApproval {
                let limit = store.evaluate_proposal_limit(
                    &actor,
                    &request.agent.id,
                    request.project_id.as_deref(),
                )?;
                if !limit.allowed {
                    blocked_reason = Some(limit.reasons.join("; "));
                }
            }
        }

        let mut explanation = plan.rationale.clone();
        let mut event_ids = Vec::new();
        let mut memory_id = None;
        let mut proposal_id = None;
        let mut working_item_id = None;
        let decision;

        if let Some(reason) = &blocked_reason {
            decision = ObservedDecision::Blocked;
            explanation.push(format!("protection limit blocked the operation: {reason}"));
        } else if duplicate.is_some() && decision_plan.decision == MemoryDecisionKind::Ignore {
            decision = ObservedDecision::Existing;
            memory_id = duplicate.clone();
            explanation.push("equivalent active memory found; no duplicate created".to_string());
        } else if decision_plan.decision == MemoryDecisionKind::Ignore {
            decision = ObservedDecision::SkippedLowAttention;
            explanation.push(format!(
                "decision engine ignored the candidate (score {:.2})",
                decision_plan.score.score
            ));
        } else if decision_plan.decision == MemoryDecisionKind::Enrich {
            let target = duplicate_memory.as_ref().ok_or_else(|| {
                KhemnoraError::Conflict("enrich decision without a duplicate target".to_string())
            })?;
            let enriched = enriched_content(&target.content, &candidate.content);
            match policy_decision.action {
                PolicyAction::Execute => {
                    let patch = MemoryPatch {
                        content: Some(enriched),
                        importance: Some(target.importance.max(decision_plan.score.score)),
                        change_note: Some(format!(
                            "cognitive enrichment from agent {}",
                            request.agent.name
                        )),
                        ..MemoryPatch::default()
                    };
                    let updated = store.update_memory(&target.id, &patch, &actor)?;
                    memory_id = Some(updated.id.clone());
                    decision = ObservedDecision::Enriched;
                    explanation.push(format!("memory {} enriched through a revision", updated.id));
                    publish_encoded_events(store, &updated, &[], &mut event_ids, &mut explanation);
                }
                PolicyAction::RequireApproval => {
                    let patch = MemoryPatch {
                        content: Some(enriched),
                        importance: Some(target.importance.max(decision_plan.score.score)),
                        ..MemoryPatch::default()
                    };
                    let proposal = store.create_memory_proposal(
                        &NewMemoryProposal::new(
                            MemoryProposalKind::Update,
                            format!(
                                "Enrich existing memory {}: {}",
                                target.id,
                                decision_plan.reasons.join("; ")
                            ),
                            actor.clone(),
                        )
                        .with_target(&target.id)
                        .with_payload(json!({
                            "patch": patch,
                            "expected_revision": target.revision,
                        }))
                        .with_confidence(decision_plan.score.score)
                        .with_idempotency_key(format!(
                            "enrich:{}:{}:{}",
                            request.agent.id,
                            target.id,
                            super::content_key(&candidate.content)
                        )),
                    )?;
                    proposal_id = Some(proposal.id.clone());
                    decision = ObservedDecision::Proposed;
                    explanation.push(format!(
                        "enrichment proposal {} prepared for review",
                        proposal.id
                    ));
                }
                PolicyAction::ObserveOnly | PolicyAction::Deny => {
                    decision = ObservedDecision::ObservedOnly;
                    explanation.push(
                        "policy did not permit enrichment; recommendation returned".to_string(),
                    );
                }
            }
        } else {
            match policy_decision.action {
                PolicyAction::ObserveOnly => {
                    decision = ObservedDecision::ObservedOnly;
                    explanation.push("policy is observe-only; recommendation returned".to_string());
                }
                PolicyAction::Deny => {
                    decision = ObservedDecision::ObservedOnly;
                    explanation.push("policy denied the operation; nothing written".to_string());
                }
                PolicyAction::RequireApproval => {
                    decision = ObservedDecision::Proposed;
                    let new =
                        build_new_memory(request, &plan, &candidate.tags, document_id.as_deref());
                    let proposal = store.create_memory_proposal(
                        &NewMemoryProposal::new(
                            MemoryProposalKind::Encode,
                            format!(
                                "Encode candidate as {}: {}",
                                classification.layer,
                                plan.attention.reasons.join("; ")
                            ),
                            actor.clone(),
                        )
                        .with_payload(json!({
                            "memory": new,
                            "document_id": document_id,
                            "quote": candidate.content,
                            "associate_ids": related_ids,
                            "conflict_ids": decision_plan.conflict_ids,
                            "entity_ids": known_entity_ids_for(
                                store,
                                request,
                                &candidate,
                                &known_entities,
                            ),
                        }))
                        .with_confidence(plan.confidence)
                        .with_idempotency_key(format!(
                            "encode:{}:{}:{}",
                            request.agent.id,
                            super::content_key(&candidate.content),
                            decision_plan.decision
                        )),
                    )?;
                    proposal_id = Some(proposal.id.clone());
                    explanation.push(format!("proposal {} prepared for review", proposal.id));
                }
                PolicyAction::Execute => {
                    let new =
                        build_new_memory(request, &plan, &candidate.tags, document_id.as_deref());
                    let memory = store.create_memory(&new, &actor)?;
                    creations_this_call += 1;
                    memory_id = Some(memory.id.clone());
                    explanation.push(format!("memory {} created", memory.id));
                    if let Some(document_id) = &document_id {
                        match store.attach_source(
                            &memory.id,
                            Some(document_id),
                            None,
                            Some(&candidate.content),
                            &actor,
                        ) {
                            Ok(_) => explanation.push(format!("source {document_id} attached")),
                            Err(error) => explanation.push(format!("source not attached: {error}")),
                        }
                    }
                    let mut linked = Vec::new();
                    for related_id in &related_ids {
                        match store.link_memories(
                            &memory.id,
                            related_id,
                            link_type::RELATED,
                            &actor,
                        ) {
                            Ok(_) => linked.push(related_id.clone()),
                            Err(error) => explanation
                                .push(format!("association to {related_id} not created: {error}")),
                        }
                    }
                    for conflict in &conflicts {
                        match store.link_memories(
                            &memory.id,
                            &conflict.id,
                            link_type::CONTRADICTS,
                            &actor,
                        ) {
                            Ok(_) => explanation
                                .push(format!("contradiction recorded against {}", conflict.id)),
                            Err(error) => explanation.push(format!(
                                "contradiction link to {} not created: {error}",
                                conflict.id
                            )),
                        }
                    }
                    let mut entity_ids: BTreeSet<String> =
                        extract_entities(&candidate.content, &known_entities)
                            .into_iter()
                            .collect();
                    for name in request
                        .entity_names
                        .iter()
                        .chain(candidate.entity_names.iter())
                    {
                        match store.resolve_entity(name, None, &actor) {
                            Ok(entity) => {
                                entity_ids.insert(entity.id);
                            }
                            Err(error) => {
                                explanation.push(format!("entity `{name}` not resolved: {error}"))
                            }
                        }
                    }
                    for entity_id in entity_ids {
                        if let Err(error) =
                            store.link_memory_entity(&memory.id, &entity_id, "mentioned", &actor)
                        {
                            explanation.push(format!("entity {entity_id} not linked: {error}"));
                        }
                    }
                    publish_encoded_events(
                        store,
                        &memory,
                        &linked,
                        &mut event_ids,
                        &mut explanation,
                    );
                    decision = if !conflicts.is_empty() {
                        ObservedDecision::ConflictRecorded
                    } else if decision_plan.decision == MemoryDecisionKind::Associate {
                        ObservedDecision::Associated
                    } else {
                        ObservedDecision::Created
                    };
                }
            }
            if matches!(
                decision,
                ObservedDecision::Created | ObservedDecision::Proposed
            ) {
                if let Some(session_id) = &request.session_id {
                    if classification.layer != MemoryLayer::Working {
                        let (role, content, importance, memory_ref) =
                            match (&memory_id, &proposal_id) {
                                (Some(id), _) => (
                                    WorkingItemRole::Observation,
                                    candidate.content.clone(),
                                    plan.importance,
                                    Some(id.clone()),
                                ),
                                (None, Some(id)) => (
                                    WorkingItemRole::Hypothesis,
                                    format!("proposal {id}: {}", candidate.content),
                                    plan.importance * 0.8,
                                    None,
                                ),
                                _ => (
                                    WorkingItemRole::Note,
                                    candidate.content.clone(),
                                    plan.importance * 0.5,
                                    None,
                                ),
                            };
                        let mut item =
                            NewWorkingItem::new(role, content).with_importance(importance);
                        if let Some(memory_ref) = memory_ref {
                            item = item.with_memory(memory_ref);
                        }
                        match store.add_working_item(session_id, &item) {
                            Ok(item) => working_item_id = Some(item.id),
                            Err(error) => {
                                explanation.push(format!("working context not updated: {error}"))
                            }
                        }
                    }
                }
            }
        }

        let record = NewMemoryDecision {
            agent_id: request.agent.id.clone(),
            project_id: request.project_id.clone(),
            session_id: request.session_id.clone(),
            content: candidate.content.clone(),
            decision: decision_plan.decision,
            layer: Some(classification.layer),
            memory_id: memory_id.clone(),
            duplicate_of: decision_plan.duplicate_of.clone(),
            proposal_id: proposal_id.clone(),
            conflict_ids: decision_plan.conflict_ids.clone(),
            association_ids: decision_plan.association_ids.clone(),
            score: Some(decision_plan.score.clone()),
            policy: Some(policy_decision.clone()),
            importance_delta: Some(decision_plan.importance_delta),
            lifecycle: Some(decision_plan.lifecycle),
            rationale: explanation.join("; "),
        };
        let decision_record_id = match store.record_memory_decision(&record) {
            Ok(id) => id,
            Err(error) => {
                explanation.push(format!("decision record not persisted: {error}"));
                String::new()
            }
        };

        outcome.events.extend(event_ids.iter().copied());
        if let Some(id) = &memory_id {
            if matches!(
                decision,
                ObservedDecision::Existing | ObservedDecision::Enriched
            ) {
                outcome.existing.push(id.clone());
            } else {
                outcome.created.push(id.clone());
            }
        }
        if let Some(id) = &proposal_id {
            outcome.proposals.push(id.clone());
        }
        outcome.candidates.push(ObservedCandidate {
            content: candidate.content,
            source: candidate.source,
            classification,
            attention,
            plan,
            decision,
            memory_decision: decision_plan.decision,
            lifecycle: decision_plan.lifecycle,
            score: decision_plan.score,
            decision_record_id,
            policy: policy_decision,
            memory_id,
            proposal_id,
            working_item_id,
            event_ids,
            explanation,
        });
    }

    Ok(outcome)
}

/// Full cognitive view of one memory.
pub fn inspect_memory_cognition(store: &Store, memory_id: &str) -> Result<CognitiveInspection> {
    let memory = store
        .get_memory(memory_id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;
    let layer = MemoryLayer::from_kind(memory.kind);
    let at = now_rfc3339();
    let temporal = temporal_state(&memory, &at);
    let usage = store.memory_usage(memory_id)?;
    let entities = store.memory_entities(memory_id)?;
    let links = store.memory_links(memory_id)?;
    let sources = store.memory_sources(memory_id)?;
    let claims = store.claims_for_memory(memory_id)?;
    let revision_count: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM memory_revisions WHERE memory_id = ?1",
        [memory_id],
        |row| row.get(0),
    )?;
    let working_references: i64 = store.conn.query_row(
        "SELECT COUNT(*) FROM working_items WHERE memory_id = ?1",
        [memory_id],
        |row| row.get(0),
    )?;
    let proposals = store.memory_proposals_for(memory_id, 20)?;
    Ok(CognitiveInspection {
        memory,
        layer,
        temporal_state: temporal,
        usage,
        entities,
        links,
        sources,
        claims,
        revision_count,
        working_references,
        proposals,
    })
}

impl Store {
    /// Aggregate cognitive state, bounded to indexed counts.
    pub fn cognitive_overview(&self) -> Result<CognitiveOverview> {
        let mut memories_by_layer: BTreeMap<MemoryLayer, i64> =
            MemoryLayer::ALL.iter().map(|layer| (*layer, 0)).collect();
        let mut stmt = self.conn.prepare(
            "SELECT kind, COUNT(*) FROM memories WHERE archived_at IS NULL GROUP BY kind",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (kind, count) = row?;
            if let Ok(kind) = kind.parse::<crate::models::MemoryKind>() {
                *memories_by_layer
                    .entry(MemoryLayer::from_kind(kind))
                    .or_insert(0) += count;
            }
        }
        drop(stmt);

        let now = now_rfc3339();
        let count = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Result<i64> {
            Ok(self.conn.query_row(sql, args, |row| row.get(0))?)
        };
        let working_sessions_active = count(
            "SELECT COUNT(*) FROM working_sessions WHERE status = 'active'",
            &[],
        )?;
        let working_items_active = count(
            "SELECT COUNT(*) FROM working_items \
             WHERE expires_at IS NULL OR expires_at > ?1",
            &[&now],
        )?;
        let proposals_proposed = count(
            "SELECT COUNT(*) FROM memory_proposals WHERE status = 'proposed'",
            &[],
        )?;
        let proposals_approved = count(
            "SELECT COUNT(*) FROM memory_proposals WHERE status = 'approved'",
            &[],
        )?;
        let events_pending = count(
            "SELECT COUNT(*) FROM memory_events WHERE status IN ('pending', 'processing', 'failed')",
            &[],
        )?;
        let events_failed = count(
            "SELECT COUNT(*) FROM memory_events WHERE status = 'dead'",
            &[],
        )?;
        let reflection_runs = count("SELECT COUNT(*) FROM reflection_runs", &[])?;
        let memories_with_usage = count("SELECT COUNT(*) FROM memory_usage", &[])?;
        let decisions_total = count("SELECT COUNT(*) FROM memory_decisions", &[])?;
        let maintenance_pending = count(
            "SELECT COUNT(*) FROM maintenance_tasks WHERE status = 'pending'",
            &[],
        )?;
        let maintenance_running = count(
            "SELECT COUNT(*) FROM maintenance_tasks WHERE status = 'running'",
            &[],
        )?;
        let feedback_entries = count("SELECT COUNT(*) FROM task_feedback", &[])?;
        let memory_limits = count("SELECT COUNT(*) FROM memory_limits", &[])?;
        let autonomy = self.resolve_autonomy_policy(None, None, None)?;
        Ok(CognitiveOverview {
            memories_by_layer,
            working_sessions_active,
            working_items_active,
            proposals_proposed,
            proposals_approved,
            events_pending,
            events_failed,
            reflection_runs,
            memories_with_usage,
            decisions_total,
            maintenance_pending,
            maintenance_running,
            feedback_entries,
            memory_limits,
            autonomy,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::MemoryKind;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    fn request(content: &str) -> ObserveRequest {
        ObserveRequest::new(
            AgentIdentity::with_id("agent-a", "Agent A"),
            content,
            CandidateSource::UserAssertion,
        )
    }

    #[test]
    fn assisted_policy_proposes_instead_of_writing() {
        let mut store = store();
        let outcome = observe(&mut store, &request("KHEMNORA is a local-first memory OS")).unwrap();
        assert_eq!(outcome.candidates.len(), 1);
        assert_eq!(outcome.candidates[0].decision, ObservedDecision::Proposed);
        assert_eq!(outcome.created.len(), 0);
        assert_eq!(outcome.proposals.len(), 1);
        assert_eq!(store.stats().unwrap().memories_total, 0);
        let proposal = store
            .get_memory_proposal(&outcome.proposals[0])
            .unwrap()
            .unwrap();
        assert_eq!(proposal.kind, MemoryProposalKind::Encode);
    }

    #[test]
    fn autonomous_policy_writes_associates_and_enqueues() {
        let mut store = store();
        let seed = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "Rust ownership prevents data races"),
                "user",
            )
            .unwrap();
        store
            .set_autonomy_policy(
                &super::super::AutonomyPolicyInput::new(
                    super::super::PolicyScope::agent("agent-a"),
                    super::super::AutonomyLevel::Autonomous,
                )
                .allowing(vec![super::super::MemoryOperation::CreateMemory]),
            )
            .unwrap();
        let outcome = observe(
            &mut store,
            &request("Rust ownership also makes data-race bugs compile errors"),
        )
        .unwrap();
        assert_eq!(outcome.candidates[0].decision, ObservedDecision::Associated);
        assert_eq!(outcome.created.len(), 1);
        assert!(!outcome.events.is_empty());
        let created = store.get_memory(&outcome.created[0]).unwrap().unwrap();
        let links = store.memory_links(&created.id).unwrap();
        assert!(links
            .iter()
            .any(|link| link.to_memory_id == seed.id || link.from_memory_id == seed.id));
        assert_eq!(
            store.list_memory_events(None, 20).unwrap().len(),
            outcome.events.len()
        );
    }

    #[test]
    fn duplicate_observation_reuses_the_memory() {
        let mut store = store();
        let memory = store
            .create_memory(
                &NewMemory::new(MemoryKind::Semantic, "The vault is one SQLite file"),
                "user",
            )
            .unwrap();
        let outcome = observe(&mut store, &request("  the vault is one SQLite FILE  ")).unwrap();
        assert_eq!(outcome.candidates[0].decision, ObservedDecision::Existing);
        assert_eq!(
            outcome.candidates[0].memory_id.as_deref(),
            Some(memory.id.as_str())
        );
        assert_eq!(store.stats().unwrap().memories_total, 1);
    }

    #[test]
    fn observe_level_writes_nothing() {
        let mut store = store();
        store
            .set_autonomy_policy(&super::super::AutonomyPolicyInput::new(
                super::super::PolicyScope::global(),
                super::super::AutonomyLevel::Observe,
            ))
            .unwrap();
        let outcome =
            observe(&mut store, &request("A private observation about the user")).unwrap();
        assert_eq!(
            outcome.candidates[0].decision,
            ObservedDecision::ObservedOnly
        );
        assert_eq!(store.stats().unwrap().memories_total, 0);
        assert!(store
            .list_memory_proposals(None, None, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn thai_content_is_classified_and_deduplicated() {
        let mut store = store();
        let first = observe(&mut store, &request("ขั้นตอนการติดตั้ง: รันคำสั่ง cargo build")).unwrap();
        assert_eq!(
            first.candidates[0].classification.layer,
            MemoryLayer::Procedural
        );
        // Assisted default creates a proposal, so seed an equivalent memory to
        // exercise Thai duplicate detection without an applied change.
        store
            .create_memory(
                &NewMemory::new(MemoryKind::Procedural, "ขั้นตอนการติดตั้ง: รันคำสั่ง cargo build"),
                "user",
            )
            .unwrap();
        let second = observe(&mut store, &request("ขั้นตอนการติดตั้ง: รันคำสั่ง cargo build")).unwrap();
        assert_eq!(second.candidates[0].decision, ObservedDecision::Existing);
    }

    #[test]
    fn inspection_reports_layer_usage_and_provenance() {
        let mut store = store();
        let memory = store
            .create_memory(&NewMemory::new(MemoryKind::Working, "current task"), "user")
            .unwrap();
        store
            .record_memory_feedback(&memory.id, true, "user")
            .unwrap();
        let inspection = inspect_memory_cognition(&store, &memory.id).unwrap();
        assert_eq!(inspection.layer, MemoryLayer::Working);
        assert!(inspection.usage.is_some());
        assert!(inspection.revision_count >= 1);
        let overview = store.cognitive_overview().unwrap();
        assert_eq!(overview.memories_with_usage, 1);
    }
}

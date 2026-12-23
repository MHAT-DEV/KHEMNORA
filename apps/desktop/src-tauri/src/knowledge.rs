//! Desktop bridge for knowledge exploration, claim history and entity review.
//!
//! Read commands never write. Mutating commands require an explicit
//! `confirm: true` at the boundary and delegate the actual invariants to
//! [`khemnora_core::Store`]; the desktop layer does not reimplement them.

use khemnora_core::{
    Claim, ClaimConfidence, ClaimEvidence, ClaimRelationCandidate, ConsolidationPreview,
    ConsolidationProposal, EntityAliasRecord, EntityCandidate, EntityCluster, EntityMergeOutcome,
    EntityMergeRecord, Memory, MemoryConnection,
};
use tauri::State;

use crate::vault::AppState;

/// Explain how two memories are connected through shared entities.
#[tauri::command]
pub fn graph_connection(
    vault: State<'_, AppState>,
    from_memory_id: String,
    to_memory_id: String,
    max_depth: Option<usize>,
    max_nodes: Option<usize>,
) -> Result<MemoryConnection, String> {
    vault.with_vault(|state| {
        state
            .store
            .memory_connection(&from_memory_id, &to_memory_id, max_depth, max_nodes)
    })
}

/// Active memories that no entity or memory link reaches.
#[tauri::command]
pub fn isolated_memories(
    vault: State<'_, AppState>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<Vec<Memory>, String> {
    vault.with_vault(|state| {
        state
            .store
            .isolated_memories_page(limit.unwrap_or(100), offset.unwrap_or(0))
    })
}

/// Entities ordered by how many active memories they connect.
#[tauri::command]
pub fn entity_clusters(
    vault: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<EntityCluster>, String> {
    vault.with_vault(|state| state.store.entity_clusters(limit.unwrap_or(100)))
}

/// Active memories linked to one entity.
#[tauri::command]
pub fn entity_memories(
    vault: State<'_, AppState>,
    entity_id: String,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Result<Vec<Memory>, String> {
    vault.with_vault(|state| {
        state
            .store
            .entity_memories_page(&entity_id, limit.unwrap_or(50), offset.unwrap_or(0))
    })
}

/// Map each sentence of a model summary to the source records it uses.
#[tauri::command]
pub fn attribute_summary(
    vault: State<'_, AppState>,
    summary: String,
    memory_ids: Vec<String>,
) -> Result<Vec<khemnora_core::topic_summary::AttributedStatement>, String> {
    vault.with_vault(|state| {
        let mut sources = Vec::new();
        for id in &memory_ids {
            if let Some(memory) = state.store.get_memory(id)? {
                sources.push(memory);
            }
        }
        Ok(khemnora_core::topic_summary::attribute_summary(
            &summary, &sources,
        ))
    })
}

// ------------------------------------------------------------------ claims

#[tauri::command]
pub fn list_claims(
    vault: State<'_, AppState>,
    status: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<Claim>, String> {
    vault.with_vault(|state| state.list_claims(status, limit.unwrap_or(100)))
}

#[tauri::command]
pub fn claim_history(vault: State<'_, AppState>, id: String) -> Result<Vec<Claim>, String> {
    vault.with_vault(|state| state.claim_history(&id))
}

#[tauri::command]
pub fn explain_claim_pair(
    vault: State<'_, AppState>,
    left_id: String,
    right_id: String,
) -> Result<ClaimRelationCandidate, String> {
    vault.with_vault(|state| state.explain_claim_pair(&left_id, &right_id))
}

#[tauri::command]
pub fn claim_evidence(
    vault: State<'_, AppState>,
    claim_id: String,
) -> Result<Vec<ClaimEvidence>, String> {
    vault.with_vault(|state| state.claim_evidence(&claim_id))
}

#[tauri::command]
pub fn explain_claim_confidence(
    vault: State<'_, AppState>,
    claim_id: String,
) -> Result<ClaimConfidence, String> {
    vault.with_vault(|state| state.explain_claim_confidence(&claim_id))
}

/// Confirmed undo of one supersession. Nothing is deleted: the relation is
/// rejected and the action stays in the audit log.
#[tauri::command]
pub fn undo_claim_supersession(
    vault: State<'_, AppState>,
    id: String,
    note: Option<String>,
    confirm: bool,
) -> Result<Claim, String> {
    vault.with_vault(|state| state.undo_claim_supersession(&id, note, confirm))
}

// ------------------------------------------------------------ entity review

#[tauri::command]
pub fn entity_aliases(
    vault: State<'_, AppState>,
    entity_id: String,
) -> Result<Vec<EntityAliasRecord>, String> {
    vault.with_vault(|state| state.entity_aliases(&entity_id))
}

#[tauri::command]
pub fn add_entity_alias(
    vault: State<'_, AppState>,
    entity_id: String,
    alias: String,
    kind: Option<String>,
    language: Option<String>,
    confidence: Option<f64>,
    source_memory_id: Option<String>,
) -> Result<bool, String> {
    vault.with_vault(|state| {
        state.add_entity_alias(
            &entity_id,
            &alias,
            kind.as_deref().unwrap_or("alias"),
            language,
            confidence.unwrap_or(1.0),
            source_memory_id,
        )
    })
}

#[tauri::command]
pub fn remove_entity_alias(
    vault: State<'_, AppState>,
    entity_id: String,
    alias: String,
    confirm: bool,
) -> Result<bool, String> {
    vault.with_vault(|state| state.remove_entity_alias(&entity_id, &alias, confirm))
}

#[tauri::command]
pub fn resolve_entity_candidates(
    vault: State<'_, AppState>,
    name: String,
    entity_type: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<EntityCandidate>, String> {
    vault.with_vault(|state| {
        state.resolve_entity_candidates(&name, entity_type, limit.unwrap_or(20))
    })
}

#[tauri::command]
pub fn preview_entity_merge(
    vault: State<'_, AppState>,
    source_id: String,
    target_id: String,
) -> Result<ConsolidationPreview, String> {
    vault.with_vault(|state| state.preview_entity_merge(&source_id, &target_id))
}

#[tauri::command]
pub fn propose_entity_merge(
    vault: State<'_, AppState>,
    source_id: String,
    target_id: String,
    rationale: String,
) -> Result<ConsolidationProposal, String> {
    vault.with_vault(|state| state.propose_entity_merge(&source_id, &target_id, &rationale))
}

#[tauri::command]
pub fn consolidation_proposals(
    vault: State<'_, AppState>,
    status: Option<String>,
    limit: Option<usize>,
) -> Result<Vec<ConsolidationProposal>, String> {
    vault.with_vault(|state| state.consolidation_proposals(status, limit.unwrap_or(50)))
}

#[tauri::command]
pub fn review_entity_merge(
    vault: State<'_, AppState>,
    proposal_id: String,
    approve: bool,
) -> Result<ConsolidationProposal, String> {
    vault.with_vault(|state| state.review_entity_merge(&proposal_id, approve))
}

#[tauri::command]
pub fn apply_entity_merge(
    vault: State<'_, AppState>,
    proposal_id: String,
    confirm: bool,
) -> Result<EntityMergeOutcome, String> {
    vault.with_vault(|state| state.apply_entity_merge(&proposal_id, confirm))
}

#[tauri::command]
pub fn revert_entity_merge(
    vault: State<'_, AppState>,
    proposal_id: String,
    confirm: bool,
) -> Result<EntityMergeOutcome, String> {
    vault.with_vault(|state| state.revert_entity_merge(&proposal_id, confirm))
}

#[tauri::command]
pub fn entity_merge_history(
    vault: State<'_, AppState>,
    entity_id: String,
) -> Result<Vec<EntityMergeRecord>, String> {
    vault.with_vault(|state| state.entity_merge_history(&entity_id))
}

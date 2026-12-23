//! Desktop bridge for memory quality review.
//!
//! Scanning is read-only and decisions are stored separately from memories.
//! Nothing here merges, rewrites or deletes a memory; editing and merging stay
//! on the ordinary memory commands, which keep revisions and audit entries.

use khemnora_core::memory_ai::{compare_memory_pair, next_step, MemoryPairAssessment};
use khemnora_core::models::MemoryLink;
use khemnora_core::provider::provider_for_vault_with_cancel;
use khemnora_core::quality_review::{
    QualityDecision, QualityDecisionStatus, QualityScanOptions, QualityScanReport,
    RelatedKnowledgeReport,
};
use tauri::State;

use crate::memory_ai::MemoryAiState;
use crate::vault::{AppState, DESKTOP_ACTOR};

/// Detect duplicate, conflict, outdated and provenance issues.
#[tauri::command]
pub fn quality_scan(
    vault: State<'_, AppState>,
    near_threshold: Option<f64>,
    limit: Option<usize>,
    include_decided: Option<bool>,
) -> Result<QualityScanReport, String> {
    vault.with_vault(|state| {
        state.store.scan_quality_issues(&QualityScanOptions {
            near_duplicate_threshold: near_threshold.unwrap_or(0.6),
            limit: limit.unwrap_or(200),
            include_decided: include_decided.unwrap_or(false),
            ..Default::default()
        })
    })
}

/// Stored review decisions, newest first.
#[tauri::command]
pub fn quality_decisions(vault: State<'_, AppState>) -> Result<Vec<QualityDecision>, String> {
    vault.with_vault(|state| state.store.quality_decisions())
}

/// Dismiss or resolve one issue. The issue is re-derived from the vault so the
/// stored kind and memory ids cannot be spoofed by the caller.
#[tauri::command]
pub fn quality_decide(
    vault: State<'_, AppState>,
    issue_id: String,
    status: String,
    note: Option<String>,
) -> Result<QualityDecision, String> {
    let status = QualityDecisionStatus::parse(&status).map_err(|error| error.to_string())?;
    vault.with_vault(|state| {
        let issue = state.store.quality_issue(&issue_id, 0.6)?;
        state.store.record_quality_decision(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            status,
            note.as_deref(),
            DESKTOP_ACTOR,
        )
    })
}

/// Memories related to one record, classified without a model.
///
/// Read-only and bounded. A possible conflict or supersession is a review
/// hint, not a verdict.
#[tauri::command]
pub fn quality_related_memories(
    vault: State<'_, AppState>,
    memory_id: String,
    limit: Option<usize>,
    offset: Option<usize>,
    expected_snapshot: Option<String>,
) -> Result<RelatedKnowledgeReport, String> {
    vault.with_vault(|state| {
        state.store.related_knowledge_page_checked(
            &memory_id,
            limit.unwrap_or(20),
            offset.unwrap_or(0),
            expected_snapshot.as_deref(),
        )
    })
}

/// Mark one memory of an issue as superseded by a newer one.
///
/// Stores a `supersedes` link and resolves the issue with a note. Memories are
/// never edited, archived or deleted by this command.
#[tauri::command]
pub fn quality_supersede(
    vault: State<'_, AppState>,
    issue_id: String,
    by_memory_id: String,
    superseded_memory_id: Option<String>,
    note: Option<String>,
) -> Result<QualityDecision, String> {
    vault.with_vault(|state| {
        let issue = state.store.quality_issue(&issue_id, 0.6)?;
        let superseded = match superseded_memory_id {
            Some(id) => id,
            None if issue.memory_ids.len() == 2 => issue
                .memory_ids
                .iter()
                .find(|id| **id != by_memory_id)
                .cloned()
                .ok_or_else(|| {
                    khemnora_core::KhemnoraError::Invalid(
                        "the newer memory must be one of the issue's memories".to_string(),
                    )
                })?,
            None => {
                return Err(khemnora_core::KhemnoraError::Invalid(format!(
                    "issue references {} memories; choose which one is superseded",
                    issue.memory_ids.len()
                )))
            }
        };
        state.store.record_supersession(
            &issue.id,
            issue.kind,
            &issue.memory_ids,
            &superseded,
            &by_memory_id,
            note.as_deref(),
            DESKTOP_ACTOR,
        )
    })
}

/// Remove a decision and reopen the issue.
#[tauri::command]
pub fn quality_reopen(vault: State<'_, AppState>, issue_id: String) -> Result<bool, String> {
    vault.with_vault(|state| state.store.clear_quality_decision(&issue_id, DESKTOP_ACTOR))
}

/// Remove a recorded supersession link and reopen the issue.
///
/// Only the relationship row and the decision are removed; both memories stay.
#[tauri::command]
pub fn quality_unsupersede(
    vault: State<'_, AppState>,
    issue_id: String,
) -> Result<MemoryLink, String> {
    vault.with_vault(|state| state.store.undo_supersession(&issue_id, 0.6, DESKTOP_ACTOR))
}

/// Explicitly ask the local model to compare the two memories of one issue.
///
/// This is one bounded pair, never a whole-vault pass. It returns an advisory
/// assessment and writes nothing; accepting or rejecting stays a separate
/// decision. Vault data is only read under the lock; inference runs unlocked.
#[tauri::command]
pub fn quality_ai_compare(
    vault: State<'_, AppState>,
    ai: State<'_, MemoryAiState>,
    issue_id: String,
) -> Result<MemoryPairAssessment, String> {
    ai.run(|cancel| {
        let (left, right, provider) = vault.with_vault(|state| {
            let (_, left, right) = state.store.quality_pair_memories(&issue_id, 0.6)?;
            let provider = provider_for_vault_with_cancel(&state.config, Some(cancel.clone()))?;
            Ok((left, right, provider))
        })?;
        compare_memory_pair(provider.as_ref(), &left, &right)
            .map_err(|error| format!("{error}\n\n{}", next_step(&error)))
    })
}

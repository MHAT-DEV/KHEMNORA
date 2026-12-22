//! Desktop bridge for memory quality review.
//!
//! Scanning is read-only and decisions are stored separately from memories.
//! Nothing here merges, rewrites or deletes a memory; editing and merging stay
//! on the ordinary memory commands, which keep revisions and audit entries.

use khemnora_core::quality_review::{
    QualityDecision, QualityDecisionStatus, QualityScanOptions, QualityScanReport,
};
use tauri::State;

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
        let report = state.store.scan_quality_issues(&QualityScanOptions {
            include_decided: true,
            ..Default::default()
        })?;
        let issue = report
            .issues
            .iter()
            .find(|issue| issue.id == issue_id)
            .ok_or_else(|| {
                khemnora_core::KhemnoraError::NotFound(format!(
                    "quality issue {issue_id}; rescan to get current ids"
                ))
            })?;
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

/// Remove a decision and reopen the issue.
#[tauri::command]
pub fn quality_reopen(vault: State<'_, AppState>, issue_id: String) -> Result<bool, String> {
    vault.with_vault(|state| state.store.clear_quality_decision(&issue_id, DESKTOP_ACTOR))
}

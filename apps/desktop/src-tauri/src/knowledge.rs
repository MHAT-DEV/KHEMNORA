//! Desktop bridge for knowledge-graph exploration.
//!
//! These commands are read-only: they return paths, clusters and isolated
//! records. They never create or remove graph rows.

use khemnora_core::{EntityCluster, Memory, MemoryConnection};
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

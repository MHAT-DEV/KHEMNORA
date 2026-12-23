//! Desktop bridge for local-model memory intelligence.
//!
//! These commands only produce proposals. Persistence stays on the ordinary
//! `update_memory` / `create_memory` commands, so accepting a suggestion creates
//! a normal revision and audit entry. Inference runs after the vault lock is
//! released: browsing, editing and search stay responsive while a model works.
//! One request runs at a time and is cancellable.

use std::sync::Mutex;

use khemnora_core::generation::CancelToken;
use khemnora_core::memory_ai::{
    enrich_memory, extract_structured_knowledge, next_step, related_memories, summarize_memories,
    summarize_text, CollectionSummary, MemoryEnrichment, StructuredExtraction, SummaryOptions,
};
use khemnora_core::provider::provider_for_vault_with_cancel;
use khemnora_core::{KhemnoraError, LanguageProvider};
use serde::Serialize;
use tauri::State;

use crate::vault::AppState;

/// Shared AI job control. One request at a time, cancellable from the UI.
///
/// The running flag, the active token and an epoch live under one lock. A
/// request that finishes late can therefore never clear the token or the flag
/// of the request that started after it.
#[derive(Default)]
pub struct MemoryAiState {
    inner: Mutex<AiSlot>,
}

#[derive(Default)]
struct AiSlot {
    token: Option<CancelToken>,
    epoch: u64,
}

impl AiSlot {
    /// Start one request and return its token and epoch.
    fn begin(&mut self) -> Option<(CancelToken, u64)> {
        if self.token.is_some() {
            return None;
        }
        let token = CancelToken::new();
        self.token = Some(token.clone());
        self.epoch = self.epoch.wrapping_add(1);
        Some((token, self.epoch))
    }

    /// Clear the slot only when it still belongs to `epoch`.
    fn finish(&mut self, epoch: u64) {
        if self.epoch == epoch {
            self.token = None;
        }
    }

    fn cancel(&self) {
        if let Some(token) = self.token.as_ref() {
            token.cancel();
        }
    }
}

impl MemoryAiState {
    pub(crate) fn run<T>(
        &self,
        job: impl FnOnce(CancelToken) -> Result<T, String>,
    ) -> Result<T, String> {
        let (token, epoch) = {
            let mut slot = self.inner.lock().expect("AI cancel lock");
            slot.begin()
                .ok_or_else(|| "an AI request is already running".to_string())?
        };
        struct RunGuard<'a> {
            state: &'a MemoryAiState,
            epoch: u64,
        }
        impl Drop for RunGuard<'_> {
            fn drop(&mut self) {
                if let Ok(mut slot) = self.state.inner.lock() {
                    slot.finish(self.epoch);
                }
            }
        }
        let _guard = RunGuard { state: self, epoch };
        job(token)
    }

    fn cancel(&self) {
        if let Ok(slot) = self.inner.lock() {
            slot.cancel();
        }
    }
}

/// What the memory UI shows before starting a request.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryAiStatus {
    pub available: bool,
    pub provider: String,
    pub model: String,
    pub model_path: Option<String>,
    pub reason: Option<String>,
}

#[tauri::command]
pub fn memory_ai_status(vault: State<'_, AppState>) -> Result<MemoryAiStatus, String> {
    let directory = vault
        .vault_dir()
        .ok_or_else(|| "no vault is open".to_string())?;
    let config =
        khemnora_core::config::Config::load(Some(directory)).map_err(|error| error.to_string())?;
    let model_path = khemnora_core::generation::configured_model_path(&config);
    match khemnora_core::provider::provider_for_vault(&config) {
        Ok(provider) => Ok(MemoryAiStatus {
            available: true,
            provider: provider.name().to_string(),
            model: provider.model().to_string(),
            model_path: model_path.map(|path| path.to_string_lossy().into_owned()),
            reason: None,
        }),
        Err(error) => Ok(MemoryAiStatus {
            available: false,
            provider: "none".to_string(),
            model: String::new(),
            model_path: model_path.map(|path| path.to_string_lossy().into_owned()),
            reason: Some(error.to_string()),
        }),
    }
}

/// Read the provider while the vault is locked, then run inference unlocked.
fn provider_for(
    vault: &AppState,
    cancel: CancelToken,
) -> Result<Box<dyn LanguageProvider>, String> {
    vault.with_vault(|state| {
        provider_for_vault_with_cancel(&state.config, Some(cancel)).map_err(|error| {
            KhemnoraError::Provider(format!("no usable language provider: {error}"))
        })
    })
}

/// Keep the model's error and add one practical next step for the user.
fn ai_failure(error: KhemnoraError) -> String {
    format!("{error}\n\n{}", next_step(&error))
}

#[tauri::command]
pub fn memory_ai_enrich(
    vault: State<'_, AppState>,
    ai: State<'_, MemoryAiState>,
    memory_id: String,
) -> Result<MemoryEnrichment, String> {
    ai.run(|cancel| {
        let (memory, related, provider) = vault.with_vault(|state| {
            let memory = state
                .store
                .get_memory(&memory_id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;
            let related = related_memories(&state.store, &memory, 5)?;
            let provider = provider_for_vault_with_cancel(&state.config, Some(cancel.clone()))?;
            Ok((memory, related, provider))
        })?;
        enrich_memory(provider.as_ref(), &memory, &related).map_err(ai_failure)
    })
}

#[tauri::command]
pub fn memory_ai_summarize(
    vault: State<'_, AppState>,
    ai: State<'_, MemoryAiState>,
    memory_ids: Vec<String>,
    batch_chars: Option<usize>,
) -> Result<CollectionSummary, String> {
    ai.run(|cancel| {
        let (memories, provider) = vault.with_vault(|state| {
            let mut memories = Vec::new();
            for id in &memory_ids {
                memories.push(
                    state
                        .store
                        .get_memory(id)?
                        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?,
                );
            }
            let provider = provider_for_vault_with_cancel(&state.config, Some(cancel.clone()))?;
            Ok((memories, provider))
        })?;
        let options = SummaryOptions {
            batch_chars: batch_chars.unwrap_or(SummaryOptions::default().batch_chars),
            ..SummaryOptions::default()
        };
        summarize_memories(provider.as_ref(), &memories, &options, Some(&cancel))
            .map_err(ai_failure)
    })
}

#[tauri::command]
pub fn memory_ai_summarize_text(
    vault: State<'_, AppState>,
    ai: State<'_, MemoryAiState>,
    text: String,
) -> Result<String, String> {
    ai.run(|cancel| {
        let provider = provider_for(&vault, cancel.clone())?;
        summarize_text(provider.as_ref(), &text, 12_000, Some(&cancel)).map_err(ai_failure)
    })
}

#[tauri::command]
pub fn memory_ai_extract(
    vault: State<'_, AppState>,
    ai: State<'_, MemoryAiState>,
    text: String,
) -> Result<StructuredExtraction, String> {
    ai.run(|cancel| {
        let provider = provider_for(&vault, cancel.clone())?;
        extract_structured_knowledge(provider.as_ref(), &text).map_err(ai_failure)
    })
}

/// Run the fixed capability probes against the configured model.
///
/// This is explicit user action, not startup work. It never downloads a model
/// and never falls back to a remote provider.
#[tauri::command]
pub fn memory_ai_capability(
    vault: State<'_, AppState>,
    ai: State<'_, MemoryAiState>,
) -> Result<khemnora_core::model_capability::CapabilityReport, String> {
    ai.run(|cancel| {
        let provider = provider_for(&vault, cancel.clone())?;
        Ok(khemnora_core::model_capability::evaluate_model(
            provider.as_ref(),
            provider.model(),
            khemnora_core::model_capability::RuntimeCompatibility::supported("provider resolved"),
            &cancel,
        ))
    })
}

/// Ask the running request to stop. It stops between tokens and batches.
#[tauri::command]
pub fn memory_ai_cancel(ai: State<'_, MemoryAiState>) {
    ai.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begin(state: &MemoryAiState) -> (CancelToken, u64) {
        state.inner.lock().unwrap().begin().unwrap()
    }

    fn finish(state: &MemoryAiState, epoch: u64) {
        state.inner.lock().unwrap().finish(epoch);
    }

    #[test]
    fn only_one_request_runs_at_a_time() {
        let state = MemoryAiState::default();
        let (_, epoch) = begin(&state);
        assert!(state.inner.lock().unwrap().begin().is_none());
        finish(&state, epoch);
        assert!(state.inner.lock().unwrap().begin().is_some());
    }

    #[test]
    fn a_late_finish_cannot_clear_the_next_request() {
        let state = MemoryAiState::default();
        let (_, first_epoch) = begin(&state);
        finish(&state, first_epoch);
        let (second, _) = begin(&state);
        // The first request's guard drops after the second one started.
        finish(&state, first_epoch);
        state.cancel();
        assert!(
            second.is_cancelled(),
            "the running request must keep its own token"
        );
    }
}

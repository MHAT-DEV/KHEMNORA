//! Desktop bridge for local GGUF text generation.
//!
//! Inference runs in the desktop process through the shared llama.cpp
//! runtime. The prompt and the generated text never leave the machine: they
//! are not written to logs, notifications or the vault. Only one generation
//! runs at a time; the cancel token is cooperative.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use khemnora_core::config::Config;
use khemnora_core::generation::{generate_text, CancelToken, GenerationConfig, GenerationOutcome};
use khemnora_core::model_hub::hardware_profile;
use khemnora_core::model_runtime::{
    generation_runtime_status, load_generation_evidence, verify_generation_model, RuntimeEvidence,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::vault::AppState;

/// One streamed text fragment (a JSON string payload).
pub const GENERATION_TOKEN_EVENT: &str = "generation://token";
/// Terminal event: `{ ok: true, outcome }` or `{ ok: false, error }`.
pub const GENERATION_DONE_EVENT: &str = "generation://done";

/// Shared generation control. One request at a time, cancellable from the UI.
#[derive(Default)]
pub struct GenerationState {
    cancel: Arc<Mutex<Option<CancelToken>>>,
    running: Arc<AtomicBool>,
}

struct RunningGuard(Arc<AtomicBool>);
impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// What the Settings screen shows without loading model weights.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationStatus {
    pub backend: String,
    pub acceleration: String,
    pub gpu_usable: bool,
    pub backend_note: Option<String>,
    pub model_path: Option<String>,
    pub model_installed: bool,
    pub runtime_status: String,
    pub evidence: Option<RuntimeEvidence>,
    pub config: GenerationConfig,
    pub installed_models: Vec<String>,
}

fn vault_config(vault: &AppState) -> Result<Config, String> {
    let directory = vault
        .vault_dir()
        .ok_or_else(|| "no vault is open".to_string())?;
    Config::load(Some(directory)).map_err(|error| error.to_string())
}

fn selected_model(config: &Config) -> Option<std::path::PathBuf> {
    khemnora_core::generation::configured_model_path(config)
}

#[tauri::command]
pub fn generation_status(vault: State<'_, AppState>) -> Result<GenerationStatus, String> {
    status_for(&vault)
}

fn status_for(vault: &AppState) -> Result<GenerationStatus, String> {
    let config = vault_config(vault)?;
    let hardware = hardware_profile();
    let model = selected_model(&config);
    let installed_models = khemnora_core::embedding_model::installed_models(&config)
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();
    Ok(GenerationStatus {
        backend: khemnora_core::backend_version(),
        acceleration: hardware.acceleration,
        gpu_usable: hardware.gpu_usable,
        backend_note: khemnora_core::acceleration_note(),
        model_path: model
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        model_installed: model.as_ref().map(|path| path.is_file()).unwrap_or(false),
        runtime_status: model
            .as_deref()
            .map(generation_runtime_status)
            .unwrap_or(khemnora_core::RuntimeStatus::RuntimeUnknown)
            .as_str()
            .to_string(),
        evidence: model.as_deref().and_then(load_generation_evidence),
        config: config.generation.clone(),
        installed_models,
    })
}

/// Select one already-installed model file for generation. Only a file name
/// from the vault model directory is accepted, so the webview cannot point the
/// runtime at an arbitrary path. The in-memory vault configuration is updated
/// with the file so later saves cannot overwrite the choice.
#[tauri::command]
pub fn generation_select_model(
    vault: State<'_, AppState>,
    file: String,
) -> Result<GenerationStatus, String> {
    vault.with_vault(|state| {
        let config = &mut state.config;
        let name = std::path::Path::new(&file).file_name().ok_or_else(|| {
            khemnora_core::KhemnoraError::Invalid("invalid model file name".to_string())
        })?;
        let path = khemnora_core::embedding_model::models_dir(config).join(name);
        if !path.is_file() {
            return Err(khemnora_core::KhemnoraError::NotFound(format!(
                "model file {}",
                path.display()
            )));
        }
        let stored = path
            .strip_prefix(&config.vault_dir)
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|_| path.clone());
        config.generation.model = None;
        config.generation.model_path = Some(stored.to_string_lossy().into_owned());
        config.save()?;
        Ok(())
    })?;
    status_for(&vault)
}

/// Generate text locally. Streamed fragments arrive on
/// [`GENERATION_TOKEN_EVENT`]; the call resolves with the final outcome.
#[tauri::command]
pub async fn generation_run(
    app: AppHandle,
    state: State<'_, GenerationState>,
    vault: State<'_, AppState>,
    prompt: String,
    config: Option<GenerationConfig>,
) -> Result<GenerationOutcome, String> {
    if prompt.trim().is_empty() {
        return Err("The prompt is empty.".to_string());
    }
    if state
        .running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("A generation is already running.".to_string());
    }
    let running = Arc::clone(&state.running);
    let _guard = RunningGuard(running);

    let stored = vault_config(&vault)?;
    let settings = config.unwrap_or_else(|| stored.generation.clone());
    settings.validate().map_err(|error| error.to_string())?;
    let model = selected_model(&stored)
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            "No generation model is selected. Install a GGUF model and set it in the \
             [generation] configuration, then retry."
                .to_string()
        })?;

    let cancel = CancelToken::new();
    *state
        .cancel
        .lock()
        .map_err(|_| "generation lock poisoned; restart KHEMNORA".to_string())? =
        Some(cancel.clone());

    let token_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let outcome = generate_text(&model, &prompt, &settings, Some(&cancel), |chunk| {
            let _ = token_app.emit(GENERATION_TOKEN_EVENT, chunk.to_string());
        });
        let payload = match &outcome {
            Ok(outcome) => serde_json::json!({ "ok": true, "outcome": outcome }),
            Err(error) => serde_json::json!({ "ok": false, "error": error.to_string() }),
        };
        let _ = app.emit(GENERATION_DONE_EVENT, payload);
        outcome
    })
    .await
    .map_err(|error| format!("generation task failed: {error}"))?;

    if let Ok(mut slot) = state.cancel.lock() {
        *slot = None;
    }
    result.map_err(|error| error.to_string())
}

/// Ask the running generation to stop at its next checkpoint.
#[tauri::command]
pub fn generation_cancel(state: State<'_, GenerationState>) {
    if let Ok(slot) = state.cancel.lock() {
        if let Some(token) = slot.as_ref() {
            token.cancel();
        }
    }
}

/// Load the selected model and prove real inference, storing the evidence.
#[tauri::command]
pub async fn generation_verify(vault: State<'_, AppState>) -> Result<RuntimeEvidence, String> {
    let stored = vault_config(&vault)?;
    let model = selected_model(&stored)
        .filter(|path| path.is_file())
        .ok_or_else(|| "No generation model is selected.".to_string())?;
    let settings = stored.generation.clone();
    tauri::async_runtime::spawn_blocking(move || verify_generation_model(&model, &settings))
        .await
        .map_err(|error| format!("verification task failed: {error}"))
}

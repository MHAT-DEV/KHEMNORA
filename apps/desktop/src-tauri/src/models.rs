//! Desktop bridge for Hugging Face model discovery and user-owned downloads.
//!
//! The user's token never crosses this boundary back to the webview: connect
//! accepts it once, the OS credential store owns it, and every other command
//! returns only a connected/anonymous status.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use khemnora_core::config::Config;
use khemnora_core::model_hub::{
    hf_connect_user, hf_disconnect_user, hf_identity_status, HfClient, HfIdentity, HfModelInfo,
    ModelDownloadNotice, ModelDownloadOutcome, ModelFeature, ModelRecommendation,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::vault::AppState;

pub const MODEL_PROGRESS_EVENT: &str = "model://progress";

/// One download at a time; the token also lets the UI cancel it.
#[derive(Default)]
pub struct ModelDownloadState {
    cancel: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

struct RunningGuard(Arc<AtomicBool>);
impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
pub fn model_recommendations(feature: String) -> Result<ModelRecommendation, String> {
    let feature =
        ModelFeature::parse(&feature).ok_or_else(|| format!("unknown feature `{feature}`"))?;
    let client = HfClient::from_user_identity().map_err(|error| error.to_string())?;
    client
        .recommend(feature, 5)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn model_search(query: String, limit: usize) -> Result<Vec<HfModelInfo>, String> {
    let client = HfClient::from_user_identity().map_err(|error| error.to_string())?;
    client
        .search(&query, limit)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn model_details(repo: String) -> Result<HfModelInfo, String> {
    let client = HfClient::from_user_identity().map_err(|error| error.to_string())?;
    client.details(&repo).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn model_identity_status() -> Result<HfIdentity, String> {
    hf_identity_status().map_err(|error| error.to_string())
}

/// Store the user's own Hugging Face token. The token is written to the OS
/// credential store and never returned to the caller.
#[tauri::command]
pub fn model_connect_identity(token: String) -> Result<HfIdentity, String> {
    hf_connect_user(&token).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn model_disconnect_identity() -> Result<HfIdentity, String> {
    hf_disconnect_user().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn model_installed(vault: State<'_, AppState>) -> Result<Vec<String>, String> {
    let directory = vault
        .vault_dir()
        .ok_or_else(|| "no vault is open".to_string())?;
    let config = Config::load(Some(directory)).map_err(|error| error.to_string())?;
    let mut names: Vec<String> = khemnora_core::embedding_model::installed_models(&config)
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    Ok(names)
}

#[tauri::command]
pub fn model_cancel_download(state: State<'_, ModelDownloadState>) {
    state.cancel.store(true, Ordering::SeqCst);
}

/// Explicit, confirmed download. The transfer runs on the blocking pool and
/// never holds the vault lock; only coalesced notification writes touch it.
#[tauri::command]
pub async fn model_download(
    app: AppHandle,
    state: State<'_, ModelDownloadState>,
    vault: State<'_, AppState>,
    repo: String,
    file: String,
    expected_sha256: Option<String>,
    confirm: bool,
) -> Result<ModelDownloadOutcome, String> {
    if !confirm {
        return Err("The download was not confirmed.".to_string());
    }
    if state
        .running
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("A model download is already running.".to_string());
    }
    let running = Arc::clone(&state.running);
    let cancel = Arc::clone(&state.cancel);
    cancel.store(false, Ordering::SeqCst);
    let vault_directory = vault
        .vault_dir()
        .ok_or_else(|| "no vault is open".to_string())?;

    tauri::async_runtime::spawn_blocking(move || -> Result<ModelDownloadOutcome, String> {
        let _guard = RunningGuard(running);
        let config = Config::load(Some(vault_directory)).map_err(|error| error.to_string())?;
        let client = HfClient::from_user_identity().map_err(|error| error.to_string())?;
        let file_name = file.rsplit('/').next().unwrap_or("model.gguf").to_string();
        let mut notice = ModelDownloadNotice::new(&file_name);

        {
            let vault = app.state::<AppState>();
            let _ = vault.with_vault(|vault| {
                notice.start(&mut vault.store);
                Ok(())
            });
        }

        let mut reporter = |done: u64, total: Option<u64>| {
            if !notice.should_report(done, total) {
                return;
            }
            let _ = app.emit(
                MODEL_PROGRESS_EVENT,
                ModelProgress {
                    downloaded: done,
                    total,
                },
            );
            let vault = app.state::<AppState>();
            let _ = vault.with_vault(|vault| {
                notice.write_progress(&mut vault.store, done, total);
                Ok(())
            });
        };

        let result = client.download(
            &config,
            &repo,
            &file,
            expected_sha256.as_deref(),
            &cancel,
            &mut reporter,
        );
        {
            let vault = app.state::<AppState>();
            let _ = vault.with_vault(|vault| {
                notice.close(&mut vault.store);
                Ok(())
            });
        }
        match result {
            Ok(outcome) => {
                let vault = app.state::<AppState>();
                let _ = vault.with_vault(|vault| {
                    notice.succeeded(
                        &mut vault.store,
                        format!("{file_name} downloaded and verified."),
                    );
                    Ok(())
                });
                Ok(outcome)
            }
            Err(error) => {
                let vault = app.state::<AppState>();
                let _ = vault.with_vault(|vault| {
                    notice.failed(
                        &mut vault.store,
                        format!("{file_name} was not downloaded: {error}"),
                    );
                    Ok(())
                });
                Err(error.to_string())
            }
        }
    })
    .await
    .map_err(|error| format!("the download task failed: {error}"))?
}

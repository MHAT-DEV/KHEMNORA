//! KHEMNORA desktop backend: Tauri commands over the shared Rust core.
//!
//! Commands are thin wrappers around testable modules: [`vault::VaultState`],
//! [`mcp`], [`cli`] and [`diagnostics`]. Every command takes managed state,
//! locks it once and returns `Result<T, String>` with the error rendered as
//! text. Secrets cross this boundary exactly once (client creation/rotation)
//! and are never stored by the backend.

pub mod cli;
pub mod cognitive;
pub mod diagnostics;
pub mod generation;
pub mod knowledge;
pub mod mcp;
pub mod memory_ai;
pub mod model_browser;
pub mod models;
pub mod notifications;
pub mod quality;
pub mod release_trust;
pub mod snap_layout;
pub mod updater;
pub mod vault;
pub mod window_state;

use std::path::PathBuf;

use khemnora_core::organization::{
    Collection, CollectionDeletion, CollectionItems, CollectionMember, CollectionMove,
    CollectionPatch, MembershipView, SavedView, Space, SpaceDeletion, SpacePatch, TagUsage,
};
use khemnora_core::{
    AssembledContext, AuditEntry, BrainRetrievalRequest, BrainRetrievalResult, DiagnosticCheck,
    Document, DocumentView, EngineStatus, Entity, GraphNeighborhood, HandoffPackage, IndexReport,
    KnowledgeEngine, KnowledgeHit, KnowledgePackView, KnowledgeSearchQuery, KnowledgeSearchResult,
    Memory, PinRequest, RecoverySummary, Relationship, RetrievalResult, SourceManifest,
    SourceOperation, SourceRequest, SourceStatusView, Stats, VerificationReport,
};
use tauri::{AppHandle, Manager, State};

use cli::CliPaths;
use mcp::McpService;
use vault::{
    AppConfig, AppState, ContextArgs, EmbeddingInfo, HandoffArgs, MemoryDetail,
    MemoryListFilterArgs, MemoryPatchArgs, NewMemoryArgs, SearchArgs, TimelineArgs, VaultCreation,
    VaultCredential, VaultInfo, VaultLifecycleStatus, VaultRecoveryOutcome,
};

// ------------------------------------------------------------------- helpers

/// Where the CLI may be found and installed for this application instance.
fn cli_paths(app: &AppHandle, state: &AppState) -> CliPaths {
    let app_data_dir = state
        .vault_dir()
        .or_else(|| {
            khemnora_core::Config::load(None)
                .ok()
                .map(|config| config.vault_dir)
        })
        .unwrap_or_else(|| PathBuf::from("."));
    let mut paths = CliPaths::new(app_data_dir);
    paths.bundled_cli = app
        .path()
        .resource_dir()
        .ok()
        .map(|dir| dir.join("binaries").join(cli::CLI_FILE_NAME))
        .filter(|path| path.is_file());
    paths.dev_dirs = development_cli_dirs();
    paths
}

/// Development builds are not installed next to the CLI, so look in the
/// usual Cargo/Tauri output directories. Release builds rely on the bundled
/// resource or the managed install instead.
fn development_cli_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(executable) = std::env::current_exe() {
        if let Some(parent) = executable.parent() {
            dirs.push(parent.to_path_buf());
            if let Some(target) = parent.parent() {
                dirs.push(target.join("release"));
                dirs.push(target.join("debug"));
            }
        }
    }
    if let Ok(current) = std::env::current_dir() {
        for ancestor in current.ancestors().take(4) {
            dirs.push(ancestor.join("target").join("debug"));
            dirs.push(ancestor.join("target").join("release"));
            dirs.push(ancestor.join("dist").join("release"));
        }
    }
    dirs
}

fn app_info(app: &AppHandle, paths: &CliPaths) -> diagnostics::AppInfo {
    diagnostics::AppInfo::new(
        app.package_info().version.to_string(),
        std::env::current_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "unknown".to_string()),
        paths.app_data_dir.to_string_lossy().into_owned(),
    )
}

fn first_cli(paths: &CliPaths) -> Result<cli::CliCandidate, String> {
    cli::discover(paths).into_iter().next().ok_or_else(|| {
        "no `khem` executable was found. Install the CLI first (Integrations → CLI).".to_string()
    })
}

// -------------------------------------------------------------------- vault

#[tauri::command]
fn open_vault(state: State<'_, AppState>, vault_path: Option<String>) -> Result<VaultInfo, String> {
    state.open_vault(vault_path)
}

#[tauri::command]
fn vault_status(
    state: State<'_, AppState>,
    vault_path: Option<String>,
) -> Result<VaultLifecycleStatus, String> {
    state.vault_status(vault_path)
}

#[tauri::command]
fn vault_create_encrypted(
    state: State<'_, AppState>,
    vault_path: Option<String>,
) -> Result<VaultCreation, String> {
    state.create_encrypted_vault(vault_path)
}

#[tauri::command]
fn vault_create_plaintext(
    state: State<'_, AppState>,
    vault_path: Option<String>,
    confirmed: bool,
) -> Result<VaultCreation, String> {
    state.create_plaintext_vault(vault_path, confirmed)
}

#[tauri::command]
fn vault_unlock(
    state: State<'_, AppState>,
    vault_path: Option<String>,
    key: Option<String>,
    credential: VaultCredential,
) -> Result<VaultInfo, String> {
    state.unlock_vault(vault_path, key, credential)
}

#[tauri::command]
fn vault_convert_encrypted(
    state: State<'_, AppState>,
    vault_path: Option<String>,
    confirmed: bool,
) -> Result<VaultCreation, String> {
    state.convert_vault(vault_path, confirmed)
}

#[tauri::command]
fn vault_recover(
    state: State<'_, AppState>,
    vault_path: Option<String>,
) -> Result<VaultRecoveryOutcome, String> {
    state.recover_vault(vault_path)
}

#[tauri::command]
fn vault_info(state: State<'_, AppState>) -> Result<VaultInfo, String> {
    state.with_vault(|vault| vault.info())
}

#[tauri::command]
fn vault_revision(state: State<'_, AppState>) -> Result<vault::VaultRevision, String> {
    state.with_vault(|vault| vault.revision())
}

#[tauri::command]
fn stats(state: State<'_, AppState>) -> Result<Stats, String> {
    state.with_vault(|vault| vault.stats())
}

#[tauri::command]
fn list_memories(
    state: State<'_, AppState>,
    filter: MemoryListFilterArgs,
) -> Result<Vec<Memory>, String> {
    state.with_vault(|vault| vault.list_memories(filter))
}

#[tauri::command]
fn get_memory(state: State<'_, AppState>, id: String) -> Result<MemoryDetail, String> {
    state.with_vault(|vault| vault.get_memory(&id))
}

#[tauri::command]
fn search(state: State<'_, AppState>, args: SearchArgs) -> Result<RetrievalResult, String> {
    state.with_vault(|vault| vault.search(args))
}

#[tauri::command]
fn create_memory(state: State<'_, AppState>, input: NewMemoryArgs) -> Result<Memory, String> {
    state.with_vault(|vault| vault.create_memory(input))
}

#[tauri::command]
fn update_memory(
    state: State<'_, AppState>,
    id: String,
    patch: MemoryPatchArgs,
) -> Result<Memory, String> {
    state.with_vault(|vault| vault.update_memory(&id, patch))
}

#[tauri::command]
fn archive_memory(state: State<'_, AppState>, id: String) -> Result<Memory, String> {
    state.with_vault(|vault| vault.archive_memory(&id))
}

#[tauri::command]
fn delete_memory(state: State<'_, AppState>, id: String, confirm: bool) -> Result<bool, String> {
    state.with_vault(|vault| vault.delete_memory(&id, confirm))
}

#[tauri::command]
fn list_documents(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
) -> Result<Vec<Document>, String> {
    state.with_vault(|vault| vault.list_documents(limit, offset))
}

#[tauri::command]
fn get_document(state: State<'_, AppState>, id: String) -> Result<Option<Document>, String> {
    state.with_vault(|vault| vault.get_document(&id))
}

#[tauri::command]
fn add_document(
    state: State<'_, AppState>,
    title: String,
    content: String,
    origin: Option<String>,
) -> Result<Document, String> {
    state.with_vault(|vault| vault.add_document(title, content, origin))
}

#[tauri::command]
fn list_entities(
    state: State<'_, AppState>,
    limit: usize,
    offset: usize,
) -> Result<Vec<Entity>, String> {
    state.with_vault(|vault| vault.list_entities(limit, offset))
}

#[tauri::command]
fn resolve_entity(
    state: State<'_, AppState>,
    name: String,
    entity_type: String,
) -> Result<Entity, String> {
    state.with_vault(|vault| vault.resolve_entity(name, entity_type))
}

#[tauri::command]
fn graph(
    state: State<'_, AppState>,
    entity_id: String,
    depth: usize,
) -> Result<GraphNeighborhood, String> {
    state.with_vault(|vault| vault.graph(&entity_id, depth))
}

#[tauri::command]
fn relationships(
    state: State<'_, AppState>,
    entity_id: String,
) -> Result<Vec<Relationship>, String> {
    state.with_vault(|vault| vault.relationships(&entity_id))
}

#[tauri::command]
fn relationship_delete(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    state.with_vault(|vault| vault.delete_relationship(&id))
}

#[tauri::command]
fn timeline(state: State<'_, AppState>, args: TimelineArgs) -> Result<Vec<Memory>, String> {
    state.with_vault(|vault| vault.timeline(args))
}

#[tauri::command]
fn list_audit(state: State<'_, AppState>, limit: usize) -> Result<Vec<AuditEntry>, String> {
    state.with_vault(|vault| vault.list_audit(limit))
}

#[tauri::command]
fn assemble_context(
    state: State<'_, AppState>,
    args: ContextArgs,
) -> Result<AssembledContext, String> {
    state.with_vault(|vault| vault.assemble_context(args))
}

#[tauri::command]
fn build_handoff(state: State<'_, AppState>, args: HandoffArgs) -> Result<HandoffPackage, String> {
    state.with_vault(|vault| vault.build_handoff(args))
}

#[tauri::command]
fn reindex(state: State<'_, AppState>, rebuild: bool) -> Result<IndexReport, String> {
    state.with_vault(|vault| vault.reindex(rebuild))
}

#[tauri::command]
fn embedding_info(state: State<'_, AppState>) -> Result<EmbeddingInfo, String> {
    state.with_vault(|vault| vault.embedding_info())
}

#[tauri::command]
fn embedding_configure(state: State<'_, AppState>, path: String) -> Result<IndexReport, String> {
    state.with_vault(|vault| vault.embedding_configure(&path))
}

#[tauri::command]
fn embedding_rebuild(state: State<'_, AppState>) -> Result<IndexReport, String> {
    state.with_vault(|vault| vault.embedding_rebuild())
}

#[tauri::command]
fn retrieval_benchmark(
    state: State<'_, AppState>,
    mode: Option<String>,
    deduplicate: Option<bool>,
    diversify: Option<bool>,
) -> Result<khemnora_core::retrieval_evaluation::RetrievalBenchmarkReport, String> {
    let mode = match mode.as_deref() {
        Some(value) => khemnora_core::retrieval::SearchMode::parse(value)
            .ok_or_else(|| format!("unknown search mode `{value}`"))?,
        None => khemnora_core::retrieval::SearchMode::Hybrid,
    };
    state.with_vault(|vault| {
        vault.retrieval_benchmark(
            mode,
            deduplicate.unwrap_or(false),
            diversify.unwrap_or(false),
        )
    })
}

// --------------------------------------------------------------- organization

#[tauri::command]
fn spaces(state: State<'_, AppState>, include_archived: bool) -> Result<Vec<Space>, String> {
    state.with_vault(|vault| vault.spaces(include_archived))
}

#[tauri::command]
fn space_create(
    state: State<'_, AppState>,
    name: String,
    description: Option<String>,
) -> Result<Space, String> {
    state.with_vault(|vault| vault.space_create(name, description))
}

#[tauri::command]
fn space_update(
    state: State<'_, AppState>,
    id: String,
    patch: SpacePatch,
) -> Result<Space, String> {
    state.with_vault(|vault| vault.space_update(&id, patch))
}

#[tauri::command]
fn space_delete(
    state: State<'_, AppState>,
    id: String,
    confirm: bool,
) -> Result<SpaceDeletion, String> {
    state.with_vault(|vault| vault.space_delete(&id, confirm))
}

#[tauri::command]
fn collections(
    state: State<'_, AppState>,
    space_id: Option<String>,
    include_archived: bool,
) -> Result<Vec<Collection>, String> {
    state.with_vault(|vault| vault.collections(space_id, include_archived))
}

#[tauri::command]
fn collection_create(
    state: State<'_, AppState>,
    space_id: String,
    parent_id: Option<String>,
    name: String,
    description: Option<String>,
) -> Result<Collection, String> {
    state.with_vault(|vault| vault.collection_create(space_id, parent_id, name, description))
}

#[tauri::command]
fn collection_update(
    state: State<'_, AppState>,
    id: String,
    patch: CollectionPatch,
) -> Result<Collection, String> {
    state.with_vault(|vault| vault.collection_update(&id, patch))
}

#[tauri::command]
fn collection_move(
    state: State<'_, AppState>,
    id: String,
    change: CollectionMove,
) -> Result<Collection, String> {
    state.with_vault(|vault| vault.collection_move(&id, change))
}

#[tauri::command]
fn collection_delete(
    state: State<'_, AppState>,
    id: String,
    confirm: bool,
) -> Result<CollectionDeletion, String> {
    state.with_vault(|vault| vault.collection_delete(&id, confirm))
}

#[tauri::command]
fn collection_member_add(
    state: State<'_, AppState>,
    collection_id: String,
    item_kind: String,
    item_id: String,
    primary: bool,
) -> Result<CollectionMember, String> {
    state.with_vault(|vault| {
        vault.collection_member_add(&collection_id, &item_kind, &item_id, primary)
    })
}

#[tauri::command]
fn collection_member_remove(
    state: State<'_, AppState>,
    collection_id: String,
    item_kind: String,
    item_id: String,
) -> Result<bool, String> {
    state.with_vault(|vault| vault.collection_member_remove(&collection_id, &item_kind, &item_id))
}

#[tauri::command]
fn collection_primary_set(
    state: State<'_, AppState>,
    item_kind: String,
    item_id: String,
    collection_id: Option<String>,
) -> Result<(), String> {
    state.with_vault(|vault| vault.collection_primary_set(&item_kind, &item_id, collection_id))
}

#[tauri::command]
fn item_memberships(
    state: State<'_, AppState>,
    item_kind: String,
    item_id: String,
) -> Result<Vec<MembershipView>, String> {
    state.with_vault(|vault| vault.item_memberships(&item_kind, &item_id))
}

#[tauri::command]
fn collection_items(
    state: State<'_, AppState>,
    collection_id: String,
    limit: usize,
    offset: usize,
) -> Result<CollectionItems, String> {
    state.with_vault(|vault| vault.collection_items(&collection_id, limit, offset))
}

#[tauri::command]
fn tags_usage(state: State<'_, AppState>) -> Result<Vec<TagUsage>, String> {
    state.with_vault(|vault| vault.tags_usage())
}

#[tauri::command]
fn tag_rename(state: State<'_, AppState>, from: String, to: String) -> Result<TagUsage, String> {
    state.with_vault(|vault| vault.tag_rename(from, to))
}

#[tauri::command]
fn tag_merge(state: State<'_, AppState>, from: String, into: String) -> Result<TagUsage, String> {
    state.with_vault(|vault| vault.tag_merge(from, into))
}

#[tauri::command]
fn tag_delete(state: State<'_, AppState>, name: String) -> Result<bool, String> {
    state.with_vault(|vault| vault.tag_delete(name))
}

#[tauri::command]
fn saved_views(
    state: State<'_, AppState>,
    scope: Option<String>,
) -> Result<Vec<SavedView>, String> {
    state.with_vault(|vault| vault.saved_views(scope))
}

#[tauri::command]
fn saved_view_create(
    state: State<'_, AppState>,
    name: String,
    scope: String,
    config: serde_json::Value,
) -> Result<SavedView, String> {
    state.with_vault(|vault| vault.saved_view_create(name, scope, config))
}

#[tauri::command]
fn saved_view_update(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    config: Option<serde_json::Value>,
) -> Result<SavedView, String> {
    state.with_vault(|vault| vault.saved_view_update(&id, name, config))
}

#[tauri::command]
fn saved_view_delete(state: State<'_, AppState>, id: String) -> Result<bool, String> {
    state.with_vault(|vault| vault.saved_view_delete(&id))
}

#[tauri::command]
fn app_config(state: State<'_, AppState>) -> Result<AppConfig, String> {
    state.with_vault(|vault| Ok(vault.app_config()))
}

/// The webview reports the maximize button in CSS pixels; the native
/// hit-test works in physical client pixels.
#[tauri::command]
fn set_maximize_button_rect(rect: Option<snap_layout::ButtonRect>) -> Result<(), String> {
    snap_layout::set_button_rect(rect.and_then(snap_layout::to_physical));
    Ok(())
}

#[tauri::command]
fn set_window_theme(window: tauri::Window, theme: String) -> Result<(), String> {
    let theme = match theme.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    window.set_theme(theme).map_err(|error| error.to_string())
}

// ----------------------------------------------------------------------- cli

#[tauri::command]
fn cli_status(app: AppHandle, state: State<'_, AppState>) -> Result<cli::CliStatus, String> {
    Ok(cli::status(&cli_paths(&app, &state)))
}

#[tauri::command]
fn cli_install(
    app: AppHandle,
    state: State<'_, AppState>,
    source: Option<String>,
    force: bool,
) -> Result<cli::CliStatus, String> {
    let paths = cli_paths(&app, &state);
    cli::install(&paths, source.as_deref().map(std::path::Path::new), force)
}

#[tauri::command]
fn cli_add_to_path(app: AppHandle, state: State<'_, AppState>) -> Result<cli::CliStatus, String> {
    cli::add_to_path(&cli_paths(&app, &state))
}

#[tauri::command]
fn cli_remove_from_path(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<cli::CliStatus, String> {
    cli::remove_from_path(&cli_paths(&app, &state))
}

#[tauri::command]
fn cli_verify(app: AppHandle, state: State<'_, AppState>) -> Result<cli::CliVerification, String> {
    Ok(cli::verify(&cli_paths(&app, &state)))
}

// ----------------------------------------------------------------------- mcp

#[tauri::command]
fn mcp_status(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, McpService>,
) -> Result<mcp::McpStatus, String> {
    let paths = cli_paths(&app, &state);
    state.with_vault(|vault| mcp::status(vault, &paths, service.inner()))
}

#[tauri::command]
fn mcp_clients(state: State<'_, AppState>) -> Result<Vec<mcp::McpClientView>, String> {
    state.with_vault(|vault| mcp::list_clients(&vault.store))
}

#[tauri::command]
fn mcp_client_create(
    state: State<'_, AppState>,
    name: String,
    capabilities: Vec<String>,
    expires_at: Option<String>,
    task_scope: Option<String>,
) -> Result<mcp::IssuedMcpClient, String> {
    state.with_vault(|vault| {
        mcp::create_client(
            &mut vault.store,
            &name,
            &capabilities,
            expires_at,
            task_scope,
            vault::DESKTOP_ACTOR,
        )
    })
}

#[tauri::command]
fn mcp_client_rotate(
    state: State<'_, AppState>,
    client: String,
) -> Result<mcp::IssuedMcpClient, String> {
    state.with_vault(|vault| mcp::rotate_client(&mut vault.store, &client, vault::DESKTOP_ACTOR))
}

#[tauri::command]
fn mcp_client_revoke(
    state: State<'_, AppState>,
    client: String,
) -> Result<mcp::McpClientView, String> {
    state.with_vault(|vault| mcp::revoke_client(&mut vault.store, &client, vault::DESKTOP_ACTOR))
}

#[tauri::command]
fn mcp_client_set_capabilities(
    state: State<'_, AppState>,
    client: String,
    capabilities: Vec<String>,
) -> Result<mcp::McpClientView, String> {
    state.with_vault(|vault| {
        mcp::set_client_capabilities(
            &mut vault.store,
            &client,
            &capabilities,
            vault::DESKTOP_ACTOR,
        )
    })
}

#[tauri::command]
fn mcp_settings_get(state: State<'_, AppState>) -> Result<mcp::McpSettingsView, String> {
    state.with_vault(|vault| {
        let (settings, error) = mcp::load_settings(&vault.config.vault_dir);
        Ok(mcp::McpSettingsView { settings, error })
    })
}

#[tauri::command]
fn mcp_settings_save(
    state: State<'_, AppState>,
    settings: mcp::McpSettings,
) -> Result<mcp::McpSettings, String> {
    state.with_vault(|vault| {
        mcp::save_settings(&vault.config.vault_dir, &settings)?;
        Ok(settings)
    })
}

#[tauri::command]
fn mcp_client_config(
    app: AppHandle,
    state: State<'_, AppState>,
    preset: String,
    token: String,
) -> Result<mcp::GeneratedConfig, String> {
    let preset = mcp::ConfigPreset::parse(&preset)
        .ok_or_else(|| format!("unknown configuration preset `{preset}`"))?;
    let paths = cli_paths(&app, &state);
    let cli = first_cli(&paths)?;
    mcp::client_config(preset, std::path::Path::new(&cli.path), &token)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn mcp_service_start(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, McpService>,
    token: String,
) -> Result<mcp::McpServiceView, String> {
    let paths = cli_paths(&app, &state);
    let cli = first_cli(&paths)?;
    let vault_dir = state
        .vault_dir()
        .ok_or_else(|| "no vault is open; call open_vault first".to_string())?;
    service.start(std::path::Path::new(&cli.path), &vault_dir, &token)
}

#[tauri::command]
fn mcp_service_stop(service: State<'_, McpService>) -> Result<mcp::McpServiceView, String> {
    service.stop()
}

#[tauri::command]
fn mcp_service_status(service: State<'_, McpService>) -> Result<mcp::McpServiceView, String> {
    Ok(service.status())
}

#[tauri::command]
fn mcp_diagnostics(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, McpService>,
) -> Result<Vec<DiagnosticCheck>, String> {
    let paths = cli_paths(&app, &state);
    state.with_vault(|vault| Ok(mcp::diagnostics(vault, &paths, service.inner())))
}

// --------------------------------------------------------------- diagnostics

#[tauri::command]
fn system_diagnostics(
    app: AppHandle,
    state: State<'_, AppState>,
    service: State<'_, McpService>,
) -> Result<diagnostics::SystemDiagnostics, String> {
    let paths = cli_paths(&app, &state);
    let info = app_info(&app, &paths);
    state.with_optional_vault(|vault| {
        let vault: Result<&vault::VaultState, String> = match vault {
            Some(vault) => Ok(vault),
            None => Err("no vault is open".to_string()),
        };
        diagnostics::system_diagnostics(info, vault, &paths, service.inner())
    })
}

fn knowledge_engine_for(state: &AppState) -> Result<KnowledgeEngine, String> {
    state
        .vault_dir()
        .map(KnowledgeEngine::for_vault)
        .ok_or_else(|| "no vault is open".to_string())
}

// -------------------------------------------------- read-only knowledge engine

#[tauri::command]
fn knowledge_status(state: State<'_, AppState>) -> Result<EngineStatus, String> {
    knowledge_engine_for(state.inner())?
        .status()
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_sources(
    state: State<'_, AppState>,
    source_id: Option<String>,
) -> Result<Vec<SourceStatusView>, String> {
    knowledge_engine_for(state.inner())?
        .source_status(source_id.as_deref())
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_packs(state: State<'_, AppState>) -> Result<Vec<KnowledgePackView>, String> {
    knowledge_engine_for(state.inner())?
        .list_packs()
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_add_source(
    state: State<'_, AppState>,
    request: SourceRequest,
) -> Result<SourceManifest, String> {
    knowledge_engine_for(state.inner())?
        .add_source(request)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_update_source(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<SourceOperation, String> {
    knowledge_engine_for(state.inner())?
        .update_source(&source_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_pin_source(
    state: State<'_, AppState>,
    source_id: String,
    reference: String,
) -> Result<SourceOperation, String> {
    knowledge_engine_for(state.inner())?
        .pin_source(&source_id, PinRequest { reference })
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_rebuild_source(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<SourceOperation, String> {
    knowledge_engine_for(state.inner())?
        .rebuild_source(&source_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_rollback_source(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<SourceOperation, String> {
    knowledge_engine_for(state.inner())?
        .rollback_source(&source_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_set_source_enabled(
    state: State<'_, AppState>,
    source_id: String,
    enabled: bool,
) -> Result<SourceManifest, String> {
    knowledge_engine_for(state.inner())?
        .set_source_enabled(&source_id, enabled)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_remove_source(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<SourceManifest, String> {
    knowledge_engine_for(state.inner())?
        .remove_source(&source_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_verify_source(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<VerificationReport, String> {
    knowledge_engine_for(state.inner())?
        .verify_source(&source_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_verify_all(state: State<'_, AppState>) -> Result<Vec<VerificationReport>, String> {
    knowledge_engine_for(state.inner())?
        .verify_all()
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_recover(state: State<'_, AppState>) -> Result<RecoverySummary, String> {
    knowledge_engine_for(state.inner())?
        .recover()
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_search(
    state: State<'_, AppState>,
    args: KnowledgeSearchQuery,
) -> Result<KnowledgeSearchResult, String> {
    knowledge_engine_for(state.inner())?
        .search(&args)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_read(
    state: State<'_, AppState>,
    source_id: String,
    path: String,
) -> Result<DocumentView, String> {
    knowledge_engine_for(state.inner())?
        .read_document(&source_id, &path)
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_symbols(
    state: State<'_, AppState>,
    source_id: Option<String>,
    symbol: String,
    limit: Option<usize>,
) -> Result<Vec<KnowledgeHit>, String> {
    knowledge_engine_for(state.inner())?
        .symbol(source_id.as_deref(), &symbol, limit.unwrap_or(20))
        .map_err(|error| error.to_string())
}

#[tauri::command]
fn knowledge_brain_retrieve(
    state: State<'_, AppState>,
    args: BrainRetrievalRequest,
) -> Result<BrainRetrievalResult, String> {
    state.with_vault(|vault| vault.brain_retrieve(args))
}

pub fn run() {
    let app_state = AppState::from_default_vault();
    let vault_open = app_state.is_open();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .manage(McpService::default())
        .manage(models::ModelDownloadState::default())
        .manage(generation::GenerationState::default())
        .manage(memory_ai::MemoryAiState::default())
        .manage(updater::UpdateState::default())
        .setup(move |app| {
            updater::record_startup_health(vault_open);
            // Geometry lives beside the other per-user application config,
            // not inside the vault: it is machine/display specific.
            let config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("khemnora-desktop"));
            app.manage(window_state::WindowStateStore::new(
                config_dir.join(window_state::STATE_FILE),
            ));
            if let Some(window) = app.get_webview_window("main") {
                let maximize =
                    if let Some(store) = app.try_state::<window_state::WindowStateStore>() {
                        window_state::restore(&window, store.inner())
                    } else {
                        false
                    };
                snap_layout::install(&window);
                // The window starts hidden so the restored geometry is the
                // first thing painted; it must always be shown, even if a
                // restore step failed.
                if let Err(error) = window.show() {
                    eprintln!("window: could not show the main window: {error}");
                } else if maximize {
                    window_state::maximize(&window);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            knowledge_brain_retrieve,
            knowledge_status,
            knowledge_sources,
            knowledge_packs,
            knowledge_add_source,
            knowledge_update_source,
            knowledge_pin_source,
            knowledge_rebuild_source,
            knowledge_rollback_source,
            knowledge_set_source_enabled,
            knowledge_remove_source,
            knowledge_verify_source,
            knowledge_verify_all,
            knowledge_recover,
            knowledge_search,
            knowledge_read,
            knowledge_symbols,
            open_vault,
            vault_status,
            vault_create_encrypted,
            vault_create_plaintext,
            vault_unlock,
            vault_convert_encrypted,
            vault_recover,
            vault_info,
            vault_revision,
            stats,
            list_memories,
            get_memory,
            search,
            create_memory,
            update_memory,
            archive_memory,
            delete_memory,
            list_documents,
            get_document,
            add_document,
            list_entities,
            resolve_entity,
            graph,
            relationships,
            relationship_delete,
            timeline,
            list_audit,
            assemble_context,
            build_handoff,
            reindex,
            embedding_info,
            embedding_configure,
            embedding_rebuild,
            spaces,
            space_create,
            space_update,
            space_delete,
            collections,
            collection_create,
            collection_update,
            collection_move,
            collection_delete,
            collection_member_add,
            collection_member_remove,
            collection_primary_set,
            item_memberships,
            collection_items,
            tags_usage,
            tag_rename,
            tag_merge,
            tag_delete,
            saved_views,
            saved_view_create,
            saved_view_update,
            saved_view_delete,
            app_config,
            set_maximize_button_rect,
            set_window_theme,
            cli_status,
            cli_install,
            cli_add_to_path,
            cli_remove_from_path,
            cli_verify,
            mcp_status,
            mcp_clients,
            mcp_client_create,
            mcp_client_rotate,
            mcp_client_revoke,
            mcp_client_set_capabilities,
            mcp_settings_get,
            mcp_settings_save,
            mcp_client_config,
            mcp_service_start,
            mcp_service_stop,
            mcp_service_status,
            mcp_diagnostics,
            system_diagnostics,
            cognitive::cognitive_overview,
            cognitive::working_sessions,
            cognitive::working_session_create,
            cognitive::working_session_close,
            cognitive::working_items,
            cognitive::working_context,
            cognitive::memory_proposals,
            cognitive::proposal_review,
            cognitive::proposal_apply,
            cognitive::proposal_revert,
            cognitive::proposal_history,
            cognitive::autonomy_policies,
            cognitive::autonomy_policy_set,
            cognitive::cognitive_reflect,
            cognitive::cognitive_observe,
            cognitive::memory_feedback,
            cognitive::memory_inspect,
            cognitive::cognitive_decisions,
            cognitive::cognitive_score_weights,
            cognitive::cognitive_score_weights_set,
            cognitive::cognitive_limits,
            cognitive::cognitive_limit_set,
            cognitive::cognitive_limit_delete,
            cognitive::cognitive_feedback_record,
            cognitive::cognitive_feedback_list,
            cognitive::cognitive_feedback_revert,
            cognitive::cognitive_maintenance_create,
            cognitive::cognitive_maintenance_run,
            cognitive::cognitive_maintenance_list,
            cognitive::cognitive_maintenance_cancel,
            cognitive::cognitive_context_package,
            cognitive::memory_intelligence,
            cognitive::retrieval_learning_settings,
            cognitive::retrieval_learning_set_enabled,
            cognitive::retrieval_learning_weights,
            cognitive::retrieval_learning_history,
            cognitive::retrieval_learning_revert,
            cognitive::retrieval_learning_reset,
            cognitive::memory_utility_history,
            cognitive::memory_evolution_run,
            cognitive::memory_evolution_list,
            cognitive::memory_evolution_findings,
            cognitive::runtime_components,
            cognitive::migration_status,
            notifications::notifications_list,
            notifications::notifications_summary,
            notifications::notifications_mark_read,
            notifications::notifications_mark_all_read,
            notifications::notifications_dismiss,
            notifications::notifications_restore,
            notifications::notifications_resolve,
            notifications::notifications_clear,
            notifications::notifications_expire,
            models::model_recommendations,
            models::model_search,
            models::model_details,
            models::model_identity_status,
            models::model_connect_identity,
            models::model_disconnect_identity,
            models::model_installed,
            models::model_download,
            models::model_cancel_download,
            model_browser::model_browser_scan,
            model_browser::model_browser_import,
            model_browser::model_browser_pick,
            generation::generation_status,
            generation::generation_select_model,
            generation::generation_run,
            generation::generation_cancel,
            generation::generation_verify,
            memory_ai::memory_ai_status,
            memory_ai::memory_ai_enrich,
            memory_ai::memory_ai_summarize,
            memory_ai::memory_ai_summarize_text,
            memory_ai::memory_ai_extract,
            memory_ai::memory_ai_capability,
            memory_ai::memory_ai_cancel,
            quality::quality_scan,
            quality::quality_decide,
            quality::quality_decisions,
            quality::quality_reopen,
            quality::quality_unsupersede,
            quality::quality_ai_compare,
            quality::quality_related_memories,
            quality::quality_supersede,
            knowledge::graph_connection,
            knowledge::isolated_memories,
            knowledge::entity_clusters,
            knowledge::entity_memories,
            knowledge::attribute_summary,
            knowledge::list_claims,
            knowledge::claim_history,
            knowledge::explain_claim_pair,
            knowledge::claim_evidence,
            knowledge::explain_claim_confidence,
            knowledge::undo_claim_supersession,
            knowledge::entity_aliases,
            knowledge::add_entity_alias,
            knowledge::remove_entity_alias,
            knowledge::resolve_entity_candidates,
            knowledge::preview_entity_merge,
            knowledge::propose_entity_merge,
            knowledge::consolidation_proposals,
            knowledge::review_entity_merge,
            knowledge::apply_entity_merge,
            knowledge::revert_entity_merge,
            knowledge::entity_merge_history,
            retrieval_benchmark,
            updater::app_version,
            updater::check_update,
            updater::open_releases_page,
            updater::install_update,
            updater::restart_app,
        ])
        .build(tauri::generate_context!())
        .expect("error while building KHEMNORA");
    app.run(|app_handle, event| match event {
        tauri::RunEvent::WindowEvent {
            label,
            event: window_event,
            ..
        } => window_state::track(app_handle, &label, &window_event),
        tauri::RunEvent::ExitRequested { .. } => {
            if let Some(store) = app_handle.try_state::<window_state::WindowStateStore>() {
                store.flush();
            }
        }
        tauri::RunEvent::Exit => {
            // A deliberate quit during the post-update stabilization window
            // must not be mistaken for a crash.
            updater::record_clean_exit();
            if let Some(store) = app_handle.try_state::<window_state::WindowStateStore>() {
                store.flush();
            }
            // The supervised MCP server is a child process: it does not exit
            // with the desktop on its own.
            if let Some(service) = app_handle.try_state::<McpService>() {
                let _ = service.stop();
            }
        }
        _ => {}
    });
}

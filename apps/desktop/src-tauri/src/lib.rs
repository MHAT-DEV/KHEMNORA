//! KHEMNORA desktop backend: Tauri commands over the shared Rust core.
//!
//! Commands are thin wrappers around [`vault::VaultState`]; the vault logic
//! lives in `vault.rs` so it can be tested without Tauri. Every command takes
//! the shared [`vault::AppState`], locks it once and returns
//! `Result<T, String>` with the core error rendered as text.

pub mod updater;
pub mod vault;

use khemnora_core::{
    AssembledContext, AuditEntry, Document, Entity, GraphNeighborhood, HandoffPackage, IndexReport,
    Memory, Relationship, RetrievalResult, Stats,
};
use tauri::State;

use vault::{
    AppConfig, AppState, ContextArgs, HandoffArgs, MemoryDetail, MemoryListFilterArgs,
    MemoryPatchArgs, NewMemoryArgs, SearchArgs, TimelineArgs, VaultInfo,
};

#[tauri::command]
fn open_vault(state: State<'_, AppState>, vault_path: Option<String>) -> Result<VaultInfo, String> {
    state.open_vault(vault_path)
}

#[tauri::command]
fn vault_info(state: State<'_, AppState>) -> Result<VaultInfo, String> {
    state.with_vault(|vault| vault.info())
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
fn app_config(state: State<'_, AppState>) -> Result<AppConfig, String> {
    state.with_vault(|vault| Ok(vault.app_config()))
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

pub fn run() {
    let app_state = AppState::from_default_vault();
    let vault_open = app_state.is_open();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(app_state)
        .manage(updater::UpdateState::default())
        .setup(move |_app| {
            updater::record_startup_health(vault_open);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_vault,
            vault_info,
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
            timeline,
            list_audit,
            assemble_context,
            build_handoff,
            reindex,
            app_config,
            set_window_theme,
            updater::app_version,
            updater::check_update,
            updater::install_update,
            updater::restart_app,
        ])
        .build(tauri::generate_context!())
        .expect("error while building KHEMNORA");
    app.run(|_app, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            // A deliberate quit during the post-update stabilization window
            // must not be mistaken for a crash.
            updater::record_clean_exit();
        }
    });
}

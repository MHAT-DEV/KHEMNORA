//! Runtime component inventory and cached readiness checks.
//!
//! This is the first-run and diagnostics seam shared by the CLI, MCP and the
//! desktop. It reports what is available, what is optional and what is missing;
//! it never installs or downloads anything. Results are cached in the existing
//! `cognitive_settings` table under a fingerprint of the configuration,
//! component versions and files that were checked. A transient error is never
//! cached as success, and `refresh` bypasses the cache.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::db::Store;
use crate::embedding::Embedder;
use crate::embedding_model::EmbeddingPlan;
use crate::error::Result;
use crate::now_rfc3339;

const CACHE_KEY: &str = "component_status_cache";

/// Readiness of one component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentState {
    /// Present and usable.
    Ready,
    /// Usable with a documented fallback (for example hashing embeddings).
    Fallback,
    /// Required for the current operation but absent.
    Missing,
    /// Optional and intentionally not configured.
    NotConfigured,
    /// Present but failed a check.
    Error,
}

impl ComponentState {
    pub fn as_str(self) -> &'static str {
        match self {
            ComponentState::Ready => "ready",
            ComponentState::Fallback => "fallback",
            ComponentState::Missing => "missing",
            ComponentState::NotConfigured => "not_configured",
            ComponentState::Error => "error",
        }
    }

    fn is_blocking(self) -> bool {
        matches!(self, ComponentState::Missing | ComponentState::Error)
    }
}

/// One reported component.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentStatus {
    pub id: String,
    pub name: String,
    /// Required components block normal operation when missing.
    pub required: bool,
    pub status: ComponentState,
    pub detail: String,
    /// Actionable next step, when one exists.
    pub action: Option<String>,
}

impl ComponentStatus {
    fn new(
        id: &str,
        name: &str,
        required: bool,
        status: ComponentState,
        detail: impl Into<String>,
        action: Option<&str>,
    ) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            required,
            status,
            detail: detail.into(),
            action: action.map(str::to_string),
        }
    }
}

/// Overall readiness of the installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentOverall {
    Ready,
    Degraded,
    Blocked,
}

/// Complete cached report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentReport {
    pub generated_at: String,
    pub vault: String,
    pub schema_version: i64,
    pub latest_schema_version: i64,
    /// True when the values came from the validated cache.
    pub cached: bool,
    pub fingerprint: String,
    pub overall: ComponentOverall,
    pub required_missing: Vec<String>,
    pub components: Vec<ComponentStatus>,
}

fn file_stamp(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(metadata) => {
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis())
                .unwrap_or(0);
            format!("{}:{modified}", metadata.len())
        }
        Err(_) => "missing".to_string(),
    }
}

fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

fn count(store: &Store, sql: &str) -> Result<i64> {
    Ok(store.conn.query_row(sql, [], |row| row.get::<_, i64>(0))?)
}

/// Cheap GGUF header check: existence, non-empty and the magic bytes.
fn model_file_health(path: &Path) -> (ComponentState, String) {
    use std::io::Read;

    if !path.is_file() {
        return (
            ComponentState::Missing,
            format!("model file not found at {}", path.display()),
        );
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            return (
                ComponentState::Error,
                format!("cannot read model file {}: {error}", path.display()),
            )
        }
    };
    if metadata.len() < 4 {
        return (
            ComponentState::Error,
            "model file is too small to be a GGUF file".to_string(),
        );
    }
    let mut magic = [0u8; 4];
    match fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic)) {
        Ok(()) if &magic == b"GGUF" => (
            ComponentState::Ready,
            format!(
                "{} ({:.1} MB)",
                path.display(),
                metadata.len() as f64 / 1_048_576.0
            ),
        ),
        Ok(()) => (
            ComponentState::Error,
            format!("{} is not a GGUF file", path.display()),
        ),
        Err(error) => (
            ComponentState::Error,
            format!("cannot read {}: {error}", path.display()),
        ),
    }
}

fn fingerprint(store: &Store, config: Option<&Config>, embedder: Option<&dyn Embedder>) -> String {
    let database = store
        .path()
        .map(|path| format!("{}:{}", path.display(), file_stamp(path)))
        .unwrap_or_else(|| "memory".to_string());
    let schema = store.schema_version().unwrap_or(0);
    let mcp_clients = count(store, "SELECT COUNT(*) FROM mcp_clients").unwrap_or(0);
    let mut parts = vec![
        format!("version:{}", env!("CARGO_PKG_VERSION")),
        format!("database:{database}"),
        format!("schema:{schema}"),
        format!("mcp_clients:{mcp_clients}"),
    ];
    if let Some(config) = config {
        let plan = EmbeddingPlan::resolve(config);
        parts.push(format!("vault:{}", config.vault_dir.display()));
        parts.push(format!(
            "embedding:{}:{}:{}",
            plan.provider.as_str(),
            plan.model,
            plan.model_path
                .as_deref()
                .map(|path| format!("{}:{}", path.display(), file_stamp(path)))
                .unwrap_or_else(|| "none".to_string())
        ));
        parts.push(format!(
            "ai:{}",
            config
                .ai
                .as_ref()
                .map(|ai| format!("{}:{}:{}", ai.provider, ai.base_url, ai.model))
                .unwrap_or_else(|| "none".to_string())
        ));
        parts.push(format!(
            "api_key:{}",
            std::env::var("KHEMNORA_API_KEY")
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
        ));
    }
    if let Some(embedder) = embedder {
        parts.push(format!(
            "embedder:{}:{}:{}",
            embedder.model_id(),
            embedder.is_neural(),
            embedder.dimensions()
        ));
    }
    sha256_hex(&parts.join("|"))
}

/// Inspect components, reusing a validated cache unless `refresh` is set.
pub fn component_status(
    store: &mut Store,
    config: Option<&Config>,
    embedder: Option<&dyn Embedder>,
    refresh: bool,
) -> Result<ComponentReport> {
    let known_fingerprint = fingerprint(store, config, embedder);
    if !refresh {
        if let Some(cached) = store.cognitive_setting(CACHE_KEY)? {
            if cached["fingerprint"].as_str() == Some(known_fingerprint.as_str()) {
                if let Ok(mut report) =
                    serde_json::from_value::<ComponentReport>(cached["report"].clone())
                {
                    report.cached = true;
                    return Ok(report);
                }
            }
        }
    }

    let status = store.migration_status()?;
    let mut components = Vec::new();
    components.push(ComponentStatus::new(
        "core_runtime",
        "Core runtime",
        true,
        ComponentState::Ready,
        format!("KHEMNORA {}", env!("CARGO_PKG_VERSION")),
        None,
    ));

    let (vault_state, vault_detail, vault_action) = if status.database_is_newer {
        (
            ComponentState::Error,
            format!(
                "vault schema v{} is newer than this build (v{})",
                status.current_version, status.latest_version
            ),
            Some("upgrade KHEMNORA"),
        )
    } else if status.history_gap {
        (
            ComponentState::Error,
            "migration history has a gap".to_string(),
            Some("restore a backup or run `khem vault verify`"),
        )
    } else if !status.pending.is_empty() {
        (
            ComponentState::Missing,
            format!(
                "{} migration(s) pending: {}",
                status.pending.len(),
                status
                    .pending
                    .iter()
                    .map(|migration| migration.version.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some("khem init"),
        )
    } else {
        (
            ComponentState::Ready,
            format!("schema v{} is current", status.current_version),
            None,
        )
    };
    components.push(ComponentStatus::new(
        "vault_database",
        "Vault database",
        true,
        vault_state,
        vault_detail,
        vault_action,
    ));

    let plan = config.map(EmbeddingPlan::resolve);
    let (embedding_state, embedding_detail, embedding_action) = match &plan {
        Some(plan) if plan.unavailable.is_none() => (
            ComponentState::Ready,
            format!("{} provider, model {}", plan.provider.as_str(), plan.model),
            None,
        ),
        Some(plan) => (
            ComponentState::Fallback,
            plan.unavailable
                .clone()
                .unwrap_or_else(|| "lexical hashing fallback".to_string()),
            Some("khem embeddings models"),
        ),
        None => match embedder {
            Some(embedder) if embedder.is_neural() => (
                ComponentState::Ready,
                format!("neural model {}", embedder.model_id()),
                None,
            ),
            Some(embedder) => (
                ComponentState::Fallback,
                format!("hashing fallback {}", embedder.model_id()),
                None,
            ),
            None => (
                ComponentState::Fallback,
                "no embedding provider inspected".to_string(),
                None,
            ),
        },
    };
    components.push(ComponentStatus::new(
        "embedding_runtime",
        "Embedding runtime",
        false,
        embedding_state,
        embedding_detail,
        embedding_action,
    ));

    let model_configured = config
        .map(|config| {
            config.embedding.model_path.is_some()
                || config
                    .embedding
                    .model
                    .as_deref()
                    .is_some_and(|model| !model.trim().is_empty())
        })
        .unwrap_or(false);
    let (model_state, model_detail, model_action) =
        match plan.as_ref().and_then(|plan| plan.model_path.as_deref()) {
            Some(path) if path.is_file() => {
                let (state, detail) = model_file_health(path);
                (state, detail, Some("khem embeddings models"))
            }
            Some(path) if !model_configured => (
                ComponentState::NotConfigured,
                format!(
                    "no embedding model installed{}; lexical hashing is used",
                    if path.exists() {
                        format!(" in {}", path.display())
                    } else {
                        String::new()
                    }
                ),
                Some("khem embeddings pull <model>"),
            ),
            Some(path) => (
                ComponentState::Missing,
                format!("configured model is absent at {}", path.display()),
                Some("khem embeddings pull <model>"),
            ),
            None => (
                ComponentState::NotConfigured,
                "no embedding model installed; lexical hashing is used".to_string(),
                Some("khem embeddings pull <model>"),
            ),
        };
    components.push(ComponentStatus::new(
        "embedding_model",
        "Embedding model",
        false,
        model_state,
        model_detail,
        model_action,
    ));

    let mcp_clients = count(store, "SELECT COUNT(*) FROM mcp_clients")?;
    components.push(ComponentStatus::new(
        "mcp_configuration",
        "MCP configuration",
        false,
        if mcp_clients > 0 {
            ComponentState::Ready
        } else {
            ComponentState::NotConfigured
        },
        format!("{mcp_clients} registered MCP client(s)"),
        Some("khem auth client create --name <name> --capabilities read,search"),
    ));

    let active = count(
        store,
        "SELECT COUNT(*) FROM memories WHERE archived_at IS NULL",
    )?;
    let indexed = count(store, "SELECT COUNT(*) FROM memory_fts")?;
    let embedded = count(store, "SELECT COUNT(*) FROM memory_embeddings")?;
    components.push(ComponentStatus::new(
        "search_index",
        "Search indexes",
        false,
        if indexed >= active && embedded >= active {
            ComponentState::Ready
        } else {
            ComponentState::Missing
        },
        format!("{indexed}/{active} FTS rows, {embedded}/{active} embedding rows"),
        Some("khem index maintain"),
    ));

    let entities = count(store, "SELECT COUNT(*) FROM entities")?;
    let relations = count(store, "SELECT COUNT(*) FROM relationships")?;
    let ann = count(store, "SELECT COALESCE(MAX(vector_count), 0) FROM ann_meta")?;
    components.push(ComponentStatus::new(
        "knowledge_graph",
        "Knowledge graph",
        false,
        ComponentState::Ready,
        format!("{entities} entities, {relations} relationships, {ann} ANN vectors"),
        None,
    ));

    let (ai_state, ai_detail, ai_action) = match config.and_then(|config| config.ai.as_ref()) {
        Some(ai) => {
            let key_present = std::env::var("KHEMNORA_API_KEY")
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false);
            if key_present {
                (
                    ComponentState::Ready,
                    format!("{} at {} ({})", ai.provider, ai.base_url, ai.model),
                    None,
                )
            } else {
                (
                    ComponentState::Missing,
                    "AI provider configured but KHEMNORA_API_KEY is not set".to_string(),
                    Some("set KHEMNORA_API_KEY"),
                )
            }
        }
        None => (
            ComponentState::NotConfigured,
            "no optional AI provider configured".to_string(),
            Some("configure [ai] in config.toml"),
        ),
    };
    components.push(ComponentStatus::new(
        "ai_provider",
        "Optional AI provider",
        false,
        ai_state,
        ai_detail,
        ai_action,
    ));

    components.push(ComponentStatus::new(
        "desktop_integration",
        "Desktop integration",
        false,
        ComponentState::NotConfigured,
        "installer-owned; the desktop app reports its own window state".to_string(),
        Some("install the KHEMNORA desktop package"),
    ));

    let required_missing: Vec<String> = components
        .iter()
        .filter(|component| component.required && component.status.is_blocking())
        .map(|component| component.id.clone())
        .collect();
    let overall = if !required_missing.is_empty() {
        ComponentOverall::Blocked
    } else if components.iter().any(|component| {
        !component.required
            && matches!(
                component.status,
                ComponentState::Missing | ComponentState::Error
            )
    }) {
        ComponentOverall::Degraded
    } else {
        ComponentOverall::Ready
    };
    let report = ComponentReport {
        generated_at: now_rfc3339(),
        vault: store
            .path()
            .map(|path| path.display().to_string())
            .or_else(|| config.map(|config| config.vault_dir.display().to_string()))
            .unwrap_or_default(),
        schema_version: status.current_version,
        latest_schema_version: status.latest_version,
        cached: false,
        fingerprint: known_fingerprint,
        overall,
        required_missing,
        components,
    };

    // Cache only complete checks. A transient filesystem/database error is
    // reported now and retried next time instead of being remembered.
    if !report
        .components
        .iter()
        .any(|component| component.status == ComponentState::Error)
    {
        let cache = json!({ "fingerprint": report.fingerprint, "report": report });
        store.conn.execute(
            "INSERT INTO cognitive_settings (key, value_json, updated_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, \
             updated_at = excluded.updated_at",
            rusqlite::params![CACHE_KEY, serde_json::to_string(&cache)?, now_rfc3339()],
        )?;
    }
    Ok(report)
}

/// Human-readable checklist lines for first-run output.
pub fn progress_lines(report: &ComponentReport) -> Vec<String> {
    report
        .components
        .iter()
        .map(|component| {
            let mark = match component.status {
                ComponentState::Ready => "ok",
                ComponentState::Fallback => "fallback",
                ComponentState::Missing => "missing",
                ComponentState::NotConfigured => "optional",
                ComponentState::Error => "error",
            };
            format!(
                "[{mark}] {} - {}{}",
                component.name,
                component.detail,
                component
                    .action
                    .as_ref()
                    .map(|action| format!(" (next: {action})"))
                    .unwrap_or_default()
            )
        })
        .collect()
}

/// Component ids grouped for a compact JSON first-run payload.
pub fn component_summary(report: &ComponentReport) -> BTreeMap<String, String> {
    report
        .components
        .iter()
        .map(|component| (component.id.clone(), component.status.as_str().to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedding::HashingEmbedder;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    fn test_config() -> Config {
        Config {
            vault_dir: std::path::PathBuf::from("C:/KHEMNORA-test"),
            default_actor: "test".to_string(),
            ai: None,
            embedding: Default::default(),
            generation: Default::default(),
        }
    }

    #[test]
    fn report_is_complete_and_cached_only_after_success() {
        let mut store = store();
        let config = test_config();
        let first = component_status(&mut store, Some(&config), None, false).unwrap();
        assert!(!first.cached);
        assert_eq!(first.schema_version, first.latest_schema_version);
        for id in [
            "core_runtime",
            "vault_database",
            "embedding_runtime",
            "embedding_model",
            "mcp_configuration",
            "search_index",
            "knowledge_graph",
            "ai_provider",
        ] {
            assert!(
                first.components.iter().any(|component| component.id == id),
                "missing component {id}"
            );
        }
        let second = component_status(&mut store, Some(&config), None, false).unwrap();
        assert!(second.cached);
        assert_eq!(second.components, first.components);
        let refreshed = component_status(&mut store, Some(&config), None, true).unwrap();
        assert!(!refreshed.cached);
    }

    #[test]
    fn configured_ai_without_key_is_reported_missing() {
        let mut store = store();
        let mut config = test_config();
        config.ai = Some(crate::config::AiConfig {
            provider: "openai-compatible".to_string(),
            base_url: "http://localhost:11434/v1".to_string(),
            model: "local".to_string(),
        });
        if std::env::var("KHEMNORA_API_KEY").is_ok() {
            return;
        }
        let report = component_status(&mut store, Some(&config), None, true).unwrap();
        let ai = report
            .components
            .iter()
            .find(|component| component.id == "ai_provider")
            .unwrap();
        assert_eq!(ai.status, ComponentState::Missing);
        assert!(report.overall != ComponentOverall::Blocked);
    }

    #[test]
    fn embedder_only_probe_works_without_config() {
        let mut store = store();
        let embedder = HashingEmbedder::default();
        let report = component_status(&mut store, None, Some(&embedder), true).unwrap();
        let runtime = report
            .components
            .iter()
            .find(|component| component.id == "embedding_runtime")
            .unwrap();
        assert_eq!(runtime.status, ComponentState::Fallback);
    }

    #[test]
    fn progress_lines_name_every_component() {
        let mut store = store();
        let report = component_status(&mut store, None, None, true).unwrap();
        let lines = progress_lines(&report);
        assert_eq!(lines.len(), report.components.len());
        assert!(lines.iter().any(|line| line.contains("Vault database")));
        assert_eq!(component_summary(&report).len(), report.components.len());
    }

    #[test]
    fn model_file_check_reads_only_the_header() {
        let dir = tempfile::TempDir::new().unwrap();
        let good = dir.path().join("good.gguf");
        std::fs::write(&good, b"GGUF\x00\x00\x00\x00").unwrap();
        assert_eq!(model_file_health(&good).0, ComponentState::Ready);

        let bad = dir.path().join("bad.gguf");
        std::fs::write(&bad, b"not a model").unwrap();
        assert_eq!(model_file_health(&bad).0, ComponentState::Error);

        let missing = dir.path().join("missing.gguf");
        assert_eq!(model_file_health(&missing).0, ComponentState::Missing);
    }
}

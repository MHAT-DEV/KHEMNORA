use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::embedding_model::EmbeddingConfig;
use crate::error::{KhemnoraError, Result};

pub const CONFIG_FILE_NAME: &str = "config.toml";
pub const DATABASE_FILE_NAME: &str = "khemnora.db";
pub const VAULT_ENV_VAR: &str = "KHEMNORA_VAULT";

/// Vault configuration. The vault directory owns the database and config file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    pub vault_dir: PathBuf,
    #[serde(default = "default_actor")]
    pub default_actor: String,
    /// Optional AI provider settings. Credentials are never stored here.
    #[serde(default)]
    pub ai: Option<AiConfig>,
    /// Local embedding provider settings. Absent means automatic selection.
    #[serde(default)]
    pub embedding: EmbeddingConfig,
    /// Local text generation settings. Absent means runtime defaults.
    #[serde(default)]
    pub generation: crate::generation::GenerationConfig,
}

/// Optional OpenAI-compatible AI provider configuration.
///
/// `base_url` points at an OpenAI-compatible endpoint (OpenAI, Ollama, LM Studio,
/// vLLM...). The API key is read from `KHEMNORA_API_KEY` at runtime, never from
/// this file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "default_ai_provider")]
    pub provider: String,
    pub base_url: String,
    pub model: String,
}

fn default_ai_provider() -> String {
    "openai-compatible".to_string()
}

fn default_actor() -> String {
    "cli".to_string()
}

impl Config {
    /// Platform default vault directory: `%APPDATA%\KHEMNORA` on Windows.
    pub fn default_vault() -> PathBuf {
        if let Ok(value) = env::var(VAULT_ENV_VAR) {
            let value = value.trim();
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
        if let Ok(appdata) = env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return PathBuf::from(appdata).join("KHEMNORA");
            }
        }
        PathBuf::from(".khemnora")
    }

    /// Load configuration from the vault, falling back to defaults when no file exists.
    pub fn load(vault_override: Option<PathBuf>) -> Result<Self> {
        let vault_dir = vault_override.unwrap_or_else(Self::default_vault);
        Self::load_from_dir(vault_dir)
    }

    pub fn load_from_dir(vault_dir: PathBuf) -> Result<Self> {
        let path = vault_dir.join(CONFIG_FILE_NAME);
        if path.exists() {
            let text = fs::read_to_string(&path)?;
            let mut config: Config = toml::from_str(&text)
                .map_err(|err| KhemnoraError::Config(format!("{}: {err}", path.display())))?;
            // The directory containing the config file is authoritative.
            config.vault_dir = vault_dir;
            Ok(config)
        } else {
            Ok(Config {
                vault_dir,
                default_actor: default_actor(),
                ai: None,
                embedding: EmbeddingConfig::default(),
                generation: Default::default(),
            })
        }
    }

    pub fn config_path(&self) -> PathBuf {
        self.vault_dir.join(CONFIG_FILE_NAME)
    }

    pub fn database_path(&self) -> PathBuf {
        self.vault_dir.join(DATABASE_FILE_NAME)
    }

    /// Dedicated read-only knowledge engine root. It lives next to the vault
    /// database but has its own lifecycle, snapshots and read-only connections.
    pub fn knowledge_dir(&self) -> PathBuf {
        self.vault_dir.join("knowledge-engine")
    }

    /// Persist the configuration, creating the vault directory if needed.
    ///
    /// The file is written to a sibling temporary file and renamed into place,
    /// so a crash mid-write cannot leave a truncated `config.toml`.
    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(&self.vault_dir)?;
        let text = toml::to_string_pretty(self)
            .map_err(|err| KhemnoraError::Config(format!("cannot serialize config: {err}")))?;
        let path = self.config_path();
        let temp = path.with_extension("toml.tmp");
        fs::write(&temp, text)?;
        if let Err(err) = fs::rename(&temp, &path) {
            let _ = fs::remove_file(&temp);
            return Err(err.into());
        }
        Ok(())
    }

    /// True when the vault already has a database file.
    pub fn is_initialized(&self) -> bool {
        self.database_path().exists()
    }
}

/// Resolve the vault directory from an explicit path or environment/default.
pub fn resolve_vault(explicit: Option<&Path>) -> PathBuf {
    match explicit {
        Some(path) => path.to_path_buf(),
        None => Config::default_vault(),
    }
}

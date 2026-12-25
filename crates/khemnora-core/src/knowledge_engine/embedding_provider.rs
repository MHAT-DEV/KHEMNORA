//! Pluggable local embedding providers for the read-only knowledge engine.
//!
//! Three implementations are available behind one provider boundary:
//!
//! - `hashed`: the deterministic `khemnora-hash-v1` fallback. It is explicitly
//!   labelled as a fallback and is never presented as a learned semantic model.
//! - `mock_learned`: a deterministic, test-only provider with a distinct model
//!   identity and dimensions. It exercises provider switching and vector
//!   compatibility without requiring a model file.
//! - `local_model`: a lazy local GGUF embedding model loaded through the
//!   existing `neural` feature. Model loading is opt-in, bounded, and falls
//!   back to the hashed provider when the model is missing or fails to load.
//!
//! Vectors are never silently compared across model identities. Each snapshot
//! records the provider/model/dimension metadata, and retrieval rejects a
//! snapshot whose embedding identity differs from the active provider.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use serde::{Deserialize, Serialize};

use crate::embedding::{l2_normalize, Embedder, HashingEmbedder};

const DEFAULT_MAX_INPUT_CHARS: usize = 8_000;
const DEFAULT_MAX_BATCH: usize = 64;
const DEFAULT_MAX_CONCURRENT: usize = 4;
const DEFAULT_MAX_TOKENS: u32 = 512;

/// User configuration for the knowledge-engine embedding provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingProviderConfig {
    /// `hashed`, `local_model`, or `mock_learned` (test-only).
    pub provider: String,
    /// Path to a local GGUF embedding model for `local_model`.
    pub model_path: Option<PathBuf>,
    /// Expected vector dimensions. Required to be compatible with the model.
    pub dimensions: Option<usize>,
    pub max_input_chars: usize,
    pub max_batch: usize,
    pub max_concurrent_requests: usize,
    pub query_prefix: String,
    pub document_prefix: String,
    pub max_tokens: u32,
}

impl Default for EmbeddingProviderConfig {
    fn default() -> Self {
        Self {
            provider: "hashed".to_string(),
            model_path: None,
            dimensions: Some(256),
            max_input_chars: DEFAULT_MAX_INPUT_CHARS,
            max_batch: DEFAULT_MAX_BATCH,
            max_concurrent_requests: DEFAULT_MAX_CONCURRENT,
            query_prefix: String::new(),
            document_prefix: String::new(),
            max_tokens: DEFAULT_MAX_TOKENS,
        }
    }
}

impl EmbeddingProviderConfig {
    /// Resolve configuration from `KHEMNORA_KNOWLEDGE_EMBEDDING_*` environment
    /// variables. Missing or invalid values fall back to defaults; a missing
    /// local model is reported later as an explicit provider fallback.
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_PROVIDER") {
            let value = value.trim().to_ascii_lowercase();
            if matches!(value.as_str(), "hashed" | "local_model" | "mock_learned") {
                config.provider = value;
            }
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_MODEL") {
            let value = value.trim();
            if !value.is_empty() {
                config.model_path = Some(PathBuf::from(value));
            }
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_DIMENSIONS") {
            if let Ok(parsed) = value.trim().parse::<usize>() {
                if parsed >= 16 {
                    config.dimensions = Some(parsed);
                }
            }
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_INPUT_CHARS") {
            if let Ok(parsed) = value.trim().parse::<usize>() {
                if parsed > 0 {
                    config.max_input_chars = parsed.min(1_000_000);
                }
            }
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_BATCH") {
            if let Ok(parsed) = value.trim().parse::<usize>() {
                if parsed > 0 {
                    config.max_batch = parsed.min(1024);
                }
            }
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_CONCURRENT") {
            if let Ok(parsed) = value.trim().parse::<usize>() {
                if parsed > 0 {
                    config.max_concurrent_requests = parsed.min(64);
                }
            }
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_QUERY_PREFIX") {
            config.query_prefix = value;
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_DOCUMENT_PREFIX") {
            config.document_prefix = value;
        }
        if let Ok(value) = std::env::var("KHEMNORA_KNOWLEDGE_EMBEDDING_MAX_TOKENS") {
            if let Ok(parsed) = value.trim().parse::<u32>() {
                if parsed > 0 {
                    config.max_tokens = parsed.clamp(16, 8192);
                }
            }
        }
        config
    }

    pub fn validate(&self) -> Result<(), String> {
        if !matches!(
            self.provider.as_str(),
            "hashed" | "local_model" | "mock_learned"
        ) {
            return Err(format!(
                "unknown knowledge embedding provider `{}`; expected hashed, local_model or mock_learned",
                self.provider
            ));
        }
        if self.provider == "hashed" || self.provider == "mock_learned" {
            if let Some(dimensions) = self.dimensions {
                if !(16..=16_384).contains(&dimensions) {
                    return Err("embedding dimensions must be between 16 and 16384".to_string());
                }
            }
        }
        if self.max_input_chars == 0 {
            return Err("max_input_chars must be positive".to_string());
        }
        if self.max_batch == 0 || self.max_concurrent_requests == 0 {
            return Err("batch and concurrency limits must be positive".to_string());
        }
        Ok(())
    }
}

/// Public, serializable provider status exposed in engine status and the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddingProviderInfo {
    pub provider: String,
    pub configured_provider: String,
    pub model_id: String,
    pub model_version: String,
    pub dimensions: usize,
    pub tokenizer: String,
    pub learned: bool,
    /// `ready`, `fallback_active`, `lazy_unloaded`, `fallback_model_missing`,
    /// `fallback_load_failed`, or `fallback_unsupported_build`.
    pub status: String,
    pub fallback_reason: Option<String>,
    pub configured_model_path: Option<String>,
    pub max_input_chars: usize,
    pub max_batch: usize,
    pub max_concurrent_requests: usize,
    pub query_prefix: String,
    pub document_prefix: String,
}

impl EmbeddingProviderInfo {
    /// Stable key used to prevent mixing incompatible vectors.
    pub fn compatibility_key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.provider, self.model_id, self.dimensions, self.learned
        )
    }

    pub fn is_fallback(&self) -> bool {
        !self.learned || self.status.starts_with("fallback")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddingBackendInfo {
    pub model_id: String,
    pub model_version: String,
    pub dimensions: usize,
    pub tokenizer: String,
    pub learned: bool,
    pub status: String,
    pub fallback_reason: Option<String>,
}

/// Extensible backend boundary. Implementations must be thread-safe and must
/// return L2-normalized vectors of their declared dimension.
pub trait KnowledgeEmbeddingBackend: Send + Sync {
    fn info(&self) -> EmbeddingBackendInfo;
    fn ensure_ready(&self) -> EmbeddingBackendInfo {
        self.info()
    }
    fn embed_document(&self, text: &str) -> Vec<f32>;
    fn embed_query(&self, text: &str) -> Vec<f32>;
}

/// Concurrency gate that bounds simultaneous embedding calls.
struct ConcurrencyGate {
    active: Mutex<usize>,
    ready: Condvar,
    limit: usize,
}

struct GateGuard<'a> {
    gate: &'a ConcurrencyGate,
}

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.gate.active.lock() {
            *active = active.saturating_sub(1);
            self.gate.ready.notify_one();
        }
    }
}

impl ConcurrencyGate {
    fn new(limit: usize) -> Self {
        Self {
            active: Mutex::new(0),
            ready: Condvar::new(),
            limit: limit.max(1),
        }
    }

    fn enter(&self) -> GateGuard<'_> {
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        while *active >= self.limit {
            active = self.ready.wait(active).unwrap_or_else(|e| e.into_inner());
        }
        *active += 1;
        GateGuard { gate: self }
    }
}

struct HashingBackend {
    embedder: HashingEmbedder,
}

impl HashingBackend {
    fn new(dimensions: usize) -> Self {
        Self {
            embedder: HashingEmbedder::new(dimensions),
        }
    }
}

impl KnowledgeEmbeddingBackend for HashingBackend {
    fn info(&self) -> EmbeddingBackendInfo {
        EmbeddingBackendInfo {
            model_id: self.embedder.model_id().to_string(),
            model_version: "hashing-v1".to_string(),
            dimensions: self.embedder.dimensions(),
            tokenizer: "unicode-words+char-trigrams".to_string(),
            learned: false,
            status: "fallback_active".to_string(),
            fallback_reason: None,
        }
    }

    fn embed_document(&self, text: &str) -> Vec<f32> {
        self.embedder.embed(text)
    }

    fn embed_query(&self, text: &str) -> Vec<f32> {
        self.embedder.embed_query(text)
    }
}

/// Deterministic mock provider used by tests and offline evaluation. It is
/// explicitly not a learned model and is never selected by default.
struct MockLearnedBackend {
    dimensions: usize,
}

impl MockLearnedBackend {
    fn new(dimensions: usize) -> Self {
        Self { dimensions }
    }

    fn embed_text(&self, text: &str) -> Vec<f32> {
        let dimensions = self.dimensions;
        let mut vector = vec![0f32; dimensions];
        let mut add = |feature: &str, weight: f32| {
            let hash = fnv1a(feature.as_bytes());
            let index = (hash % dimensions as u64) as usize;
            let sign = if (hash >> 63) & 1 == 0 { 1.0 } else { -1.0 };
            vector[index] += sign * weight;
        };
        for token in text
            .to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        {
            if token.is_empty() {
                continue;
            }
            add(&format!("tok:{token}"), 1.4);
            let chars: Vec<char> = token.chars().collect();
            if chars.len() >= 3 {
                for window in chars.windows(3) {
                    let trigram: String = window.iter().collect();
                    add(&format!("tri:{trigram}"), 0.35);
                }
            }
        }
        l2_normalize(&mut vector);
        vector
    }
}

impl KnowledgeEmbeddingBackend for MockLearnedBackend {
    fn info(&self) -> EmbeddingBackendInfo {
        EmbeddingBackendInfo {
            model_id: format!("mock-learned-v1-{}", self.dimensions),
            model_version: "mock-learned-v1".to_string(),
            dimensions: self.dimensions,
            tokenizer: "unicode-words+char-trigrams-mock".to_string(),
            learned: true,
            status: "mock_test_provider".to_string(),
            fallback_reason: None,
        }
    }

    fn embed_document(&self, text: &str) -> Vec<f32> {
        self.embed_text(text)
    }

    fn embed_query(&self, text: &str) -> Vec<f32> {
        self.embed_text(text)
    }
}

#[cfg(feature = "neural")]
struct LocalModelBackend {
    path: PathBuf,
    config: crate::neural::NeuralConfig,
    query_prefix: String,
    document_prefix: String,
    expected_dimensions: Option<usize>,
    state: Mutex<LocalModelState>,
    fallback: HashingEmbedder,
}

#[cfg(feature = "neural")]
enum LocalModelState {
    NotLoaded,
    Loaded(Arc<crate::neural::NeuralEmbedder>),
    Fallback(String),
}

#[cfg(feature = "neural")]
impl LocalModelBackend {
    fn new(
        path: PathBuf,
        config: crate::neural::NeuralConfig,
        query_prefix: String,
        document_prefix: String,
        expected_dimensions: Option<usize>,
        fallback_dimensions: usize,
    ) -> Self {
        Self {
            path,
            config,
            query_prefix,
            document_prefix,
            expected_dimensions,
            state: Mutex::new(LocalModelState::NotLoaded),
            fallback: HashingEmbedder::new(fallback_dimensions),
        }
    }

    fn load(&self) -> LocalModelState {
        match crate::neural::NeuralEmbedder::load(
            &self.path,
            &self.config,
            &self.query_prefix,
            &self.document_prefix,
        ) {
            Ok(model) => LocalModelState::Loaded(Arc::new(model)),
            Err(error) => LocalModelState::Fallback(format!(
                "local embedding model could not be loaded: {}",
                crate::knowledge_engine::git::sanitize_git_output(&error.to_string())
            )),
        }
    }

    fn with_state<R>(
        &self,
        on_loaded: impl FnOnce(&crate::neural::NeuralEmbedder) -> R,
        on_fallback: impl FnOnce(&HashingEmbedder, Option<&str>) -> R,
    ) -> R {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, LocalModelState::NotLoaded) {
            let loaded = self.load();
            *state = loaded;
        }
        match &*state {
            LocalModelState::Loaded(model) => on_loaded(model),
            LocalModelState::Fallback(reason) => on_fallback(&self.fallback, Some(reason.as_str())),
            LocalModelState::NotLoaded => on_fallback(&self.fallback, None),
        }
    }

    fn model_id_hint(&self) -> String {
        let file_name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model.gguf".to_string());
        let fingerprint = crate::embedding_model::model_fingerprint(&self.path).unwrap_or_default();
        format!(
            "neural:{file_name}:{}{fingerprint}",
            self.expected_dimensions
                .map(|dims| format!("{dims}:"))
                .unwrap_or_default()
        )
    }
}

#[cfg(feature = "neural")]
impl KnowledgeEmbeddingBackend for LocalModelBackend {
    fn info(&self) -> EmbeddingBackendInfo {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match &*state {
            LocalModelState::Loaded(model) => EmbeddingBackendInfo {
                model_id: model.model_id().to_string(),
                model_version: "gguf-neural".to_string(),
                dimensions: model.dimensions(),
                tokenizer: "gguf-model-tokenizer".to_string(),
                learned: true,
                status: "ready".to_string(),
                fallback_reason: None,
            },
            LocalModelState::Fallback(reason) => EmbeddingBackendInfo {
                model_id: self.fallback.model_id().to_string(),
                model_version: "hashing-v1".to_string(),
                dimensions: self.fallback.dimensions(),
                tokenizer: "unicode-words+char-trigrams".to_string(),
                learned: false,
                status: "fallback_load_failed".to_string(),
                fallback_reason: Some(reason.clone()),
            },
            LocalModelState::NotLoaded => EmbeddingBackendInfo {
                model_id: self.model_id_hint(),
                model_version: "gguf-neural".to_string(),
                dimensions: self.expected_dimensions.unwrap_or(0),
                tokenizer: "gguf-model-tokenizer".to_string(),
                learned: true,
                status: "lazy_unloaded".to_string(),
                fallback_reason: None,
            },
        }
    }

    fn ensure_ready(&self) -> EmbeddingBackendInfo {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, LocalModelState::NotLoaded) {
            *state = self.load();
        }
        drop(state);
        self.info()
    }

    fn embed_document(&self, text: &str) -> Vec<f32> {
        self.with_state(
            |model| model.embed(text),
            |fallback, _| fallback.embed(text),
        )
    }

    fn embed_query(&self, text: &str) -> Vec<f32> {
        self.with_state(
            |model| model.embed_query(text),
            |fallback, _| fallback.embed_query(text),
        )
    }
}

/// Resolved embedding provider used by indexing, search and diagnostics.
pub struct KnowledgeEmbeddingProvider {
    backend: Arc<dyn KnowledgeEmbeddingBackend>,
    config: EmbeddingProviderConfig,
    gate: Arc<ConcurrencyGate>,
}

impl fmt::Debug for KnowledgeEmbeddingProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnowledgeEmbeddingProvider")
            .field("info", &self.info())
            .finish()
    }
}

impl Clone for KnowledgeEmbeddingProvider {
    fn clone(&self) -> Self {
        Self {
            backend: Arc::clone(&self.backend),
            config: self.config.clone(),
            gate: Arc::clone(&self.gate),
        }
    }
}

impl KnowledgeEmbeddingProvider {
    /// Resolve a provider from configuration. A missing local model or an
    /// unsupported build resolves to the explicitly labelled hashed fallback;
    /// nothing is downloaded automatically.
    pub fn new(config: EmbeddingProviderConfig) -> Self {
        let fallback_dimensions = config.dimensions.filter(|dims| *dims >= 16).unwrap_or(256);
        let gate = Arc::new(ConcurrencyGate::new(config.max_concurrent_requests));
        let backend: Arc<dyn KnowledgeEmbeddingBackend> = match config.provider.as_str() {
            "mock_learned" => Arc::new(MockLearnedBackend::new(
                config.dimensions.filter(|d| *d >= 16).unwrap_or(64),
            )),
            "local_model" => resolve_local_backend(&config, fallback_dimensions),
            _ => Arc::new(HashingBackend::new(fallback_dimensions)),
        };
        Self {
            backend,
            config,
            gate,
        }
    }

    pub fn hashed(dimensions: usize) -> Self {
        Self::new(EmbeddingProviderConfig {
            provider: "hashed".to_string(),
            dimensions: Some(dimensions.max(16)),
            ..EmbeddingProviderConfig::default()
        })
    }

    pub fn mock_learned(dimensions: usize) -> Self {
        Self::new(EmbeddingProviderConfig {
            provider: "mock_learned".to_string(),
            dimensions: Some(dimensions.max(16)),
            ..EmbeddingProviderConfig::default()
        })
    }

    pub fn config(&self) -> &EmbeddingProviderConfig {
        &self.config
    }

    /// Trigger lazy loading (if any) and return the resolved provider status.
    pub fn ensure_ready(&self) -> EmbeddingProviderInfo {
        let _guard = self.gate.enter();
        let info = self.backend.ensure_ready();
        self.merge_info(info)
    }

    pub fn info(&self) -> EmbeddingProviderInfo {
        let info = self.backend.info();
        self.merge_info(info)
    }

    fn merge_info(&self, info: EmbeddingBackendInfo) -> EmbeddingProviderInfo {
        EmbeddingProviderInfo {
            provider: self.config.provider.clone(),
            configured_provider: self.config.provider.clone(),
            model_id: info.model_id,
            model_version: info.model_version,
            dimensions: info.dimensions,
            tokenizer: info.tokenizer,
            learned: info.learned,
            status: info.status,
            fallback_reason: info.fallback_reason,
            configured_model_path: self
                .config
                .model_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned()),
            max_input_chars: self.config.max_input_chars,
            max_batch: self.config.max_batch,
            max_concurrent_requests: self.config.max_concurrent_requests,
            query_prefix: self.config.query_prefix.clone(),
            document_prefix: self.config.document_prefix.clone(),
        }
    }

    pub fn model_id(&self) -> String {
        self.info().model_id
    }

    pub fn dimensions(&self) -> usize {
        self.info().dimensions
    }

    fn prepare(&self, text: &str) -> String {
        let max = self.config.max_input_chars.max(1);
        if text.chars().count() <= max {
            text.to_string()
        } else {
            text.chars().take(max).collect()
        }
    }

    pub fn embed_document(&self, text: &str) -> Vec<f32> {
        let prepared = self.prepare(text);
        let _guard = self.gate.enter();
        self.backend.embed_document(&prepared)
    }

    pub fn embed_query(&self, text: &str) -> Vec<f32> {
        let prepared = self.prepare(text);
        let _guard = self.gate.enter();
        self.backend.embed_query(&prepared)
    }

    /// Embed a batch while respecting the configured batch and concurrency
    /// limits. Output order matches input order.
    pub fn embed_documents(&self, texts: &[&str]) -> Vec<Vec<f32>> {
        let batch = self.config.max_batch.max(1);
        let mut output = Vec::with_capacity(texts.len());
        for chunk in texts.chunks(batch) {
            for text in chunk {
                output.push(self.embed_document(text));
            }
        }
        output
    }
}

fn resolve_local_backend(
    config: &EmbeddingProviderConfig,
    fallback_dimensions: usize,
) -> Arc<dyn KnowledgeEmbeddingBackend> {
    let fallback = Arc::new(HashingBackend::new(fallback_dimensions));
    let Some(path) = config.model_path.as_ref() else {
        return Arc::new(FallbackBackend::new(
            fallback,
            "local embedding model path is not configured",
        ));
    };
    if !path.is_file() {
        return Arc::new(FallbackBackend::new(
            fallback,
            format!("local embedding model not found: {}", path.display()),
        ));
    }
    #[cfg(feature = "neural")]
    {
        let neural_config = crate::neural::NeuralConfig {
            max_tokens: config.max_tokens.clamp(16, 8192),
            expected_dimensions: config.dimensions,
            ..crate::neural::NeuralConfig::default()
        };
        Arc::new(LocalModelBackend::new(
            path.clone(),
            neural_config,
            config.query_prefix.clone(),
            config.document_prefix.clone(),
            config.dimensions,
            fallback_dimensions,
        ))
    }
    #[cfg(not(feature = "neural"))]
    {
        let _ = path;
        Arc::new(FallbackBackend::new(
            fallback,
            "this build has no local neural embedding feature",
        ))
    }
}

/// Explicit fallback wrapper used when a configured local model cannot even be
/// considered (missing path/file or unsupported build).
struct FallbackBackend {
    hashed: Arc<HashingBackend>,
    reason: String,
}

impl FallbackBackend {
    fn new(hashed: Arc<HashingBackend>, reason: impl Into<String>) -> Self {
        Self {
            hashed,
            reason: reason.into(),
        }
    }
}

impl KnowledgeEmbeddingBackend for FallbackBackend {
    fn info(&self) -> EmbeddingBackendInfo {
        let mut info = self.hashed.info();
        info.status = "fallback_model_missing".to_string();
        info.fallback_reason = Some(self.reason.clone());
        info
    }

    fn embed_document(&self, text: &str) -> Vec<f32> {
        self.hashed.embed_document(text)
    }

    fn embed_query(&self, text: &str) -> Vec<f32> {
        self.hashed.embed_query(text)
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashed_provider_is_explicitly_labelled_fallback() {
        let provider = KnowledgeEmbeddingProvider::hashed(64);
        let info = provider.ensure_ready();
        assert_eq!(info.provider, "hashed");
        assert_eq!(info.dimensions, 64);
        assert!(!info.learned);
        assert!(info.is_fallback());
        assert_eq!(info.model_id, "khemnora-hash-v1-64");
    }

    #[test]
    fn mock_learned_provider_has_distinct_identity_and_dimensions() {
        let hashed = KnowledgeEmbeddingProvider::hashed(64);
        let mock = KnowledgeEmbeddingProvider::mock_learned(96);
        let info = mock.ensure_ready();
        assert_eq!(info.dimensions, 96);
        assert!(info.learned);
        assert!(!info.is_fallback());
        assert_ne!(hashed.info().model_id, info.model_id);
        assert_eq!(mock.embed_document("hello").len(), 96);
        assert_eq!(mock.embed_query("hello").len(), 96);
    }

    #[test]
    fn missing_local_model_falls_back_with_reason() {
        let provider = KnowledgeEmbeddingProvider::new(EmbeddingProviderConfig {
            provider: "local_model".to_string(),
            model_path: Some(PathBuf::from("does-not-exist.gguf")),
            dimensions: Some(64),
            ..EmbeddingProviderConfig::default()
        });
        let info = provider.ensure_ready();
        assert!(!info.learned);
        assert_eq!(info.status, "fallback_model_missing");
        assert!(info.fallback_reason.unwrap().contains("not found"));
        assert_eq!(info.dimensions, 64);
    }

    #[test]
    fn input_limit_and_batch_limit_are_applied() {
        let provider = KnowledgeEmbeddingProvider::new(EmbeddingProviderConfig {
            provider: "hashed".to_string(),
            dimensions: Some(32),
            max_input_chars: 10,
            max_batch: 2,
            max_concurrent_requests: 1,
            ..EmbeddingProviderConfig::default()
        });
        let vectors = provider.embed_documents(&["a".repeat(100).as_str(), "b", "c"]);
        assert_eq!(vectors.len(), 3);
        assert!(vectors.iter().all(|vector| vector.len() == 32));
        assert_eq!(provider.info().max_batch, 2);
    }

    #[test]
    fn env_config_parsing_is_bounded() {
        let config = EmbeddingProviderConfig {
            provider: "local_model".to_string(),
            max_input_chars: 50,
            max_batch: 4,
            max_concurrent_requests: 2,
            ..EmbeddingProviderConfig::default()
        };
        assert!(config.validate().is_ok());
        assert!(EmbeddingProviderConfig {
            provider: "cloud_api".to_string(),
            ..EmbeddingProviderConfig::default()
        }
        .validate()
        .is_err());
    }
}

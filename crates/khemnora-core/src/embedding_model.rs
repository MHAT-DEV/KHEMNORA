//! Embedding provider selection, model registry and model files.
//!
//! The vault never downloads anything implicitly. A model is installed
//! explicitly (`khem embeddings add|pull`), stored under `<vault>/models/`, and
//! selected in `config.toml`. Every search stays local and offline.
//!
//! Vectors carry the producing model's identity. Switching models adds a new
//! set of vectors and leaves the old set intact until the user prunes it.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::embedding::{Embedder, HashingEmbedder};
use crate::error::{KhemnoraError, Result};

/// Overrides the model directory.
pub const MODEL_DIR_ENV: &str = "KHEMNORA_MODEL_DIR";
/// Overrides the model file for one process.
pub const MODEL_FILE_ENV: &str = "KHEMNORA_EMBED_MODEL";
/// File extension accepted for local models.
pub const MODEL_EXTENSION: &str = "gguf";
/// Directories and files under the vault that belong to embeddings.
pub const MODEL_DIR_NAME: &str = "models";
/// Default token window handed to the local model.
pub const DEFAULT_MAX_TOKENS: u32 = 512;
/// Hard upper bound for the token window.
pub const MAX_TOKENS_LIMIT: u32 = 8192;

/// One known embedding model. Metadata only: weights are never bundled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ModelSpec {
    pub name: &'static str,
    /// Conventional local file name.
    pub file: &'static str,
    /// Expected output width. Checked when the model is loaded.
    pub dimensions: usize,
    pub license: &'static str,
    /// Short, factual language note.
    pub languages: &'static str,
    pub notes: &'static str,
    /// Instruction prefixes required by asymmetric models.
    pub query_prefix: &'static str,
    pub document_prefix: &'static str,
    /// Direct download URL, when the project knows a stable one.
    pub source: Option<&'static str>,
}

/// Curated models. The list is intentionally short: every entry must be
/// usable with the local runtime and have a clear license.
pub const KNOWN_MODELS: &[ModelSpec] = &[
    ModelSpec {
        name: "nomic-embed-text-v1.5",
        file: "nomic-embed-text-v1.5.Q4_K_M.gguf",
        dimensions: 768,
        license: "Apache-2.0",
        languages: "English (strong); other languages limited",
        notes: "Small English-first model, about 80 MB quantized.",
        query_prefix: "search_query: ",
        document_prefix: "search_document: ",
        source: Some(
            "https://huggingface.co/nomic-ai/nomic-embed-text-v1.5-GGUF/resolve/main/nomic-embed-text-v1.5.Q4_K_M.gguf",
        ),
    },
    ModelSpec {
        name: "multilingual-e5-small",
        file: "multilingual-e5-small.gguf",
        dimensions: 384,
        license: "MIT",
        languages: "Multilingual, including Thai and English",
        notes: "Recommended for mixed Thai/English vaults. Obtain a GGUF build and add it locally.",
        query_prefix: "query: ",
        document_prefix: "passage: ",
        source: None,
    },
];

/// Pick an embedding model from the shared models directory.
///
/// Only curated embedding models are eligible. The directory also holds
/// generation models, and loading a decoder-only instruct model as an embedder
/// can crash inside llama.cpp; an unknown GGUF is therefore never selected
/// automatically. An explicit `model` or `model_path` still uses any file.
fn auto_embedding_model(installed: Vec<PathBuf>) -> Option<PathBuf> {
    let mut eligible: Vec<PathBuf> = installed
        .into_iter()
        .filter(|path| {
            path.file_stem()
                .map(|stem| known_model(&stem.to_string_lossy()).is_some())
                .unwrap_or(false)
        })
        .collect();
    eligible.sort_by_key(|path| {
        let name = path.to_string_lossy().to_ascii_lowercase();
        if name.contains("multilingual") || name.contains("e5") {
            0
        } else {
            1
        }
    });
    eligible.into_iter().next()
}

/// Look up a model by registry name or conventional file name.
pub fn known_model(name: &str) -> Option<&'static ModelSpec> {
    let name = name.trim();
    KNOWN_MODELS.iter().find(|spec| {
        spec.name.eq_ignore_ascii_case(name)
            || spec.file.eq_ignore_ascii_case(name)
            || Path::new(spec.file)
                .file_stem()
                .map(|stem| stem.to_string_lossy().eq_ignore_ascii_case(name))
                .unwrap_or(false)
    })
}

/// What the local runtime can say about an embedding model before loading it.
///
/// This never downloads or changes a model. `compatible` is `null` when the
/// file is absent or its architecture is not recognized, not an optimistic
/// `true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddingCapability {
    pub model: String,
    pub file: Option<String>,
    pub installed: bool,
    pub architecture: Option<String>,
    /// `true`: recognized embedder. `false`: recognized generation model.
    /// `null`: not installed or not recognized.
    pub compatible: Option<bool>,
    pub multilingual: bool,
    pub query_prefix: String,
    pub document_prefix: String,
    pub dimensions: Option<usize>,
    pub context_length: Option<u64>,
    pub detail: String,
    pub next_step: String,
}

/// Whether a GGUF architecture is usable as an embedder.
///
/// `Some(true)` is a known encoder, `Some(false)` a known generation model and
/// `None` an architecture this build does not recognize.
pub fn embedding_architecture(architecture: &str) -> Option<bool> {
    let architecture = architecture.trim().to_ascii_lowercase();
    const ENCODERS: &[&str] = &[
        "bert",
        "nomic-bert",
        "jina-bert-v2",
        "roberta",
        "xlm-roberta",
        "bge-m3",
    ];
    const DECODERS: &[&str] = &[
        "llama",
        "qwen2",
        "qwen2vl",
        "qwen2moe",
        "qwen3",
        "gemma",
        "gemma2",
        "gemma3",
        "phi2",
        "phi3",
        "phi4",
        "gpt2",
        "gptneox",
        "gptj",
        "falcon",
        "mpt",
        "bloom",
        "mistral",
        "mixtral",
        "deepseek2",
        "command-r",
        "cohere2",
        "stablelm",
        "starcoder",
        "starcoder2",
        "olmo",
        "olmo2",
        "granite",
        "dbrx",
        "jamba",
        "mamba",
        "rwkv",
        "chatglm",
        "baichuan",
        "internlm2",
        "minicpm",
        "minicpm3",
        "plamo",
        "orion",
        "xverse",
        "exaone",
        "grok",
        "hunyuan",
        "arctic",
        "deci",
    ];
    if ENCODERS.contains(&architecture.as_str()) {
        Some(true)
    } else if DECODERS.contains(&architecture.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// Heuristic label for a model that may support cross-language retrieval.
///
/// It only says a model is *meant* to be multilingual. Actual Thai/English
/// quality still has to be measured with real embeddings.
pub fn multilingual_embedding(name: &str, architecture: Option<&str>) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("multilingual")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|token| token == "e5")
        || architecture.is_some_and(|architecture| {
            matches!(
                architecture.trim().to_ascii_lowercase().as_str(),
                "xlm-roberta"
            )
        })
}

/// Inspect the configured embedding model without loading its weights.
pub fn embedding_capability(config: &Config) -> EmbeddingCapability {
    let plan = EmbeddingPlan::resolve(config);
    let installed = plan.model_path.as_ref().is_some_and(|path| path.is_file());
    let file = plan
        .model_path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let info = plan
        .model_path
        .as_deref()
        .filter(|path| path.is_file())
        .and_then(|path| crate::model_capability::read_gguf_info(path).ok());
    let architecture = info.as_ref().and_then(|info| info.architecture.clone());
    let compatible = if installed {
        architecture.as_deref().and_then(embedding_architecture)
    } else {
        None
    };
    let multilingual = multilingual_embedding(&plan.model, architecture.as_deref());
    let dimensions = info
        .as_ref()
        .and_then(|info| info.embedding_length)
        .and_then(|value| usize::try_from(value).ok())
        .or(plan.dimensions);
    let context_length = info.as_ref().and_then(|info| info.context_length);
    let (detail, next_step) = if !installed {
        (
            format!(
                "No embedding model file is installed for `{}`; the vault uses lexical hashing.",
                plan.model
            ),
            "Install a GGUF embedding model under the vault models directory, then select it \
             with [embedding] model or `khem embeddings init`."
                .to_string(),
        )
    } else if compatible == Some(false) {
        (
            format!(
                "`{}` has architecture `{}`, which is a generation model, not an embedder. \
                 Loading it as one can fail or crash.",
                file.clone().unwrap_or_default(),
                architecture.clone().unwrap_or_default()
            ),
            "Keep the current model and choose an encoder embedding model such as \
             multilingual-e5-small."
                .to_string(),
        )
    } else if compatible == Some(true) {
        (
            format!(
                "Architecture `{}` is supported for embeddings at {} dimensions{}.",
                architecture.clone().unwrap_or_default(),
                dimensions
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "unknown".to_string()),
                context_length
                    .map(|value| format!(", context {value}"))
                    .unwrap_or_default()
            ),
            if multilingual {
                "Run `khem embeddings verify` and evaluate Thai↔English retrieval before \
                 relying on it."
                    .to_string()
            } else {
                "This model is not marked multilingual; cross-language retrieval may stay weak."
                    .to_string()
            },
        )
    } else {
        (
            "The model architecture could not be recognized from its GGUF metadata; \
             compatibility is unknown."
                .to_string(),
            "Run `khem embeddings verify` before using it for important data.".to_string(),
        )
    };
    EmbeddingCapability {
        model: plan.model,
        file,
        installed,
        architecture,
        compatible,
        multilingual,
        query_prefix: plan.query_prefix,
        document_prefix: plan.document_prefix,
        dimensions,
        context_length,
        detail,
        next_step,
    }
}

/// Persisted embedding settings. Every field is optional so old configuration
/// files keep parsing and the file stays small.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingConfig {
    /// `auto`, `neural` or `hashing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Registry name or local file stem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Explicit model file. Relative paths are resolved against the vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_layers: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pooling: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_prefix: Option<String>,
    /// Optional cosine floor for the dense channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_similarity: Option<f64>,
}

/// Which provider produced a loaded embedder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EmbeddingProvider {
    Neural,
    Hashing,
    Auto,
}

impl EmbeddingProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            EmbeddingProvider::Neural => "neural",
            EmbeddingProvider::Hashing => "hashing",
            EmbeddingProvider::Auto => "auto",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "neural" | "gguf" | "llama" => Some(EmbeddingProvider::Neural),
            "hashing" | "hash" | "lexical" => Some(EmbeddingProvider::Hashing),
            "auto" | "" => Some(EmbeddingProvider::Auto),
            _ => None,
        }
    }
}

/// Everything needed to load (or explain) the embedding provider, resolved
/// without loading a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmbeddingPlan {
    pub provider: EmbeddingProvider,
    pub model: String,
    pub model_path: Option<PathBuf>,
    pub dimensions: Option<usize>,
    pub query_prefix: String,
    pub document_prefix: String,
    pub max_tokens: u32,
    pub threads: i32,
    pub gpu_layers: u32,
    pub pooling: Option<String>,
    pub min_similarity: f64,
    /// Why the neural model will not be used, when that is already known.
    pub unavailable: Option<String>,
}

/// A loaded embedder plus the provider that actually served it.
pub struct LoadedEmbedder {
    pub embedder: Box<dyn Embedder>,
    pub provider: EmbeddingProvider,
    /// Set when the requested provider could not be used.
    pub fallback: Option<String>,
}

impl AsRef<dyn Embedder + 'static> for LoadedEmbedder {
    fn as_ref(&self) -> &(dyn Embedder + 'static) {
        self.embedder.as_ref()
    }
}

/// Directory holding local model files.
pub fn models_dir(config: &Config) -> PathBuf {
    if let Some(value) = std::env::var_os(MODEL_DIR_ENV) {
        let value = PathBuf::from(value);
        if !value.as_os_str().is_empty() {
            return value;
        }
    }
    config.vault_dir.join(MODEL_DIR_NAME)
}

/// Every `.gguf` file in the model directory, sorted by name.
pub fn installed_models(config: &Config) -> Vec<PathBuf> {
    let directory = models_dir(config);
    let mut files: Vec<PathBuf> = match fs::read_dir(&directory) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_file()
                    && path
                        .extension()
                        .map(|ext| ext.eq_ignore_ascii_case(MODEL_EXTENSION))
                        .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    files.sort();
    files
}

fn relative_to_vault(config: &Config, path: &Path) -> PathBuf {
    path.strip_prefix(&config.vault_dir)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}

impl EmbeddingPlan {
    /// Resolve configuration and installed files. Never loads weights.
    pub fn resolve(config: &Config) -> Self {
        let settings = &config.embedding;
        let provider = settings
            .provider
            .as_deref()
            .and_then(EmbeddingProvider::parse)
            .unwrap_or(EmbeddingProvider::Auto);

        if provider == EmbeddingProvider::Hashing {
            return Self {
                provider,
                model: "khemnora-hash-v1-256".to_string(),
                model_path: None,
                dimensions: Some(256),
                query_prefix: String::new(),
                document_prefix: String::new(),
                max_tokens: DEFAULT_MAX_TOKENS,
                threads: 0,
                gpu_layers: 0,
                pooling: None,
                min_similarity: settings.min_similarity.unwrap_or(0.0).clamp(0.0, 1.0),
                unavailable: None,
            };
        }

        let explicit_path = std::env::var_os(MODEL_FILE_ENV)
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(|| {
                settings
                    .model_path
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                    .map(|value| {
                        let path = portable_path(value);
                        if path.is_absolute() {
                            path
                        } else {
                            config.vault_dir.join(path)
                        }
                    })
            });

        let configured_model = settings.model.as_deref().unwrap_or("");
        let registry = known_model(configured_model);
        let mut model_path = explicit_path;
        if model_path.is_none() {
            if !configured_model.trim().is_empty() {
                let file = registry
                    .map(|spec| spec.file.to_string())
                    .unwrap_or_else(|| format!("{configured_model}.gguf"));
                let candidate = models_dir(config).join(file);
                if candidate.is_file() {
                    model_path = Some(candidate);
                }
            } else if provider != EmbeddingProvider::Hashing {
                model_path = auto_embedding_model(installed_models(config));
            }
        }

        // A model can be selected by path alone; recover its curated metadata
        // from the file name so prefixes and dimensions still apply.
        let registry = registry.or_else(|| {
            let path = model_path.as_ref()?;
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            known_model(&stem)
        });

        if let Some(path) = &model_path {
            if !path.is_file() {
                let reason = format!("embedding model not found at {}", path.display());
                return Self::with_reason(config, provider, path.clone(), registry, reason);
            }
        } else if provider != EmbeddingProvider::Hashing {
            return Self::with_reason(
                config,
                provider,
                models_dir(config),
                registry,
                "no embedding model installed; using lexical hashing".to_string(),
            );
        }

        let model_name = model_path
            .as_ref()
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "khemnora-hash-v1-256".to_string());
        let dimensions = settings
            .dimensions
            .or_else(|| registry.map(|spec| spec.dimensions));

        Self {
            provider,
            model: model_name,
            model_path,
            dimensions,
            query_prefix: settings
                .query_prefix
                .clone()
                .or_else(|| registry.map(|spec| spec.query_prefix.to_string()))
                .unwrap_or_default(),
            document_prefix: settings
                .document_prefix
                .clone()
                .or_else(|| registry.map(|spec| spec.document_prefix.to_string()))
                .unwrap_or_default(),
            max_tokens: settings
                .max_tokens
                .unwrap_or(DEFAULT_MAX_TOKENS)
                .clamp(16, MAX_TOKENS_LIMIT),
            threads: settings.threads.unwrap_or(0),
            gpu_layers: settings.gpu_layers.unwrap_or(0),
            pooling: settings.pooling.clone(),
            min_similarity: settings.min_similarity.unwrap_or(0.0).clamp(0.0, 1.0),
            unavailable: None,
        }
    }

    fn with_reason(
        config: &Config,
        provider: EmbeddingProvider,
        searched: PathBuf,
        registry: Option<&'static ModelSpec>,
        reason: String,
    ) -> Self {
        let settings = &config.embedding;
        Self {
            provider,
            model: settings
                .model
                .clone()
                .unwrap_or_else(|| "khemnora-hash-v1-256".to_string()),
            model_path: if searched.is_dir() {
                None
            } else {
                Some(searched)
            },
            dimensions: settings
                .dimensions
                .or_else(|| registry.map(|spec| spec.dimensions)),
            query_prefix: settings
                .query_prefix
                .clone()
                .or_else(|| registry.map(|spec| spec.query_prefix.to_string()))
                .unwrap_or_default(),
            document_prefix: settings
                .document_prefix
                .clone()
                .or_else(|| registry.map(|spec| spec.document_prefix.to_string()))
                .unwrap_or_default(),
            max_tokens: settings
                .max_tokens
                .unwrap_or(DEFAULT_MAX_TOKENS)
                .clamp(16, MAX_TOKENS_LIMIT),
            threads: settings.threads.unwrap_or(0),
            gpu_layers: settings.gpu_layers.unwrap_or(0),
            pooling: settings.pooling.clone(),
            min_similarity: settings.min_similarity.unwrap_or(0.0).clamp(0.0, 1.0),
            unavailable: Some(reason),
        }
    }

    /// True when a neural model will actually be used.
    pub fn wants_neural(&self) -> bool {
        self.provider != EmbeddingProvider::Hashing
            && self
                .model_path
                .as_ref()
                .map(|path| path.is_file())
                .unwrap_or(false)
            && self.unavailable.is_none()
    }

    /// Load the provider, falling back to lexical hashing on any problem.
    /// The caller decides whether to show [`LoadedEmbedder::fallback`].
    pub fn load(&self) -> LoadedEmbedder {
        match self.load_neural() {
            Ok(Some(embedder)) => LoadedEmbedder {
                embedder,
                provider: EmbeddingProvider::Neural,
                fallback: None,
            },
            Ok(None) => LoadedEmbedder {
                embedder: Box::new(HashingEmbedder::default()),
                provider: EmbeddingProvider::Hashing,
                fallback: self.unavailable.clone(),
            },
            Err(error) => LoadedEmbedder {
                embedder: Box::new(HashingEmbedder::default()),
                provider: EmbeddingProvider::Hashing,
                fallback: Some(error.to_string()),
            },
        }
    }

    #[cfg(feature = "neural")]
    fn load_neural(&self) -> Result<Option<Box<dyn Embedder>>> {
        if self.provider == EmbeddingProvider::Hashing {
            return Ok(None);
        }
        let Some(path) = self.model_path.as_deref().filter(|path| path.is_file()) else {
            return Ok(None);
        };
        let config = crate::neural::NeuralConfig {
            max_tokens: self.max_tokens,
            threads: self.threads,
            gpu_layers: self.gpu_layers,
            pooling: self
                .pooling
                .as_deref()
                .and_then(crate::neural::Pooling::from_name),
            expected_dimensions: self.dimensions,
        };
        let embedder = crate::neural::NeuralEmbedder::load(
            path,
            &config,
            &self.query_prefix,
            &self.document_prefix,
        )?;
        Ok(Some(Box::new(embedder)))
    }

    #[cfg(not(feature = "neural"))]
    fn load_neural(&self) -> Result<Option<Box<dyn Embedder>>> {
        if self.provider == EmbeddingProvider::Hashing {
            Ok(None)
        } else {
            Err(KhemnoraError::Provider(
                "this build has no neural embedding support".to_string(),
            ))
        }
    }
}

/// Resolve a model path relative to the vault when needed.
pub fn resolve_model_path(config: &Config, value: &str) -> PathBuf {
    let path = portable_path(value);
    if path.is_absolute() {
        path
    } else {
        config.vault_dir.join(path)
    }
}

/// Interpret a configured path portably.
///
/// A vault configuration written on Windows stores separators as `\`. The same
/// vault may be opened by the Linux CLI, so `\` is accepted as a separator on
/// every platform. `/` already works on Windows.
fn portable_path(value: &str) -> PathBuf {
    if std::path::MAIN_SEPARATOR == '/' {
        PathBuf::from(value.replace('\\', "/"))
    } else {
        PathBuf::from(value)
    }
}

/// Persist a model choice in the vault configuration.
pub fn configure_model(config: &mut Config, path: &Path, spec: Option<&ModelSpec>) -> Result<()> {
    let directory = models_dir(config);
    fs::create_dir_all(&directory)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| KhemnoraError::Invalid("model path has no file name".to_string()))?;
    let destination = directory.join(file_name);
    if path != destination {
        // Copy through a temporary file so an interrupted copy never looks
        // like an installed model.
        let temporary = destination.with_extension("gguf.part");
        fs::copy(path, &temporary)?;
        fs::rename(&temporary, &destination)?;
    }
    config.embedding.provider = Some("neural".to_string());
    config.embedding.model = Some(spec.map(|spec| spec.name.to_string()).unwrap_or_else(|| {
        destination
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "local".to_string())
    }));
    config.embedding.model_path = Some(
        relative_to_vault(config, &destination)
            .to_string_lossy()
            .into_owned(),
    );
    Ok(())
}

/// Quick, stable content fingerprint: size plus the first and last 64 KiB.
/// Cheap enough to run on every process start, strong enough to notice a
/// replaced file.
pub fn model_fingerprint(path: &Path) -> Result<String> {
    const SAMPLE: u64 = 64 * 1024;
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    let mut buffer = vec![0u8; SAMPLE as usize];
    let read = file.read(&mut buffer)?;
    hasher.update(&buffer[..read]);
    if size > SAMPLE {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::End(-(SAMPLE as i64)))?;
        let read = file.read(&mut buffer)?;
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(&hasher.finalize()[..8]))
}

/// Full SHA-256 of a model file, for installation records.
pub fn file_sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// One local model file with its observed size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModel {
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
    pub dimensions: Option<usize>,
    pub license: Option<String>,
    pub active: bool,
}

/// Describe the model files installed in the vault.
pub fn installed_model_details(config: &Config, plan: &EmbeddingPlan) -> Vec<InstalledModel> {
    installed_models(config)
        .into_iter()
        .map(|path| {
            let name = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let spec = known_model(&name);
            InstalledModel {
                bytes: fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0),
                active: plan
                    .model_path
                    .as_ref()
                    .map(|active| active == &path)
                    .unwrap_or(false),
                dimensions: spec.map(|spec| spec.dimensions),
                license: spec.map(|spec| spec.license.to_string()),
                name,
                path,
            }
        })
        .collect()
}

/// Download one model file to `destination` through `reporter`.
///
/// The transfer is written to `<destination>.part` and renamed only after it
/// completes, so an interrupted download is never mistaken for a model.
pub fn download_model(
    url: &str,
    destination: &Path,
    reporter: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf> {
    if destination.is_file() {
        return Err(KhemnoraError::Conflict(format!(
            "{} already exists; remove it first",
            destination.display()
        )));
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(30))
        .timeout_read(std::time::Duration::from_secs(120))
        .build();
    let response = agent
        .get(url)
        .call()
        .map_err(|error| KhemnoraError::Provider(format!("model download failed: {error}")))?;
    let total: Option<u64> = response
        .header("Content-Length")
        .and_then(|value| value.parse().ok());
    let mut reader = response.into_reader();
    let temporary = destination.with_extension("gguf.part");
    let result = (|| -> Result<()> {
        let mut file = fs::File::create(&temporary)?;
        let mut buffer = vec![0u8; 256 * 1024];
        let mut written = 0u64;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])?;
            written += read as u64;
            reporter(written, total);
        }
        file.flush()?;
        file.sync_all()?;
        if written == 0 {
            return Err(KhemnoraError::Provider(
                "model download returned an empty file".to_string(),
            ));
        }
        if let Some(total) = total {
            if written != total {
                return Err(KhemnoraError::Provider(format!(
                    "model download incomplete: {written} of {total} bytes"
                )));
            }
        }
        fs::rename(&temporary, destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(destination.to_path_buf())
}

/// File name of the model behind a URL.
pub fn file_name_from_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let name = path.rsplit('/').next()?;
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(directory: &Path) -> Config {
        Config {
            vault_dir: directory.to_path_buf(),
            default_actor: "test".to_string(),
            ai: None,
            embedding: EmbeddingConfig::default(),
            generation: Default::default(),
        }
    }

    #[test]
    fn registry_resolves_names_files_and_stems() {
        let spec = known_model("nomic-embed-text-v1.5").expect("by name");
        assert_eq!(known_model("Nomic-Embed-Text-V1.5"), Some(spec));
        assert_eq!(known_model(spec.file), Some(spec));
        assert_eq!(known_model("nomic-embed-text-v1.5.Q4_K_M"), Some(spec));
        assert!(known_model("not-a-model").is_none());
        // Every curated entry must be uniquely addressable.
        for spec in KNOWN_MODELS {
            assert_eq!(known_model(spec.name), Some(spec));
        }
    }

    #[test]
    fn auto_selection_ignores_non_embedding_models() {
        // A generation model in the shared models directory must never be
        // auto-selected as an embedder.
        let installed = vec![
            PathBuf::from("models/SmolLM2-135M-Instruct-Q4_K_M.gguf"),
            PathBuf::from("models/nomic-embed-text-v1.5.Q4_K_M.gguf"),
            PathBuf::from("models/multilingual-e5-small.gguf"),
        ];
        let picked = auto_embedding_model(installed).expect("one embedding model");
        assert_eq!(picked, PathBuf::from("models/multilingual-e5-small.gguf"));
        assert_eq!(
            auto_embedding_model(vec![PathBuf::from(
                "models/SmolLM2-135M-Instruct-Q4_K_M.gguf"
            )]),
            None
        );
    }

    #[test]
    fn url_file_names_are_safe() {
        assert_eq!(
            file_name_from_url("https://example.com/models/model.gguf?download=1"),
            Some("model.gguf".to_string())
        );
        assert_eq!(
            file_name_from_url("https://example.com/model.gguf#fragment"),
            Some("model.gguf".to_string())
        );
        assert_eq!(file_name_from_url("https://example.com/"), None);
        assert_eq!(file_name_from_url(""), None);
    }

    #[test]
    fn fingerprint_is_stable_and_content_sensitive() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        fs::write(&path, b"first").unwrap();
        let first = model_fingerprint(&path).unwrap();
        assert_eq!(first, model_fingerprint(&path).unwrap());
        fs::write(&path, b"second").unwrap();
        assert_ne!(first, model_fingerprint(&path).unwrap());
    }

    #[test]
    fn no_model_resolves_to_the_hashing_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let plan = EmbeddingPlan::resolve(&config);
        assert!(!plan.wants_neural());
        assert!(plan.unavailable.is_some());
        let loaded = plan.load();
        assert_eq!(loaded.provider, EmbeddingProvider::Hashing);
        assert_eq!(loaded.embedder.dimensions(), 256);
        assert!(loaded.fallback.is_some());
    }

    #[test]
    fn explicit_hashing_never_reports_a_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = config(dir.path());
        config.embedding.provider = Some("hashing".to_string());
        let plan = EmbeddingPlan::resolve(&config);
        assert_eq!(plan.provider, EmbeddingProvider::Hashing);
        assert!(plan.unavailable.is_none());
        let loaded = plan.load();
        assert_eq!(loaded.provider, EmbeddingProvider::Hashing);
        assert!(loaded.fallback.is_none());
    }

    #[test]
    fn a_configured_path_fills_in_model_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let model_dir = dir.path().join("models");
        fs::create_dir_all(&model_dir).unwrap();
        let path = model_dir.join("nomic-embed-text-v1.5.Q4_K_M.gguf");
        fs::write(&path, b"not really a model").unwrap();
        let mut config = config(dir.path());
        config.embedding.model_path = Some(format!(
            "models\\{}",
            path.file_name().unwrap().to_string_lossy()
        ));

        let plan = EmbeddingPlan::resolve(&config);
        assert_eq!(plan.model_path.as_deref(), Some(path.as_path()));
        assert_eq!(plan.dimensions, Some(768));
        assert_eq!(plan.query_prefix, "search_query: ");
        assert_eq!(plan.document_prefix, "search_document: ");

        // A corrupt file must degrade to hashing, not abort the process.
        let loaded = plan.load();
        assert_eq!(loaded.provider, EmbeddingProvider::Hashing);
        assert!(loaded.fallback.is_some());
    }

    #[test]
    fn installed_files_are_sorted_and_described() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let model_dir = models_dir(&config);
        fs::create_dir_all(&model_dir).unwrap();
        fs::write(model_dir.join("b.gguf"), b"b").unwrap();
        fs::write(model_dir.join("a.gguf"), b"a").unwrap();
        fs::write(model_dir.join("notes.txt"), b"x").unwrap();
        let installed = installed_models(&config);
        assert_eq!(installed.len(), 2);
        assert!(installed[0].ends_with("a.gguf"));
        let plan = EmbeddingPlan::resolve(&config);
        let details = installed_model_details(&config, &plan);
        assert_eq!(details.len(), 2);
        assert!(details.iter().all(|model| model.bytes == 1));
    }

    fn write_gguf(path: &Path, architecture: &str, embedding_length: u32) {
        fn push_string(bytes: &mut Vec<u8>, value: &str) {
            bytes.extend((value.len() as u64).to_le_bytes());
            bytes.extend(value.as_bytes());
        }
        let mut bytes = b"GGUF".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(0u64.to_le_bytes());
        bytes.extend(2u64.to_le_bytes());
        push_string(&mut bytes, "general.architecture");
        bytes.extend(8u32.to_le_bytes());
        push_string(&mut bytes, architecture);
        push_string(&mut bytes, &format!("{architecture}.embedding_length"));
        bytes.extend(4u32.to_le_bytes());
        bytes.extend(embedding_length.to_le_bytes());
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn architecture_and_multilingual_classification_is_explicit() {
        assert_eq!(embedding_architecture("bert"), Some(true));
        assert_eq!(embedding_architecture("nomic-bert"), Some(true));
        assert_eq!(embedding_architecture("llama"), Some(false));
        assert_eq!(embedding_architecture("mystery-arch"), None);
        assert!(multilingual_embedding(
            "multilingual-e5-small",
            Some("bert")
        ));
        assert!(!multilingual_embedding(
            "nomic-embed-text-v1.5",
            Some("nomic-bert")
        ));
    }

    #[test]
    fn capability_reports_a_missing_model_without_changing_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path());
        let capability = embedding_capability(&config);
        assert!(!capability.installed);
        assert_eq!(capability.compatible, None);
        assert!(capability.next_step.contains("Install"));
        assert!(
            config.embedding.model.is_none(),
            "inspection must not change the configuration"
        );
    }

    #[test]
    fn capability_refuses_a_generation_model_and_accepts_a_bert_embedder() {
        let dir = tempfile::tempdir().unwrap();
        let model_dir = dir.path().join("models");
        fs::create_dir_all(&model_dir).unwrap();
        let generation = model_dir.join("SmolLM2-135M-Instruct-Q4_K_M.gguf");
        write_gguf(&generation, "llama", 576);
        let mut config = config(dir.path());
        config.embedding.provider = Some("neural".to_string());
        config.embedding.model_path = Some(generation.to_string_lossy().into_owned());

        let capability = embedding_capability(&config);
        assert!(capability.installed);
        assert_eq!(capability.compatible, Some(false));
        assert!(capability.detail.contains("generation model"));
        let loaded = EmbeddingPlan::resolve(&config).load();
        assert_eq!(loaded.provider, EmbeddingProvider::Hashing);
        let fallback = loaded.fallback.expect("a fallback reason");
        if cfg!(feature = "neural") {
            assert!(fallback.contains("generation model"), "{fallback}");
        } else {
            assert!(
                fallback.contains("no neural embedding support"),
                "{fallback}"
            );
        }

        let embedder = model_dir.join("multilingual-e5-small.gguf");
        write_gguf(&embedder, "bert", 384);
        config.embedding.model = None;
        config.embedding.model_path = Some(embedder.to_string_lossy().into_owned());
        let capability = embedding_capability(&config);
        assert_eq!(capability.compatible, Some(true));
        assert!(capability.multilingual);
        assert_eq!(capability.dimensions, Some(384));
        assert_eq!(capability.query_prefix, "query: ");
        assert_eq!(capability.document_prefix, "passage: ");
    }
}

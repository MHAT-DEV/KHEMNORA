//! Local neural embeddings from GGUF models through llama.cpp.
//!
//! Inference is entirely local: the model file is read from disk and no
//! network access, API key or telemetry is involved. One context is shared per
//! process and guarded by a mutex, because a llama.cpp context is `Send` but
//! not `Sync`.
//!
//! Model identity is derived from the file name, output width and a content
//! fingerprint (size plus hashes of the first and last 64 KiB). Vectors from
//! different identities are never mixed: the index stores `model_id` beside
//! every vector.

use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};

use llama_cpp_2::context::params::{LlamaContextParams, LlamaPoolingType};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::send_logs_to_tracing;
use llama_cpp_2::LogOptions;

use crate::embedding::{l2_normalize, Embedder};
use crate::embedding_model::{DEFAULT_MAX_TOKENS, MAX_TOKENS_LIMIT};
use crate::error::{KhemnoraError, Result};

/// Threads never exceed this unless the caller asks explicitly.
pub const DEFAULT_THREAD_CAP: i32 = 8;
/// Sequences encoded together. The token budget still bounds each batch.
const MAX_BATCH_SEQUENCES: usize = 16;

/// Runtime settings for one neural model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeuralConfig {
    pub max_tokens: u32,
    pub threads: i32,
    /// Layers offloaded to the GPU. Zero keeps everything on the CPU. Only has
    /// an effect when the crate was built with a GPU backend feature.
    pub gpu_layers: u32,
    /// Pooling override. `None` follows the model metadata.
    pub pooling: Option<Pooling>,
    /// Optional expected width; a mismatch refuses the model.
    pub expected_dimensions: Option<usize>,
}

/// Pooling strategies exposed by the local runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pooling {
    Mean,
    Cls,
    Last,
}

impl Pooling {
    fn to_llama(self) -> LlamaPoolingType {
        match self {
            Pooling::Mean => LlamaPoolingType::Mean,
            Pooling::Cls => LlamaPoolingType::Cls,
            Pooling::Last => LlamaPoolingType::Last,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "mean" => Some(Pooling::Mean),
            "cls" => Some(Pooling::Cls),
            "last" => Some(Pooling::Last),
            _ => None,
        }
    }
}

impl Default for NeuralConfig {
    fn default() -> Self {
        Self {
            max_tokens: DEFAULT_MAX_TOKENS,
            threads: DEFAULT_THREAD_CAP,
            gpu_layers: 0,
            pooling: None,
            expected_dimensions: None,
        }
    }
}

/// A loaded GGUF embedding model.
pub struct NeuralEmbedder {
    model_id: String,
    dimensions: usize,
    path: PathBuf,
    query_prefix: String,
    document_prefix: String,
    max_tokens: u32,
    model: &'static LlamaModel,
    context: Mutex<llama_cpp_2::context::LlamaContext<'static>>,
}

impl fmt::Debug for NeuralEmbedder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NeuralEmbedder")
            .field("model_id", &self.model_id)
            .field("dimensions", &self.dimensions)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl NeuralEmbedder {
    /// Load a model file. This can take a second for a small model.
    pub fn load(
        path: &Path,
        config: &NeuralConfig,
        query_prefix: &str,
        document_prefix: &str,
    ) -> Result<Self> {
        if !path.is_file() {
            return Err(KhemnoraError::NotFound(format!(
                "embedding model {}",
                path.display()
            )));
        }
        let backend = backend()?;
        silence_llama_logs();

        let threads = if config.threads > 0 {
            config.threads
        } else {
            std::thread::available_parallelism()
                .map(|value| value.get().min(DEFAULT_THREAD_CAP as usize) as i32)
                .unwrap_or(4)
        };
        let max_tokens = config.max_tokens.clamp(16, MAX_TOKENS_LIMIT);

        let params = LlamaModelParams::default().with_n_gpu_layers(config.gpu_layers);
        // One process-wide model per identity: loading the same file again must
        // not leak another copy of its weights.
        let fingerprint = crate::embedding_model::model_fingerprint(path)?;
        let key = format!(
            "{}:{fingerprint}:{}",
            path.to_string_lossy(),
            config.gpu_layers
        );
        let model = shared_model(backend, path, &params, key)?;
        let dimensions = usize::try_from(model.n_embd_out())
            .map_err(|_| KhemnoraError::Provider("invalid embedding width".to_string()))?;
        if dimensions == 0 {
            return Err(KhemnoraError::Provider(
                "embedding model reports zero dimensions".to_string(),
            ));
        }
        if let Some(expected) = config.expected_dimensions {
            if expected != dimensions {
                return Err(KhemnoraError::Provider(format!(
                    "embedding model has {dimensions} dimensions, configuration expects {expected}"
                )));
            }
        }

        let mut context_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(max_tokens))
            .with_n_batch(max_tokens)
            .with_n_ubatch(max_tokens.min(512))
            .with_n_seq_max(MAX_BATCH_SEQUENCES as u32)
            .with_n_threads(threads)
            .with_n_threads_batch(threads)
            .with_embeddings(true);
        if let Some(pooling) = config.pooling {
            context_params = context_params.with_pooling_type(pooling.to_llama());
        }
        let context = model
            .new_context(backend, context_params)
            .map_err(|error| {
                KhemnoraError::Provider(format!("cannot create embedding context: {error}"))
            })?;

        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model.gguf".to_string());
        Ok(Self {
            model_id: format!("neural:{file_name}:{dimensions}:{fingerprint}"),
            dimensions,
            path: path.to_path_buf(),
            query_prefix: query_prefix.to_string(),
            document_prefix: document_prefix.to_string(),
            max_tokens,
            model,
            context: Mutex::new(context),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn embed_prefixed(&self, prefix: &str, text: &str) -> Vec<f32> {
        let prepared = prepare_text(prefix, text);
        match self.embed_sequences(std::slice::from_ref(&prepared)) {
            Ok(mut vectors) => vectors.pop().unwrap_or_else(|| vec![0.0; self.dimensions]),
            Err(error) => {
                // The Embedder contract is infallible. A zero vector matches
                // nothing, and the failure stays visible on stderr.
                eprintln!("khemnora: neural embedding failed: {error}");
                vec![0.0; self.dimensions]
            }
        }
    }

    /// Encode as many texts as fit one context window. Sequences share one
    /// graph evaluation, which is what makes indexing batches cheap.
    fn embed_sequences(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let vocab = self.model.vocab();
        let tokenized: Vec<Vec<_>> = texts
            .iter()
            .map(|text| {
                let mut tokens = vocab.tokenize(text.as_bytes(), true, true);
                tokens.truncate(self.max_tokens as usize);
                tokens
            })
            .collect();
        let mut context = self
            .context
            .lock()
            .map_err(|_| KhemnoraError::Provider("embedding context poisoned".to_string()))?;
        let mut output = Vec::with_capacity(texts.len());
        let mut start = 0usize;
        while start < tokenized.len() {
            // Every text starts at position zero; stale KV entries from a
            // longer previous encode must not leak into this one.
            context.clear_kv_cache();
            let mut end = start;
            let mut total = 0usize;
            while end < tokenized.len() && end - start < MAX_BATCH_SEQUENCES {
                let length = tokenized[end].len();
                if end > start && total + length > self.max_tokens as usize {
                    break;
                }
                total += length;
                end += 1;
                if total >= self.max_tokens as usize {
                    break;
                }
            }
            let mut batch = LlamaBatch::new(total.max(1), (end - start) as i32);
            for (sequence, tokens) in tokenized[start..end].iter().enumerate() {
                batch
                    .add_sequence(tokens, sequence as i32, true)
                    .map_err(|error| {
                        KhemnoraError::Provider(format!("embedding batch: {error}"))
                    })?;
            }
            context.encode(&mut batch).map_err(|error| {
                KhemnoraError::Provider(format!("embedding inference: {error}"))
            })?;
            for sequence in 0..(end - start) {
                let raw = context
                    .embeddings_seq_ith(sequence as i32)
                    .map_err(|error| {
                        KhemnoraError::Provider(format!("embedding output: {error}"))
                    })?;
                let mut vector = raw.to_vec();
                if vector.len() != self.dimensions {
                    return Err(KhemnoraError::Provider(format!(
                        "embedding model returned {} values, expected {}",
                        vector.len(),
                        self.dimensions
                    )));
                }
                l2_normalize(&mut vector);
                output.push(vector);
            }
            start = end;
        }
        Ok(output)
    }
}

impl Embedder for NeuralEmbedder {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        self.embed_prefixed(&self.document_prefix, text)
    }

    fn embed_query(&self, text: &str) -> Vec<f32> {
        self.embed_prefixed(&self.query_prefix, text)
    }

    fn embed_batch(&self, texts: &[&str]) -> Vec<Vec<f32>> {
        if texts.is_empty() {
            return Vec::new();
        }
        let prepared: Vec<String> = texts
            .iter()
            .map(|text| prepare_text(&self.document_prefix, text))
            .collect();
        match self.embed_sequences(&prepared) {
            Ok(vectors) => vectors,
            Err(error) => {
                eprintln!("khemnora: neural embedding failed: {error}");
                vec![vec![0.0; self.dimensions]; texts.len()]
            }
        }
    }

    fn is_neural(&self) -> bool {
        true
    }
}

/// Consistent preprocessing shared by documents and queries: trim outer
/// whitespace and prepend the model instruction exactly once.
fn prepare_text(prefix: &str, text: &str) -> String {
    let text = text.trim();
    if prefix.is_empty() || text.starts_with(prefix) {
        text.to_string()
    } else {
        format!("{prefix}{text}")
    }
}

/// One retained model per process. The llama.cpp context borrows its model, so
/// the model is kept for the process lifetime; loading the same identity again
/// reuses it instead of leaking another copy. Switching models retains the
/// previous one until the process exits (documented limitation).
struct SharedModel {
    key: String,
    model: &'static LlamaModel,
}

fn shared_model(
    backend: &'static LlamaBackend,
    path: &Path,
    params: &LlamaModelParams,
    key: String,
) -> Result<&'static LlamaModel> {
    static SHARED: OnceLock<Mutex<Option<SharedModel>>> = OnceLock::new();
    let slot = SHARED.get_or_init(|| Mutex::new(None));
    let mut guard = slot
        .lock()
        .map_err(|_| KhemnoraError::Provider("model cache lock poisoned".to_string()))?;
    if let Some(shared) = guard.as_ref() {
        if shared.key == key {
            return Ok(shared.model);
        }
    }
    let model = LlamaModel::load_from_file(backend, path, params).map_err(|error| {
        KhemnoraError::Provider(format!("cannot load embedding model: {error}"))
    })?;
    let model: &'static LlamaModel = Box::leak(Box::new(model));
    *guard = Some(SharedModel { key, model });
    Ok(model)
}

/// Shared process-wide backend. llama.cpp allows exactly one initialization.
fn backend() -> Result<&'static LlamaBackend> {
    static BACKEND: OnceLock<LlamaBackend> = OnceLock::new();
    static INIT: Mutex<()> = Mutex::new(());
    if let Some(backend) = BACKEND.get() {
        return Ok(backend);
    }
    let _guard = INIT
        .lock()
        .map_err(|_| KhemnoraError::Provider("llama.cpp backend lock poisoned".to_string()))?;
    if BACKEND.get().is_none() {
        let backend = LlamaBackend::init().map_err(|error| {
            KhemnoraError::Provider(format!("cannot initialize llama.cpp: {error}"))
        })?;
        let _ = BACKEND.set(backend);
    }
    BACKEND
        .get()
        .ok_or_else(|| KhemnoraError::Provider("llama.cpp backend unavailable".to_string()))
}

/// llama.cpp writes pages of loader output to stderr by default. Keep it
/// silent unless the user explicitly asks for it.
fn silence_llama_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("KHEMNORA_LLAMA_LOGS").is_none() {
            send_logs_to_tracing(LogOptions::default().with_logs_enabled(false));
        }
    });
}

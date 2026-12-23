//! Local neural embeddings from GGUF models through llama.cpp.
//!
//! Inference is entirely local: the model file is read from disk and no
//! network access, API key or telemetry is involved. One context is shared per
//! process and guarded by a mutex, because a llama.cpp context is `Send` but
//! not `Sync`.
//!
//! Model identity is derived from the file name, output width, a content
//! fingerprint (size plus hashes of the first and last 64 KiB) and the
//! embedding recipe (pooling, prefixes, token limit). Vectors from different
//! identities are never mixed: the index stores `model_id` beside every
//! vector, so changing the recipe re-embeds instead of silently reusing old
//! vectors.

use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};

use llama_cpp_2::context::params::{LlamaContextParams, LlamaPoolingType};
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::send_logs_to_tracing;
use llama_cpp_2::LogOptions;

use crate::embedding::{l2_normalize, Embedder};
use crate::embedding_model::{DEFAULT_MAX_TOKENS, MAX_TOKENS_LIMIT};
use crate::error::{KhemnoraError, Result};
use crate::generation::{
    effective_context_length, truncate_middle, CancelToken, GenerationConfig, GenerationFinish,
    GenerationOutcome, Utf8Stream,
};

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

    pub fn as_str(self) -> &'static str {
        match self {
            Pooling::Mean => "mean",
            Pooling::Cls => "cls",
            Pooling::Last => "last",
        }
    }
}

/// Stable short hash of everything that changes the vector space besides the
/// model file: pooling, query/document prefixes and the token limit.
fn recipe_id(
    pooling: Option<Pooling>,
    query_prefix: &str,
    document_prefix: &str,
    max_tokens: u32,
) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |text: &str| {
        for byte in text.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        // Separator so ("ab","c") and ("a","bc") differ.
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    };
    feed(pooling.map(Pooling::as_str).unwrap_or("auto"));
    feed(query_prefix);
    feed(document_prefix);
    feed(&max_tokens.to_string());
    format!("{hash:016x}")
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
        // Check the GGUF metadata before loading weights: a generation model
        // used as an embedder can fail or crash inside llama.cpp.
        if let Ok(info) = crate::model_capability::read_gguf_info(path) {
            if let Some(architecture) = info.architecture.as_deref() {
                if crate::embedding_model::embedding_architecture(architecture) == Some(false) {
                    return Err(KhemnoraError::Unsupported(format!(
                        "model architecture `{architecture}` is a generation model, \
                         not an embedding model"
                    )));
                }
            }
            if let (Some(expected), Some(actual)) =
                (config.expected_dimensions, info.embedding_length)
            {
                if actual != expected as u64 {
                    return Err(KhemnoraError::Provider(format!(
                        "embedding model metadata says {actual} dimensions, \
                         configuration expects {expected}"
                    )));
                }
            }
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
        let context = serialized_context(model, context_params)?;

        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model.gguf".to_string());
        let recipe = recipe_id(config.pooling, query_prefix, document_prefix, max_tokens);
        Ok(Self {
            model_id: format!("neural:{file_name}:{dimensions}:{fingerprint}:recipe={recipe}"),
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

/// Models retained per process. The llama.cpp context borrows its model, so a
/// model is kept for the process lifetime; this small cache avoids reloading
/// when a user alternates between an embedding and a generation model.
const SHARED_MODEL_SLOTS: usize = 4;

/// One retained model per process. The llama.cpp context borrows its model, so
/// the model is kept for the process lifetime. Loading the same identity again
/// reuses it instead of leaking another copy; the least recently used identity
/// is forgotten beyond the cache capacity (its memory stays mapped until exit,
/// which is a documented limitation).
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
    static SHARED: OnceLock<Mutex<Vec<SharedModel>>> = OnceLock::new();
    let slot = SHARED.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = slot
        .lock()
        .map_err(|_| KhemnoraError::Provider("model cache lock poisoned".to_string()))?;
    if let Some(index) = guard.iter().position(|shared| shared.key == key) {
        let shared = guard.remove(index);
        let model = shared.model;
        guard.push(shared);
        return Ok(model);
    }
    let model = LlamaModel::load_from_file(backend, path, params)
        .map_err(|error| KhemnoraError::Provider(format!("cannot load GGUF model: {error}")))?;
    let model: &'static LlamaModel = Box::leak(Box::new(model));
    if guard.len() >= SHARED_MODEL_SLOTS {
        guard.remove(0);
    }
    guard.push(SharedModel { key, model });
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

/// Create a context while holding a process-wide lock.
///
/// `llama_new_context_with_model` mutates model state during creation, so two
/// contexts must never be created at the same time, even from different
/// threads (the embedding and generation runtimes share one model).
fn serialized_context<'a>(
    model: &'a LlamaModel,
    params: LlamaContextParams,
) -> Result<llama_cpp_2::context::LlamaContext<'a>> {
    static INIT: Mutex<()> = Mutex::new(());
    let _guard = INIT
        .lock()
        .map_err(|_| KhemnoraError::Provider("context creation lock poisoned".to_string()))?;
    model.new_context(backend()?, params).map_err(|error| {
        KhemnoraError::Provider(format!("cannot create llama.cpp context: {error}"))
    })
}

/// A loaded GGUF text-generation model.
///
/// The model weights are shared with the embedding runtime through the same
/// process-wide cache. Every request creates and drops its own llama.cpp
/// context, so KV state never crosses requests.
pub struct Generator {
    model_id: String,
    path: PathBuf,
    context_capacity: u32,
    model: &'static LlamaModel,
}

impl fmt::Debug for Generator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Generator")
            .field("model_id", &self.model_id)
            .field("path", &self.path)
            .field("context_capacity", &self.context_capacity)
            .finish_non_exhaustive()
    }
}

/// Longest prompt batch handed to one llama.cpp decode.
const MAX_PROMPT_BATCH: u32 = 512;

impl Generator {
    /// Load a generation-capable GGUF file. Weights load lazily enough that a
    /// small model takes well under a second; a large one takes longer.
    pub fn load(path: &Path, config: &GenerationConfig) -> Result<Self> {
        config.validate()?;
        if !path.is_file() {
            return Err(KhemnoraError::NotFound(format!(
                "generation model {}",
                path.display()
            )));
        }
        let backend = backend()?;
        silence_llama_logs();
        let params = LlamaModelParams::default().with_n_gpu_layers(config.gpu_layers);
        let fingerprint = crate::embedding_model::model_fingerprint(path)?;
        let key = format!(
            "{}:{fingerprint}:{}",
            path.to_string_lossy(),
            config.gpu_layers
        );
        let model = shared_model(backend, path, &params, key)?;
        let context_capacity = model.n_ctx_train();
        if context_capacity == 0 {
            return Err(KhemnoraError::Provider(
                "generation model reports no context capacity".to_string(),
            ));
        }
        if model.n_vocab() <= 0 {
            return Err(KhemnoraError::Provider(
                "generation model reports an empty vocabulary".to_string(),
            ));
        }
        // Metadata says what the file is; inference alone cannot tell an
        // encoder from a decoder (both return logits). Refuse architectures
        // that are encoder-only in llama.cpp instead of calling their pooled
        // output "generation".
        let architecture = model
            .meta_val_str("general.architecture")
            .unwrap_or_default();
        if encoder_only_architecture(&architecture) {
            return Err(KhemnoraError::Unsupported(format!(
                "model architecture `{architecture}` is encoder-only: it can produce \
                 embeddings but not text generation"
            )));
        }
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model.gguf".to_string());
        Ok(Self {
            model_id: format!("generation:{file_name}:{context_capacity}:{fingerprint}"),
            path: path.to_path_buf(),
            context_capacity,
            model,
        })
    }

    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Largest context the loaded model was trained for.
    pub fn context_capacity(&self) -> u32 {
        self.context_capacity
    }

    /// Generate text without streaming. Check [`GenerationOutcome::finish`]:
    /// a cancelled request returns partial text with `finish = Cancelled`.
    pub fn generate(
        &self,
        prompt: &str,
        config: &GenerationConfig,
        cancel: Option<&CancelToken>,
    ) -> Result<GenerationOutcome> {
        self.generate_streaming(prompt, config, cancel, |_| {})
    }

    /// Generate text, handing each newly completed text fragment to
    /// `on_token`. Fragments are decoded UTF-8, never raw token bytes, so a
    /// multi-byte character split across tokens is emitted exactly once.
    ///
    /// Cancellation is cooperative: it is checked between prompt batches and
    /// between generated tokens. A single llama.cpp decode call cannot be
    /// interrupted from another thread.
    pub fn generate_streaming(
        &self,
        prompt: &str,
        config: &GenerationConfig,
        cancel: Option<&CancelToken>,
        on_token: impl FnMut(&str),
    ) -> Result<GenerationOutcome> {
        let prompt_text = chat_prompt(self.model, prompt, config.chat_template)?;
        self.generate_prepared(prompt_text, config, cancel, on_token)
    }

    /// Like [`Self::generate_streaming`], but sends `system` as its own chat
    /// message when the model template supports one. A template without a
    /// system role falls back to prefixing the user message.
    pub fn generate_chat_streaming(
        &self,
        system: Option<&str>,
        prompt: &str,
        config: &GenerationConfig,
        cancel: Option<&CancelToken>,
        on_token: impl FnMut(&str),
    ) -> Result<GenerationOutcome> {
        let prompt_text =
            chat_prompt_with_system(self.model, system, prompt, config.chat_template)?;
        self.generate_prepared(prompt_text, config, cancel, on_token)
    }

    /// Run generation on an already formatted prompt.
    fn generate_prepared(
        &self,
        prompt_text: String,
        config: &GenerationConfig,
        cancel: Option<&CancelToken>,
        mut on_token: impl FnMut(&str),
    ) -> Result<GenerationOutcome> {
        config.validate()?;
        let started = std::time::Instant::now();
        let cancelled =
            |cancel: Option<&CancelToken>| cancel.is_some_and(CancelToken::is_cancelled);
        let vocab = self.model.vocab();
        let context_length = effective_context_length(self.context_capacity, config.context_length);
        let threads = if config.threads > 0 {
            config.threads
        } else {
            std::thread::available_parallelism()
                .map(|value| value.get().min(DEFAULT_THREAD_CAP as usize) as i32)
                .unwrap_or(4)
        };
        let n_batch = context_length.clamp(1, MAX_PROMPT_BATCH);
        let context_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(context_length))
            .with_n_batch(n_batch)
            .with_n_ubatch(n_batch)
            .with_n_seq_max(1)
            .with_n_threads(threads)
            .with_n_threads_batch(threads)
            .with_offload_kqv(config.gpu_layers > 0);
        let mut context = serialized_context(self.model, context_params)?;

        let tokens = vocab.tokenize(prompt_text.as_bytes(), true, true);
        if tokens.is_empty() {
            return Err(KhemnoraError::Invalid(
                "the prompt produced no tokens".to_string(),
            ));
        }
        if context_length < 2 {
            return Err(KhemnoraError::Invalid(
                "the context window is too small for a prompt and one generated token".to_string(),
            ));
        }
        let max_new = config.max_tokens.min(context_length - 1) as usize;
        let prompt_budget = (context_length as usize) - max_new;
        let (prompt_tokens, dropped) = truncate_middle(&tokens, prompt_budget);
        if prompt_tokens.is_empty() {
            return Err(KhemnoraError::Invalid(
                "the context window leaves no room for the prompt".to_string(),
            ));
        }

        let mut samplers = Vec::new();
        if config.repeat_penalty != 1.0 && config.repeat_last_n > 0 {
            samplers.push(LlamaSampler::penalties(
                self.model.n_vocab(),
                config.repeat_last_n,
                config.repeat_penalty,
                0.0,
                0.0,
            ));
        }
        if config.top_k > 0 {
            samplers.push(LlamaSampler::top_k(config.top_k));
        }
        if config.top_p < 1.0 {
            samplers.push(LlamaSampler::top_p(config.top_p, 1));
        }
        if config.temperature > 0.0 {
            samplers.push(LlamaSampler::temp(config.temperature));
            samplers.push(LlamaSampler::dist(config.seed));
        } else {
            samplers.push(LlamaSampler::greedy());
        }
        let mut sampler = LlamaSampler::chain_simple(samplers);
        // Prompt tokens feed the repetition history.
        sampler.accept_many(prompt_tokens.iter());

        let mut n_past: i32 = 0;
        let mut batch = LlamaBatch::new(n_batch as usize, 1);
        for chunk in prompt_tokens.chunks(n_batch as usize) {
            if cancelled(cancel) {
                return Ok(GenerationOutcome {
                    text: String::new(),
                    finish: GenerationFinish::Cancelled,
                    prompt_tokens: n_past.max(0) as usize,
                    prompt_tokens_dropped: dropped,
                    generated_tokens: 0,
                    context_length,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                });
            }
            batch.clear();
            for (index, token) in chunk.iter().enumerate() {
                batch
                    .add(
                        *token,
                        n_past + index as i32,
                        &[0],
                        index + 1 == chunk.len(),
                    )
                    .map_err(|error| {
                        KhemnoraError::Provider(format!("generation prompt batch: {error}"))
                    })?;
            }
            context.decode(&mut batch).map_err(|error| {
                KhemnoraError::Provider(format!("generation prompt processing: {error}"))
            })?;
            n_past += chunk.len() as i32;
        }

        let mut stream = Utf8Stream::new();
        let mut text = String::new();
        let mut generated = 0usize;
        let mut emitted = 0usize;
        let hold = config.stop.iter().map(String::len).max().unwrap_or(0);
        let mut finish = GenerationFinish::Length;
        while generated < max_new {
            if cancelled(cancel) {
                finish = GenerationFinish::Cancelled;
                break;
            }
            let token = sampler.sample(&context, -1);
            // `llama_sampler_sample` already accepted the token into every
            // sampler of the chain; accepting it again corrupts stateful
            // samplers such as the grammar and repeat penalty.
            if vocab.is_eog(token) {
                finish = GenerationFinish::EndOfGeneration;
                break;
            }
            text.push_str(&stream.push(&vocab.token_to_piece(token, false, None)));
            generated += 1;
            if let Some(index) = config
                .stop
                .iter()
                .filter_map(|stop| text.find(stop.as_str()))
                .min()
            {
                text.truncate(index);
                finish = GenerationFinish::StopSequence;
                break;
            }
            // Hold back the longest possible stop sequence so it can never
            // leak into the stream in pieces.
            let mut safe = text.len().saturating_sub(hold);
            while safe > 0 && !text.is_char_boundary(safe) {
                safe -= 1;
            }
            if safe > emitted {
                on_token(&text[emitted..safe]);
                emitted = safe;
            }
            if generated < max_new {
                batch.clear();
                batch.add(token, n_past, &[0], true).map_err(|error| {
                    KhemnoraError::Provider(format!("generation token batch: {error}"))
                })?;
                context.decode(&mut batch).map_err(|error| {
                    KhemnoraError::Provider(format!("generation inference: {error}"))
                })?;
                n_past += 1;
            }
        }
        if finish == GenerationFinish::StopSequence {
            // The stop text is not returned; drop any incomplete trailing bytes
            // from the token that completed it.
            let _ = stream.finish();
        } else {
            text.push_str(&stream.finish());
        }
        if emitted < text.len() {
            on_token(&text[emitted..]);
        }
        Ok(GenerationOutcome {
            text,
            finish,
            prompt_tokens: prompt_tokens.len(),
            prompt_tokens_dropped: dropped,
            generated_tokens: generated,
            context_length,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Architectures that llama.cpp treats as encoder-only. They produce pooled
/// embeddings, not a next-token distribution, even though decoding returns
/// logits. Names are compared case-insensitively.
fn encoder_only_architecture(architecture: &str) -> bool {
    matches!(
        architecture.trim().to_ascii_lowercase().as_str(),
        "bert" | "nomic-bert" | "jina-bert-v2"
    )
}

/// Apply the model's own chat template when asked and available. Models
/// without a template receive the messages joined by blank lines.
fn chat_prompt(model: &LlamaModel, prompt: &str, apply: bool) -> Result<String> {
    chat_prompt_messages(model, &[("user", prompt)], apply)
}

/// Format chat messages with the model template, falling back to plain text.
fn chat_prompt_messages(
    model: &LlamaModel,
    messages: &[(&str, &str)],
    apply: bool,
) -> Result<String> {
    let plain = || {
        messages
            .iter()
            .map(|(_, content)| *content)
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    if !apply {
        return Ok(plain());
    }
    let template = match model.chat_template(None) {
        Ok(template) => template,
        Err(_) => return Ok(plain()),
    };
    let messages = messages
        .iter()
        .map(|(role, content)| {
            LlamaChatMessage::new(role.to_string(), content.to_string())
                .map_err(|error| KhemnoraError::Provider(format!("chat message: {error}")))
        })
        .collect::<Result<Vec<_>>>()?;
    model
        .apply_chat_template(&template, &messages, true)
        .map_err(|error| {
            KhemnoraError::Provider(format!(
                "the model chat template failed ({error}); retry with chat_template disabled"
            ))
        })
}

/// Format an optional system message plus the user prompt.
///
/// A template that rejects the system role falls back to one user message
/// that starts with the system text, which is what every model accepted
/// before this distinction existed.
fn chat_prompt_with_system(
    model: &LlamaModel,
    system: Option<&str>,
    prompt: &str,
    apply: bool,
) -> Result<String> {
    let system = system.map(str::trim).filter(|system| !system.is_empty());
    let Some(system) = system else {
        return chat_prompt(model, prompt, apply);
    };
    match chat_prompt_messages(model, &[("system", system), ("user", prompt)], apply) {
        Ok(formatted) => Ok(formatted),
        Err(_) => chat_prompt(model, &format!("{system}\n\n{prompt}"), apply),
    }
}

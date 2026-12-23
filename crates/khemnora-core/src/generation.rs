//! Local text generation settings, validation and cancellation.
//!
//! The llama.cpp runtime that executes these settings lives in
//! [`crate::neural`]. This module has no native dependency, so configuration
//! can be parsed, validated and tested in every build. A build without the
//! `neural` feature reports generation as unsupported instead of pretending.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::{KhemnoraError, Result};

/// Generated tokens when the user does not choose a limit.
pub const DEFAULT_MAX_TOKENS: u32 = 256;
/// Hard upper bound for one request.
pub const MAX_NEW_TOKENS_LIMIT: u32 = 8192;
/// Context window used when the user does not ask for one.
pub const DEFAULT_CONTEXT_LENGTH: u32 = 4096;
/// Smallest context this runtime accepts.
pub const MIN_CONTEXT_LENGTH: u32 = 128;
/// Hard upper bound accepted from configuration. The loaded model's real
/// capacity is always the stricter limit.
pub const MAX_CONTEXT_LENGTH: u32 = 1_048_576;
/// Overrides the generation model file for one process.
pub const MODEL_FILE_ENV: &str = "KHEMNORA_GEN_MODEL";

pub const DEFAULT_TEMPERATURE: f32 = 0.8;
pub const DEFAULT_TOP_K: i32 = 40;
pub const DEFAULT_TOP_P: f32 = 0.95;
pub const DEFAULT_REPEAT_PENALTY: f32 = 1.1;
/// How many previous tokens the repeat penalty looks at.
pub const DEFAULT_REPEAT_LAST_N: i32 = 64;
/// Fixed default seed: the same prompt and settings reproduce the same text.
pub const DEFAULT_SEED: u32 = 0x4B48_454D;

fn default_max_tokens() -> u32 {
    DEFAULT_MAX_TOKENS
}

fn default_context_length() -> u32 {
    DEFAULT_CONTEXT_LENGTH
}

fn default_temperature() -> f32 {
    DEFAULT_TEMPERATURE
}

fn default_top_k() -> i32 {
    DEFAULT_TOP_K
}

fn default_top_p() -> f32 {
    DEFAULT_TOP_P
}

fn default_repeat_penalty() -> f32 {
    DEFAULT_REPEAT_PENALTY
}

fn default_repeat_last_n() -> i32 {
    DEFAULT_REPEAT_LAST_N
}

fn default_seed() -> u32 {
    DEFAULT_SEED
}

/// Persisted generation settings (`[generation]` in `config.toml`).
///
/// Every field has a default so an old configuration keeps parsing. Model
/// selection is explicit: the runtime never guesses that an arbitrary installed
/// GGUF is a text model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationConfig {
    /// Registry-style model name or file stem under the vault model directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Explicit model file. Relative paths are resolved against the vault.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_path: Option<String>,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    /// Total context window; `0` means automatic (model capacity, capped).
    #[serde(default = "default_context_length")]
    pub context_length: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_top_k")]
    pub top_k: i32,
    #[serde(default = "default_top_p")]
    pub top_p: f32,
    #[serde(default = "default_repeat_penalty")]
    pub repeat_penalty: f32,
    #[serde(default = "default_repeat_last_n")]
    pub repeat_last_n: i32,
    #[serde(default = "default_seed")]
    pub seed: u32,
    /// Stop sequences; generation ends before them and they are not returned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop: Vec<String>,
    /// Worker threads; `0` picks a sensible default.
    #[serde(default)]
    pub threads: i32,
    /// Layers offloaded to the GPU. Only effective in a GPU build.
    #[serde(default)]
    pub gpu_layers: u32,
    /// Wrap the prompt in the model's chat template when it has one.
    #[serde(default = "default_true")]
    pub chat_template: bool,
}

fn default_true() -> bool {
    true
}

impl Default for GenerationConfig {
    fn default() -> Self {
        Self {
            model: None,
            model_path: None,
            max_tokens: DEFAULT_MAX_TOKENS,
            context_length: DEFAULT_CONTEXT_LENGTH,
            temperature: DEFAULT_TEMPERATURE,
            top_k: DEFAULT_TOP_K,
            top_p: DEFAULT_TOP_P,
            repeat_penalty: DEFAULT_REPEAT_PENALTY,
            repeat_last_n: DEFAULT_REPEAT_LAST_N,
            seed: DEFAULT_SEED,
            stop: Vec::new(),
            threads: 0,
            gpu_layers: 0,
            chat_template: true,
        }
    }
}

/// Longest accepted stop string, in bytes.
pub const MAX_STOP_SEQUENCE_BYTES: usize = 256;
/// Most stop strings accepted per request.
pub const MAX_STOP_SEQUENCES: usize = 16;

impl GenerationConfig {
    /// Reject values the runtime cannot honour. Every message names the field
    /// and the accepted range, so a bad configuration is never silently
    /// clamped into different behavior.
    pub fn validate(&self) -> Result<()> {
        if self.max_tokens == 0 || self.max_tokens > MAX_NEW_TOKENS_LIMIT {
            return Err(KhemnoraError::Invalid(format!(
                "max_tokens must be between 1 and {MAX_NEW_TOKENS_LIMIT}, got {}",
                self.max_tokens
            )));
        }
        if self.context_length != 0
            && !(MIN_CONTEXT_LENGTH..=MAX_CONTEXT_LENGTH).contains(&self.context_length)
        {
            return Err(KhemnoraError::Invalid(format!(
                "context_length must be 0 (automatic) or between {MIN_CONTEXT_LENGTH} and \
                 {MAX_CONTEXT_LENGTH}, got {}",
                self.context_length
            )));
        }
        if !self.temperature.is_finite() || !(0.0..=4.0).contains(&self.temperature) {
            return Err(KhemnoraError::Invalid(format!(
                "temperature must be between 0.0 and 4.0, got {}",
                self.temperature
            )));
        }
        if !(0..=1_000_000).contains(&self.top_k) {
            return Err(KhemnoraError::Invalid(format!(
                "top_k must be between 0 and 1000000, got {}",
                self.top_k
            )));
        }
        if !self.top_p.is_finite() || !(0.0..=1.0).contains(&self.top_p) {
            return Err(KhemnoraError::Invalid(format!(
                "top_p must be between 0.0 and 1.0, got {}",
                self.top_p
            )));
        }
        if !self.repeat_penalty.is_finite()
            || self.repeat_penalty <= 0.0
            || self.repeat_penalty > 4.0
        {
            return Err(KhemnoraError::Invalid(format!(
                "repeat_penalty must be greater than 0.0 and at most 4.0, got {}",
                self.repeat_penalty
            )));
        }
        if !(0..=1_000_000).contains(&self.repeat_last_n) {
            return Err(KhemnoraError::Invalid(format!(
                "repeat_last_n must be between 0 and 1000000, got {}",
                self.repeat_last_n
            )));
        }
        if !(-1..=1024).contains(&self.threads) {
            return Err(KhemnoraError::Invalid(format!(
                "threads must be -1 or between 0 and 1024, got {}",
                self.threads
            )));
        }
        if self.gpu_layers > 1000 {
            return Err(KhemnoraError::Invalid(format!(
                "gpu_layers must be at most 1000, got {}",
                self.gpu_layers
            )));
        }
        if self.stop.len() > MAX_STOP_SEQUENCES {
            return Err(KhemnoraError::Invalid(format!(
                "at most {MAX_STOP_SEQUENCES} stop sequences are supported, got {}",
                self.stop.len()
            )));
        }
        for stop in &self.stop {
            if stop.is_empty() {
                return Err(KhemnoraError::Invalid(
                    "a stop sequence must not be empty".to_string(),
                ));
            }
            if stop.len() > MAX_STOP_SEQUENCE_BYTES {
                return Err(KhemnoraError::Invalid(format!(
                    "a stop sequence is limited to {MAX_STOP_SEQUENCE_BYTES} bytes"
                )));
            }
        }
        Ok(())
    }
}

/// Cooperative cancellation shared between a caller (UI thread) and a running
/// generation. Cheap to clone; every clone observes the same flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the running generation to stop at its next checkpoint.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Error form, for code paths that prefer `?` over a manual check.
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(KhemnoraError::Cancelled(
                "generation was cancelled".to_string(),
            ))
        } else {
            Ok(())
        }
    }
}

/// Why a generation stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationFinish {
    /// The model produced its end-of-generation token.
    EndOfGeneration,
    /// A configured stop sequence was produced.
    StopSequence,
    /// The token limit was reached.
    Length,
    /// The caller cancelled.
    Cancelled,
}

impl GenerationFinish {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::EndOfGeneration => "end_of_generation",
            Self::StopSequence => "stop_sequence",
            Self::Length => "length",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Result of one generation request. Partial text is preserved for cancelled
/// and failed-mid-stream requests so the caller can show what was produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationOutcome {
    pub text: String,
    pub finish: GenerationFinish,
    /// Tokens in the prompt actually evaluated (after any truncation).
    pub prompt_tokens: usize,
    /// Tokens dropped from the middle of an over-long prompt.
    pub prompt_tokens_dropped: usize,
    pub generated_tokens: usize,
    /// Context window the request ran with.
    pub context_length: u32,
    pub elapsed_ms: u64,
}

/// Effective context length: never larger than what the loaded model was
/// trained for, never smaller than one token.
pub fn effective_context_length(model_train: u32, requested: u32) -> u32 {
    let train = model_train.max(1);
    let wanted = if requested == 0 {
        DEFAULT_CONTEXT_LENGTH
    } else {
        requested
    };
    wanted.clamp(1, train)
}

/// Keep the beginning (instructions, system prompt) and the end (the actual
/// question) of an over-long prompt, dropping whole tokens from the middle.
/// Returns the kept items and how many were dropped.
pub fn truncate_middle<T: Clone>(items: &[T], budget: usize) -> (Vec<T>, usize) {
    if items.len() <= budget {
        return (items.to_vec(), 0);
    }
    if budget == 0 {
        return (Vec::new(), items.len());
    }
    let head = budget / 4;
    let tail = budget - head;
    let mut kept = Vec::with_capacity(budget);
    kept.extend_from_slice(&items[..head]);
    kept.extend_from_slice(&items[items.len() - tail..]);
    (kept, items.len() - budget)
}

/// Incremental UTF-8 decoder for token pieces.
///
/// A token may end in the middle of a multi-byte character. `push` returns only
/// the complete characters; the remainder is carried to the next token. This
/// is what keeps streamed output free of duplicate or broken fragments.
#[derive(Debug, Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw token bytes and return the newly complete text.
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let complete = match std::str::from_utf8(&self.pending) {
            Ok(text) => text.len(),
            Err(error) => error.valid_up_to(),
        };
        if complete == 0 {
            return String::new();
        }
        let text = String::from_utf8_lossy(&self.pending[..complete]).into_owned();
        self.pending.drain(..complete);
        text
    }

    /// Flush the tail, replacing any incomplete character.
    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let text = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        text
    }
}

/// Model file selected for generation from configuration alone: the
/// environment override, then `[generation]` model path, then a named file in
/// the vault model directory. Never guesses among installed files: an
/// embedding model must not be picked for generation by accident.
pub fn configured_model_path(config: &crate::config::Config) -> Option<PathBuf> {
    std::env::var_os(MODEL_FILE_ENV)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| {
            config
                .generation
                .model_path
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .map(|value| crate::embedding_model::resolve_model_path(config, value))
        })
        .or_else(|| {
            config.generation.model.as_deref().and_then(|name| {
                let path = crate::embedding_model::models_dir(config)
                    .join(format!("{}.gguf", name.trim()));
                path.is_file().then_some(path)
            })
        })
}

/// Run one local generation request. Without the `neural` feature this returns
/// an explicit unsupported error; it never falls back to a remote provider.
#[cfg(feature = "neural")]
pub fn generate_text(
    path: &Path,
    prompt: &str,
    config: &GenerationConfig,
    cancel: Option<&CancelToken>,
    on_token: impl FnMut(&str),
) -> Result<GenerationOutcome> {
    crate::neural::Generator::load(path, config)?
        .generate_streaming(prompt, config, cancel, on_token)
}

/// Like [`generate_text`], but keeps the system message separate so the
/// model's chat template can format it as its own role.
#[cfg(feature = "neural")]
pub fn generate_chat(
    path: &Path,
    system: Option<&str>,
    prompt: &str,
    config: &GenerationConfig,
    cancel: Option<&CancelToken>,
    on_token: impl FnMut(&str),
) -> Result<GenerationOutcome> {
    crate::neural::Generator::load(path, config)?
        .generate_chat_streaming(system, prompt, config, cancel, on_token)
}

/// No local model runtime in this build.
#[cfg(not(feature = "neural"))]
pub fn generate_text(
    _path: &Path,
    _prompt: &str,
    _config: &GenerationConfig,
    _cancel: Option<&CancelToken>,
    _on_token: impl FnMut(&str),
) -> Result<GenerationOutcome> {
    Err(KhemnoraError::Provider(
        "this build has no local model runtime (neural feature disabled)".to_string(),
    ))
}

/// No local model runtime in this build.
#[cfg(not(feature = "neural"))]
pub fn generate_chat(
    _path: &Path,
    _system: Option<&str>,
    _prompt: &str,
    _config: &GenerationConfig,
    _cancel: Option<&CancelToken>,
    _on_token: impl FnMut(&str),
) -> Result<GenerationOutcome> {
    Err(KhemnoraError::Provider(
        "this build has no local model runtime (neural feature disabled)".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        GenerationConfig::default().validate().unwrap();
    }

    #[test]
    fn rejects_out_of_range_values() {
        let cases: Vec<GenerationConfig> = vec![
            GenerationConfig {
                max_tokens: 0,
                ..Default::default()
            },
            GenerationConfig {
                max_tokens: MAX_NEW_TOKENS_LIMIT + 1,
                ..Default::default()
            },
            GenerationConfig {
                context_length: 64,
                ..Default::default()
            },
            GenerationConfig {
                temperature: -0.1,
                ..Default::default()
            },
            GenerationConfig {
                temperature: f32::NAN,
                ..Default::default()
            },
            GenerationConfig {
                top_k: -1,
                ..Default::default()
            },
            GenerationConfig {
                top_p: 1.5,
                ..Default::default()
            },
            GenerationConfig {
                repeat_penalty: 0.0,
                ..Default::default()
            },
            GenerationConfig {
                repeat_last_n: -2,
                ..Default::default()
            },
            GenerationConfig {
                threads: -2,
                ..Default::default()
            },
            GenerationConfig {
                stop: vec![String::new()],
                ..Default::default()
            },
            GenerationConfig {
                stop: vec!["x".repeat(MAX_STOP_SEQUENCE_BYTES + 1)],
                ..Default::default()
            },
        ];
        for config in cases {
            assert!(config.validate().is_err(), "{config:?} should be rejected");
        }
    }

    #[test]
    fn zero_context_and_zero_top_k_are_valid() {
        let config = GenerationConfig {
            context_length: 0,
            top_k: 0,
            temperature: 0.0,
            ..Default::default()
        };
        config.validate().unwrap();
    }

    #[test]
    fn context_never_exceeds_model_capacity() {
        assert_eq!(effective_context_length(2048, 8192), 2048);
        assert_eq!(effective_context_length(8192, 0), DEFAULT_CONTEXT_LENGTH);
        assert_eq!(effective_context_length(8192, 1024), 1024);
        assert_eq!(effective_context_length(0, 512), 1);
    }

    #[test]
    fn truncation_keeps_head_and_tail() {
        let items: Vec<u32> = (0..100).collect();
        let (kept, dropped) = truncate_middle(&items, 20);
        assert_eq!(dropped, 80);
        assert_eq!(kept.len(), 20);
        assert_eq!(kept[..5], [0, 1, 2, 3, 4]);
        assert_eq!(kept[19], 99);
        let (all, none) = truncate_middle(&items, 100);
        assert_eq!(all, items);
        assert_eq!(none, 0);
    }

    #[test]
    fn utf8_stream_joins_split_characters() {
        let bytes = "กำลัง".as_bytes();
        let mut stream = Utf8Stream::new();
        let mut text = String::new();
        for byte in bytes {
            text.push_str(&stream.push(std::slice::from_ref(byte)));
        }
        text.push_str(&stream.finish());
        assert_eq!(text, "กำลัง");
    }

    #[test]
    fn cancel_token_is_shared() {
        let token = CancelToken::new();
        let clone = token.clone();
        assert!(!clone.is_cancelled());
        token.cancel();
        assert!(clone.is_cancelled());
        assert!(clone.check().is_err());
    }
}

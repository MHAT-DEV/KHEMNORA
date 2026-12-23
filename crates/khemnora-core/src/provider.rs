//! Optional AI provider adapters.
//!
//! Providers are optional: every deterministic KHEMNORA operation works
//! without them. Credentials come from the environment, never from the vault
//! config file.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{AiConfig, Config};
use crate::error::{KhemnoraError, Result};
use crate::generation::{CancelToken, GenerationConfig, GenerationFinish};

/// Environment variable holding the provider API key.
pub const API_KEY_ENV: &str = "KHEMNORA_API_KEY";

/// Request timeout for one completion, in seconds.
const REQUEST_TIMEOUT_SECS: u64 = 120;

/// Maximum body excerpt included in provider error messages.
const ERROR_BODY_EXCERPT: usize = 200;

/// Chat completions endpoint for an OpenAI-compatible base URL.
///
/// `base_url` must include the API version segment, e.g.
/// `http://localhost:11434/v1` (Ollama) or `https://api.openai.com/v1` (OpenAI).
pub fn chat_url(base_url: &str) -> String {
    format!("{}/chat/completions", base_url.trim_end_matches('/'))
}

/// Build the JSON body for a chat completions request.
///
/// The system message is included only when set, and `max_tokens` only when the
/// request specifies a limit.
pub fn build_chat_payload(model: &str, request: &CompletionRequest) -> Value {
    let mut messages = Vec::new();
    if let Some(system) = request
        .system
        .as_deref()
        .map(str::trim)
        .filter(|system| !system.is_empty())
    {
        messages.push(json!({ "role": "system", "content": system }));
    }
    messages.push(json!({ "role": "user", "content": request.prompt }));

    let mut payload = json!({
        "model": model,
        "messages": messages,
        "temperature": request.temperature,
    });
    if let Some(max_tokens) = request.max_tokens {
        payload["max_tokens"] = json!(max_tokens);
    }
    payload
}

/// Parse a chat completions response body.
///
/// Falls back to `fallback_model` when the response does not name a model.
pub fn parse_chat_response(body: &str, fallback_model: &str) -> Result<CompletionResponse> {
    let value: Value = serde_json::from_str(body).map_err(|error| {
        KhemnoraError::Provider(format!("provider returned malformed JSON: {error}"))
    })?;
    let text = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            KhemnoraError::Provider(
                "provider response is missing `choices[0].message.content`".to_string(),
            )
        })?;
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .filter(|model| !model.is_empty())
        .unwrap_or(fallback_model);
    Ok(CompletionResponse {
        text: text.to_string(),
        model: model.to_string(),
    })
}

/// Short single-line excerpt of a response body for error messages.
fn excerpt(body: &str, max: usize) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let truncated: String = flat.chars().take(max).collect();
        format!("{truncated}...")
    }
}

/// Remove every occurrence of `secret` from `text`.
///
/// Provider error bodies and transport messages are untrusted and may echo the
/// credential back (for example `invalid key: sk-...`), so they are scrubbed
/// before they can reach a log or a terminal.
fn redact_secret(text: &str, secret: Option<&str>) -> String {
    match secret.map(str::trim).filter(|secret| !secret.is_empty()) {
        Some(secret) => text.replace(secret, "<redacted>"),
        None => text.to_string(),
    }
}

/// One completion request. Providers are chat-completion shaped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionRequest {
    pub system: Option<String>,
    pub prompt: String,
    pub max_tokens: Option<usize>,
    pub temperature: f32,
}

impl Default for CompletionRequest {
    fn default() -> Self {
        Self {
            system: None,
            prompt: String::new(),
            max_tokens: None,
            temperature: 0.0,
        }
    }
}

impl CompletionRequest {
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            ..Self::default()
        }
    }

    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: usize) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }
}

/// Provider response with the model that produced it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionResponse {
    pub text: String,
    pub model: String,
}

/// A language-model provider. Implementations must be safe to share.
pub trait LanguageProvider: std::fmt::Debug + Send + Sync {
    /// Adapter name, e.g. `openai-compatible`.
    fn name(&self) -> &str;

    /// Model identifier, e.g. `gpt-4o-mini` or `llama3.2`.
    fn model(&self) -> &str;

    /// Total context window when the provider knows it. Used to size prompts
    /// and output caps for structured tasks; `None` means unknown.
    fn context_length(&self) -> Option<u32> {
        None
    }

    /// Run one completion.
    fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse>;
}

/// OpenAI-compatible chat completions provider.
///
/// Works with OpenAI, Ollama (`/v1`), LM Studio, vLLM and other services that
/// expose `POST {base_url}/chat/completions`. `base_url` must include the API
/// version segment, e.g. `http://localhost:11434/v1` or `https://api.openai.com/v1`.
#[derive(Clone)]
pub struct OpenAICompatibleProvider {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

/// The API key is a credential: it is never rendered, only its presence.
impl fmt::Debug for OpenAICompatibleProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAICompatibleProvider")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl OpenAICompatibleProvider {
    pub fn new(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: Option<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key,
        }
    }

    /// Build from vault config, reading the key from [`API_KEY_ENV`].
    pub fn from_config(config: &AiConfig) -> Self {
        Self::new(
            &config.base_url,
            &config.model,
            std::env::var(API_KEY_ENV)
                .ok()
                .filter(|key| !key.is_empty()),
        )
    }
}

impl LanguageProvider for OpenAICompatibleProvider {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    fn model(&self) -> &str {
        &self.model
    }

    fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let url = chat_url(&self.base_url);
        let payload = build_chat_payload(&self.model, request);
        let body = serde_json::to_string(&payload).map_err(|error| {
            KhemnoraError::Provider(format!("failed to encode provider request: {error}"))
        })?;
        let key = self
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty());

        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build();
        let mut http = agent.post(&url).set("Content-Type", "application/json");
        if let Some(key) = key {
            http = http.set("Authorization", &format!("Bearer {key}"));
        }

        match http.send_string(&body) {
            Ok(response) => {
                let text = response.into_string().map_err(|error| {
                    KhemnoraError::Provider(format!("failed to read provider response: {error}"))
                })?;
                parse_chat_response(&text, &self.model)
            }
            Err(ureq::Error::Status(status, response)) => {
                let text = response.into_string().unwrap_or_default();
                let excerpt = redact_secret(&excerpt(&text, ERROR_BODY_EXCERPT), key);
                Err(KhemnoraError::Provider(format!(
                    "provider returned HTTP {status}: {excerpt}"
                )))
            }
            Err(ureq::Error::Transport(transport)) => {
                let message = redact_secret(&transport.to_string(), key);
                Err(KhemnoraError::Provider(format!(
                    "provider request failed: {message}"
                )))
            }
        }
    }
}

/// Build the provider described by `config`.
pub fn provider_from_config(config: &AiConfig) -> Result<Box<dyn LanguageProvider>> {
    match config.provider.as_str() {
        "openai-compatible" | "ollama" => {
            Ok(Box::new(OpenAICompatibleProvider::from_config(config)))
        }
        other => Err(KhemnoraError::Config(format!(
            "unknown AI provider `{other}` (expected openai-compatible or ollama)"
        ))),
    }
}

/// Provider name that selects the in-process GGUF runtime.
pub const LOCAL_PROVIDER: &str = "local";

/// A [`LanguageProvider`] backed by KHEMNORA's own local GGUF runtime.
///
/// Nothing leaves the machine: there is no HTTP client here. The model file is
/// the one selected for generation, and the configuration is the vault's
/// `[generation]` section. Cancellation is cooperative and shared with the
/// caller through [`CancelToken`].
#[derive(Debug, Clone)]
pub struct LocalProvider {
    model_path: PathBuf,
    model_name: String,
    config: GenerationConfig,
    cancel: Option<CancelToken>,
}

impl LocalProvider {
    pub fn new(model_path: impl Into<PathBuf>, config: GenerationConfig) -> Self {
        let model_path = model_path.into();
        let model_name = model_path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "local-model".to_string());
        Self {
            model_path,
            model_name,
            config,
            cancel: None,
        }
    }

    /// Attach a cancellation token observed by the running generation.
    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Attach a token when one exists.
    pub fn with_optional_cancel(mut self, cancel: Option<CancelToken>) -> Self {
        self.cancel = cancel;
        self
    }

    /// Build from the vault's generation selection.
    pub fn from_vault(config: &Config) -> Result<Self> {
        let path = crate::generation::configured_model_path(config).ok_or_else(|| {
            KhemnoraError::Config(
                "no text generation model is selected; install a GGUF file and select it in \
                 Settings or set [generation] model_path"
                    .to_string(),
            )
        })?;
        if !path.is_file() {
            return Err(KhemnoraError::NotFound(format!(
                "generation model {}",
                path.display()
            )));
        }
        Ok(Self::new(path, config.generation.clone()))
    }
}

impl LanguageProvider for LocalProvider {
    fn name(&self) -> &str {
        LOCAL_PROVIDER
    }

    fn model(&self) -> &str {
        &self.model_name
    }

    /// The vault's configured window, or `None` when it is automatic: the
    /// runtime then picks the model capacity and callers cannot size against it.
    fn context_length(&self) -> Option<u32> {
        (self.config.context_length > 0).then_some(self.config.context_length)
    }

    fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let mut config = self.config.clone();
        if let Some(max_tokens) = request.max_tokens {
            config.max_tokens = max_tokens.min(u32::MAX as usize) as u32;
        }
        config.temperature = request.temperature;
        config.validate()?;
        let outcome = crate::generation::generate_chat(
            &self.model_path,
            request.system.as_deref(),
            &request.prompt,
            &config,
            self.cancel.as_ref(),
            |_| {},
        )?;
        if outcome.finish == GenerationFinish::Cancelled {
            return Err(KhemnoraError::Cancelled(
                "local generation was cancelled".to_string(),
            ));
        }
        Ok(CompletionResponse {
            text: outcome.text,
            model: self.model_name.clone(),
        })
    }
}

/// Resolve the language provider for a vault.
///
/// An explicit `[ai]` section wins, except `provider = "local"` which selects
/// the in-process runtime. Without `[ai]`, a selected generation model is used
/// locally. There is no fallback from local inference to a remote endpoint: a
/// missing local model is an error the user must resolve.
pub fn provider_for_vault(config: &Config) -> Result<Box<dyn LanguageProvider>> {
    provider_for_vault_with_cancel(config, None)
}

/// Same as [`provider_for_vault`], attaching a cancellation token to local
/// inference so a caller can stop a long request between tokens.
pub fn provider_for_vault_with_cancel(
    config: &Config,
    cancel: Option<CancelToken>,
) -> Result<Box<dyn LanguageProvider>> {
    if let Some(ai) = &config.ai {
        if ai.provider.eq_ignore_ascii_case(LOCAL_PROVIDER) {
            return Ok(Box::new(
                LocalProvider::from_vault(config)?.with_optional_cancel(cancel),
            ));
        }
        return provider_from_config(ai);
    }
    if crate::generation::configured_model_path(config).is_some() {
        return Ok(Box::new(
            LocalProvider::from_vault(config)?.with_optional_cancel(cancel),
        ));
    }
    Err(KhemnoraError::Config(format!(
        "no AI provider configured: select a local GGUF generation model or add an [ai] \
         section with base_url and model to {}",
        config.config_path().display()
    )))
}

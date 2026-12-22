//! Runtime verification of local GGUF models.
//!
//! Metadata compatibility is a guess. This module establishes what the local
//! llama.cpp runtime can actually do with one file: load it, encode a few
//! texts or generate a few tokens, and record the evidence beside the model.
//! Evidence is invalidated when the file identity or the backend version
//! changes. Embedding and generation evidence are stored separately.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::now_rfc3339;

/// Suffix of the evidence file written beside a model.
pub const EVIDENCE_SUFFIX: &str = ".runtime.json";
/// Suffix of the text-generation evidence file. Kept separate from the
/// embedding evidence so verifying one task never erases the other.
pub const GENERATION_EVIDENCE_SUFFIX: &str = ".generation.runtime.json";

/// What is known about one model file at runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStatus {
    /// Metadata says the task matches, but the runtime never loaded it.
    MetadataCompatible,
    /// The runtime has not tried this file (or the evidence is stale).
    RuntimeUnknown,
    /// The model loaded and produced a valid embedding.
    LoadVerified,
    /// Load plus task-specific smoke checks passed.
    InferenceVerified,
    /// llama.cpp refused or crashed on this file.
    LoadFailed,
    /// The runtime has no capability for this model kind.
    Unsupported,
}

impl RuntimeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MetadataCompatible => "metadata_compatible",
            Self::RuntimeUnknown => "runtime_unknown",
            Self::LoadVerified => "load_verified",
            Self::InferenceVerified => "inference_verified",
            Self::LoadFailed => "load_failed",
            Self::Unsupported => "unsupported",
        }
    }

    pub fn is_verified(self) -> bool {
        matches!(self, Self::LoadVerified | Self::InferenceVerified)
    }
}

/// Persisted proof of one runtime check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeEvidence {
    pub model_file: String,
    pub file_size: u64,
    /// Content fingerprint from the embedding layer (size plus head/tail hashes).
    pub fingerprint: String,
    /// Backend and application version that produced this evidence.
    pub backend_version: String,
    pub status: RuntimeStatus,
    pub dimensions: Option<usize>,
    /// `embedding` or `text_generation`; empty in evidence from older builds.
    #[serde(default)]
    pub task: String,
    /// Tokens actually generated, for text-generation evidence.
    #[serde(default)]
    pub generated_tokens: Option<usize>,
    /// Context window the request ran with, for text-generation evidence.
    #[serde(default)]
    pub context_length: Option<u32>,
    pub detail: String,
    /// Wall-clock duration of the check in milliseconds.
    pub elapsed_ms: u64,
    pub checked_at: String,
}

/// Identity string of the local backend. Evidence from another version is
/// ignored rather than trusted.
pub fn backend_version() -> String {
    format!(
        "khemnora {} / llama.cpp / {}",
        env!("CARGO_PKG_VERSION"),
        if cfg!(feature = "cuda") {
            "cuda"
        } else if cfg!(feature = "vulkan") {
            "vulkan"
        } else if cfg!(feature = "metal") {
            "metal"
        } else {
            "cpu"
        }
    )
}

pub fn evidence_path(model: &Path) -> PathBuf {
    evidence_path_with(model, EVIDENCE_SUFFIX)
}

/// Evidence file for text generation, beside the model.
pub fn generation_evidence_path(model: &Path) -> PathBuf {
    evidence_path_with(model, GENERATION_EVIDENCE_SUFFIX)
}

fn evidence_path_with(model: &Path, suffix: &str) -> PathBuf {
    let mut name = model.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn identity_matches(evidence: &RuntimeEvidence, model: &Path) -> bool {
    if evidence.backend_version != backend_version() {
        return false;
    }
    let Ok(metadata) = std::fs::metadata(model) else {
        return false;
    };
    if metadata.len() != evidence.file_size {
        return false;
    }
    match crate::embedding_model::model_fingerprint(model) {
        Ok(fingerprint) => fingerprint == evidence.fingerprint,
        Err(_) => false,
    }
}

/// Stored evidence for this exact file and backend, if any.
pub fn load_evidence(model: &Path) -> Option<RuntimeEvidence> {
    load_evidence_at(model, EVIDENCE_SUFFIX)
}

/// Stored text-generation evidence for this exact file and backend.
pub fn load_generation_evidence(model: &Path) -> Option<RuntimeEvidence> {
    load_evidence_at(model, GENERATION_EVIDENCE_SUFFIX)
}

fn load_evidence_at(model: &Path, suffix: &str) -> Option<RuntimeEvidence> {
    let raw = std::fs::read_to_string(evidence_path_with(model, suffix)).ok()?;
    let evidence: RuntimeEvidence = serde_json::from_str(&raw).ok()?;
    identity_matches(&evidence, model).then_some(evidence)
}

/// Status for a model from stored evidence, or unknown.
pub fn runtime_status(model: &Path) -> RuntimeStatus {
    load_evidence(model)
        .map(|evidence| evidence.status)
        .unwrap_or(RuntimeStatus::RuntimeUnknown)
}

/// Status for a model from stored generation evidence, or unknown.
pub fn generation_runtime_status(model: &Path) -> RuntimeStatus {
    load_generation_evidence(model)
        .map(|evidence| evidence.status)
        .unwrap_or(RuntimeStatus::RuntimeUnknown)
}

fn save_evidence_at(model: &Path, evidence: &RuntimeEvidence, suffix: &str) -> Result<(), String> {
    let path = evidence_path_with(model, suffix);
    let temporary = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(evidence).map_err(|error| error.to_string())?;
    std::fs::write(&temporary, body)
        .map_err(|error| format!("cannot stage runtime evidence: {error}"))?;
    std::fs::rename(&temporary, &path)
        .or_else(|_| {
            let _ = std::fs::remove_file(&path);
            std::fs::rename(&temporary, &path)
        })
        .map_err(|error| format!("cannot write runtime evidence: {error}"))
}

fn evidence_for(
    model: &Path,
    task: &str,
    status: RuntimeStatus,
    dimensions: Option<usize>,
    detail: String,
    elapsed_ms: u64,
) -> RuntimeEvidence {
    let file_size = std::fs::metadata(model).map(|m| m.len()).unwrap_or(0);
    RuntimeEvidence {
        model_file: model
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model.gguf".to_string()),
        file_size,
        fingerprint: crate::embedding_model::model_fingerprint(model).unwrap_or_default(),
        backend_version: backend_version(),
        status,
        dimensions,
        task: task.to_string(),
        generated_tokens: None,
        context_length: None,
        detail,
        elapsed_ms,
        checked_at: now_rfc3339(),
    }
}

/// Verify one embedding model by loading it and running structural smoke
/// checks. The result is persisted and returned; it never panics on a bad
/// model file.
#[cfg(feature = "neural")]
pub fn verify_embedding_model(
    path: &Path,
    config: &crate::neural::NeuralConfig,
    query_prefix: &str,
    document_prefix: &str,
) -> RuntimeEvidence {
    use crate::embedding::Embedder;
    use crate::neural::NeuralEmbedder;

    let started = std::time::Instant::now();
    let embedder = match NeuralEmbedder::load(path, config, query_prefix, document_prefix) {
        Ok(embedder) => embedder,
        Err(error) => {
            let evidence = evidence_for(
                path,
                "embedding",
                RuntimeStatus::LoadFailed,
                None,
                error.to_string(),
                started.elapsed().as_millis() as u64,
            );
            let _ = save_evidence_at(path, &evidence, EVIDENCE_SUFFIX);
            return evidence;
        }
    };
    let dimensions = embedder.dimensions();
    let outcome = smoke_checks(&embedder);
    let (status, detail) = match outcome {
        Ok(()) => (
            RuntimeStatus::InferenceVerified,
            format!("loaded and encoded English, Thai and empty input at {dimensions} dimensions"),
        ),
        Err(error) => (RuntimeStatus::LoadVerified, error),
    };
    let evidence = evidence_for(
        path,
        "embedding",
        status,
        Some(dimensions),
        detail,
        started.elapsed().as_millis() as u64,
    );
    let _ = save_evidence_at(path, &evidence, EVIDENCE_SUFFIX);
    evidence
}

/// Structural checks that do not judge model quality.
#[cfg(feature = "neural")]
pub fn smoke_checks(embedder: &crate::neural::NeuralEmbedder) -> Result<(), String> {
    use crate::embedding::Embedder;

    let dimensions = embedder.dimensions();
    let check = |text: &str| -> Result<Vec<f32>, String> {
        let vector = embedder.embed(text);
        if vector.len() != dimensions {
            return Err(format!(
                "embedding returned {} values, expected {dimensions}",
                vector.len()
            ));
        }
        if !vector.iter().all(|value| value.is_finite()) {
            return Err("embedding contains non-finite values".to_string());
        }
        let norm = vector
            .iter()
            .map(|value| f64::from(*value) * f64::from(*value))
            .sum::<f64>()
            .sqrt();
        if norm < 1e-6 {
            return Err("embedding is a zero vector".to_string());
        }
        Ok(vector)
    };
    let english = check("KHEMNORA runtime smoke test")?;
    let thai = check("ความจำระยะยาวช่วยให้บริบทของงานคงอยู่")?;
    let empty = check("")?;
    let other = check("Bangkok street food and noodles")?;
    if english == other || thai == empty {
        return Err("different inputs produced identical vectors".to_string());
    }
    Ok(())
}

/// Without the neural feature there is no local model runtime to verify.
#[cfg(not(feature = "neural"))]
pub fn verify_embedding_model<C>(
    path: &Path,
    _config: &C,
    _query_prefix: &str,
    _document_prefix: &str,
) -> RuntimeEvidence {
    let evidence = evidence_for(
        path,
        "embedding",
        RuntimeStatus::Unsupported,
        None,
        "this build has no local model runtime (neural feature disabled)".to_string(),
        0,
    );
    let _ = save_evidence_at(path, &evidence, EVIDENCE_SUFFIX);
    evidence
}

/// Verify one text-generation model with a bounded, deterministic inference.
///
/// This is the only proof of generation compatibility: the file loads, a
/// prompt is evaluated and tokens are produced. Metadata is never enough.
/// The result is stored beside the model, separately from embedding evidence.
#[cfg(feature = "neural")]
pub fn verify_generation_model(
    path: &Path,
    config: &crate::generation::GenerationConfig,
) -> RuntimeEvidence {
    use crate::neural::Generator;

    let started = std::time::Instant::now();
    let mut evidence = match Generator::load(path, config) {
        Ok(generator) => {
            // Bounded and greedy: a smoke check, not a quality benchmark.
            let bounded = crate::generation::GenerationConfig {
                max_tokens: config.max_tokens.min(16),
                temperature: 0.0,
                stop: Vec::new(),
                ..config.clone()
            };
            match generator.generate(
                "Reply with one short sentence about memory.",
                &bounded,
                None,
            ) {
                Ok(outcome) if outcome.generated_tokens > 0 => {
                    let mut evidence = evidence_for(
                        path,
                        "text_generation",
                        RuntimeStatus::InferenceVerified,
                        None,
                        format!(
                            "loaded and generated {} tokens in a {} token context ({}); \
                             compatibility is runtime-proven, output quality is not judged",
                            outcome.generated_tokens,
                            outcome.context_length,
                            outcome.finish.as_str()
                        ),
                        started.elapsed().as_millis() as u64,
                    );
                    evidence.generated_tokens = Some(outcome.generated_tokens);
                    evidence.context_length = Some(outcome.context_length);
                    evidence
                }
                Ok(outcome) => evidence_for(
                    path,
                    "text_generation",
                    RuntimeStatus::LoadVerified,
                    None,
                    format!(
                        "loaded but produced no tokens ({}, {} context)",
                        outcome.finish.as_str(),
                        outcome.context_length
                    ),
                    started.elapsed().as_millis() as u64,
                ),
                Err(error) => evidence_for(
                    path,
                    "text_generation",
                    RuntimeStatus::LoadVerified,
                    None,
                    format!("loaded but inference failed: {error}"),
                    started.elapsed().as_millis() as u64,
                ),
            }
        }
        Err(error) => {
            let status = if matches!(error, crate::error::KhemnoraError::Unsupported(_)) {
                RuntimeStatus::Unsupported
            } else {
                RuntimeStatus::LoadFailed
            };
            evidence_for(
                path,
                "text_generation",
                status,
                None,
                error.to_string(),
                started.elapsed().as_millis() as u64,
            )
        }
    };
    evidence.task = "text_generation".to_string();
    let _ = save_evidence_at(path, &evidence, GENERATION_EVIDENCE_SUFFIX);
    evidence
}

/// Without the neural feature there is no generation runtime to verify.
#[cfg(not(feature = "neural"))]
pub fn verify_generation_model<C>(path: &Path, _config: &C) -> RuntimeEvidence {
    let evidence = evidence_for(
        path,
        "text_generation",
        RuntimeStatus::Unsupported,
        None,
        "this build has no local model runtime (neural feature disabled)".to_string(),
        0,
    );
    let _ = save_evidence_at(path, &evidence, GENERATION_EVIDENCE_SUFFIX);
    evidence
}

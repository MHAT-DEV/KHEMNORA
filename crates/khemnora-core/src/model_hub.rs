//! Hugging Face model discovery, compatibility assessment and downloads.
//!
//! Model repositories are untrusted external data. KHEMNORA reads their
//! metadata over HTTPS, never executes repository code, and only loads GGUF
//! files through its local llama.cpp runtime.
//!
//! Identity rule: downloads use either anonymous access or the **user's own**
//! Hugging Face token, stored in the OS credential store and never exposed to
//! the frontend, agents, MCP tools, notifications or logs. There is no
//! application-owned Hugging Face account.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::embedding_model::models_dir;
use crate::error::{KhemnoraError, Result};
use crate::notifications::{
    NewNotification, NotificationAction, NotificationCategory, NotificationProgress,
    NotificationSeverity, NotificationTarget,
};
use crate::vault::{
    delete_service_secret, load_service_secret, save_service_secret, ServiceSecret,
};

/// Public Hugging Face endpoint. Overridable for tests only.
pub const HF_ENDPOINT: &str = "https://huggingface.co";
/// Environment override used by tests and self-hosted mirrors.
pub const HF_ENDPOINT_ENV: &str = "KHEMNORA_HF_ENDPOINT";
/// Credential-store service name for the user's own token.
pub const HF_TOKEN_SERVICE: &str = "huggingface";
/// Host that may ever receive the user's token.
const TRUSTED_HF_HOST: &str = "https://huggingface.co/";
const USER_AGENT: &str = "KHEMNORA-ModelHub";
const CONNECT_TIMEOUT_SECS: u64 = 10;
const REQUEST_TIMEOUT_SECS: u64 = 60;

const MAX_CANDIDATES: usize = 6;
const MAX_RECOMMENDATIONS: usize = 5;
const MAX_DESCRIPTION_CHARS: usize = 600;

// ------------------------------------------------------------------ hardware

/// One display adapter as reported by the OS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    /// Derived from the adapter name, not from a driver query.
    pub vendor: Option<String>,
    /// Reported VRAM. Absent for adapters that do not publish a size.
    pub vram_bytes: Option<u64>,
}

/// What the local machine offers, from the standard library and the OS.
///
/// GPU entries are hardware only. Whether llama.cpp can use them depends on
/// the compiled backend (`acceleration`), never on the adapter name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    pub os: String,
    pub arch: String,
    /// `PROCESSOR_IDENTIFIER` on Windows; absent elsewhere.
    pub cpu: Option<String>,
    pub cpus: usize,
    pub total_memory_bytes: Option<u64>,
    pub available_memory_bytes: Option<u64>,
    pub gpus: Vec<GpuInfo>,
    /// Backend compiled into this build: `cpu`, `cuda`, `vulkan` or `metal`.
    pub acceleration: String,
    /// True only when a GPU is detected *and* this build has a GPU backend.
    pub gpu_usable: bool,
}

pub fn hardware_profile() -> HardwareProfile {
    let (total_memory_bytes, available_memory_bytes) = memory_status();
    let gpus = detect_gpus();
    let acceleration = acceleration_backend().to_string();
    let gpu_usable = acceleration != "cpu" && !gpus.is_empty();
    HardwareProfile {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        cpu: std::env::var("PROCESSOR_IDENTIFIER").ok(),
        cpus: std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1),
        total_memory_bytes,
        available_memory_bytes,
        gpus,
        acceleration,
        gpu_usable,
    }
}

/// Which llama.cpp backend this build carries.
pub fn acceleration_backend() -> &'static str {
    if cfg!(feature = "cuda") {
        "cuda"
    } else if cfg!(feature = "vulkan") {
        "vulkan"
    } else if cfg!(feature = "metal") {
        "metal"
    } else {
        "cpu"
    }
}

/// Whether a CUDA toolkit is installed for a future GPU build.
pub fn cuda_toolkit_present() -> bool {
    std::env::var_os("CUDA_PATH")
        .map(|path| PathBuf::from(path).join("bin").join("nvcc.exe").is_file())
        .unwrap_or(false)
}

/// One honest sentence about acceleration readiness. `None` when the build
/// already has a GPU backend or no adapter is present.
pub fn acceleration_note() -> Option<String> {
    if acceleration_backend() != "cpu" || detect_gpus().is_empty() {
        return None;
    }
    Some(if cuda_toolkit_present() {
        "A GPU and a CUDA toolkit are present, but this build is CPU-only. Rebuild with the \
         `cuda` feature to attempt GPU inference; a detected adapter alone accelerates nothing."
            .to_string()
    } else {
        "A GPU is present, but this build is CPU-only and no CUDA toolkit was found.".to_string()
    })
}

#[cfg(windows)]
fn memory_status() -> (Option<u64>, Option<u64>) {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        (None, None)
    } else {
        (Some(status.ullTotalPhys), Some(status.ullAvailPhys))
    }
}

#[cfg(not(windows))]
fn memory_status() -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// Display adapters from the Windows display class registry key.
#[cfg(windows)]
fn detect_gpus() -> Vec<GpuInfo> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    const DISPLAY_CLASS: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let Ok(class) = hklm.open_subkey_with_flags(DISPLAY_CLASS, KEY_READ) else {
        return Vec::new();
    };
    let mut gpus = Vec::new();
    for key_name in class.enum_keys().flatten() {
        let Ok(adapter) = class.open_subkey_with_flags(&key_name, KEY_READ) else {
            continue;
        };
        let Ok(name) = adapter.get_value::<String, _>("DriverDesc") else {
            continue;
        };
        let name = name.trim().to_string();
        let lower = name.to_ascii_lowercase();
        if name.is_empty()
            || lower.contains("basic render")
            || lower.contains("remote display")
            || lower.contains("virtual")
        {
            continue;
        }
        let vram_bytes = adapter
            .get_value::<u64, _>("HardwareInformation.qwMemorySize")
            .ok()
            .or_else(|| {
                adapter
                    .get_value::<u32, _>("HardwareInformation.MemorySize")
                    .ok()
                    .map(u64::from)
            })
            .filter(|bytes| *bytes > 0);
        let vendor = if lower.contains("nvidia") {
            Some("NVIDIA")
        } else if lower.contains("amd") || lower.contains("radeon") || lower.contains("ati ") {
            Some("AMD")
        } else if lower.contains("intel") {
            Some("Intel")
        } else {
            None
        };
        gpus.push(GpuInfo {
            name,
            vendor: vendor.map(str::to_string),
            vram_bytes,
        });
    }
    gpus
}

#[cfg(not(windows))]
fn detect_gpus() -> Vec<GpuInfo> {
    Vec::new()
}

// ------------------------------------------------------------------- feature

/// A product capability that may need a local model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFeature {
    Embedding,
    TextGeneration,
    Reranking,
}

impl ModelFeature {
    pub const ALL: [Self; 3] = [Self::Embedding, Self::TextGeneration, Self::Reranking];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Embedding => "embedding",
            Self::TextGeneration => "text_generation",
            Self::Reranking => "reranking",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|feature| feature.as_str() == value)
    }

    /// Hugging Face pipeline tags that mean this capability.
    pub fn pipeline_tags(self) -> &'static [&'static str] {
        match self {
            Self::Embedding => &["feature-extraction", "sentence-similarity"],
            Self::TextGeneration => &["text-generation"],
            Self::Reranking => &["text-classification"],
        }
    }

    /// Search terms used to ask Hugging Face for candidates.
    fn search_term(self) -> &'static str {
        match self {
            Self::Embedding => "embedding gguf",
            Self::TextGeneration => "instruct gguf",
            Self::Reranking => "reranker",
        }
    }

    /// KHEMNORA's local runtime loads GGUF through llama.cpp. It has no
    /// cross-encoder reranker, so that capability is honestly unsupported.
    pub fn supported_by_runtime(self) -> bool {
        !matches!(self, Self::Reranking)
    }
}

// ------------------------------------------------------------- compatibility

/// How well one model matches a feature and this runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compatibility {
    /// GGUF file, matching task and enough metadata to judge.
    Verified,
    /// Right shape but incomplete metadata (for example an unknown size).
    Potential,
    /// Not enough published metadata to judge.
    Unknown,
    /// Cannot work with this feature or runtime.
    Unsupported,
}

impl Compatibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Potential => "potential",
            Self::Unknown => "unknown",
            Self::Unsupported => "unsupported",
        }
    }
}

// ----------------------------------------------------------------- metadata

/// One file published in a model repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFile {
    pub name: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// Parsed, untrusted metadata for one Hugging Face model repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfModelInfo {
    pub id: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub pipeline_tag: Option<String>,
    pub tags: Vec<String>,
    pub downloads: u64,
    pub likes: u64,
    pub last_modified: Option<String>,
    pub license: Option<String>,
    /// Gated repositories need the user's own accepted access.
    pub gated: bool,
    pub private: bool,
    pub files: Vec<ModelFile>,
}

impl HfModelInfo {
    /// Smallest published GGUF file, the practical local candidate.
    pub fn primary_gguf(&self) -> Option<&ModelFile> {
        self.files
            .iter()
            .filter(|file| file.name.to_ascii_lowercase().ends_with(".gguf"))
            .min_by_key(|file| file.size.unwrap_or(u64::MAX))
    }

    pub fn has_gguf(&self) -> bool {
        self.primary_gguf().is_some()
    }
}

/// Metadata plus the judgement made for one feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelAssessment {
    pub model: HfModelInfo,
    pub compatibility: Compatibility,
    pub reason: String,
    pub estimated_memory_bytes: Option<u64>,
    /// `None` when total memory is unknown.
    pub fits_memory: Option<bool>,
}

/// Contextual answer for one feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRecommendation {
    pub feature: ModelFeature,
    pub models: Vec<ModelAssessment>,
    pub hardware: HardwareProfile,
    /// GGUF files already installed in this vault's model directory.
    pub installed: Vec<String>,
    pub explanation: String,
    /// Identity used for discovery: always anonymous unless the user connected.
    pub identity: HfIdentity,
}

/// Whether the user has connected their own Hugging Face identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HfIdentity {
    pub connected: bool,
    /// `user` or `anonymous`; never a token or account name.
    pub source: String,
}

fn anonymous_identity() -> HfIdentity {
    HfIdentity {
        connected: false,
        source: "anonymous".to_string(),
    }
}

fn user_identity() -> HfIdentity {
    HfIdentity {
        connected: true,
        source: "user".to_string(),
    }
}

// --------------------------------------------------------------- credentials

pub fn hf_identity_status() -> Result<HfIdentity> {
    Ok(match load_service_secret(HF_TOKEN_SERVICE)? {
        Some(_) => user_identity(),
        None => anonymous_identity(),
    })
}

/// Connect the user's own Hugging Face account. The token is written to the OS
/// credential store and never returned.
pub fn hf_connect_user(token: &str) -> Result<HfIdentity> {
    let token = token.trim();
    if token.len() < 8
        || token.chars().any(char::is_whitespace)
        || token.chars().any(char::is_control)
    {
        return Err(KhemnoraError::Invalid(
            "that does not look like a Hugging Face access token".to_string(),
        ));
    }
    let secret = ServiceSecret::from_text(token);
    save_service_secret(HF_TOKEN_SERVICE, &secret)?;
    Ok(user_identity())
}

pub fn hf_disconnect_user() -> Result<HfIdentity> {
    delete_service_secret(HF_TOKEN_SERVICE)?;
    Ok(anonymous_identity())
}

// ------------------------------------------------------------------- client

fn endpoint() -> String {
    std::env::var(HF_ENDPOINT_ENV)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| HF_ENDPOINT.to_string())
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// Hugging Face model access. Discovery is anonymous unless the user connected
/// their own identity; the token is only ever attached to huggingface.co.
pub struct HfClient {
    agent: ureq::Agent,
    endpoint: String,
    token: Option<ServiceSecret>,
}

impl HfClient {
    pub fn anonymous() -> Self {
        Self::build(None)
    }

    /// Use the user's own stored identity when present, otherwise anonymous.
    pub fn from_user_identity() -> Result<Self> {
        Ok(Self::build(load_service_secret(HF_TOKEN_SERVICE)?))
    }

    fn build(token: Option<ServiceSecret>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .user_agent(USER_AGENT)
            .build();
        Self {
            agent,
            endpoint: endpoint(),
            token,
        }
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// The token is attached only to the trusted Hugging Face origin.
    fn authorization(&self, url: &str) -> Option<String> {
        let token = self.token.as_ref()?;
        if !url.starts_with(TRUSTED_HF_HOST) {
            return None;
        }
        Some(format!("Bearer {}", token.as_text()))
    }

    fn get_json(&self, path: &str) -> Result<Value> {
        let url = format!("{}{path}", self.endpoint);
        let mut request = self.agent.get(&url).set("Accept", "application/json");
        if let Some(authorization) = self.authorization(&url) {
            request = request.set("Authorization", &authorization);
        }
        match request.call() {
            Ok(response) => response
                .into_json::<Value>()
                .map_err(|error| KhemnoraError::Provider(format!("Hugging Face returned unreadable JSON: {error}"))),
            Err(ureq::Error::Status(401 | 403, _)) => Err(KhemnoraError::Permission(
                "Hugging Face refused the request; connect your own account for gated or private models"
                    .to_string(),
            )),
            Err(ureq::Error::Status(404, _)) => Err(KhemnoraError::NotFound(
                "that Hugging Face model repository was not found".to_string(),
            )),
            Err(ureq::Error::Status(429, _)) => Err(KhemnoraError::Provider(
                "Hugging Face rate limit reached; wait a moment and retry".to_string(),
            )),
            Err(ureq::Error::Status(status, _)) => Err(KhemnoraError::Provider(format!(
                "Hugging Face returned HTTP {status}"
            ))),
            Err(ureq::Error::Transport(error)) => Err(KhemnoraError::Provider(format!(
                "cannot reach Hugging Face: {error}"
            ))),
        }
    }

    /// Search model repositories by text, newest metadata first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<HfModelInfo>> {
        let limit = limit.clamp(1, 50);
        let path = format!(
            "/api/models?search={}&sort=downloads&direction=-1&limit={limit}",
            percent_encode(query.trim())
        );
        let value = self.get_json(&path)?;
        let items = value.as_array().ok_or_else(|| {
            KhemnoraError::Provider("Hugging Face returned an unexpected model list".to_string())
        })?;
        Ok(items.iter().filter_map(model_from_value).collect())
    }

    /// Full metadata for one repository, including its files.
    pub fn details(&self, repo: &str) -> Result<HfModelInfo> {
        validate_repo_id(repo)?;
        let value = self.get_json(&format!("/api/models/{repo}"))?;
        model_from_value(&value).ok_or_else(|| {
            KhemnoraError::Provider(
                "Hugging Face returned incomplete metadata for that model".to_string(),
            )
        })
    }

    /// Feature-specific recommendations. Fetches details for a bounded set of
    /// search hits and ranks only those that can actually work.
    pub fn recommend(&self, feature: ModelFeature, limit: usize) -> Result<ModelRecommendation> {
        let hardware = hardware_profile();
        let installed = installed_gguf_files();
        let candidates = self.search(feature.search_term(), MAX_CANDIDATES * 2)?;
        let mut assessments = Vec::new();
        for candidate in candidates.into_iter().take(MAX_CANDIDATES) {
            let detailed = self.details(&candidate.id).unwrap_or(candidate);
            let (compatibility, reason) = assess(feature, &detailed);
            let estimated_memory_bytes = detailed
                .primary_gguf()
                .and_then(|file| file.size)
                .map(|size| estimate_memory_bytes(size, feature));
            let headroom = hardware
                .available_memory_bytes
                .or(hardware.total_memory_bytes);
            let fits_memory = match (headroom, estimated_memory_bytes) {
                (Some(available), Some(needed)) => Some(needed < available / 2),
                _ => None,
            };
            assessments.push(ModelAssessment {
                model: detailed,
                compatibility,
                reason,
                estimated_memory_bytes,
                fits_memory,
            });
        }
        assessments.sort_by(|a, b| {
            a.compatibility
                .cmp(&b.compatibility)
                .then_with(|| b.fits_memory.cmp(&a.fits_memory))
                .then_with(|| b.model.downloads.cmp(&a.model.downloads))
                .then_with(|| a.model.id.cmp(&b.model.id))
        });
        assessments.retain(|assessment| {
            matches!(
                assessment.compatibility,
                Compatibility::Verified | Compatibility::Potential
            )
        });
        assessments.truncate(limit.clamp(1, MAX_RECOMMENDATIONS));
        let explanation = if !feature.supported_by_runtime() {
            "KHEMNORA has no local reranker model runtime; reranking uses provenance scoring."
                .to_string()
        } else if assessments.is_empty() {
            "No published GGUF model with a matching task was found right now. You can still search Hugging Face by name or keep using the built-in lexical fallback.".to_string()
        } else {
            "These models publish a GGUF file for KHEMNORA's local runtime. Sizes and memory estimates are estimates from published metadata; check the model card before downloading.".to_string()
        };
        Ok(ModelRecommendation {
            feature,
            models: assessments,
            hardware,
            installed,
            explanation,
            identity: hf_identity_status()?,
        })
    }

    /// Download one GGUF file from a repository into the application-managed
    /// model directory. The user must call this explicitly.
    ///
    /// The transfer is resumable: a paused or interrupted transfer keeps its
    /// `.part` file and a small metadata sidecar, and the next call asks the
    /// server for the remaining range. A server that ignores the range restarts
    /// the file from zero instead of assembling an invalid one.
    pub fn download(
        &self,
        config: &Config,
        repo: &str,
        file: &str,
        expected_sha256: Option<&str>,
        control: &DownloadControl<'_>,
        reporter: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<DownloadOutcome> {
        validate_repo_id(repo)?;
        validate_model_file(file)?;
        let file_name = file
            .rsplit('/')
            .next()
            .ok_or_else(|| KhemnoraError::Invalid("model file has no name".to_string()))?;
        let destination = models_dir(config).join(file_name);
        if destination.exists() {
            return Err(KhemnoraError::Conflict(format!(
                "{} already exists; remove it first",
                destination.display()
            )));
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let partial = partial_path(&destination);
        let meta_path = partial_meta_path(&destination);
        let url = format!("{}/{repo}/resolve/main/{file}?download=true", self.endpoint);

        // Reuse a partial file only when it belongs to this exact URL.
        let previous: Option<PartialMeta> = std::fs::read_to_string(&meta_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok());
        let mut existing = std::fs::metadata(&partial).map(|m| m.len()).unwrap_or(0);
        if existing > 0
            && previous
                .as_ref()
                .map(|meta| meta.url != url)
                .unwrap_or(true)
        {
            // Unknown origin: never assemble an invalid file.
            let _ = std::fs::remove_file(&partial);
            let _ = std::fs::remove_file(&meta_path);
            existing = 0;
        }

        let mut request = self.agent.get(&url);
        if let Some(authorization) = self.authorization(&url) {
            request = request.set("Authorization", &authorization);
        }
        if existing > 0 {
            request = request.set("Range", &format!("bytes={existing}-"));
            if let Some(etag) = previous.as_ref().and_then(|meta| meta.etag.as_deref()) {
                request = request.set("If-Range", etag);
            }
        }
        let response = request
            .call()
            .map_err(|error| KhemnoraError::Provider(format!("model download failed: {error}")))?;
        let status = response.status();
        let etag = response.header("ETag").map(str::to_string);
        let (existing, total) = if status == 206 {
            let (start, total) = response
                .header("Content-Range")
                .and_then(parse_content_range)
                .ok_or_else(|| {
                    KhemnoraError::Provider(
                        "Hugging Face returned an invalid partial response".to_string(),
                    )
                })?;
            if start != existing {
                let _ = std::fs::remove_file(&partial);
                let _ = std::fs::remove_file(&meta_path);
                return Err(KhemnoraError::Provider(format!(
                    "the server resumed at byte {start}, expected {existing}; the partial file was discarded, retry"
                )));
            }
            (existing, total)
        } else {
            // The server ignored the range (or this is a first download): the
            // body is the whole file, so any old partial data is discarded.
            (
                0,
                response
                    .header("Content-Length")
                    .and_then(|value| value.parse().ok()),
            )
        };

        if let Some(total) = total {
            if let Some(free) = available_disk_bytes(&destination) {
                let remaining = total.saturating_sub(existing);
                if free < remaining + 64 * 1024 * 1024 {
                    return Err(KhemnoraError::Provider(format!(
                        "not enough free disk space: {remaining} bytes are needed, {free} are available"
                    )));
                }
            }
        }

        let meta = PartialMeta {
            url: url.clone(),
            etag,
            total,
        };
        std::fs::write(&meta_path, serde_json::to_vec(&meta)?)?;

        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(existing > 0)
            .truncate(existing == 0)
            .open(&partial)?;
        let mut reader = response.into_reader();
        let mut buffer = vec![0u8; 256 * 1024];
        let mut written = existing;
        let mut hasher = Sha256::new();
        // A resumed file must hash its existing prefix too.
        if existing > 0 {
            let mut prefix = std::fs::File::open(&partial)?;
            let mut prefix_buffer = vec![0u8; 256 * 1024];
            let mut hashed = 0u64;
            while hashed < existing {
                let read = prefix.read(&mut prefix_buffer)?;
                if read == 0 {
                    break;
                }
                hashed += read as u64;
                hasher.update(&prefix_buffer[..read]);
            }
            if hashed != existing {
                return Err(KhemnoraError::Provider(
                    "the partial model file changed while resuming".to_string(),
                ));
            }
        }
        loop {
            if control.cancel.load(Ordering::SeqCst) {
                drop(file);
                let _ = std::fs::remove_file(&partial);
                let _ = std::fs::remove_file(&meta_path);
                return Ok(DownloadOutcome::Cancelled);
            }
            if control.pause.load(Ordering::SeqCst) {
                file.flush()?;
                file.sync_all()?;
                return Ok(DownloadOutcome::Paused {
                    downloaded: written,
                });
            }
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            file.write_all(&buffer[..read])?;
            written += read as u64;
            reporter(written, total);
        }
        file.flush()?;
        file.sync_all()?;
        drop(file);

        if written == 0 {
            let _ = std::fs::remove_file(&partial);
            let _ = std::fs::remove_file(&meta_path);
            return Err(KhemnoraError::Provider(
                "model download returned an empty file".to_string(),
            ));
        }
        if let Some(total) = total {
            if written != total {
                // Keep the partial file: this is exactly the resumable case.
                return Ok(DownloadOutcome::Interrupted {
                    downloaded: written,
                    total: Some(total),
                });
            }
        }

        // Integrity: a published checksum is authoritative, otherwise the
        // size and the GGUF signature are the only honest evidence.
        let sha256 = hex::encode(hasher.finalize());
        let integrity = match expected_sha256 {
            Some(expected) => {
                let expected = expected
                    .trim()
                    .trim_start_matches("sha256:")
                    .to_ascii_lowercase();
                if !expected.is_empty() && sha256 != expected {
                    let _ = std::fs::remove_file(&partial);
                    let _ = std::fs::remove_file(&meta_path);
                    return Err(KhemnoraError::Invalid(
                        "the downloaded model failed its SHA-256 integrity check; the partial file was removed"
                            .to_string(),
                    ));
                }
                IntegrityStatus::VerifiedSha256
            }
            None if total.is_some() => IntegrityStatus::SizeOnly,
            None => IntegrityStatus::Unavailable,
        };
        if !has_gguf_magic(&partial)? {
            let _ = std::fs::remove_file(&partial);
            let _ = std::fs::remove_file(&meta_path);
            return Err(KhemnoraError::Invalid(
                "the downloaded file is not a GGUF model; the partial file was removed".to_string(),
            ));
        }
        std::fs::rename(&partial, &destination)?;
        let _ = std::fs::remove_file(&meta_path);
        Ok(DownloadOutcome::Completed(ModelDownloadOutcome {
            path: destination,
            bytes: written,
            sha256,
            integrity,
            resumed_from: existing,
        }))
    }
}

/// How strongly a completed download was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrityStatus {
    /// The published SHA-256 matched the downloaded bytes.
    VerifiedSha256,
    /// No checksum was published; the size and GGUF signature matched.
    SizeOnly,
    /// No checksum and no size were available; only the GGUF signature.
    Unavailable,
}

/// Evidence for a completed download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadOutcome {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
    pub integrity: IntegrityStatus,
    /// Bytes reused from a previous partial transfer.
    pub resumed_from: u64,
}

/// Result of one transfer attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum DownloadOutcome {
    Completed(ModelDownloadOutcome),
    /// Stopped by the user; the partial file is kept for a resume.
    Paused {
        downloaded: u64,
    },
    /// Stopped by the user; the partial file was removed.
    Cancelled,
    /// Connection ended before the expected size; the partial file is kept.
    Interrupted {
        downloaded: u64,
        total: Option<u64>,
    },
}

/// Cooperative controls for one transfer. The flags live with the caller so a
/// UI command can set them while the transfer runs.
#[derive(Debug)]
pub struct DownloadControl<'a> {
    pub cancel: &'a AtomicBool,
    pub pause: &'a AtomicBool,
}

impl<'a> DownloadControl<'a> {
    pub fn new(cancel: &'a AtomicBool, pause: &'a AtomicBool) -> Self {
        Self { cancel, pause }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PartialMeta {
    url: String,
    etag: Option<String>,
    total: Option<u64>,
}

fn partial_path(destination: &std::path::Path) -> PathBuf {
    let mut name = destination.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

fn partial_meta_path(destination: &std::path::Path) -> PathBuf {
    let mut name = destination.as_os_str().to_os_string();
    name.push(".part.json");
    PathBuf::from(name)
}

/// `bytes START-END/TOTAL` from a 206 response.
fn parse_content_range(value: &str) -> Option<(u64, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let (start, _end) = range.split_once('-')?;
    let start = start.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        value => Some(value.parse().ok()?),
    };
    Some((start, total))
}

fn has_gguf_magic(path: &std::path::Path) -> Result<bool> {
    let mut header = [0u8; 4];
    let mut file = std::fs::File::open(path)?;
    let read = file.read(&mut header)?;
    Ok(read == 4 && &header == b"GGUF")
}

#[cfg(windows)]
fn available_disk_bytes(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let directory = path.parent()?;
    let wide: Vec<u16> = directory
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn available_disk_bytes(_path: &std::path::Path) -> Option<u64> {
    None
}

/// One durable notification per model file, updated in place as a download
/// advances. The throttle keeps a progress callback from becoming a write
/// storm: at most one update per 5% (or 4 MiB when the size is unknown).
pub struct ModelDownloadNotice {
    file_name: String,
    dedup_key: String,
    last_notified: u64,
    last_percent: u64,
}

impl ModelDownloadNotice {
    pub fn new(file_name: &str) -> Self {
        Self {
            file_name: file_name.to_string(),
            dedup_key: format!("model:download:{file_name}"),
            last_notified: 0,
            last_percent: u64::MAX,
        }
    }

    fn record(
        &self,
        store: &mut crate::db::Store,
        severity: NotificationSeverity,
        title: &str,
        message: String,
        progress: Option<NotificationProgress>,
    ) {
        let mut new = NewNotification::new(
            NotificationCategory::Model,
            "model.download",
            severity,
            title,
        )
        .message(message)
        .source("embeddings")
        .dedup(self.dedup_key.clone())
        .metadata("file", &self.file_name);
        if let Ok(target) = NotificationTarget::parse("settings/storage") {
            new = new
                .target(target.clone())
                .action(NotificationAction::navigate(
                    "open-models",
                    "Open model settings",
                    target,
                ));
        }
        if let Some(progress) = progress {
            new = new.progress(progress);
        }
        let _ = store.notify(&new);
    }

    pub fn start(&self, store: &mut crate::db::Store) {
        self.record(
            store,
            NotificationSeverity::Info,
            "Model download started",
            format!("Downloading {}.", self.file_name),
            Some(NotificationProgress::new(0, None, "bytes")),
        );
    }

    /// Whether this progress step is worth a durable write. Callers that must
    /// take a lock first check this before locking.
    pub fn should_report(&mut self, done: u64, total: Option<u64>) -> bool {
        match total {
            Some(total) if total > 0 => {
                let percent = done.saturating_mul(100) / total;
                let changed = percent / 5 != self.last_percent / 5 || done == total;
                self.last_percent = percent;
                changed
            }
            _ => {
                let changed = done.saturating_sub(self.last_notified) >= 4 * 1024 * 1024;
                if changed {
                    self.last_notified = done;
                }
                changed
            }
        }
    }

    /// Write the throttled progress update without re-checking the throttle.
    pub fn write_progress(&self, store: &mut crate::db::Store, done: u64, total: Option<u64>) {
        self.record(
            store,
            NotificationSeverity::Info,
            "Model download in progress",
            format!(
                "Downloading {}: {:.1} MiB.",
                self.file_name,
                done as f64 / 1e6
            ),
            Some(NotificationProgress::new(done, total, "bytes")),
        );
    }

    /// Record progress only when the throttled step is reached.
    pub fn report(&mut self, store: &mut crate::db::Store, done: u64, total: Option<u64>) {
        if self.should_report(done, total) {
            self.write_progress(store, done, total);
        }
    }

    /// Close the progress entry so the terminal entry with the same key starts
    /// fresh: a retry after a failure must not inherit the old severity.
    pub fn close(&self, store: &mut crate::db::Store) {
        let _ = store.dismiss_notifications_by_dedup(&self.dedup_key);
    }

    /// Record a non-terminal state (paused, interrupted, cancelled).
    pub fn note(
        &self,
        store: &mut crate::db::Store,
        severity: NotificationSeverity,
        title: &str,
        message: String,
    ) {
        self.record(store, severity, title, message, None);
    }

    pub fn succeeded(&self, store: &mut crate::db::Store, message: String) {
        self.record(
            store,
            NotificationSeverity::Success,
            "Model downloaded",
            message,
            None,
        );
    }

    pub fn failed(&self, store: &mut crate::db::Store, message: String) {
        self.record(
            store,
            NotificationSeverity::Error,
            "Model download failed",
            message,
            None,
        );
    }
}

fn validate_repo_id(repo: &str) -> Result<()> {
    let valid = repo.len() <= 200
        && repo.split('/').count() == 2
        && repo.split('/').all(|part| {
            !part.is_empty()
                && part.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
                })
                && !part.starts_with('.')
        });
    if !valid {
        return Err(KhemnoraError::Invalid(format!(
            "`{repo}` is not a Hugging Face repository id (expected owner/name)"
        )));
    }
    Ok(())
}

fn validate_model_file(file: &str) -> Result<()> {
    let lower = file.to_ascii_lowercase();
    let valid = !file.is_empty()
        && file.len() <= 240
        && !file.starts_with('/')
        && !file.contains('\\')
        && !file.split('/').any(|part| part == ".." || part.is_empty())
        && file.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | '/')
        })
        && lower.ends_with(".gguf");
    if !valid {
        return Err(KhemnoraError::Invalid(
            "only relative GGUF file paths can be downloaded".to_string(),
        ));
    }
    Ok(())
}

fn installed_gguf_files() -> Vec<String> {
    let Some(config) = Config::load(None).ok() else {
        return Vec::new();
    };
    let directory = models_dir(&config);
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| name.to_ascii_lowercase().ends_with(".gguf"))
        .collect();
    names.sort();
    names
}

/// Approximate RAM a model needs, from its file size. Always an estimate.
pub fn estimate_memory_bytes(file_bytes: u64, feature: ModelFeature) -> u64 {
    let factor = match feature {
        ModelFeature::Embedding => 1.25,
        ModelFeature::TextGeneration => 1.4,
        ModelFeature::Reranking => 1.2,
    };
    (file_bytes as f64 * factor) as u64
}

/// Judge one model for one feature against the local runtime.
pub fn assess(feature: ModelFeature, model: &HfModelInfo) -> (Compatibility, String) {
    if !feature.supported_by_runtime() {
        return (
            Compatibility::Unsupported,
            "KHEMNORA has no local reranker model runtime; reranking uses provenance scoring."
                .to_string(),
        );
    }
    let Some(primary) = model.primary_gguf() else {
        return (
            Compatibility::Unsupported,
            "No GGUF file is published, and KHEMNORA's local runtime loads GGUF only.".to_string(),
        );
    };
    let Some(task) = model.pipeline_tag.as_deref() else {
        return (
            Compatibility::Unknown,
            "The model card does not declare a task, so compatibility cannot be judged."
                .to_string(),
        );
    };
    if !feature.pipeline_tags().contains(&task) {
        return (
            Compatibility::Unsupported,
            format!("Task `{task}` does not match this feature."),
        );
    }
    let access = if model.gated || model.private {
        " Access to this repository requires your own Hugging Face account."
    } else {
        ""
    };
    match primary.size {
        Some(_) => (
            Compatibility::Verified,
            format!(
                "GGUF file `{}` with a known size and a matching `{task}` task.{access}",
                primary.name
            ),
        ),
        None => (
            Compatibility::Potential,
            format!(
                "GGUF file `{}` found, but its size is not published.{access}",
                primary.name
            ),
        ),
    }
}

// ------------------------------------------------------------------ parsing

fn model_from_value(value: &Value) -> Option<HfModelInfo> {
    let id = value
        .get("id")
        .or_else(|| value.get("modelId"))
        .and_then(Value::as_str)?
        .to_string();
    if validate_repo_id(&id).is_err() {
        return None;
    }
    let author = value
        .get("author")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| id.split('/').next().map(str::to_string));
    let tags: Vec<String> = value
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let license = value
        .pointer("/cardData/license")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            tags.iter()
                .find_map(|tag| tag.strip_prefix("license:"))
                .map(str::to_string)
        });
    let description = value
        .pointer("/cardData/short_description")
        .and_then(Value::as_str)
        .or_else(|| {
            value
                .pointer("/cardData/model_name")
                .and_then(Value::as_str)
        })
        .map(|text| text.chars().take(MAX_DESCRIPTION_CHARS).collect());
    let files = value
        .get("siblings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|sibling| {
            let name = sibling.get("rfilename").and_then(Value::as_str)?;
            let lfs = sibling.get("lfs");
            let size = sibling
                .get("size")
                .and_then(Value::as_u64)
                .or_else(|| lfs.and_then(|lfs| lfs.get("size")).and_then(Value::as_u64));
            let sha256 = lfs
                .and_then(|lfs| lfs.get("sha256"))
                .and_then(Value::as_str)
                .or_else(|| sibling.get("oid").and_then(Value::as_str))
                .map(|value| value.trim_start_matches("sha256:").to_ascii_lowercase());
            Some(ModelFile {
                name: name.to_string(),
                size,
                sha256,
            })
        })
        .collect();
    Some(HfModelInfo {
        id,
        author,
        description,
        pipeline_tag: value
            .get("pipeline_tag")
            .and_then(Value::as_str)
            .map(str::to_string),
        tags,
        downloads: value.get("downloads").and_then(Value::as_u64).unwrap_or(0),
        likes: value.get("likes").and_then(Value::as_u64).unwrap_or(0),
        last_modified: value
            .get("lastModified")
            .or_else(|| value.get("last_modified"))
            .and_then(Value::as_str)
            .map(str::to_string),
        license,
        gated: value
            .get("gated")
            .map(|gated| gated.as_bool().unwrap_or(true))
            .unwrap_or(false),
        private: value
            .get("private")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn model(value: Value) -> HfModelInfo {
        model_from_value(&value).expect("model metadata")
    }

    #[test]
    fn parses_untrusted_metadata_defensively() {
        let parsed = model(json!({
            "id": "acme/embed-small",
            "pipeline_tag": "feature-extraction",
            "tags": ["gguf", "license:apache-2.0"],
            "downloads": 1200,
            "likes": 5,
            "lastModified": "2026-01-01T00:00:00Z",
            "siblings": [
                {"rfilename": "model.safetensors"},
                {"rfilename": "embed-q4.gguf", "size": 1000},
                {"rfilename": "embed-q8.gguf", "lfs": {"size": 2000, "sha256": "ABC"}}
            ]
        }));
        assert_eq!(parsed.author.as_deref(), Some("acme"));
        assert_eq!(parsed.license.as_deref(), Some("apache-2.0"));
        assert_eq!(parsed.primary_gguf().unwrap().name, "embed-q4.gguf");
        assert_eq!(parsed.files[2].sha256.as_deref(), Some("abc"));
        assert_eq!(parsed.downloads, 1200);

        // Missing or malformed identity is ignored, never panics.
        assert!(model_from_value(&json!({"pipeline_tag": "x"})).is_none());
        assert!(model_from_value(&json!({"id": "../../etc/passwd"})).is_none());
    }

    #[test]
    fn compatibility_distinguishes_supported_unsupported_and_unknown() {
        let verified = model(json!({
            "id": "acme/embed",
            "pipeline_tag": "feature-extraction",
            "siblings": [{"rfilename": "m.gguf", "size": 10}]
        }));
        let (compatibility, reason) = assess(ModelFeature::Embedding, &verified);
        assert_eq!(compatibility, Compatibility::Verified);
        assert!(reason.contains("GGUF"));

        let no_gguf = model(json!({"id": "acme/x", "pipeline_tag": "feature-extraction"}));
        assert_eq!(
            assess(ModelFeature::Embedding, &no_gguf).0,
            Compatibility::Unsupported
        );

        let wrong_task = model(json!({
            "id": "acme/x",
            "pipeline_tag": "text-generation",
            "siblings": [{"rfilename": "m.gguf", "size": 1}]
        }));
        assert_eq!(
            assess(ModelFeature::Embedding, &wrong_task).0,
            Compatibility::Unsupported
        );

        let no_task = model(json!({
            "id": "acme/x",
            "siblings": [{"rfilename": "m.gguf", "size": 1}]
        }));
        assert_eq!(
            assess(ModelFeature::Embedding, &no_task).0,
            Compatibility::Unknown
        );

        let unknown_size = model(json!({
            "id": "acme/x",
            "pipeline_tag": "feature-extraction",
            "siblings": [{"rfilename": "m.gguf"}]
        }));
        assert_eq!(
            assess(ModelFeature::Embedding, &unknown_size).0,
            Compatibility::Potential
        );

        // KHEMNORA has no local reranker runtime, whatever the metadata says.
        assert_eq!(
            assess(ModelFeature::Reranking, &verified).0,
            Compatibility::Unsupported
        );
    }

    #[test]
    fn user_token_is_only_sent_to_hugging_face() {
        let client = HfClient::build(Some(ServiceSecret::from_text("hf_secret_value")));
        assert!(client
            .authorization("https://huggingface.co/api/models")
            .is_some());
        assert!(client
            .authorization("https://example.com/api/models")
            .is_none());
        assert!(client
            .authorization("http://127.0.0.1:9/api/models")
            .is_none());

        let anonymous = HfClient::build(None);
        assert!(anonymous
            .authorization("https://huggingface.co/api/models")
            .is_none());

        // Debug output never prints the secret.
        assert!(
            !format!("{:?}", ServiceSecret::from_text("hf_secret_value")).contains("hf_secret")
        );
    }

    #[test]
    fn repository_and_file_paths_are_validated() {
        assert!(validate_repo_id("acme/model").is_ok());
        for bad in [
            "",
            "acme",
            "acme/",
            "/model",
            "acme/../model",
            "acme/mo del",
            "a/b/c",
        ] {
            assert!(validate_repo_id(bad).is_err(), "{bad}");
        }
        assert!(validate_model_file("sub/model.gguf").is_ok());
        for bad in [
            "model.safetensors",
            "../model.gguf",
            "/abs.gguf",
            "a\\b.gguf",
            "model.gguf/",
        ] {
            assert!(validate_model_file(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn memory_estimates_are_explicit_estimates() {
        assert_eq!(estimate_memory_bytes(1_000, ModelFeature::Embedding), 1_250);
        let hardware = hardware_profile();
        assert!(!hardware.os.is_empty());
        assert!(hardware.cpus >= 1);
    }
}

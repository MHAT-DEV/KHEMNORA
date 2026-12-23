//! GitHub release channel for the desktop updater.
//!
//! Version discovery uses the public GitHub Releases API; installation goes
//! through Tauri's signed updater (`latest.json` + minisign signature). The
//! signing public key is embedded in the app configuration; private keys never
//! enter this repository.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use khemnora_core::notifications::{
    NewNotification, NotificationAction, NotificationCategory, NotificationSeverity,
    NotificationTarget,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::UpdaterExt;

use crate::vault::AppState;

pub const GITHUB_REPO: &str = "MHAT-DEV/KHEMNORA";
const RELEASES_API: &str = "https://api.github.com/repos/MHAT-DEV/KHEMNORA/releases?per_page=50";
const LATEST_MANIFEST: &str =
    "https://github.com/MHAT-DEV/KHEMNORA/releases/latest/download/latest.json";
const RELEASES_PAGE: &str = "https://github.com/MHAT-DEV/KHEMNORA/releases";
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/MHAT-DEV/KHEMNORA/releases/download/";
const USER_AGENT: &str = "KHEMNORA-Updater";
const INSTALL_TIMEOUT_SECS: u64 = 600;

/// Cache file beside the window state, in the per-user app config directory.
const CACHE_FILE: &str = "update-cache.json";
const CACHE_SCHEMA: u32 = 1;
/// Within this age cached release metadata is shown as recent.
const CACHE_FRESH_SECS: u64 = 24 * 60 * 60;
/// Beyond this age a cache entry is not trustworthy enough to show at all.
const CACHE_MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;

/// Timeouts and retry budget for release discovery. Every field is adjustable
/// so tests can run the same code paths without waiting seconds.
#[derive(Debug, Clone)]
pub struct CheckPolicy {
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
    pub attempts: u32,
    pub base_backoff: Duration,
}

impl Default for CheckPolicy {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
            attempts: 3,
            base_backoff: Duration::from_millis(500),
        }
    }
}

impl CheckPolicy {
    #[cfg(test)]
    fn fast() -> Self {
        Self {
            connect_timeout: Duration::from_millis(500),
            request_timeout: Duration::from_secs(2),
            attempts: 3,
            base_backoff: Duration::ZERO,
        }
    }
}

/// Shared updater state: one installation, restart and check at a time.
#[derive(Default)]
pub struct UpdateState {
    installing: AtomicBool,
    restarting: AtomicBool,
    /// Shared with the blocking check task so the claim outlives the await.
    checking: Arc<AtomicBool>,
}

/// One release as shown in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub notes: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub html_url: String,
    /// `latest.json` asset for the signed Tauri updater, when published.
    pub manifest_url: Option<String>,
}

/// Where one update check result came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current_version: String,
    pub channel: String,
    pub available: Option<ReleaseInfo>,
    /// Newest release the channel would consider, even when it is not newer.
    pub latest_version: Option<String>,
    /// Epoch seconds of the successful retrieval this information came from.
    pub checked_at: u64,
    /// True when GitHub could not be reached and cached metadata is shown.
    pub cached: bool,
    /// Cached metadata older than the freshness window.
    pub stale: bool,
    pub cache_age_seconds: Option<u64>,
    /// `github-api`, `latest-json` or the cached source.
    pub source: String,
    /// User-facing reason the live check failed, when cached data is shown.
    pub warning: Option<String>,
    /// Technical detail for troubleshooting, never shown as the main message.
    pub diagnostic: Option<String>,
}

/// Download progress emitted on `update://progress`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
}

fn parse_version(tag: &str) -> Option<Version> {
    Version::parse(tag.trim().trim_start_matches('v')).ok()
}

/// Pick the highest release for a channel, ignoring drafts and anything not
/// newer than the running version. `stable` excludes prereleases; `beta`
/// includes them.
pub fn select_release(releases: &[Value], channel: &str, current: &Version) -> Option<ReleaseInfo> {
    let allow_prerelease = channel == "beta";
    releases
        .iter()
        .filter(|release| release.get("draft").and_then(Value::as_bool) != Some(true))
        .filter(|release| {
            allow_prerelease || release.get("prerelease").and_then(Value::as_bool) != Some(true)
        })
        .filter_map(|release| {
            let tag = release.get("tag_name")?.as_str()?;
            let version = parse_version(tag)?;
            if version <= *current {
                return None;
            }
            let manifest_url = release
                .get("assets")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|asset| asset.get("name").and_then(Value::as_str) == Some("latest.json"))
                .and_then(|asset| asset.get("browser_download_url"))
                .and_then(Value::as_str)
                .filter(|url| allowed_manifest_url(url))
                .map(str::to_string);
            Some((
                version,
                ReleaseInfo {
                    version: tag.trim_start_matches('v').to_string(),
                    tag: tag.to_string(),
                    name: release
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|name| !name.is_empty())
                        .unwrap_or(tag)
                        .to_string(),
                    notes: release
                        .get("body")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    published_at: release
                        .get("published_at")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    prerelease: release
                        .get("prerelease")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    html_url: release
                        .get("html_url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    manifest_url,
                },
            ))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, release)| release)
}

/// Only HTTPS manifests from this repository's release channel may drive an
/// installation. `releases/latest` is the documented fallback when the API is
/// unreachable.
pub fn allowed_manifest_url(url: &str) -> bool {
    url == LATEST_MANIFEST
        || (url.starts_with(RELEASE_DOWNLOAD_PREFIX) && url.ends_with("/latest.json"))
}

/// The downloaded package must come from the same HTTPS release channel as the
/// manifest. A valid signature proves who built the bytes, not that the
/// manifest was allowed to fetch them from an arbitrary host.
pub fn allowed_update_url(url: &str) -> bool {
    let Ok(parsed) = tauri::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some("github.com")
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed
            .path()
            .starts_with("/MHAT-DEV/KHEMNORA/releases/download/")
}

fn now_epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Strip URL credentials before text reaches the UI or a log.
fn redact(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find("://") {
        let (head, tail) = rest.split_at(index + 3);
        output.push_str(head);
        let end = tail
            .find(|character: char| character == '/' || character.is_whitespace())
            .unwrap_or(tail.len());
        let authority = &tail[..end];
        match authority.rsplit_once('@') {
            Some((_, host)) => output.push_str(host),
            None => output.push_str(authority),
        }
        rest = &tail[end..];
    }
    output.push_str(rest);
    output
}

/// One failed discovery attempt, with the user message separated from the
/// troubleshooting detail.
#[derive(Debug, Clone)]
struct CheckError {
    message: String,
    diagnostic: String,
    transient: bool,
}

fn guidance(category: &str) -> &'static str {
    match category {
        "dns" => "Cannot reach GitHub: the address could not be resolved. Check your internet connection and DNS settings.",
        "connect-timeout" => "Cannot reach GitHub: the connection timed out. Check your internet connection, VPN, firewall or proxy, then retry.",
        "connection-refused" => "Cannot reach GitHub: the connection was refused. A proxy or firewall may be blocking it.",
        "request-timeout" => "GitHub did not answer in time. Check your connection and retry.",
        "tls" => "Cannot reach GitHub securely: the TLS handshake failed. Check your system date and time, proxy or antivirus interception.",
        "proxy" => "The configured proxy could not be used. Check the HTTPS_PROXY/HTTP_PROXY environment variables.",
        "network-unavailable" => "The network is unavailable. Connect to the internet and retry.",
        "rate-limit" => "GitHub API rate limit reached. Wait a little and try again.",
        "not-found" => "The KHEMNORA GitHub repository or releases were not found.",
        "server-error" => "GitHub is having trouble right now. Retry in a moment.",
        "invalid-response" => "GitHub returned an unreadable response. Retry; if it persists, check for a proxy or antivirus that rewrites HTTPS.",
        _ => "GitHub returned an unexpected HTTP error.",
    }
}

fn check_error(category: &str, detail: impl Into<String>, transient: bool) -> CheckError {
    CheckError {
        message: guidance(category).to_string(),
        diagnostic: format!("{category}: {}", detail.into()),
        transient,
    }
}

/// Match a host against `NO_PROXY` entries (suffix match, `*` allows all).
fn no_proxy_matches(host: &str, entries: &str) -> bool {
    entries.split(',').map(str::trim).any(|entry| {
        if entry.is_empty() {
            return false;
        }
        if entry == "*" {
            return true;
        }
        let entry = entry
            .trim_start_matches('.')
            .split(':')
            .next()
            .unwrap_or(entry);
        host == entry || host.ends_with(&format!(".{entry}"))
    })
}

/// Proxy from the environment, honoring `NO_PROXY`. Kept generic over the
/// lookup so it is testable without mutating process-wide variables.
fn proxy_from_lookup(host: &str, get: impl Fn(&str) -> Option<String>) -> Option<ureq::Proxy> {
    if let Some(no_proxy) = get("NO_PROXY").or_else(|| get("no_proxy")) {
        if no_proxy_matches(host, &no_proxy) {
            return None;
        }
    }
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        let Some(value) = get(name) else { continue };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if let Ok(proxy) = ureq::Proxy::new(value) {
            return Some(proxy);
        }
    }
    None
}

fn agent(policy: &CheckPolicy, host: &str) -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(policy.connect_timeout)
        .timeout(policy.request_timeout)
        .user_agent(USER_AGENT);
    if let Some(proxy) = proxy_from_lookup(host, |name| std::env::var(name).ok()) {
        builder = builder.proxy(proxy);
    }
    builder.build()
}

fn pseudo_random() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let mut value = nanos ^ (u64::from(std::process::id()) << 32);
    value ^= value << 13;
    value ^= value >> 7;
    value ^= value << 17;
    value
}

/// Exponential backoff with jitter, half-to-full of the capped delay.
fn backoff_delay(attempt: u32, base: Duration) -> Duration {
    if base.is_zero() {
        return Duration::ZERO;
    }
    let cap_ms = (base.as_millis() as u64)
        .saturating_mul(1u64 << attempt.min(5))
        .clamp(1, 4_000);
    let half = cap_ms / 2;
    Duration::from_millis(half + pseudo_random() % (cap_ms - half + 1))
}

fn classify_transport(error: &ureq::Transport) -> CheckError {
    // The high-level message can be as generic as "Network Error"; the full
    // display text carries the OS error and the phase that failed.
    let message = error.to_string().to_ascii_lowercase();
    let detail = redact(&error.to_string());
    let (category, transient) = match error.kind() {
        ureq::ErrorKind::Dns => ("dns", true),
        ureq::ErrorKind::InvalidProxyUrl
        | ureq::ErrorKind::ProxyConnect
        | ureq::ErrorKind::ProxyUnauthorized => ("proxy", false),
        ureq::ErrorKind::ConnectionFailed => {
            if message.contains("timed out") || message.contains("10060") {
                ("connect-timeout", true)
            } else if message.contains("refused") || message.contains("10061") {
                ("connection-refused", false)
            } else {
                ("connect-timeout", true)
            }
        }
        ureq::ErrorKind::Io => {
            if message.contains("timed out")
                || message.contains("timeout")
                || message.contains("did not properly respond")
            {
                ("request-timeout", true)
            } else if message.contains("certificate")
                || message.contains("tls")
                || message.contains("handshake")
            {
                ("tls", false)
            } else if message.contains("unreachable")
                || message.contains("10051")
                || message.contains("10065")
            {
                ("network-unavailable", true)
            } else {
                ("connect-timeout", true)
            }
        }
        _ => ("connect-timeout", true),
    };
    check_error(category, detail, transient)
}

/// One HTTP attempt: no retries here.
fn request_json(agent: &ureq::Agent, url: &str) -> Result<Value, CheckError> {
    match agent
        .get(url)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(response) => response.into_json::<Value>().map_err(|error| {
            check_error(
                "invalid-response",
                format!("unreadable JSON: {error}"),
                false,
            )
        }),
        Err(ureq::Error::Status(status, response)) => {
            let retry_after = response.header("Retry-After").map(str::to_string);
            let remaining = response.header("X-RateLimit-Remaining").map(str::to_string);
            match status {
                403 | 429 => {
                    if status == 429 || remaining.as_deref() == Some("0") {
                        let mut error = check_error(
                            "rate-limit",
                            format!("HTTP {status}, rate limit remaining {remaining:?}"),
                            false,
                        );
                        if let Some(wait) = retry_after {
                            error.message =
                                format!("{} Retry after {wait} seconds.", error.message);
                        }
                        Err(error)
                    } else {
                        Err(check_error("http", format!("HTTP {status}"), false))
                    }
                }
                404 => Err(check_error("not-found", "HTTP 404", false)),
                500..=599 => Err(check_error("server-error", format!("HTTP {status}"), true)),
                _ => Err(check_error("http", format!("HTTP {status}"), false)),
            }
        }
        Err(ureq::Error::Transport(error)) => Err(classify_transport(&error)),
    }
}

fn fetch_json(agent: &ureq::Agent, url: &str, policy: &CheckPolicy) -> Result<Value, CheckError> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match request_json(agent, url) {
            Ok(value) => return Ok(value),
            Err(error) => {
                if !error.transient || attempt >= policy.attempts {
                    return Err(error);
                }
                std::thread::sleep(backoff_delay(attempt, policy.base_backoff));
            }
        }
    }
}

fn fetch_release_list(policy: &CheckPolicy) -> Result<Vec<Value>, CheckError> {
    let agent = agent(policy, "api.github.com");
    match fetch_json(&agent, RELEASES_API, policy)? {
        Value::Array(releases) => Ok(releases),
        _ => Err(check_error(
            "invalid-response",
            "the release list is not an array",
            false,
        )),
    }
}

/// Turn the signed-updater manifest into the same release shape the API
/// returns, so selection, display and installation stay on one path.
fn manifest_to_release(value: &Value) -> Option<Value> {
    let version = Version::parse(value.get("version")?.as_str()?).ok()?;
    let platforms = value.get("platforms")?.as_object()?;
    if !platforms.keys().any(|key| key.starts_with("windows")) {
        return None;
    }
    let tag = format!("v{version}");
    Some(json!({
        "tag_name": tag,
        "name": format!("KHEMNORA {tag}"),
        "body": value.get("notes").and_then(Value::as_str).unwrap_or_default(),
        "published_at": value.get("pub_date").and_then(Value::as_str),
        "prerelease": false,
        "draft": false,
        "html_url": format!("{RELEASES_PAGE}/tag/{tag}"),
        "assets": [{
            "name": "latest.json",
            "browser_download_url": LATEST_MANIFEST,
        }],
    }))
}

fn fetch_latest_manifest(policy: &CheckPolicy) -> Result<Vec<Value>, CheckError> {
    let agent = agent(policy, "github.com");
    let value = fetch_json(&agent, LATEST_MANIFEST, policy)?;
    manifest_to_release(&value)
        .map(|release| vec![release])
        .ok_or_else(|| {
            check_error(
                "invalid-response",
                "the latest release manifest is incomplete",
                false,
            )
        })
}

struct Discovered {
    releases: Vec<Value>,
    source: &'static str,
}

/// GitHub API first; the stable channel may fall back to `releases/latest`.
fn discover_releases(channel: &str, policy: &CheckPolicy) -> Result<Discovered, CheckError> {
    match fetch_release_list(policy) {
        Ok(releases) => Ok(Discovered {
            releases,
            source: "github-api",
        }),
        Err(primary) => {
            if channel != "stable" {
                return Err(primary);
            }
            match fetch_latest_manifest(policy) {
                Ok(releases) => Ok(Discovered {
                    releases,
                    source: "latest-json",
                }),
                Err(fallback) => Err(CheckError {
                    message: primary.message,
                    diagnostic: format!(
                        "{}; latest.json fallback: {}",
                        primary.diagnostic, fallback.diagnostic
                    ),
                    transient: primary.transient,
                }),
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct UpdateCache {
    schema: u32,
    fetched_at: u64,
    source: String,
    releases: Vec<Value>,
}

fn cache_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|directory| directory.join(CACHE_FILE))
}

/// Validated cache within its maximum age, with its age in seconds.
fn load_cache(path: &Path, now: u64) -> Option<(UpdateCache, u64)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let cache: UpdateCache = serde_json::from_str(&raw).ok()?;
    if cache.schema != CACHE_SCHEMA || cache.releases.is_empty() {
        return None;
    }
    if !matches!(cache.source.as_str(), "github-api" | "latest-json") {
        return None;
    }
    if !cache.releases.iter().all(|release| {
        release
            .get("tag_name")
            .and_then(Value::as_str)
            .is_some_and(|tag| parse_version(tag).is_some())
    }) {
        return None;
    }
    let age = now.saturating_sub(cache.fetched_at);
    (age <= CACHE_MAX_AGE_SECS).then_some((cache, age))
}

/// Write through a temporary file so a failed check can never truncate a
/// valid cache.
fn save_cache(path: &Path, cache: &UpdateCache) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create the update cache directory: {error}"))?;
    }
    let temporary = path.with_extension("json.tmp");
    let body = serde_json::to_vec(cache).map_err(|error| error.to_string())?;
    std::fs::write(&temporary, body)
        .map_err(|error| format!("cannot stage the update cache: {error}"))?;
    std::fs::rename(&temporary, path)
        .or_else(|_| {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&temporary, path)
        })
        .map_err(|error| format!("cannot write the update cache: {error}"))
}

fn latest_version(releases: &[Value], channel: &str) -> Option<String> {
    let allow_prerelease = channel == "beta";
    releases
        .iter()
        .filter(|release| release.get("draft").and_then(Value::as_bool) != Some(true))
        .filter(|release| {
            allow_prerelease || release.get("prerelease").and_then(Value::as_bool) != Some(true)
        })
        .filter_map(|release| release.get("tag_name").and_then(Value::as_str))
        .filter_map(parse_version)
        .max()
        .map(|version| version.to_string())
}

enum Origin {
    Live {
        source: String,
    },
    Cache {
        fetched_at: u64,
        age: u64,
        source: String,
        warning: String,
        diagnostic: String,
    },
}

fn build_check(
    current: &Version,
    channel: &str,
    releases: &[Value],
    origin: Origin,
) -> UpdateCheck {
    let (checked_at, cached, stale, cache_age_seconds, source, warning, diagnostic) = match origin {
        Origin::Live { source } => (now_epoch_seconds(), false, false, None, source, None, None),
        Origin::Cache {
            fetched_at,
            age,
            source,
            warning,
            diagnostic,
        } => (
            fetched_at,
            true,
            age > CACHE_FRESH_SECS,
            Some(age),
            source,
            Some(warning),
            Some(diagnostic),
        ),
    };
    UpdateCheck {
        current_version: current.to_string(),
        channel: channel.to_string(),
        available: select_release(releases, channel, current),
        latest_version: latest_version(releases, channel),
        checked_at,
        cached,
        stale,
        cache_age_seconds,
        source,
        warning,
        diagnostic,
    }
}

fn current_version() -> Result<Version, String> {
    Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|error| format!("invalid application version: {error}"))
}

fn normalize_channel(channel: &str) -> String {
    if channel == "beta" {
        "beta".to_string()
    } else {
        "stable".to_string()
    }
}

#[tauri::command]
pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Open the GitHub releases page in the system browser. The URL is a fixed
/// constant, so this never becomes an arbitrary link opener.
#[tauri::command]
pub fn open_releases_page() -> Result<(), String> {
    open_external(RELEASES_PAGE)
}

#[cfg(windows)]
fn open_external(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let operation: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        Err("Windows could not open the release page in a browser.".to_string())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn open_external(url: &str) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open a browser: {error}"))
}

/// Claim the single update-check slot; a second concurrent check is refused
/// instead of duplicating network work.
fn claim_check(checking: &AtomicBool) -> bool {
    !checking.swap(true, Ordering::SeqCst)
}

struct CheckSlot(Arc<AtomicBool>);
impl Drop for CheckSlot {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Async command: the network work runs on the blocking pool so the window
/// event loop keeps running while retries and timeouts elapse.
#[tauri::command]
pub async fn check_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    vault: State<'_, AppState>,
    channel: String,
) -> Result<UpdateCheck, String> {
    let checking = Arc::clone(&state.checking);
    if !claim_check(&checking) {
        return Err("An update check is already running.".to_string());
    }
    let _slot = CheckSlot(checking);
    let channel = normalize_channel(&channel);
    let current = current_version()?;
    let path = cache_path(&app);
    let result = tauri::async_runtime::spawn_blocking(move || run_check(current, channel, path))
        .await
        .map_err(|error| format!("the update check task failed: {error}"))??;
    if let Some(release) = &result.available {
        notify_update_available(&app, &vault, release);
    }
    Ok(result)
}

/// Record an available update in the durable inbox. Coalesced by version, and
/// never allowed to fail the update check itself.
fn notify_update_available(app: &AppHandle, vault: &AppState, release: &ReleaseInfo) {
    let Ok(target) = NotificationTarget::parse("settings/updates") else {
        return;
    };
    let mut new = NewNotification::new(
        NotificationCategory::Update,
        "update.available",
        NotificationSeverity::Info,
        format!("KHEMNORA {} is available", release.version),
    )
    .message(format!(
        "Version {} can be downloaded and installed from Settings → Updates.",
        release.version
    ))
    .source("updater")
    .dedup(format!("update:{}", release.version))
    .metadata("version", &release.version);
    new = new
        .target(target.clone())
        .action(NotificationAction::navigate(
            "open-updates",
            "Open updates",
            target,
        ));
    match vault.with_vault(|vault| vault.store.notify(&new)) {
        Ok(_) => {
            let _ = app.emit(crate::notifications::NOTIFICATIONS_CHANGED_EVENT, ());
        }
        Err(error) => eprintln!("KHEMNORA: update notification was not stored: {error}"),
    }
}

fn notify_update_failure(app: &AppHandle, vault: &AppState, version: &str, error: &str) {
    let Ok(target) = NotificationTarget::parse("settings/updates") else {
        return;
    };
    let new = NewNotification::new(
        NotificationCategory::Update,
        "update.failed",
        NotificationSeverity::Error,
        "Update could not be installed",
    )
    .message(format!("KHEMNORA {version} was not installed: {error}"))
    .source("updater")
    .dedup(format!("update:failed:{version}"))
    .metadata("version", version)
    .target(target.clone())
    .action(NotificationAction::navigate(
        "open-updates",
        "Open updates",
        target,
    ));
    match vault.with_vault(|vault| vault.store.notify(&new)) {
        Ok(_) => {
            let _ = app.emit(crate::notifications::NOTIFICATIONS_CHANGED_EVENT, ());
        }
        Err(store_error) => {
            eprintln!("KHEMNORA: update failure notification was not stored: {store_error}")
        }
    }
}

fn run_check(
    current: Version,
    channel: String,
    path: Option<PathBuf>,
) -> Result<UpdateCheck, String> {
    let now = now_epoch_seconds();
    let policy = CheckPolicy::default();
    match discover_releases(&channel, &policy) {
        Ok(discovered) => {
            if let Some(path) = path.as_deref() {
                let cache = UpdateCache {
                    schema: CACHE_SCHEMA,
                    fetched_at: now,
                    source: discovered.source.to_string(),
                    releases: discovered.releases.clone(),
                };
                if let Err(error) = save_cache(path, &cache) {
                    eprintln!("KHEMNORA: {error}");
                }
            }
            Ok(build_check(
                &current,
                &channel,
                &discovered.releases,
                Origin::Live {
                    source: discovered.source.to_string(),
                },
            ))
        }
        Err(error) => {
            if let Some((cache, age)) = path.as_deref().and_then(|path| load_cache(path, now)) {
                return Ok(build_check(
                    &current,
                    &channel,
                    &cache.releases,
                    Origin::Cache {
                        fetched_at: cache.fetched_at,
                        age,
                        source: cache.source,
                        warning: error.message,
                        diagnostic: error.diagnostic,
                    },
                ));
            }
            Err(error.message)
        }
    }
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    vault: State<'_, AppState>,
    manifest_url: String,
    version: String,
) -> Result<(), String> {
    let result = install_update_inner(app.clone(), &state, &manifest_url, &version).await;
    if let Err(error) = &result {
        notify_update_failure(&app, &vault, &version, error);
    }
    result
}

async fn install_update_inner(
    app: AppHandle,
    state: &UpdateState,
    manifest_url: &str,
    version: &str,
) -> Result<(), String> {
    if !allowed_manifest_url(manifest_url) {
        return Err(
            "Refusing an update manifest outside the KHEMNORA GitHub release channel.".to_string(),
        );
    }
    let current = current_version()?;
    let requested =
        parse_version(version).ok_or_else(|| format!("Invalid update version: {version}"))?;
    if requested <= current {
        return Err(format!(
            "Refusing to install {requested}: the running version is {current}."
        ));
    }
    if state
        .installing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("An update is already being installed.".to_string());
    }
    struct Reset<'a>(&'a AtomicBool);
    impl Drop for Reset<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _reset = Reset(&state.installing);

    let url = tauri::Url::parse(manifest_url)
        .map_err(|error| format!("Invalid update manifest URL: {error}"))?;
    let updater = app
        .updater_builder()
        .endpoints(vec![url])
        .map_err(|error| format!("Invalid update endpoint: {error}"))?
        .timeout(Duration::from_secs(INSTALL_TIMEOUT_SECS))
        .build()
        .map_err(|error| format!("Updater is not available: {error}"))?;

    let update = updater
        .check()
        .await
        .map_err(|error| format!("Could not read the update manifest: {error}"))?
        .ok_or_else(|| "No installable update was found in the manifest.".to_string())?;
    if update.version != version {
        return Err(format!(
            "Manifest version {} does not match the selected release {version}.",
            update.version
        ));
    }
    let offered = parse_version(&update.version)
        .ok_or_else(|| format!("Manifest version is not valid: {}", update.version))?;
    if offered != requested || offered <= current {
        return Err(format!(
            "Manifest version {offered} is not an upgrade from {current} to {requested}."
        ));
    }
    if update.current_version != current.to_string() {
        return Err(format!(
            "Manifest was built for version {}, not the running {current}.",
            update.current_version
        ));
    }
    if !allowed_update_url(update.download_url.as_str()) {
        return Err(format!(
            "Refusing an update package outside the KHEMNORA GitHub release channel: {}",
            redact(update.download_url.as_str())
        ));
    }

    let progress_app = app.clone();
    let mut downloaded = 0u64;
    let bytes = update
        .download(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ =
                    progress_app.emit("update://progress", DownloadProgress { downloaded, total });
            },
            || {},
        )
        .await
        .map_err(|error| format!("Update download failed: {error}"))?;

    // The package is signed and verified. On Windows, prepare the independent
    // rollback supervisor *before* the installer is allowed to replace the
    // running binaries. If rollback cannot be prepared, the update is refused.
    #[cfg(windows)]
    {
        let session = prepare_rollback(version)?;
        // On success this exits the process after launching the installer.
        if let Err(error) = update.install(&bytes) {
            let _ = session.cancel();
            return Err(format!("Update installation failed: {error}"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        update
            .install(&bytes)
            .map_err(|error| format!("Update installation failed: {error}"))
    }
}

/// Take the known-good snapshot and start the detached supervisor.
#[cfg(windows)]
fn prepare_rollback(version: &str) -> Result<khemnora_supervisor::UpdateSession, String> {
    use khemnora_supervisor::{begin_update, Layout};

    let exe = std::env::current_exe()
        .map_err(|error| format!("Cannot locate the running executable: {error}"))?;
    let install_dir = exe
        .parent()
        .ok_or_else(|| "The running executable has no installation directory.".to_string())?;
    let app_exe = exe
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "The running executable has an invalid name.".to_string())?;
    let layout = Layout::for_current_user(install_dir).map_err(|error| error.to_string())?;

    let mut session = begin_update(
        &layout,
        env!("CARGO_PKG_VERSION"),
        version,
        app_exe,
        Some(std::process::id()),
    )
    .map_err(|error| format!("Cannot prepare update rollback: {error}"))?;

    let prepared = (|| -> Result<(), String> {
        session
            .install_supervisor(&exe)
            .map_err(|error| format!("Cannot install the update supervisor: {error}"))?;
        session
            .register_resume()
            .map_err(|error| format!("Cannot register update recovery: {error}"))?;
        session
            .spawn_supervisor()
            .map_err(|error| format!("Cannot start the update supervisor: {error}"))?;
        Ok(())
    })();
    session.release();
    if let Err(error) = prepared {
        let _ = session.cancel();
        return Err(error);
    }
    Ok(session)
}

/// Record this startup for the supervisor (and for manual recovery status).
pub fn record_startup_health(vault_open: bool) {
    let result = (|| -> Result<(), String> {
        let Some(root) = current_recovery_root()? else {
            return Ok(());
        };
        khemnora_supervisor::health::record_startup(&root, env!("CARGO_PKG_VERSION"), vault_open)
            .map_err(|error| error.to_string())
    })();
    if let Err(error) = result {
        eprintln!("KHEMNORA: startup recovery record failed: {error}");
    }
}

/// Record a deliberate application exit so a quit during stabilization is not
/// treated as a crash.
pub fn record_clean_exit() {
    let result = (|| -> Result<(), String> {
        let Some(root) = current_recovery_root()? else {
            return Ok(());
        };
        khemnora_supervisor::health::record_clean_exit(&root, env!("CARGO_PKG_VERSION"))
            .map_err(|error| error.to_string())
    })();
    if let Err(error) = result {
        eprintln!("KHEMNORA: clean-exit record failed: {error}");
    }
}

/// The recovery area only exists after the first update transaction; do not
/// create it for installations that never update.
fn current_recovery_root() -> Result<Option<khemnora_supervisor::RecoveryRoot>, String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let install_dir = exe
        .parent()
        .ok_or_else(|| "running executable has no directory".to_string())?;
    let layout =
        khemnora_supervisor::Layout::for_current_user(install_dir).map_err(|e| e.to_string())?;
    Ok(layout.root().path().exists().then(|| layout.root().clone()))
}

/// Claim the single restart slot. A second request must not restart twice.
fn claim_restart(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::SeqCst)
}

#[tauri::command]
pub fn restart_app(
    app: AppHandle,
    state: State<'_, UpdateState>,
    vault: State<'_, AppState>,
) -> Result<(), String> {
    if state.installing.load(Ordering::SeqCst) {
        return Err("An update is still being installed; wait for it to finish.".to_string());
    }
    if !claim_restart(&state.restarting) {
        return Err("A restart was already requested.".to_string());
    }
    // Hold the vault lock across the restart so no command can start a
    // transaction in the gap. `None` means one is still running.
    let guard = vault.try_lock_vault()?;
    let Some(_guard) = guard else {
        state.restarting.store(false, Ordering::SeqCst);
        return Err("A vault operation is still running; wait for it to finish.".to_string());
    };
    app.restart()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, prerelease: bool, draft: bool, manifest: bool) -> Value {
        let assets = if manifest {
            json!([{
                "name": "latest.json",
                "browser_download_url": format!(
                    "https://github.com/MHAT-DEV/KHEMNORA/releases/download/{tag}/latest.json"
                )
            }])
        } else {
            json!([])
        };
        json!({
            "tag_name": tag,
            "name": format!("KHEMNORA {tag}"),
            "body": format!("notes for {tag}"),
            "published_at": "2026-12-19T00:00:00Z",
            "prerelease": prerelease,
            "draft": draft,
            "html_url": format!("https://github.com/MHAT-DEV/KHEMNORA/releases/tag/{tag}"),
            "assets": assets,
        })
    }

    #[test]
    fn stable_ignores_prereleases_and_beta_includes_them() {
        let current = Version::parse("0.1.0").unwrap();
        let releases = vec![
            release("v0.2.0", false, false, true),
            release("v0.3.0-beta.1", true, false, true),
        ];

        let stable = select_release(&releases, "stable", &current).expect("stable release");
        assert_eq!(stable.version, "0.2.0");
        assert!(!stable.prerelease);

        let beta = select_release(&releases, "beta", &current).expect("beta release");
        assert_eq!(beta.version, "0.3.0-beta.1");
        assert!(beta.prerelease);
    }

    #[test]
    fn drafts_old_versions_and_invalid_tags_are_ignored() {
        let current = Version::parse("1.0.0").unwrap();
        let releases = vec![
            release("v0.9.0", false, false, true),
            release("v1.1.0", false, true, true),
            release("nightly", false, false, true),
            release("v1.0.0", false, false, true),
        ];
        assert!(select_release(&releases, "stable", &current).is_none());
    }

    #[test]
    fn highest_version_wins_regardless_of_api_order() {
        let current = Version::parse("0.1.0").unwrap();
        let releases = vec![
            release("v0.2.0", false, false, true),
            release("v0.4.0", false, false, true),
            release("v0.3.0", false, false, true),
        ];
        assert_eq!(
            select_release(&releases, "stable", &current)
                .unwrap()
                .version,
            "0.4.0"
        );
    }

    #[test]
    fn manifest_is_optional_and_must_be_https_github() {
        let current = Version::parse("0.1.0").unwrap();
        let no_manifest = vec![release("v0.2.0", false, false, false)];
        assert!(select_release(&no_manifest, "stable", &current)
            .unwrap()
            .manifest_url
            .is_none());

        assert!(allowed_manifest_url(
            "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/latest.json"
        ));
        assert!(!allowed_manifest_url(
            "http://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/latest.json"
        ));
        assert!(!allowed_manifest_url("https://example.com/latest.json"));
        assert!(!allowed_manifest_url(
            "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/other.json"
        ));
        // The releases/latest manifest is the documented discovery fallback.
        assert!(allowed_manifest_url(LATEST_MANIFEST));
        assert!(!allowed_manifest_url(
            "http://github.com/MHAT-DEV/KHEMNORA/releases/latest/download/latest.json"
        ));

        // Packages must come from the same release channel over HTTPS.
        assert!(allowed_update_url(
            "https://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/KHEMNORA_0.2.0_x64-setup.exe"
        ));
        assert!(!allowed_update_url(
            "http://github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/KHEMNORA_0.2.0_x64-setup.exe"
        ));
        assert!(!allowed_update_url(
            "https://example.com/KHEMNORA_0.2.0_x64-setup.exe"
        ));
        assert!(!allowed_update_url(
            "https://github.com/other/repo/releases/download/v0.2.0/KHEMNORA_0.2.0_x64-setup.exe"
        ));
        assert!(!allowed_update_url(
            "https://user:secret@github.com/MHAT-DEV/KHEMNORA/releases/download/v0.2.0/KHEMNORA_0.2.0_x64-setup.exe"
        ));
        assert!(!allowed_update_url("not a url"));
    }

    #[test]
    fn desktop_version_is_synchronized_across_manifests_and_changelog() {
        let version = env!("CARGO_PKG_VERSION");
        let tauri: Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri config");
        let package: Value =
            serde_json::from_str(include_str!("../../package.json")).expect("package.json");
        assert_eq!(tauri["version"].as_str(), Some(version));
        assert_eq!(package["version"].as_str(), Some(version));
        let changelog = include_str!("../../../../CHANGELOG.md");
        assert!(
            changelog.contains(&format!("## [{version}]")),
            "CHANGELOG.md has no section for {version}"
        );
        let workspace = include_str!("../../../../Cargo.toml");
        let workspace_version = workspace
            .lines()
            .skip_while(|line| line.trim() != "[workspace.package]")
            .skip(1)
            .take_while(|line| !line.trim().starts_with('['))
            .find_map(|line| line.trim().strip_prefix("version = "))
            .map(|value| value.trim().trim_matches('"'));
        assert_eq!(
            workspace_version,
            Some(version),
            "workspace Cargo.toml version must match the desktop app"
        );
    }

    /// Serve a fixed sequence of responses, one per accepted connection.
    /// Each entry is `(status, extra headers, body)`.
    fn stub_serving(responses: Vec<(u16, &'static str, &'static str)>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for (status, headers, body) in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                let reason = match status {
                    200 => "OK",
                    403 => "Forbidden",
                    404 => "Not Found",
                    429 => "Too Many Requests",
                    500 => "Internal Server Error",
                    _ => "Error",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{address}/releases")
    }

    fn stub_server(status: u16, body: &'static str) -> String {
        stub_serving(vec![(status, "", body)])
    }

    fn test_agent(policy: &CheckPolicy) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout_connect(policy.connect_timeout)
            .timeout(policy.request_timeout)
            .user_agent(USER_AGENT)
            .build()
    }

    fn fetch_test(url: &str) -> Result<Value, CheckError> {
        let policy = CheckPolicy::fast();
        fetch_json(&test_agent(&policy), url, &policy)
    }

    #[test]
    fn release_fetch_parses_json_and_reports_rate_limits() {
        let url = stub_server(
            200,
            r#"[{"tag_name":"v0.2.0","prerelease":false,"draft":false,"assets":[]}]"#,
        );
        let releases = fetch_test(&url).expect("release list");
        assert_eq!(releases[0]["tag_name"], "v0.2.0");

        let url = stub_serving(vec![(
            403,
            "X-RateLimit-Remaining: 0\r\nRetry-After: 30\r\n",
            "{}",
        )]);
        let error = fetch_test(&url).expect_err("rate limit");
        assert!(error.message.contains("rate limit"), "{}", error.message);
        assert!(error.message.contains("30"), "{}", error.message);
        assert!(!error.transient);

        let url = stub_server(404, "{}");
        let error = fetch_test(&url).expect_err("not found");
        assert!(error.message.contains("not found"), "{}", error.message);
        assert!(!error.transient);

        let url = stub_server(200, "not json");
        let error = fetch_test(&url).expect_err("invalid json");
        assert!(error.message.contains("unreadable"), "{}", error.message);
    }

    #[test]
    fn transient_server_errors_are_retried_then_reported() {
        let url = stub_serving(vec![(500, "", "{}"), (200, "", "[]")]);
        assert_eq!(fetch_test(&url).expect("retry succeeds"), json!([]));

        let url = stub_serving(vec![(500, "", "{}"), (500, "", "{}"), (500, "", "{}")]);
        let error = fetch_test(&url).expect_err("retries exhausted");
        assert!(
            error.message.contains("having trouble"),
            "{}",
            error.message
        );
        assert!(error.diagnostic.contains("500"), "{}", error.diagnostic);
    }

    #[test]
    fn connect_failures_are_classified_and_retried_only_when_transient() {
        // A bound then closed port refuses the connection immediately.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let error = fetch_test(&format!("http://{address}/releases")).expect_err("refused");
        // Windows reports either refused or timed out for a closed port.
        assert!(
            error.diagnostic.starts_with("connection-refused")
                || error.diagnostic.starts_with("connect-timeout"),
            "{}",
            error.diagnostic
        );
        assert!(error.message.contains("Cannot reach GitHub"));
    }

    #[test]
    fn dns_failures_are_reported_without_panicking() {
        let policy = CheckPolicy {
            attempts: 1,
            ..CheckPolicy::fast()
        };
        let error = fetch_json(
            &test_agent(&policy),
            "http://khemnora-does-not-exist.invalid/releases",
            &policy,
        )
        .expect_err("dns failure");
        assert!(error.diagnostic.starts_with("dns"), "{}", error.diagnostic);
        assert!(error.message.contains("resolved"), "{}", error.message);
    }

    #[test]
    fn a_silent_server_times_out_and_is_reported() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        let policy = CheckPolicy {
            request_timeout: Duration::from_millis(150),
            attempts: 1,
            ..CheckPolicy::fast()
        };
        let error = fetch_json(
            &test_agent(&policy),
            &format!("http://{address}/releases"),
            &policy,
        )
        .expect_err("timeout");
        assert!(
            error.diagnostic.starts_with("request-timeout"),
            "{}",
            error.diagnostic
        );
    }

    #[test]
    fn backoff_is_bounded_exponential_and_base_zero_never_sleeps() {
        assert_eq!(backoff_delay(1, Duration::ZERO), Duration::ZERO);
        for attempt in 1..8 {
            let delay = backoff_delay(attempt, Duration::from_millis(500));
            assert!(delay <= Duration::from_secs(4), "{delay:?}");
        }
    }

    #[test]
    fn proxy_environment_is_honored_but_no_proxy_wins() {
        let proxy = |name: &str| match name {
            "HTTPS_PROXY" => Some("http://127.0.0.1:8888".to_string()),
            _ => None,
        };
        assert!(proxy_from_lookup("api.github.com", proxy).is_some());

        let with_no_proxy = |name: &str| match name {
            "HTTPS_PROXY" => Some("http://127.0.0.1:8888".to_string()),
            "NO_PROXY" => Some("github.com".to_string()),
            _ => None,
        };
        assert!(proxy_from_lookup("api.github.com", with_no_proxy).is_none());
        assert!(no_proxy_matches("api.github.com", "localhost, .github.com"));
        assert!(!no_proxy_matches("api.github.com", "example.com"));
    }

    #[test]
    fn proxy_credentials_are_redacted() {
        let redacted = redact("failed via http://user:secret@proxy.local:8080/x");
        assert!(!redacted.contains("secret"), "{redacted}");
        assert!(redacted.contains("proxy.local:8080"), "{redacted}");
    }

    #[test]
    fn latest_manifest_is_converted_without_trusting_missing_fields() {
        let manifest = json!({
            "version": "0.4.1",
            "notes": "maintenance",
            "pub_date": "2026-12-22T00:00:00Z",
            "platforms": {
                "windows-x86_64": {"signature": "sig", "url": "https://example/installer.exe"}
            }
        });
        let release = manifest_to_release(&manifest).expect("converted");
        assert_eq!(release["tag_name"], "v0.4.1");
        assert_eq!(
            release["assets"][0]["browser_download_url"],
            LATEST_MANIFEST
        );
        let current = Version::parse("0.4.0").unwrap();
        assert_eq!(
            select_release(&[release], "stable", &current)
                .expect("newer release")
                .version,
            "0.4.1"
        );

        let mut broken = manifest.clone();
        broken["version"] = json!("not-a-version");
        assert!(manifest_to_release(&broken).is_none());
        let mut no_windows = manifest;
        no_windows["platforms"] = json!({"linux-x86_64": {}});
        assert!(manifest_to_release(&no_windows).is_none());
    }

    #[test]
    fn cache_roundtrips_and_rejects_expired_or_malformed_entries() {
        let directory = tempfile::TempDir::new().unwrap();
        let path = directory.path().join("update-cache.json");
        let cache = UpdateCache {
            schema: CACHE_SCHEMA,
            fetched_at: 1_000,
            source: "github-api".to_string(),
            releases: vec![release("v0.5.0", false, false, true)],
        };
        save_cache(&path, &cache).expect("save cache");
        let (loaded, age) = load_cache(&path, 1_010).expect("fresh cache");
        assert_eq!(loaded.fetched_at, 1_000);
        assert_eq!(age, 10);

        // Expired beyond the maximum age.
        assert!(load_cache(&path, 1_000 + CACHE_MAX_AGE_SECS + 1).is_none());

        // Malformed JSON is ignored, never partially used.
        std::fs::write(&path, "{not json").unwrap();
        assert!(load_cache(&path, 1_010).is_none());

        // Wrong schema and empty release lists are ignored too.
        let invalid = UpdateCache {
            schema: CACHE_SCHEMA + 1,
            ..cache.clone()
        };
        save_cache(&path, &invalid).unwrap();
        assert!(load_cache(&path, 1_010).is_none());
        let empty = UpdateCache {
            releases: Vec::new(),
            ..cache
        };
        save_cache(&path, &empty).unwrap();
        assert!(load_cache(&path, 1_010).is_none());
    }

    #[test]
    fn a_failed_check_can_still_show_the_cached_release() {
        let current = Version::parse("0.4.0").unwrap();
        let releases = vec![release("v0.4.1", false, false, true)];
        let live = build_check(
            &current,
            "stable",
            &releases,
            Origin::Live {
                source: "github-api".to_string(),
            },
        );
        assert!(!live.cached);
        assert_eq!(live.available.unwrap().version, "0.4.1");
        assert_eq!(live.latest_version.as_deref(), Some("0.4.1"));
        assert!(live.warning.is_none());

        let cached = build_check(
            &current,
            "stable",
            &releases,
            Origin::Cache {
                fetched_at: 1_000,
                age: CACHE_FRESH_SECS + 5,
                source: "github-api".to_string(),
                warning: "Cannot reach GitHub".to_string(),
                diagnostic: "connect-timeout: timed out".to_string(),
            },
        );
        assert!(cached.cached);
        assert!(cached.stale);
        assert_eq!(cached.checked_at, 1_000);
        assert_eq!(cached.cache_age_seconds, Some(CACHE_FRESH_SECS + 5));
        assert_eq!(cached.available.unwrap().version, "0.4.1");
        assert!(cached.warning.unwrap().contains("Cannot reach GitHub"));
    }

    #[test]
    fn update_discovery_finds_v041_and_respects_channels() {
        let current = Version::parse("0.4.0").unwrap();
        let releases = vec![
            release("v0.4.0", false, false, true),
            release("v0.4.1", false, false, true),
            release("v0.5.0-beta.1", true, false, true),
            release("v0.6.0", false, true, true),
        ];
        assert_eq!(
            select_release(&releases, "stable", &current)
                .expect("0.4.1 is discoverable")
                .version,
            "0.4.1"
        );
        assert_eq!(
            select_release(&releases, "beta", &current)
                .expect("beta includes prereleases")
                .version,
            "0.5.0-beta.1"
        );
    }

    /// Real network check, never part of the default suite:
    /// `cargo test -p khemnora-desktop --lib live_github_release_discovery -- --ignored --nocapture`
    #[test]
    #[ignore = "requires live GitHub connectivity"]
    fn live_github_release_discovery() {
        let policy = CheckPolicy::default();
        match discover_releases("stable", &policy) {
            Ok(discovered) => {
                let current = Version::parse("0.4.0").unwrap();
                let selected = select_release(&discovered.releases, "stable", &current);
                println!(
                    "live GitHub discovery: source={} releases={} selected={:?}",
                    discovered.source,
                    discovered.releases.len(),
                    selected.map(|release| release.version)
                );
                assert!(!discovered.releases.is_empty());
            }
            Err(error) => panic!(
                "live GitHub discovery failed: {} ({})",
                error.message, error.diagnostic
            ),
        }
    }

    #[test]
    fn concurrent_checks_are_refused_by_the_claim() {
        let checking = Arc::new(AtomicBool::new(false));
        assert!(claim_check(&checking));
        assert!(!claim_check(&checking));
        {
            let _slot = CheckSlot(Arc::clone(&checking));
        }
        assert!(claim_check(&checking));
    }

    #[test]
    fn installer_policy_is_per_user_and_blocks_downgrades() {
        let tauri: Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri config");
        assert_eq!(tauri["identifier"].as_str(), Some("dev.khemnora.desktop"));
        let windows = &tauri["bundle"]["windows"];
        assert_eq!(
            windows["nsis"]["installMode"].as_str(),
            Some("currentUser"),
            "the supported desktop installation is per-user NSIS"
        );
        assert_eq!(
            windows["allowDowngrades"].as_bool(),
            Some(false),
            "an older installer must not replace a newer installation"
        );
        assert_eq!(
            windows["wix"]["upgradeCode"].as_str(),
            Some("a16574ce-c0a8-55b3-896e-b264a29baa82"),
            "the MSI upgrade code must not change silently"
        );
        let fragments = windows["wix"]["fragmentPaths"]
            .as_array()
            .expect("wix fragment paths");
        assert!(
            fragments
                .iter()
                .any(|path| path.as_str() == Some("installer/nsis-coexistence.wxs")),
            "the MSI must keep the NSIS coexistence fragment"
        );
        let feature_refs = windows["wix"]["featureRefs"]
            .as_array()
            .expect("wix feature refs");
        assert!(
            feature_refs
                .iter()
                .any(|id| id.as_str() == Some("NsisCoexistenceGuard")),
            "the guard fragment must be linked, not merely compiled"
        );
        let guard = include_str!("../installer/nsis-coexistence.wxs");
        assert!(guard.contains("NSIS_KHEMNORA_VERSION"));
        assert!(guard.contains("NSIS_MACHINE_VERSION"));
        assert!(guard.contains("NSIS_KHEMNORA_UNINSTALLER"));
        assert!(guard.contains("NSIS_MACHINE_UNINSTALLER"));
        assert!(guard.contains("KHE-CONFLICT-001"));
        assert!(guard.contains(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\KHEMNORA"));
        assert!(
            guard.contains("Installed OR NOT ((NSIS_KHEMNORA_VERSION"),
            "the MSI must refuse only when installation evidence exists"
        );

        assert_eq!(
            windows["nsis"]["installerHooks"].as_str(),
            Some("installer/nsis-coexistence.nsh"),
            "the NSIS installer must include the reverse coexistence guard"
        );
        let hooks = include_str!("../installer/nsis-coexistence.nsh");
        assert!(hooks.contains("KHE-CONFLICT-002"));
        assert!(hooks.contains("MUI_CUSTOMFUNCTION_GUIINIT"));
        assert!(hooks.contains("NSIS_HOOK_PREINSTALL"));
        assert!(hooks.contains("SetErrorLevel 1603"));
        assert!(
            !hooks.contains("msiexec") && !hooks.contains("ExecWait"),
            "the guard must never uninstall or migrate the MSI installation"
        );
    }

    #[test]
    fn a_restart_can_only_be_claimed_once() {
        let flag = AtomicBool::new(false);
        assert!(claim_restart(&flag));
        assert!(!claim_restart(&flag));
        assert!(flag.load(Ordering::SeqCst));
    }
}

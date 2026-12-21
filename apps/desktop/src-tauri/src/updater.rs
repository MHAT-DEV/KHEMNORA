//! GitHub release channel for the desktop updater.
//!
//! Version discovery uses the public GitHub Releases API; installation goes
//! through Tauri's signed updater (`latest.json` + minisign signature). The
//! signing public key is embedded in the app configuration; private keys never
//! enter this repository.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::UpdaterExt;

use crate::vault::AppState;

pub const GITHUB_REPO: &str = "MHAT-DEV/KHEMNORA";
const RELEASES_API: &str = "https://api.github.com/repos/MHAT-DEV/KHEMNORA/releases?per_page=50";
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/MHAT-DEV/KHEMNORA/releases/download/";
const USER_AGENT: &str = "KHEMNORA-Updater";
const CHECK_TIMEOUT_SECS: u64 = 15;
const INSTALL_TIMEOUT_SECS: u64 = 600;

/// Shared updater state: one installation and one restart at a time.
#[derive(Default)]
pub struct UpdateState {
    installing: AtomicBool,
    restarting: AtomicBool,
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

/// Result of a manual or automatic update check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current_version: String,
    pub channel: String,
    pub available: Option<ReleaseInfo>,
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

/// Only HTTPS manifests from this repository's release downloads may drive an
/// installation.
pub fn allowed_manifest_url(url: &str) -> bool {
    url.starts_with(RELEASE_DOWNLOAD_PREFIX) && url.ends_with("/latest.json")
}

fn fetch_releases() -> Result<Vec<Value>, String> {
    fetch_releases_from(RELEASES_API)
}

fn fetch_releases_from(url: &str) -> Result<Vec<Value>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(CHECK_TIMEOUT_SECS))
        .build();
    match agent
        .get(url)
        .set("User-Agent", USER_AGENT)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(response) => response
            .into_json::<Vec<Value>>()
            .map_err(|error| format!("GitHub returned an unreadable release list: {error}")),
        Err(ureq::Error::Status(403, _)) => {
            Err("GitHub API rate limit reached. Wait a little and try again.".to_string())
        }
        Err(ureq::Error::Status(404, _)) => {
            Err("The KHEMNORA GitHub repository or releases were not found.".to_string())
        }
        Err(ureq::Error::Status(status, _)) => Err(format!(
            "GitHub returned HTTP {status} for the release list."
        )),
        Err(ureq::Error::Transport(error)) => Err(format!("Cannot reach GitHub: {error}")),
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

#[tauri::command]
pub fn check_update(channel: String) -> Result<UpdateCheck, String> {
    let channel = normalize_channel(&channel);
    let current = current_version()?;
    let releases = fetch_releases()?;
    Ok(UpdateCheck {
        current_version: current.to_string(),
        channel: channel.clone(),
        available: select_release(&releases, &channel, &current),
    })
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    manifest_url: String,
    version: String,
) -> Result<(), String> {
    if !allowed_manifest_url(&manifest_url) {
        return Err(
            "Refusing an update manifest outside the KHEMNORA GitHub release channel.".to_string(),
        );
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

    let url = tauri::Url::parse(&manifest_url)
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
        let session = prepare_rollback(&version)?;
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

    fn stub_server(status: u16, body: &'static str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 2048];
            let _ = stream.read(&mut buffer);
            let reason = if status == 200 { "OK" } else { "Forbidden" };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        format!("http://{address}/releases")
    }

    #[test]
    fn release_fetch_parses_json_and_reports_rate_limits() {
        let url = stub_server(
            200,
            r#"[{"tag_name":"v0.2.0","prerelease":false,"draft":false,"assets":[]}]"#,
        );
        let releases = fetch_releases_from(&url).expect("release list");
        assert_eq!(releases[0]["tag_name"], "v0.2.0");

        let url = stub_server(403, "{}");
        let error = fetch_releases_from(&url).expect_err("rate limit");
        assert!(error.contains("rate limit"), "{error}");

        let url = stub_server(500, "{}");
        let error = fetch_releases_from(&url).expect_err("server error");
        assert!(error.contains("500"), "{error}");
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

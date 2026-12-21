//! CLI discovery, installation and PATH integration.
//!
//! The desktop never assumes the CLI is installed because a portable
//! executable exists in the repository. It reports exactly what it found,
//! where it came from, and whether a *new* PowerShell session would resolve
//! `khem`.
//!
//! PATH changes are additive and reversible: only the managed entry is added
//! or removed, every unrelated entry is preserved byte for byte, and the
//! previous value is copied to a backup file before the first write.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// File name of the CLI executable on this platform.
pub const CLI_FILE_NAME: &str = if cfg!(windows) { "khem.exe" } else { "khem" };
/// Environment variable that overrides CLI discovery.
pub const CLI_PATH_ENV: &str = "KHEMNORA_CLI_PATH";
/// Backup of the user PATH written before the first desktop change.
pub const PATH_BACKUP_FILE: &str = "cli-path-backup.json";
/// Subdirectory of the vault directory that holds the managed CLI.
pub const MANAGED_BIN_DIR: &str = "bin";

/// Where the desktop looks for the CLI and where it may install it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliPaths {
    /// Application data directory (`%APPDATA%\KHEMNORA`).
    pub app_data_dir: PathBuf,
    /// CLI bundled with the MSI, when present.
    pub bundled_cli: Option<PathBuf>,
    /// Process PATH used for discovery.
    pub process_path: String,
    /// Development-only extra directories.
    pub dev_dirs: Vec<PathBuf>,
}

impl CliPaths {
    pub fn new(app_data_dir: PathBuf) -> Self {
        Self {
            app_data_dir,
            bundled_cli: None,
            process_path: std::env::var("PATH").unwrap_or_default(),
            dev_dirs: Vec::new(),
        }
    }

    pub fn managed_dir(&self) -> PathBuf {
        self.app_data_dir.join(MANAGED_BIN_DIR)
    }

    pub fn managed_cli(&self) -> PathBuf {
        self.managed_dir().join(CLI_FILE_NAME)
    }
}

/// One CLI executable candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliCandidate {
    pub path: String,
    /// `override`, `managed`, `bundled`, `path` or `development`.
    pub source: String,
    pub version: Option<String>,
    pub version_error: Option<String>,
}

/// Result of resolving `khem` from a fresh PowerShell environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliVerification {
    pub ok: bool,
    pub command: String,
    pub resolved_path: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
    pub checked_at: String,
}

/// Full CLI integration state shown in the desktop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliStatus {
    pub found: bool,
    pub executable: Option<String>,
    pub source: Option<String>,
    pub version: Option<String>,
    pub version_error: Option<String>,
    pub candidates: Vec<CliCandidate>,
    pub managed_dir: String,
    pub managed_cli: Option<String>,
    pub managed_installed: bool,
    pub managed_dir_in_user_path: bool,
    pub resolved_from_path: Option<String>,
    pub user_path_entries: usize,
    pub duplicate_path_entries: Vec<String>,
    pub user_path_error: Option<String>,
    pub path_backup: Option<PathBackup>,
    pub verification: Option<CliVerification>,
}

/// Backup of the user PATH taken before the first desktop change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathBackup {
    pub previous: String,
    pub applied: String,
    pub created_at: String,
    pub managed_dir: String,
}

/// Read the current user PATH (Windows registry) and machine PATH.
pub fn user_path() -> Result<String, String> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let environment = hkcu
            .open_subkey("Environment")
            .map_err(|error| format!("cannot open HKCU\\Environment: {error}"))?;
        match environment.get_value::<String, _>("Path") {
            Ok(value) => Ok(value),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(error) => Err(format!("cannot read the user PATH: {error}")),
        }
    }
    #[cfg(not(windows))]
    {
        Ok(std::env::var("PATH").unwrap_or_default())
    }
}

fn machine_path() -> String {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_LOCAL_MACHINE;
        use winreg::RegKey;
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        hklm.open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment")
            .and_then(|key| key.get_value::<String, _>("Path"))
            .unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

fn write_user_path(value: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ};
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let environment = hkcu
            .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
            .map_err(|error| format!("cannot open HKCU\\Environment for writing: {error}"))?;
        let kind = environment
            .get_raw_value("Path")
            .map(|value| value.vtype)
            .unwrap_or(REG_EXPAND_SZ);
        let kind = if kind == REG_SZ {
            REG_SZ
        } else {
            REG_EXPAND_SZ
        };
        // Windows string registry values are NUL-terminated UTF-16.
        let mut wide: Vec<u16> = value.encode_utf16().collect();
        wide.push(0);
        let bytes: Vec<u8> = wide.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        environment
            .set_raw_value(
                "Path",
                &winreg::RegValue {
                    bytes: bytes.into(),
                    vtype: kind,
                },
            )
            .map_err(|error| format!("cannot write the user PATH: {error}"))?;
        notify_environment_changed();
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = value;
        Err("PATH integration is only implemented for Windows".to_string())
    }
}

/// Tell running processes that the environment changed so newly opened
/// terminals pick up the PATH without signing out.
#[cfg(windows)]
fn notify_environment_changed() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };
    let area: Vec<u16> = "Environment\0".encode_utf16().collect();
    let mut result = 0usize;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            area.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5_000,
            &mut result,
        );
    }
}

#[cfg(not(windows))]
fn notify_environment_changed() {}

/// Split a PATH value into non-empty entries, in order.
pub fn path_entries(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

fn same_dir(left: &str, right: &Path) -> bool {
    let left = left.trim().trim_matches('"').trim_end_matches(['\\', '/']);
    let right_display = right.to_string_lossy();
    let right = right_display
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/']);
    left.eq_ignore_ascii_case(right)
}

/// Append `dir` unless an equivalent entry already exists.
///
/// Returns the new value and whether it changed. Existing entries, including
/// unrelated duplicates, are preserved exactly.
pub fn add_path_entry(existing: &str, dir: &Path) -> (String, bool) {
    if path_entries(existing)
        .iter()
        .any(|entry| same_dir(entry, dir))
    {
        return (existing.to_string(), false);
    }
    let dir = dir.to_string_lossy();
    if existing.trim().is_empty() {
        (dir.into_owned(), true)
    } else if existing.ends_with(';') {
        (format!("{existing}{dir}"), true)
    } else {
        (format!("{existing};{dir}"), true)
    }
}

/// Remove every entry equivalent to `dir`, preserving every other entry.
pub fn remove_path_entry(existing: &str, dir: &Path) -> (String, bool) {
    let entries: Vec<&str> = existing.split(';').collect();
    let kept: Vec<&str> = entries
        .into_iter()
        .filter(|entry| entry.trim().is_empty() || !same_dir(entry, dir))
        .collect();
    let changed = kept.len() != existing.split(';').count();
    let mut value = kept.join(";");
    // Drop a trailing separator left by removing the last entry.
    while value.ends_with(';') && !value.is_empty() {
        value.pop();
    }
    (value, changed)
}

/// Entries repeated in a PATH value (case-insensitive), for the warning list.
pub fn duplicate_path_entries(value: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut duplicates: Vec<String> = Vec::new();
    for entry in path_entries(value) {
        let key = entry.trim_end_matches(['\\', '/']).to_ascii_lowercase();
        if seen.contains(&key) {
            if !duplicates
                .iter()
                .any(|item| item.eq_ignore_ascii_case(&entry))
            {
                duplicates.push(entry);
            }
        } else {
            seen.push(key);
        }
    }
    duplicates
}

fn executable_in(dir: &Path) -> Option<PathBuf> {
    let candidate = dir.join(CLI_FILE_NAME);
    candidate.is_file().then_some(candidate)
}

/// Run a CLI and read its version, bounded so a hung executable cannot hang
/// the desktop.
pub fn cli_version(executable: &Path) -> Result<String, String> {
    let mut child = Command::new(executable)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", executable.display()))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("`khem --version` did not finish within 5 seconds".to_string());
            }
            Err(error) => return Err(format!("cannot wait for khem: {error}")),
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("cannot read khem output: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "`khem --version` exited with {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(stdout.trim().to_string())
}

fn candidate(path: PathBuf, source: &str) -> CliCandidate {
    let path = displayable_path(path);
    let (version, version_error) = match cli_version(&path) {
        Ok(version) => (Some(version), None),
        Err(error) => (None, Some(error)),
    };
    CliCandidate {
        path: path.to_string_lossy().into_owned(),
        source: source.to_string(),
        version,
        version_error,
    }
}

/// Strip the Windows verbatim prefix for display and for spawning. Long-path
/// support is not required for an executable under the install directory, and
/// `\\?\` is confusing in generated client configuration.
pub fn displayable_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest.to_string());
        }
    }
    path
}

/// Resolve CLI candidates in priority order. The first candidate wins.
pub fn discover(paths: &CliPaths) -> Vec<CliCandidate> {
    let mut candidates: Vec<CliCandidate> = Vec::new();
    let mut push = |path: Option<PathBuf>, source: &str| {
        if let Some(path) = path {
            if !candidates
                .iter()
                .any(|item| item.path.eq_ignore_ascii_case(&path.to_string_lossy()))
            {
                candidates.push(candidate(path, source));
            }
        }
    };

    push(
        std::env::var(CLI_PATH_ENV)
            .ok()
            .map(PathBuf::from)
            .filter(|path| path.is_file()),
        "override",
    );
    push(executable_in(&paths.managed_dir()), "managed");
    push(
        paths.bundled_cli.clone().filter(|path| path.is_file()),
        "bundled",
    );
    for dir in path_entries(&paths.process_path) {
        if let Some(path) = executable_in(Path::new(&dir)) {
            push(Some(path), "path");
            // Only the first PATH match can ever be executed by a shell.
            break;
        }
    }
    for dir in &paths.dev_dirs {
        push(executable_in(dir), "development");
    }
    candidates
}

/// PATH value a new PowerShell session would see.
pub fn fresh_path() -> Result<String, String> {
    let user = user_path()?;
    let machine = machine_path();
    Ok(match (machine.trim().is_empty(), user.trim().is_empty()) {
        (true, true) => String::new(),
        (true, false) => user,
        (false, true) => machine,
        (false, false) => format!("{};{}", machine.trim_end_matches(';'), user),
    })
}

/// Verify `khem` from a newly spawned PowerShell process that uses the
/// registry PATH, not this process's inherited environment.
pub fn verify(_paths: &CliPaths) -> CliVerification {
    let checked_at = khemnora_core::now_rfc3339();
    let command = "khem --version".to_string();
    let fresh = match fresh_path() {
        Ok(path) => path,
        Err(error) => {
            return CliVerification {
                ok: false,
                command,
                resolved_path: None,
                version: None,
                error: Some(error),
                checked_at,
            }
        }
    };
    let script = "$cmd = Get-Command khem -ErrorAction SilentlyContinue; if (-not $cmd) { Write-Error 'khem was not found on PATH'; exit 2 }; Write-Output $cmd.Source; & $cmd.Source --version";
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("PATH", fresh)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let mut lines = stdout
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty());
            let resolved = lines.next().map(str::to_string);
            let version = lines.next().map(str::to_string);
            CliVerification {
                ok: version.is_some(),
                command,
                resolved_path: resolved,
                version,
                error: None,
                checked_at,
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            CliVerification {
                ok: false,
                command,
                resolved_path: None,
                version: None,
                error: Some(if stderr.is_empty() { stdout } else { stderr }),
                checked_at,
            }
        }
        Err(error) => CliVerification {
            ok: false,
            command,
            resolved_path: None,
            version: None,
            error: Some(format!("cannot start PowerShell: {error}")),
            checked_at,
        },
    }
}

fn backup_path(paths: &CliPaths) -> PathBuf {
    paths.app_data_dir.join(PATH_BACKUP_FILE)
}

/// Read the saved pre-change PATH backup, if any.
pub fn read_path_backup(paths: &CliPaths) -> Option<PathBackup> {
    let text = fs::read_to_string(backup_path(paths)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_path_backup(paths: &CliPaths, backup: &PathBackup) -> Result<(), String> {
    fs::create_dir_all(&paths.app_data_dir).map_err(|error| error.to_string())?;
    let text = serde_json::to_string_pretty(backup).map_err(|error| error.to_string())?;
    fs::write(backup_path(paths), text).map_err(|error| error.to_string())
}

/// Compute the status without changing anything.
pub fn status(paths: &CliPaths) -> CliStatus {
    let candidates = discover(paths);
    let best = candidates.first().cloned();
    let user_path = user_path();
    let (user_path_value, user_path_error) = match &user_path {
        Ok(value) => (value.clone(), None),
        Err(error) => (String::new(), Some(error.clone())),
    };
    let managed_dir = paths.managed_dir();
    let managed_dir_in_user_path = path_entries(&user_path_value)
        .iter()
        .any(|entry| same_dir(entry, &managed_dir));
    let resolved_from_path = path_entries(&paths.process_path)
        .iter()
        .find_map(|entry| executable_in(Path::new(entry)))
        .map(|path| path.to_string_lossy().into_owned());

    CliStatus {
        found: best.is_some(),
        executable: best.as_ref().map(|item| item.path.clone()),
        source: best.as_ref().map(|item| item.source.clone()),
        version: best.as_ref().and_then(|item| item.version.clone()),
        version_error: best.as_ref().and_then(|item| item.version_error.clone()),
        candidates,
        managed_dir: managed_dir.to_string_lossy().into_owned(),
        managed_cli: Some(paths.managed_cli().to_string_lossy().into_owned()),
        managed_installed: paths.managed_cli().is_file(),
        managed_dir_in_user_path,
        resolved_from_path,
        user_path_entries: path_entries(&user_path_value).len(),
        duplicate_path_entries: duplicate_path_entries(&user_path_value),
        user_path_error,
        path_backup: read_path_backup(paths),
        verification: None,
    }
}

/// Copy a verified CLI into the managed directory.
pub fn install(paths: &CliPaths, source: Option<&Path>, force: bool) -> Result<CliStatus, String> {
    let source = match source {
        Some(path) => path.to_path_buf(),
        None => discover(paths)
            .into_iter()
            .next()
            .map(|item| PathBuf::from(item.path))
            .ok_or_else(|| {
                "no CLI executable was found to install. Build or download `khem` first, or set \
                 KHEMNORA_CLI_PATH."
                    .to_string()
            })?,
    };
    if !source.is_file() {
        return Err(format!("CLI source does not exist: {}", source.display()));
    }
    if source.file_name().and_then(|name| name.to_str()) != Some(CLI_FILE_NAME) {
        return Err(format!(
            "CLI source must be named {CLI_FILE_NAME}: {}",
            source.display()
        ));
    }
    // Never copy something that cannot answer --version.
    let version = cli_version(&source)?;
    let destination = paths.managed_cli();
    let same_file = source
        .canonicalize()
        .ok()
        .zip(destination.canonicalize().ok())
        .map(|(source, destination)| source == destination)
        .unwrap_or(false);
    if same_file {
        return Ok(status(paths));
    }
    if destination.exists() && !force {
        return Err(format!(
            "{} already exists; confirm replacement to overwrite it",
            destination.display()
        ));
    }
    fs::create_dir_all(paths.managed_dir()).map_err(|error| error.to_string())?;
    fs::copy(&source, &destination).map_err(|error| {
        format!(
            "cannot copy {} to {}: {error}",
            source.display(),
            destination.display()
        )
    })?;
    let installed = cli_version(&destination)?;
    if installed.is_empty() || installed != version {
        return Err(format!(
            "installed CLI reports `{installed}` but the source reported `{version}`"
        ));
    }
    Ok(status(paths))
}

/// Add the managed CLI directory to the user PATH.
pub fn add_to_path(paths: &CliPaths) -> Result<CliStatus, String> {
    let existing = user_path()?;
    let managed = paths.managed_dir();
    let (updated, changed) = add_path_entry(&existing, &managed);
    if changed {
        if read_path_backup(paths).is_none() {
            write_path_backup(
                paths,
                &PathBackup {
                    previous: existing.clone(),
                    applied: updated.clone(),
                    created_at: khemnora_core::now_rfc3339(),
                    managed_dir: managed.to_string_lossy().into_owned(),
                },
            )?;
        }
        write_user_path(&updated)?;
    }
    Ok(status(paths))
}

/// Remove only the managed CLI directory from the user PATH.
pub fn remove_from_path(paths: &CliPaths) -> Result<CliStatus, String> {
    let existing = user_path()?;
    let (updated, changed) = remove_path_entry(&existing, &paths.managed_dir());
    if changed {
        write_user_path(&updated)?;
    }
    Ok(status(paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_preserves_unrelated_entries_and_avoids_duplicates() {
        let dir = Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA\bin");
        let existing = r"C:\Windows;C:\Tools;;C:\Users\me\AppData\Roaming\KHEMNORA\bin\";
        let (value, changed) = add_path_entry(existing, dir);
        assert!(!changed);
        assert_eq!(value, existing);

        let existing = r"C:\Windows;C:\Tools";
        let (value, changed) = add_path_entry(existing, dir);
        assert!(changed);
        assert_eq!(
            value,
            r"C:\Windows;C:\Tools;C:\Users\me\AppData\Roaming\KHEMNORA\bin"
        );
    }

    #[test]
    fn remove_only_touches_the_managed_entry() {
        let dir = Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA\bin");
        let existing = r"C:\Windows;C:\Users\me\AppData\Roaming\KHEMNORA\bin;C:\Tools;C:\Users\me\AppData\Roaming\KHEMNORA\bin\";
        let (value, changed) = remove_path_entry(existing, dir);
        assert!(changed);
        assert_eq!(value, r"C:\Windows;C:\Tools");
    }

    #[test]
    fn duplicates_are_reported_case_insensitively() {
        let duplicates = duplicate_path_entries(r"C:\Tools;c:\tools;C:\Windows;");
        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0], "c:\\tools");
    }

    #[test]
    fn path_ownership_matches_only_the_exact_managed_directory() {
        let dir = Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA\bin");
        let existing = [
            r"C:\Tools\KHEMNORA\bin-other",
            r"C:\KHEMNORA",
            r"C:\Users\me\AppData\Roaming\KHEMNORA\bin-old",
            r"C:\Windows",
        ]
        .join(";");
        let (value, changed) = remove_path_entry(&existing, dir);
        assert!(!changed);
        assert_eq!(value, existing);
    }

    #[test]
    fn path_ownership_ignores_case_quotes_and_trailing_separators() {
        let dir = Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA\bin");
        let existing = r#"C:\Windows;"C:\USERS\ME\AppData\Roaming\khemnora\BIN\";C:\Tools"#;
        let (value, changed) = remove_path_entry(existing, dir);
        assert!(changed);
        assert_eq!(value, r"C:\Windows;C:\Tools");
    }

    #[test]
    fn path_edits_are_idempotent_and_keep_unrelated_entries() {
        let dir = Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA\bin");
        let existing = r"C:\Windows;C:\Tools";
        let (added, changed) = add_path_entry(existing, dir);
        assert!(changed);
        let (again, changed) = add_path_entry(&added, dir);
        assert!(!changed);
        assert_eq!(again, added);
        let (removed, changed) = remove_path_entry(&again, dir);
        assert!(changed);
        assert_eq!(removed, existing);
        let (final_value, changed) = remove_path_entry(&removed, dir);
        assert!(!changed);
        assert_eq!(final_value, removed);
    }

    #[test]
    fn remove_preserves_empty_and_duplicate_unrelated_entries() {
        let dir = Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA\bin");
        let existing = r"C:\Windows;;C:\Tools;C:\Tools";
        let with_managed = format!("{existing};{}", dir.display());
        let (value, changed) = remove_path_entry(&with_managed, dir);
        assert!(changed);
        assert_eq!(value, existing);
    }

    #[test]
    fn path_backup_round_trips_the_ownership_record() {
        let temp = tempfile::tempdir().unwrap();
        let paths = CliPaths::new(temp.path().to_path_buf());
        assert!(read_path_backup(&paths).is_none());
        let backup = PathBackup {
            previous: r"C:\Windows".to_string(),
            applied: r"C:\Windows;C:\Users\me\AppData\Roaming\KHEMNORA\bin".to_string(),
            created_at: "2026-12-21T00:00:00Z".to_string(),
            managed_dir: r"C:\Users\me\AppData\Roaming\KHEMNORA\bin".to_string(),
        };
        write_path_backup(&paths, &backup).unwrap();
        assert_eq!(read_path_backup(&paths), Some(backup));
    }

    #[test]
    fn discovery_never_executes_a_missing_file() {
        let temp = tempfile::tempdir().unwrap();
        let mut paths = CliPaths::new(temp.path().to_path_buf());
        paths.process_path = temp.path().join("missing").to_string_lossy().into_owned();
        assert!(discover(&paths).is_empty());
    }

    #[test]
    fn verbatim_prefixes_are_removed_for_display() {
        assert_eq!(
            displayable_path(PathBuf::from(r"\\?\C:\Program Files\KHEMNORA\khem.exe")),
            PathBuf::from(r"C:\Program Files\KHEMNORA\khem.exe")
        );
        assert_eq!(
            displayable_path(PathBuf::from(r"\\?\UNC\server\share\khem.exe")),
            PathBuf::from(r"\\server\share\khem.exe")
        );
    }
}

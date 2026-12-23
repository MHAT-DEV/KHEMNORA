//! Verified snapshots of the installation directory.
//!
//! A snapshot is taken before the installer runs and restored only after the
//! new version fails its health check. Every file is hashed; a snapshot that
//! does not match its manifest is never restored. Restore is staged and then
//! swapped by directory rename, so a failure cannot leave a half-written
//! application.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{io_error, Result, SupervisorError};
use crate::layout::{is_reparse, is_within, now_unix, Layout};
use crate::state::write_json_atomic;

pub const SNAPSHOT_SCHEMA: u32 = 1;
const MAX_FILES: usize = 20_000;
const MAX_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Windows keeps a file locked for a short time after the owning process
/// exits. The directory swap retries instead of failing on that transient
/// sharing violation.
const RENAME_TIMEOUT: Duration = Duration::from_secs(30);
const RENAME_POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub schema: u32,
    pub version: String,
    pub created_at: u64,
    pub files: Vec<SnapshotFile>,
    /// Files that are links/reparse points and were deliberately not captured.
    #[serde(default)]
    pub skipped_reparse_points: Vec<String>,
}

impl SnapshotManifest {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }
}

/// Copy the whole installation into `snapshot_dir` and write a hashed manifest.
pub fn create_snapshot(
    layout: &Layout,
    snapshot_dir: &Path,
    manifest_path: &Path,
    version: &str,
) -> Result<SnapshotManifest> {
    layout.require_installed()?;
    if snapshot_dir.exists() {
        return Err(SupervisorError::Snapshot(format!(
            "snapshot directory already exists: {}",
            snapshot_dir.display()
        )));
    }
    std::fs::create_dir_all(snapshot_dir).map_err(|error| io_error(snapshot_dir, error))?;

    let mut sources = Vec::new();
    let mut skipped = Vec::new();
    collect(
        layout.install_dir(),
        layout.install_dir(),
        &mut sources,
        &mut skipped,
    )?;
    if sources.is_empty() {
        return Err(SupervisorError::Snapshot(
            "installation directory is empty".into(),
        ));
    }
    if sources.len() > MAX_FILES {
        return Err(SupervisorError::Snapshot(format!(
            "installation has too many files ({})",
            sources.len()
        )));
    }

    let mut files = Vec::new();
    for source in sources {
        let relative = source
            .strip_prefix(layout.install_dir())
            .map_err(|_| SupervisorError::Snapshot("file escaped the installation".into()))?;
        let relative_text = relative
            .to_str()
            .ok_or_else(|| {
                SupervisorError::Snapshot(format!(
                    "non-UTF-8 installation path: {}",
                    relative.display()
                ))
            })?
            .to_string();
        validate_relative(&relative_text)?;
        let destination = snapshot_dir.join(relative);
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        }
        std::fs::copy(&source, &destination).map_err(|error| io_error(&source, error))?;
        let source_meta = std::fs::metadata(&source).map_err(|error| io_error(&source, error))?;
        let (size, sha256) = hash_file(&destination)?;
        if size != source_meta.len() {
            return Err(SupervisorError::Snapshot(format!(
                "{} changed while the snapshot was taken",
                source.display()
            )));
        }
        files.push(SnapshotFile {
            path: relative_text,
            size,
            sha256,
        });
    }

    let manifest = SnapshotManifest {
        schema: SNAPSHOT_SCHEMA,
        version: version.to_string(),
        created_at: now_unix(),
        files,
        skipped_reparse_points: skipped,
    };
    manifest.validate_structure()?;
    write_json_atomic(manifest_path, &manifest)?;
    Ok(manifest)
}

pub fn load_manifest(path: &Path) -> Result<SnapshotManifest> {
    let manifest: SnapshotManifest = crate::state::read_json_limited(path, 16 * 1024 * 1024)?;
    manifest.validate_structure()?;
    Ok(manifest)
}

impl SnapshotManifest {
    pub fn validate_structure(&self) -> Result<()> {
        if self.schema != SNAPSHOT_SCHEMA {
            return Err(SupervisorError::Snapshot(format!(
                "unsupported snapshot schema {}",
                self.schema
            )));
        }
        semver::Version::parse(&self.version)
            .map_err(|error| SupervisorError::Snapshot(format!("bad snapshot version: {error}")))?;
        if self.files.is_empty() {
            return Err(SupervisorError::Snapshot("snapshot has no files".into()));
        }
        if self.files.len() > MAX_FILES {
            return Err(SupervisorError::Snapshot(
                "snapshot has too many files".into(),
            ));
        }
        let mut seen = HashSet::new();
        let mut total = 0u64;
        for file in &self.files {
            validate_relative(&file.path)?;
            if !seen.insert(&file.path) {
                return Err(SupervisorError::Snapshot(format!(
                    "duplicate snapshot entry: {}",
                    file.path
                )));
            }
            if file.sha256.len() != 64 || !file.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(SupervisorError::Snapshot(format!(
                    "invalid hash for {}",
                    file.path
                )));
            }
            total = total.saturating_add(file.size);
        }
        if total > MAX_TOTAL_BYTES {
            return Err(SupervisorError::Snapshot(
                "snapshot exceeds the maximum size".into(),
            ));
        }
        Ok(())
    }
}

/// Check every manifest entry against the snapshot directory.
pub fn verify_snapshot(snapshot_dir: &Path, manifest: &SnapshotManifest) -> Result<()> {
    manifest.validate_structure()?;
    crate::layout::reject_reparse_ancestors(snapshot_dir)?;
    for file in &manifest.files {
        let path = resolved_entry(snapshot_dir, &file.path)?;
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| {
            SupervisorError::Snapshot(format!("missing snapshot file {}: {error}", file.path))
        })?;
        if !metadata.is_file() || is_reparse(&metadata) {
            return Err(SupervisorError::Snapshot(format!(
                "snapshot entry is not a regular file: {}",
                file.path
            )));
        }
        if metadata.len() != file.size {
            return Err(SupervisorError::Snapshot(format!(
                "size mismatch for {}",
                file.path
            )));
        }
        let (size, hash) = hash_file(&path)?;
        if size != file.size || !hash.eq_ignore_ascii_case(&file.sha256) {
            return Err(SupervisorError::Snapshot(format!(
                "hash mismatch for {}",
                file.path
            )));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct RestoreReport {
    pub restored_files: usize,
    /// The broken installation, kept for diagnostics.
    pub failed_dir: Option<PathBuf>,
}

/// Restore a verified snapshot over the installation.
///
/// The caller must have stopped every process running from the installation.
pub fn restore_snapshot(
    layout: &Layout,
    snapshot_dir: &Path,
    manifest: &SnapshotManifest,
    transaction: &str,
) -> Result<RestoreReport> {
    verify_snapshot(snapshot_dir, manifest)?;
    let install = layout.install_dir();
    let parent = install
        .parent()
        .ok_or_else(|| SupervisorError::Path(format!("{} has no parent", install.display())))?;
    let name = install
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| SupervisorError::Path("invalid installation name".into()))?;

    let staging = parent.join(format!(".{name}.khemnora-restore-{transaction}"));
    let failed = parent.join(format!("{name}.khemnora-failed-{transaction}"));

    // A previous rollback may have been interrupted. Its staging copy is
    // ours and can be rebuilt; the failed-version tree is evidence and may be
    // the only copy of the broken installation, so it is preserved.
    if staging.exists() {
        reject_unsafe_recovery_dir(&staging, parent)?;
        std::fs::remove_dir_all(&staging).map_err(|error| io_error(&staging, error))?;
    }
    if failed.exists() {
        reject_unsafe_recovery_dir(&failed, parent)?;
        if !install.exists() {
            // Interrupted between moving the installation aside and
            // activating the restore: put the installation back first.
            rename_with_retry(&failed, install).map_err(|error| {
                SupervisorError::Rollback(format!(
                    "cannot recover the interrupted rollback ({} -> {}): {error}",
                    failed.display(),
                    install.display()
                ))
            })?;
        } else if verify_restored(install, manifest).is_ok() {
            // The swap already completed before the interruption. Keep the
            // broken tree as evidence and report the restore as done.
            return Ok(RestoreReport {
                restored_files: manifest.files.len(),
                failed_dir: Some(failed),
            });
        } else {
            // Both trees exist and the installation is not the restored one.
            // Keep the old failed tree under a unique name instead of
            // deleting the only copy of it.
            let evidence = unique_sibling(&failed, "evidence");
            rename_with_retry(&failed, &evidence).map_err(|error| {
                SupervisorError::Rollback(format!(
                    "cannot set aside the previous failed tree {}: {error}",
                    failed.display()
                ))
            })?;
        }
    }

    std::fs::create_dir_all(&staging).map_err(|error| io_error(&staging, error))?;

    let prepare = (|| -> Result<()> {
        for file in &manifest.files {
            let source = resolved_entry(snapshot_dir, &file.path)?;
            let destination = staging.join(Path::new(&file.path));
            if let Some(dir) = destination.parent() {
                std::fs::create_dir_all(dir).map_err(|error| io_error(dir, error))?;
            }
            std::fs::copy(&source, &destination).map_err(|error| io_error(&source, error))?;
            let (size, hash) = hash_file(&destination)?;
            if size != file.size || !hash.eq_ignore_ascii_case(&file.sha256) {
                return Err(SupervisorError::Rollback(format!(
                    "staged copy of {} did not verify",
                    file.path
                )));
            }
        }
        Ok(())
    })();
    if let Err(error) = prepare {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }

    let install_existed = install.exists();
    if install_existed {
        if let Err(error) = rename_with_retry(install, &failed) {
            let lockers = lockers_for(install, manifest);
            let _ = std::fs::remove_dir_all(&staging);
            return Err(SupervisorError::Rollback(format!(
                "cannot move the current installation aside ({}): {error}{lockers}. \
                 Close the listed processes or reboot; the snapshot is preserved.",
                install.display()
            )));
        }
    }
    if let Err(error) = rename_with_retry(&staging, install) {
        if install_existed {
            let _ = rename_with_retry(&failed, install);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(SupervisorError::Rollback(format!(
            "cannot activate the restored installation: {error}"
        )));
    }

    // Prove the restored tree before declaring success. On failure, put the
    // broken tree back rather than leaving an unknown mix.
    if let Err(error) = verify_restored(install, manifest) {
        let broken = unique_sibling(install, "unverified");
        let _ = rename_with_retry(install, &broken);
        if install_existed {
            let _ = rename_with_retry(&failed, install);
        }
        return Err(error);
    }

    Ok(RestoreReport {
        restored_files: manifest.files.len(),
        failed_dir: install_existed.then_some(failed),
    })
}

/// Retry a directory rename while Windows still holds a transient handle on
/// a file that just lost its owner. Anything else fails immediately.
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + RENAME_TIMEOUT;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if is_transient_lock(&error) && Instant::now() < deadline => {
                std::thread::sleep(RENAME_POLL);
            }
            Err(error) => return Err(error),
        }
    }
}

fn is_transient_lock(error: &std::io::Error) -> bool {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
    matches!(error.raw_os_error(), Some(5) | Some(32) | Some(33))
}

/// Name the processes that hold the installation open, for the operator.
fn lockers_for(install: &Path, manifest: &SnapshotManifest) -> String {
    let files: Vec<PathBuf> = manifest
        .files
        .iter()
        .map(|file| install.join(Path::new(&file.path)))
        .filter(|path| path.exists())
        .collect();
    let locked = crate::process::locking_processes(&files);
    if locked.is_empty() {
        return String::new();
    }
    let names = locked
        .iter()
        .map(|(pid, name)| format!("{name} (pid {pid})"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(" Locking processes: {names}.")
}

fn reject_unsafe_recovery_dir(path: &Path, parent: &Path) -> Result<()> {
    if !is_within(path, parent) || path == parent {
        return Err(SupervisorError::Rollback(format!(
            "recovery directory escapes the installation parent: {}",
            path.display()
        )));
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|error| io_error(path, error))?;
    if is_reparse(&metadata) || !metadata.is_dir() {
        return Err(SupervisorError::Rollback(format!(
            "refusing to touch a non-directory or linked recovery path: {}",
            path.display()
        )));
    }
    Ok(())
}

fn unique_sibling(path: &Path, label: &str) -> PathBuf {
    let stamp = now_unix();
    for index in 0..1000 {
        let candidate = PathBuf::from(format!("{}-{label}-{stamp}-{index}", path.display()));
        if !candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(format!("{}-{label}-{stamp}-overflow", path.display()))
}

fn verify_restored(install: &Path, manifest: &SnapshotManifest) -> Result<()> {
    for file in &manifest.files {
        let path = resolved_entry(install, &file.path)?;
        let (size, hash) = hash_file(&path).map_err(|_| {
            SupervisorError::Rollback(format!("restored file is missing: {}", file.path))
        })?;
        if size != file.size || !hash.eq_ignore_ascii_case(&file.sha256) {
            return Err(SupervisorError::Rollback(format!(
                "restored file did not verify: {}",
                file.path
            )));
        }
    }
    Ok(())
}

fn collect(
    base: &Path,
    dir: &Path,
    files: &mut Vec<PathBuf>,
    skipped: &mut Vec<String>,
) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|error| io_error(dir, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error(dir, error))?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| io_error(&path, error))?;
        let relative = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        if is_reparse(&metadata) {
            skipped.push(relative);
            continue;
        }
        if metadata.is_dir() {
            collect(base, &path, files, skipped)?;
        } else if metadata.is_file() {
            files.push(path);
        } else {
            skipped.push(relative);
        }
    }
    Ok(())
}

pub(crate) fn hash_file(path: &Path) -> Result<(u64, String)> {
    let mut file = std::fs::File::open(path).map_err(|error| io_error(path, error))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| io_error(path, error))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok((size, hex::encode(hasher.finalize())))
}

fn validate_relative(path: &str) -> Result<()> {
    if path.is_empty() || path.contains('\0') {
        return Err(SupervisorError::Snapshot("empty snapshot path".into()));
    }
    // A snapshot written on Windows can contain `\`. On Unix that is an
    // ordinary character, so reject it explicitly instead of treating
    // `C:\Windows\...` or `..\..\x` as a single safe component.
    #[cfg(not(windows))]
    if path.contains('\\') {
        return Err(SupervisorError::Snapshot(format!(
            "snapshot path uses Windows separators: {path}"
        )));
    }
    let parsed = Path::new(path);
    if parsed.is_absolute()
        || parsed.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(SupervisorError::Snapshot(format!(
            "snapshot path escapes its directory: {path}"
        )));
    }
    Ok(())
}

fn resolved_entry(base: &Path, relative: &str) -> Result<PathBuf> {
    validate_relative(relative)?;
    let path = base.join(Path::new(relative));
    if !is_within(&path, base) {
        return Err(SupervisorError::Snapshot(format!(
            "snapshot entry escapes its directory: {relative}"
        )));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::RecoveryRoot;
    use tempfile::TempDir;

    fn layout() -> (TempDir, Layout) {
        let temp = TempDir::new().unwrap();
        let install = temp.path().join("install");
        std::fs::create_dir_all(install.join("resources")).unwrap();
        std::fs::write(install.join("KHEMNORA.exe"), b"known good exe").unwrap();
        std::fs::write(
            install.join("resources").join("data.txt"),
            b"known good data",
        )
        .unwrap();
        let root = RecoveryRoot::at(temp.path().join("recovery")).unwrap();
        let layout = Layout::new(root, &install).unwrap();
        (temp, layout)
    }

    #[test]
    fn snapshot_restores_the_previous_installation() {
        let (_temp, layout) = layout();
        let tx = "tx-0123456789abcdef";
        let snapshot = layout.root().transaction_dir(tx).join("snapshot");
        let manifest_path = layout.root().transaction_dir(tx).join("snapshot.json");
        let manifest = create_snapshot(&layout, &snapshot, &manifest_path, "0.1.0").unwrap();
        assert_eq!(manifest.files.len(), 2);
        verify_snapshot(&snapshot, &manifest).unwrap();

        // The installer replaces and adds files.
        std::fs::write(layout.install_dir().join("KHEMNORA.exe"), b"broken new exe").unwrap();
        std::fs::remove_file(layout.install_dir().join("resources").join("data.txt")).unwrap();
        std::fs::write(layout.install_dir().join("new-file.txt"), b"new").unwrap();

        let report = restore_snapshot(&layout, &snapshot, &manifest, tx).unwrap();
        assert_eq!(report.restored_files, 2);
        assert_eq!(
            std::fs::read(layout.install_dir().join("KHEMNORA.exe")).unwrap(),
            b"known good exe"
        );
        assert_eq!(
            std::fs::read(layout.install_dir().join("resources").join("data.txt")).unwrap(),
            b"known good data"
        );
        assert!(!layout.install_dir().join("new-file.txt").exists());
        let failed = report.failed_dir.unwrap();
        assert_eq!(
            std::fs::read(failed.join("KHEMNORA.exe")).unwrap(),
            b"broken new exe"
        );
    }

    #[test]
    fn snapshot_restores_after_the_install_directory_disappears() {
        let (_temp, layout) = layout();
        let tx = "tx-0123456789abcdef";
        let snapshot = layout.root().transaction_dir(tx).join("snapshot");
        let manifest_path = layout.root().transaction_dir(tx).join("snapshot.json");
        let manifest = create_snapshot(&layout, &snapshot, &manifest_path, "0.1.0").unwrap();
        std::fs::remove_dir_all(layout.install_dir()).unwrap();
        let report = restore_snapshot(&layout, &snapshot, &manifest, tx).unwrap();
        assert!(report.failed_dir.is_none());
        assert!(layout.install_dir().join("KHEMNORA.exe").is_file());
    }

    #[test]
    fn tampered_snapshot_is_never_restored() {
        let (_temp, layout) = layout();
        let tx = "tx-0123456789abcdef";
        let snapshot = layout.root().transaction_dir(tx).join("snapshot");
        let manifest_path = layout.root().transaction_dir(tx).join("snapshot.json");
        let manifest = create_snapshot(&layout, &snapshot, &manifest_path, "0.1.0").unwrap();
        std::fs::write(snapshot.join("KHEMNORA.exe"), b"tampered").unwrap();
        assert!(verify_snapshot(&snapshot, &manifest).is_err());
        assert!(restore_snapshot(&layout, &snapshot, &manifest, tx).is_err());
        assert_eq!(
            std::fs::read(layout.install_dir().join("KHEMNORA.exe")).unwrap(),
            b"known good exe"
        );
    }

    #[test]
    fn manifest_paths_cannot_escape() {
        let mut manifest = SnapshotManifest {
            schema: SNAPSHOT_SCHEMA,
            version: "0.1.0".into(),
            created_at: 0,
            files: vec![SnapshotFile {
                path: "../outside.txt".into(),
                size: 1,
                sha256: "a".repeat(64),
            }],
            skipped_reparse_points: Vec::new(),
        };
        assert!(manifest.validate_structure().is_err());
        manifest.files[0].path = r"C:\Windows\System32\evil.dll".into();
        assert!(manifest.validate_structure().is_err());
        manifest.files[0].path = "ok.txt".into();
        manifest.validate_structure().unwrap();
    }

    #[test]
    fn an_interrupted_rollback_is_recovered_idempotently() {
        let (_temp, layout) = layout();
        let tx = "tx-0123456789abcdef";
        let snapshot = layout.root().transaction_dir(tx).join("snapshot");
        let manifest_path = layout.root().transaction_dir(tx).join("snapshot.json");
        let manifest = create_snapshot(&layout, &snapshot, &manifest_path, "0.1.0").unwrap();

        // Interrupted after moving the target installation aside.
        std::fs::write(layout.install_dir().join("KHEMNORA.exe"), b"broken new exe").unwrap();
        let parent = layout.install_dir().parent().unwrap();
        let failed = parent.join("install.khemnora-failed-tx-0123456789abcdef");
        std::fs::rename(layout.install_dir(), &failed).unwrap();
        let staging = parent.join(".install.khemnora-restore-tx-0123456789abcdef");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("leftover"), b"partial").unwrap();

        let report = restore_snapshot(&layout, &snapshot, &manifest, tx).unwrap();
        assert_eq!(report.restored_files, 2);
        assert_eq!(
            std::fs::read(layout.install_dir().join("KHEMNORA.exe")).unwrap(),
            b"known good exe"
        );

        // A second run after the swap must not delete the evidence tree or
        // fail on its leftovers.
        let report = restore_snapshot(&layout, &snapshot, &manifest, tx).unwrap();
        assert!(report.failed_dir.is_some());
        assert!(report.failed_dir.unwrap().exists());
    }

    #[test]
    fn an_ambiguous_leftover_is_preserved_instead_of_deleted() {
        let (_temp, layout) = layout();
        let tx = "tx-0123456789abcdef";
        let snapshot = layout.root().transaction_dir(tx).join("snapshot");
        let manifest_path = layout.root().transaction_dir(tx).join("snapshot.json");
        let manifest = create_snapshot(&layout, &snapshot, &manifest_path, "0.1.0").unwrap();

        let parent = layout.install_dir().parent().unwrap();
        let failed = parent.join("install.khemnora-failed-tx-0123456789abcdef");
        std::fs::create_dir_all(&failed).unwrap();
        std::fs::write(failed.join("marker"), b"previous failed tree").unwrap();
        std::fs::write(layout.install_dir().join("KHEMNORA.exe"), b"unknown tree").unwrap();

        restore_snapshot(&layout, &snapshot, &manifest, tx).unwrap();
        assert_eq!(
            std::fs::read(layout.install_dir().join("KHEMNORA.exe")).unwrap(),
            b"known good exe"
        );
        let preserved = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .any(|entry| {
                entry.file_name().to_string_lossy().contains("evidence")
                    && entry.path().join("marker").is_file()
            });
        assert!(preserved, "the previous failed tree must be kept");
    }
}

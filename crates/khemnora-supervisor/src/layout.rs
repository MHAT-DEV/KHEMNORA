//! Recovery-area layout and path confinement.
//!
//! Recovery metadata lives outside the installation directory, so an update
//! that replaces the application cannot overwrite the record needed to undo
//! it. It also lives outside the vault (`%APPDATA%\KHEMNORA`): a binary
//! rollback must never be able to touch authoritative user data.

use std::path::{Component, Path, PathBuf};

use crate::error::{io_error, Result, SupervisorError};

/// Optional root override used by tests and portable installations.
pub const RECOVERY_ROOT_ENV: &str = "KHEMNORA_RECOVERY_ROOT";

pub const SUPERVISOR_DIR: &str = "supervisor";
pub const TRANSACTIONS_DIR: &str = "transactions";
pub const LOGS_DIR: &str = "logs";

/// The recovery area, independent from both the application and the vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryRoot {
    path: PathBuf,
}

impl RecoveryRoot {
    pub fn at(path: impl AsRef<Path>) -> Result<Self> {
        let path = absolute(path.as_ref())?;
        reject_reparse_ancestors(&path)?;
        Ok(Self { path })
    }

    /// `%LOCALAPPDATA%\KHEMNORA-Recovery`, or the test/portable override.
    /// Deliberately a sibling of the default NSIS installation
    /// (`%LOCALAPPDATA%\KHEMNORA`), never inside it.
    pub fn for_current_user() -> Result<Self> {
        if let Some(value) = std::env::var_os(RECOVERY_ROOT_ENV) {
            if !value.is_empty() {
                return Self::at(PathBuf::from(value));
            }
        }
        let base = local_app_data()?;
        Self::at(base.join("KHEMNORA-Recovery"))
    }

    /// A supervisor executable is always `<root>\supervisor\<name>`.
    pub fn from_supervisor_exe(exe: &Path) -> Result<Self> {
        let exe = absolute(exe)?;
        let supervisor_dir = exe
            .parent()
            .ok_or_else(|| SupervisorError::Path("supervisor executable has no parent".into()))?;
        if supervisor_dir.file_name().and_then(|name| name.to_str()) != Some(SUPERVISOR_DIR) {
            return Err(SupervisorError::Path(format!(
                "{} is not inside a {SUPERVISOR_DIR} directory",
                exe.display()
            )));
        }
        let root = supervisor_dir.parent().ok_or_else(|| {
            SupervisorError::Path("supervisor directory has no recovery root".into())
        })?;
        Self::at(root)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn state_path(&self) -> PathBuf {
        self.path.join("state.json")
    }

    pub fn history_path(&self) -> PathBuf {
        self.path.join("history.jsonl")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.path.join("supervisor.lock")
    }

    pub fn health_path(&self) -> PathBuf {
        self.path.join("health.json")
    }

    pub fn startup_path(&self) -> PathBuf {
        self.path.join("startup.json")
    }

    pub fn clean_exit_path(&self) -> PathBuf {
        self.path.join("clean-exit.json")
    }

    pub fn cancel_path(&self) -> PathBuf {
        self.path.join("cancel.request")
    }

    /// Ask a waiting supervisor to abandon a transaction that never installed.
    pub fn request_cancel(&self) -> Result<()> {
        self.ensure_dirs()?;
        std::fs::write(self.cancel_path(), b"cancel\n")
            .map_err(|error| io_error(self.cancel_path(), error))
    }

    pub fn cancel_requested(&self) -> bool {
        self.cancel_path().exists()
    }

    pub fn clear_cancel(&self) {
        let _ = std::fs::remove_file(self.cancel_path());
    }

    pub fn supervisor_dir(&self) -> PathBuf {
        self.path.join(SUPERVISOR_DIR)
    }

    pub fn supervisor_exe(&self) -> PathBuf {
        self.supervisor_dir().join(if cfg!(windows) {
            "khemnora-supervisor.exe"
        } else {
            "khemnora-supervisor"
        })
    }

    pub fn transactions_dir(&self) -> PathBuf {
        self.path.join(TRANSACTIONS_DIR)
    }

    pub fn transaction_dir(&self, id: &str) -> PathBuf {
        self.transactions_dir().join(id)
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.path.join(LOGS_DIR)
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.logs_dir().join(format!("supervisor-{id}.log"))
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [
            self.path.clone(),
            self.supervisor_dir(),
            self.transactions_dir(),
            self.logs_dir(),
        ] {
            std::fs::create_dir_all(&dir).map_err(|error| io_error(&dir, error))?;
        }
        Ok(())
    }

    /// Append one line to the supervisor log. Logging never fails a transaction.
    pub fn log(&self, id: &str, message: impl AsRef<str>) {
        use std::io::Write;
        let path = self.log_path(id);
        let _ = std::fs::create_dir_all(self.logs_dir());
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(file, "{} {}", now_unix(), message.as_ref());
        }
    }
}

/// A validated recovery root plus the installation it supervises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: RecoveryRoot,
    install_dir: PathBuf,
}

impl Layout {
    pub fn new(root: RecoveryRoot, install_dir: impl AsRef<Path>) -> Result<Self> {
        let install_dir = absolute(install_dir.as_ref())?;
        reject_reparse_ancestors(&install_dir)?;
        if overlaps(&root.path, &install_dir) {
            return Err(SupervisorError::Path(format!(
                "recovery area {} must be separate from the installation {}",
                root.path.display(),
                install_dir.display()
            )));
        }
        Ok(Self { root, install_dir })
    }

    /// The installation must exist before an update is prepared.
    pub fn require_installed(&self) -> Result<()> {
        if !self.install_dir.is_dir() {
            return Err(SupervisorError::Path(format!(
                "installation directory does not exist: {}",
                self.install_dir.display()
            )));
        }
        Ok(())
    }

    pub fn for_current_user(install_dir: impl AsRef<Path>) -> Result<Self> {
        Self::new(RecoveryRoot::for_current_user()?, install_dir)
    }

    pub fn root(&self) -> &RecoveryRoot {
        &self.root
    }

    pub fn install_dir(&self) -> &Path {
        &self.install_dir
    }

    /// The installed executable this layout belongs to.
    pub fn app_exe(&self, file_name: &str) -> Result<PathBuf> {
        let name = Path::new(file_name);
        if file_name.is_empty()
            || file_name
                .chars()
                .any(|c| matches!(c, '\\' | '/' | ':' | '\0'))
            || name.components().count() != 1
            || matches!(name.components().next(), Some(Component::ParentDir))
        {
            return Err(SupervisorError::Path(format!(
                "invalid application executable name: {file_name}"
            )));
        }
        Ok(self.install_dir.join(name))
    }

    pub fn validate(&self) -> Result<()> {
        if !self.install_dir.is_dir() {
            return Err(SupervisorError::Path(format!(
                "installation directory is missing: {}",
                self.install_dir.display()
            )));
        }
        reject_reparse_ancestors(&self.root.path)?;
        reject_reparse_ancestors(&self.install_dir)?;
        Ok(())
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn absolute(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path).map_err(|error| io_error(path, error))?;
    if absolute
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(SupervisorError::Path(format!(
            "path contains a parent directory component: {}",
            absolute.display()
        )));
    }
    Ok(absolute)
}

/// Component-wise containment with Windows case folding.
pub fn is_within(child: &Path, parent: &Path) -> bool {
    let child: Vec<_> = child.components().collect();
    let parent: Vec<_> = parent.components().collect();
    if child.len() < parent.len() {
        return false;
    }
    child.iter().zip(&parent).all(|(a, b)| component_eq(a, b))
}

fn overlaps(a: &Path, b: &Path) -> bool {
    is_within(a, b) || is_within(b, a)
}

fn component_eq(a: &Component<'_>, b: &Component<'_>) -> bool {
    if cfg!(windows) {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    } else {
        a == b
    }
}

fn local_app_data() -> Result<PathBuf> {
    if cfg!(windows) {
        if let Some(value) = std::env::var_os("LOCALAPPDATA") {
            if !value.is_empty() {
                return Ok(PathBuf::from(value));
            }
        }
        return Err(SupervisorError::Path(
            "LOCALAPPDATA is not set; cannot locate the recovery area".into(),
        ));
    }
    if let Some(value) = std::env::var_os("XDG_DATA_HOME") {
        if !value.is_empty() {
            return Ok(PathBuf::from(value));
        }
    }
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".local").join("share"))
        .ok_or_else(|| {
            SupervisorError::Path("HOME is not set; cannot locate the recovery area".into())
        })
}

/// Reject symlinks and Windows reparse points in every existing ancestor.
/// Recovery paths must not be redirected by a link.
pub fn reject_reparse_ancestors(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        let Ok(metadata) = std::fs::symlink_metadata(ancestor) else {
            continue;
        };
        if is_reparse(&metadata) {
            return Err(SupervisorError::Path(format!(
                "refusing a recovery path through a link or reparse point: {}",
                ancestor.display()
            )));
        }
    }
    Ok(())
}

pub fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn layout_separates_recovery_from_installation() {
        let temp = TempDir::new().unwrap();
        let install = temp.path().join("install");
        std::fs::create_dir(&install).unwrap();
        let root = RecoveryRoot::at(temp.path().join("recovery")).unwrap();
        let layout = Layout::new(root, &install).unwrap();
        assert_eq!(layout.install_dir(), install);
        assert!(layout.root().path().starts_with(temp.path()));

        let inside = RecoveryRoot::at(install.join("recovery")).unwrap();
        assert!(Layout::new(inside, &install).is_err());
    }

    #[test]
    fn default_recovery_is_a_sibling_of_the_nsis_install() {
        // NSIS current-user installs live in %LOCALAPPDATA%\KHEMNORA. The
        // recovery area must never be nested inside that directory, because an
        // update replaces the whole installation.
        let temp = TempDir::new().unwrap();
        let install = temp.path().join("KHEMNORA");
        std::fs::create_dir(&install).unwrap();
        let sibling = RecoveryRoot::at(temp.path().join("KHEMNORA-Recovery")).unwrap();
        assert!(Layout::new(sibling, &install).is_ok());

        let nested = RecoveryRoot::at(install.join("recovery")).unwrap();
        assert!(Layout::new(nested, &install).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn containment_is_component_wise() {
        assert!(is_within(
            Path::new(r"C:\Users\A\AppData\Local\KHEMNORA\recovery\state.json"),
            Path::new(r"c:\users\a\appdata\local\khemnora\recovery")
        ));
        assert!(!is_within(
            Path::new(r"C:\Users\A\AppData\Local\KHEMNORA2\state.json"),
            Path::new(r"C:\Users\A\AppData\Local\KHEMNORA")
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn containment_is_component_wise() {
        assert!(is_within(
            Path::new("/home/a/recovery/state.json"),
            Path::new("/home/a/recovery")
        ));
        assert!(!is_within(
            Path::new("/home/a/recovery2/state.json"),
            Path::new("/home/a/recovery")
        ));
        // A component prefix is not a string prefix.
        assert!(!is_within(
            Path::new("/home/a/recover"),
            Path::new("/home/a/recovery")
        ));
    }

    #[test]
    fn app_executable_must_be_a_file_name() {
        let temp = TempDir::new().unwrap();
        let install = temp.path().join("install");
        std::fs::create_dir(&install).unwrap();
        let layout =
            Layout::new(RecoveryRoot::at(temp.path().join("r")).unwrap(), &install).unwrap();
        assert!(layout.app_exe("KHEMNORA.exe").is_ok());
        assert!(layout.app_exe(r"..\evil.exe").is_err());
        assert!(layout.app_exe(r"C:\evil.exe").is_err());
    }

    #[test]
    fn supervisor_exe_must_live_in_the_supervisor_directory() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("recovery");
        let exe = root.join("supervisor").join("khemnora-supervisor.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"stub").unwrap();
        assert_eq!(
            RecoveryRoot::from_supervisor_exe(&exe).unwrap().path(),
            root
        );
        assert!(
            RecoveryRoot::from_supervisor_exe(&temp.path().join("elsewhere").join("x.exe"))
                .is_err()
        );
    }
}

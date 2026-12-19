//! Durable update-transaction state.
//!
//! The state file is written atomically (temporary file, fsync, rename) and is
//! validated on every read. A partially written or tampered state is rejected
//! instead of being acted on.

use std::io::Write;
use std::path::{Path, PathBuf};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::error::{io_error, Result, SupervisorError};
use crate::layout::{is_within, now_unix, Layout, RecoveryRoot};

pub const STATE_SCHEMA: u32 = 1;
pub const DEFAULT_MAX_ATTEMPTS: u32 = 2;
const MAX_STATE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Snapshot taken and supervisor launched; the installer has not run yet.
    Prepared,
    /// The application exited and the new version is expected to start.
    HealthCheck,
    /// The new version reported health; waiting for a stable run.
    Stabilizing,
    /// The new version is accepted.
    Committed,
    /// Restoring the previous binaries.
    RollingBack,
    /// The previous version was restored.
    RolledBack,
    /// Automatic recovery could not complete; manual action is required.
    Failed,
    /// The update never started and was abandoned.
    Cancelled,
}

impl Phase {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Phase::Committed | Phase::RolledBack | Phase::Failed | Phase::Cancelled
        )
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Phase::Prepared | Phase::HealthCheck | Phase::Stabilizing | Phase::RollingBack
        )
    }

    fn can_transition_to(self, next: Phase) -> bool {
        matches!(
            (self, next),
            (Phase::Prepared, Phase::HealthCheck)
                | (Phase::Prepared, Phase::Cancelled)
                | (Phase::Prepared, Phase::Failed)
                | (Phase::HealthCheck, Phase::Stabilizing)
                | (Phase::HealthCheck, Phase::RollingBack)
                | (Phase::HealthCheck, Phase::Failed)
                | (Phase::Stabilizing, Phase::Committed)
                | (Phase::Stabilizing, Phase::RollingBack)
                | (Phase::RollingBack, Phase::RolledBack)
                | (Phase::RollingBack, Phase::Failed)
                // Manual retry of a failed rollback.
                | (Phase::Failed, Phase::RollingBack)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transaction {
    pub schema: u32,
    pub id: String,
    /// Random value the new application must echo in its health report.
    pub token: String,
    pub phase: Phase,
    pub previous_version: String,
    pub target_version: String,
    pub install_dir: PathBuf,
    pub snapshot_dir: PathBuf,
    pub app_exe: String,
    pub app_pid: Option<u32>,
    pub attempts: u32,
    pub max_attempts: u32,
    pub created_at: u64,
    pub updated_at: u64,
    pub last_error: Option<String>,
}

impl Transaction {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        token: String,
        previous_version: String,
        target_version: String,
        install_dir: PathBuf,
        snapshot_dir: PathBuf,
        app_exe: String,
        app_pid: Option<u32>,
        max_attempts: u32,
    ) -> Self {
        let now = now_unix();
        Self {
            schema: STATE_SCHEMA,
            id,
            token,
            phase: Phase::Prepared,
            previous_version,
            target_version,
            install_dir,
            snapshot_dir,
            app_exe,
            app_pid,
            attempts: 0,
            max_attempts: max_attempts.clamp(1, 5),
            created_at: now,
            updated_at: now,
            last_error: None,
        }
    }

    pub fn transition(&mut self, next: Phase) -> Result<()> {
        if !self.phase.can_transition_to(next) {
            return Err(SupervisorError::State(format!(
                "illegal update phase transition {:?} -> {:?}",
                self.phase, next
            )));
        }
        self.phase = next;
        self.updated_at = now_unix();
        Ok(())
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        self.last_error = Some(message.into());
        self.phase = Phase::Failed;
        self.updated_at = now_unix();
    }

    pub fn validate(&self, layout: &Layout) -> Result<()> {
        if self.schema != STATE_SCHEMA {
            return Err(SupervisorError::State(format!(
                "unsupported transaction schema {}",
                self.schema
            )));
        }
        if self.id.len() < 8
            || self.id.len() > 64
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Err(SupervisorError::State(format!(
                "invalid transaction id: {}",
                self.id
            )));
        }
        if self.token.len() < 32
            || self.token.len() > 128
            || !self.token.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Err(SupervisorError::State(
                "invalid health token in transaction".into(),
            ));
        }
        let previous = Version::parse(&self.previous_version)
            .map_err(|error| SupervisorError::State(format!("bad previous version: {error}")))?;
        let target = Version::parse(&self.target_version)
            .map_err(|error| SupervisorError::State(format!("bad target version: {error}")))?;
        if target <= previous {
            return Err(SupervisorError::State(format!(
                "target version {target} is not newer than {previous}"
            )));
        }
        if !paths_equal(&self.install_dir, layout.install_dir()) {
            return Err(SupervisorError::State(format!(
                "transaction installation {} does not match {}",
                self.install_dir.display(),
                layout.install_dir().display()
            )));
        }
        let transaction_dir = layout.root().transaction_dir(&self.id);
        if !is_within(&self.snapshot_dir, &transaction_dir) || self.snapshot_dir == transaction_dir
        {
            return Err(SupervisorError::State(format!(
                "snapshot {} is outside transaction {}",
                self.snapshot_dir.display(),
                transaction_dir.display()
            )));
        }
        let exe = Path::new(&self.app_exe);
        if exe.components().count() != 1 || self.app_exe == "." || self.app_exe == ".." {
            return Err(SupervisorError::State(format!(
                "invalid application executable: {}",
                self.app_exe
            )));
        }
        if self.max_attempts == 0 || self.max_attempts > 5 || self.attempts > self.max_attempts {
            return Err(SupervisorError::State(
                "invalid rollback attempt counters".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct State {
    pub schema: u32,
    pub active: Option<Transaction>,
    pub last_good_version: Option<String>,
    /// A version whose automatic update failed; refuse repeats until cleared.
    pub blocked_target: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            schema: STATE_SCHEMA,
            active: None,
            last_good_version: None,
            blocked_target: None,
        }
    }
}

impl State {
    pub fn load(root: &RecoveryRoot) -> Result<Self> {
        let path = root.state_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let state: State = read_json_limited(&path, MAX_STATE_BYTES)?;
        state.validate(root)?;
        Ok(state)
    }

    pub fn save(&self, root: &RecoveryRoot) -> Result<()> {
        if self.schema != STATE_SCHEMA {
            return Err(SupervisorError::State(
                "refusing to write an unsupported state schema".into(),
            ));
        }
        self.validate(root)?;
        write_json_atomic(&root.state_path(), self)
    }

    pub fn validate(&self, root: &RecoveryRoot) -> Result<()> {
        if self.schema != STATE_SCHEMA {
            return Err(SupervisorError::State(format!(
                "unsupported state schema {}",
                self.schema
            )));
        }
        for version in [&self.last_good_version, &self.blocked_target]
            .into_iter()
            .flatten()
        {
            Version::parse(version).map_err(|error| {
                SupervisorError::State(format!("bad version {version}: {error}"))
            })?;
        }
        if let Some(active) = &self.active {
            let layout = Layout::new(root.clone(), &active.install_dir)?;
            active.validate(&layout)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryOutcome {
    Committed,
    RolledBack,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub transaction: String,
    pub from_version: String,
    pub target_version: String,
    pub outcome: HistoryOutcome,
    pub attempts: u32,
    pub restored: bool,
    pub relaunched: bool,
    pub error: Option<String>,
    pub finished_at: u64,
}

pub fn append_history(root: &RecoveryRoot, entry: &HistoryEntry) -> Result<()> {
    root.ensure_dirs()?;
    let path = root.history_path();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| io_error(&path, error))?;
    serde_json::to_writer(&mut file, entry)?;
    file.write_all(b"\n")
        .map_err(|error| io_error(&path, error))?;
    file.sync_data().map_err(|error| io_error(&path, error))?;
    Ok(())
}

pub fn read_history(root: &RecoveryRoot) -> Result<Vec<HistoryEntry>> {
    let path = root.history_path();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|error| io_error(&path, error))?;
    let mut entries = Vec::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        entries.push(serde_json::from_str(line)?);
    }
    Ok(entries)
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| SupervisorError::Path(format!("{} has no parent", path.display())))?;
    std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
    let temp = parent.join(format!(
        ".{}.tmp-{}-{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("state"),
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let result = (|| -> Result<()> {
        let mut file = std::fs::File::create(&temp).map_err(|error| io_error(&temp, error))?;
        serde_json::to_writer_pretty(&mut file, value)?;
        file.write_all(b"\n")
            .map_err(|error| io_error(&temp, error))?;
        file.sync_all().map_err(|error| io_error(&temp, error))?;
        drop(file);
        std::fs::rename(&temp, path).map_err(|error| io_error(path, error))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

pub fn read_json_limited<T: for<'de> Deserialize<'de>>(path: &Path, limit: u64) -> Result<T> {
    let metadata = std::fs::metadata(path).map_err(|error| io_error(path, error))?;
    if metadata.len() > limit {
        return Err(SupervisorError::State(format!(
            "{} is unexpectedly large ({} bytes)",
            path.display(),
            metadata.len()
        )));
    }
    let bytes = std::fs::read(path).map_err(|error| io_error(path, error))?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn paths_equal(a: &Path, b: &Path) -> bool {
    is_within(a, b) && is_within(b, a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn layout() -> (TempDir, Layout) {
        let temp = TempDir::new().unwrap();
        let install = temp.path().join("install");
        std::fs::create_dir(&install).unwrap();
        std::fs::write(install.join("KHEMNORA.exe"), b"exe").unwrap();
        let root = RecoveryRoot::at(temp.path().join("recovery")).unwrap();
        let layout = Layout::new(root, &install).unwrap();
        (temp, layout)
    }

    fn transaction(layout: &Layout) -> Transaction {
        let id = "tx-0123456789abcdef".to_string();
        Transaction::new(
            id.clone(),
            "a".repeat(32),
            "0.1.0".into(),
            "0.2.0-beta.1".into(),
            layout.install_dir().to_path_buf(),
            layout.root().transaction_dir(&id).join("snapshot"),
            "KHEMNORA.exe".into(),
            Some(1234),
            DEFAULT_MAX_ATTEMPTS,
        )
    }

    #[test]
    fn phase_transitions_are_monotonic() {
        let (_temp, layout) = layout();
        let mut tx = transaction(&layout);
        tx.transition(Phase::HealthCheck).unwrap();
        tx.transition(Phase::Stabilizing).unwrap();
        tx.transition(Phase::Committed).unwrap();
        assert!(tx.transition(Phase::HealthCheck).is_err());
        assert!(tx.phase.is_terminal());
    }

    #[test]
    fn state_round_trips_and_rejects_path_escape() {
        let (_temp, layout) = layout();
        let tx = transaction(&layout);
        let state = State {
            active: Some(tx.clone()),
            ..State::default()
        };
        state.save(layout.root()).unwrap();
        let loaded = State::load(layout.root()).unwrap();
        assert_eq!(loaded.active.unwrap().id, tx.id);

        let mut evil = tx;
        evil.snapshot_dir = PathBuf::from(r"C:\Windows\System32");
        let state = State {
            active: Some(evil),
            ..State::default()
        };
        // Bypass `save` validation to simulate a tampered state file.
        write_json_atomic(&layout.root().state_path(), &state).unwrap();
        assert!(State::load(layout.root()).is_err());
    }

    #[test]
    fn corrupted_state_is_rejected() {
        let (_temp, layout) = layout();
        layout.root().ensure_dirs().unwrap();
        std::fs::write(layout.root().state_path(), b"{ not json").unwrap();
        assert!(State::load(layout.root()).is_err());

        std::fs::write(
            layout.root().state_path(),
            serde_json::to_vec(&serde_json::json!({"schema": 99})).unwrap(),
        )
        .unwrap();
        assert!(State::load(layout.root()).is_err());
    }

    #[test]
    fn version_downgrades_are_rejected() {
        let (_temp, layout) = layout();
        let mut tx = transaction(&layout);
        tx.target_version = "0.0.9".into();
        assert!(tx.validate(&layout).is_err());
    }

    #[test]
    fn history_is_append_only_and_readable() {
        let (_temp, layout) = layout();
        let entry = HistoryEntry {
            transaction: "tx-0123456789abcdef".into(),
            from_version: "0.1.0".into(),
            target_version: "0.2.0".into(),
            outcome: HistoryOutcome::RolledBack,
            attempts: 1,
            restored: true,
            relaunched: false,
            error: Some("startup failed".into()),
            finished_at: 7,
        };
        append_history(layout.root(), &entry).unwrap();
        append_history(layout.root(), &entry).unwrap();
        let entries = read_history(layout.root()).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].outcome, HistoryOutcome::RolledBack);
        assert_eq!(entries[0].attempts, 1);
    }
}

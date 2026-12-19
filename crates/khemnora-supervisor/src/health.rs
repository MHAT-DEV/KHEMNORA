//! Health and startup reports exchanged between the application and the
//! independent supervisor.
//!
//! The report is not a security credential: it lives in the user's own profile
//! and the supervisor only trusts reports whose process image is the supervised
//! executable. It is validated for shape, transaction identity, version and
//! process identity so a stale or unrelated report cannot commit an update.

use serde::{Deserialize, Serialize};

use crate::error::{Result, SupervisorError};
use crate::layout::{now_unix, RecoveryRoot};
use crate::state::{read_json_limited, write_json_atomic, State};

pub const REPORT_SCHEMA: u32 = 1;
const MAX_REPORT_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthReport {
    pub schema: u32,
    pub transaction: String,
    pub token: String,
    pub version: String,
    pub pid: u32,
    pub vault_open: bool,
    pub recorded_at: u64,
}

impl HealthReport {
    pub fn new(transaction: &str, token: &str, version: &str, pid: u32, vault_open: bool) -> Self {
        Self {
            schema: REPORT_SCHEMA,
            transaction: transaction.to_string(),
            token: token.to_string(),
            version: version.to_string(),
            pid,
            vault_open,
            recorded_at: now_unix(),
        }
    }

    /// Structural and transaction checks; process identity is checked by the
    /// supervisor separately.
    pub fn validate(&self, transaction: &crate::state::Transaction) -> Result<()> {
        if self.schema != REPORT_SCHEMA {
            return Err(SupervisorError::State(format!(
                "unsupported health report schema {}",
                self.schema
            )));
        }
        if self.transaction != transaction.id {
            return Err(SupervisorError::State(
                "health report belongs to another transaction".into(),
            ));
        }
        if self.token != transaction.token {
            return Err(SupervisorError::State(
                "health report token does not match the transaction".into(),
            ));
        }
        if self.version != transaction.target_version {
            return Err(SupervisorError::State(format!(
                "health report version {} does not match target {}",
                self.version, transaction.target_version
            )));
        }
        if self.pid == 0 {
            return Err(SupervisorError::State(
                "health report has no process id".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupReport {
    pub schema: u32,
    pub version: String,
    pub pid: u32,
    pub vault_open: bool,
    pub recorded_at: u64,
}

/// Written by the application on a normal event-loop exit. A process that
/// crashes or is killed leaves no report, which is how the supervisor tells a
/// deliberate quit from a failed startup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitReport {
    pub schema: u32,
    pub version: String,
    pub pid: u32,
    pub recorded_at: u64,
}

/// Called during application startup. It always records which version started
/// (so a rollback can be verified) and, when an update is pending for exactly
/// this version, publishes the health report the supervisor waits for.
pub fn record_startup(root: &RecoveryRoot, version: &str, vault_open: bool) -> Result<()> {
    let pid = std::process::id();
    let startup = StartupReport {
        schema: REPORT_SCHEMA,
        version: version.to_string(),
        pid,
        vault_open,
        recorded_at: now_unix(),
    };
    write_json_atomic(&root.startup_path(), &startup)?;

    let state = State::load(root)?;
    let Some(transaction) = state.active else {
        return Ok(());
    };
    if !transaction.phase.is_active() || transaction.target_version != version {
        return Ok(());
    }
    let health = HealthReport::new(
        &transaction.id,
        &transaction.token,
        version,
        pid,
        vault_open,
    );
    write_json_atomic(&root.health_path(), &health)
}

pub fn read_health(root: &RecoveryRoot) -> Result<Option<HealthReport>> {
    let path = root.health_path();
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(read_json_limited(&path, MAX_REPORT_BYTES)?))
}

pub fn read_startup(root: &RecoveryRoot) -> Result<Option<StartupReport>> {
    let path = root.startup_path();
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(read_json_limited(&path, MAX_REPORT_BYTES)?))
}

/// Record a deliberate application exit. Never fails the exit path.
pub fn record_clean_exit(root: &RecoveryRoot, version: &str) -> Result<()> {
    let report = ExitReport {
        schema: REPORT_SCHEMA,
        version: version.to_string(),
        pid: std::process::id(),
        recorded_at: now_unix(),
    };
    write_json_atomic(&root.clean_exit_path(), &report)
}

pub fn read_clean_exit(root: &RecoveryRoot) -> Result<Option<ExitReport>> {
    let path = root.clean_exit_path();
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(read_json_limited(&path, MAX_REPORT_BYTES)?))
}

pub fn clear_clean_exit(root: &RecoveryRoot) {
    let _ = std::fs::remove_file(root.clean_exit_path());
}

pub fn clear_health(root: &RecoveryRoot) {
    let _ = std::fs::remove_file(root.health_path());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Transaction, DEFAULT_MAX_ATTEMPTS};
    use tempfile::TempDir;

    fn root() -> (TempDir, RecoveryRoot) {
        let temp = TempDir::new().unwrap();
        let root = RecoveryRoot::at(temp.path().join("recovery")).unwrap();
        root.ensure_dirs().unwrap();
        (temp, root)
    }

    fn transaction(root: &RecoveryRoot) -> Transaction {
        let id = "tx-0123456789abcdef";
        Transaction::new(
            id.into(),
            "b".repeat(32),
            "0.1.0".into(),
            "0.2.0".into(),
            root.path()
                .parent()
                .expect("recovery root has a parent")
                .join("install"),
            root.transaction_dir(id).join("snapshot"),
            "KHEMNORA.exe".into(),
            None,
            DEFAULT_MAX_ATTEMPTS,
        )
    }

    #[test]
    fn health_is_only_written_for_the_pending_target() {
        let (_temp, root) = root();
        record_startup(&root, "0.1.0", true).unwrap();
        assert!(read_health(&root).unwrap().is_none());

        let tx = transaction(&root);
        let state = State {
            active: Some(tx.clone()),
            ..State::default()
        };
        state.save(&root).unwrap();
        record_startup(&root, "0.1.0", true).unwrap();
        assert!(read_health(&root).unwrap().is_none());

        record_startup(&root, "0.2.0", true).unwrap();
        let health = read_health(&root).unwrap().unwrap();
        health.validate(&tx).unwrap();
        assert!(health.vault_open);
        assert_eq!(health.pid, std::process::id());
        assert_eq!(read_startup(&root).unwrap().unwrap().version, "0.2.0");
    }

    #[test]
    fn a_report_for_another_transaction_is_rejected() {
        let (_temp, root) = root();
        let tx = transaction(&root);
        let mut health = HealthReport::new(&tx.id, &tx.token, &tx.target_version, 42, true);
        health.validate(&tx).unwrap();
        health.token = "c".repeat(32);
        assert!(health.validate(&tx).is_err());
        health.token = tx.token.clone();
        health.version = "9.9.9".into();
        assert!(health.validate(&tx).is_err());
    }
}

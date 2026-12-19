//! Preparing an update transaction from inside the running application.
//!
//! The application takes the snapshot and starts the independent supervisor
//! *before* handing the signed package to the installer. The supervisor
//! outlives the application process.

use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;
use uuid::Uuid;

use crate::error::{io_error, Result, SupervisorError};
use crate::layout::Layout;
use crate::lock::TransactionLock;
use crate::process;
use crate::registry;
use crate::snapshot::{create_snapshot, hash_file};
use crate::state::{
    append_history, HistoryEntry, HistoryOutcome, Phase, State, Transaction, DEFAULT_MAX_ATTEMPTS,
};

pub struct UpdateSession {
    layout: Layout,
    transaction: Transaction,
    lock: Option<TransactionLock>,
}

/// Take a verified snapshot and persist a prepared transaction.
pub fn begin_update(
    layout: &Layout,
    previous_version: &str,
    target_version: &str,
    app_exe: &str,
    app_pid: Option<u32>,
) -> Result<UpdateSession> {
    layout.require_installed()?;
    layout.validate()?;
    let previous = Version::parse(previous_version)
        .map_err(|error| SupervisorError::State(format!("invalid current version: {error}")))?;
    let target = Version::parse(target_version)
        .map_err(|error| SupervisorError::State(format!("invalid target version: {error}")))?;
    if target <= previous {
        return Err(SupervisorError::State(format!(
            "update {target} is not newer than the running {previous}"
        )));
    }

    let root = layout.root();
    root.ensure_dirs()?;
    let lock = TransactionLock::acquire(root.path(), Duration::from_secs(5))?;
    root.clear_cancel();
    crate::health::clear_health(root);
    crate::health::clear_clean_exit(root);
    let mut state = State::load(root)?;
    if let Some(active) = &state.active {
        if active.phase.is_active() {
            return Err(SupervisorError::Busy);
        }
        state.active = None;
    }
    if state.blocked_target.as_deref() == Some(target_version) {
        return Err(SupervisorError::State(format!(
            "{target_version} was rolled back before; run `khem recovery app clear` before retrying"
        )));
    }

    let id = format!("tx-{}", Uuid::new_v4().simple());
    let token = Uuid::new_v4().simple().to_string();
    let transaction_dir = root.transaction_dir(&id);
    let snapshot_dir = transaction_dir.join("snapshot");
    let manifest_path = transaction_dir.join("snapshot.json");
    std::fs::create_dir_all(&transaction_dir).map_err(|error| io_error(&transaction_dir, error))?;

    let app_exe = app_exe.to_string();
    if !layout.app_exe(&app_exe)?.is_file() {
        return Err(SupervisorError::State(format!(
            "running executable is not inside {}",
            layout.install_dir().display()
        )));
    }

    let prepared = (|| -> Result<Transaction> {
        create_snapshot(layout, &snapshot_dir, &manifest_path, previous_version)?;
        let transaction = Transaction::new(
            id.clone(),
            token,
            previous_version.to_string(),
            target_version.to_string(),
            layout.install_dir().to_path_buf(),
            snapshot_dir.clone(),
            app_exe,
            app_pid,
            DEFAULT_MAX_ATTEMPTS,
        );
        transaction.validate(layout)?;
        Ok(transaction)
    })();
    let transaction = match prepared {
        Ok(transaction) => transaction,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&transaction_dir);
            return Err(error);
        }
    };

    state.active = Some(transaction.clone());
    if let Err(error) = state.save(root) {
        let _ = std::fs::remove_dir_all(&transaction_dir);
        return Err(error);
    }
    root.log(
        &transaction.id,
        format!(
            "prepared {previous_version} -> {target_version} in {}",
            layout.install_dir().display()
        ),
    );
    Ok(UpdateSession {
        layout: layout.clone(),
        transaction,
        lock: Some(lock),
    })
}

impl UpdateSession {
    pub fn transaction(&self) -> &Transaction {
        &self.transaction
    }

    /// Copy the currently running executable to the stable supervisor
    /// location and verify the copy by hash.
    pub fn install_supervisor(&self, source: &Path) -> Result<PathBuf> {
        let root = self.layout.root();
        root.ensure_dirs()?;
        let destination = root.supervisor_exe();
        let (_, source_hash) = hash_file(source)?;
        if destination.exists() {
            if let Ok((_, existing)) = hash_file(&destination) {
                if existing.eq_ignore_ascii_case(&source_hash) {
                    return Ok(destination);
                }
            }
        }
        let temp = destination.with_extension(format!("tmp-{}", Uuid::new_v4().simple()));
        std::fs::copy(source, &temp).map_err(|error| io_error(&temp, error))?;
        let (_, copied) = hash_file(&temp)?;
        if !copied.eq_ignore_ascii_case(&source_hash) {
            let _ = std::fs::remove_file(&temp);
            return Err(SupervisorError::State(
                "the supervisor copy did not match the running executable".into(),
            ));
        }
        if let Err(error) = std::fs::rename(&temp, &destination) {
            let _ = std::fs::remove_file(&temp);
            return Err(io_error(&destination, error));
        }
        Ok(destination)
    }

    pub fn register_resume(&self) -> Result<()> {
        registry::register_resume(&self.layout.root().supervisor_exe(), &self.transaction.id)
    }

    /// Start the detached supervisor. It waits for the application to exit.
    pub fn spawn_supervisor(&self) -> Result<u32> {
        let exe = self.layout.root().supervisor_exe();
        let mut command = std::process::Command::new(&exe);
        command
            .arg("--supervise")
            .arg(&self.transaction.id)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        process::detach(&mut command);
        let child = command.spawn().map_err(|error| io_error(&exe, error))?;
        self.layout.root().log(
            &self.transaction.id,
            format!("supervisor spawned as {}", child.id()),
        );
        Ok(child.id())
    }

    /// Let the supervisor take the transaction lock before the installer runs.
    pub fn release(&mut self) {
        self.lock = None;
    }

    /// Ask a waiting supervisor to abandon an installation that never started.
    pub fn request_cancel(&self) -> Result<()> {
        self.layout.root().request_cancel()
    }

    /// Cancel directly when no supervisor is running; otherwise leave a
    /// cancel request for it.
    pub fn cancel(&self) -> Result<()> {
        let root = self.layout.root();
        root.request_cancel()?;
        let Ok(_lock) = TransactionLock::acquire(root.path(), Duration::from_millis(500)) else {
            return Ok(());
        };
        let mut state = State::load(root)?;
        let Some(active) = state.active.clone() else {
            root.clear_cancel();
            return Ok(());
        };
        if active.id != self.transaction.id {
            root.clear_cancel();
            return Ok(());
        }
        if active.phase != Phase::Prepared {
            root.clear_cancel();
            return Err(SupervisorError::State(format!(
                "transaction {} is {:?}; use `khem recovery app resume` or rollback",
                active.id, active.phase
            )));
        }
        state.active = None;
        state.save(root)?;
        root.clear_cancel();
        crate::health::clear_health(root);
        let _ = registry::clear_resume();
        append_history(
            root,
            &HistoryEntry {
                transaction: active.id.clone(),
                from_version: active.previous_version.clone(),
                target_version: active.target_version.clone(),
                outcome: HistoryOutcome::Cancelled,
                attempts: active.attempts,
                restored: false,
                relaunched: false,
                error: Some("cancelled before installation".into()),
                finished_at: crate::layout::now_unix(),
            },
        )?;
        let _ = std::fs::remove_dir_all(root.transaction_dir(&active.id));
        root.log(&active.id, "cancelled before installation");
        Ok(())
    }
}

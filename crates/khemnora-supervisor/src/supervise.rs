//! The supervisor state machine.
//!
//! It runs in an independent process, outside the installation it watches. It
//! waits for the old application to exit, waits for the new version to report
//! health, holds that version for a stabilization window, and otherwise
//! restores the hashed snapshot of the previous version.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::error::{Result, SupervisorError};
use crate::health::{clear_health, read_clean_exit, read_health, read_startup};
use crate::layout::{now_unix, Layout};
use crate::lock::TransactionLock;
use crate::process;
use crate::registry;
use crate::snapshot::{hash_file, load_manifest, restore_snapshot};
use crate::state::{append_history, HistoryEntry, HistoryOutcome, Phase, State};

#[derive(Debug, Clone)]
pub enum Relaunch {
    /// Start the installed application (production).
    InstalledApp,
    /// Start an explicit command (tests or a custom launcher).
    Command(Vec<OsString>),
    /// Do not start anything.
    Never,
}

#[derive(Debug, Clone)]
pub struct SupervisorOptions {
    /// How long to wait for another supervisor to release the transaction.
    pub lock_timeout: Duration,
    /// How long the old application may take to exit after launching the
    /// installer.
    pub exit_timeout: Duration,
    /// How long the new version may take to report health.
    pub health_timeout: Duration,
    /// How long a healthy process must stay alive before the update commits.
    pub stabilization: Duration,
    pub poll_interval: Duration,
    /// Grace period with no supervised process before assuming the installer
    /// failed to start anything.
    pub idle_settle: Duration,
    /// Optional command to start instead of relying on the installer.
    pub launch: Option<Vec<OsString>>,
    pub relaunch: Relaunch,
    /// How long to wait for proof that the restored version started.
    pub relaunch_timeout: Duration,
    /// Maintain the RunOnce resume entry.
    pub register_resume: bool,
}

impl Default for SupervisorOptions {
    fn default() -> Self {
        Self {
            lock_timeout: Duration::from_secs(30),
            exit_timeout: Duration::from_secs(15 * 60),
            health_timeout: Duration::from_secs(5 * 60),
            stabilization: Duration::from_secs(20),
            poll_interval: Duration::from_millis(250),
            idle_settle: Duration::from_secs(60),
            launch: None,
            relaunch: Relaunch::InstalledApp,
            relaunch_timeout: Duration::from_secs(60),
            register_resume: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Committed {
        version: String,
    },
    RolledBack {
        version: String,
        attempts: u32,
        /// The restored application was observed running.
        relaunched: bool,
    },
    Failed {
        error: String,
    },
    Cancelled {
        reason: String,
    },
    NothingToDo,
}

impl Outcome {
    pub fn history_outcome(&self) -> HistoryOutcome {
        match self {
            Outcome::Committed { .. } => HistoryOutcome::Committed,
            Outcome::RolledBack { .. } => HistoryOutcome::RolledBack,
            Outcome::Failed { .. } => HistoryOutcome::Failed,
            Outcome::Cancelled { .. } | Outcome::NothingToDo => HistoryOutcome::Cancelled,
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            Outcome::Committed { .. } | Outcome::NothingToDo => 0,
            Outcome::RolledBack { .. } => 0,
            Outcome::Cancelled { .. } => 2,
            Outcome::Failed { .. } => 1,
        }
    }
}

/// Resume an update transaction. Safe to call after a crash or reboot: the
/// state file and hashed snapshot are the source of truth.
pub fn supervise(
    layout: &Layout,
    transaction: &str,
    options: &SupervisorOptions,
) -> Result<Outcome> {
    let root = layout.root();
    let _lock = TransactionLock::acquire(root.path(), options.lock_timeout)?;
    let mut state = State::load(root)?;
    let Some(mut tx) = state.active.clone() else {
        return Ok(Outcome::NothingToDo);
    };
    if tx.id != transaction {
        return Err(SupervisorError::State(format!(
            "active transaction is {}, not {transaction}",
            tx.id
        )));
    }
    tx.validate(layout)?;
    root.log(&tx.id, format!("supervisor start in phase {:?}", tx.phase));

    match tx.phase {
        Phase::Prepared => {
            match wait_for_installer_exit(layout, &tx, options)? {
                InstallerExit::Exited => {}
                InstallerExit::CancelRequested | InstallerExit::StillRunning => {
                    let reason = if root.cancel_requested() {
                        "the update was cancelled before installation".to_string()
                    } else {
                        "the application did not exit; no update was installed".to_string()
                    };
                    tx.transition(Phase::Cancelled)?;
                    finish(
                        &mut state,
                        tx.clone(),
                        layout,
                        options,
                        HistoryOutcome::Cancelled,
                        false,
                        false,
                        Some(reason.clone()),
                    )?;
                    root.clear_cancel();
                    return Ok(Outcome::Cancelled { reason });
                }
            }
            tx.transition(Phase::HealthCheck)?;
            persist(layout, &mut state, &tx)?;
        }
        Phase::HealthCheck | Phase::Stabilizing => {}
        Phase::RollingBack => {
            return rollback(layout, &mut state, tx, options);
        }
        Phase::Committed | Phase::RolledBack | Phase::Cancelled => {
            if options.register_resume {
                let _ = registry::clear_resume();
            }
            return Ok(Outcome::NothingToDo);
        }
        Phase::Failed => {
            if options.register_resume {
                let _ = registry::clear_resume();
            }
            return Ok(Outcome::Failed {
                error: tx
                    .last_error
                    .unwrap_or_else(|| "a previous recovery failed".into()),
            });
        }
    }

    if tx.phase == Phase::HealthCheck {
        match wait_for_health(layout, &tx, options)? {
            HealthDecision::Healthy => {
                tx.transition(Phase::Stabilizing)?;
                persist(layout, &mut state, &tx)?;
            }
            HealthDecision::Unhealthy(reason) => {
                return rollback_with_reason(layout, &mut state, tx, options, &reason);
            }
        }
    }

    if tx.phase == Phase::Stabilizing {
        // A resumed transaction must prove the reported process is still the
        // healthy one, then hold it stable again before committing. A clean
        // exit is accepted here; stabilization decides whether it was a quit.
        let health = match read_health(root)? {
            Some(health)
                if health.validate(&tx).is_ok()
                    && (process::is_alive(health.pid)
                        || clean_exit_matches(root, &tx, health.pid)?) =>
            {
                Some(health)
            }
            _ => None,
        };
        let Some(health) = health else {
            return rollback_with_reason(
                layout,
                &mut state,
                tx,
                options,
                "the healthy process disappeared before commit",
            );
        };
        let deadline = Instant::now() + options.stabilization;
        while Instant::now() < deadline {
            if !process::is_alive(health.pid) {
                return stabilization_lost(layout, &mut state, tx, options, health.pid);
            }
            std::thread::sleep(options.poll_interval);
        }
        if !process::is_alive(health.pid) {
            return stabilization_lost(layout, &mut state, tx, options, health.pid);
        }
        commit(layout, &mut state, tx, options)
    } else {
        Ok(Outcome::NothingToDo)
    }
}

/// Force the active transaction back to the previous version. Requires an
/// explicit confirmation at the CLI layer; the caller has already decided.
pub fn rollback_now(
    layout: &Layout,
    transaction: &str,
    options: &SupervisorOptions,
) -> Result<Outcome> {
    let root = layout.root();
    let _lock = TransactionLock::acquire(root.path(), options.lock_timeout)?;
    let mut state = State::load(root)?;
    let Some(mut tx) = state.active.clone() else {
        return Ok(Outcome::NothingToDo);
    };
    if tx.id != transaction {
        return Err(SupervisorError::State(format!(
            "active transaction is {}, not {transaction}",
            tx.id
        )));
    }
    tx.validate(layout)?;
    if matches!(
        tx.phase,
        Phase::RolledBack | Phase::Committed | Phase::Cancelled
    ) {
        return Ok(Outcome::NothingToDo);
    }
    tx.last_error = Some("manual rollback requested".into());
    tx.phase = Phase::RollingBack;
    tx.updated_at = now_unix();
    persist(layout, &mut state, &tx)?;
    root.log(&tx.id, "manual rollback requested");
    rollback(layout, &mut state, tx, options)
}

enum HealthDecision {
    Healthy,
    Unhealthy(String),
}

enum InstallerExit {
    Exited,
    StillRunning,
    CancelRequested,
}

fn wait_for_installer_exit(
    layout: &Layout,
    tx: &crate::state::Transaction,
    options: &SupervisorOptions,
) -> Result<InstallerExit> {
    let root = layout.root();
    if let Some(pid) = tx.app_pid {
        let install_exe = layout.app_exe(&tx.app_exe)?;
        let is_the_app =
            process::process_image(pid).is_some_and(|image| paths_same(&image, &install_exe));
        if !process::is_alive(pid) || !is_the_app {
            return Ok(InstallerExit::Exited);
        }
        let deadline = Instant::now() + options.exit_timeout;
        while Instant::now() < deadline {
            if root.cancel_requested() {
                return Ok(InstallerExit::CancelRequested);
            }
            if !process::is_alive(pid) {
                return Ok(InstallerExit::Exited);
            }
            std::thread::sleep(options.poll_interval);
        }
        return Ok(InstallerExit::StillRunning);
    }

    // Resumed with no remembered pid (for example after a reboot). If the
    // installed executable is still byte-identical to the snapshot, the
    // installer never changed it and the transaction is abandoned.
    let exe = layout.app_exe(&tx.app_exe)?;
    if !process::processes_for_exe(&exe).is_empty() {
        return Ok(InstallerExit::Exited);
    }
    let manifest_path = root.transaction_dir(&tx.id).join("snapshot.json");
    let Ok(manifest) = load_manifest(&manifest_path) else {
        return Ok(InstallerExit::Exited);
    };
    let expected = manifest.files.iter().find(|file| file.path == tx.app_exe);
    if let (Ok((_, hash)), Some(expected)) = (hash_file(&exe), expected) {
        if hash.eq_ignore_ascii_case(&expected.sha256) {
            return Ok(InstallerExit::StillRunning);
        }
    }
    Ok(InstallerExit::Exited)
}

fn wait_for_health(
    layout: &Layout,
    tx: &crate::state::Transaction,
    options: &SupervisorOptions,
) -> Result<HealthDecision> {
    let root = layout.root();
    let expected = expected_exe(layout, tx, options)?;
    let deadline = Instant::now() + options.health_timeout;
    let mut last_seen = Instant::now();
    let mut launched = false;

    loop {
        if let Some(health) = read_health(root)? {
            if health.transaction == tx.id {
                match health.validate(tx) {
                    Ok(()) => {
                        if process::is_alive(health.pid) && process_matches(health.pid, &expected) {
                            return Ok(HealthDecision::Healthy);
                        }
                        if clean_exit_matches(root, tx, health.pid)? {
                            return Ok(HealthDecision::Healthy);
                        }
                        return Ok(HealthDecision::Unhealthy(
                            "health report did not come from the supervised application".into(),
                        ));
                    }
                    Err(error) => {
                        return Ok(HealthDecision::Unhealthy(error.to_string()));
                    }
                }
            }
        }

        // An old version starting again means the installer did not apply.
        if let Some(startup) = read_startup(root)? {
            if startup.version == tx.previous_version && process::is_alive(startup.pid) {
                return Ok(HealthDecision::Unhealthy(format!(
                    "version {} restarted; the update did not apply",
                    startup.version
                )));
            }
        }

        let running = process::processes_for_exe(&expected);
        let installer_busy = process::exe_in_use(&expected)
            || layout
                .app_exe(&tx.app_exe)
                .is_ok_and(|exe| process::exe_in_use(&exe));
        if !running.is_empty() || installer_busy {
            last_seen = Instant::now();
        } else if !launched && last_seen.elapsed() >= options.idle_settle {
            // The installer may not restart the app (failure, MSI, resume
            // after reboot). Try once from the installed location.
            match spawn_installed(layout, tx, options) {
                Ok(_) => {
                    launched = true;
                    last_seen = Instant::now();
                }
                Err(error) => {
                    return Ok(HealthDecision::Unhealthy(format!(
                        "could not start the updated application: {error}"
                    )));
                }
            }
        } else if launched && running.is_empty() && last_seen.elapsed() >= options.idle_settle {
            return Ok(HealthDecision::Unhealthy(
                "the updated application did not stay running".into(),
            ));
        }

        if Instant::now() >= deadline {
            let _ = process::kill_all(&expected, Duration::from_secs(30));
            return Ok(HealthDecision::Unhealthy(format!(
                "no health report within {:?}",
                options.health_timeout
            )));
        }
        std::thread::sleep(options.poll_interval);
    }
}

fn stabilization_lost(
    layout: &Layout,
    state: &mut State,
    tx: crate::state::Transaction,
    options: &SupervisorOptions,
    pid: u32,
) -> Result<Outcome> {
    if clean_exit_matches(layout.root(), &tx, pid)? {
        layout
            .root()
            .log(&tx.id, "application exited cleanly during stabilization");
        return commit(layout, state, tx, options);
    }
    rollback_with_reason(
        layout,
        state,
        tx,
        options,
        "the new version exited during stabilization",
    )
}

fn clean_exit_matches(
    root: &crate::layout::RecoveryRoot,
    tx: &crate::state::Transaction,
    pid: u32,
) -> Result<bool> {
    Ok(read_clean_exit(root)?
        .is_some_and(|report| report.pid == pid && report.version == tx.target_version))
}

fn commit(
    layout: &Layout,
    state: &mut State,
    mut tx: crate::state::Transaction,
    options: &SupervisorOptions,
) -> Result<Outcome> {
    tx.transition(Phase::Committed)?;
    state.last_good_version = Some(tx.target_version.clone());
    state.blocked_target = None;
    finish(
        state,
        tx.clone(),
        layout,
        options,
        HistoryOutcome::Committed,
        false,
        true,
        None,
    )?;
    layout.root().log(&tx.id, "update committed");
    Ok(Outcome::Committed {
        version: tx.target_version,
    })
}

fn rollback_with_reason(
    layout: &Layout,
    state: &mut State,
    mut tx: crate::state::Transaction,
    options: &SupervisorOptions,
    reason: &str,
) -> Result<Outcome> {
    layout
        .root()
        .log(&tx.id, format!("rollback requested: {reason}"));
    tx.last_error = Some(reason.to_string());
    match tx.transition(Phase::RollingBack) {
        Ok(()) => {}
        Err(error) => {
            tx.fail(error.to_string());
            persist(layout, state, &tx)?;
            return Ok(Outcome::Failed {
                error: error.to_string(),
            });
        }
    }
    persist(layout, state, &tx)?;
    rollback(layout, state, tx, options)
}

fn rollback(
    layout: &Layout,
    state: &mut State,
    mut tx: crate::state::Transaction,
    options: &SupervisorOptions,
) -> Result<Outcome> {
    let root = layout.root();
    let expected = match expected_exe(layout, &tx, options) {
        Ok(expected) => expected,
        Err(error) => {
            tx.fail(error.to_string());
            persist(layout, state, &tx)?;
            return Ok(Outcome::Failed {
                error: error.to_string(),
            });
        }
    };

    // The failed application must not hold its own files open. Every process
    // running from the installation is asked to close, not only the main
    // executable: helpers, the bundled CLI and a second instance can all keep
    // the directory locked. Only processes inside the supervised installation
    // are touched.
    if let Err(error) = process::close_all_under(
        layout.install_dir(),
        Duration::from_secs(10),
        Duration::from_secs(30),
    ) {
        tx.fail(error.to_string());
        persist(layout, state, &tx)?;
        return Ok(Outcome::Failed {
            error: error.to_string(),
        });
    }
    // A custom launch command may live outside the installation.
    if !crate::layout::is_within(&expected, layout.install_dir()) {
        let _ = process::kill_all(&expected, Duration::from_secs(30));
    }

    let manifest_path = root.transaction_dir(&tx.id).join("snapshot.json");
    let restored = load_manifest(&manifest_path)
        .and_then(|manifest| restore_snapshot(layout, &tx.snapshot_dir, &manifest, &tx.id));

    match restored {
        Ok(report) => {
            // The files are verified against the snapshot manifest. The
            // installer's version metadata must now describe those files
            // again, or a failed rollback would advertise the target version.
            if let Err(error) =
                registry::sync_display_version(layout.install_dir(), &tx.previous_version)
            {
                let message = format!(
                    "the previous binaries were restored but the version metadata was not: {error}"
                );
                tx.last_error = Some(message.clone());
                tx.updated_at = now_unix();
                // Stay in RollingBack: a resume retries the idempotent restore
                // and the metadata step instead of declaring a false success.
                persist(layout, state, &tx)?;
                root.log(&tx.id, format!("rollback metadata failed: {error}"));
                return Ok(Outcome::Failed { error: message });
            }
            tx.attempts += 1;
            tx.phase = Phase::RolledBack;
            tx.updated_at = now_unix();
            state.blocked_target = Some(tx.target_version.clone());
            state.last_good_version = Some(tx.previous_version.clone());
            state.active = None;
            state.save(root)?;
            clear_health(root);
            if options.register_resume {
                let _ = registry::clear_resume();
            }
            let relaunched = relaunch(layout, &tx, options);
            append_history(
                root,
                &HistoryEntry {
                    transaction: tx.id.clone(),
                    from_version: tx.previous_version.clone(),
                    target_version: tx.target_version.clone(),
                    outcome: HistoryOutcome::RolledBack,
                    attempts: tx.attempts,
                    restored: true,
                    relaunched,
                    error: tx.last_error.clone(),
                    finished_at: now_unix(),
                },
            )?;
            root.log(
                &tx.id,
                format!(
                    "rolled back to {} ({} files, relaunch verified: {relaunched})",
                    tx.previous_version, report.restored_files
                ),
            );
            Ok(Outcome::RolledBack {
                version: tx.previous_version,
                attempts: tx.attempts,
                relaunched,
            })
        }
        Err(error) => {
            tx.fail(error.to_string());
            persist(layout, state, &tx)?;
            append_history(
                root,
                &HistoryEntry {
                    transaction: tx.id.clone(),
                    from_version: tx.previous_version.clone(),
                    target_version: tx.target_version.clone(),
                    outcome: HistoryOutcome::Failed,
                    attempts: tx.attempts,
                    restored: false,
                    relaunched: false,
                    error: Some(error.to_string()),
                    finished_at: now_unix(),
                },
            )?;
            root.log(&tx.id, format!("rollback failed: {error}"));
            Ok(Outcome::Failed {
                error: error.to_string(),
            })
        }
    }
}

fn relaunch(layout: &Layout, tx: &crate::state::Transaction, options: &SupervisorOptions) -> bool {
    let command: Vec<OsString> = match &options.relaunch {
        Relaunch::Never => return false,
        Relaunch::Command(command) => command.clone(),
        Relaunch::InstalledApp => match layout.app_exe(&tx.app_exe) {
            Ok(exe) => vec![exe.into_os_string()],
            Err(_) => return false,
        },
    };
    let Ok(pid) = spawn(&command) else {
        return false;
    };
    let deadline = Instant::now() + options.relaunch_timeout;
    while Instant::now() < deadline {
        if !process::is_alive(pid) {
            return false;
        }
        if let Ok(Some(startup)) = read_startup(layout.root()) {
            if startup.version == tx.previous_version && startup.pid == pid {
                return true;
            }
        }
        std::thread::sleep(options.poll_interval);
    }
    false
}

fn spawn_installed(
    layout: &Layout,
    tx: &crate::state::Transaction,
    options: &SupervisorOptions,
) -> Result<u32> {
    if let Some(command) = &options.launch {
        return spawn(command);
    }
    let exe = layout.app_exe(&tx.app_exe)?;
    spawn(&[exe.into_os_string()])
}

fn spawn(command: &[OsString]) -> Result<u32> {
    let (exe, arguments) = command
        .split_first()
        .ok_or_else(|| SupervisorError::State("empty launch command".into()))?;
    let mut child = std::process::Command::new(exe);
    child
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let child = child
        .spawn()
        .map_err(|error| crate::error::io_error(exe, error))?;
    Ok(child.id())
}

fn expected_exe(
    layout: &Layout,
    tx: &crate::state::Transaction,
    options: &SupervisorOptions,
) -> Result<PathBuf> {
    if let Some(command) = &options.launch {
        if let Some(exe) = command.first() {
            return Ok(PathBuf::from(exe));
        }
    }
    layout.app_exe(&tx.app_exe)
}

fn process_matches(pid: u32, expected: &Path) -> bool {
    process::process_image(pid).is_some_and(|image| paths_same(&image, expected))
}

fn paths_same(a: &Path, b: &Path) -> bool {
    let normalize = |path: &Path| {
        std::fs::canonicalize(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .to_lowercase()
    };
    normalize(a) == normalize(b)
}

fn persist(layout: &Layout, state: &mut State, tx: &crate::state::Transaction) -> Result<()> {
    state.active = Some(tx.clone());
    state.save(layout.root())
}

#[allow(clippy::too_many_arguments)]
fn finish(
    state: &mut State,
    tx: crate::state::Transaction,
    layout: &Layout,
    options: &SupervisorOptions,
    outcome: HistoryOutcome,
    restored: bool,
    relaunched: bool,
    error: Option<String>,
) -> Result<()> {
    state.active = None;
    state.save(layout.root())?;
    clear_health(layout.root());
    if options.register_resume {
        let _ = registry::clear_resume();
    }
    append_history(
        layout.root(),
        &HistoryEntry {
            transaction: tx.id,
            from_version: tx.previous_version,
            target_version: tx.target_version,
            outcome,
            attempts: tx.attempts,
            restored,
            relaunched,
            error,
            finished_at: now_unix(),
        },
    )
}

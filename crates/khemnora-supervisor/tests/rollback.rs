//! Process-level rollback tests.
//!
//! A real long-running Windows process is started from the installation
//! directory, exactly as the updated application would be. The supervisor
//! observes real process state, real file locks and a real directory swap; the
//! only simulated part is the application's version identity, which is what a
//! published build would report.

#![cfg(windows)]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use khemnora_supervisor::health::{ExitReport, HealthReport};
use khemnora_supervisor::snapshot::SnapshotManifest;
use khemnora_supervisor::state::write_json_atomic;
use khemnora_supervisor::{
    begin_update, supervise, Layout, Outcome, Phase, RecoveryRoot, Relaunch, State,
    SupervisorOptions, Transaction,
};
use tempfile::TempDir;

struct Fixture {
    temp: TempDir,
    layout: Layout,
    transaction: Transaction,
}

fn fixture(target: &str) -> Fixture {
    let temp = TempDir::new().expect("tempdir");
    let install = temp.path().join("install");
    std::fs::create_dir_all(install.join("resources")).expect("install dir");
    let system_root = std::env::var("SYSTEMROOT").unwrap_or_else(|_| r"C:\Windows".into());
    let shell = Path::new(&system_root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    std::fs::copy(&shell, install.join("KHEMNORA.exe")).expect("copy powershell as the app");
    std::fs::write(install.join("resources").join("data.txt"), b"known good").expect("data");

    let root = RecoveryRoot::at(temp.path().join("recovery")).expect("root");
    let layout = Layout::new(root, &install).expect("layout");
    let mut session =
        begin_update(&layout, "0.1.0", target, "KHEMNORA.exe", None).expect("begin update");
    session.release();
    let transaction = session.transaction().clone();
    Fixture {
        temp,
        layout,
        transaction,
    }
}

fn simulate_installer(fixture: &Fixture) {
    std::fs::write(
        fixture
            .layout
            .install_dir()
            .join("resources")
            .join("data.txt"),
        b"replaced by the update",
    )
    .expect("replace data");
    std::fs::write(fixture.layout.install_dir().join("new-file.txt"), b"new").expect("new file");
}

/// Pretend the pre-update application has already exited, so the supervisor
/// proceeds to the post-install health check.
fn mark_app_exited(fixture: &Fixture) {
    let mut state = State::load(fixture.layout.root()).unwrap();
    state.active.as_mut().unwrap().app_pid = Some(u32::MAX);
    state.save(fixture.layout.root()).unwrap();
}

/// Start the installed executable as a long-running process.
fn start_app(fixture: &Fixture) -> Child {
    Command::new(fixture.layout.install_dir().join("KHEMNORA.exe"))
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start app")
}

fn write_health(fixture: &Fixture, pid: u32, version: &str) {
    let report = HealthReport::new(
        &fixture.transaction.id,
        &fixture.transaction.token,
        version,
        pid,
        true,
    );
    write_json_atomic(&fixture.layout.root().health_path(), &report).expect("health");
}

fn options() -> SupervisorOptions {
    SupervisorOptions {
        lock_timeout: Duration::from_millis(500),
        exit_timeout: Duration::from_secs(1),
        health_timeout: Duration::from_secs(5),
        stabilization: Duration::from_millis(200),
        poll_interval: Duration::from_millis(20),
        idle_settle: Duration::from_millis(100),
        launch: None,
        relaunch: Relaunch::Never,
        relaunch_timeout: Duration::from_millis(100),
        register_resume: false,
    }
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn assert_restored(fixture: &Fixture) {
    assert_eq!(
        std::fs::read(
            fixture
                .layout
                .install_dir()
                .join("resources")
                .join("data.txt")
        )
        .unwrap(),
        b"known good"
    );
    assert!(!fixture.layout.install_dir().join("new-file.txt").exists());
    let state = State::load(fixture.layout.root()).expect("state");
    assert!(state.active.is_none(), "transaction must be finished");
    assert_eq!(state.blocked_target.as_deref(), Some("0.2.0"));
    assert_eq!(state.last_good_version.as_deref(), Some("0.1.0"));
}

#[test]
fn healthy_new_version_is_committed() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "0.2.0");

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert_eq!(
        outcome,
        Outcome::Committed {
            version: "0.2.0".into()
        }
    );
    let state = State::load(fixture.layout.root()).unwrap();
    assert!(state.active.is_none());
    assert_eq!(state.last_good_version.as_deref(), Some("0.2.0"));
    assert!(state.blocked_target.is_none());
    stop(child);
}

#[test]
fn a_new_version_that_exits_during_stabilization_is_rolled_back() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "0.2.0");
    stop(child);

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_restored(&fixture);
}

#[test]
fn a_clean_exit_during_stabilization_is_committed() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    let pid = child.id();
    write_health(&fixture, pid, "0.2.0");
    stop(child);
    // The application quit through its normal exit path.
    let report = ExitReport {
        schema: 1,
        version: "0.2.0".into(),
        pid,
        recorded_at: 0,
    };
    write_json_atomic(&fixture.layout.root().clean_exit_path(), &report).unwrap();

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert_eq!(
        outcome,
        Outcome::Committed {
            version: "0.2.0".into()
        }
    );
    assert_eq!(
        std::fs::read(
            fixture
                .layout
                .install_dir()
                .join("resources")
                .join("data.txt")
        )
        .unwrap(),
        b"replaced by the update"
    );
}

#[test]
fn a_health_report_for_the_wrong_version_is_rolled_back() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "9.9.9");

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_restored(&fixture);
    stop(child);
}

#[test]
fn a_hung_new_version_is_killed_and_rolled_back() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let mut child = start_app(&fixture);
    let pid = child.id();

    let mut fast = options();
    fast.health_timeout = Duration::from_millis(500);
    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &fast).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_restored(&fixture);
    assert!(
        !khemnora_supervisor::process::is_alive(pid),
        "hung process must be terminated before restore"
    );
    let _ = child.wait();
}

#[test]
fn a_cancel_request_before_installation_abandons_the_transaction() {
    let fixture = fixture("0.2.0");
    let child = start_app(&fixture);
    assert!(
        khemnora_supervisor::process::is_alive(child.id()),
        "test process must be alive"
    );
    // The transaction remembers a live pid, so the supervisor is still in the
    // pre-install wait when the cancel request arrives.
    let mut state = State::load(fixture.layout.root()).unwrap();
    state.active.as_mut().unwrap().app_pid = Some(child.id());
    state.save(fixture.layout.root()).unwrap();
    fixture.layout.root().request_cancel().unwrap();
    assert!(fixture.layout.root().cancel_requested());
    assert_eq!(
        State::load(fixture.layout.root())
            .unwrap()
            .active
            .unwrap()
            .app_pid,
        Some(child.id())
    );

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    let log = std::fs::read_to_string(fixture.layout.root().log_path(&fixture.transaction.id))
        .unwrap_or_default();
    assert!(
        matches!(outcome, Outcome::Cancelled { .. }),
        "{outcome:?}\nlog:\n{log}"
    );
    let state = State::load(fixture.layout.root()).unwrap();
    assert!(state.active.is_none());
    assert!(state.blocked_target.is_none());
    stop(child);
}

#[test]
fn a_second_supervisor_cannot_run_concurrently() {
    let fixture = fixture("0.2.0");
    let _lock = khemnora_supervisor::lock::TransactionLock::acquire(
        fixture.layout.root().path(),
        Duration::from_millis(100),
    )
    .unwrap();
    let error = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap_err();
    assert!(matches!(error, khemnora_supervisor::SupervisorError::Busy));
}

#[test]
fn the_vault_is_not_part_of_a_binary_rollback() {
    let fixture = fixture("0.2.0");
    let vault = fixture.temp.path().join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let database = vault.join("khemnora.db");
    std::fs::write(&database, b"authoritative memory").unwrap();
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "0.2.0");
    stop(child);

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_eq!(std::fs::read(&database).unwrap(), b"authoritative memory");
}

#[test]
fn a_failed_target_is_blocked_from_retrying_until_cleared() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "9.9.9");
    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }));
    stop(child);

    let error = begin_update(&fixture.layout, "0.1.0", "0.2.0", "KHEMNORA.exe", None)
        .err()
        .expect("blocked target must be refused");
    assert!(error.to_string().contains("recovery app clear"), "{error}");
}

#[test]
fn a_tampered_snapshot_fails_the_rollback_without_touching_the_install() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    std::fs::write(
        fixture
            .layout
            .root()
            .transaction_dir(&fixture.transaction.id)
            .join("snapshot")
            .join("resources")
            .join("data.txt"),
        b"tampered snapshot",
    )
    .unwrap();
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "9.9.9");

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
    assert_eq!(
        std::fs::read(
            fixture
                .layout
                .install_dir()
                .join("resources")
                .join("data.txt")
        )
        .unwrap(),
        b"replaced by the update"
    );
    let state = State::load(fixture.layout.root()).unwrap();
    assert_eq!(state.active.unwrap().phase, Phase::Failed);
    stop(child);
}

#[test]
fn snapshot_manifest_records_the_previous_version() {
    let fixture = fixture("0.2.0");
    let manifest: SnapshotManifest = khemnora_supervisor::snapshot::load_manifest(
        &fixture
            .layout
            .root()
            .transaction_dir(&fixture.transaction.id)
            .join("snapshot.json"),
    )
    .unwrap();
    assert_eq!(manifest.version, "0.1.0");
    assert!(manifest
        .files
        .iter()
        .any(|file| file.path == "KHEMNORA.exe"));
}

/// A helper process started from the installation directory holds the files
/// open even when the main application is gone. Rollback must account for it.
#[test]
fn rollback_closes_every_process_from_the_installation() {
    let fixture = fixture("0.2.0");
    simulate_installer(&fixture);
    mark_app_exited(&fixture);

    let helper_exe = fixture.layout.install_dir().join("helper.exe");
    std::fs::copy(
        fixture.layout.install_dir().join("KHEMNORA.exe"),
        &helper_exe,
    )
    .unwrap();
    let mut helper = Command::new(&helper_exe)
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start helper");
    assert!(khemnora_supervisor::process::is_alive(helper.id()));

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_restored(&fixture);
    let _ = helper.wait();
    assert!(!khemnora_supervisor::process::is_alive(helper.id()));
}

/// The executable, the supervisor state and the ARP version must agree after
/// a rollback: restoring only the files leaves a lying uninstall entry.
#[cfg(windows)]
#[test]
fn rollback_restores_the_registry_version_with_the_binaries() {
    use std::process::Command as ProcessCommand;

    let fixture = fixture("0.2.0");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let key =
        format!(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\KHEMNORA-Test-{stamp}");
    let add = |name: &str, kind: &str, value: &str| {
        let status = ProcessCommand::new("reg")
            .args(["add", &key, "/v", name, "/t", kind, "/d", value, "/f"])
            .status()
            .expect("reg add");
        assert!(status.success());
    };
    add("DisplayName", "REG_SZ", "KHEMNORA");
    add("DisplayVersion", "REG_SZ", "0.2.0");
    add(
        "InstallLocation",
        "REG_SZ",
        &fixture.layout.install_dir().to_string_lossy(),
    );
    add("WindowsInstaller", "REG_DWORD", "0");
    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = ProcessCommand::new("reg")
                .args(["delete", &self.0, "/f"])
                .status();
        }
    }
    let _cleanup = Cleanup(key.clone());

    simulate_installer(&fixture);
    mark_app_exited(&fixture);
    let child = start_app(&fixture);
    write_health(&fixture, child.id(), "9.9.9");

    let outcome = supervise(&fixture.layout, &fixture.transaction.id, &options()).unwrap();
    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_restored(&fixture);
    stop(child);

    let output = ProcessCommand::new("reg")
        .args(["query", &key, "/v", "DisplayVersion"])
        .output()
        .expect("reg query");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("0.1.0"), "registry still says: {text}");
    assert!(!text.contains("0.2.0"), "registry still says: {text}");
}

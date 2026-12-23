//! Primary-machine rollback rehearsal.
//!
//! This is qualification tooling, not a normal test: it prepares a real update
//! transaction against the installed KHEMNORA application, replaces the
//! executable with a deliberately failing one, holds a file lock from inside
//! the installation, and proves that the supervisor restores both the binaries
//! and the Add/Remove Programs version.
//!
//! It refuses to run unless `KHEMNORA_ROLLBACK_REHEARSAL=1` is set and `--yes`
//! is passed. The vault is never touched: the supervisor only operates on the
//! installation directory.
//!
//! Run:
//!   $env:KHEMNORA_ROLLBACK_REHEARSAL=1
//!   cargo run -p khemnora-supervisor --example rollback_rehearsal -- --yes
//!
//! On non-Windows targets the example compiles to a stub: the supervisor's
//! cross-platform rollback behaviour is covered by `tests/rollback.rs`.

#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::{Command, Stdio};
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use khemnora_supervisor::{
    begin_update, supervise, Layout, Outcome, RecoveryRoot, Relaunch, State, SupervisorOptions,
};

#[cfg(windows)]
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\KHEMNORA";

#[cfg(windows)]
fn registry_version() -> Option<String> {
    let output = Command::new("reg")
        .args(["query", UNINSTALL_KEY, "/v", "DisplayVersion"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .find(|line| line.contains("DisplayVersion"))
        .and_then(|line| line.split_whitespace().last())
        .map(str::to_string)
}

#[cfg(windows)]
fn set_registry_version(version: &str) {
    let status = Command::new("reg")
        .args([
            "add",
            UNINSTALL_KEY,
            "/v",
            "DisplayVersion",
            "/t",
            "REG_SZ",
            "/d",
            version,
            "/f",
        ])
        .status()
        .expect("reg add");
    assert!(status.success(), "cannot set DisplayVersion");
}

#[cfg(windows)]
fn main() {
    let confirmed = std::env::args().any(|arg| arg == "--yes");
    if std::env::var("KHEMNORA_ROLLBACK_REHEARSAL").as_deref() != Ok("1") || !confirmed {
        eprintln!(
            "Refusing to rehearse on the real installation.\n\
             Set KHEMNORA_ROLLBACK_REHEARSAL=1 and pass --yes."
        );
        std::process::exit(2);
    }

    let local_app_data = std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA");
    let install = PathBuf::from(local_app_data).join("KHEMNORA");
    let app_exe = install.join("khemnora-desktop.exe");
    assert!(
        app_exe.is_file(),
        "KHEMNORA is not installed at {}",
        install.display()
    );
    assert!(
        khemnora_supervisor::process::processes_under(&install).is_empty(),
        "close KHEMNORA before rehearsing"
    );

    let registry_before = registry_version().expect("NSIS uninstall record");
    let original = std::fs::read(&app_exe).expect("read installed executable");
    println!("installed version metadata: {registry_before}");
    println!("installation: {}", install.display());

    let root = RecoveryRoot::for_current_user().expect("recovery root");
    let layout = Layout::new(root.clone(), &install).expect("layout");
    let mut session = begin_update(
        &layout,
        &registry_before,
        "0.2.2-rehearsal",
        "khemnora-desktop.exe",
        None,
    )
    .expect("prepare transaction");
    session.release();
    let transaction = session.transaction().clone();
    println!("transaction: {}", transaction.id);

    // Simulate the installer: replace the executable with a process that
    // exits without reporting health, and make the registry advertise the
    // target version exactly as the NSIS installer would.
    let failing = std::env::current_exe().expect("example path");
    std::fs::copy(&failing, &app_exe).expect("replace executable");
    set_registry_version("0.2.2-rehearsal");

    // Hold a file handle from a process living inside the installation, the
    // situation that produced the original os error 32.
    let system_root = std::env::var("SYSTEMROOT").unwrap_or_else(|_| r"C:\Windows".into());
    let powershell = Path::new(&system_root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let holder_exe = install.join("lock-holder.exe");
    std::fs::copy(&powershell, &holder_exe).expect("copy lock holder");
    let mut holder = Command::new(&holder_exe)
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 60"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start lock holder");
    println!("lock holder pid: {}", holder.id());

    let options = SupervisorOptions {
        lock_timeout: Duration::from_secs(5),
        exit_timeout: Duration::from_secs(5),
        health_timeout: Duration::from_secs(10),
        stabilization: Duration::from_millis(200),
        poll_interval: Duration::from_millis(50),
        idle_settle: Duration::from_millis(500),
        launch: None,
        relaunch: Relaunch::Never,
        relaunch_timeout: Duration::from_millis(100),
        register_resume: false,
    };
    let outcome = supervise(&layout, &transaction.id, &options).expect("supervise");
    println!("outcome: {outcome:?}");
    let _ = holder.wait();

    let restored = std::fs::read(&app_exe).expect("read restored executable");
    let registry_after = registry_version().expect("uninstall record after rollback");
    println!("version metadata after rollback: {registry_after}");

    assert!(matches!(outcome, Outcome::RolledBack { .. }), "{outcome:?}");
    assert_eq!(
        restored, original,
        "the previous executable must be restored"
    );
    assert_eq!(
        registry_after, registry_before,
        "registry must match the restored executable"
    );
    assert!(
        khemnora_supervisor::process::processes_under(&install).is_empty(),
        "the lock holder must be gone"
    );

    let mut state = State::load(&root).expect("state");
    assert!(state.active.is_none(), "transaction must be finished");
    state.blocked_target = None;
    state.save(&root).expect("clear blocked target");
    let _ = std::fs::remove_file(&holder_exe);
    println!("PASS: executable, registry metadata and supervisor state agree");
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "rollback_rehearsal drives a real Windows installation and only runs on Windows.\n\
         The supervisor rollback behaviour is covered by tests/rollback.rs on this platform."
    );
    std::process::exit(2);
}

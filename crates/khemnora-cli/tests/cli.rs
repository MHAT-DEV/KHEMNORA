//! End-to-end tests for the renamed `khem` CLI binary.
//!
//! These run the actual executable that Cargo builds for the `khem` bin
//! target, so they prove Windows executable resolution and the preserved
//! command surface.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, OnceLock};

use tempfile::TempDir;

/// Tests that create encrypted vaults share the OS credential store; run them
/// one at a time so parallel processes cannot race on it.
fn vault_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn khem() -> Command {
    Command::new(env!("CARGO_BIN_EXE_khem"))
}

fn run(vault: &Path, args: &[&str]) -> Output {
    khem()
        .arg("--vault")
        .arg(vault)
        .args(args)
        .output()
        .expect("run khem")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_uses_the_khem_command_name() {
    let output = khem().arg("--help").output().expect("run khem --help");
    assert!(output.status.success());
    let text = stdout(&output);
    assert!(text.contains("Usage: khem"), "{text}");
    assert!(!text.contains("Usage: khemnora"), "{text}");

    let version = khem()
        .arg("--version")
        .output()
        .expect("run khem --version");
    assert!(version.status.success());
    assert!(
        stdout(&version).starts_with("khem "),
        "{}",
        stdout(&version)
    );
}

#[test]
fn existing_subcommands_are_preserved() {
    let output = khem()
        .args(["mem", "--help"])
        .output()
        .expect("run khem mem --help");
    assert!(output.status.success());
    let text = stdout(&output);
    for subcommand in [
        "add",
        "get",
        "list",
        "search",
        "update",
        "archive",
        "restore",
        "revisions",
        "sources",
        "delete",
        "link",
        "links",
        "merge",
        "duplicates",
        "contradictions",
    ] {
        assert!(
            text.contains(subcommand),
            "missing `{subcommand}` in {text}"
        );
    }
}

#[test]
fn init_add_and_list_round_trip() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");

    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let add = run(
        &vault,
        &[
            "--json",
            "mem",
            "add",
            "semantic",
            "khem keeps memory local",
            "--tag",
            "cli",
        ],
    );
    assert!(add.status.success(), "{}", stderr(&add));

    let list = run(&vault, &["--json", "mem", "list", "--tag", "cli"]);
    assert!(list.status.success(), "{}", stderr(&list));
    let text = stdout(&list);
    assert!(text.contains("khem keeps memory local"), "{text}");
    assert!(text.contains("\"cli\""), "{text}");
}

#[test]
fn recovery_status_verify_and_restore() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let backup = dir.path().join("recovery-backup.db");

    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));
    let added = run(&vault, &["mem", "add", "semantic", "kept in recovery"]);
    assert!(added.status.success(), "{}", stderr(&added));
    let saved = run(&vault, &["backup", "--to", backup.to_str().unwrap()]);
    assert!(saved.status.success(), "{}", stderr(&saved));
    assert!(run(&vault, &["mem", "add", "semantic", "written later"])
        .status
        .success());

    let status = run(&vault, &["--json", "recovery", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("\"integrity_ok\": true"), "{text}");
    assert!(text.contains("\"schema_version\": 5"), "{text}");

    let verify = run(
        &vault,
        &["--json", "recovery", "verify", backup.to_str().unwrap()],
    );
    assert!(verify.status.success(), "{}", stderr(&verify));
    assert!(stdout(&verify).contains("\"verified\": true"));

    let refused = run(&vault, &["recovery", "restore", backup.to_str().unwrap()]);
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("--yes"), "{}", stderr(&refused));

    let restored = run(
        &vault,
        &["recovery", "restore", backup.to_str().unwrap(), "--yes"],
    );
    assert!(restored.status.success(), "{}", stderr(&restored));
    assert!(
        stdout(&restored).contains("previous vault"),
        "{}",
        stdout(&restored)
    );

    let list = run(&vault, &["mem", "list"]);
    let text = stdout(&list);
    assert!(text.contains("kept in recovery"), "{text}");
    assert!(!text.contains("written later"), "{text}");

    let diagnose = run(
        &vault,
        &[
            "recovery",
            "diagnose",
            "--to",
            dir.path().join("diagnostics.json").to_str().unwrap(),
        ],
    );
    assert!(diagnose.status.success(), "{}", stderr(&diagnose));
    let report = std::fs::read_to_string(dir.path().join("diagnostics.json")).expect("report");
    assert!(report.contains("\"integrity_ok\": true"), "{report}");
}

#[test]
fn app_recovery_status_is_empty_without_an_installation_transaction() {
    let temp = TempDir::new().expect("tempdir");
    let recovery = temp.path().join("recovery");
    let output = khem()
        .env("KHEMNORA_RECOVERY_ROOT", &recovery)
        .arg("--vault")
        .arg(temp.path().join("vault"))
        .args(["--json", "recovery", "app", "status"])
        .output()
        .expect("run app status");
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("\"active\": null"), "{text}");
    assert!(text.contains("\"blocked_target\": null"), "{text}");
    assert!(text.contains("\"last_good_version\": null"), "{text}");

    let history = khem()
        .env("KHEMNORA_RECOVERY_ROOT", &recovery)
        .arg("--vault")
        .arg(temp.path().join("vault"))
        .args(["recovery", "app", "history"])
        .output()
        .expect("run app history");
    assert!(history.status.success(), "{}", stderr(&history));
    assert!(stdout(&history).contains("no update history"));
}

#[test]
fn uninitialized_vault_hint_names_khem() {
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("missing");
    let output = run(&vault, &["stats"]);
    assert!(!output.status.success());
    let text = stderr(&output);
    assert!(text.contains("khem init"), "{text}");
    assert!(!text.contains("khemnora init"), "{text}");
}

#[test]
fn backup_and_restore_round_trip_requires_confirmation() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let backup = dir.path().join("vault-backup.db");

    assert!(run(&vault, &["init"]).status.success());
    let add = run(&vault, &["mem", "add", "semantic", "kept by the backup"]);
    assert!(add.status.success(), "{}", stderr(&add));
    let saved = run(&vault, &["backup", "--to", backup.to_str().unwrap()]);
    assert!(saved.status.success(), "{}", stderr(&saved));

    let add = run(
        &vault,
        &["mem", "add", "semantic", "written after the backup"],
    );
    assert!(add.status.success(), "{}", stderr(&add));

    // Replacing a vault needs explicit confirmation.
    let refused = run(&vault, &["restore", "--from", backup.to_str().unwrap()]);
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("--yes"), "{}", stderr(&refused));
    let still_there = run(&vault, &["mem", "list"]);
    assert!(stdout(&still_there).contains("written after the backup"));

    let restored = run(
        &vault,
        &["restore", "--from", backup.to_str().unwrap(), "--yes"],
    );
    assert!(restored.status.success(), "{}", stderr(&restored));
    assert!(stdout(&restored).contains("previous vault"));

    let list = run(&vault, &["mem", "list"]);
    let text = stdout(&list);
    assert!(text.contains("kept by the backup"), "{text}");
    assert!(!text.contains("written after the backup"), "{text}");
}

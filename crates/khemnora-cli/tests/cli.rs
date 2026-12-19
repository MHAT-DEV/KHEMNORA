//! End-to-end tests for the renamed `khem` CLI binary.
//!
//! These run the actual executable that Cargo builds for the `khem` bin
//! target, so they prove Windows executable resolution and the preserved
//! command surface.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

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
fn uninitialized_vault_hint_names_khem() {
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("missing");
    let output = run(&vault, &["stats"]);
    assert!(!output.status.success());
    let text = stderr(&output);
    assert!(text.contains("khem init"), "{text}");
    assert!(!text.contains("khemnora init"), "{text}");
}

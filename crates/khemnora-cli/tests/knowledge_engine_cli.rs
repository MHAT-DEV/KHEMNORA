//! CLI smoke tests for `khem brain` against isolated temporary vaults and
//! local Git repositories.

use std::fs;
use std::path::Path;
use std::process::Command;

fn khem(vault: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_khem"))
        .arg("--vault")
        .arg(vault)
        .arg("--json")
        .args(args)
        .output()
        .expect("run khem")
}

fn ok_json(vault: &Path, args: &[&str]) -> serde_json::Value {
    let output = khem(vault, args);
    assert!(
        output.status.success(),
        "khem {args:?} failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json output")
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(["-c", "core.hooksPath=", "-c", "protocol.file.allow=always"])
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?}");
}

#[test]
fn brain_cli_manages_and_searches_read_only_knowledge_sources() {
    let root = tempfile::tempdir().expect("temp");
    let vault = root.path().join("vault");
    let repo = root.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "user.email", "test@example.invalid"]);
    git(&repo, &["config", "user.name", "Test"]);
    fs::write(
        repo.join("lib.rs"),
        "pub fn read_only_search(query: &str) -> usize {\n    query.len()\n}\n",
    )
    .unwrap();
    fs::write(
        repo.join("theme.css"),
        ":root { --color-accent: #ff5500; }\n",
    )
    .unwrap();
    fs::write(repo.join(".env"), "SECRET=should-not-be-indexed-123456\n").unwrap();
    fs::write(
        repo.join("LICENSE"),
        "MIT License\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\n",
    )
    .unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);

    let repo_arg = repo.to_string_lossy().into_owned();
    let added = ok_json(
        &vault,
        &[
            "brain",
            "source",
            "add",
            &repo_arg,
            "--name",
            "CLI Fixture",
            "--pack-name",
            "CLI Pack",
            "--pack-category",
            "code",
        ],
    );
    let source_id = added["source_id"].as_str().expect("source id").to_string();
    assert_eq!(added["pack"]["name"], "CLI Pack");
    assert_eq!(added["pack"]["license"], "MIT");

    let status = ok_json(&vault, &["brain", "status"]);
    assert_eq!(status["read_only_engine"], true);
    assert_eq!(status["read_only_enforced"], true);
    assert_eq!(status["document_count"], 2);

    let sources = ok_json(&vault, &["brain", "source", "status", &source_id]);
    assert_eq!(sources[0]["integrity_ok"], true);
    assert_eq!(sources[0]["read_only"], true);
    assert_eq!(sources[0]["snapshot_present"], true);

    let verified = ok_json(&vault, &["brain", "verify", &source_id]);
    assert_eq!(verified["ok"], true);

    let search = ok_json(
        &vault,
        &[
            "brain",
            "search",
            "read only search",
            "--symbol",
            "read_only_search",
        ],
    );
    assert_eq!(search["read_only"], true);
    let hits = search["hits"].as_array().expect("hits");
    assert!(!hits.is_empty());
    assert_eq!(hits[0]["provenance"]["source_id"], source_id.as_str());
    assert_eq!(hits[0]["untrusted_content"], true);

    let document = ok_json(&vault, &["brain", "read", &source_id, "lib.rs"]);
    assert_eq!(document["read_only"], true);
    assert!(document["content"]
        .as_str()
        .unwrap()
        .contains("read_only_search"));

    let denied = khem(&vault, &["brain", "read", &source_id, ".env"]);
    assert!(!denied.status.success());

    let pack = ok_json(&vault, &["brain", "pack", "show", &source_id]);
    assert_eq!(
        pack["pack"]["pack_id"],
        format!("pack_{}", source_id.trim_start_matches("src_"))
    );
    assert_eq!(pack["integrity_ok"], true);

    let packs = ok_json(&vault, &["brain", "pack", "list"]);
    assert_eq!(packs.as_array().unwrap().len(), 1);

    let disabled = ok_json(&vault, &["brain", "source", "disable", &source_id]);
    assert_eq!(disabled["enabled"], false);
    let empty = ok_json(&vault, &["brain", "search", "read_only_search"]);
    assert_eq!(empty["hits"].as_array().unwrap().len(), 0);
    let enabled = ok_json(&vault, &["brain", "source", "enable", &source_id]);
    assert_eq!(enabled["enabled"], true);

    let rebuild = ok_json(&vault, &["brain", "source", "rebuild", &source_id]);
    assert_eq!(rebuild["changed"], true);
    assert_eq!(rebuild["source"]["active_generation"], 2);

    let refused = khem(&vault, &["brain", "source", "remove", &source_id]);
    assert!(!refused.status.success(), "remove without --yes must fail");
    let removed = ok_json(&vault, &["brain", "source", "remove", &source_id, "--yes"]);
    assert_eq!(removed["source_id"], source_id.as_str());
    let remaining = ok_json(&vault, &["brain", "source", "list"]);
    assert_eq!(remaining.as_array().unwrap().len(), 0);
    // Vault directory was never initialized as a primary vault.
    assert!(!vault.join("vault.db").exists());
}

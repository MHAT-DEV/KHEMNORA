//! End-to-end tests for the renamed `khem` CLI binary.
//!
//! These run the actual executable that Cargo builds for the `khem` bin
//! target, so they prove Windows executable resolution and the preserved
//! command surface.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, OnceLock};

use tempfile::TempDir;

/// Serialize tests that create vaults: each one starts a real `khem` process
/// and writes a temporary SQLite database, so running them one at a time keeps
/// resource use predictable. Vault keys come from `TEST_MASTER_KEY`, not the
/// OS credential store.
fn vault_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Fixed master key for CLI test vaults: tests then never depend on (or
/// accumulate entries in) the machine's OS credential store.
const TEST_MASTER_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

fn khem() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_khem"));
    command.env("KHEMNORA_MASTER_KEY", TEST_MASTER_KEY);
    command
}

/// Makes the fixed test master key visible to in-process vault opens, and
/// removes it on drop so one test cannot leak it into another.
struct MasterKeyEnv;

impl MasterKeyEnv {
    fn set() -> Self {
        std::env::set_var("KHEMNORA_MASTER_KEY", TEST_MASTER_KEY);
        Self
    }
}

impl Drop for MasterKeyEnv {
    fn drop(&mut self) {
        std::env::remove_var("KHEMNORA_MASTER_KEY");
    }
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
fn cognitive_learning_utility_evolution_and_insights_commands_work() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let added = run(
        &vault,
        &[
            "--json",
            "mem",
            "add",
            "semantic",
            "Rust ownership prevents data races",
        ],
    );
    assert!(added.status.success(), "{}", stderr(&added));
    let memory: serde_json::Value = serde_json::from_str(&stdout(&added)).expect("memory json");
    let memory_id = memory["id"].as_str().expect("memory id");

    let searched = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "search",
            "rust ownership data races",
            "--project",
            "p1",
        ],
    );
    assert!(searched.status.success(), "{}", stderr(&searched));

    let label = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "learning",
            "label",
            memory_id,
            "--signal",
            "useful",
            "--project",
            "p1",
        ],
    );
    assert!(label.status.success(), "{}", stderr(&label));
    assert!(stdout(&label).contains("project:p1"), "{}", stdout(&label));

    let status = run(&vault, &["--json", "cognitive", "learning", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    assert!(stdout(&status).contains("settings"));

    let utility = run(
        &vault,
        &["--json", "cognitive", "utility", "show", memory_id],
    );
    assert!(utility.status.success(), "{}", stderr(&utility));
    assert!(stdout(&utility).contains("long_term"));

    let task = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "maintenance",
            "create",
            "--kind",
            "utility_recalculation",
            "--batch-size",
            "5",
            "--max-batches",
            "1",
        ],
    );
    assert!(task.status.success(), "{}", stderr(&task));
    let task: serde_json::Value = serde_json::from_str(&stdout(&task)).expect("task json");
    let task_id = task["id"].as_str().expect("task id");
    let ran = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "maintenance",
            "run",
            task_id,
            "--worker",
            "cli-test",
        ],
    );
    assert!(ran.status.success(), "{}", stderr(&ran));
    assert!(stdout(&ran).contains("completed"));

    let evolution = run(
        &vault,
        &["--json", "cognitive", "evolution", "run", "--limit", "20"],
    );
    assert!(evolution.status.success(), "{}", stderr(&evolution));
    assert!(stdout(&evolution).contains("completed"));

    let insights = run(&vault, &["--json", "cognitive", "insights"]);
    assert!(insights.status.success(), "{}", stderr(&insights));
    assert!(stdout(&insights).contains("most_useful"));

    let evaluated = run(&vault, &["--json", "cognitive", "learning", "evaluate"]);
    assert!(evaluated.status.success(), "{}", stderr(&evaluated));
    assert!(stdout(&evaluated).contains("baseline"));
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
    assert!(
        text.contains(&format!(
            "\"schema_version\": {}",
            khemnora_core::migrations::latest_version()
        )),
        "{text}"
    );
    let report = json(&status);
    assert_eq!(
        report["app_version"].as_str(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        report["supported_schema_version"].as_i64(),
        Some(khemnora_core::migrations::latest_version())
    );
    assert_eq!(report["database_is_newer"].as_bool(), Some(false));
    assert_eq!(report["rollback"]["automatic"].as_bool(), Some(false));
    assert_eq!(
        report["rollback"]["policy"].as_str(),
        Some("manual-verified-restore")
    );
    assert_eq!(report["restore"]["interrupted"].as_bool(), Some(false));
    assert!(report["pre_migration_backups"]
        .as_array()
        .is_some_and(Vec::is_empty));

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

    let after = run(&vault, &["--json", "recovery", "status"]);
    assert!(after.status.success(), "{}", stderr(&after));
    let after_report = json(&after);
    assert_eq!(
        after_report["restore"]["interrupted"].as_bool(),
        Some(false)
    );
    assert_eq!(
        after_report["restore"]["journal_present"].as_bool(),
        Some(false)
    );
    assert!(after_report["restore"]["preserved"]
        .as_array()
        .is_some_and(|items| !items.is_empty()));
    assert!(after_report["preserved"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["name"]
            .as_str()
            .is_some_and(|name| name.starts_with("khemnora.db.pre-restore-")))));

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
fn recovery_status_reports_an_interrupted_restore() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);
    let database = vault.join("khemnora.db");
    assert!(database.is_file());
    let preserved = vault.join("khemnora.db.pre-restore-interrupted-test");
    std::fs::rename(&database, &preserved).expect("preserve vault");
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = database.as_os_str().to_os_string();
        sidecar.push(suffix);
        let _ = std::fs::remove_file(Path::new(&sidecar));
    }
    let journal = vault.join("khemnora.db.restore-journal.json");
    std::fs::write(
        &journal,
        serde_json::json!({
            "schema": 1,
            "source": dir.path().join("backup.db").display().to_string(),
            "preserved": preserved.display().to_string(),
            "started_at": "2026-01-01T00:00:00Z",
        })
        .to_string(),
    )
    .expect("write journal");

    let status = run(&vault, &["--json", "recovery", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let report = json(&status);
    assert_eq!(report["initialized"].as_bool(), Some(false));
    assert_eq!(report["restore"]["interrupted"].as_bool(), Some(true));
    assert_eq!(report["restore"]["journal_present"].as_bool(), Some(true));
    let preserved_text = preserved.display().to_string();
    assert_eq!(
        report["restore"]["journal"]["preserved"].as_str(),
        Some(preserved_text.as_str())
    );
    assert!(report["preserved"].as_array().is_some_and(|items| items
        .iter()
        .any(|item| item["name"]
            .as_str()
            .is_some_and(|name| name == "khemnora.db.pre-restore-interrupted-test"))));
    assert!(
        !database.exists(),
        "read-only status must not create an empty vault"
    );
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
fn ann_commands_report_absence_and_require_confirmation() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let status = run(&vault, &["--json", "ann", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    assert!(
        stdout(&status).contains("\"present\": false"),
        "{}",
        stdout(&status)
    );

    let refused = run(&vault, &["ann", "drop"]);
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("--yes"), "{}", stderr(&refused));

    let dropped = run(&vault, &["ann", "drop", "--yes"]);
    assert!(dropped.status.success(), "{}", stderr(&dropped));

    let verify = run(&vault, &["ann", "verify"]);
    assert!(!verify.status.success(), "verify passed without an index");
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

#[test]
fn components_and_retrieval_benchmark_are_inspectable() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let components = run(&vault, &["--json", "components", "status"]);
    assert!(components.status.success(), "{}", stderr(&components));
    let report: serde_json::Value =
        serde_json::from_str(&stdout(&components)).expect("components json");
    assert_eq!(report["schema_version"], report["latest_schema_version"]);
    assert!(report["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|component| component["id"] == "vault_database"));

    let refreshed = run(&vault, &["--json", "components", "status", "--refresh"]);
    assert!(refreshed.status.success(), "{}", stderr(&refreshed));

    let benchmark = run(&vault, &["--json", "benchmark"]);
    assert!(benchmark.status.success(), "{}", stderr(&benchmark));
    let value: serde_json::Value =
        serde_json::from_str(&stdout(&benchmark)).expect("benchmark json");
    assert_eq!(value["mode"], "hybrid");
    assert!(value["overall"]["recall_at_10"].as_f64().unwrap() > 0.0);
    assert!(value["overall"]["precision_at_5"].as_f64().unwrap() >= 0.0);
    assert!(value["overall"]["ndcg_at_10"].as_f64().unwrap() >= 0.0);
    assert!(value["by_language"]["th"].is_object());

    let diversified = run(
        &vault,
        &["--json", "benchmark", "--deduplicate", "--diversify"],
    );
    assert!(diversified.status.success(), "{}", stderr(&diversified));
    let value: serde_json::Value =
        serde_json::from_str(&stdout(&diversified)).expect("benchmark json");
    assert_eq!(value["options"]["deduplicate"], true);
    assert_eq!(value["options"]["diversify"], true);
    assert_eq!(value["overall"]["duplicate_retrieval_rate"], 0.0);

    let lexical = run(&vault, &["--json", "benchmark", "--mode", "lexical"]);
    assert!(lexical.status.success(), "{}", stderr(&lexical));
    let value: serde_json::Value = serde_json::from_str(&stdout(&lexical)).expect("benchmark json");
    assert_eq!(value["mode"], "lexical");

    // Repeated runs report spread; the hashing embedder is deterministic.
    let repeated = run(&vault, &["--json", "benchmark", "--repeat", "2"]);
    assert!(repeated.status.success(), "{}", stderr(&repeated));
    let value: serde_json::Value =
        serde_json::from_str(&stdout(&repeated)).expect("repeated benchmark json");
    assert_eq!(value["runs"].as_array().unwrap().len(), 2);
    assert_eq!(value["variance"]["runs"], 2);
    assert_eq!(
        value["variance"]["overall_recall_at_10"]["min"],
        value["variance"]["overall_recall_at_10"]["max"]
    );

    let rejected = run(&vault, &["benchmark", "--repeat", "0"]);
    assert!(!rejected.status.success());

    // The harder corpus is a separate benchmark with its own name and size.
    let paraphrase = run(&vault, &["--json", "benchmark", "--corpus", "paraphrase"]);
    assert!(paraphrase.status.success(), "{}", stderr(&paraphrase));
    let value: serde_json::Value =
        serde_json::from_str(&stdout(&paraphrase)).expect("paraphrase benchmark json");
    assert!(value["benchmark"].as_str().unwrap().contains("paraphrase"));
    assert_eq!(value["overall"]["queries"], 23);

    let misses = run(
        &vault,
        &["benchmark", "--corpus", "paraphrase", "--show-misses"],
    );
    assert!(misses.status.success(), "{}", stderr(&misses));
    assert!(stdout(&misses).contains("queries:"), "{}", stdout(&misses));

    let unknown = run(&vault, &["benchmark", "--corpus", "nope"]);
    assert!(!unknown.status.success());

    // A saved report is a regression baseline; a lowered group score fails.
    let baseline_path = dir.path().join("benchmark-baseline.json");
    let baseline = run(&vault, &["--json", "benchmark"]);
    assert!(baseline.status.success(), "{}", stderr(&baseline));
    std::fs::write(&baseline_path, stdout(&baseline)).expect("write baseline");
    let clean = run(
        &vault,
        &["benchmark", "--baseline", baseline_path.to_str().unwrap()],
    );
    assert!(clean.status.success(), "{}", stderr(&clean));

    let mut tampered: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&baseline_path).unwrap()).unwrap();
    tampered["by_language"]["th"]["recall_at_10"] = serde_json::json!(1.1);
    std::fs::write(&baseline_path, serde_json::to_string(&tampered).unwrap()).unwrap();
    let regressed = run(
        &vault,
        &["benchmark", "--baseline", baseline_path.to_str().unwrap()],
    );
    assert!(!regressed.status.success());
    assert!(
        stderr(&regressed).contains("REGRESSION"),
        "{}",
        stderr(&regressed)
    );
}

#[test]
fn ai_provider_status_explains_when_no_model_is_configured() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let status = run(&vault, &["ai", "provider"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("provider: none"), "{text}");
    assert!(text.contains("no AI provider configured"), "{text}");

    let enrich = run(&vault, &["ai", "enrich", "mem_missing"]);
    assert!(!enrich.status.success());
    assert!(stderr(&enrich).contains("no AI provider configured"));
}

#[test]
fn concurrent_cli_writers_and_reader_share_one_vault() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let mut handles = Vec::new();
    for worker in 0..3 {
        let vault = vault.clone();
        handles.push(std::thread::spawn(move || {
            for index in 0..4 {
                let content = format!("worker {worker} memory {index}");
                let output = run(&vault, &["mem", "add", "semantic", &content]);
                assert!(
                    output.status.success(),
                    "writer {worker}/{index}: {}",
                    stderr(&output)
                );
            }
        }));
    }
    let reader_vault = vault.clone();
    handles.push(std::thread::spawn(move || {
        for _ in 0..6 {
            let output = run(&reader_vault, &["mem", "search", "memory"]);
            assert!(output.status.success(), "reader: {}", stderr(&output));
        }
    }));
    for handle in handles {
        handle.join().expect("thread");
    }

    let listed = run(&vault, &["--json", "mem", "list", "--limit", "100"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    let value: serde_json::Value = serde_json::from_str(&stdout(&listed)).expect("list json");
    assert_eq!(value.as_array().expect("array").len(), 12);

    let verified = run(&vault, &["vault", "verify"]);
    assert!(verified.status.success(), "{}", stderr(&verified));
}

#[test]
fn concurrent_updates_to_one_memory_keep_one_winner_and_history() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));
    let added = run(&vault, &["--json", "mem", "add", "semantic", "shared fact"]);
    assert!(added.status.success(), "{}", stderr(&added));
    let memory: serde_json::Value = serde_json::from_str(&stdout(&added)).expect("memory json");
    let id = memory["id"].as_str().expect("id").to_string();
    let revision = memory["revision"].as_i64().expect("revision");

    let mut handles = Vec::new();
    for writer in 0..3 {
        let vault = vault.clone();
        let id = id.clone();
        let revision = revision.to_string();
        handles.push(std::thread::spawn(move || {
            run(
                &vault,
                &[
                    "--json",
                    "mem",
                    "update",
                    &id,
                    "--content",
                    &format!("shared fact, writer {writer}"),
                    "--expected-revision",
                    &revision,
                ],
            )
            .status
            .success()
        }));
    }
    let outcomes: Vec<bool> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    let winners = outcomes.into_iter().filter(|success| *success).count();
    assert_eq!(winners, 1, "exactly one stale-checked update may win");

    let fetched = run(&vault, &["--json", "mem", "get", &id]);
    assert!(fetched.status.success(), "{}", stderr(&fetched));
    let memory: serde_json::Value = serde_json::from_str(&stdout(&fetched)).expect("memory json");
    assert_eq!(memory["memory"]["revision"].as_i64().unwrap(), revision + 1);
    let revisions = run(&vault, &["--json", "mem", "revisions", &id]);
    assert!(revisions.status.success(), "{}", stderr(&revisions));
    let revisions: serde_json::Value =
        serde_json::from_str(&stdout(&revisions)).expect("revisions json");
    assert_eq!(revisions.as_array().expect("array").len(), 2);
}

#[test]
fn knowledge_claim_scan_and_consolidation_round_trip() {
    use serde_json::Value;

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let add_memory = |content: &str| -> String {
        let output = run(&vault, &["--json", "mem", "add", "semantic", content]);
        assert!(output.status.success(), "{}", stderr(&output));
        let value: Value = serde_json::from_str(&stdout(&output)).expect("memory json");
        value["id"].as_str().expect("memory id").to_string()
    };
    let target = add_memory("Acme employs 120 people");
    let member = add_memory("Acme headcount is 120");

    let claim = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "claim",
            "add",
            "Acme",
            "employees",
            "120",
            "--memory",
            &target,
            "--number",
            "120",
            "--unit",
            "people",
            "--valid-from",
            "2024-01-01T00:00:00Z",
            "--valid-to",
            "2025-01-01T00:00:00Z",
        ],
    );
    assert!(claim.status.success(), "{}", stderr(&claim));
    assert!(stdout(&claim).contains("Acme"));

    let claims = run(
        &vault,
        &["--json", "knowledge", "claim", "list", "--memory", &target],
    );
    assert!(claims.status.success(), "{}", stderr(&claims));
    assert!(stdout(&claims).contains("employees"));

    let scan = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "scan",
            "--persist",
            "--limit",
            "10",
            "--near-threshold",
            "0.4",
        ],
    );
    assert!(scan.status.success(), "{}", stderr(&scan));
    assert!(stdout(&scan).contains("persisted"));

    let preview = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "consolidate",
            "preview",
            &target,
            &member,
        ],
    );
    assert!(preview.status.success(), "{}", stderr(&preview));
    assert!(stdout(&preview).contains("reversible"));

    let proposal = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "consolidate",
            "propose",
            &target,
            &member,
            "--rationale",
            "same fact",
        ],
    );
    assert!(proposal.status.success(), "{}", stderr(&proposal));
    let proposal: Value = serde_json::from_str(&stdout(&proposal)).expect("proposal json");
    let proposal_id = proposal["id"].as_str().expect("proposal id");

    let review = run(
        &vault,
        &["knowledge", "proposal", "review", proposal_id, "--approve"],
    );
    assert!(review.status.success(), "{}", stderr(&review));
    let applied = run(
        &vault,
        &["--json", "knowledge", "proposal", "apply", proposal_id],
    );
    assert!(applied.status.success(), "{}", stderr(&applied));
    assert!(stdout(&applied).contains("\"applied\""));
    let reverted = run(
        &vault,
        &["--json", "knowledge", "proposal", "revert", proposal_id],
    );
    assert!(reverted.status.success(), "{}", stderr(&reverted));
    assert!(stdout(&reverted).contains("\"reverted\""));

    let history = run(
        &vault,
        &["--json", "knowledge", "proposal", "history", proposal_id],
    );
    assert!(history.status.success(), "{}", stderr(&history));
    assert!(stdout(&history).contains("memory_merge"));
    assert!(stdout(&history).contains("memory_merge_revert"));

    let job = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "job",
            "create",
            "--kind",
            "integrity_scan",
            "--batch-size",
            "10",
            "--max-batches",
            "1",
        ],
    );
    assert!(job.status.success(), "{}", stderr(&job));
    let job: Value = serde_json::from_str(&stdout(&job)).expect("job json");
    let job_id = job["id"].as_str().expect("job id");
    let ran = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "job",
            "run",
            job_id,
            "--max-batches",
            "1",
        ],
    );
    assert!(ran.status.success(), "{}", stderr(&ran));
    let ran_text = stdout(&ran);
    assert!(
        ran_text.contains("paused") || ran_text.contains("completed"),
        "{ran_text}"
    );
}

#[test]
fn claim_history_undo_and_pair_explanation_round_trip() {
    use serde_json::Value;

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    assert!(run(&vault, &["init"]).status.success());

    let add_claim = |object: &str, from: &str| -> String {
        let output = run(
            &vault,
            &[
                "--json",
                "knowledge",
                "claim",
                "add",
                "Bangkok",
                "population",
                object,
                "--valid-from",
                from,
            ],
        );
        assert!(output.status.success(), "{}", stderr(&output));
        let value: Value = serde_json::from_str(&stdout(&output)).expect("claim json");
        value["id"].as_str().expect("claim id").to_string()
    };
    let first = add_claim("8 million", "2020-01-01T00:00:00Z");
    let second = add_claim("9 million", "2024-01-01T00:00:00Z");

    let superseded = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "claim",
            "supersede",
            &first,
            &second,
            "--note",
            "new census",
        ],
    );
    assert!(superseded.status.success(), "{}", stderr(&superseded));

    let history = run(&vault, &["--json", "knowledge", "claim", "history", &first]);
    assert!(history.status.success(), "{}", stderr(&history));
    let history: Value = serde_json::from_str(&stdout(&history)).expect("history json");
    assert_eq!(history.as_array().map(Vec::len), Some(2), "{history}");

    let explained = run(
        &vault,
        &["--json", "knowledge", "claim", "explain", &first, &second],
    );
    assert!(explained.status.success(), "{}", stderr(&explained));
    let explained: Value = serde_json::from_str(&stdout(&explained)).expect("explain json");
    assert_eq!(
        explained["relation"].as_str(),
        Some("supersedes"),
        "{explained}"
    );

    let undone = run(
        &vault,
        &[
            "--json",
            "knowledge",
            "claim",
            "undo-supersede",
            &first,
            "--note",
            "wrong correction",
        ],
    );
    assert!(undone.status.success(), "{}", stderr(&undone));
    let undone: Value = serde_json::from_str(&stdout(&undone)).expect("undo json");
    assert_eq!(undone["status"].as_str(), Some("asserted"), "{undone}");

    // The undone correction is still inspectable from the other side.
    let history = run(
        &vault,
        &["--json", "knowledge", "claim", "history", &second],
    );
    assert!(history.status.success(), "{}", stderr(&history));
    let history: Value = serde_json::from_str(&stdout(&history)).expect("history json");
    assert_eq!(history.as_array().map(Vec::len), Some(2), "{history}");

    let entity = run(
        &vault,
        &[
            "--json",
            "entity",
            "add",
            "Acme Corporation",
            "--type",
            "organization",
        ],
    );
    assert!(entity.status.success(), "{}", stderr(&entity));
    let entity: Value = serde_json::from_str(&stdout(&entity)).expect("entity json");
    let entity_id = entity["id"].as_str().expect("entity id");

    let added = run(
        &vault,
        &[
            "knowledge",
            "entity",
            "alias-add",
            entity_id,
            "ACME",
            "--kind",
            "abbreviation",
        ],
    );
    assert!(added.status.success(), "{}", stderr(&added));
    let listed = run(
        &vault,
        &["--json", "knowledge", "entity", "alias-list", entity_id],
    );
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert!(stdout(&listed).contains("ACME"), "{}", stdout(&listed));
    let removed = run(
        &vault,
        &["knowledge", "entity", "alias-remove", entity_id, "ACME"],
    );
    assert!(removed.status.success(), "{}", stderr(&removed));
    assert!(stdout(&removed).contains("removed"), "{}", stdout(&removed));
    let listed = run(
        &vault,
        &["--json", "knowledge", "entity", "alias-list", entity_id],
    );
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert!(!stdout(&listed).contains("ACME"), "{}", stdout(&listed));
}

#[test]
fn embeddings_status_and_models_work_without_a_model() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    assert!(run(&vault, &["init"]).status.success());

    let status = run(&vault, &["--json", "embeddings", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("\"provider\": \"hashing\""), "{text}");
    assert!(text.contains("\"pending\": 0"), "{text}");

    let models = run(&vault, &["embeddings", "models"]);
    assert!(models.status.success(), "{}", stderr(&models));
    let text = stdout(&models);
    assert!(text.contains("nomic-embed-text-v1.5"), "{text}");
    assert!(text.contains("multilingual-e5-small"), "{text}");
    assert!(text.contains("(none)"), "{text}");
}

#[test]
fn search_modes_round_trip() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    assert!(run(&vault, &["init"]).status.success());
    assert!(run(
        &vault,
        &[
            "mem",
            "add",
            "semantic",
            "Bangkok is the capital of Thailand"
        ]
    )
    .status
    .success());

    for mode in ["hybrid", "lexical", "semantic"] {
        let output = run(&vault, &["search", "capital of Thailand", "--mode", mode]);
        assert!(output.status.success(), "{mode}: {}", stderr(&output));
        assert!(
            stdout(&output).contains("Bangkok"),
            "{mode}: {}",
            stdout(&output)
        );
    }

    let explained = run(&vault, &["search", "capital of Thailand", "--explain"]);
    assert!(explained.status.success(), "{}", stderr(&explained));
    let text = stdout(&explained);
    assert!(text.contains("why:"), "{text}");
    assert!(text.contains("fused score"), "{text}");

    let bad = run(&vault, &["search", "anything", "--mode", "telepathic"]);
    assert!(!bad.status.success());
    assert!(
        stderr(&bad).contains("unknown search mode"),
        "{}",
        stderr(&bad)
    );
}

#[test]
fn memory_export_and_import_round_trip_between_vaults() {
    use serde_json::Value;

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let source = dir.path().join("source");
    let target = dir.path().join("target");
    let file = dir.path().join("memories.json");
    assert!(run(&source, &["init"]).status.success());
    assert!(run(&target, &["init"]).status.success());
    let added = run(
        &source,
        &[
            "mem",
            "add",
            "semantic",
            "Back up before upgrading the database",
            "--tag",
            "ops",
        ],
    );
    assert!(added.status.success(), "{}", stderr(&added));

    let exported = run(
        &source,
        &["--json", "export", "--to", file.to_str().unwrap()],
    );
    assert!(exported.status.success(), "{}", stderr(&exported));
    let exported: Value = serde_json::from_str(&stdout(&exported)).expect("export json");
    assert_eq!(exported["memories"], 1);

    // An export never overwrites an existing file.
    let again = run(&source, &["export", "--to", file.to_str().unwrap()]);
    assert!(!again.status.success());

    let dry = run(
        &target,
        &[
            "--json",
            "import",
            "--from",
            file.to_str().unwrap(),
            "--dry-run",
        ],
    );
    assert!(dry.status.success(), "{}", stderr(&dry));
    let dry: Value = serde_json::from_str(&stdout(&dry)).expect("dry json");
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["imported_memories"], 1);
    let empty = run(&target, &["mem", "list"]);
    assert!(empty.status.success());
    assert!(!stdout(&empty).contains("Back up before upgrading"));

    let imported = run(
        &target,
        &["--json", "import", "--from", file.to_str().unwrap()],
    );
    assert!(imported.status.success(), "{}", stderr(&imported));
    let imported: Value = serde_json::from_str(&stdout(&imported)).expect("import json");
    assert_eq!(imported["imported_memories"], 1);
    let listed = run(&target, &["mem", "list"]);
    assert!(listed.status.success());
    assert!(stdout(&listed).contains("Back up before upgrading"));

    let duplicate = run(
        &target,
        &["--json", "import", "--from", file.to_str().unwrap()],
    );
    assert!(duplicate.status.success(), "{}", stderr(&duplicate));
    let duplicate: Value = serde_json::from_str(&stdout(&duplicate)).expect("duplicate json");
    assert_eq!(duplicate["imported_memories"], 0);
    assert_eq!(duplicate["duplicate_memories"], 1);

    let missing = run(&target, &["import", "--from", "does-not-exist.json"]);
    assert!(!missing.status.success());
    assert!(
        stderr(&missing).contains("cannot read"),
        "{}",
        stderr(&missing)
    );
}

#[test]
fn embeddings_prune_requires_confirmation() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    assert!(run(&vault, &["init"]).status.success());

    let refused = run(&vault, &["embeddings", "prune"]);
    assert!(!refused.status.success());
    assert!(stderr(&refused).contains("--yes"), "{}", stderr(&refused));
}

#[test]
fn cognitive_status_working_and_context_round_trip() {
    use serde_json::Value;

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let status = run(&vault, &["--json", "cognitive", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("\"memories_by_layer\""), "{text}");
    assert!(text.contains("\"working_sessions_active\": 0"), "{text}");

    let created = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "working",
            "create",
            "--goal",
            "test the cognitive CLI",
            "--agent",
            "test-agent",
            "--ttl-minutes",
            "30",
        ],
    );
    assert!(created.status.success(), "{}", stderr(&created));
    let session: Value = serde_json::from_str(&stdout(&created)).expect("session json");
    let session_id = session["id"].as_str().expect("session id").to_string();
    assert_eq!(session["status"], "active");

    let listed = run(&vault, &["--json", "cognitive", "working", "list"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert!(stdout(&listed).contains(&session_id), "{}", stdout(&listed));

    let added = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "working",
            "add",
            &session_id,
            "--role",
            "goal",
            "--content",
            "finish the cognitive CLI",
            "--importance",
            "0.9",
            "--pinned",
        ],
    );
    assert!(added.status.success(), "{}", stderr(&added));

    let context = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "working",
            "context",
            &session_id,
            "--budget",
            "200",
        ],
    );
    assert!(context.status.success(), "{}", stderr(&context));
    let context: Value = serde_json::from_str(&stdout(&context)).expect("context json");
    assert_eq!(context["items"][0]["role"], "goal");
    assert!(context["tokens_used"].as_u64().expect("tokens") <= 200);

    let closed = run(&vault, &["cognitive", "working", "close", &session_id]);
    assert!(closed.status.success(), "{}", stderr(&closed));
}

#[test]
fn cognitive_score_get_and_set_round_trip() {
    use serde_json::Value;

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let get = run(&vault, &["--json", "cognitive", "score", "get"]);
    assert!(get.status.success(), "{}", stderr(&get));
    let original: Value = serde_json::from_str(&stdout(&get)).expect("weights json");
    assert!(original["novelty"].as_f64().expect("novelty") > 0.0);

    let set = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "score",
            "set",
            "--goal",
            "0.33",
            "--contradiction",
            "0.04",
        ],
    );
    assert!(set.status.success(), "{}", stderr(&set));
    let updated: Value = serde_json::from_str(&stdout(&set)).expect("updated json");
    assert_eq!(updated["goal_relevance"].as_f64(), Some(0.33));
    assert_eq!(updated["contradiction_risk"].as_f64(), Some(0.04));

    let get = run(&vault, &["--json", "cognitive", "score", "get"]);
    assert!(get.status.success(), "{}", stderr(&get));
    let stored: Value = serde_json::from_str(&stdout(&get)).expect("stored json");
    assert_eq!(stored["goal_relevance"].as_f64(), Some(0.33));
    assert_eq!(stored["novelty"], original["novelty"]);

    let from_json = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "score",
            "set",
            "--json-weights",
            "{\"long_term_usefulness\":0.2}",
        ],
    );
    assert!(from_json.status.success(), "{}", stderr(&from_json));
    let get = run(&vault, &["--json", "cognitive", "score", "get"]);
    let stored: Value = serde_json::from_str(&stdout(&get)).expect("json weights");
    assert_eq!(stored["long_term_usefulness"].as_f64(), Some(0.2));

    let invalid = run(&vault, &["cognitive", "score", "set", "--novelty=-1"]);
    assert!(!invalid.status.success());
}

#[test]
fn cognitive_limits_and_maintenance_round_trip() {
    use serde_json::Value;

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    let init = run(&vault, &["init"]);
    assert!(init.status.success(), "{}", stderr(&init));

    let set = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "limits",
            "set",
            "--scope-kind",
            "agent",
            "--scope-id",
            "agent-a",
            "--creations-per-hour",
            "5",
            "--proposals-per-hour",
            "7",
            "--working-sessions",
            "2",
            "--reflection-proposals",
            "3",
            "--events-per-run",
            "9",
            "--max-auto-importance",
            "0.6",
            "--protect-layer",
            "semantic",
            "--protect-layer",
            "procedural",
        ],
    );
    assert!(set.status.success(), "{}", stderr(&set));
    let set: Value = serde_json::from_str(&stdout(&set)).expect("limits json");
    assert_eq!(set["max_creations_per_hour"].as_i64(), Some(5));
    let kinds = set["protected_kinds"].as_array().expect("protected kinds");
    assert!(kinds.contains(&Value::from("semantic")), "{kinds:?}");
    assert!(kinds.contains(&Value::from("procedural")), "{kinds:?}");

    let get = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "limits",
            "get",
            "--scope-kind",
            "agent",
            "--scope-id",
            "agent-a",
        ],
    );
    assert!(get.status.success(), "{}", stderr(&get));
    let get: Value = serde_json::from_str(&stdout(&get)).expect("limits get json");
    assert_eq!(get["scope"]["id"], "agent-a");
    assert_eq!(get["max_proposals_per_hour"].as_i64(), Some(7));

    let list = run(&vault, &["--json", "cognitive", "limits", "list"]);
    assert!(list.status.success(), "{}", stderr(&list));
    let list: Value = serde_json::from_str(&stdout(&list)).expect("limits list json");
    assert!(
        list.as_array()
            .expect("array")
            .iter()
            .any(|entry| entry["scope"]["id"] == "agent-a"),
        "{list}"
    );

    let created = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "maintenance",
            "create",
            "--kind",
            "duplicate_scan",
            "--batch-size",
            "10",
            "--max-batches",
            "1",
            "--payload",
            "{}",
            "--agent",
            "test-agent",
        ],
    );
    assert!(created.status.success(), "{}", stderr(&created));
    let created: Value = serde_json::from_str(&stdout(&created)).expect("task json");
    let task_id = created["id"].as_str().expect("task id").to_string();
    assert_eq!(created["kind"], "duplicate_scan");
    assert_eq!(created["status"], "pending");

    let listed = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "maintenance",
            "list",
            "--status",
            "pending",
        ],
    );
    assert!(listed.status.success(), "{}", stderr(&listed));
    let listed: Value = serde_json::from_str(&stdout(&listed)).expect("tasks json");
    assert!(
        listed
            .as_array()
            .expect("array")
            .iter()
            .any(|task| task["id"] == task_id.as_str()),
        "{listed}"
    );

    let ran = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "maintenance",
            "run",
            task_id.as_str(),
            "--worker",
            "test-worker",
        ],
    );
    assert!(ran.status.success(), "{}", stderr(&ran));
    let ran: Value = serde_json::from_str(&stdout(&ran)).expect("run json");
    assert_eq!(ran["task_id"], task_id.as_str());

    let cancelled = run(
        &vault,
        &[
            "--json",
            "cognitive",
            "maintenance",
            "cancel",
            task_id.as_str(),
            "--agent",
            "test-agent",
        ],
    );
    assert!(
        !cancelled.status.success(),
        "completed task cannot be cancelled"
    );
}

// ------------------------------------------------------------ notifications

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_str(&stdout(output))
        .unwrap_or_else(|error| panic!("invalid json: {error}\n{}", stdout(output)))
}

fn notifications(vault: &Path) -> Vec<serde_json::Value> {
    let output = run(vault, &["--json", "notif", "list", "--limit", "200"]);
    assert!(output.status.success(), "{}", stderr(&output));
    json(&output).as_array().cloned().unwrap_or_default()
}

fn has_notification(vault: &Path, needle: &str) -> bool {
    notifications(vault)
        .iter()
        .any(|entry| entry["title"].as_str().unwrap_or_default().contains(needle))
}

fn init_vault(vault: &Path) {
    let output = run(vault, &["init"]);
    assert!(output.status.success(), "{}", stderr(&output));
}

/// Serve one fixed body over HTTP and return its URL and join handle.
fn local_file_server(body: &'static [u8]) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buffer = [0u8; 2048];
            let _ = stream.read(&mut buffer);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    (format!("http://{address}/model.gguf"), handle)
}

#[test]
fn backup_notification_is_durable_and_managed_from_the_cli() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);
    run(&vault, &["mem", "add", "semantic", "backup source"]);

    let backup = dir.path().join("snapshot.db");
    let output = run(&vault, &["backup", "--to", backup.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(has_notification(&vault, "Vault backup completed"));

    let entries = notifications(&vault);
    let entry = entries
        .iter()
        .find(|entry| entry["title"] == "Vault backup completed")
        .expect("backup entry");
    let id = entry["id"].as_str().expect("id").to_string();

    // Each command below is a separate process, so this is also a restart test.
    let read = run(&vault, &["notif", "read", &id]);
    assert!(read.status.success(), "{}", stderr(&read));
    let summary = run(&vault, &["--json", "notif", "summary"]);
    assert_eq!(json(&summary)["unread"], 0);

    let dismissed = run(&vault, &["notif", "dismiss", &id]);
    assert!(dismissed.status.success(), "{}", stderr(&dismissed));
    assert!(!notifications(&vault)
        .iter()
        .any(|entry| entry["id"] == id.as_str()));

    let restored = run(&vault, &["notif", "restore", &id]);
    assert!(restored.status.success(), "{}", stderr(&restored));
    assert!(notifications(&vault)
        .iter()
        .any(|entry| entry["id"] == id.as_str()));
}

#[test]
fn failed_backup_is_notified() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);

    // A backup destination that already exists is refused.
    let existing = dir.path().join("already.db");
    std::fs::write(&existing, b"not a vault").unwrap();
    let output = run(&vault, &["backup", "--to", existing.to_str().unwrap()]);
    assert!(!output.status.success());
    assert!(has_notification(&vault, "Vault backup failed"));
}

#[test]
fn restore_reports_completion_in_the_restored_vault() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);
    run(&vault, &["mem", "add", "semantic", "kept in the backup"]);
    let backup = dir.path().join("snapshot.db");
    let output = run(&vault, &["backup", "--to", backup.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));
    // Written after the backup and therefore gone after the restore.
    run(
        &vault,
        &["mem", "add", "semantic", "written after the backup"],
    );

    let output = run(
        &vault,
        &["restore", "--from", backup.to_str().unwrap(), "--yes"],
    );
    assert!(output.status.success(), "{}", stderr(&output));

    // The restored database is the backup snapshot, which predates its own
    // backup notification; the restore entry is written after it.
    assert!(has_notification(&vault, "Vault restored"));
    let listed = run(&vault, &["--json", "mem", "list"]);
    let memories = json(&listed);
    assert_eq!(memories.as_array().unwrap().len(), 1);
    assert!(stdout(&listed).contains("kept in the backup"));
}

#[test]
fn restore_carries_unresolved_critical_notifications() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);
    run(&vault, &["mem", "add", "semantic", "before the backup"]);
    let backup = dir.path().join("snapshot.db");
    let output = run(&vault, &["backup", "--to", backup.to_str().unwrap()]);
    assert!(output.status.success(), "{}", stderr(&output));

    // A critical entry written after the snapshot exists only in the current
    // vault; the restore must carry it into the restored database.
    {
        let _key = MasterKeyEnv::set();
        let config = khemnora_core::Config::load(Some(vault.clone())).unwrap();
        let (mut store, _) = khemnora_core::vault::open_session(&config).unwrap();
        store
            .notify(
                &khemnora_core::NewNotification::new(
                    khemnora_core::NotificationCategory::Security,
                    "security.violation",
                    khemnora_core::NotificationSeverity::Critical,
                    "Permission violation before restore",
                )
                .message("An agent exceeded its capabilities.")
                .source("mcp"),
            )
            .unwrap();
    }

    let output = run(
        &vault,
        &["restore", "--from", backup.to_str().unwrap(), "--yes"],
    );
    assert!(output.status.success(), "{}", stderr(&output));

    let entries = notifications(&vault);
    assert!(
        entries.iter().any(|entry| {
            entry["title"] == "Permission violation before restore"
                && entry["severity"] == "critical"
        }),
        "critical entry was not carried: {entries:?}"
    );
    assert!(has_notification(&vault, "Vault restored"));
}

#[test]
fn failed_restore_is_notified_and_the_vault_stays_usable() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);
    run(&vault, &["mem", "add", "semantic", "still here"]);

    let garbage = dir.path().join("garbage.db");
    std::fs::write(&garbage, b"this is not a sqlite vault").unwrap();
    let output = run(
        &vault,
        &["restore", "--from", garbage.to_str().unwrap(), "--yes"],
    );
    assert!(!output.status.success());
    assert!(has_notification(&vault, "Vault restore failed"));

    let stats = run(&vault, &["stats"]);
    assert!(
        stats.status.success(),
        "vault must stay usable: {}",
        stderr(&stats)
    );
}

#[test]
fn model_download_notifies_completion_without_progress_spam() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);

    let body: &'static [u8] = b"GGUF controlled download for the notification test";
    let (url, handle) = local_file_server(body);
    let output = run(&vault, &["embeddings", "pull", "test-model", "--url", &url]);
    handle.join().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let model = vault.join("models").join("model.gguf");
    assert!(model.is_file(), "downloaded file missing");
    assert_eq!(std::fs::read(&model).unwrap(), body);

    let titles: Vec<String> = notifications(&vault)
        .iter()
        .filter_map(|entry| entry["title"].as_str())
        .filter(|title| title.contains("Model download"))
        .map(str::to_string)
        .collect();
    assert_eq!(titles, vec!["Model downloaded".to_string()], "{titles:?}");
}

fn run_with_env(vault: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = khem();
    command.arg("--vault").arg(vault).args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    command.output().expect("run khem")
}

#[test]
fn hugging_face_discovery_and_confirmed_download_work_through_the_cli() {
    use std::io::{Read, Write};

    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);

    let model_bytes: &[u8] = b"GGUF cli model payload";
    let details = serde_json::json!({
        "id": "acme/embed",
        "author": "acme",
        "pipeline_tag": "feature-extraction",
        "tags": ["gguf", "license:mit"],
        "downloads": 7,
        "siblings": [{"rfilename": "model.gguf", "size": model_bytes.len()}]
    });
    let search = serde_json::json!([details]).to_string();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut buffer = [0u8; 4096];
            let read = stream.read(&mut buffer).unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]);
            let path = request.lines().next().unwrap_or_default();
            let body: Vec<u8> = if path.contains("/resolve/main/") {
                model_bytes.to_vec()
            } else if path.contains("/api/models/acme/embed") {
                details.to_string().into_bytes()
            } else {
                search.clone().into_bytes()
            };
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
        }
    });
    let endpoint = format!("http://{address}");
    let env = [("KHEMNORA_HF_ENDPOINT", endpoint.as_str())];

    let search_output = run_with_env(
        &vault,
        &["--json", "embeddings", "search", "embedding"],
        &env,
    );
    assert!(search_output.status.success(), "{}", stderr(&search_output));
    let found = json(&search_output);
    assert_eq!(found[0]["id"], "acme/embed");

    let show_output = run_with_env(
        &vault,
        &["--json", "embeddings", "show", "acme/embed"],
        &env,
    );
    assert!(show_output.status.success(), "{}", stderr(&show_output));
    assert_eq!(json(&show_output)["files"][0]["name"], "model.gguf");

    // Without --yes nothing is downloaded.
    let refused = run_with_env(&vault, &["embeddings", "download", "acme/embed"], &env);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("nothing was downloaded"),
        "{}",
        stderr(&refused)
    );
    assert!(!vault.join("models").join("model.gguf").exists());

    // Explicit consent downloads and verifies the file.
    let downloaded = run_with_env(
        &vault,
        &[
            "embeddings",
            "download",
            "acme/embed",
            "--file",
            "model.gguf",
            "--yes",
        ],
        &env,
    );
    assert!(downloaded.status.success(), "{}", stderr(&downloaded));
    let model = vault.join("models").join("model.gguf");
    assert_eq!(std::fs::read(&model).unwrap(), model_bytes);
    assert!(has_notification(&vault, "Model downloaded"));
}

#[test]
fn failed_model_download_is_notified() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);

    // A bound then released port refuses the connection immediately.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let output = run(
        &vault,
        &[
            "embeddings",
            "pull",
            "test-model",
            "--url",
            &format!("http://{address}/model.gguf"),
        ],
    );
    assert!(!output.status.success());
    assert!(has_notification(&vault, "Model download failed"));
}

#[test]
fn generation_reports_status_and_rejects_missing_or_invalid_configuration() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);

    let status = run(&vault, &["--json", "generation", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let value = json(&status);
    assert!(
        value["backend"]
            .as_str()
            .unwrap_or_default()
            .contains("llama.cpp"),
        "{value}"
    );
    assert!(value["model"].is_null());
    let acceleration = value["hardware"]["acceleration"]
        .as_str()
        .unwrap_or_default();
    assert!(
        ["cpu", "cuda", "vulkan", "metal"].contains(&acceleration),
        "{value}"
    );

    let no_model = run(&vault, &["generation", "run", "Hello"]);
    assert!(!no_model.status.success());
    assert!(
        stderr(&no_model).contains("no generation model selected"),
        "{}",
        stderr(&no_model)
    );

    // Invalid settings are rejected before any model is touched.
    let invalid = run(
        &vault,
        &["generation", "run", "--temperature", "9", "Hello"],
    );
    assert!(!invalid.status.success());
    assert!(
        stderr(&invalid).contains("temperature"),
        "{}",
        stderr(&invalid)
    );

    let verify = run(&vault, &["generation", "verify"]);
    assert!(!verify.status.success());
    assert!(
        stderr(&verify).contains("no generation model selected"),
        "{}",
        stderr(&verify)
    );
}

#[test]
#[ignore = "needs KHEMNORA_TEST_GEN_MODEL pointing at a generation GGUF"]
fn generation_runs_real_inference_and_verifies_the_model() {
    let Ok(model) = std::env::var("KHEMNORA_TEST_GEN_MODEL") else {
        eprintln!("KHEMNORA_TEST_GEN_MODEL is not set");
        return;
    };
    if !Path::new(&model).is_file() {
        eprintln!("KHEMNORA_TEST_GEN_MODEL does not point at a file");
        return;
    }
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init_vault(&vault);

    let output = run(
        &vault,
        &[
            "--json",
            "generation",
            "run",
            "--path",
            model.as_str(),
            "--max-tokens",
            "8",
            "--no-chat-template",
            "Say hi.",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let value = json(&output);
    assert!(
        value["outcome"]["generated_tokens"].as_u64().unwrap_or(0) > 0,
        "{value}"
    );
    assert_eq!(value["outcome"]["finish"].as_str(), Some("length"));
    // The prompt is never echoed into the result.
    assert!(!value.to_string().contains("Say hi."), "{value}");

    let verify = run(
        &vault,
        &["--json", "generation", "verify", "--path", model.as_str()],
    );
    assert!(verify.status.success(), "{}", stderr(&verify));
    let evidence = json(&verify);
    assert_eq!(evidence["status"].as_str(), Some("inference_verified"));
    assert_eq!(evidence["task"].as_str(), Some("text_generation"));
}

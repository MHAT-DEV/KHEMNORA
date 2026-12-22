//! End-to-end security tests through the real `khem` executable: encrypted
//! vault lifecycle, MCP authentication/revocation and audit checkpointing.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::Value;
use tempfile::TempDir;

/// These tests start real processes and share temporary resources; serialize
/// them within the binary. Vault keys come from `TEST_MASTER_KEY`, not the OS
/// credential store.
fn vault_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Fixed master key for test vaults: tests then never depend on (or accumulate
/// entries in) the machine's OS credential store.
const TEST_MASTER_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

fn khem() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_khem"));
    command.env("KHEMNORA_MASTER_KEY", TEST_MASTER_KEY);
    command
}

fn run(vault: &Path, args: &[&str]) -> Output {
    khem()
        .arg("--vault")
        .arg(vault)
        .args(args)
        .output()
        .expect("run khem")
}

fn run_json(vault: &Path, args: &[&str]) -> Value {
    let output = run(vault, args);
    assert!(
        output.status.success(),
        "khem {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json output")
}

/// Run the MCP server with `input` lines and an optional token.
fn run_mcp(vault: &Path, token: Option<&str>, input: &[Value]) -> Output {
    let mut command = khem();
    command
        .arg("--vault")
        .arg(vault)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match token {
        Some(token) => {
            command.env("KHEMNORA_MCP_TOKEN", token);
            command.env_remove("KHEMNORA_MCP_TOKEN_FILE");
        }
        None => {
            command.env_remove("KHEMNORA_MCP_TOKEN");
            command.env_remove("KHEMNORA_MCP_TOKEN_FILE");
        }
    }
    command.env_remove("KHEMNORA_MCP_LEGACY_ALLOW_ALL");
    let mut child = command.spawn().expect("spawn mcp");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for message in input {
            writeln!(stdin, "{message}").expect("write mcp input");
        }
    }
    child.wait_with_output().expect("mcp output")
}

fn init(vault: &Path) {
    let output = run(vault, &["init"]);
    assert!(
        output.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn new_vaults_are_encrypted_and_migrate_both_ways() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init(&vault);

    let status = run_json(&vault, &["--json", "vault", "status"]);
    assert_eq!(status["database_encrypted"], Value::Bool(true));
    assert_eq!(status["key_envelope"], Value::Bool(true));

    let decrypted = run(&vault, &["vault", "decrypt", "--yes"]);
    assert!(
        decrypted.status.success(),
        "{}",
        String::from_utf8_lossy(&decrypted.stderr)
    );
    let status = run_json(&vault, &["--json", "vault", "status"]);
    assert_eq!(status["database_encrypted"], Value::Bool(false));
    assert_eq!(status["key_envelope"], Value::Bool(false));

    let encrypted = run(&vault, &["vault", "encrypt", "--yes"]);
    assert!(
        encrypted.status.success(),
        "{}",
        String::from_utf8_lossy(&encrypted.stderr)
    );
    let status = run_json(&vault, &["--json", "vault", "status"]);
    assert_eq!(status["database_encrypted"], Value::Bool(true));
    assert_eq!(status["key_envelope"], Value::Bool(true));

    // Rotation replaces the master key without losing data access. With an
    // externally managed key the command refuses instead of silently making
    // the vault unopenable; headless rotation of the wraps is covered by the
    // core vault tests.
    let added = run(&vault, &["mem", "add", "semantic", "survives rotation"]);
    assert!(added.status.success());
    let rotated = run(&vault, &["vault", "rotate"]);
    assert!(!rotated.status.success());
    assert!(
        String::from_utf8_lossy(&rotated.stderr).contains("KHEMNORA_MASTER_KEY"),
        "{}",
        String::from_utf8_lossy(&rotated.stderr)
    );
    let list = run(&vault, &["mem", "list"]);
    assert!(String::from_utf8_lossy(&list.stdout).contains("survives rotation"));
}

#[test]
fn mcp_requires_a_valid_token_and_revocation_is_immediate() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init(&vault);

    let created = run_json(
        &vault,
        &[
            "--json",
            "auth",
            "client",
            "create",
            "--name",
            "test-client",
            "--capabilities",
            "read,search",
        ],
    );
    let token = created["token"].as_str().expect("token").to_string();
    let client_id = created["client"]["id"]
        .as_str()
        .expect("client id")
        .to_string();
    assert!(token.starts_with("khem_"));

    let initialize = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let denied = run_mcp(&vault, None, std::slice::from_ref(&initialize));
    assert!(!denied.status.success(), "MCP ran without a token");
    let authenticated = run_mcp(
        &vault,
        Some(&token),
        &[
            initialize,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "memory_search", "arguments": { "query": "anything" } }
            }),
        ],
    );
    assert!(
        authenticated.status.success(),
        "{}",
        String::from_utf8_lossy(&authenticated.stderr)
    );
    let stdout = String::from_utf8_lossy(&authenticated.stdout);
    assert!(stdout.contains("khemnora"));
    assert!(
        !stdout.contains("permission denied"),
        "read/search client was denied: {stdout}"
    );

    let revoked = run(
        &vault,
        &["auth", "client", "revoke", "test-client", "--yes"],
    );
    assert!(
        revoked.status.success(),
        "{}",
        String::from_utf8_lossy(&revoked.stderr)
    );
    let after = run_mcp(
        &vault,
        Some(&token),
        &[serde_json::json!({"jsonrpc":"2.0","id":3,"method":"ping"})],
    );
    assert!(!after.status.success(), "revoked token still authenticated");

    // The MCP tool call is attributed to the client in the audit chain.
    let export = dir.path().join("auth-audit.jsonl");
    run_json(
        &vault,
        &["--json", "audit", "--export", export.to_str().unwrap()],
    );
    let text = std::fs::read_to_string(&export).expect("export");
    assert!(
        text.contains(&format!("\"client_id\":\"{client_id}\"")),
        "no MCP attribution in {text}"
    );
}

#[test]
fn audit_checkpoints_verify_and_survive_normal_operations() {
    let _guard = vault_lock();
    let dir = TempDir::new().expect("tempdir");
    let vault = dir.path().join("vault");
    init(&vault);
    let added = run(&vault, &["mem", "add", "semantic", "audited memory"]);
    assert!(added.status.success());

    let verified = run_json(&vault, &["--json", "audit", "--verify"]);
    assert_eq!(verified["ok"], Value::Bool(true));

    let checkpoint = run_json(&vault, &["--json", "audit", "--checkpoint"]);
    assert!(checkpoint["seq"].as_i64().unwrap() >= 1);

    let added = run(&vault, &["mem", "add", "semantic", "after checkpoint"]);
    assert!(added.status.success());
    // New rows are reported as "behind" the signed checkpoint, which is not a
    // failure, and the checkpoint is not silently re-signed by verification.
    let verified = run_json(&vault, &["--json", "audit", "--verify"]);
    assert_eq!(verified["ok"], Value::Bool(true));
    assert!(
        verified["checkpoint"]
            .as_str()
            .unwrap_or_default()
            .contains("Behind"),
        "{}",
        verified["checkpoint"]
    );

    let export = dir.path().join("audit.jsonl");
    let exported = run_json(
        &vault,
        &["--json", "audit", "--export", export.to_str().unwrap()],
    );
    assert!(exported["records"].as_u64().unwrap() >= 2);
    let lines = std::fs::read_to_string(&export).expect("export file");
    assert!(lines.lines().count() >= 2);
}

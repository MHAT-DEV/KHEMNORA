//! Real MCP client connection test over stdio.
//!
//! Spawns the built `khem` binary exactly as the desktop-generated client
//! configuration does (`command` + `args: ["mcp"]` + `KHEMNORA_MCP_TOKEN`),
//! completes initialize/tools-list and exercises capability enforcement.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};

use khemnora_core::{auth, Config, Store};

fn cli() -> &'static str {
    env!("CARGO_BIN_EXE_khem")
}

/// Fixed master key so tests never touch the machine's credential store.
const TEST_MASTER_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

fn use_test_master_key() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| std::env::set_var("KHEMNORA_MASTER_KEY", TEST_MASTER_KEY));
}

fn init_vault(dir: &std::path::Path) {
    let output = Command::new(cli())
        .args(["--vault", dir.to_str().unwrap(), "init"])
        .output()
        .expect("run khem init");
    assert!(
        output.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn open_store(dir: &std::path::Path) -> Store {
    let config = Config::load(Some(dir.to_path_buf())).expect("config");
    let (store, _vault) = khemnora_core::vault::open_session(&config).expect("unlock vault");
    store
}

struct McpClient {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<std::process::ChildStdout>,
    stderr: Option<std::process::ChildStderr>,
}

impl McpClient {
    /// Start the server from a configuration object shaped like the
    /// desktop-generated `mcpServers` entry.
    fn from_config(config: &serde_json::Value, vault_dir: &std::path::Path) -> Self {
        let server = &config["mcpServers"]["khemnora"];
        let command = server["command"].as_str().expect("command");
        let args: Vec<String> = server["args"]
            .as_array()
            .expect("args")
            .iter()
            .map(|value| value.as_str().unwrap().to_string())
            .collect();
        let token = server["env"]["KHEMNORA_MCP_TOKEN"].as_str().expect("token");
        let mut child = Command::new(command)
            .args(["--vault", vault_dir.to_str().unwrap()])
            .args(args)
            .env("KHEMNORA_MCP_TOKEN", token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mcp server");
        let stdin = child.stdin.take().expect("stdin");
        let reader = BufReader::new(child.stdout.take().expect("stdout"));
        let stderr = child.stderr.take();
        Self {
            child,
            stdin,
            reader,
            stderr,
        }
    }

    fn request(&mut self, id: i64, method: &str, params: serde_json::Value) -> serde_json::Value {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        writeln!(self.stdin, "{request}").expect("write request");
        self.stdin.flush().expect("flush");
        let mut line = String::new();
        self.reader.read_line(&mut line).expect("read response");
        serde_json::from_str(&line).expect("valid JSON-RPC response")
    }

    fn finish(mut self) -> (std::process::ExitStatus, String) {
        drop(self.stdin);
        let status = self.child.wait().expect("wait for server");
        let mut stderr = String::new();
        if let Some(mut pipe) = self.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        (status, stderr)
    }
}

#[test]
fn generated_stdio_config_connects_and_enforces_capabilities() {
    use_test_master_key();
    let temp = tempfile::tempdir().unwrap();
    let vault_dir = temp.path().join("vault");
    init_vault(&vault_dir);
    let mut store = open_store(&vault_dir);
    let issued = auth::create_client(
        &mut store,
        "real-client-test",
        [
            khemnora_core::Capability::Read,
            khemnora_core::Capability::Search,
        ],
        None,
        None,
        "test",
    )
    .expect("create client");

    // This is the exact shape produced by the desktop configuration
    // generator: command, args ["mcp"] and the token in env.
    let config = serde_json::json!({
        "mcpServers": {
            "khemnora": {
                "command": cli(),
                "args": ["mcp"],
                "env": { "KHEMNORA_MCP_TOKEN": issued.token.clone() }
            }
        }
    });

    let mut client = McpClient::from_config(&config, &vault_dir);
    let initialize = client.request(1, "initialize", serde_json::json!({}));
    assert_eq!(initialize["result"]["serverInfo"]["name"], "khemnora");

    let tools = client.request(2, "tools/list", serde_json::json!({}));
    assert!(!tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .is_empty());

    // read is granted.
    let read = client.request(
        3,
        "tools/call",
        serde_json::json!({ "name": "vault_stats", "arguments": {} }),
    );
    assert_eq!(read["result"]["isError"], false);

    // delete was never granted.
    let denied = client.request(
        4,
        "tools/call",
        serde_json::json!({
            "name": "memory_delete",
            "arguments": { "id": "missing", "confirm": true }
        }),
    );
    assert_eq!(denied["result"]["isError"], true);
    let text = denied["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("permission denied"), "{text}");

    let (status, stderr) = client.finish();
    assert!(status.success(), "server stderr: {stderr}");
    assert!(!stderr.contains(&issued.token));
}

#[test]
fn revoked_token_is_rejected_without_echoing_the_secret() {
    use_test_master_key();
    let temp = tempfile::tempdir().unwrap();
    let vault_dir = temp.path().join("vault");
    init_vault(&vault_dir);
    let mut store = open_store(&vault_dir);
    let issued = auth::create_client(
        &mut store,
        "revoked-client-test",
        [khemnora_core::Capability::Read],
        None,
        None,
        "test",
    )
    .expect("create client");
    auth::revoke_client(&mut store, &issued.record.id, "test").expect("revoke");

    let config = serde_json::json!({
        "mcpServers": {
            "khemnora": {
                "command": cli(),
                "args": ["mcp"],
                "env": { "KHEMNORA_MCP_TOKEN": issued.token.clone() }
            }
        }
    });
    let client = McpClient::from_config(&config, &vault_dir);
    let (status, stderr) = client.finish();
    assert!(!status.success());
    assert!(stderr.contains("authentication failed"), "{stderr}");
    assert!(!stderr.contains(&issued.token));
}

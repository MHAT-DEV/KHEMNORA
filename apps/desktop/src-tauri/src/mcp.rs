//! MCP management for the desktop: status, client credentials, tool catalogue,
//! generated client configuration, a supervised local server session and
//! diagnostics.
//!
//! Security rules enforced here:
//! - Authentication and capability checks come from `khemnora-core`; this
//!   module never re-implements them.
//! - A token is returned only by create/rotate, is never persisted, and is
//!   redacted from every log line.
//! - The MCP transport is stdio. No network listener is opened.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use khemnora_core::{
    auth, protocol_version, tool_catalog, tools_without_capability, Capability, DiagnosticCheck,
    KhemnoraError, McpServer, McpToolInfo, PermissionPolicy, Store,
};
use serde::{Deserialize, Serialize};

use crate::cli::{self, CliPaths};
use crate::vault::VaultState;

/// Settings file stored next to the vault (never contains a token).
pub const MCP_SETTINGS_FILE: &str = "mcp-settings.json";
/// How long a start waits for each protocol response.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Log lines retained per service session.
const LOG_LIMIT: usize = 200;

// ------------------------------------------------------------------- settings

/// Local, non-secret MCP preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct McpSettings {
    /// Capabilities pre-selected when creating a client. Least privilege.
    pub default_capabilities: Vec<String>,
    /// Suggested token lifetime in days. `None` means no expiry.
    pub default_expiry_days: Option<u32>,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            default_capabilities: vec!["read".to_string(), "search".to_string()],
            default_expiry_days: None,
        }
    }
}

/// Settings plus a non-fatal load error for the MCP screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSettingsView {
    pub settings: McpSettings,
    pub error: Option<String>,
}

fn settings_path(vault_dir: &Path) -> PathBuf {
    vault_dir.join(MCP_SETTINGS_FILE)
}

/// Load settings. A malformed file is reported, never silently trusted.
pub fn load_settings(vault_dir: &Path) -> (McpSettings, Option<String>) {
    let path = settings_path(vault_dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<McpSettings>(&text) {
            Ok(settings) => (settings, None),
            Err(error) => (
                McpSettings::default(),
                Some(format!("{} is invalid: {error}", path.display())),
            ),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (McpSettings::default(), None)
        }
        Err(error) => (
            McpSettings::default(),
            Some(format!("cannot read {}: {error}", path.display())),
        ),
    }
}

/// Validate and persist settings atomically.
pub fn save_settings(vault_dir: &Path, settings: &McpSettings) -> Result<(), KhemnoraError> {
    for name in &settings.default_capabilities {
        Capability::parse(name)?;
    }
    if let Some(days) = settings.default_expiry_days {
        if days == 0 || days > 3650 {
            return Err(KhemnoraError::Invalid(
                "token lifetime must be between 1 and 3650 days".to_string(),
            ));
        }
    }
    std::fs::create_dir_all(vault_dir)?;
    let path = settings_path(vault_dir);
    let temporary = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(settings)?;
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

// --------------------------------------------------------------------- views

/// A client record without any credential material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpClientView {
    pub id: String,
    pub name: String,
    pub capabilities: Vec<String>,
    pub task_scope: Option<String>,
    pub created_at: String,
    pub token_issued_at: String,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
    pub last_used_at: Option<String>,
    /// `active`, `revoked` or `expired`.
    pub status: String,
    pub has_admin: bool,
}

impl McpClientView {
    fn from_record(record: auth::ClientRecord, now: &str) -> Self {
        let status = if record.revoked_at.is_some() {
            "revoked"
        } else if record.is_expired(now) {
            "expired"
        } else {
            "active"
        };
        Self {
            capabilities: record
                .capabilities
                .iter()
                .map(|capability| capability.as_str().to_string())
                .collect(),
            has_admin: record.capabilities.contains(&Capability::Admin),
            id: record.id,
            name: record.name,
            task_scope: record.task_scope,
            created_at: record.created_at,
            token_issued_at: record.token_issued_at,
            expires_at: record.expires_at,
            revoked_at: record.revoked_at,
            last_used_at: record.last_used_at,
            status: status.to_string(),
        }
    }
}

/// A newly issued token. Returned once; never stored.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssuedMcpClient {
    pub client: McpClientView,
    pub token: String,
}

impl std::fmt::Debug for IssuedMcpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IssuedMcpClient")
            .field("client", &self.client)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Supervised local MCP server session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServiceView {
    pub running: bool,
    pub pid: Option<u32>,
    pub started_at: Option<String>,
    pub transport: String,
    pub endpoint: Option<String>,
    pub tool_count: usize,
    pub error: Option<String>,
    pub logs: Vec<String>,
}

/// Everything the MCP screen needs for its header and service card.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpStatus {
    pub server_name: String,
    pub protocol_version: String,
    pub transport: String,
    pub endpoint: Option<String>,
    pub cli_available: bool,
    pub cli_path: Option<String>,
    pub cli_version: Option<String>,
    pub auth_required: bool,
    pub token_env: String,
    pub token_file_env: String,
    pub token_env_present: bool,
    pub tool_count: usize,
    pub tools: Vec<McpToolInfo>,
    pub tools_without_capability: Vec<String>,
    pub client_total: usize,
    pub client_active: usize,
    pub client_revoked: usize,
    pub client_expired: usize,
    pub settings: McpSettings,
    pub settings_error: Option<String>,
    pub service: McpServiceView,
}

/// Generated configuration plus the warnings the UI must show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedConfig {
    pub preset: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub config: String,
    pub warning: String,
}

// ------------------------------------------------------------------ catalogue

/// Tools with their enforced capability. Never empty in a working build.
pub fn tools() -> Vec<McpToolInfo> {
    tool_catalog()
}

// ------------------------------------------------------------------- clients

pub fn list_clients(store: &Store) -> Result<Vec<McpClientView>, KhemnoraError> {
    let now = khemnora_core::now_rfc3339();
    Ok(auth::list_clients(store)?
        .into_iter()
        .map(|record| McpClientView::from_record(record, &now))
        .collect())
}

pub fn create_client(
    store: &mut Store,
    name: &str,
    capabilities: &[String],
    expires_at: Option<String>,
    task_scope: Option<String>,
    actor: &str,
) -> Result<IssuedMcpClient, KhemnoraError> {
    let capabilities = parse_capabilities(capabilities)?;
    let issued = auth::create_client(store, name, capabilities, expires_at, task_scope, actor)?;
    Ok(IssuedMcpClient {
        client: McpClientView::from_record(issued.record, &khemnora_core::now_rfc3339()),
        token: issued.token,
    })
}

pub fn rotate_client(
    store: &mut Store,
    client: &str,
    actor: &str,
) -> Result<IssuedMcpClient, KhemnoraError> {
    let issued = auth::rotate_token(store, client, actor)?;
    Ok(IssuedMcpClient {
        client: McpClientView::from_record(issued.record, &khemnora_core::now_rfc3339()),
        token: issued.token,
    })
}

pub fn revoke_client(
    store: &mut Store,
    client: &str,
    actor: &str,
) -> Result<McpClientView, KhemnoraError> {
    let record = auth::revoke_client(store, client, actor)?;
    Ok(McpClientView::from_record(
        record,
        &khemnora_core::now_rfc3339(),
    ))
}

pub fn set_client_capabilities(
    store: &mut Store,
    client: &str,
    capabilities: &[String],
    actor: &str,
) -> Result<McpClientView, KhemnoraError> {
    let capabilities = parse_capabilities(capabilities)?;
    let record = auth::set_capabilities(store, client, capabilities, actor)?;
    Ok(McpClientView::from_record(
        record,
        &khemnora_core::now_rfc3339(),
    ))
}

fn parse_capabilities(names: &[String]) -> Result<Vec<Capability>, KhemnoraError> {
    if names.is_empty() {
        return Err(KhemnoraError::Invalid(
            "a client must have at least one capability; grant the smallest set it needs"
                .to_string(),
        ));
    }
    names.iter().map(|name| Capability::parse(name)).collect()
}

// -------------------------------------------------------------- config output

/// Preset understood by [`client_config`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigPreset {
    #[serde(rename = "claudeDesktop")]
    ClaudeDesktop,
    #[serde(rename = "vscode")]
    VsCode,
}

impl ConfigPreset {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "claudeDesktop" => Some(Self::ClaudeDesktop),
            "vscode" => Some(Self::VsCode),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ClaudeDesktop => "claudeDesktop",
            Self::VsCode => "vscode",
        }
    }
}

/// Build a real stdio configuration for a supported client shape.
///
/// The command is the actual CLI executable and the only transport setting is
/// `stdio`; nothing about a network endpoint is invented.
pub fn client_config(
    preset: ConfigPreset,
    cli_path: &Path,
    token: &str,
) -> Result<GeneratedConfig, KhemnoraError> {
    if token.trim().is_empty() {
        return Err(KhemnoraError::Invalid(
            "a client token is required to generate configuration".to_string(),
        ));
    }
    let command = cli_path.to_string_lossy().into_owned();
    let args = vec!["mcp".to_string()];
    let mut env = serde_json::Map::new();
    env.insert(
        "KHEMNORA_MCP_TOKEN".to_string(),
        serde_json::Value::String(token.to_string()),
    );

    let config = match preset {
        ConfigPreset::ClaudeDesktop => serde_json::json!({
            "mcpServers": {
                "khemnora": {
                    "command": command,
                    "args": args,
                    "env": env,
                }
            }
        }),
        ConfigPreset::VsCode => serde_json::json!({
            "servers": {
                "khemnora": {
                    "type": "stdio",
                    "command": command,
                    "args": args,
                    "env": env,
                }
            }
        }),
    };

    Ok(GeneratedConfig {
        preset: preset.as_str().to_string(),
        transport: "stdio".to_string(),
        command,
        args,
        config: serde_json::to_string_pretty(&config)?,
        warning: "This configuration contains a secret token. Anyone who reads it can access \
                  the vault with this client's capabilities. Do not paste it into logs, chat or \
                  source control. Regenerate it after rotating or revoking the token."
            .to_string(),
    })
}

// ------------------------------------------------------------- protocol check

/// Result of an in-process JSON-RPC round trip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolSelfTest {
    pub ok: bool,
    pub protocol_version: Option<String>,
    pub server_name: Option<String>,
    pub tool_count: usize,
    pub error: Option<String>,
}

/// Exercise initialize + tools/list against the core server without touching
/// the user's vault. This is a protocol check, not an authentication check.
pub fn protocol_self_test() -> ProtocolSelfTest {
    let run = || -> Result<ProtocolSelfTest, String> {
        let store = Store::open_in_memory().map_err(|error| error.to_string())?;
        let mut server = McpServer::with_permissions(store, PermissionPolicy::none());
        let initialize = server
            .handle_message(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .ok_or_else(|| "initialize produced no response".to_string())?;
        let initialize: serde_json::Value =
            serde_json::from_str(&initialize).map_err(|error| error.to_string())?;
        if initialize.get("error").is_some() {
            return Err(format!("initialize failed: {initialize}"));
        }
        let tools = server
            .handle_message(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
            .ok_or_else(|| "tools/list produced no response".to_string())?;
        let tools: serde_json::Value =
            serde_json::from_str(&tools).map_err(|error| error.to_string())?;
        let tool_count = tools
            .pointer("/result/tools")
            .and_then(serde_json::Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        Ok(ProtocolSelfTest {
            ok: tool_count > 0,
            protocol_version: initialize
                .pointer("/result/protocolVersion")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            server_name: initialize
                .pointer("/result/serverInfo/name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            tool_count,
            error: None,
        })
    };
    match run() {
        Ok(result) => result,
        Err(error) => ProtocolSelfTest {
            ok: false,
            protocol_version: None,
            server_name: None,
            tool_count: 0,
            error: Some(error),
        },
    }
}

// ------------------------------------------------------------------- service

struct ServiceInner {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    started_at: Option<String>,
    endpoint: Option<String>,
    tool_count: usize,
    error: Option<String>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

impl Default for ServiceInner {
    fn default() -> Self {
        Self {
            child: None,
            stdin: None,
            started_at: None,
            endpoint: None,
            tool_count: 0,
            error: None,
            logs: Arc::new(Mutex::new(VecDeque::new())),
        }
    }
}

/// Supervised MCP server process owned by the desktop.
pub struct McpService {
    inner: Mutex<ServiceInner>,
}

impl Default for McpService {
    fn default() -> Self {
        Self {
            inner: Mutex::new(ServiceInner::default()),
        }
    }
}

impl Drop for McpService {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(mut child) = inner.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn push_log(logs: &Arc<Mutex<VecDeque<String>>>, line: String) {
    // One protocol response can be large; keep logs bounded per line too.
    let mut line = redact(&line);
    const MAX_LINE: usize = 2_000;
    if line.chars().count() > MAX_LINE {
        line = line.chars().take(MAX_LINE).collect::<String>() + "…";
    }
    if let Ok(mut logs) = logs.lock() {
        if logs.len() >= LOG_LIMIT {
            logs.pop_front();
        }
        logs.push_back(line);
    }
}

/// Remove anything that looks like a KHEMNORA bearer token from log text.
pub fn redact(line: &str) -> String {
    let mut output = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(index) = rest.find("khem_") {
        output.push_str(&rest[..index]);
        let tail = &rest[index..];
        let end = tail
            .find(|character: char| {
                character.is_whitespace() || character == '"' || character == '\''
            })
            .unwrap_or(tail.len());
        output.push_str("khem_<redacted>");
        rest = &tail[end..];
    }
    output.push_str(rest);
    output
}

fn wait_for_response(
    logs: &Arc<Mutex<VecDeque<String>>>,
    id: i64,
    timeout: Duration,
) -> Result<serde_json::Value, String> {
    let started = Instant::now();
    let needle = format!("\"id\":{id}");
    let needle_spaced = format!("\"id\": {id}");
    loop {
        if let Ok(logs) = logs.lock() {
            for line in logs.iter() {
                let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
                if !compact.contains(&needle) && !line.contains(&needle_spaced) {
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
                    return Ok(value);
                }
            }
        }
        if started.elapsed() > timeout {
            return Err(format!(
                "no MCP response for request {id} within {timeout:?}"
            ));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn send_request(
    stdin: &mut ChildStdin,
    logs: &Arc<Mutex<VecDeque<String>>>,
    id: i64,
    method: &str,
) -> Result<serde_json::Value, String> {
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": {},
    });
    writeln!(stdin, "{request}").map_err(|error| format!("cannot write to MCP server: {error}"))?;
    stdin
        .flush()
        .map_err(|error| format!("cannot flush MCP request: {error}"))?;
    wait_for_response(logs, id, HANDSHAKE_TIMEOUT)
}

fn server_command(cli_path: &Path, vault_dir: &Path, token: &str) -> Command {
    let mut command = Command::new(cli_path);
    command
        .arg("--vault")
        .arg(vault_dir)
        .arg("mcp")
        .env(khemnora_core::MCP_TOKEN_ENV, token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

impl McpService {
    /// Current state without changing it.
    pub fn status(&self) -> McpServiceView {
        let Ok(mut inner) = self.inner.lock() else {
            return McpServiceView {
                running: false,
                pid: None,
                started_at: None,
                transport: "stdio".to_string(),
                endpoint: None,
                tool_count: 0,
                error: Some("MCP service state lock is poisoned; restart KHEMNORA".to_string()),
                logs: Vec::new(),
            };
        };
        let mut running = false;
        let mut pid = None;
        if let Some(child) = inner.child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    inner.error = Some(format!("MCP server exited with {status}"));
                    inner.child = None;
                    inner.stdin = None;
                }
                Ok(None) => {
                    running = true;
                    pid = Some(child.id());
                }
                Err(error) => {
                    inner.error = Some(format!("cannot read MCP server state: {error}"));
                }
            }
        }
        let logs = inner
            .logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default();
        McpServiceView {
            running,
            pid,
            started_at: inner.started_at.clone(),
            transport: "stdio".to_string(),
            endpoint: inner.endpoint.clone(),
            tool_count: inner.tool_count,
            error: inner.error.clone(),
            logs,
        }
    }

    /// Start a supervised server, authenticate with `token`, and complete the
    /// initialize/tools-list handshake before reporting success.
    pub fn start(
        &self,
        cli_path: &Path,
        vault_dir: &Path,
        token: &str,
    ) -> Result<McpServiceView, String> {
        if token.trim().is_empty() {
            return Err(
                "a client token is required to start the MCP server. Create a client first and \
                 paste its token for this session."
                    .to_string(),
            );
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "MCP service state lock is poisoned; restart KHEMNORA".to_string())?;
        if let Some(child) = inner.child.as_mut() {
            if child
                .try_wait()
                .map_err(|error| error.to_string())?
                .is_none()
            {
                return Err("the MCP server is already running".to_string());
            }
        }
        inner.child = None;
        inner.stdin = None;
        inner.error = None;
        inner.tool_count = 0;
        inner.logs = Arc::new(Mutex::new(VecDeque::new()));
        let logs = Arc::clone(&inner.logs);
        let endpoint = format!("{} --vault {} mcp", cli_path.display(), vault_dir.display());

        let mut child = server_command(cli_path, vault_dir, token)
            .spawn()
            .map_err(|error| format!("cannot start {}: {error}", cli_path.display()))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "MCP server stdin is unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "MCP server stdout is unavailable".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "MCP server stderr is unavailable".to_string())?;

        // Drain both pipes for the lifetime of the process so it can never
        // block on a full pipe, and retain bounded, redacted output.
        let stdout_logs = Arc::clone(&logs);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                push_log(&stdout_logs, line);
            }
        });
        let stderr_logs = Arc::clone(&logs);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                push_log(&stderr_logs, format!("stderr: {line}"));
            }
        });

        let handshake = (|| -> Result<usize, String> {
            let initialize = send_request(&mut stdin, &logs, 1, "initialize")?;
            if initialize.get("error").is_some() {
                return Err(format!(
                    "MCP authentication or initialization failed: {}",
                    initialize
                        .pointer("/error/message")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown error")
                ));
            }
            let tools = send_request(&mut stdin, &logs, 2, "tools/list")?;
            if tools.get("error").is_some() {
                return Err(format!(
                    "MCP tools/list failed: {}",
                    tools
                        .pointer("/error/message")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown error")
                ));
            }
            Ok(tools
                .pointer("/result/tools")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
                .unwrap_or(0))
        })();

        match handshake {
            Ok(tool_count) => {
                inner.child = Some(child);
                inner.stdin = Some(stdin);
                inner.started_at = Some(khemnora_core::now_rfc3339());
                inner.endpoint = Some(endpoint);
                inner.tool_count = tool_count;
                push_log(&logs, format!("MCP server started with {tool_count} tools"));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                inner.error = Some(error.clone());
                push_log(&logs, format!("start failed: {error}"));
                return Err(error);
            }
        }
        drop(inner);
        Ok(self.status())
    }

    /// Stop the supervised server. Safe when nothing is running.
    pub fn stop(&self) -> Result<McpServiceView, String> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "MCP service state lock is poisoned; restart KHEMNORA".to_string())?;
        if let Some(mut child) = inner.child.take() {
            let _ = child.kill();
            let _ = child.wait();
            push_log(&inner.logs, "MCP server stopped by the desktop".to_string());
        }
        inner.stdin = None;
        inner.started_at = None;
        inner.endpoint = None;
        inner.tool_count = 0;
        drop(inner);
        Ok(self.status())
    }
}

// -------------------------------------------------------------------- status

fn service_cli(paths: &CliPaths) -> Option<(PathBuf, Option<String>, Option<String>)> {
    let candidate = cli::discover(paths).into_iter().next()?;
    Some((
        PathBuf::from(candidate.path),
        candidate.version,
        candidate.version_error,
    ))
}

/// Compose the MCP status view from the live vault, CLI discovery and service.
pub fn status(
    vault: &VaultState,
    paths: &CliPaths,
    service: &McpService,
) -> Result<McpStatus, KhemnoraError> {
    let (settings, settings_error) = load_settings(&vault.config.vault_dir);
    let clients = list_clients(&vault.store)?;
    let active = clients
        .iter()
        .filter(|client| client.status == "active")
        .count();
    let revoked = clients
        .iter()
        .filter(|client| client.status == "revoked")
        .count();
    let expired = clients
        .iter()
        .filter(|client| client.status == "expired")
        .count();
    let cli = service_cli(paths);
    let tools = tools();
    Ok(McpStatus {
        server_name: "khemnora".to_string(),
        protocol_version: protocol_version().to_string(),
        transport: "stdio".to_string(),
        endpoint: cli
            .as_ref()
            .map(|(path, _, _)| format!("{} mcp", path.display())),
        cli_available: cli.is_some(),
        cli_path: cli
            .as_ref()
            .map(|(path, _, _)| path.to_string_lossy().into_owned()),
        cli_version: cli.as_ref().and_then(|(_, version, _)| version.clone()),
        auth_required: true,
        token_env: khemnora_core::MCP_TOKEN_ENV.to_string(),
        token_file_env: khemnora_core::MCP_TOKEN_FILE_ENV.to_string(),
        token_env_present: std::env::var_os(khemnora_core::MCP_TOKEN_ENV).is_some(),
        tool_count: tools.len(),
        tools,
        tools_without_capability: tools_without_capability(),
        client_total: clients.len(),
        client_active: active,
        client_revoked: revoked,
        client_expired: expired,
        settings,
        settings_error,
        service: service.status(),
    })
}

// --------------------------------------------------------------- diagnostics

/// MCP-specific checks for the system health screen.
pub fn diagnostics(
    vault: &VaultState,
    paths: &CliPaths,
    service: &McpService,
) -> Vec<DiagnosticCheck> {
    let mut checks = Vec::new();

    match service_cli(paths) {
        Some((path, Some(version), _)) => checks.push(DiagnosticCheck::healthy(
            "mcp_cli",
            format!("MCP server executable: {} ({version}).", path.display()),
        )),
        Some((path, None, error)) => checks.push(DiagnosticCheck::warning(
            "mcp_cli",
            format!(
                "MCP server executable found at {} but did not report a version: {}",
                path.display(),
                error.unwrap_or_else(|| "unknown error".to_string())
            ),
            "Open Integrations → CLI and reinstall the CLI.",
        )),
        None => checks.push(DiagnosticCheck::failed(
            "mcp_cli",
            "No `khem` executable was found, so MCP clients cannot start the server.",
            "Open Integrations → CLI and install the CLI or add it to PATH.",
        )),
    }

    let self_test = protocol_self_test();
    checks.push(if self_test.ok {
        DiagnosticCheck::healthy(
            "mcp_protocol",
            format!(
                "MCP protocol self-test passed: {} tools, protocol {}.",
                self_test.tool_count,
                self_test.protocol_version.as_deref().unwrap_or("unknown")
            ),
        )
    } else {
        DiagnosticCheck::failed(
            "mcp_protocol",
            format!(
                "MCP protocol self-test failed: {}",
                self_test.error.as_deref().unwrap_or("no tools advertised")
            ),
            "This is a build problem; reinstall KHEMNORA or report it.",
        )
    });

    let unmapped = tools_without_capability();
    checks.push(if unmapped.is_empty() {
        DiagnosticCheck::healthy(
            "mcp_capabilities",
            format!(
                "Every advertised MCP tool has an enforced capability ({} tools).",
                tools().len()
            ),
        )
    } else {
        DiagnosticCheck::failed(
            "mcp_capabilities",
            format!(
                "Tools without a capability mapping: {}.",
                unmapped.join(", ")
            ),
            "This is a security defect; do not use MCP until it is fixed.",
        )
    });

    match list_clients(&vault.store) {
        Ok(clients) => {
            let active = clients
                .iter()
                .filter(|client| client.status == "active")
                .count();
            let admin = clients
                .iter()
                .filter(|client| client.status == "active" && client.has_admin)
                .count();
            let expired = clients
                .iter()
                .filter(|client| client.status == "expired")
                .count();
            let revoked = clients
                .iter()
                .filter(|client| client.status == "revoked")
                .count();
            checks.push(if active == 0 {
                DiagnosticCheck::warning(
                    "mcp_clients",
                    "No active MCP client exists.",
                    "Create a client with the smallest capability set it needs.",
                )
            } else {
                DiagnosticCheck::healthy("mcp_clients", format!("{active} active MCP client(s)."))
            });
            if admin > 0 {
                checks.push(DiagnosticCheck::warning(
                    "mcp_admin_clients",
                    format!("{admin} active client(s) hold the admin capability."),
                    "Remove admin from clients that do not need index or audit access.",
                ));
            }
            if expired + revoked > 0 {
                checks.push(DiagnosticCheck::warning(
                    "mcp_inactive_clients",
                    format!("{expired} expired and {revoked} revoked client(s) remain registered."),
                    "Review them in the MCP client list; revocation is permanent.",
                ));
            }
        }
        Err(error) => checks.push(DiagnosticCheck::failed(
            "mcp_clients",
            format!("Cannot read MCP clients: {error}"),
            "Check the vault integrity before creating or using clients.",
        )),
    }

    let view = service.status();
    checks.push(if view.running {
        DiagnosticCheck::healthy(
            "mcp_service",
            format!(
                "Local MCP server is running (pid {}) with {} tools.",
                view.pid.unwrap_or_default(),
                view.tool_count
            ),
        )
    } else if let Some(error) = &view.error {
        DiagnosticCheck::warning(
            "mcp_service",
            format!("The last MCP server session ended with: {error}"),
            "Fix the reported authentication or executable problem, then start it again.",
        )
    } else {
        DiagnosticCheck::healthy(
            "mcp_service",
            "No desktop-managed MCP server session is running; clients start their own.",
        )
    });

    if std::env::var_os(khemnora_core::MCP_TOKEN_ENV).is_some() {
        checks.push(DiagnosticCheck::warning(
            "mcp_token_env",
            format!(
                "{} is set in the desktop process environment. Its value is never read or shown.",
                khemnora_core::MCP_TOKEN_ENV
            ),
            "Unset it if this desktop process does not need it.",
        ));
    }

    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_removes_bearer_tokens() {
        let token = format!("khem_abc_{}", "a".repeat(64));
        let line = format!("client said {token} and more");
        let redacted = redact(&line);
        assert!(!redacted.contains(&token));
        assert!(redacted.contains("khem_<redacted>"));
        assert!(redacted.ends_with(" and more"));
    }

    #[test]
    fn protocol_self_test_reaches_the_tool_catalogue() {
        let result = protocol_self_test();
        assert!(result.ok, "{result:?}");
        assert_eq!(result.server_name.as_deref(), Some("khemnora"));
        assert!(result.tool_count > 0);
    }

    #[test]
    fn config_uses_the_real_stdio_shape() {
        let generated = client_config(
            ConfigPreset::ClaudeDesktop,
            Path::new(r"C:\Program Files\KHEMNORA\khem.exe"),
            "khem_test_token",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&generated.config).unwrap();
        let server = &value["mcpServers"]["khemnora"];
        assert_eq!(server["args"][0], "mcp");
        assert_eq!(server["env"]["KHEMNORA_MCP_TOKEN"], "khem_test_token");
        assert!(server.get("url").is_none());
        assert!(generated.warning.contains("secret"));
    }

    #[test]
    fn server_command_targets_the_open_vault_and_never_puts_the_token_in_argv() {
        let command = server_command(
            Path::new(r"C:\Program Files\KHEMNORA\khem.exe"),
            Path::new(r"C:\Users\me\AppData\Roaming\KHEMNORA"),
            "khem_secret_token",
        );
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "--vault".to_string(),
                r"C:\Users\me\AppData\Roaming\KHEMNORA".to_string(),
                "mcp".to_string()
            ]
        );
        assert!(!args.iter().any(|arg| arg.contains("khem_secret_token")));
        let token_env = command
            .get_envs()
            .find(|(name, _)| *name == khemnora_core::MCP_TOKEN_ENV)
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned());
        assert_eq!(token_env.as_deref(), Some("khem_secret_token"));
    }

    #[test]
    fn vscode_config_declares_stdio_explicitly() {
        let generated =
            client_config(ConfigPreset::VsCode, Path::new(r"C:\khem.exe"), "token").unwrap();
        let value: serde_json::Value = serde_json::from_str(&generated.config).unwrap();
        assert_eq!(value["servers"]["khemnora"]["type"], "stdio");
    }
}

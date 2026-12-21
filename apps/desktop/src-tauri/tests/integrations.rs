//! Desktop backend integration tests: real vault, real MCP credentials, real
//! diagnostics. Nothing is mocked except the environment paths.

use std::path::PathBuf;

use khemnora_core::{auth, Capability};
use khemnora_desktop_lib::{cli, diagnostics, mcp, vault::VaultState};

const ACTOR: &str = "test";

fn open_vault() -> (tempfile::TempDir, VaultState) {
    let temp = tempfile::tempdir().expect("temp dir");
    let vault = VaultState::open(Some(temp.path().to_path_buf())).expect("open vault");
    (temp, vault)
}

fn cli_paths(vault: &VaultState) -> cli::CliPaths {
    cli::CliPaths::new(vault.config.vault_dir.clone())
}

#[test]
fn client_lifecycle_authenticates_rotates_and_revokes() {
    let (_temp, mut vault) = open_vault();
    let issued = mcp::create_client(
        &mut vault.store,
        "desktop-test",
        &["read".to_string(), "search".to_string()],
        None,
        None,
        ACTOR,
    )
    .expect("create client");
    assert_eq!(issued.client.status, "active");
    assert_eq!(issued.client.capabilities, vec!["read", "search"]);

    // The returned token is a real bearer token.
    auth::authenticate(&vault.store, &issued.token).expect("authenticate");
    let clients = mcp::list_clients(&vault.store).expect("list clients");
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0].name, "desktop-test");

    // Rotation invalidates the old token immediately.
    let rotated =
        mcp::rotate_client(&mut vault.store, &issued.client.id, ACTOR).expect("rotate token");
    assert!(auth::authenticate(&vault.store, &issued.token).is_err());
    let principal = auth::authenticate(&vault.store, &rotated.token).expect("new token");
    assert!(!principal.capabilities.is_granted(Capability::Admin));

    // Capability changes apply to the next operation.
    mcp::set_client_capabilities(
        &mut vault.store,
        &issued.client.id,
        &["read".to_string(), "admin".to_string()],
        ACTOR,
    )
    .expect("set capabilities");
    let principal = auth::authenticate(&vault.store, &rotated.token).expect("re-auth");
    assert!(principal.capabilities.is_granted(Capability::Admin));

    // Revocation is final for this client.
    let revoked = mcp::revoke_client(&mut vault.store, &issued.client.id, ACTOR).expect("revoke");
    assert_eq!(revoked.status, "revoked");
    assert!(auth::authenticate(&vault.store, &rotated.token).is_err());
}

#[test]
fn empty_capability_set_is_rejected() {
    let (_temp, mut vault) = open_vault();
    let error = mcp::create_client(&mut vault.store, "empty", &[], None, None, ACTOR)
        .expect_err("empty capabilities must fail");
    assert!(error.to_string().contains("at least one capability"));
}

#[test]
fn generated_config_uses_the_real_command_and_no_invented_transport() {
    let generated = mcp::client_config(
        mcp::ConfigPreset::ClaudeDesktop,
        &PathBuf::from(r"C:\Program Files\KHEMNORA\khem.exe"),
        "khem_client_secret",
    )
    .expect("generate config");
    let value: serde_json::Value = serde_json::from_str(&generated.config).expect("valid json");
    let server = &value["mcpServers"]["khemnora"];
    assert_eq!(server["command"], r"C:\Program Files\KHEMNORA\khem.exe");
    assert_eq!(server["args"][0], "mcp");
    assert_eq!(server["env"]["KHEMNORA_MCP_TOKEN"], "khem_client_secret");
    assert!(server.get("url").is_none());
    assert!(server.get("type").is_none());
    assert!(generated.warning.contains("secret token"));

    let vscode = mcp::client_config(
        mcp::ConfigPreset::VsCode,
        &PathBuf::from(r"C:\Program Files\KHEMNORA\khem.exe"),
        "khem_client_secret",
    )
    .expect("generate vscode config");
    let value: serde_json::Value = serde_json::from_str(&vscode.config).expect("valid json");
    assert_eq!(value["servers"]["khemnora"]["type"], "stdio");
}

#[test]
fn settings_round_trip_and_validate() {
    let (_temp, vault) = open_vault();
    let dir = &vault.config.vault_dir;
    let settings = mcp::McpSettings {
        default_capabilities: vec!["read".to_string(), "search".to_string()],
        default_expiry_days: Some(30),
    };
    mcp::save_settings(dir, &settings).expect("save");
    let (loaded, error) = mcp::load_settings(dir);
    assert_eq!(loaded, settings);
    assert_eq!(error, None);

    let invalid = mcp::McpSettings {
        default_capabilities: vec!["root".to_string()],
        default_expiry_days: None,
    };
    assert!(mcp::save_settings(dir, &invalid).is_err());

    let invalid = mcp::McpSettings {
        default_capabilities: vec!["read".to_string()],
        default_expiry_days: Some(0),
    };
    assert!(mcp::save_settings(dir, &invalid).is_err());
}

#[test]
fn diagnostics_report_live_vault_facts() {
    let (_temp, vault) = open_vault();
    let report = vault.diagnostics().expect("vault diagnostics");
    assert_eq!(report.integrity.to_ascii_lowercase(), "ok");
    assert!(report.schema_version > 0);
    assert!(report.retrieval_ok, "{:?}", report.retrieval_error);
    assert!(report.audit.ok, "{:?}", report.audit.problem);
    assert_eq!(report.clients.total, 0);
    assert!(!report.encrypted);
}

#[test]
fn system_health_flags_a_temporary_install() {
    let (_temp, vault) = open_vault();
    let paths = cli_paths(&vault);
    let service = mcp::McpService::default();
    let app = diagnostics::AppInfo::new(
        "0.2.1",
        r"C:\Users\me\AppData\Local\Temp\khemnora-e2e\install\khemnora-desktop.exe",
        vault.config.vault_dir.to_string_lossy(),
    );
    let report = diagnostics::system_diagnostics(app, Ok(&vault), &paths, &service);
    assert!(report.checks.iter().any(|check| {
        check.id == "installation_location" && check.state == khemnora_core::CheckState::Warning
    }));
    assert!(report
        .checks
        .iter()
        .any(|check| check.id == "database_integrity"));
    assert!(report.vault.is_some());
    assert!(report.vault_error.is_none());
}

#[test]
fn system_health_is_actionable_without_a_vault() {
    let temp = tempfile::tempdir().unwrap();
    let paths = cli::CliPaths::new(temp.path().to_path_buf());
    let service = mcp::McpService::default();
    let app = diagnostics::AppInfo::new(
        "0.2.1",
        r"C:\Program Files\KHEMNORA\khemnora-desktop.exe",
        temp.path().to_string_lossy(),
    );
    let report =
        diagnostics::system_diagnostics(app, Err("no vault is open".to_string()), &paths, &service);
    assert!(report.checks.iter().any(|check| {
        check.id == "vault"
            && check.state == khemnora_core::CheckState::Failed
            && check.summary.contains("No vault is open")
    }));
    assert!(report.vault.is_none());
}

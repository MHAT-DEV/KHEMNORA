//! Desktop backend integration tests: real vault, real MCP credentials, real
//! diagnostics. Nothing is mocked except the environment paths.

use std::path::PathBuf;

use khemnora_core::{auth, Capability, MemoryKind, NewClaim, NewEntity, NewMemory};
use khemnora_desktop_lib::{cli, diagnostics, mcp, vault::VaultState};

const ACTOR: &str = "test";

fn open_vault() -> (tempfile::TempDir, VaultState) {
    let temp = tempfile::tempdir().expect("temp dir");
    let master = khemnora_core::vault::VaultSecret::from_bytes([7u8; 32]);
    let outcome = VaultState::create_encrypted(Some(temp.path().to_path_buf()), Some(&master))
        .expect("create vault");
    let vault = outcome.state.expect("vault opened");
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
    assert!(report.encrypted);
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

#[test]
fn claim_history_undo_is_confirmed_and_keeps_both_versions() {
    let (_temp, mut vault) = open_vault();
    let memory = vault
        .store
        .create_memory(
            &NewMemory::new(MemoryKind::Semantic, "Acme headquarters note"),
            ACTOR,
        )
        .expect("memory");
    let old = vault
        .store
        .add_claim(
            &NewClaim::new("Acme", "headquarters", "Bangkok").with_memory(memory.id.clone()),
            ACTOR,
        )
        .expect("old claim");
    let new = vault
        .store
        .add_claim(
            &NewClaim::new("Acme", "headquarters", "Chiang Mai").with_memory(memory.id.clone()),
            ACTOR,
        )
        .expect("new claim");
    vault
        .store
        .supersede_claim(&old.id, &new.id, Some("corrected address"), ACTOR)
        .expect("supersede");

    let history = vault.claim_history(&old.id).expect("history");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].id, old.id);
    assert_eq!(history[1].id, new.id);
    let explanation = vault
        .explain_claim_pair(&old.id, &new.id)
        .expect("pair explanation");
    assert_eq!(explanation.left.id, old.id);
    assert_eq!(explanation.right.id, new.id);

    let refused = vault
        .undo_claim_supersession(&old.id, None, false)
        .expect_err("unconfirmed undo must fail");
    assert!(refused.to_string().contains("confirm: true"));

    let undone = vault
        .undo_claim_supersession(&old.id, Some("reviewed undo".to_string()), true)
        .expect("confirmed undo");
    assert_eq!(undone.status, khemnora_core::ClaimStatus::Asserted);
    assert!(undone.superseded_by.is_none());
    // Nothing was deleted: both claim rows remain in the history.
    assert_eq!(
        vault.claim_history(&old.id).expect("history after").len(),
        2
    );
}

#[test]
fn entity_merge_review_applies_and_reverts_only_with_confirmation() {
    let (_temp, mut vault) = open_vault();
    let source = vault
        .store
        .create_entity(&NewEntity::new("Acme Corp", "organization"), ACTOR)
        .expect("source");
    let target = vault
        .store
        .create_entity(&NewEntity::new("Acme", "organization"), ACTOR)
        .expect("target");
    vault
        .add_entity_alias(&source.id, "ACME Corporation", "alias", None, 1.0, None)
        .expect("alias");
    let refused = vault
        .remove_entity_alias(&source.id, "ACME Corporation", false)
        .expect_err("unconfirmed alias removal must fail");
    assert!(refused.to_string().contains("confirm: true"));

    let candidates = vault
        .resolve_entity_candidates("Acme Corp", Some("organization".to_string()), 10)
        .expect("candidates");
    assert!(candidates.iter().any(|row| row.entity.id == target.id));

    let preview = vault
        .preview_entity_merge(&source.id, &target.id)
        .expect("preview");
    assert!(preview.reversible, "{preview:?}");
    assert!(preview.conflicts.is_empty(), "{preview:?}");

    // A type mismatch is surfaced as a conflict and can never be applied.
    let note = vault
        .store
        .create_entity(&NewEntity::new("Acme Note", "concept"), ACTOR)
        .expect("incompatible entity");
    let incompatible = vault
        .preview_entity_merge(&note.id, &target.id)
        .expect("incompatible preview");
    assert!(!incompatible.reversible, "{incompatible:?}");
    assert!(!incompatible.conflicts.is_empty(), "{incompatible:?}");
    let incompatible_proposal = vault
        .propose_entity_merge(&note.id, &target.id, "type mismatch")
        .expect("proposal is recorded for review");
    vault
        .review_entity_merge(&incompatible_proposal.id, true)
        .expect("approve");
    let refused_apply = vault
        .apply_entity_merge(&incompatible_proposal.id, true)
        .expect_err("incompatible merge must be refused");
    assert!(
        refused_apply.to_string().contains("entity types differ"),
        "{refused_apply}"
    );

    let proposal = vault
        .propose_entity_merge(&source.id, &target.id, "same organization")
        .expect("proposal");
    assert_eq!(proposal.status, khemnora_core::ProposalStatus::Proposed);
    let approved = vault
        .review_entity_merge(&proposal.id, true)
        .expect("approve");
    assert_eq!(approved.status, khemnora_core::ProposalStatus::Approved);

    let refused = vault
        .apply_entity_merge(&proposal.id, false)
        .expect_err("unconfirmed apply must fail");
    assert!(refused.to_string().contains("confirm: true"));
    let applied = vault.apply_entity_merge(&proposal.id, true).expect("apply");
    assert_eq!(applied.source_id, source.id);
    assert_eq!(applied.target_id, target.id);
    assert_eq!(
        vault
            .store
            .entity_redirect_target(&source.id)
            .expect("redirect"),
        Some(target.id.clone())
    );
    assert_eq!(
        vault
            .entity_merge_history(&source.id)
            .expect("history")
            .len(),
        1
    );

    let refused = vault
        .revert_entity_merge(&proposal.id, false)
        .expect_err("unconfirmed revert must fail");
    assert!(refused.to_string().contains("confirm: true"));
    vault
        .revert_entity_merge(&proposal.id, true)
        .expect("revert");
    assert!(vault
        .store
        .entity_redirect_target(&source.id)
        .expect("redirect after revert")
        .is_none());
    assert!(vault
        .entity_aliases(&source.id)
        .expect("aliases")
        .iter()
        .any(|row| row.alias == "ACME Corporation"));
}

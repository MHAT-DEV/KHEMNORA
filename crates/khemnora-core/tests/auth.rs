//! MCP identity, credential lifecycle and authorization tests.

use khemnora_core::{
    auth, create_client, list_clients, revalidate, revoke_client, rotate_token, set_capabilities,
    Capability, McpServer, MemoryKind, NewMemory, PermissionPolicy, Store,
};
use serde_json::{json, Value};

fn store() -> Store {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    store
}

fn send(server: &mut McpServer, message: Value) -> Value {
    let line = server
        .handle_message(&message.to_string())
        .expect("response");
    serde_json::from_str(&line).expect("json response")
}

fn call(server: &mut McpServer, name: &str, arguments: Value) -> Value {
    send(
        server,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        }),
    )
}

#[test]
fn valid_tokens_authenticate_and_invalid_ones_do_not_leak() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("vault.db");
    let mut store = Store::open(&path).expect("open store");
    store.migrate().expect("migrate");
    let issued = create_client(
        &mut store,
        "alpha",
        [Capability::Read, Capability::Search],
        None,
        None,
        "test",
    )
    .expect("create client");

    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    assert_eq!(principal.client_id, issued.record.id);
    assert_eq!(principal.client_name, "alpha");
    assert!(principal.capabilities.is_granted(Capability::Read));
    assert!(!principal.capabilities.is_granted(Capability::Create));

    let wrong = format!("khem_{}_{}", issued.record.id, "0".repeat(64));
    let error = auth::authenticate(&store, &wrong).expect_err("wrong secret");
    assert!(!error.to_string().contains(&issued.token));
    assert!(!error.to_string().contains("00000000"));

    let malformed = auth::authenticate(&store, "not-a-token").expect_err("malformed");
    assert!(!malformed.to_string().contains("not-a-token"));

    // The plaintext token is never stored in the database file.
    drop(store);
    let bytes = std::fs::read(&path).expect("read database");
    assert!(
        !bytes
            .windows(issued.token.len())
            .any(|window| window == issued.token.as_bytes()),
        "plaintext token found in the database"
    );
}

#[test]
fn revoked_and_expired_clients_are_rejected() {
    let mut store = store();
    let revoked = create_client(
        &mut store,
        "revoked",
        [Capability::Read],
        None,
        None,
        "test",
    )
    .expect("create");
    revoke_client(&mut store, "revoked", "test").expect("revoke");
    assert!(auth::authenticate(&store, &revoked.token).is_err());

    let expired = create_client(
        &mut store,
        "expired",
        [Capability::Read],
        Some("2000-01-01T00:00:00Z".to_string()),
        None,
        "test",
    )
    .expect("create expired");
    assert!(auth::authenticate(&store, &expired.token).is_err());
}

#[test]
fn token_rotation_and_revocation_propagate_to_open_sessions() {
    let mut store = store();
    let issued =
        create_client(&mut store, "beta", [Capability::Read], None, None, "test").expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::allow_all());

    assert_eq!(
        call(&mut server, "vault_stats", json!({}))["result"]["isError"],
        json!(false)
    );

    // Rotation ends the already open session as well as the old token.
    let rotated = rotate_token(server.store_mut(), "beta", "test").expect("rotate");
    assert!(auth::authenticate(server.store(), &issued.token).is_err());
    assert!(auth::authenticate(server.store(), &rotated.token).is_ok());
    let response = call(&mut server, "vault_stats", json!({}));
    assert_eq!(response["result"]["isError"], json!(true));
    assert!(response["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("authentication failed"));

    // Revocation is likewise enforced for any session still open.
    revoke_client(server.store_mut(), "beta", "test").expect("revoke");
    let response = call(&mut server, "vault_stats", json!({}));
    assert_eq!(response["result"]["isError"], json!(true));
}

#[test]
fn capabilities_are_enforced_at_the_tool_boundary_and_denials_are_audited() {
    let mut store = store();
    let memory = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "guarded"), "test")
        .expect("memory");
    let issued = create_client(
        &mut store,
        "reader",
        [Capability::Read, Capability::Search],
        None,
        None,
        "test",
    )
    .expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::allow_all());

    assert_eq!(
        call(&mut server, "memory_recall", json!({ "id": memory.id }))["result"]["isError"],
        json!(false)
    );

    for (tool, arguments) in [
        (
            "memory_create",
            json!({ "kind": "semantic", "content": "no" }),
        ),
        ("memory_delete", json!({ "id": memory.id, "confirm": true })),
        ("memory_audit", json!({})),
        ("index_maintain", json!({})),
    ] {
        let response = call(&mut server, tool, arguments);
        assert_eq!(
            response["result"]["isError"],
            json!(true),
            "{tool} was allowed: {response}"
        );
    }

    // The memory survived the unauthorized delete.
    assert!(server.store().get_memory(&memory.id).unwrap().is_some());

    let denials = server
        .store()
        .audit_entries(100)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.action == "security.permission_denied")
        .count();
    assert_eq!(denials, 4);
}

#[test]
fn capability_changes_apply_to_open_sessions_and_are_audited() {
    let mut store = store();
    let issued =
        create_client(&mut store, "gamma", [Capability::Read], None, None, "test").expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::allow_all());

    let denied = call(
        &mut server,
        "memory_create",
        json!({ "kind": "semantic", "content": "later allowed" }),
    );
    assert_eq!(denied["result"]["isError"], json!(true));

    set_capabilities(
        server.store_mut(),
        "gamma",
        [Capability::Read, Capability::Create],
        "test",
    )
    .expect("grant");
    let allowed = call(
        &mut server,
        "memory_create",
        json!({ "kind": "semantic", "content": "later allowed" }),
    );
    assert_eq!(allowed["result"]["isError"], json!(false), "{allowed}");

    let changed = server
        .store()
        .audit_entries(100)
        .unwrap()
        .into_iter()
        .filter(|entry| entry.action == "security.client_capabilities_changed")
        .count();
    assert_eq!(changed, 1);
}

#[test]
fn read_does_not_imply_the_search_capability() {
    let mut store = store();
    let memory = store
        .create_memory(&NewMemory::new(MemoryKind::Semantic, "scoped"), "test")
        .expect("memory");
    let issued = create_client(
        &mut store,
        "reader-only",
        [Capability::Read],
        None,
        None,
        "test",
    )
    .expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::allow_all());

    assert_eq!(
        call(&mut server, "memory_recall", json!({ "id": memory.id }))["result"]["isError"],
        json!(false)
    );
    assert_eq!(
        call(&mut server, "memory_search", json!({ "query": "scoped" }))["result"]["isError"],
        json!(true)
    );
    assert_eq!(
        call(&mut server, "context_assemble", json!({ "task": "scoped" }))["result"]["isError"],
        json!(true)
    );
}

#[test]
fn an_agent_cannot_self_assert_trusted_verification_without_admin() {
    let mut store = store();
    let issued = create_client(
        &mut store,
        "writer",
        [Capability::Read, Capability::Create],
        None,
        None,
        "test",
    )
    .expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::allow_all());

    let claimed = call(
        &mut server,
        "memory_create",
        json!({ "kind": "semantic", "content": "trusted?", "verification": "verified" }),
    );
    assert_eq!(claimed["result"]["isError"], json!(true), "{claimed}");

    let honest = call(
        &mut server,
        "memory_create",
        json!({ "kind": "semantic", "content": "unverified", "verification": "unverified" }),
    );
    assert_eq!(honest["result"]["isError"], json!(false), "{honest}");
}

#[test]
fn server_policy_is_a_ceiling_over_client_grants() {
    let mut store = store();
    let issued = create_client(
        &mut store,
        "admin-client",
        [Capability::Admin],
        None,
        None,
        "test",
    )
    .expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::read_only());
    let response = call(&mut server, "memory_audit", json!({}));
    assert_eq!(response["result"]["isError"], json!(true));
}

#[test]
fn client_identity_is_derived_from_the_token_not_from_caller_input() {
    let mut store = store();
    let alpha = create_client(&mut store, "alpha", [Capability::Read], None, None, "test")
        .expect("create alpha");
    let beta = create_client(&mut store, "beta", [Capability::Read], None, None, "test")
        .expect("create beta");
    let principal = auth::authenticate(&store, &alpha.token).expect("authenticate alpha");
    assert_eq!(principal.client_id, alpha.record.id);
    assert_ne!(principal.client_id, beta.record.id);
    assert_eq!(principal.client_name, "alpha");

    // Forging another client's id into the token suffix does not authenticate.
    let forged = format!(
        "khem_{}_{}",
        beta.record.id,
        alpha.token.rsplit('_').next().unwrap()
    );
    assert!(auth::authenticate(&store, &forged).is_err());
}

#[test]
fn revalidation_observes_revocation_and_never_returns_a_revoked_principal() {
    let mut store = store();
    let issued =
        create_client(&mut store, "delta", [Capability::Read], None, None, "test").expect("create");
    let principal = auth::authenticate(&store, &issued.token).expect("authenticate");
    revalidate(&store, &principal).expect("still valid");
    revoke_client(&mut store, "delta", "test").expect("revoke");
    assert!(revalidate(&store, &principal).is_err());
    assert_eq!(list_clients(&store).unwrap().len(), 1);
}

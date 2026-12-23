//! Public-API integration tests for the MCP server.
//!
//! Every test drives `McpServer::handle_message` with raw JSON, exactly as a
//! stdio client would.

use khemnora_core::{
    Capability, McpServer, MemoryDecisionKind, NewDocument, NewEntity, NewMemoryDecision,
    NewRelationship, PermissionPolicy, Store,
};
use serde_json::{json, Value};
use tempfile::TempDir;

fn setup() -> McpServer {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    McpServer::new(store)
}

fn send(server: &mut McpServer, message: Value) -> Value {
    let line = server
        .handle_message(&message.to_string())
        .expect("expected a response");
    serde_json::from_str(&line).expect("response is JSON")
}

fn request(id: Value, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

fn call(server: &mut McpServer, name: &str, arguments: Value) -> Value {
    let response = send(
        server,
        request(
            json!(1),
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        ),
    );
    response["result"].clone()
}

/// Unwrap a successful tool result and parse its JSON text payload.
fn tool_ok(result: &Value) -> Value {
    assert_eq!(
        result["isError"].as_bool(),
        Some(false),
        "tool failed: {result}"
    );
    let text = result["content"][0]["text"].as_str().expect("text content");
    serde_json::from_str(text).expect("tool payload is JSON")
}

/// Unwrap a failed tool result and return its error text.
fn tool_err(result: &Value) -> String {
    assert_eq!(
        result["isError"].as_bool(),
        Some(true),
        "expected tool error: {result}"
    );
    result["content"][0]["text"]
        .as_str()
        .expect("error text")
        .to_string()
}

fn create(server: &mut McpServer, content: &str) -> Value {
    tool_ok(&call(
        server,
        "memory_create",
        json!({ "kind": "semantic", "content": content }),
    ))
}

fn created_id(created: &Value) -> String {
    created["id"].as_str().expect("memory id").to_string()
}

#[test]
fn initialize_returns_protocol_and_server_info() {
    let mut server = setup();
    let response = send(
        &mut server,
        request(
            json!(1),
            "initialize",
            json!({ "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test" } }),
        ),
    );
    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], 1);
    assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
    assert!(response["result"]["capabilities"]["tools"].is_object());
    assert_eq!(response["result"]["serverInfo"]["name"], "khemnora");
    assert_eq!(
        response["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
}

#[test]
fn notifications_get_no_response() {
    let mut server = setup();
    let response = server
        .handle_message(r#"{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}"#);
    assert!(response.is_none());
}

#[test]
fn ping_returns_empty_result() {
    let mut server = setup();
    let response = send(&mut server, request(json!(2), "ping", json!({})));
    assert_eq!(response["result"], json!({}));
    assert!(response["error"].is_null());
}

#[test]
fn tools_list_exposes_core_tools_with_schemas() {
    let mut server = setup();
    let response = send(&mut server, request(json!(3), "tools/list", json!({})));
    let tools = response["result"]["tools"].as_array().expect("tools array");
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "memory_search",
        "memory_recall",
        "context_assemble",
        "source_read",
        "relationship_query",
        "memory_create",
        "memory_update",
        "memory_correct",
        "memory_merge",
        "memory_archive",
        "memory_delete",
        "graph_query",
        "temporal_query",
        "project_context",
        "task_handoff",
        "index_maintain",
        "memory_audit",
        "vault_stats",
        "knowledge_query",
        "knowledge_claim",
        "knowledge_integrity",
        "knowledge_consolidate",
    ] {
        assert!(names.contains(&expected), "missing tool `{expected}`");
    }
    for tool in tools {
        assert!(tool["description"]
            .as_str()
            .is_some_and(|description| !description.is_empty()));
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(tool["inputSchema"]["properties"].is_object());
    }
}

#[test]
fn created_memory_is_searchable_and_recallable() {
    let mut server = setup();
    let created = tool_ok(&call(
        &mut server,
        "memory_create",
        json!({
            "kind": "semantic",
            "content": "Bangkok is the capital city of Thailand",
            "abstraction": "Thai capital",
            "tags": ["travel", "asia"],
            "cue_anchors": ["bangkok"],
            "confidence": 0.9,
            "verification": "verified"
        }),
    ));
    let id = created_id(&created);
    assert_eq!(created["kind"], "semantic");
    assert_eq!(created["confidence"], 0.9);
    assert_eq!(created["tags"], json!(["asia", "travel"]));

    let search = tool_ok(&call(
        &mut server,
        "memory_search",
        json!({ "query": "Bangkok Thailand capital", "limit": 5 }),
    ));
    let items = search["items"].as_array().expect("items");
    assert!(items
        .iter()
        .any(|item| item["id"].as_str() == Some(id.as_str())));
    assert!(items.iter().all(|item| item["score"].as_f64().is_some()));

    let recall = tool_ok(&call(&mut server, "memory_recall", json!({ "id": id })));
    assert_eq!(
        recall["memory"]["content"],
        "Bangkok is the capital city of Thailand"
    );
    assert_eq!(recall["tags"], json!(["asia", "travel"]));
    assert!(recall["sources"].as_array().expect("sources").is_empty());
    assert!(recall["revision_count"].as_u64().expect("revisions") >= 1);
}

#[test]
fn context_and_handoff_return_structured_json() {
    let mut server = setup();
    tool_ok(&call(
        &mut server,
        "memory_create",
        json!({
            "kind": "project",
            "content": "Ship KHEMNORA Phase 5 MCP integration",
            "tags": ["goal", "khemnora"]
        }),
    ));

    let context = tool_ok(&call(
        &mut server,
        "context_assemble",
        json!({ "task": "Ship Phase 5", "budget": 500, "max_memories": 5 }),
    ));
    assert!(context["sections"].is_array());
    assert_eq!(context["token_budget"], 500);
    assert!(context["tokens_used"].as_u64().is_some());

    let handoff = tool_ok(&call(
        &mut server,
        "task_handoff",
        json!({ "task": "Ship Phase 5", "budget": 500, "max_items": 5 }),
    ));
    assert_eq!(handoff["task"], "Ship Phase 5");
    assert!(handoff["evidence"].is_array());
    assert!(handoff["tokens_used"].as_u64().is_some());

    let project = tool_ok(&call(
        &mut server,
        "project_context",
        json!({ "task": "Ship Phase 5", "tag": "khemnora", "budget": 400 }),
    ));
    assert_eq!(project["scope"]["tag"], "khemnora");
    assert!(project["context"]["sections"].is_array());
}

#[test]
fn delete_requires_confirm() {
    let mut server = setup();
    let id = created_id(&create(&mut server, "Delete me"));

    let error = tool_err(&call(&mut server, "memory_delete", json!({ "id": id })));
    assert!(error.contains("confirm"));

    // The memory is untouched by the refused delete.
    let recall = tool_ok(&call(&mut server, "memory_recall", json!({ "id": id })));
    assert_eq!(recall["memory"]["content"], "Delete me");

    let deleted = tool_ok(&call(
        &mut server,
        "memory_delete",
        json!({ "id": id, "confirm": true }),
    ));
    assert_eq!(deleted["deleted"], true);

    let after = call(&mut server, "memory_recall", json!({ "id": id }));
    assert_eq!(after["isError"].as_bool(), Some(true));
}

#[test]
fn unknown_method_returns_method_not_found() {
    let mut server = setup();
    let response = send(&mut server, request(json!(9), "bogus/method", json!({})));
    assert_eq!(response["error"]["code"], -32601);
}

#[test]
fn malformed_json_returns_parse_error() {
    let mut server = setup();
    let response = server
        .handle_message("{ definitely not json")
        .expect("parse error response");
    let value: Value = serde_json::from_str(&response).expect("response is JSON");
    assert_eq!(value["id"], Value::Null);
    assert_eq!(value["error"]["code"], -32700);
}

#[test]
fn search_pages_are_structured() {
    let mut server = setup();
    for index in 0..3 {
        create(&mut server, &format!("Memory number {index}"));
    }

    let first = tool_ok(&call(
        &mut server,
        "memory_search",
        json!({ "limit": 2, "offset": 0 }),
    ));
    assert_eq!(first["limit"], 2);
    assert_eq!(first["offset"], 0);
    assert_eq!(first["returned"], 2);
    assert_eq!(first["items"].as_array().expect("items").len(), 2);
    assert_eq!(first["next_offset"], 2);
    // Retrieval metadata is exposed without leaking model files or paths.
    assert_eq!(first["embedding"]["provider"], "hashing");
    assert_eq!(first["embedding"]["dimensions"], 256);

    let second = tool_ok(&call(
        &mut server,
        "memory_search",
        json!({ "limit": 2, "offset": 2 }),
    ));
    assert_eq!(second["offset"], 2);
    assert_eq!(second["returned"], 1);
    assert_eq!(second["next_offset"], Value::Null);
}

#[test]
fn server_uses_the_configured_embedder() {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    let mut server =
        McpServer::new(store).with_embedder(Box::new(khemnora_core::HashingEmbedder::new(128)));
    create(&mut server, "custom width memory");
    let search = tool_ok(&call(
        &mut server,
        "memory_search",
        json!({ "query": "custom width", "limit": 5 }),
    ));
    assert_eq!(search["embedding"]["dimensions"], 128);
}

#[test]
fn thai_content_round_trips() {
    let mut server = setup();
    let content = "ความจำภาษาไทย: กรุงเทพเป็นเมืองหลวงของประเทศไทย";
    let created = tool_ok(&call(
        &mut server,
        "memory_create",
        json!({ "kind": "semantic", "content": content, "tags": ["ภาษาไทย"] }),
    ));
    let id = created_id(&created);

    let recall = tool_ok(&call(&mut server, "memory_recall", json!({ "id": id })));
    assert_eq!(recall["memory"]["content"], content);
    assert_eq!(recall["tags"], json!(["ภาษาไทย"]));

    let search = tool_ok(&call(
        &mut server,
        "memory_search",
        json!({ "query": content, "limit": 5 }),
    ));
    assert!(search["items"]
        .as_array()
        .expect("items")
        .iter()
        .any(|item| item["id"].as_str() == Some(id.as_str())));
}

#[test]
fn temporal_query_filters_by_valid_at() {
    let mut server = setup();
    let old = tool_ok(&call(
        &mut server,
        "memory_create",
        json!({
            "kind": "semantic",
            "content": "Old policy",
            "valid_from": "2020-01-01T00:00:00Z",
            "valid_to": "2021-01-01T00:00:00Z"
        }),
    ));
    let current = tool_ok(&call(
        &mut server,
        "memory_create",
        json!({
            "kind": "semantic",
            "content": "Current policy",
            "valid_from": "2021-01-01T00:00:00Z"
        }),
    ));

    let now = tool_ok(&call(
        &mut server,
        "temporal_query",
        json!({ "valid_at": "2022-06-01T00:00:00Z" }),
    ));
    let items = now["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], current["id"]);
    assert_eq!(now["next_offset"], Value::Null);

    let earlier = tool_ok(&call(
        &mut server,
        "temporal_query",
        json!({ "valid_at": "2020-06-01T00:00:00Z" }),
    ));
    let items = earlier["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], old["id"]);
}

#[test]
fn graph_tools_return_entities_and_relationships() {
    let mut server = setup();
    let alpha = server
        .store_mut()
        .create_entity(&NewEntity::new("Alpha", "project"), "test")
        .expect("alpha entity");
    let beta = server
        .store_mut()
        .create_entity(&NewEntity::new("Beta", "project"), "test")
        .expect("beta entity");
    server
        .store_mut()
        .create_relationship(
            &NewRelationship::new(&alpha.id, "related_to", &beta.id),
            "test",
        )
        .expect("relationship");

    let relationships = tool_ok(&call(
        &mut server,
        "relationship_query",
        json!({ "entity_id": alpha.id.clone() }),
    ));
    let items = relationships["relationships"]
        .as_array()
        .expect("relationships");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["type"], "related_to");
    assert_eq!(items[0]["from"], alpha.id);
    assert_eq!(items[0]["to"], beta.id);

    let graph = tool_ok(&call(
        &mut server,
        "graph_query",
        json!({ "entity_id": alpha.id.clone(), "depth": 2 }),
    ));
    assert_eq!(graph["root"], alpha.id);
    assert_eq!(graph["depth"], 2);
    assert_eq!(graph["entities"].as_array().expect("entities").len(), 2);
    assert_eq!(
        graph["relationships"]
            .as_array()
            .expect("relationships")
            .len(),
        1
    );

    let missing = call(
        &mut server,
        "relationship_query",
        json!({ "entity_id": "does-not-exist" }),
    );
    assert_eq!(missing["isError"].as_bool(), Some(true));
}

#[test]
fn update_correct_archive_and_merge() {
    let mut server = setup();
    let first = created_id(&create(&mut server, "First draft"));
    let second = created_id(&create(&mut server, "Second draft"));

    let updated = tool_ok(&call(
        &mut server,
        "memory_update",
        json!({ "id": first, "content": "First revised", "importance": 0.8, "tags": ["revised"] }),
    ));
    assert_eq!(updated["content"], "First revised");
    assert_eq!(updated["revision"], 2);

    let corrected = tool_ok(&call(
        &mut server,
        "memory_correct",
        json!({ "id": first, "content": "First corrected", "reason": "typo fix" }),
    ));
    assert_eq!(corrected["content"], "First corrected");
    assert_eq!(corrected["revision"], 3);

    let missing_reason = tool_err(&call(
        &mut server,
        "memory_correct",
        json!({ "id": first, "content": "no reason given" }),
    ));
    assert!(missing_reason.contains("reason"));

    let merged = tool_ok(&call(
        &mut server,
        "memory_merge",
        json!({ "source": second, "target": first, "note": "duplicate" }),
    ));
    assert_eq!(merged["merged_into"], first);
    let source_after = tool_ok(&call(&mut server, "memory_recall", json!({ "id": second })));
    assert!(source_after["memory"]["archived_at"].is_string());

    let archived = tool_ok(&call(&mut server, "memory_archive", json!({ "id": first })));
    assert!(archived["archived_at"].is_string());

    let search = tool_ok(&call(
        &mut server,
        "memory_search",
        json!({ "query": "First corrected", "limit": 10 }),
    ));
    assert!(search["items"]
        .as_array()
        .expect("items")
        .iter()
        .all(|item| item["id"].as_str() != Some(first.as_str())));
}

#[test]
fn source_read_honours_offset_and_limit() {
    let mut server = setup();
    let text = "Hello 世界, this is a source document.";
    let document = server
        .store_mut()
        .add_document(&NewDocument::new("Notes", text), "test")
        .expect("document");

    let window = tool_ok(&call(
        &mut server,
        "source_read",
        json!({ "document_id": document.id.clone(), "offset": 1, "limit": 5 }),
    ));
    // Offset 1 skips the leading `H`, so five characters start at `e`.
    assert_eq!(window["content"], "ello ");
    assert_eq!(window["returned_chars"], 5);
    assert_eq!(window["total_chars"], text.chars().count());
    assert_eq!(window["truncated"], true);

    let full = tool_ok(&call(
        &mut server,
        "source_read",
        json!({ "document_id": document.id, "offset": 0, "limit": 1000 }),
    ));
    assert_eq!(full["content"], text);
    assert_eq!(full["truncated"], false);

    let missing = call(
        &mut server,
        "source_read",
        json!({ "document_id": "no-such-document" }),
    );
    assert_eq!(missing["isError"].as_bool(), Some(true));
}

#[test]
fn index_maintenance_audit_and_vault_stats() {
    let mut server = setup();
    create(&mut server, "Indexed memory");

    let rebuild = tool_ok(&call(
        &mut server,
        "index_maintain",
        json!({ "rebuild": true }),
    ));
    assert_eq!(rebuild["mode"], "rebuild");
    assert!(rebuild["report"]["memories_scanned"].as_u64().unwrap() >= 1);
    assert!(rebuild["report"]["fts_updated"].as_u64().unwrap() >= 1);

    let incremental = tool_ok(&call(&mut server, "index_maintain", json!({})));
    assert_eq!(incremental["mode"], "incremental");
    assert_eq!(incremental["report"]["fts_updated"], 0);

    let audit = tool_ok(&call(&mut server, "memory_audit", json!({ "limit": 5 })));
    assert_eq!(audit["limit"], 5);
    assert_eq!(audit["offset"], 0);
    assert!(!audit["items"].as_array().expect("items").is_empty());

    let stats = tool_ok(&call(&mut server, "vault_stats", json!({})));
    assert!(stats["stats"]["memories_total"].as_u64().unwrap() >= 1);
    assert!(stats["schema_version"].as_u64().unwrap() >= 1);
}

#[test]
fn invalid_params_return_minus_32602() {
    let mut server = setup();

    let missing_name = send(
        &mut server,
        request(json!(5), "tools/call", json!({ "arguments": {} })),
    );
    assert_eq!(missing_name["error"]["code"], -32602);

    let bad_arguments = send(
        &mut server,
        request(
            json!(6),
            "tools/call",
            json!({ "name": "memory_search", "arguments": 4 }),
        ),
    );
    assert_eq!(bad_arguments["error"]["code"], -32602);

    let bad_kind = tool_err(&call(
        &mut server,
        "memory_create",
        json!({ "kind": "not-a-kind", "content": "x" }),
    ));
    assert!(bad_kind.contains("unknown memory kind"));
}

#[test]
fn knowledge_tools_cover_claim_query_integrity_and_consolidation() {
    let mut server = setup();
    let target = created_id(&create(&mut server, "Acme employs 120 people"));
    let member = created_id(&create(&mut server, "Acme headcount is 120"));

    let claim = tool_ok(&call(
        &mut server,
        "knowledge_claim",
        json!({
            "subject": "Acme",
            "predicate": "employees",
            "object": "120",
            "number": 120,
            "unit": "people",
            "memory_id": target,
            "valid_from": "2024-01-01T00:00:00Z",
            "valid_to": "2025-01-01T00:00:00Z",
        }),
    ));
    let claim_id = claim["claim"]["id"].as_str().expect("claim id");

    let query = tool_ok(&call(
        &mut server,
        "knowledge_query",
        json!({ "claim_id": claim_id }),
    ));
    assert_eq!(query["claim"]["subject_text"], "Acme");
    assert!(query["confidence"]["value"].as_f64().unwrap() <= 0.75);
    assert!(query["confidence"]["unknowns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|unknown| unknown.as_str().unwrap_or_default().contains("reliability")));
    assert_eq!(query["history"].as_array().unwrap().len(), 1);

    let second_claim = tool_ok(&call(
        &mut server,
        "knowledge_claim",
        json!({
            "subject": "Acme",
            "predicate": "employees",
            "object": "130",
            "number": 130,
            "unit": "people",
            "memory_id": member.clone(),
            "valid_from": "2024-01-01T00:00:00Z",
            "valid_to": "2025-01-01T00:00:00Z",
        }),
    ));
    let second_claim_id = second_claim["claim"]["id"].as_str().expect("claim id");
    let compared = tool_ok(&call(
        &mut server,
        "knowledge_query",
        json!({ "claim_id": claim_id, "compare_claim_id": second_claim_id }),
    ));
    assert_eq!(compared["comparison"]["relation"], "contradicts");
    assert!(compared["comparison"]["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .any(|reason| reason
            .as_str()
            .unwrap_or_default()
            .contains("contradiction")));

    let integrity = tool_ok(&call(
        &mut server,
        "knowledge_integrity",
        json!({ "near_threshold": 0.4, "limit": 10 }),
    ));
    assert_eq!(integrity["bounded"], true);

    let preview = tool_ok(&call(
        &mut server,
        "knowledge_consolidate",
        json!({ "action": "memory_preview", "target_id": target, "member_ids": [member] }),
    ));
    assert_eq!(preview["conflicts"], json!([]));

    let proposal = tool_ok(&call(
        &mut server,
        "knowledge_consolidate",
        json!({
            "action": "memory_propose",
            "target_id": target,
            "member_ids": [member],
            "rationale": "same fact",
        }),
    ));
    let proposal_id = proposal["id"].as_str().expect("proposal id");

    let reviewed = tool_ok(&call(
        &mut server,
        "knowledge_consolidate",
        json!({ "action": "review", "proposal_id": proposal_id, "approve": true }),
    ));
    assert_eq!(reviewed["status"], "approved");

    let applied = tool_ok(&call(
        &mut server,
        "knowledge_consolidate",
        json!({ "action": "apply", "proposal_id": proposal_id }),
    ));
    assert_eq!(applied["proposal"]["status"], "applied");

    let reverted = tool_ok(&call(
        &mut server,
        "knowledge_consolidate",
        json!({ "action": "revert", "proposal_id": proposal_id }),
    ));
    assert_eq!(reverted["proposal"]["status"], "reverted");
}

#[test]
fn every_advertised_tool_has_an_enforced_capability() {
    let catalog = khemnora_core::tool_catalog();
    assert!(!catalog.is_empty());
    assert_eq!(
        khemnora_core::tools_without_capability(),
        Vec::<String>::new()
    );
    for tool in catalog {
        assert!(tool.capability.is_some(), "{} has no capability", tool.name);
    }
}

#[test]
fn cognitive_tools_are_advertised_and_capability_mapped() {
    let catalog = khemnora_core::tool_catalog();
    let names: Vec<&str> = catalog.iter().map(|tool| tool.name.as_str()).collect();
    for expected in [
        "memory_observe",
        "memory_context",
        "memory_associate",
        "memory_consolidate",
        "memory_reflect",
        "memory_inspect",
        "memory_policy",
        "memory_proposal",
        "memory_context_package",
        "memory_decision",
        "memory_feedback",
        "memory_maintenance",
        "memory_learning",
        "memory_utility",
        "memory_evolution",
        "memory_insights",
        "runtime_status",
    ] {
        assert!(names.contains(&expected), "missing tool `{expected}`");
    }
    assert_eq!(
        khemnora_core::tools_without_capability(),
        Vec::<String>::new()
    );
    let capability = |name: &str| {
        catalog
            .iter()
            .find(|tool| tool.name == name)
            .and_then(|tool| tool.capability)
    };
    assert_eq!(capability("memory_observe"), Some(Capability::Create));
    assert_eq!(capability("memory_context"), Some(Capability::Search));
    assert_eq!(capability("memory_associate"), Some(Capability::Update));
    assert_eq!(capability("memory_consolidate"), Some(Capability::Update));
    assert_eq!(capability("memory_reflect"), Some(Capability::Update));
    assert_eq!(capability("memory_inspect"), Some(Capability::Read));
    assert_eq!(capability("memory_policy"), Some(Capability::Admin));
    assert_eq!(capability("memory_proposal"), Some(Capability::Update));
    assert_eq!(
        capability("memory_context_package"),
        Some(Capability::Search)
    );
    assert_eq!(capability("memory_decision"), Some(Capability::Read));
    assert_eq!(capability("memory_feedback"), Some(Capability::Update));
    assert_eq!(capability("memory_maintenance"), Some(Capability::Admin));
    assert_eq!(capability("memory_learning"), Some(Capability::Update));
    assert_eq!(capability("memory_utility"), Some(Capability::Read));
    assert_eq!(capability("memory_evolution"), Some(Capability::Update));
    assert_eq!(capability("memory_insights"), Some(Capability::Read));
    assert_eq!(capability("runtime_status"), Some(Capability::Read));
}

#[test]
fn read_only_policy_denies_memory_observe_but_allows_memory_inspect() {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    let mut server = McpServer::with_permissions(store, PermissionPolicy::read_only());

    let denied = call(
        &mut server,
        "memory_observe",
        json!({ "content": "Should not be observed" }),
    );
    let error = tool_err(&denied);
    assert!(error.contains("permission denied"), "{error}");
    assert!(error.contains("create"), "{error}");

    let overview = tool_ok(&call(&mut server, "memory_inspect", json!({})));
    assert!(overview["memories_by_layer"].is_object());
    assert_eq!(overview["autonomy"]["autonomy"], "assisted");
}

#[test]
fn memory_policy_set_get_list_delete_round_trip_under_admin() {
    let mut server = setup();
    let set = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({
            "action": "set",
            "scope_kind": "agent",
            "scope_id": "agent-a",
            "autonomy": "autonomous",
            "allow_operations": ["create_memory"],
            "allow_kinds": ["episodic"],
            "require_approval": ["delete_memory"],
            "max_importance": 0.5,
            "allow_sensitive": true
        }),
    ));
    assert_eq!(set["scope"]["kind"], "agent");
    assert_eq!(set["scope"]["id"], "agent-a");
    assert_eq!(set["autonomy"], "autonomous");
    assert_eq!(set["allowed_operations"], json!(["create_memory"]));
    assert_eq!(set["allowed_kinds"], json!(["episodic"]));
    assert_eq!(set["require_approval"], json!(["delete_memory"]));
    assert_eq!(set["max_auto_importance"], 0.5);
    assert_eq!(set["allow_sensitive"], true);

    let get = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "get", "scope_kind": "agent", "scope_id": "agent-a" }),
    ));
    assert_eq!(get["policy"]["autonomy"], "autonomous");
    assert_eq!(get["policy"]["max_auto_importance"], 0.5);

    let list = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "list" }),
    ));
    assert_eq!(list["count"], 2, "policies: {}", list["policies"]);
    assert!(list["policies"]
        .as_array()
        .expect("policies")
        .iter()
        .any(|policy| policy["scope"]["id"] == "agent-a"));

    let deleted = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "delete", "scope_kind": "agent", "scope_id": "agent-a" }),
    ));
    assert_eq!(deleted["deleted"], true);

    let after = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "get", "scope_kind": "agent", "scope_id": "agent-a" }),
    ));
    assert!(after["policy"].is_null());
}

#[test]
fn read_only_policy_denies_memory_maintenance_but_allows_memory_decision() {
    let mut store = Store::open_in_memory().expect("open store");
    store.migrate().expect("migrate");
    let mut server = McpServer::with_permissions(store, PermissionPolicy::read_only());

    let denied = call(
        &mut server,
        "memory_maintenance",
        json!({ "action": "list" }),
    );
    let error = tool_err(&denied);
    assert!(error.contains("permission denied"), "{error}");
    assert!(error.contains("admin"), "{error}");

    let decisions = tool_ok(&call(&mut server, "memory_decision", json!({ "limit": 5 })));
    assert_eq!(decisions["count"], 0);
    assert_eq!(decisions["decisions"], json!([]));
}

#[test]
fn memory_context_package_is_budgeted_and_identifiable() {
    let mut server = setup();
    for index in 0..5 {
        create(
            &mut server,
            &format!(
                "Rust ownership note {index}: ownership prevents data races and memory safety bugs"
            ),
        );
    }

    let package = tool_ok(&call(
        &mut server,
        "memory_context_package",
        json!({
            "task": "Rust ownership memory safety",
            "goal": "explain ownership",
            "token_budget": 120,
            "max_items": 2,
        }),
    ));
    assert!(package["tokens_used"].as_u64().unwrap() <= 120);
    let items = package["items"].as_array().expect("items");
    assert!(!items.is_empty(), "{package}");
    assert!(items.len() <= 2);
    for item in items {
        assert!(!item["memory_id"].as_str().expect("memory id").is_empty());
    }
    assert!(package["render"].is_null());

    let rendered = tool_ok(&call(
        &mut server,
        "memory_context_package",
        json!({ "task": "Rust ownership memory safety", "render": true }),
    ));
    let first_id = rendered["items"][0]["memory_id"]
        .as_str()
        .expect("rendered memory id");
    assert!(rendered["render"]
        .as_str()
        .expect("rendered markdown")
        .contains(first_id));
}

#[test]
fn memory_policy_score_and_limits_round_trip() {
    let mut server = setup();

    let default = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "score_get" }),
    ));
    assert_eq!(default["weights"]["goal_relevance"], 0.14);

    let set = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "score_set", "novelty": 0.2, "contradiction_risk": 0.05 }),
    ));
    assert_eq!(set["weights"]["novelty"], 0.2);
    assert_eq!(set["weights"]["contradiction_risk"], 0.05);
    assert_eq!(
        set["weights"]["confidence"], 0.08,
        "untouched weight keeps its value"
    );

    let json_set = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "score_set", "json_weights": { "recurrence": 0.1 } }),
    ));
    assert_eq!(json_set["weights"]["recurrence"], 0.1);
    assert_eq!(json_set["weights"]["novelty"], 0.2);

    let unknown = tool_err(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "score_set", "json_weights": { "bogus": 1 } }),
    ));
    assert!(unknown.contains("unknown score weight"), "{unknown}");

    let limits = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({
            "action": "limits_set",
            "scope_kind": "agent",
            "scope_id": "agent-a",
            "max_creations_per_hour": 5,
            "protected_kinds": ["episodic"]
        }),
    ));
    assert_eq!(limits["scope"]["id"], "agent-a");
    assert_eq!(limits["max_creations_per_hour"], 5);
    assert_eq!(limits["protected_kinds"], json!(["episodic"]));

    let got = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "limits_get", "scope_kind": "agent", "scope_id": "agent-a" }),
    ));
    assert_eq!(got["limits"]["max_creations_per_hour"], 5);

    let list = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "limits_list" }),
    ));
    // The migration seeds one global default; the agent row is added above.
    assert_eq!(list["count"], 2);
    assert!(list["limits"]
        .as_array()
        .expect("limits")
        .iter()
        .any(|limits| limits["scope"]["id"] == "agent-a"));

    let deleted = tool_ok(&call(
        &mut server,
        "memory_policy",
        json!({ "action": "limits_delete", "scope_kind": "agent", "scope_id": "agent-a" }),
    ));
    assert_eq!(deleted["deleted"], true);
}

#[test]
fn memory_feedback_records_and_reverts_adjustments() {
    let mut server = setup();
    let memory_id = created_id(&create(&mut server, "Feedback target memory"));

    let recorded = tool_ok(&call(
        &mut server,
        "memory_feedback",
        json!({
            "action": "record",
            "task": "answer the question",
            "useful": [memory_id],
            "self_evaluation": "the answer was grounded"
        }),
    ));
    let feedback_id = recorded["feedback"]["id"]
        .as_str()
        .expect("feedback id")
        .to_string();
    assert_eq!(recorded["feedback"]["applied"], true);
    assert_eq!(
        recorded["adjustments"]
            .as_array()
            .expect("adjustments")
            .len(),
        1
    );
    assert_eq!(recorded["adjustments"][0]["signal"], "useful");

    let shown = tool_ok(&call(
        &mut server,
        "memory_feedback",
        json!({ "action": "show", "id": feedback_id }),
    ));
    assert_eq!(shown["count"], 1);

    let listed = tool_ok(&call(
        &mut server,
        "memory_feedback",
        json!({ "action": "list", "limit": 5 }),
    ));
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["feedback"][0]["id"], feedback_id);

    let reverted = tool_ok(&call(
        &mut server,
        "memory_feedback",
        json!({ "action": "revert", "id": feedback_id }),
    ));
    assert_eq!(reverted["reverted"], 1);
}

#[test]
fn memory_maintenance_embedding_task_runs_to_completion() {
    let mut server = setup();
    create(&mut server, "Maintenance embedding memory");

    let created = tool_ok(&call(
        &mut server,
        "memory_maintenance",
        json!({
            "action": "create",
            "kind": "embedding",
            "batch_size": 10,
            "max_batches": 2,
            "agent_id": "test-agent"
        }),
    ));
    let task_id = created["id"].as_str().expect("task id").to_string();
    assert_eq!(created["status"], "pending");

    let run = tool_ok(&call(
        &mut server,
        "memory_maintenance",
        json!({ "action": "run", "id": task_id, "worker": "test-worker" }),
    ));
    assert_eq!(run["status"], "completed");
    assert_eq!(run["kind"], "embedding");

    let shown = tool_ok(&call(
        &mut server,
        "memory_maintenance",
        json!({ "action": "show", "id": task_id }),
    ));
    assert_eq!(shown["status"], "completed");

    let listed = tool_ok(&call(
        &mut server,
        "memory_maintenance",
        json!({ "action": "list", "status": "completed" }),
    ));
    assert!(listed["tasks"]
        .as_array()
        .expect("tasks")
        .iter()
        .any(|task| task["id"] == task_id));
}

#[test]
fn memory_intelligence_learning_utility_and_evolution_are_exposed() {
    let mut server = setup();
    let useful = created_id(&create(&mut server, "Rust ownership prevents data races"));
    let noisy = created_id(&create(
        &mut server,
        "Rust ownership prevents data races in the embedded runtime",
    ));
    tool_ok(&call(
        &mut server,
        "memory_context",
        json!({ "query": "rust ownership data races", "project_id": "p1", "limit": 10 }),
    ));

    for (memory_id, signal) in [(useful.as_str(), "useful"), (noisy.as_str(), "irrelevant")] {
        tool_ok(&call(
            &mut server,
            "memory_learning",
            json!({
                "action": "label",
                "memory_id": memory_id,
                "signal": signal,
                "project_id": "p1"
            }),
        ));
    }

    let insights = tool_ok(&call(
        &mut server,
        "memory_insights",
        json!({ "limit": 10 }),
    ));
    assert!(insights["progress"]["samples"].as_i64().unwrap() >= 1);
    assert!(insights["most_useful"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["memory_id"] == useful));

    let weights = tool_ok(&call(
        &mut server,
        "memory_learning",
        json!({ "action": "weights", "context": "project:p1" }),
    ));
    assert_eq!(weights["count"], 1);
    assert_eq!(weights["weights"][0]["samples"], 2);

    let history = tool_ok(&call(
        &mut server,
        "memory_learning",
        json!({ "action": "history", "context": "project:p1" }),
    ));
    assert!(history["count"].as_i64().unwrap() >= 1);

    let utility = tool_ok(&call(
        &mut server,
        "memory_utility",
        json!({ "action": "history", "memory_id": useful, "limit": 10 }),
    ));
    assert!(utility["count"].as_i64().unwrap() >= 1);

    let evolution = tool_ok(&call(
        &mut server,
        "memory_evolution",
        json!({ "action": "run", "limit": 20 }),
    ));
    assert_eq!(evolution["status"], "completed");
    assert!(!evolution["findings"].as_array().unwrap().is_empty());

    let reset = tool_ok(&call(
        &mut server,
        "memory_learning",
        json!({ "action": "reset", "context": "project:p1" }),
    ));
    assert_eq!(reset["contexts_reset"], 1);

    let runtime = tool_ok(&call(&mut server, "runtime_status", json!({})));
    assert!(runtime["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|component| component["id"] == "vault_database"));
}

#[test]
fn two_mcp_servers_share_one_vault_without_lost_updates() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("vault").join("khemnora.db");
    let mut first_store = Store::open(&path).expect("open");
    first_store.migrate().expect("migrate");
    let second_store = Store::open(&path).expect("second connection");
    let mut first = McpServer::new(first_store);
    let mut second = McpServer::new(second_store);

    let created = tool_ok(&call(
        &mut first,
        "memory_create",
        json!({ "kind": "semantic", "content": "shared across MCP servers" }),
    ));
    let id = created_id(&created);
    let seen = tool_ok(&call(&mut second, "memory_recall", json!({ "id": id })));
    let revision = seen["memory"]["revision"].as_i64().expect("revision");
    let updated = tool_ok(&call(
        &mut second,
        "memory_update",
        json!({
            "id": id,
            "content": "shared across MCP servers, updated",
            "expected_revision": revision
        }),
    ));
    assert_eq!(updated["revision"], revision + 1);
    // The first connection has the stale revision and must not overwrite.
    let stale = tool_err(&call(
        &mut first,
        "memory_update",
        json!({
            "id": id,
            "content": "stale overwrite",
            "expected_revision": revision
        }),
    ));
    assert!(stale.contains("expected"), "{stale}");
    let final_state = tool_ok(&call(&mut first, "memory_recall", json!({ "id": id })));
    assert_eq!(
        final_state["memory"]["content"],
        "shared across MCP servers, updated"
    );
}

#[test]
fn memory_inspect_can_attach_decisions() {
    let mut server = setup();
    let memory_id = created_id(&create(&mut server, "Decision-linked memory"));
    let mut record = NewMemoryDecision::new(
        "agent-a",
        "Decision-linked memory",
        MemoryDecisionKind::Remember,
        "stored because it is new",
    );
    record.memory_id = Some(memory_id.clone());
    server
        .store_mut()
        .record_memory_decision(&record)
        .expect("record decision");

    let inspection = tool_ok(&call(
        &mut server,
        "memory_inspect",
        json!({ "id": memory_id, "include_decisions": true }),
    ));
    let decisions = inspection["decisions"].as_array().expect("decisions");
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0]["decision"], "remember");
    assert_eq!(decisions[0]["memory_id"], memory_id);

    let plain = tool_ok(&call(
        &mut server,
        "memory_inspect",
        json!({ "id": memory_id }),
    ));
    assert!(plain["decisions"].is_null());

    let decision_list = tool_ok(&call(
        &mut server,
        "memory_decision",
        json!({ "agent_id": "agent-a", "limit": 5 }),
    ));
    assert_eq!(decision_list["count"], 1);
}

#[test]
fn memory_observe_returns_a_proposal_under_the_default_assisted_policy() {
    let mut server = setup();
    let outcome = tool_ok(&call(
        &mut server,
        "memory_observe",
        json!({
            "content": "KHEMNORA stores memories locally in SQLite",
            "tags": ["architecture"]
        }),
    ));
    assert_eq!(outcome["policy"]["autonomy"], "assisted");
    assert_eq!(outcome["candidates"][0]["decision"], "proposed");
    assert!(outcome["created"].as_array().expect("created").is_empty());
    let proposal_id = outcome["proposals"][0]
        .as_str()
        .expect("proposal id")
        .to_string();

    let shown = tool_ok(&call(
        &mut server,
        "memory_proposal",
        json!({ "action": "show", "id": proposal_id }),
    ));
    assert_eq!(shown["status"], "proposed");
    assert_eq!(shown["kind"], "encode");
}

#[test]
fn protocol_version_matches_the_server_implementation() {
    assert_eq!(khemnora_core::protocol_version(), "2024-11-05");
}

#[test]
fn serve_jsonrpc_answers_a_buffered_stream() {
    use std::io::Cursor;

    let server = setup();
    let input = Cursor::new(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n\
         {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n",
    );
    let mut output = Vec::new();
    khemnora_core::serve_jsonrpc(server, input, &mut output).expect("serve");
    let text = String::from_utf8(output).expect("utf8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    let tools: Value = serde_json::from_str(lines[1]).expect("json");
    assert!(!tools["result"]["tools"].as_array().unwrap().is_empty());
}

#[test]
fn graph_query_explains_a_memory_connection_without_writing() {
    let mut server = setup();
    let first = created_id(&create(&mut server, "The release train departs Friday."));
    let second = created_id(&create(&mut server, "Friday departures leave from four."));
    let entity = server
        .store_mut()
        .create_entity(&NewEntity::new("Release train", "concept"), "test")
        .expect("entity")
        .id;
    for memory in [&first, &second] {
        server
            .store_mut()
            .link_memory_entity(memory, &entity, "mentioned", "test")
            .expect("link");
    }
    let before = server.store().stats().expect("stats").memories_total;
    let result = tool_ok(&call(
        &mut server,
        "graph_query",
        json!({ "from_memory_id": first, "to_memory_id": second }),
    ));
    assert_eq!(result["connection"]["found"], true);
    assert!(result["connection"]["path"].as_array().unwrap().len() >= 3);
    assert_eq!(
        server.store().stats().expect("stats").memories_total,
        before,
        "graph exploration must stay read-only"
    );
}

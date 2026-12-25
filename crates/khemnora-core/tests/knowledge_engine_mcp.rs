//! End-to-end MCP tests for read-only external knowledge and combined Brain
//! retrieval. Uses an isolated temporary vault and Git repository.

use std::fs;
use std::path::Path;
use std::process::Command;

use khemnora_core::embedding::HashingEmbedder;
use khemnora_core::{
    auth, create_client, Capability, KnowledgeEngine, McpServer, MemoryKind, NewMemory,
    PermissionPolicy, SourceRequest, Store,
};
use serde_json::{json, Value};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "core.hooksPath=", "-c", "protocol.file.allow=always"])
        .args(args)
        .output()
        .expect("git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn send(server: &mut McpServer, message: Value) -> Value {
    let line = server
        .handle_message(&message.to_string())
        .expect("response");
    serde_json::from_str(&line).expect("json")
}

fn call(server: &mut McpServer, name: &str, arguments: Value) -> Value {
    let response = send(
        server,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    );
    let result = &response["result"];
    if result["isError"] == true {
        return json!({
            "isError": true,
            "error_text": result["content"][0]["text"].clone(),
        });
    }
    let text = result["content"][0]["text"].as_str().unwrap_or("");
    serde_json::from_str(text).unwrap_or(response)
}

struct Fixture {
    _root: tempfile::TempDir,
    store: Store,
    server: McpServer,
    source_id: String,
    memory_id: String,
    repo: tempfile::TempDir,
}

fn fixture(secret: &str) -> Fixture {
    let root = tempfile::tempdir().expect("root");
    let vault_dir = root.path().join("vault");
    fs::create_dir_all(&vault_dir).unwrap();
    let db_path = vault_dir.join("vault.db");
    let mut store = Store::open(&db_path).expect("store");
    store.migrate().expect("migrate");
    let memory = store
        .create_memory(
            &NewMemory::new(
                MemoryKind::Semantic,
                "Hybrid retrieval combines lexical and vector signals in the primary vault.",
            ),
            "test",
        )
        .expect("memory");
    let embedder = HashingEmbedder::default();
    store.reindex(&embedder).expect("reindex");

    let repo = tempfile::tempdir().expect("repo");
    git(repo.path(), &["init", "-q"]);
    git(
        repo.path(),
        &["config", "user.email", "test@example.invalid"],
    );
    git(repo.path(), &["config", "user.name", "Test"]);
    fs::write(
        repo.path().join("lib.rs"),
        "pub fn hybrid_search(query: &str) -> usize {\n    query.len()\n}\n",
    )
    .unwrap();
    fs::write(repo.path().join(".env"), format!("TOKEN={secret}\n")).unwrap();
    git(repo.path(), &["add", "lib.rs"]);
    git(repo.path(), &["add", ".env"]);
    git(repo.path(), &["commit", "-q", "-m", "fixture"]);

    let engine = KnowledgeEngine::for_vault(&vault_dir);
    let manifest = engine
        .add_source(SourceRequest {
            origin: repo.path().to_string_lossy().into_owned(),
            ..SourceRequest::default()
        })
        .expect("source");
    let mut server = McpServer::new(store);
    let _ = &mut server;
    drop(engine);
    Fixture {
        _root: root,
        store: Store::open(&db_path).expect("reopen"),
        server,
        source_id: manifest.source_id,
        memory_id: memory.id,
        repo,
    }
}

#[test]
fn mcp_knowledge_tools_are_read_only_and_never_promote() {
    let mut fx = fixture("mcp-test-secret-0123456789abcdef");
    let search = call(
        &mut fx.server,
        "knowledge_search",
        json!({ "query": "hybrid search", "symbol": "hybrid_search" }),
    );
    assert!(search["read_only"].as_bool().unwrap_or(false), "{search}");
    let hits = search["hits"].as_array().expect("hits");
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|hit| hit["untrusted_content"] == true));
    assert_eq!(hits[0]["provenance"]["source_id"], fx.source_id.as_str());

    // Sensitive files are not in the snapshot and cannot be read.
    let denied = call(
        &mut fx.server,
        "knowledge_read",
        json!({ "source_id": fx.source_id, "path": ".env" }),
    );
    assert_eq!(denied["isError"], true, "{denied}");
    let doc = call(
        &mut fx.server,
        "knowledge_read",
        json!({ "source_id": fx.source_id, "path": "lib.rs" }),
    );
    assert_eq!(doc["read_only"], true);
    assert_eq!(doc["untrusted_content"], true);
    assert!(doc["content"]
        .as_str()
        .unwrap_or("")
        .contains("hybrid_search"));
    assert!(!doc["content"]
        .as_str()
        .unwrap_or("")
        .contains("mcp-test-secret"));

    let brain = call(
        &mut fx.server,
        "brain_retrieve",
        json!({ "query": "hybrid retrieval", "limit": 5 }),
    );
    assert_eq!(brain["knowledge_read_only"], true);
    assert_eq!(brain["automatic_promotion"], false);
    assert!(brain["memory_count"].as_u64().unwrap_or(0) >= 1);
    assert!(brain["knowledge_count"].as_u64().unwrap_or(0) >= 1);
    let combined = brain["combined"].as_array().expect("combined");
    assert!(combined.iter().any(|item| item["kind"] == "user_memory"
        && item["untrusted_external"] == false
        && item["read_only"] == false));
    assert!(combined
        .iter()
        .any(|item| item["kind"] == "external_knowledge"
            && item["untrusted_external"] == true
            && item["read_only"] == true));
    assert_eq!(fx.store.stats().unwrap().memories_total, 1);
    let _ = (&fx.memory_id, &fx.repo);
}

#[test]
fn mcp_knowledge_tools_enforce_search_and_read_capabilities() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("vault.db");
    let mut store = Store::open(&path).unwrap();
    store.migrate().unwrap();
    let read_only_client = create_client(
        &mut store,
        "read-only",
        [Capability::Read],
        None,
        None,
        "test",
    )
    .unwrap();
    let principal = auth::authenticate(&store, &read_only_client.token).unwrap();
    let mut server = McpServer::authenticated(store, principal, PermissionPolicy::read_only());

    let denied = call(
        &mut server,
        "knowledge_search",
        json!({ "query": "anything" }),
    );
    // Denied calls return a JSON-RPC error or a tool error, never a payload.
    assert!(denied.get("hits").is_none(), "{denied}");
    let denied_brain = call(
        &mut server,
        "brain_retrieve",
        json!({ "query": "anything" }),
    );
    assert!(denied_brain.get("memories").is_none(), "{denied_brain}");
    // `knowledge_read` only needs Read; with no source it reports not found.
    let read = call(
        &mut server,
        "knowledge_read",
        json!({ "source_id": "src_missing", "path": "README.md" }),
    );
    assert!(read.get("content").is_none(), "{}", read);
}

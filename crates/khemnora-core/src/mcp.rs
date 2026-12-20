//! MCP (Model Context Protocol) server over stdio.
//!
//! JSON-RPC 2.0, one message per line. Protocol traffic goes to stdout;
//! diagnostics must go to stderr so stdout stays a clean transport.
//!
//! The server exposes the KHEMNORA core as MCP tools. Stored content is
//! untrusted data: tool output is always returned as data, never executed.

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use crate::audit::AuditAttribution;
use crate::auth::{revalidate, McpPrincipal};
use crate::context::{ContextProfile, ContextRequest};
use crate::db::{audit_attributed, Store};
use crate::embedding::HashingEmbedder;
use crate::error::{KhemnoraError, Result};
use crate::handoff::HandoffRequest;
use crate::models::{Entity, MemoryKind, MemoryPatch, NewMemory, Relationship, VerificationStatus};
use crate::retrieval::{RetrievalHit, RetrievalQuery};
use crate::security::{Capability, PermissionPolicy};
use crate::tokens::HeuristicTokenizer;

/// Actor recorded for every write made through MCP.
const ACTOR: &str = "mcp";
/// MCP protocol revision implemented by this server.
const PROTOCOL_VERSION: &str = "2024-11-05";
/// Maximum page size any tool returns.
const MAX_PAGE: usize = 100;
/// Characters of memory content included in search hit summaries.
const SNIPPET_CHARS: usize = 240;
/// Default characters returned by a source read.
const DEFAULT_SOURCE_CHARS: usize = 4_000;
/// Maximum graph traversal depth accepted from a tool argument.
const MAX_GRAPH_DEPTH: usize = 8;

// JSON-RPC error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// One MCP server instance bound to a vault.
pub struct McpServer {
    store: Store,
    /// Server-side capability ceiling.
    permissions: PermissionPolicy,
    /// Authenticated client, when authentication is enforced.
    principal: Option<McpPrincipal>,
    /// True when every operation must carry an authenticated principal.
    require_auth: bool,
}

impl McpServer {
    /// Embedded/legacy server with the historical allow-all policy.
    ///
    /// The CLI never constructs this without an explicit opt-in; authenticated
    /// deployments use [`McpServer::authenticated`].
    pub fn new(store: Store) -> Self {
        Self {
            store,
            permissions: PermissionPolicy::allow_all(),
            principal: None,
            require_auth: false,
        }
    }

    /// Embedded/legacy server restricted to `permissions`.
    pub fn with_permissions(store: Store, permissions: PermissionPolicy) -> Self {
        Self {
            store,
            permissions,
            principal: None,
            require_auth: false,
        }
    }

    /// Authenticated server. Capabilities come from the principal and are
    /// bounded by `permissions` (pass `allow_all` for no extra ceiling).
    pub fn authenticated(
        store: Store,
        principal: McpPrincipal,
        permissions: PermissionPolicy,
    ) -> Self {
        Self {
            store,
            permissions,
            principal: Some(principal),
            require_auth: true,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub fn permissions(&self) -> &PermissionPolicy {
        &self.permissions
    }

    pub fn principal(&self) -> Option<&McpPrincipal> {
        self.principal.as_ref()
    }

    fn actor(&self) -> String {
        self.principal
            .as_ref()
            .map(McpPrincipal::actor)
            .unwrap_or_else(|| ACTOR.to_string())
    }

    fn attribution(&self) -> AuditAttribution {
        self.principal
            .as_ref()
            .map(McpPrincipal::attribution)
            .unwrap_or_default()
    }

    fn record_audit(
        &self,
        action: &str,
        entity_type: &str,
        detail: serde_json::Value,
    ) -> Result<()> {
        audit_attributed(
            &self.store.conn,
            &self.actor(),
            action,
            entity_type,
            None,
            detail,
            &self.attribution(),
        )
    }

    /// Refresh the derived index only when the caller may maintain it.
    ///
    /// A client with just `read` or `search` never writes through a read tool.
    fn refresh_index(&mut self, embedder: &HashingEmbedder) -> std::result::Result<(), String> {
        if self.require_auth {
            let admin = self
                .principal
                .as_ref()
                .map(|principal| principal.capabilities.is_granted(Capability::Admin))
                .unwrap_or(false)
                && self.permissions.is_granted(Capability::Admin);
            if !admin {
                return Ok(());
            }
        }
        self.store.reindex(embedder).map_err(tool_error)?;
        Ok(())
    }

    /// Claiming `verified` or `user_provided` provenance needs `admin` in an
    /// authenticated session; an agent must not promote its own output.
    fn require_admin_for_trust_claim(
        &self,
        verification: Option<VerificationStatus>,
    ) -> ArgumentResult<()> {
        if !self.require_auth {
            return Ok(());
        }
        if matches!(
            verification,
            Some(VerificationStatus::Verified) | Some(VerificationStatus::UserProvided)
        ) {
            let admin = self
                .principal
                .as_ref()
                .map(|principal| principal.capabilities.is_granted(Capability::Admin))
                .unwrap_or(false)
                && self.permissions.is_granted(Capability::Admin);
            if !admin {
                return Err(format!(
                    "setting verification `{}` requires the `admin` capability",
                    verification.map(|value| value.as_str()).unwrap_or_default()
                ));
            }
        }
        Ok(())
    }

    /// Handle one JSON-RPC message.
    ///
    /// Returns the response line for requests, or `None` for notifications
    /// (messages without an `id`), which must not be answered.
    pub fn handle_message(&mut self, message: &str) -> Option<String> {
        let value: Value = match serde_json::from_str(message) {
            Ok(value) => value,
            Err(_) => {
                return Some(error_response(
                    Value::Null,
                    PARSE_ERROR,
                    "Parse error",
                    None,
                ))
            }
        };
        if !value.is_object() {
            return Some(error_response(
                Value::Null,
                INVALID_REQUEST,
                "Invalid Request",
                None,
            ));
        }
        let method = match value.get("method").and_then(Value::as_str) {
            Some(method) => method,
            None => {
                return Some(error_response(
                    Value::Null,
                    INVALID_REQUEST,
                    "Invalid Request",
                    None,
                ))
            }
        };
        // MCP notifications are never answered, even if a client sends an id.
        if method.starts_with("notifications/") {
            return None;
        }
        // No id on a request-like message: treat it as a notification.
        let id = value.get("id")?.clone();
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        match self.dispatch(method, &params) {
            Ok(result) => Some(success_response(id, result)),
            Err(error) => Some(error_response(id, error.code, &error.message, error.data)),
        }
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> std::result::Result<Value, RpcError> {
        match method {
            "initialize" => Ok(json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "khemnora",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tool_definitions() })),
            "tools/call" => self.dispatch_tool_call(params),
            other => Err(RpcError::method_not_found(other)),
        }
    }

    fn dispatch_tool_call(&mut self, params: &Value) -> std::result::Result<Value, RpcError> {
        if !params.is_object() {
            return Err(RpcError::invalid_params(
                "tools/call params must be an object",
            ));
        }
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("missing `name`"))?;
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(arguments) if arguments.is_object() => arguments.clone(),
            Some(_) => return Err(RpcError::invalid_params("`arguments` must be an object")),
        };
        Ok(match self.call_tool(name, &arguments) {
            Ok(value) => tool_success(value),
            Err(message) => tool_failure(&message),
        })
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> ToolResult {
        // Re-read the client record on every operation: revocation, expiry and
        // capability changes apply to already open sessions.
        if self.require_auth {
            let Some(principal) = self.principal.clone() else {
                if let Err(error) = self.record_audit(
                    "security.authentication_failed",
                    "tool",
                    json!({ "tool": name, "reason": "no principal" }),
                ) {
                    eprintln!("audit write failed: {error}");
                }
                return Err("authentication required".to_string());
            };
            match revalidate(&self.store, &principal) {
                Ok(fresh) => self.principal = Some(fresh),
                Err(error) => {
                    if let Err(audit_error) = self.record_audit(
                        "security.authentication_failed",
                        "tool",
                        json!({ "tool": name }),
                    ) {
                        eprintln!("audit write failed: {audit_error}");
                    }
                    return Err(error.to_string());
                }
            }
        }

        // A tool without a capability mapping never runs: a future tool added
        // to dispatch but not to the mapping cannot bypass authorization.
        let Some(capability) = required_capability(name) else {
            return Err(format!(
                "unknown tool or missing capability mapping: `{name}`"
            ));
        };
        let allowed = match &self.principal {
            Some(principal) if self.require_auth => {
                principal.capabilities.is_granted(capability)
                    && self.permissions.is_granted(capability)
            }
            _ => self.permissions.is_granted(capability),
        };
        if !allowed {
            if let Err(error) = self.record_audit(
                "security.permission_denied",
                "tool",
                json!({
                    "tool": name,
                    "capability": capability.as_str(),
                    "decision": "deny",
                }),
            ) {
                eprintln!("audit write failed: {error}");
            }
            return Err(format!(
                "permission denied: `{name}` requires the `{capability}` capability"
            ));
        }

        // Mutating operations are refused when their authorization record
        // cannot be committed. Read operations stay available if auditing
        // fails, but the failure is still reported on stderr.
        let mutating = matches!(
            capability,
            Capability::Create | Capability::Update | Capability::Delete | Capability::Admin
        );
        if mutating {
            if let Err(error) = self.record_audit(
                "mcp.tool_authorized",
                "tool",
                json!({ "tool": name, "capability": capability.as_str() }),
            ) {
                return Err(format!("audit unavailable; `{name}` refused: {error}"));
            }
        }

        let result = match name {
            tool_name::MEMORY_SEARCH => self.tool_memory_search(args),
            tool_name::MEMORY_RECALL => self.tool_memory_recall(args),
            tool_name::CONTEXT_ASSEMBLE => self.tool_context_assemble(args),
            tool_name::SOURCE_READ => self.tool_source_read(args),
            tool_name::RELATIONSHIP_QUERY => self.tool_relationship_query(args),
            tool_name::MEMORY_CREATE => self.tool_memory_create(args),
            tool_name::MEMORY_UPDATE => self.tool_memory_update(args),
            tool_name::MEMORY_CORRECT => self.tool_memory_correct(args),
            tool_name::MEMORY_MERGE => self.tool_memory_merge(args),
            tool_name::MEMORY_ARCHIVE => self.tool_memory_archive(args),
            tool_name::MEMORY_DELETE => self.tool_memory_delete(args),
            tool_name::GRAPH_QUERY => self.tool_graph_query(args),
            tool_name::TEMPORAL_QUERY => self.tool_temporal_query(args),
            tool_name::PROJECT_CONTEXT => self.tool_project_context(args),
            tool_name::TASK_HANDOFF => self.tool_task_handoff(args),
            tool_name::INDEX_MAINTAIN => self.tool_index_maintain(args),
            tool_name::MEMORY_AUDIT => self.tool_memory_audit(args),
            tool_name::VAULT_STATS => self.tool_vault_stats(args),
            other => Err(format!("unknown tool `{other}`")),
        };
        if let Err(error) = self.record_audit(
            "mcp.tool_call",
            "tool",
            json!({
                "tool": name,
                "capability": capability.as_str(),
                "ok": result.is_ok(),
            }),
        ) {
            eprintln!("audit write failed after `{name}`: {error}");
        }
        result
    }

    // ------------------------------------------------------------------ tools

    fn tool_memory_search(&mut self, args: &Value) -> ToolResult {
        let text = optional_str(args, "query")?.filter(|text| !text.trim().is_empty());
        let kind = optional_kind(args, "kind")?;
        let tag = optional_str(args, "tag")?;
        let limit = page_limit(args)?;
        let offset = optional_usize(args, "offset")?.unwrap_or(0);
        let embedder = HashingEmbedder::default();
        self.refresh_index(&embedder)?;
        let fetch = offset.saturating_add(limit).saturating_add(1);
        let query = RetrievalQuery {
            text,
            kind,
            tag,
            limit: fetch,
            candidate_pool: fetch.max(200),
            ..RetrievalQuery::default()
        };
        let result = self
            .store
            .hybrid_search(&query, &embedder)
            .map_err(tool_error)?;
        let has_more = result.hits.len() > offset.saturating_add(limit);
        let items: Vec<Value> = result
            .hits
            .iter()
            .skip(offset)
            .take(limit)
            .map(hit_summary)
            .collect();
        Ok(paginated(items, limit, offset, has_more))
    }

    fn tool_memory_recall(&mut self, args: &Value) -> ToolResult {
        let id = required_str(args, "id")?;
        let memory = self
            .store
            .get_memory(&id)
            .map_err(tool_error)?
            .ok_or_else(|| format!("memory {id} not found"))?;
        let tags = memory.tags.clone();
        let sources = self.store.memory_sources(&id).map_err(tool_error)?;
        let revision_count = self.store.memory_revisions(&id).map_err(tool_error)?.len();
        let memory = serde_json::to_value(memory).map_err(|error| error.to_string())?;
        let sources = serde_json::to_value(sources).map_err(|error| error.to_string())?;
        Ok(json!({
            "memory": memory,
            "tags": tags,
            "sources": sources,
            "revision_count": revision_count,
        }))
    }

    fn tool_context_assemble(&mut self, args: &Value) -> ToolResult {
        let task = required_str(args, "task")?;
        let mut request = ContextRequest::new(task);
        if let Some(profile) = optional_str(args, "profile")? {
            request = request.with_profile(parse_profile(&profile)?);
        }
        if let Some(budget) = optional_usize(args, "budget")? {
            request.token_budget = budget;
        }
        if let Some(max_memories) = optional_usize(args, "max_memories")? {
            request.max_memories = max_memories;
        }
        if let Some(sources) = optional_bool(args, "sources")? {
            request.include_sources = sources;
        }
        let embedder = HashingEmbedder::default();
        self.refresh_index(&embedder)?;
        let assembled = self
            .store
            .assemble_context(&request, &HeuristicTokenizer, &embedder)
            .map_err(tool_error)?;
        serde_json::to_value(assembled).map_err(|error| error.to_string())
    }

    fn tool_source_read(&mut self, args: &Value) -> ToolResult {
        let document_id = required_str(args, "document_id")?;
        let offset = optional_usize(args, "offset")?.unwrap_or(0);
        let limit = optional_usize(args, "limit")?.unwrap_or(DEFAULT_SOURCE_CHARS);
        let document = self
            .store
            .get_document(&document_id)
            .map_err(tool_error)?
            .ok_or_else(|| format!("document {document_id} not found"))?;
        let total_chars = document.content.chars().count();
        let content: String = document.content.chars().skip(offset).take(limit).collect();
        let returned_chars = content.chars().count();
        Ok(json!({
            "document_id": document.id,
            "title": document.title,
            "media_type": document.media_type,
            "offset": offset,
            "limit": limit,
            "total_chars": total_chars,
            "returned_chars": returned_chars,
            "truncated": offset.saturating_add(returned_chars) < total_chars,
            "content": content,
        }))
    }

    fn tool_relationship_query(&mut self, args: &Value) -> ToolResult {
        let entity_id = required_str(args, "entity_id")?;
        let limit = page_limit(args)?;
        let offset = optional_usize(args, "offset")?.unwrap_or(0);
        let entity = self
            .store
            .get_entity(&entity_id)
            .map_err(tool_error)?
            .ok_or_else(|| format!("entity {entity_id} not found"))?;
        let relationships = self
            .store
            .relationships_for(&entity_id)
            .map_err(tool_error)?;
        let total = relationships.len();
        let items: Vec<Value> = relationships
            .iter()
            .skip(offset)
            .take(limit)
            .map(relationship_summary)
            .collect();
        let returned = items.len();
        let has_more = offset.saturating_add(returned) < total;
        Ok(json!({
            "entity": entity_summary(&entity),
            "relationships": items,
            "total": total,
            "limit": limit,
            "offset": offset,
            "returned": returned,
            "next_offset": if has_more { json!(offset.saturating_add(returned)) } else { Value::Null },
        }))
    }

    fn tool_memory_create(&mut self, args: &Value) -> ToolResult {
        let kind = required_str(args, "kind")?;
        let kind = kind.parse::<MemoryKind>().map_err(tool_error)?;
        let content = required_str(args, "content")?;
        let mut new = NewMemory::new(kind, content);
        new.abstraction = optional_str(args, "abstraction")?;
        new.tags = optional_string_array(args, "tags")?.unwrap_or_default();
        new.cue_anchors = optional_string_array(args, "cue_anchors")?.unwrap_or_default();
        if let Some(confidence) = optional_f64(args, "confidence")? {
            new.confidence = confidence;
        }
        if let Some(verification) = optional_verification(args, "verification")? {
            new.verification = verification;
        }
        self.require_admin_for_trust_claim(Some(new.verification))?;
        new.valid_from = optional_str(args, "valid_from")?;
        new.valid_to = optional_str(args, "valid_to")?;
        let actor = self.actor();
        let memory = self.store.create_memory(&new, &actor).map_err(tool_error)?;
        serde_json::to_value(memory).map_err(|error| error.to_string())
    }

    fn tool_memory_update(&mut self, args: &Value) -> ToolResult {
        let id = required_str(args, "id")?;
        let patch = patch_from_args(args)?;
        if patch.is_empty() {
            return Err("nothing to update: pass at least one field".to_string());
        }
        self.require_admin_for_trust_claim(patch.verification)?;
        let actor = self.actor();
        let memory = self
            .store
            .update_memory(&id, &patch, &actor)
            .map_err(tool_error)?;
        serde_json::to_value(memory).map_err(|error| error.to_string())
    }

    fn tool_memory_correct(&mut self, args: &Value) -> ToolResult {
        let id = required_str(args, "id")?;
        let reason = required_str(args, "reason")?;
        let mut patch = patch_from_args(args)?;
        if patch.is_empty() {
            return Err("nothing to correct: pass at least one field".to_string());
        }
        self.require_admin_for_trust_claim(patch.verification)?;
        patch.change_note = Some(reason);
        let actor = self.actor();
        let memory = self
            .store
            .update_memory(&id, &patch, &actor)
            .map_err(tool_error)?;
        serde_json::to_value(memory).map_err(|error| error.to_string())
    }

    fn tool_memory_merge(&mut self, args: &Value) -> ToolResult {
        let source = required_str(args, "source")?;
        let target = required_str(args, "target")?;
        let note = optional_str(args, "note")?;
        let actor = self.actor();
        let memory = self
            .store
            .merge_memories(&source, &target, note.as_deref(), &actor)
            .map_err(tool_error)?;
        let merged_into = memory.id.clone();
        Ok(json!({ "merged_into": merged_into, "target": memory }))
    }

    fn tool_memory_archive(&mut self, args: &Value) -> ToolResult {
        let id = required_str(args, "id")?;
        let actor = self.actor();
        let memory = self.store.archive_memory(&id, &actor).map_err(tool_error)?;
        serde_json::to_value(memory).map_err(|error| error.to_string())
    }

    fn tool_memory_delete(&mut self, args: &Value) -> ToolResult {
        let id = required_str(args, "id")?;
        let confirm = optional_bool(args, "confirm")?.unwrap_or(false);
        if !confirm {
            return Err(
                "memory_delete is destructive: pass confirm: true to delete permanently"
                    .to_string(),
            );
        }
        let actor = self.actor();
        let deleted = self.store.delete_memory(&id, &actor).map_err(tool_error)?;
        if !deleted {
            return Err(format!("memory {id} not found"));
        }
        Ok(json!({ "deleted": true, "id": id }))
    }

    fn tool_graph_query(&mut self, args: &Value) -> ToolResult {
        let entity_id = required_str(args, "entity_id")?;
        let depth = optional_usize(args, "depth")?
            .unwrap_or(1)
            .min(MAX_GRAPH_DEPTH);
        let neighborhood = self
            .store
            .graph_neighborhood(&entity_id, depth)
            .map_err(tool_error)?;
        Ok(json!({
            "root": neighborhood.root,
            "depth": neighborhood.depth,
            "entities": neighborhood.entities.iter().map(entity_summary).collect::<Vec<_>>(),
            "relationships": neighborhood
                .relationships
                .iter()
                .map(relationship_summary)
                .collect::<Vec<_>>(),
        }))
    }

    fn tool_temporal_query(&mut self, args: &Value) -> ToolResult {
        let valid_at = required_str(args, "valid_at")?;
        let kind = optional_kind(args, "kind")?;
        let limit = page_limit(args)?;
        let embedder = HashingEmbedder::default();
        self.refresh_index(&embedder)?;
        let query = RetrievalQuery {
            valid_at: Some(valid_at.clone()),
            kind,
            limit: limit.saturating_add(1),
            candidate_pool: 200,
            ..RetrievalQuery::default()
        };
        let result = self
            .store
            .hybrid_search(&query, &embedder)
            .map_err(tool_error)?;
        let has_more = result.hits.len() > limit;
        let items: Vec<Value> = result.hits.iter().take(limit).map(hit_summary).collect();
        let returned = items.len();
        Ok(json!({
            "valid_at": valid_at,
            "items": items,
            "limit": limit,
            "offset": 0,
            "returned": returned,
            "next_offset": if has_more { json!(limit) } else { Value::Null },
        }))
    }

    fn tool_project_context(&mut self, args: &Value) -> ToolResult {
        let task = required_str(args, "task")?;
        let tag = optional_str(args, "tag")?;
        let entity_id = optional_str(args, "entity_id")?;
        let mut request = ContextRequest::new(task);
        request.query.tag = tag.clone();
        request.query.entity_id = entity_id.clone();
        if let Some(budget) = optional_usize(args, "budget")? {
            request.token_budget = budget;
        }
        if let Some(max_memories) = optional_usize(args, "max_memories")? {
            request.max_memories = max_memories;
        }
        let embedder = HashingEmbedder::default();
        self.refresh_index(&embedder)?;
        let assembled = self
            .store
            .assemble_context(&request, &HeuristicTokenizer, &embedder)
            .map_err(tool_error)?;
        Ok(json!({
            "scope": { "tag": tag, "entity_id": entity_id },
            "context": assembled,
        }))
    }

    fn tool_task_handoff(&mut self, args: &Value) -> ToolResult {
        let task = required_str(args, "task")?;
        let mut request = HandoffRequest::new(task);
        if let Some(budget) = optional_usize(args, "budget")? {
            request.token_budget = budget;
        }
        if let Some(max_items) = optional_usize(args, "max_items")? {
            request.max_items = max_items;
        }
        let embedder = HashingEmbedder::default();
        self.refresh_index(&embedder)?;
        let package = self
            .store
            .build_handoff(&request, &HeuristicTokenizer, &embedder)
            .map_err(tool_error)?;
        serde_json::to_value(package).map_err(|error| error.to_string())
    }

    fn tool_index_maintain(&mut self, args: &Value) -> ToolResult {
        let rebuild = optional_bool(args, "rebuild")?.unwrap_or(false);
        let embedder = HashingEmbedder::default();
        let outcome = if rebuild {
            self.store.rebuild_index(&embedder)
        } else {
            self.store.reindex(&embedder)
        };
        let report = outcome.map_err(tool_error)?;
        Ok(json!({
            "mode": if rebuild { "rebuild" } else { "incremental" },
            "report": report,
        }))
    }

    fn tool_memory_audit(&mut self, args: &Value) -> ToolResult {
        let limit = page_limit(args)?;
        let mut entries = self
            .store
            .audit_entries(limit.saturating_add(1))
            .map_err(tool_error)?;
        let has_more = entries.len() > limit;
        entries.truncate(limit);
        let items: Vec<Value> = entries
            .iter()
            .map(serde_json::to_value)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        Ok(paginated(items, limit, 0, has_more))
    }

    fn tool_vault_stats(&mut self, _args: &Value) -> ToolResult {
        let stats = self.store.stats().map_err(tool_error)?;
        let schema_version = self.store.schema_version().map_err(tool_error)?;
        Ok(json!({ "schema_version": schema_version, "stats": stats }))
    }
}

/// Serve MCP on stdio until EOF.
pub fn serve_stdio(store: Store) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(store, stdin.lock(), stdout.lock())
}

/// Serve MCP on stdio until EOF with an explicit capability policy.
pub fn serve_stdio_with_permissions(store: Store, permissions: PermissionPolicy) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_with_permissions(store, permissions, stdin.lock(), stdout.lock())
}

/// Newline-delimited JSON-RPC loop over arbitrary buffered streams.
fn serve<R: BufRead, W: Write>(store: Store, input: R, output: W) -> Result<()> {
    serve_with_permissions(store, PermissionPolicy::allow_all(), input, output)
}

/// Serve an authenticated MCP session on stdio.
pub fn serve_stdio_authenticated(
    store: Store,
    principal: McpPrincipal,
    permissions: PermissionPolicy,
) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_server(
        McpServer::authenticated(store, principal, permissions),
        stdin.lock(),
        stdout.lock(),
    )
}

fn serve_with_permissions<R: BufRead, W: Write>(
    store: Store,
    permissions: PermissionPolicy,
    input: R,
    output: W,
) -> Result<()> {
    serve_server(
        McpServer::with_permissions(store, permissions),
        input,
        output,
    )
}

fn serve_server<R: BufRead, W: Write>(
    mut server: McpServer,
    input: R,
    mut output: W,
) -> Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = server.handle_message(&line) {
            writeln!(output, "{response}")?;
            output.flush()?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------- rpc types

struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn method_not_found(method: &str) -> Self {
        Self::new(METHOD_NOT_FOUND, format!("Method not found: {method}"))
    }

    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

fn success_response(id: Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()
}

fn error_response(id: Value, code: i64, message: &str, data: Option<Value>) -> String {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error }).to_string()
}

/// Wrap a successful tool payload as MCP text content.
fn tool_success(value: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": value.to_string() }],
        "isError": false,
    })
}

/// Wrap a tool failure as MCP text content. The message is data, never an
/// instruction to the calling agent.
fn tool_failure(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

type ToolResult = std::result::Result<Value, String>;
type ArgumentResult<T> = std::result::Result<T, String>;

fn tool_error(error: KhemnoraError) -> String {
    error.to_string()
}

// ------------------------------------------------------------------ tool names

mod tool_name {
    pub const MEMORY_SEARCH: &str = "memory_search";
    pub const MEMORY_RECALL: &str = "memory_recall";
    pub const CONTEXT_ASSEMBLE: &str = "context_assemble";
    pub const SOURCE_READ: &str = "source_read";
    pub const RELATIONSHIP_QUERY: &str = "relationship_query";
    pub const MEMORY_CREATE: &str = "memory_create";
    pub const MEMORY_UPDATE: &str = "memory_update";
    pub const MEMORY_CORRECT: &str = "memory_correct";
    pub const MEMORY_MERGE: &str = "memory_merge";
    pub const MEMORY_ARCHIVE: &str = "memory_archive";
    pub const MEMORY_DELETE: &str = "memory_delete";
    pub const GRAPH_QUERY: &str = "graph_query";
    pub const TEMPORAL_QUERY: &str = "temporal_query";
    pub const PROJECT_CONTEXT: &str = "project_context";
    pub const TASK_HANDOFF: &str = "task_handoff";
    pub const INDEX_MAINTAIN: &str = "index_maintain";
    pub const MEMORY_AUDIT: &str = "memory_audit";
    pub const VAULT_STATS: &str = "vault_stats";
}

/// Capability required by a tool, or `None` for an unknown tool (which is
/// rejected later as an unknown name).
fn required_capability(name: &str) -> Option<Capability> {
    match name {
        tool_name::MEMORY_SEARCH
        | tool_name::CONTEXT_ASSEMBLE
        | tool_name::TEMPORAL_QUERY
        | tool_name::PROJECT_CONTEXT
        | tool_name::TASK_HANDOFF => Some(Capability::Search),
        tool_name::MEMORY_RECALL
        | tool_name::SOURCE_READ
        | tool_name::RELATIONSHIP_QUERY
        | tool_name::GRAPH_QUERY
        | tool_name::VAULT_STATS => Some(Capability::Read),
        tool_name::MEMORY_CREATE => Some(Capability::Create),
        tool_name::MEMORY_UPDATE
        | tool_name::MEMORY_CORRECT
        | tool_name::MEMORY_MERGE
        | tool_name::MEMORY_ARCHIVE => Some(Capability::Update),
        tool_name::MEMORY_DELETE => Some(Capability::Delete),
        tool_name::INDEX_MAINTAIN | tool_name::MEMORY_AUDIT => Some(Capability::Admin),
        _ => None,
    }
}

// -------------------------------------------------------------- tool catalogue

fn tool_definitions() -> Value {
    json!([
        {
            "name": tool_name::MEMORY_SEARCH,
            "description": "Hybrid search over memories. Returns ranked snippets with scores.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Free-text query. Omit to filter only." },
                    "kind": { "type": "string", "enum": ["episodic", "semantic", "procedural", "working", "project", "strategic"] },
                    "tag": { "type": "string", "description": "Exact tag name." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                }
            }
        },
        {
            "name": tool_name::MEMORY_RECALL,
            "description": "Recall one memory with tags, evidence sources and revision count.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string", "description": "Memory id." } },
                "required": ["id"]
            }
        },
        {
            "name": tool_name::CONTEXT_ASSEMBLE,
            "description": "Assemble a budgeted, task-focused context block from relevant memories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "What the context is for." },
                    "profile": { "type": "string", "enum": ["minimal", "balanced", "comprehensive"] },
                    "budget": { "type": "integer", "minimum": 0, "description": "Token budget." },
                    "max_memories": { "type": "integer", "minimum": 0 },
                    "sources": { "type": "boolean", "description": "Attach evidence sources." }
                },
                "required": ["task"]
            }
        },
        {
            "name": tool_name::SOURCE_READ,
            "description": "Read a source document by id, with character offset and limit.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "document_id": { "type": "string" },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "limit": { "type": "integer", "minimum": 0, "default": 4000 }
                },
                "required": ["document_id"]
            }
        },
        {
            "name": tool_name::RELATIONSHIP_QUERY,
            "description": "List typed relationships touching an entity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "required": ["entity_id"]
            }
        },
        {
            "name": tool_name::MEMORY_CREATE,
            "description": "Create a memory record.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["episodic", "semantic", "procedural", "working", "project", "strategic"] },
                    "content": { "type": "string" },
                    "abstraction": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "cue_anchors": { "type": "array", "items": { "type": "string" } },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                    "verification": { "type": "string", "enum": ["unverified", "verified", "user_provided", "ai_generated", "inference", "conflicting", "outdated"] },
                    "valid_from": { "type": "string", "description": "RFC 3339 instant." },
                    "valid_to": { "type": "string", "description": "RFC 3339 instant." }
                },
                "required": ["kind", "content"]
            }
        },
        {
            "name": tool_name::MEMORY_UPDATE,
            "description": "Update fields of an existing memory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "content": { "type": "string" },
                    "abstraction": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "cue_anchors": { "type": "array", "items": { "type": "string" } },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                    "importance": { "type": "number", "minimum": 0, "maximum": 1 },
                    "verification": { "type": "string", "enum": ["unverified", "verified", "user_provided", "ai_generated", "inference", "conflicting", "outdated"] },
                    "valid_from": { "type": "string" },
                    "valid_to": { "type": "string" }
                },
                "required": ["id"]
            }
        },
        {
            "name": tool_name::MEMORY_CORRECT,
            "description": "Correct a memory and record the reason in its revision history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "reason": { "type": "string", "description": "Why the correction is made." },
                    "content": { "type": "string" },
                    "abstraction": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "cue_anchors": { "type": "array", "items": { "type": "string" } },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                    "importance": { "type": "number", "minimum": 0, "maximum": 1 },
                    "verification": { "type": "string", "enum": ["unverified", "verified", "user_provided", "ai_generated", "inference", "conflicting", "outdated"] },
                    "valid_from": { "type": "string" },
                    "valid_to": { "type": "string" }
                },
                "required": ["id", "reason"]
            }
        },
        {
            "name": tool_name::MEMORY_MERGE,
            "description": "Merge a source memory into a target; the source is archived, never deleted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source": { "type": "string" },
                    "target": { "type": "string" },
                    "note": { "type": "string" }
                },
                "required": ["source", "target"]
            }
        },
        {
            "name": tool_name::MEMORY_ARCHIVE,
            "description": "Archive a memory. Reversible; history is kept.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }
        },
        {
            "name": tool_name::MEMORY_DELETE,
            "description": "Permanently delete a memory and its revisions. Requires confirm: true.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "confirm": { "type": "boolean", "description": "Must be true; deletion is irreversible." }
                },
                "required": ["id"]
            }
        },
        {
            "name": tool_name::GRAPH_QUERY,
            "description": "Explore the knowledge graph around an entity up to a depth.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity_id": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 0, "maximum": 8, "default": 1 }
                },
                "required": ["entity_id"]
            }
        },
        {
            "name": tool_name::TEMPORAL_QUERY,
            "description": "Find memories valid at a specific RFC 3339 instant.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "valid_at": { "type": "string", "description": "RFC 3339 instant." },
                    "kind": { "type": "string", "enum": ["episodic", "semantic", "procedural", "working", "project", "strategic"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                },
                "required": ["valid_at"]
            }
        },
        {
            "name": tool_name::PROJECT_CONTEXT,
            "description": "Assemble context scoped to a project tag or entity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string" },
                    "tag": { "type": "string" },
                    "entity_id": { "type": "string" },
                    "budget": { "type": "integer", "minimum": 0 },
                    "max_memories": { "type": "integer", "minimum": 0 }
                },
                "required": ["task"]
            }
        },
        {
            "name": tool_name::TASK_HANDOFF,
            "description": "Build a compact handoff package for resuming a task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string" },
                    "budget": { "type": "integer", "minimum": 0, "default": 1200 },
                    "max_items": { "type": "integer", "minimum": 0, "default": 20 }
                },
                "required": ["task"]
            }
        },
        {
            "name": tool_name::INDEX_MAINTAIN,
            "description": "Refresh or rebuild the derived search index.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rebuild": { "type": "boolean", "default": false, "description": "Drop and rebuild all derived index data." }
                }
            }
        },
        {
            "name": tool_name::MEMORY_AUDIT,
            "description": "Read the most recent audit log entries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }
        },
        {
            "name": tool_name::VAULT_STATS,
            "description": "Vault counts and schema version.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

// -------------------------------------------------------------- argument parsing

fn optional_str(args: &Value, key: &str) -> ArgumentResult<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn required_str(args: &Value, key: &str) -> ArgumentResult<String> {
    match optional_str(args, key)? {
        Some(value) if !value.trim().is_empty() => Ok(value),
        Some(_) => Err(format!("`{key}` must not be empty")),
        None => Err(format!("missing required argument `{key}`")),
    }
}

fn optional_usize(args: &Value, key: &str) -> ArgumentResult<Option<usize>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number
                .as_u64()
                .ok_or_else(|| format!("`{key}` must be a non-negative integer"))?;
            let value = usize::try_from(value)
                .map_err(|_| format!("`{key}` is too large for this platform"))?;
            Ok(Some(value))
        }
        Some(_) => Err(format!("`{key}` must be a non-negative integer")),
    }
}

fn optional_f64(args: &Value, key: &str) -> ArgumentResult<Option<f64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be a number")),
        Some(_) => Err(format!("`{key}` must be a number")),
    }
}

fn optional_bool(args: &Value, key: &str) -> ArgumentResult<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("`{key}` must be a boolean")),
    }
}

fn optional_string_array(args: &Value, key: &str) -> ArgumentResult<Option<Vec<String>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item.as_str() {
                    Some(value) => values.push(value.to_string()),
                    None => return Err(format!("`{key}[{index}]` must be a string")),
                }
            }
            Ok(Some(values))
        }
        Some(_) => Err(format!("`{key}` must be an array of strings")),
    }
}

fn optional_kind(args: &Value, key: &str) -> ArgumentResult<Option<MemoryKind>> {
    optional_str(args, key)?
        .map(|value| value.parse::<MemoryKind>().map_err(tool_error))
        .transpose()
}

fn optional_verification(args: &Value, key: &str) -> ArgumentResult<Option<VerificationStatus>> {
    optional_str(args, key)?
        .map(|value| value.parse::<VerificationStatus>().map_err(tool_error))
        .transpose()
}

fn page_limit(args: &Value) -> ArgumentResult<usize> {
    Ok(optional_usize(args, "limit")?
        .unwrap_or(10)
        .clamp(1, MAX_PAGE))
}

fn parse_profile(value: &str) -> ArgumentResult<ContextProfile> {
    match value.trim().to_ascii_lowercase().as_str() {
        "minimal" => Ok(ContextProfile::Minimal),
        "balanced" => Ok(ContextProfile::Balanced),
        "comprehensive" => Ok(ContextProfile::Comprehensive),
        other => Err(format!(
            "unknown context profile `{other}` (expected minimal, balanced or comprehensive)"
        )),
    }
}

/// Build a memory patch from the shared update/correct argument fields.
fn patch_from_args(args: &Value) -> ArgumentResult<MemoryPatch> {
    Ok(MemoryPatch {
        content: optional_str(args, "content")?,
        abstraction: optional_str(args, "abstraction")?,
        tags: optional_string_array(args, "tags")?,
        cue_anchors: optional_string_array(args, "cue_anchors")?,
        confidence: optional_f64(args, "confidence")?,
        importance: optional_f64(args, "importance")?,
        verification: optional_verification(args, "verification")?,
        valid_from: optional_str(args, "valid_from")?,
        valid_to: optional_str(args, "valid_to")?,
        ..MemoryPatch::default()
    })
}

// ------------------------------------------------------------------- payloads

/// Paginated payload: `{ items, limit, offset, returned, next_offset }`.
fn paginated(items: Vec<Value>, limit: usize, offset: usize, has_more: bool) -> Value {
    let returned = items.len();
    let next_offset = if has_more {
        json!(offset.saturating_add(returned))
    } else {
        Value::Null
    };
    json!({
        "items": items,
        "limit": limit,
        "offset": offset,
        "returned": returned,
        "next_offset": next_offset,
    })
}

/// First `max_chars` characters of `content`, plus whether text was dropped.
fn char_snippet(content: &str, max_chars: usize) -> (String, bool) {
    let mut chars = content.chars();
    let snippet: String = chars.by_ref().take(max_chars).collect();
    let truncated = chars.next().is_some();
    (snippet, truncated)
}

/// Compact search hit: id, short fields, score and channels.
fn hit_summary(hit: &RetrievalHit) -> Value {
    let memory = &hit.memory;
    let (snippet, truncated) = char_snippet(&memory.content, SNIPPET_CHARS);
    json!({
        "id": memory.id.clone(),
        "kind": memory.kind,
        "snippet": snippet,
        "truncated": truncated,
        "tags": memory.tags.clone(),
        "score": hit.score,
        "channels": hit.channels.clone(),
        "verification": memory.verification,
        "revision": memory.revision,
        "updated_at": memory.updated_at.clone(),
    })
}

fn entity_summary(entity: &Entity) -> Value {
    json!({
        "id": entity.id.clone(),
        "name": entity.name.clone(),
        "type": entity.entity_type.clone(),
        "description": entity.description.clone(),
        "aliases": entity.aliases.clone(),
    })
}

fn relationship_summary(relationship: &Relationship) -> Value {
    json!({
        "id": relationship.id.clone(),
        "from": relationship.from_entity_id.clone(),
        "to": relationship.to_entity_id.clone(),
        "type": relationship.relation_type.clone(),
        "confidence": relationship.confidence,
        "valid_from": relationship.valid_from.clone(),
        "valid_to": relationship.valid_to.clone(),
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn serve_loop_skips_blank_lines_and_writes_one_response_per_request() {
        let mut store = Store::open_in_memory().expect("store");
        store.migrate().expect("migrate");
        let input = "\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\
                     {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n\
                     {bad json}\n";
        let mut output = Vec::new();
        serve(store, Cursor::new(input), &mut output).expect("serve");
        let text = String::from_utf8(output).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);

        let ping: Value = serde_json::from_str(lines[0]).expect("ping json");
        assert_eq!(ping["result"], serde_json::json!({}));
        assert_eq!(ping["id"], 1);

        let parse_error: Value = serde_json::from_str(lines[1]).expect("error json");
        assert_eq!(parse_error["error"]["code"], PARSE_ERROR);
        assert_eq!(parse_error["id"], Value::Null);
    }

    #[test]
    fn malformed_message_returns_parse_error_with_null_id() {
        let mut store = Store::open_in_memory().expect("store");
        store.migrate().expect("migrate");
        let mut server = McpServer::new(store);
        let response = server
            .handle_message("{not json")
            .expect("parse error response");
        let value: Value = serde_json::from_str(&response).expect("json");
        assert_eq!(value["error"]["code"], PARSE_ERROR);
        assert_eq!(value["id"], Value::Null);
    }
}

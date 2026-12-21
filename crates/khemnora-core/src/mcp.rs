//! MCP (Model Context Protocol) server over stdio.
//!
//! JSON-RPC 2.0, one message per line. Protocol traffic goes to stdout;
//! diagnostics must go to stderr so stdout stays a clean transport.
//!
//! The server exposes the KHEMNORA core as MCP tools. Stored content is
//! untrusted data: tool output is always returned as data, never executed.

use std::io::{BufRead, Write};

use serde::Serialize;
use serde_json::{json, Value};

use crate::audit::AuditAttribution;
use crate::auth::{revalidate, McpPrincipal};
use crate::context::{ContextProfile, ContextRequest};
use crate::db::{audit_attributed, Store};
use crate::embedding::{Embedder, HashingEmbedder};
use crate::error::{KhemnoraError, Result};
use crate::handoff::HandoffRequest;
use crate::knowledge::{KnowledgeRelationFilter, KnowledgeSubjectKind, NewClaim};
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
    /// Embedding provider used by search and indexing tools.
    embedder: Box<dyn Embedder>,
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
            embedder: Box::new(HashingEmbedder::default()),
        }
    }

    /// Embedded/legacy server restricted to `permissions`.
    pub fn with_permissions(store: Store, permissions: PermissionPolicy) -> Self {
        Self {
            store,
            permissions,
            principal: None,
            require_auth: false,
            embedder: Box::new(HashingEmbedder::default()),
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
            embedder: Box::new(HashingEmbedder::default()),
        }
    }

    /// Use a specific embedding provider for this session.
    pub fn with_embedder(mut self, embedder: Box<dyn Embedder>) -> Self {
        self.embedder = embedder;
        self
    }

    pub fn embedder(&self) -> &dyn Embedder {
        self.embedder.as_ref()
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
    fn refresh_index(&mut self) -> std::result::Result<(), String> {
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
        let embedder = self.embedder.as_ref();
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
            tool_name::KNOWLEDGE_QUERY => self.tool_knowledge_query(args),
            tool_name::KNOWLEDGE_CLAIM => self.tool_knowledge_claim(args),
            tool_name::KNOWLEDGE_INTEGRITY => self.tool_knowledge_integrity(args),
            tool_name::KNOWLEDGE_CONSOLIDATE => self.tool_knowledge_consolidate(args),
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
        self.refresh_index()?;
        let fetch = offset.saturating_add(limit).saturating_add(1);
        let query = RetrievalQuery {
            text,
            kind,
            tag,
            limit: fetch,
            candidate_pool: fetch.max(200),
            use_ann: optional_bool(args, "ann")?.unwrap_or(RetrievalQuery::default().use_ann),
            ..RetrievalQuery::default()
        };
        let embedder = self.embedder.as_ref();
        let result = self
            .store
            .hybrid_search(&query, embedder)
            .map_err(tool_error)?;
        let has_more = result.hits.len() > offset.saturating_add(limit);
        let items: Vec<Value> = result
            .hits
            .iter()
            .skip(offset)
            .take(limit)
            .map(hit_summary)
            .collect();
        let mut payload = paginated(items, limit, offset, has_more);
        if let Value::Object(map) = &mut payload {
            map.insert(
                "embedding".to_string(),
                json!({
                    "provider": if embedder.is_neural() { "neural" } else { "hashing" },
                    "model": embedder.model_id(),
                    "dimensions": embedder.dimensions(),
                    "ann_used": result.ann_used,
                }),
            );
        }
        Ok(payload)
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
        self.refresh_index()?;
        let embedder = self.embedder.as_ref();
        let assembled = self
            .store
            .assemble_context(&request, &HeuristicTokenizer, embedder)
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
        self.refresh_index()?;
        let query = RetrievalQuery {
            valid_at: Some(valid_at.clone()),
            kind,
            limit: limit.saturating_add(1),
            candidate_pool: 200,
            ..RetrievalQuery::default()
        };
        let embedder = self.embedder.as_ref();
        let result = self
            .store
            .hybrid_search(&query, embedder)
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
        self.refresh_index()?;
        let embedder = self.embedder.as_ref();
        let assembled = self
            .store
            .assemble_context(&request, &HeuristicTokenizer, embedder)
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
        self.refresh_index()?;
        let embedder = self.embedder.as_ref();
        let package = self
            .store
            .build_handoff(&request, &HeuristicTokenizer, embedder)
            .map_err(tool_error)?;
        serde_json::to_value(package).map_err(|error| error.to_string())
    }

    fn tool_index_maintain(&mut self, args: &Value) -> ToolResult {
        let rebuild = optional_bool(args, "rebuild")?.unwrap_or(false);
        let ann_rebuild = optional_bool(args, "ann_rebuild")?.unwrap_or(false);
        let embedder = self.embedder.as_ref();
        let outcome = if rebuild {
            self.store.rebuild_index(embedder)
        } else {
            self.store.reindex(embedder)
        };
        let report = outcome.map_err(tool_error)?;
        let ann = if ann_rebuild {
            Some(self.store.rebuild_ann(embedder).map_err(tool_error)?)
        } else {
            None
        };
        Ok(json!({
            "mode": if rebuild { "rebuild" } else { "incremental" },
            "report": report,
            "ann": ann,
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

    fn tool_knowledge_query(&mut self, args: &Value) -> ToolResult {
        let limit = page_limit(args)?;
        let mut out = serde_json::Map::new();
        let mut selected = false;

        if let Some(claim_id) = optional_str(args, "claim_id")? {
            let claim = self
                .store
                .get_claim(&claim_id)
                .map_err(tool_error)?
                .ok_or_else(|| format!("claim {claim_id} not found"))?;
            let evidence = self.store.claim_evidence(&claim_id).map_err(tool_error)?;
            let confidence = self
                .store
                .explain_claim_confidence(&claim_id)
                .map_err(tool_error)?;
            let relations = self
                .store
                .knowledge_relations_for(
                    KnowledgeSubjectKind::Claim,
                    &claim_id,
                    &KnowledgeRelationFilter {
                        limit,
                        ..Default::default()
                    },
                )
                .map_err(tool_error)?;
            out.insert("claim".into(), as_json(claim)?);
            out.insert("evidence".into(), as_json(evidence)?);
            out.insert("confidence".into(), as_json(confidence)?);
            out.insert("relations".into(), as_json(relations)?);
            selected = true;
        }

        if let Some(memory_id) = optional_str(args, "memory_id")? {
            let claims = self
                .store
                .claims_for_memory(&memory_id)
                .map_err(tool_error)?;
            let lineage = self
                .store
                .evidence_lineage(&memory_id)
                .map_err(tool_error)?;
            let relations = self
                .store
                .knowledge_relations_for(
                    KnowledgeSubjectKind::Memory,
                    &memory_id,
                    &KnowledgeRelationFilter {
                        limit,
                        ..Default::default()
                    },
                )
                .map_err(tool_error)?;
            out.insert("claims".into(), as_json(claims)?);
            out.insert("lineage".into(), as_json(lineage)?);
            out.insert("relations".into(), as_json(relations)?);
            selected = true;
        }

        if let Some(entity_id) = optional_str(args, "entity_id")? {
            let entity = self
                .store
                .get_entity(&entity_id)
                .map_err(tool_error)?
                .ok_or_else(|| format!("entity {entity_id} not found"))?;
            let relations = self
                .store
                .knowledge_relations_for(
                    KnowledgeSubjectKind::Entity,
                    &entity_id,
                    &KnowledgeRelationFilter {
                        limit,
                        ..Default::default()
                    },
                )
                .map_err(tool_error)?;
            let merge_history = self
                .store
                .entity_merge_history(&entity_id)
                .map_err(tool_error)?;
            let memories = self
                .store
                .entity_memories(&entity_id, limit)
                .map_err(tool_error)?;
            out.insert("entity".into(), entity_summary(&entity));
            out.insert("relations".into(), as_json(relations)?);
            out.insert("merge_history".into(), as_json(merge_history)?);
            out.insert(
                "memories".into(),
                as_json(
                    memories
                        .iter()
                        .map(|memory| memory.id.clone())
                        .collect::<Vec<_>>(),
                )?,
            );
            selected = true;
        }

        if let Some(subject) = optional_str(args, "subject")? {
            let claims = match optional_str(args, "at")? {
                Some(at) => self
                    .store
                    .claims_at(&at, Some(&subject), limit)
                    .map_err(tool_error)?,
                None => self
                    .store
                    .claims_for_subject(&subject, None, limit)
                    .map_err(tool_error)?,
            };
            out.insert("claims".into(), as_json(claims)?);
            selected = true;
        }

        if !selected {
            return Err(
                "knowledge_query requires one of: claim_id, memory_id, entity_id, subject"
                    .to_string(),
            );
        }
        Ok(Value::Object(out))
    }

    fn tool_knowledge_claim(&mut self, args: &Value) -> ToolResult {
        let subject = required_str(args, "subject")?;
        let predicate = required_str(args, "predicate")?;
        let object = required_str(args, "object")?;
        let mut draft = NewClaim::new(&subject, &predicate, &object);
        draft.memory_id = optional_str(args, "memory_id")?;
        draft.subject_entity_id = optional_str(args, "subject_entity_id")?;
        draft.object_entity_id = optional_str(args, "object_entity_id")?;
        draft.valid_from = optional_str(args, "valid_from")?;
        draft.valid_to = optional_str(args, "valid_to")?;
        draft.confidence = optional_f64(args, "confidence")?;
        if let Some(polarity) = args.get("polarity") {
            if polarity.is_null() {
                draft.polarity = 1;
            } else {
                let polarity = polarity
                    .as_i64()
                    .ok_or_else(|| "`polarity` must be 1 or -1".to_string())?;
                draft.polarity =
                    i8::try_from(polarity).map_err(|_| "`polarity` must be 1 or -1".to_string())?;
            }
        }
        if let Some(scope) = args.get("scope") {
            if !scope.is_null() {
                if !scope.is_object() {
                    return Err("`scope` must be a JSON object".to_string());
                }
                draft.scope = scope.clone();
            }
        }
        let number = optional_f64(args, "number")?;
        let unit = optional_str(args, "unit")?;
        match (number, unit) {
            (Some(number), Some(unit)) => draft = draft.with_number(number, &unit),
            (Some(_), None) => return Err("`number` requires `unit`".to_string()),
            (None, Some(_)) => return Err("`unit` requires `number`".to_string()),
            (None, None) => {}
        }
        if let Some(metadata) = args.get("metadata") {
            if metadata.is_object() {
                draft.metadata = metadata.clone();
            }
        }

        let actor = self.actor();
        let claim = self.store.add_claim(&draft, &actor).map_err(tool_error)?;
        let memory_source_id = match args.get("memory_source_id") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_i64()
                    .ok_or_else(|| "`memory_source_id` must be an integer".to_string())?,
            ),
        };
        let document_id = optional_str(args, "document_id")?;
        let locator = optional_str(args, "locator")?;
        let quote = optional_str(args, "quote")?;
        let mut evidence = Vec::new();
        if memory_source_id.is_some()
            || document_id.is_some()
            || locator.is_some()
            || quote.is_some()
        {
            if memory_source_id.is_none() && document_id.is_none() {
                return Err(
                    "quote or locator requires `document_id` or `memory_source_id`".to_string(),
                );
            }
            evidence.push(
                self.store
                    .add_claim_evidence(
                        &claim.id,
                        memory_source_id,
                        document_id.as_deref(),
                        locator.as_deref(),
                        quote.as_deref(),
                        &actor,
                    )
                    .map_err(tool_error)?,
            );
        }
        let confidence = self
            .store
            .explain_claim_confidence(&claim.id)
            .map_err(tool_error)?;
        Ok(json!({
            "claim": claim,
            "evidence": evidence,
            "confidence": confidence,
        }))
    }

    fn tool_knowledge_integrity(&mut self, args: &Value) -> ToolResult {
        let near_threshold = optional_f64(args, "near_threshold")?.unwrap_or(0.5);
        let limit = page_limit(args)?;
        let subject = optional_str(args, "subject")?;
        let exact = self
            .store
            .find_exact_duplicate_groups(limit)
            .map_err(tool_error)?;
        let normalized = self
            .store
            .find_normalized_duplicate_groups(limit)
            .map_err(tool_error)?;
        let near = self
            .store
            .find_near_duplicate_candidates(near_threshold, limit)
            .map_err(tool_error)?;
        let claims = self
            .store
            .analyze_claim_relations(limit)
            .map_err(tool_error)?;
        let conflicts = self
            .store
            .temporal_conflicts(subject.as_deref(), limit)
            .map_err(tool_error)?;
        Ok(json!({
            "bounded": true,
            "exact_duplicates": exact,
            "normalized_duplicates": normalized,
            "near_duplicates": near,
            "claim_relations": claims,
            "temporal_conflicts": conflicts,
        }))
    }

    fn tool_knowledge_consolidate(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        let actor = self.actor();
        match action.as_str() {
            "memory_preview" => {
                let target = required_str(args, "target_id")?;
                let members = optional_string_array(args, "member_ids")?
                    .ok_or_else(|| "missing required argument `member_ids`".to_string())?;
                as_json(
                    self.store
                        .preview_memory_consolidation(&target, &members)
                        .map_err(tool_error)?,
                )
            }
            "memory_propose" => {
                let target = required_str(args, "target_id")?;
                let members = optional_string_array(args, "member_ids")?
                    .ok_or_else(|| "missing required argument `member_ids`".to_string())?;
                let rationale = optional_str(args, "rationale")?;
                as_json(
                    self.store
                        .propose_memory_consolidation(
                            &target,
                            &members,
                            rationale.as_deref().unwrap_or(""),
                            &actor,
                        )
                        .map_err(tool_error)?,
                )
            }
            "entity_preview" => {
                let source = required_str(args, "source_id")?;
                let target = required_str(args, "target_id")?;
                as_json(
                    self.store
                        .preview_entity_merge(&source, &target)
                        .map_err(tool_error)?,
                )
            }
            "entity_propose" => {
                let source = required_str(args, "source_id")?;
                let target = required_str(args, "target_id")?;
                let rationale = optional_str(args, "rationale")?;
                as_json(
                    self.store
                        .propose_entity_merge(
                            &source,
                            &target,
                            rationale.as_deref().unwrap_or(""),
                            &actor,
                        )
                        .map_err(tool_error)?,
                )
            }
            "review" => {
                let proposal_id = required_str(args, "proposal_id")?;
                let approve = optional_bool(args, "approve")?.ok_or_else(|| {
                    "review requires `approve: true` or `approve: false`".to_string()
                })?;
                as_json(
                    self.store
                        .review_consolidation_proposal(&proposal_id, approve, &actor)
                        .map_err(tool_error)?,
                )
            }
            "apply" | "revert" => {
                let proposal_id = required_str(args, "proposal_id")?;
                let kind = self
                    .store
                    .get_consolidation_proposal(&proposal_id)
                    .map_err(tool_error)?
                    .ok_or_else(|| format!("proposal {proposal_id} not found"))?
                    .kind;
                match (action.as_str(), kind) {
                    ("apply", crate::knowledge::ConsolidationKind::MemoryMerge) => as_json(
                        self.store
                            .apply_consolidation(&proposal_id, &actor)
                            .map_err(tool_error)?,
                    ),
                    ("apply", crate::knowledge::ConsolidationKind::EntityMerge) => as_json(
                        self.store
                            .apply_entity_merge(&proposal_id, &actor)
                            .map_err(tool_error)?,
                    ),
                    ("revert", crate::knowledge::ConsolidationKind::MemoryMerge) => as_json(
                        self.store
                            .revert_consolidation(&proposal_id, &actor)
                            .map_err(tool_error)?,
                    ),
                    ("revert", crate::knowledge::ConsolidationKind::EntityMerge) => as_json(
                        self.store
                            .revert_entity_merge(&proposal_id, &actor)
                            .map_err(tool_error)?,
                    ),
                    (_, crate::knowledge::ConsolidationKind::ClaimSupersede) => Err(
                        "claim supersession is applied through the claims API, not consolidation"
                            .to_string(),
                    ),
                    _ => Err("unsupported consolidation action".to_string()),
                }
            }
            "job_create" => {
                let kind = required_str(args, "job_kind")?
                    .parse::<crate::knowledge::KnowledgeJobKind>()
                    .map_err(tool_error)?;
                let batch_size = optional_usize(args, "batch_size")?.unwrap_or(50);
                let max_batches = optional_usize(args, "max_batches")?;
                as_json(
                    self.store
                        .create_knowledge_job(kind, batch_size, max_batches, &actor)
                        .map_err(tool_error)?,
                )
            }
            "job_run" => {
                let job_id = required_str(args, "job_id")?;
                let max_batches = optional_usize(args, "max_batches")?;
                as_json(
                    self.store
                        .run_knowledge_job(&job_id, max_batches, &actor)
                        .map_err(tool_error)?,
                )
            }
            "job_cancel" => {
                let job_id = required_str(args, "job_id")?;
                as_json(
                    self.store
                        .cancel_knowledge_job(&job_id, &actor)
                        .map_err(tool_error)?,
                )
            }
            other => Err(format!(
                "unknown knowledge_consolidate action `{other}` (expected memory_preview, \
                 memory_propose, entity_preview, entity_propose, review, apply, revert, \
                 job_create, job_run or job_cancel)"
            )),
        }
    }

    fn tool_vault_stats(&mut self, _args: &Value) -> ToolResult {
        let stats = self.store.stats().map_err(tool_error)?;
        let schema_version = self.store.schema_version().map_err(tool_error)?;
        let embedding = self
            .store
            .embedding_status(self.embedder.as_ref())
            .map_err(tool_error)?;
        Ok(json!({
            "schema_version": schema_version,
            "stats": stats,
            "embedding": embedding,
        }))
    }
}

/// Serve MCP on stdio until EOF.
pub fn serve_stdio(store: Store) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(store, stdin.lock(), stdout.lock())
}

/// Serve MCP on stdio until EOF with an explicit capability policy and
/// embedding provider.
pub fn serve_stdio_with_permissions(
    store: Store,
    permissions: PermissionPolicy,
    embedder: Box<dyn Embedder>,
) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_with_permissions(store, permissions, embedder, stdin.lock(), stdout.lock())
}

/// Newline-delimited JSON-RPC loop over arbitrary buffered streams.
fn serve<R: BufRead, W: Write>(store: Store, input: R, output: W) -> Result<()> {
    serve_with_permissions(
        store,
        PermissionPolicy::allow_all(),
        Box::new(HashingEmbedder::default()),
        input,
        output,
    )
}

/// Serve an authenticated MCP session on stdio.
pub fn serve_stdio_authenticated(
    store: Store,
    principal: McpPrincipal,
    permissions: PermissionPolicy,
    embedder: Box<dyn Embedder>,
) -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve_server(
        McpServer::authenticated(store, principal, permissions).with_embedder(embedder),
        stdin.lock(),
        stdout.lock(),
    )
}

fn serve_with_permissions<R: BufRead, W: Write>(
    store: Store,
    permissions: PermissionPolicy,
    embedder: Box<dyn Embedder>,
    input: R,
    output: W,
) -> Result<()> {
    serve_server(
        McpServer::with_permissions(store, permissions).with_embedder(embedder),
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

/// Serve an already constructed MCP server over arbitrary buffered streams.
///
/// This is the transport seam used by stdio, tests and embedded transports.
/// The caller owns authentication and the capability ceiling.
pub fn serve_jsonrpc<R: BufRead, W: Write>(server: McpServer, input: R, output: W) -> Result<()> {
    serve_server(server, input, output)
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

/// Serialize a tool payload, mapping serialization failure to a tool error.
fn as_json<T: serde::Serialize>(value: T) -> ToolResult {
    serde_json::to_value(value).map_err(|error| error.to_string())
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
    pub const KNOWLEDGE_QUERY: &str = "knowledge_query";
    pub const KNOWLEDGE_CLAIM: &str = "knowledge_claim";
    pub const KNOWLEDGE_INTEGRITY: &str = "knowledge_integrity";
    pub const KNOWLEDGE_CONSOLIDATE: &str = "knowledge_consolidate";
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
        | tool_name::KNOWLEDGE_QUERY
        | tool_name::KNOWLEDGE_INTEGRITY
        | tool_name::VAULT_STATS => Some(Capability::Read),
        tool_name::MEMORY_CREATE | tool_name::KNOWLEDGE_CLAIM => Some(Capability::Create),
        tool_name::MEMORY_UPDATE
        | tool_name::MEMORY_CORRECT
        | tool_name::MEMORY_MERGE
        | tool_name::MEMORY_ARCHIVE
        | tool_name::KNOWLEDGE_CONSOLIDATE => Some(Capability::Update),
        tool_name::MEMORY_DELETE => Some(Capability::Delete),
        tool_name::INDEX_MAINTAIN | tool_name::MEMORY_AUDIT => Some(Capability::Admin),
        _ => None,
    }
}

/// Public description of one MCP tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    /// Capability enforced before the tool runs.
    pub capability: Option<Capability>,
}

/// Protocol revision implemented by this server.
pub fn protocol_version() -> &'static str {
    PROTOCOL_VERSION
}

/// Tool catalogue shared by `tools/list` and management UIs.
pub fn tool_catalog() -> Vec<McpToolInfo> {
    let definitions = tool_definitions();
    definitions
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    let name = tool.get("name")?.as_str()?.to_string();
                    let description = tool
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let capability = required_capability(&name);
                    Some(McpToolInfo {
                        name,
                        description,
                        capability,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Advertised tools without a capability mapping. Must be empty: an unmapped
/// tool can never run, so this is a release gate rather than a warning.
pub fn tools_without_capability() -> Vec<String> {
    tool_catalog()
        .into_iter()
        .filter(|tool| tool.capability.is_none())
        .map(|tool| tool.name)
        .collect()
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
                    "offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "ann": { "type": "boolean", "description": "Use the ANN candidate index when available." }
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
                    "rebuild": { "type": "boolean", "default": false, "description": "Drop and rebuild all derived index data." },
                    "ann_rebuild": { "type": "boolean", "default": false, "description": "Retrain and replace the derived ANN index." }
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
        },
        {
            "name": tool_name::KNOWLEDGE_QUERY,
            "description": "Explain claims, evidence, confidence, provenance lineage and knowledge relations for a claim, memory, entity or subject.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "claim_id": { "type": "string" },
                    "memory_id": { "type": "string" },
                    "entity_id": { "type": "string" },
                    "subject": { "type": "string", "description": "Claim subject text." },
                    "at": { "type": "string", "description": "RFC 3339 instant; applies to subject queries." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }
        },
        {
            "name": tool_name::KNOWLEDGE_CLAIM,
            "description": "Record a subject-predicate-object claim with optional validity, scope, units and evidence. Never deletes or rewrites an existing claim.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "subject": { "type": "string" },
                    "predicate": { "type": "string" },
                    "object": { "type": "string" },
                    "memory_id": { "type": "string" },
                    "subject_entity_id": { "type": "string" },
                    "object_entity_id": { "type": "string" },
                    "number": { "type": "number" },
                    "unit": { "type": "string" },
                    "polarity": { "type": "integer", "enum": [1, -1], "default": 1 },
                    "scope": { "type": "object" },
                    "valid_from": { "type": "string" },
                    "valid_to": { "type": "string" },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                    "document_id": { "type": "string" },
                    "memory_source_id": { "type": "integer" },
                    "locator": { "type": "string" },
                    "quote": { "type": "string" }
                },
                "required": ["subject", "predicate", "object"]
            }
        },
        {
            "name": tool_name::KNOWLEDGE_INTEGRITY,
            "description": "Read-only bounded scan for exact, normalized and near duplicates, claim relations and temporal conflicts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "near_threshold": { "type": "number", "minimum": 0, "maximum": 1, "default": 0.5 },
                    "subject": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }
        },
        {
            "name": tool_name::KNOWLEDGE_CONSOLIDATE,
            "description": "Preview, propose, review, apply or revert memory and entity consolidation, or run a bounded knowledge job. Applying requires an approved proposal.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["memory_preview", "memory_propose", "entity_preview", "entity_propose", "review", "apply", "revert", "job_create", "job_run", "job_cancel"]
                    },
                    "target_id": { "type": "string" },
                    "source_id": { "type": "string" },
                    "member_ids": { "type": "array", "items": { "type": "string" } },
                    "proposal_id": { "type": "string" },
                    "approve": { "type": "boolean" },
                    "rationale": { "type": "string" },
                    "job_kind": { "type": "string", "enum": ["integrity_scan", "consolidation"] },
                    "job_id": { "type": "string" },
                    "batch_size": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "max_batches": { "type": "integer", "minimum": 1, "maximum": 10000 }
                },
                "required": ["action"]
            }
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
        "vector_similarity": hit.vector_similarity,
        "graph_score": hit.graph_score,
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

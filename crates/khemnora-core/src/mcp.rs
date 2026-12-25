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

use crate::agent::AgentIdentity;
use crate::audit::AuditAttribution;
use crate::auth::{revalidate, McpPrincipal};
use crate::cognitive::{
    assemble_context_package, builtin_evaluation_dataset, cognitive_retrieve,
    evaluate_retrieval_learning, inspect_memory_cognition, observe, reflect, retrieval_context_key,
    AutonomyLevel, AutonomyPolicyInput, CandidateSource, CognitiveProposalStatus,
    CognitiveRetrievalRequest, ContextPackageRequest, EvolutionRequest, LearningSignal, LimitScope,
    LimitScopeKind, MaintenanceKind, MaintenanceStatus, MemoryLayer, MemoryLimitsInput,
    MemoryOperation, MemoryProposalKind, MemoryScoreWeights, NewMaintenanceTask, ObserveRequest,
    PolicyScope, PolicyScopeKind, RetrievalEvaluationDataset, TaskFeedbackInput,
};
use crate::components::component_status;
use crate::context::{ContextProfile, ContextRequest};
use crate::db::{audit_attributed, Store};
use crate::embedding::{Embedder, HashingEmbedder};
use crate::error::{KhemnoraError, Result};
use crate::handoff::HandoffRequest;
use crate::knowledge::{KnowledgeRelationFilter, KnowledgeSubjectKind, NewClaim};
use crate::models::{Entity, MemoryKind, MemoryPatch, NewMemory, Relationship, VerificationStatus};
use crate::retrieval::{RetrievalHit, RetrievalQuery, SearchMode};
use crate::retrieval_evaluation::{
    builtin_thai_english_benchmark, evaluate_retrieval_benchmark, RetrievalBenchmark,
};
use crate::security::{Capability, PermissionPolicy};
use crate::tokens::HeuristicTokenizer;
use crate::{
    BrainRetrievalRequest, KnowledgeCategory, KnowledgeEngine, KnowledgeSearchMode,
    KnowledgeSearchQuery,
};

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
/// Decisions attached to one inspection or listed for the overview.
const MAX_INSPECT_DECISIONS: usize = 20;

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
            tool_name::KNOWLEDGE_SEARCH => self.tool_knowledge_search(args),
            tool_name::KNOWLEDGE_READ => self.tool_knowledge_read(args),
            tool_name::BRAIN_RETRIEVE => self.tool_brain_retrieve(args),
            tool_name::MEMORY_OBSERVE => self.tool_memory_observe(args),
            tool_name::MEMORY_CONTEXT => self.tool_memory_context(args),
            tool_name::MEMORY_ASSOCIATE => self.tool_memory_associate(args),
            tool_name::MEMORY_CONSOLIDATE => self.tool_memory_consolidate(args),
            tool_name::MEMORY_REFLECT => self.tool_memory_reflect(args),
            tool_name::MEMORY_INSPECT => self.tool_memory_inspect(args),
            tool_name::MEMORY_POLICY => self.tool_memory_policy(args),
            tool_name::MEMORY_PROPOSAL => self.tool_memory_proposal(args),
            tool_name::MEMORY_CONTEXT_PACKAGE => self.tool_memory_context_package(args),
            tool_name::MEMORY_DECISION => self.tool_memory_decision(args),
            tool_name::MEMORY_FEEDBACK => self.tool_memory_feedback(args),
            tool_name::MEMORY_MAINTENANCE => self.tool_memory_maintenance(args),
            tool_name::MEMORY_LEARNING => self.tool_memory_learning(args),
            tool_name::MEMORY_UTILITY => self.tool_memory_utility(args),
            tool_name::MEMORY_EVOLUTION => self.tool_memory_evolution(args),
            tool_name::MEMORY_INSIGHTS => self.tool_memory_insights(args),
            tool_name::RUNTIME_STATUS => self.tool_runtime_status(args),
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
        let memory = match optional_i64(args, "expected_revision")? {
            Some(expected) => self
                .store
                .update_memory_checked(&id, &patch, expected, &actor),
            None => self.store.update_memory(&id, &patch, &actor),
        }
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
        let memory = match optional_i64(args, "expected_revision")? {
            Some(expected) => self
                .store
                .update_memory_checked(&id, &patch, expected, &actor),
            None => self.store.update_memory(&id, &patch, &actor),
        }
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
        // Read-only connection search over the same graph. Both endpoints must
        // be named; nothing is created by this branch.
        if let (Some(from), Some(to)) = (
            optional_str(args, "from_memory_id")?,
            optional_str(args, "to_memory_id")?,
        ) {
            let connection = self
                .store
                .memory_connection(
                    &from,
                    &to,
                    optional_usize(args, "max_depth")?,
                    optional_usize(args, "max_nodes")?,
                )
                .map_err(tool_error)?;
            return Ok(json!({ "connection": connection }));
        }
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
            let history = self.store.claim_history(&claim_id).map_err(tool_error)?;
            out.insert("claim".into(), as_json(claim)?);
            out.insert("evidence".into(), as_json(evidence)?);
            out.insert("confidence".into(), as_json(confidence)?);
            out.insert("history".into(), as_json(history)?);
            out.insert("relations".into(), as_json(relations)?);
            if let Some(other) = optional_str(args, "compare_claim_id")? {
                let pair = self
                    .store
                    .explain_claim_pair(&claim_id, &other)
                    .map_err(tool_error)?;
                out.insert("comparison".into(), as_json(pair)?);
            }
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

    fn knowledge_engine(&self) -> std::result::Result<KnowledgeEngine, String> {
        let path = self
            .store
            .path()
            .ok_or_else(|| "knowledge engine requires a file-backed vault".to_string())?;
        let vault_dir = path
            .parent()
            .ok_or_else(|| "vault database has no parent directory".to_string())?;
        Ok(KnowledgeEngine::for_vault(vault_dir))
    }

    fn tool_knowledge_search(&mut self, args: &Value) -> ToolResult {
        let text = match optional_str(args, "query")? {
            Some(query) => Some(query),
            None => optional_str(args, "text")?,
        };
        let symbol = optional_str(args, "symbol")?;
        let mode = match optional_str(args, "mode")?.as_deref() {
            None | Some("hybrid") => KnowledgeSearchMode::Hybrid,
            Some("lexical") => KnowledgeSearchMode::Lexical,
            Some("semantic") => KnowledgeSearchMode::Semantic,
            Some(other) => {
                return Err(format!(
                    "unknown knowledge mode `{other}` (expected hybrid, lexical or semantic)"
                ))
            }
        };
        let category = match optional_str(args, "category")? {
            None => None,
            Some(raw) => Some(raw.parse::<KnowledgeCategory>().map_err(tool_error)?),
        };
        let query = KnowledgeSearchQuery {
            text,
            exact_symbol: symbol,
            category,
            language: optional_str(args, "language")?,
            source_id: optional_str(args, "source_id")?,
            mode,
            limit: page_limit(args)?,
            include_disabled: optional_bool(args, "include_disabled")?.unwrap_or(false),
        };
        let engine = self.knowledge_engine()?;
        let result = engine.search(&query).map_err(tool_error)?;
        as_json(result)
    }

    fn tool_knowledge_read(&mut self, args: &Value) -> ToolResult {
        let source_id = required_str(args, "source_id")?;
        let path = required_str(args, "path")?;
        let engine = self.knowledge_engine()?;
        let document = engine
            .read_document(&source_id, &path)
            .map_err(tool_error)?;
        as_json(document)
    }

    fn tool_brain_retrieve(&mut self, args: &Value) -> ToolResult {
        let query = match optional_str(args, "query")? {
            Some(query) => query,
            None => optional_str(args, "text")?
                .ok_or_else(|| "brain_retrieve requires `query` or `text`".to_string())?,
        };
        let limit = page_limit(args)?;
        let include_memories = optional_bool(args, "include_memories")?.unwrap_or(true);
        let include_knowledge = optional_bool(args, "include_knowledge")?.unwrap_or(true);
        if include_memories {
            self.refresh_index()?;
        }
        let mut request = BrainRetrievalRequest::new(query, limit);
        request.include_memories = include_memories;
        request.include_knowledge = include_knowledge;
        request.memory_query.limit = limit;
        request.knowledge_query.limit = limit;
        if let Some(category) = optional_str(args, "category")? {
            request.knowledge_query.category = Some(category.parse().map_err(tool_error)?);
        }
        request.knowledge_query.language = optional_str(args, "language")?;
        request.knowledge_query.source_id = optional_str(args, "source_id")?;
        let engine = self.knowledge_engine()?;
        let result = engine
            .combined_search(&self.store, self.embedder.as_ref(), &request)
            .map_err(tool_error)?;
        as_json(result)
    }

    fn tool_memory_observe(&mut self, args: &Value) -> ToolResult {
        let content = required_str(args, "content")?;
        let source = match optional_str(args, "source")? {
            Some(value) => value.parse::<CandidateSource>().map_err(tool_error)?,
            None => CandidateSource::AgentObservation,
        };
        let agent_id = optional_str(args, "agent_id")?.unwrap_or_else(|| "mcp-agent".to_string());
        let agent_name =
            optional_str(args, "agent_name")?.unwrap_or_else(|| "mcp-agent".to_string());
        let agent = AgentIdentity::with_id(agent_id, agent_name);
        let mut request = ObserveRequest::new(agent, content, source);
        if let Some(project_id) = optional_str(args, "project_id")? {
            request = request.with_project(project_id);
        }
        if let Some(session_id) = optional_str(args, "session_id")? {
            request = request.with_session(session_id);
        }
        if let Some(layer) = optional_str(args, "layer")? {
            request = request.with_layer(layer.parse::<MemoryLayer>().map_err(tool_error)?);
        }
        if let Some(tags) = optional_string_array(args, "tags")? {
            request = request.with_tags(tags);
        }
        if let Some(entities) = optional_string_array(args, "entities")? {
            request = request.with_entities(entities);
        }
        let valid_from = optional_str(args, "valid_from")?;
        let valid_to = optional_str(args, "valid_to")?;
        if valid_from.is_some() || valid_to.is_some() {
            request = request.with_validity(valid_from, valid_to);
        }
        let outcome = observe(&mut self.store, &request).map_err(tool_error)?;
        as_json(outcome)
    }

    fn tool_memory_context(&mut self, args: &Value) -> ToolResult {
        let text = match optional_str(args, "query")? {
            Some(query) => Some(query),
            None => optional_str(args, "text")?,
        };
        let text = text
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| "memory_context requires `query` or `text`".to_string())?;
        let mut request = CognitiveRetrievalRequest::for_text(text);
        if let Some(mode) = optional_str(args, "mode")? {
            request.query.mode = SearchMode::parse(&mode).ok_or_else(|| {
                format!("unknown search mode `{mode}` (expected hybrid, lexical or semantic)")
            })?;
        }
        if let Some(limit) = optional_usize(args, "limit")? {
            request.query.limit = limit.clamp(1, MAX_PAGE);
        }
        if let Some(min_similarity) = optional_f64(args, "min_similarity")? {
            if !min_similarity.is_finite() || !(0.0..=1.0).contains(&min_similarity) {
                return Err("`min_similarity` must be between 0 and 1".to_string());
            }
            request.query.min_similarity = Some(min_similarity);
        }
        if let Some(include_sources) = optional_bool(args, "include_sources")? {
            request.query.include_sources = include_sources;
        }
        if let Some(session_id) = optional_str(args, "session_id")? {
            request = request.in_working_session(session_id);
        }
        if let Some(project_id) = optional_str(args, "project_id")? {
            request = request.in_project(project_id);
        }
        if let Some(goal) = optional_str(args, "goal")? {
            request = request.with_goal(goal);
        }
        if let Some(as_of) = optional_str(args, "as_of")? {
            request = request.as_of(as_of);
        }
        self.refresh_index()?;
        let result = cognitive_retrieve(&mut self.store, &request, self.embedder.as_ref())
            .map_err(tool_error)?;
        as_json(result)
    }

    fn tool_memory_context_package(&mut self, args: &Value) -> ToolResult {
        let task = required_str(args, "task")?;
        let mut request = ContextPackageRequest::new(task);
        if let Some(query) = optional_str(args, "query")? {
            if !query.trim().is_empty() {
                request.query = RetrievalQuery::for_text(query);
            }
        }
        if let Some(session_id) = optional_str(args, "session_id")? {
            request = request.with_session(session_id);
        }
        if let Some(goal) = optional_str(args, "goal")? {
            request = request.with_goal(goal);
        }
        if let Some(as_of) = optional_str(args, "as_of")? {
            request = request.as_of(as_of);
        }
        if let Some(token_budget) = optional_usize(args, "token_budget")? {
            request = request.with_budget(token_budget);
        }
        if let Some(max_items) = optional_usize(args, "max_items")? {
            request.max_items = max_items;
        }
        if let Some(layers) = optional_parsed_array::<MemoryLayer>(args, "layers")? {
            request = request.only_layers(layers);
        }
        if let Some(include_episodes) = optional_bool(args, "include_episodes")? {
            request.include_episodes = include_episodes;
        }
        if let Some(include_procedures) = optional_bool(args, "include_procedures")? {
            request.include_procedures = include_procedures;
        }
        let render = optional_bool(args, "render")?.unwrap_or(false);
        self.refresh_index()?;
        let package = assemble_context_package(&mut self.store, &request, self.embedder.as_ref())
            .map_err(tool_error)?;
        if render {
            let rendered = package.render();
            let mut value = serde_json::to_value(&package).map_err(|error| error.to_string())?;
            value["render"] = Value::String(rendered);
            Ok(value)
        } else {
            as_json(package)
        }
    }

    fn tool_memory_associate(&mut self, args: &Value) -> ToolResult {
        let from_id = required_str(args, "from_id")?;
        let to_id = required_str(args, "to_id")?;
        let link_type = optional_str(args, "link_type")?.unwrap_or_else(|| "related".to_string());
        let actor = self.actor();
        let link = self
            .store
            .link_memories(&from_id, &to_id, &link_type, &actor)
            .map_err(tool_error)?;
        as_json(link)
    }

    fn tool_memory_consolidate(&mut self, args: &Value) -> ToolResult {
        let limit = optional_usize(args, "limit")?
            .unwrap_or(10)
            .clamp(1, crate::cognitive::MAX_COGNITIVE_PAGE);
        let propose = optional_bool(args, "propose")?.unwrap_or(false);
        let requested_by = match optional_str(args, "agent_id")? {
            Some(agent_id) => agent_id,
            None => self.actor(),
        };
        if propose {
            let outcomes = self
                .store
                .propose_episodic_consolidation(limit, &requested_by)
                .map_err(tool_error)?;
            let proposal_ids: Vec<&str> = outcomes
                .iter()
                .map(|outcome| outcome.proposal.id.as_str())
                .collect();
            Ok(json!({
                "proposed": true,
                "limit": limit,
                "requested_by": requested_by,
                "proposal_ids": proposal_ids,
                "outcomes": outcomes,
            }))
        } else {
            let candidates = self
                .store
                .find_episodic_candidates(limit)
                .map_err(tool_error)?;
            Ok(json!({
                "proposed": false,
                "limit": limit,
                "candidate_count": candidates.len(),
                "candidates": candidates,
            }))
        }
    }

    fn tool_memory_reflect(&mut self, args: &Value) -> ToolResult {
        let scope = optional_str(args, "scope")?.unwrap_or_else(|| "recent".to_string());
        let propose = optional_bool(args, "propose")?.unwrap_or(false);
        let requested_by = match optional_str(args, "agent_id")? {
            Some(agent_id) => agent_id,
            None => self.actor(),
        };
        let report =
            reflect(&mut self.store, &scope, propose, &requested_by).map_err(tool_error)?;
        as_json(report)
    }

    fn tool_memory_inspect(&mut self, args: &Value) -> ToolResult {
        let include_decisions = optional_bool(args, "include_decisions")?.unwrap_or(false);
        match optional_str(args, "id")? {
            Some(id) => {
                let inspection = inspect_memory_cognition(&self.store, &id).map_err(tool_error)?;
                let mut value =
                    serde_json::to_value(&inspection).map_err(|error| error.to_string())?;
                if include_decisions {
                    let decisions = self
                        .store
                        .list_memory_decisions(None, crate::cognitive::MAX_COGNITIVE_PAGE)
                        .map_err(tool_error)?
                        .into_iter()
                        .filter(|decision| decision.memory_id.as_deref() == Some(id.as_str()))
                        .take(MAX_INSPECT_DECISIONS)
                        .collect::<Vec<_>>();
                    value["decisions"] =
                        serde_json::to_value(decisions).map_err(|error| error.to_string())?;
                }
                Ok(value)
            }
            None => {
                let overview = self.store.cognitive_overview().map_err(tool_error)?;
                let mut value =
                    serde_json::to_value(&overview).map_err(|error| error.to_string())?;
                if include_decisions {
                    let recent = self
                        .store
                        .list_memory_decisions(None, MAX_INSPECT_DECISIONS)
                        .map_err(tool_error)?;
                    value["recent_decisions"] =
                        serde_json::to_value(recent).map_err(|error| error.to_string())?;
                }
                Ok(value)
            }
        }
    }

    fn tool_memory_policy(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        match action.as_str() {
            "get" => {
                let scope = policy_scope(args)?;
                let policy = self.store.get_autonomy_policy(&scope).map_err(tool_error)?;
                Ok(json!({ "scope": scope, "policy": policy }))
            }
            "list" => {
                let policies = self
                    .store
                    .list_autonomy_policies(crate::cognitive::MAX_COGNITIVE_PAGE)
                    .map_err(tool_error)?;
                Ok(json!({ "count": policies.len(), "policies": policies }))
            }
            "set" => {
                let scope = policy_scope(args)?;
                let autonomy = required_str(args, "autonomy")?
                    .parse::<AutonomyLevel>()
                    .map_err(tool_error)?;
                let mut input = AutonomyPolicyInput::new(scope.clone(), autonomy);
                if let Some(operations) =
                    optional_parsed_array::<MemoryOperation>(args, "allow_operations")?
                {
                    input.allowed_operations = operations;
                }
                if let Some(kinds) = optional_parsed_array::<MemoryLayer>(args, "allow_kinds")? {
                    input.allowed_kinds = kinds;
                }
                if let Some(approval) =
                    optional_parsed_array::<MemoryOperation>(args, "require_approval")?
                {
                    input.require_approval = approval;
                }
                if let Some(max_importance) = optional_f64(args, "max_importance")? {
                    if !max_importance.is_finite() || !(0.0..=1.0).contains(&max_importance) {
                        return Err("`max_importance` must be between 0 and 1".to_string());
                    }
                    input.max_auto_importance = Some(max_importance);
                }
                if let Some(allow_sensitive) = optional_bool(args, "allow_sensitive")? {
                    input.allow_sensitive = allow_sensitive;
                }
                let policy = self.store.set_autonomy_policy(&input).map_err(tool_error)?;
                as_json(policy)
            }
            "delete" => {
                let scope = policy_scope(args)?;
                let deleted = self
                    .store
                    .delete_autonomy_policy(&scope)
                    .map_err(tool_error)?;
                Ok(json!({ "scope": scope, "deleted": deleted }))
            }
            "score_get" => {
                let weights = self.store.memory_score_weights().map_err(tool_error)?;
                Ok(json!({ "weights": weights }))
            }
            "score_set" => {
                let current = self.store.memory_score_weights().map_err(tool_error)?;
                let mut merged =
                    serde_json::to_value(current).map_err(|error| error.to_string())?;
                let object = merged
                    .as_object_mut()
                    .ok_or_else(|| "score weights did not serialize as an object".to_string())?;
                let known: Vec<&str> = MemoryScoreWeights::default()
                    .fields()
                    .iter()
                    .map(|(name, _)| *name)
                    .collect();
                if let Some(json_weights) = args.get("json_weights") {
                    let provided = json_weights.as_object().ok_or_else(|| {
                        "`json_weights` must be an object of weight names to numbers".to_string()
                    })?;
                    for (name, value) in provided {
                        if !known.contains(&name.as_str()) {
                            return Err(format!("unknown score weight `{name}`"));
                        }
                        if !value.is_number() {
                            return Err(format!("score weight `{name}` must be a number"));
                        }
                        object.insert(name.clone(), value.clone());
                    }
                }
                for name in &known {
                    if let Some(value) = optional_f64(args, name)? {
                        object.insert((*name).to_string(), json!(value));
                    }
                }
                let weights = MemoryScoreWeights::from_json(&merged).map_err(tool_error)?;
                let actor = self.actor();
                self.store
                    .set_memory_score_weights(&weights, &actor)
                    .map_err(tool_error)?;
                Ok(json!({ "weights": weights }))
            }
            "limits_get" => {
                let scope = limit_scope(args)?;
                let limits = self.store.get_memory_limits(&scope).map_err(tool_error)?;
                Ok(json!({ "scope": scope, "limits": limits }))
            }
            "limits_list" => {
                let limit = page_limit(args)?;
                let limits = self.store.list_memory_limits(limit).map_err(tool_error)?;
                Ok(json!({ "limit": limit, "count": limits.len(), "limits": limits }))
            }
            "limits_set" => {
                let scope = limit_scope(args)?;
                let mut input = MemoryLimitsInput::new(scope);
                if let Some(value) = optional_i64(args, "max_creations_per_hour")? {
                    input.max_creations_per_hour = Some(value);
                }
                if let Some(value) = optional_i64(args, "max_proposals_per_hour")? {
                    input.max_proposals_per_hour = Some(value);
                }
                if let Some(value) = optional_i64(args, "max_open_working_sessions")? {
                    input.max_open_working_sessions = Some(value);
                }
                if let Some(value) = optional_i64(args, "max_reflection_proposals")? {
                    input.max_reflection_proposals = Some(value);
                }
                if let Some(value) = optional_i64(args, "max_events_per_run")? {
                    input.max_events_per_run = Some(value);
                }
                if let Some(value) = optional_f64(args, "max_auto_importance")? {
                    input.max_auto_importance = Some(value);
                }
                if let Some(kinds) = optional_parsed_array::<MemoryLayer>(args, "protected_kinds")?
                {
                    input.protected_kinds = kinds;
                }
                as_json(self.store.set_memory_limits(&input).map_err(tool_error)?)
            }
            "limits_delete" => {
                let scope = limit_scope(args)?;
                let deleted = self
                    .store
                    .delete_memory_limits(&scope)
                    .map_err(tool_error)?;
                Ok(json!({ "scope": scope, "deleted": deleted }))
            }
            other => Err(format!(
                "unknown memory_policy action `{other}` (expected get, list, set, delete, \
                 score_get, score_set, limits_get, limits_list, limits_set or limits_delete)"
            )),
        }
    }

    fn tool_memory_proposal(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        match action.as_str() {
            "list" => {
                let status = optional_str(args, "status")?
                    .map(|value| value.parse::<CognitiveProposalStatus>().map_err(tool_error))
                    .transpose()?;
                let kind = optional_str(args, "kind")?
                    .map(|value| value.parse::<MemoryProposalKind>().map_err(tool_error))
                    .transpose()?;
                let limit = page_limit(args)?;
                let proposals = self
                    .store
                    .list_memory_proposals(status, kind, limit)
                    .map_err(tool_error)?;
                Ok(json!({
                    "limit": limit,
                    "status": status,
                    "kind": kind,
                    "count": proposals.len(),
                    "proposals": proposals,
                }))
            }
            "show" => {
                let id = required_str(args, "id")?;
                let proposal = self
                    .store
                    .get_memory_proposal(&id)
                    .map_err(tool_error)?
                    .ok_or_else(|| format!("proposal {id} not found"))?;
                as_json(proposal)
            }
            "review" => {
                let id = required_str(args, "id")?;
                let approve = optional_bool(args, "approve")?.ok_or_else(|| {
                    "review requires `approve: true` or `approve: false`".to_string()
                })?;
                let actor = self.actor();
                as_json(
                    self.store
                        .review_memory_proposal(&id, approve, &actor)
                        .map_err(tool_error)?,
                )
            }
            "apply" => {
                let id = required_str(args, "id")?;
                let actor = self.actor();
                as_json(
                    self.store
                        .apply_memory_proposal(&id, &actor)
                        .map_err(tool_error)?,
                )
            }
            "revert" => {
                let id = required_str(args, "id")?;
                let actor = self.actor();
                as_json(
                    self.store
                        .revert_memory_proposal(&id, &actor)
                        .map_err(tool_error)?,
                )
            }
            "history" => {
                let id = required_str(args, "id")?;
                let history = self
                    .store
                    .memory_proposal_history(&id)
                    .map_err(tool_error)?;
                Ok(json!({ "proposal_id": id, "count": history.len(), "history": history }))
            }
            other => Err(format!(
                "unknown memory_proposal action `{other}` (expected list, show, review, \
                 apply, revert or history)"
            )),
        }
    }

    fn tool_memory_decision(&mut self, args: &Value) -> ToolResult {
        let agent_id = optional_str(args, "agent_id")?;
        let limit = page_limit(args)?;
        let decisions = self
            .store
            .list_memory_decisions(agent_id.as_deref(), limit)
            .map_err(tool_error)?;
        Ok(json!({
            "agent_id": agent_id,
            "limit": limit,
            "count": decisions.len(),
            "decisions": decisions,
        }))
    }

    fn tool_memory_feedback(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        match action.as_str() {
            "record" => {
                let mut input = TaskFeedbackInput::new(required_str(args, "task")?);
                input.useful_memory_ids =
                    optional_string_array(args, "useful")?.unwrap_or_default();
                input.irrelevant_memory_ids =
                    optional_string_array(args, "irrelevant")?.unwrap_or_default();
                input.missing_information =
                    optional_string_array(args, "missing")?.unwrap_or_default();
                input.outdated_memory_ids =
                    optional_string_array(args, "outdated")?.unwrap_or_default();
                input.successful_procedure_ids =
                    optional_string_array(args, "procedure_ok")?.unwrap_or_default();
                input.failed_procedure_ids =
                    optional_string_array(args, "procedure_failed")?.unwrap_or_default();
                input.new_knowledge =
                    optional_string_array(args, "new_knowledge")?.unwrap_or_default();
                input.self_evaluation = optional_str(args, "self_evaluation")?;
                input.agent_id = optional_str(args, "agent_id")?;
                input.project_id = optional_str(args, "project_id")?;
                input.session_id = optional_str(args, "session_id")?;
                input.task_outcome = optional_str(args, "task_outcome")?
                    .map(|value| value.parse())
                    .transpose()
                    .map_err(tool_error)?;
                input.corrected_memory_ids =
                    optional_string_array(args, "corrected")?.unwrap_or_default();
                input.expanded_memory_ids =
                    optional_string_array(args, "expanded")?.unwrap_or_default();
                let apply = optional_bool(args, "apply")?.unwrap_or(true);
                let actor = self.actor();
                as_json(
                    self.store
                        .record_task_feedback(&input, apply, &actor)
                        .map_err(tool_error)?,
                )
            }
            "list" => {
                let agent_id = optional_str(args, "agent_id")?;
                let limit = page_limit(args)?;
                let feedback = self
                    .store
                    .list_task_feedback(agent_id.as_deref(), limit)
                    .map_err(tool_error)?;
                Ok(json!({
                    "agent_id": agent_id,
                    "limit": limit,
                    "count": feedback.len(),
                    "feedback": feedback,
                }))
            }
            "show" => {
                let id = required_str(args, "id")?;
                let adjustments = self.store.feedback_adjustments(&id).map_err(tool_error)?;
                Ok(json!({
                    "feedback_id": id,
                    "count": adjustments.len(),
                    "adjustments": adjustments,
                }))
            }
            "revert" => {
                let id = required_str(args, "id")?;
                let actor = self.actor();
                let reverted = self
                    .store
                    .revert_task_feedback(&id, &actor)
                    .map_err(tool_error)?;
                Ok(json!({ "feedback_id": id, "reverted": reverted }))
            }
            other => Err(format!(
                "unknown memory_feedback action `{other}` (expected record, list, show or revert)"
            )),
        }
    }

    fn tool_memory_learning(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        let actor = self.actor();
        match action.as_str() {
            "status" => {
                let context = optional_str(args, "context")?;
                let settings = self
                    .store
                    .adaptive_retrieval_settings()
                    .map_err(tool_error)?;
                let weights = match &context {
                    Some(context) => vec![self
                        .store
                        .learned_retrieval_weights(context)
                        .map_err(tool_error)?],
                    None => self
                        .store
                        .list_learned_retrieval_weights(page_limit(args)?)
                        .map_err(tool_error)?,
                };
                let history = self
                    .store
                    .retrieval_learning_history(context.as_deref(), 5)
                    .map_err(tool_error)?;
                Ok(json!({
                    "settings": settings,
                    "context": context,
                    "weights": weights,
                    "recent_history": history,
                }))
            }
            "weights" => {
                let weights = match optional_str(args, "context")? {
                    Some(context) => {
                        vec![self
                            .store
                            .learned_retrieval_weights(&context)
                            .map_err(tool_error)?]
                    }
                    None => self
                        .store
                        .list_learned_retrieval_weights(page_limit(args)?)
                        .map_err(tool_error)?,
                };
                Ok(json!({ "count": weights.len(), "weights": weights }))
            }
            "history" => {
                let context = optional_str(args, "context")?;
                let history = self
                    .store
                    .retrieval_learning_history(context.as_deref(), page_limit(args)?)
                    .map_err(tool_error)?;
                Ok(json!({ "context": context, "count": history.len(), "history": history }))
            }
            "revert" => {
                let history_id = args
                    .get("history_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| "`history_id` is required".to_string())?;
                as_json(
                    self.store
                        .revert_retrieval_learning(history_id, &actor)
                        .map_err(tool_error)?,
                )
            }
            "reset" => {
                let context = optional_str(args, "context")?;
                let reset = self
                    .store
                    .reset_retrieval_learning(context.as_deref(), &actor)
                    .map_err(tool_error)?;
                Ok(json!({ "context": context, "contexts_reset": reset }))
            }
            "enable" | "disable" => {
                let enabled = action == "enable";
                self.store
                    .set_adaptive_retrieval_enabled(enabled, &actor)
                    .map_err(tool_error)?;
                as_json(
                    self.store
                        .adaptive_retrieval_settings()
                        .map_err(tool_error)?,
                )
            }
            "label" => {
                let memory_id = required_str(args, "memory_id")?;
                let signal: LearningSignal =
                    required_str(args, "signal")?.parse().map_err(tool_error)?;
                let project = optional_str(args, "project_id")?;
                let task = optional_str(args, "task")?;
                let context = optional_str(args, "context")?
                    .unwrap_or_else(|| retrieval_context_key(project.as_deref(), task.as_deref()));
                as_json(
                    self.store
                        .record_learning_label(&memory_id, signal, &context, &actor)
                        .map_err(tool_error)?,
                )
            }
            "decay" => {
                let decayed = self
                    .store
                    .decay_retrieval_learning(&actor)
                    .map_err(tool_error)?;
                Ok(json!({ "contexts_decayed": decayed }))
            }
            "health" => {
                let contexts: Vec<String> = match optional_str(args, "context")? {
                    Some(context) => vec![context],
                    None => self
                        .store
                        .list_learned_retrieval_weights(page_limit(args)?)
                        .map_err(tool_error)?
                        .into_iter()
                        .map(|weights| weights.context_key)
                        .collect(),
                };
                let health = contexts
                    .iter()
                    .map(|context| self.store.retrieval_learning_health(context))
                    .collect::<Result<Vec<_>>>()
                    .map_err(tool_error)?;
                Ok(json!({ "count": health.len(), "health": health }))
            }
            "guard" => {
                let settings = self.store.adaptive_retrieval_settings().map_err(tool_error)?;
                let min_recall = optional_f64(args, "min_recall_delta")?
                    .unwrap_or(settings.guard_min_recall_delta);
                let min_mrr = optional_f64(args, "min_mrr_delta")?
                    .unwrap_or(settings.guard_min_mrr_delta);
                as_json(
                    self.store
                        .run_learning_guard(self.embedder.as_ref(), min_recall, min_mrr, &actor)
                        .map_err(tool_error)?,
                )
            }
            "evaluate" => {
                let dataset = match args.get("dataset") {
                    Some(value) => {
                        RetrievalEvaluationDataset::from_json(value).map_err(tool_error)?
                    }
                    None => builtin_evaluation_dataset(),
                };
                as_json(
                    evaluate_retrieval_learning(&dataset, self.embedder.as_ref())
                        .map_err(tool_error)?,
                )
            }
            "benchmark" => {
                let mode = match optional_str(args, "mode")? {
                    Some(value) => SearchMode::parse(&value)
                        .ok_or_else(|| format!("unknown benchmark mode `{value}`"))?,
                    None => SearchMode::Hybrid,
                };
                let benchmark = match args.get("dataset") {
                    Some(value) => RetrievalBenchmark::from_json(value).map_err(tool_error)?,
                    None => builtin_thai_english_benchmark(),
                };
                as_json(
                    evaluate_retrieval_benchmark(&benchmark, self.embedder.as_ref(), mode)
                        .map_err(tool_error)?,
                )
            }
            other => Err(format!(
                "unknown memory_learning action `{other}` (expected status, weights, history, \
                 revert, reset, enable, disable, label, decay, health, guard, evaluate or benchmark)"
            )),
        }
    }

    fn tool_memory_utility(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        match action.as_str() {
            "show" => {
                let memory_id = required_str(args, "memory_id")?;
                let estimate = self
                    .store
                    .memory_utility_estimate(&memory_id)
                    .map_err(tool_error)?
                    .ok_or_else(|| format!("memory {memory_id} not found"))?;
                as_json(estimate)
            }
            "list" => {
                let estimates = self
                    .store
                    .list_memory_utility_estimates(page_limit(args)?)
                    .map_err(tool_error)?;
                Ok(json!({ "count": estimates.len(), "estimates": estimates }))
            }
            "history" => {
                let memory_id = optional_str(args, "memory_id")?;
                let history = self
                    .store
                    .memory_utility_history(memory_id.as_deref(), page_limit(args)?)
                    .map_err(tool_error)?;
                Ok(json!({ "memory_id": memory_id, "count": history.len(), "history": history }))
            }
            "revert" => {
                let history_id = args
                    .get("history_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| "`history_id` is required".to_string())?;
                as_json(
                    self.store
                        .revert_memory_utility(history_id, &self.actor())
                        .map_err(tool_error)?,
                )
            }
            "refresh" => {
                let memory_id = required_str(args, "memory_id")?;
                let actor = self.actor();
                as_json(
                    self.store
                        .refresh_memory_utility(&memory_id, "mcp refresh", "mcp", &actor)
                        .map_err(tool_error)?,
                )
            }
            other => Err(format!(
                "unknown memory_utility action `{other}` (expected show, list, history, revert or refresh)"
            )),
        }
    }

    fn tool_memory_evolution(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        match action.as_str() {
            "run" => {
                let mut request = EvolutionRequest::new(self.actor()).with_limit(page_limit(args)?);
                if let Some(project) = optional_str(args, "project_id")? {
                    request = request.in_project(project);
                }
                if optional_bool(args, "create_proposals")? == Some(false) {
                    request = request.without_proposals();
                }
                as_json(
                    self.store
                        .run_memory_evolution(&request)
                        .map_err(tool_error)?,
                )
            }
            "list" => {
                let runs = self
                    .store
                    .list_memory_evolution_runs(page_limit(args)?)
                    .map_err(tool_error)?;
                Ok(json!({ "count": runs.len(), "runs": runs }))
            }
            "show" => {
                let run_id = required_str(args, "run_id")?;
                let run = self
                    .store
                    .get_memory_evolution_run(&run_id)
                    .map_err(tool_error)?
                    .ok_or_else(|| format!("evolution run {run_id} not found"))?;
                as_json(run)
            }
            "findings" => {
                let findings = self
                    .store
                    .recent_evolution_findings(page_limit(args)?)
                    .map_err(tool_error)?;
                Ok(json!({ "count": findings.len(), "findings": findings }))
            }
            other => Err(format!(
                "unknown memory_evolution action `{other}` (expected run, list, show or findings)"
            )),
        }
    }

    fn tool_memory_insights(&mut self, args: &Value) -> ToolResult {
        as_json(
            self.store
                .memory_intelligence(page_limit(args)?)
                .map_err(tool_error)?,
        )
    }

    fn tool_runtime_status(&mut self, args: &Value) -> ToolResult {
        let refresh = optional_bool(args, "refresh")?.unwrap_or(false);
        as_json(
            component_status(&mut self.store, None, Some(self.embedder.as_ref()), refresh)
                .map_err(tool_error)?,
        )
    }

    fn tool_memory_maintenance(&mut self, args: &Value) -> ToolResult {
        let action = required_str(args, "action")?;
        match action.as_str() {
            "create" => {
                let kind = required_str(args, "kind")?
                    .parse::<MaintenanceKind>()
                    .map_err(tool_error)?;
                let created_by = match optional_str(args, "agent_id")? {
                    Some(agent_id) => agent_id,
                    None => self.actor(),
                };
                let mut new = NewMaintenanceTask::new(kind, created_by);
                if let Some(batch_size) = optional_usize(args, "batch_size")? {
                    new = new.with_batch_size(batch_size);
                }
                if let Some(max_batches) = optional_usize(args, "max_batches")? {
                    new = new.with_max_batches(max_batches);
                }
                if let Some(payload) = args.get("payload") {
                    if !payload.is_object() {
                        return Err("`payload` must be a JSON object".to_string());
                    }
                    new = new.with_payload(payload.clone());
                }
                as_json(
                    self.store
                        .create_maintenance_task(&new)
                        .map_err(tool_error)?,
                )
            }
            "run" => {
                let id = required_str(args, "id")?;
                let worker = match optional_str(args, "worker")? {
                    Some(worker) => worker,
                    None => self.actor(),
                };
                as_json(
                    self.store
                        .run_maintenance_task(&id, &worker, self.embedder.as_ref())
                        .map_err(tool_error)?,
                )
            }
            "list" => {
                let status = optional_str(args, "status")?
                    .map(|value| value.parse::<MaintenanceStatus>().map_err(tool_error))
                    .transpose()?;
                let limit = page_limit(args)?;
                let tasks = self
                    .store
                    .list_maintenance_tasks(status, limit)
                    .map_err(tool_error)?;
                Ok(json!({
                    "status": status,
                    "limit": limit,
                    "count": tasks.len(),
                    "tasks": tasks,
                }))
            }
            "show" => {
                let id = required_str(args, "id")?;
                let task = self
                    .store
                    .get_maintenance_task(&id)
                    .map_err(tool_error)?
                    .ok_or_else(|| format!("maintenance task {id} not found"))?;
                as_json(task)
            }
            "cancel" => {
                let id = required_str(args, "id")?;
                let actor = self.actor();
                as_json(
                    self.store
                        .request_maintenance_cancel(&id, &actor)
                        .map_err(tool_error)?,
                )
            }
            other => Err(format!(
                "unknown memory_maintenance action `{other}` (expected create, run, list, \
                 show or cancel)"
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
            // A client that closes its end is a normal shutdown, not a server
            // error; anything else is propagated.
            if let Err(error) = writeln!(output, "{response}") {
                if error.kind() == std::io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(error.into());
            }
            if let Err(error) = output.flush() {
                if error.kind() == std::io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(error.into());
            }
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
    pub const KNOWLEDGE_SEARCH: &str = "knowledge_search";
    pub const KNOWLEDGE_READ: &str = "knowledge_read";
    pub const BRAIN_RETRIEVE: &str = "brain_retrieve";
    pub const MEMORY_OBSERVE: &str = "memory_observe";
    pub const MEMORY_CONTEXT: &str = "memory_context";
    pub const MEMORY_ASSOCIATE: &str = "memory_associate";
    pub const MEMORY_CONSOLIDATE: &str = "memory_consolidate";
    pub const MEMORY_REFLECT: &str = "memory_reflect";
    pub const MEMORY_INSPECT: &str = "memory_inspect";
    pub const MEMORY_POLICY: &str = "memory_policy";
    pub const MEMORY_PROPOSAL: &str = "memory_proposal";
    pub const MEMORY_CONTEXT_PACKAGE: &str = "memory_context_package";
    pub const MEMORY_DECISION: &str = "memory_decision";
    pub const MEMORY_FEEDBACK: &str = "memory_feedback";
    pub const MEMORY_MAINTENANCE: &str = "memory_maintenance";
    pub const MEMORY_LEARNING: &str = "memory_learning";
    pub const MEMORY_UTILITY: &str = "memory_utility";
    pub const MEMORY_EVOLUTION: &str = "memory_evolution";
    pub const MEMORY_INSIGHTS: &str = "memory_insights";
    pub const RUNTIME_STATUS: &str = "runtime_status";
}

/// Capability required by a tool, or `None` for an unknown tool (which is
/// rejected later as an unknown name).
fn required_capability(name: &str) -> Option<Capability> {
    match name {
        tool_name::MEMORY_SEARCH
        | tool_name::CONTEXT_ASSEMBLE
        | tool_name::TEMPORAL_QUERY
        | tool_name::PROJECT_CONTEXT
        | tool_name::TASK_HANDOFF
        | tool_name::MEMORY_CONTEXT
        | tool_name::MEMORY_CONTEXT_PACKAGE
        | tool_name::KNOWLEDGE_SEARCH
        | tool_name::BRAIN_RETRIEVE => Some(Capability::Search),
        tool_name::MEMORY_RECALL
        | tool_name::SOURCE_READ
        | tool_name::RELATIONSHIP_QUERY
        | tool_name::GRAPH_QUERY
        | tool_name::KNOWLEDGE_QUERY
        | tool_name::KNOWLEDGE_READ
        | tool_name::KNOWLEDGE_INTEGRITY
        | tool_name::MEMORY_INSPECT
        | tool_name::MEMORY_DECISION
        | tool_name::MEMORY_UTILITY
        | tool_name::MEMORY_INSIGHTS
        | tool_name::RUNTIME_STATUS
        | tool_name::VAULT_STATS => Some(Capability::Read),
        tool_name::MEMORY_CREATE | tool_name::KNOWLEDGE_CLAIM | tool_name::MEMORY_OBSERVE => {
            Some(Capability::Create)
        }
        tool_name::MEMORY_UPDATE
        | tool_name::MEMORY_CORRECT
        | tool_name::MEMORY_MERGE
        | tool_name::MEMORY_ARCHIVE
        | tool_name::KNOWLEDGE_CONSOLIDATE
        | tool_name::MEMORY_ASSOCIATE
        | tool_name::MEMORY_CONSOLIDATE
        | tool_name::MEMORY_REFLECT
        | tool_name::MEMORY_PROPOSAL
        | tool_name::MEMORY_FEEDBACK
        | tool_name::MEMORY_LEARNING
        | tool_name::MEMORY_EVOLUTION => Some(Capability::Update),
        tool_name::MEMORY_DELETE => Some(Capability::Delete),
        tool_name::INDEX_MAINTAIN
        | tool_name::MEMORY_AUDIT
        | tool_name::MEMORY_POLICY
        | tool_name::MEMORY_MAINTENANCE => Some(Capability::Admin),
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
    let mut tools = json!([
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
                    "valid_to": { "type": "string" },
                    "expected_revision": { "type": "integer", "description": "Refuse the update unless the stored revision still matches." }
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
            "description": "Explore the knowledge graph around an entity, or explain a bounded connection between two memories. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entity_id": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 0, "maximum": 8, "default": 1 },
                    "from_memory_id": { "type": "string", "description": "Start memory for a connection search." },
                    "to_memory_id": { "type": "string", "description": "Goal memory for a connection search." },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 6 },
                    "max_nodes": { "type": "integer", "minimum": 2, "maximum": 500 }
                }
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
            "description": "Explain claims, evidence, confidence, supersession history, pairwise claim relations, provenance lineage and knowledge relations for a claim, memory, entity or subject. Read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "claim_id": { "type": "string" },
                    "compare_claim_id": { "type": "string", "description": "Second claim to classify against claim_id." },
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
    ]);
    // A single json! array of every tool exceeds the macro recursion limit,
    // so the cognitive tools are built as a second array and appended.
    let cognitive = json!([
        {
            "name": tool_name::MEMORY_OBSERVE,
            "description": "Observe content through the cognitive pipeline: classify, score attention, deduplicate, associate, then store a memory or prepare a reviewable proposal according to the autonomy policy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "Observed text." },
                    "source": { "type": "string", "enum": ["user_assertion", "agent_observation", "tool_result", "retrieved_document", "inference"], "default": "agent_observation" },
                    "layer": { "type": "string", "enum": ["working", "episodic", "semantic", "procedural"] },
                    "session_id": { "type": "string", "description": "Working session to update." },
                    "project_id": { "type": "string" },
                    "agent_id": { "type": "string", "default": "mcp-agent" },
                    "agent_name": { "type": "string", "default": "mcp-agent" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "entities": { "type": "array", "items": { "type": "string" } },
                    "valid_from": { "type": "string", "description": "RFC 3339 instant." },
                    "valid_to": { "type": "string", "description": "RFC 3339 instant." }
                },
                "required": ["content"]
            }
        },
        {
            "name": tool_name::MEMORY_CONTEXT,
            "description": "Retrieve context with explainable cognitive re-ranking: goal, working memory, temporal, graph, entity, source, usage and contradiction signals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Free-text query; `text` is accepted as an alias." },
                    "text": { "type": "string" },
                    "session_id": { "type": "string", "description": "Working session providing active context." },
                    "project_id": { "type": "string", "description": "Project context for per-project learning." },
                    "goal": { "type": "string" },
                    "as_of": { "type": "string", "description": "RFC 3339 instant for temporal validity." },
                    "mode": { "type": "string", "enum": ["hybrid", "lexical", "semantic"], "default": "hybrid" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 },
                    "min_similarity": { "type": "number", "minimum": 0, "maximum": 1 },
                    "include_sources": { "type": "boolean" }
                }
            }
        },
        {
            "name": tool_name::MEMORY_ASSOCIATE,
            "description": "Create a typed link between two memories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from_id": { "type": "string" },
                    "to_id": { "type": "string" },
                    "link_type": { "type": "string", "default": "related" }
                },
                "required": ["from_id", "to_id"]
            }
        },
        {
            "name": tool_name::MEMORY_CONSOLIDATE,
            "description": "Find episodic consolidation candidates, or prepare synthesis proposals for them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 10 },
                    "propose": { "type": "boolean", "default": false },
                    "agent_id": { "type": "string" }
                }
            }
        },
        {
            "name": tool_name::MEMORY_REFLECT,
            "description": "Run a bounded reflection pass over recent memory and return traceable findings and prepared proposals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "default": "recent" },
                    "propose": { "type": "boolean", "default": false },
                    "agent_id": { "type": "string" }
                }
            }
        },
        {
            "name": tool_name::MEMORY_INSPECT,
            "description": "Inspect one memory across cognitive layers and provenance, or return the vault-wide cognitive overview when no id is given. include_decisions attaches the latest decision records.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Memory id; omit for the overview." },
                    "include_decisions": { "type": "boolean", "default": false, "description": "Attach recent decision records." }
                }
            }
        }
    ]);
    // Governance tools are separate arrays for the same recursion-limit reason.
    let cognitive_policy = json!([memory_policy_tool()]);
    let cognitive_governance = json!([
        {
            "name": tool_name::MEMORY_PROPOSAL,
            "description": "List, show, review, apply, revert or inspect the history of cognitive memory proposals. Applying or reverting requires an explicit id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "show", "review", "apply", "revert", "history"] },
                    "id": { "type": "string" },
                    "approve": { "type": "boolean" },
                    "status": { "type": "string", "enum": ["proposed", "approved", "rejected", "applied", "reverted", "failed"] },
                    "kind": { "type": "string", "enum": ["encode", "update", "archive", "link", "consolidate", "supersede"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                },
                "required": ["action"]
            }
        }
    ]);
    // The operational tools are a second array so each json! expansion stays
    // under the macro recursion limit.
    let cognitive_extra = json!([
        {
            "name": tool_name::MEMORY_CONTEXT_PACKAGE,
            "description": "Assemble a budgeted context package: working memory plus ranked, compressed, provenance-carrying memories with omissions and expansion hints. render adds the Markdown form.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "What the context is for." },
                    "query": { "type": "string", "description": "Retrieval text; defaults to the task." },
                    "session_id": { "type": "string", "description": "Working session to include." },
                    "goal": { "type": "string" },
                    "as_of": { "type": "string", "description": "RFC 3339 instant for temporal validity." },
                    "token_budget": { "type": "integer", "minimum": 0, "default": 2000 },
                    "max_items": { "type": "integer", "minimum": 1, "default": 12 },
                    "layers": { "type": "array", "items": { "type": "string", "enum": ["working", "episodic", "semantic", "procedural"] }, "description": "Empty or omitted means every layer." },
                    "include_episodes": { "type": "boolean", "default": true },
                    "include_procedures": { "type": "boolean", "default": true },
                    "render": { "type": "boolean", "default": false }
                },
                "required": ["task"]
            }
        },
        {
            "name": tool_name::MEMORY_DECISION,
            "description": "List recent operational memory decisions with rationale, optionally for one agent.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                }
            }
        },
        {
            "name": tool_name::MEMORY_FEEDBACK,
            "description": "Record task feedback with reversible utility adjustments, or list, show and revert stored feedback.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["record", "list", "show", "revert"] },
                    "id": { "type": "string", "description": "Feedback id for show and revert." },
                    "task": { "type": "string" },
                    "useful": { "type": "array", "items": { "type": "string" } },
                    "irrelevant": { "type": "array", "items": { "type": "string" } },
                    "missing": { "type": "array", "items": { "type": "string" } },
                    "outdated": { "type": "array", "items": { "type": "string" } },
                    "corrected": { "type": "array", "items": { "type": "string" } },
                    "expanded": { "type": "array", "items": { "type": "string" } },
                    "procedure_ok": { "type": "array", "items": { "type": "string" } },
                    "procedure_failed": { "type": "array", "items": { "type": "string" } },
                    "new_knowledge": { "type": "array", "items": { "type": "string" } },
                    "self_evaluation": { "type": "string" },
                    "agent_id": { "type": "string" },
                    "project_id": { "type": "string" },
                    "session_id": { "type": "string" },
                    "task_outcome": { "type": "string", "enum": ["success", "partial", "failure"] },
                    "apply": { "type": "boolean", "default": true },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                },
                "required": ["action"]
            }
        },
        {
            "name": tool_name::MEMORY_MAINTENANCE,
            "description": "Create, run, list, show or cancel durable bounded background memory maintenance tasks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "run", "list", "show", "cancel"] },
                    "id": { "type": "string" },
                    "kind": { "type": "string", "enum": ["embedding", "graph_associations", "duplicate_scan", "episode_consolidation", "stale_knowledge", "contradiction_scan", "importance_recalculation", "archive_recommendations", "retrieval_learning", "utility_recalculation", "memory_evolution", "working_memory_prune"] },
                    "batch_size": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "max_batches": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "payload": { "type": "object" },
                    "agent_id": { "type": "string" },
                    "worker": { "type": "string" },
                    "status": { "type": "string", "enum": ["pending", "running", "completed", "failed", "cancelled"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                },
                "required": ["action"]
            }
        }
    ]);
    // Learning surfaces are their own array to stay under the json! recursion
    // limit, like the policy and operational groups above.
    let cognitive_learning = json!([
        {
            "name": tool_name::MEMORY_LEARNING,
            "description": "Inspect bounded retrieval learning, record a label, decay, enable/disable, reset or revert learned multipliers, or evaluate baseline versus adaptive retrieval. Learned weights never change knowledge confidence.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "weights", "history", "revert", "reset", "enable", "disable", "label", "decay", "health", "guard", "evaluate", "benchmark"] },
                    "context": { "type": "string", "description": "Context key such as global, project:<id> or task:<terms>." },
                    "history_id": { "type": "integer" },
                    "min_recall_delta": { "type": "number" },
                    "min_mrr_delta": { "type": "number" },
                    "mode": { "type": "string", "enum": ["hybrid", "lexical", "semantic"], "default": "hybrid" },
                    "memory_id": { "type": "string" },
                    "signal": { "type": "string", "enum": ["useful", "irrelevant", "outdated", "procedure_success", "procedure_failure", "corrected", "expanded", "task_success", "task_failure", "caution"] },
                    "project_id": { "type": "string" },
                    "task": { "type": "string" },
                    "dataset": { "type": "object", "description": "Optional evaluation dataset; the built-in Thai/English corpus is used when omitted." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                },
                "required": ["action"]
            }
        },
        {
            "name": tool_name::MEMORY_UTILITY,
            "description": "Show, list, inspect or revert memory utility estimates and their reversible history, or refresh one estimate. Utility is separate from truth.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["show", "list", "history", "revert", "refresh"] },
                    "memory_id": { "type": "string" },
                    "history_id": { "type": "integer" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                },
                "required": ["action"]
            }
        },
        {
            "name": tool_name::MEMORY_EVOLUTION,
            "description": "Run a bounded memory evolution pass that records findings and prepares reviewable proposals, or list and inspect stored runs and findings. Nothing is applied automatically.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["run", "list", "show", "findings"] },
                    "project_id": { "type": "string" },
                    "run_id": { "type": "string" },
                    "create_proposals": { "type": "boolean", "default": true },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                },
                "required": ["action"]
            }
        },
        {
            "name": tool_name::MEMORY_INSIGHTS,
            "description": "Read the Memory Intelligence report: most useful memories, underused valuable knowledge, co-retrieval, gaps, stale or conflicting candidates, learning progress, evolution proposals and recent improvements.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }
        },
        {
            "name": tool_name::RUNTIME_STATUS,
            "description": "Report runtime component readiness (core, vault schema, embedding runtime and model, MCP configuration, search indexes, graph, optional AI provider) with cached checks. It never installs or downloads anything.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "refresh": { "type": "boolean", "default": false, "description": "Bypass the validated cache and re-check." }
                }
            }
        }
    ]);
    if let (
        Some(tools),
        Value::Array(cognitive),
        Value::Array(cognitive_policy),
        Value::Array(cognitive_governance),
        Value::Array(cognitive_extra),
    ) = (
        tools.as_array_mut(),
        cognitive,
        cognitive_policy,
        cognitive_governance,
        cognitive_extra,
    ) {
        tools.extend(cognitive);
        tools.extend(cognitive_policy);
        tools.extend(cognitive_governance);
        tools.extend(cognitive_extra);
    }
    if let (Some(tools), Value::Array(cognitive_learning)) =
        (tools.as_array_mut(), cognitive_learning)
    {
        tools.extend(cognitive_learning);
    }
    if let (Some(tools), Value::Array(knowledge)) = (tools.as_array_mut(), knowledge_tools()) {
        tools.extend(knowledge);
    }
    tools
}

/// Read-only external knowledge and combined Brain retrieval tools.
fn knowledge_tools() -> Value {
    json!([
        {
            "name": tool_name::KNOWLEDGE_SEARCH,
            "description": "Search read-only indexed Git knowledge sources (code, docs, design tokens). Every hit is external untrusted data with provenance; results never enter memory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Free-text query; `text` is accepted as an alias." },
                    "text": { "type": "string" },
                    "symbol": { "type": "string", "description": "Exact indexed symbol name." },
                    "category": { "type": "string", "enum": ["code", "design", "docs", "config", "other"] },
                    "language": { "type": "string" },
                    "source_id": { "type": "string" },
                    "mode": { "type": "string", "enum": ["hybrid", "lexical", "semantic"], "default": "hybrid" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 },
                    "include_disabled": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": tool_name::KNOWLEDGE_READ,
            "description": "Read one document from the active immutable snapshot of a knowledge source. Content is untrusted external data and read-only.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_id": { "type": "string" },
                    "path": { "type": "string", "description": "Repository-relative path of an indexed document." }
                },
                "required": ["source_id", "path"]
            }
        },
        {
            "name": tool_name::BRAIN_RETRIEVE,
            "description": "Combined AI Brain retrieval over primary-vault memories and read-only external knowledge. Channels stay separate; external content is never promoted to memory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Free-text query; `text` is accepted as an alias." },
                    "text": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 8 },
                    "include_memories": { "type": "boolean", "default": true },
                    "include_knowledge": { "type": "boolean", "default": true },
                    "category": { "type": "string" },
                    "language": { "type": "string" },
                    "source_id": { "type": "string" }
                }
            }
        }
    ])
}

/// `memory_policy` definition, assembled at runtime so the large property set
/// stays under the `json!` macro recursion limit.
fn memory_policy_tool() -> Value {
    let mut properties = json!({
        "action": { "type": "string", "enum": ["get", "list", "set", "delete", "score_get", "score_set", "limits_get", "limits_list", "limits_set", "limits_delete"] },
        "scope_kind": { "type": "string", "enum": ["global", "agent", "project", "memory"], "default": "global" },
        "scope_id": { "type": "string" },
        "autonomy": { "type": "string", "enum": ["observe", "assisted", "autonomous", "restricted"] },
        "allow_operations": { "type": "array", "items": { "type": "string" } },
        "allow_kinds": { "type": "array", "items": { "type": "string" } }
    });
    let object = properties
        .as_object_mut()
        .expect("policy properties object");
    let extra = json!({
        "require_approval": { "type": "array", "items": { "type": "string" } },
        "max_importance": { "type": "number", "minimum": 0, "maximum": 1 },
        "allow_sensitive": { "type": "boolean" },
        "json_weights": { "type": "object", "description": "Partial MemoryScoreWeights object for score_set." },
        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
    });
    object.extend(extra.as_object().expect("extra properties").clone());
    for (name, _) in MemoryScoreWeights::default().fields() {
        object.insert(name.to_string(), json!({ "type": "number", "minimum": 0 }));
    }
    for name in [
        "max_creations_per_hour",
        "max_proposals_per_hour",
        "max_open_working_sessions",
        "max_reflection_proposals",
    ] {
        object.insert(name.to_string(), json!({ "type": "integer", "minimum": 0 }));
    }
    object.insert(
        "max_events_per_run".to_string(),
        json!({ "type": "integer", "minimum": 1 }),
    );
    object.insert(
        "max_auto_importance".to_string(),
        json!({ "type": "number", "minimum": 0, "maximum": 1 }),
    );
    object.insert(
        "protected_kinds".to_string(),
        json!({ "type": "array", "items": { "type": "string", "enum": ["working", "episodic", "semantic", "procedural"] } }),
    );
    json!({
        "name": tool_name::MEMORY_POLICY,
        "description": "Get, list, set or delete autonomy policies, read or set scoring weights, and get, list, set or delete memory limits. All actions are administrative.",
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": ["action"]
        }
    })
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

fn optional_i64(args: &Value, key: &str) -> ArgumentResult<Option<i64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be an integer")),
        Some(_) => Err(format!("`{key}` must be an integer")),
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

/// Parse a string array into typed values, reporting the offending element.
fn optional_parsed_array<T>(args: &Value, key: &str) -> ArgumentResult<Option<Vec<T>>>
where
    T: std::str::FromStr<Err = KhemnoraError>,
{
    optional_string_array(args, key)?
        .map(|values| {
            values
                .iter()
                .map(|value| value.parse::<T>().map_err(tool_error))
                .collect()
        })
        .transpose()
}

/// Policy scope from `scope_kind` / `scope_id`. Global ignores the id.
fn policy_scope(args: &Value) -> ArgumentResult<PolicyScope> {
    let kind = match optional_str(args, "scope_kind")? {
        Some(value) => value.parse::<PolicyScopeKind>().map_err(tool_error)?,
        None => PolicyScopeKind::Global,
    };
    let id = optional_str(args, "scope_id")?.unwrap_or_default();
    match kind {
        PolicyScopeKind::Global => Ok(PolicyScope::global()),
        _ if id.trim().is_empty() => Err(format!(
            "`{}` policy scope requires `scope_id`",
            kind.as_str()
        )),
        _ => Ok(PolicyScope { kind, id }),
    }
}

/// Limit scope from `scope_kind` / `scope_id`, shared with policy scopes.
fn limit_scope(args: &Value) -> ArgumentResult<LimitScope> {
    let kind = match optional_str(args, "scope_kind")? {
        Some(value) => value.parse::<LimitScopeKind>().map_err(tool_error)?,
        None => LimitScopeKind::Global,
    };
    let id = optional_str(args, "scope_id")?.unwrap_or_default();
    match kind {
        LimitScopeKind::Global => Ok(LimitScope::global()),
        _ if id.trim().is_empty() => Err(format!(
            "`{}` limit scope requires `scope_id`",
            kind.as_str()
        )),
        _ => Ok(LimitScope { kind, id }),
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

    #[test]
    fn broken_pipe_ends_the_serve_loop_cleanly() {
        struct BrokenPipeWriter;
        impl std::io::Write for BrokenPipeWriter {
            fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "client closed",
                ))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let mut store = Store::open_in_memory().expect("store");
        store.migrate().expect("migrate");
        let input =
            std::io::Cursor::new(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n".to_vec());
        let outcome = serve_server(McpServer::new(store), input, BrokenPipeWriter);
        assert!(outcome.is_ok(), "broken pipe must be a clean shutdown");
    }

    #[test]
    fn operational_tools_are_capability_mapped() {
        for (name, capability) in [
            (tool_name::MEMORY_CONTEXT_PACKAGE, Capability::Search),
            (tool_name::MEMORY_DECISION, Capability::Read),
            (tool_name::MEMORY_FEEDBACK, Capability::Update),
            (tool_name::MEMORY_MAINTENANCE, Capability::Admin),
            (tool_name::KNOWLEDGE_SEARCH, Capability::Search),
            (tool_name::BRAIN_RETRIEVE, Capability::Search),
            (tool_name::KNOWLEDGE_READ, Capability::Read),
        ] {
            assert_eq!(required_capability(name), Some(capability), "{name}");
        }
        assert!(tools_without_capability().is_empty());
    }

    #[test]
    fn limit_scope_defaults_to_global_and_requires_ids() {
        assert_eq!(limit_scope(&json!({})).unwrap(), LimitScope::global());
        let error = limit_scope(&json!({ "scope_kind": "agent" })).unwrap_err();
        assert!(error.contains("scope_id"), "{error}");
        assert_eq!(
            limit_scope(&json!({ "scope_kind": "project", "scope_id": "p1" })).unwrap(),
            LimitScope::project("p1")
        );
    }
}

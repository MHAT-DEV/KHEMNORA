//! Autonomy policy: what a cognitive agent may do without review.
//!
//! Policies are scoped and resolved most-specific-first: memory, project,
//! agent, global. The default is [`AutonomyLevel::Assisted`]: prepare changes,
//! do not apply them. Destructive, protected, sensitive or oversized changes
//! always escalate to explicit review.

use std::str::FromStr;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

use super::{unit, MemoryLayer};

/// How much an agent may do on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutonomyLevel {
    /// Analyze and recommend; never persist a memory change.
    Observe,
    /// Prepare proposals for approval.
    Assisted,
    /// Apply permitted reversible operations automatically.
    Autonomous,
    /// Autonomous only within the configured kinds, operations and limits.
    Restricted,
}

impl AutonomyLevel {
    pub const ALL: [AutonomyLevel; 4] = [
        AutonomyLevel::Observe,
        AutonomyLevel::Assisted,
        AutonomyLevel::Autonomous,
        AutonomyLevel::Restricted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AutonomyLevel::Observe => "observe",
            AutonomyLevel::Assisted => "assisted",
            AutonomyLevel::Autonomous => "autonomous",
            AutonomyLevel::Restricted => "restricted",
        }
    }
}

impl std::fmt::Display for AutonomyLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AutonomyLevel {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "observe" => Ok(AutonomyLevel::Observe),
            "assisted" => Ok(AutonomyLevel::Assisted),
            "autonomous" => Ok(AutonomyLevel::Autonomous),
            "restricted" => Ok(AutonomyLevel::Restricted),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown autonomy level `{other}` (expected one of: observe, assisted, autonomous, restricted)"
            ))),
        }
    }
}

/// A memory operation the cognitive engine can propose or perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOperation {
    CreateWorking,
    CreateMemory,
    LinkMemory,
    UpdateMetadata,
    UpdateContent,
    ArchiveMemory,
    SupersedeMemory,
    ConsolidateMemory,
    DeleteMemory,
}

impl MemoryOperation {
    pub const ALL: [MemoryOperation; 9] = [
        MemoryOperation::CreateWorking,
        MemoryOperation::CreateMemory,
        MemoryOperation::LinkMemory,
        MemoryOperation::UpdateMetadata,
        MemoryOperation::UpdateContent,
        MemoryOperation::ArchiveMemory,
        MemoryOperation::SupersedeMemory,
        MemoryOperation::ConsolidateMemory,
        MemoryOperation::DeleteMemory,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MemoryOperation::CreateWorking => "create_working",
            MemoryOperation::CreateMemory => "create_memory",
            MemoryOperation::LinkMemory => "link_memory",
            MemoryOperation::UpdateMetadata => "update_metadata",
            MemoryOperation::UpdateContent => "update_content",
            MemoryOperation::ArchiveMemory => "archive_memory",
            MemoryOperation::SupersedeMemory => "supersede_memory",
            MemoryOperation::ConsolidateMemory => "consolidate_memory",
            MemoryOperation::DeleteMemory => "delete_memory",
        }
    }

    /// Operations that can be reversed without losing an earlier value.
    pub fn is_reversible(self) -> bool {
        !matches!(
            self,
            MemoryOperation::DeleteMemory | MemoryOperation::SupersedeMemory
        )
    }

    /// Permanent destruction. Always needs explicit authorization.
    pub fn is_destructive(self) -> bool {
        matches!(self, MemoryOperation::DeleteMemory)
    }
}

impl std::fmt::Display for MemoryOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for MemoryOperation {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "create_working" => Ok(MemoryOperation::CreateWorking),
            "create_memory" | "encode" => Ok(MemoryOperation::CreateMemory),
            "link_memory" | "associate" => Ok(MemoryOperation::LinkMemory),
            "update_metadata" => Ok(MemoryOperation::UpdateMetadata),
            "update_content" | "update" => Ok(MemoryOperation::UpdateContent),
            "archive_memory" | "archive" => Ok(MemoryOperation::ArchiveMemory),
            "supersede_memory" | "supersede" => Ok(MemoryOperation::SupersedeMemory),
            "consolidate_memory" | "consolidate" => Ok(MemoryOperation::ConsolidateMemory),
            "delete_memory" | "delete" => Ok(MemoryOperation::DeleteMemory),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown memory operation `{other}`"
            ))),
        }
    }
}

/// What a policy scope applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyScopeKind {
    Global,
    Agent,
    Project,
    Memory,
}

impl PolicyScopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PolicyScopeKind::Global => "global",
            PolicyScopeKind::Agent => "agent",
            PolicyScopeKind::Project => "project",
            PolicyScopeKind::Memory => "memory",
        }
    }
}

impl FromStr for PolicyScopeKind {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "global" => Ok(PolicyScopeKind::Global),
            "agent" => Ok(PolicyScopeKind::Agent),
            "project" => Ok(PolicyScopeKind::Project),
            "memory" => Ok(PolicyScopeKind::Memory),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown policy scope `{other}` (expected one of: global, agent, project, memory)"
            ))),
        }
    }
}

/// One policy scope. `id` is empty only for the global scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyScope {
    pub kind: PolicyScopeKind,
    pub id: String,
}

impl PolicyScope {
    pub fn global() -> Self {
        Self {
            kind: PolicyScopeKind::Global,
            id: String::new(),
        }
    }

    pub fn agent(id: impl Into<String>) -> Self {
        Self {
            kind: PolicyScopeKind::Agent,
            id: id.into(),
        }
    }

    pub fn project(id: impl Into<String>) -> Self {
        Self {
            kind: PolicyScopeKind::Project,
            id: id.into(),
        }
    }

    pub fn memory(id: impl Into<String>) -> Self {
        Self {
            kind: PolicyScopeKind::Memory,
            id: id.into(),
        }
    }

    fn validate(&self) -> Result<()> {
        match self.kind {
            PolicyScopeKind::Global if !self.id.is_empty() => Err(KhemnoraError::Invalid(
                "global policy scope has no id".to_string(),
            )),
            PolicyScopeKind::Global => Ok(()),
            _ if self.id.trim().is_empty() => Err(KhemnoraError::Invalid(format!(
                "{} policy scope requires an id",
                self.kind.as_str()
            ))),
            _ => Ok(()),
        }
    }
}

/// Stored autonomy policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutonomyPolicy {
    pub id: String,
    pub scope: PolicyScope,
    pub autonomy: AutonomyLevel,
    /// Empty means every layer is allowed (subject to the other checks).
    pub allowed_kinds: Vec<MemoryLayer>,
    /// Empty means every operation is allowed (subject to the other checks).
    pub allowed_operations: Vec<MemoryOperation>,
    /// Operations that always need review, whatever the level.
    pub require_approval: Vec<MemoryOperation>,
    /// Autonomous changes above this importance are escalated.
    pub max_auto_importance: Option<f64>,
    /// Whether sensitive content may be changed autonomously.
    pub allow_sensitive: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Input for creating or replacing a policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutonomyPolicyInput {
    pub scope: PolicyScope,
    pub autonomy: AutonomyLevel,
    pub allowed_kinds: Vec<MemoryLayer>,
    pub allowed_operations: Vec<MemoryOperation>,
    pub require_approval: Vec<MemoryOperation>,
    pub max_auto_importance: Option<f64>,
    pub allow_sensitive: bool,
}

impl AutonomyPolicyInput {
    pub fn new(scope: PolicyScope, autonomy: AutonomyLevel) -> Self {
        Self {
            scope,
            autonomy,
            allowed_kinds: Vec::new(),
            allowed_operations: Vec::new(),
            require_approval: Vec::new(),
            max_auto_importance: None,
            allow_sensitive: false,
        }
    }

    pub fn allowing(mut self, operations: Vec<MemoryOperation>) -> Self {
        self.allowed_operations = operations;
        self
    }

    pub fn requiring_approval(mut self, operations: Vec<MemoryOperation>) -> Self {
        self.require_approval = operations;
        self
    }

    pub fn for_kinds(mut self, kinds: Vec<MemoryLayer>) -> Self {
        self.allowed_kinds = kinds;
        self
    }

    pub fn with_max_importance(mut self, importance: f64) -> Self {
        self.max_auto_importance = Some(unit(importance));
        self
    }

    pub fn validate(&self) -> Result<()> {
        self.scope.validate()?;
        if let Some(max) = self.max_auto_importance {
            if !max.is_finite() || !(0.0..=1.0).contains(&max) {
                return Err(KhemnoraError::Invalid(
                    "max_auto_importance must be between 0 and 1".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// What a decision permits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyAction {
    /// Do not persist a change; return the recommendation.
    ObserveOnly,
    /// Apply the operation now.
    Execute,
    /// Store a proposal and wait for review.
    RequireApproval,
    /// Refuse even as a proposal.
    Deny,
}

impl PolicyAction {
    pub fn as_str(self) -> &'static str {
        match self {
            PolicyAction::ObserveOnly => "observe_only",
            PolicyAction::Execute => "execute",
            PolicyAction::RequireApproval => "require_approval",
            PolicyAction::Deny => "deny",
        }
    }
}

/// Explainable outcome of applying a policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyDecision {
    pub action: PolicyAction,
    pub operation: MemoryOperation,
    pub autonomy: AutonomyLevel,
    pub policy_id: String,
    pub reasons: Vec<String>,
}

/// In-memory fallback used when no policy row exists.
pub fn default_cognitive_policy() -> AutonomyPolicy {
    let now = now_rfc3339();
    AutonomyPolicy {
        id: "policy-builtin-default".to_string(),
        scope: PolicyScope::global(),
        autonomy: AutonomyLevel::Assisted,
        allowed_kinds: Vec::new(),
        allowed_operations: Vec::new(),
        require_approval: Vec::new(),
        max_auto_importance: None,
        allow_sensitive: false,
        created_at: now.clone(),
        updated_at: now,
    }
}

fn parse_layers(json: &str) -> Result<Vec<MemoryLayer>> {
    let raw: Vec<String> = serde_json::from_str(json)?;
    let mut out = Vec::new();
    for item in raw {
        out.push(item.parse()?);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn parse_operations(json: &str) -> Result<Vec<MemoryOperation>> {
    let raw: Vec<String> = serde_json::from_str(json)?;
    let mut out = Vec::new();
    for item in raw {
        out.push(item.parse()?);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

const POLICY_COLUMNS: &str = "id, scope_kind, scope_id, autonomy, allowed_kinds_json, \
     allowed_operations_json, require_approval_json, max_auto_importance, allow_sensitive, \
     created_at, updated_at";

fn policy_from_row(row: &Row<'_>) -> rusqlite::Result<AutonomyPolicy> {
    let scope_kind: String = row.get(1)?;
    let autonomy: String = row.get(3)?;
    let kinds_json: String = row.get(4)?;
    let operations_json: String = row.get(5)?;
    let approval_json: String = row.get(6)?;
    let conversion = |column: usize, error: KhemnoraError| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    Ok(AutonomyPolicy {
        id: row.get(0)?,
        scope: PolicyScope {
            kind: PolicyScopeKind::from_str(&scope_kind).map_err(|e| conversion(1, e))?,
            id: row.get(2)?,
        },
        autonomy: AutonomyLevel::from_str(&autonomy).map_err(|e| conversion(3, e))?,
        allowed_kinds: parse_layers(&kinds_json).map_err(|e| conversion(4, e))?,
        allowed_operations: parse_operations(&operations_json).map_err(|e| conversion(5, e))?,
        require_approval: parse_operations(&approval_json).map_err(|e| conversion(6, e))?,
        max_auto_importance: row.get(7)?,
        allow_sensitive: row.get::<_, i64>(8)? != 0,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

/// Decide what may happen to one memory operation.
///
/// The order is deliberate: observe-only first, then hard protections, then
/// the autonomy level and its allow lists. A more permissive level never
/// overrides a hard protection.
pub fn decide_policy(
    policy: &AutonomyPolicy,
    operation: MemoryOperation,
    layer: MemoryLayer,
    importance: f64,
    protected: bool,
    sensitive: bool,
) -> PolicyDecision {
    let mut reasons = Vec::new();
    let importance = unit(importance);
    let mut action = match policy.autonomy {
        AutonomyLevel::Observe => {
            reasons.push("policy is observe-only: recommend, do not persist".to_string());
            PolicyAction::ObserveOnly
        }
        AutonomyLevel::Assisted => {
            reasons.push("policy is assisted: changes are prepared for approval".to_string());
            PolicyAction::RequireApproval
        }
        AutonomyLevel::Autonomous | AutonomyLevel::Restricted => {
            let mut allowed = true;
            if operation.is_destructive() {
                reasons.push(format!(
                    "{operation} is destructive and needs authorization"
                ));
                allowed = false;
            }
            if !policy.allowed_kinds.is_empty() && !policy.allowed_kinds.contains(&layer) {
                reasons.push(format!("layer {layer} is outside the policy allow list"));
                allowed = false;
            }
            if !policy.allowed_operations.is_empty()
                && !policy.allowed_operations.contains(&operation)
            {
                reasons.push(format!("{operation} is outside the policy allow list"));
                allowed = false;
            }
            if policy.require_approval.contains(&operation) {
                reasons.push(format!("{operation} always requires approval"));
                allowed = false;
            }
            if let Some(max) = policy.max_auto_importance {
                if importance > max {
                    reasons.push(format!(
                        "importance {importance:.2} exceeds autonomous maximum {max:.2}"
                    ));
                    allowed = false;
                }
            }
            if allowed {
                reasons.push(format!("{operation} is permitted autonomously"));
                PolicyAction::Execute
            } else {
                PolicyAction::RequireApproval
            }
        }
    };

    if protected && action == PolicyAction::Execute {
        reasons.push("memory is user-protected".to_string());
        action = PolicyAction::RequireApproval;
    }
    if sensitive && !policy.allow_sensitive && action == PolicyAction::Execute {
        reasons.push("sensitive content needs explicit authorization".to_string());
        action = PolicyAction::RequireApproval;
    }
    if !operation.is_reversible() && action == PolicyAction::Execute {
        reasons.push(format!("{operation} is not reversible"));
        action = PolicyAction::RequireApproval;
    }

    PolicyDecision {
        action,
        operation,
        autonomy: policy.autonomy,
        policy_id: policy.id.clone(),
        reasons,
    }
}

impl Store {
    /// Create or replace the policy for one scope.
    pub fn set_autonomy_policy(&mut self, input: &AutonomyPolicyInput) -> Result<AutonomyPolicy> {
        input.validate()?;
        if matches!(input.scope.kind, PolicyScopeKind::Memory)
            && self.get_memory(&input.scope.id)?.is_none()
        {
            return Err(KhemnoraError::NotFound(format!(
                "memory {}",
                input.scope.id
            )));
        }
        let now = now_rfc3339();
        let kinds = serde_json::to_string(
            &input
                .allowed_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>(),
        )?;
        let operations = serde_json::to_string(
            &input
                .allowed_operations
                .iter()
                .map(|operation| operation.as_str())
                .collect::<Vec<_>>(),
        )?;
        let approval = serde_json::to_string(
            &input
                .require_approval
                .iter()
                .map(|operation| operation.as_str())
                .collect::<Vec<_>>(),
        )?;
        let id = Uuid::new_v4().to_string();
        self.conn.execute(
            "INSERT INTO autonomy_policies (id, scope_kind, scope_id, autonomy, \
             allowed_kinds_json, allowed_operations_json, require_approval_json, \
             max_auto_importance, allow_sensitive, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10) \
             ON CONFLICT(scope_kind, scope_id) DO UPDATE SET \
               autonomy = excluded.autonomy, \
               allowed_kinds_json = excluded.allowed_kinds_json, \
               allowed_operations_json = excluded.allowed_operations_json, \
               require_approval_json = excluded.require_approval_json, \
               max_auto_importance = excluded.max_auto_importance, \
               allow_sensitive = excluded.allow_sensitive, \
               updated_at = excluded.updated_at",
            params![
                id,
                input.scope.kind.as_str(),
                input.scope.id,
                input.autonomy.as_str(),
                kinds,
                operations,
                approval,
                input.max_auto_importance,
                if input.allow_sensitive { 1i64 } else { 0i64 },
                now
            ],
        )?;
        self.get_autonomy_policy(&input.scope)?
            .ok_or_else(|| KhemnoraError::NotFound("policy after upsert".to_string()))
    }

    pub fn get_autonomy_policy(&self, scope: &PolicyScope) -> Result<Option<AutonomyPolicy>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {POLICY_COLUMNS} FROM autonomy_policies \
                     WHERE scope_kind = ?1 AND scope_id = ?2"
                ),
                params![scope.kind.as_str(), scope.id],
                policy_from_row,
            )
            .optional()?)
    }

    pub fn list_autonomy_policies(&self, limit: usize) -> Result<Vec<AutonomyPolicy>> {
        let limit = limit.min(super::MAX_COGNITIVE_PAGE) as i64;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {POLICY_COLUMNS} FROM autonomy_policies \
             ORDER BY scope_kind, scope_id LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit], policy_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_autonomy_policy(&mut self, scope: &PolicyScope) -> Result<bool> {
        scope.validate()?;
        Ok(self.conn.execute(
            "DELETE FROM autonomy_policies WHERE scope_kind = ?1 AND scope_id = ?2",
            params![scope.kind.as_str(), scope.id],
        )? > 0)
    }

    /// Resolve the most specific policy for this context.
    ///
    /// Missing scopes are represented by `None` and simply do not match. If no
    /// row exists at all, the built-in Assisted policy is returned.
    pub fn resolve_autonomy_policy(
        &self,
        agent_id: Option<&str>,
        project_id: Option<&str>,
        memory_id: Option<&str>,
    ) -> Result<AutonomyPolicy> {
        let agent = agent_id.unwrap_or("");
        let project = project_id.unwrap_or("");
        let memory = memory_id.unwrap_or("");
        let found = self
            .conn
            .query_row(
                &format!(
                    "SELECT {POLICY_COLUMNS} FROM autonomy_policies \
                     WHERE (scope_kind = 'memory' AND scope_id = ?1 AND ?1 <> '') \
                        OR (scope_kind = 'project' AND scope_id = ?2 AND ?2 <> '') \
                        OR (scope_kind = 'agent' AND scope_id = ?3 AND ?3 <> '') \
                        OR (scope_kind = 'global' AND scope_id = '') \
                     ORDER BY CASE scope_kind \
                       WHEN 'memory' THEN 0 WHEN 'project' THEN 1 \
                       WHEN 'agent' THEN 2 ELSE 3 END \
                     LIMIT 1"
                ),
                params![memory, project, agent],
                policy_from_row,
            )
            .optional()?;
        Ok(found.unwrap_or_else(default_cognitive_policy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(autonomy: AutonomyLevel) -> AutonomyPolicy {
        let mut policy = default_cognitive_policy();
        policy.autonomy = autonomy;
        policy
    }

    #[test]
    fn observe_and_assisted_never_execute() {
        for level in [AutonomyLevel::Observe, AutonomyLevel::Assisted] {
            let decision = decide_policy(
                &policy(level),
                MemoryOperation::CreateMemory,
                MemoryLayer::Episodic,
                0.2,
                false,
                false,
            );
            assert_ne!(decision.action, PolicyAction::Execute);
        }
    }

    #[test]
    fn destructive_and_protected_always_escalate() {
        let autonomous = policy(AutonomyLevel::Autonomous);
        let delete = decide_policy(
            &autonomous,
            MemoryOperation::DeleteMemory,
            MemoryLayer::Semantic,
            0.1,
            false,
            false,
        );
        assert_eq!(delete.action, PolicyAction::RequireApproval);
        let protected = decide_policy(
            &autonomous,
            MemoryOperation::CreateMemory,
            MemoryLayer::Semantic,
            0.1,
            true,
            false,
        );
        assert_eq!(protected.action, PolicyAction::RequireApproval);
        let sensitive = decide_policy(
            &autonomous,
            MemoryOperation::CreateMemory,
            MemoryLayer::Semantic,
            0.1,
            false,
            true,
        );
        assert_eq!(sensitive.action, PolicyAction::RequireApproval);
    }

    #[test]
    fn restricted_respects_allow_lists_and_importance() {
        let mut restricted = policy(AutonomyLevel::Restricted);
        restricted.allowed_operations = vec![MemoryOperation::CreateMemory];
        restricted.allowed_kinds = vec![MemoryLayer::Episodic];
        restricted.max_auto_importance = Some(0.5);
        let allowed = decide_policy(
            &restricted,
            MemoryOperation::CreateMemory,
            MemoryLayer::Episodic,
            0.4,
            false,
            false,
        );
        assert_eq!(allowed.action, PolicyAction::Execute);
        let wrong_layer = decide_policy(
            &restricted,
            MemoryOperation::CreateMemory,
            MemoryLayer::Semantic,
            0.4,
            false,
            false,
        );
        assert_eq!(wrong_layer.action, PolicyAction::RequireApproval);
        let too_important = decide_policy(
            &restricted,
            MemoryOperation::CreateMemory,
            MemoryLayer::Episodic,
            0.9,
            false,
            false,
        );
        assert_eq!(too_important.action, PolicyAction::RequireApproval);
    }

    #[test]
    fn policy_rows_round_trip_and_resolve_by_specificity() {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        let global = store.resolve_autonomy_policy(None, None, None).unwrap();
        assert_eq!(global.autonomy, AutonomyLevel::Assisted);

        store
            .set_autonomy_policy(
                &AutonomyPolicyInput::new(PolicyScope::agent("agent-a"), AutonomyLevel::Autonomous)
                    .allowing(vec![MemoryOperation::CreateMemory]),
            )
            .unwrap();
        store
            .set_autonomy_policy(
                &AutonomyPolicyInput::new(
                    PolicyScope::project("project-x"),
                    AutonomyLevel::Restricted,
                )
                .for_kinds(vec![MemoryLayer::Episodic]),
            )
            .unwrap();
        let resolved = store
            .resolve_autonomy_policy(Some("agent-a"), Some("project-x"), None)
            .unwrap();
        assert_eq!(resolved.autonomy, AutonomyLevel::Restricted);
        assert_eq!(resolved.scope.kind, PolicyScopeKind::Project);
        let agent_only = store
            .resolve_autonomy_policy(Some("agent-a"), None, None)
            .unwrap();
        assert_eq!(agent_only.autonomy, AutonomyLevel::Autonomous);
    }
}

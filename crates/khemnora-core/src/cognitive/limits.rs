//! Per-agent and per-project protection limits.
//!
//! Limits are a safety net, not a replacement for autonomy policy. The most
//! specific scope wins (project, then agent, then global). A limit of zero
//! blocks new work of that kind; `None` means unlimited.

use std::str::FromStr;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

use super::MemoryLayer;

/// Scope of a limit row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitScopeKind {
    Global,
    Agent,
    Project,
}

impl LimitScopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LimitScopeKind::Global => "global",
            LimitScopeKind::Agent => "agent",
            LimitScopeKind::Project => "project",
        }
    }
}

impl FromStr for LimitScopeKind {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "global" => Ok(LimitScopeKind::Global),
            "agent" => Ok(LimitScopeKind::Agent),
            "project" => Ok(LimitScopeKind::Project),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown limit scope `{other}` (expected global, agent or project)"
            ))),
        }
    }
}

/// One limit scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitScope {
    pub kind: LimitScopeKind,
    pub id: String,
}

impl LimitScope {
    pub fn global() -> Self {
        Self {
            kind: LimitScopeKind::Global,
            id: String::new(),
        }
    }

    pub fn agent(id: impl Into<String>) -> Self {
        Self {
            kind: LimitScopeKind::Agent,
            id: id.into(),
        }
    }

    pub fn project(id: impl Into<String>) -> Self {
        Self {
            kind: LimitScopeKind::Project,
            id: id.into(),
        }
    }

    fn validate(&self) -> Result<()> {
        match self.kind {
            LimitScopeKind::Global if !self.id.is_empty() => Err(KhemnoraError::Invalid(
                "global limit scope has no id".to_string(),
            )),
            LimitScopeKind::Global => Ok(()),
            _ if self.id.trim().is_empty() => Err(KhemnoraError::Invalid(format!(
                "{} limit scope requires an id",
                self.kind.as_str()
            ))),
            _ => Ok(()),
        }
    }
}

/// Resolved limits for one context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryLimits {
    pub id: String,
    pub scope: LimitScope,
    pub max_creations_per_hour: Option<i64>,
    pub max_proposals_per_hour: Option<i64>,
    pub max_open_working_sessions: Option<i64>,
    pub max_reflection_proposals: Option<i64>,
    pub max_events_per_run: Option<i64>,
    pub max_auto_importance: Option<f64>,
    /// Layers whose existing memories need review before an autonomous change.
    pub protected_kinds: Vec<MemoryLayer>,
    pub created_at: String,
    pub updated_at: String,
}

impl MemoryLimits {
    pub fn event_batch_limit(&self, requested: usize) -> usize {
        match self.max_events_per_run {
            Some(max) => requested.min(max.max(0) as usize),
            None => requested,
        }
    }
}

/// Input for creating or replacing limits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryLimitsInput {
    pub scope: LimitScope,
    pub max_creations_per_hour: Option<i64>,
    pub max_proposals_per_hour: Option<i64>,
    pub max_open_working_sessions: Option<i64>,
    pub max_reflection_proposals: Option<i64>,
    pub max_events_per_run: Option<i64>,
    pub max_auto_importance: Option<f64>,
    pub protected_kinds: Vec<MemoryLayer>,
}

impl MemoryLimitsInput {
    pub fn new(scope: LimitScope) -> Self {
        Self {
            scope,
            max_creations_per_hour: None,
            max_proposals_per_hour: None,
            max_open_working_sessions: None,
            max_reflection_proposals: None,
            max_events_per_run: None,
            max_auto_importance: None,
            protected_kinds: Vec::new(),
        }
    }

    pub fn with_creations(mut self, max: i64) -> Self {
        self.max_creations_per_hour = Some(max);
        self
    }

    pub fn with_proposals(mut self, max: i64) -> Self {
        self.max_proposals_per_hour = Some(max);
        self
    }

    pub fn with_working_sessions(mut self, max: i64) -> Self {
        self.max_open_working_sessions = Some(max);
        self
    }

    pub fn with_reflection_proposals(mut self, max: i64) -> Self {
        self.max_reflection_proposals = Some(max);
        self
    }

    pub fn with_events(mut self, max: i64) -> Self {
        self.max_events_per_run = Some(max);
        self
    }

    pub fn protecting(mut self, layers: Vec<MemoryLayer>) -> Self {
        self.protected_kinds = layers;
        self
    }

    pub fn validate(&self) -> Result<()> {
        self.scope.validate()?;
        for (name, value) in [
            ("max_creations_per_hour", self.max_creations_per_hour),
            ("max_proposals_per_hour", self.max_proposals_per_hour),
            ("max_open_working_sessions", self.max_open_working_sessions),
            ("max_reflection_proposals", self.max_reflection_proposals),
        ] {
            if value.is_some_and(|value| value < 0) {
                return Err(KhemnoraError::Invalid(format!("{name} cannot be negative")));
            }
        }
        if self.max_events_per_run.is_some_and(|value| value <= 0) {
            return Err(KhemnoraError::Invalid(
                "max_events_per_run must be positive".to_string(),
            ));
        }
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

/// Result of checking one limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitDecision {
    pub allowed: bool,
    pub rule: String,
    pub limit: Option<i64>,
    pub used: i64,
    pub scope: LimitScope,
    pub reasons: Vec<String>,
}

impl LimitDecision {
    fn allow(rule: &str, limit: Option<i64>, used: i64, scope: &LimitScope) -> Self {
        Self {
            allowed: true,
            rule: rule.to_string(),
            limit,
            used,
            scope: scope.clone(),
            reasons: vec![match limit {
                Some(limit) => format!("{rule}: {used}/{limit} used"),
                None => format!("{rule}: unlimited ({used} used)"),
            }],
        }
    }

    fn deny(rule: &str, limit: i64, used: i64, scope: &LimitScope) -> Self {
        Self {
            allowed: false,
            rule: rule.to_string(),
            limit: Some(limit),
            used,
            scope: scope.clone(),
            reasons: vec![format!(
                "{rule}: {used}/{limit} used in this window; wait or raise the limit"
            )],
        }
    }
}

fn hour_ago(now: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(now)
        .map(|parsed| {
            (parsed - chrono::Duration::hours(1))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .unwrap_or_else(|_| now.to_string())
}

const LIMIT_COLUMNS: &str = "id, scope_kind, scope_id, max_creations_per_hour, \
     max_proposals_per_hour, max_open_working_sessions, max_reflection_proposals, \
     max_events_per_run, max_auto_importance, protected_kinds_json, created_at, updated_at";

fn limits_from_row(row: &Row<'_>) -> rusqlite::Result<MemoryLimits> {
    let scope_kind: String = row.get(1)?;
    let kinds_json: String = row.get(9)?;
    let conversion = |column: usize, error: KhemnoraError| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    let raw_kinds: Vec<String> = serde_json::from_str(&kinds_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let mut protected_kinds = Vec::new();
    for kind in raw_kinds {
        protected_kinds.push(kind.parse().map_err(|e| conversion(9, e))?);
    }
    protected_kinds.sort();
    protected_kinds.dedup();
    Ok(MemoryLimits {
        id: row.get(0)?,
        scope: LimitScope {
            kind: LimitScopeKind::from_str(&scope_kind).map_err(|e| conversion(1, e))?,
            id: row.get(2)?,
        },
        max_creations_per_hour: row.get(3)?,
        max_proposals_per_hour: row.get(4)?,
        max_open_working_sessions: row.get(5)?,
        max_reflection_proposals: row.get(6)?,
        max_events_per_run: row.get(7)?,
        max_auto_importance: row.get(8)?,
        protected_kinds,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

impl Store {
    /// Create or replace one scope's limits.
    pub fn set_memory_limits(&mut self, input: &MemoryLimitsInput) -> Result<MemoryLimits> {
        self.set_memory_limits_attributed(input, "user")
    }

    /// Create or replace one scope's limits with an explicit audit actor.
    pub fn set_memory_limits_attributed(
        &mut self,
        input: &MemoryLimitsInput,
        actor: &str,
    ) -> Result<MemoryLimits> {
        input.validate()?;
        let now = now_rfc3339();
        let kinds = serde_json::to_string(
            &input
                .protected_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect::<Vec<_>>(),
        )?;
        self.conn.execute(
            "INSERT INTO memory_limits (id, scope_kind, scope_id, max_creations_per_hour, \
             max_proposals_per_hour, max_open_working_sessions, max_reflection_proposals, \
             max_events_per_run, max_auto_importance, protected_kinds_json, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11) \
             ON CONFLICT(scope_kind, scope_id) DO UPDATE SET \
               max_creations_per_hour = excluded.max_creations_per_hour, \
               max_proposals_per_hour = excluded.max_proposals_per_hour, \
               max_open_working_sessions = excluded.max_open_working_sessions, \
               max_reflection_proposals = excluded.max_reflection_proposals, \
               max_events_per_run = excluded.max_events_per_run, \
               max_auto_importance = excluded.max_auto_importance, \
               protected_kinds_json = excluded.protected_kinds_json, \
               updated_at = excluded.updated_at",
            params![
                Uuid::new_v4().to_string(),
                input.scope.kind.as_str(),
                input.scope.id,
                input.max_creations_per_hour,
                input.max_proposals_per_hour,
                input.max_open_working_sessions,
                input.max_reflection_proposals,
                input.max_events_per_run,
                input.max_auto_importance,
                kinds,
                now
            ],
        )?;
        self.append_audit(
            actor,
            "cognitive.limits.update",
            "memory_limits",
            Some(&input.scope.id),
            serde_json::json!({ "scope": input.scope.kind.as_str() }),
        )?;
        self.get_memory_limits(&input.scope)?
            .ok_or_else(|| KhemnoraError::NotFound("limits after upsert".to_string()))
    }

    pub fn get_memory_limits(&self, scope: &LimitScope) -> Result<Option<MemoryLimits>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {LIMIT_COLUMNS} FROM memory_limits \
                     WHERE scope_kind = ?1 AND scope_id = ?2"
                ),
                params![scope.kind.as_str(), scope.id],
                limits_from_row,
            )
            .optional()?)
    }

    pub fn list_memory_limits(&self, limit: usize) -> Result<Vec<MemoryLimits>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {LIMIT_COLUMNS} FROM memory_limits ORDER BY scope_kind, scope_id LIMIT ?1"
        ))?;
        let rows = stmt.query_map(
            [limit.min(super::MAX_COGNITIVE_PAGE) as i64],
            limits_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_memory_limits(&mut self, scope: &LimitScope) -> Result<bool> {
        scope.validate()?;
        Ok(self.conn.execute(
            "DELETE FROM memory_limits WHERE scope_kind = ?1 AND scope_id = ?2",
            params![scope.kind.as_str(), scope.id],
        )? > 0)
    }

    /// Resolve project > agent > global limits, falling back to built-ins.
    pub fn resolve_memory_limits(
        &self,
        agent_id: Option<&str>,
        project_id: Option<&str>,
    ) -> Result<MemoryLimits> {
        let agent = agent_id.unwrap_or("");
        let project = project_id.unwrap_or("");
        let found = self
            .conn
            .query_row(
                &format!(
                    "SELECT {LIMIT_COLUMNS} FROM memory_limits \
                     WHERE (scope_kind = 'project' AND scope_id = ?1 AND ?1 <> '') \
                        OR (scope_kind = 'agent' AND scope_id = ?2 AND ?2 <> '') \
                        OR (scope_kind = 'global' AND scope_id = '') \
                     ORDER BY CASE scope_kind WHEN 'project' THEN 0 \
                       WHEN 'agent' THEN 1 ELSE 2 END LIMIT 1"
                ),
                params![project, agent],
                limits_from_row,
            )
            .optional()?;
        Ok(found.unwrap_or_else(|| {
            let now = now_rfc3339();
            MemoryLimits {
                id: "limits-builtin-default".to_string(),
                scope: LimitScope::global(),
                max_creations_per_hour: Some(120),
                max_proposals_per_hour: Some(240),
                max_open_working_sessions: Some(8),
                max_reflection_proposals: Some(20),
                max_events_per_run: Some(100),
                max_auto_importance: None,
                protected_kinds: vec![MemoryLayer::Semantic],
                created_at: now.clone(),
                updated_at: now,
            }
        }))
    }

    /// Check how many memories this agent may still create this hour.
    pub fn evaluate_creation_limit(
        &self,
        agent_id: &str,
        project_id: Option<&str>,
    ) -> Result<LimitDecision> {
        let limits = self.resolve_memory_limits(Some(agent_id), project_id)?;
        let now = now_rfc3339();
        let used: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_decisions \
             WHERE agent_id = ?1 AND decision IN ('remember', 'associate', 'conflict') \
               AND memory_id IS NOT NULL AND created_at >= ?2",
            params![agent_id, hour_ago(&now)],
            |row| row.get(0),
        )?;
        Ok(match limits.max_creations_per_hour {
            Some(limit) if used >= limit => {
                LimitDecision::deny("max_creations_per_hour", limit, used, &limits.scope)
            }
            Some(limit) => {
                LimitDecision::allow("max_creations_per_hour", Some(limit), used, &limits.scope)
            }
            None => LimitDecision::allow("max_creations_per_hour", None, used, &limits.scope),
        })
    }

    /// Check how many proposals this actor may still create this hour.
    pub fn evaluate_proposal_limit(
        &self,
        actor: &str,
        agent_id: &str,
        project_id: Option<&str>,
    ) -> Result<LimitDecision> {
        let limits = self.resolve_memory_limits(Some(agent_id), project_id)?;
        let now = now_rfc3339();
        let cutoff = hour_ago(&now);
        let proposals: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM memory_proposals WHERE requested_by = ?1 AND created_at >= ?2",
            params![actor, cutoff],
            |row| row.get(0),
        )?;
        let consolidation: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM consolidation_proposals \
             WHERE requested_by = ?1 AND created_at >= ?2",
            params![actor, cutoff],
            |row| row.get(0),
        )?;
        let used = proposals + consolidation;
        Ok(match limits.max_proposals_per_hour {
            Some(limit) if used >= limit => {
                LimitDecision::deny("max_proposals_per_hour", limit, used, &limits.scope)
            }
            Some(limit) => {
                LimitDecision::allow("max_proposals_per_hour", Some(limit), used, &limits.scope)
            }
            None => LimitDecision::allow("max_proposals_per_hour", None, used, &limits.scope),
        })
    }

    /// Check that an agent may open another working session.
    pub fn evaluate_working_session_limit(
        &self,
        agent_id: &str,
        project_id: Option<&str>,
    ) -> Result<LimitDecision> {
        let limits = self.resolve_memory_limits(Some(agent_id), project_id)?;
        let used: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM working_sessions WHERE agent_id = ?1 AND status = 'active'",
            [agent_id],
            |row| row.get(0),
        )?;
        Ok(match limits.max_open_working_sessions {
            Some(limit) if used >= limit => {
                LimitDecision::deny("max_open_working_sessions", limit, used, &limits.scope)
            }
            Some(limit) => LimitDecision::allow(
                "max_open_working_sessions",
                Some(limit),
                used,
                &limits.scope,
            ),
            None => LimitDecision::allow("max_open_working_sessions", None, used, &limits.scope),
        })
    }

    /// Check one reflection run's proposal count against its scope limit.
    pub fn evaluate_reflection_limit(
        &self,
        agent_id: &str,
        project_id: Option<&str>,
        proposed: i64,
    ) -> Result<LimitDecision> {
        let limits = self.resolve_memory_limits(Some(agent_id), project_id)?;
        Ok(match limits.max_reflection_proposals {
            Some(limit) if proposed >= limit => {
                LimitDecision::deny("max_reflection_proposals", limit, proposed, &limits.scope)
            }
            Some(limit) => LimitDecision::allow(
                "max_reflection_proposals",
                Some(limit),
                proposed,
                &limits.scope,
            ),
            None => LimitDecision::allow("max_reflection_proposals", None, proposed, &limits.scope),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn project_limits_override_agent_and_global() {
        let mut store = store();
        let global = store.resolve_memory_limits(None, None).unwrap();
        assert_eq!(global.max_creations_per_hour, Some(120));

        store
            .set_memory_limits(
                &MemoryLimitsInput::new(LimitScope::agent("agent-a")).with_creations(10),
            )
            .unwrap();
        store
            .set_memory_limits(
                &MemoryLimitsInput::new(LimitScope::project("project-x")).with_creations(2),
            )
            .unwrap();
        let resolved = store
            .resolve_memory_limits(Some("agent-a"), Some("project-x"))
            .unwrap();
        assert_eq!(resolved.max_creations_per_hour, Some(2));
        let agent_only = store.resolve_memory_limits(Some("agent-a"), None).unwrap();
        assert_eq!(agent_only.max_creations_per_hour, Some(10));
    }

    #[test]
    fn creation_limit_uses_recorded_decisions() {
        let mut store = store();
        store
            .set_memory_limits(
                &MemoryLimitsInput::new(LimitScope::agent("agent-a")).with_creations(1),
            )
            .unwrap();
        let memory = store
            .create_memory(
                &crate::models::NewMemory::new(crate::models::MemoryKind::Semantic, "a fact"),
                "agent:test",
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO memory_decisions \
                 (id, agent_id, content, content_key, decision, memory_id, rationale, created_at) \
                 VALUES ('d1', 'agent-a', 'a fact', 'a fact', 'remember', ?1, 'test', ?2)",
                params![memory.id, now_rfc3339()],
            )
            .unwrap();
        let decision = store.evaluate_creation_limit("agent-a", None).unwrap();
        assert!(!decision.allowed);
        assert_eq!(decision.used, 1);
    }
}

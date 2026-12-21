//! Working memory: bounded, expiring context for an active agent task.

use std::str::FromStr;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::db::{audit, Store};
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;
use crate::tokens::Tokenizer;

use super::{
    content_key, normalize_content, unit, DEFAULT_WORKING_TTL_MINUTES, MAX_WORKING_CONTEXT_ITEMS,
    MAX_WORKING_ITEMS,
};

/// Lifecycle of a working session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingSessionStatus {
    Active,
    Closed,
    Expired,
}

impl WorkingSessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkingSessionStatus::Active => "active",
            WorkingSessionStatus::Closed => "closed",
            WorkingSessionStatus::Expired => "expired",
        }
    }
}

impl FromStr for WorkingSessionStatus {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "active" => Ok(WorkingSessionStatus::Active),
            "closed" => Ok(WorkingSessionStatus::Closed),
            "expired" => Ok(WorkingSessionStatus::Expired),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown working-session status `{other}`"
            ))),
        }
    }
}

/// One bounded working-memory session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkingSession {
    pub id: String,
    pub agent_id: String,
    pub project_id: Option<String>,
    pub goal: Option<String>,
    pub status: WorkingSessionStatus,
    pub metadata: Value,
    pub created_at: String,
    pub updated_at: String,
    pub expires_at: Option<String>,
}

/// Input for opening a working session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewWorkingSession {
    pub agent_id: String,
    pub project_id: Option<String>,
    pub goal: Option<String>,
    pub ttl_minutes: Option<i64>,
    pub metadata: Value,
}

impl NewWorkingSession {
    pub fn new(agent_id: impl Into<String>) -> Self {
        Self {
            agent_id: agent_id.into(),
            project_id: None,
            goal: None,
            ttl_minutes: None,
            metadata: Value::Object(Default::default()),
        }
    }

    pub fn with_goal(mut self, goal: impl Into<String>) -> Self {
        self.goal = Some(goal.into());
        self
    }

    pub fn with_project(mut self, project: impl Into<String>) -> Self {
        self.project_id = Some(project.into());
        self
    }

    pub fn with_ttl_minutes(mut self, minutes: i64) -> Self {
        self.ttl_minutes = Some(minutes);
        self
    }
}

/// Role of one working-memory item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingItemRole {
    Goal,
    Task,
    Observation,
    Hypothesis,
    Retrieved,
    Decision,
    Question,
    Note,
}

impl WorkingItemRole {
    pub const ALL: [WorkingItemRole; 8] = [
        WorkingItemRole::Goal,
        WorkingItemRole::Task,
        WorkingItemRole::Observation,
        WorkingItemRole::Hypothesis,
        WorkingItemRole::Retrieved,
        WorkingItemRole::Decision,
        WorkingItemRole::Question,
        WorkingItemRole::Note,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WorkingItemRole::Goal => "goal",
            WorkingItemRole::Task => "task",
            WorkingItemRole::Observation => "observation",
            WorkingItemRole::Hypothesis => "hypothesis",
            WorkingItemRole::Retrieved => "retrieved",
            WorkingItemRole::Decision => "decision",
            WorkingItemRole::Question => "question",
            WorkingItemRole::Note => "note",
        }
    }

    /// Context priority; lower sorts earlier when everything else ties.
    pub fn priority(self) -> u8 {
        match self {
            WorkingItemRole::Goal => 0,
            WorkingItemRole::Decision => 1,
            WorkingItemRole::Question => 2,
            WorkingItemRole::Task => 3,
            WorkingItemRole::Retrieved => 4,
            WorkingItemRole::Hypothesis => 5,
            WorkingItemRole::Observation => 6,
            WorkingItemRole::Note => 7,
        }
    }
}

impl std::fmt::Display for WorkingItemRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for WorkingItemRole {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "goal" => Ok(WorkingItemRole::Goal),
            "task" => Ok(WorkingItemRole::Task),
            "observation" => Ok(WorkingItemRole::Observation),
            "hypothesis" => Ok(WorkingItemRole::Hypothesis),
            "retrieved" => Ok(WorkingItemRole::Retrieved),
            "decision" => Ok(WorkingItemRole::Decision),
            "question" => Ok(WorkingItemRole::Question),
            "note" => Ok(WorkingItemRole::Note),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown working item role `{other}` (expected one of: goal, task, observation, hypothesis, retrieved, decision, question, note)"
            ))),
        }
    }
}

/// One item in a working session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkingItem {
    pub id: String,
    pub session_id: String,
    pub role: WorkingItemRole,
    pub memory_id: Option<String>,
    pub content: String,
    pub content_key: String,
    pub importance: f64,
    pub pinned: bool,
    pub metadata: Value,
    pub created_at: String,
    pub updated_at: String,
    pub expires_at: Option<String>,
}

/// Input for adding (or refreshing) a working item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewWorkingItem {
    pub role: WorkingItemRole,
    pub memory_id: Option<String>,
    pub content: String,
    pub importance: f64,
    pub pinned: bool,
    pub metadata: Value,
    pub expires_at: Option<String>,
}

impl NewWorkingItem {
    pub fn new(role: WorkingItemRole, content: impl Into<String>) -> Self {
        Self {
            role,
            memory_id: None,
            content: content.into(),
            importance: 0.5,
            pinned: false,
            metadata: Value::Object(Default::default()),
            expires_at: None,
        }
    }

    pub fn with_memory(mut self, memory_id: impl Into<String>) -> Self {
        self.memory_id = Some(memory_id.into());
        self
    }

    pub fn with_importance(mut self, importance: f64) -> Self {
        self.importance = importance;
        self
    }

    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn expiring_at(mut self, expires_at: impl Into<String>) -> Self {
        self.expires_at = Some(expires_at.into());
        self
    }
}

/// One rendered item of an assembled working context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkingContextItem {
    pub role: WorkingItemRole,
    pub content: String,
    pub memory_id: Option<String>,
    pub importance: f64,
    pub pinned: bool,
    pub tokens: usize,
    /// Ranking score before truncation.
    pub score: f64,
    pub truncated: bool,
}

/// Budgeted working-memory context for an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkingContext {
    pub session: WorkingSession,
    pub items: Vec<WorkingContextItem>,
    pub token_budget: usize,
    pub tokens_used: usize,
    pub tokenizer: String,
    pub exact_tokens: bool,
    /// Ranked items that did not fit the budget or the item cap.
    pub omitted: usize,
    /// Expired items ignored while assembling.
    pub expired: usize,
}

impl WorkingContext {
    /// Deterministic Markdown rendering, in rank order.
    pub fn render(&self) -> String {
        let mut out = format!("# Working memory: {}\n", self.session.id);
        if let Some(goal) = &self.session.goal {
            out.push_str(&format!("goal: {goal}\n"));
        }
        for item in &self.items {
            let pin = if item.pinned { "!" } else { "" };
            out.push_str(&format!(
                "## {}{pin}: {:.3}\n{}\n",
                item.role, item.score, item.content
            ));
        }
        out
    }
}

// ------------------------------------------------------------------ reads

fn session_from_row(row: &Row<'_>) -> rusqlite::Result<WorkingSession> {
    let status: String = row.get(4)?;
    let metadata_json: String = row.get(5)?;
    let status = WorkingSessionStatus::from_str(&status).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let metadata = serde_json::from_str(&metadata_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(WorkingSession {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        project_id: row.get(2)?,
        goal: row.get(3)?,
        status,
        metadata,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        expires_at: row.get(8)?,
    })
}

const SESSION_COLUMNS: &str =
    "id, agent_id, project_id, goal, status, metadata_json, created_at, updated_at, expires_at";

fn item_from_row(row: &Row<'_>) -> rusqlite::Result<WorkingItem> {
    let role: String = row.get(2)?;
    let metadata_json: String = row.get(8)?;
    let role = WorkingItemRole::from_str(&role).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let metadata = serde_json::from_str(&metadata_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(WorkingItem {
        id: row.get(0)?,
        session_id: row.get(1)?,
        role,
        memory_id: row.get(3)?,
        content: row.get(4)?,
        content_key: row.get(5)?,
        importance: row.get(6)?,
        pinned: row.get::<_, i64>(7)? != 0,
        metadata,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        expires_at: row.get(11)?,
    })
}

const ITEM_COLUMNS: &str = "id, session_id, role, memory_id, content, content_key, importance, \
     pinned, metadata_json, created_at, updated_at, expires_at";

impl Store {
    /// Open a working session with a bounded lifetime.
    pub fn create_working_session(&mut self, new: &NewWorkingSession) -> Result<WorkingSession> {
        if new.agent_id.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "working session requires an agent id".to_string(),
            ));
        }
        let ttl = new.ttl_minutes.unwrap_or(DEFAULT_WORKING_TTL_MINUTES);
        if ttl <= 0 {
            return Err(KhemnoraError::Invalid(
                "working session ttl must be positive".to_string(),
            ));
        }
        let now = now_rfc3339();
        let expires_at = chrono::DateTime::parse_from_rfc3339(&now)
            .map(|instant| {
                (instant + chrono::Duration::minutes(ttl))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            })
            .ok();
        let id = Uuid::new_v4().to_string();
        let metadata = serde_json::to_string(&new.metadata)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO working_sessions (id, agent_id, project_id, goal, status, metadata_json, \
             created_at, updated_at, expires_at) VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?6, ?7)",
            params![
                id,
                new.agent_id,
                new.project_id,
                new.goal,
                metadata,
                now,
                expires_at
            ],
        )?;
        audit(
            &tx,
            &format!("agent:{}", new.agent_id),
            "working.session.create",
            "working_session",
            Some(&id),
            serde_json::json!({ "project": new.project_id, "ttl_minutes": ttl }),
        )?;
        tx.commit()?;
        self.get_working_session(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("working session {id} after insert")))
    }

    pub fn get_working_session(&self, id: &str) -> Result<Option<WorkingSession>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SESSION_COLUMNS} FROM working_sessions WHERE id = ?1"),
                [id],
                session_from_row,
            )
            .optional()?)
    }

    /// Sessions newest first, optionally filtered by status.
    pub fn list_working_sessions(
        &self,
        status: Option<WorkingSessionStatus>,
        limit: usize,
    ) -> Result<Vec<WorkingSession>> {
        let limit = limit.min(super::MAX_COGNITIVE_PAGE) as i64;
        let mut stmt = self.conn.prepare(
            "SELECT id, agent_id, project_id, goal, status, metadata_json, created_at, \
             updated_at, expires_at FROM working_sessions \
             WHERE (?1 IS NULL OR status = ?1) ORDER BY updated_at DESC, id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![status.map(|s| s.as_str()), limit], session_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Mark a session closed. Items stay for inspection; nothing is deleted.
    pub fn close_working_session(&mut self, id: &str) -> Result<WorkingSession> {
        let now = now_rfc3339();
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE working_sessions SET status = 'closed', updated_at = ?1 \
             WHERE id = ?2 AND status <> 'closed'",
            params![now, id],
        )?;
        if changed == 0 {
            let status: Option<String> = tx
                .query_row(
                    "SELECT status FROM working_sessions WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            return match status {
                Some(_) => {
                    tx.commit()?;
                    self.get_working_session(id)?
                        .ok_or_else(|| KhemnoraError::NotFound(format!("working session {id}")))
                }
                None => Err(KhemnoraError::NotFound(format!("working session {id}"))),
            };
        }
        audit(
            &tx,
            "system",
            "working.session.close",
            "working_session",
            Some(id),
            serde_json::json!({}),
        )?;
        tx.commit()?;
        self.get_working_session(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("working session {id}")))
    }

    /// Refresh `updated_at` and return the session.
    pub fn touch_working_session(&mut self, id: &str) -> Result<WorkingSession> {
        let now = now_rfc3339();
        let changed = self.conn.execute(
            "UPDATE working_sessions SET updated_at = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        if changed == 0 {
            return Err(KhemnoraError::NotFound(format!("working session {id}")));
        }
        self.get_working_session(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("working session {id}")))
    }

    /// Mark every active session past `expires_at` as expired. Returns count.
    pub fn expire_working_sessions(&mut self, at: &str) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let count = tx.execute(
            "UPDATE working_sessions SET status = 'expired', updated_at = ?1 \
             WHERE status = 'active' AND expires_at IS NOT NULL AND expires_at <= ?1",
            [at],
        )?;
        if count > 0 {
            audit(
                &tx,
                "system",
                "working.session.expire",
                "working_session",
                None,
                serde_json::json!({ "count": count, "at": at }),
            )?;
        }
        tx.commit()?;
        Ok(count)
    }

    /// Add an item, or refresh the matching `(session, role, content)` row.
    ///
    /// A closed or expired session is refused: context must not silently
    /// outlive the task it belongs to.
    pub fn add_working_item(
        &mut self,
        session_id: &str,
        new: &NewWorkingItem,
    ) -> Result<WorkingItem> {
        let session = self
            .get_working_session(session_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("working session {session_id}")))?;
        let now = now_rfc3339();
        if session.status != WorkingSessionStatus::Active {
            return Err(KhemnoraError::Conflict(format!(
                "working session {session_id} is {}",
                session.status.as_str()
            )));
        }
        if session
            .expires_at
            .as_deref()
            .is_some_and(|expiry| expiry <= now.as_str())
        {
            return Err(KhemnoraError::Conflict(format!(
                "working session {session_id} has expired"
            )));
        }
        let content = normalize_content(&new.content);
        if content.is_empty() {
            return Err(KhemnoraError::Invalid(
                "working item content cannot be empty".to_string(),
            ));
        }
        if let Some(memory_id) = &new.memory_id {
            if self.get_memory(memory_id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
            }
        }
        let key = content_key(&content);
        let now = now_rfc3339();
        let metadata = serde_json::to_string(&new.metadata)?;
        let id = Uuid::new_v4().to_string();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO working_items (id, session_id, role, memory_id, content, content_key, \
             importance, pinned, metadata_json, created_at, updated_at, expires_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11) \
             ON CONFLICT(session_id, role, content_key) DO UPDATE SET \
               memory_id = COALESCE(excluded.memory_id, working_items.memory_id), \
               importance = MAX(working_items.importance, excluded.importance), \
               pinned = MAX(working_items.pinned, excluded.pinned), \
               metadata_json = excluded.metadata_json, \
               updated_at = excluded.updated_at, \
               expires_at = COALESCE(excluded.expires_at, working_items.expires_at)",
            params![
                id,
                session_id,
                new.role.as_str(),
                new.memory_id,
                content,
                key,
                unit(new.importance),
                if new.pinned { 1i64 } else { 0i64 },
                metadata,
                now,
                new.expires_at
            ],
        )?;
        audit(
            &tx,
            "system",
            "working.item.upsert",
            "working_session",
            Some(session_id),
            serde_json::json!({ "role": new.role.as_str() }),
        )?;
        tx.commit()?;
        self.conn
            .query_row(
                &format!(
                    "SELECT {ITEM_COLUMNS} FROM working_items \
                     WHERE session_id = ?1 AND role = ?2 AND content_key = ?3"
                ),
                params![session_id, new.role.as_str(), key],
                item_from_row,
            )
            .map_err(Into::into)
    }

    /// Items of one session, pinned and important first. Expired items are
    /// excluded unless `include_expired` is set.
    pub fn list_working_items(
        &self,
        session_id: &str,
        include_expired: bool,
        limit: usize,
    ) -> Result<Vec<WorkingItem>> {
        let now = now_rfc3339();
        let limit = limit.min(MAX_WORKING_ITEMS) as i64;
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, role, memory_id, content, content_key, importance, pinned, \
             metadata_json, created_at, updated_at, expires_at FROM working_items \
             WHERE session_id = ?1 \
               AND (?2 = 1 OR expires_at IS NULL OR expires_at > ?3) \
             ORDER BY pinned DESC, importance DESC, updated_at DESC, id LIMIT ?4",
        )?;
        let rows = stmt.query_map(
            params![
                session_id,
                if include_expired { 1i64 } else { 0i64 },
                now,
                limit
            ],
            item_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Remove one working item. Scratch context is not knowledge: this does
    /// not delete the referenced memory.
    pub fn remove_working_item(&mut self, id: &str) -> Result<bool> {
        let removed = self
            .conn
            .execute("DELETE FROM working_items WHERE id = ?1", [id])?;
        Ok(removed > 0)
    }

    /// Delete expired working items, optionally scoped to one session.
    pub fn prune_working_items(&mut self, session_id: Option<&str>, at: &str) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM working_items \
             WHERE expires_at IS NOT NULL AND expires_at <= ?1 \
               AND (?2 IS NULL OR session_id = ?2)",
            params![at, session_id],
        )?;
        if removed > 0 {
            audit(
                &tx,
                "system",
                "working.item.prune",
                "working_session",
                session_id,
                serde_json::json!({ "count": removed, "at": at }),
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Assemble the highest-value working context that fits `token_budget`.
    ///
    /// Ranking is `pinned`, then role priority, then importance, then recency.
    /// Items are truncated with the supplied tokenizer; nothing is mutated.
    pub fn assemble_working_context(
        &self,
        session_id: &str,
        token_budget: usize,
        tokenizer: &dyn Tokenizer,
    ) -> Result<WorkingContext> {
        let session = self
            .get_working_session(session_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("working session {session_id}")))?;
        if token_budget == 0 {
            return Ok(WorkingContext {
                session,
                items: Vec::new(),
                token_budget,
                tokens_used: 0,
                tokenizer: tokenizer.name().to_string(),
                exact_tokens: tokenizer.is_exact(),
                omitted: 0,
                expired: 0,
            });
        }

        let now = now_rfc3339();
        let session_active = session.status == WorkingSessionStatus::Active
            && session
                .expires_at
                .as_deref()
                .map(|expiry| expiry > now.as_str())
                .unwrap_or(true);
        let mut stmt = self.conn.prepare(
            "SELECT id, session_id, role, memory_id, content, content_key, importance, pinned, \
             metadata_json, created_at, updated_at, expires_at FROM working_items \
             WHERE session_id = ?1 ORDER BY updated_at DESC, id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![session_id, MAX_WORKING_ITEMS as i64], item_from_row)?;
        let mut expired = 0usize;
        let mut ranked: Vec<WorkingItem> = Vec::new();
        for row in rows {
            let item = row?;
            if !session_active
                || item
                    .expires_at
                    .as_deref()
                    .is_some_and(|expiry| expiry <= now.as_str())
            {
                expired += 1;
                continue;
            }
            ranked.push(item);
        }
        ranked.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| a.role.priority().cmp(&b.role.priority()))
                .then_with(|| b.importance.total_cmp(&a.importance))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });

        let mut used = 0usize;
        let mut items = Vec::new();
        let mut omitted = 0usize;
        for item in ranked {
            if items.len() >= MAX_WORKING_CONTEXT_ITEMS {
                omitted += 1;
                continue;
            }
            let overhead = tokenizer.count(&format!("## {}: 0.000\n\n", item.role));
            if overhead >= token_budget.saturating_sub(used) {
                omitted += 1;
                continue;
            }
            let allowance = token_budget - used - overhead;
            let content = if tokenizer.count(&item.content) <= allowance {
                item.content.clone()
            } else {
                tokenizer.truncate(&item.content, allowance)
            };
            if content.trim().is_empty() {
                omitted += 1;
                continue;
            }
            let truncated = content != item.content;
            let tokens = overhead + tokenizer.count(&content);
            if used + tokens > token_budget {
                omitted += 1;
                continue;
            }
            used += tokens;
            let score = (if item.pinned { 1.0 } else { 0.0 }) * 0.5
                + (1.0 - f64::from(item.role.priority()) / 8.0) * 0.2
                + item.importance * 0.3;
            items.push(WorkingContextItem {
                role: item.role,
                content,
                memory_id: item.memory_id,
                importance: item.importance,
                pinned: item.pinned,
                tokens,
                score,
                truncated,
            });
        }

        Ok(WorkingContext {
            session,
            items,
            token_budget,
            tokens_used: used,
            tokenizer: tokenizer.name().to_string(),
            exact_tokens: tokenizer.is_exact(),
            omitted,
            expired,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::HeuristicTokenizer;

    fn store() -> Store {
        let mut store = Store::open_in_memory().expect("store");
        store.migrate().expect("migrate");
        store
    }

    #[test]
    fn session_items_context_and_expiry() {
        let mut store = store();
        let session = store
            .create_working_session(
                &NewWorkingSession::new("agent-a")
                    .with_goal("ship cognitive memory")
                    .with_ttl_minutes(60),
            )
            .unwrap();
        store
            .add_working_item(
                &session.id,
                &NewWorkingItem::new(WorkingItemRole::Goal, "finish v0.3.0")
                    .pinned(true)
                    .with_importance(0.9),
            )
            .unwrap();
        store
            .add_working_item(
                &session.id,
                &NewWorkingItem::new(WorkingItemRole::Observation, "schema v9 migrated"),
            )
            .unwrap();
        // Same role and content refreshes instead of duplicating.
        store
            .add_working_item(
                &session.id,
                &NewWorkingItem::new(WorkingItemRole::Observation, "schema v9 migrated")
                    .with_importance(0.8),
            )
            .unwrap();
        assert_eq!(
            store
                .list_working_items(&session.id, false, 10)
                .unwrap()
                .len(),
            2
        );

        let context = store
            .assemble_working_context(&session.id, 80, &HeuristicTokenizer)
            .unwrap();
        assert_eq!(context.items[0].role, WorkingItemRole::Goal);
        assert!(context.tokens_used <= 80);
        assert!(context.render().contains("Working memory"));

        store.close_working_session(&session.id).unwrap();
        let error = store
            .add_working_item(
                &session.id,
                &NewWorkingItem::new(WorkingItemRole::Note, "after close"),
            )
            .expect_err("closed session must refuse items");
        assert!(error.to_string().contains("closed"), "{error}");
    }

    #[test]
    fn expired_items_are_excluded_and_prunable() {
        let mut store = store();
        let session = store
            .create_working_session(&NewWorkingSession::new("agent-a"))
            .unwrap();
        let past = "2000-01-01T00:00:00.000Z".to_string();
        store
            .add_working_item(
                &session.id,
                &NewWorkingItem::new(WorkingItemRole::Note, "stale").expiring_at(past.clone()),
            )
            .unwrap();
        let context = store
            .assemble_working_context(&session.id, 100, &HeuristicTokenizer)
            .unwrap();
        assert!(context.items.is_empty());
        assert_eq!(context.expired, 1);
        assert_eq!(
            store
                .prune_working_items(Some(&session.id), &now_rfc3339())
                .unwrap(),
            1
        );
    }
}

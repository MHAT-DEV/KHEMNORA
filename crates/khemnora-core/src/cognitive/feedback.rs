//! Task feedback and reversible relevance learning.
//!
//! An agent's self-evaluation is an opinion. It adjusts a utility score with a
//! neutral prior and leaves verification untouched. Every adjustment records
//! the before/after values and can be reverted while the utility still matches.

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::now_rfc3339;

use super::MAX_COGNITIVE_PAGE;

/// Feedback submitted after a task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TaskFeedbackInput {
    pub task: String,
    pub agent_id: Option<String>,
    pub project_id: Option<String>,
    pub useful_memory_ids: Vec<String>,
    pub irrelevant_memory_ids: Vec<String>,
    pub missing_information: Vec<String>,
    pub outdated_memory_ids: Vec<String>,
    pub successful_procedure_ids: Vec<String>,
    pub failed_procedure_ids: Vec<String>,
    /// Knowledge the agent thinks should be retained. Stored with the feedback
    /// for review; it is never auto-verified or written as a memory.
    pub new_knowledge: Vec<String>,
    /// Agent's own assessment, kept as an opinion.
    pub self_evaluation: Option<String>,
}

impl TaskFeedbackInput {
    pub fn new(task: impl Into<String>) -> Self {
        Self {
            task: task.into(),
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.task.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "feedback task cannot be empty".to_string(),
            ));
        }
        let total = self.useful_memory_ids.len()
            + self.irrelevant_memory_ids.len()
            + self.outdated_memory_ids.len()
            + self.successful_procedure_ids.len()
            + self.failed_procedure_ids.len();
        if total == 0
            && self.missing_information.is_empty()
            && self.new_knowledge.is_empty()
            && self.self_evaluation.is_none()
        {
            return Err(KhemnoraError::Invalid(
                "feedback carries no signal".to_string(),
            ));
        }
        Ok(())
    }
}

/// Stored feedback row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskFeedback {
    pub id: String,
    pub task: String,
    pub agent_id: Option<String>,
    pub project_id: Option<String>,
    pub useful_memory_ids: Vec<String>,
    pub irrelevant_memory_ids: Vec<String>,
    pub missing_information: Vec<String>,
    pub outdated_memory_ids: Vec<String>,
    pub successful_procedure_ids: Vec<String>,
    pub failed_procedure_ids: Vec<String>,
    pub new_knowledge: Vec<String>,
    pub self_evaluation: Option<String>,
    pub applied: bool,
    pub created_at: String,
}

/// One reversible utility change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackAdjustment {
    pub id: i64,
    pub feedback_id: String,
    pub memory_id: Option<String>,
    pub signal: String,
    pub before_utility: Option<f64>,
    pub after_utility: Option<f64>,
    pub applied_at: String,
    pub reverted_at: Option<String>,
}

/// Result of recording feedback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedbackOutcome {
    pub feedback: TaskFeedback,
    pub adjustments: Vec<FeedbackAdjustment>,
}

fn parse_ids(json: &str) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str(json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn feedback_from_row(row: &Row<'_>) -> rusqlite::Result<TaskFeedback> {
    Ok(TaskFeedback {
        id: row.get(0)?,
        task: row.get(1)?,
        agent_id: row.get(2)?,
        project_id: row.get(3)?,
        useful_memory_ids: parse_ids(&row.get::<_, String>(4)?)?,
        irrelevant_memory_ids: parse_ids(&row.get::<_, String>(5)?)?,
        missing_information: parse_ids(&row.get::<_, String>(6)?)?,
        outdated_memory_ids: parse_ids(&row.get::<_, String>(7)?)?,
        successful_procedure_ids: parse_ids(&row.get::<_, String>(8)?)?,
        failed_procedure_ids: parse_ids(&row.get::<_, String>(9)?)?,
        new_knowledge: parse_ids(&row.get::<_, String>(10)?)?,
        self_evaluation: row.get(11)?,
        applied: row.get::<_, i64>(12)? != 0,
        created_at: row.get(13)?,
    })
}

const FEEDBACK_COLUMNS: &str = "id, task, agent_id, project_id, useful_memory_ids_json, \
     irrelevant_memory_ids_json, missing_information_json, outdated_memory_ids_json, \
     successful_procedure_ids_json, failed_procedure_ids_json, new_knowledge_json, \
     self_evaluation, applied, created_at";

fn adjustment_from_row(row: &Row<'_>) -> rusqlite::Result<FeedbackAdjustment> {
    Ok(FeedbackAdjustment {
        id: row.get(0)?,
        feedback_id: row.get(1)?,
        memory_id: row.get(2)?,
        signal: row.get(3)?,
        before_utility: row.get(4)?,
        after_utility: row.get(5)?,
        applied_at: row.get(6)?,
        reverted_at: row.get(7)?,
    })
}

fn adjusted(before: Option<f64>, signal: &str) -> f64 {
    let before = before.unwrap_or(0.5).clamp(0.0, 1.0);
    match signal {
        "useful" | "procedure_success" => before + (1.0 - before) * 0.15,
        "irrelevant" => before * 0.85,
        "outdated" => before * 0.7,
        "procedure_failure" => before * 0.75,
        _ => before,
    }
    .clamp(0.0, 1.0)
}

impl Store {
    /// Store feedback and, when `apply` is true, adjust utility reversibly.
    ///
    /// A missing memory id is an error: feedback must not silently adjust
    /// nothing while claiming it was applied.
    pub fn record_task_feedback(
        &mut self,
        input: &TaskFeedbackInput,
        apply: bool,
        actor: &str,
    ) -> Result<FeedbackOutcome> {
        input.validate()?;
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let mut signals: Vec<(&str, &String)> = Vec::new();
        for memory_id in &input.useful_memory_ids {
            signals.push(("useful", memory_id));
        }
        for memory_id in &input.irrelevant_memory_ids {
            signals.push(("irrelevant", memory_id));
        }
        for memory_id in &input.outdated_memory_ids {
            signals.push(("outdated", memory_id));
        }
        for memory_id in &input.successful_procedure_ids {
            signals.push(("procedure_success", memory_id));
        }
        for memory_id in &input.failed_procedure_ids {
            signals.push(("procedure_failure", memory_id));
        }
        if apply {
            for (_, memory_id) in &signals {
                if self.get_memory(memory_id)?.is_none() {
                    return Err(KhemnoraError::NotFound(format!("memory {memory_id}")));
                }
            }
        }

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO task_feedback (id, task, agent_id, project_id, \
             useful_memory_ids_json, irrelevant_memory_ids_json, missing_information_json, \
             outdated_memory_ids_json, successful_procedure_ids_json, \
             failed_procedure_ids_json, new_knowledge_json, self_evaluation, applied, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                id,
                input.task,
                input.agent_id,
                input.project_id,
                serde_json::to_string(&input.useful_memory_ids)?,
                serde_json::to_string(&input.irrelevant_memory_ids)?,
                serde_json::to_string(&input.missing_information)?,
                serde_json::to_string(&input.outdated_memory_ids)?,
                serde_json::to_string(&input.successful_procedure_ids)?,
                serde_json::to_string(&input.failed_procedure_ids)?,
                serde_json::to_string(&input.new_knowledge)?,
                input.self_evaluation,
                if apply { 1i64 } else { 0i64 },
                now,
            ],
        )?;
        let mut adjustment_ids = Vec::new();
        if apply {
            for (signal, memory_id) in signals {
                let before: Option<f64> = tx
                    .query_row(
                        "SELECT utility FROM memory_usage WHERE memory_id = ?1",
                        [memory_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let after = adjusted(before, signal);
                tx.execute(
                    "INSERT INTO memory_usage (memory_id, utility, updated_at) \
                     VALUES (?1, ?2, ?3) \
                     ON CONFLICT(memory_id) DO UPDATE SET utility = excluded.utility, \
                     updated_at = excluded.updated_at",
                    params![memory_id, after, now],
                )?;
                tx.execute(
                    "INSERT INTO feedback_adjustments \
                     (feedback_id, memory_id, signal, before_utility, after_utility, applied_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, memory_id, signal, before, after, now],
                )?;
                adjustment_ids.push(tx.last_insert_rowid());
            }
        }
        tx.commit()?;

        let mut adjustments = Vec::new();
        for adjustment_id in adjustment_ids {
            adjustments.push(self.conn.query_row(
                "SELECT id, feedback_id, memory_id, signal, before_utility, \
                         after_utility, applied_at, reverted_at FROM feedback_adjustments \
                         WHERE id = ?1",
                [adjustment_id],
                adjustment_from_row,
            )?);
        }
        self.append_audit(
            actor,
            "memory.feedback.task",
            "task_feedback",
            Some(&id),
            serde_json::json!({
                "applied": apply,
                "adjustments": adjustments.len(),
                "agent": input.agent_id,
            }),
        )?;
        let feedback = self.conn.query_row(
            &format!("SELECT {FEEDBACK_COLUMNS} FROM task_feedback WHERE id = ?1"),
            [&id],
            feedback_from_row,
        )?;
        Ok(FeedbackOutcome {
            feedback,
            adjustments,
        })
    }

    pub fn list_task_feedback(
        &self,
        agent_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TaskFeedback>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FEEDBACK_COLUMNS} FROM task_feedback \
             WHERE (?1 IS NULL OR agent_id = ?1) ORDER BY created_at DESC, id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            params![agent_id, limit.min(MAX_COGNITIVE_PAGE) as i64],
            feedback_from_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// One feedback row by id.
    pub fn get_task_feedback(&self, id: &str) -> Result<Option<TaskFeedback>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FEEDBACK_COLUMNS} FROM task_feedback WHERE id = ?1"),
                [id],
                feedback_from_row,
            )
            .optional()?)
    }

    pub fn feedback_adjustments(&self, feedback_id: &str) -> Result<Vec<FeedbackAdjustment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, feedback_id, memory_id, signal, before_utility, after_utility, \
             applied_at, reverted_at FROM feedback_adjustments \
             WHERE feedback_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([feedback_id], adjustment_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Revert applied adjustments when their memory utility is unchanged.
    ///
    /// Returns the number reverted. A changed utility is left alone and
    /// reported by count, never overwritten.
    pub fn revert_task_feedback(&mut self, feedback_id: &str, actor: &str) -> Result<usize> {
        let adjustments = self.feedback_adjustments(feedback_id)?;
        if adjustments.is_empty() {
            return Err(KhemnoraError::NotFound(format!(
                "feedback {feedback_id} has no adjustments"
            )));
        }
        let now = now_rfc3339();
        let tx = self.conn.transaction()?;
        let mut reverted = 0usize;
        for adjustment in adjustments {
            if adjustment.reverted_at.is_some() {
                continue;
            }
            let Some(memory_id) = adjustment.memory_id else {
                continue;
            };
            let current: Option<f64> = tx
                .query_row(
                    "SELECT utility FROM memory_usage WHERE memory_id = ?1",
                    [&memory_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(current) = current else { continue };
            let Some(after) = adjustment.after_utility else {
                continue;
            };
            if (current - after).abs() > f64::EPSILON {
                continue;
            }
            let restore = adjustment.before_utility.unwrap_or(0.5);
            tx.execute(
                "UPDATE memory_usage SET utility = ?1, updated_at = ?2 WHERE memory_id = ?3",
                params![restore, now, memory_id],
            )?;
            tx.execute(
                "UPDATE feedback_adjustments SET reverted_at = ?1 WHERE id = ?2",
                params![now, adjustment.id],
            )?;
            reverted += 1;
        }
        tx.commit()?;
        self.append_audit(
            actor,
            "memory.feedback.revert",
            "task_feedback",
            Some(feedback_id),
            serde_json::json!({ "reverted": reverted }),
        )?;
        Ok(reverted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{MemoryKind, NewMemory};

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn useful_feedback_raises_utility_and_reverts_cleanly() {
        let mut store = store();
        let memory = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "Useful fact"), "user")
            .unwrap();
        let mut input = TaskFeedbackInput::new("answer the question");
        input.useful_memory_ids = vec![memory.id.clone()];
        input.self_evaluation = Some("the agent thinks it went well".to_string());
        let outcome = store
            .record_task_feedback(&input, true, "agent:test")
            .unwrap();
        assert_eq!(outcome.adjustments.len(), 1);
        let utility = store.memory_usage(&memory.id).unwrap().unwrap()["utility"]
            .as_f64()
            .unwrap();
        assert!(utility > 0.5);
        // Self-evaluation did not verify the memory.
        assert_eq!(
            store.get_memory(&memory.id).unwrap().unwrap().verification,
            crate::models::VerificationStatus::Unverified
        );
        assert_eq!(
            store
                .revert_task_feedback(&outcome.feedback.id, "user")
                .unwrap(),
            1
        );
        let restored = store.memory_usage(&memory.id).unwrap().unwrap()["utility"]
            .as_f64()
            .unwrap();
        assert!((restored - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn revert_refuses_after_a_newer_utility_change() {
        let mut store = store();
        let memory = store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, "Fact"), "user")
            .unwrap();
        let mut input = TaskFeedbackInput::new("task");
        input.irrelevant_memory_ids = vec![memory.id.clone()];
        let outcome = store.record_task_feedback(&input, true, "agent").unwrap();
        store
            .record_memory_feedback(&memory.id, true, "user")
            .unwrap();
        assert_eq!(
            store
                .revert_task_feedback(&outcome.feedback.id, "user")
                .unwrap(),
            0
        );
    }

    #[test]
    fn empty_or_missing_target_feedback_is_rejected() {
        let mut store = store();
        assert!(store
            .record_task_feedback(&TaskFeedbackInput::new("task"), true, "agent")
            .is_err());
        let mut input = TaskFeedbackInput::new("task");
        input.useful_memory_ids = vec!["missing".to_string()];
        assert!(store.record_task_feedback(&input, true, "agent").is_err());
        let error = store.revert_task_feedback("missing", "agent").unwrap_err();
        assert!(error.to_string().contains("no adjustments"));
    }
}

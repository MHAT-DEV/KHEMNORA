//! Agent-facing memory API: identity-aware operations that enforce
//! provenance, deduplication and verified modifications.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::models::{Memory, MemoryPatch, NewMemory};

/// Who is acting on the vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIdentity {
    pub id: String,
    pub name: String,
}

impl AgentIdentity {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
        }
    }

    pub fn with_id(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
        }
    }

    /// Audit actor string used by the store.
    pub fn actor(&self) -> String {
        format!("agent:{}", self.name)
    }
}

/// Result of storing a memory: either it was new, or equivalent content existed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RememberOutcome {
    Created(Memory),
    Existing(Memory),
}

impl RememberOutcome {
    pub fn memory(&self) -> &Memory {
        match self {
            RememberOutcome::Created(memory) | RememberOutcome::Existing(memory) => memory,
        }
    }

    pub fn was_created(&self) -> bool {
        matches!(self, RememberOutcome::Created(_))
    }
}

/// A scoped agent session over one store.
pub struct AgentApi<'a> {
    store: &'a mut Store,
    identity: AgentIdentity,
}

impl<'a> AgentApi<'a> {
    pub fn new(store: &'a mut Store, identity: AgentIdentity) -> Self {
        Self { store, identity }
    }

    pub fn identity(&self) -> &AgentIdentity {
        &self.identity
    }

    pub fn store(&self) -> &Store {
        self.store
    }

    /// Store `draft` unless an active memory with equivalent normalized content
    /// already exists; then reuse it.
    pub fn remember(&mut self, draft: &NewMemory) -> Result<RememberOutcome> {
        let normalized = normalize_content(&draft.content);
        let existing_id = if normalized.is_empty() {
            None
        } else {
            self.find_active_by_normalized_content(&normalized)?
        };

        if let Some(id) = existing_id {
            let memory = self
                .store
                .get_memory(&id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?;
            return Ok(RememberOutcome::Existing(memory));
        }

        let actor = self.identity.actor();
        let memory = self.store.create_memory(draft, &actor)?;
        Ok(RememberOutcome::Created(memory))
    }

    /// Apply a correction with a reason, then verify the new revision exists.
    pub fn correct(
        &mut self,
        memory_id: &str,
        patch: &MemoryPatch,
        reason: &str,
    ) -> Result<Memory> {
        if reason.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "correction reason cannot be empty".to_string(),
            ));
        }
        if patch.is_empty() {
            return Err(KhemnoraError::Invalid(
                "correction must change at least one field".to_string(),
            ));
        }
        let before = self
            .store
            .get_memory(memory_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;

        let mut patch = patch.clone();
        patch.change_note = Some(reason.to_string());
        let actor = self.identity.actor();
        let updated = self.store.update_memory(memory_id, &patch, &actor)?;

        if updated.revision <= before.revision {
            return Err(KhemnoraError::Conflict(format!(
                "memory {memory_id} revision did not advance: {} -> {}",
                before.revision, updated.revision
            )));
        }
        let recorded = self
            .store
            .memory_revisions(memory_id)?
            .iter()
            .any(|revision| {
                revision.revision == updated.revision && revision.note.as_deref() == Some(reason)
            });
        if !recorded {
            return Err(KhemnoraError::Conflict(format!(
                "correction reason was not recorded for memory {memory_id} at revision {}",
                updated.revision
            )));
        }

        self.store
            .get_memory(memory_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id} after correction")))
    }

    /// Merge two memories while preserving evidence.
    pub fn merge(
        &mut self,
        source_id: &str,
        target_id: &str,
        note: Option<&str>,
    ) -> Result<Memory> {
        let actor = self.identity.actor();
        self.store
            .merge_memories(source_id, target_id, note, &actor)?;

        let source = self.store.get_memory(source_id)?.ok_or_else(|| {
            KhemnoraError::NotFound(format!("source memory {source_id} after merge"))
        })?;
        if source.archived_at.is_none() {
            return Err(KhemnoraError::Conflict(format!(
                "source memory {source_id} was not archived by merge"
            )));
        }
        self.store.get_memory(target_id)?.ok_or_else(|| {
            KhemnoraError::Conflict(format!("target memory {target_id} missing after merge"))
        })
    }

    /// Re-read a memory and confirm it has exactly `expected_revision`.
    pub fn verify(&self, memory_id: &str, expected_revision: i64) -> Result<Memory> {
        let memory = self
            .store
            .get_memory(memory_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;
        if memory.revision != expected_revision {
            return Err(KhemnoraError::Conflict(format!(
                "memory {memory_id} is at revision {}, expected {expected_revision}",
                memory.revision
            )));
        }
        Ok(memory)
    }

    /// Find the newest active memory whose content normalizes to `normalized`.
    fn find_active_by_normalized_content(&self, normalized: &str) -> Result<Option<String>> {
        let mut stmt = self.store.conn.prepare(
            "SELECT id, content FROM memories WHERE archived_at IS NULL \
             ORDER BY updated_at DESC, id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, content) = row?;
            if normalize_content(&content) == normalized {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

/// Lowercase and collapse whitespace so equivalent content compares equal.
fn normalize_content(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::normalize_content;

    #[test]
    fn normalization_ignores_case_and_whitespace() {
        assert_eq!(normalize_content("  Hello \n\t World  "), "hello world");
        assert_eq!(normalize_content("hello world"), "hello world");
        assert_ne!(normalize_content("hello world"), "hello  there");
    }

    #[test]
    fn normalization_preserves_thai_content() {
        let thai = "  ความจำ   ระยะยาว ";
        assert_eq!(normalize_content(thai), normalize_content("ความจำ ระยะยาว"));
    }
}

//! Memory lifecycle operations: linking, merging, deduplication and
//! contradiction detection.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::params;

use crate::db::{audit, insert_revision, read_memory, write_tags, Store};
use crate::error::{KhemnoraError, Result};
use crate::models::{
    link_type, ContradictionCandidate, DuplicateGroup, Memory, MemoryFilter, MemoryLink,
};
use crate::now_rfc3339;

const MAX_ANALYZED_MEMORIES: usize = 500;
const MAX_CONTRADICTION_CANDIDATES: usize = 100;

const NEGATIONS: &[&str] = &[
    "not",
    "no",
    "never",
    "none",
    "cannot",
    "cant",
    "isnt",
    "arent",
    "doesnt",
    "dont",
    "didnt",
    "wont",
    "wouldnt",
    "shouldnt",
    "couldnt",
    "without",
    "ไม่",
    "ไม่ใช่",
    "ไม่มี",
    "ห้าม",
];

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "of", "to", "in", "on", "for", "and", "or", "it",
    "this", "that", "has", "have", "had", "be", "been", "by", "with", "as", "at", "from",
];

/// Normalize a memory link type.
pub fn normalize_link_type(link_type: &str) -> String {
    link_type.trim().to_lowercase().replace([' ', '-'], "_")
}

fn is_symmetric(link_type: &str) -> bool {
    matches!(link_type, link_type::RELATED | link_type::CONTRADICTS)
}

impl Store {
    /// Create a directed link between two memories.
    ///
    /// Symmetric link types (`related`, `contradicts`) are stored in canonical
    /// id order so the pair exists only once.
    pub fn link_memories(
        &mut self,
        from: &str,
        to: &str,
        link_type: &str,
        actor: &str,
    ) -> Result<MemoryLink> {
        if from == to {
            return Err(KhemnoraError::Invalid(
                "a memory cannot link to itself".to_string(),
            ));
        }
        for id in [from, to] {
            if self.get_memory(id)?.is_none() {
                return Err(KhemnoraError::NotFound(format!("memory {id}")));
            }
        }
        let link_type = normalize_link_type(link_type);
        if link_type.is_empty() {
            return Err(KhemnoraError::Invalid(
                "link type cannot be empty".to_string(),
            ));
        }
        let (from, to) = if is_symmetric(&link_type) && from > to {
            (to.to_string(), from.to_string())
        } else {
            (from.to_string(), to.to_string())
        };
        let created_at = now_rfc3339();
        let tx = self.conn.transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO memory_links (from_memory_id, to_memory_id, link_type, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![from, to, link_type, created_at],
        )?;
        if inserted == 0 {
            // The pair already exists: return the stored link, and do not write
            // a misleading second "created" audit entry.
            let existing_at: String = tx.query_row(
                "SELECT created_at FROM memory_links \
                 WHERE from_memory_id = ?1 AND to_memory_id = ?2 AND link_type = ?3",
                params![from, to, link_type],
                |row| row.get(0),
            )?;
            tx.commit()?;
            return Ok(MemoryLink {
                from_memory_id: from,
                to_memory_id: to,
                link_type,
                created_at: existing_at,
            });
        }
        audit(
            &tx,
            actor,
            "memory.link",
            "memory",
            Some(&from),
            serde_json::json!({ "to": to, "type": link_type }),
        )?;
        tx.commit()?;
        Ok(MemoryLink {
            from_memory_id: from,
            to_memory_id: to,
            link_type,
            created_at,
        })
    }

    /// Links touching a memory, in either direction.
    pub fn memory_links(&self, memory_id: &str) -> Result<Vec<MemoryLink>> {
        let mut stmt = self.conn.prepare(
            "SELECT from_memory_id, to_memory_id, link_type, created_at FROM memory_links \
             WHERE from_memory_id = ?1 OR to_memory_id = ?1 \
             ORDER BY created_at, link_type",
        )?;
        let rows = stmt.query_map([memory_id], |row| {
            Ok(MemoryLink {
                from_memory_id: row.get(0)?,
                to_memory_id: row.get(1)?,
                link_type: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?;
        let mut links = Vec::new();
        for row in rows {
            links.push(row?);
        }
        Ok(links)
    }

    /// Remove one stored link between two memories.
    ///
    /// This deletes a relationship row only. Both memories, their revisions,
    /// sources and audit history stay untouched. Returns whether a row existed;
    /// repeating the call is therefore safe.
    pub fn unlink_memories(
        &mut self,
        from: &str,
        to: &str,
        link_type: &str,
        actor: &str,
    ) -> Result<bool> {
        if from == to {
            return Err(KhemnoraError::Invalid(
                "a memory cannot unlink from itself".to_string(),
            ));
        }
        let link_type = normalize_link_type(link_type);
        if link_type.is_empty() {
            return Err(KhemnoraError::Invalid(
                "link type cannot be empty".to_string(),
            ));
        }
        let (from, to) = if is_symmetric(&link_type) && from > to {
            (to.to_string(), from.to_string())
        } else {
            (from.to_string(), to.to_string())
        };
        let tx = self.conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM memory_links \
             WHERE from_memory_id = ?1 AND to_memory_id = ?2 AND link_type = ?3",
            params![from, to, link_type],
        )?;
        if removed > 0 {
            audit(
                &tx,
                actor,
                "memory.unlink",
                "memory",
                Some(&from),
                serde_json::json!({ "to": to, "type": link_type }),
            )?;
        }
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Merge `source` into `target`: union tags, archive the source, record a
    /// `merged_into` link and revision snapshots for both memories.
    ///
    /// Evidence attached to the source is preserved; the source is archived,
    /// never deleted.
    pub fn merge_memories(
        &mut self,
        source_id: &str,
        target_id: &str,
        note: Option<&str>,
        actor: &str,
    ) -> Result<Memory> {
        if source_id == target_id {
            return Err(KhemnoraError::Invalid(
                "cannot merge a memory into itself".to_string(),
            ));
        }
        let tx = self.conn.transaction()?;
        let source = read_memory(&tx, source_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {source_id}")))?;
        let target = read_memory(&tx, target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id}")))?;
        if source.archived_at.is_some() {
            return Err(KhemnoraError::Conflict(format!(
                "source memory {source_id} is archived"
            )));
        }
        if target.archived_at.is_some() {
            return Err(KhemnoraError::Conflict(format!(
                "target memory {target_id} is archived"
            )));
        }

        let now = now_rfc3339();

        let mut tags = target.tags.clone();
        tags.extend(source.tags.iter().cloned());
        write_tags(&tx, &target.id, &tags)?;

        // The surviving memory inherits the source's evidence and entity links.
        // Rows are copied, not moved: the archived source keeps its own trail.
        tx.execute(
            "INSERT INTO memory_sources (memory_id, document_id, locator, quote, created_at) \
             SELECT ?1, document_id, locator, quote, created_at \
             FROM memory_sources WHERE memory_id = ?2",
            params![target.id, source.id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO memory_entities (memory_id, entity_id, role) \
             SELECT ?1, entity_id, role FROM memory_entities WHERE memory_id = ?2",
            params![target.id, source.id],
        )?;

        tx.execute(
            "UPDATE memories SET updated_at = ?1, revision = ?2 WHERE id = ?3",
            params![now, target.revision + 1, target.id],
        )?;
        let updated_target = read_memory(&tx, &target.id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id} after merge")))?;
        insert_revision(&tx, &updated_target, "merge", note)?;

        tx.execute(
            "UPDATE memories SET archived_at = ?1, updated_at = ?1, revision = ?2 WHERE id = ?3",
            params![now, source.revision + 1, source.id],
        )?;
        let archived_source = read_memory(&tx, &source.id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {source_id} after merge")))?;
        insert_revision(&tx, &archived_source, "merge", note)?;

        tx.execute(
            "INSERT OR IGNORE INTO memory_links (from_memory_id, to_memory_id, link_type, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![source.id, target.id, link_type::MERGED_INTO, now],
        )?;
        audit(
            &tx,
            actor,
            "memory.merge",
            "memory",
            Some(&target.id),
            serde_json::json!({ "source": source.id, "target": target.id, "note": note }),
        )?;
        tx.commit()?;

        self.get_memory(target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id} after merge")))
    }

    /// Groups of active memories whose content is identical after
    /// whitespace/case normalization.
    pub fn find_duplicate_memories(&self) -> Result<Vec<DuplicateGroup>> {
        let filter = MemoryFilter {
            include_archived: false,
            limit: 10_000,
            ..Default::default()
        };
        let memories = self.list_memories(&filter)?;
        let mut groups: BTreeMap<String, Vec<Memory>> = BTreeMap::new();
        for memory in memories {
            let key = normalize_for_comparison(&memory.content);
            if key.is_empty() {
                continue;
            }
            groups.entry(key).or_default().push(memory);
        }
        let mut out: Vec<DuplicateGroup> = groups
            .into_iter()
            .filter(|(_, memories)| memories.len() > 1)
            .map(|(normalized, memories)| DuplicateGroup {
                normalized,
                memories,
            })
            .collect();
        out.sort_by_key(|group| std::cmp::Reverse(group.memories.len()));
        Ok(out)
    }

    /// Possible contradictions, from explicit `contradicts` links and from a
    /// conservative negation heuristic. Advisory: a human or agent must review.
    pub fn find_contradictions(&self) -> Result<Vec<ContradictionCandidate>> {
        let mut candidates = Vec::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();

        let mut stmt = self.conn.prepare(
            "SELECT from_memory_id, to_memory_id FROM memory_links WHERE link_type = ?1",
        )?;
        let rows = stmt.query_map([link_type::CONTRADICTS], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (a, b) = row?;
            if let (Some(memory_a), Some(memory_b)) =
                (read_memory(&self.conn, &a)?, read_memory(&self.conn, &b)?)
            {
                seen.insert((a, b));
                candidates.push(ContradictionCandidate {
                    memory_a,
                    memory_b,
                    reason: "explicit contradicts link".to_string(),
                    score: 1.0,
                });
            }
        }

        let filter = MemoryFilter {
            include_archived: false,
            limit: MAX_ANALYZED_MEMORIES,
            ..Default::default()
        };
        let prepared: Vec<(Memory, BTreeSet<String>, bool)> = self
            .list_memories(&filter)?
            .into_iter()
            .map(|memory| {
                let (tokens, negated) = tokenize_for_contradiction(&memory.content);
                (memory, tokens, negated)
            })
            .collect();

        for i in 0..prepared.len() {
            for j in (i + 1)..prepared.len() {
                let (memory_a, tokens_a, negated_a) = &prepared[i];
                let (memory_b, tokens_b, negated_b) = &prepared[j];
                if negated_a == negated_b || tokens_a.is_empty() || tokens_b.is_empty() {
                    continue;
                }
                let intersection = tokens_a.intersection(tokens_b).count() as f64;
                let union = tokens_a.union(tokens_b).count() as f64;
                let score = intersection / union;
                if score < 0.85 {
                    continue;
                }
                let (a, b) = if memory_a.id <= memory_b.id {
                    (memory_a, memory_b)
                } else {
                    (memory_b, memory_a)
                };
                if !seen.insert((a.id.clone(), b.id.clone())) {
                    continue;
                }
                candidates.push(ContradictionCandidate {
                    memory_a: a.clone(),
                    memory_b: b.clone(),
                    reason: "negation mismatch with high token overlap".to_string(),
                    score,
                });
            }
        }

        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.truncate(MAX_CONTRADICTION_CANDIDATES);
        Ok(candidates)
    }
}

fn normalize_for_comparison(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn tokenize_for_contradiction(text: &str) -> (BTreeSet<String>, bool) {
    let mut tokens = BTreeSet::new();
    let mut negated = false;
    for raw in text
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
    {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        if NEGATIONS.contains(&token) {
            negated = true;
            continue;
        }
        if STOPWORDS.contains(&token) {
            continue;
        }
        tokens.insert(token.to_string());
    }
    (tokens, negated)
}

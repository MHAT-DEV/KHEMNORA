//! Provenance, evidence lineage and reversible knowledge consolidation.
//!
//! Three guarantees shape this module:
//!
//! - Evidence is reported as recorded. A source without a reliability row is
//!   `None` with basis `unknown`; no neutral number is presented as evidence.
//! - Consolidation is a reviewed proposal. Nothing merges until a separate
//!   approval step, members are archived and never deleted, and the apply
//!   snapshot is written before the change so it can be reversed exactly.
//! - Background jobs are bounded and resumable. One batch is one transaction;
//!   a job never holds a transaction across batches and never runs unbounded.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{named_params, params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::db::{audit, insert_revision, read_memory, write_tags, Store};
use crate::error::{KhemnoraError, Result};
use crate::knowledge::{
    append_history_in_tx, job_from_row, mark_proposal_applied, mark_proposal_reverted,
    read_proposal, Claim, ConsolidationKind, ConsolidationPreview, ConsolidationProposal,
    KnowledgeJob, KnowledgeJobKind, KnowledgeJobStatus, KnowledgeSubjectKind,
    NewConsolidationProposal, ProposalStatus, JOB_COLUMNS, MAX_KNOWLEDGE_PAGE,
};
use crate::models::{link_type, Memory, MemorySource};
use crate::now_rfc3339;

/// Largest batch a knowledge job may process in one step.
pub const MAX_JOB_BATCH_SIZE: usize = 1000;
/// Largest number of batches one run may execute.
pub const MAX_JOB_BATCHES: usize = 10_000;

// ------------------------------------------------------------ evidence lineage

/// Reliability evidence for one source document.
///
/// `source_reliability` is `None` when no explicit reliability was recorded;
/// `reliability_basis` is then `unknown`. The pair is never replaced by a
/// neutral default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentEvidence {
    pub document_id: String,
    pub title: String,
    pub source_reliability: Option<f64>,
    pub reliability_basis: String,
}

/// Complete evidence trail of one memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvidenceLineage {
    pub memory_id: String,
    pub memory: Memory,
    /// Source rows attached to the memory, oldest first.
    pub sources: Vec<MemorySource>,
    /// Distinct documents referenced by those sources, with recorded reliability.
    pub documents: Vec<DocumentEvidence>,
    /// Claims recorded from this memory.
    pub claims: Vec<Claim>,
    /// Memories this memory was derived from (`derived_from` links out).
    pub derived_from: Vec<String>,
    /// Memories derived from this memory (`derived_from` links in).
    pub derived_memories: Vec<String>,
}

// ----------------------------------------------------------------- consolidation

/// Result of applying or reverting one memory consolidation.
///
/// On apply the counters describe what was copied or moved. On revert they
/// describe what was removed and restored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsolidationOutcome {
    /// Proposal state after the operation.
    pub proposal: ConsolidationProposal,
    /// Id of the history row written by the operation.
    pub history_id: i64,
    pub target_id: String,
    /// Members archived by apply, or unarchived by revert.
    pub archived_members: Vec<String>,
    pub copied_sources: usize,
    pub copied_entity_links: usize,
    pub re_pointed_links: usize,
}

// ------------------------------------------------------------- snapshot records

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SourceSnapshot {
    id: i64,
    memory_id: String,
    document_id: Option<String>,
    locator: Option<String>,
    quote: Option<String>,
    created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct EntityKey {
    entity_id: String,
    role: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct EntitySnapshot {
    memory_id: String,
    entity_id: String,
    role: String,
    confidence: f64,
    provenance_json: String,
}

impl EntitySnapshot {
    fn key(&self) -> EntityKey {
        EntityKey {
            entity_id: self.entity_id.clone(),
            role: self.role.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct LinkKey {
    from_memory_id: String,
    to_memory_id: String,
    link_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LinkSnapshot {
    from_memory_id: String,
    to_memory_id: String,
    link_type: String,
    created_at: String,
}

impl LinkSnapshot {
    fn key(&self) -> LinkKey {
        LinkKey {
            from_memory_id: self.from_memory_id.clone(),
            to_memory_id: self.to_memory_id.clone(),
            link_type: self.link_type.clone(),
        }
    }
}

/// State before an apply. Everything needed to put rows back with their
/// original ids and keys.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MemoryMergeBefore {
    proposal_id: String,
    target: Memory,
    members: Vec<Memory>,
    target_sources: Vec<SourceSnapshot>,
    target_entities: Vec<EntitySnapshot>,
    target_links: Vec<LinkSnapshot>,
    member_sources: Vec<SourceSnapshot>,
    member_entities: Vec<EntitySnapshot>,
    member_links: Vec<LinkSnapshot>,
}

/// State after an apply. Revert compares the live database against it before
/// changing anything.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MemoryMergeAfter {
    applied_at: String,
    target_revision: i64,
    target_updated_at: String,
    target_tags: Vec<String>,
    target_source_ids: Vec<i64>,
    target_entity_keys: Vec<EntityKey>,
    /// Every memory link touching the target or a member after apply.
    link_keys: Vec<LinkKey>,
    copied_source_ids: Vec<i64>,
    members: Vec<MemberAfter>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct MemberAfter {
    id: String,
    revision: i64,
}

// ------------------------------------------------------------------- job batch

enum JobBatch {
    Progress,
    Complete,
    Failed(String),
}

// ----------------------------------------------------------------------- reads

fn read_sources(conn: &Connection, memory_id: &str) -> Result<Vec<SourceSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT id, memory_id, document_id, locator, quote, created_at \
         FROM memory_sources WHERE memory_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([memory_id], |row| {
        Ok(SourceSnapshot {
            id: row.get(0)?,
            memory_id: row.get(1)?,
            document_id: row.get(2)?,
            locator: row.get(3)?,
            quote: row.get(4)?,
            created_at: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_source_ids(conn: &Connection, memory_id: &str) -> Result<Vec<i64>> {
    let mut stmt =
        conn.prepare("SELECT id FROM memory_sources WHERE memory_id = ?1 ORDER BY id")?;
    let rows = stmt.query_map([memory_id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_entities(conn: &Connection, memory_id: &str) -> Result<Vec<EntitySnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT memory_id, entity_id, role, confidence, provenance_json \
         FROM memory_entities WHERE memory_id = ?1 ORDER BY entity_id, role",
    )?;
    let rows = stmt.query_map([memory_id], |row| {
        Ok(EntitySnapshot {
            memory_id: row.get(0)?,
            entity_id: row.get(1)?,
            role: row.get(2)?,
            confidence: row.get(3)?,
            provenance_json: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_entity_keys(conn: &Connection, memory_id: &str) -> Result<Vec<EntityKey>> {
    Ok(read_entities(conn, memory_id)?
        .into_iter()
        .map(|row| row.key())
        .collect())
}

fn read_links_for(conn: &Connection, memory_id: &str) -> Result<Vec<LinkSnapshot>> {
    let mut stmt = conn.prepare(
        "SELECT from_memory_id, to_memory_id, link_type, created_at FROM memory_links \
         WHERE from_memory_id = ?1 OR to_memory_id = ?1 \
         ORDER BY from_memory_id, to_memory_id, link_type",
    )?;
    let rows = stmt.query_map([memory_id], |row| {
        Ok(LinkSnapshot {
            from_memory_id: row.get(0)?,
            to_memory_id: row.get(1)?,
            link_type: row.get(2)?,
            created_at: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn read_links_touching(
    conn: &Connection,
    target_id: &str,
    member_ids: &[String],
) -> Result<Vec<LinkSnapshot>> {
    let mut rows: BTreeMap<LinkKey, LinkSnapshot> = BTreeMap::new();
    let ids = std::iter::once(target_id).chain(member_ids.iter().map(String::as_str));
    for id in ids {
        for row in read_links_for(conn, id)? {
            rows.insert(row.key(), row);
        }
    }
    Ok(rows.into_values().collect())
}

fn read_link_keys_touching(
    conn: &Connection,
    target_id: &str,
    member_ids: &[String],
) -> Result<Vec<LinkKey>> {
    Ok(read_links_touching(conn, target_id, member_ids)?
        .into_iter()
        .map(|row| row.key())
        .collect())
}

fn delete_links_touching(conn: &Connection, target_id: &str, member_ids: &[String]) -> Result<()> {
    let ids = std::iter::once(target_id).chain(member_ids.iter().map(String::as_str));
    for id in ids {
        conn.execute(
            "DELETE FROM memory_links WHERE from_memory_id = ?1 OR to_memory_id = ?1",
            [id],
        )?;
    }
    Ok(())
}

fn load_merge_before(
    conn: &Connection,
    proposal_id: &str,
    target_id: &str,
    member_ids: &[String],
) -> Result<MemoryMergeBefore> {
    let target = read_memory(conn, target_id)?
        .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id}")))?;
    let mut members = Vec::with_capacity(member_ids.len());
    for id in member_ids {
        members.push(
            read_memory(conn, id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?,
        );
    }

    let mut member_sources = Vec::new();
    let mut member_entities = Vec::new();
    let mut member_links: BTreeMap<LinkKey, LinkSnapshot> = BTreeMap::new();
    for member in &members {
        member_sources.extend(read_sources(conn, &member.id)?);
        member_entities.extend(read_entities(conn, &member.id)?);
        for row in read_links_for(conn, &member.id)? {
            member_links.insert(row.key(), row);
        }
    }

    Ok(MemoryMergeBefore {
        proposal_id: proposal_id.to_string(),
        target_sources: read_sources(conn, target_id)?,
        target_entities: read_entities(conn, target_id)?,
        target_links: read_links_for(conn, target_id)?,
        target,
        members,
        member_sources,
        member_entities,
        member_links: member_links.into_values().collect(),
    })
}

fn memory_is_active(memory: &Memory) -> bool {
    memory.archived_at.is_none()
}

// ------------------------------------------------------------------ store API

impl Store {
    // ---------------------------------------------------------- evidence lineage

    /// Complete evidence trail of one memory.
    ///
    /// Reports sources, their documents with explicit reliability (or `None`
    /// and `unknown`), claims recorded from the memory, and `derived_from`
    /// links in both directions. Read-only: nothing is repaired or inferred.
    pub fn evidence_lineage(&self, memory_id: &str) -> Result<EvidenceLineage> {
        let memory = self
            .get_memory(memory_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {memory_id}")))?;
        let sources = self.memory_sources(memory_id)?;

        let mut documents: BTreeMap<String, DocumentEvidence> = BTreeMap::new();
        for source in &sources {
            let Some(document_id) = &source.document_id else {
                continue;
            };
            if documents.contains_key(document_id) {
                continue;
            }
            let title = self
                .get_document(document_id)?
                .map(|document| document.title)
                .unwrap_or_else(|| document_id.clone());
            let (source_reliability, reliability_basis) =
                self.effective_source_reliability(&format!("document:{document_id}"))?;
            documents.insert(
                document_id.clone(),
                DocumentEvidence {
                    document_id: document_id.clone(),
                    title,
                    source_reliability,
                    reliability_basis,
                },
            );
        }

        let claims = self.claims_for_memory(memory_id)?;
        let mut derived_from = Vec::new();
        let mut derived_memories = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT from_memory_id, to_memory_id FROM memory_links \
                 WHERE link_type = ?1 AND (from_memory_id = ?2 OR to_memory_id = ?2) \
                 ORDER BY from_memory_id, to_memory_id",
            )?;
            let rows = stmt.query_map(params![link_type::DERIVED_FROM, memory_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (from, to) = row?;
                if from == memory_id {
                    derived_from.push(to);
                } else {
                    derived_memories.push(from);
                }
            }
        }

        Ok(EvidenceLineage {
            memory_id: memory_id.to_string(),
            memory,
            sources,
            documents: documents.into_values().collect(),
            claims,
            derived_from,
            derived_memories,
        })
    }

    // -------------------------------------------------- memory consolidation

    /// Describe what merging `member_ids` into `target_id` would change.
    ///
    /// Missing memories are `NotFound`. Archived memories, an empty member
    /// list and duplicate member ids are reported as conflicts instead of
    /// aborting, so a reviewer can see why the merge is not reversible as-is.
    pub fn preview_memory_consolidation(
        &self,
        target_id: &str,
        member_ids: &[String],
    ) -> Result<ConsolidationPreview> {
        let target = self
            .get_memory(target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id}")))?;
        let mut members = Vec::with_capacity(member_ids.len());
        for id in member_ids {
            members.push(
                self.get_memory(id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("memory {id}")))?,
            );
        }
        if member_ids.iter().any(|id| id == target_id) {
            return Err(KhemnoraError::Invalid(
                "the target cannot also be a member".to_string(),
            ));
        }

        let mut conflicts = Vec::new();
        if member_ids.is_empty() {
            conflicts.push("at least one member is required".to_string());
        }
        let mut seen = BTreeSet::new();
        for id in member_ids {
            if !seen.insert(id.clone()) {
                conflicts.push(format!("member {id} is listed more than once"));
            }
        }
        if target.archived_at.is_some() {
            conflicts.push(format!("target memory {target_id} is archived"));
        }
        for member in &members {
            if member.archived_at.is_some() {
                conflicts.push(format!("member memory {} is archived", member.id));
            }
        }

        let mut tags = target.tags.clone();
        let mut copied_sources = 0usize;
        let mut copied_entity_links = 0usize;
        let mut re_pointed_links = 0usize;
        let mut skipped_self_links = 0usize;
        let mut member_set = BTreeSet::new();
        for member in &members {
            member_set.insert(member.id.as_str());
        }
        let mut member_links: BTreeMap<LinkKey, LinkSnapshot> = BTreeMap::new();
        for member in &members {
            tags.extend(member.tags.iter().cloned());
            copied_sources += self.memory_sources(&member.id)?.len();
            copied_entity_links += read_entities(&self.conn, &member.id)?.len();
            for row in read_links_for(&self.conn, &member.id)? {
                member_links.insert(row.key(), row);
            }
        }
        for row in member_links.values() {
            let from_member = member_set.contains(row.from_memory_id.as_str());
            let to_member = member_set.contains(row.to_memory_id.as_str());
            if from_member && to_member {
                skipped_self_links += 1;
            } else {
                re_pointed_links += 1;
            }
        }
        tags.sort();
        tags.dedup();

        let effects = vec![
            format!(
                "target {target_id} keeps its tags and gains the union ({} tag(s))",
                tags.len()
            ),
            format!("copy {copied_sources} evidence source row(s) from members to target"),
            format!("copy {copied_entity_links} memory-entity link(s) to target"),
            format!(
                "re-point {re_pointed_links} memory link(s) to target; \
                 keep {skipped_self_links} member-to-member link(s) that would become self-links"
            ),
            format!(
                "archive {} member memory(ies) with a merged_into link to target",
                members.len()
            ),
            format!("record a `consolidate` revision on target {target_id} and each member"),
            "a reviewed proposal is required before anything changes".to_string(),
        ];
        let preserved = vec![
            "member memories are archived, never deleted".to_string(),
            "member sources, revisions and claims stay attached to the member".to_string(),
            "the audit log keeps the full apply and revert history".to_string(),
            "the apply snapshot allows an exact reversal while it still matches".to_string(),
        ];

        Ok(ConsolidationPreview {
            kind: ConsolidationKind::MemoryMerge,
            target_id: target_id.to_string(),
            member_ids: member_ids.to_vec(),
            effects,
            preserved,
            reversible: conflicts.is_empty(),
            conflicts,
        })
    }

    /// Record a reviewed memory-merge proposal. Nothing is merged here.
    ///
    /// The stored preview keeps any conflicts verbatim. This method never
    /// approves its own proposal; [`Store::apply_consolidation`] requires a
    /// separate review.
    pub fn propose_memory_consolidation(
        &mut self,
        target_id: &str,
        member_ids: &[String],
        rationale: &str,
        actor: &str,
    ) -> Result<ConsolidationProposal> {
        let preview = self.preview_memory_consolidation(target_id, member_ids)?;
        let rationale = rationale.trim();
        let new = NewConsolidationProposal {
            kind: ConsolidationKind::MemoryMerge,
            target_kind: KnowledgeSubjectKind::Memory,
            target_id: target_id.to_string(),
            member_ids: member_ids.to_vec(),
            rationale: if rationale.is_empty() {
                None
            } else {
                Some(rationale.to_string())
            },
            preview: serde_json::to_value(&preview)?,
            requested_by: actor.to_string(),
        };
        self.create_consolidation_proposal(&new)
    }

    /// Apply an approved memory merge in one immediate transaction.
    ///
    /// Members keep their rows, sources, revisions and claims. Their tags,
    /// sources and entity links are copied to the target, their links are
    /// re-pointed, and each member is archived with a `merged_into` link. A
    /// full before/after snapshot is stored in `consolidation_history` before
    /// the proposal is marked applied.
    pub fn apply_consolidation(
        &mut self,
        proposal_id: &str,
        actor: &str,
    ) -> Result<ConsolidationOutcome> {
        let tx = self.transaction()?;
        let proposal = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        if proposal.kind != ConsolidationKind::MemoryMerge
            || proposal.target_kind != KnowledgeSubjectKind::Memory
        {
            return Err(KhemnoraError::Invalid(format!(
                "proposal {proposal_id} is not a memory merge"
            )));
        }
        if proposal.status != ProposalStatus::Approved {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {proposal_id} is {}, not approved",
                proposal.status.as_str()
            )));
        }
        let target_id = proposal.target_id.clone();
        let member_ids = proposal.member_ids.clone();
        if member_ids.is_empty() {
            return Err(KhemnoraError::Invalid(
                "a memory merge needs at least one member".to_string(),
            ));
        }
        if member_ids.iter().any(|id| id == &target_id) {
            return Err(KhemnoraError::Invalid(
                "the target cannot also be a member".to_string(),
            ));
        }
        let mut seen = BTreeSet::new();
        for id in &member_ids {
            if !seen.insert(id.clone()) {
                return Err(KhemnoraError::Invalid(format!(
                    "member {id} is listed more than once"
                )));
            }
        }

        let before = load_merge_before(&tx, proposal_id, &target_id, &member_ids)?;
        if !memory_is_active(&before.target) {
            return Err(KhemnoraError::Conflict(format!(
                "target memory {target_id} is archived"
            )));
        }
        for member in &before.members {
            if !memory_is_active(member) {
                return Err(KhemnoraError::Conflict(format!(
                    "member memory {} is archived",
                    member.id
                )));
            }
        }

        let now = now_rfc3339();

        // Union tags on the surviving memory.
        let mut tags = before.target.tags.clone();
        for member in &before.members {
            tags.extend(member.tags.iter().cloned());
        }
        tags.sort();
        tags.dedup();
        write_tags(&tx, &target_id, &tags)?;

        // Copy evidence rows; the member keeps its own trail.
        let mut copied_source_ids = Vec::with_capacity(before.member_sources.len());
        for source in &before.member_sources {
            tx.execute(
                "INSERT INTO memory_sources (memory_id, document_id, locator, quote, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    target_id,
                    source.document_id,
                    source.locator,
                    source.quote,
                    source.created_at
                ],
            )?;
            copied_source_ids.push(tx.last_insert_rowid());
        }

        // Copy entity links without overwriting the target's metadata.
        for row in &before.member_entities {
            tx.execute(
                "INSERT OR IGNORE INTO memory_entities \
                 (memory_id, entity_id, role, confidence, provenance_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    target_id,
                    row.entity_id,
                    row.role,
                    row.confidence,
                    row.provenance_json
                ],
            )?;
        }

        // Re-point links that touch a member. Links whose two ends both become
        // the target are left in place: re-pointing would violate the
        // no-self-link constraint, and the snapshot still records them.
        let member_set: BTreeSet<&str> = member_ids.iter().map(String::as_str).collect();
        let mut rows: BTreeMap<LinkKey, LinkSnapshot> = BTreeMap::new();
        for row in before.target_links.iter().chain(before.member_links.iter()) {
            rows.insert(row.key(), row.clone());
        }
        let mut current_keys: BTreeSet<LinkKey> =
            before.target_links.iter().map(LinkSnapshot::key).collect();
        let mut re_pointed_links = 0usize;
        for (key, row) in &rows {
            let from_member = member_set.contains(row.from_memory_id.as_str());
            let to_member = member_set.contains(row.to_memory_id.as_str());
            if !from_member && !to_member {
                continue;
            }
            let new_from = if from_member {
                target_id.clone()
            } else {
                row.from_memory_id.clone()
            };
            let new_to = if to_member {
                target_id.clone()
            } else {
                row.to_memory_id.clone()
            };
            if new_from == new_to {
                continue;
            }
            let new_key = LinkKey {
                from_memory_id: new_from,
                to_memory_id: new_to,
                link_type: row.link_type.clone(),
            };
            if current_keys.contains(&new_key) {
                tx.execute(
                    "DELETE FROM memory_links \
                     WHERE from_memory_id = ?1 AND to_memory_id = ?2 AND link_type = ?3",
                    params![key.from_memory_id, key.to_memory_id, key.link_type],
                )?;
            } else {
                tx.execute(
                    "UPDATE memory_links SET from_memory_id = ?1, to_memory_id = ?2 \
                     WHERE from_memory_id = ?3 AND to_memory_id = ?4 AND link_type = ?5",
                    params![
                        new_key.from_memory_id,
                        new_key.to_memory_id,
                        key.from_memory_id,
                        key.to_memory_id,
                        key.link_type
                    ],
                )?;
                current_keys.remove(key);
                current_keys.insert(new_key);
                re_pointed_links += 1;
            }
        }

        // Members become redirects.
        for member in &before.members {
            tx.execute(
                "INSERT OR IGNORE INTO memory_links \
                 (from_memory_id, to_memory_id, link_type, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![member.id, target_id, link_type::MERGED_INTO, now],
            )?;
        }

        // Archive each member with its own revision.
        for member in &before.members {
            tx.execute(
                "UPDATE memories SET archived_at = ?1, updated_at = ?1, revision = ?2 \
                 WHERE id = ?3",
                params![now, member.revision + 1, member.id],
            )?;
            let archived = read_memory(&tx, &member.id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", member.id)))?;
            insert_revision(
                &tx,
                &archived,
                "consolidate",
                Some(&format!(
                    "archived into {target_id} by proposal {proposal_id}"
                )),
            )?;
        }

        // The target records that it absorbed the members.
        tx.execute(
            "UPDATE memories SET updated_at = ?1, revision = ?2 WHERE id = ?3",
            params![now, before.target.revision + 1, target_id],
        )?;
        let updated_target = read_memory(&tx, &target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id}")))?;
        insert_revision(
            &tx,
            &updated_target,
            "consolidate",
            Some(&format!(
                "merged {} member(s) by proposal {proposal_id}",
                member_ids.len()
            )),
        )?;

        let mut members_after = Vec::with_capacity(before.members.len());
        for member in &before.members {
            let current = read_memory(&tx, &member.id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", member.id)))?;
            members_after.push(MemberAfter {
                id: member.id.clone(),
                revision: current.revision,
            });
        }
        let after = MemoryMergeAfter {
            applied_at: now.clone(),
            target_revision: updated_target.revision,
            target_updated_at: updated_target.updated_at.clone(),
            target_tags: updated_target.tags.clone(),
            target_source_ids: read_source_ids(&tx, &target_id)?,
            target_entity_keys: read_entity_keys(&tx, &target_id)?,
            link_keys: read_link_keys_touching(&tx, &target_id, &member_ids)?,
            copied_source_ids,
            members: members_after,
        };

        mark_proposal_applied(&tx, proposal_id, &now)?;
        let history_id = append_history_in_tx(
            &tx,
            proposal_id,
            "memory_merge",
            &serde_json::to_value(&before)?,
            &serde_json::to_value(&after)?,
            actor,
            &now,
        )?;
        audit(
            &tx,
            actor,
            "memory.consolidation.apply",
            "memory",
            Some(&target_id),
            json!({
                "proposal_id": proposal_id,
                "history_id": history_id,
                "members": member_ids,
                "copied_sources": after.copied_source_ids.len(),
                "re_pointed_links": re_pointed_links,
            }),
        )?;
        let applied = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        tx.commit()?;

        let copied_entity_links = after
            .target_entity_keys
            .len()
            .saturating_sub(before.target_entities.len());
        Ok(ConsolidationOutcome {
            proposal: applied,
            history_id,
            target_id,
            archived_members: member_ids,
            copied_sources: after.copied_source_ids.len(),
            copied_entity_links,
            re_pointed_links,
        })
    }

    /// Reverse an applied memory merge from its recorded snapshot.
    ///
    /// Refused without changing anything when the target has a new revision,
    /// when a member is no longer archived or lost its `merged_into` link, or
    /// when target tags, sources, entity links or memory links contain rows
    /// that the apply snapshot does not explain. The whole reversal is one
    /// transaction: a partial failure rolls everything back.
    pub fn revert_consolidation(
        &mut self,
        proposal_id: &str,
        actor: &str,
    ) -> Result<ConsolidationOutcome> {
        let tx = self.transaction()?;
        let proposal = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        if proposal.kind != ConsolidationKind::MemoryMerge
            || proposal.target_kind != KnowledgeSubjectKind::Memory
        {
            return Err(KhemnoraError::Invalid(format!(
                "proposal {proposal_id} is not a memory merge"
            )));
        }
        if proposal.status != ProposalStatus::Applied {
            return Err(KhemnoraError::Conflict(format!(
                "proposal {proposal_id} is {}, not applied",
                proposal.status.as_str()
            )));
        }

        let history: Option<(i64, String, String)> = tx
            .query_row(
                "SELECT id, before_json, after_json FROM consolidation_history \
                 WHERE proposal_id = ?1 AND action = 'memory_merge' \
                 ORDER BY id DESC LIMIT 1",
                [proposal_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (apply_history_id, before_json, after_json) = history.ok_or_else(|| {
            KhemnoraError::Conflict(format!(
                "proposal {proposal_id} has no recorded apply snapshot to revert"
            ))
        })?;
        let before: MemoryMergeBefore = serde_json::from_str(&before_json)?;
        let after: MemoryMergeAfter = serde_json::from_str(&after_json)?;
        if before.proposal_id != proposal_id {
            return Err(KhemnoraError::Conflict(format!(
                "apply snapshot {apply_history_id} belongs to proposal {}, not {proposal_id}",
                before.proposal_id
            )));
        }
        let target_id = before.target.id.clone();
        let member_ids: Vec<String> = before
            .members
            .iter()
            .map(|member| member.id.clone())
            .collect();
        ensure_merge_revertible(&tx, &before, &after)?;

        let now = now_rfc3339();

        // Remove copied evidence rows and put back any original row that was
        // removed after the merge.
        for source_id in &after.copied_source_ids {
            tx.execute(
                "DELETE FROM memory_sources WHERE id = ?1 AND memory_id = ?2",
                params![source_id, target_id],
            )?;
        }
        for source in &before.target_sources {
            tx.execute(
                "INSERT OR IGNORE INTO memory_sources \
                 (id, memory_id, document_id, locator, quote, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    source.id,
                    source.memory_id,
                    source.document_id,
                    source.locator,
                    source.quote,
                    source.created_at
                ],
            )?;
        }

        // Restore the target's entity links exactly.
        tx.execute(
            "DELETE FROM memory_entities WHERE memory_id = ?1",
            [&target_id],
        )?;
        for row in &before.target_entities {
            tx.execute(
                "INSERT INTO memory_entities \
                 (memory_id, entity_id, role, confidence, provenance_json) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    row.memory_id,
                    row.entity_id,
                    row.role,
                    row.confidence,
                    row.provenance_json
                ],
            )?;
        }

        // Restore every link touching the target or a member.
        delete_links_touching(&tx, &target_id, &member_ids)?;
        let mut restore_links: BTreeMap<LinkKey, LinkSnapshot> = BTreeMap::new();
        for row in before.target_links.iter().chain(before.member_links.iter()) {
            restore_links.insert(row.key(), row.clone());
        }
        for row in restore_links.values() {
            tx.execute(
                "INSERT INTO memory_links (from_memory_id, to_memory_id, link_type, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    row.from_memory_id,
                    row.to_memory_id,
                    row.link_type,
                    row.created_at
                ],
            )?;
        }

        // Restore tags and the exact memory rows.
        write_tags(&tx, &target_id, &before.target.tags)?;
        for member in &before.members {
            write_tags(&tx, &member.id, &member.tags)?;
        }
        tx.execute(
            "UPDATE memories SET archived_at = ?1, updated_at = ?2, revision = ?3 WHERE id = ?4",
            params![
                before.target.archived_at,
                before.target.updated_at,
                before.target.revision,
                target_id
            ],
        )?;
        for member in &before.members {
            tx.execute(
                "UPDATE memories SET archived_at = ?1, updated_at = ?2, revision = ?3 \
                 WHERE id = ?4",
                params![
                    member.archived_at,
                    member.updated_at,
                    member.revision,
                    member.id
                ],
            )?;
        }

        // Record the reversal without disturbing the restored revision
        // numbers: the history row gets the next free number while its
        // snapshot shows the true restored state.
        let restored_target = read_memory(&tx, &target_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("memory {target_id}")))?;
        insert_revert_revision(
            &tx,
            &restored_target,
            &format!("reverted memory merge proposal {proposal_id}"),
            &now,
        )?;
        for member in &before.members {
            let restored = read_memory(&tx, &member.id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("memory {}", member.id)))?;
            insert_revert_revision(
                &tx,
                &restored,
                &format!("reverted memory merge proposal {proposal_id}"),
                &now,
            )?;
        }

        mark_proposal_reverted(&tx, proposal_id, &now)?;
        let restored_entities = before.target_entities.len();
        let restored_member_links = restore_links.len();
        append_history_in_tx(
            &tx,
            proposal_id,
            "memory_merge_revert",
            &serde_json::to_value(&after)?,
            &json!({
                "target_id": target_id,
                "restored_sources": before.target_sources.len(),
                "restored_entities": restored_entities,
                "restored_links": restored_member_links,
                "members": member_ids,
            }),
            actor,
            &now,
        )?;
        audit(
            &tx,
            actor,
            "memory.consolidation.revert",
            "memory",
            Some(&target_id),
            json!({
                "proposal_id": proposal_id,
                "history_id": apply_history_id,
                "members": member_ids,
                "removed_copied_sources": after.copied_source_ids.len(),
            }),
        )?;
        let reverted = read_proposal(&tx, proposal_id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("proposal {proposal_id}")))?;
        tx.commit()?;

        let copied_entity_links = after
            .target_entity_keys
            .len()
            .saturating_sub(before.target_entities.len());
        Ok(ConsolidationOutcome {
            proposal: reverted,
            history_id: apply_history_id,
            target_id,
            archived_members: member_ids,
            copied_sources: after.copied_source_ids.len(),
            copied_entity_links,
            re_pointed_links: restored_member_links,
        })
    }

    // -------------------------------------------------------- background jobs

    /// Create a resumable knowledge job.
    ///
    /// `batch_size` is clamped to `1..=1000` and `max_batches` to `1..=10000`.
    /// The job starts `pending`; nothing runs until [`Store::run_knowledge_job`].
    pub fn create_knowledge_job(
        &mut self,
        kind: KnowledgeJobKind,
        batch_size: usize,
        max_batches: Option<usize>,
        actor: &str,
    ) -> Result<KnowledgeJob> {
        let batch_size = batch_size.clamp(1, MAX_JOB_BATCH_SIZE);
        let max_batches = max_batches.map(|value| value.clamp(1, MAX_JOB_BATCHES));
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO knowledge_jobs \
             (id, kind, status, batch_size, max_batches, created_at, updated_at) \
             VALUES (?1, ?2, 'pending', ?3, ?4, ?5, ?5)",
            params![
                id,
                kind.as_str(),
                batch_size as i64,
                max_batches.map(|v| v as i64),
                now
            ],
        )?;
        audit(
            &tx,
            actor,
            "knowledge.job.create",
            "knowledge_job",
            Some(&id),
            json!({
                "kind": kind.as_str(),
                "batch_size": batch_size,
                "max_batches": max_batches,
            }),
        )?;
        tx.commit()?;
        self.get_knowledge_job(&id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("job {id} after insert")))
    }

    pub fn get_knowledge_job(&self, id: &str) -> Result<Option<KnowledgeJob>> {
        read_job(&self.conn, id)
    }

    /// Jobs, newest first, optionally filtered by status.
    pub fn list_knowledge_jobs(
        &self,
        status: Option<KnowledgeJobStatus>,
        limit: usize,
    ) -> Result<Vec<KnowledgeJob>> {
        let sql = format!(
            "SELECT {JOB_COLUMNS} FROM knowledge_jobs \
             WHERE (:status IS NULL OR status = :status) \
             ORDER BY created_at DESC, id LIMIT :limit"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            named_params! {
                ":status": status.map(|status| status.as_str()),
                ":limit": limit.clamp(1, MAX_KNOWLEDGE_PAGE) as i64,
            },
            job_from_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(KhemnoraError::from)
    }

    /// Run a bounded slice of a job.
    ///
    /// Work is processed in batches of `batch_size`, each in its own
    /// transaction. The run stops at the job or override batch cap with status
    /// `paused`, so a later call resumes from the cursor. A failed item records
    /// `last_error`, marks the job `failed`, and keeps earlier committed
    /// batches.
    pub fn run_knowledge_job(
        &mut self,
        id: &str,
        max_batches: Option<usize>,
        actor: &str,
    ) -> Result<KnowledgeJob> {
        let job = self
            .get_knowledge_job(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("job {id}")))?;
        if matches!(
            job.status,
            KnowledgeJobStatus::Completed
                | KnowledgeJobStatus::Failed
                | KnowledgeJobStatus::Cancelled
        ) {
            return Err(KhemnoraError::Conflict(format!(
                "job {id} is {} and cannot run",
                job.status.as_str()
            )));
        }
        let override_cap = max_batches.map(|value| value.clamp(1, MAX_JOB_BATCHES));
        let cap = match (job.max_batches, override_cap) {
            (Some(job_cap), Some(run_cap)) => Some(job_cap.min(run_cap)),
            (Some(job_cap), None) => Some(job_cap),
            (None, Some(run_cap)) => Some(run_cap),
            // Even without an explicit limit, one run stays bounded.
            (None, None) => Some(MAX_JOB_BATCHES),
        };
        let batch_size = job.batch_size.clamp(1, MAX_JOB_BATCH_SIZE);
        let kind = job.kind;
        let mut cursor = job.cursor.clone();
        let mut processed = job.processed;
        self.transition_job(
            id,
            KnowledgeJobStatus::Running,
            cursor.as_deref(),
            processed,
            None,
            actor,
        )?;

        let mut batches = 0usize;
        loop {
            // Another connection may cancel a paused or running job.
            let current = self
                .get_knowledge_job(id)?
                .ok_or_else(|| KhemnoraError::NotFound(format!("job {id}")))?;
            if current.status == KnowledgeJobStatus::Cancelled {
                return Ok(current);
            }
            if cap.is_some_and(|cap| batches >= cap) {
                return self.transition_job(
                    id,
                    KnowledgeJobStatus::Paused,
                    cursor.as_deref(),
                    processed,
                    None,
                    actor,
                );
            }

            let batch = match kind {
                KnowledgeJobKind::Consolidation => self.run_consolidation_batch(
                    id,
                    &mut cursor,
                    &mut processed,
                    batch_size,
                    actor,
                )?,
                KnowledgeJobKind::IntegrityScan => {
                    self.run_integrity_batch(id, &mut cursor, &mut processed, batch_size)?
                }
            };
            batches += 1;
            match batch {
                JobBatch::Progress => {}
                JobBatch::Complete => {
                    return self.transition_job(
                        id,
                        KnowledgeJobStatus::Completed,
                        cursor.as_deref(),
                        processed,
                        None,
                        actor,
                    );
                }
                JobBatch::Failed(message) => {
                    return self.transition_job(
                        id,
                        KnowledgeJobStatus::Failed,
                        cursor.as_deref(),
                        processed,
                        Some(&message),
                        actor,
                    );
                }
            }
        }
    }

    /// Cancel a pending, running or paused job.
    pub fn cancel_knowledge_job(&mut self, id: &str, actor: &str) -> Result<KnowledgeJob> {
        let job = self
            .get_knowledge_job(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("job {id}")))?;
        if matches!(
            job.status,
            KnowledgeJobStatus::Completed
                | KnowledgeJobStatus::Failed
                | KnowledgeJobStatus::Cancelled
        ) {
            return Err(KhemnoraError::Conflict(format!(
                "job {id} is {} and cannot be cancelled",
                job.status.as_str()
            )));
        }
        self.transition_job(
            id,
            KnowledgeJobStatus::Cancelled,
            job.cursor.as_deref(),
            job.processed,
            None,
            actor,
        )
    }

    // ----------------------------------------------------------- job internals

    fn transition_job(
        &mut self,
        id: &str,
        status: KnowledgeJobStatus,
        cursor: Option<&str>,
        processed: i64,
        last_error: Option<&str>,
        actor: &str,
    ) -> Result<KnowledgeJob> {
        let now = now_rfc3339();
        let finished = matches!(
            status,
            KnowledgeJobStatus::Completed
                | KnowledgeJobStatus::Failed
                | KnowledgeJobStatus::Cancelled
        );
        let tx = self.transaction()?;
        tx.execute(
            "UPDATE knowledge_jobs SET status = ?1, cursor = ?2, processed = ?3, \
             last_error = ?4, updated_at = ?5, \
             finished_at = CASE WHEN ?6 THEN ?5 ELSE finished_at END WHERE id = ?7",
            params![
                status.as_str(),
                cursor,
                processed,
                last_error,
                now,
                finished,
                id
            ],
        )?;
        let action = match status {
            KnowledgeJobStatus::Pending => "knowledge.job.pending",
            KnowledgeJobStatus::Running => "knowledge.job.start",
            KnowledgeJobStatus::Paused => "knowledge.job.pause",
            KnowledgeJobStatus::Completed => "knowledge.job.complete",
            KnowledgeJobStatus::Failed => "knowledge.job.fail",
            KnowledgeJobStatus::Cancelled => "knowledge.job.cancel",
        };
        audit(
            &tx,
            actor,
            action,
            "knowledge_job",
            Some(id),
            json!({
                "status": status.as_str(),
                "cursor": cursor,
                "processed": processed,
                "error": last_error,
            }),
        )?;
        tx.commit()?;
        self.get_knowledge_job(id)?
            .ok_or_else(|| KhemnoraError::NotFound(format!("job {id} after transition")))
    }

    fn record_job_progress(
        &mut self,
        id: &str,
        cursor: Option<&str>,
        processed: i64,
    ) -> Result<()> {
        let now = now_rfc3339();
        let tx = self.transaction()?;
        tx.execute(
            "UPDATE knowledge_jobs SET cursor = ?1, processed = ?2, updated_at = ?3 WHERE id = ?4",
            params![cursor, processed, now, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn run_consolidation_batch(
        &mut self,
        job_id: &str,
        cursor: &mut Option<String>,
        processed: &mut i64,
        batch_size: usize,
        actor: &str,
    ) -> Result<JobBatch> {
        let proposal_ids: Vec<String> = {
            let mut stmt = self.conn.prepare(
                "SELECT id FROM consolidation_proposals \
                 WHERE kind = 'memory_merge' AND status = 'approved' \
                   AND (?1 IS NULL OR id > ?1) ORDER BY id LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![cursor.as_deref(), batch_size as i64], |row| {
                row.get(0)
            })?;
            rows.collect::<rusqlite::Result<Vec<String>>>()?
        };
        if proposal_ids.is_empty() {
            return Ok(JobBatch::Complete);
        }
        for proposal_id in proposal_ids {
            match self.apply_consolidation(&proposal_id, actor) {
                Ok(_) => {
                    *cursor = Some(proposal_id);
                    *processed += 1;
                    self.record_job_progress(job_id, cursor.as_deref(), *processed)?;
                }
                Err(error) => {
                    // A crash between the apply commit and the cursor update
                    // must not fail the job: an already applied proposal is
                    // treated as completed, never applied twice.
                    let already_applied = self
                        .get_consolidation_proposal(&proposal_id)?
                        .is_some_and(|proposal| proposal.status == ProposalStatus::Applied);
                    if already_applied {
                        *cursor = Some(proposal_id);
                        *processed += 1;
                        self.record_job_progress(job_id, cursor.as_deref(), *processed)?;
                    } else {
                        return Ok(JobBatch::Failed(format!("proposal {proposal_id}: {error}")));
                    }
                }
            }
        }
        Ok(JobBatch::Progress)
    }

    fn run_integrity_batch(
        &mut self,
        job_id: &str,
        cursor: &mut Option<String>,
        processed: &mut i64,
        batch_size: usize,
    ) -> Result<JobBatch> {
        let offset = cursor
            .as_deref()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let report = self.persist_integrity_candidates(0.5, batch_size, offset)?;
        *processed += report.memories_scanned as i64;
        *cursor = report.next_offset.map(|next| next.to_string());
        self.record_job_progress(job_id, cursor.as_deref(), *processed)?;
        Ok(if report.next_offset.is_none() {
            JobBatch::Complete
        } else {
            JobBatch::Progress
        })
    }
}

/// Refuse a reversal that would overwrite state created after the merge.
fn ensure_merge_revertible(
    conn: &Connection,
    before: &MemoryMergeBefore,
    after: &MemoryMergeAfter,
) -> Result<()> {
    let target_id = &before.target.id;
    let target = read_memory(conn, target_id)?.ok_or_else(|| {
        KhemnoraError::Conflict(format!(
            "target memory {target_id} no longer exists; the merge cannot be reverted exactly"
        ))
    })?;
    if target.revision != after.target_revision {
        return Err(KhemnoraError::Conflict(format!(
            "target memory {target_id} was updated after the merge \
             (revision {} != recorded {})",
            target.revision, after.target_revision
        )));
    }

    for member_after in &after.members {
        let member = read_memory(conn, &member_after.id)?.ok_or_else(|| {
            KhemnoraError::Conflict(format!(
                "member memory {} no longer exists; the merge cannot be reverted exactly",
                member_after.id
            ))
        })?;
        if member.archived_at.is_none() {
            return Err(KhemnoraError::Conflict(format!(
                "member memory {} is no longer archived",
                member.id
            )));
        }
        if member.revision != member_after.revision {
            return Err(KhemnoraError::Conflict(format!(
                "member memory {} was updated after the merge \
                 (revision {} != recorded {})",
                member.id, member.revision, member_after.revision
            )));
        }
        let merged: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_links \
             WHERE from_memory_id = ?1 AND to_memory_id = ?2 AND link_type = ?3)",
            params![member.id, target_id, link_type::MERGED_INTO],
            |row| row.get(0),
        )?;
        if !merged {
            return Err(KhemnoraError::Conflict(format!(
                "member memory {} no longer has a merged_into link to {target_id}",
                member.id
            )));
        }
    }

    let expected_tags: BTreeSet<&String> = after.target_tags.iter().collect();
    for tag in &target.tags {
        if !expected_tags.contains(tag) {
            return Err(KhemnoraError::Conflict(format!(
                "tag `{tag}` was added to target {target_id} after the merge"
            )));
        }
    }

    let expected_sources: BTreeSet<i64> = after.target_source_ids.iter().copied().collect();
    for source_id in read_source_ids(conn, target_id)? {
        if !expected_sources.contains(&source_id) {
            return Err(KhemnoraError::Conflict(format!(
                "memory source {source_id} was added to target {target_id} after the merge"
            )));
        }
    }

    let expected_entities: BTreeSet<EntityKey> = after.target_entity_keys.iter().cloned().collect();
    for key in read_entity_keys(conn, target_id)? {
        if !expected_entities.contains(&key) {
            return Err(KhemnoraError::Conflict(format!(
                "entity link {} ({}) was added to target {target_id} after the merge",
                key.entity_id, key.role
            )));
        }
    }

    let member_ids: Vec<String> = before
        .members
        .iter()
        .map(|member| member.id.clone())
        .collect();
    let expected_links: BTreeSet<LinkKey> = after.link_keys.iter().cloned().collect();
    for key in read_link_keys_touching(conn, target_id, &member_ids)? {
        if !expected_links.contains(&key) {
            return Err(KhemnoraError::Conflict(format!(
                "memory link {} -> {} ({}) appeared after the merge",
                key.from_memory_id, key.to_memory_id, key.link_type
            )));
        }
    }

    Ok(())
}

/// Record a reversal revision under the next free revision number.
///
/// The memory row itself is restored to its snapshot revision, which already
/// has a history row. The new row therefore uses a number above every existing
/// one while its snapshot keeps the true restored state.
fn insert_revert_revision(conn: &Connection, memory: &Memory, note: &str, at: &str) -> Result<i64> {
    let next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(revision), 0) + 1 FROM memory_revisions WHERE memory_id = ?1",
        [&memory.id],
        |row| row.get(0),
    )?;
    conn.execute(
        "INSERT INTO memory_revisions \
         (memory_id, revision, change_kind, note, snapshot_json, changed_at) \
         VALUES (?1, ?2, 'consolidation_revert', ?3, ?4, ?5)",
        params![memory.id, next, note, serde_json::to_string(memory)?, at],
    )?;
    Ok(next)
}

// ----------------------------------------------------------------------- jobs

fn read_job(conn: &Connection, id: &str) -> Result<Option<KnowledgeJob>> {
    let sql = format!("SELECT {JOB_COLUMNS} FROM knowledge_jobs WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt.query_row([id], job_from_row).optional()?)
}

// -------------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{MemoryKind, NewMemory};

    fn setup() -> Store {
        let mut store = Store::open_in_memory().expect("open store");
        store.migrate().expect("migrate");
        store
    }

    fn memory(store: &mut Store, content: &str) -> String {
        store
            .create_memory(&NewMemory::new(MemoryKind::Semantic, content), "test")
            .expect("create memory")
            .id
    }

    #[test]
    fn preview_flags_empty_duplicate_and_archived_members() {
        let mut store = setup();
        let target = memory(&mut store, "target");
        let member = memory(&mut store, "member");
        store.archive_memory(&member, "test").expect("archive");

        let preview = store
            .preview_memory_consolidation(&target, &[])
            .expect("preview");
        assert!(!preview.reversible);
        assert!(preview
            .conflicts
            .iter()
            .any(|conflict| conflict.contains("at least one")));

        let preview = store
            .preview_memory_consolidation(&target, &[member.clone(), member])
            .expect("preview");
        assert!(!preview.reversible);
        assert!(preview
            .conflicts
            .iter()
            .any(|conflict| conflict.contains("more than once")));
        assert!(preview
            .conflicts
            .iter()
            .any(|conflict| conflict.contains("archived")));
    }

    #[test]
    fn preview_rejects_target_as_member_and_missing_memory() {
        let mut store = setup();
        let target = memory(&mut store, "target");
        let error = store
            .preview_memory_consolidation(&target, std::slice::from_ref(&target))
            .unwrap_err();
        assert!(matches!(error, KhemnoraError::Invalid(_)));
        let error = store
            .preview_memory_consolidation("missing", &[target])
            .unwrap_err();
        assert!(matches!(error, KhemnoraError::NotFound(_)));
    }

    #[test]
    fn evidence_lineage_requires_an_existing_memory() {
        let store = setup();
        let error = store.evidence_lineage("missing").unwrap_err();
        assert!(matches!(error, KhemnoraError::NotFound(_)));
    }
}

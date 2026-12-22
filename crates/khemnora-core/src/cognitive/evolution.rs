//! Controlled memory evolution over the existing proposal machinery.
//!
//! A run inspects a bounded page of memories and records findings. When it can
//! act safely it prepares ordinary reviewable proposals; it never rewrites,
//! archives or deletes a memory directly. Applying and reverting proposals keeps
//! using the existing snapshots and history, so every evolution change stays
//! reversible and the original evidence stays in place.

use std::collections::BTreeMap;
use std::str::FromStr;

use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::db::Store;
use crate::error::{KhemnoraError, Result};
use crate::models::{link_type, Memory, MemoryFilter, MemoryKind, MemoryPatch};
use crate::now_rfc3339;

use super::{
    classify_candidate, memory_is_protected, overlap, unit, MemoryLayer, MemoryProposalKind,
    NewMemoryProposal, MAX_COGNITIVE_PAGE,
};

/// Largest page of memories one evolution run inspects.
pub const MAX_EVOLUTION_MEMORIES: usize = 500;
/// Largest number of proposals one evolution run prepares.
pub const MAX_EVOLUTION_PROPOSALS: usize = 20;
/// Largest number of findings persisted by one run.
pub const MAX_EVOLUTION_FINDINGS: usize = 200;

/// Category of one evolution finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvolutionFindingKind {
    OutdatedKnowledge,
    RecurringFact,
    GeneralizationCandidate,
    FragmentedKnowledge,
    RedundantProcedure,
    EntityAlias,
    Categorization,
    HardToRetrieve,
    NewAssociation,
    KnowledgeGap,
}

impl EvolutionFindingKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EvolutionFindingKind::OutdatedKnowledge => "outdated_knowledge",
            EvolutionFindingKind::RecurringFact => "recurring_fact",
            EvolutionFindingKind::GeneralizationCandidate => "generalization_candidate",
            EvolutionFindingKind::FragmentedKnowledge => "fragmented_knowledge",
            EvolutionFindingKind::RedundantProcedure => "redundant_procedure",
            EvolutionFindingKind::EntityAlias => "entity_alias",
            EvolutionFindingKind::Categorization => "categorization",
            EvolutionFindingKind::HardToRetrieve => "hard_to_retrieve",
            EvolutionFindingKind::NewAssociation => "new_association",
            EvolutionFindingKind::KnowledgeGap => "knowledge_gap",
        }
    }
}

impl std::fmt::Display for EvolutionFindingKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EvolutionFindingKind {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "outdated_knowledge" | "outdated" => Ok(EvolutionFindingKind::OutdatedKnowledge),
            "recurring_fact" => Ok(EvolutionFindingKind::RecurringFact),
            "generalization_candidate" | "generalization" => {
                Ok(EvolutionFindingKind::GeneralizationCandidate)
            }
            "fragmented_knowledge" | "fragmented" => Ok(EvolutionFindingKind::FragmentedKnowledge),
            "redundant_procedure" => Ok(EvolutionFindingKind::RedundantProcedure),
            "entity_alias" => Ok(EvolutionFindingKind::EntityAlias),
            "categorization" => Ok(EvolutionFindingKind::Categorization),
            "hard_to_retrieve" => Ok(EvolutionFindingKind::HardToRetrieve),
            "new_association" => Ok(EvolutionFindingKind::NewAssociation),
            "knowledge_gap" => Ok(EvolutionFindingKind::KnowledgeGap),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown evolution finding kind `{other}`"
            ))),
        }
    }
}

/// One inspected opportunity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvolutionFinding {
    pub kind: EvolutionFindingKind,
    pub memory_ids: Vec<String>,
    pub entity_ids: Vec<String>,
    pub detail: String,
    /// Deterministic strength in `0.0..=1.0`.
    pub score: f64,
    /// Proposal prepared for this finding, when one was safe to prepare.
    pub proposal_id: Option<String>,
}

/// Lifecycle of one evolution run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvolutionStatus {
    Running,
    Completed,
    Failed,
}

impl EvolutionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            EvolutionStatus::Running => "running",
            EvolutionStatus::Completed => "completed",
            EvolutionStatus::Failed => "failed",
        }
    }
}

impl FromStr for EvolutionStatus {
    type Err = KhemnoraError;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "running" => Ok(EvolutionStatus::Running),
            "completed" => Ok(EvolutionStatus::Completed),
            "failed" => Ok(EvolutionStatus::Failed),
            other => Err(KhemnoraError::Invalid(format!(
                "unknown evolution status `{other}`"
            ))),
        }
    }
}

/// Stored evolution run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryEvolutionRun {
    pub id: String,
    pub scope: String,
    pub status: EvolutionStatus,
    pub findings: Vec<EvolutionFinding>,
    pub proposal_count: i64,
    pub last_error: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

/// Bounded inputs for one run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvolutionRequest {
    pub project_id: Option<String>,
    pub limit: usize,
    /// Prepare reviewable proposals for safe findings.
    pub create_proposals: bool,
    pub actor: String,
}

impl EvolutionRequest {
    pub fn new(actor: impl Into<String>) -> Self {
        Self {
            project_id: None,
            limit: 200,
            create_proposals: true,
            actor: actor.into(),
        }
    }

    pub fn in_project(mut self, project_id: impl Into<String>) -> Self {
        self.project_id = Some(project_id.into());
        self
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    pub fn without_proposals(mut self) -> Self {
        self.create_proposals = false;
        self
    }

    fn validate(&self) -> Result<()> {
        if self.actor.trim().is_empty() {
            return Err(KhemnoraError::Invalid(
                "evolution run requires an actor".to_string(),
            ));
        }
        if self.limit == 0 || self.limit > MAX_EVOLUTION_MEMORIES {
            return Err(KhemnoraError::Invalid(format!(
                "evolution limit must be 1..={MAX_EVOLUTION_MEMORIES}"
            )));
        }
        Ok(())
    }
}

const RUN_COLUMNS: &str = "id, scope, status, findings_json, proposal_count, last_error, \
     created_at, completed_at";

fn run_from_row(row: &Row<'_>) -> rusqlite::Result<MemoryEvolutionRun> {
    let status: String = row.get(2)?;
    let findings_json: String = row.get(3)?;
    let conversion = |column: usize, error: KhemnoraError| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    };
    Ok(MemoryEvolutionRun {
        id: row.get(0)?,
        scope: row.get(1)?,
        status: EvolutionStatus::from_str(&status).map_err(|error| conversion(2, error))?,
        findings: serde_json::from_str(&findings_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        proposal_count: row.get(4)?,
        last_error: row.get(5)?,
        created_at: row.get(6)?,
        completed_at: row.get(7)?,
    })
}

fn project_of(memory: &Memory) -> Option<&str> {
    memory
        .metadata
        .pointer("/cognitive/project_id")
        .and_then(Value::as_str)
}

fn linked(store: &Store, left: &str, right: &str) -> Result<bool> {
    Ok(store.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM memory_links \
         WHERE (from_memory_id = ?1 AND to_memory_id = ?2) \
            OR (from_memory_id = ?2 AND to_memory_id = ?1))",
        params![left, right],
        |row| row.get(0),
    )?)
}

fn memory_usage_count(store: &Store, memory_id: &str) -> Result<i64> {
    Ok(store
        .conn
        .query_row(
            "SELECT retrieval_count FROM memory_usage WHERE memory_id = ?1",
            [memory_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

impl Store {
    /// Inspect a bounded page, record findings and prepare safe proposals.
    pub fn run_memory_evolution(
        &mut self,
        request: &EvolutionRequest,
    ) -> Result<MemoryEvolutionRun> {
        request.validate()?;
        let id = Uuid::new_v4().to_string();
        let scope = request
            .project_id
            .clone()
            .unwrap_or_else(|| "global".to_string());
        let created_at = now_rfc3339();
        self.conn.execute(
            "INSERT INTO memory_evolution_runs (id, scope, status, created_at) \
             VALUES (?1, ?2, 'running', ?3)",
            params![id, scope, created_at],
        )?;

        let result = self.collect_evolution(request);
        match result {
            Ok((findings, proposal_count)) => {
                let completed_at = now_rfc3339();
                self.conn.execute(
                    "UPDATE memory_evolution_runs SET status = 'completed', findings_json = ?1, \
                     proposal_count = ?2, completed_at = ?3 WHERE id = ?4",
                    params![
                        serde_json::to_string(&findings)?,
                        proposal_count as i64,
                        completed_at,
                        id
                    ],
                )?;
                self.append_audit(
                    &request.actor,
                    "memory.evolution.run",
                    "memory_evolution_run",
                    Some(&id),
                    json!({ "scope": scope, "findings": findings.len(), "proposals": proposal_count }),
                )?;
                self.get_memory_evolution_run(&id)?
                    .ok_or_else(|| KhemnoraError::NotFound(format!("evolution run {id}")))
            }
            Err(error) => {
                self.conn.execute(
                    "UPDATE memory_evolution_runs SET status = 'failed', last_error = ?1, \
                     completed_at = ?2 WHERE id = ?3",
                    params![error.to_string(), now_rfc3339(), id],
                )?;
                Err(error)
            }
        }
    }

    fn collect_evolution(
        &mut self,
        request: &EvolutionRequest,
    ) -> Result<(Vec<EvolutionFinding>, usize)> {
        let now = now_rfc3339();
        let filter = MemoryFilter {
            limit: request.limit.min(MAX_EVOLUTION_MEMORIES),
            ..MemoryFilter::default()
        };
        let memories: Vec<Memory> = self
            .list_memories(&filter)?
            .into_iter()
            .filter(|memory| match &request.project_id {
                Some(project) => project_of(memory) == Some(project.as_str()),
                None => true,
            })
            .collect();
        let mut findings = Vec::new();
        let mut proposals = 0usize;

        // ---------------------------------------------- outdated knowledge
        for memory in &memories {
            let expired = memory
                .valid_to
                .as_deref()
                .is_some_and(|valid_to| valid_to <= now.as_str());
            let conflicting = matches!(
                memory.verification,
                crate::models::VerificationStatus::Outdated
                    | crate::models::VerificationStatus::Conflicting
            );
            if !expired && !conflicting {
                continue;
            }
            let detail = if expired {
                "validity ended; original stays recorded".to_string()
            } else {
                format!("verification is {}", memory.verification)
            };
            let proposal_id = if expired
                && request.create_proposals
                && proposals < MAX_EVOLUTION_PROPOSALS
                && !memory_is_protected(memory)
            {
                let proposal = NewMemoryProposal::new(
                    MemoryProposalKind::Archive,
                    format!(
                        "Evolution: memory is no longer valid ({detail}). Review before archiving; the original and its evidence stay."
                    ),
                    &request.actor,
                )
                .with_target(&memory.id)
                .with_payload(json!({ "expected_revision": memory.revision }))
                .with_confidence(0.7)
                .with_idempotency_key(format!(
                    "evolution:outdated:{}:{}",
                    memory.id, memory.revision
                ));
                let stored = self.create_memory_proposal(&proposal)?;
                proposals += 1;
                Some(stored.id)
            } else {
                None
            };
            findings.push(EvolutionFinding {
                kind: EvolutionFindingKind::OutdatedKnowledge,
                memory_ids: vec![memory.id.clone()],
                entity_ids: Vec::new(),
                detail,
                score: if expired { 0.8 } else { 0.6 },
                proposal_id,
            });
        }

        // ----------------------------------------------- redundant procedures
        let procedures: Vec<&Memory> = memories
            .iter()
            .filter(|memory| memory.kind == MemoryKind::Procedural)
            .collect();
        for i in 0..procedures.len() {
            for j in (i + 1)..procedures.len() {
                let similarity = overlap(&procedures[i].content, &procedures[j].content);
                if similarity < 0.85 {
                    continue;
                }
                let keep = procedures[i];
                let redundant = procedures[j];
                let proposal_id = if request.create_proposals
                    && proposals < MAX_EVOLUTION_PROPOSALS
                    && !memory_is_protected(redundant)
                {
                    let proposal = NewMemoryProposal::new(
                        MemoryProposalKind::Archive,
                        format!(
                            "Evolution: procedure is {:.0}% similar to {}. Review before archiving; the original stays.",
                            similarity * 100.0,
                            keep.id
                        ),
                        &request.actor,
                    )
                    .with_target(&redundant.id)
                    .with_payload(json!({ "expected_revision": redundant.revision }))
                    .with_confidence(similarity)
                    .with_idempotency_key(format!(
                        "evolution:redundant-procedure:{}:{}",
                        redundant.id, redundant.revision
                    ));
                    let stored = self.create_memory_proposal(&proposal)?;
                    proposals += 1;
                    Some(stored.id)
                } else {
                    None
                };
                findings.push(EvolutionFinding {
                    kind: EvolutionFindingKind::RedundantProcedure,
                    memory_ids: vec![keep.id.clone(), redundant.id.clone()],
                    entity_ids: Vec::new(),
                    detail: format!("procedure overlap {similarity:.2}"),
                    score: similarity,
                    proposal_id,
                });
            }
        }

        // ------------------------------ fragmented knowledge and associations
        for i in 0..memories.len() {
            for j in (i + 1)..memories.len() {
                if findings.len() >= MAX_EVOLUTION_FINDINGS {
                    break;
                }
                let similarity = overlap(&memories[i].content, &memories[j].content);
                if similarity < 0.55 || linked(self, &memories[i].id, &memories[j].id)? {
                    continue;
                }
                let proposal_id = if request.create_proposals
                    && proposals < MAX_EVOLUTION_PROPOSALS
                    && !memory_is_protected(&memories[i])
                    && !memory_is_protected(&memories[j])
                {
                    let proposal = NewMemoryProposal::new(
                        MemoryProposalKind::Link,
                        format!(
                            "Evolution: related memories are not linked (overlap {similarity:.2})"
                        ),
                        &request.actor,
                    )
                    .with_target(&memories[i].id)
                    .with_payload(json!({
                        "to_memory_id": memories[j].id,
                        "link_type": link_type::RELATED,
                    }))
                    .with_confidence(similarity)
                    .with_idempotency_key(format!(
                        "evolution:link:{}:{}:{}",
                        memories[i].id, memories[j].id, memories[i].revision
                    ));
                    let stored = self.create_memory_proposal(&proposal)?;
                    proposals += 1;
                    Some(stored.id)
                } else {
                    None
                };
                let kind = if similarity >= 0.7 {
                    EvolutionFindingKind::GeneralizationCandidate
                } else {
                    EvolutionFindingKind::FragmentedKnowledge
                };
                findings.push(EvolutionFinding {
                    kind,
                    memory_ids: vec![memories[i].id.clone(), memories[j].id.clone()],
                    entity_ids: Vec::new(),
                    detail: if kind == EvolutionFindingKind::GeneralizationCandidate {
                        format!("recurring content (overlap {similarity:.2}) could be generalized")
                    } else {
                        format!("fragmented knowledge (overlap {similarity:.2})")
                    },
                    score: similarity,
                    proposal_id,
                });
            }
        }

        // ------------------------------- frequently retrieved together, no link
        let cooccurrence_context = request
            .project_id
            .as_ref()
            .map(|project| format!("project:{project}"));
        let pairs = self.retrieval_cooccurrence(cooccurrence_context.as_deref(), 50)?;
        for pair in pairs {
            let Some(a) = pair["memory_a"].as_str() else {
                continue;
            };
            let Some(b) = pair["memory_b"].as_str() else {
                continue;
            };
            let count = pair["count"].as_i64().unwrap_or(0);
            if count < 3 || linked(self, a, b)? {
                continue;
            }
            let proposal_id = if request.create_proposals && proposals < MAX_EVOLUTION_PROPOSALS {
                let proposal = NewMemoryProposal::new(
                    MemoryProposalKind::Link,
                    format!("Evolution: retrieved together {count} times without a link"),
                    &request.actor,
                )
                .with_target(a)
                .with_payload(json!({ "to_memory_id": b, "link_type": link_type::RELATED }))
                .with_confidence(unit(count as f64 / 10.0))
                .with_idempotency_key(format!("evolution:cooccurrence:{a}:{b}"));
                let stored = self.create_memory_proposal(&proposal)?;
                proposals += 1;
                Some(stored.id)
            } else {
                None
            };
            findings.push(EvolutionFinding {
                kind: EvolutionFindingKind::NewAssociation,
                memory_ids: vec![a.to_string(), b.to_string()],
                entity_ids: Vec::new(),
                detail: format!("co-retrieved {count} time(s)"),
                score: unit(count as f64 / 10.0),
                proposal_id,
            });
        }

        // ------------------------------------------------- hard to retrieve
        for memory in &memories {
            let utility = self.memory_utility_estimate(&memory.id)?;
            let Some(utility) = utility else { continue };
            let uses = memory_usage_count(self, &memory.id)?;
            if utility.long_term < 0.65 || uses > 1 || !memory.cue_anchors.is_empty() {
                continue;
            }
            let mut cues: Vec<String> = super::terms(&memory.content);
            cues.sort();
            cues.dedup();
            cues.truncate(3);
            if cues.is_empty() {
                continue;
            }
            let proposal_id = if request.create_proposals
                && proposals < MAX_EVOLUTION_PROPOSALS
                && !memory_is_protected(memory)
            {
                let proposal = NewMemoryProposal::new(
                    MemoryProposalKind::Update,
                    "Evolution: useful knowledge is hard to retrieve; add cue anchors",
                    &request.actor,
                )
                .with_target(&memory.id)
                .with_payload(json!({
                    "patch": MemoryPatch {
                        cue_anchors: Some(cues.clone()),
                        ..MemoryPatch::default()
                    },
                    "expected_revision": memory.revision,
                }))
                .with_confidence(utility.long_term)
                .with_idempotency_key(format!("evolution:cues:{}:{}", memory.id, memory.revision));
                let stored = self.create_memory_proposal(&proposal)?;
                proposals += 1;
                Some(stored.id)
            } else {
                None
            };
            findings.push(EvolutionFinding {
                kind: EvolutionFindingKind::HardToRetrieve,
                memory_ids: vec![memory.id.clone()],
                entity_ids: Vec::new(),
                detail: format!(
                    "utility {:.2} with {uses} retrieval(s) and no cue anchors",
                    utility.long_term
                ),
                score: utility.long_term,
                proposal_id,
            });
        }

        // ------------------------------------------------ categorization
        for memory in &memories {
            let classification = classify_candidate(&memory.content, None);
            let current = MemoryLayer::from_kind(memory.kind);
            if classification.layer == current || classification.confidence < 0.5 {
                continue;
            }
            let tag = format!("layer:{}", classification.layer.as_str());
            if memory.tags.iter().any(|existing| existing == &tag) {
                continue;
            }
            let mut tags = memory.tags.clone();
            tags.push(tag.clone());
            let proposal_id = if request.create_proposals
                && proposals < MAX_EVOLUTION_PROPOSALS
                && !memory_is_protected(memory)
            {
                let proposal = NewMemoryProposal::new(
                    MemoryProposalKind::Update,
                    format!(
                        "Evolution: content looks {} ({}), currently {}. Add a category tag only; kind and text stay.",
                        classification.layer,
                        classification.reasons.first().cloned().unwrap_or_default(),
                        current
                    ),
                    &request.actor,
                )
                .with_target(&memory.id)
                .with_payload(json!({
                    "patch": MemoryPatch { tags: Some(tags), ..MemoryPatch::default() },
                    "expected_revision": memory.revision,
                }))
                .with_confidence(classification.confidence)
                .with_idempotency_key(format!(
                    "evolution:category:{}:{}:{tag}",
                    memory.id, memory.revision
                ));
                let stored = self.create_memory_proposal(&proposal)?;
                proposals += 1;
                Some(stored.id)
            } else {
                None
            };
            findings.push(EvolutionFinding {
                kind: EvolutionFindingKind::Categorization,
                memory_ids: vec![memory.id.clone()],
                entity_ids: Vec::new(),
                detail: format!("suggested {} instead of {}", classification.layer, current),
                score: classification.confidence,
                proposal_id,
            });
        }

        // -------------------------------------------------- entity aliases
        for issue in self.validate_entity_relationships()?.into_iter().take(50) {
            findings.push(EvolutionFinding {
                kind: EvolutionFindingKind::EntityAlias,
                memory_ids: Vec::new(),
                entity_ids: Vec::new(),
                detail: format!("{}: {}", issue.kind, issue.detail),
                score: 0.5,
                proposal_id: None,
            });
        }

        // -------------------------------------------------- knowledge gaps
        let gaps: BTreeMap<String, i64> = {
            let mut stmt = self.conn.prepare(
                "SELECT missing_information_json FROM task_feedback \
                 ORDER BY created_at DESC LIMIT 100",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut gaps = BTreeMap::new();
            for row in rows {
                let values: Vec<String> = serde_json::from_str(&row?).unwrap_or_default();
                for value in values {
                    *gaps.entry(value).or_insert(0) += 1;
                }
            }
            gaps
        };
        for (gap, count) in gaps.into_iter().take(20) {
            findings.push(EvolutionFinding {
                kind: EvolutionFindingKind::KnowledgeGap,
                memory_ids: Vec::new(),
                entity_ids: Vec::new(),
                detail: format!(
                    "missing {count} time(s): {}",
                    gap.chars().take(120).collect::<String>()
                ),
                score: unit(count as f64 / 5.0),
                proposal_id: None,
            });
        }

        // ------------------------------------------------ recurring facts
        if request.create_proposals && proposals < MAX_EVOLUTION_PROPOSALS {
            let outcomes = self.propose_episodic_consolidation(
                (MAX_EVOLUTION_PROPOSALS - proposals).min(8),
                &request.actor,
            )?;
            for outcome in outcomes {
                proposals += 1;
                findings.push(EvolutionFinding {
                    kind: EvolutionFindingKind::RecurringFact,
                    memory_ids: outcome.candidate.member_ids.clone(),
                    entity_ids: Vec::new(),
                    detail: format!(
                        "recurring terms: {}",
                        outcome.candidate.shared_terms.join(", ")
                    ),
                    score: outcome.candidate.score,
                    proposal_id: Some(outcome.proposal.id),
                });
            }
        }

        findings.truncate(MAX_EVOLUTION_FINDINGS);
        Ok((findings, proposals))
    }

    pub fn get_memory_evolution_run(&self, id: &str) -> Result<Option<MemoryEvolutionRun>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM memory_evolution_runs WHERE id = ?1"),
                [id],
                run_from_row,
            )
            .optional()?)
    }

    pub fn list_memory_evolution_runs(&self, limit: usize) -> Result<Vec<MemoryEvolutionRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM memory_evolution_runs \
             ORDER BY created_at DESC, id LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit.min(MAX_COGNITIVE_PAGE) as i64], run_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Findings across recent runs, newest first, without re-running anything.
    pub fn recent_evolution_findings(&self, limit: usize) -> Result<Vec<EvolutionFinding>> {
        let mut findings = Vec::new();
        for run in self.list_memory_evolution_runs(20)? {
            findings.extend(run.findings);
            if findings.len() >= limit {
                break;
            }
        }
        findings.truncate(limit);
        Ok(findings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cognitive::CognitiveProposalStatus;
    use crate::models::{NewMemory, VerificationStatus};

    fn store() -> Store {
        let mut store = Store::open_in_memory().unwrap();
        store.migrate().unwrap();
        store
    }

    #[test]
    fn evolution_proposes_reviewable_and_reversible_changes() {
        let mut store = store();
        let first = store
            .create_memory(
                &NewMemory::new(
                    MemoryKind::Procedural,
                    "Run the migration then verify the schema",
                ),
                "user",
            )
            .unwrap();
        let second = store
            .create_memory(
                &NewMemory::new(
                    MemoryKind::Procedural,
                    "Run the migration then verify the schema carefully",
                ),
                "user",
            )
            .unwrap();
        let run = store
            .run_memory_evolution(&EvolutionRequest::new("agent").with_limit(50))
            .unwrap();
        assert_eq!(run.status, EvolutionStatus::Completed);
        assert!(run.proposal_count >= 1);
        assert!(run
            .findings
            .iter()
            .any(|finding| finding.kind == EvolutionFindingKind::RedundantProcedure));
        // Nothing was archived by the run itself.
        assert!(store
            .get_memory(&first.id)
            .unwrap()
            .unwrap()
            .archived_at
            .is_none());
        assert!(store
            .get_memory(&second.id)
            .unwrap()
            .unwrap()
            .archived_at
            .is_none());

        let proposals = store.list_memory_proposals(None, None, 20).unwrap();
        let proposal = proposals.first().unwrap();
        store
            .review_memory_proposal(&proposal.id, true, "user")
            .unwrap();
        store.apply_memory_proposal(&proposal.id, "user").unwrap();
        let applied = store.get_memory_proposal(&proposal.id).unwrap().unwrap();
        assert_eq!(applied.status, CognitiveProposalStatus::Applied);
        store.revert_memory_proposal(&proposal.id, "user").unwrap();
        let reverted = store.get_memory_proposal(&proposal.id).unwrap().unwrap();
        assert_eq!(reverted.status, CognitiveProposalStatus::Reverted);
    }

    #[test]
    fn project_scope_and_idempotency_are_respected() {
        let mut store = store();
        let mut new = NewMemory::new(MemoryKind::Semantic, "Project A procedure one");
        new.metadata = json!({ "cognitive": { "project_id": "project-a" } });
        store.create_memory(&new, "user").unwrap();
        let mut other = NewMemory::new(MemoryKind::Semantic, "Project B knowledge");
        other.metadata = json!({ "cognitive": { "project_id": "project-b" } });
        store.create_memory(&other, "user").unwrap();
        let request = EvolutionRequest::new("agent").in_project("project-a");
        let first = store.run_memory_evolution(&request).unwrap();
        let second = store.run_memory_evolution(&request).unwrap();
        assert!(second.proposal_count <= first.proposal_count);
        let proposals = store.list_memory_proposals(None, None, 20).unwrap();
        assert!(
            proposals
                .iter()
                .map(|proposal| proposal.id.as_str())
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == proposals.len()
        );
    }

    #[test]
    fn protected_and_user_memories_are_not_proposed_for_archive() {
        let mut store = store();
        let mut new = NewMemory::new(MemoryKind::Semantic, "Protected fact");
        new.verification = VerificationStatus::UserProvided;
        new.valid_to = Some("2000-01-01T00:00:00.000Z".to_string());
        let protected = store.create_memory(&new, "user").unwrap();
        let run = store
            .run_memory_evolution(&EvolutionRequest::new("agent"))
            .unwrap();
        assert!(run
            .findings
            .iter()
            .any(|finding| finding.memory_ids.iter().any(|id| id == &protected.id)));
        assert!(store
            .list_memory_proposals(None, None, 20)
            .unwrap()
            .iter()
            .all(|proposal| proposal.target_memory_id.as_deref() != Some(protected.id.as_str())));
    }
}
